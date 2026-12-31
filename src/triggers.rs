//! Runs a room's triggers: the unseen areas that move the camera, turn the
//! wind, set the respawn point and start scenes, as Celeste 1.4 does.
//!
//! Nothing here changes the game. Each call returns [`Action`]s for the caller
//! to carry out in order, and [`Action::update_session`] does the part that
//! belongs to the session. [`TYPES`] lists every trigger type and how much of
//! it works.
//!
//! The caller drives it in this order:
//!
//! ```ignore
//! let mut triggers = Triggers::load(room, &session)?;
//! let actions = triggers.begin(Some(player), &session);
//! let actions = triggers.arrival_camera(player, &session); // where to pan to
//! // Each tick, before the player acts on the same button press:
//! let actions = triggers.talk(Some(&talker), &session, DELTA);
//! // Each tick, after the player moves and before the camera does:
//! let actions = triggers.update(player, &session, |point| solid_at(point));
//! // When the player dies or leaves the room:
//! let actions = triggers.leave_all();
//! ```
//!
//! `player` is always the hitbox in world pixels, not the hurtbox.
//!
//! `music.rs` also runs the four sound triggers. Use that or the sound actions
//! from here, but not both.

use crate::maps::{Attributes, Entity, Point, Room};
use crate::player::Facing;
use crate::rooms::Body;
use crate::save::{EntityId, Session};

/// The screen, in pixels. Camera nodes mark its centre.
const VIEW: Point = Point { x: 320.0, y: 180.0 };
/// Pixels per unit of a stored camera offset, for triggers and rooms alike.
pub const CAMERA_OFFSET_UNIT: Point = Point { x: 48.0, y: 32.0 };
/// Added to a trigger's ID where the session stores it, because entities and
/// triggers are numbered separately.
const TRIGGER_ID_BASE: i32 = 10_000_000;

/// How much of a trigger type works.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Support {
    /// The trigger's own rules run here and its actions say all there is to do.
    Full,
    /// The trigger's own rules run here, but its action only names something
    /// large that has to exist elsewhere, such as a cutscene.
    Starts(&'static str),
    /// It never acts. Other things ask whether they are inside it.
    Area,
    /// Ignored, for this reason. See [`Triggers::unsupported`].
    Unsupported(&'static str),
}

/// Every trigger type the game loads. All but `stopBoostTrigger` are used by
/// the game's own maps.
pub const TYPES: [(&str, Support); 29] = [
    ("altMusicTrigger", Support::Full),
    ("ambienceParamTrigger", Support::Full),
    ("birdPathTrigger", Support::Starts("the bird's flight")),
    (
        "blackholeStrength",
        Support::Starts("the black hole backdrop"),
    ),
    ("bloomFadeTrigger", Support::Full),
    ("cameraAdvanceTargetTrigger", Support::Full),
    ("cameraOffsetTrigger", Support::Full),
    ("cameraTargetTrigger", Support::Full),
    ("changeRespawnTrigger", Support::Full),
    ("checkpointBlockerTrigger", Support::Area),
    ("creditsTrigger", Support::Starts("the credits")),
    (
        "detachFollowersTrigger",
        Support::Starts("the berries' flight"),
    ),
    ("eventTrigger", Support::Starts("cutscenes")),
    ("goldenBerryCollectTrigger", Support::Area),
    ("interactTrigger", Support::Starts("cutscenes")),
    ("lightFadeTrigger", Support::Full),
    ("lookoutBlocker", Support::Area),
    (
        "minitextboxTrigger",
        Support::Starts("the small text boxes"),
    ),
    (
        "moonGlitchBackgroundTrigger",
        Support::Starts("the screen glitch"),
    ),
    ("musicFadeTrigger", Support::Full),
    ("musicTrigger", Support::Full),
    ("noRefillTrigger", Support::Full),
    ("oshiroTrigger", Support::Starts("the Oshiro chase")),
    ("respawnTargetTrigger", Support::Area),
    (
        "rumbleTrigger",
        Support::Starts("cracks and crumbling walls"),
    ),
    ("spawnFacingTrigger", Support::Area),
    ("stopBoostTrigger", Support::Full),
    ("windAttackTrigger", Support::Starts("the snowballs")),
    ("windTrigger", Support::Full),
];

/// The support for a type, by its name in the map. The game itself skips names
/// it does not know.
pub fn support(name: &str) -> Support {
    TYPES
        .iter()
        .find(|(known, _)| *known == name)
        .map_or(Support::Unsupported("not a Celeste trigger"), |entry| {
            entry.1
        })
}

/// Something for the rest of the game to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Keep the camera this many pixels off the player until told otherwise.
    /// Leaving the trigger does not undo it. Each room starts with
    /// `Room::camera_offset` times [`CAMERA_OFFSET_UNIT`].
    CameraOffset(Point),
    /// Pull the camera towards a point. Sent every tick while it applies.
    CameraAnchor(Anchor),
    /// Stop pulling the camera.
    CameraRelease,
    /// Change the wind. Asking for the pattern that already blows must not
    /// restart it.
    Wind(WindPattern),
    /// Call [`Session::set_respawn`].
    SetRespawn(Point),
    /// Set this session flag.
    SetFlag(String),
    SetCounter {
        key: &'static str,
        value: i32,
    },
    /// Never load this trigger again in this session.
    DoNotLoad(EntityId),
    /// Whether the ground stops refilling dashes.
    NoRefills(bool),
    /// Light and bloom on top of the chapter's own. Sent every tick.
    BloomAdd(f32),
    LightAdd(f32),

    /// Play this music, named by its handle, and store it in the session.
    /// `trigger` tells apart what to remember for [`Action::RestoreMusic`].
    SetMusic {
        trigger: i32,
        track: String,
        progress: Option<i32>,
        /// Remember what is playing now, because it comes back later.
        remember: bool,
    },
    /// Return to the music that played before this trigger's `SetMusic`.
    RestoreMusic {
        trigger: i32,
    },
    /// Play this over the music, or `None` to stop. The session never learns.
    AltMusic(Option<String>),
    /// Set a parameter of the playing music. The session never learns.
    MusicParameter {
        name: String,
        value: f32,
    },
    /// Set a parameter of the ambience, and store it in the session.
    AmbienceParameter {
        name: String,
        value: f32,
    },

    /// End the player's summit launch, if they are in one.
    StopSummitLaunch,
    /// Start the snowballs, unless they are already flying.
    StartSnowballs,
    /// Bring in the angry Oshiro at this point.
    StartOshiro(Point),
    /// Send the angry Oshiro away, if he is here.
    StopOshiro,
    /// Let the waiting bird go, if the room has one.
    ReleaseBird,
    /// Fly every strawberry that follows the player to this point.
    DetachStrawberries {
        target: Point,
        /// Keep them through a room change even when nobody holds them.
        global: bool,
    },
    BlackHole(BlackHole),
    /// Glitch the screen and show the black hole.
    Glitch {
        length: GlitchLength,
        /// Leave the black hole showing afterwards.
        stays: bool,
    },
    /// Stop showing the black hole.
    HideBlackHole,
    /// Shake the ground, then show the cracks and break the
    /// `crumbleWallOnRumble` walls with a world x from `left` to `right`.
    Quake {
        position: Point,
        left: f32,
        right: f32,
    },
    /// Show one of these dialog lines, picked at random.
    Textbox(Vec<String>),
    /// Tell the credits, if they are running, that the player got here.
    CreditsCue(String),
    /// Bring the room's lighting back to the chapter's own, at 4 per second.
    Brighten,
    /// Lay Theo's phone here, standing on this point.
    PlaceTheoPhone(Point),
    /// The talk prompt of the `interactTrigger` with this map ID lights up, or
    /// goes back to idle. Each has its sound: `event:/ui/game/hotspot_main_in`
    /// and `_out`. A prompt that is removed while lit makes neither.
    PromptLit {
        trigger: i32,
        on: bool,
    },
    /// Start a scene. `area` is the trigger's, which some scenes measure from.
    Event {
        event: Event,
        area: Body,
    },
}

