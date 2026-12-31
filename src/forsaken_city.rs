//! Forsaken City's story events: Theo's six conversations, the memorial, and
//! the campfire ending.
//!
//! Theo runs before the player, and the campfire ending runs after them.
//! Apply each turn's actions in order. Even while a scene is directing them,
//! the player still updates their own movement, collisions and animation.
//!
//! The module reads the shipped [`Room`] and [`Session`]. It does not define a
//! map, terrain, or second save format. Dialog is laid out by [`Texts`] with the
//! current language, font metrics, and save-field callback.
//!
//! The satellite puzzle is not implemented here. Its created heart needs an
//! integration API in `collectibles.rs` for puzzle-owned hearts and their poem
//! sequence; this module must not approximate that system.

use std::cell::{RefCell, RefMut};
use std::f32::consts::PI;
use std::future::{Future, poll_fn};
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

use crate::motion::Tour;
use crate::dialog::{self, Color, Host, Language, Layout, Metrics, SaveField, Text, Textbox};
use crate::entities::Effect;
use crate::maps::{Entity, Point, Room};
use crate::player::{Facing, Player, State};
use crate::runtime::{Routine, DELTA, ScreenWipe};
use crate::save::{AreaKey, AreaMode, Session};
use crate::solids::{Rect, World};

pub const THEO_COUNTER: &str = "theo";
pub const THEO_DONE: &str = "theoDoneTalking";
pub const MET_THEO: &str = "MetTheo";
pub const THEO_KNOWS_NAME: &str = "TheoKnowsName";

pub(crate) const WALK_SPEED: f32 = 64.0;

/// The chapter's dialog, laid out once for the current language and save.
pub struct Texts {
    theo: [Text; 6],
    ending: Text,
    inscription: Inscription,
}

impl Texts {
    pub fn new(
        language: &Language,
        metrics: &dyn Metrics,
        line_height: i32,
        save: Option<SaveField<'_>>,
    ) -> dialog::Result<Texts> {
        let parse = |key| {
            let (lines, width) = Textbox::page_size(line_height);
            Text::parse(
                language.get(key),
                Layout {
                    language,
                    metrics,
                    max_line_width: width,
                    lines_per_page: Some(lines),
                    start_fade: 0.0,
                    color: Color::LIGHT_GRAY,
                    save,
                    random: &mut |_| 0,
                },
            )
        };
        Ok(Texts {
            theo: [
                parse("CH1_THEO_A")?,
                parse("CH1_THEO_B")?,
                parse("CH1_THEO_C")?,
                parse("CH1_THEO_D")?,
                parse("CH1_THEO_E")?,
                parse("CH1_THEO_F")?,
            ],
            ending: parse("CH1_END")?,
            inscription: Inscription::new(language),
        })
    }

    pub fn memorial(&self) -> &str {
        &self.inscription.memorial
    }
}

/// A sound that later actions move or stop.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Voice {
    BirdFlight,
    Campfire,
    MemorialAmbience,
    MemorialText,
}

