//! `CS07_Credits`: the Summit's credits, which run while the player and the
//! camera still use the real level.
//!
//! The cutscene opens on `credits-summit` with the completed Summit session.
//! It walks through ten rooms of the Summit map in order, auto-walking,
//! bouncing on the clouds, sliding down the wall, and rolling the credits at
//! 0.6 scale over a black fill. Only the minimal pause is offered. At the end
//! of the roll, or when skipped, it restores audio and input and lets the host
//! enter a fresh area 8 (the Epilogue) through `LevelEnter.Go`.
//!
//! As in the other scenes, `async` functions that [`resume`] steps once a tick
//! stand in for the original's coroutines, so that each takes as many frames.
//! This module is a child of `gameplay`, so it reaches the level's own fields
//! directly, as the original's entity does.

use super::*;
use crate::menu::{MenuArt, SummitRoll};

/// The ten rooms, in the order `CS07_Credits.Routine` visits them.
#[cfg(test)]
const ROOMS: [&str; 10] = [
    "credits-summit",
    "credits-dashes",
    "credits-walking",
    "credits-tree",
    "credits-clouds",
    "credits-resort",
    "credits-wallslide",
    "credits-payphone",
    "credits-city",
    "credits-prologue",
];

/// `CS07_Credits.CameraXOffset` and `CameraYOffset`.
pub(crate) const CAMERA_X: f32 = 70.0;
pub(crate) const CAMERA_Y: f32 = -24.0;

/// `CS07_Credits.FadeTo`: a step of 0.5 a second towards the wanted black.
const FADE_SPEED: f32 = 0.5;

fn approach(value: f32, target: f32, step: f32) -> f32 {
    if value > target {
        (value - step).max(target)
    } else {
        (value + step).min(target)
    }
}

fn cube_in(t: f32) -> f32 {
    let t = f64::from(t);
    (t * t * t) as f32
}

fn quad_out(t: f32) -> f32 {
    1.0 - (1.0 - t) * (1.0 - t)
}

/// `Math.Sign`, which unlike `f32::signum` has a zero.
fn sign(value: f32) -> f32 {
    if value > 0.0 {
        1.0
    } else if value < 0.0 {
        -1.0
    } else {
        0.0
    }
}

fn lerp(from: Vec2, to: Vec2, amount: f32) -> Vec2 {
    from + (to - from) * amount
}

fn lerp_point(from: Point, to: Point, amount: f32) -> Point {
    Point {
        x: from.x + (to.x - from.x) * amount,
        y: from.y + (to.y - from.y) * amount,
    }
}

/// Where a map entity stands in the world, in pixels.
fn world_of(level: &Level, position: maps::Point) -> Vec2 {
    let bounds = level.map.rooms[level.room].bounds;
    vec2(
        bounds.x as f32 + position.x,
        bounds.y as f32 + position.y,
    )
}

/// The world position of the first `creditsTrigger` of this room whose event
/// is `event`, as `FindAll<CreditsTrigger>` does for the resort and the
/// clouds.
fn trigger_at(level: &Level, event: &str) -> Option<Vec2> {
    let room = &level.map.rooms[level.room];
    room.triggers
        .iter()
        .find(|trigger| {
            trigger.name == "creditsTrigger"
                && trigger.attributes.text("event").as_deref() == Some(event)
        })
        .map(|trigger| world_of(level, trigger.position))
}

/// `Player.CameraTarget`: the player's middle, minus half a view, plus the
/// level's camera offset. Unlike the room's own following, it is not clamped
/// to the room.
fn player_camera_target(level: &Level) -> Point {
    let at = level.player.place();
    let mut target = Point {
        x: at.x - VIEW.0 as f32 / 2.0,
        y: at.y - VIEW.1 as f32 / 2.0,
    };
    target.x += level.camera_offset.x;
    target.y += level.camera_offset.y;
    let speed = level.player.speed;
    match level.player.state() {
        State::Fly => {
            target.x += 0.2 * speed.x;
            target.y += 0.2 * speed.y;
        }
        State::RedDash => {
            target.x += 48.0 * sign(speed.x);
            target.y += 48.0 * sign(speed.y);
        }
        State::SummitLaunch => target.y -= 64.0,
        _ => {}
    }
    target
}

/// One entry of `Player.ChaserStates`, which Badeline follows.
#[derive(Clone, Debug)]
struct ChaseState {
    time: f32,
    position: Vec2,
    animation: String,
    facing: Facing,
    on_ground: bool,
}

/// `BadelineDummy`, as much of her as the credits move and draw.
#[derive(Clone, Debug)]
struct Badeline {
    position: Vec2,
    floatness: f32,
    scale_x: f32,
    animation: String,
    visible: bool,
}

impl Badeline {
    fn new(position: Vec2) -> Badeline {
        Badeline {
            position,
            floatness: 4.0,
            scale_x: -1.0,
            animation: "fallSlow".to_owned(),
            visible: true,
        }
    }
}

/// `BadelineDummy.FloatTo`.
#[derive(Clone, Copy, Debug)]
struct FloatTo {
    target: Vec2,
    speed: f32,
    turn_at_end: Option<f32>,
}

/// `CS07_Credits.BadelineAround`: one of the circles that Badeline makes.
#[derive(Clone, Debug)]
struct Around {
    /// Whether it is the Badeline that stays, or a copy that vanishes.
    stays: bool,
    around: Vec2,
    angle: f32,
    dist: f32,
    p: f32,
    position: Vec2,
    scale_x: f32,
    animation: String,
    visible: bool,
}

/// The Oshiro that sweeps in the resort.
#[derive(Clone, Debug)]
struct Oshiro {
    position: Vec2,
    target: Vec2,
    speed: f32,
    moving: bool,
    animation: String,
}

/// The bird that lands on Oshiro's shoulder.
#[derive(Clone, Debug)]
struct Bird {
    position: Vec2,
    animation: String,
    visible: bool,
    facing: f32,
}

/// `CS07_Credits.CameraTo` with `Ease.Linear`.
#[derive(Clone, Copy, Debug)]
struct CameraMove {
    from: Point,
    to: Point,
    progress: f32,
    duration: f32,
}

/// What `NextLevel` waits for at the end of a frame.
#[derive(Clone)]
struct RoomSwitch {
    name: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EventKind {
    WaitJumpDash,
    WaitJumpDoubleDash,
    ClimbDown,
    Wait,
}

/// `CS07_Credits.DoEvent`'s running coroutine.
#[derive(Clone, Debug)]
struct EventRun {
    kind: EventKind,
    dash_direction: Option<Vec2>,
    step: u8,
    wait: f32,
    p: f32,
    from: Vec2,
}

impl EventRun {
    fn dash(&mut self, level: &mut Level, direction: Vec2) {
        self.dash_direction = Some(direction);
        level
            .player
            .start_scripted_dash(&mut level.place, &mut level.input, direction);
    }
}

/// Where the main routine stands. Each phase mirrors the next statement of
/// `CS07_Credits.Routine`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Begin,
    CreateRoll,
    SummitSetup,
    SummitAfterFade,
    SummitAfterWait,
    SummitAfter,
    DashesSetup,
    DashesAfterFade,
    DashesAfterWait,
    DashesAfter,
    WalkingSetup,
    WalkingA,
    WalkingB,
    WalkingC,
    WalkingD,
    WalkingE,
    WalkingF,
    WalkingAfterFade,
    WalkingAfterWait,
    WalkingAfter,
    TreeSetup,
    TreeA,
    TreeB,
    TreeC,
    TreeD,
    TreeE,
    TreeAfterFade,
    TreeAfterWait,
    CloudsSetup,
    CloudsAdd,
    CloudsLoop,
    CloudsAfterFade,
    CloudsAfterWait,
    ResortSetup,
    ResortA,
    ResortB,
    ResortC,
    ResortBird,
    ResortD,
    ResortE,
    ResortF,
    ResortG,
    ResortH,
    ResortAfterFade,
    ResortAfterWait,
    WallSetup,
    WallWait,
    WallAfter,
    WallApproach,
    WallExit,
    WallAfterFade,
    WallAfterWait,
    PaySetup,
    PayA,
    PayB,
    PayC,
    PayD,
    PayE,
    PayE2,
    PayG,
    PayH,
    PayI,
    PayJ,
    PayAfterFade,
    PayAfterWait,
    CitySetup,
    CityAfterFade,
    CityAfterWait,
    CityAfterDone,
    PrologueSetup,
    PrologueAfterFade,
    BottomWait,
    FadeWait,
    WaitPlayer,
}

/// `CS07_Credits`, owned by the level it runs in.
#[derive(Clone)]
pub(crate) struct Credits {
    roll: SummitRoll,
    /// Whether the roll exists yet: `credits` is made after the first 0.5 s.
    roll_started: bool,
    phase: Phase,
    /// The next phase after [`Phase::FadeWait`] or [`Phase::WaitPlayer`].
    after: Phase,
    wait: f32,
    /// Bare `yield return null`s still to consume, as after `NextLevel`.
    yields: u32,
    /// Set by a `creditsTrigger`.
    event: Option<String>,
    event_run: Option<EventRun>,
    /// The parallel `WaitForPlayer` of the wallslide room.
    parallel_wait: bool,
    fade: f32,
    fade_target: f32,
    /// `fillbg.Color`, black at this opacity.
    fill_alpha: f32,
    /// The final `FadeWipe(wipeIn: false)` over the roll, from 0 to 1.
    end_wipe: Option<crate::sides::Wipe>,
    /// Whether the cutscene was skipped: the skip wipe runs, then the end.
    skipping: bool,
    /// Whether the ending fade or skip is running.
    ending: bool,
    /// Whether the cutscene has ended and the host may enter the Epilogue.
    done: bool,
    was_dash_assist_on: bool,
    switch: Option<RoomSwitch>,
    camera_move: Option<CameraMove>,
    /// Whether `player` is the room's player, from `SetupLevel` until
    /// `NextLevel` removes them.
    attached: bool,
    auto_walk: bool,
    auto_update_camera: bool,
    badeline: Option<Badeline>,
    badeline_auto_float: bool,
    badeline_auto_walk: bool,
    badeline_walk_approach: f32,
    badeline_walk_from: Vec2,
    walk_offset: f32,
    approach_walking: bool,
    float_to: Option<FloatTo>,
    arounds: Vec<Around>,
    /// The second player of the clouds, with Badeline's sprite.
    other: Option<Player>,
    /// `CS07_Credits`' `p` of the clouds loop.
    p: f32,
    player_high_jump: f32,
    baddy_high_jump: f32,
    oshiro: Option<Oshiro>,
    bird: Option<Bird>,
    petals: bool,
    history: Vec<ChaseState>,
}