impl Action {
    /// Carries out the part of the action that the session stores. Sound is
    /// left out, since the session must not get ahead of what is playing.
    pub fn update_session(&self, session: &mut Session) {
        match self {
            Action::SetRespawn(point) => session.set_respawn((point.x, point.y)),
            Action::SetFlag(flag) => session.set_flag(flag, true),
            Action::SetCounter { key, value } => session.set_counter(key, *value),
            Action::DoNotLoad(id) => {
                session.do_not_load.insert(id.clone());
            }
            Action::NoRefills(on) => session.inventory.no_refills = *on,
            Action::BloomAdd(amount) => session.bloom_base_add = *amount,
            Action::LightAdd(amount) => session.lighting_alpha_add = *amount,
            _ => {}
        }
    }
}

/// A pull on the camera. It works on the camera's top left corner, after the
/// camera offset and before the room's edges.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Anchor {
    pub target: Point,
    /// From 0 for no pull to 1 for all the way, on each axis.
    pub strength: Point,
    pub pulls_x: bool,
    pub pulls_y: bool,
}

impl Anchor {
    pub fn pull(&self, camera: Point) -> Point {
        Point {
            x: match self.pulls_x {
                true => lerp(camera.x, self.target.x, self.strength.x),
                false => camera.x,
            },
            y: match self.pulls_y {
                true => lerp(camera.y, self.target.y, self.strength.y),
                false => camera.y,
            },
        }
    }
}

/// How the wind blows. The meaning of each belongs to the wind itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WindPattern {
    #[default]
    None,
    Left,
    Right,
    LeftStrong,
    RightStrong,
    LeftOnOff,
    RightOnOff,
    LeftOnOffFast,
    RightOnOffFast,
    Alternating,
    /// Left, but only once a strawberry seed is held.
    LeftGemsOnly,
    RightCrazy,
    Down,
    Up,
    Space,
}

const WIND_PATTERNS: [(&str, WindPattern); 15] = [
    ("None", WindPattern::None),
    ("Left", WindPattern::Left),
    ("Right", WindPattern::Right),
    ("LeftStrong", WindPattern::LeftStrong),
    ("RightStrong", WindPattern::RightStrong),
    ("LeftOnOff", WindPattern::LeftOnOff),
    ("RightOnOff", WindPattern::RightOnOff),
    ("LeftOnOffFast", WindPattern::LeftOnOffFast),
    ("RightOnOffFast", WindPattern::RightOnOffFast),
    ("Alternating", WindPattern::Alternating),
    ("LeftGemsOnly", WindPattern::LeftGemsOnly),
    ("RightCrazy", WindPattern::RightCrazy),
    ("Down", WindPattern::Down),
    ("Up", WindPattern::Up),
    ("Space", WindPattern::Space),
];

/// How strongly the black hole backdrop pulls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlackHole {
    Mild,
    Medium,
    High,
    Wild,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlitchLength {
    /// 0.2 seconds.
    Short,
    /// 0.5 seconds.
    Medium,
    /// 1.25 seconds.
    Long,
}

/// A scene that an `eventTrigger` starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    CityEnd,
    OldSiteDreamEnd,
    OldSiteEnd,
    Journal,
    Guestbook,
    Memo,
    Diary,
    SeeTheo,
    /// The same scene with its other dialogue.
    SeeTheoAgain,
    TheoPhone,
    FindTheo,
    TempleReflection,
    BossIntro,
    Reflection,
    SummitEnd,
    EpilogueDoor,
    /// Swap Farewell's first room for its future version.
    GoToFuture,
    GoToPast,
    /// Play the intro only if the `moon_intro` flag is unset and the player is
    /// in the intro jump. Otherwise remove the bird and leave one dash.
    MoonIntro,
    HubIntro,
    /// From now on, fade in the bright backdrop as the player climbs the area.
    HubFadeToBright,
    BadelineHelps,
    Farewell,
    FarewellEnd,
    /// Fade to white and move to the room `end-granny`.
    GoldenEnd,
    FinalRoom {
        /// The first visit, rather than the one after 50 deaths.
        first: bool,
    },
    /// Raise the final flag, with its sound.
    FinalFlag,
    /// Give the golden room its sound and colours.
    GoldenRoom,
}

/// Event names with the session flag that stops each, if any.
/// `cancel_ch5_see_theo` and `ch9_final_room` are not plain scenes, so
/// [`Script::read`] handles them.
const EVENTS: [(&str, Event, Option<&str>); 21] = [
    ("end_city", Event::CityEnd, None),
    ("end_oldsite_dream", Event::OldSiteDreamEnd, None),
    ("end_oldsite_awake", Event::OldSiteEnd, None),
    ("ch5_see_theo", Event::SeeTheo, Some("seeTheoInCrystal")),
    (
        "ch5_found_theo",
        Event::FindTheo,
        Some("foundTheoInCrystal"),
    ),
    (
        "ch5_mirror_reflection",
        Event::TempleReflection,
        Some("reflection"),
    ),
    ("ch6_boss_intro", Event::BossIntro, Some("boss_intro")),
    ("ch6_reflect", Event::Reflection, Some("reflection")),
    ("ch7_summit", Event::SummitEnd, None),
    ("ch8_door", Event::EpilogueDoor, None),
    ("ch9_goto_the_future", Event::GoToFuture, None),
    ("ch9_goto_the_past", Event::GoToPast, None),
    ("ch9_moon_intro", Event::MoonIntro, None),
    ("ch9_hub_intro", Event::HubIntro, Some("hub_intro")),
    ("ch9_hub_transition_out", Event::HubFadeToBright, None),
    (
        "ch9_badeline_helps",
        Event::BadelineHelps,
        Some("badeline_helps"),
    ),
    ("ch9_farewell", Event::Farewell, None),
    ("ch9_ending", Event::FarewellEnd, None),
    ("ch9_end_golden", Event::GoldenEnd, None),
    ("ch9_ding_ding_ding", Event::FinalFlag, None),
    ("ch9_golden_snapshot", Event::GoldenRoom, None),
];

/// What each `interactTrigger` event starts, and whether it happens only once a
/// session.
const TALK_EVENTS: [(&str, (Event, bool)); 8] = [
    ("ch2_poem", (Event::Journal, false)),
    ("ch3_guestbook", (Event::Guestbook, false)),
    ("ch3_memo", (Event::Memo, false)),
    ("ch3_diary", (Event::Diary, false)),
    ("ch5_theo_phone", (Event::TheoPhone, true)),
    ("ch5_mirror_reflection", (Event::TempleReflection, true)),
    ("ch5_see_theo", (Event::SeeTheo, true)),
    ("ch5_see_theo_b", (Event::SeeTheoAgain, true)),
];

/// Counts visits to the final room, which are deaths in it.
const FINAL_ROOM_DEATHS: &str = "final_room_deaths";

/// What an `eventTrigger` does.
#[derive(Clone, Copy, Debug)]
enum Script {
    /// Nothing happens if the flag is set.
    Scene(Event, Option<&'static str>),
    CancelSeeTheo,
    FinalRoom,
}

impl Script {
    fn read(name: &str) -> Option<Script> {
        match name {
            "cancel_ch5_see_theo" => Some(Script::CancelSeeTheo),
            "ch9_final_room" => Some(Script::FinalRoom),
            _ => EVENTS
                .iter()
                .find(|(known, ..)| *known == name)
                .map(|&(_, event, stopped_by)| Script::Scene(event, stopped_by)),
        }
    }
}

/// An area that never acts, for [`Triggers::is_inside`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Area {
    /// Golden berries are collected here.
    GoldenGoal,
    /// Checkpoints touched here do not count.
    CheckpointBlocker,
    /// The camera of a lookout may not overlap this.
    LookoutBlocker,
}

