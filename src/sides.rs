//! The way out of a side that ends at its crystal heart, as in Celeste 1.4:
//! every B-side and C-side, and the A-side of the Core.
//!
//! [`crate::collectibles`] owns the heart itself. What it leaves to the level
//! goes through [`HeartEnding`], which finishes the side in the save:
//!
//! ```ignore
//! let mut ending = HeartEnding::find(&map, area);
//! // In each tick of the level, for each effect of the collectibles in order:
//! for step in ending.follow(&effect, &mut save, &mut timer, &following, facts) { ... }
//! // And then once, unless the tick is part of a pause:
//! ending.update();
//! ```
//!
//! After [`Step::Leave`], a [`Homecoming`] runs from the level to the chapter
//! panel: the picture of the finished chapter, the postcards for the C-sides
//! and variants, and the panel counting up what is new. Call
//! [`Homecoming::tick`] once a tick until it returns [`Step::Arrive`], draw
//! what [`Homecoming::view`] shows, and only then open the menu.
//!
//! [`Homecoming`] also serves a player who gives up. That is how a cassette
//! opens the B-side on the panel. A-sides that end with a story scene come
//! home the same way, except the interludes, which have no picture, and the
//! Summit, whose picture leads to the credits.
//!
//! Not ported: rumble and achievements. The host draws: this gives numbers,
//! not images. Saving and loading are taken to be over within a tick, which
//! gives the original's shortest times.

use std::f32::consts::{FRAC_PI_2, PI};

use crate::collectibles;
use crate::maps::{Entity, Map, Point, Room};
use crate::player::DELTA;
use crate::save::{
    AreaKey, AreaMode, AreaModeStats, CHAPTERS, EntityId, LevelTimer, MapFacts, SaveData,
    format_chapter_time, format_file_time,
};
use crate::settings::{Settings, SpeedrunClock};

const CORE: usize = 9;
const SUMMIT: usize = 7;
/// Seconds that the snow shows before the picture, however fast it loads.
const SNOW_TIME: f32 = 3.3;
/// How long a fade between two scenes takes.
const WIPE_TIME: f32 = 0.5;
const UNLOCK_B_SIDE: &str = "event:/ui/postgame/unlock_bside";