impl Credits {
    /// `CS07_Credits`' constructor: save the dash assist and turn it off.
    pub(crate) fn new(save: &mut SaveData, art: Rc<MenuArt>, content: &Content) -> Credits {
        let was_dash_assist_on = save.assists.dash_assist;
        save.assists.dash_assist = false;
        let english = art.credits_english(content);
        Credits {
            roll: SummitRoll::new(art, english),
            roll_started: false,
            phase: Phase::Begin,
            after: Phase::Begin,
            wait: 0.0,
            yields: 0,
            event: None,
            event_run: None,
            parallel_wait: false,
            fade: 1.0,
            fade_target: 1.0,
            fill_alpha: 0.0,
            end_wipe: None,
            skipping: false,
            ending: false,
            done: false,
            was_dash_assist_on,
            switch: None,
            camera_move: None,
            attached: false,
            auto_walk: false,
            auto_update_camera: false,
            badeline: None,
            badeline_auto_float: false,
            badeline_auto_walk: false,
            badeline_walk_approach: 0.0,
            badeline_walk_from: Vec2::ZERO,
            walk_offset: 0.0,
            approach_walking: false,
            float_to: None,
            arounds: Vec::new(),
            other: None,
            p: 0.0,
            player_high_jump: 0.0,
            baddy_high_jump: 0.0,
            oshiro: None,
            bird: None,
            petals: false,
            history: Vec::new(),
        }
    }

    pub(crate) fn done(&self) -> bool {
        self.done
    }

    /// The pause may open while the cutscene is running and no skip or room
    /// switch is under way, as `Level.CanPause` requires.
    pub(crate) fn can_pause(&self) -> bool {
        !self.skipping && !self.done && !self.ending && self.switch.is_none()
    }

    #[cfg(test)]
    pub(crate) fn skipping(&self) -> bool {
        self.skipping
    }

    /// A `creditsTrigger` was entered: `CS07_Credits.Instance.Event = Event`.
    pub(crate) fn cue(&mut self, event: String) {
        self.event = Some(event);
    }

    /// `Level.SkipCutscene`: fade to black for a quarter of a second, then
    /// `OnEnd`. Returns false if there is nothing to skip.
    pub(crate) fn skip(&mut self) -> bool {
        if self.done || self.skipping {
            return false;
        }
        self.skipping = true;
        self.ending = true;
        true
    }

    pub(crate) fn was_dash_assist_on(&self) -> bool {
        self.was_dash_assist_on
    }

    pub(crate) fn fade(&self) -> f32 {
        self.fade
    }

    pub(crate) fn fill_alpha(&self) -> f32 {
        self.fill_alpha
    }

    pub(crate) fn end_wipe(&self) -> f32 {
        self.end_wipe.map_or(0.0, |wipe| wipe.progress)
    }

    /// The roll, for the host's overlay and for controls that check its order.
    pub(crate) fn roll(&self) -> &SummitRoll {
        &self.roll
    }

    // -----------------------------------------------------------------------
    // Per-tick entry points
    // -----------------------------------------------------------------------

    /// Before the player's turn: the cutscene's own `Update` (auto-walk,
    /// Badeline, speed clamp), the roll, then the coroutines.
    pub(crate) fn before_player(&mut self, level: &mut Level) {
        self.advance_fade();
        if self.ending {
            self.advance_end(level);
            return;
        }
        if self.done {
            return;
        }
        if self.attached {
            self.update_player_rules(level);
        }
        if self.roll_started {
            self.roll.update(!self.done);
        }
        self.tick_script(level);
    }

    /// After the player and the rest of the level: the second player, the
    /// camera's `PostUpdate`, the end-of-frame room switch and the chase
    /// history.
    pub(crate) fn after_player(&mut self, level: &mut Level) {
        if let Some(other) = &mut self.other {
            other.update(&mut level.place, &mut PlayerInput::default());
            let _ = other.take_events();
        }
        self.bounce_other_on_clouds(level);
        if self.attached && self.auto_update_camera {
            let from = level.camera;
            let mut target = player_camera_target(level);
            if !level.player.touches_ground(&level.place) {
                target.y = (level.camera.y * 2.0 + target.y) / 3.0;
            }
            let follow = 1.0 - 0.01_f32.powf(DELTA);
            level.camera.x = from.x + (target.x - from.x) * follow;
            level.camera.y = from.y + (target.y - from.y) * follow;
            level.camera.x = target.x.trunc();
        }
        if let Some(mut moving) = self.camera_move.take() {
            if moving.progress < 1.0 {
                level.camera = lerp_point(moving.from, moving.to, moving.progress);
                moving.progress += DELTA / moving.duration;
                self.camera_move = Some(moving);
            } else {
                level.camera = moving.to;
            }
        }
        if let Some(switch) = self.switch.take() {
            level.go_on_in(switch.name, Arrival::Other, false);
        }
        if self.attached {
            self.record_chase(level);
        }
    }

    fn advance_fade(&mut self) {
        if self.fade != self.fade_target {
            self.fade = approach(self.fade, self.fade_target, DELTA * FADE_SPEED);
        }
    }

    fn advance_end(&mut self, level: &mut Level) {
        // The skip coroutine creates its wipe on its first update.
        match &mut self.end_wipe {
            None => self.end_wipe = Some(crate::sides::Wipe::new(false, 0.25)),
            Some(wipe) => {
                if wipe.update() {
                    self.finish(level);
                }
            }
        }
    }

    /// `CS07_Credits.OnEnd`: restore the dash assist, unmute gameplay sounds,
    /// and let the host enter the Epilogue. The save is not written here.
    fn finish(&mut self, level: &mut Level) {
        if self.done {
            return;
        }
        self.done = true;
        level.save.assists.dash_assist = self.was_dash_assist_on;
        level.with_music(|_, audio, _| audio.mute_bus("bus:/gameplay_sfx", false));
        level.exit = Some(Exit::Completed);
    }

    /// `CS07_Credits.Update`'s movement rules, before the player's update.
    fn update_player_rules(&mut self, level: &mut Level) {
        if self.auto_walk {
            if level.player.touches_ground(&level.place) {
                level.player.speed.x = -44.8;
                let wall = level.player.collides_solid_at(&level.place, (-20, 0));
                let noground = !level.player.collides_solid_at(&level.place, (-8, 1))
                    && !level.player.collides_solid_at(&level.place, (-8, 32));
                if wall || noground {
                    level.player.jump_now();
                    level.player
                        .set_auto_jump(if wall { 0.6 } else { 2.0 });
                }
            } else {
                level.player.speed.x = -64.0;
            }
        }
        if self.badeline_auto_float {
            let target = level.player.place() + vec2(16.0, -16.0);
            let factor = 1.0 - 0.01_f32.powf(DELTA);
            if let Some(badeline) = &mut self.badeline {
                let from = badeline.position;
                badeline.position = from + (target - from) * factor;
                badeline.scale_x = -1.0;
            }
        }
        if self.badeline_auto_walk && self.badeline.is_some() {
            let delay = 0.35 + self.walk_offset.sin() * 0.1;
            let now = level.now;
            let chase = self.chase_state(now, delay).cloned();
            let (position, on_ground, animation, facing) = match chase {
                Some(state) => (
                    state.position,
                    state.on_ground,
                    state.animation,
                    state.facing.sign() as f32,
                ),
                None => (Vec2::ZERO, false, String::new(), 0.0),
            };
            if on_ground {
                self.walk_offset += DELTA;
            }
            let approach_by = self.badeline_walk_approach;
            let from = self.badeline_walk_from;
            if let Some(badeline) = &mut self.badeline {
                if approach_by >= 1.0 {
                    badeline.position = position;
                    if !animation.is_empty() {
                        badeline.animation = animation;
                    }
                    badeline.scale_x = facing;
                } else {
                    badeline.position = lerp(from, position, approach_by);
                }
            }
        }
        if self.approach_walking {
            if let Some(badeline) = &mut self.badeline {
                badeline.floatness = approach(badeline.floatness, 0.0, DELTA * 8.0);
            }
            self.badeline_walk_approach =
                approach(self.badeline_walk_approach, 1.0, DELTA * 0.6);
            if self.badeline_walk_approach >= 1.0 {
                self.approach_walking = false;
            }
        }
        if let Some(mut float) = self.float_to.take() {
            let mut done = false;
            if let Some(badeline) = &mut self.badeline {
                if badeline.position != float.target {
                    float.speed = approach(float.speed, 120.0, 240.0 * DELTA);
                    let way = float.target - badeline.position;
                    let distance = way.length();
                    let step = float.speed * DELTA;
                    if distance <= step {
                        badeline.position = float.target;
                    } else {
                        badeline.position = badeline.position + way * (step / distance);
                    }
                    badeline.floatness = approach(badeline.floatness, 4.0, DELTA * 8.0);
                } else if badeline.floatness != 2.0 {
                    badeline.floatness = approach(badeline.floatness, 2.0, DELTA * 8.0);
                } else {
                    done = true;
                    if let Some(turn) = float.turn_at_end {
                        badeline.scale_x = turn;
                    }
                }
            } else {
                done = true;
            }
            if !done {
                self.float_to = Some(float);
            }
        }
        if !self.arounds.is_empty() {
            let player = level.player.place();
            let mut finished = Vec::new();
            for (index, around) in self.arounds.iter_mut().enumerate() {
                if around.p < 1.0 {
                    let a = around.p * 2.0;
                    let yoyo = if around.p <= 0.5 {
                        around.p * 2.0
                    } else {
                        1.0 - (around.p - 0.5) * 2.0
                    };
                    let radius = around.dist
                        + yoyo * 16.0
                        + (around.p * std::f32::consts::TAU * 4.0).sin() * 5.0;
                    let angle = around.angle - a * std::f32::consts::TAU;
                    around.position = around.around
                        + vec2(angle.cos() * radius, angle.sin() * radius);
                    around.scale_x = sign(around.around.x - around.position.x);
                    if around.stays {
                        let side = sign(around.position.x - player.x);
                        if side != 0.0 {
                            level.face_player(if side < 0.0 {
                                Facing::Left
                            } else {
                                Facing::Right
                            });
                        }
                    }
                    around.p += DELTA / 3.0;
                } else {
                    if around.stays {
                        around.animation = "laugh".to_owned();
                        if let Some(badeline) = &mut self.badeline {
                            badeline.animation = around.animation.clone();
                        }
                    } else {
                        around.visible = false;
                    }
                    finished.push(index);
                }
            }
            for index in finished.into_iter().rev() {
                self.arounds.remove(index);
            }
        }
        if let Some(oshiro) = &mut self.oshiro {
            if oshiro.moving {
                let way = oshiro.target - oshiro.position;
                let distance = way.length();
                let step = oshiro.speed * DELTA;
                if distance <= step {
                    oshiro.position = oshiro.target;
                    oshiro.moving = false;
                } else {
                    oshiro.position = oshiro.position + way * (step / distance);
                }
            }
        }
        if level.player.speed.x.abs() > 90.0 {
            let target = 90.0 * sign(level.player.speed.x);
            level.player.speed.x = approach(level.player.speed.x, target, 1000.0 * DELTA);
        }
    }