#[derive(Clone)]
enum AreaKind {
    Plain(Area),
    RespawnTarget(Point),
    SpawnFacing(Facing),
}

/// How a value changes across a trigger.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Gradient {
    /// The far value everywhere.
    Flat,
    LeftToRight,
    RightToLeft,
    TopToBottom,
    BottomToTop,
    /// Highest in the middle.
    HorizontalCenter,
    VerticalCenter,
}

const GRADIENTS: [(&str, Gradient); 7] = [
    ("NoEffect", Gradient::Flat),
    ("LeftToRight", Gradient::LeftToRight),
    ("RightToLeft", Gradient::RightToLeft),
    ("TopToBottom", Gradient::TopToBottom),
    ("BottomToTop", Gradient::BottomToTop),
    ("HorizontalCenter", Gradient::HorizontalCenter),
    ("VerticalCenter", Gradient::VerticalCenter),
];

impl Gradient {
    /// How far along the player's centre is, from 0 to 1.
    fn at(self, area: Body, player: Body) -> f32 {
        let (here, middle) = (center(player), center(area));
        let (left, right) = (area.x, area.x + area.width);
        let (top, bottom) = (area.y, area.y + area.height);
        match self {
            Gradient::Flat => 1.0,
            Gradient::LeftToRight => ramp(here.x, left, right),
            Gradient::RightToLeft => ramp(here.x, right, left),
            Gradient::TopToBottom => ramp(here.y, top, bottom),
            Gradient::BottomToTop => ramp(here.y, bottom, top),
            Gradient::HorizontalCenter => {
                ramp(here.x, left, middle.x).min(ramp(here.x, right, middle.x))
            }
            Gradient::VerticalCenter => {
                ramp(here.y, top, middle.y).min(ramp(here.y, bottom, middle.y))
            }
        }
    }
}

/// A value that runs from one end of a trigger to the other.
#[derive(Clone, Copy, Debug)]
struct Fade {
    from: f32,
    to: f32,
    gradient: Gradient,
}

impl Fade {
    fn at(self, area: Body, player: Body) -> f32 {
        lerp(self.from, self.to, self.gradient.at(area, player))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TextboxStart {
    PlayerEnters,
    RoomLoads,
    /// Theo's crystal, carried or thrown, rather than the player.
    TheoEnters,
}

#[derive(Clone)]
enum Kind {
    CameraOffset(Point),
    /// `cameraTargetTrigger` and `cameraAdvanceTargetTrigger`. The second only
    /// adds a strength and gradient for each axis.
    CameraTarget {
        /// Holds the full strength, before the gradients.
        anchor: Anchor,
        gradients: (Gradient, Gradient),
        /// Does nothing once this flag is set.
        delete_flag: Option<String>,
        /// `cameraAdvanceTargetTrigger` does not count when the game works out
        /// where to pan to on arrival.
        pans_on_arrival: bool,
    },
    Wind(WindPattern),
    Respawn(Point),
    NoRefills(bool),
    Bloom(Fade),
    Light(Fade),
    Music {
        track: String,
        progress: Option<i32>,
        resets: bool,
    },
    AltMusic {
        track: String,
        resets: bool,
    },
    MusicFade {
        parameter: String,
        fade: Fade,
    },
    Ambience {
        parameter: String,
        fade: Fade,
    },
    StopBoost,
    WindAttack,
    Oshiro {
        /// Where he comes in, or `None` to send him away.
        arrives: Option<Point>,
    },
    Bird,
    Detach {
        target: Point,
        global: bool,
    },
    BlackHole(BlackHole),
    Glitch {
        length: GlitchLength,
        glitches: bool,
        stays: bool,
    },
    Quake {
        left: f32,
        right: f32,
        /// Only [`Triggers::quake_at`] sets it off.
        manual: bool,
        /// Stays broken for the rest of the session, by way of this flag.
        flag: Option<String>,
    },
    Textbox {
        lines: Vec<String>,
        start: TextboxStart,
        once: bool,
        /// Show it only after exactly this many deaths in the room.
        deaths: Option<i32>,
    },
    Credits(String),
    Event {
        script: Script,
        on_spawn: bool,
    },
}

impl Kind {
    /// Whether it acts only the first time.
    fn is_single_use(&self) -> bool {
        matches!(
            self,
            Kind::WindAttack
                | Kind::Oshiro { .. }
                | Kind::Bird
                | Kind::Glitch { .. }
                | Kind::Quake { .. }
                | Kind::Textbox { .. }
                | Kind::Event { .. }
        )
    }
}

#[derive(Clone)]
struct Trigger {
    /// The ID in the map.
    id: i32,
    /// World pixels.
    area: Body,
    kind: Kind,
    is_inside: bool,
    /// A single-use trigger that has acted.
    is_used: bool,
}

/// The player, as far as talking goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Talker {
    /// The hitbox in world pixels.
    pub body: Body,
    pub on_ground: bool,
    /// In the normal state: not dashing, climbing, swimming or in a scene.
    pub is_free: bool,
    /// No scene has hold of the player, no text box is open and the game is not
    /// frozen. While false, prompts keep the look they have.
    pub shows_prompts: bool,
    /// Talk was pressed. The game remembers a press for 0.08 seconds.
    pub pressed: bool,
}

/// A talk prompt to draw.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Prompt {
    /// Where its foot points, in world pixels.
    pub at: Point,
    /// The player can press Talk, so show the button.
    pub is_lit: bool,
}

/// How long the player must stand by a prompt to light it.
const HOVER_SECONDS: f32 = 0.1;
/// How long the player must stand by before talking again.
const TALK_COOLDOWN: f32 = 0.1;
/// How long a trigger stays after its last scene.
const TALKED_OUT_SECONDS: f32 = 0.25;

/// An `interactTrigger`.
#[derive(Clone)]
struct TalkSpot {
    /// The ID in the map.
    id: i32,
    area: Body,
    prompt_at: Point,
    /// Names in [`TALK_EVENTS`]. Each once-only one gives way to the next.
    events: Vec<String>,
    next: usize,
    /// Seconds until it goes, once it has nothing more to say.
    remaining: Option<f32>,
    cooldown: f32,
    hover_time: f32,
    is_lit: bool,
    /// Goes at the start of the next tick.
    is_finished: bool,
}

impl TalkSpot {
    fn flag(event: &str) -> String {
        format!("it_{event}")
    }

    fn can_be_used_by(&self, talker: &Talker) -> bool {
        talker.is_free
            && talker.on_ground
            && overlaps(self.area, talker.body)
            && talker.body.y + talker.body.height < self.area.y + self.area.height + 4.0
    }

    fn expire(&mut self, session: &Session, delta: f32) {
        if let Some(remaining) = &mut self.remaining {
            *remaining -= delta;
            self.is_finished = *remaining <= 0.0;
        } else {
            // Something else may have set the flag, such as an `eventTrigger`.
            while let Some(event) = self.events.get(self.next)
                && session.flag(&TalkSpot::flag(event))
            {
                self.next += 1;
            }
            self.is_finished = self.next >= self.events.len();
        }
    }