/// Something for the rest of the game to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// The berries behind the player play their collection. The save already
    /// has them.
    CollectFollowers,
    /// Cut off every sound on `bus:/gameplay_sfx`.
    StopGameplaySounds,
    /// End the level, and begin a [`Homecoming`].
    Leave,
    /// Write the save file.
    SaveFile,
    /// Write the settings.
    SaveSettings,
    Sound(&'static str),
    StopSound(&'static str),
    Music(&'static str),
    /// Without an event, silence.
    Ambience(Option<&'static str>),
    /// Set `end` to 1 on the music that is playing.
    EndMusic,
    /// The panel is the player's. If `advance`, the map moves on to the next
    /// chapter at once, as the wait for that is over.
    Arrive {
        advance: bool,
    },
    /// The Summit's own picture has faded to black: enter the credits directly
    /// with the same completed session, without a map panel or count-up.
    Credits,
}

// ---------------------------------------------------------------------------
// In the level
// ---------------------------------------------------------------------------

/// The end of a side at its heart.
#[derive(Clone, Debug)]
pub struct HeartEnding {
    /// The room that holds the heart.
    pub room: String,
    pub heart: Entity,
    wipe: Option<Wipe>,
}

impl HeartEnding {
    /// The heart in `map` that ends the side, if one does. The others give the
    /// level back to the player.
    pub fn find(map: &Map, area: AreaKey) -> Option<HeartEnding> {
        if area.mode == AreaMode::Normal && area.id != CORE {
            return None;
        }
        let is_real = |entity: &&Entity| {
            entity.name == "blackGem" && !entity.attributes.bool("fake").unwrap_or(false)
        };
        let find = |room: &Room| {
            let heart = room.entities.iter().find(is_real)?;
            Some(HeartEnding {
                room: room.name.clone(),
                heart: heart.clone(),
                wipe: None,
            })
        };
        map.rooms.iter().find_map(find)
    }

    /// Does the level's part of an effect. `following` are the berries behind
    /// the player, each with whether it is golden.
    #[must_use]
    pub fn follow(
        &mut self,
        effect: &collectibles::Effect,
        save: &mut SaveData,
        timer: &mut LevelTimer,
        following: &[(EntityId, bool)],
        facts: MapFacts<'_>,
    ) -> Vec<Step> {
        use collectibles::Effect;
        match effect {
            Effect::CollectFollowers => {
                for (berry, golden) in following {
                    save.collect_strawberry(berry.clone(), *golden);
                }
                vec![Step::CollectFollowers]
            }
            Effect::AreaCompleted => {
                timer.stopped = true;
                save.complete_area(timer, following.iter().cloned(), facts);
                Vec::new()
            }
            Effect::FadeOut(seconds) => {
                self.wipe = Some(Wipe::new(false, *seconds));
                Vec::new()
            }
            Effect::ChapterFinished => {
                vec![Step::StopGameplaySounds, Step::Ambience(None), Step::Leave]
            }
            _ => Vec::new(),
        }
    }

    /// Advances the fade, at the end of every tick of the level. It runs on
    /// real time, and moves in the tick that starts it: the heart holds the
    /// level still by then, and a still level updates its fade last.
    pub fn update(&mut self) {
        if let Some(wipe) = &mut self.wipe {
            wipe.update();
        }
    }

    /// How black the screen is.
    pub fn darkness(&self) -> f32 {
        self.wipe.map_or(0.0, |wipe| wipe.darkness())
    }

    /// How far the fade has got, from 0 to 1.
    pub fn fade(&self) -> Option<f32> {
        self.wipe.map(|wipe| wipe.progress)
    }
}

// ---------------------------------------------------------------------------
// The way home
// ---------------------------------------------------------------------------

/// How the level ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Completed,
    GaveUp,
}

/// The menu buttons that went down in this tick, and where the player points.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Press {
    pub confirm: bool,
    /// Enter, or Start on a controller. It ends the count on the panel.
    pub skip: bool,
    /// Each from -1 to 1. It moves the finished chapter's picture about.
    pub aim: (f32, f32),
}

/// What shows. Everything lies in pixels of a 1920 by 1080 screen.
#[derive(Debug)]
pub enum View<'a> {
    /// Snow on black.
    Snow,
    Picture(&'a Picture),
    /// Snow on black, with a postcard when one is due.
    Loading(Option<&'a Postcard>),
    /// The chapter panel, with these numbers instead of the save's.
    Panel(&'a Tally),
}

/// The snow in front of everything. Its flakes are the host's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Snow {
    pub alpha: f32,
    /// Speed and direction. Flakes stretch along it when it is longer than 1.
    pub direction: Point,
}

impl Snow {
    /// As it is on the map.
    pub(crate) const CALM: Snow = Snow {
        alpha: 1.0,
        direction: Point { x: -1.0, y: 0.0 },
    };
}

#[derive(Debug)]
enum Scene {
    Leaving {
        time: f32,
        /// `None` until the first tick asks for it.
        saving: Option<Saving>,
    },
    Picture(Picture),
    Loading(Loading),
    Panel(Box<Tally>),
    /// Summit A's black fade is over. The host starts the credits next.
    Credits,
}

/// The way from the end of a level to the chapter panel.
#[derive(Debug)]
pub struct Homecoming {
    outcome: Outcome,
    scene: Scene,
    snow: Snow,
    wipe: Option<Wipe>,
    /// How many berries the chapter's A-side has.
    berries: i32,
    /// The words on the picture, and those on the panel for a new B-side.
    picture_title: Option<Title>,
    tab_title: Title,
    chapter_time: String,
    file_time: String,
    /// Summit A's picture fades straight into the credits. No panel follows.
    credits: bool,
}

impl Homecoming {
    /// `save` still holds the session that ended. `facts` are those of its
    /// map, and `berries` is the number of berries in the chapter's A-side.
    /// `words` finds the clean text of a dialog key. The steps are due at once.
    pub fn new(
        save: &SaveData,
        outcome: Outcome,
        facts: MapFacts<'_>,
        berries: usize,
        words: impl Fn(&str) -> String,
    ) -> (Homecoming, Vec<Step>) {
        let session = save.session();
        let AreaKey { id, mode } = session.area;
        let completed = outcome == Outcome::Completed;
        let credits = completed && id == SUMMIT && mode == AreaMode::Normal;
        let mut steps = Vec::new();
        if completed {
            steps.push(Step::Music(match mode {
                AreaMode::Normal if id == SUMMIT => "event:/music/menu/complete_summit",
                AreaMode::Normal => "event:/music/menu/complete_area",
                _ => "event:/music/menu/complete_bside",
            }));
            steps.push(Step::Ambience(None));
        }
        let key = match mode {
            _ if session.is_full_clear(facts) => "areacomplete_Normal_fullclear",
            AreaMode::Normal => "areacomplete_Normal",
            AreaMode::BSide => "areacomplete_BSide",
            AreaMode::CSide => "areacomplete_CSide",
        };
        let homecoming = Homecoming {
            outcome,
            scene: Scene::Leaving {
                time: 0.0,
                saving: None,
            },
            snow: if completed {
                Snow {
                    direction: Point { x: 0.0, y: 16.0 },
                    ..Snow::CALM
                }
            } else {
                Snow::CALM
            },
            // Giving up has faded to snow already, in the level.
            wipe: completed.then(|| Wipe::new(true, WIPE_TIME)),
            berries: berries as i32,
            // The Summit's picture has no words, on any side.
            picture_title: (id != SUMMIT).then(|| Title::new(&words(key))),
            tab_title: Title::new(&words("OVERWORLD_REMIX_UNLOCKED")),
            chapter_time: format_chapter_time(session.time),
            file_time: format_file_time(save.time),
            credits,
        };
        (homecoming, steps)
    }

    /// Runs one tick. `settings` gains the variants when the file earns them.
    ///
    /// The session has to stay in `save` until [`Step::Arrive`], because it
    /// holds the records that the panel counts up from.
    #[must_use]
    pub fn tick(&mut self, press: Press, save: &SaveData, settings: &mut Settings) -> Vec<Step> {
        let mut steps = Vec::new();
        // Wipes update after everything else, and first move in the tick after
        // the one that starts them.
        let mut wipe_out = false;
        let mut next = None;
        match &mut self.scene {
            Scene::Leaving { time, saving } => {
                *time += DELTA;
                let is_saved = match saving {
                    None => {
                        steps.push(Step::SaveFile);
                        *saving = Some(Saving::default());
                        false
                    }
                    Some(saving) => !saving.update(),
                };
                if is_saved && self.outcome == Outcome::GaveUp {
                    next = Some(Scene::Loading(Loading::default()));
                } else if is_saved && *time >= SNOW_TIME {
                    steps.push(Step::EndMusic);
                    next = Some(Scene::Picture(Picture::new(
                        self.picture_title.take(),
                        std::mem::take(&mut self.chapter_time),
                        std::mem::take(&mut self.file_time),
                    )));
                }
            }
            Scene::Picture(picture) => wipe_out = picture.update(press, &mut self.snow),
            Scene::Loading(loading) => {
                if loading.update(press.confirm, save, settings, &mut steps) {
                    steps.push(Step::Music("event:/music/menu/level_select"));
                    steps.push(Step::Ambience(Some("event:/env/amb/worldmap")));
                    let advance = self.outcome == Outcome::Completed && save.should_advance();
                    let title = std::mem::take(&mut self.tab_title);
                    let tally = Tally::new(save, self.berries, advance, title);
                    next = Some(Scene::Panel(Box::new(tally)));
                }
            }
            Scene::Panel(tally) => {
                let has_clock = settings.speedrun_clock != SpeedrunClock::Off;
                if tally.update(press.skip, has_clock, &mut steps) {
                    let advance = tally.advance;
                    steps.push(Step::Arrive { advance });
                }
            }
            Scene::Credits => {}
        }
        if let Some(wipe) = &mut self.wipe
            && wipe.update()
        {
            if !wipe.wipes_in {
                if self.credits {
                    // Summit A alone fades to black with no new outgoing snow,
                    // and its result has no map panel or count-up.
                    steps.push(Step::Credits);
                    next = Some(Scene::Credits);
                } else {
                    self.snow = Snow::CALM;
                    next = Some(Scene::Loading(Loading::default()));
                }
            }
            self.wipe = None;
        }
        if wipe_out {
            self.wipe = Some(Wipe::new(false, WIPE_TIME));
        }
        if let Some(scene) = next {
            let wipes_in = matches!(scene, Scene::Panel(_));
            self.wipe = wipes_in.then(|| Wipe::new(true, WIPE_TIME));
            self.scene = scene;
        }
        steps
    }

    pub fn view(&self) -> View<'_> {
        match &self.scene {
            Scene::Leaving { .. } => View::Snow,
            Scene::Picture(picture) => View::Picture(picture),
            Scene::Loading(loading) => View::Loading(loading.card.as_ref()),
            Scene::Panel(tally) => View::Panel(tally),
            Scene::Credits => View::Snow,
        }
    }

    /// Whether this is Summit A's picture, which leads to the credits.
    pub fn leads_to_credits(&self) -> bool {
        self.credits
    }

    pub fn snow(&self) -> Snow {
        self.snow
    }

    /// The map's calm snow, as it comes in over the picture that goes.
    pub fn next_snow(&self) -> Option<Snow> {
        if self.credits {
            // Summit A alone uses a black fade without new outgoing snow.
            return None;
        }
        let wipe = self.wipe.filter(|wipe| !wipe.wipes_in)?;
        Some(Snow {
            alpha: wipe.progress,
            ..Snow::CALM
        })
    }

    /// Whether the wipe that the map opens with is still there.
    pub(crate) fn is_opening(&self) -> bool {
        self.wipe.is_some_and(|wipe| wipe.wipes_in)
    }

    /// How black the screen is, over everything but snow.
    pub fn darkness(&self) -> f32 {
        if matches!(self.scene, Scene::Credits) {
            return 1.0;
        }
        self.wipe.map_or(0.0, |wipe| wipe.darkness())
    }
}

/// The time that the save icon takes, which holds the way home up.
#[derive(Clone, Copy, Debug, Default)]
struct Saving {
    step: SavingStep,
    wait: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum SavingStep {
    #[default]
    Asked,
    Shown,
    Ending,
    Hidden,
    Gone,
}

impl Saving {
    /// Returns whether the icon still showed as the tick began.
    fn update(&mut self) -> bool {
        use SavingStep as Step;
        let showed = self.step != Step::Gone;
        if self.wait > 0.0 {
            self.wait -= DELTA;
        } else {
            (self.step, self.wait) = match self.step {
                Step::Asked => (Step::Shown, 0.25),
                Step::Shown => (Step::Ending, 0.5),
                Step::Ending => (Step::Hidden, 0.0),
                Step::Hidden | Step::Gone => (Step::Gone, 0.0),
            };
        }
        showed
    }
}

/// A fade to or from black.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Wipe {
    wipes_in: bool,
    duration: f32,
    pub(crate) progress: f32,
    is_full: bool,
}

impl Wipe {
    pub(crate) fn new(wipes_in: bool, duration: f32) -> Wipe {
        Wipe {
            wipes_in,
            duration,
            progress: 0.0,
            is_full: false,
        }
    }

    /// Returns whether it is over, which is two ticks after it is full.
    pub(crate) fn update(&mut self) -> bool {
        if self.is_full {
            return true;
        }
        if self.progress < 1.0 {
            self.progress = approach(self.progress, 1.0, DELTA / self.duration);
        } else {
            self.is_full = true;
        }
        false
    }

    pub(crate) fn darkness(&self) -> f32 {
        match self.wipes_in {
            true => 1.0 - cube_in(self.progress),
            false => cube_out(self.progress),
        }
    }
}

// ---------------------------------------------------------------------------
// The picture of the finished chapter
// ---------------------------------------------------------------------------

/// The picture of the chapter from `Graphics/CompleteScreens.xml`, and what
/// goes over it.
#[derive(Debug)]
pub struct Picture {
    /// How far the view has come from the picture's `start` to its `center`.
    pub slide: f32,
    /// How black the picture is, with its words and clock.
    pub darkness: f32,
    /// Not on the Summit's.
    pub title: Option<Title>,
    /// How far the speedrun clock is in.
    pub clock: f32,
    pub chapter_time: String,
    pub file_time: String,
    clock_delay: f32,
    step: SlideStep,
    wait: f32,
    /// Where the player pushes the view, and how much of that counts yet.
    push: Point,
    push_share: f32,
    is_ready: bool,
    is_confirmed: bool,
}

#[derive(Clone, Copy, Debug)]
enum SlideStep {
    Start,
    Black,
    Move(f32),
    Rest,
    Free,
}

impl Picture {
    fn new(title: Option<Title>, chapter_time: String, file_time: String) -> Picture {
        Picture {
            slide: 0.0,
            darkness: 1.0,
            title,
            clock: 0.0,
            chapter_time,
            file_time,
            clock_delay: 1.1,
            step: SlideStep::Start,
            wait: 0.0,
            push: Point::default(),
            push_share: 0.0,
            is_ready: false,
            is_confirmed: false,
        }
    }

    /// How far the player has pushed the view from where it slides to. Layers
    /// move by the negative of both, times their `scroll`.
    pub fn push(&self) -> Point {
        Point {
            x: self.push.x * self.push_share,
            y: self.push.y * self.push_share,
        }
    }

    /// Returns whether the player leaves it in this tick.
    fn update(&mut self, press: Press, snow: &mut Snow) -> bool {
        self.push = approach_point(self.push, aim(press.aim), 600.0 * DELTA);
        if self.wait > 0.0 {
            self.wait -= DELTA;
        } else {
            self.run_slide();
        }
        let leaves = press.confirm && self.is_ready && !self.is_confirmed;
        self.is_confirmed |= leaves;
        snow.alpha = approach(snow.alpha, 0.0, DELTA * 0.5);
        snow.direction.y = approach(snow.direction.y, 1.0, DELTA * 24.0);
        self.clock_delay -= DELTA;
        if self.clock_delay <= 0.0 {
            self.clock = approach(self.clock, 1.0, DELTA * 2.0);
        }
        if let Some(title) = &mut self.title {
            title.update();
        }
        leaves
    }

    fn run_slide(&mut self) {
        use SlideStep as Step;
        self.step = match self.step {
            Step::Start => {
                self.wait = 1.0;
                Step::Black
            }
            Step::Black => Step::Move(0.0),
            Step::Move(progress) => {
                self.slide = (f64::from(FRAC_PI_2) * f64::from(progress)).sin() as f32;
                self.darkness = 1.0 - (progress * 2.0).min(1.0);
                let progress = add(progress, f64::from(DELTA) / 1.5);
                if progress < 1.0 {
                    Step::Move(progress)
                } else {
                    self.slide = 1.0;
                    self.darkness = 0.0;
                    self.wait = 0.2;
                    Step::Rest
                }
            }
            Step::Rest | Step::Free => {
                self.is_ready = true;
                self.push_share = approach(self.push_share, 1.0, 5.0 * DELTA);
                Step::Free
            }
        };
    }
}

/// Words that drop in letter by letter.
#[derive(Clone, Debug, Default)]
pub struct Title {
    /// Without the spaces, which still take their turn.
    pub letters: Vec<Letter>,
    /// How far the band behind them has come in from the left.
    pub band: f32,
    /// 1 but for the words on the panel as they go.
    pub alpha: f32,
    band_wait: f32,
    band_left: f32,
}

#[derive(Clone, Debug)]
pub struct Letter {
    pub letter: char,
    /// Its place in the words, with the spaces counted.
    pub index: usize,
    /// How far it has dropped. It is unseen at 0 and clear from a third on.
    pub ease: f32,
    pub scale: Point,
    delay: f32,
}

impl Letter {
    /// Where it is from its own place in the line.
    pub fn offset(&self) -> Point {
        let left = 1.0 - self.ease;
        Point {
            x: 0.0,
            y: left * left * 60.0 + 2.0 * left * self.ease * -100.0,
        }
    }
}

impl Title {
    pub(crate) fn new(words: &str) -> Title {
        let letters = words
            .chars()
            .enumerate()
            .filter(|(_, letter)| *letter != ' ');
        let letters = letters.map(|(index, letter)| Letter {
            letter,
            index,
            ease: 0.0,
            scale: Point { x: 0.75, y: 1.5 },
            delay: add(0.2, f64::from(index as f32) * f64::from(0.02_f32)),
        });
        Title {
            letters: letters.collect(),
            band: 0.0,
            alpha: 1.0,
            band_wait: 2.6,
            band_left: 0.5,
        }
    }

    pub(crate) fn update(&mut self) {
        if self.band_wait > 0.0 {
            self.band_wait -= DELTA;
        } else if self.band_left > 0.0 {
            self.band_left -= DELTA;
            let progress = 1.0 - self.band_left.max(0.0) / 0.5;
            self.band = (f64::from(FRAC_PI_2) * f64::from(progress)).sin() as f32;
        }
        for letter in &mut self.letters {
            letter.scale.x = approach(letter.scale.x, 1.0, 3.0 * DELTA);
            letter.scale.y = approach(letter.scale.y, 1.0, 3.0 * DELTA);
            if letter.delay > 0.0 {
                letter.delay -= DELTA;
            } else if letter.ease < 1.0 {
                letter.ease = add(letter.ease, 4.0 * f64::from(DELTA));
                if letter.ease >= 1.0 {
                    letter.ease = 1.0;
                    letter.scale = Point { x: 1.5, y: 0.75 };
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Postcards
// ---------------------------------------------------------------------------

/// The black between the level and the map, with the postcards that are due.
#[derive(Debug, Default)]
struct Loading {
    step: LoadingStep,
    wait: f32,
    owes_variants: bool,
    card: Option<Postcard>,
    saving: Saving,
}

#[derive(Clone, Copy, Debug, Default)]
enum LoadingStep {
    #[default]
    Start,
    CSides,
    CSidesShow,
    /// Past the first card.
    Middle,
    Variants,
    VariantsShow,
    Save,
    Saving,
}

impl Loading {
    /// Returns whether the map is next.
    fn update(
        &mut self,
        confirm: bool,
        save: &SaveData,
        settings: &mut Settings,
        steps: &mut Vec<Step>,
    ) -> bool {
        use LoadingStep as Now;
        if self.wait > 0.0 {
            self.wait -= DELTA;
            return false;
        }
        if let Now::Start = self.step {
            self.owes_variants = !settings.variants_unlocked && save.earns_variants();
            if save.session().unlocked_c_side {
                self.wait = 3.0;
                self.step = Now::CSides;
                return false;
            }
            self.step = Now::Middle;
        }
        self.step = match self.step {
            Now::CSides => {
                self.card = Some(Postcard::new(
                    "POSTCARD_CSIDES",
                    "event:/ui/main/postcard_csides_in",
                    "event:/ui/main/postcard_csides_out",
                ));
                Now::CSidesShow
            }
            Now::Start | Now::Middle => {
                if !self.owes_variants {
                    return true;
                }
                self.wait = 3.0;
                Now::Variants
            }
            Now::Variants => {
                settings.unlock_variants(save);
                self.card = Some(Postcard::new(
                    "POSTCARD_VARIANTS",
                    "event:/new_content/ui/postcard_variants_in",
                    "event:/new_content/ui/postcard_variants_out",
                ));
                Now::VariantsShow
            }
            Now::CSidesShow | Now::VariantsShow => {
                let card = self.card.as_mut();
                if !card.is_none_or(|card| card.update(confirm, steps)) {
                    return false;
                }
                self.card = None;
                match self.step {
                    Now::CSidesShow => Now::Middle,
                    _ => Now::Save,
                }
            }
            Now::Save => {
                steps.push(Step::SaveSettings);
                Now::Saving
            }
            Now::Saving => {
                if !self.saving.update() {
                    return true;
                }
                Now::Saving
            }
        };
        false
    }
}

/// A postcard. It is `gui:postcard` with the file's name and its own text.
#[derive(Debug)]
pub struct Postcard {
    /// Dialog key.
    pub text: &'static str,
    /// False before it comes in and once it is gone.
    pub visible: bool,
    pub position: Point,
    pub alpha: f32,
    pub rotation: f32,
    /// How far the button at the bottom right is in.
    pub button: f32,
    sounds: (&'static str, &'static str),
    step: CardStep,
    wait: f32,
    /// What is left of the wait for the button, once it is on its way.
    button_wait: Option<f32>,
}

#[derive(Clone, Copy, Debug)]
enum CardStep {
    Added,
    ComeIn,
    In(f32),
    Rest,
    Listen,
    GoOut,
    /// With the height and the rotation that it leaves from.
    Out(f32, (f32, f32)),
    Gone,
    Over,
}

impl Postcard {
    const CENTRE: Point = Point { x: 960.0, y: 540.0 };

    pub(crate) fn new(
        text: &'static str,
        sound_in: &'static str,
        sound_out: &'static str,
    ) -> Postcard {
        Postcard {
            text,
            visible: false,
            position: Point::default(),
            alpha: 1.0,
            rotation: 0.0,
            button: 0.0,
            sounds: (sound_in, sound_out),
            step: CardStep::Added,
            wait: 0.0,
            button_wait: None,
        }
    }

    /// Returns whether it is over.
    pub(crate) fn update(&mut self, confirm: bool, steps: &mut Vec<Step>) -> bool {
        let has_button = self.button_wait.is_some();
        if self.wait > 0.0 {
            self.wait -= DELTA;
        } else if let CardStep::Over = self.step {
            return true;
        } else {
            self.step = self.run(confirm, steps);
        }
        // The button comes in by itself, from the next tick on.
        if has_button && let Some(wait) = &mut self.button_wait {
            if *wait > 0.0 {
                *wait -= DELTA;
            } else if self.button < 1.0 {
                self.button = add(self.button, f64::from(DELTA) * 2.0);
            }
        }
        false
    }

    fn run(&mut self, confirm: bool, steps: &mut Vec<Step>) -> CardStep {
        use CardStep as Now;
        match self.step {
            Now::Added => Now::ComeIn,
            Now::ComeIn => {
                steps.push(Step::Sound(self.sounds.0));
                self.visible = true;
                self.come_in(0.0);
                Now::In(0.0)
            }
            Now::In(progress) => {
                let progress = add(progress, f64::from(DELTA) * f64::from(0.8_f32));
                if progress < 1.0 {
                    self.come_in(progress);
                    Now::In(progress)
                } else {
                    self.button_wait = Some(0.75);
                    Now::Rest
                }
            }
            Now::Rest => {
                self.wait = 0.75;
                Now::Listen
            }
            Now::Listen if !confirm => Now::Listen,
            Now::Listen => {
                steps.push(Step::Sound("event:/ui/main/button_lowkey"));
                Now::GoOut
            }
            Now::GoOut => {
                steps.push(Step::Sound(self.sounds.1));
                self.button_wait = None;
                // It has not quite come to rest at the centre.
                let from = (self.position.y, self.rotation);
                self.go_out(0.0, from);
                Now::Out(0.0, from)
            }
            Now::Out(progress, from) => {
                let progress = progress + DELTA;
                if progress < 1.0 {
                    self.go_out(progress, from);
                    Now::Out(progress, from)
                } else {
                    self.alpha = 0.0;
                    self.visible = false;
                    Now::Gone
                }
            }
            Now::Gone | Now::Over => {
                self.wait = 1.2;
                Now::Over
            }
        }
    }

    fn come_in(&mut self, progress: f32) {
        let eased = cube_out(progress);
        self.position = Point {
            y: 740.0 + -200.0 * eased,
            ..Self::CENTRE
        };
        self.alpha = eased;
        let turn = f64::from(0.05_f32) - f64::from(-0.1_f32);
        self.rotation = add(-0.1, turn * f64::from(eased));
    }

    fn go_out(&mut self, progress: f32, (height, from): (f32, f32)) {
        let eased = cube_in(progress);
        self.position = Point {
            y: height + (340.0 - height) * eased,
            ..Self::CENTRE
        };
        self.alpha = 1.0 - eased;
        let to = from + 0.1;
        let turn = f64::from(to) - f64::from(from);
        self.rotation = add(from, turn * f64::from(eased));
        self.button = approach(self.button, 0.0, DELTA * 8.0);
    }
}

// ---------------------------------------------------------------------------
// The panel
// ---------------------------------------------------------------------------

/// A number on the panel.
#[derive(Clone, Copy, Debug)]
pub struct Counter {
    pub visible: bool,
    pub amount: i32,
    /// Shown after a slash.
    pub out_of: Option<i32>,
    /// How far the number jumps: 18 pixels down for berries, up for deaths.
    pub jump: f32,
    /// Whether the number blinks in `FF5E76`, every other 0.05 s.
    pub flashes: bool,
    /// Whether a change of the amount shows.
    is_lively: bool,
    flash: f32,
    wiggler: Wiggler,
}

impl Counter {
    fn new(visible: bool, amount: i32, out_of: Option<i32>) -> Counter {
        Counter {
            visible,
            amount,
            out_of,
            jump: 0.0,
            flashes: false,
            is_lively: false,
            flash: 0.0,
            wiggler: Wiggler::new(0.5, 3.0),
        }
    }

    /// Returns whether the change shows.
    fn set(&mut self, amount: i32) -> bool {
        let shows = self.amount != amount && self.is_lively;
        self.amount = amount;
        if shows {
            self.wiggle();
        }
        shows
    }

    fn wiggle(&mut self) {
        self.wiggler.start(0.0);
        self.jump = 0.0;
        self.flash = 0.5;
        self.flashes = true;
    }

    fn update(&mut self) {
        self.wiggler.update();
        self.jump = self.wiggler.value;
        if self.flash > 0.0 {
            self.flash -= DELTA;
        }
        self.flashes = self.flash > 0.0;
    }
}

/// The heart on the panel.
#[derive(Clone, Copy, Debug)]
pub struct PanelHeart {
    pub visible: bool,
    pub mode: AreaMode,
    /// How far it is from its place.
    pub offset: Point,
    pub alpha: f32,
    pub scale: Point,
    /// Times 30 degrees.
    pub turn: f32,
    wiggler: Wiggler,
    /// Its place in the spin, while it spins.
    frame: Option<usize>,
    frame_time: f32,
    appear: Appear,
    wait: f32,
    drop_left: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Appear {
    No,
    Start,
    Drop,
    Land,
    Spin,
}

impl PanelHeart {
    const DROP_TIME: f32 = 0.4;
    /// The spin rests on its first image for a while.
    const SPIN_FRAMES: usize = 20;

    fn new(visible: bool, mode: AreaMode) -> PanelHeart {
        PanelHeart {
            visible,
            mode,
            offset: Point::default(),
            alpha: 1.0,
            scale: Point { x: 1.0, y: 1.0 },
            turn: 0.0,
            wiggler: Wiggler::new(0.4, 6.0),
            frame: Some(0),
            frame_time: 0.0,
            appear: Appear::No,
            wait: 0.0,
            drop_left: 0.0,
        }
    }

    /// Its image in the GUI atlas: a prefix and a frame number. A black one
    /// lies in its place behind it.
    pub fn image(&self) -> (&'static str, usize) {
        let path = match self.mode {
            AreaMode::Normal => "collectables/heartgem/0/spin",
            AreaMode::BSide => "collectables/heartgem/1/spin",
            AreaMode::CSide => "collectables/heartgem/2/spin",
        };
        (path, self.frame.unwrap_or(0).saturating_sub(9))
    }

    fn appear(&mut self) {
        self.visible = true;
        self.alpha = 0.0;
        self.drop_left = Self::DROP_TIME;
        self.appear = Appear::Start;
        self.wait = 0.0;
    }

    fn wiggle(&mut self) {
        self.wiggler.start(1.0);
        self.turn = 1.0;
        self.frame = Some(19);
        self.frame_time = 0.0;
    }

    fn update(&mut self) {
        if self.wait > 0.0 {
            self.wait -= DELTA;
        } else {
            self.run_appear();
        }
        self.wiggler.update();
        self.turn = self.wiggler.value;
        if let Some(frame) = &mut self.frame {
            self.frame_time += DELTA;
            if self.frame_time >= 0.08 {
                *frame = (*frame + 1) % Self::SPIN_FRAMES;
                self.frame_time -= 0.08;
            }
        }
        if self.drop_left > 0.0 {
            self.drop_left -= DELTA;
            let progress = 1.0 - self.drop_left.max(0.0) / Self::DROP_TIME;
            // A curve from 80 below, by way of 160 above.
            let left = 1.0 - progress;
            self.offset.y = left * left * 80.0 + 2.0 * left * progress * -160.0;
            self.alpha = (progress * 1.5).min(1.0);
        }
        self.scale.x = approach(self.scale.x, 1.0, 2.0 * DELTA);
        self.scale.y = approach(self.scale.y, 1.0, 2.0 * DELTA);
    }

    fn run_appear(&mut self) {
        self.appear = match self.appear {
            Appear::No => Appear::No,
            Appear::Start => {
                self.frame = None;
                self.scale = Point { x: 0.8, y: 1.4 };
                Appear::Drop
            }
            Appear::Drop if self.drop_left > 0.0 => Appear::Drop,
            Appear::Drop => Appear::Land,
            Appear::Land => {
                self.scale = Point { x: 1.4, y: 0.8 };
                self.wait = 0.4;
                Appear::Spin
            }
            Appear::Spin => {
                self.wiggler.start(1.0);
                self.frame = Some(0);
                self.frame_time = 0.0;
                Appear::No
            }
        };
    }
}

/// The B-side's tab as the cassette opens it.
#[derive(Clone, Copy, Debug)]
pub struct NewTab {
    /// How far it has come up from behind the panel.
    pub appear: f32,
    /// How far its icon is in.
    pub icon: f32,
    /// Adds a quarter of this to the scale of its icon.
    pub wiggle: f32,
    /// Whether it still has the light. It does not dim until it loses it.
    pub is_special: bool,
    /// Its place in the row, in tabs from the middle.
    pub place: f32,
    wiggler: Wiggler,
}

/// A hole in a dark screen, around the new tab.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Spotlight {
    pub centre: Point,
    pub radius: f32,
    /// How dark the rest is.
    pub alpha: f32,
}

/// The chapter panel counting up what the session brought.
#[derive(Debug)]
pub struct Tally {
    pub area: AreaKey,
    /// Golden ones outside the A-side.
    pub berries: Counter,
    pub deaths: Counter,
    /// How far the skull swells, times 0.2.
    pub skull: f32,
    pub heart: PanelHeart,
    pub tab: Option<NewTab>,
    pub spotlight: Spotlight,
    /// Below the light, 80 pixels from its centre.
    pub title: Option<Title>,

    advance: bool,
    skull_wiggler: Wiggler,
    /// Berries in the A-side.
    total: i32,
    /// The records as shown, and as they are.
    shown: Records,
    real: Records,
    /// How many tabs there are once the B-side's is there.
    tabs: usize,
    height: f32,
    tab_title: Title,
    news: News,
    main: Main,
    wait: f32,
    /// `None` when it does not run.
    count: Option<Count>,
    count_wait: f32,
}

#[derive(Clone, Copy, Debug)]
struct Records {
    berries: i32,
    deaths: i32,
    heart: bool,
    completed: bool,
}

impl Records {
    fn new(stats: &AreaModeStats) -> Records {
        Records {
            berries: stats.total_strawberries,
            deaths: stats.deaths,
            heart: stats.heart_gem,
            completed: stats.completed,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct News {
    berries: bool,
    heart: bool,
    deaths: bool,
    tab: bool,
}

#[derive(Clone, Copy, Debug)]
enum Main {
    Start,
    Begin,
    Watch,
    HandOver,
    Leave,
    Done,
}

#[derive(Clone, Copy, Debug)]
enum Count {
    Heart,
    Berries,
    Berry,
    AddBerries(i32),
    Completed,
    ShowTotal,
    Deaths,
    Death,
    AddDeaths(i32),
    Tab,
    Light,
    LightIn(f32),
    Icon,
    LightOut(f32),
}

impl Tally {
    fn new(save: &SaveData, total: i32, advance: bool, tab_title: Title) -> Tally {
        let session = save.session();
        let area = session.area;
        let chapter = &CHAPTERS[area.id];
        let now = &save.areas[area.id];
        let old = session.old_stats.as_ref().unwrap_or(now);
        let mode = area.mode as usize;
        let (shown, real) = (
            Records::new(&old.modes[mode]),
            Records::new(&now.modes[mode]),
        );
        let has_c_side = chapter.mode(AreaMode::CSide).is_some() && save.unlocked_modes() >= 3;
        let has_played = real.completed
            || real.heart
            || real.deaths > 0 && area.mode != AreaMode::Normal
            || !now.modes[mode].strawberries.is_empty();
        let mut tally = Tally {
            area,
            berries: Counter::new(false, shown.berries, None),
            deaths: Counter::new(false, shown.deaths, None),
            skull: 1.0,
            heart: PanelHeart::new(false, area.mode),
            tab: None,
            spotlight: Spotlight::default(),
            title: None,
            advance,
            skull_wiggler: Wiggler::new(0.5, 3.0),
            total,
            shown,
            real,
            tabs: if has_c_side { 3 } else { 2 },
            height: if has_played { 540.0 } else { 300.0 },
            tab_title,
            news: News {
                berries: real.berries > shown.berries,
                heart: real.heart && !shown.heart,
                deaths: real.deaths > shown.deaths
                    && (area.mode != AreaMode::Normal || real.completed),
                tab: area.mode == AreaMode::Normal
                    && chapter.mode(AreaMode::BSide).is_some()
                    && now.cassette
                    && !old.cassette,
            },
            main: Main::Start,
            wait: 0.0,
            count: None,
            count_wait: 0.0,
        };
        tally.show(shown);
        tally
    }

    /// Puts these records on the panel. Returns whether the berries' count
    /// makes its sound.
    fn show(&mut self, records: Records) -> bool {
        let is_a_side = self.area.mode == AreaMode::Normal;
        self.deaths.visible = records.deaths > 0 && (!is_a_side || self.real.completed);
        self.deaths.set(records.deaths);
        self.skull_wiggler.start(1.0);
        self.skull = 1.0;
        self.heart.visible = records.heart && CHAPTERS[self.area.id].can_full_clear;
        if !records.heart {
            self.heart.appear = Appear::No;
        }
        let shows_total = records.completed && is_a_side;
        self.berries.visible = records.berries > 0 || shows_total && self.total > 0;
        self.berries.out_of = shows_total.then_some(self.total);
        self.berries.set(records.berries)
    }

    /// Whether the player can cut the count short.
    pub fn can_skip(&self) -> bool {
        self.count.is_some()
    }

    /// The panel's height and number of side tabs as the count shows them.
    pub fn layout(&self) -> (f32, usize) {
        (self.height, self.tabs)
    }

    /// Returns whether the panel is the player's from now on.
    fn update(&mut self, skip: bool, has_clock: bool, steps: &mut Vec<Step>) -> bool {
        self.berries.update();
        self.deaths.update();
        self.skull_wiggler.update();
        self.skull = self.skull_wiggler.value;
        self.heart.update();
        if let Some(tab) = &mut self.tab {
            tab.wiggler.update();
            tab.wiggle = tab.wiggler.value;
        }
        // Like all that the original adds as it updates, new words first move
        // in the next tick.
        let had_title = self.title.is_some();
        let was_counting = self.count.is_some();
        let arrives = if self.wait > 0.0 {
            self.wait -= DELTA;
            false
        } else {
            self.run_main(skip, has_clock, steps)
        };
        if was_counting && self.count.is_some() {
            if self.count_wait > 0.0 {
                self.count_wait -= DELTA;
            } else {
                self.run_count(steps);
            }
        }
        if had_title && let Some(title) = &mut self.title {
            title.update();
        }
        if let Some(tab) = &mut self.tab {
            tab.appear = approach(tab.appear, 1.0, DELTA * 3.0);
            let place = 1.0 - (self.tabs as f32 / 2.0 - 0.5);
            tab.place = approach(tab.place, place, DELTA * 4.0);
        }
        arrives
    }

    fn run_main(&mut self, skip: bool, has_clock: bool, steps: &mut Vec<Step>) -> bool {
        let news = self.news;
        let has_count = news.berries || news.heart || news.deaths;
        self.main = match self.main {
            Main::Start if has_count || news.tab => {
                self.wait = 0.8;
                Main::Begin
            }
            Main::Start | Main::Begin => {
                self.count = Some(Count::Heart);
                Main::Watch
            }
            Main::Watch if self.count.is_some() && !skip => Main::Watch,
            Main::Watch => {
                if self.count.is_some() {
                    self.skip(steps);
                }
                Main::HandOver
            }
            Main::HandOver if self.advance && (!has_count || has_clock) => {
                self.wait = 1.2;
                Main::Leave
            }
            Main::HandOver | Main::Leave => {
                self.main = Main::Done;
                return true;
            }
            Main::Done => Main::Done,
        };
        false
    }

    /// Ends the count at once, with everything in its last state.
    fn skip(&mut self, steps: &mut Vec<Step>) {
        self.count = None;
        if self.tab.is_some() {
            steps.push(Step::StopSound(UNLOCK_B_SIDE));
        }
        steps.push(Step::Sound("event:/new_content/ui/skip_all"));
        if self.news.tab {
            self.spotlight.alpha = 0.0;
            self.spotlight.radius = 0.0;
            self.title = None;
            let tab = self.tab.get_or_insert(NewTab::new());
            tab.icon = 1.0;
            tab.appear = 1.0;
            tab.is_special = false;
        }
        // Only what the count had left to do jumps.
        self.news.berries &= self.shown.berries != self.real.berries;
        self.news.deaths &= self.shown.deaths != self.real.deaths;
        self.news.heart &= !self.heart.visible;
        if self.show(self.real) {
            steps.push(self.berry_sound());
        }
        if self.berries.visible && self.news.berries {
            self.berries.wiggle();
        }
        if self.heart.visible && self.news.heart {
            self.heart.wiggle();
        }
        if self.deaths.visible && self.news.deaths {
            self.deaths.wiggle();
        }
    }

    fn berry_sound(&self) -> Step {
        Step::Sound(match self.area.mode {
            AreaMode::Normal => "event:/ui/postgame/strawberry_count",
            _ => "event:/ui/postgame/goldberry_count",
        })
    }

    /// Runs the count up to its next wait.
    fn run_count(&mut self, steps: &mut Vec<Step>) {
        let Some(mut now) = self.count else {
            return;
        };
        let (next, wait) = loop {
            now = match now {
                Count::Heart => {
                    if self.news.heart {
                        steps.push(Step::Sound("event:/ui/postgame/crystal_heart"));
                        self.heart.appear();
                        break (Count::Berries, 1.8);
                    }
                    Count::Berries
                }
                Count::Berries if !self.news.berries => Count::Deaths,
                Count::Berries => {
                    self.berries.is_lively = true;
                    self.berries.visible = true;
                    Count::Berry
                }
                Count::Berry => match self.real.berries - self.shown.berries {
                    ..=0 => {
                        self.berries.is_lively = false;
                        break (Count::Completed, 0.5);
                    }
                    1..3 => break (Count::AddBerries(1), 0.3),
                    3..8 => break (Count::AddBerries(1), 0.2),
                    _ => break (Count::AddBerries(2), 0.1),
                },
                Count::AddBerries(more) => {
                    self.shown.berries += more;
                    if self.berries.set(self.shown.berries) {
                        steps.push(self.berry_sound());
                    }
                    Count::Berry
                }
                Count::Completed => {
                    let is_first = self.real.completed && !self.shown.completed;
                    if is_first && self.area.mode == AreaMode::Normal {
                        break (Count::ShowTotal, 0.25);
                    }
                    Count::Deaths
                }
                Count::ShowTotal => {
                    steps.push(Step::Sound(if self.berries.amount >= self.total {
                        "event:/ui/postgame/strawberry_total_all"
                    } else {
                        "event:/ui/postgame/strawberry_total"
                    }));
                    self.berries.out_of = Some(self.total);
                    self.berries.wiggle();
                    self.shown.completed = true;
                    break (Count::Deaths, 0.6);
                }
                Count::Deaths if !self.news.deaths => Count::Tab,
                Count::Deaths => {
                    steps.push(Step::Sound("event:/ui/postgame/death_appear"));
                    self.deaths.is_lively = true;
                    self.deaths.visible = true;
                    Count::Death
                }
                Count::Death => {
                    let (more, wait) = match self.real.deaths - self.shown.deaths {
                        ..=0 => break (Count::Tab, 0.8),
                        1..3 => (1, 0.3),
                        3..8 => (2, 0.2),
                        8..30 => (5, 0.1),
                        30..100 => (10, 0.1),
                        100..1000 => (25, 0.1),
                        _ => (100, 0.1),
                    };
                    break (Count::AddDeaths(more), wait);
                }
                Count::AddDeaths(more) => {
                    self.shown.deaths += more;
                    self.deaths.set(self.shown.deaths);
                    steps.push(Step::Sound(if self.shown.deaths >= self.real.deaths {
                        "event:/ui/postgame/death_final"
                    } else {
                        "event:/ui/postgame/death_count"
                    }));
                    Count::Death
                }
                Count::Tab => {
                    self.deaths.is_lively = false;
                    if !self.news.tab {
                        self.count = None;
                        return;
                    }
                    steps.push(Step::Sound(UNLOCK_B_SIDE));
                    self.tab = Some(NewTab {
                        appear: 0.0,
                        icon: 0.0,
                        is_special: true,
                        ..NewTab::new()
                    });
                    break (Count::Light, 0.5);
                }
                Count::Light => {
                    self.spotlight.centre = self.tab_centre();
                    Count::LightIn(0.0)
                }
                Count::LightIn(progress) if progress < 1.0 => {
                    self.spotlight.alpha = progress * 0.9;
                    self.spotlight.radius = 128.0 * cube_out(progress);
                    break (Count::LightIn(progress + DELTA * 2.0), 0.0);
                }
                Count::LightIn(_) => break (Count::Icon, 0.3),
                Count::Icon => {
                    let Some(tab) = &mut self.tab else {
                        unreachable!("the light needs a tab");
                    };
                    tab.icon = add(tab.icon, f64::from(DELTA) * 2.0);
                    if tab.icon < 1.0 {
                        break (Count::Icon, 0.0);
                    }
                    tab.icon = 1.0;
                    tab.wiggler.start(1.0);
                    tab.wiggle = 1.0;
                    self.title = Some(std::mem::take(&mut self.tab_title));
                    break (Count::LightOut(0.0), 1.5);
                }
                Count::LightOut(progress) if progress < 1.0 => {
                    self.spotlight.alpha = (1.0 - progress) * 0.5;
                    self.spotlight.radius = 128.0 + 128.0 * cube_out(progress);
                    if let Some(title) = &mut self.title {
                        title.alpha = 1.0 - cube_out(progress);
                    }
                    break (Count::LightOut(progress + DELTA * 2.0), 0.0);
                }
                Count::LightOut(_) => {
                    self.title = None;
                    if let Some(tab) = &mut self.tab {
                        tab.is_special = false;
                    }
                    self.count = None;
                    return;
                }
            };
        };
        self.count = Some(next);
        self.count_wait = wait;
    }

    fn tab_centre(&self) -> Point {
        let (place, appear) = self.tab.map_or((0.0, 1.0), |tab| (tab.place, tab.appear));
        Point {
            x: 1510.0 + place * 170.0,
            y: 228.0 + self.height + (1.0 - cube_out(appear)) * -200.0,
        }
    }
}

impl NewTab {
    /// As it stands once it is no longer new, in the middle of the row.
    fn new() -> NewTab {
        NewTab {
            appear: 1.0,
            icon: 1.0,
            wiggle: 0.0,
            is_special: false,
            place: 0.0,
            wiggler: Wiggler::new(0.4, 4.0),
        }
    }
}

// ---------------------------------------------------------------------------
// Arithmetic as the original's: whole expressions in f64, results in f32
// ---------------------------------------------------------------------------

/// A damped cosine, for things that wobble.
#[derive(Clone, Copy, Debug)]
struct Wiggler {
    increment: f32,
    turn: f32,
    left: f32,
    angle: f32,
    value: f32,
}

impl Wiggler {
    fn new(duration: f32, frequency: f32) -> Wiggler {
        Wiggler {
            increment: 1.0 / duration,
            turn: PI * 2.0 * frequency,
            left: 0.0,
            angle: 0.0,
            value: 0.0,
        }
    }

    /// Starts from `value`: 1, or 0 on the way down.
    fn start(&mut self, value: f32) {
        self.left = 1.0;
        self.angle = FRAC_PI_2 * (1.0 - value);
        self.value = value;
    }

    fn update(&mut self) {
        if self.left <= 0.0 {
            return;
        }
        let delta = f64::from(DELTA);
        self.angle = add(self.angle, f64::from(self.turn) * delta);
        self.left = add(self.left, -f64::from(self.increment) * delta).max(0.0);
        self.value = f64::from(self.angle).cos() as f32 * self.left;
    }
}

fn add(a: f32, b: f64) -> f32 {
    (f64::from(a) + b) as f32
}

fn approach(value: f32, target: f32, step: f32) -> f32 {
    if value > target {
        (value - step).max(target)
    } else {
        (value + step).min(target)
    }
}

fn length(at: Point) -> f32 {
    let (x, y) = (f64::from(at.x), f64::from(at.y));
    (x * x + y * y).sqrt() as f32
}

fn approach_point(from: Point, to: Point, step: f32) -> Point {
    let way = Point {
        x: to.x - from.x,
        y: to.y - from.y,
    };
    if length(way) < step {
        return to;
    }
    let share = 1.0 / length(way);
    Point {
        x: from.x + way.x * share * step,
        y: from.y + way.y * share * step,
    }
}

/// How far the player pushes the picture: 200 pixels at most.
fn aim((x, y): (f32, f32)) -> Point {
    let share = 1.0 / length(Point { x, y }).max(1.0);
    Point {
        x: x * share * 200.0,
        y: y * share * 200.0,
    }
}

/// The picture's raw aim target, before its eased approach. Input controls use
/// this to observe the same combined-vector normalization as `Homecoming`.
#[cfg(test)]
pub(crate) fn aim_target(input: (f32, f32)) -> Point {
    aim(input)
}

fn cube_in(t: f32) -> f32 {
    let t = f64::from(t);
    (t * t * t) as f32
}

fn cube_out(t: f32) -> f32 {
    1.0 - cube_in(1.0 - t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::save::TheoSisterNames;
    use crate::settings::Host;

    const FACTS: MapFacts<'_> = MapFacts {
        start_level: "1",
        strawberries: 0,
    };

    /// A file that is about to enter this side, with so many other hearts.
    fn begin(area: AreaKey, hearts: usize) -> (SaveData, Settings) {
        let names = TheoSisterNames {
            usual: "Alex",
            alternate: "Maddy",
        };
        let mut save = SaveData::new("Madeline", names);
        let others = (0..3).flat_map(|mode| (1..=7).map(move |id| (id, mode)));
        for (id, mode) in others
            .filter(|other| *other != (area.id, area.mode as usize))
            .take(hearts)
        {
            save.areas[id].modes[mode].heart_gem = true;
        }
        save.begin_session(area, None, FACTS).unwrap();
        let host = Host {
            display: (1920, 1080),
            translate: &|key| key,
        };
        (save, Settings::new(host))
    }

    /// Finishes the side as [`HeartEnding`] and the heart do.
    fn finish(save: &mut SaveData) {
        save.collect_heart_gem();
        save.complete_area(&mut LevelTimer::default(), [], FACTS);
    }

    fn scene(home: &Homecoming) -> &'static str {
        match home.view() {
            View::Snow => "snow",
            View::Picture(_) => "picture",
            View::Loading(None) => "black",
            View::Loading(Some(card)) => card.text,
            View::Panel(_) => "panel",
        }
    }

    /// Comes home. Presses confirm every 50 ticks, and Enter once the panel has
    /// been there for `skip` ticks. Returns how long each scene lasted.
    fn go_home(
        save: &SaveData,
        settings: &mut Settings,
        outcome: Outcome,
        skip: Option<usize>,
    ) -> (Homecoming, Vec<(&'static str, usize)>) {
        let (mut home, _) = Homecoming::new(save, outcome, FACTS, 20, str::to_owned);
        let mut scenes = vec![(scene(&home), 0)];
        for _ in 0..3000 {
            let (name, ticks) = *scenes.last().unwrap();
            let press = Press {
                confirm: (ticks + 1) % 50 == 0,
                skip: name == "panel" && skip == Some(ticks + 1),
                aim: (0.0, 0.0),
            };
            let steps = home.tick(press, save, settings);
            scenes.last_mut().unwrap().1 += 1;
            if steps.contains(&Step::Arrive { advance: false }) {
                return (home, scenes);
            }
            if scene(&home) != name {
                scenes.push((scene(&home), 0));
            }
        }
        panic!("never came home: {scenes:?}");
    }

    // Scene durations below are measured in ticks.

    #[test]
    fn a_finished_side_shows_its_picture_and_counts_up() {
        let (mut save, mut settings) = begin(AreaKey::new(1, AreaMode::BSide), 0);
        save.areas[1].modes[1].deaths = 1;
        finish(&mut save);
        let (home, scenes) = go_home(&save, &mut settings, Outcome::Completed, None);
        let names: Vec<_> = scenes.iter().map(|(name, _)| *name).collect();
        assert_eq!(names, ["snow", "picture", "black", "panel"]);
        assert_eq!([scenes[0].1, scenes[1].1, scenes[2].1], [198, 232, 1]);
        let View::Panel(tally) = home.view() else {
            unreachable!()
        };
        assert!(tally.heart.visible && tally.deaths.visible && !tally.can_skip());
        assert_eq!(tally.deaths.amount, 1);
    }

    #[test]
    fn skipping_the_count_ends_it_in_the_same_state() {
        let (mut save, mut settings) = begin(AreaKey::new(5, AreaMode::BSide), 3);
        save.areas[5].modes[1].deaths = 6;
        finish(&mut save);
        let (home, scenes) = go_home(&save, &mut settings, Outcome::Completed, Some(51));
        assert_eq!(scenes.last(), Some(&("panel", 52)));
        let View::Panel(tally) = home.view() else {
            unreachable!()
        };
        assert!(tally.heart.visible && tally.deaths.visible);
        assert_eq!(tally.deaths.amount, 6);
    }

    #[test]
    fn the_sixteenth_and_twenty_fourth_hearts_bring_postcards() {
        let (mut save, mut settings) = begin(AreaKey::new(2, AreaMode::BSide), 15);
        finish(&mut save);
        let (_, scenes) = go_home(&save, &mut settings, Outcome::Completed, None);
        assert!(scenes.iter().any(|(name, _)| *name == "POSTCARD_CSIDES"));
        assert!(!settings.variants_unlocked);

        let (mut save, mut settings) = begin(AreaKey::new(9, AreaMode::CSide), 21);
        for mode in 0..2 {
            save.areas[9].modes[mode].heart_gem = true;
        }
        finish(&mut save);
        let (_, scenes) = go_home(&save, &mut settings, Outcome::Completed, None);
        assert!(scenes.iter().any(|(name, _)| *name == "POSTCARD_VARIANTS"));
        assert!(settings.variants_unlocked);
    }

    #[test]
    fn a_cassette_opens_the_b_side_after_giving_up() {
        let (mut save, mut settings) = begin(AreaKey::new(1, AreaMode::Normal), 0);
        save.collect_cassette((0.0, 0.0));
        save.give_up();
        let (home, scenes) = go_home(&save, &mut settings, Outcome::GaveUp, None);
        assert_eq!(scenes[..2], [("snow", 51), ("black", 1)]);
        let View::Panel(tally) = home.view() else {
            unreachable!()
        };
        let tab = tally.tab.expect("the B-side has a tab");
        assert_eq!((tab.appear, tab.icon, tab.is_special), (1.0, 1.0, false));
        assert!(tally.title.is_none());
    }

    #[test]
    fn the_host_gets_one_save_request_and_the_session_until_the_tally() {
        let (mut save, mut settings) = begin(AreaKey::new(1, AreaMode::BSide), 0);
        finish(&mut save);
        let (mut home, initial) =
            Homecoming::new(&save, Outcome::Completed, FACTS, 20, str::to_owned);
        assert!(!initial.contains(&Step::SaveFile));

        let mut save_requests = 0;
        let mut panel_tick = None;
        let mut arrived = false;
        for tick in 0..3000 {
            assert!(
                save.current_session.is_some(),
                "session cleared before arrival"
            );
            let press = Press {
                confirm: tick % 50 == 49,
                skip: false,
                aim: (0.0, 0.0),
            };
            let steps = home.tick(press, &save, &mut settings);
            save_requests += steps.iter().filter(|step| **step == Step::SaveFile).count();
            if panel_tick.is_none() && matches!(home.view(), View::Panel(_)) {
                panel_tick = Some(tick);
                let View::Panel(tally) = home.view() else {
                    unreachable!()
                };
                assert_eq!(tally.layout(), (540.0, 2));
                assert_eq!(save.session().area, AreaKey::new(1, AreaMode::BSide));
            }
            if steps.contains(&Step::Arrive { advance: false }) {
                arrived = true;
                break;
            }
        }
        assert!(arrived);
        assert_eq!(
            save_requests, 1,
            "one save-icon request drives the original timing; the host filters it"
        );
        assert!(panel_tick.is_some());
        assert!(
            save.current_session.is_some(),
            "the module does not consume the host session"
        );
    }

    #[test]
    fn unlocks_and_advance_are_decided_before_the_host_consumes_the_session() {
        let (mut save, mut settings) = begin(AreaKey::new(2, AreaMode::BSide), 15);
        finish(&mut save);
        assert!(save.session().unlocked_c_side);
        let (mut home, _) = Homecoming::new(&save, Outcome::Completed, FACTS, 20, str::to_owned);
        let mut saw_c_side_card = false;
        let mut saw_settings_save = false;
        let mut arrived = false;
        for tick in 0..3000 {
            let steps = home.tick(
                Press {
                    confirm: tick % 50 == 49,
                    skip: false,
                    aim: (0.0, 0.0),
                },
                &save,
                &mut settings,
            );
            saw_c_side_card |=
                matches!(home.view(), View::Loading(Some(card)) if card.text == "POSTCARD_CSIDES");
            saw_settings_save |= steps.contains(&Step::SaveSettings);
            if steps.contains(&Step::Arrive { advance: false }) {
                arrived = true;
                break;
            }
        }
        assert!(arrived);
        assert!(saw_c_side_card);
        assert!(!saw_settings_save, "C-sides alone do not save settings");
        assert!(save.current_session.is_some());
        assert!(
            !save.should_advance(),
            "a B-side never advances the chapter"
        );

        let (mut save, mut settings) = begin(AreaKey::new(1, AreaMode::Normal), 0);
        save.complete_area(&mut LevelTimer::default(), [], FACTS);
        assert!(save.should_advance());
        let (mut home, _) = Homecoming::new(&save, Outcome::Completed, FACTS, 20, str::to_owned);
        let mut advance = None;
        for tick in 0..3000 {
            let steps = home.tick(
                Press {
                    confirm: tick % 50 == 49,
                    skip: false,
                    aim: (0.0, 0.0),
                },
                &save,
                &mut settings,
            );
            for step in steps {
                if let Step::Arrive { advance: move_on } = step {
                    advance = Some(move_on);
                }
            }
            if advance.is_some() {
                break;
            }
        }
        assert_eq!(advance, Some(true));
        assert!(
            save.current_session.is_some(),
            "advance is decided before consumption"
        );
    }
}