    /// Keeps the second player of the clouds bouncing off the cloud underfoot.
    fn bounce_other_on_clouds(&mut self, level: &Level) {
        let Some(other) = &mut self.other else {
            return;
        };
        if !other.on_ground() || other.speed.y != 0.0 {
            return;
        }
        let feet = other.hitbox();
        let touching = level
            .place
            .solids
            .platforms()
            .iter()
            .any(|platform| {
                platform.collidable
                    && platform.rect.y >= feet.y + feet.height
                    && platform.rect.y <= feet.y + feet.height + 4
                    && platform.rect.x < feet.x + feet.width
                    && feet.x < platform.rect.right()
            });
        if touching {
            other.speed.y = -200.0;
        }
    }

    fn record_chase(&mut self, level: &Level) {
        while self
            .history
            .first()
            .is_some_and(|state| level.now - state.time > 4.0)
        {
            self.history.remove(0);
        }
        self.history.push(ChaseState {
            time: level.now,
            position: level.player.place(),
            animation: level.player_visual.current_animation_id().to_owned(),
            facing: level.player.facing,
            on_ground: level.player.on_ground(),
        });
    }

    /// `Player.GetChasePosition`.
    fn chase_state(&self, scene_time: f32, time_ago: f32) -> Option<&ChaseState> {
        let mut too_long_ago = false;
        for state in &self.history {
            let time = scene_time - state.time;
            if time <= time_ago {
                if too_long_ago || time_ago - time < 0.02 {
                    return Some(state);
                }
                return None;
            }
            too_long_ago = true;
        }
        None
    }

    // -----------------------------------------------------------------------
    // The routine
    // -----------------------------------------------------------------------