    fn talk(&mut self, actions: &mut Vec<Action>) {
        self.cooldown = TALK_COOLDOWN;
        // The game crashes on a press in the one tick after another trigger has
        // used up the last event. Here nothing happens.
        let Some(name) = self.events.get(self.next) else {
            return;
        };
        // The game accepts an unknown name, and only sets its flag.
        let known = find(&TALK_EVENTS, name);
        actions.extend(known.map(|(event, _)| Action::Event {
            event,
            area: self.area,
        }));
        if known.is_none_or(|(_, once)| once) {
            actions.push(Action::SetFlag(TalkSpot::flag(name)));
            self.next += 1;
            if self.next >= self.events.len() {
                self.remaining = Some(TALKED_OUT_SECONDS);
            }
        }
    }
}

/// The triggers of one loaded room. Load them again on every respawn.
#[derive(Clone)]
pub struct Triggers {
    room: String,
    /// In map order, which is the order they act in.
    triggers: Vec<Trigger>,
    areas: Vec<(Body, AreaKind)>,
    talk_spots: Vec<TalkSpot>,
    /// The ID of the spot the player stands by. Only one at a time.
    talking_to: Option<i32>,
    /// The wind the room starts with.
    room_wind: WindPattern,
    unsupported: Vec<(i32, String)>,
}

impl Triggers {
    /// Reads a room's triggers, leaving out those the session has finished
    /// with. Fails on data that would crash the game.
    pub fn load(room: &Room, session: &Session) -> Result<Triggers, String> {
        let place = Place {
            name: &room.name,
            corner: Point {
                x: room.bounds.x as f32,
                y: room.bounds.y as f32,
            },
            center_y: (room.bounds.y + room.bounds.height / 2) as f32,
            spawns: &room.spawns,
        };
        place.read_all(&room.triggers, &room.wind_pattern, session)
    }

    /// The triggers left out because their type is not supported, as map IDs
    /// and type names.
    pub fn unsupported(&self) -> &[(i32, String)] {
        &self.unsupported
    }

    /// Call once after loading, on every start, respawn and room change.
    /// `player` is where they stand at that moment, which is still in the old
    /// room during a room change.
    pub fn begin(&mut self, player: Option<Body>, session: &Session) -> Vec<Action> {
        let mut actions = Vec::new();
        for spot in &self.talk_spots {
            if spot.events[spot.next] == "ch5_theo_phone" {
                actions.push(Action::PlaceTheoPhone(Point {
                    x: spot.area.x + spot.area.width / 2.0 - 8.0,
                    y: spot.area.y + spot.area.height - 1.0,
                }));
            }
        }
        for trigger in &mut self.triggers {
            match (&trigger.kind, player) {
                (
                    Kind::Event {
                        script,
                        on_spawn: true,
                    },
                    Some(player),
                ) if overlaps(trigger.area, player) => {
                    trigger.is_used = true;
                    run_script(*script, trigger.area, &self.room, session, &mut actions);
                }
                // The player came back from further on.
                (
                    Kind::Event {
                        script: Script::Scene(Event::BadelineHelps, _),
                        ..
                    },
                    Some(player),
                ) if player.x > trigger.area.x + trigger.area.width => trigger.is_used = true,
                (
                    Kind::Textbox {
                        start: TextboxStart::RoomLoads,
                        ..
                    },
                    _,
                ) => trigger.show_textbox(&self.room, session, &mut actions),
                _ => {}
            }
        }
        actions
    }

    /// Call each tick after the player moves, but not during a room change, the
    /// long fall in Reflection, or once the player is dead.
    ///
    /// `is_solid` says whether the pixel at a point is in a solid. It must say
    /// no for floating space blocks.
    pub fn update(
        &mut self,
        player: Body,
        session: &Session,
        is_solid: impl Fn(Point) -> bool,
    ) -> Vec<Action> {
        let mut actions = Vec::new();
        for index in 0..self.triggers.len() {
            let trigger = &mut self.triggers[index];
            let was_inside = trigger.is_inside;
            if overlaps(trigger.area, player) {
                trigger.is_inside = true;
                if !was_inside {
                    trigger.enter(&self.room, session, &is_solid, &mut actions);
                }
                trigger.stay(player, session, &mut actions);
            } else if was_inside {
                self.leave(index, &mut actions);
            }
        }
        actions
    }

    /// Takes the player out of every trigger. Call when they die, or at the
    /// start of a room change.
    pub fn leave_all(&mut self) -> Vec<Action> {
        let mut actions = Vec::new();
        for index in 0..self.triggers.len() {
            if self.triggers[index].is_inside {
                self.leave(index, &mut actions);
            }
        }
        actions
    }

    /// Call each tick that Theo's crystal moves, with its box in world pixels.
    pub fn touch_theo(&mut self, theo: Body, session: &Session) -> Vec<Action> {
        let mut actions = Vec::new();
        for trigger in &mut self.triggers {
            if let Kind::Textbox {
                start: TextboxStart::TheoEnters,
                ..
            } = trigger.kind
                && overlaps(trigger.area, theo)
            {
                trigger.show_textbox(&self.room, session, &mut actions);
            }
        }
        actions
    }

    /// Sets off the manual quakes that reach world x. The lightning breaker
    /// box does this, and the scene where the bird is missed.
    pub fn quake_at(&mut self, x: f32) -> Vec<Action> {
        let mut actions = Vec::new();
        for trigger in &mut self.triggers {
            if let Kind::Quake {
                left,
                right,
                manual: true,
                ..
            } = trigger.kind
                && (left..=right).contains(&x)
            {
                trigger.quake(&mut actions);
            }
        }
        actions
    }

    /// Runs the talk prompts. Call each tick, but not during a room change or
    /// while the game is paused. `talker` is `None` once the player is dead.
    ///
    /// When a room loads, the game does this before it moves the player. After
    /// a room change it does so after, until the next load. The difference is
    /// one tick.
    pub fn talk(&mut self, talker: Option<&Talker>, session: &Session, delta: f32) -> Vec<Action> {
        let mut actions = Vec::new();
        let talking_to = &mut self.talking_to;
        self.talk_spots.retain(|spot| {
            if spot.is_finished && *talking_to == Some(spot.id) {
                *talking_to = None;
            }
            !spot.is_finished
        });
        for spot in &mut self.talk_spots {
            spot.expire(session, delta);

            let near = talker.filter(|talker| {
                spot.can_be_used_by(talker) && talking_to.is_none_or(|id| id == spot.id)
            });
            let shows_prompts = talker.is_some_and(|talker| talker.shows_prompts);
            if let Some(talker) = near {
                *talking_to = Some(spot.id);
                spot.hover_time += delta;
                if talker.pressed && spot.cooldown <= 0.0 {
                    spot.talk(&mut actions);
                }
                spot.cooldown -= delta;
            } else {
                if *talking_to == Some(spot.id) {
                    *talking_to = None;
                }
                if shows_prompts {
                    spot.hover_time = 0.0;
                }
            }

            let is_lit = near.is_some() && spot.hover_time > HOVER_SECONDS;
            if shows_prompts && is_lit != spot.is_lit {
                spot.is_lit = is_lit;
                actions.push(Action::PromptLit {
                    trigger: spot.id,
                    on: is_lit,
                });
            }
        }
        actions
    }

    /// Whether the player stands where they can talk. A press of Talk must then
    /// not jump or dash as well, whatever else the button does.
    pub fn can_talk(&self) -> bool {
        self.talking_to.is_some()
    }

    /// The talk prompts to draw.
    pub fn prompts(&self) -> impl Iterator<Item = Prompt> {
        self.talk_spots.iter().map(|spot| Prompt {
            at: spot.prompt_at,
            is_lit: spot.is_lit,
        })
    }