/// Something for the level to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Effect(Effect),
    StartDummy,
    EndDummy,
    FacePlayer(Facing),
    WalkPlayer(Facing),
    EndWalk,
    EndExactWalk(Option<i32>),
    PlayerAnimation(Option<&'static str>),
    StartSound {
        voice: Voice,
        event: &'static str,
        at: Point,
        looped: bool,
    },
    MoveSound {
        voice: Voice,
        at: Point,
    },
    SetSoundParameter {
        voice: Voice,
        name: &'static str,
        value: f32,
    },
    StopSound(Voice),
    StopGameplaySounds,
    SetMusicParameter {
        name: &'static str,
        value: f32,
        /// Also store the parameter in the session's music state.
        session: bool,
    },
    /// Give the player exactly one dash, as the ending does directly.
    SetDashes(i32),
    SetSaveFlag(&'static str),
    SetSessionFlag(&'static str),
    IncrementTheo,
    /// Call `Level.CompleteArea`: lock pausing and start its spotlight wipe.
    CompleteChapter,
    /// The exit wipe finished; go to the results screen.
    LeaveChapter,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scene {
    Theo(usize),
    Ending,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Prompt {
    Theo,
}

/// Level zoom, as a factor and a point on the 320x180 screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Zoom {
    pub factor: f32,
    pub focus: Point,
}

impl Default for Zoom {
    fn default() -> Self {
        Zoom {
            factor: 1.0,
            focus: Point { x: 160.0, y: 90.0 },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bonfire {
    pub position: Point,
    pub mode: BonfireMode,
    pub animation: &'static str,
    /// Whether `SetMode` has run. This is not the same as currently being lit:
    /// the original sets it even for an initial `Unlit` or `Smoking` mode.
    activated: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BonfireMode {
    Unlit,
    Lit,
    Smoking,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Theo {
    pub position: Point,
    pub facing: Facing,
    pub animation: &'static str,
    pub can_talk: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bird {
    pub position: Point,
    pub facing: Facing,
    pub animation: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Memorial {
    pub position: Point,
    pub show: bool,
    pub alpha: f32,
    pub index: f32,
    pub time: f32,
    ambience_playing: bool,
    text_sound_playing: bool,
}

pub(crate) struct Inscription {
    pub(crate) memorial: String,
    memorial_first_line: f32,
    memorial_length: f32,
}

impl Inscription {
    pub(crate) fn new(language: &Language) -> Self {
        let memorial = language.clean("MEMORIAL").to_owned();
        // MemorialText indexes C# strings in UTF-16 code units, not bytes or
        // Unicode scalar values.
        let memorial_first_line = memorial.find('\n').map_or_else(
            || memorial.encode_utf16().count(),
            |newline| memorial[..newline].encode_utf16().count(),
        ) as f32;
        let memorial_length = memorial.encode_utf16().count() as f32;
        Self {
            memorial,
            memorial_first_line,
            memorial_length,
        }
    }
}

#[derive(Clone, Default)]
pub(crate) struct Campsite {
    pub(crate) bonfires: Vec<Bonfire>,
    pub(crate) memorial: Option<Memorial>,
}

impl Campsite {
    pub(crate) fn load(room: &Room, session: &Session, actions: &mut Vec<Action>) -> Self {
        let mut camp = Self::default();
        for entity in &room.entities {
            let at = place(entity, room);
            match entity.name.as_str() {
                "bonfire" => {
                    let mode = match entity.attributes.text("mode").as_deref() {
                        Some("lit") => BonfireMode::Lit,
                        Some("smoking") => BonfireMode::Smoking,
                        _ => BonfireMode::Unlit,
                    };
                    let animation = match mode {
                        BonfireMode::Unlit => "idle",
                        BonfireMode::Lit if session.dreaming => "burnDream",
                        BonfireMode::Lit => "burn",
                        BonfireMode::Smoking => "smoking",
                    };
                    camp.bonfires.push(Bonfire {
                        position: at,
                        mode,
                        animation,
                        // Added calls SetMode immediately. A lit fire therefore
                        // starts with Activated true and uses its burn clip;
                        // unlit and smoking fires become activated without
                        // playing the lighting sound.
                        activated: true,
                    });
                    if mode == BonfireMode::Lit {
                        actions.push(Action::StartSound {
                            voice: Voice::Campfire,
                            event: "event:/env/local/campfire_loop",
                            at,
                            looped: true,
                        });
                    }
                }
                "memorial" => {
                    camp.memorial = Some(Memorial {
                        position: at,
                        show: false,
                        alpha: 0.0,
                        index: 0.0,
                        time: 0.0,
                        ambience_playing: false,
                        text_sound_playing: false,
                    });
                    if session.area == AreaKey::new(1, AreaMode::Normal) {
                        actions.push(Action::SetMusicParameter {
                            name: "end",
                            value: 1.0,
                            session: false,
                        });
                    }
                }
                _ => {}
            }
        }
        camp
    }
}

impl Memorial {
    pub(crate) fn update(
        &mut self,
        hitbox: Rect,
        dead: bool,
        dreaming: bool,
        text: &Inscription,
        actions: &mut Vec<Action>,
    ) {
        let position = self.position;
        let area = Rect::new(position.x as i32 - 30, position.y as i32 - 60, 60, 80);
        let show = hitbox.overlaps(area) && !dead;
        let previous = self.show;
        if show != previous {
            let event = match (dreaming, show) {
                (false, true) => "event:/ui/game/memorial_text_in",
                (false, false) => "event:/ui/game/memorial_text_out",
                (true, true) => "event:/ui/game/memorial_dream_text_in",
                (true, false) => "event:/ui/game/memorial_dream_text_out",
            };
            // Memorial and MemorialText play these one-shots without a world
            // position. Only the dream ambience belongs to the memorial.
            actions.push(sound(event, Point::default()));
            if show && dreaming && !self.ambience_playing {
                self.ambience_playing = true;
                actions.push(Action::StartSound {
                    voice: Voice::MemorialAmbience,
                    event: "event:/ui/game/memorial_dream_loop",
                    at: position,
                    looped: true,
                });
                actions.push(Action::SetSoundParameter {
                    voice: Voice::MemorialAmbience,
                    name: "end",
                    value: 0.0,
                });
            } else if !show && self.ambience_playing {
                self.ambience_playing = false;
                actions.push(Action::SetSoundParameter {
                    voice: Voice::MemorialAmbience,
                    name: "end",
                    value: 1.0,
                });
                actions.push(Action::StopSound(Voice::MemorialAmbience));
            }
        }
        let first_line = text.memorial_first_line;
        let length = text.memorial_length;
        self.show = show;
        self.time += DELTA;
        if show {
            self.alpha = approach(self.alpha, 1.0, DELTA * 2.0);
            if self.alpha >= 1.0 {
                self.index = approach(self.index, length, 32.0 * DELTA);
            }
        } else {
            self.alpha = approach(self.alpha, 0.0, DELTA);
            if self.alpha <= 0.0 {
                self.index = first_line;
            }
        }
        let revealing = show && self.alpha >= 1.0 && self.index < length;
        if revealing && !self.text_sound_playing {
            self.text_sound_playing = true;
            actions.push(Action::StartSound {
                voice: Voice::MemorialText,
                event: if dreaming {
                    "event:/ui/game/memorial_dream_text_loop"
                } else {
                    "event:/ui/game/memorial_text_loop"
                },
                at: Point::default(),
                looped: true,
            });
            actions.push(Action::SetSoundParameter {
                voice: Voice::MemorialText,
                name: "end",
                value: 0.0,
            });
        } else if !revealing && self.text_sound_playing {
            self.text_sound_playing = false;
            actions.push(Action::StopSound(Voice::MemorialText));
            actions.push(Action::SetSoundParameter {
                voice: Voice::MemorialText,
                name: "end",
                value: 1.0,
            });
        }
    }
}

/// What the renderer may borrow for one frame.
#[derive(Clone, Copy)]
pub struct Cast<'a> {
    pub theo: Option<&'a Theo>,
    pub bonfires: &'a [Bonfire],
    pub memorial: Option<&'a Memorial>,
    pub bird: Option<&'a Bird>,
    pub textbox: Option<&'a Textbox>,
}

type Script = Pin<Box<dyn Routine>>;

fn resume(script: &mut Script) -> bool {
    let mut context = Context::from_waker(Waker::noop());
    script.as_mut().poll(&mut context).is_ready()
}

fn frame() -> impl Future<Output = ()> {
    let mut yielded = false;
    poll_fn(move |_| {
        if std::mem::replace(&mut yielded, true) {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    })
}

// Monocle yields once entering a nested routine and once returning from it.
async fn nested(routine: impl Future<Output = ()>) {
    frame().await;
    routine.await;
    frame().await;
}

async fn wait(seconds: f32) {
    let mut left = seconds;
    frame().await;
    while left > 0.0 {
        left -= DELTA;
        frame().await;
    }
}

fn approach(value: f32, target: f32, step: f32) -> f32 {
    if value > target {
        (value - step).max(target)
    } else {
        (value + step).min(target)
    }
}

fn lerp(from: f32, to: f32, amount: f32) -> f32 {
    from + (to - from) * amount
}

fn quad_out(t: f32) -> f32 {
    1.0 - (1.0 - t) * (1.0 - t)
}

fn sine_in_out(t: f32) -> f32 {
    -(PI * t.clamp(0.0, 1.0)).cos() / 2.0 + 0.5
}

fn sign(value: f32) -> i32 {
    i32::from(value > 0.0) - i32::from(value < 0.0)
}

fn facing(side: i32) -> Facing {
    if side < 0 {
        Facing::Left
    } else {
        Facing::Right
    }
}

fn in_world(point: Point, room: &Room) -> Point {
    Point {
        x: room.bounds.x as f32 + point.x,
        y: room.bounds.y as f32 + point.y,
    }
}

fn place(entity: &Entity, room: &Room) -> Point {
    in_world(entity.position, room)
}

fn sound(event: &'static str, position: Point) -> Action {
    Action::Effect(Effect::Sound {
        event,
        position,
        parameters: Vec::new(),
    })
}

fn shake(direction: (f32, f32), seconds: f32) -> Action {
    Action::Effect(Effect::Shake { direction, seconds })
}

#[derive(Clone, Copy, Default)]
struct Body {
    x: f32,
    y: f32,
    hitbox: Rect,
    wall_left: bool,
    wall_right: bool,
    dead: bool,
}

impl Body {
    fn wall(&self, side: i32) -> bool {
        if side < 0 {
            self.wall_left
        } else {
            self.wall_right
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DialogEvent {
    TheoApproach,
    TheoYolo,
    EndingBird,
}

#[derive(Clone)]
struct Stage {
    texts: Rc<Texts>,
    dreaming: bool,
    confirm: bool,
    body: Body,
    scene: Option<Scene>,
    textbox: Option<Textbox>,
    fresh_textbox: bool,
    dialog_event: Option<DialogEvent>,
    zoom: Zoom,
    wipe: Option<ScreenWipe<Action>>,
    theo: Option<Theo>,
    camp: Campsite,
    bird: Option<Bird>,
    actions: Vec<Action>,
}

#[derive(Clone)]
struct Shared(Rc<RefCell<Stage>>);

impl Shared {
    /// Another stage like this one, not another way to it as a clone is.
    fn copy(&self) -> Shared {
        Shared(Rc::new(RefCell::new(Stage::clone(&self.0.borrow()))))
    }

    fn get(&self) -> RefMut<'_, Stage> {
        self.0.borrow_mut()
    }

    fn body(&self) -> Body {
        self.get().body
    }

    fn act(&self, action: Action) {
        self.get().actions.push(action);
    }

    fn sound(&self, event: &'static str, at: Point) {
        self.act(sound(event, at));
    }

    /// The campfire walk coasts from within four pixels. Theo's exact walk
    /// stops immediately and snaps back only if a step passed the target.
    async fn walk_to(&self, x: f32, exact: bool) {
        let offset = || x - self.body().x;
        let side = sign(offset());
        let reached = || if exact { offset() == 0.0 } else { offset().abs() <= 4.0 };
        if reached() || self.body().dead {
            return;
        }
        let facing = facing(side);
        self.act(Action::FacePlayer(facing));
        let snap = loop {
            if reached() || self.body().wall(side) {
                break None;
            }
            if exact && sign(offset()) != side {
                break Some(x as i32);
            }
            self.act(Action::WalkPlayer(facing));
            frame().await;
        };
        self.act(if exact { Action::EndExactWalk(snap) } else { Action::EndWalk });
    }

    async fn approach_theo_right(&self, spacing: Option<f32>) {
        nested(self.approach_theo(spacing, Some(1))).await;
    }

    async fn approach_theo(&self, spacing: Option<f32>, side: Option<i32>) {
        let Some(theo) = self.get().theo else {
            return;
        };
        let offset = self.body().x - theo.position.x;
        let side = match side.unwrap_or_else(|| sign(offset)) {
            0 => 1,
            side => side,
        };
        self.act(Action::StartDummy);
        if spacing.is_some() || offset.abs() < 12.0 || sign(offset) != side {
            let x = (theo.position.x + side as f32 * spacing.unwrap_or(12.0)) as i32;
            nested(self.walk_to(x as f32, true)).await;
        }
        self.act(Action::FacePlayer(facing(-side)));
        if let Some(theo) = &mut self.get().theo {
            theo.facing = facing(side);
        }
        frame().await;
    }

    async fn zoom_to(&self, focus: Point, factor: f32, seconds: f32) {
        let from = self.get().zoom.factor;
        let mut progress = 0.0;
        while progress < 1.0 {
            self.get().zoom = Zoom {
                factor: lerp(from, factor, sine_in_out(progress)),
                focus,
            };
            frame().await;
            progress += DELTA / seconds;
        }
        self.get().zoom = Zoom { factor, focus };
    }

    async fn zoom_back(&self, seconds: f32) {
        let from = self.get().zoom.factor;
        let mut progress = 0.0;
        while progress < 1.0 {
            self.get().zoom.factor = lerp(from, 1.0, sine_in_out(progress));
            frame().await;
            progress += DELTA / seconds;
        }
        self.get().zoom = Zoom::default();
    }

    fn open_text(&self, text: Text, event: Option<DialogEvent>) {
        let mut stage = self.get();
        stage.textbox = Some(Textbox::new(text));
        stage.fresh_textbox = true;
        stage.dialog_event = event;
    }

    async fn say(&self, text: Text, event: Option<DialogEvent>) {
        self.open_text(text, event);
        while self.get().textbox.as_ref().is_some_and(Textbox::is_open) {
            frame().await;
        }
    }
}

async fn theo_talk(stage: Shared, conversation: usize) {
    match conversation {
        0 => {
            nested(stage.approach_theo_right(None)).await;
            let text = stage.get().texts.theo[0].clone();
            nested(stage.say(text, Some(DialogEvent::TheoApproach))).await;
        }
        1 => {
            nested(stage.approach_theo_right(None)).await;
            wait(0.2).await;
            nested(stage.approach_theo(Some(48.0), None)).await;
            let text = stage.get().texts.theo[1].clone();
            nested(stage.say(text, None)).await;
        }
        2..=4 => {
            nested(stage.approach_theo_right(Some(48.0))).await;
            let text = stage.get().texts.theo[conversation].clone();
            nested(stage.say(text, None)).await;
        }
        5 => {
            nested(stage.approach_theo_right(Some(48.0))).await;
            let text = stage.get().texts.theo[5].clone();
            nested(stage.say(text, Some(DialogEvent::TheoYolo))).await;
            if let Some(theo) = &mut stage.get().theo {
                theo.animation = "yoloEnd";
                theo.can_talk = false;
            }
            nested(stage.zoom_back(0.5)).await;
        }
        _ => return,
    }
    end_theo(&stage, conversation);
}

async fn theo_approach_trigger(stage: Shared) {
    nested(stage.approach_theo(Some(48.0), None)).await;
}

async fn theo_yolo_trigger(stage: Shared) {
    nested(stage.zoom_to(Point { x: 128.0, y: 128.0 }, 2.0, 0.5)).await;
    wait(0.2).await;
    let at = stage
        .get()
        .theo
        .map_or(Point::default(), |theo| theo.position);
    stage.sound("event:/char/theo/yolo_fist", at);
    if let Some(theo) = &mut stage.get().theo {
        theo.animation = "yolo";
    }
    wait(0.1).await;
    stage.act(shake((0.0, -1.0), 0.3));
    wait(0.5).await;
}

/// `OnTalkEnd` also runs when a conversation is skipped.
fn end_theo(stage: &Shared, conversation: usize) {
    {
        let mut borrowed = stage.get();
        let stage = &mut *borrowed;
        stage.scene = None;
        stage.textbox = None;
        stage.dialog_event = None;
        stage.zoom = Zoom::default();
        if let Some(theo) = &mut stage.theo {
            theo.animation = "idle";
            theo.can_talk = conversation != 5;
        }
        match conversation {
            0 => stage.actions.push(Action::SetSaveFlag(MET_THEO)),
            1 => stage.actions.push(Action::SetSaveFlag(THEO_KNOWS_NAME)),
            5 => stage.actions.push(Action::SetSessionFlag(THEO_DONE)),
            _ => {}
        }
        stage.actions.push(Action::IncrementTheo);
    }
    stage.act(Action::EndDummy);
}

async fn ending(stage: Shared) {
    stage.act(Action::StartDummy);
    stage.act(Action::SetDashes(1));
    stage.act(Action::SetMusicParameter {
        name: "layer3",
        value: 0.0,
        session: true,
    });
    wait(0.5).await;
    let Some(bonfire_x) = stage
        .get()
        .camp
        .bonfires
        .first()
        .map(|fire| fire.position.x)
    else {
        finish_ending(&stage, false);
        return;
    };
    nested(stage.walk_to(bonfire_x + 40.0, false)).await;
    wait(1.5).await;
    stage.act(Action::FacePlayer(Facing::Left));
    wait(0.5).await;
    let text = stage.get().texts.ending.clone();
    nested(stage.say(text, Some(DialogEvent::EndingBird))).await;
    wait(0.3).await;
    finish_ending(&stage, false);
}

async fn ending_bird_trigger(stage: Shared) {
    wait(0.2).await;
    let Some(bonfire_x) = stage
        .get()
        .camp
        .bonfires
        .first()
        .map(|fire| fire.position.x)
    else {
        return;
    };
    nested(stage.walk_to(bonfire_x - 12.0, false)).await;
    wait(0.2).await;
    stage.act(Action::FacePlayer(Facing::Right));
    stage.act(Action::PlayerAnimation(Some("duck")));
    wait(0.5).await;
    light_bonfire(&stage);
    wait(1.0).await;
    stage.act(Action::PlayerAnimation(Some("idle")));
    wait(0.4).await;
    stage.act(Action::PlayerAnimation(None));
    nested(stage.walk_to(bonfire_x - 24.0, false)).await;
    wait(0.4).await;
    stage.act(Action::FacePlayer(Facing::Right));
    stage.act(Action::PlayerAnimation(Some("sleep")));
    let at = Point {
        x: stage.body().x,
        y: stage.body().y,
    };
    stage.sound("event:/char/madeline/campfire_sit", at);
    wait(4.0).await;
    fly_in_bird(&stage).await;
    wait(0.5).await;
    if let Some(bird) = &mut stage.get().bird {
        bird.animation = "croak";
    }
    wait(0.6).await;
    let at = stage.get().bird.map_or(at, |bird| bird.position);
    stage.sound("event:/game/general/bird_squawk", at);
    wait(0.9).await;
    if let Some(bird) = &mut stage.get().bird {
        bird.animation = "sleep";
    }
    frame().await;
    wait(2.0).await;
}

fn light_bonfire(stage: &Shared) {
    let mut borrowed = stage.get();
    let stage = &mut *borrowed;
    let Some(fire) = stage.camp.bonfires.first_mut() else {
        return;
    };
    // SetMode(Lit) plays the start sound only when this bonfire was already
    // activated. Loading an initially lit fire uses its burn clip and loop;
    // lighting the ending's initialized unlit fire uses start and this sound.
    let play_start = fire.activated;
    fire.mode = BonfireMode::Lit;
    fire.animation = if play_start {
        if stage.dreaming {
            "startDream"
        } else {
            "start"
        }
    } else if stage.dreaming {
        "burnDream"
    } else {
        "burn"
    };
    if play_start {
        stage
            .actions
            .push(sound("event:/env/local/campfire_start", fire.position));
    }
    fire.activated = true;
    stage.actions.push(Action::StartSound {
        voice: Voice::Campfire,
        event: "event:/env/local/campfire_loop",
        at: fire.position,
        looped: true,
    });
}

async fn fly_in_bird(stage: &Shared) {
    let player = stage.body();
    let from = Point {
        x: player.x + 88.0,
        y: player.y - 200.0,
    };
    let to = Point {
        x: player.x + 1.0,
        y: player.y - 12.0,
    };
    stage.get().bird = Some(Bird {
        position: from,
        facing: Facing::Left,
        animation: "fall",
    });
    stage.act(Action::StartSound {
        voice: Voice::BirdFlight,
        event: "event:/game/general/bird_in",
        at: from,
        looped: false,
    });
    let mut progress = 0.0;
    while progress < 1.0 {
        let eased = quad_out(progress);
        let at = Point {
            x: lerp(from.x, to.x, eased),
            y: lerp(from.y, to.y, eased),
        };
        if let Some(bird) = &mut stage.get().bird {
            bird.position = at;
            if progress > 0.5 {
                bird.animation = "fly";
            }
        }
        stage.act(Action::MoveSound {
            voice: Voice::BirdFlight,
            at,
        });
        progress += DELTA * 0.5;
        frame().await;
    }
    if let Some(bird) = &mut stage.get().bird {
        bird.position = to;
        bird.animation = "idle";
    }
}

/// `CS01_Ending.OnEnd` calls `CompleteArea`, whose default exit is a 1.8 second
/// spotlight wipe. Skipping reaches the same call after its 0.25 second fade,
/// without running the remaining sitting and bird steps.
fn finish_ending(stage: &Shared, skipped: bool) {
    let mut borrowed = stage.get();
    let stage = &mut *borrowed;
    stage.scene = None;
    stage.textbox = None;
    stage.dialog_event = None;
    stage.actions.push(Action::CompleteChapter);
    if skipped {
        stage.actions.push(Action::LeaveChapter);
    } else {
        stage.wipe = Some(ScreenWipe::spotlight(Action::LeaveChapter));
    }
}

async fn skip(stage: Shared, scene: Scene) {
    let wait = || poll_fn(|_| stage.get().wipe.as_ref().unwrap().wait());
    stage.get().wipe = Some(ScreenWipe::skip_out());
    nested(wait()).await;
    match scene {
        Scene::Ending => finish_ending(&stage, true),
        Scene::Theo(conversation) => {
            end_theo(&stage, conversation);
            stage.get().wipe = Some(ScreenWipe::skip_in());
            nested(wait()).await;
        }
    }
    stage.get().wipe = None;
}

struct Talk<'a> {
    stage: &'a Shared,
    event: &'a mut Option<Script>,
}

impl Host for Talk<'_> {
    fn continue_pressed(&self) -> bool {
        self.stage.get().confirm
    }

    fn trigger_count(&self) -> usize {
        usize::from(self.stage.get().dialog_event.is_some())
    }

    fn step_trigger(&mut self, index: usize) -> bool {
        if index != 0 {
            return true;
        }
        let event = self.stage.get().dialog_event;
        let script = self.event.get_or_insert_with(|| match event {
            Some(DialogEvent::TheoApproach) => Box::pin(theo_approach_trigger(self.stage.clone())),
            Some(DialogEvent::TheoYolo) => Box::pin(theo_yolo_trigger(self.stage.clone())),
            Some(DialogEvent::EndingBird) => Box::pin(ending_bird_trigger(self.stage.clone())),
            None => Box::pin(async {}),
        });
        let done = resume(script);
        if done {
            *self.event = None;
        }
        done
    }

    fn box_moving(&mut self, opening: bool, portrait: Option<&dialog::Portrait>) {
        let speaker = portrait.and_then(|portrait| portrait.sprite.as_deref());
        let madeline = speaker.is_some_and(|name| {
            name.as_bytes()
                .windows(b"madeline".len())
                .any(|window| window.eq_ignore_ascii_case(b"madeline"))
        });
        let event = match (madeline, opening) {
            (true, true) => "event:/ui/game/textbox_madeline_in",
            (true, false) => "event:/ui/game/textbox_madeline_out",
            (false, true) => "event:/ui/game/textbox_other_in",
            (false, false) => "event:/ui/game/textbox_other_out",
        };
        self.stage.sound(event, Point::default());
    }
}

pub struct ForsakenCity {
    stage: Shared,
    script: Option<Script>,
    event: Option<Script>,
    skip: Option<Script>,
}

impl ForsakenCity {
    /// Shows what moves: see [`crate::motion`].
    pub(crate) fn moves(&mut self, tour: &mut Tour) {
        let stage = &mut *self.stage.get();
        tour.all("city theo", stage.theo.iter_mut().map(|it| &mut it.position));
        tour.all("city bird", stage.bird.iter_mut().map(|it| &mut it.position));
    }

    /// A copy with a stage of its own. Scripts do not come along: see
    /// [`crate::runtime::copy_whole`].
    pub(crate) fn copy(&self) -> ForsakenCity {
        ForsakenCity {
            stage: self.stage.copy(),
            script: self.script.clone(),
            event: self.event.clone(),
            skip: self.skip.clone(),
        }
    }

    /// Loads chapter-specific entities. The level handles map triggers.
    pub fn load(room: &Room, session: &Session, texts: Rc<Texts>) -> Result<ForsakenCity, String> {
        let mut actions = Vec::new();
        let stage = Shared(Rc::new(RefCell::new(Stage {
            texts,
            dreaming: session.dreaming,
            confirm: false,
            body: Body::default(),
            scene: None,
            textbox: None,
            fresh_textbox: false,
            dialog_event: None,
            zoom: Zoom::default(),
            wipe: None,
            theo: None,
            camp: Campsite::load(room, session, &mut actions),
            bird: None,
            actions,
        })));

        for entity in &room.entities {
            let at = place(entity, room);
            match entity.name.as_str() {
                "npc" if entity.attributes.text("npc").as_deref() == Some("theo_01_campfire") => {
                    let conversation = session.counter(THEO_COUNTER);
                    stage.get().theo = Some(Theo {
                        position: at,
                        facing: Facing::Right,
                        animation: "idle",
                        can_talk: !session.flag(THEO_DONE) && (0..=5).contains(&conversation),
                    });
                }
                _ => {}
            }
        }
        Ok(ForsakenCity {
            stage,
            script: None,
            event: None,
            skip: None,
        })
    }

    /// Returns actions queued while loading, such as an initially lit
    /// bonfire's loop or the memorial's music parameter. The host should apply
    /// these before the first update.
    pub fn take_actions(&mut self) -> Vec<Action> {
        std::mem::take(&mut self.stage.get().actions)
    }

    /// The map trigger queues the ending. OnBegin registers completion before
    /// the next player turn, but its coroutine does not run until afterwards.
    pub fn begin_ending(&mut self) {
        self.stage.get().scene = Some(Scene::Ending);
        self.script = Some(Box::pin(ending(self.stage.clone())));
    }

    /// Theo's TalkComponent and coroutine run at NPC depth, ahead of the player.
    pub fn before_player(
        &mut self,
        interact: bool,
        player: &Player,
        world: &World,
        session: &Session,
    ) -> Vec<Action> {
        if self.stage.get().theo.is_none() || player.state() == State::Dead {
            return Vec::new();
        }
        if matches!(self.in_cutscene(), Some(Scene::Theo(_))) {
            self.see_player(player, world);
            self.run_script();
        } else if interact && self.can_talk_to_theo(player) {
            let conversation = session.counter(THEO_COUNTER) as usize;
            self.stage.get().scene = Some(Scene::Theo(conversation));
            // An added component first updates on the following tick.
            self.script = Some(Box::pin(theo_talk(self.stage.clone(), conversation)));
        }
        self.take_actions()
    }

    fn run_script(&mut self) {
        if self.script.as_mut().is_some_and(resume) {
            self.script = None;
        }
    }

    /// Runs once after player movement.
    pub fn update(&mut self, confirm: bool, player: &Player, world: &World) -> Vec<Action> {
        if let Some(skip) = &mut self.skip {
            if resume(skip) {
                self.skip = None;
            }
            return self.finish_tick();
        }
        {
            let mut stage = self.stage.get();
            stage.confirm = confirm;
            if player.state() == State::Dead {
                stage.scene = None;
                stage.textbox = None;
                stage.dialog_event = None;
                self.script = None;
                self.event = None;
            }
        }
        self.see_player(player, world);
        if self.in_cutscene() == Some(Scene::Ending) {
            self.run_script();
        }
        self.update_textbox();
        {
            let stage = &mut *self.stage.get();
            if let Some(memorial) = &mut stage.camp.memorial {
                memorial.update(
                    stage.body.hitbox,
                    stage.body.dead,
                    stage.dreaming,
                    &stage.texts.inscription,
                    &mut stage.actions,
                );
            }
        }
        self.finish_tick()
    }

    fn finish_tick(&self) -> Vec<Action> {
        let stage = &mut *self.stage.get();
        stage.actions.extend(ScreenWipe::update_level(&mut stage.wipe));
        std::mem::take(&mut stage.actions)
    }

    fn see_player(&self, player: &Player, world: &World) {
        let mut stage = self.stage.get();
        let (x, y) = player.position();
        let hitbox = player.hitbox();
        let hitbox = Rect::new(hitbox.x, hitbox.y, hitbox.width, hitbox.height);
        stage.body = Body {
            x: x as f32,
            y: y as f32,
            hitbox,
            wall_left: world.solid_at(hitbox.offset(-1, 0)).is_some(),
            wall_right: world.solid_at(hitbox.offset(1, 0)).is_some(),
            dead: player.state() == State::Dead,
        };
    }

    fn can_talk_to_theo(&self, player: &Player) -> bool {
        let stage = self.stage.get();
        let Some(theo) = stage.theo else {
            return false;
        };
        if !theo.can_talk || player.state() != State::Normal || !player.on_ground() {
            return false;
        }
        let talk = crate::player::Rect::new(
            theo.position.x as i32 - 8,
            theo.position.y as i32 - 8,
            88,
            8,
        );
        let (x, y) = player.position();
        player.hitbox().overlaps(talk)
            && (y as f32) < theo.position.y + 4.0
            && ((theo.position.x - x as f32).abs() <= 16.0
                || player.facing.sign() == sign(theo.position.x - x as f32))
    }

    fn update_textbox(&mut self) {
        let mut textbox = {
            let mut stage = self.stage.get();
            if std::mem::take(&mut stage.fresh_textbox) {
                return;
            }
            let Some(textbox) = stage.textbox.take() else {
                self.event = None;
                return;
            };
            textbox
        };
        // Keep the event script in the stage-independent slot used by the host.
        let mut event = self.event.take();
        let mut talk = Talk {
            stage: &self.stage,
            event: &mut event,
        };
        textbox.update(DELTA, DELTA, &mut talk);
        self.event = event;
        self.stage.get().textbox = Some(textbox);
    }

    /// Starts skipping the active cutscene. Returns false when none is active.
    pub fn skip_cutscene(&mut self) -> bool {
        let Some(scene) = self.stage.get().scene else {
            return false;
        };
        if self.skip.is_some() {
            return false;
        }
        self.script = None;
        self.event = None;
        self.stage.get().textbox = None;
        self.stage.get().dialog_event = None;
        if scene == Scene::Ending {
            self.stage.get().actions.push(Action::StopGameplaySounds);
        }
        self.skip = Some(Box::pin(skip(self.stage.clone(), scene)));
        true
    }

    pub fn in_cutscene(&self) -> Option<Scene> {
        self.stage.get().scene
    }

    pub fn skipping(&self) -> bool {
        self.skip.is_some()
    }

    pub fn zoom(&self) -> Zoom {
        self.stage.get().zoom
    }

    pub fn darkness(&self) -> f32 {
        self.stage.get().wipe.as_ref().map_or(0.0, ScreenWipe::opacity)
    }

    pub fn prompt(&self, player: &Player) -> Option<Prompt> {
        self.can_talk_to_theo(player).then_some(Prompt::Theo)
    }

    pub fn draw_with<T>(&self, draw: impl FnOnce(Cast<'_>) -> T) -> T {
        let stage = self.stage.get();
        draw(Cast {
            theo: stage.theo.as_ref(),
            bonfires: &stage.camp.bonfires,
            memorial: stage.camp.memorial.as_ref(),
            bird: stage.bird.as_ref(),
            textbox: stage.textbox.as_ref(),
        })
    }
}