    fn tick_script(&mut self, level: &mut Level) {
        self.poll_event(level);
        if self.parallel_wait && self.event_run.is_none() {
            if let Some(event) = self.event.take() {
                self.start_event(&event);
            } else if level.player.place().x <= self.bounds_left(level) + 160.0 {
                self.parallel_wait = false;
            }
        }
        loop {
            if self.yielding() {
                return;
            }
            if self.wait > 0.0 {
                self.wait -= DELTA;
                if self.wait > 0.0 {
                    return;
                }
                self.wait = 0.0;
            }
            match self.phase {
                Phase::Begin => {
                    // Level.Background.Backdrops.Add(fillbg); Level.Completed
                    // = true; remove the HUD displays; yield null; wipe cancel.
                    self.fill_alpha = 0.0;
                    level.timer.completed = true;
                    level.wipe = None;
                    level.transition = None;
                    level.fade_in = None;
                    level.fade_out = None;
                    level.closing = None;
                    self.wait = 0.5;
                    self.phase = Phase::CreateRoll;
                    return;
                }
                Phase::CreateRoll => {
                    // `new Credits(alignment, 0.6f, haveTitle: false,
                    // havePolaroids: true); credits.AllowInput = false;`
                    // The roll was laid out in the constructor. Wait 3 s on
                    // the black screen before the first room fades in.
                    self.roll_started = true;
                    self.wait = 3.0;
                    self.phase = Phase::SummitSetup;
                    return;
                }
                Phase::SummitSetup => {
                    self.setup_level(level);
                    self.fade_target = 0.0;
                    self.after = Phase::SummitAfterFade;
                    self.phase = Phase::WaitPlayer;
                    continue;
                }
                Phase::SummitAfterFade => {
                    self.fade_to_one(Phase::SummitAfterWait);
                    self.phase = Phase::FadeWait;
                    return;
                }
                Phase::SummitAfterWait => {
                    self.wait = 1.0;
                    self.phase = Phase::SummitAfter;
                    return;
                }
                Phase::WaitPlayer => {
                    if self.event_run.is_some() {
                        return;
                    }
                    if let Some(event) = self.event.take() {
                        self.start_event(&event);
                        return;
                    }
                    if level.player.place().x > self.bounds_left(level) + 160.0 {
                        return;
                    }
                    self.phase = self.after;
                    continue;
                }
                Phase::FadeWait => {
                    if self.fade == self.fade_target {
                        self.phase = self.after;
                        continue;
                    }
                    return;
                }
                Phase::SummitAfter => {
                    self.set_bg_fade(0.1);
                    self.next_level("credits-dashes");
                    self.yield_switch();
                    self.phase = Phase::DashesSetup;
                    return;
                }
                Phase::DashesSetup => {
                    self.setup_level(level);
                    self.fade_target = 0.0;
                    self.after = Phase::DashesAfterFade;
                    self.phase = Phase::WaitPlayer;
                    continue;
                }
                Phase::DashesAfterFade => {
                    self.fade_to_one(Phase::DashesAfterWait);
                    self.phase = Phase::FadeWait;
                    return;
                }
                Phase::DashesAfterWait => {
                    self.wait = 1.0;
                    self.phase = Phase::DashesAfter;
                    return;
                }
                Phase::DashesAfter => {
                    self.set_bg_fade(0.2);
                    self.next_level("credits-walking");
                    self.yield_switch();
                    self.phase = Phase::WalkingSetup;
                    return;
                }
                Phase::WalkingSetup => {
                    self.setup_level(level);
                    self.fade_target = 0.0;
                    self.wait = 5.8;
                    self.phase = Phase::WalkingA;
                    return;
                }
                Phase::WalkingA => {
                    self.badeline_auto_float = false;
                    self.wait = 0.5;
                    self.phase = Phase::WalkingB;
                    return;
                }
                Phase::WalkingB => {
                    if let Some(badeline) = &mut self.badeline {
                        badeline.scale_x = 1.0;
                    }
                    self.wait = 0.5;
                    self.phase = Phase::WalkingC;
                    return;
                }
                Phase::WalkingC => {
                    self.auto_walk = false;
                    level.player.speed = Vec2::ZERO;
                    level.face_player(Facing::Right);
                    self.wait = 1.5;
                    self.phase = Phase::WalkingD;
                    return;
                }
                Phase::WalkingD => {
                    if let Some(badeline) = &mut self.badeline {
                        badeline.scale_x = -1.0;
                    }
                    self.wait = 1.0;
                    self.phase = Phase::WalkingE;
                    return;
                }
                Phase::WalkingE => {
                    if let Some(badeline) = &mut self.badeline {
                        badeline.scale_x = -1.0;
                        self.badeline_walk_from = badeline.position;
                    }
                    self.badeline_auto_walk = true;
                    self.approach_walking = true;
                    self.wait = 0.7;
                    self.phase = Phase::WalkingF;
                    return;
                }
                Phase::WalkingF => {
                    self.auto_walk = true;
                    level.face_player(Facing::Left);
                    self.after = Phase::WalkingAfterFade;
                    self.phase = Phase::WaitPlayer;
                    continue;
                }
                Phase::WalkingAfterFade => {
                    self.fade_to_one(Phase::WalkingAfterWait);
                    self.phase = Phase::FadeWait;
                    return;
                }
                Phase::WalkingAfterWait => {
                    self.wait = 1.0;
                    self.phase = Phase::WalkingAfter;
                    return;
                }
                Phase::WalkingAfter => {
                    self.set_bg_fade(0.3);
                    self.next_level("credits-tree");
                    self.yield_switch();
                    self.phase = Phase::TreeSetup;
                    return;
                }
                Phase::TreeSetup => {
                    self.setup_level(level);
                    self.petals = true;
                    self.auto_update_camera = false;
                    let camera = level.camera;
                    let to = Point {
                        x: camera.x - 220.0,
                        y: camera.y + 32.0,
                    };
                    level.camera.x -= 100.0;
                    self.badeline_walk_approach = 1.0;
                    self.badeline_auto_float = false;
                    self.badeline_auto_walk = true;
                    if let Some(badeline) = &mut self.badeline {
                        badeline.floatness = 0.0;
                    }
                    self.fade_target = 0.0;
                    self.camera_move = Some(CameraMove {
                        from: level.camera,
                        to,
                        progress: 0.0,
                        duration: 12.0,
                    });
                    self.wait = 3.5;
                    self.phase = Phase::TreeA;
                    return;
                }
                Phase::TreeA => {
                    if let Some(badeline) = &mut self.badeline {
                        badeline.animation = "idle".to_owned();
                    }
                    self.badeline_auto_walk = false;
                    self.wait = 0.25;
                    self.phase = Phase::TreeB;
                    return;
                }
                Phase::TreeB => {
                    self.auto_walk = false;
                    level.player.speed = Vec2::ZERO;
                    level.player.dummy_animation = Some("idle");
                    level.face_player(Facing::Right);
                    self.wait = 0.5;
                    self.phase = Phase::TreeC;
                    return;
                }
                Phase::TreeC => {
                    level.set_player_animation(Some("sitDown"));
                    self.wait = 4.0;
                    self.phase = Phase::TreeD;
                    return;
                }
                Phase::TreeD => {
                    if let Some(badeline) = &mut self.badeline {
                        badeline.animation = "laugh".to_owned();
                    }
                    self.wait = 1.75;
                    self.phase = Phase::TreeE;
                    return;
                }
                Phase::TreeE => {
                    self.fade_to_one(Phase::TreeAfterFade);
                    self.phase = Phase::FadeWait;
                    return;
                }
                Phase::TreeAfterFade => {
                    self.petals = false;
                    self.wait = 1.0;
                    self.phase = Phase::TreeAfterWait;
                    return;
                }
                Phase::TreeAfterWait => {
                    self.set_bg_fade(0.4);
                    self.next_level("credits-clouds");
                    self.yield_switch();
                    self.phase = Phase::CloudsSetup;
                    return;
                }
                Phase::CloudsSetup => {
                    self.setup_level(level);
                    self.auto_walk = false;
                    level.player.speed = Vec2::ZERO;
                    self.auto_update_camera = false;
                    if let Some(badeline) = &mut self.badeline {
                        badeline.visible = false;
                    }
                    let at = trigger_at(level, "BadelineOffset").unwrap_or_else(|| {
                        level.player.place() + vec2(88.0, -32.0)
                    });
                    let mut other = Player::new(
                        (at.x.round() as i32, at.y.round() as i32),
                        inventory(level.save.session()),
                    )
                    .with_assists(level.assists);
                    other.start_dummy(&mut level.place);
                    other.facing = Facing::Left;
                    self.other = Some(other);
                    self.yield_one();
                    self.phase = Phase::CloudsAdd;
                    return;
                }
                Phase::CloudsAdd => {
                    self.fade_target = 0.0;
                    level.camera.y -= 100.0;
                    let to = Point {
                        x: level.camera.x,
                        y: level.camera.y + 160.0,
                    };
                    self.camera_move = Some(CameraMove {
                        from: level.camera,
                        to,
                        progress: 0.0,
                        duration: 12.0,
                    });
                    self.p = 0.0;
                    self.player_high_jump = 0.0;
                    self.baddy_high_jump = 0.0;
                    self.phase = Phase::CloudsLoop;
                    return;
                }
                Phase::CloudsLoop => {
                    if self.p >= 10.0 {
                        self.fade_to_one(Phase::CloudsAfterFade);
                        self.phase = Phase::FadeWait;
                        continue;
                    }
                    let p = self.p;
                    let player_ground =
                        level.player.on_ground_within(&level.place, 4);
                    if ((p > 3.0 && p < 6.0) || p > 9.0)
                        && level.player.speed.y < 0.0
                        && player_ground
                    {
                        self.player_high_jump = 0.25;
                    }
                    let other_ground = self.other.as_ref().is_some_and(|other| {
                        other.speed.y < 0.0
                            && other.on_ground_within(&level.place, 4)
                    });
                    if p > 5.0 && p < 8.0 && other_ground {
                        self.baddy_high_jump = 0.25;
                    }
                    if self.player_high_jump > 0.0 {
                        self.player_high_jump -= DELTA;
                        level.player.speed.y = -200.0;
                    }
                    if self.baddy_high_jump > 0.0 {
                        self.baddy_high_jump -= DELTA;
                        if let Some(other) = &mut self.other {
                            other.speed.y = -200.0;
                        }
                    }
                    self.p += DELTA;
                    return;
                }
                Phase::CloudsAfterFade => {
                    self.wait = 1.0;
                    self.phase = Phase::CloudsAfterWait;
                    return;
                }
                Phase::CloudsAfterWait => {
                    self.set_bg_fade(0.5);
                    self.next_level("credits-resort");
                    self.yield_switch();
                    self.phase = Phase::ResortSetup;
                    return;
                }
                Phase::ResortSetup => {
                    self.setup_level(level);
                    self.fade_target = 0.0;
                    self.badeline_walk_approach = 1.0;
                    self.badeline_auto_float = false;
                    self.badeline_auto_walk = true;
                    if let Some(badeline) = &mut self.badeline {
                        badeline.floatness = 0.0;
                    }
                    let at = trigger_at(level, "Oshiro").unwrap_or_else(|| {
                        level.player.place() + vec2(-200.0, -80.0)
                    });
                    let position = at + vec2(0.0, 4.0);
                    self.oshiro = Some(Oshiro {
                        position,
                        target: position,
                        speed: 10.0,
                        moving: false,
                        animation: "sweeping".to_owned(),
                    });
                    self.wait = 4.8;
                    self.phase = Phase::ResortA;
                    return;
                }
                Phase::ResortA => {
                    if let Some(oshiro) = &mut self.oshiro {
                        oshiro.target = oshiro.position + vec2(116.0, 0.0);
                        oshiro.moving = true;
                    }
                    self.wait = 2.0;
                    self.phase = Phase::ResortB;
                    return;
                }
                Phase::ResortB => {
                    self.auto_update_camera = false;
                    let bounds = level.map.rooms[level.room].bounds;
                    let to = Point {
                        x: bounds.x as f32 + 64.0,
                        y: bounds.y as f32,
                    };
                    self.camera_move = Some(CameraMove {
                        from: level.camera,
                        to,
                        progress: 0.0,
                        duration: 2.0,
                    });
                    self.wait = 5.0;
                    self.phase = Phase::ResortC;
                    return;
                }
                Phase::ResortC => {
                    let from = self
                        .oshiro
                        .as_ref()
                        .map_or(Vec2::ZERO, |oshiro| oshiro.position + vec2(280.0, -160.0));
                    self.bird = Some(Bird {
                        position: from,
                        animation: "fall".to_owned(),
                        visible: true,
                        facing: -1.0,
                    });
                    self.baddy_high_jump = 0.0;
                    self.phase = Phase::ResortBird;
                    return;
                }
                Phase::ResortBird => {
                    let (start, to) = match (&self.oshiro, &self.bird) {
                        (Some(oshiro), Some(_)) => (
                            oshiro.position + vec2(280.0, -160.0),
                            oshiro.target + vec2(50.0, -12.0),
                        ),
                        _ => (Vec2::ZERO, Vec2::ZERO),
                    };
                    if self.baddy_high_jump < 1.0 {
                        let t = self.baddy_high_jump;
                        if let Some(bird) = &mut self.bird {
                            bird.position = start + (to - start) * quad_out(t);
                            if t > 0.5 {
                                bird.animation = "fly".to_owned();
                            }
                        }
                        self.baddy_high_jump += DELTA * 0.5;
                        return;
                    }
                    if let Some(bird) = &mut self.bird {
                        bird.position = to;
                        bird.animation = "idle".to_owned();
                    }
                    if let Some(oshiro) = &mut self.oshiro {
                        oshiro.moving = false;
                        oshiro.animation = "putBroomAway".to_owned();
                    }
                    self.wait = 0.5;
                    self.phase = Phase::ResortD;
                    return;
                }
                Phase::ResortD => {
                    if let Some(bird) = &mut self.bird {
                        bird.animation = "croak".to_owned();
                    }
                    self.wait = 0.6;
                    self.phase = Phase::ResortE;
                    return;
                }
                Phase::ResortE => {
                    if let Some(oshiro) = &mut self.oshiro {
                        oshiro.speed = 40.0;
                        oshiro.animation = "move".to_owned();
                        oshiro.target = oshiro.target + vec2(14.0, 0.0);
                        oshiro.moving = true;
                    }
                    self.phase = Phase::ResortF;
                    return;
                }
                Phase::ResortF => {
                    let moving = self.oshiro.as_ref().is_some_and(|oshiro| oshiro.moving);
                    if moving {
                        return;
                    }
                    self.wait = 2.0;
                    self.phase = Phase::ResortG;
                    return;
                }
                Phase::ResortG => {
                    if let Some(bird) = &mut self.bird {
                        bird.animation = "fly".to_owned();
                    }
                    self.wait = 0.75;
                    self.phase = Phase::ResortH;
                    return;
                }
                Phase::ResortH => {
                    if let Some(bird) = &mut self.bird {
                        bird.visible = false;
                    }
                    if let Some(badeline) = &mut self.badeline {
                        badeline.scale_x = -1.0;
                    }
                    self.fade_to_one(Phase::ResortAfterFade);
                    self.phase = Phase::FadeWait;
                    return;
                }
                Phase::ResortAfterFade => {
                    self.wait = 1.0;
                    self.phase = Phase::ResortAfterWait;
                    return;
                }
                Phase::ResortAfterWait => {
                    self.set_bg_fade(0.6);
                    self.next_level("credits-wallslide");
                    self.yield_switch();
                    self.phase = Phase::WallSetup;
                    return;
                }
                Phase::WallSetup => {
                    self.setup_level(level);
                    self.badeline_auto_float = false;
                    if let Some(badeline) = &mut self.badeline {
                        badeline.floatness = 0.0;
                        badeline.animation = "idle".to_owned();
                        badeline.scale_x = 1.0;
                        if let Some(at) = trigger_at(level, "BadelineOffset") {
                            badeline.position = at + vec2(8.0, 16.0);
                        }
                    }
                    self.fade_target = 0.0;
                    self.parallel_wait = true;
                    self.phase = Phase::WallWait;
                    return;
                }
                Phase::WallWait => {
                    let badeline_x = self
                        .badeline
                        .as_ref()
                        .map_or(level.player.place().x - 16.0, |badeline| badeline.position.x);
                    if level.player.place().x > badeline_x - 16.0 {
                        return;
                    }
                    if let Some(badeline) = &mut self.badeline {
                        badeline.scale_x = -1.0;
                    }
                    self.wait = 0.1;
                    self.phase = Phase::WallAfter;
                    return;
                }
                Phase::WallAfter => {
                    self.badeline_auto_walk = true;
                    if let Some(badeline) = &mut self.badeline {
                        self.badeline_walk_from = badeline.position;
                        badeline.animation = "walk".to_owned();
                    }
                    self.badeline_walk_approach = 0.0;
                    self.phase = Phase::WallApproach;
                    return;
                }
                Phase::WallApproach => {
                    self.badeline_walk_approach =
                        approach(self.badeline_walk_approach, 1.0, DELTA * 4.0);
                    if self.badeline_walk_approach != 1.0 {
                        return;
                    }
                    self.phase = Phase::WallExit;
                    continue;
                }
                Phase::WallExit => {
                    if level.player.place().x > self.bounds_left(level) + 160.0 {
                        return;
                    }
                    self.fade_to_one(Phase::WallAfterFade);
                    self.phase = Phase::FadeWait;
                    return;
                }
                Phase::WallAfterFade => {
                    self.wait = 1.0;
                    self.phase = Phase::WallAfterWait;
                    return;
                }
                Phase::WallAfterWait => {
                    self.set_bg_fade(0.7);
                    self.next_level("credits-payphone");
                    self.yield_switch();
                    self.phase = Phase::PaySetup;
                    return;
                }
                Phase::PaySetup => {
                    self.setup_level(level);
                    level.player.speed = Vec2::ZERO;
                    level.face_player(Facing::Left);
                    self.auto_walk = false;
                    self.badeline_auto_float = false;
                    self.auto_update_camera = false;
                    if let Some(badeline) = &mut self.badeline {
                        badeline.animation = "idle".to_owned();
                        badeline.floatness = 0.0;
                        badeline.position.y = level.player.place().y;
                        badeline.scale_x = 1.0;
                    }
                    level.camera.x += 100.0;
                    let from = level.camera;
                    let to = Point {
                        x: from.x - 200.0,
                        y: from.y,
                    };
                    self.camera_move = Some(CameraMove {
                        from,
                        to,
                        progress: 0.0,
                        duration: 14.0,
                    });
                    self.fade_target = 0.0;
                    self.wait = 1.5;
                    self.phase = Phase::PayA;
                    return;
                }
                Phase::PayA => {
                    if let Some(badeline) = &mut self.badeline {
                        badeline.scale_x = -1.0;
                    }
                    self.wait = 0.5;
                    self.phase = Phase::PayB;
                    return;
                }
                Phase::PayB => {
                    if let Some(badeline) = &self.badeline {
                        self.float_to = Some(FloatTo {
                            target: badeline.position + vec2(16.0, -12.0),
                            speed: 0.0,
                            turn_at_end: Some(-1.0),
                        });
                    }
                    self.wait = 0.5;
                    self.phase = Phase::PayC;
                    return;
                }
                Phase::PayC => {
                    level.face_player(Facing::Right);
                    self.wait = 1.5;
                    self.phase = Phase::PayD;
                    return;
                }
                Phase::PayD => {
                    self.push_around(level, true);
                    self.wait = 0.5;
                    self.phase = Phase::PayE;
                    return;
                }
                Phase::PayE => {
                    self.push_around(level, false);
                    self.wait = 0.5;
                    self.phase = Phase::PayE2;
                    return;
                }
                Phase::PayE2 => {
                    self.push_around(level, false);
                    self.wait = 3.0;
                    self.phase = Phase::PayG;
                    return;
                }
                Phase::PayG => {
                    if let Some(badeline) = &mut self.badeline {
                        badeline.animation = "laugh".to_owned();
                    }
                    self.wait = 0.5;
                    self.phase = Phase::PayH;
                    return;
                }
                Phase::PayH => {
                    level.face_player(Facing::Left);
                    self.wait = 0.5;
                    self.phase = Phase::PayI;
                    return;
                }
                Phase::PayI => {
                    level.set_player_animation(Some("sitDown"));
                    self.wait = 3.0;
                    self.phase = Phase::PayJ;
                    return;
                }
                Phase::PayJ => {
                    self.fade_to_one(Phase::PayAfterFade);
                    self.phase = Phase::FadeWait;
                    return;
                }
                Phase::PayAfterFade => {
                    self.wait = 1.0;
                    self.phase = Phase::PayAfterWait;
                    return;
                }
                Phase::PayAfterWait => {
                    self.set_bg_fade(0.8);
                    self.next_level("credits-city");
                    self.yield_switch();
                    self.phase = Phase::CitySetup;
                    return;
                }
                Phase::CitySetup => {
                    self.setup_level(level);
                    self.badeline_walk_approach = 1.0;
                    self.badeline_auto_float = false;
                    self.badeline_auto_walk = true;
                    if let Some(badeline) = &mut self.badeline {
                        badeline.floatness = 0.0;
                    }
                    self.fade_target = 0.0;
                    self.after = Phase::CityAfterFade;
                    self.phase = Phase::WaitPlayer;
                    continue;
                }
                Phase::CityAfterFade => {
                    self.fade_to_one(Phase::CityAfterWait);
                    self.phase = Phase::FadeWait;
                    return;
                }
                Phase::CityAfterWait => {
                    self.wait = 1.0;
                    self.phase = Phase::CityAfterDone;
                    return;
                }
                Phase::CityAfterDone => {
                    self.set_bg_fade(0.0);
                    self.next_level("credits-prologue");
                    self.yield_switch();
                    self.phase = Phase::PrologueSetup;
                    return;
                }
                Phase::PrologueSetup => {
                    self.setup_level(level);
                    self.badeline_walk_approach = 1.0;
                    self.badeline_auto_float = false;
                    self.badeline_auto_walk = true;
                    if let Some(badeline) = &mut self.badeline {
                        badeline.floatness = 0.0;
                    }
                    self.fade_target = 0.0;
                    self.after = Phase::PrologueAfterFade;
                    self.phase = Phase::WaitPlayer;
                    continue;
                }
                Phase::PrologueAfterFade => {
                    self.fade_to_one(Phase::BottomWait);
                    self.phase = Phase::FadeWait;
                    return;
                }
                Phase::BottomWait => {
                    if self.roll.bottom_timer() < 2.0 {
                        return;
                    }
                    // `new FadeWipe(Level, wipeIn: false, delegate {
                    // EndCutscene(Level); })`.
                    self.ending = true;
                    self.end_wipe = Some(crate::sides::Wipe::new(false, 0.5));
                    return;
                }
            }
        }
    }