    /// The fake heart releases only its overlapping target, including on re-entry.
    pub(crate) fn release_heart_target(&mut self, area: crate::solids::Rect) -> Option<Point> {
        let heart = Body {
            x: area.x as f32, y: area.y as f32,
            width: area.width as f32, height: area.height as f32,
        };
        self.triggers.iter_mut().find_map(|trigger| {
            if let Kind::CameraTarget { anchor, .. } = &mut trigger.kind
                && overlaps(trigger.area, heart)
            {
                anchor.strength = Point::default();
                return Some(anchor.target);
            }
            None
        })
    }

    /// Call when the player collects a crystal heart, with its map entity. A
    /// heart with `removeCameraTriggers` takes the room's camera offset
    /// triggers with it until the room loads again. The offset in force stays.
    ///
    /// Hearts that are not in the map, such as the one the Forsaken City birds
    /// make, never do this.
    pub fn collect_heart(&mut self, heart: &Entity) {
        if heart.attributes.bool("removeCameraTriggers") == Some(true) {
            self.triggers
                .retain(|trigger| !matches!(trigger.kind, Kind::CameraOffset(_)));
        }
    }

    /// The camera actions that decide where the camera goes when the player
    /// appears at `player`, on a start, a respawn or a room change. Release the
    /// camera and reset its offset to the room's first.
    ///
    /// The player does not enter the triggers, so the next
    /// [`update`](Triggers::update) sends the same actions again.
    ///
    /// The old room's triggers still count during a room change: carry out
    /// their actions for the same `player` first.
    pub fn arrival_camera(&self, player: Body, session: &Session) -> Vec<Action> {
        let mut actions = Vec::new();
        for trigger in &self.triggers {
            if !overlaps(trigger.area, player) {
                continue;
            }
            match trigger.kind {
                Kind::CameraOffset(offset) => actions.push(Action::CameraOffset(offset)),
                Kind::CameraTarget {
                    pans_on_arrival: true,
                    ..
                } => trigger.stay(player, session, &mut actions),
                _ => {}
            }
        }
        actions
    }

    /// The wind the room starts with. Use it on a start or respawn.
    pub fn room_wind(&self) -> WindPattern {
        self.room_wind
    }

    /// The wind to set when a room change will leave the player at `player`:
    /// that of the first wind trigger there, or else the room's.
    pub fn arrival_wind(&self, player: Body) -> WindPattern {
        self.triggers
            .iter()
            .find_map(|trigger| match trigger.kind {
                Kind::Wind(pattern) if overlaps(trigger.area, player) => Some(pattern),
                _ => None,
            })
            .unwrap_or(self.room_wind)
    }

    /// Whether a box in world pixels overlaps an area of this kind.
    pub fn is_inside(&self, area: Area, body: Body) -> bool {
        self.areas.iter().any(|(bounds, kind)| {
            matches!(kind, AreaKind::Plain(known) if *known == area) && overlaps(*bounds, body)
        })
    }

    /// The point whose nearest spawn becomes the respawn point once a room
    /// change ends. Without one, use the player's position.
    pub fn respawn_target(&self, player: Body) -> Option<Point> {
        self.areas.iter().find_map(|(bounds, kind)| match kind {
            AreaKind::RespawnTarget(target) if overlaps(*bounds, player) => Some(*target),
            _ => None,
        })
    }

    /// The way a player who appears here must face. Without one, they face the
    /// middle of the room.
    pub fn spawn_facing(&self, player: Body) -> Option<Facing> {
        self.areas.iter().find_map(|(bounds, kind)| match kind {
            AreaKind::SpawnFacing(facing) if overlaps(*bounds, player) => Some(*facing),
            _ => None,
        })
    }

    fn leave(&mut self, index: usize, actions: &mut Vec<Action>) {
        self.triggers[index].is_inside = false;
        let trigger = &self.triggers[index];
        match &trigger.kind {
            // Another camera trigger may hold the camera still. One later in
            // the map counts even if the player left it on this same tick; it
            // then releases the camera itself.
            Kind::CameraTarget { .. } => {
                let is_held = self.triggers.iter().any(|other| {
                    other.is_inside && matches!(other.kind, Kind::CameraTarget { .. })
                });
                if !is_held {
                    actions.push(Action::CameraRelease);
                }
            }
            Kind::Music { resets: true, .. } => actions.push(Action::RestoreMusic {
                trigger: trigger.id,
            }),
            Kind::AltMusic { resets: true, .. } => actions.push(Action::AltMusic(None)),
            _ => {}
        }
    }
}

impl Trigger {
    fn enter(
        &mut self,
        room: &str,
        session: &Session,
        is_solid: &impl Fn(Point) -> bool,
        actions: &mut Vec<Action>,
    ) {
        // These two are used up only if they really go off.
        match self.kind {
            Kind::Quake { manual: false, .. } => return self.quake(actions),
            Kind::Textbox {
                start: TextboxStart::PlayerEnters,
                ..
            } => return self.show_textbox(room, session, actions),
            Kind::Quake { .. } | Kind::Textbox { .. } => return,
            _ => {}
        }
        if self.is_used {
            return;
        }
        self.is_used = self.kind.is_single_use();

        actions.push(match &self.kind {
            Kind::CameraOffset(offset) => Action::CameraOffset(*offset),
            Kind::Wind(pattern) => Action::Wind(*pattern),
            Kind::Respawn(target) => {
                let body = Point {
                    y: target.y - 4.0,
                    ..*target
                };
                if is_solid(body) {
                    return;
                }
                Action::SetRespawn(*target)
            }
            Kind::NoRefills(on) => Action::NoRefills(*on),
            Kind::Music {
                track,
                progress,
                resets,
            } => Action::SetMusic {
                trigger: self.id,
                track: track.clone(),
                progress: *progress,
                remember: *resets,
            },
            Kind::AltMusic { track, .. } => Action::AltMusic(Some(track.clone())),
            Kind::StopBoost => Action::StopSummitLaunch,
            Kind::WindAttack => Action::StartSnowballs,
            Kind::Oshiro { arrives } => arrives.map_or(Action::StopOshiro, Action::StartOshiro),
            Kind::Bird => Action::ReleaseBird,
            Kind::Detach { target, global } => Action::DetachStrawberries {
                target: *target,
                global: *global,
            },
            Kind::BlackHole(strength) => Action::BlackHole(*strength),
            Kind::Glitch {
                length,
                glitches: true,
                stays,
            } => Action::Glitch {
                length: *length,
                stays: *stays,
            },
            Kind::Glitch { stays: false, .. } => Action::HideBlackHole,
            Kind::Credits(cue) => Action::CreditsCue(cue.clone()),
            Kind::Event { script, .. } => {
                return run_script(*script, self.area, room, session, actions);
            }
            // The rest act while the player stays, or were handled above.
            Kind::CameraTarget { .. }
            | Kind::Bloom(_)
            | Kind::Light(_)
            | Kind::MusicFade { .. }
            | Kind::Ambience { .. }
            | Kind::Glitch { .. }
            | Kind::Quake { .. }
            | Kind::Textbox { .. } => return,
        });
    }

    fn stay(&self, player: Body, session: &Session, actions: &mut Vec<Action>) {
        actions.push(match &self.kind {
            Kind::CameraTarget {
                anchor,
                gradients: (x, y),
                delete_flag,
                ..
            } => {
                if delete_flag.as_ref().is_some_and(|flag| session.flag(flag)) {
                    return;
                }
                let strength = |full: f32, along: &Gradient| {
                    (full * along.at(self.area, player)).clamp(0.0, 1.0)
                };
                Action::CameraAnchor(Anchor {
                    strength: Point {
                        x: strength(anchor.strength.x, x),
                        y: strength(anchor.strength.y, y),
                    },
                    ..*anchor
                })
            }
            Kind::Bloom(fade) => Action::BloomAdd(fade.at(self.area, player)),
            Kind::Light(fade) => Action::LightAdd(fade.at(self.area, player)),
            Kind::MusicFade { parameter, fade } => Action::MusicParameter {
                name: parameter.clone(),
                value: fade.at(self.area, player),
            },
            Kind::Ambience { parameter, fade } => Action::AmbienceParameter {
                name: parameter.clone(),
                value: fade.at(self.area, player),
            },
            _ => return,
        });
    }