    fn yielding(&mut self) -> bool {
        if self.yields > 0 {
            self.yields -= 1;
            return true;
        }
        false
    }

    fn yield_one(&mut self) {
        self.yields = 1;
    }

    fn yield_switch(&mut self) {
        // Two `yield return null`s after the switch at the end of the frame.
        self.yields = 2;
    }

    fn fade_to_one(&mut self, after: Phase) {
        self.fade_target = 1.0;
        self.after = after;
    }

    fn set_bg_fade(&mut self, alpha: f32) {
        self.fill_alpha = alpha;
    }

    fn next_level(&mut self, name: &'static str) {
        self.attached = false;
        self.auto_walk = false;
        self.switch = Some(RoomSwitch { name });
    }

    fn bounds_left(&self, level: &Level) -> f32 {
        level.map.rooms[level.room].bounds.x as f32
    }

    /// `CS07_Credits.SetupLevel`.
    fn setup_level(&mut self, level: &mut Level) {
        level.snap_color_grade(Some("credits"));
        let session_dashes = 1;
        level.save.session_mut().inventory.dashes = session_dashes;
        level.player.dashes = 1;
        level.player.start_dummy(&mut level.place);
        level.player.set_dummy_friction(false);
        level.player.set_dummy_maxspeed(false);
        level.player.dummy_animation = None;
        level.face_player(Facing::Left);
        self.auto_walk = true;
        self.auto_update_camera = true;
        level.camera_offset = Point {
            x: CAMERA_X,
            y: CAMERA_Y,
        };
        level.camera = player_camera_target(level);
        self.badeline = Some(Badeline::new(level.player.place() + vec2(16.0, -16.0)));
        self.badeline_auto_float = true;
        self.badeline_auto_walk = false;
        self.badeline_walk_approach = 0.0;
        self.badeline_walk_from = Vec2::ZERO;
        self.approach_walking = false;
        self.float_to = None;
        self.arounds.clear();
        self.other = None;
        self.oshiro = None;
        self.bird = None;
        self.petals = false;
        self.camera_move = None;
        self.parallel_wait = false;
        self.history.clear();
        self.attached = true;
    }

    // -----------------------------------------------------------------------
    // Events and their coroutines
    // -----------------------------------------------------------------------

    fn start_event(&mut self, event: &str) {
        let kind = match event {
            "WaitJumpDash" => EventKind::WaitJumpDash,
            "WaitJumpDoubleDash" => EventKind::WaitJumpDoubleDash,
            "ClimbDown" => EventKind::ClimbDown,
            "Wait" => EventKind::Wait,
            _ => return,
        };
        self.event_run = Some(EventRun {
            kind,
            dash_direction: None,
            step: 0,
            wait: 0.0,
            p: 0.0,
            from: Vec2::ZERO,
        });
    }

    fn poll_event(&mut self, level: &mut Level) {
        let Some(mut run) = self.event_run.take() else {
            return;
        };
        // CS07_Credits.Update holds the override through normal movement
        // after the dash. Without it the player brakes short of the ledge.
        if let Some(direction) = run.dash_direction {
            level.input.set_moves(direction.x as i32, direction.y as i32);
        }
        if run.wait > 0.0 {
            run.wait -= DELTA;
            if run.wait > 0.0 {
                self.event_run = Some(run);
                return;
            }
            run.wait = 0.0;
        }
        let mut done = false;
        match run.kind {
            EventKind::WaitJumpDash => match run.step {
                0 => {
                    self.auto_walk = false;
                    level.player.set_dummy_friction(true);
                    run.wait = 0.1;
                    run.step = 1;
                }
                1 => {
                    self.player_jump(level, -1);
                    run.wait = 0.2;
                    run.step = 2;
                }
                2 => {
                    run.dash(level, vec2(-1.0, -1.0));
                    run.wait = 0.6;
                    run.step = 3;
                }
                3 => {
                    level.player.start_dummy(&mut level.place);
                    self.auto_walk = true;
                    done = true;
                }
                _ => done = true,
            },
            EventKind::WaitJumpDoubleDash => match run.step {
                0 => {
                    self.auto_walk = false;
                    level.player.set_dummy_friction(true);
                    run.wait = 0.1;
                    run.step = 1;
                }
                1 => {
                    level.face_player(Facing::Right);
                    run.wait = 0.25;
                    run.step = 2;
                }
                2 => {
                    // BadelineCombine
                    if run.p == 0.0 && run.from == Vec2::ZERO {
                        run.from = self
                            .badeline
                            .as_ref()
                            .map_or(level.player.place(), |badeline| badeline.position);
                        self.badeline_auto_float = false;
                    }
                    if run.p < 1.0 {
                        let to = level.player.place();
                        let at = lerp(run.from, to, cube_in(run.p));
                        if let Some(badeline) = &mut self.badeline {
                            badeline.position = at;
                        }
                        run.p += DELTA / 0.25;
                        self.event_run = Some(run);
                        return;
                    }
                    if let Some(badeline) = &mut self.badeline {
                        badeline.visible = false;
                    }
                    run.step = 3;
                }
                3 => {
                    level.player.dashes = 2;
                    run.wait = 0.5;
                    run.step = 4;
                }
                4 => {
                    level.face_player(Facing::Left);
                    run.wait = 0.7;
                    run.step = 5;
                }
                5 => {
                    self.player_jump(level, -1);
                    run.wait = 0.4;
                    run.step = 6;
                }
                6 => {
                    run.dash(level, vec2(-1.0, -1.0));
                    run.wait = 0.6;
                    run.step = 7;
                }
                7 => {
                    run.dash(level, vec2(-1.0, 0.0));
                    run.wait = 0.6;
                    run.step = 8;
                }
                8 => {
                    if run.dash_direction.take().is_some() {
                        level.player.start_dummy(&mut level.place);
                        self.auto_walk = true;
                    }
                    if !level.player.touches_ground(&level.place) {
                        self.event_run = Some(run);
                        return;
                    }
                    self.auto_walk = false;
                    level.player.set_dummy_friction(true);
                    level.player.dashes = 2;
                    run.wait = 0.5;
                    run.step = 9;
                }
                9 => {
                    level.face_player(Facing::Right);
                    run.wait = 1.0;
                    run.step = 10;
                }
                10 => {
                    let at = level.player.place();
                    if let Some(badeline) = &mut self.badeline {
                        badeline.position = at;
                        badeline.visible = true;
                    }
                    self.badeline_auto_float = true;
                    level.player.dashes = 1;
                    run.wait = 0.8;
                    run.step = 11;
                }
                11 => {
                    level.face_player(Facing::Left);
                    self.auto_walk = true;
                    level.player.set_dummy_friction(false);
                    done = true;
                }
                _ => done = true,
            },
            EventKind::ClimbDown => match run.step {
                0 => {
                    self.auto_walk = false;
                    level.player.set_dummy_friction(true);
                    run.wait = 0.1;
                    run.step = 1;
                }
                1 => {
                    self.player_jump(level, -1);
                    run.wait = 0.4;
                    run.step = 2;
                }
                2 => {
                    if !level.player.collides_solid_at(&level.place, (-1, 0)) {
                        self.event_run = Some(run);
                        return;
                    }
                    level.set_player_animation(Some("wallslide"));
                    run.step = 3;
                }
                3 => {
                    if level.player.collides_solid_at(&level.place, (-1, 32)) {
                        level.player.speed.y = level.player.speed.y.min(40.0);
                        self.event_run = Some(run);
                        return;
                    }
                    self.player_jump(level, 1);
                    run.wait = 0.4;
                    run.step = 4;
                }
                4 => {
                    if !level.player.collides_solid_at(&level.place, (1, 0)) {
                        self.event_run = Some(run);
                        return;
                    }
                    level.set_player_animation(Some("wallslide"));
                    run.step = 5;
                }
                5 => {
                    if !level.player.collides_solid_at(&level.place, (0, 32)) {
                        level.player.speed.y = level.player.speed.y.min(40.0);
                        self.event_run = Some(run);
                        return;
                    }
                    self.player_jump(level, -1);
                    run.wait = 0.4;
                    run.step = 6;
                }
                6 => {
                    self.auto_walk = true;
                    done = true;
                }
                _ => done = true,
            },
            EventKind::Wait => match run.step {
                0 => {
                    if let Some(badeline) = &mut self.badeline {
                        badeline.animation = "idle".to_owned();
                    }
                    self.badeline_auto_walk = false;
                    self.auto_walk = false;
                    level.player.set_dummy_friction(true);
                    run.wait = 0.1;
                    run.step = 1;
                }
                1 => {
                    level.player.speed = Vec2::ZERO;
                    level.player.dummy_animation = Some("idle");
                    run.wait = 0.5;
                    run.step = 2;
                }
                2 => {
                    level.set_player_animation(Some("lookUp"));
                    run.wait = 2.0;
                    run.step = 3;
                }
                3 => {
                    run.wait = 0.1;
                    run.step = 4;
                }
                4 => {
                    level.set_player_animation(Some("idle"));
                    run.wait = 1.0;
                    run.step = 5;
                }
                5 => {
                    self.auto_walk = true;
                    level.player.set_dummy_friction(false);
                    level.player.dummy_animation = None;
                    self.badeline_auto_walk = true;
                    self.badeline_walk_approach = 0.0;
                    if let Some(badeline) = &mut self.badeline {
                        self.badeline_walk_from = badeline.position;
                        badeline.animation = "walk".to_owned();
                    }
                    run.step = 6;
                }
                6 => {
                    self.badeline_walk_approach += DELTA * 4.0;
                    if self.badeline_walk_approach < 1.0 {
                        self.event_run = Some(run);
                        return;
                    }
                    self.badeline_walk_approach = 1.0;
                    done = true;
                }
                _ => done = true,
            },
        }
        if !done {
            self.event_run = Some(run);
        }
    }

    fn push_around(&mut self, level: &Level, stays: bool) {
        let around = vec2(level.player.center().x, level.player.center().y);
        let start = self
            .badeline
            .as_ref()
            .map_or(around, |badeline| badeline.position);
        let angle = (start.y - around.y).atan2(start.x - around.x);
        let dist = (start - around).length();
        self.arounds.push(Around {
            stays,
            around,
            angle,
            dist,
            p: 0.0,
            position: start,
            scale_x: -1.0,
            animation: "fallSlow".to_owned(),
            visible: true,
        });
    }

    fn player_jump(&mut self, level: &mut Level, direction: i32) {
        let facing = if direction < 0 {
            Facing::Left
        } else {
            Facing::Right
        };
        level.face_player(facing);
        level.player.set_dummy_friction(false);
        level.player.dummy_animation = None;
        level.player.speed.x = direction as f32 * 120.0;
        level.player.jump_now();
        level.player.set_auto_jump(2.0);
    }

    // -----------------------------------------------------------------------
    // Drawing
    // -----------------------------------------------------------------------