    fn quake(&mut self, actions: &mut Vec<Action>) {
        if let Kind::Quake {
            left, right, flag, ..
        } = &self.kind
            && !self.is_used
        {
            self.is_used = true;
            actions.extend(flag.clone().map(Action::SetFlag));
            actions.push(Action::Quake {
                position: Point {
                    x: self.area.x,
                    y: self.area.y,
                },
                left: *left,
                right: *right,
            });
        }
    }

    fn show_textbox(&mut self, room: &str, session: &Session, actions: &mut Vec<Action>) {
        if let Kind::Textbox {
            lines,
            once,
            deaths,
            ..
        } = &self.kind
            && !self.is_used
            && deaths.is_none_or(|deaths| deaths == session.deaths_in_current_level)
        {
            self.is_used = true;
            actions.push(Action::Textbox(lines.clone()));
            if *once {
                actions.push(Action::DoNotLoad(stored_id(room, self.id)));
            }
        }
    }
}

fn run_script(
    script: Script,
    area: Body,
    room: &str,
    session: &Session,
    actions: &mut Vec<Action>,
) {
    match script {
        Script::Scene(event, stopped_by) => {
            if !stopped_by.is_some_and(|flag| session.flag(flag)) {
                actions.push(Action::Event { event, area });
            }
        }
        Script::CancelSeeTheo => {
            for flag in ["it_ch5_see_theo", "it_ch5_see_theo_b"] {
                actions.push(Action::SetFlag(flag.to_owned()));
            }
            actions.push(Action::SetFlag(format!("ignore_darkness_{room}")));
            actions.push(Action::Brighten);
        }
        Script::FinalRoom => {
            let deaths = session.counter(FINAL_ROOM_DEATHS);
            if deaths == 0 || deaths == 50 {
                let event = Event::FinalRoom { first: deaths == 0 };
                actions.push(Action::Event { event, area });
            }
            actions.push(Action::SetCounter {
                key: FINAL_ROOM_DEATHS,
                value: deaths + 1,
            });
        }
    }
}

/// What the triggers need to know about their room to load.
struct Place<'a> {
    name: &'a str,
    /// Top left, in world pixels.
    corner: Point,
    center_y: f32,
    spawns: &'a [Point],
}