    /// The cutscene's own actors, drawn with the world, behind the roll.
    pub(crate) fn draw_world(
        &self,
        frame: &mut Frame,
        atlas: &Atlas,
        textures: &[Image],
        view: (i32, i32),
        clock: usize,
    ) {
        if let Some(badeline) = &self.badeline {
            if badeline.visible {
                let (path, index) =
                    clip_image(atlas, "characters/badeline/", &badeline.animation, clock);
                draw_actor(
                    frame,
                    atlas,
                    textures,
                    view,
                    &path,
                    index,
                    badeline.position,
                    badeline.scale_x,
                    1.0,
                );
            }
        }
        for around in &self.arounds {
            if around.visible {
                let (path, index) =
                    clip_image(atlas, "characters/badeline/", &around.animation, clock);
                draw_actor(
                    frame,
                    atlas,
                    textures,
                    view,
                    &path,
                    index,
                    around.position,
                    around.scale_x,
                    1.0,
                );
            }
        }
        if let Some(other) = &self.other {
            let at = other.place();
            let (path, index) =
                clip_image(atlas, "characters/badeline/", "fallSlow", clock);
            draw_actor(
                frame,
                atlas,
                textures,
                view,
                &path,
                index,
                at,
                other.facing.sign() as f32,
                1.0,
            );
        }
        if let Some(oshiro) = &self.oshiro {
            let index = match oshiro.animation.as_str() {
                "move" => 32 + (clock / 5) % 4,
                "putBroomAway" => 32,
                _ => 32,
            };
            if let Some(sprite) = atlas.frame("characters/oshiro/oshiro", index) {
                draw_sprite_at(
                    frame,
                    textures,
                    view,
                    sprite,
                    oshiro.position,
                    (sprite.width as f32 / 2.0, sprite.height as f32),
                    -1.0,
                    1.0,
                );
            }
        }
        if let Some(bird) = &self.bird {
            if bird.visible {
                let frame_index = if bird.animation == "croak" {
                    (clock / 5) % 14
                } else {
                    0
                };
                if let Some(sprite) = atlas.frame("characters/bird/crow", frame_index) {
                    draw_sprite_at(
                        frame,
                        textures,
                        view,
                        sprite,
                        bird.position,
                        (sprite.width as f32 / 2.0, sprite.height as f32),
                        bird.facing,
                        1.0,
                    );
                }
            }
        }
    }

    /// Of Badeline, her copies, the second player, and the bird, which is dark
    /// until it nears.
    pub(super) fn lights(&self) -> impl Iterator<Item = lighting::Light> + '_ {
        let badeline = self.badeline.iter().filter(|her| her.visible);
        let copies = self.arounds.iter().filter(|copy| copy.visible);
        let hers = badeline.map(|her| her.position).chain(copies.map(|copy| copy.position));
        let hers = hers.map(|at| {
            let (at, color) = ((at.x, at.y - 8.0), lighting::PALE_VIOLET_RED);
            lighting::Light::new(at, color, 1.0, (20.0, 60.0))
        });
        let bird = self.bird.iter().filter(|bird| bird.visible && bird.animation != "fall");
        let bird = bird.map(|bird| lighting::Light::bird((bird.position.x, bird.position.y)));
        // The second player has a player's light.
        let other = self.other.iter().map(|other| {
            let at = other.place();
            lighting::Light::new((at.x, at.y - 8.0), lighting::WHITE, 1.0, (32.0, 64.0))
        });
        hers.chain(bird).chain(other)
    }
}

/// Draws one animation frame of an actor at its feet, centred horizontally.
#[allow(clippy::too_many_arguments)]
fn draw_actor(
    frame: &mut Frame,
    atlas: &Atlas,
    textures: &[Image],
    view: (i32, i32),
    path: &str,
    index: usize,
    at: Vec2,
    scale_x: f32,
    alpha: f32,
) {
    let Some(sprite) = atlas.frame(path, index) else {
        return;
    };
    draw_sprite_at(
        frame,
        textures,
        view,
        sprite,
        at,
        (sprite.width as f32 / 2.0, sprite.height as f32),
        scale_x,
        alpha,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_sprite_at(
    frame: &mut Frame,
    textures: &[Image],
    view: (i32, i32),
    sprite: &Sprite,
    at: Vec2,
    origin: (f32, f32),
    scale_x: f32,
    alpha: f32,
) {
    let brush = Brush {
        at: (at.x - view.0 as f32, at.y - view.1 as f32),
        origin,
        scale: (scale_x, 1.0),
        tint: [alpha; 4],
        ..Brush::default()
    };
    let texture = &textures[sprite.source];
    brush.paint(&mut frame.pixels, WIDTH, texture, sprite);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::{Audio, Output};
    use crate::dialog::Languages;
    use crate::menu::Roll;
    use crate::runtime::Replay;
    use crate::save::TheoSisterNames;
    use crate::settings::{Host as SettingsHost, Settings};
    use crate::sides::{Homecoming, Outcome, Press, Step as HomeStep, View};
    use std::path::PathBuf;

    fn content() -> (PathBuf, Content) {
        let game = std::env::var_os("CELESTE_GAME").expect("CELESTE_GAME is not set");
        let content = Content::open(std::path::Path::new(&game)).unwrap();
        (game.into(), content)
    }

    fn enter_with(
        mut audio: Option<Audio>,
        enter: impl FnOnce(Host, SaveData) -> Result<Level, String>,
    ) -> Level {
        let (_, content) = content();
        let languages = Languages::load(&content.root().join("Dialog")).unwrap();
        let settings = Settings::new(SettingsHost {
            display: (1920, 1080),
            translate: &|key| key,
        });
        let language = languages.select("english");
        let host = Host {
            content: &content,
            language,
            settings: &settings,
            art: Rc::new(MenuArt::load(&content, language).unwrap()),
            store: None,
            audio: &mut audio,
        };
        let names = TheoSisterNames {
            usual: "Alex",
            alternate: "Maddy",
        };
        enter(host, SaveData::new("Madeline", names)).unwrap()
    }

    /// A real credits level opened the way `AreaComplete`'s fade callback
    /// opens it: the completed Summit session, naming `credits-summit`.
    fn credits_level(audio: Option<Audio>) -> Level {
        enter_with(audio, |host, mut save| {
            let area = AreaKey::new(7, AreaMode::Normal);
            let facts = MapFacts {
                start_level: "a-00-intro",
                strawberries: 0,
            };
            save.assists.dash_assist = true;
            save.begin_session(area, None, facts).unwrap();
            save.complete_area(&mut LevelTimer::default(), [], facts);
            let session = save.session_mut();
            session.respawn_point = None;
            session.first_level = false;
            session.level = "credits-summit".to_owned();
            session
                .audio
                .music
                .set_event(Some("event:/music/lvl8/main"));
            session.audio.ambience.set_event(None);
            Level::start_credits(host, save)
        })
    }

    fn play(level: &mut Level, replay: &str) {
        for input in &Replay::parse(replay).unwrap().0 {
            level.tick(input);
        }
    }

    fn press(level: &mut Level, buttons: &str) {
        play(level, &format!("1 {buttons}\n"));
    }

    /// `LevelExit` saves the completed session, plays `complete_summit`, stops
    /// ambience, waits for the save and 3.3 seconds of snow, sets `end` and
    /// opens the titleless picture. One fresh confirm, once the slide is over,
    /// fades to black without new outgoing snow and yields the credits step,
    /// with no map panel or count-up. Other sides keep their ordinary way.
    #[test]
    fn summit_a_completion_picture_leads_to_the_credits() {
        let names = TheoSisterNames {
            usual: "Alex",
            alternate: "Maddy",
        };
        let facts = MapFacts {
            start_level: "a-00-intro",
            strawberries: 0,
        };
        let summit = AreaKey::new(7, AreaMode::Normal);
        let mut save = SaveData::new("Madeline", names);
        save.begin_session(summit, None, facts).unwrap();
        save.complete_area(&mut LevelTimer::default(), [], facts);

        let mut settings = Settings::new(SettingsHost {
            display: (1920, 1080),
            translate: &|key| key,
        });
        let (mut way, steps) = Homecoming::new(&save, Outcome::Completed, facts, 0, |key| {
            key.to_owned()
        });
        assert_eq!(
            steps,
            vec![
                HomeStep::Music("event:/music/menu/complete_summit"),
                HomeStep::Ambience(None),
            ]
        );
        assert!(way.leads_to_credits());
        let mut music_ended = false;
        let mut saw_picture = false;
        let mut saw_ready = false;
        let mut aim_moved = false;
        let mut credits_steps = 0;
        let mut panel = false;
        for tick in 0..1200 {
            let mut press = Press {
                confirm: false,
                skip: false,
                aim: (0.0, 0.0),
            };
            if let View::Picture(picture) = way.view() {
                saw_picture = true;
                assert!(picture.title.is_none(), "the Summit's picture has no title");
                if picture.slide == 1.0 {
                    saw_ready = true;
                    // Aim the picture before confirming, as a player can.
                    press.aim = (1.0, 0.0);
                    if tick > 500 {
                        press.confirm = tick % 2 == 0;
                    }
                    if picture.push().x != 0.0 {
                        aim_moved = true;
                    }
                }
            }
            let out = way.tick(press, &save, &mut settings);
            music_ended |= out.contains(&HomeStep::EndMusic);
            panel |= out.iter().any(|step| matches!(step, HomeStep::Arrive { .. }));
            credits_steps += out.iter().filter(|step| **step == HomeStep::Credits).count();
            if credits_steps > 0 {
                assert!(matches!(way.view(), View::Snow));
                assert_eq!(way.darkness(), 1.0);
                assert!(way.next_snow().is_none(), "no new outgoing snow");
            }
            if credits_steps > 0 && tick > 100 {
                break;
            }
        }
        assert!(saw_picture, "the Summit's picture never showed");
        assert!(music_ended, "the music never ended");
        assert!(saw_ready, "the slide never finished");
        assert!(aim_moved, "the picture could not be aimed");
        assert_eq!(credits_steps, 1, "one confirm enters the credits once");
        assert!(!panel, "Summit A has no map panel or count-up");

        // Summit B and every other ordinary side keep their own results.
        for area in [
            AreaKey::new(7, AreaMode::BSide),
            AreaKey::new(1, AreaMode::Normal),
        ] {
            let mut save = SaveData::new("Madeline", names);
            save.begin_session(area, None, facts).unwrap();
            save.complete_area(&mut LevelTimer::default(), [], facts);
            let (way, _) = Homecoming::new(&save, Outcome::Completed, facts, 0, |key| {
                key.to_owned()
            });
            assert!(!way.leads_to_credits(), "{area:?}");
        }
    }

    /// The Summit's roll uses the same roster as the title menu, without its
    /// title, with the four Portraits pictures in their places and the thanks
    /// in the player's own language, all at 0.6 scale.
    #[test]
    #[ignore = "needs a Celeste install in CELESTE_GAME"]
    fn the_summit_credits_roll_orders_the_roster_pictures_and_localized_thanks() {
        let (_, content) = content();
        let languages = Languages::load(&content.root().join("Dialog")).unwrap();
        let english = Rc::new(MenuArt::load(&content, languages.select("english")).unwrap());
        let japanese = Rc::new(MenuArt::load(&content, languages.select("japanese")).unwrap());
        let japanese_english = japanese.credits_english(&content);
        let roll = SummitRoll::new(japanese.clone(), japanese_english);
        assert_eq!(roll.scale(), 0.6);
        assert!(roll.height() > 0.0);
        assert!(!roll.thanks().is_empty());
        // The Japanese dialog uses the same thanks as English. Korean
        // exercises both a different font and a distinct translation.
        assert_eq!(
            roll.thanks(),
            languages.get("japanese").unwrap().clean("CREDITS_THANKYOU")
        );
        let korean = languages.get("korean").unwrap();
        let art = Rc::new(MenuArt::load(&content, korean).unwrap());
        let translated = SummitRoll::new(art.clone(), art.credits_english(&content));
        assert_eq!(translated.thanks(), korean.clean("CREDITS_THANKYOU"));
        let title_menu = SummitRoll::new(english.clone(), english.clone());
        assert_ne!(
            translated.thanks(),
            title_menu.thanks(),
            "the thanks are localized, not always English"
        );

        let outline = roll.outline();
        assert_eq!(outline.first().map(String::as_str), Some("text:Maddy Thorson"));
        assert!(
            !outline.iter().any(|item| item == "picture:gui:title"),
            "the Summit's roll has no title"
        );
        let position = |needle: &str| {
            outline
                .iter()
                .position(|item| item == needle)
                .unwrap_or_else(|| panic!("the roll has no {needle:?}: {outline:?}"))
        };
        assert!(position("text:Power Up Audio") < position("picture:portraits:credits/a"));
        assert!(position("picture:portraits:credits/a") < position("text:Gabby DaRienzo"));
        assert!(position("text:Musical Performances") < position("picture:portraits:credits/b"));
        assert!(position("picture:portraits:credits/b") < position("text:Operations Manager"));
        assert!(position("text:Special Thanks") < position("picture:portraits:credits/c"));
        assert!(position("picture:portraits:credits/c") < position("text:Production Kitties"));
        assert!(position("row:misc:fmod") < position("row:misc:monogame"));
        assert!(position("row:misc:monogame") < position("row:misc:fna,misc:xna"));
        assert!(position("row:misc:fna,misc:xna") < position("picture:portraits:credits/d"));
        assert_eq!(outline.last().map(String::as_str), Some("ending"));
        let portraits = outline
            .iter()
            .filter(|item| item.starts_with("picture:portraits:credits/"))
            .count();
        assert_eq!(portraits, 4);

        // The title menu's roll keeps its title and has no photos.
        let menu = Roll::new(&english, true, false, 1.0);
        let menu_outline = menu.outline();
        assert_eq!(
            menu_outline.first().map(String::as_str),
            Some("picture:gui:title")
        );
        assert!(
            !menu_outline
                .iter()
                .any(|item| item.starts_with("picture:portraits:"))
        );
        assert_eq!(menu_outline.last().map(String::as_str), Some("ending"));
    }

    /// The real cutscene walks all ten rooms in order, then ends on its own:
    /// dash assist is off while it runs, the roll reaches its bottom and holds
    /// two seconds, and both the assist and the zero deaths are restored.
    #[test]
    #[ignore = "needs a Celeste install in CELESTE_GAME"]
    fn the_summit_credits_walk_all_ten_rooms_and_end_at_the_roll_bottom() {
        let mut level = credits_level(None);
        assert!(!level.save.assists.dash_assist, "dash assist is off in credits");
        assert_eq!(level.save.session().area, AreaKey::new(7, AreaMode::Normal));
        let mut rooms: Vec<String> = Vec::new();
        let mut ticks = 0;
        while !level.credits_epilogue() && ticks < 60_000 {
            level.tick(&Input::default());
            ticks += 1;
            let room = level.rooms.room(level.room).name.clone();
            if rooms.last() != Some(&room) {
                rooms.push(room);
            }
        }
        assert!(level.credits_epilogue(), "the credits did not finish in {ticks} ticks");
        assert_eq!(
            rooms,
            ROOMS.iter().map(|room| room.to_string()).collect::<Vec<_>>(),
            "the ten rooms, in order"
        );
        assert_eq!(level.exit, Some(Exit::Completed));
        assert!(level.completed());
        let credits = level.credits.as_ref().unwrap();
        assert!(credits.done());
        assert!(credits.roll().bottom_timer() >= 2.0);
        assert_eq!(credits.roll().scroll(), credits.roll().height());
        assert!(level.timer.completed);
        assert!(level.save.assists.dash_assist, "dash assist is restored");
        assert_eq!(level.save.total_deaths, 0, "the credits count no death");
        assert_eq!(level.save.session().deaths, 0);
        assert!(level.save.areas[7].modes[0].completed);
        assert!(!level.assists.dash_assist);

        let ending = level.finish();
        assert_eq!(ending.exit, Exit::Completed);
        assert!(ending.saved.is_ok());
        assert!(ending.save.assists.dash_assist);
        assert_eq!(ending.save.session().area, AreaKey::new(7, AreaMode::Normal));
        assert_eq!(ending.save.session().level, "credits-prologue");
        assert_eq!(ending.save.total_deaths, 0);
    }

    /// Only Resume, Skip Cutscene and Options are offered, with no header.
    /// The pause hides the roll and holds the player; Resume goes on, Options
    /// opens and returns, and Skip Cutscene fades out and ends the cutscene.
    #[test]
    #[ignore = "needs a Celeste install in CELESTE_GAME"]
    fn the_summit_credits_minimal_pause_has_three_rows_and_skip_ends_it() {
        let mut level = credits_level(None);
        play(&mut level, "30\n");
        assert!(level.pause.is_none());
        press(&mut level, "pause");
        assert!(level.pause.is_some());
        let mut trace = String::new();
        level.trace(&mut trace);
        assert!(trace.contains("\tPaused\t"), "{trace}");
        let row = |level: &Level| {
            let mut line = String::new();
            level.pause.as_ref().unwrap().trace(&mut line);
            line
        };
        assert_eq!(row(&level), "Resume");
        assert_eq!(
            level.pause.as_ref().unwrap().selected_action(),
            Some(PauseAction::Resume)
        );
        press(&mut level, "menu-down");
        assert_eq!(row(&level), "Skip Cutscene");
        assert_eq!(
            level.pause.as_ref().unwrap().selected_action(),
            Some(PauseAction::SkipCutscene)
        );
        press(&mut level, "menu-down");
        assert_eq!(row(&level), "Options");
        press(&mut level, "menu-down");
        assert_eq!(row(&level), "Resume", "three rows, no header, wrapping");

        // Nothing moves and the roll stays still while paused.
        let scroll = level.credits.as_ref().unwrap().roll().scroll();
        let fade = level.credits.as_ref().unwrap().fade();
        let position = level.player.position();
        play(&mut level, "20\n");
        assert_eq!(level.credits.as_ref().unwrap().roll().scroll(), scroll);
        assert_eq!(level.credits.as_ref().unwrap().fade(), fade);
        assert_eq!(level.player.position(), position);

        // Options opens and comes back to the same three rows.
        press(&mut level, "menu-down");
        press(&mut level, "menu-down");
        press(&mut level, "confirm");
        let mut options = String::new();
        level.pause.as_ref().unwrap().trace(&mut options);
        assert!(options.starts_with("Options"), "{options}");
        press(&mut level, "cancel");
        assert_eq!(row(&level), "Options");
        press(&mut level, "cancel");
        assert!(level.pause.is_none(), "Cancel resumes from the minimal pause");
        play(&mut level, "30\n");
        assert!(
            level.credits.as_ref().unwrap().roll().scroll() > scroll,
            "the roll goes on after Resume"
        );

        // Skip Cutscene fades out and ends the cutscene.
        press(&mut level, "pause");
        press(&mut level, "menu-down");
        assert_eq!(row(&level), "Skip Cutscene");
        press(&mut level, "confirm");
        assert!(level.pause.is_none());
        assert!(level.credits.as_ref().unwrap().skipping());
        play(&mut level, "30\n");
        assert!(level.credits_epilogue());
        assert_eq!(level.exit, Some(Exit::Completed));
        assert!(level.save.assists.dash_assist, "skip restores the assist");
        assert_eq!(level.save.total_deaths, 0);
        let ending = level.finish();
        assert_eq!(ending.exit, Exit::Completed);
        assert!(ending.save.assists.dash_assist);
    }

    /// The silent device stays alive through the credits and the gameplay
    /// bus is unmuted when they end.
    #[test]
    #[ignore = "needs a Celeste install in CELESTE_GAME"]
    fn the_summit_credits_keep_sound_and_restore_the_gameplay_bus() {
        let (game, _) = content();
        let audio = Audio::open(std::path::Path::new(&game), Output::Silent).unwrap();
        let mut level = credits_level(Some(audio));
        play(&mut level, "60\n");
        assert!(level.sound.is_some());
        press(&mut level, "pause");
        press(&mut level, "menu-down");
        press(&mut level, "confirm");
        play(&mut level, "30\n");
        assert!(level.credits_epilogue());
        assert!(level.sound.is_some(), "the sound failed on the way");
    }
}