impl Place<'_> {
    fn read_all(
        &self,
        entities: &[Entity],
        room_wind: &str,
        session: &Session,
    ) -> Result<Triggers, String> {
        let mut loaded = Triggers {
            room: self.name.to_owned(),
            triggers: Vec::new(),
            areas: Vec::new(),
            talk_spots: Vec::new(),
            talking_to: None,
            room_wind: find(&WIND_PATTERNS, room_wind)
                .ok_or_else(|| format!("room {:?}: unknown wind {room_wind:?}", self.name))?,
            unsupported: Vec::new(),
        };
        for entity in entities {
            if session
                .do_not_load
                .contains(&stored_id(self.name, entity.id))
            {
                continue;
            }
            let area = Body {
                x: self.corner.x + entity.position.x,
                y: self.corner.y + entity.position.y,
                width: entity.width as f32,
                height: entity.height as f32,
            };
            if let Support::Unsupported(_) = support(&entity.name) {
                loaded.unsupported.push((entity.id, entity.name.clone()));
            } else if entity.name == "interactTrigger" {
                loaded
                    .talk_spots
                    .extend(self.read_talk_spot(entity, area, session));
            } else if let Some(kind) = self.read_area(entity)? {
                loaded.areas.push((area, kind));
            } else {
                let kind = self.read_kind(entity, area)?;
                let is_finished = match &kind {
                    Kind::CameraTarget {
                        delete_flag: Some(flag),
                        ..
                    }
                    | Kind::Quake {
                        flag: Some(flag), ..
                    } => session.flag(flag),
                    _ => false,
                };
                if !is_finished {
                    loaded.triggers.push(Trigger {
                        id: entity.id,
                        area,
                        kind,
                        is_inside: false,
                        is_used: false,
                    });
                }
            }
        }
        Ok(loaded)
    }

    /// `None` once the session has heard all it has to say.
    fn read_talk_spot(&self, entity: &Entity, area: Body, session: &Session) -> Option<TalkSpot> {
        let mut events = vec![text(&entity.attributes, "event")];
        let more = (2..100).map(|number| text(&entity.attributes, &format!("event_{number}")));
        events.extend(more.take_while(|event| !event.is_empty()));
        let next = events
            .iter()
            .filter(|event| session.flag(&TalkSpot::flag(event)))
            .count();
        (next < events.len()).then(|| TalkSpot {
            id: entity.id,
            area,
            prompt_at: match entity.nodes.first() {
                Some(node) => self.world(*node),
                None => Point {
                    x: area.x + (entity.width / 2) as f32,
                    y: area.y,
                },
            },
            events,
            next,
            remaining: None,
            cooldown: 0.0,
            hover_time: 0.0,
            is_lit: false,
            is_finished: false,
        })
    }

    fn read_area(&self, entity: &Entity) -> Result<Option<AreaKind>, String> {
        Ok(Some(match entity.name.as_str() {
            "goldenBerryCollectTrigger" => AreaKind::Plain(Area::GoldenGoal),
            "checkpointBlockerTrigger" => AreaKind::Plain(Area::CheckpointBlocker),
            "lookoutBlocker" => AreaKind::Plain(Area::LookoutBlocker),
            "respawnTargetTrigger" => AreaKind::RespawnTarget(self.first_node(entity)?),
            "spawnFacingTrigger" => {
                let facings = [("Right", Facing::Right), ("Left", Facing::Left)];
                AreaKind::SpawnFacing(
                    find(&facings, &text(&entity.attributes, "facing"))
                        .ok_or_else(|| self.fault(entity, "has no usable facing"))?,
                )
            }
            _ => return Ok(None),
        }))
    }

    fn read_kind(&self, entity: &Entity, area: Body) -> Result<Kind, String> {
        let attributes = &entity.attributes;
        let float = |key| attributes.float(key).unwrap_or(0.0);
        let flag = |key, default| attributes.bool(key).unwrap_or(default);
        let gradient = |key| choice(attributes, key, &GRADIENTS, Gradient::Flat);
        let fade = |from, to, along| Fade {
            from: float(from),
            to: float(to),
            gradient: gradient(along),
        };

        Ok(match entity.name.as_str() {
            "cameraOffsetTrigger" => Kind::CameraOffset(Point {
                x: float("cameraX") * CAMERA_OFFSET_UNIT.x,
                y: float("cameraY") * CAMERA_OFFSET_UNIT.y,
            }),
            "cameraTargetTrigger" => {
                let strength = float("lerpStrength");
                let along = gradient("positionMode");
                Kind::CameraTarget {
                    anchor: self.anchor(entity, (strength, strength))?,
                    gradients: (along, along),
                    delete_flag: Some(text(attributes, "deleteFlag"))
                        .filter(|flag| !flag.is_empty()),
                    pans_on_arrival: true,
                }
            }
            "cameraAdvanceTargetTrigger" => Kind::CameraTarget {
                anchor: self.anchor(entity, (float("lerpStrengthX"), float("lerpStrengthY")))?,
                gradients: (gradient("positionModeX"), gradient("positionModeY")),
                delete_flag: None,
                pans_on_arrival: false,
            },
            "windTrigger" => Kind::Wind(choice(
                attributes,
                "pattern",
                &WIND_PATTERNS,
                WindPattern::None,
            )),
            "changeRespawnTrigger" => {
                let near = match entity.nodes.first() {
                    Some(node) => self.world(*node),
                    None => center(area),
                };
                Kind::Respawn(
                    self.nearest_spawn(near)
                        .ok_or_else(|| self.fault(entity, "is in a room with no spawns"))?,
                )
            }
            "noRefillTrigger" => Kind::NoRefills(flag("state", false)),
            "bloomFadeTrigger" => Kind::Bloom(fade("bloomAddFrom", "bloomAddTo", "positionMode")),
            "lightFadeTrigger" => Kind::Light(fade("lightAddFrom", "lightAddTo", "positionMode")),
            "musicTrigger" => Kind::Music {
                track: text(attributes, "track"),
                progress: attributes.int("progress").filter(|&progress| progress != 0),
                resets: flag("resetOnLeave", true),
            },
            "altMusicTrigger" => Kind::AltMusic {
                track: text(attributes, "track"),
                resets: flag("resetOnLeave", true),
            },
            "musicFadeTrigger" => Kind::MusicFade {
                parameter: Some(text(attributes, "parameter"))
                    .filter(|name| !name.is_empty())
                    .unwrap_or_else(|| "fade".to_owned()),
                fade: Fade {
                    from: float("fadeA"),
                    to: attributes.float("fadeB").unwrap_or(1.0),
                    // Two directions only, and this one is case-sensitive.
                    gradient: match attributes.text("direction").as_deref() {
                        None | Some("leftToRight") => Gradient::LeftToRight,
                        Some(_) => Gradient::TopToBottom,
                    },
                },
            },
            "ambienceParamTrigger" => Kind::Ambience {
                parameter: text(attributes, "parameter"),
                fade: fade("from", "to", "direction"),
            },
            "stopBoostTrigger" => Kind::StopBoost,
            "windAttackTrigger" => Kind::WindAttack,
            "oshiroTrigger" => Kind::Oshiro {
                arrives: flag("state", true).then_some(Point {
                    x: self.corner.x - 32.0,
                    y: self.center_y,
                }),
            },
            "birdPathTrigger" => Kind::Bird,
            "detachFollowersTrigger" => Kind::Detach {
                target: entity
                    .nodes
                    .first()
                    .map_or(Point::default(), |node| self.world(*node)),
                global: flag("global", true),
            },
            "blackholeStrength" => {
                let strengths = [
                    ("Mild", BlackHole::Mild),
                    ("Medium", BlackHole::Medium),
                    ("High", BlackHole::High),
                    ("Wild", BlackHole::Wild),
                ];
                Kind::BlackHole(choice(attributes, "strength", &strengths, BlackHole::Mild))
            }
            "moonGlitchBackgroundTrigger" => {
                let lengths = [
                    ("Short", GlitchLength::Short),
                    ("Medium", GlitchLength::Medium),
                    ("Long", GlitchLength::Long),
                ];
                Kind::Glitch {
                    length: choice(attributes, "duration", &lengths, GlitchLength::Short),
                    glitches: flag("glitch", true),
                    stays: flag("stay", false),
                }
            }
            "rumbleTrigger" => {
                let (left, right) = match entity.nodes[..] {
                    [first, second, ..] => {
                        let (a, b) = (self.world(first).x, self.world(second).x);
                        (a.min(b), a.max(b))
                    }
                    _ => (0.0, 0.0),
                };
                let id = stored_id(self.name, entity.id);
                Kind::Quake {
                    left,
                    right,
                    manual: flag("manualTrigger", false),
                    flag: flag("persistent", false).then(|| format!("{}:{}", id.level, id.id)),
                }
            }
            "minitextboxTrigger" => {
                let starts = [
                    ("OnPlayerEnter", TextboxStart::PlayerEnters),
                    ("OnLevelStart", TextboxStart::RoomLoads),
                    ("OnTheoEnter", TextboxStart::TheoEnters),
                ];
                Kind::Textbox {
                    // The game trims each line's name when it looks it up.
                    lines: text(attributes, "dialog_id")
                        .split(',')
                        .map(|line| line.trim().to_owned())
                        .collect(),
                    start: choice(attributes, "mode", &starts, TextboxStart::PlayerEnters),
                    once: flag("only_once", false),
                    deaths: attributes.int("death_count").filter(|&count| count >= 0),
                }
            }
            "creditsTrigger" => Kind::Credits(text(attributes, "event")),
            "eventTrigger" => {
                let name = text(attributes, "event");
                Kind::Event {
                    script: Script::read(&name).ok_or_else(|| {
                        self.fault(entity, &format!("has unknown event {name:?}"))
                    })?,
                    on_spawn: flag("onSpawn", false),
                }
            }
            name => unreachable!("{name} is in TYPES but is never read"),
        })
    }

    fn anchor(&self, entity: &Entity, strength: (f32, f32)) -> Result<Anchor, String> {
        let middle = self.first_node(entity)?;
        let only = |key| entity.attributes.bool(key).unwrap_or(false);
        let (x_only, y_only) = (only("xOnly"), only("yOnly"));
        Ok(Anchor {
            target: Point {
                x: middle.x - VIEW.x / 2.0,
                y: middle.y - VIEW.y / 2.0,
            },
            strength: Point {
                x: strength.0,
                y: strength.1,
            },
            // Setting both means neither, as in the game.
            pulls_x: x_only || !y_only,
            pulls_y: y_only || !x_only,
        })
    }

    fn world(&self, local: Point) -> Point {
        Point {
            x: self.corner.x + local.x,
            y: self.corner.y + local.y,
        }
    }

    fn first_node(&self, entity: &Entity) -> Result<Point, String> {
        match entity.nodes.first() {
            Some(node) => Ok(self.world(*node)),
            None => Err(self.fault(entity, "has no node")),
        }
    }

    /// The first of equally near ones wins.
    fn nearest_spawn(&self, near: Point) -> Option<Point> {
        let distance = |spawn: &Point| (spawn.x - near.x).powi(2) + (spawn.y - near.y).powi(2);
        self.spawns
            .iter()
            .copied()
            .min_by(|a, b| distance(a).total_cmp(&distance(b)))
    }

    fn fault(&self, entity: &Entity, what: &str) -> String {
        let (room, name, id) = (self.name, &entity.name, entity.id);
        format!("room {room:?}: {name} {id} {what}")
    }
}

/// The ID the session stores for a trigger.
fn stored_id(room: &str, id: i32) -> EntityId {
    EntityId::new(room, id + TRIGGER_ID_BASE)
}

fn text(attributes: &Attributes, key: &str) -> String {
    attributes.text(key).unwrap_or_default().into_owned()
}

/// Looks up a name the way the game reads its enums, which ignores case.
fn find<T: Copy>(names: &[(&str, T)], name: &str) -> Option<T> {
    names
        .iter()
        .find(|(known, _)| known.eq_ignore_ascii_case(name))
        .map(|&(_, value)| value)
}

fn choice<T: Copy>(attributes: &Attributes, key: &str, names: &[(&str, T)], default: T) -> T {
    find(names, &text(attributes, key)).unwrap_or(default)
}

/// Works in double precision, as the game's runtime does between two stores.
/// Single precision gives a different last bit.
pub(crate) fn lerp(from: f32, to: f32, by: f32) -> f32 {
    let (from, to, by) = (f64::from(from), f64::from(to), f64::from(by));
    (from + (to - from) * by) as f32
}

/// Where `value` is on the way from `start` to `end`, from 0 to 1. `end` may be
/// the smaller one.
fn ramp(value: f32, start: f32, end: f32) -> f32 {
    ((value - start) / (end - start)).clamp(0.0, 1.0)
}

fn center(body: Body) -> Point {
    Point {
        x: body.x + body.width / 2.0,
        y: body.y + body.height / 2.0,
    }
}

/// Touching edges do not count.
fn overlaps(a: Body, b: Body) -> bool {
    a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::maps::Value;

    const SPAWNS: [Point; 2] = [
        Point {
            x: 1010.0,
            y: 100.0,
        },
        Point {
            x: 1300.0,
            y: 100.0,
        },
    ];

    /// A trigger in a room whose corner is at (1000, 0).
    fn placed(name: &str, x: f32, width: i32, attributes: &[(&str, Value)]) -> Entity {
        let attributes = attributes
            .iter()
            .map(|(key, value)| ((*key).to_owned(), value.clone()));
        Entity {
            name: name.to_owned(),
            id: 7,
            position: Point { x, y: 0.0 },
            width,
            height: 180,
            origin: Point::default(),
            nodes: vec![Point { x: 300.0, y: 90.0 }],
            attributes: Attributes(attributes.collect()),
        }
    }

    fn load(entities: &[Entity], session: &Session) -> Triggers {
        let place = Place {
            name: "a",
            corner: Point { x: 1000.0, y: 0.0 },
            center_y: 90.0,
            spawns: &SPAWNS,
        };
        place.read_all(entities, "None", session).unwrap()
    }

    /// The player's hitbox, centred on a world x.
    fn at(x: f32) -> Body {
        Body {
            x: x - 4.0,
            y: 80.0,
            width: 8.0,
            height: 11.0,
        }
    }

    fn number(value: f32) -> Value {
        Value::Float(value)
    }

    fn word(value: &str) -> Value {
        Value::Text(value.to_owned())
    }

    #[test]
    fn overlapping_camera_targets_release_the_camera_only_after_the_last() {
        let strength = [("lerpStrength", number(0.5))];
        let session = Session::default();
        let mut triggers = load(
            &[
                placed("cameraTargetTrigger", 0.0, 100, &strength),
                placed("cameraTargetTrigger", 50.0, 100, &strength),
            ],
            &session,
        );
        let mut step = |x| triggers.update(at(x), &session, |_| false);
        let anchor = Action::CameraAnchor(Anchor {
            target: Point { x: 1140.0, y: 0.0 },
            strength: Point { x: 0.5, y: 0.5 },
            pulls_x: true,
            pulls_y: true,
        });
        assert_eq!(step(1025.0), [anchor.clone()]);
        assert_eq!(step(1075.0), [anchor.clone(), anchor.clone()]);
        assert_eq!(step(1125.0), [anchor]);
        assert_eq!(step(1200.0), [Action::CameraRelease]);
        assert_eq!(step(1200.0), []);
        // Leaving both on one tick releases it once.
        step(1075.0);
        assert_eq!(step(1200.0), [Action::CameraRelease]);
    }

    #[test]
    fn an_anchor_pulls_only_the_axes_it_names() {
        let pull = |x_only, y_only| {
            let axes = [
                ("xOnly", Value::Bool(x_only)),
                ("yOnly", Value::Bool(y_only)),
            ];
            let place = Place {
                name: "a",
                corner: Point::default(),
                center_y: 0.0,
                spawns: &[],
            };
            let anchor = place
                .anchor(&placed("cameraTargetTrigger", 0.0, 8, &axes), (0.5, 0.5))
                .unwrap();
            let camera = anchor.pull(Point { x: 0.0, y: 100.0 });
            (camera.x, camera.y)
        };
        assert_eq!(pull(false, false), (70.0, 50.0));
        assert_eq!(pull(true, false), (70.0, 100.0));
        assert_eq!(pull(false, true), (0.0, 50.0));
        assert_eq!(pull(true, true), (70.0, 50.0));
    }

    #[test]
    fn a_talk_spot_moves_through_its_events_and_then_goes() {
        let mut session = Session::default();
        let events = [
            ("event", word("ch5_see_theo")),
            ("event_2", word("ch5_see_theo_b")),
        ];
        let spot = [placed("interactTrigger", 0.0, 100, &events)];
        let mut triggers = load(&spot, &session);
        let talker = Talker {
            body: at(1050.0),
            on_ground: true,
            is_free: true,
            shows_prompts: true,
            pressed: true,
        };
        let mut started = Vec::new();
        // Holding the button talks again only after the cooldown.
        for _ in 0..60 {
            for action in triggers.talk(Some(&talker), &session, 1.0 / 60.0) {
                action.update_session(&mut session);
                if let Action::Event { event, .. } = action {
                    started.push(event);
                }
            }
        }
        assert_eq!(started, [Event::SeeTheo, Event::SeeTheoAgain]);
        assert_eq!(triggers.prompts().count(), 0);
        assert!(!triggers.can_talk());
        assert_eq!(load(&spot, &session).prompts().count(), 0);
    }

    #[test]
    fn a_blocked_respawn_point_is_not_set() {
        let session = Session::default();
        let trigger = [placed("changeRespawnTrigger", 0.0, 100, &[])];
        let enter = |solid| load(&trigger, &session).update(at(1050.0), &session, |_| solid);
        assert_eq!(enter(true), []);
        assert_eq!(enter(false), [Action::SetRespawn(SPAWNS[1])]);
    }

    #[test]
    fn a_one_time_text_box_waits_for_its_death_count_and_never_reloads() {
        let mut session = Session::default();
        let attributes = [
            ("mode", word("OnLevelStart")),
            ("dialog_id", word("one, two ")),
            ("only_once", Value::Bool(true)),
            ("death_count", Value::Int(2)),
        ];
        let trigger = [placed("minitextboxTrigger", 0.0, 100, &attributes)];
        assert_eq!(load(&trigger, &session).begin(None, &session), []);

        session.deaths_in_current_level = 2;
        let actions = load(&trigger, &session).begin(None, &session);
        assert_eq!(
            actions[0],
            Action::Textbox(vec!["one".into(), "two".into()])
        );
        for action in &actions {
            action.update_session(&mut session);
        }
        assert_eq!(load(&trigger, &session).begin(None, &session), []);
    }

    #[test]
    fn a_spawn_event_does_not_fire_again_on_the_first_tick() {
        let session = Session::default();
        let attributes = [
            ("event", word("ch9_final_room")),
            ("onSpawn", Value::Bool(true)),
        ];
        let mut triggers = load(&[placed("eventTrigger", 0.0, 100, &attributes)], &session);
        assert_eq!(triggers.begin(Some(at(1050.0)), &session).len(), 2);
        assert_eq!(triggers.update(at(1050.0), &session, |_| false), []);
    }

    #[test]
    fn a_fake_heart_only_releases_its_own_camera_target() {
        let strength = [("lerpStrength", number(1.0))];
        let session = Session::default();
        let mut triggers = load(
            &[
                placed("cameraTargetTrigger", 0.0, 100, &strength),
                placed("cameraTargetTrigger", 50.0, 100, &strength),
            ],
            &session,
        );
        let area = crate::solids::Rect::new(1020, 80, 16, 16);
        assert!(triggers.release_heart_target(area).is_some());
        let actions = triggers.update(at(1075.0), &session, |_| false);
        let [Action::CameraAnchor(first), Action::CameraAnchor(second)] = &actions[..] else {
            panic!("expected both anchors");
        };
        assert_eq!(first.strength, Point::default());
        assert_eq!(second.strength, Point { x: 1.0, y: 1.0 });
    }
}
