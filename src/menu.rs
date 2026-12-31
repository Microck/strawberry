//! The screens around play: title, main menu, options, credits, file select,
//! naming, assist mode, chapter and checkpoint select, the journal, and the
//! pause menu with its options, assists and variants. Layout, timing and rules follow Celeste 1.4;
//! art, fonts and words come from the player's own copy.
//!
//! [`Menu`] owns the save files while no chapter runs. [`PauseMenu`] covers a
//! running chapter. Both take one [`Input`] per tick and answer with actions:
//!
//! ```ignore
//! let art = Rc::new(MenuArt::load(&content, &language)?.with_console(console.clone()));
//! let mut menu = Menu::new(art, content, store);
//! for action in menu.tick(&input) {
//!     match action {
//!         Action::Play(launch) => match launch.start {
//!             Start::Resume => Level::resume(host, launch.save),
//!             Start::Chapter { area, checkpoint } =>
//!                 Level::start_chapter(host, launch.save, area, checkpoint.as_deref()),
//!         },
//!         ..
//!     }
//! }
//! // When the chapter ends: write the save to `launch.slot`, then
//! // `menu.return_to_main()` or `menu.return_to_map(slot, save, completed)`.
//! ```
//!
//! The [`Console`] holds the settings. A host shares one with the menus through
//! [`MenuArt::with_console`], and then has to do two more things:
//!
//! ```ignore
//! let console = Rc::new(Console::new(settings, Some(SettingsStore::new(folder))));
//! // For each key, button and controller that comes or goes, before the tick:
//! // `console.key(..)`, `console.button(..)` or `console.connect(..)`.
//! // After the tick of a menu or a pause menu:
//! for change in console.take_changes() {
//!     apply(change, &console.settings.borrow());
//! }
//! ```
//!
//! Without a host, ordinary menus omit settings, assists and variants.
//! The Summit credits always offer Options, using the local console.
//!
//! The credits have music of their own. After [`Action::StartMusic`], ask
//! [`Menu::music`] which track to play.

use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::Path;
use std::rc::Rc;

use crate::atlas::{Atlas, AtlasFormat, Image, Sprite};
use crate::dialog::{
    Color, Glyph, Language, Languages, Layout, Metrics, Node, Text, format_deaths, format_time,
};
use crate::maps;
use crate::player::{Vec2, vec2};
use crate::runtime::{Button, Content, DELTA, Frame, HEIGHT, HUD_SCALE, Input, WIDTH};
use crate::save::{
    AreaKey, AreaMode, AreaModeStats, AreaStats, Assists, CHAPTERS, ChapterInfo, DashMode, EntityId,
    MAX_AREA, Resume, SaveData, SaveStore, Slot, TheoSisterNames, format_file_time,
};
use crate::scene_flow::CountUp;
use crate::settings::{
    self, CrouchDashMode, GrabMode, Key, PadButton, Rumble, ScreenShake, Settings, SettingsStore,
    SpeedrunClock, WINDOW_SCALES, step_variant_speed,
};
use crate::text_render::{Font, TextStyle, draw_text};
use crate::wipes::LevelWipe;

mod ending;
mod hud;
pub use ending::{ChapterEntry, SnowScene, Snowfall};
pub(crate) use ending::SnowArt;
pub(crate) use hud::{LiveHud, SaveSign};

/// What plays behind the menus, for [`Action::StartMusic`].
pub const MUSIC: &str = "event:/music/menu/level_select";
/// What plays behind the credits instead of [`MUSIC`]. See [`Menu::music`].
pub const CREDITS_MUSIC: &str = "event:/music/menu/credits";
pub const AMBIENCE: &str = "event:/env/amb/worldmap";

/// Seconds after [`PauseAction::Resume`] during which the game ignores another
/// press of pause.
pub const UNPAUSE_DELAY: f32 = 0.15;

/// The size of the interface that all positions here are in.
const SCREEN: Vec2 = vec2(1920.0, 1080.0);
/// Canvas pixels per frame pixel, each way. The frame's interface has twice as
/// many, but drawing at that size would take four times as long.
const DETAIL: usize = 3;
const CANVAS: (usize, usize) = (WIDTH * DETAIL, HEIGHT * DETAIL);

const WHITE: Color = Color::rgb(255, 255, 255);
const BLACK: Color = Color::rgb(0, 0, 0);
const GRAY: Color = Color::rgb(128, 128, 128);
const DARK_SLATE_BLUE: Color = Color::rgb(72, 61, 139);
const DARK_SLATE_GRAY: Color = Color::rgb(47, 79, 79);
const PALE_VIOLET_RED: Color = Color::rgb(219, 112, 147);
/// The colour of assist mode.
const ASSIST_BLUE: Color = hex(0x44ADF7);

// ---------------------------------------------------------------------------
// What the host is told
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub enum Action {
    /// Play this sound event once.
    Sound(&'static str),
    /// Start [`Menu::music`] and [`AMBIENCE`]. A track that already plays goes
    /// on.
    StartMusic,
    StopMusic,
    /// Open a chapter. The menu stays black until the host calls
    /// [`Menu::return_to_main`] or [`Menu::return_to_map`].
    Play(Box<Launch>),
    Pico8,
    Quit,
    /// A file could not be read or written. The menu goes on without it.
    Error(String),
    /// An ending presentation failed. The host retires its ending sounds.
    EndingError(String),
}

#[derive(Debug)]
pub struct Launch {
    /// Where the chapter must keep its progress.
    pub slot: Slot,
    pub save: SaveData,
    pub start: Start,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Start {
    /// Go on with the session that the save holds.
    Resume,
    /// Begin a new session.
    Chapter {
        area: AreaKey,
        checkpoint: Option<String>,
    },
}

impl Start {
    /// Whether words come before the level, in front of the map's own snow.
    pub fn has_words(&self) -> bool {
        matches!(
            self,
            Start::Chapter { area, checkpoint: None }
                if matches!(area.id, 0 | 9) && area.mode == AreaMode::Normal
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PauseAction {
    Sound(&'static str),
    /// The options were written to their file.
    SettingsSaved,
    Resume,
    SkipCutscene,
    /// Kill the player and go on.
    Retry,
    /// [`SaveData::save_and_quit`], save, then [`Menu::return_to_main`].
    SaveAndQuit,
    /// [`SaveData::give_up`], save, then [`SaveData::restart_session`].
    RestartChapter,
    /// [`SaveData::give_up`], save, then [`Menu::return_to_map`].
    ReturnToMap,
}

// ---------------------------------------------------------------------------
// What the host and the menus share
// ---------------------------------------------------------------------------

/// A make of controller, which decides what its buttons look like.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pad {
    Xbox,
    PlayStation,
    Switch,
    Stadia,
}

impl Pad {
    /// By USB vendor and product number. The game knows these few and draws any
    /// other as an Xbox controller.
    pub fn identify(vendor: u16, product: u16) -> Self {
        match (vendor, product) {
            (0x054C, 0x05C4 | 0x09CC) => Self::PlayStation,
            (0x057E, 0x2009 | 0x0330) => Self::Switch,
            (0x18D1, 0x9400) => Self::Stadia,
            _ => Self::Xbox,
        }
    }

    fn folder(self) -> &'static str {
        match self {
            Self::Xbox => "xb1",
            Self::PlayStation => "ps4",
            Self::Switch => "ns",
            Self::Stadia => "stadia",
        }
    }
}

/// Something for the host to do after the player changed a setting. The new
/// value is in [`Console::settings`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// Which keys and buttons do what.
    Bindings,
    /// Also shake the controller at the new strength, as a sample.
    Rumble,
    /// [`Settings::fullscreen`] or [`Settings::window_size`].
    Screen,
    Vsync,
    /// [`Settings::view_padding`], while the player adjusts it.
    Padding,
    /// [`Settings::music_gain`] or [`Settings::sfx_gain`].
    Volume,
    /// The menu has changed over by itself. Take [`Menu::art`] for the next
    /// [`PauseMenu`], and the new language for the next chapter.
    Language,
    /// What a running chapter goes by: grab and crouch dash mode, screen shake,
    /// flashes, and the speedrun clock.
    Play,
    /// Not a setting: copy these into [`SaveData::assists`] of the paused
    /// chapter. Its player may also have to lose dashes or change looks.
    Assists(Assists),
    /// The settings could not be written. They still hold until the game quits.
    Unsaved(String),
}

/// The settings, their file, and the devices the player holds.
///
/// [`Input`] only says that "confirm" was pressed. Changing what confirms takes
/// the key itself, and so does naming it on screen, so the host reports those
/// here before each tick.
pub struct Console {
    /// Do not keep this borrowed during a tick, which may write to it.
    pub settings: RefCell<Settings>,
    store: Option<SettingsStore>,
    devices: RefCell<Devices>,
    changes: RefCell<Vec<Change>>,
    /// Whether anyone answers to the changes.
    has_host: bool,
    /// See [`Console::rehearse`].
    rehearses: std::cell::Cell<bool>,
}

#[derive(Default)]
struct Devices {
    pad: Option<Pad>,
    /// Whether the last press came from the controller.
    uses_pad: bool,
    /// What is down.
    keys: Vec<Key>,
    buttons: Vec<PadButton>,
    /// What went down since the last tick.
    key: Option<Key>,
    button: Option<PadButton>,
}

/// Notes a press or release in the list of what is down.
fn note_held<T: PartialEq>(held: &mut Vec<T>, input: T, is_down: bool) {
    held.retain(|other| *other != input);
    if is_down {
        held.push(input);
    }
}

impl Console {
    /// `store` decides where the settings are kept, so it must not be the
    /// original game's folder. Without one they last until the game quits.
    pub fn new(settings: Settings, store: Option<SettingsStore>) -> Self {
        Self {
            settings: RefCell::new(settings),
            store,
            devices: RefCell::default(),
            changes: RefCell::default(),
            has_host: true,
            rehearses: std::cell::Cell::new(false),
        }
    }

    /// The defaults, for menus that no host has given a console.
    fn without_host() -> Self {
        let host = settings::Host {
            display: (0, 0),
            translate: &|key| key,
        };
        Self {
            has_host: false,
            ..Self::new(Settings::new(host), None)
        }
    }

    /// Runs ticks of the past a second time, with the settings of then. Neither
    /// the settings, their file, the devices nor the host notice.
    pub(crate) fn rehearse(&self, settings: Settings, ticks: impl FnOnce()) {
        let settings = self.settings.replace(settings);
        let devices = self.devices.take();
        self.rehearses.set(true);
        ticks();
        self.rehearses.set(false);
        self.devices.replace(devices);
        self.settings.replace(settings);
    }

    /// The key and the button that went down since the last tick.
    pub(crate) fn presses(&self) -> (Option<Key>, Option<PadButton>) {
        let devices = self.devices.borrow();
        (devices.key, devices.button)
    }

    pub(crate) fn press_again(&self, (key, button): (Option<Key>, Option<PadButton>)) {
        let devices = &mut *self.devices.borrow_mut();
        (devices.key, devices.button) = (key, button);
    }

    /// What to do since the last call, oldest first.
    pub fn take_changes(&self) -> Vec<Change> {
        self.changes.take()
    }

    fn push(&self, change: Change) {
        if !self.rehearses.get() {
            self.changes.borrow_mut().push(change);
        }
    }

    /// A key went down, not counting repeats, or up.
    pub fn key(&self, key: Key, is_down: bool) {
        let devices = &mut *self.devices.borrow_mut();
        note_held(&mut devices.keys, key, is_down);
        if is_down {
            devices.key = Some(key);
            devices.uses_pad = false;
        }
    }

    /// A button of the controller went down or up. A stick or trigger counts as
    /// down while it is more than a quarter of the way out.
    pub fn button(&self, button: PadButton, is_down: bool) {
        let devices = &mut *self.devices.borrow_mut();
        note_held(&mut devices.buttons, button, is_down);
        if is_down {
            devices.button = Some(button);
            devices.uses_pad = true;
        }
    }

    /// Which controller the player has now.
    pub fn connect(&self, pad: Option<Pad>) {
        let devices = &mut *self.devices.borrow_mut();
        devices.pad = pad;
        if pad.is_none() {
            devices.uses_pad = false;
            devices.buttons.clear();
        }
    }

    pub fn unlock_pico8(&self) -> bool {
        let first = self.settings.borrow_mut().unlock_pico8();
        if first {
            self.save();
        }
        first
    }

    /// Writes the settings to their file.
    fn save(&self) {
        let Some(store) = self.store.as_ref().filter(|_| !self.rehearses.get()) else {
            return;
        };
        if let Err(error) = store.save(&self.settings.borrow()) {
            let path = store.path();
            let error = format!("cannot write {}: {error}", path.display());
            self.push(Change::Unsaved(error));
        }
    }

    /// Drops presses from before a menu opened, such as the one that opened it.
    fn forget_presses(&self) {
        let devices = &mut *self.devices.borrow_mut();
        (devices.key, devices.button) = (None, None);
    }

    /// Whether the mountain's aim binding is held on the keyboard or pad.
    pub(crate) fn held(&self, key: Key, button: PadButton) -> bool {
        let held = self.devices.borrow();
        held.keys.contains(&key) || held.buttons.contains(&button)
    }
}

// ---------------------------------------------------------------------------
// Motion
// ---------------------------------------------------------------------------

pub(crate) fn cube_in(t: f32) -> f32 {
    t * t * t
}

pub(crate) fn cube_out(t: f32) -> f32 {
    1.0 - cube_in(1.0 - t)
}

pub(crate) fn cube_in_out(t: f32) -> f32 {
    if t <= 0.5 {
        cube_in(t * 2.0) / 2.0
    } else {
        cube_out(t * 2.0 - 1.0) / 2.0 + 0.5
    }
}

/// Goes a little below 0 before it rises.
fn back_in(t: f32) -> f32 {
    t * t * (2.70158 * t - 1.70158)
}

fn sine_in_out(t: f32) -> f32 {
    0.5 - (t * std::f32::consts::PI).cos() / 2.0
}

pub(crate) fn sine_out(t: f32) -> f32 {
    (t * std::f32::consts::FRAC_PI_2).sin()
}

/// Moves `value` towards `target` by at most `step`.
pub(crate) fn approach(value: &mut f32, target: f32, step: f32) {
    *value = if *value > target {
        (*value - step).max(target)
    } else {
        (*value + step).min(target)
    };
}

pub(crate) fn flag(on: bool) -> f32 {
    f32::from(u8::from(on))
}

pub(crate) fn lerp(from: Vec2, to: Vec2, t: f32) -> Vec2 {
    vec2(from.x + (to.x - from.x) * t, from.y + (to.y - from.y) * t)
}

/// A decaying shake, for things that were just selected.
#[derive(Clone, Copy)]
pub(crate) struct Wiggler {
    length: f32,
    frequency: f32,
    /// Seconds since the start. Past `length` it rests.
    age: f32,
}

impl Wiggler {
    pub(crate) const fn new(length: f32, frequency: f32) -> Self {
        Self {
            length,
            frequency,
            age: length,
        }
    }

    pub(crate) fn start(&mut self) {
        self.age = 0.0;
    }

    pub(crate) fn update(&mut self) {
        self.age = (self.age + DELTA).min(self.length);
    }

    pub(crate) fn value(&self) -> f32 {
        let phase = self.age * self.frequency * std::f32::consts::TAU;
        phase.cos() * (1.0 - self.age / self.length)
    }
}

/// Something that slides in from beyond the screen and back out.
#[derive(Default)]
struct Drawer {
    open: bool,
    /// Ticks before it moves.
    wait: u32,
    /// From 0, shut, to 1.
    progress: f32,
}

impl Drawer {
    /// Opens or shuts it after `wait` ticks.
    fn slide(&mut self, open: bool, wait: u32) {
        (self.open, self.wait) = (open, wait);
    }

    fn update(&mut self, seconds: f32) {
        if self.wait > 0 {
            self.wait -= 1;
            return;
        }
        approach(&mut self.progress, flag(self.open), DELTA / seconds);
    }

    /// How far from its open place it is, from 0 to 1. The game eases out on
    /// the way in and in on the way out, which is the same curve.
    fn away(&self) -> f32 {
        cube_in(1.0 - self.progress)
    }
}

// ---------------------------------------------------------------------------
// Input
// ---------------------------------------------------------------------------

/// Directions, in the order of [`Keys::held`].
const LEFT: usize = 0;
const RIGHT: usize = 1;
const UP: usize = 2;
const DOWN: usize = 3;

/// Turns raw input into menu presses. A held direction repeats.
#[derive(Clone, Default)]
struct Keys {
    /// Seconds until each held direction repeats, or `None` when it is up.
    held: [Option<f32>; 4],
    stick: [bool; 4],
}

/// What was pressed this tick.
#[derive(Clone, Copy, Default)]
struct Press {
    way: [bool; 4],
    /// The direction is held, not newly pressed.
    repeating: bool,
    /// Every direction that is down, newly or not.
    held: [bool; 4],
    confirm: bool,
    cancel: bool,
    /// Not set for Escape, which has its own meaning.
    pause: bool,
    journal: bool,
    escape: bool,
    /// Confirm is down, newly or not.
    holds_confirm: bool,
    /// How far left or right is held, from -1 to 1.
    lean: f32,
    /// The key or button itself.
    key: Option<Key>,
    button: Option<PadButton>,
}

impl Keys {
    const FIRST_REPEAT: f32 = 0.4;
    const NEXT_REPEAT: f32 = 0.1;
    /// How far the stick must lean.
    const STICK: f32 = 0.4;

    fn read(&mut self, input: &Input, console: &Console) -> Press {
        let devices = &mut *console.devices.borrow_mut();
        let (key, button) = (devices.key.take(), devices.button.take());
        let escape = key == Some(Key::Escape);
        let steer = |button| flag(input.held.has(button));
        let (x, y) = input.stick_position();
        let lean = steer(Button::Right) - steer(Button::Left) + x;
        let ways = [
            (Button::Left, -x),
            (Button::Right, x),
            (Button::Up, -y),
            (Button::Down, y),
        ];
        let mut press = Press {
            confirm: input.pressed.has(Button::Confirm),
            cancel: input.pressed.has(Button::Cancel),
            // The runtime also reports Escape as pause.
            pause: input.pressed.has(Button::Pause) && !escape,
            journal: input.pressed.has(Button::Journal),
            escape,
            holds_confirm: input.held.has(Button::Confirm),
            lean: lean.clamp(-1.0, 1.0),
            key,
            button,
            ..Press::default()
        };
        for (index, (button, lean)) in ways.into_iter().enumerate() {
            let held = &mut self.held[index];
            // Tilting the stick is a new press even when the d-pad is held.
            let tilted = lean >= Self::STICK;
            let stick_pressed = tilted && !self.stick[index];
            self.stick[index] = tilted;
            if !input.held.has(button) && !tilted {
                *held = None;
                continue;
            }
            match held {
                Some(wait) if !input.pressed.has(button) && !stick_pressed => {
                    *wait -= DELTA;
                    if *wait <= 0.0 {
                        *wait = Self::NEXT_REPEAT;
                        press.way[index] = true;
                        press.repeating = true;
                    }
                }
                _ => {
                    *held = Some(Self::FIRST_REPEAT);
                    press.way[index] = true;
                }
            }
        }
        press.held = self.held.map(|wait| wait.is_some());
        press
    }
}

// ---------------------------------------------------------------------------
// Art
// ---------------------------------------------------------------------------

/// A sprite's own copy of its pixels, so that the large pages can be dropped.
#[derive(Clone)]
struct Picture {
    image: Image,
    /// How much of the interface a pixel of `image` covers, each way.
    pixel: f32,
    /// Where the image sits in the frame it was trimmed from.
    offset: Vec2,
    /// Size of that frame.
    size: Vec2,
}

/// How large a picture is drawn, which decides how much of it is worth keeping.
#[derive(Clone, Copy)]
enum Use {
    /// At its own size or below. The canvas is half the size of the interface,
    /// so half the pixels do. The rest would only be skipped, and slowly.
    Interface,
    /// Pixel art that is drawn larger than it is.
    Enlarged,
}

/// Averages each square of four pixels into one.
fn halve(image: &Image) -> Image {
    let (width, height) = (image.width as usize, image.height as usize);
    let (across, down) = (width.div_ceil(2), height.div_ceil(2));
    if image.rgba.is_empty() {
        return Image {
            width: across as u32,
            height: down as u32,
            rgba: Vec::new(),
        };
    }
    let (pixels, _) = image.rgba.as_chunks::<4>();
    let mut rgba = Vec::with_capacity(across * down * 4);
    for y in 0..down {
        for x in 0..across {
            // What lies past an odd edge is clear.
            let mut sum = [0_usize; 4];
            for row in y * 2..((y + 1) * 2).min(height) {
                for pixel in &pixels[row * width..][x * 2..((x + 1) * 2).min(width)] {
                    for (sum, channel) in sum.iter_mut().zip(pixel) {
                        *sum += usize::from(*channel);
                    }
                }
            }
            rgba.extend(sum.map(|channel| (channel / 4) as u8));
        }
    }
    Image {
        width: across as u32,
        height: down as u32,
        rgba,
    }
}

/// Reads an icon that is a file of its own, as those of the languages are, or
/// only its size.
fn load_png(path: &Path, has_pixels: bool) -> Result<Image, String> {
    let fail = |error: &dyn std::fmt::Display| format!("{}: {error}", path.display());
    let file = std::fs::File::open(path).map_err(|e| fail(&e))?;
    let mut reader = png::Decoder::new(std::io::BufReader::new(file))
        .read_info()
        .map_err(|e| fail(&e))?;
    if reader.output_color_type() != (png::ColorType::Rgba, png::BitDepth::Eight) {
        return Err(fail(&"icons must be 8-bit RGBA"));
    }
    let (width, height) = reader.info().size();
    if !has_pixels {
        return Ok(Image {
            width,
            height,
            rgba: Vec::new(),
        });
    }
    let size = reader.output_buffer_size();
    let mut rgba = vec![0; size.ok_or_else(|| fail(&"the image is too large"))?];
    reader.next_frame(&mut rgba).map_err(|e| fail(&e))?;
    // PNG keeps colour and alpha apart, and this module wants them multiplied.
    for [r, g, b, a] in rgba.as_chunks_mut::<4>().0 {
        for channel in [r, g, b] {
            *channel = (u16::from(*channel) * u16::from(*a) / 255) as u8;
        }
    }
    Ok(Image {
        width,
        height,
        rgba,
    })
}

impl Picture {
    /// An image that was not trimmed.
    fn whole(image: Image) -> Self {
        Self {
            pixel: 1.0,
            offset: Vec2::ZERO,
            size: vec2(image.width as f32, image.height as f32),
            image,
        }
    }

    fn new(sprite: &Sprite, page: &Image, use_as: Use) -> Result<Self, String> {
        let image = page.region(sprite.clip).map_err(|e| e.to_string())?;
        let (image, pixel) = match use_as {
            Use::Enlarged => (image, 1.0),
            Use::Interface => (halve(&image), 2.0),
        };
        Ok(Self {
            image,
            pixel,
            offset: vec2(sprite.draw_offset.0 as f32, sprite.draw_offset.1 as f32),
            size: vec2(sprite.width as f32, sprite.height as f32),
        })
    }
}

/// How chapter select shows a chapter.
struct ChapterLook {
    icon: &'static str,
    base: Color,
    accent: Color,
    text: Color,
    /// Which checkpoint's photo shows the cassette.
    cassette: Option<usize>,
}

const fn look(
    icon: &'static str,
    [base, accent]: [u32; 2],
    cassette: Option<usize>,
) -> ChapterLook {
    ChapterLook {
        icon,
        base: hex(base),
        accent: hex(accent),
        text: WHITE,
        cassette,
    }
}

pub(crate) const fn hex(rgb: u32) -> Color {
    Color::rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

/// Indexed by chapter ID, like [`CHAPTERS`].
const LOOKS: [ChapterLook; CHAPTERS.len()] = [
    look("intro", [0x383838, 0x50AFAE], None),
    look("city", [0x6C7C81, 0x2F344B], Some(2)),
    look("oldsite", [0x247F35, 0xE4EF69], Some(0)),
    look("resort", [0xB93C27, 0xFFDD42], Some(2)),
    look("cliffside", [0xFF7F83, 0x6D54B7], Some(0)),
    look("temple", [0x8314BC, 0xDF72F9], Some(1)),
    look("reflection", [0x359FE0, 0x3C5CBC], Some(2)),
    ChapterLook {
        text: BLACK,
        ..look("summit", [0xFFD819, 0x197DB7], Some(3))
    },
    look("intro", [0x383838, 0x50AFAE], None),
    look("core", [0x761008, 0xE0201D], Some(3)),
    look("farewell", [0x240D7C, 0xFF6AA9], None),
];

/// Everything the menus draw with. [`Menu`] and [`PauseMenu`] share one.
pub struct MenuArt {
    console: Rc<Console>,
    language: Language,
    font: Font,
    /// All that the player can choose from.
    languages: Rc<Languages>,
    /// Lowercase atlas name, a colon, then the lowercase sprite name.
    pictures: Rc<HashMap<String, Picture>>,
    /// The supplied 3D mountain art and packed meshes, shared by every view.
    pub(crate) mountain: Rc<crate::mountain::Art>,
    /// HiresSnow's trimmed flake and scrolling overlay.
    hires_snow: Rc<SnowArt>,
}

impl MenuArt {
    pub fn load(content: &Content, language: &Language) -> Result<Self, String> {
        let gui = open_atlas(content, "Gui", AtlasFormat::Packed)?;
        let gui_pages = gui.load_textures().map_err(|e| e.to_string())?;
        let font = load_font(content, language, &gui, &gui_pages)?;

        let mut pictures = HashMap::new();
        let mut keep = |atlas: &str, sprite: &Sprite, page: &Image| {
            let name = format!("{atlas}:{}", sprite.name.to_ascii_lowercase());
            let is_pixel_art = atlas == "face" || atlas == "photo" && name != "photo:polaroid";
            let use_as = if is_pixel_art {
                Use::Enlarged
            } else {
                Use::Interface
            };
            Picture::new(sprite, page, use_as).map(|picture| {
                pictures.insert(name, picture);
            })
        };
        const GUI_FOLDERS: [&str; 6] = [
            "areas/",
            "areaselect/",
            "collectables/",
            "controls/",
            "menu/",
            "save/",
        ];
        const GUI_NAMES: [&str; 18] = [
            "pico8",
            "adjustarrowleft",
            "adjustarrowright",
            "assistmode",
            "checkpoint",
            "creditsgradient",
            "cs_assistmode",
            "cs_variantmode",
            "dot",
            "dot_outline",
            "dotarrow",
            "dotarrow_outline",
            "logo",
            "matthewseiji",
            "postcard",
            "strawberryCountBG",
            "title",
            "x",
        ];
        for sprite in gui.sprites() {
            let name = sprite.name.as_str();
            if GUI_NAMES.iter().any(|key| name.eq_ignore_ascii_case(key))
                || GUI_FOLDERS.iter().any(|f| name.starts_with(f))
            {
                keep("gui", sprite, &gui_pages[sprite.source])?;
            }
        }
        let files = open_atlas(content, "FileSelect", AtlasFormat::Packed)?;
        let journal = open_atlas(content, "Journal", AtlasFormat::Packed)?;
        for (name, atlas) in [("file", &files), ("journal", &journal)] {
            let pages = atlas.load_textures().map_err(|e| e.to_string())?;
            for sprite in atlas.sprites() {
                keep(name, sprite, &pages[sprite.source])?;
            }
        }
        let checkpoints = open_atlas(content, "Checkpoints", AtlasFormat::Loose)?;
        let portraits = open_atlas(content, "Portraits", AtlasFormat::Loose)?;
        let faces = portraits.frames("madeline/normal").map(|s| ("face", s));
        for (name, atlas, sprite) in checkpoints
            .sprites()
            .iter()
            .map(|sprite| ("photo", &checkpoints, sprite))
            .chain(faces.map(|(name, sprite)| (name, &portraits, sprite)))
        {
            let page = atlas
                .load_texture(sprite.source)
                .map_err(|e| e.to_string())?;
            keep(name, sprite, &page)?;
        }
        // The Summit credits show four pictures from the Portraits atlas.
        for name in ["credits/a", "credits/b", "credits/c", "credits/d"] {
            let sprite = portraits
                .sprite(name)
                .ok_or_else(|| format!("the Portraits atlas has no picture {name:?}"))?;
            let page = portraits
                .load_texture(sprite.source)
                .map_err(|e| e.to_string())?;
            keep("portraits", sprite, &page)?;
        }

        let misc = open_atlas(content, "Misc", AtlasFormat::Loose)?;
        let overworld = open_atlas(content, "Overworld", AtlasFormat::Loose)?;
        for (name, atlas, sprite) in [
            ("misc", &misc, "fmod"),
            ("misc", &misc, "fna"),
            ("misc", &misc, "monogame"),
            ("misc", &misc, "xna"),
            ("overworld", &overworld, "vignette"),
        ] {
            let sprite = atlas
                .sprite(sprite)
                .ok_or_else(|| format!("the game's files have no picture {sprite:?}"))?;
            let page = atlas
                .load_texture(sprite.source)
                .map_err(|e| e.to_string())?;
            keep(name, sprite, &page)?;
        }

        let dialog = content.root().join("Dialog");
        let languages = Languages::load(&dialog).map_err(|e| e.to_string())?;
        for language in languages.ordered() {
            let icon = load_png(&dialog.join(&language.icon), gui.has_pixels())?;
            let icon = Picture::whole(icon);
            pictures.insert(language_icon(language), icon);
        }

        let mountain = Rc::new(crate::mountain::Art::load(content, &overworld)?);
        let hires_snow = Rc::new(SnowArt::load(content)?);
        Ok(Self {
            console: Rc::new(Console::without_host()),
            language: language.clone(),
            font,
            languages: Rc::new(languages),
            pictures: Rc::new(pictures),
            mountain,
            hires_snow,
        })
    }

    pub(crate) fn unlock_everything(&self, save: &mut SaveData) {
        save.unlock_everything();
        self.console.settings.borrow_mut().unlock_everything();
        self.console.save();
    }

    /// Lets the menus drawn with this read and change the host's settings.
    pub fn with_console(self, console: Rc<Console>) -> Self {
        Self { console, ..self }
    }

    pub(crate) fn console(&self) -> &Console {
        &self.console
    }

    /// The same pictures with English letters, as the credits' names use. Most
    /// languages share them with English, and reuse this art unchanged.
    pub(crate) fn credits_english(self: &Rc<Self>, content: &Content) -> Rc<Self> {
        let english = self.languages.select("english");
        if english.font_face == self.language.font_face
            && english.font_size == self.language.font_size
        {
            self.clone()
        } else {
            self.translate(content, "english")
                .map(Rc::new)
                .unwrap_or_else(|_| self.clone())
        }
    }

    /// The same pictures with another language's words and letters.
    fn translate(&self, content: &Content, id: &str) -> Result<Self, String> {
        let language = self.languages.select(id);
        let gui = open_atlas(content, "Gui", AtlasFormat::Packed)?;
        let gui_pages = gui.load_textures().map_err(|e| e.to_string())?;
        Ok(Self {
            console: self.console.clone(),
            language: language.clone(),
            font: load_font(content, language, &gui, &gui_pages)?,
            languages: self.languages.clone(),
            pictures: self.pictures.clone(),
            mountain: self.mountain.clone(),
            hires_snow: self.hires_snow.clone(),
        })
    }

    pub(crate) fn snow_art(&self) -> &SnowArt {
        &self.hires_snow
    }

    /// Panics if the game has no such art, because every name is fixed here.
    fn picture(&self, name: &str) -> &Picture {
        self.pictures
            .get(name)
            .unwrap_or_else(|| panic!("the game's files have no picture {name:?}"))
    }

    fn photo(&self, area: AreaKey, checkpoint: Option<&str>) -> Option<&Picture> {
        // The game names C-sides `HH`, which its photos never are.
        let side = ["", "H", "HH"][area.mode as usize];
        let mut name = format!("photo:{}{side}", area.id);
        if let Some(checkpoint) = checkpoint {
            let _ = write!(name, "_{checkpoint}");
        }
        self.pictures.get(&name.to_ascii_lowercase())
    }

    /// How a key or button looks, if the game drew it. `folder` is "keyboard"
    /// or a make of controller.
    fn control(&self, folder: &str, name: &str) -> Option<&Picture> {
        let name = name.to_ascii_lowercase();
        let find = |folder| self.pictures.get(&format!("gui:controls/{folder}/{name}"));
        find(folder).or_else(|| find("fallback"))
    }

    /// What to press for `action`: a button of `pad`, or a key without one.
    fn prompt(&self, action: settings::Action, pad: Option<Pad>) -> &Picture {
        let settings = self.console.settings.borrow();
        let binding = settings.binding(action);
        let found = match pad {
            Some(pad) => {
                let button = binding.buttons().first();
                button.and_then(|button| self.control(pad.folder(), button.name()))
            }
            None => {
                let key = binding.keys().iter().find(|&&key| key != Key::None);
                key.and_then(|key| self.control("keyboard", key.name()))
            }
        };
        found.unwrap_or_else(|| self.picture("gui:controls/keyboard/oemquestion"))
    }

    pub(crate) fn pico8_unlocked(&self) -> bool {
        self.console.settings.borrow().pico8_on_main_menu
    }

    /// Classic uses the host font and language for its pause and unlock screens.
    pub fn draw_pico8_overlay(&self, frame: &mut Frame, row: Option<usize>, alpha: f32) {
        let mut canvas = Canvas { art: self, image: blank(), time: 0.0 };
        canvas.cover(BLACK, 0.8 * alpha);
        if let Some(row) = row {
            for (i, key) in ["pico8_pause_continue", "pico8_pause_restart", "pico8_pause_quit"]
                .into_iter().enumerate()
            {
                let ink = Ink::outlined(canvas.highlight(i == row, WHITE));
                canvas.text(self.words(key), vec2(960.0, 440.0 + i as f32 * 100.0), ink);
            }
        } else {
            canvas.stamp(Stamp {
                justify: vec2(0.5, 1.0),
                alpha,
                ..Stamp::new(self.picture("gui:pico8"), vec2(960.0, 524.0))
            });
            let text = self.words("pico8_unlocked");
            let scale = (1500.0 / self.width(text)).min(1.0);
            canvas.text(text, vec2(960.0, 600.0), Ink::plain(WHITE, alpha).scale(scale));
            if alpha == 1.0 {
                canvas.stamp(Stamp::new(canvas.prompt(settings::Action::Confirm), vec2(960.0, 720.0)));
            }
        }
        canvas.put(frame);
    }

    /// Words for a menu, without commands.
    fn words(&self, key: &str) -> &str {
        self.language.clean(key)
    }

    /// Whether the font has every character of a name.
    fn can_write(&self, name: &str) -> bool {
        let font = self.font.size(self.language.font_size);
        name.chars().all(|c| font.advance(c).is_some())
    }

    fn line_height(&self) -> f32 {
        self.font.size(self.language.font_size).line_height() as f32
    }

    /// Characters of one line, and its width.
    fn lay_out(&self, line: &str, color: Color) -> (Vec<Node>, f32) {
        let metrics = self.font.size(self.language.font_size);
        let mut at = 0;
        let mut glyphs = Vec::new();
        let mut characters = line.chars().peekable();
        while let Some(character) = characters.next() {
            let Some(advance) = metrics.advance(character) else {
                continue;
            };
            glyphs.push((character, at as f32));
            at += advance;
            if let Some(&next) = characters.peek() {
                at += metrics.kerning(character, next);
            }
        }
        let width = at as f32;
        let node = |(index, (character, position))| {
            Node::Glyph(Glyph {
                index,
                character,
                position,
                line: 0,
                page: 0,
                delay: 0.0,
                line_width: width,
                color,
                scale: 1.0,
                rotation: 0.0,
                y_offset: 0.0,
                fade: 1.0,
                shake: false,
                wave: false,
                impact: false,
                punctuation: false,
            })
        };
        (glyphs.into_iter().enumerate().map(node).collect(), width)
    }

    fn draw_text(&self, image: &mut Image, text: &str, position: Vec2, ink: Ink) {
        let line_height = self.line_height() * ink.scale;
        let lines = text.split('\n').count() as f32;
        let mut at = position;
        at.y -= lines * line_height * ink.justify.y;
        let mut draw = |nodes: &[Node], at: Vec2, alpha: f32| {
            let style = TextStyle {
                position: (at.x, at.y),
                justify: (ink.justify.x, 0.0),
                scale: (ink.scale, ink.scale),
                alpha,
                time: 0.0,
                shake_seed: 0,
            };
            let size = self.language.font_size;
            draw_text(image, &self.font, size, nodes, &style);
        };
        for line in text.split('\n') {
            if ink.outline > 0.0 {
                let (shadow, _) = self.lay_out(line, BLACK);
                // An edge makes the letter taller, so the outline goes round both.
                let depths: &[f32] = if ink.edge.is_some() {
                    &[0.0, 4.0]
                } else {
                    &[0.0]
                };
                for (x, y) in AROUND {
                    for depth in depths {
                        let around = at + vec2(x * 2.0, y * 2.0 + depth);
                        draw(&shadow, around, ink.outline);
                    }
                }
            }
            if let Some(edge) = ink.edge {
                let (nodes, _) = self.lay_out(line, edge);
                draw(&nodes, at + vec2(0.0, 4.0), ink.alpha);
            }
            draw(&self.lay_out(line, ink.color).0, at, ink.alpha);
            at.y += line_height;
        }
    }

    /// Width of the widest line.
    fn width(&self, text: &str) -> f32 {
        let widths = text.split('\n').map(|line| self.lay_out(line, WHITE).1);
        widths.fold(0.0, f32::max)
    }

    fn sister_names(&self) -> TheoSisterNames<'_> {
        TheoSisterNames {
            usual: self.language.get("THEO_SISTER_NAME"),
            alternate: self.language.get("THEO_SISTER_ALT_NAME"),
        }
    }
}

fn load_font(
    content: &Content,
    language: &Language,
    gui: &Atlas,
    gui_pages: &[Image],
) -> Result<Font, String> {
    let folder = content.root().join("Dialog/Fonts");
    Font::load(&folder, &language.font_face, gui, gui_pages)
}

fn language_icon(language: &Language) -> String {
    format!("language:{}", language.id)
}

pub(crate) fn open_atlas(content: &Content, name: &str, format: AtlasFormat) -> Result<Atlas, String> {
    content.atlas(name, format)
}

pub(crate) fn blank() -> Image {
    Image {
        width: CANVAS.0 as u32,
        height: CANVAS.1 as u32,
        rgba: vec![0; CANVAS.0 * CANVAS.1 * 4],
    }
}

// ---------------------------------------------------------------------------
// Drawing
// ---------------------------------------------------------------------------

/// How to draw a [`Picture`].
struct Stamp<'a> {
    picture: &'a Picture,
    /// Uses only these rows of the frame: the first, and how many.
    rows: (f32, f32),
    position: Vec2,
    /// The point of the frame that lands on `position`, from 0 to 1.
    justify: Vec2,
    /// Negative values mirror.
    scale: Vec2,
    /// Radians, clockwise.
    rotation: f32,
    color: Color,
    alpha: f32,
    /// Adds light instead of covering what is below, for the high-res snow.
    adds: bool,
}

impl<'a> Stamp<'a> {
    fn new(picture: &'a Picture, position: Vec2) -> Self {
        Self {
            picture,
            rows: (0.0, picture.size.y),
            position,
            justify: vec2(0.5, 0.5),
            scale: vec2(1.0, 1.0),
            rotation: 0.0,
            color: WHITE,
            alpha: 1.0,
            adds: false,
        }
    }
}

fn stamp(target: &mut Image, stamp: &Stamp<'_>) {
    let Picture {
        image,
        pixel,
        offset,
        size,
    } = stamp.picture;
    let (top, height) = stamp.rows;
    if stamp.scale.x == 0.0 || stamp.scale.y == 0.0 || stamp.alpha <= 0.0 || image.rgba.is_empty() {
        return;
    }
    let origin = vec2(size.x * stamp.justify.x, height * stamp.justify.y);
    let (sin, cos) = stamp.rotation.sin_cos();

    // The part of the rows that has pixels, relative to the first row.
    let stored = (image.width as f32 * pixel, image.height as f32 * pixel);
    let left_edge = offset.x;
    let right_edge = offset.x + stored.0;
    let top_edge = (offset.y - top).max(0.0);
    let bottom_edge = (offset.y + stored.1 - top).min(height);

    let unit = SCREEN.x / target.width as f32;
    let mut low = SCREEN * f32::MAX;
    let mut high = SCREEN * f32::MIN;
    for (u, v) in [
        (left_edge, top_edge),
        (right_edge, top_edge),
        (left_edge, bottom_edge),
        (right_edge, bottom_edge),
    ] {
        let (x, y) = (
            (u - origin.x) * stamp.scale.x,
            (v - origin.y) * stamp.scale.y,
        );
        let corner = vec2(
            (cos * x - sin * y + stamp.position.x) / unit,
            (sin * x + cos * y + stamp.position.y) / unit,
        );
        low = vec2(low.x.min(corner.x), low.y.min(corner.y));
        high = vec2(high.x.max(corner.x), high.y.max(corner.y));
    }
    // Casts saturate, so what lies off the canvas becomes an empty range.
    let columns = low.x.floor() as usize..(high.x.ceil() as usize).min(target.width as usize);
    let rows = low.y.floor() as usize..(high.y.ceil() as usize).min(target.height as usize);

    // Places in the image move evenly along a row, so fixed point steps do.
    let one = 65536.0 / pixel;
    let to_fixed = |place: f32| (place * one) as i64;
    let (step_u, step_v) = (
        to_fixed(cos * unit / stamp.scale.x),
        to_fixed(-sin * unit / stamp.scale.y),
    );
    let inside_u = 0..to_fixed(stored.0);
    // In stored pixels, unlike `top_edge` and `bottom_edge`.
    let inside_v = to_fixed(top_edge + top - offset.y)..to_fixed(bottom_edge + top - offset.y);
    if columns.is_empty() {
        return;
    }
    let tint = Tint::new(stamp.color, stamp.alpha);
    let (pixels, _) = image.rgba.as_chunks();
    let (width, height) = (image.width as usize, image.height as usize);
    let stride = target.width as usize;
    let (target, _) = target.rgba.as_chunks_mut();
    let first = (columns.start as f32 + 0.5) * unit - stamp.position.x;
    for row in rows {
        let line = &mut target[row * stride..][columns.clone()];
        // Turn the first pixel's centre back into a place in the picture.
        let y = (row as f32 + 0.5) * unit - stamp.position.y;
        let u = (cos * first + sin * y) / stamp.scale.x + origin.x - offset.x;
        let v = (cos * y - sin * first) / stamp.scale.y + origin.y + top - offset.y;
        let (mut u, mut v) = (to_fixed(u), to_fixed(v));
        for under in line {
            if inside_u.contains(&u) && inside_v.contains(&v) {
                let color = tint.apply(sample(pixels, width, height, u, v));
                if stamp.adds {
                    add_light(under, color);
                } else {
                    lay_over(under, color);
                }
            }
            u += step_u;
            v += step_v;
        }
    }
}

// Blending works on a pixel's four channels at once: one number holds each in
// 16 bits, of which a colour uses the low 8 and a product all of them. Weights
// run from 0 to 256. Doing it one channel at a time in floats took most of a
// tick for a single screen.

const CHANNELS: u64 = 0x00FF_00FF_00FF_00FF;
/// Rounds a product to the nearest colour.
const HALF: u64 = 0x0080_0080_0080_0080;

fn spread(pixel: [u8; 4]) -> u64 {
    let pixel = u64::from(u32::from_le_bytes(pixel));
    let pairs = (pixel | pixel << 16) & 0x0000_FFFF_0000_FFFF;
    (pairs | pairs << 8) & CHANNELS
}

fn gather(color: u64) -> [u8; 4] {
    let pairs = (color | color >> 8) & 0x0000_FFFF_0000_FFFF;
    ((pairs | pairs >> 16) as u32).to_le_bytes()
}

fn weigh(color: u64, weight: u64) -> u64 {
    ((color * weight + HALF) >> 8) & CHANNELS
}

/// Draws a premultiplied colour on a pixel.
fn lay_over(under: &mut [u8; 4], color: u64) {
    let alpha = color >> 48;
    if alpha == 0 {
        return;
    }
    if alpha == 255 {
        *under = gather(color);
        return;
    }
    // Stretch 255 to 256, so that opaque colours hide what is below.
    let keep = 256 - (alpha + (alpha >> 7));
    *under = gather(color + weigh(spread(*under), keep));
}

/// Adds a premultiplied colour to an opaque pixel. Its alpha counts twice, as in
/// the game, which leaves faint parts fainter.
fn add_light(under: &mut [u8; 4], color: u64) {
    let light = gather(weigh(color, (color >> 48) + (color >> 55)));
    for (under, light) in under.iter_mut().zip(light) {
        *under = under.saturating_add(light);
    }
}

/// What a picture's colours are multiplied by.
enum Tint {
    /// The same for each channel, which nearly every picture has.
    Even(u64),
    Each([u64; 4]),
}

impl Tint {
    fn new(color: Color, alpha: f32) -> Self {
        let weight = |channel: u8| {
            (f32::from(channel) / 255.0 * alpha.clamp(0.0, 1.0) * 256.0).round() as u64
        };
        if color == WHITE {
            Self::Even(weight(255))
        } else {
            Self::Each([color.r, color.g, color.b, 255].map(weight))
        }
    }

    fn apply(&self, color: u64) -> u64 {
        match self {
            Self::Even(256) => color,
            Self::Even(weight) => weigh(color, *weight),
            Self::Each(weights) => (0..4).fold(0, |tinted, index| {
                let channel = color & (0xFF << (index * 16));
                tinted | weigh(channel, weights[index]) & (0xFF << (index * 16))
            }),
        }
    }
}

/// Blends the four pixels around a point, given in 65536ths of a pixel.
fn sample(pixels: &[[u8; 4]], width: usize, height: usize, u: i64, v: i64) -> u64 {
    // Pixels have their colour at their centre.
    let (u, v) = ((u - 0x8000).max(0) as usize, (v - 0x8000).max(0) as usize);
    let (column, row) = (u >> 16, v >> 16);
    let (right, below) = ((u >> 8 & 0xFF) as u64, (v >> 8 & 0xFF) as u64);
    let next_column = (column + 1).min(width - 1);
    let next_row = (row + 1).min(height - 1);
    let pixel = |column: usize, row: usize| spread(pixels[row * width + column]);
    // These add up to exactly 256, so no channel spills into the next.
    let both = (right * below) >> 8;
    let sum = pixel(column, row) * (256 + both - right - below)
        + pixel(next_column, row) * (right - both)
        + pixel(column, next_row) * (below - both)
        + pixel(next_column, next_row) * both;
    ((sum + HALF) >> 8) & CHANNELS
}

/// How to draw text. Positions are of the whole block, which may have lines.
#[derive(Clone, Copy)]
pub(crate) struct Ink {
    justify: Vec2,
    scale: f32,
    color: Color,
    alpha: f32,
    /// Opacity of the 2 pixel outline.
    outline: f32,
    /// Colour of a 4 pixel lower edge.
    edge: Option<Color>,
}

impl Ink {
    /// Centred, with a black outline, as menus mostly are.
    fn outlined(color: Color) -> Self {
        Self {
            outline: 1.0,
            ..Self::plain(color, 1.0)
        }
    }

    fn plain(color: Color, alpha: f32) -> Self {
        Self {
            justify: vec2(0.5, 0.5),
            scale: 1.0,
            color,
            alpha,
            outline: 0.0,
            edge: None,
        }
    }

    fn justify(self, x: f32, y: f32) -> Self {
        Self {
            justify: vec2(x, y),
            ..self
        }
    }

    fn scale(self, scale: f32) -> Self {
        Self { scale, ..self }
    }

    /// Fades the text and its outline together.
    fn faded(self, alpha: f32) -> Self {
        Self {
            alpha: self.alpha * alpha,
            outline: self.outline * alpha,
            ..self
        }
    }
}

pub(crate) struct Canvas<'a> {
    pub(crate) art: &'a MenuArt,
    pub(crate) image: Image,
    /// Seconds since the menu opened.
    pub(crate) time: f32,
}

impl<'a> Canvas<'a> {
    /// The colour of the selected entry, which flashes, or of any other.
    fn highlight(&self, selected: bool, other: Color) -> Color {
        if !selected {
            return other;
        }
        let is_calm = self.art.console.settings.borrow().disable_flashes;
        if is_calm || self.time % 0.2 > 0.1 {
            hex(0x84FF54)
        } else {
            hex(0xFCFF59)
        }
    }

    /// What to press for `action` on the device that was used last.
    fn prompt(&self, action: settings::Action) -> &'a Picture {
        let devices = self.art.console.devices.borrow();
        let pad = devices.pad.filter(|_| devices.uses_pad);
        self.art.prompt(action, pad)
    }

    /// The width of a [`Canvas::hint`] at full size.
    fn hint_width(&self, label: &str, action: settings::Action) -> f32 {
        self.art.width(self.art.words(label)) + 8.0 + self.prompt(action).size.x
    }

    /// Says what a press does: words, then the key. `right` is the right end.
    fn hint(&mut self, label: &str, action: settings::Action, right: Vec2, scale: f32, alpha: f32) {
        let left = right.x - self.hint_width(label, action) * scale;
        self.stamp(Stamp {
            justify: vec2(1.0, 0.5),
            scale: vec2(scale, scale),
            alpha,
            ..Stamp::new(self.prompt(action), right)
        });
        let ink = Ink::outlined(WHITE).justify(0.0, 0.5).scale(scale);
        self.text(self.art.words(label), vec2(left, right.y), ink.faded(alpha));
    }

    fn picture(&mut self, name: &str, position: Vec2) {
        self.stamp(Stamp::new(self.art.picture(name), position));
    }

    fn stamp(&mut self, how: Stamp<'_>) {
        stamp(&mut self.image, &how);
    }

    /// Draws a picture with an outline, as the main menu's icons have.
    fn outlined_picture(&mut self, how: Stamp<'_>) {
        for (x, y) in AROUND {
            self.stamp(Stamp {
                position: how.position + vec2(x, y),
                color: BLACK,
                ..how
            });
        }
        self.stamp(how);
    }

    fn text(&mut self, text: &str, position: Vec2, ink: Ink) {
        self.art.draw_text(&mut self.image, text, position, ink);
    }

    /// Covers the whole screen.
    fn cover(&mut self, color: Color, alpha: f32) {
        self.fill(Vec2::ZERO, SCREEN, color, alpha);
    }

    fn fill(&mut self, position: Vec2, size: Vec2, color: Color, alpha: f32) {
        if alpha <= 0.0 {
            return;
        }
        let unit = self.image.width as f32 / SCREEN.x;
        let end = position + size;
        let width = self.image.width as usize;
        let height = self.image.height as usize;
        let columns = (position.x * unit) as usize..((end.x * unit) as usize).min(width);
        let rows = (position.y * unit) as usize..((end.y * unit) as usize).min(height);
        let paint = Tint::new(color, alpha).apply(CHANNELS);
        let (pixels, _) = self.image.rgba.as_chunks_mut();
        for row in rows {
            for pixel in &mut pixels[row * width..][columns.clone()] {
                lay_over(pixel, paint);
            }
        }
    }

    /// Lays the canvas over `frame`, on its interface.
    pub(crate) fn put(&self, frame: &mut Frame) {
        const STEP: usize = HUD_SCALE / DETAIL;
        let (pixels, _) = self.image.rgba.as_chunks::<4>();
        let (hud, _) = frame.hud().rgba.as_chunks_mut::<4>();
        let (rows, _) = hud.as_chunks_mut::<{ CANVAS.0 * STEP }>();
        for (y, row) in rows.iter_mut().enumerate() {
            let over = &pixels[y / STEP * CANVAS.0..][..CANVAS.0];
            for (under, &over) in row.as_chunks_mut::<STEP>().0.iter_mut().zip(over) {
                let color = spread(over);
                for under in under {
                    lay_over(under, color);
                }
            }
        }
    }

    /// Adds what is on a black canvas to the frame as light. The interface stays
    /// as see-through as it was, so the light also falls on the level behind it.
    pub(crate) fn put_light(&self, frame: &mut Frame) {
        const STEP: usize = HUD_SCALE / DETAIL;
        let (pixels, _) = self.image.rgba.as_chunks::<4>();
        let (hud, _) = frame.hud().rgba.as_chunks_mut::<4>();
        let (rows, _) = hud.as_chunks_mut::<{ CANVAS.0 * STEP }>();
        for (y, row) in rows.iter_mut().enumerate() {
            let over = &pixels[y / STEP * CANVAS.0..][..CANVAS.0];
            for (under, &[red, green, blue, _]) in row.as_chunks_mut::<STEP>().0.iter_mut().zip(over) {
                for under in under {
                    for (under, light) in under.iter_mut().zip([red, green, blue]) {
                        *under = under.saturating_add(light);
                    }
                }
            }
        }
    }

    /// MountainRenderer.Render overlays the overworld vignette at 0.2.
    pub(crate) fn vignette(&mut self) {
        let picture = self.art.picture("overworld:vignette");
        self.stamp(Stamp {
            alpha: 0.2,
            ..Stamp::new(picture, SCREEN * 0.5)
        });
    }

    /// Covers the canvas with black, for `FadeWipe`.
    pub(crate) fn blackout(&mut self, alpha: f32) {
        self.cover(BLACK, alpha);
    }

    /// The width that [`Canvas::counter`] centres.
    fn counter_width(&self, amount: &str, out_of: &str) -> f32 {
        64.0 + self.art.picture("gui:x").size.x + self.art.width(amount) + self.art.width(out_of)
    }

    /// An icon, a cross and a number, such as berries or deaths. `position` is
    /// the left end.
    fn counter(&mut self, icon: &str, position: Vec2, amount: &str, out_of: &str, bump: f32) {
        let cross = self.art.picture("gui:x").size.x;
        let numbers = position + vec2(64.0 + cross, 0.0);
        self.picture(icon, position + vec2(30.0, 0.0));
        self.picture("gui:x", position + vec2(62.0 + cross * 0.5, 2.0));
        let ink = Ink::outlined(WHITE).justify(0.0, 0.5);
        self.text(amount, numbers + vec2(0.0, bump * 18.0), ink);
        if !out_of.is_empty() {
            let after = numbers + vec2(self.art.width(amount), 0.0);
            let ink = Ink::outlined(Color::LIGHT_GRAY).justify(0.0, 0.5);
            self.text(out_of, after, ink);
        }
    }
}

const AROUND: [(f32, f32); 8] = [
    (-1.0, -1.0),
    (0.0, -1.0),
    (1.0, -1.0),
    (-1.0, 0.0),
    (1.0, 0.0),
    (-1.0, 1.0),
    (0.0, 1.0),
    (1.0, 1.0),
];

// ---------------------------------------------------------------------------
// Lists of choices
// ---------------------------------------------------------------------------

/// What a row of a [`List`] looks like, besides its text.
#[derive(Clone)]
enum Look {
    Title,
    /// Small words over the rows below, or just a gap if it has none.
    Heading {
        gap: bool,
    },
    Button {
        /// In a list with values, buttons stand on the left unless this is set.
        centered: bool,
    },
    /// One of several values.
    Choice {
        values: Vec<String>,
        index: usize,
        /// Which way it last moved: -1, 0 or 1.
        way: f32,
        bump: Wiggler,
    },
    /// The keys, or else the controller's buttons, that do something.
    Binding {
        action: settings::Action,
        of_pad: bool,
    },
    /// A button that also shows the current language.
    Language,
    /// Only a picture, with how far it has moved right.
    Icon {
        name: String,
        ease: f32,
    },
    /// How to change bindings. It stops at the top while the rest scrolls, and
    /// `ease` is how far the box around it has come in by then.
    Guide {
        of_pad: bool,
        ease: f32,
    },
}

impl Look {
    const BUTTON: Self = Self::Button { centered: false };

    fn choice(values: Vec<String>, index: usize) -> Self {
        Self::Choice {
            values,
            index,
            way: 0.0,
            bump: Wiggler::new(0.25, 3.0),
        }
    }
}

#[derive(Clone)]
struct Row<T> {
    text: String,
    look: Look,
    /// What it stands for. `None` cannot be selected.
    id: Option<T>,
    /// What confirming it plays.
    sound: Option<&'static str>,
    hidden: bool,
    wiggler: Wiggler,
}

/// What the player did to a row.
enum Event<T> {
    Press(T),
    /// Pressed journal, which clears a binding.
    Clear(T),
    Change {
        id: T,
        from: usize,
        to: usize,
    },
}

/// Rows from top to bottom, of which one is selected.
#[derive(Clone)]
struct List<T> {
    rows: Vec<Row<T>>,
    selected: usize,
    /// Middle of the list, which scrolls if it does not fit.
    y: f32,
    /// Whether it stays at `y` instead.
    is_fixed: bool,
    min_width: f32,
}

/// A key or button as a [`Look::Binding`] shows it.
enum Shown<'a> {
    Picture(&'a Picture),
    Name(String),
}

impl Shown<'_> {
    const NAME_SCALE: f32 = 0.7;

    fn width(&self, art: &MenuArt) -> f32 {
        match self {
            Self::Picture(picture) => picture.size.x,
            Self::Name(name) => art.width(name) * Self::NAME_SCALE + 16.0,
        }
    }
}

/// "LeftShift" to "Left Shift".
fn spaced(name: &str) -> String {
    let mut words = String::new();
    for letter in name.chars() {
        if letter.is_uppercase() && !words.is_empty() {
            words.push(' ');
        }
        words.push(letter);
    }
    words
}

impl<'a> Canvas<'a> {
    fn bound(&self, action: settings::Action, of_pad: bool) -> Vec<Shown<'a>> {
        let settings = self.art.console.settings.borrow();
        let binding = settings.binding(action);
        let (folder, names): (_, Vec<&str>) = if of_pad {
            let pad = self.art.console.devices.borrow().pad.unwrap_or(Pad::Xbox);
            let names = binding.buttons().iter().map(|button| button.name());
            (pad.folder(), names.collect())
        } else {
            let keys = binding.keys().iter().filter(|&&key| key != Key::None);
            ("keyboard", keys.map(|key| key.name()).collect())
        };
        let show = |name| match self.art.control(folder, name) {
            Some(picture) => Shown::Picture(picture),
            None => Shown::Name(spaced(name)),
        };
        names.into_iter().map(show).collect()
    }
}

impl<T: Clone> List<T> {
    const SPACING: f32 = 4.0;
    /// Least space above and below a list that scrolls.
    const MARGIN: f32 = 150.0;

    fn new() -> Self {
        Self {
            rows: Vec::new(),
            selected: 0,
            y: SCREEN.y / 2.0,
            is_fixed: false,
            min_width: 0.0,
        }
    }

    fn add(&mut self, text: &str, look: Look, id: Option<T>) -> &mut Row<T> {
        self.rows.push(Row {
            text: text.to_owned(),
            look,
            id,
            sound: Some("event:/ui/main/button_select"),
            hidden: false,
            wiggler: Wiggler::new(0.25, 3.0),
        });
        self.rows.last_mut().expect("just added")
    }

    fn heading(&mut self, text: &str) {
        self.add(text, Look::Heading { gap: true }, None);
    }

    /// Selects a row, or the first that can be, and scrolls there at once.
    fn open(&mut self, selected: Option<usize>, line: f32) {
        let first = self.rows.iter().position(Self::is_open);
        self.selected = selected.or(first).expect("some row can be selected");
        self.y = self.target_y(line);
    }

    fn is_open(row: &Row<T>) -> bool {
        row.id.is_some() && !row.hidden
    }

    /// With the space below it. `line` is the height of a line of text.
    fn height(row: &Row<T>, line: f32) -> f32 {
        if row.hidden {
            return 0.0;
        }
        Self::SPACING
            + match row.look {
                Look::Title | Look::Guide { .. } => line * 2.0,
                Look::Heading { gap } => flag(!row.text.is_empty()) * line * 0.6 + flag(gap) * 48.0,
                Look::Binding { .. } => line * 1.2,
                Look::Icon { .. } => 64.0,
                Look::Button { .. } | Look::Choice { .. } | Look::Language => line,
            }
    }

    fn total_height(&self, line: f32) -> f32 {
        let heights = self.rows.iter().map(|row| Self::height(row, line));
        heights.sum::<f32>() - Self::SPACING
    }

    /// The middle of a row, from the top of the list.
    fn offset(&self, index: usize, line: f32) -> f32 {
        let above = self.rows[..index].iter().map(|row| Self::height(row, line));
        above.sum::<f32>() + (Self::height(&self.rows[index], line) - Self::SPACING) / 2.0
    }

    fn target_y(&self, line: f32) -> f32 {
        let half = self.total_height(line) / 2.0;
        if self.is_fixed {
            self.y
        } else if half * 2.0 <= SCREEN.y - Self::MARGIN * 2.0 {
            SCREEN.y / 2.0
        } else {
            (SCREEN.y / 2.0 + half - self.offset(self.selected, line))
                .clamp(SCREEN.y - Self::MARGIN - half, Self::MARGIN + half)
        }
    }

    fn update(&mut self, line: f32) {
        let follow = 1.0 - 0.01_f32.powf(DELTA);
        self.y += (self.target_y(line) - self.y) * follow;
        let top = self.y - self.total_height(line) / 2.0;
        for index in 0..self.rows.len() {
            let is_above = top + self.offset(index, line) < 100.0;
            let row = &mut self.rows[index];
            row.wiggler.update();
            match &mut row.look {
                Look::Choice { bump, .. } => bump.update(),
                Look::Icon { ease, .. } => {
                    approach(ease, flag(index == self.selected), DELTA * 5.0);
                }
                Look::Guide { ease, .. } => approach(ease, flag(is_above), DELTA * 4.0),
                _ => {}
            }
        }
    }

    fn control(&mut self, press: &Press, sounds: &mut Vec<&'static str>) -> Option<Event<T>> {
        if press.way[DOWN] {
            self.step(1, press.repeating, sounds);
        } else if press.way[UP] {
            self.step(-1, press.repeating, sounds);
        }
        let row = &mut self.rows[self.selected];
        let id = row.id.clone().expect("the selected row can be selected");
        if let Look::Choice {
            values,
            index,
            way,
            bump,
        } = &mut row.look
        {
            let from = *index;
            let to = if press.way[LEFT] {
                from.checked_sub(1)
            } else if press.way[RIGHT] {
                Some(from + 1).filter(|&next| next < values.len())
            } else {
                // Confirm only flips what is on or off.
                (press.confirm && values.len() == 2).then_some(1 - from.min(1))
            }?;
            *way = if to > from { 1.0 } else { -1.0 };
            *index = to;
            bump.start();
            sounds.push(match to > from {
                true => "event:/ui/main/button_toggle_on",
                false => "event:/ui/main/button_toggle_off",
            });
            return Some(Event::Change { id, from, to });
        }
        if press.confirm {
            sounds.extend(row.sound);
            return Some(Event::Press(id));
        }
        let clears = press.journal && matches!(row.look, Look::Binding { .. });
        clears.then_some(Event::Clear(id))
    }

    /// Moves the selection past what cannot be selected. It wraps round only on
    /// a new press, and only if there are more than two choices.
    fn step(&mut self, way: isize, is_repeat: bool, sounds: &mut Vec<&'static str>) {
        let choices: Vec<usize> = (0..self.rows.len())
            .filter(|&index| Self::is_open(&self.rows[index]))
            .collect();
        let count = choices.len();
        let current = choices.iter().position(|&index| index == self.selected);
        let current = current.expect("the selected row can be selected");
        let next = match current.checked_add_signed(way) {
            Some(next) if next < count => next,
            _ if count > 2 && !is_repeat => (current + count).wrapping_add_signed(way) % count,
            _ => return,
        };
        self.selected = choices[next];
        self.rows[self.selected].wiggler.start();
        sounds.push(match way {
            1 => "event:/ui/main/rollover_down",
            _ => "event:/ui/main/rollover_up",
        });
    }

    /// The width of a row's left and right column.
    fn columns(row: &Row<T>, canvas: &Canvas<'_>) -> (f32, f32) {
        let art = canvas.art;
        let text = || art.width(&row.text);
        match &row.look {
            Look::Title | Look::Heading { .. } | Look::Button { centered: true } => (0.0, 0.0),
            Look::Button { .. } => (text(), 0.0),
            Look::Choice { values, .. } => {
                let widths = values.iter().map(|value| art.width(value));
                (text() + 32.0, widths.fold(0.0, f32::max) + 120.0)
            }
            Look::Binding { action, of_pad } => {
                let shown = canvas.bound(*action, *of_pad);
                (text(), shown.iter().map(|shown| shown.width(art)).sum())
            }
            Look::Language => (text(), art.picture(&language_icon(&art.language)).size.x),
            Look::Icon { name, .. } => (art.picture(name).size.x, 0.0),
            Look::Guide { .. } => (100.0, 0.0),
        }
    }

    /// Draws the list around `x`. Without focus nothing looks selected.
    fn draw(&self, canvas: &mut Canvas<'_>, x: f32, alpha: f32, has_focus: bool) {
        let line = canvas.art.line_height();
        let (mut left, mut right) = (0.0_f32, 0.0_f32);
        for row in &self.rows {
            let columns = Self::columns(row, canvas);
            (left, right) = (left.max(columns.0), right.max(columns.1));
        }
        let width = self.min_width.max(left + right);
        let has_values = self.rows.iter().any(|row| {
            matches!(
                row.look,
                Look::Choice { .. } | Look::Binding { .. } | Look::Language
            )
        });
        let place = Place {
            corner: vec2(x - width / 2.0, 0.0),
            width,
            alpha,
            has_values,
        };
        let top = self.y - self.total_height(line) / 2.0;
        // The guide lies over the rows that scroll past below it.
        for draws_guide in [false, true] {
            for (index, row) in self.rows.iter().enumerate() {
                let is_guide = matches!(row.look, Look::Guide { .. });
                if row.hidden || is_guide != draws_guide {
                    continue;
                }
                let y = top + self.offset(index, line) + row.wiggler.value() * 8.0;
                if !is_guide && !(-100.0..SCREEN.y + 100.0).contains(&y) {
                    continue;
                }
                let place = Place {
                    corner: vec2(place.corner.x, y),
                    ..place
                };
                row.draw(canvas, place, has_focus && index == self.selected);
            }
        }
    }

    /// Appends the selected row and its value.
    fn trace(&self, line: &mut String) {
        let row = &self.rows[self.selected];
        line.push_str(&row.text);
        match &row.look {
            Look::Choice { values, index, .. } => {
                let _ = write!(line, "={}", values[*index]);
            }
            Look::Icon { name, .. } => line.push_str(name),
            _ => {}
        }
    }
}

/// Where a row goes.
#[derive(Clone, Copy)]
struct Place {
    /// The left end of the row's middle.
    corner: Vec2,
    /// Of the whole list.
    width: f32,
    alpha: f32,
    /// Whether the list has a column of values, so that its words go left.
    has_values: bool,
}

impl<T> Row<T> {
    fn draw(&self, canvas: &mut Canvas<'_>, place: Place, is_chosen: bool) {
        let art = canvas.art;
        let Place {
            corner,
            width,
            alpha,
            has_values,
        } = place;
        let ink = |color| Ink {
            alpha,
            // Eight copies of a faint outline add up, so it fades faster.
            outline: alpha.powi(3),
            ..Ink::outlined(color)
        };
        let color = match self.id {
            Some(_) => canvas.highlight(is_chosen, WHITE),
            None => DARK_SLATE_GRAY,
        };
        let middle = corner + vec2(width / 2.0, 0.0);
        let right = corner.x + width;
        let words = ink(color).justify(0.0, 0.5);
        match &self.look {
            Look::Title => {
                let title = Ink {
                    edge: Some(DARK_SLATE_BLUE),
                    ..ink(GRAY).scale(2.0)
                };
                canvas.text(&self.text, middle, title);
            }
            Look::Heading { gap } => {
                let (at, side) = match has_values {
                    true => (corner, 0.0),
                    false => (middle, 0.5),
                };
                let at = at + vec2(0.0, flag(*gap) * 32.0);
                canvas.text(&self.text, at, ink(GRAY).justify(side, 0.5).scale(0.6));
            }
            Look::Button { centered } => match has_values && !centered {
                true => canvas.text(&self.text, corner, words),
                false => canvas.text(&self.text, middle, ink(color)),
            },
            Look::Choice {
                values,
                index,
                way,
                bump,
            } => {
                canvas.text(&self.text, corner, words);
                let widths = values.iter().map(|value| art.width(value));
                let column = widths.fold(0.0, f32::max) + 120.0;
                let bump = way * bump.value() * 8.0;
                let at = vec2(right - column / 2.0 + bump, corner.y);
                canvas.text(&values[*index], at, ink(color).scale(0.8));
                let sway = flag(is_chosen) * (canvas.time * 4.0).sin() * 4.0;
                for (arrow, side, x, can_move) in [
                    ("<", -1.0, right - column + 40.0, *index > 0),
                    (">", 1.0, right - 40.0, index + 1 < values.len()),
                ] {
                    let color = if can_move { color } else { DARK_SLATE_GRAY };
                    let pushed = flag(*way == side) * bump;
                    let at = vec2(x + pushed + flag(can_move) * side * sway, corner.y);
                    canvas.text(arrow, at, ink(color));
                }
            }
            Look::Binding { action, of_pad } => {
                canvas.text(&self.text, corner, words);
                let shown = canvas.bound(*action, *of_pad);
                let mut x = right - shown.iter().map(|shown| shown.width(art)).sum::<f32>();
                for shown in shown {
                    let at = vec2(x, corner.y);
                    let width = shown.width(art);
                    match shown {
                        Shown::Picture(picture) => canvas.stamp(Stamp {
                            justify: vec2(0.0, 0.5),
                            alpha,
                            ..Stamp::new(picture, at)
                        }),
                        Shown::Name(name) => {
                            let ink = ink(Color::LIGHT_GRAY).scale(Shown::NAME_SCALE);
                            canvas.text(&name, at + vec2(width / 2.0, 0.0), ink);
                        }
                    }
                    x += width;
                }
            }
            Look::Language => {
                canvas.text(&self.text, corner, words);
                let icon = art.picture(&language_icon(&art.language));
                canvas.stamp(Stamp {
                    justify: vec2(1.0, 0.5),
                    alpha,
                    ..Stamp::new(icon, vec2(right, corner.y))
                });
            }
            Look::Icon { name, ease } => {
                let at = corner + vec2(0.0, (1.0 - cube_out(alpha)) * 32.0);
                if is_chosen {
                    canvas.stamp(Stamp {
                        color,
                        alpha,
                        ..Stamp::new(art.picture("gui:dotarrow_outline"), at)
                    });
                }
                canvas.stamp(Stamp {
                    justify: vec2(0.0, 0.5),
                    alpha,
                    ..Stamp::new(art.picture(name), at + vec2(cube_in_out(*ease) * 32.0, 0.0))
                });
            }
            Look::Guide { of_pad, ease } => {
                let at = vec2(middle.x, corner.y.max(100.0));
                self.draw_guide(canvas, at, *of_pad, *ease, cube_out(alpha));
            }
        }
    }

    /// The text has a gap for each of the two prompts, marked by a bar.
    fn draw_guide(&self, canvas: &mut Canvas<'_>, at: Vec2, of_pad: bool, ease: f32, alpha: f32) {
        const SCALE: f32 = 0.6;
        let art = canvas.art;
        let pad = canvas.art.console.devices.borrow().pad;
        let pad = of_pad.then_some(pad.unwrap_or(Pad::Xbox));
        let prompts = [settings::Action::Confirm, settings::Action::Journal]
            .map(|action| art.prompt(action, pad));
        let words: Vec<&str> = self.text.split('|').collect();
        let width = words.iter().map(|words| art.width(words)).sum::<f32>()
            + prompts.iter().map(|prompt| prompt.size.x).sum::<f32>();
        let width = width * SCALE;
        let mut at = at + vec2(width / -2.0, 0.0);
        if ease > 0.0 {
            let box_corner = at + vec2(-22.0, -42.0);
            let box_size = vec2(width + 44.0, 84.0);
            canvas.fill(box_corner, box_size, WHITE, alpha * ease);
            let edge = vec2(2.0, 2.0);
            canvas.fill(box_corner + edge, box_size + edge * -2.0, BLACK, alpha);
        }
        let ink = Ink::outlined(GRAY).justify(0.0, 0.5).scale(SCALE);
        for (index, words) in words.into_iter().enumerate() {
            canvas.text(words, at, ink.faded(alpha));
            at.x += art.width(words) * SCALE;
            if let Some(prompt) = prompts.get(index) {
                canvas.stamp(Stamp {
                    justify: vec2(0.0, 0.5),
                    scale: vec2(SCALE, SCALE),
                    alpha,
                    ..Stamp::new(prompt, at)
                });
                at.x += prompt.size.x * SCALE;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// The menu
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Screen {
    Title,
    Main,
    Options,
    Credits,
    Files,
    Naming,
    Assist,
    Chapters,
    Journal,
    Panel,
}

/// Ticks from the one in which a routine of the original asks for a wait to the
/// one in which it goes on. The one that finds nothing left is among them.
const fn pause(seconds: f32) -> u32 {
    let mut left = seconds;
    let mut ticks = 1;
    while left > 0.0 {
        left -= DELTA;
        ticks += 1;
    }
    ticks
}

/// A move between screens: the old one leaves, then the new one enters. Each
/// has a routine for that, inside the one that moves on. That one starts in the
/// tick after the key, and starting or ending an inner one takes it a tick more.
struct Turn {
    to: Screen,
    /// Ticks since the key.
    age: u32,
    /// The `age` at which the new screen starts to enter, once the old one has
    /// said how long it takes to leave.
    enters: Option<u32>,
}

impl Turn {
    /// The `age` at which the old screen starts to leave.
    const LEAVES: u32 = 2;
}

/// Where the mountain is on its way from a new file to the Prologue.
#[derive(Clone, Copy)]
enum Departure {
    /// The files still slide out, for so many ticks.
    Files(u32),
    /// The camera goes to the cabin and rests there, for so many ticks.
    Cabin(u32),
}

/// The way from or to black.
struct Wipe {
    /// Ticks before it starts to show.
    wait: u32,
    /// From 0 to 1.
    progress: f32,
    /// What to do once black. `None` fades in instead.
    then: Option<Action>,
    /// The shape that closes for the chapter ahead. Without one, a plain fade.
    shape: Option<LevelWipe>,
    /// Whether the snow goes on falling in front of the black.
    behind_snow: bool,
}

impl Wipe {
    const LENGTH: f32 = 0.5;

    /// The overworld fades in from black, behind its snow.
    fn fade_in(progress: f32) -> Self {
        Self {
            wait: 0,
            progress,
            then: None,
            shape: None,
            behind_snow: true,
        }
    }

    /// Covers what is on the canvas. A shape needs the sharper pixels of the
    /// interface, so the canvas goes to `frame` first and starts over.
    fn draw(&self, canvas: &mut Canvas<'_>, frame: &mut Frame) {
        match &self.shape {
            Some(shape) => {
                canvas.put(frame);
                canvas.image = blank();
                shape.draw_shape(frame.hud());
            }
            None if self.then.is_some() => canvas.cover(BLACK, cube_out(self.progress)),
            None => canvas.cover(BLACK, 1.0 - cube_in(self.progress.min(1.0))),
        }
    }
}

/// Every screen but the pause menu.
pub struct Menu {
    art: Rc<MenuArt>,
    content: Content,
    store: SaveStore,
    /// The chosen file, from chapter select until its chapter starts.
    file: Option<(Slot, SaveData)>,
    actions: Vec<Action>,
    keys: Keys,
    /// Ticks since the menu opened.
    clock: u32,

    screen: Screen,
    turn: Option<Turn>,
    /// Ticks until the current screen takes input.
    busy: u32,
    /// Whether that is because it still comes in after another one.
    is_arriving: bool,
    wipe: Option<Wipe>,
    /// Black, waiting for the host to come back from a chapter.
    away: bool,

    /// How far the button hints are in.
    hints: f32,
    title: Title,
    main: MainMenu,
    /// There from opening until they have slid out.
    options: Option<OptionsScreen>,
    options_drawer: Drawer,
    /// There from opening until they have slid out.
    credits: Option<Credits>,
    files: Files,
    /// Since the menu opened or came back from a chapter.
    has_read_files: bool,
    naming: Naming,
    assist: AssistIntro,
    chapters: Chapters,
    /// The last one written, which may have been put away.
    journal: Option<Journal>,
    panel: Panel,
    /// What the chapter panel still counts up. It takes no key until that is done.
    counting: Option<CountUp>,
    /// The classified ending's presentation, if one is running.
    ending: Option<ending::EndingView>,
    /// Audio work for the application, oldest first.
    ending_steps: Vec<crate::sides::Step>,
    /// The sign for a save that the menu writes.
    save_sign: Option<SaveSign>,
    /// The 3D mountain, its camera and its foreground weather.
    mountain: crate::mountain::Mountain,
    /// The way to the Prologue, until the screen starts to close.
    departure: Option<Departure>,
    /// Whether the camera zooms in on the chosen chapter in the next tick.
    zooms_in: bool,
}

impl Menu {
    /// Opens at the title screen. `store` decides where files are kept, so it
    /// must not be the original game's folder.
    pub fn new(art: Rc<MenuArt>, content: Content, store: SaveStore) -> Self {
        let main = MainMenu::new(&art.console);
        Self {
            naming: Naming::new(&art),
            art,
            content,
            store,
            file: None,
            actions: vec![Action::StartMusic],
            keys: Keys::default(),
            clock: 0,
            screen: Screen::Title,
            turn: None,
            busy: 0,
            is_arriving: false,
            wipe: Some(Wipe::fade_in(0.0)),
            away: false,
            hints: 0.0,
            title: Title {
                shown: true,
                wait: 0,
                alpha: 1.0,
                fade: 1.0,
            },
            main,
            options: None,
            options_drawer: Drawer::default(),
            credits: None,
            files: Files::default(),
            has_read_files: false,
            assist: AssistIntro::default(),
            chapters: Chapters::default(),
            journal: None,
            panel: Panel::default(),
            counting: None,
            ending: None,
            ending_steps: Vec::new(),
            save_sign: None,
            mountain: crate::mountain::Mountain::new(),
            departure: None,
            zooms_in: false,
        }
    }

    /// The art in the language that the player has chosen.
    pub fn art(&self) -> Rc<MenuArt> {
        self.art.clone()
    }

    /// What is to play now: [`CREDITS_MUSIC`] during the credits, or [`MUSIC`].
    /// It only changes along with an [`Action::StartMusic`].
    pub fn music(&self) -> &'static str {
        match self.screen {
            Screen::Credits if self.turn.is_none() => CREDITS_MUSIC,
            _ => MUSIC,
        }
    }

    /// Leaves the Summit's completion picture for the credits. The caller
    /// takes the completed save to load the credits with, and the menu forgets
    /// the presentation so nothing of it is replayed later.
    pub fn credits_handoff(&mut self) -> Option<(Slot, SaveData)> {
        self.ending = None;
        self.ending_steps.clear();
        self.actions.clear();
        self.counting = None;
        self.wipe = None;
        self.file.take()
    }

    /// The snow in front of the map, for the scene after it.
    pub fn snow(&self) -> Snowfall {
        self.mountain.snow().clone()
    }

    /// Goes on with the snow of the scene before it.
    pub fn follow_snow(&mut self, snow: Snowfall) {
        self.mountain.follow_snow(snow);
    }

    pub fn return_from_pico8(&mut self) {
        let selected = self.main.selected;
        self.return_to_main();
        self.main.selected = selected;
    }

    /// Comes back after "save and quit".
    pub fn return_to_main(&mut self) {
        self.counting = None;
        self.reopen(Screen::Main);
        self.main.slide_in(0);
        self.main.selected = 0;
        self.busy = 1 + pause(0.2);
        self.mountain.main(true);
    }

    /// Comes back to the chapter that `save` was last in. `completed` moves on
    /// to the next chapter if this run was the first to finish it. The host
    /// must have written the save.
    pub fn return_to_map(&mut self, slot: Slot, mut save: SaveData, completed: bool) {
        // The results own the completion tally. Give-up needs the session
        // here to compare the records before it is cleared.
        let counting = if completed {
            None
        } else {
            CountUp::after(&save)
        };
        self.counting = None;
        self.reopen(Screen::Panel);
        let advance = completed && save.should_advance();
        save.current_session = None;
        let area = save.last_area;
        self.chapters.reset();
        self.file = Some((slot, save));
        if let Err(error) = self.open_panel() {
            // Without its map the chapter has no panel, but the others may.
            self.actions.push(Action::Error(error));
            self.screen = Screen::Chapters;
            self.busy = self.enter_chapters(Screen::Main);
            return;
        }
        // A failed panel hands back to chapter select without a count-up to gate it.
        self.counting = counting;
        self.panel.drawer = Drawer {
            open: true,
            wait: 0,
            progress: 1.0,
        };
        self.chapters.icons[area.id].snap_to_panel();
        self.mountain.select(&self.art.mountain, area.id, true);
        if advance {
            self.busy = 1 + pause(1.2);
            self.chapters.advance = Some(pause(1.0));
        }
    }

    fn reopen(&mut self, screen: Screen) {
        self.art.console.forget_presses();
        self.screen = screen;
        self.away = false;
        self.turn = None;
        self.busy = 0;
        self.is_arriving = false;
        self.hints = 0.0;
        self.wipe = Some(Wipe::fade_in(0.0));
        self.title = Title {
            shown: false,
            wait: 0,
            alpha: 0.0,
            fade: 0.0,
        };
        if self.art.pico8_unlocked() != self.main.entries.contains(&MainEntry::Pico8) {
            self.main = MainMenu::new(&self.art.console);
        }
        self.main.climb = Drawer::default();
        self.main.others = Drawer::default();
        self.panel.drawer = Drawer::default();
        self.files = Files::default();
        self.has_read_files = false;
        self.chapters = Chapters::default();
        self.ending = None;
        self.ending_steps.clear();
        self.save_sign = None;
        self.departure = None;
        self.zooms_in = false;
        self.actions.push(Action::StartMusic);
    }

    /// The HiresSnow particle target and the time it takes to get there.
    fn mountain_snow_target(&self) -> (f32, f32) {
        let next = self.turn.as_ref().filter(|turn| turn.age > 0);
        let title = next.map_or(self.screen, |turn| turn.to) == Screen::Title;
        let wipes = self.wipe.as_ref().is_some_and(|wipe| wipe.progress > 0.0)
            || self.ending.as_ref().is_some_and(ending::EndingView::opens_map);
        let target = if title || wipes { 1.0 } else { 0.0 };
        let duration = if wipes { Wipe::LENGTH } else { 1.0 };
        (target, duration)
    }

    /// The overworld moves its mountain after its screens.
    fn tick_mountain(&mut self) {
        let art = self.art.mountain.clone();
        let console = self.art.console.clone();
        let in_chapter = matches!(self.screen, Screen::Chapters | Screen::Panel) && self.file.is_some();
        let (target, duration) = self.mountain_snow_target();
        self.mountain.tick(&art, &console, in_chapter, target, duration);
    }

    /// Advances one tick and returns what happened, in order.
    pub fn tick(&mut self, input: &Input) -> Vec<Action> {
        let press = self.keys.read(input, &self.art.console);
        if self.ending.is_some() {
            self.clock += 1;
            self.tick_mountain();
            if self.tick_ending(&press, input) {
                // The tally returns focus before the panel reads this tick's
                // buttons, or goes straight on to the next chapter.
                match self.chapters.advance {
                    Some(_) => self.go(Screen::Chapters),
                    None => self.control_panel(press),
                }
            }
            return std::mem::take(&mut self.actions);
        }
        self.update_hints();
        // The keys go on repeating while the count-up keeps them from the panel.
        let press = if self.counts(&press) {
            Press::default()
        } else {
            press
        };
        if self.away {
            return std::mem::take(&mut self.actions);
        }
        self.clock += 1;
        SaveSign::step(&mut self.save_sign);
        self.update_wipe();
        if self.away {
            // Black since this tick, and the file is gone with the chapter.
            return std::mem::take(&mut self.actions);
        }
        self.update_departure();
        self.update_turn();

        let focused = self.turn.is_none() && self.busy == 0 && !self.is_leaving();
        // An unfocused screen sees no presses but still animates.
        let press = if focused { press } else { Press::default() };
        match self.screen {
            Screen::Title if press.confirm => {
                self.sound("event:/ui/main/title_firstinput");
                self.go(Screen::Main);
            }
            Screen::Main => self.control_main(press),
            Screen::Options => self.control_options(press),
            Screen::Credits if focused => self.control_credits(press),
            Screen::Journal if focused => self.control_journal(press),
            Screen::Assist => self.control_assist(press),
            Screen::Files => self.control_files(press),
            Screen::Naming => self.control_naming(press),
            Screen::Chapters if focused => self.control_chapters(press),
            Screen::Panel if focused && self.chapters.advance.is_some() => {
                self.go(Screen::Chapters);
            }
            Screen::Panel => self.control_panel(press),
            _ => {}
        }

        self.title.update();
        // The camera goes back to its place as the title is about to take the focus.
        if self.screen == Screen::Title && self.title.shown && self.busy <= 1 {
            self.mountain.snap_title();
        }
        self.main.update();
        self.options_drawer.update(0.25);
        let is_shut = self.options_drawer.progress == 0.0 && !self.options_drawer.open;
        if is_shut && self.screen != Screen::Options {
            self.options = None;
        }
        if let Some(credits) = &mut self.credits {
            credits.update();
            if !credits.drawer.open && credits.drawer.progress == 0.0 {
                self.credits = None;
            }
        }
        if let Some(journal) = &mut self.journal {
            journal.update();
        }
        self.assist.update();
        self.announce_files();
        self.files.update(self.screen, self.busy == 0);
        self.naming.update();
        let has_focus = focused && self.busy == 0 && self.screen == Screen::Chapters;
        if let Some(event) = self.chapters.update(&self.file, self.clock, has_focus) {
            self.sound(event);
        }
        if let Some((id, left)) = &mut self.chapters.reveal {
            *left -= DELTA;
            if *left <= 0.0 {
                self.chapters.icons[*id].wiggler.start();
                self.chapters.reveal = None;
                self.sound("event:/ui/postgame/unlock_newchapter_icon");
            }
        }
        self.panel.update(&self.file);
        self.tick_mountain();
        std::mem::take(&mut self.actions)
    }

    /// Moves the button hints. They go at once, but stay as they are while one
    /// screen follows another.
    fn update_hints(&mut self) {
        let leaves = self.turn.as_ref().is_some_and(|turn| turn.enters.is_some());
        let options = self.options.as_ref();
        let has_none = matches!(self.screen, Screen::Title | Screen::Naming) && !leaves;
        let picks_checkpoint = self.screen == Screen::Panel
            && match &self.panel.swap {
                // The list that is on its way in decides.
                Some(swap) => (swap.progress < 1.0) != self.panel.picks_checkpoint,
                None => self.panel.picks_checkpoint,
            };
        let shown = !has_none
            && !picks_checkpoint
            && !options.is_some_and(OptionsScreen::hides_hints)
            // A file that starts takes them along. The map's stay in view
            // until the chapter's wipe covers them.
            && !(self.is_leaving() && self.screen == Screen::Files)
            && self.counting.is_none()
            && self.chapters.advance.is_none()
            // The map takes them away while it does something of its own.
            && !(self.screen == Screen::Chapters && self.busy > 1 && !self.is_arriving);
        if !shown || self.turn.is_none() && !self.is_arriving {
            approach(&mut self.hints, flag(shown), DELTA * 4.0);
        }
    }

    /// Follows the camera from the files to the Prologue.
    fn update_departure(&mut self) {
        if std::mem::take(&mut self.zooms_in) {
            let area = self.panel.area.id;
            self.mountain.zoom(&self.art.mountain, area);
        }
        self.departure = match self.departure {
            Some(Departure::Files(left)) if left > 1 => Some(Departure::Files(left - 1)),
            Some(Departure::Files(_)) => {
                let travel = self.mountain.idle(&self.art.mountain, 0);
                Some(Departure::Cabin(pause(travel) + pause(0.3)))
            }
            Some(Departure::Cabin(left)) if left > 1 => Some(Departure::Cabin(left - 1)),
            Some(Departure::Cabin(_)) => {
                self.mountain.zoom(&self.art.mountain, 0);
                let start = Start::Chapter {
                    area: AreaKey::new(0, AreaMode::Normal),
                    checkpoint: None,
                };
                self.close_on(start, pause(0.4) - 1);
                None
            }
            None => None,
        };
    }

    /// One update of the chapter panel's count-up. True while it keeps the keys back.
    fn counts(&mut self, press: &Press) -> bool {
        let Some(counting) = &mut self.counting else {
            return false;
        };
        if counting.update(DELTA, press.pause) {
            self.counting = None;
        }
        self.counting.is_some()
    }

    /// Draws the whole frame.
    /// See [`crate::runtime::Game::mark_motion`]. Only the mountain's camera
    /// moves between ticks.
    pub fn mark_motion(&mut self) {
        self.mountain.mark_motion();
    }

    pub fn draw_interpolated(&mut self, alpha: f32, frame: &mut Frame) {
        let now = self.mountain.go_between(alpha);
        self.draw(frame);
        self.mountain.put_back(now);
    }

    pub fn draw(&self, frame: &mut Frame) {
        frame.clear([0, 0, 0, 255]);
        if self.away {
            return;
        }
        let presenting = self.ending.is_some();
        let tally = match self.ending.as_ref().map(ending::EndingView::view) {
            Some(crate::sides::View::Panel(tally)) => Some(tally),
            _ => None,
        };
        let mut canvas = Canvas {
            art: &self.art,
            image: blank(),
            time: self.clock as f32 * DELTA,
        };
        let covered_title = self.screen == Screen::Title && self.title.fade >= 1.0;
        if !covered_title && !(presenting && tally.is_none()) {
            self.mountain.draw(&mut canvas);
        }
        if presenting && tally.is_none() {
            canvas.cover(BLACK, 1.0);
        }
        self.title.draw(&mut canvas);
        self.main.draw(&mut canvas);
        if let Some(options) = &self.options {
            let away = self.options_drawer.away();
            canvas.cover(BLACK, 0.4 * (1.0 - away));
            options.draw(&mut canvas, SCREEN.x * away);
        }
        if let Some(credits) = &self.credits {
            credits.draw(&mut canvas);
        }
        let has_files = matches!(self.screen, Screen::Files | Screen::Naming | Screen::Assist);
        if has_files || self.files.is_sliding() {
            self.files.draw(&mut canvas, self.screen);
            self.naming.draw(&mut canvas, &self.files);
            self.assist.draw(&mut canvas);
        }
        if let Some((_, save)) = &self.file
            && (!presenting || tally.is_some())
        {
            self.panel.draw(&mut canvas, save, tally);
            self.chapters.draw(&mut canvas, save, &self.panel);
            if let Some(journal) = &self.journal {
                journal.draw(&mut canvas, save);
            }
        }
        self.draw_hints(&mut canvas);
        if let Some(sign) = &self.save_sign {
            sign.draw(&mut canvas.image, &self.art);
        }
        if let Some(tally) = tally {
            ending::draw_spotlight(&mut canvas, &tally.spotlight);
            if let Some(title) = &tally.title {
                let below = ending::from_point(tally.spotlight.centre) + vec2(0.0, 80.0);
                ending::draw_title(&mut canvas, title, below, 1.0);
            }
        }
        let wipe = self.wipe.as_ref();
        let behind_snow = |wipe: &&Wipe| wipe.behind_snow && !presenting;
        if let Some(wipe) = wipe.filter(behind_snow) {
            wipe.draw(&mut canvas, frame);
        }
        if let (Some(ending), Some((_, save))) = (&self.ending, &self.file) {
            ending.draw(&mut canvas, save);
        }
        if !presenting || tally.is_some() {
            self.mountain.draw_snow(&mut canvas);
        }
        if let Some(wipe) = wipe.filter(|wipe| !behind_snow(wipe)) {
            wipe.draw(&mut canvas, frame);
        }
        canvas.put(frame);
    }

    /// Appends tab-separated state, as [`crate::runtime::Game::trace`] does.
    pub fn trace(&self, line: &mut String) {
        if let Some(ending) = &self.ending {
            ending.trace(line);
            return;
        }
        let _ = write!(line, "{:?}", self.screen);
        if let Some(turn) = &self.turn {
            let _ = write!(line, ">{:?}", turn.to);
        }
        let _ = match self.screen {
            Screen::Title => Ok(()),
            Screen::Main => write!(line, "\t{}", self.main.selected),
            Screen::Options => {
                if let Some(options) = &self.options {
                    options.trace(line);
                }
                Ok(())
            }
            Screen::Credits => match &self.credits {
                Some(credits) => write!(line, "\tscroll={:.0}", credits.scroll),
                None => Ok(()),
            },
            Screen::Journal => {
                if let Some(journal) = &self.journal {
                    journal.trace(line);
                }
                Ok(())
            }
            Screen::Assist => {
                let AssistIntro { page, answer, .. } = self.assist;
                write!(line, "\tpage={page}\tanswer={answer}")
            }
            Screen::Files => {
                let Files { index, button, .. } = self.files;
                let is_open = self.files.is_open;
                write!(line, "\tslot={index}\topen={is_open}\tbutton={button}")
            }
            Screen::Naming => write!(line, "\t{:?}", self.files.slots[self.files.index].name),
            Screen::Chapters => match &self.file {
                Some((_, save)) => write!(line, "\tarea={}", save.last_area.id),
                None => Ok(()),
            },
            Screen::Panel => {
                let option = self.panel.option();
                write!(line, "\t{:?}\t{}", self.panel.area, option.label)
            }
        };
    }

    fn sound(&mut self, event: &'static str) {
        self.actions.push(Action::Sound(event));
    }

    fn is_leaving(&self) -> bool {
        self.departure.is_some() || self.wipe.as_ref().is_some_and(|wipe| wipe.then.is_some())
    }

    /// Fades to black, then acts.
    fn leave_with(&mut self, action: Action) {
        self.wipe = Some(Wipe {
            then: Some(action),
            behind_snow: false,
            ..Wipe::fade_in(0.0)
        });
    }

    /// Goes black after `wait` ticks, then plays. A chapter closes the screen
    /// with its own shape, but going on with a saved session is a plain fade.
    fn close_on(&mut self, start: Start, wait: u32) {
        // The panel is still on its way out and draws from the save, so the
        // launch gets a copy. `update_wipe` drops the original.
        let (slot, save) = self.file.clone().expect("a file was chosen");
        let (shape, behind_snow) = match &start {
            Start::Resume => (None, false),
            Start::Chapter { area, .. } => {
                let mut shape = LevelWipe::default();
                shape.close(area.id);
                (Some(shape), start.has_words())
            }
        };
        self.wipe = Some(Wipe {
            wait,
            progress: 0.0,
            then: Some(Action::Play(Box::new(Launch { slot, save, start }))),
            shape,
            behind_snow,
        });
    }

    fn update_wipe(&mut self) {
        let Some(wipe) = &mut self.wipe else { return };
        if wipe.wait > 0 {
            wipe.wait -= 1;
            return;
        }
        wipe.progress += DELTA / Wipe::LENGTH;
        if let Some(shape) = &mut wipe.shape {
            shape.update();
        }
        // One that has opened the screen lies there for another two ticks.
        let end = if wipe.then.is_some() { 1.0 } else { 1.0 + 1.5 * DELTA / Wipe::LENGTH };
        if wipe.progress >= end
            && let Some(done) = self.wipe.take()
            && let Some(action) = done.then
        {
            self.away = true;
            self.file = None;
            self.actions.push(action);
        }
    }

    // -- Moving between screens --

    fn go(&mut self, to: Screen) {
        self.turn = Some(Turn {
            to,
            age: 0,
            enters: None,
        });
    }

    /// Starts to leave the screen. Returns the ticks until its routine ends.
    /// The plain numbers are the original's own, counted as it ran.
    fn leave(&mut self, to: Screen) -> u32 {
        match self.screen {
            Screen::Title => {
                self.title.shown = false;
                self.title.wait = 4;
                self.mountain.main(false);
                // The title fades, and then the black behind it.
                69
            }
            Screen::Main => {
                self.main.slide_out(to);
                pause(0.2)
            }
            Screen::Options => self.leave_options(),
            Screen::Credits => self.leave_credits(),
            Screen::Journal => {
                self.sound("event:/ui/world_map/journal/back");
                self.save_sign = Some(SaveSign::after(0));
                self.mountain.journal(false);
                let journal = self.journal.as_mut().expect("this screen has it");
                journal.drawer.slide(false, 2);
                26
            }
            Screen::Assist => {
                self.assist.shown = false;
                15
            }
            Screen::Files => self.leave_files(to),
            Screen::Naming => {
                self.naming.shown = false;
                30
            }
            Screen::Chapters => self.leave_chapters(to),
            Screen::Panel => {
                self.panel.drawer.slide(false, 1);
                let area = self.panel.area.id;
                self.mountain.idle(&self.art.mountain, area);
                0
            }
        }
    }

    /// Enters a screen. Returns the ticks until it has the focus, counted in the
    /// same way.
    fn enter(&mut self, from: Screen) -> u32 {
        match self.screen {
            Screen::Title => {
                self.title.shown = true;
                self.title.wait = Title::REST;
                self.mountain.title();
                63
            }
            Screen::Main => {
                // Only the title and the files make the list wait.
                let wait = match from {
                    Screen::Title | Screen::Files => {
                        self.sound("event:/ui/main/whoosh_list_in");
                        pause(0.1)
                    }
                    _ => 0,
                };
                if from == Screen::Title {
                    self.main.selected = 0;
                }
                self.main.slide_in(wait);
                self.mountain.main(false);
                wait + pause(0.2) + 2
            }
            Screen::Options => {
                self.options = Some(OptionsScreen::new(&self.art, false));
                self.options_drawer.slide(true, 1);
                16
            }
            Screen::Credits => self.enter_credits(),
            Screen::Journal => {
                self.mountain.journal(true);
                let journal = self.journal.as_mut().expect("this screen has it");
                journal.drawer.slide(true, 1);
                25
            }
            Screen::Assist => self.enter_assist(),
            Screen::Files => self.enter_files(from),
            Screen::Naming => self.enter_naming(),
            Screen::Chapters => self.enter_chapters(from),
            Screen::Panel => {
                self.panel.drawer.slide(true, 2);
                let area = self.panel.area.id;
                self.mountain.select(&self.art.mountain, area, false);
                16
            }
        }
    }

    fn update_turn(&mut self) {
        self.busy = self.busy.saturating_sub(1);
        self.is_arriving &= self.busy > 0;
        let Some(turn) = &mut self.turn else { return };
        turn.age += 1;
        let (to, age, enters) = (turn.to, turn.age, turn.enters);
        if age == Turn::LEAVES {
            // The title rests for a tick before it does anything.
            let rests = u32::from(to == Screen::Title);
            let left = self.leave(to);
            if let Some(turn) = &mut self.turn {
                turn.enters = Some(age + left + 2 + rests);
            }
        } else if enters == Some(age) {
            let from = std::mem::replace(&mut self.screen, to);
            self.turn = None;
            self.busy = self.enter(from);
            self.is_arriving = self.turn.is_none();
        }
    }

    fn draw_hints(&self, canvas: &mut Canvas<'_>) {
        if self.hints <= 0.0 {
            return;
        }
        const SCALE: f32 = 0.5;
        const GAP: f32 = 32.0;
        let hints = [
            ("ui_cancel", settings::Action::Cancel),
            ("ui_confirm", settings::Action::Confirm),
        ];
        let widths = hints.map(|(label, action)| canvas.hint_width(label, action) * SCALE);
        let away = 40.0 + widths[0] + widths[1] + GAP;
        let mut right = 1880.0 + away * (1.0 - cube_out(self.hints));
        // The controller's bindings have their own guide to confirming.
        let options = self.options.as_ref();
        let has_guide = options.is_some_and(OptionsScreen::is_pad_config);
        let only_reads = matches!(self.screen, Screen::Credits | Screen::Journal);
        let count = if has_guide || only_reads { 1 } else { 2 };
        for ((label, action), width) in hints.into_iter().zip(widths).take(count) {
            canvas.hint(label, action, vec2(right, 1024.0), SCALE, 1.0);
            right -= width + GAP;
        }
    }
}

// -- Title --

struct Title {
    shown: bool,
    /// Ticks until the logo starts to come back, or the black behind it to go.
    wait: u32,
    /// Of the logo and text.
    alpha: f32,
    /// Of the black behind them.
    fade: f32,
}

impl Title {
    /// From the way back to the title until its logo shows.
    const REST: u32 = pause(0.4);

    fn update(&mut self) {
        if self.shown {
            if self.wait < Self::REST {
                approach(&mut self.fade, 1.0, DELTA * 2.0);
            }
            if self.wait > 0 {
                self.wait -= 1;
            } else {
                approach(&mut self.alpha, 1.0, DELTA / 0.6);
            }
        } else {
            approach(&mut self.alpha, 0.0, DELTA / 0.6);
            if self.alpha == 0.0 && self.wait > 0 {
                self.wait -= 1;
            } else if self.alpha == 0.0 {
                approach(&mut self.fade, 0.0, DELTA * 2.0);
            }
        }
    }

    fn draw(&self, canvas: &mut Canvas<'_>) {
        let time = canvas.time;
        canvas.cover(BLACK, self.fade);
        if self.alpha <= 0.0 {
            return;
        }
        let art = canvas.art;
        let alpha = self.alpha;
        let text_y = 1200.0 - 200.0 * cube_in_out(alpha);
        let prompt = canvas.prompt(settings::Action::Confirm);
        canvas.stamp(Stamp {
            justify: vec2(1.0, 1.0),
            alpha,
            ..Stamp::new(prompt, vec2(1840.0, text_y))
        });
        let version = format!("v.{}", crate::save::GAME_VERSION);
        let ink = Ink::plain(DARK_SLATE_BLUE, 1.0)
            .justify(0.0, 1.0)
            .scale(0.5);
        canvas.text(&version, vec2(80.0, text_y), ink);

        let center = SCREEN * 0.5;
        let scale = 0.5 + 0.5 * sine_out(alpha);
        let logo = art.picture("gui:logo");
        canvas.stamp(Stamp {
            scale: vec2(scale, scale),
            alpha,
            ..Stamp::new(logo, center)
        });

        // The reflection: strips of the title from the bottom up, each upside
        // down and pushed sideways by a wave.
        const STRIP: f32 = 4.0;
        let title = art.picture("gui:title");
        let title_scale = title.size.x / logo.size.x * scale;
        let count = ((title.size.y - 1.0) / STRIP).floor();
        let step = std::f32::consts::TAU / count * 2.0;
        let mut phase = time * 3.0;
        for index in 0..count as usize {
            let index = index as f32;
            let down = index / count;
            let wave = phase.sin() * 32.0 * down;
            let below = vec2(wave, logo.size.y * 0.5 + index * STRIP) * title_scale;
            canvas.stamp(Stamp {
                rows: (title.size.y - (index + 1.0) * STRIP, STRIP),
                scale: vec2(title_scale, -title_scale),
                alpha: cube_in(1.0 - down) * alpha * 0.9,
                ..Stamp::new(title, center + below)
            });
            phase += step * ((time + index * std::f32::consts::TAU * 0.04).sin() + 1.0);
        }
    }
}

// -- Main menu --

struct MainMenu {
    /// The large button. It stays a while after it was chosen.
    climb: Drawer,
    /// The small ones below it.
    others: Drawer,
    /// From top to bottom, of which the first is large.
    entries: Vec<MainEntry>,
    selected: usize,
    bounce: Wiggler,
    /// The large button's icon hops and shakes once it is chosen, and no longer
    /// bounces with its label.
    is_chosen: bool,
    hop: Wiggler,
    shake: Wiggler,
    /// How far each small button has moved right, as it does when selected.
    eases: Vec<f32>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MainEntry {
    Climb,
    Pico8,
    Options,
    Credits,
    Exit,
}

impl MainMenu {
    fn new(console: &Console) -> Self {
        use MainEntry::*;
        let mut entries = vec![Climb, Options, Credits, Exit];
        if console.settings.borrow().pico8_on_main_menu {
            entries.insert(1, Pico8);
        }
        entries.retain(|&entry| console.has_host || entry != Options);
        Self {
            climb: Drawer::default(),
            others: Drawer::default(),
            selected: 0,
            bounce: Wiggler::new(0.25, 4.0),
            is_chosen: false,
            hop: Wiggler::new(0.4, 2.0),
            shake: Wiggler::new(0.3, 6.0),
            eases: vec![0.0; entries.len()],
            entries,
        }
    }

    /// After `wait` ticks.
    fn slide_in(&mut self, wait: u32) {
        self.climb.slide(true, wait);
        self.others.slide(true, wait);
        self.is_chosen = false;
    }

    /// The large button waits for the next screen if it leads there.
    fn slide_out(&mut self, to: Screen) {
        let stays = self.selected == 0 && to != Screen::Title;
        let wait = if stays { 2 * pause(0.2) } else { 0 };
        self.climb.slide(false, wait);
        self.others.slide(false, 0);
    }

    fn select(&mut self, index: usize) {
        self.selected = index;
        self.is_chosen = false;
        self.bounce.start();
    }

    fn update(&mut self) {
        self.climb.update(0.2);
        self.others.update(0.2);
        self.bounce.update();
        self.hop.update();
        self.shake.update();
        for (index, ease) in self.eases.iter_mut().enumerate() {
            approach(ease, flag(self.selected == index), DELTA * 6.0);
        }
    }

    fn draw(&self, canvas: &mut Canvas<'_>) {
        if self.climb.progress <= 0.0 && self.others.progress <= 0.0 {
            return;
        }
        let art = canvas.art;
        let climb = vec2(320.0 - 640.0 * self.climb.away(), 160.0);
        let bounce = |index| flag(self.selected == index) * self.bounce.value() * 8.0;
        // Long words shrink to fit.
        let fit = |text: &str, scale: f32, limit: f32| scale.min(limit / art.width(text));

        let icon = art.picture("gui:menu/start");
        let bottom = climb + vec2(0.0, icon.size.y + bounce(0));
        let hop = -(self.hop.value() * 40.0).abs();
        let lift = if self.is_chosen { hop - bounce(0) } else { hop };
        canvas.outlined_picture(Stamp {
            justify: vec2(0.5, 1.0),
            rotation: (self.shake.value() * 10.0).to_radians(),
            ..Stamp::new(icon, bottom + vec2(0.0, lift))
        });
        let label = art.words("menu_begin");
        let ink = Ink::outlined(canvas.highlight(self.selected == 0, WHITE));
        let ink = ink.scale(fit(label, 1.5, 256.0));
        canvas.text(label, bottom + vec2(0.0, 48.0), ink);

        let others = vec2(320.0 - 640.0 * self.others.away(), 160.0);
        let mut at = others + vec2(-140.0, icon.size.y + art.line_height() * 1.5 + 48.0);
        for (index, entry) in self.entries.iter().enumerate().skip(1) {
            let (label, icon) = match entry {
                MainEntry::Climb => unreachable!("it comes first"),
                MainEntry::Pico8 => ("menu_pico8", "gui:menu/pico8"),
                MainEntry::Options => ("menu_options", "gui:menu/options"),
                MainEntry::Credits => ("menu_credits", "gui:menu/credits"),
                MainEntry::Exit => ("menu_exit", "gui:menu/exit"),
            };
            let shift = vec2(cube_in_out(self.eases[index]) * 32.0, bounce(index));
            let icon = art.picture(icon);
            let scale = 64.0 / icon.size.x;
            canvas.outlined_picture(Stamp {
                justify: vec2(0.0, 0.5),
                scale: vec2(scale, scale),
                ..Stamp::new(icon, at + shift)
            });
            let label = art.words(label);
            let ink = Ink::outlined(canvas.highlight(self.selected == index, WHITE));
            let ink = ink.justify(0.0, 0.5).scale(fit(label, 1.0, 400.0));
            canvas.text(label, at + shift + vec2(84.0, 0.0), ink);
            at.y += art.line_height() * 1.25;
        }
    }
}

impl Menu {
    fn control_main(&mut self, press: Press) {
        if press.confirm {
            match self.main.entries[self.main.selected] {
                MainEntry::Climb => {
                    self.sound("event:/ui/main/whoosh_list_out");
                    self.sound("event:/ui/main/button_climb");
                    self.main.is_chosen = true;
                    self.main.bounce.start();
                    self.main.hop.start();
                    self.main.shake.start();
                    self.go(Screen::Files);
                }
                MainEntry::Pico8 => {
                    self.sound("event:/ui/main/button_select");
                    self.leave_with(Action::Pico8);
                }
                MainEntry::Options => {
                    self.sound("event:/ui/main/button_select");
                    self.sound("event:/ui/main/whoosh_large_in");
                    self.go(Screen::Options);
                }
                MainEntry::Credits => {
                    self.sound("event:/ui/main/button_select");
                    self.sound("event:/ui/main/whoosh_large_in");
                    self.go(Screen::Credits);
                }
                MainEntry::Exit => {
                    self.sound("event:/ui/main/button_select");
                    self.leave_with(Action::Quit);
                }
            }
        } else if press.cancel {
            self.sound("event:/ui/main/whoosh_list_out");
            self.sound("event:/ui/main/button_back");
            self.go(Screen::Title);
        } else if press.way[UP] && self.main.selected > 0 {
            self.sound("event:/ui/main/rollover_up");
            self.main.select(self.main.selected - 1);
        } else if press.way[DOWN] && self.main.selected + 1 < self.main.entries.len() {
            self.sound("event:/ui/main/rollover_down");
            self.main.select(self.main.selected + 1);
        }
    }

    fn control_options(&mut self, press: Press) {
        let options = self.options.as_mut().expect("this screen has them");
        let mut sounds = Vec::new();
        let exit = options.tick(&press, &self.art, &mut sounds);
        self.actions.extend(sounds.into_iter().map(Action::Sound));
        self.translate();
        // Pause does nothing here, as there is no chapter to go back to.
        if exit == Some(Exit::Back) {
            self.sound("event:/ui/main/button_back");
            self.go(Screen::Main);
        }
    }

    /// Puts everything into the language that the settings name, if it is new.
    fn translate(&mut self) {
        let mut settings = self.art.console.settings.borrow_mut();
        if settings.language == self.art.language.id {
            return;
        }
        match self.art.translate(&self.content, &settings.language) {
            Ok(art) => {
                drop(settings);
                self.art = Rc::new(art);
                self.naming = Naming::new(&self.art);
                if let Some(options) = &mut self.options {
                    options.relabel(&self.art);
                }
                self.art.console.push(Change::Language);
            }
            Err(error) => {
                settings.language.clone_from(&self.art.language.id);
                self.actions.push(Action::Error(error));
            }
        }
    }

    /// The settings are written before anything moves.
    fn leave_options(&mut self) -> u32 {
        self.sound("event:/ui/main/whoosh_large_out");
        self.art.console.save();
        self.save_sign = Some(SaveSign::after(0));
        self.options_drawer.slide(false, 3);
        17
    }
}

// ---------------------------------------------------------------------------
// File select
// ---------------------------------------------------------------------------

#[derive(Default)]
enum Contents {
    #[default]
    Empty,
    Corrupt,
    Ready(Box<SaveData>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FileButton {
    Continue,
    Begin,
    Rename,
    Assist,
    Variant,
    Delete,
}

/// One of the three files on screen.
struct FileSlot {
    contents: Contents,
    /// The save's name, or the one a new file would get.
    name: String,
    /// The modes chosen here, never both. The save takes them on when it starts.
    assist: bool,
    variant: bool,
    from: Vec2,
    to: Vec2,
    /// Of the slide between those, from 0 to 1.
    progress: f32,
    /// How far the ticket and card are drawn apart, from 0 to 1.
    highlight: f32,
    /// Seconds until `highlight` may grow.
    highlight_wait: f32,
    /// Ticks until it moves or changes at all.
    wait: u32,
    /// How far the buttons are out.
    selected: f32,
}

impl Default for FileSlot {
    fn default() -> Self {
        let off_screen = vec2(SCREEN.x * 1.5, SCREEN.y * 0.5);
        Self {
            contents: Contents::Empty,
            name: String::new(),
            assist: false,
            variant: false,
            from: off_screen,
            to: off_screen,
            progress: 1.0,
            highlight: 0.0,
            highlight_wait: 0.0,
            wait: 0,
            selected: 0.0,
        }
    }
}

impl FileSlot {
    const SELECTED: Vec2 = vec2(960.0, 440.0);

    fn idle(index: usize) -> Vec2 {
        vec2(960.0, 230.0 + 310.0 * index as f32)
    }

    fn position(&self) -> Vec2 {
        lerp(self.from, self.to, cube_in_out(self.progress))
    }

    fn slide(&mut self, to: Vec2) {
        self.from = self.position();
        self.to = to;
        self.progress = 0.0;
        self.wait = 0;
    }

    fn show(&mut self, index: usize) {
        self.highlight = 0.0;
        self.highlight_wait = 0.35;
        self.slide(Self::idle(index));
    }

    fn save(&self) -> Option<&SaveData> {
        match &self.contents {
            Contents::Ready(save) => Some(save),
            _ => None,
        }
    }

    fn buttons(&self, settings: &Settings) -> Vec<FileButton> {
        use FileButton::*;
        let (mut buttons, has_variants) = match &self.contents {
            Contents::Corrupt => return vec![Delete],
            Contents::Empty => (vec![Begin, Rename, Assist], settings.variants_unlocked),
            Contents::Ready(save) => (vec![Continue, Assist], settings.offers_variants(save)),
        };
        if has_variants {
            buttons.push(Variant);
        }
        if self.save().is_some() {
            buttons.push(Delete);
        }
        buttons
    }

    /// Turns on what was chosen here in a save that is about to start.
    fn set_modes(&self, save: &mut SaveData) {
        (save.assist_mode, save.variant_mode) = (self.assist, self.variant);
        save.enforce_assist_rules();
    }
}

struct Files {
    slots: [FileSlot; 3],
    index: usize,
    /// Whether the slot at `index` shows its buttons.
    is_open: bool,
    /// Whether any file existed on entering. Without one there is no list to go
    /// back to.
    any_exist: bool,
    /// Seconds until they come in, and below zero those since.
    arrival: Option<f32>,
    button: usize,
    /// The answer selected in "are you sure?": 0 deletes.
    deleting: Option<usize>,
    delete_ease: f32,
    /// Seconds left of the message that deleting failed.
    delete_failed: f32,
    flash: f32,
    wiggler: Wiggler,
}

impl Default for Files {
    fn default() -> Self {
        Self {
            slots: Default::default(),
            index: 0,
            is_open: false,
            any_exist: false,
            arrival: None,
            button: 0,
            deleting: None,
            delete_ease: 0.0,
            delete_failed: 0.0,
            flash: 0.0,
            wiggler: Wiggler::new(0.4, 4.0),
        }
    }
}

impl Files {
    /// They slide out while the next screen already comes in.
    fn is_sliding(&self) -> bool {
        self.slots.iter().any(|slot| slot.progress < 1.0)
    }

    fn update(&mut self, screen: Screen, is_ready: bool) {
        for (index, slot) in self.slots.iter_mut().enumerate() {
            if slot.wait > 0 {
                slot.wait -= 1;
                continue;
            }
            slot.progress = (slot.progress + DELTA / 0.25).min(1.0);
            let is_open = self.is_open && index == self.index;
            // A file that starts takes its buttons along.
            let has_buttons = is_open && !matches!(screen, Screen::Naming | Screen::Assist);
            approach(&mut slot.selected, flag(has_buttons), DELTA * 4.0);
            if slot.highlight_wait > 0.0 {
                slot.highlight_wait -= DELTA;
                continue;
            }
            let exists = !matches!(slot.contents, Contents::Empty);
            let apart = index == self.index && (exists || !is_open) && is_ready;
            approach(&mut slot.highlight, flag(apart), DELTA * 4.0);
        }
        self.wiggler.update();
        self.delete_failed -= DELTA;
        approach(&mut self.flash, 0.0, DELTA * 4.0);
        let deleting = flag(self.deleting.is_some());
        approach(&mut self.delete_ease, deleting, DELTA * 4.0);
    }

    /// Opens the slot at `index` and sends the others off.
    fn open(&mut self, reset_button: bool) {
        self.is_open = true;
        self.deleting = None;
        self.wiggler.start();
        if reset_button {
            self.button = 0;
        }
        for (index, slot) in self.slots.iter_mut().enumerate() {
            let away = if index > self.index { 1.0 } else { -1.0 };
            slot.slide(match index == self.index {
                true => FileSlot::SELECTED,
                false => vec2(960.0, slot.position().y + SCREEN.y * away),
            });
        }
    }

    fn close(&mut self) {
        self.is_open = false;
        self.deleting = None;
        self.button = 0;
        for (index, slot) in self.slots.iter_mut().enumerate() {
            if index == self.index {
                slot.slide(FileSlot::idle(index));
            } else {
                // The closing file calls the others back, and they come a tick later.
                slot.show(index);
                slot.wait = 1;
            }
        }
    }

    fn draw(&self, canvas: &mut Canvas<'_>, screen: Screen) {
        // The highlighted file lies on top.
        let others = (0..3).filter(|&index| index != self.index);
        for index in others.chain([self.index]) {
            self.draw_slot(canvas, index, screen);
        }
        self.draw_delete(canvas);
        canvas.cover(WHITE, cube_out(self.flash));
    }

    fn draw_slot(&self, canvas: &mut Canvas<'_>, index: usize, screen: Screen) {
        let art = canvas.art;
        let slot = &self.slots[index];
        let position = slot.position();
        let wiggle = vec2(self.wiggler.value() * 8.0, 0.0);
        let apart = vec2(cube_in_out(slot.highlight) * 360.0, 0.0);

        if slot.selected > 0.0 {
            let out = cube_in_out(slot.selected);
            let mut at = position + vec2(0.0, -150.0 + 350.0 * out);
            let buttons = slot.buttons(&canvas.art.console.settings.borrow());
            for (button_index, button) in buttons.into_iter().enumerate() {
                let (key, scale) = match button {
                    FileButton::Continue => ("file_continue", 1.0),
                    FileButton::Begin => ("file_begin", 1.0),
                    FileButton::Rename => ("file_rename", 0.7),
                    FileButton::Assist if slot.assist => ("file_assist_on", 0.7),
                    FileButton::Assist => ("file_assist_off", 0.7),
                    FileButton::Variant if slot.variant => ("file_variant_on", 0.7),
                    FileButton::Variant => ("file_variant_off", 0.7),
                    FileButton::Delete => ("file_delete", 0.7),
                };
                let is_chosen = self.button == button_index && self.deleting.is_none();
                let ink = Ink::outlined(canvas.highlight(is_chosen, WHITE));
                let shift = if is_chosen { wiggle } else { Vec2::ZERO };
                canvas.text(
                    art.words(key),
                    at + shift,
                    ink.justify(0.5, 0.0).scale(scale),
                );
                at.y += art.line_height() * scale + 15.0;
            }
        }

        let save = slot.save();
        let is_golden = save.is_some_and(|save| save.total_strawberries >= 202);
        let ticket = position + apart;
        let (ticket_art, card_art) = match is_golden {
            true => ("file:ticketshine000", "file:cardshine005"),
            false => ("file:ticket", "file:card"),
        };
        canvas.picture(ticket_art, ticket);
        match &slot.contents {
            Contents::Ready(save) if slot.highlight > 0.0 => draw_ticket(canvas, save, ticket),
            Contents::Ready(_) => {}
            Contents::Corrupt => {
                canvas.text(art.words("file_corrupted"), ticket, Ink::plain(BLACK, 0.8));
            }
            Contents::Empty => {
                canvas.text(art.words("file_newgame"), ticket, Ink::plain(BLACK, 0.8));
            }
        }

        let card = position + apart * -1.0;
        // An empty file shows its mode, name and face only once opened.
        let is_naming = screen == Screen::Naming && index == self.index;
        let fade = match save {
            Some(_) => 1.0,
            None if is_naming => 1.0,
            None => cube_in_out(slot.selected),
        };
        // What sticks out from behind the card.
        for (is_on, name) in [
            (slot.assist, "file:assist"),
            (slot.variant, "file:variants"),
            (save.is_some_and(|save| save.cheat_mode), "file:cheatmode"),
        ] {
            if is_on {
                canvas.stamp(Stamp {
                    alpha: fade,
                    ..Stamp::new(art.picture(name), card)
                });
            }
        }
        canvas.picture(card_art, card);
        if let Contents::Corrupt = slot.contents {
            canvas.text(art.words("file_failedtoload"), card, Ink::plain(BLACK, 0.8));
            return;
        }
        if let Some(save) = save {
            draw_stamps(canvas, save, card);
        }

        if fade <= 0.0 {
            return;
        }
        const PADDING: f32 = 64.0;
        const FACE: f32 = 200.0;
        let card_width = art.picture(card_art).size.x;
        let left = -card_width / 2.0 + PADDING;
        let face = art.picture("face:madeline/normal00");
        let face_scale = FACE / face.size.x;
        let face_at = card + vec2(left + FACE / 2.0, 0.0);
        canvas.stamp(Stamp {
            scale: vec2(face_scale, face_scale),
            alpha: fade,
            ..Stamp::new(face, face_at)
        });
        let overlay = match is_golden {
            true => "file:portraitoverlaygold",
            false => "file:portraitoverlay",
        };
        canvas.stamp(Stamp {
            alpha: fade,
            ..Stamp::new(art.picture(overlay), face_at)
        });

        let words_left = left + FACE + 16.0;
        let center = (words_left + card_width / 2.0 - PADDING) / 2.0;
        let name_y = if save.is_some() { -32.0 } else { 32.0 };
        let name_width = art.width(&slot.name);
        let name_scale = 1.0_f32.min(440.0 / name_width);
        let name_at = card + vec2(center, name_y);
        let ink = Ink::plain(BLACK, 0.8 * fade).scale(name_scale);
        canvas.text(&slot.name, name_at, ink.justify(0.5, 1.0));
        if is_naming && canvas.time % 0.6 > 0.3 {
            let end = name_at + vec2(name_width * name_scale * 0.5, 0.0);
            canvas.text("|", end, ink.justify(0.0, 1.0));
        }
        if let Some(save) = save {
            let furthest = art.words(area_name(save.unlocked_areas as usize));
            let ink = Ink::plain(BLACK, 0.6).scale(0.8);
            canvas.text(furthest, card + vec2(center, -10.0), ink);
            let berries = save.total_strawberries.to_string();
            let width = canvas.counter_width(&berries, "");
            let at = card + vec2(center - width / 2.0, 55.0);
            canvas.counter("gui:collectables/strawberry", at, &berries, "", 0.0);
        }
    }

    fn draw_delete(&self, canvas: &mut Canvas<'_>) {
        if self.delete_ease <= 0.0 {
            return;
        }
        let art = canvas.art;
        let ease = cube_out(self.delete_ease);
        let center = SCREEN * 0.5;
        let apart = 16.0 + 64.0 * (1.0 - ease);
        canvas.cover(BLACK, ease * 0.9);
        let question = art.words("file_delete_really");
        let above = center + vec2(0.0, -apart);
        canvas.text(question, above, Ink::plain(WHITE, ease).justify(0.5, 1.0));
        for (index, key) in ["file_delete_yes", "file_delete_no"]
            .into_iter()
            .enumerate()
        {
            let is_chosen = self.deleting == Some(index);
            let color = match self.deleting {
                Some(_) => canvas.highlight(is_chosen, WHITE),
                None => GRAY,
            };
            let shift = flag(is_chosen) * self.wiggler.value() * 9.6;
            let at = center + vec2(shift, apart + art.line_height() * index as f32);
            let ink = Ink::outlined(color).justify(0.5, 0.0).scale(0.8);
            canvas.text(art.words(key), at, ink.faded(ease));
        }
        if self.delete_failed > 0.0 {
            let ink = Ink::outlined(PALE_VIOLET_RED).justify(0.5, 0.0).scale(0.8);
            let at = vec2(960.0, 880.0);
            canvas.text(art.words("file_delete_failed"), at, ink.faded(ease));
        }
    }
}

fn area_name(id: usize) -> &'static str {
    const NAMES: [&str; CHAPTERS.len()] = [
        "area_0", "area_1", "area_2", "area_3", "area_4", "area_5", "area_6", "area_7", "area_8",
        "area_9", "area_10",
    ];
    NAMES[id]
}

/// The right half of a file: hearts and cassettes by chapter, deaths and time.
fn draw_ticket(canvas: &mut Canvas<'_>, save: &SaveData, center: Vec2) {
    const LEFT: f32 = -280.0;
    const WIDTH: f32 = 600.0;
    let chapters = CHAPTERS.iter().zip(&save.areas).enumerate();
    let counted = chapters
        .take_while(|(id, _)| *id <= save.unlocked_areas as usize)
        .filter(|(_, (chapter, _))| !chapter.interlude && chapter.can_full_clear)
        .map(|(_, (_, stats))| stats);
    for (index, stats) in counted.enumerate() {
        let x = LEFT + (index as f32 + 0.5) * 75.0;
        let cassette = if stats.cassette {
            "file:cassette"
        } else {
            "file:dot"
        };
        canvas.picture(cassette, center + vec2(x, -75.0));

        let hearts: Vec<usize> = (0..3).filter(|&side| stats.modes[side].heart_gem).collect();
        let middle = center + vec2(x, -12.0);
        if hearts.is_empty() {
            canvas.picture("file:dot", middle);
        }
        let top = (hearts.len() as f32 - 1.0) * -7.0;
        for (row, side) in hearts.into_iter().enumerate() {
            let at = middle + vec2(0.0, top + row as f32 * 14.0);
            canvas.picture(&format!("file:heartgem{side}"), at);
        }
    }
    let deaths = save.total_deaths.to_string();
    let icon = "gui:collectables/skullblue";
    canvas.counter(icon, center + vec2(LEFT, 68.0), &deaths, "", 0.0);
    let ink = Ink::plain(BLACK, 0.6).justify(1.0, 0.5).scale(0.725);
    let right = center + vec2(LEFT + WIDTH, 68.0);
    canvas.text(&format_file_time(save.time), right, ink);
}

/// The marks a file's card earns.
fn draw_stamps(canvas: &mut Canvas<'_>, save: &SaveData, card: Vec2) {
    let is_done = |id: usize| save.areas[id].modes[0].completed;
    let hearts = save.total_heart_gems();
    for (earned, name) in [
        (save.total_strawberries >= 175, "file:strawberry"),
        (is_done(7), "file:flag"),
        (save.total_cassettes() >= 8, "file:cassettes"),
        (hearts >= 16, "file:heart"),
        (save.total_golden_strawberries >= 25, "file:goldberry"),
        (hearts >= 24, "file:goldheart"),
        (is_done(10), "file:farewell"),
    ] {
        if earned {
            canvas.picture(name, card);
        }
    }
}

impl Menu {
    /// Ticks from one file to the next as they come and go.
    const BETWEEN_FILES: u32 = 3;

    fn enter_files(&mut self, from: Screen) -> u32 {
        if matches!(from, Screen::Naming | Screen::Assist) {
            self.sound("event:/ui/main/whoosh_savefile_in");
            self.files.open(false);
            return 1;
        }
        let index = self.files.index;
        self.files = Files {
            index,
            ..Files::default()
        };
        // Read all three before showing any. If the disk fails, a file that may
        // well exist must not look empty or broken, because both can lose it.
        for (index, slot) in Slot::FILES.into_iter().enumerate() {
            let contents = match self.store.load(slot, self.art.sister_names()) {
                Ok(None) => Contents::Empty,
                Ok(Some(save)) => Contents::Ready(Box::new(save)),
                Err(crate::save::Error::Io(error)) => {
                    let path = self.store.path(slot);
                    let message = format!("cannot read {}: {error}", path.display());
                    self.actions.push(Action::Error(message));
                    self.files = Files::default();
                    self.go(Screen::Main);
                    return 0;
                }
                Err(_) => Contents::Corrupt,
            };
            let mut shown = FileSlot {
                name: self.default_name(),
                ..FileSlot::default()
            };
            if let Contents::Ready(save) = &contents {
                shown.assist = save.assist_mode;
                shown.variant = save.variant_mode && !save.assist_mode;
                if self.art.can_write(&save.name) {
                    shown.name.clone_from(&save.name);
                }
                let is_news = self.art.console.settings.borrow_mut().unlock_variants(save);
                if is_news {
                    self.art.console.save();
                }
            }
            shown.contents = contents;
            self.files.slots[index] = shown;
        }
        let exists = |slot: &FileSlot| !matches!(slot.contents, Contents::Empty);
        self.files.any_exist = self.files.slots.iter().any(exists);
        // The original reads the files on a thread, for half a second at least.
        // Until it comes back from a chapter it keeps them, and only pauses.
        let has_read = std::mem::replace(&mut self.has_read_files, true);
        let wait = if has_read { pause(0.2) } else { 30 };
        self.files.arrival = Some(wait as f32 * DELTA);
        // Those just read are new to the map, and move a tick later.
        let starts = wait + u32::from(!has_read);
        let right = SCREEN.x * 1.5;
        if self.files.any_exist {
            for (index, slot) in self.files.slots.iter_mut().enumerate() {
                slot.from = vec2(right, FileSlot::idle(index).y);
                slot.to = slot.from;
                slot.show(index);
                slot.wait = starts + index as u32 * Self::BETWEEN_FILES;
            }
            wait + 3 * Self::BETWEEN_FILES + 1
        } else {
            self.files.index = 0;
            self.files.slots[0].to = vec2(right, FileSlot::SELECTED.y);
            self.open_file();
            self.files.slots[0].wait = starts;
            wait + 1
        }
    }

    /// The sounds of the files as they come in.
    fn announce_files(&mut self) {
        const FIRST_ROLLOVER: f32 = 0.4;
        let Some(before) = self.files.arrival else {
            return;
        };
        let after = before - DELTA;
        self.files.arrival = Some(after).filter(|left| *left > -FIRST_ROLLOVER);
        if before > 0.0 && after <= 0.0 {
            self.sound("event:/ui/main/whoosh_savefile_in");
        }
        if self.files.arrival.is_none() && self.files.any_exist {
            self.sound("event:/ui/main/savefile_rollover_first");
        }
    }

    /// Opens the chosen slot. A new file starts from the defaults each time.
    fn open_file(&mut self) {
        let name = self.default_name();
        let slot = &mut self.files.slots[self.files.index];
        if let Contents::Empty = slot.contents {
            (slot.name, slot.assist, slot.variant) = (name, false, false);
        }
        self.files.open(true);
    }

    /// What a new file is called: the player's own choice, or the language's.
    fn default_name(&self) -> String {
        let chosen = &self.art.console.settings.borrow().default_file_name;
        if chosen.trim().is_empty() || !self.art.can_write(chosen) {
            return self.art.words("FILE_DEFAULT").to_owned();
        }
        chosen.clone()
    }

    /// They go one after the other.
    fn leave_files(&mut self, to: Screen) -> u32 {
        self.sound("event:/ui/main/whoosh_savefile_out");
        let side = if to == Screen::Main { 1.0 } else { -1.0 };
        let mut wait = 0;
        for (index, slot) in self.files.slots.iter_mut().enumerate() {
            let is_chosen = index == self.files.index;
            let is_open = is_chosen && self.files.is_open;
            let y = if is_open { SCREEN.y * 0.5 } else { slot.position().y };
            slot.slide(match to {
                Screen::Naming if is_chosen => FileSlot::idle(0),
                Screen::Assist if is_chosen => vec2(960.0, -400.0),
                _ => vec2(960.0 + side * SCREEN.x, y),
            });
            slot.wait = wait;
            wait += Self::BETWEEN_FILES;
        }
        wait
    }

    fn control_files(&mut self, press: Press) {
        let index = self.files.index;
        if !self.files.is_open {
            if press.way[UP] && index > 0 {
                self.sound("event:/ui/main/savefile_rollover_up");
                self.files.index -= 1;
            } else if press.way[DOWN] && index < 2 {
                self.sound("event:/ui/main/savefile_rollover_down");
                self.files.index += 1;
            } else if press.confirm {
                self.sound("event:/ui/main/button_select");
                self.sound("event:/ui/main/whoosh_savefile_out");
                self.open_file();
            } else if press.cancel {
                self.sound("event:/ui/main/button_back");
                self.go(Screen::Main);
            }
            return;
        }
        if self.files.slots[index].progress < 1.0 {
            return;
        }
        if let Some(answer) = self.files.deleting {
            self.control_delete(press, answer);
            return;
        }
        let buttons = self.files.slots[index].buttons(&self.art.console.settings.borrow());
        if press.cancel {
            self.sound("event:/ui/main/button_back");
            if self.files.any_exist {
                self.sound("event:/ui/main/whoosh_savefile_in");
                self.files.close();
            } else {
                self.go(Screen::Main);
            }
        } else if press.way[UP] && self.files.button > 0 {
            self.sound("event:/ui/main/rollover_up");
            self.files.button -= 1;
            self.files.wiggler.start();
        } else if press.way[DOWN] && self.files.button + 1 < buttons.len() {
            self.sound("event:/ui/main/rollover_down");
            self.files.button += 1;
            self.files.wiggler.start();
        } else if press.confirm {
            match buttons[self.files.button] {
                FileButton::Continue => self.continue_file(),
                FileButton::Begin => self.begin_file(),
                FileButton::Rename => {
                    self.sound("event:/ui/main/savefile_rename_start");
                    self.go(Screen::Naming);
                }
                FileButton::Assist => {
                    self.sound("event:/ui/main/assist_button_info");
                    self.go(Screen::Assist);
                }
                FileButton::Variant => {
                    let slot = &mut self.files.slots[index];
                    slot.variant = !slot.variant;
                    slot.assist &= !slot.variant;
                    let is_on = slot.variant;
                    self.sound(match is_on {
                        true => "event:/ui/main/button_toggle_on",
                        false => "event:/ui/main/button_toggle_off",
                    });
                }
                FileButton::Delete => {
                    self.sound("event:/ui/main/message_confirm");
                    self.files.deleting = Some(1);
                    self.files.wiggler.start();
                }
            }
        }
    }

    fn control_delete(&mut self, press: Press, answer: usize) {
        if press.cancel || press.confirm && answer == 1 {
            self.sound("event:/ui/main/button_back");
            self.files.deleting = None;
            self.files.wiggler.start();
        } else if press.way[UP] && answer == 1 {
            self.sound("event:/ui/main/rollover_up");
            self.files.deleting = Some(0);
            self.files.wiggler.start();
        } else if press.way[DOWN] && answer == 0 {
            self.sound("event:/ui/main/rollover_down");
            self.files.deleting = Some(1);
            self.files.wiggler.start();
        } else if press.confirm {
            let slot = Slot::FILES[self.files.index];
            if let Err(error) = self.store.delete(slot) {
                self.sound("event:/ui/main/button_invalid");
                self.files.delete_failed = 3.0;
                let path = self.store.path(slot);
                let message = format!("cannot delete {}: {error}", path.display());
                self.actions.push(Action::Error(message));
                return;
            }
            self.sound("event:/ui/main/savefile_delete");
            let shown = &mut self.files.slots[self.files.index];
            shown.contents = Contents::Empty;
            // Its name hides until it opens again, which gives it a new one.
            (shown.assist, shown.variant) = (false, false);
            self.files.close();
            self.files.delete_ease = 0.0;
            self.files.flash = flag(!self.art.console.settings.borrow().disable_flashes);
        }
    }

    fn continue_file(&mut self) {
        let index = self.files.index;
        let Contents::Ready(save) = std::mem::take(&mut self.files.slots[index].contents) else {
            unreachable!("only a readable file offers to continue");
        };
        // The slot keeps a copy, because it is still on screen.
        let mut playing = (*save).clone();
        self.files.slots[index].contents = Contents::Ready(save);
        self.files.slots[index].set_modes(&mut playing);
        self.sound("event:/ui/main/savefile_begin");
        let resume = playing.resume();
        self.chapters.reset();
        self.file = Some((Slot::FILES[index], playing));
        match resume {
            Resume::Session => {
                self.actions.push(Action::StopMusic);
                self.close_on(Start::Resume, 0);
            }
            Resume::ChapterSelect => self.go(Screen::Chapters),
            Resume::Prologue => self.start_prologue(),
        }
    }

    fn begin_file(&mut self) {
        self.sound("event:/ui/main/savefile_begin");
        let index = self.files.index;
        let name = self.files.slots[index].name.clone();
        let mut save = SaveData::new(name, self.art.sister_names());
        self.files.slots[index].set_modes(&mut save);
        self.file = Some((Slot::FILES[index], save));
        self.start_prologue();
    }

    /// The files leave, then the camera goes to the cabin, rests and zooms in.
    fn start_prologue(&mut self) {
        self.actions.push(Action::StopMusic);
        let leaves = self.leave_files(Screen::Chapters);
        for slot in &mut self.files.slots {
            slot.wait += Turn::LEAVES;
        }
        self.departure = Some(Departure::Files(leaves + Turn::LEAVES));
        self.mountain.hide_marker();
    }
}

// ---------------------------------------------------------------------------
// Naming
// ---------------------------------------------------------------------------

/// The options below the letters.
const NAME_BACK: usize = 0;
const NAME_SPACE: usize = 1;
const NAME_ERASE: usize = 2;
const NAME_ACCEPT: usize = 3;

struct Naming {
    shown: bool,
    ease: f32,
    /// Rows of the letter grid. A space is a gap.
    letters: Vec<Vec<char>>,
    /// Japanese has two alphabets and joins marks to letters.
    is_japanese: bool,
    is_katakana: bool,
    column: usize,
    row: usize,
    /// Which option is selected, if none of the letters is.
    option: Option<usize>,
    /// The name to go back to.
    old_name: String,
    wiggler: Wiggler,
    letter_width: f32,
    /// Of back, space, erase and accept.
    option_widths: [f32; 4],
    size: Vec2,
}

impl Naming {
    const OPTIONS: [&str; 4] = ["name_back", "name_space", "name_backspace", "name_accept"];
    const OPTION_SCALES: [f32; 4] = [0.75, 0.75, 0.75, 0.75 * 1.25];

    fn new(art: &MenuArt) -> Self {
        let mut naming = Self {
            shown: false,
            ease: 0.0,
            letters: Vec::new(),
            is_japanese: art.language.id == "japanese",
            is_katakana: false,
            column: 0,
            row: 0,
            option: None,
            old_name: String::new(),
            wiggler: Wiggler::new(0.25, 4.0),
            letter_width: 0.0,
            option_widths: std::array::from_fn(|index| {
                art.width(art.words(Self::OPTIONS[index])) * Self::OPTION_SCALES[index]
            }),
            size: Vec2::ZERO,
        };
        naming.load_letters(art);
        naming
    }

    fn load_letters(&mut self, art: &MenuArt) {
        let key = match self.is_katakana {
            true => "name_letters_katakana",
            false => "name_letters",
        };
        let rows = art.words(key).lines().filter(|row| !row.is_empty());
        self.letters = rows.map(|row| row.chars().collect()).collect();
        let widths = self.letters.iter().flatten();
        let widest = widths
            .map(|c| art.width(&c.to_string()))
            .fold(0.0, f32::max);
        self.letter_width = widest * if self.is_japanese { 1.5 } else { 1.0 };

        let columns = self.letters.iter().map(Vec::len).max().unwrap_or(0);
        let options = self.option_widths.iter().sum::<f32>() + self.letter_width * 3.0;
        let inner = options.max(columns as f32 * self.letter_width);
        let line = art.line_height();
        let rows = self.letters.len() as f32;
        self.size = vec2(
            inner + self.letter_width * 2.0,
            (rows + 1.0) * line + rows * line * 0.1 + self.letter_width * 3.0,
        );
    }

    fn max_length(&self) -> usize {
        if self.is_japanese { 8 } else { 12 }
    }

    /// The letter there, unless the grid has a gap.
    fn letter(&self, row: usize, column: usize) -> Option<char> {
        let letter = *self.letters.get(row)?.get(column)?;
        (letter != ' ').then_some(letter)
    }

    /// The left ends of the options, from the grid's left side.
    fn option_places(&self) -> [f32; 4] {
        let inner = self.size.x - self.letter_width * 2.0;
        let [_, space, erase, accept] = self.option_widths;
        let accept_at = inner - accept;
        let erase_at = accept_at - self.letter_width - erase;
        [
            0.0,
            erase_at - self.letter_width - space,
            erase_at,
            accept_at,
        ]
    }

    fn move_across(&mut self, way: isize, has_name: bool) {
        match &mut self.option {
            // Only "back" can be chosen while there is no name.
            Some(option) if has_name => {
                *option = option.saturating_add_signed(way).min(NAME_ACCEPT);
            }
            Some(_) => {}
            None => {
                let columns = self.letters[self.row].len();
                loop {
                    self.column = (self.column + columns).saturating_add_signed(way) % columns;
                    if self.letter(self.row, self.column).is_some() {
                        break;
                    }
                }
            }
        }
    }

    fn move_down(&mut self, has_name: bool) {
        if self.option.is_some() {
            return;
        }
        let below = self.row + 1..self.letters.len();
        if let Some(row) = below
            .into_iter()
            .find(|&row| self.letter(row, self.column).is_some())
        {
            self.row = row;
            return;
        }
        // Go to the option nearest below the letter.
        let x = self.column as f32 * self.letter_width;
        let [_, space, erase, accept] = self.option_places();
        let after_back = self.option_widths[NAME_BACK];
        self.option = Some(if !has_name || x < (after_back + space) / 2.0 {
            NAME_BACK
        } else if x < erase - self.letter_width {
            NAME_SPACE
        } else if x < accept - self.letter_width {
            NAME_ERASE
        } else {
            NAME_ACCEPT
        });
    }

    fn move_up(&mut self) {
        let mut row = self.row;
        if let Some(option) = self.option.take() {
            let middle = self.option_places()[option] + self.option_widths[option] / 2.0;
            self.column = (middle / self.letter_width) as usize;
            row = self.letters.len();
        }
        let above = (0..row).rev();
        if let Some(row) = above
            .into_iter()
            .find(|&row| self.letter(row, self.column).is_some())
        {
            self.row = row;
        } else if row == self.letters.len() {
            // No row reaches this far right, so take the last letter of the top.
            self.row = 0;
            let last = self.letters[0].iter().rposition(|&letter| letter != ' ');
            self.column = last.unwrap_or(0);
        }
    }

    fn update(&mut self) {
        let seconds = if self.shown { 1.0 / 3.0 } else { 0.5 };
        approach(&mut self.ease, flag(self.shown), DELTA / seconds);
        self.wiggler.update();
    }

    fn draw(&self, canvas: &mut Canvas<'_>, files: &Files) {
        if self.ease <= 0.0 {
            return;
        }
        let art = canvas.art;
        // The file being named stays above the shade.
        canvas.cover(BLACK, 0.8 * cube_in(self.ease));
        files.draw_slot(canvas, files.index, Screen::Naming);

        let line = art.line_height();
        let padding = self.letter_width;
        let corner = vec2(
            (SCREEN.x - self.size.x) / 2.0,
            360.0 + (680.0 - self.size.y) / 2.0 + SCREEN.y * (1.0 - cube_in_out(self.ease)),
        );
        let start = corner + vec2(padding, padding);
        let bounce = self.wiggler.value() * 8.0;
        let has_name = !files.slots[files.index].name.is_empty();
        for (row, letters) in self.letters.iter().enumerate() {
            for (column, letter) in letters.iter().enumerate() {
                let is_chosen = self.option.is_none() && (row, column) == (self.row, self.column);
                let at = start
                    + vec2(
                        (column as f32 + 0.5) * self.letter_width,
                        line * (row as f32 * 1.1 + 0.5) + flag(is_chosen) * bounce,
                    );
                let ink = name_ink(canvas, is_chosen, false);
                let ink = ink.scale(if is_chosen { 1.2 } else { 1.0 });
                canvas.text(&letter.to_string(), at, ink);
            }
        }

        let options = vec2(start.x, corner.y + self.size.y - line - padding);
        let rule = vec2(self.size.x - padding * 2.0, 4.0);
        canvas.fill(options + vec2(0.0, padding * -0.5), rule, WHITE, 1.0);
        for (index, x) in self.option_places().into_iter().enumerate() {
            let is_chosen = self.option == Some(index);
            let at = options + vec2(x, line + flag(is_chosen) * bounce);
            let ink = name_ink(canvas, is_chosen, index != NAME_BACK && !has_name);
            let ink = ink.justify(0.0, 1.0).scale(Self::OPTION_SCALES[index]);
            canvas.text(art.words(Self::OPTIONS[index]), at, ink);
        }
        if self.is_japanese {
            let key = match self.is_katakana {
                true => "NAME_LETTERS_SWAP_HIRAGANA",
                false => "NAME_LETTERS_SWAP_KATAKANA",
            };
            let icon = canvas.prompt(settings::Action::Journal);
            let at = vec2(70.0, 1144.0 - 154.0 * self.ease);
            canvas.stamp(Stamp {
                justify: vec2(0.0, 0.5),
                ..Stamp::new(icon, at)
            });
            let ink = Ink::outlined(WHITE).justify(0.0, 0.5);
            canvas.text(art.words(key), at + vec2(16.0 + icon.size.x, 0.0), ink);
        }
    }
}

fn name_ink(canvas: &Canvas<'_>, is_chosen: bool, is_disabled: bool) -> Ink {
    let (color, edge) = match is_disabled {
        true => (DARK_SLATE_BLUE, Color::rgb(21, 18, 41)),
        false => (canvas.highlight(is_chosen, Color::LIGHT_GRAY), GRAY),
    };
    Ink {
        edge: Some(edge),
        ..Ink::plain(color, 1.0)
    }
}

/// Joins a Japanese voicing mark to the letter before it, if they go together.
fn voiced(letter: char, mark: char) -> Option<char> {
    // Letters of a row that takes marks sit next to their voiced forms.
    const TAKES_DAKUTEN: &str =
        "かきくけこさしすせそたちつてとはひふへほカキクケコサシスセソタチツテトハヒフヘホ";
    const TAKES_HANDAKUTEN: &str = "はひふへほハヒフヘホ";
    let step = match mark {
        '゛' if TAKES_DAKUTEN.contains(letter) => 1,
        '゜' if TAKES_HANDAKUTEN.contains(letter) => 2,
        '゜' if "ばびぶべぼバビブベボ".contains(letter) => 1,
        _ => return None,
    };
    char::from_u32(letter as u32 + step)
}

impl Menu {
    fn enter_naming(&mut self) -> u32 {
        let slot = &mut self.files.slots[self.files.index];
        self.naming.old_name = slot.name.clone();
        if slot.name == self.art.words("FILE_DEFAULT")
            || slot.name == self.art.console.settings.borrow().default_file_name
        {
            slot.name.clear();
        }
        self.naming.shown = true;
        self.naming.option = None;
        (self.naming.row, self.naming.column) = (0, 0);
        20 + 2 * pause(0.05) + 1
    }

    /// Whether the player holds a bumper or trigger on each side, which makes
    /// the name that they accept the default. On a keyboard it is Control and S.
    fn holds_both_sides(&self) -> bool {
        use PadButton::*;
        let held = &self.art.console.devices.borrow().buttons;
        let is_held = |button| held.contains(button);
        [LeftTrigger, LeftShoulder].iter().any(is_held)
            && [RightTrigger, RightShoulder].iter().any(is_held)
    }

    /// Offers this name for every new file from now on.
    fn keep_default_name(&mut self) {
        let name = &self.files.slots[self.files.index].name;
        let old = &mut self.naming.old_name;
        let mut settings = self.art.console.settings.borrow_mut();
        if *old == settings.default_file_name || old == self.art.words("FILE_DEFAULT") {
            old.clone_from(name);
        }
        settings.default_file_name.clone_from(name);
        drop(settings);
        self.sound("event:/new_content/ui/rename_entry_accept_locked");
        self.art.console.save();
    }

    fn control_naming(&mut self, press: Press) {
        let name = &self.files.slots[self.files.index].name;
        if press.key == Some(Key::S)
            && !name.trim().is_empty()
            && (self.art.console.devices.borrow().keys).contains(&Key::LeftControl)
        {
            self.keep_default_name();
        }
        let name = &mut self.files.slots[self.files.index].name;
        let has_name = !name.is_empty();
        let has_room = name.chars().count() < self.naming.max_length();

        if press.journal && self.naming.is_japanese {
            self.naming.is_katakana = !self.naming.is_katakana;
            self.naming.load_letters(&self.art);
        }
        if press.way.contains(&true) {
            let naming = &mut self.naming;
            let before = (naming.row, naming.column, naming.option);
            if press.way[RIGHT] {
                naming.move_across(1, has_name);
            } else if press.way[LEFT] {
                naming.move_across(-1, has_name);
            } else if press.way[DOWN] {
                naming.move_down(has_name);
            } else {
                naming.move_up();
            }
            if before != (naming.row, naming.column, naming.option) {
                naming.wiggler.start();
                self.sound("event:/ui/main/rename_entry_rollover");
            }
            return;
        }

        let (letter, option) = match (press.confirm, press.cancel, self.naming.option) {
            (true, _, None) => {
                let Naming { row, column, .. } = self.naming;
                (self.naming.letter(row, column), None)
            }
            (true, _, Some(option)) => (None, Some(option)),
            // Cancel erases first, and leaves once nothing is left.
            (_, true, _) if has_name => (None, Some(NAME_ERASE)),
            (_, true, _) => (None, Some(NAME_BACK)),
            _ if press.pause => (None, Some(NAME_ACCEPT)),
            _ => return,
        };
        let mut sound = "event:/ui/main/button_invalid";
        if let Some(letter) = letter {
            let joined = name.chars().last().and_then(|last| voiced(last, letter));
            if joined.is_some() {
                name.pop();
            }
            if joined.is_some() || has_room {
                name.push(joined.unwrap_or(letter));
                sound = "event:/ui/main/rename_entry_char";
            }
        }
        match option {
            Some(NAME_BACK) => {
                name.clone_from(&self.naming.old_name);
                sound = "event:/ui/main/button_back";
                self.go(Screen::Files);
            }
            Some(NAME_SPACE) if has_name && has_room => {
                name.push(' ');
                sound = "event:/ui/main/rename_entry_char";
            }
            Some(NAME_ERASE) if has_name => {
                name.pop();
                if name.is_empty() && self.naming.option.is_some() {
                    self.naming.option = Some(NAME_BACK);
                }
                sound = "event:/ui/main/rename_entry_backspace";
            }
            Some(NAME_ACCEPT) if has_name => {
                sound = "event:/ui/main/rename_entry_accept";
                if self.holds_both_sides() {
                    self.keep_default_name();
                }
                self.go(Screen::Files);
            }
            _ => {}
        }
        self.naming.wiggler.start();
        self.sound(sound);
    }
}

// ---------------------------------------------------------------------------
// Assist mode
// ---------------------------------------------------------------------------

/// Explains assist mode, page by page, and then asks whether to use it.
struct AssistIntro {
    shown: bool,
    fade: f32,
    /// Lines of each page. Empty if the file already has assist mode.
    pages: Vec<Vec<Vec<Node>>>,
    question: Vec<Vec<Node>>,
    /// The page on screen. The question comes after the last.
    page: usize,
    /// The page to turn to, which differs from `page` until that has left.
    target: usize,
    /// How far the page is in, and which side it comes from or leaves by.
    ease: f32,
    side: f32,
    /// Where the bright dot is, in pages.
    dot: f32,
    /// How far in the arrows beside the dots are.
    arrows: [f32; 2],
    /// 0 is yes, 1 is no.
    answer: usize,
    wiggler: Wiggler,
}

impl Default for AssistIntro {
    fn default() -> Self {
        Self {
            shown: false,
            fade: 0.0,
            pages: Vec::new(),
            question: Vec::new(),
            page: 0,
            target: 0,
            ease: 1.0,
            side: 0.0,
            dot: 0.0,
            arrows: [0.0; 2],
            answer: 1,
            wiggler: Wiggler::new(0.4, 4.0),
        }
    }
}

/// Lays out words that may change colour, line by line.
fn colored_lines(art: &MenuArt, key: &str, max_width: i32) -> Vec<Vec<Node>> {
    let layout = Layout {
        language: &art.language,
        metrics: art.font.size(art.language.font_size),
        max_line_width: max_width,
        lines_per_page: None,
        start_fade: 1.0,
        color: WHITE,
        save: None,
        random: &mut |_| 0,
    };
    let text = Text::parse(art.language.get(key), layout);
    let text = text.unwrap_or_else(|error| panic!("the game's own {key} is broken: {error}"));
    let lines = text.nodes.split(|node| *node == Node::NewLine);
    lines.map(<[Node]>::to_vec).collect()
}

impl Canvas<'_> {
    /// Draws lines from `top` down, each centred by itself.
    fn lines(&mut self, lines: &[Vec<Node>], top: Vec2, scale: f32, alpha: f32) {
        let art = self.art;
        for (index, nodes) in lines.iter().enumerate() {
            let style = TextStyle {
                position: (top.x, top.y + art.line_height() * scale * index as f32),
                justify: (0.5, 0.0),
                scale: (scale, scale),
                alpha,
                time: 0.0,
                shake_seed: 0,
            };
            let size = art.language.font_size;
            draw_text(&mut self.image, &art.font, size, nodes, &style);
        }
    }
}

impl AssistIntro {
    fn new(art: &MenuArt, is_on: bool) -> Self {
        let keys = (0..).map(|index| format!("ASSIST_MODE_{index}"));
        let keys = keys.take_while(|key| !is_on && art.language.has(key));
        Self {
            shown: true,
            pages: keys.map(|key| colored_lines(art, &key, 2000)).collect(),
            question: colored_lines(art, "ASSIST_ASK", 1600),
            ..Self::default()
        }
    }

    fn update(&mut self) {
        approach(&mut self.fade, flag(self.shown), DELTA * 4.0);
        approach(&mut self.dot, self.target as f32, DELTA * 8.0);
        let ends = [self.target > 0, self.target < self.pages.len()];
        for (arrow, has_more) in self.arrows.iter_mut().zip(ends) {
            approach(arrow, flag(has_more), DELTA * 4.0);
        }
        self.wiggler.update();
        if self.page == self.target {
            approach(&mut self.ease, 1.0, DELTA * 8.0);
            return;
        }
        // One page leaves to one side before the next comes in from the other.
        let way = if self.target > self.page { 1.0 } else { -1.0 };
        self.side = -way;
        approach(&mut self.ease, 0.0, DELTA * 8.0);
        if self.ease == 0.0 {
            self.page = self.target;
            self.side = way;
        }
    }

    fn draw(&self, canvas: &mut Canvas<'_>) {
        if self.fade <= 0.0 {
            return;
        }
        let art = canvas.art;
        let fade = self.fade;
        canvas.cover(BLACK, fade * 0.9);
        let ease = cube_out(self.ease);
        let alpha = ease * fade;
        let away = (1.0 - ease) * 256.0;
        if let Some(page) = self.pages.get(self.page) {
            let at = vec2(960.0 + self.side * away, 620.0);
            canvas.lines(page, at, 0.8, alpha * 0.9);
        } else {
            let at = vec2(960.0 + away, 620.0);
            canvas.lines(&self.question, at, 1.0, alpha);
            let line = art.line_height();
            for (index, (key, y)) in [
                ("ASSIST_YES", line * 1.4 + 10.0),
                ("ASSIST_NO", line * 2.2 + 20.0),
            ]
            .into_iter()
            .enumerate()
            {
                let is_chosen = index == self.answer;
                let shift = flag(is_chosen) * self.wiggler.value() * 9.6 * ease;
                let ink = Ink::outlined(canvas.highlight(is_chosen, WHITE));
                let ink = ink.justify(0.5, 0.0).scale(0.8).faded(alpha);
                canvas.text(art.words(key), at + vec2(shift, y), ink);
            }
        }

        if !self.pages.is_empty() {
            let dot = art.picture("gui:dot");
            let count = self.pages.len() as f32 + 1.0;
            let row = vec2(960.0, 960.0 - 40.0 * cube_out(fade));
            let place = |index: f32| row + vec2(dot.size.x * (index + 0.5 - count / 2.0), 0.0);
            for index in 0..=self.pages.len() {
                canvas.stamp(Stamp {
                    alpha: 0.25 * fade,
                    ..Stamp::new(dot, place(index as f32))
                });
            }
            // It stretches on its way from one place to the next.
            let part = self.dot % 1.0;
            let stretch = 1.0 + part.min(1.0 - part) * 2.0 * 4.0;
            canvas.stamp(Stamp {
                color: ASSIST_BLUE,
                scale: vec2(stretch, 1.0),
                alpha: fade,
                ..Stamp::new(dot, place(self.dot))
            });
            let arrow = art.picture("gui:dotarrow");
            for (side, ease) in [-1.0, 1.0].into_iter().zip(self.arrows) {
                let x = side * (dot.size.x * count / 2.0 + 50.0);
                canvas.stamp(Stamp {
                    color: ASSIST_BLUE,
                    scale: vec2(side, 1.0),
                    alpha: ease * fade,
                    ..Stamp::new(arrow, row + vec2(x, 32.0 * (1.0 - cube_out(ease))))
                });
            }
        }
        canvas.stamp(Stamp {
            justify: vec2(0.5, 1.0),
            color: ASSIST_BLUE,
            alpha: fade,
            ..Stamp::new(
                art.picture("gui:assistmode"),
                vec2(960.0, 540.0 + 64.0 * cube_out(fade)),
            )
        });
    }
}

impl Menu {
    fn enter_assist(&mut self) -> u32 {
        let is_on = self.files.slots[self.files.index].assist;
        self.assist = AssistIntro::new(&self.art, is_on);
        if !is_on {
            self.sound("event:/ui/main/assist_info_whistle");
        }
        16
    }

    fn control_assist(&mut self, press: Press) {
        if press.cancel {
            self.sound("event:/ui/main/button_back");
            self.go(Screen::Files);
            return;
        }
        let assist = &mut self.assist;
        if assist.page != assist.target || assist.ease < 1.0 {
            return;
        }
        let is_question = assist.page == assist.pages.len();
        if press.way[LEFT] && assist.page > 0 {
            assist.target -= 1;
            self.sound("event:/ui/main/rollover_up");
        } else if !is_question && (press.confirm || press.way[RIGHT]) {
            assist.target += 1;
            self.sound("event:/ui/main/rollover_down");
        } else if !is_question {
            // Nothing else to choose on a page.
        } else if press.confirm {
            let says_yes = assist.answer == 0;
            let slot = &mut self.files.slots[self.files.index];
            slot.assist = says_yes;
            slot.variant &= !says_yes;
            self.sound(match says_yes {
                true => "event:/ui/main/assist_button_yes",
                false => "event:/ui/main/assist_button_no",
            });
            self.go(Screen::Files);
        } else if press.way[UP] && assist.answer == 1 {
            assist.answer = 0;
            assist.wiggler.start();
            self.sound("event:/ui/main/rollover_up");
        } else if press.way[DOWN] && assist.answer == 0 {
            assist.answer = 1;
            assist.wiggler.start();
            self.sound("event:/ui/main/rollover_down");
        }
    }
}

// ---------------------------------------------------------------------------
// Chapter select
// ---------------------------------------------------------------------------

/// How a chapter's icon is moving.
#[derive(Clone, Copy)]
enum Motion {
    Show {
        from: Vec2,
    },
    Hide {
        from: Vec2,
    },
    /// Turns over on its way between the row, at `row`, and the panel.
    Flip {
        row: Vec2,
        to_panel: bool,
    },
}

/// What chapter select asks of an icon. They take turns.
#[derive(Clone, Copy)]
enum Cue {
    Show,
    Hide,
    ToPanel,
    FromPanel,
}

struct Icon {
    position: Vec2,
    scale: Vec2,
    rotation: f32,
    hidden: bool,
    /// Whether it sits on the panel.
    selected: bool,
    motion: Option<(Motion, f32)>,
    /// What it does next, after so many ticks.
    next: Option<(Cue, u32)>,
    wiggler: Wiggler,
    wiggles_left: bool,
    /// Which way it leans as it turns over, from -1 to 1. Having come to the
    /// panel, it leans the other way on its way back.
    leans: f32,
    /// Hops the "new" mark.
    hop: Wiggler,
    /// From 0 to 1, how much larger than the others it is.
    size: f32,
}

impl Default for Icon {
    fn default() -> Self {
        Self {
            position: vec2(0.0, Self::HIDDEN_Y),
            scale: vec2(1.0, 1.0),
            rotation: 0.0,
            hidden: true,
            selected: false,
            motion: None,
            next: None,
            wiggler: Wiggler::new(0.35, 2.0),
            wiggles_left: false,
            leans: -1.0,
            hop: Wiggler::new(0.8, 2.0),
            size: 1.0,
        }
    }
}

impl Icon {
    const HIDDEN_Y: f32 = -100.0;

    /// Where chapter `id` sits in the row while `chosen` is in the middle.
    fn row_position(id: usize, chosen: usize) -> Vec2 {
        let steps = id as f32 - chosen as f32;
        let gap = if id == chosen {
            0.0
        } else {
            80.0 * steps.signum()
        };
        let y = if id == chosen { 140.0 } else { 130.0 };
        vec2(960.0 + steps * 132.0 + gap, y)
    }

    fn show(&mut self, id: usize, chosen: usize) {
        let from = vec2(Self::row_position(id, chosen).x, Self::HIDDEN_Y);
        self.position = from;
        self.begin(Motion::Show { from }, false);
    }

    fn snap_to_panel(&mut self) {
        (self.selected, self.hidden) = (true, false);
        self.position = Panel::OPEN + Panel::ICON;
    }

    fn begin(&mut self, motion: Motion, selected: bool) {
        self.scale = vec2(1.0, 1.0);
        self.rotation = 0.0;
        self.hidden = matches!(motion, Motion::Hide { .. });
        self.selected = selected;
        self.motion = Some((motion, 0.0));
    }

    fn follow(&mut self, cue: Cue, id: usize, chosen: usize) -> Option<&'static str> {
        let row = Self::row_position(id, chosen);
        match cue {
            Cue::Show => self.show(id, chosen),
            Cue::Hide => self.begin(Motion::Hide { from: self.position }, false),
            Cue::ToPanel => {
                let row = self.position;
                self.begin(Motion::Flip { row, to_panel: true }, true);
                return Some("event:/ui/world_map/icon/flip_right");
            }
            Cue::FromPanel => {
                self.begin(Motion::Flip { row, to_panel: false }, false);
                return Some("event:/ui/world_map/icon/flip_left");
            }
        }
        None
    }

    /// Returns the sound of a turn that it starts.
    fn update(&mut self, id: usize, chosen: usize) -> Option<&'static str> {
        let mut sound = None;
        match &mut self.next {
            Some((_, wait)) if *wait > 0 => *wait -= 1,
            Some((cue, _)) => {
                let cue = *cue;
                self.next = None;
                sound = self.follow(cue, id, chosen);
            }
            None => {}
        }
        approach(&mut self.size, flag(id == chosen), DELTA * 4.0);
        self.hop.update();
        let row = Self::row_position(id, chosen);
        let on_panel = Panel::OPEN + Panel::ICON;
        if let Some((motion, age)) = &mut self.motion {
            let length = if let Motion::Flip { .. } = motion {
                0.6
            } else {
                0.25
            };
            *age += DELTA / length;
            let age = age.min(1.0);
            match *motion {
                Motion::Show { from } => self.position = lerp(from, row, age),
                Motion::Hide { from } => {
                    self.position = lerp(from, vec2(row.x, Self::HIDDEN_Y), age);
                }
                Motion::Flip { row, to_panel } => {
                    let part = if to_panel { age } else { 1.0 - age };
                    let bend = lerp(row, on_panel, 0.5) + vec2(0.0, 30.0);
                    let along = cube_in_out(part);
                    let first = lerp(row, bend, along);
                    self.position = lerp(first, lerp(bend, on_panel, along), along);
                    let turn = sine_in_out(part);
                    let grown = 1.0 + 1.0 - (part * 2.0 - 1.0).abs();
                    self.scale = vec2((turn * std::f32::consts::TAU).cos() * grown, grown);
                    let up_down = 1.0 - (turn * 2.0 - 1.0).abs();
                    self.rotation = up_down * 15.0_f32.to_radians() * self.leans;
                    if age >= 1.0 {
                        self.leans = if to_panel { 1.0 } else { -1.0 };
                    }
                }
            }
            if age >= 1.0 {
                self.motion = None;
            }
        } else if self.selected {
            self.position = on_panel;
        } else if !self.hidden {
            let left = vec2(row.x - self.position.x, row.y - self.position.y);
            let distance = left.x.hypot(left.y);
            let step = (2400.0 * DELTA).min(distance);
            if distance > 0.0 {
                self.position += left * (step / distance);
            }
        }
        if self.wiggler.age < self.wiggler.length {
            self.wiggler.update();
            let value = self.wiggler.value();
            self.rotation = value * if self.wiggles_left { -0.4 } else { 0.4 };
            self.scale = vec2(1.0, 1.0) * (1.0 + value * 0.5);
        }
        sound
    }
}

// MountainRenderer chooses by route, independently of the camera's computed duration.
fn whoosh(from: usize, to: usize) -> Option<&'static str> {
    Some(match (from, to) {
        (0, 1) => "event:/ui/world_map/whoosh/400ms_forward",
        (1, 0) => "event:/ui/world_map/whoosh/400ms_back",
        (1, 2) | (8, 9) => "event:/ui/world_map/whoosh/600ms_forward",
        (2, 1) | (9, 8) => "event:/ui/world_map/whoosh/600ms_back",
        (2..=6, _) if from < to => "event:/ui/world_map/whoosh/700ms_forward",
        (3..=7, _) if from > to => "event:/ui/world_map/whoosh/700ms_back",
        (7, 8) | (9, 10) => "event:/ui/world_map/whoosh/1000ms_forward",
        (8, 7) | (10, 9) => "event:/ui/world_map/whoosh/1000ms_back",
        _ => return None,
    })
}

#[derive(Default)]
struct Chapters {
    icons: [Icon; CHAPTERS.len()],
    /// How far the scarf at the top is in.
    scarf: f32,
    shown: bool,
    /// Seconds between moves.
    wait: f32,
    reveal: Option<(usize, f32)>,
    /// Ticks until the map moves on to the next chapter by itself.
    advance: Option<u32>,
    /// Whether the journal has anything to tell yet.
    has_journal: bool,
    /// How far the journal's own hint is in.
    journal_hint: f32,
}

impl Chapters {
    /// Hides everything.
    fn reset(&mut self) {
        *self = Self::default();
    }

    /// Returns the sound of the icon that turns over.
    fn update(
        &mut self,
        file: &Option<(Slot, SaveData)>,
        clock: u32,
        has_focus: bool,
    ) -> Option<&'static str> {
        self.wait -= DELTA;
        let has_hint = has_focus && self.has_journal && self.advance.is_none();
        approach(&mut self.journal_hint, flag(has_hint), DELTA * 4.0);
        approach(&mut self.scarf, flag(self.shown), DELTA * 3.0);
        let (_, save) = file.as_ref()?;
        let mut sound = None;
        for (id, icon) in self.icons.iter_mut().enumerate() {
            sound = icon.update(id, save.last_area.id).or(sound);
            if clock.is_multiple_of(90) {
                icon.hop.start();
            }
        }
        sound
    }

    fn draw(&self, canvas: &mut Canvas<'_>, save: &SaveData, panel: &Panel) {
        let art = canvas.art;
        if self.scarf > 0.0 {
            const STRIP: f32 = 2.0;
            let scarf = art.picture("gui:areas/hover");
            let top = vec2(960.0, -scarf.size.y * cube_in_out(1.0 - self.scarf));
            let count = (scarf.size.y / STRIP) as usize;
            for index in 0..count {
                let y = index as f32 * STRIP;
                let down = cube_in(index as f32 / count as f32);
                let wave =
                    down * (canvas.time * 4.0 + index as f32 * 0.05).sin() * 4.0 - down * 16.0;
                canvas.stamp(Stamp {
                    rows: (y, STRIP),
                    justify: vec2(0.5, 0.0),
                    ..Stamp::new(scarf, top + vec2(wave, y))
                });
            }
        }
        let chosen = save.last_area.id;
        let others = (0..self.icons.len()).filter(|&id| id != chosen);
        for id in others.chain([chosen]) {
            self.draw_icon(canvas, save, panel, id);
        }
        let shown = cube_out(self.journal_hint);
        let at = vec2(128.0 * shown, 952.0);
        canvas.stamp(Stamp {
            alpha: shown,
            ..Stamp::new(art.picture("gui:menu/journal"), at)
        });
        canvas.stamp(Stamp {
            justify: Vec2::ZERO,
            alpha: shown,
            ..Stamp::new(canvas.prompt(settings::Action::Journal), at)
        });
    }

    fn draw_icon(&self, canvas: &mut Canvas<'_>, save: &SaveData, panel: &Panel, id: usize) {
        let art = canvas.art;
        let icon = &self.icons[id];
        if self.reveal.is_some_and(|(target, _)| target == id)
            || (icon.hidden && icon.motion.is_none())
        {
            return;
        }
        let is_locked = id > save.unlocked_areas as usize;
        let name = LOOKS[id].icon;
        let front = art.picture(&format!("gui:areas/{name}"));
        let (picture, width) = if is_locked {
            (art.picture("gui:areas/lock"), front.size.x - 32.0)
        } else if icon.scale.x < 0.0 {
            (art.picture(&format!("gui:areas/{name}_back")), front.size.x)
        } else {
            (front, front.size.x)
        };
        let mut position = icon.position;
        if icon.selected && icon.motion.is_none() && panel.is_starting {
            // It leaves with the panel once a chapter starts.
            position = panel.position() + Panel::ICON;
        }
        let mirror = if save.assists.mirror_mode { -1.0 } else { 1.0 };
        let size = (100.0 + 44.0 * cube_in_out(icon.size)) / width;
        canvas.stamp(Stamp {
            scale: vec2(icon.scale.x * size * mirror, icon.scale.y * size),
            rotation: icon.rotation,
            ..Stamp::new(picture, position)
        });

        let is_new = save.areas[id].modes[0].time_played <= 0
            && !save.cheat_mode
            && id == save.unlocked_areas as usize;
        if is_new && !icon.selected && icon.motion.is_none() {
            let hop = icon.hop.value().abs() * -30.0;
            let corner = vec2(width * 0.25, picture.size.y * -0.25 + hop);
            canvas.picture("gui:areas/new", position + corner);
        }
        if is_locked && id == save.last_area.id && !icon.hidden {
            let ink = Ink::outlined(WHITE).justify(0.5, 0.0).scale(0.7);
            canvas.text(art.words("ASSIST_SKIP"), position + vec2(0.0, 100.0), ink);
        }
    }
}

impl Menu {
    /// The chosen file. Chapter select and the panel always have one.
    fn save(&self) -> &SaveData {
        &self.file.as_ref().expect("a file was chosen").1
    }

    fn save_mut(&mut self) -> &mut SaveData {
        &mut self.file.as_mut().expect("a file was chosen").1
    }

    fn enter_chapters(&mut self, from: Screen) -> u32 {
        let save = self.save();
        let chosen = save.last_area.id;
        let last = save
            .assist_unlockable()
            .unwrap_or(save.unlocked_areas as usize);
        let owes_reveal = save.owes_farewell_reveal();
        let has_played = listed_chapters(save).any(|(_, _, stats)| stats.modes[0].time_played > 0);
        let has_journal = has_played || save.cheat_mode || save.debug_mode;
        self.chapters.has_journal = has_journal;
        self.chapters.shown = true;
        let mut wait = 0;
        for (id, icon) in self.chapters.icons.iter_mut().enumerate() {
            if from == Screen::Panel && id == chosen {
                icon.next = Some((Cue::FromPanel, 0));
            } else if id <= last {
                icon.next = Some((Cue::Show, wait));
            }
            wait += pause(0.01);
        }
        if owes_reveal && self.chapters.advance.is_none() {
            self.chapters.advance = Some(pause(0.25));
        }
        self.mountain.idle(&self.art.mountain, chosen);
        // The icon from the panel turns over for longer than the others move.
        let turns = if from == Screen::Panel { pause(0.25) } else { 0 };
        wait + turns + 1
    }

    fn leave_chapters(&mut self, to: Screen) -> u32 {
        self.chapters.shown = false;
        let chosen = self.save().last_area.id;
        let mut wait = 1;
        for (id, icon) in self.chapters.icons.iter_mut().enumerate() {
            icon.next = match to {
                Screen::Panel if id == chosen => Some((Cue::ToPanel, 1)),
                _ if icon.hidden => None,
                _ => Some((Cue::Hide, wait)),
            };
            wait += pause(0.01);
        }
        if to == Screen::Main {
            self.save_sign = Some(SaveSign::after(0));
            let (slot, save) = self.file.as_mut().expect("a file was chosen");
            save.last_area.id = chosen.min(save.unlocked_areas as usize);
            if let Err(error) = self.store.save(*slot, save) {
                let path = self.store.path(*slot);
                let message = format!("cannot write {}: {error}", path.display());
                self.actions.push(Action::Error(message));
            }
        }
        wait + 1
    }

    fn control_chapters(&mut self, press: Press) {
        if let Some(wait) = self.chapters.advance {
            self.advance_chapter(wait);
            return;
        }
        let save = self.save();
        let chosen = save.last_area.id;
        let unlocked = save.unlocked_areas as usize;
        let last = save.assist_unlockable().unwrap_or(unlocked);
        if press.cancel {
            self.sound("event:/ui/main/button_back");
            self.go(Screen::Main);
        } else if press.journal && self.chapters.has_journal {
            match self.write_journal() {
                Ok(()) => {
                    self.sound("event:/ui/world_map/journal/select");
                    self.go(Screen::Journal);
                }
                Err(error) => self.actions.push(Action::Error(error)),
            }
        } else if self.chapters.wait > 0.0 {
            // Even confirm waits for the last move.
        } else if press.way[LEFT] && chosen > 0 {
            self.sound("event:/ui/world_map/icon/roll_left");
            self.hover(chosen - 1, true);
        } else if press.way[RIGHT] && chosen < last {
            self.sound("event:/ui/world_map/icon/roll_right");
            self.hover(chosen + 1, false);
        } else if press.confirm && chosen > unlocked {
            self.sound("event:/ui/world_map/icon/assist_skip");
            self.save_mut().assist_unlock();
            self.chapters.icons[chosen].wiggler.start();
            if let Some(next) = self.save().assist_unlockable() {
                self.chapters.icons[next].show(next, chosen);
            }
            self.busy = pause(1.0);
        } else if press.confirm {
            self.sound("event:/ui/world_map/icon/select");
            self.save_mut().last_area.mode = AreaMode::Normal;
            match self.open_panel() {
                Ok(()) => self.go(Screen::Panel),
                Err(error) => self.actions.push(Action::Error(error)),
            }
        }
    }

    /// Rolls to a chapter that the player asked for.
    fn hover(&mut self, to: usize, left: bool) {
        self.roll(to);
        let icon = &mut self.chapters.icons[to];
        icon.wiggles_left = left;
        icon.wiggler.start();
        self.chapters.wait = 0.15;
    }

    fn roll(&mut self, to: usize) {
        if let Some(event) = whoosh(self.save().last_area.id, to) {
            self.sound(event);
        }
        self.save_mut().last_area.id = to;
        self.mountain.idle(&self.art.mountain, to);
    }

    /// Moves to the chapter that was just unlocked, once `wait` runs out.
    fn advance_chapter(&mut self, wait: u32) {
        if wait > 0 {
            self.chapters.advance = Some(wait - 1);
            return;
        }
        self.chapters.advance = None;
        self.busy = pause(0.25) + 1;
        let save = self.save();
        // A reveal goes to Farewell from wherever the player left off.
        let next = match save.owes_farewell_reveal() {
            true => MAX_AREA,
            false => save.last_area.id + 1,
        };
        if next > save.unlocked_areas as usize {
            return;
        }
        self.sound("event:/ui/postgame/unlock_newchapter");
        self.sound("event:/ui/world_map/icon/roll_right");
        self.save_mut().revealed_chapter_9 |= next == MAX_AREA;
        self.roll(next);
        if matches!(next, 9 | 10) {
            self.chapters.reveal = Some((next, if next == 9 { 0.5 } else { 0.75 }));
        }
    }
}

// ---------------------------------------------------------------------------
// Chapter panel
// ---------------------------------------------------------------------------

/// The berries of one side, from its map.
#[derive(Default)]
struct SideFacts {
    /// By checkpoint, then in the order that photos show them. The start of the
    /// chapter comes first.
    berries: Vec<Vec<EntityId>>,
    golden: Vec<EntityId>,
}

impl SideFacts {
    fn load(content: &Content, area: AreaKey) -> Result<Self, String> {
        let side = CHAPTERS[area.id].mode(area.mode);
        let side = side.ok_or("the chapter has no such side")?;
        let path = content.map(side.path);
        let map = maps::load(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let mut ordered: Vec<Vec<(i32, EntityId)>> = Vec::new();
        ordered.resize_with(side.checkpoints.len() + 1, Vec::new);
        let mut golden = Vec::new();
        for room in &map.rooms {
            for entity in &room.entities {
                let id = EntityId::new(room.name.as_str(), entity.id);
                let number = |key| entity.attributes.int(key).unwrap_or(0);
                match entity.name.as_str() {
                    "goldenBerry" => golden.push(id),
                    "strawberry" if !entity.attributes.bool("moon").unwrap_or(false) => {
                        let checkpoint = number("checkpointID");
                        usize::try_from(checkpoint)
                            .ok()
                            .and_then(|index| ordered.get_mut(index))
                            .ok_or_else(|| {
                                format!("{}: no checkpoint {checkpoint}", path.display())
                            })?
                            .push((number("order"), id));
                    }
                    _ => {}
                }
            }
        }
        let berries = ordered.into_iter().map(|mut berries| {
            berries.sort_by_key(|(order, _)| *order);
            berries.into_iter().map(|(_, id)| id).collect()
        });
        Ok(Self {
            berries: berries.collect(),
            golden,
        })
    }

    fn total(&self) -> usize {
        self.berries.iter().map(Vec::len).sum()
    }
}

/// A tab under the panel: a side, or a checkpoint.
struct Tab {
    label: String,
    icon: &'static str,
    color: Color,
    is_checkpoint: bool,
    /// How far up it stands, from 0 to 1.
    pop: f32,
    /// Its place in the row, in tabs from the middle.
    place: f32,
    faded: f32,
    /// Ending-only appearance of a newly unlocked side. Ordinary tabs rest at 1.
    appear: f32,
    icon_in: f32,
    swell: f32,
    /// Of its photo, away to the right.
    photo_out: f32,
    photo_rotation: f32,
    photo_offset: Vec2,
}

impl Tab {
    fn new(label: String, icon: &'static str) -> Self {
        Self {
            label,
            icon,
            color: hex(0x3C6180),
            is_checkpoint: false,
            pop: 0.0,
            place: 0.0,
            faded: 0.0,
            appear: 1.0,
            icon_in: 1.0,
            swell: 0.0,
            photo_out: 0.0,
            photo_rotation: 0.0,
            photo_offset: Vec2::ZERO,
        }
    }

    fn draw(&self, canvas: &mut Canvas<'_>, center: Vec2, count: usize, wiggle: f32) {
        let art = canvas.art;
        let base = if self.is_checkpoint && count >= 5 {
            0.8
        } else {
            1.0
        };
        let mut width = if self.is_checkpoint {
            130.0 * base
        } else {
            170.0
        };
        if self.is_checkpoint && width * count as f32 > 750.0 {
            width = (750 / count) as f32;
        }
        let rise = (self.pop * std::f32::consts::PI).sin() * 70.0 - self.pop * 12.0;
        let behind = (1.0 - cube_out(self.appear)) * -200.0;
        let at = center + vec2(self.place * width, rise + behind - (1.0 - base) * 80.0);
        let scale = base + wiggle * 0.25;
        let back = art.picture("gui:areaselect/tab");
        let shade = 1.0 - (1.0 - self.pop) * 0.6;
        let narrow = if self.is_checkpoint { 0.9 } else { 1.0 };
        let back_scale = if self.appear < 1.0 { base } else { scale };
        canvas.stamp(Stamp {
            scale: vec2(back_scale * narrow, back_scale),
            color: darker(self.color, shade),
            ..Stamp::new(back, at + vec2(0.0, 10.0))
        });
        let icon = art.picture(self.icon);
        let shown = cube_in(self.icon_in);
        let icon_scale = if self.appear < 1.0 || self.icon_in < 1.0 || self.swell != 0.0 {
            (back.size.x - 50.0)
                / icon.size.x
                * (scale + self.swell * 0.25)
                * (2.5 - shown * 1.5)
        } else {
            (back.size.x - 50.0) / icon.size.x * scale
        };
        if shown > 0.0 {
            canvas.stamp(Stamp {
                scale: vec2(icon_scale, icon_scale),
                color: darker(WHITE, 1.0 - self.faded * 0.6),
                alpha: shown,
                ..Stamp::new(icon, at)
            });
        }
    }
}

fn darker(color: Color, by: f32) -> Color {
    let dim = |channel: u8| (f32::from(channel) * by) as u8;
    Color::rgb(dim(color.r), dim(color.g), dim(color.b))
}

/// A change between the sides and the checkpoints. The words slide out to the
/// right, then the new ones slide in.
struct Swap {
    /// From 0 to 2. The change happens at 1.
    progress: f32,
    from_height: f32,
    to_height: f32,
}

struct Panel {
    drawer: Drawer,
    area: AreaKey,
    /// Indexed by [`AreaMode`]. Sides the player cannot choose are empty.
    facts: [SideFacts; 3],
    sides: Vec<(AreaMode, Tab)>,
    side: usize,
    /// A newly unlocked B-side, until the ending tally inserts it.
    held_back: Option<(AreaMode, Tab)>,
    /// The room each checkpoint starts in; `None` is the chapter's start.
    checkpoints: Vec<(Option<String>, Tab)>,
    checkpoint: usize,
    picks_checkpoint: bool,
    swap: Option<Swap>,
    height: f32,
    wiggler: Wiggler,
    /// Offsets of the heart, berries and deaths from the middle.
    stats: [Vec2; 3],
    is_starting: bool,
    /// Seconds, for the heart's spin.
    age: f32,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            drawer: Drawer::default(),
            area: AreaKey::new(0, AreaMode::Normal),
            facts: Default::default(),
            sides: Vec::new(),
            side: 0,
            held_back: None,
            checkpoints: Vec::new(),
            checkpoint: 0,
            picks_checkpoint: false,
            swap: None,
            height: 0.0,
            wiggler: Wiggler::new(0.4, 4.0),
            stats: [Vec2::ZERO; 3],
            is_starting: false,
            age: 0.0,
        }
    }
}

/// Which of the heart, berries and deaths a side shows, and where they go.
fn arrange_stats(save: &SaveData, area: AreaKey, berries: usize) -> [Option<Vec2>; 3] {
    arrange_stats_for(save.mode_stats(area), area, berries)
}

fn arrange_stats_for(
    stats: &AreaModeStats,
    area: AreaKey,
    berries: usize,
) -> [Option<Vec2>; 3] {
    let chapter = &CHAPTERS[area.id];
    let is_a_side = area.mode == AreaMode::Normal;
    if chapter.interlude {
        return [None; 3];
    }
    let has_heart = stats.heart_gem && chapter.can_full_clear;
    let has_berries = stats.total_strawberries > 0 || stats.completed && is_a_side && berries > 0;
    let has_deaths = stats.deaths > 0 && (!is_a_side || stats.completed);
    let x = if has_heart { 120.0 } else { 0.0 };
    let y = if has_berries && has_deaths { 40.0 } else { 0.0 };
    let heart_x = if has_berries || has_deaths {
        -120.0
    } else {
        0.0
    };
    [
        has_heart.then_some(vec2(heart_x, 0.0)),
        has_berries.then_some(vec2(x, -y)),
        has_deaths.then_some(vec2(x, y)),
    ]
}

impl Panel {
    const OPEN: Vec2 = vec2(1070.0, 100.0);
    /// Where the chapter's icon sits on it.
    const ICON: Vec2 = vec2(690.0, 86.0);
    const CHECKPOINTS_HEIGHT: f32 = 730.0;

    fn position(&self) -> Vec2 {
        Self::OPEN + vec2(1150.0 * self.drawer.away(), 0.0)
    }

    fn option(&self) -> &Tab {
        match self.picks_checkpoint {
            true => &self.checkpoints[self.checkpoint].1,
            false => &self.sides[self.side].1,
        }
    }

    fn side_height(&self, save: &SaveData) -> f32 {
        let stats = save.mode_stats(self.area);
        let has_played = stats.completed
            || stats.heart_gem
            || stats.deaths > 0 && self.area.mode != AreaMode::Normal;
        let is_interlude = CHAPTERS[self.area.id].interlude;
        let has_stats = !stats.strawberries.is_empty() || has_played && !is_interlude;
        if has_stats { 540.0 } else { 300.0 }
    }

    fn arrange(&self, save: &SaveData) -> [Option<Vec2>; 3] {
        let berries = self.facts[AreaMode::Normal as usize].total();
        arrange_stats(save, self.area, berries)
    }

    fn list_checkpoints(&mut self, art: &MenuArt, save: &SaveData) {
        let side = CHAPTERS[self.area.id].mode(self.area.mode);
        let known = side.map_or(&[][..], |side| side.checkpoints);
        let mut start = Tab::new(
            art.words("overworld_start").to_owned(),
            "gui:areaselect/startpoint",
        );
        start.color = hex(0xEABE26);
        self.checkpoints = vec![(None, start)];
        for level in save.checkpoints(self.area) {
            let info = known.iter().find(|info| info.level == level);
            let label = info.map_or(level, |info| art.words(info.name)).to_owned();
            let tab = Tab::new(label, "gui:areaselect/checkpoint");
            self.checkpoints.push((Some(level.to_owned()), tab));
        }

        // The last one found is where the player left off.
        let count = self.checkpoints.len();
        let is_finished = has_finished(save, self.area);
        self.checkpoint = if is_finished { 0 } else { count - 1 };
        for (index, (_, tab)) in self.checkpoints.iter_mut().enumerate() {
            tab.is_checkpoint = true;
            tab.place = row_place(index, count);
            tab.pop = flag(index == self.checkpoint);
            tab.photo_out = flag(index < self.checkpoint);
            // Photos lie about untidily. The game rolls dice; a fixed scatter
            // keeps replays the same.
            let scatter = |step: usize| ((index + self.area.id) * step % 16) as f32 / 15.0;
            let way = if index % 2 == 0 { 1.0 } else { -1.0 };
            tab.photo_rotation = way * (0.05 + 0.15 * scatter(7));
            tab.photo_offset = vec2(scatter(5) * 32.0 - 16.0, scatter(11) * 32.0 - 16.0);
        }
    }

    fn update(&mut self, file: &Option<(Slot, SaveData)>) {
        self.drawer.update(0.25);
        self.wiggler.update();
        self.age += DELTA;
        let (false, Some((_, save))) = (self.sides.is_empty(), file) else {
            return;
        };
        let picks_checkpoint = self.picks_checkpoint;
        let chosen = if picks_checkpoint {
            self.checkpoint
        } else {
            self.side
        };
        let tabs: Vec<&mut Tab> = match picks_checkpoint {
            true => self.checkpoints.iter_mut().map(|(_, tab)| tab).collect(),
            false => self.sides.iter_mut().map(|(_, tab)| tab).collect(),
        };
        let count = tabs.len();
        for (index, tab) in tabs.into_iter().enumerate() {
            approach(&mut tab.pop, flag(index == chosen), DELTA * 4.0);
            approach(&mut tab.faded, flag(index != chosen), DELTA * 4.0);
            approach(&mut tab.photo_out, flag(index < chosen), DELTA * 4.0);
            approach(&mut tab.place, row_place(index, count), DELTA * 4.0);
        }
        if !picks_checkpoint && self.swap.is_none() {
            let target = self.side_height(save);
            approach(&mut self.height, target, DELTA * 1600.0);
        }
        let follow = 1.0 - 0.001_f32.powf(DELTA);
        let targets = self.arrange(save);
        for (at, target) in self.stats.iter_mut().zip(targets) {
            if let Some(target) = target {
                *at = lerp(*at, target, follow);
            }
        }
    }

    fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        save: &SaveData,
        tally: Option<&crate::sides::Tally>,
    ) {
        if self.drawer.progress <= 0.0 || self.sides.is_empty() {
            return;
        }
        let art = canvas.art;
        let look = &LOOKS[self.area.id];
        let position = self.position();
        let slide = match &self.swap {
            Some(swap) if swap.progress < 1.0 => cube_in(swap.progress),
            Some(swap) => 1.0 - cube_out(swap.progress - 1.0),
            None => 0.0,
        };
        let content = position + vec2(440.0 + 800.0 * slide, 0.0);

        let tabs_at = content + vec2(0.0, 128.0 + self.height);
        let tabs: Vec<&Tab> = match self.picks_checkpoint {
            true => self.checkpoints.iter().map(|(_, tab)| tab).collect(),
            false => self.sides.iter().map(|(_, tab)| tab).collect(),
        };
        let chosen = if self.picks_checkpoint {
            self.checkpoint
        } else {
            self.side
        };
        let draw_tabs = |canvas: &mut Canvas<'_>, in_front: bool| {
            for (index, tab) in tabs.iter().enumerate() {
                if (tab.pop > 0.5) == in_front {
                    let wiggle = flag(index == chosen) * self.wiggler.value();
                    tab.draw(canvas, tabs_at, tabs.len(), wiggle);
                }
            }
        };
        // A raised tab covers the card, and the others hang behind it.
        draw_tabs(canvas, false);
        let stats = save.mode_stats(self.area);
        let facts = &self.facts[self.area.mode as usize];
        let has_golden = facts
            .golden
            .iter()
            .any(|id| stats.strawberries.contains(id));
        let suffix = if stats.completed && has_golden {
            "_golden"
        } else {
            ""
        };
        let top = art.picture(&format!("gui:areaselect/cardtop{suffix}"));
        let card = art.picture(&format!("gui:areaselect/card{suffix}"));
        let corner = Stamp {
            justify: Vec2::ZERO,
            ..Stamp::new(top, position + vec2(0.0, -32.0))
        };
        canvas.stamp(corner);
        let height = self.height.floor();
        canvas.stamp(Stamp {
            rows: (card.size.y - height, height),
            justify: Vec2::ZERO,
            ..Stamp::new(card, position + vec2(0.0, top.size.y - 32.0))
        });
        draw_tabs(canvas, true);

        let ink = Ink::plain(BLACK, 0.8).scale(1.0 + self.wiggler.value() * 0.1);
        canvas.text(&tabs[chosen].label, tabs_at + vec2(0.0, -140.0), ink);
        if self.picks_checkpoint {
            for index in (0..self.checkpoints.len()).rev() {
                self.draw_photo(canvas, save, content + vec2(0.0, 340.0), index);
            }
        } else if let Some(tally) = tally {
            ending::draw_tally_stats(self, canvas, tally, content + vec2(0.0, 290.0));
        } else {
            self.draw_stats(canvas, save, content + vec2(0.0, 290.0));
        }

        for (name, color) in [("title", look.base), ("accent", look.accent)] {
            canvas.stamp(Stamp {
                justify: Vec2::ZERO,
                color,
                ..Stamp::new(
                    art.picture(&format!("gui:areaselect/{name}")),
                    position + vec2(-60.0, 0.0),
                )
            });
        }
        let name = art.words(area_name(self.area.id));
        let by_icon = position + Self::ICON + vec2(-100.0, 0.0);
        let ink = Ink::plain(look.text, 0.8);
        if CHAPTERS[self.area.id].interlude {
            canvas.text(name, by_icon, ink.justify(1.0, 0.5));
        } else {
            // The prologue and epilogue have no number, so Core is chapter 8.
            let number = if self.area.id >= 9 {
                self.area.id - 1
            } else {
                self.area.id
            };
            let chapter = art.language.get("area_chapter");
            let chapter = chapter.replace("{x}", &format!("{number:>2}"));
            let small = Ink::plain(look.accent, 0.8).justify(1.0, 1.0).scale(0.6);
            canvas.text(&chapter, by_icon + vec2(0.0, -2.0), small);
            canvas.text(name, by_icon + vec2(0.0, -18.0), ink.justify(1.0, 0.0));
        }
    }

    fn draw_stats(&self, canvas: &mut Canvas<'_>, save: &SaveData, center: Vec2) {
        let art = canvas.art;
        let stats = save.mode_stats(self.area);
        let shown = self.arrange(save);
        let is_a_side = self.area.mode == AreaMode::Normal;
        if shown[0].is_some() {
            // Eased by SpritesGui.xml: ten still frames, then ten that turn.
            let frame = (self.age / 0.08) as usize % 20;
            let frame = frame.saturating_sub(9);
            let side = self.area.mode as usize;
            let name = format!("gui:collectables/heartgem/{side}/spin{frame:02}");
            let wiggle = (self.wiggler.value() * 30.0).to_radians();
            canvas.stamp(Stamp {
                rotation: wiggle,
                ..Stamp::new(art.picture(&name), center + self.stats[0])
            });
        }
        let mut count = |index: usize, icon: &str, amount: i32, out_of: String| {
            if shown[index].is_some() {
                let amount = amount.to_string();
                let width = canvas.counter_width(&amount, &out_of);
                let at = center + self.stats[index] + vec2(-width / 2.0, 0.0);
                let bump = self.wiggler.value() * if index == 1 { 1.0 } else { -1.0 };
                canvas.counter(icon, at, &amount, &out_of, bump);
            }
        };
        let berry = match is_a_side {
            true => "gui:collectables/strawberry",
            false => "gui:collectables/goldberry",
        };
        let out_of = match stats.completed && is_a_side {
            true => format!("/{}", self.facts[0].total()),
            false => String::new(),
        };
        count(1, berry, stats.total_strawberries, out_of);
        let skull = match self.area.mode {
            _ if self.area.id == MAX_AREA => "gui:collectables/skullgold",
            AreaMode::Normal => "gui:collectables/skullblue",
            AreaMode::BSide => "gui:collectables/skullred",
            AreaMode::CSide => "gui:collectables/skullgold",
        };
        count(2, skull, stats.deaths, String::new());
    }

    /// A checkpoint's photo, with the berries found there once that is no spoiler.
    fn draw_photo(&self, canvas: &mut Canvas<'_>, save: &SaveData, center: Vec2, index: usize) {
        const SCALE: f32 = 0.75;
        let art = canvas.art;
        let (level, tab) = &self.checkpoints[index];
        let rotation = tab.photo_rotation;
        let at = center + tab.photo_offset + vec2(800.0 * cube_in(tab.photo_out), 0.0);
        canvas.stamp(Stamp {
            scale: vec2(SCALE, SCALE),
            rotation,
            ..Stamp::new(art.picture("photo:polaroid"), at)
        });
        if let Some(photo) = art.photo(self.area, level.as_deref()) {
            let scale = SCALE * 720.0 / photo.size.x;
            let mirror = if save.assists.mirror_mode { -1.0 } else { 1.0 };
            canvas.stamp(Stamp {
                scale: vec2(scale * mirror, scale),
                rotation,
                ..Stamp::new(photo, at)
            });
        }
        if !has_finished(save, self.area) {
            return;
        }

        const STEP: f32 = 44.0;
        let (sin, cos) = rotation.sin_cos();
        let along = vec2(cos, sin);
        let corner = at + along * 300.0 + vec2(-sin, cos) * 220.0;
        // Photos follow the order found, but maps count checkpoints in theirs.
        let side = CHAPTERS[self.area.id].mode(self.area.mode);
        let known = side.map_or(&[][..], |side| side.checkpoints);
        let number = level.as_ref().map_or(0, |level| {
            let place = known.iter().position(|info| info.level == level);
            place.map_or(0, |place| place + 1)
        });
        let berries = &self.facts[self.area.mode as usize].berries[number];
        let mut place = corner + along * (berries.len() as f32 * -STEP);
        if self.area.mode == AreaMode::Normal && LOOKS[self.area.id].cassette == Some(number) {
            let (name, shade) = match save.areas[self.area.id].cassette {
                true => ("journal:cassette", WHITE),
                false => ("journal:cassette_outline", Color::rgb(169, 169, 169)),
            };
            canvas.stamp(Stamp {
                rotation,
                color: shade,
                ..Stamp::new(art.picture(name), place + along * -60.0)
            });
        }
        for berry in berries {
            let (color, alpha) = match save.has_strawberry(self.area, berry) {
                true => (WHITE, 1.0),
                false => (BLACK, 0.3),
            };
            canvas.stamp(Stamp {
                scale: vec2(0.5, 0.5),
                rotation,
                color,
                alpha,
                ..Stamp::new(art.picture("gui:collectables/strawberry"), place)
            });
            place += along * STEP;
        }
    }
}

fn row_place(index: usize, count: usize) -> f32 {
    index as f32 - (count as f32 / 2.0 - 0.5)
}

fn has_finished(save: &SaveData, area: AreaKey) -> bool {
    save.mode_stats(area).completed || save.cheat_mode || save.debug_mode
}

impl Menu {
    /// Fills the panel for the save's last chapter and side.
    fn open_panel(&mut self) -> Result<(), String> {
        let art = self.art.clone();
        let save = self.save();
        let id = save.last_area.id;
        let is_interlude = CHAPTERS[id].interlude;
        let mut panel = Panel::default();
        for mode in save.available_modes(id) {
            panel.facts[mode as usize] = SideFacts::load(&self.content, AreaKey::new(id, mode))?;
            let (key, icon) = match mode {
                AreaMode::Normal if is_interlude => ("file_begin", "gui:menu/play"),
                AreaMode::Normal => ("overworld_normal", "gui:menu/play"),
                AreaMode::BSide => ("overworld_remix", "gui:menu/remix"),
                AreaMode::CSide => ("overworld_remix2", "gui:menu/rmx2"),
            };
            let label = match mode {
                AreaMode::Normal => art.words(key).to_uppercase(),
                _ => art.words(key).to_owned(),
            };
            panel.sides.push((mode, Tab::new(label, icon)));
        }
        // The save may name a side that this chapter lacks.
        let last_mode = save.last_area.mode;
        let side = panel.sides.iter().position(|(mode, _)| *mode == last_mode);
        panel.side = side.unwrap_or(0);
        panel.area = AreaKey::new(id, panel.sides[panel.side].0);
        let count = panel.sides.len();
        for (index, (_, tab)) in panel.sides.iter_mut().enumerate() {
            tab.place = row_place(index, count);
        }
        panel.height = panel.side_height(save);
        panel.stats = panel.arrange(save).map(|at| at.unwrap_or(Vec2::ZERO));
        self.panel = panel;
        Ok(())
    }

    fn control_panel(&mut self, press: Press) {
        if self.panel.swap.is_some() {
            self.update_swap();
            return;
        }
        let picks_checkpoint = self.panel.picks_checkpoint;
        let (count, chosen) = match picks_checkpoint {
            true => (self.panel.checkpoints.len(), self.panel.checkpoint),
            false => (self.panel.sides.len(), self.panel.side),
        };
        if press.way[LEFT] && chosen > 0 {
            self.sound("event:/ui/world_map/chapter/tab_roll_left");
            self.choose_tab(
                chosen - 1,
                "event:/ui/world_map/chapter/checkpoint_photo_add",
            );
        } else if press.way[RIGHT] && chosen + 1 < count {
            self.sound("event:/ui/world_map/chapter/tab_roll_right");
            self.choose_tab(
                chosen + 1,
                "event:/ui/world_map/chapter/checkpoint_photo_remove",
            );
        } else if press.confirm {
            if picks_checkpoint {
                self.start_chapter(self.panel.checkpoints[chosen].0.clone());
            } else if self.save().checkpoints(self.panel.area).is_empty() {
                self.start_chapter(None);
            } else {
                self.sound("event:/ui/world_map/chapter/level_select");
                self.swap();
            }
        } else if press.cancel {
            if picks_checkpoint {
                self.sound("event:/ui/world_map/chapter/checkpoint_back");
                self.swap();
            } else {
                self.sound("event:/ui/world_map/chapter/back");
                self.go(Screen::Chapters);
            }
        }
    }

    fn choose_tab(&mut self, index: usize, photo_sound: &'static str) {
        self.panel.wiggler.start();
        if self.panel.picks_checkpoint {
            self.panel.checkpoint = index;
            self.sound(photo_sound);
        } else {
            self.panel.side = index;
            self.panel.area.mode = self.panel.sides[index].0;
            let height = self.panel.side_height(self.save());
            self.resize_sound(self.panel.height, height);
        }
    }

    fn resize_sound(&mut self, from: f32, to: f32) {
        if to > from {
            self.sound("event:/ui/world_map/chapter/pane_expand");
        } else if to < from {
            self.sound("event:/ui/world_map/chapter/pane_contract");
        }
    }

    fn swap(&mut self) {
        let from_height = self.panel.height;
        let to_height = match self.panel.picks_checkpoint {
            true => self.panel.side_height(self.save()),
            false => Panel::CHECKPOINTS_HEIGHT,
        };
        self.resize_sound(from_height, to_height);
        self.panel.swap = Some(Swap {
            progress: 0.0,
            from_height,
            to_height,
        });
    }

    fn update_swap(&mut self) {
        let Some(mut swap) = self.panel.swap.take() else {
            return;
        };
        let before = swap.progress;
        swap.progress += DELTA * 4.0;
        if before < 1.0 && swap.progress >= 1.0 {
            self.panel.picks_checkpoint = !self.panel.picks_checkpoint;
            if self.panel.picks_checkpoint {
                let art = self.art.clone();
                let (_, save) = self.file.as_ref().expect("a file was chosen");
                self.panel.list_checkpoints(&art, save);
            }
        }
        let eased = cube_out((swap.progress * 0.5).min(1.0));
        self.panel.height = swap.from_height + (swap.to_height - swap.from_height) * eased;
        if swap.progress < 2.0 {
            self.panel.swap = Some(swap);
        }
    }

    fn start_chapter(&mut self, checkpoint: Option<String>) {
        self.sound("event:/ui/world_map/chapter/checkpoint_start");
        self.panel.is_starting = true;
        self.panel.drawer.slide(false, 3);
        let area = self.panel.area;
        self.zooms_in = true;
        self.actions.push(Action::StopMusic);
        let start = Start::Chapter { area, checkpoint };
        // Moving the snow to the front also starts the wipe a tick sooner.
        let wait = pause(0.2) + u32::from(!start.has_words());
        self.close_on(start, wait);
    }
}

// ---------------------------------------------------------------------------
// Journal
// ---------------------------------------------------------------------------

enum Entry {
    Blank,
    Text {
        text: String,
        /// Where it sits in its column, from 0, left, to 1.
        across: f32,
        scale: f32,
        alpha: f32,
    },
    /// Pictures of the journal in a row, this far apart.
    Icons(Vec<String>, f32),
}

/// One cell of a [`Table`].
struct Cell {
    entry: Entry,
    /// The least width of its column. Only the heading's cells count.
    width: f32,
    /// How many columns it is centred over.
    span: usize,
}

impl Cell {
    fn new(entry: Entry) -> Self {
        Self {
            entry,
            width: 0.0,
            span: 1,
        }
    }

    fn blank() -> Self {
        Self::new(Entry::Blank)
    }

    fn written(text: impl Into<String>, across: f32, scale: f32, alpha: f32) -> Self {
        Self::new(Entry::Text {
            text: text.into(),
            across,
            scale,
            alpha,
        })
    }

    /// Centred text, as figures are.
    fn figure(text: impl Into<String>, scale: f32) -> Self {
        Self::written(text, 0.5, scale, 0.6)
    }

    /// Text against the right end of its column, as names of rows are.
    fn name(text: &str, scale: f32) -> Self {
        Self::written(text, 1.0, scale, 0.6)
    }

    fn icon(name: &str) -> Self {
        Self::new(Entry::Icons(vec![name.to_owned()], 0.0))
    }

    /// A time, or a dot if there is none yet.
    fn time(ticks: i64, scale: f32) -> Self {
        if ticks > 0 {
            Self::figure(format_time(ticks), scale)
        } else {
            Self::icon("journal:dot")
        }
    }

    fn at_least(self, width: f32) -> Self {
        Self { width, ..self }
    }

    fn over(self, span: usize) -> Self {
        Self { span, ..self }
    }

    /// The width of what it shows.
    fn extent(&self, art: &MenuArt) -> f32 {
        match &self.entry {
            Entry::Blank => 0.0,
            Entry::Text { text, scale, .. } => art.width(text) * scale,
            Entry::Icons(names, spacing) => {
                let widths = names.iter().map(|name| art.picture(name).size.x);
                widths.sum::<f32>() + (names.len() as f32 - 1.0) * spacing
            }
        }
    }

    fn draw(&self, canvas: &mut Canvas<'_>, center: Vec2, column: f32) {
        let art = canvas.art;
        let extent = self.extent(art);
        match &self.entry {
            Entry::Blank => {}
            Entry::Text {
                text,
                across,
                scale,
                alpha,
            } => {
                // Long words shrink to their column.
                let fit = (column / extent).min(1.0);
                let at = center + vec2(column * (across - 0.5), 0.0);
                let ink = Ink::plain(BLACK, *alpha).justify(*across, 0.5);
                canvas.text(text, at, ink.scale(scale * fit));
            }
            Entry::Icons(names, spacing) => {
                let mut left = center + vec2(extent * -0.5, 0.0);
                for name in names {
                    let picture = art.picture(name);
                    canvas.stamp(Stamp {
                        justify: vec2(0.0, 0.5),
                        ..Stamp::new(picture, left)
                    });
                    left.x += picture.size.x + spacing;
                }
            }
        }
    }
}

/// A page of figures. The first row is the heading, and an empty row is a rule.
struct Table(Vec<Vec<Cell>>);

impl Table {
    const GAP: f32 = 20.0;

    fn draw(&self, canvas: &mut Canvas<'_>, corner: Vec2) {
        let art = canvas.art;
        let heading = &self.0[0];
        let widths = heading.iter().map(|cell| cell.extent(art).max(cell.width));
        let widths: Vec<f32> = widths.collect();
        let mut left = corner.x;
        for (column, &width) in widths.iter().enumerate() {
            let middle = left + width * 0.5;
            heading[column].draw(canvas, vec2(middle, corner.y + 40.0), width);
            let mut y = corner.y + 130.0;
            let mut is_shaded = false;
            for row in &self.0[1..] {
                if row.is_empty() {
                    let size = vec2(width + Self::GAP, 6.0);
                    canvas.fill(vec2(left, y - 25.5), size, BLACK, 0.3);
                    y += 15.0;
                    continue;
                }
                if is_shaded {
                    let size = vec2(width + Self::GAP, 54.0);
                    canvas.fill(vec2(left, y - 27.0), size, BLACK, 0.08);
                }
                is_shaded = !is_shaded;
                if let Some(cell) = row.get(column) {
                    let others = &widths[column + 1..column + cell.span];
                    let along = others.iter().map(|width| width + Self::GAP).sum::<f32>();
                    cell.draw(canvas, vec2(middle + along * 0.5, y), width);
                }
                y += 60.0;
            }
            left += width + Self::GAP;
        }
    }
}

/// What the journal needs from the maps. Both are indexed by chapter ID.
#[derive(Default)]
struct BerryFacts {
    /// How many berries the A-side has.
    totals: [usize; CHAPTERS.len()],
    /// Which sides the save has a golden berry of.
    golden: [[bool; 3]; CHAPTERS.len()],
}

/// The unlocked chapters that the journal lists, in order, with their IDs.
fn listed_chapters(
    save: &SaveData,
) -> impl Iterator<Item = (usize, &'static ChapterInfo, &AreaStats)> {
    let chapters = CHAPTERS.iter().zip(&save.areas).enumerate();
    chapters
        .map(|(id, (chapter, stats))| (id, chapter, stats))
        .take_while(|(id, ..)| *id <= save.unlocked_areas as usize)
        .filter(|(_, chapter, _)| !chapter.interlude)
}

/// Whether totals mean something. Farewell has rows of its own below them.
fn has_all_but_farewell(save: &SaveData) -> bool {
    save.unlocked_areas as usize >= MAX_AREA - 1
}

fn progress_table(art: &MenuArt, save: &SaveData, berries: &BerryFacts) -> Table {
    const SKULLS: [&str; 3] = ["journal:skullblue", "journal:skullred", "journal:skullgold"];
    let blanks = |count: usize| (0..count).map(|_| Cell::blank());
    let sides = save.unlocked_modes();
    let mut heading = vec![Cell::written(art.words("journal_progress"), 0.0, 1.0, 0.7)];
    heading.extend([20.0, 64.0, 64.0, 100.0].map(|width| Cell::blank().at_least(width)));
    heading.push(Cell::icon("journal:strawberry").at_least(150.0));
    heading.extend(
        SKULLS[..sides]
            .iter()
            .map(|s| Cell::icon(s).at_least(100.0)),
    );
    heading.push(Cell::icon("journal:time").at_least(220.0));
    let mut rows = vec![heading];

    for (id, chapter, stats) in listed_chapters(save) {
        let a_side = &stats.modes[0];
        let state = if a_side.completed && !chapter.can_full_clear {
            "journal:beat"
        } else if a_side.full_clear {
            "journal:fullclear"
        } else if a_side.completed {
            "journal:clear"
        } else {
            "journal:dot"
        };
        let mut row = vec![Cell::name(art.words(area_name(id)), 0.6), Cell::blank()];
        if chapter.can_full_clear {
            let hearts = (0..3).filter(|&side| stats.modes[side].heart_gem);
            let mut hearts: Vec<_> = hearts.map(|s| format!("journal:heartgem{s}")).collect();
            if hearts.is_empty() {
                hearts.push("journal:dot".to_owned());
            }
            let cassette = match stats.cassette {
                true => "journal:cassette",
                false => "journal:dot",
            };
            row.extend([Cell::icon(state), Cell::icon(cassette)]);
            row.push(Cell::new(Entry::Icons(hearts, -32.0)));
        } else {
            row.push(Cell::icon(state).over(3));
            row.extend(blanks(2));
        }

        let (have, total) = (stats.total_strawberries(), berries.totals[id]);
        let count = if have == 0 && total == 0 {
            "-".to_owned()
        } else if a_side.completed {
            format!("{have}/{total}")
        } else {
            have.to_string()
        };
        row.push(Cell::figure(count, 0.5));
        if id == MAX_AREA {
            row.push(Cell::figure(format_deaths(a_side.deaths), 0.5).over(sides));
            row.extend(blanks(sides - 1));
        } else {
            row.extend(AreaMode::ALL[..sides].iter().map(|&side| {
                let deaths = format_deaths(stats.modes[side as usize].deaths);
                let has_side = chapter.mode(side).is_some();
                Cell::figure(if has_side { deaths } else { "-".to_owned() }, 0.5)
            }));
        }
        row.push(Cell::time(stats.total_time_played(), 0.5));
        rows.push(row);
    }
    if rows.len() > 1 {
        let mut totals = vec![Cell::name(art.words("journal_totals"), 0.7)];
        totals.extend(blanks(4));
        totals.push(Cell::figure(save.total_strawberries.to_string(), 0.6));
        totals.push(Cell::figure(format_deaths(save.total_deaths), 0.6).over(sides));
        totals.extend(blanks(sides - 1));
        totals.push(Cell::figure(format_time(save.time), 0.6));
        rows.extend([vec![], totals, vec![]]);
    }
    Table(rows)
}

fn speedrun_table(art: &MenuArt, save: &SaveData) -> Table {
    const RUNS: [&str; 4] = [
        "journal_mode_normal",
        "journal_mode_normal_fullclear",
        "journal_mode_bside",
        "journal_mode_cside",
    ];
    // The best time of each run, or `None` if the chapter has no such run.
    let best = |chapter: &ChapterInfo, stats: &AreaStats| {
        let [a, b, c] = &stats.modes;
        let has = |side| chapter.mode(side).is_some();
        [
            Some(a.best_time),
            chapter.can_full_clear.then_some(a.best_full_clear_time),
            has(AreaMode::BSide).then_some(b.best_time),
            has(AreaMode::CSide).then_some(c.best_time),
        ]
    };
    let shown = 1 + save.unlocked_modes();
    let title = Cell::written(art.words("journal_speedruns"), 1.0, 0.7, 0.7);
    let runs = RUNS[..shown].iter();
    let runs = runs.map(|run| Cell::figure(art.words(run), 0.6).at_least(240.0));
    let mut rows = vec![std::iter::once(title).chain(runs).collect()];

    // A total needs the time of every chapter.
    let mut totals = [has_all_but_farewell(save).then_some(0); 4];
    let mut farewell = None;
    for (id, chapter, stats) in listed_chapters(save) {
        let times = best(chapter, stats);
        if id == MAX_AREA {
            farewell = times[0];
            continue;
        }
        let mut row = vec![Cell::name(art.words(area_name(id)), 0.6)];
        row.extend(times[..shown].iter().map(|time| match time {
            Some(time) => Cell::time(*time, 0.5),
            None => Cell::figure("-", 0.5),
        }));
        rows.push(row);
        for (total, time) in totals.iter_mut().zip(times) {
            let kept = total.filter(|_| time != Some(0));
            *total = kept.map(|sum| sum + time.unwrap_or(0));
        }
    }
    if totals.iter().any(Option::is_some) {
        let mut row = vec![Cell::name(art.words("journal_totals"), 0.7)];
        let sums = totals[..shown].iter().map(|sum| sum.unwrap_or(0));
        row.extend(sums.map(|sum| Cell::time(sum, 0.6)));
        rows.extend([vec![], row, vec![]]);
    }
    if let Some(time) = farewell {
        let name = Cell::name(art.words(area_name(MAX_AREA)), 0.6);
        rows.push(vec![name, Cell::blank(), Cell::time(time, 0.5)]);
        rows.push(vec![]);
    }
    if let [Some(a), Some(full), Some(b), Some(c)] = totals {
        let sum = format_time(a + full + b + c + farewell.unwrap_or(0));
        rows.push(vec![
            Cell::name(art.words("journal_grandtotal"), 0.8),
            Cell::figure(sum, 0.7).over(shown),
        ]);
    }
    Table(rows)
}

fn deaths_table(art: &MenuArt, save: &SaveData, berries: &BerryFacts) -> Table {
    const SIDES: [&str; 3] = [
        "journal_mode_normal",
        "journal_mode_bside",
        "journal_mode_cside",
    ];
    // The fewest deaths of a whole run, which a golden berry proves were none.
    let fewest = |id: usize, stats: &AreaStats, side: usize| {
        let run = &stats.modes[side];
        let is_golden = berries.golden[id][side];
        let deaths = if is_golden { 0 } else { run.best_deaths };
        run.single_run_completed.then_some(deaths)
    };
    let figure = |deaths: Option<i32>| match deaths {
        Some(deaths) => Cell::figure(format_deaths(deaths), 0.5),
        None => Cell::icon("journal:dot"),
    };
    let shown = save.unlocked_modes();
    let title = Cell::name(art.words("journal_deaths"), 0.7).at_least(300.0);
    let sides = SIDES[..shown].iter();
    let sides = sides.map(|side| Cell::figure(art.words(side), 0.6).at_least(240.0));
    let mut rows = vec![std::iter::once(title).chain(sides).collect()];

    let mut sums = [0; 3];
    let mut is_whole = [0, 1, 2].map(|side| side < shown && has_all_but_farewell(save));
    let mut farewell = None;
    for (id, chapter, stats) in listed_chapters(save) {
        let mut row = vec![Cell::name(art.words(area_name(id)), 0.6)];
        if id == MAX_AREA {
            let deaths = fewest(id, stats, 0);
            row.push(figure(deaths));
            farewell = Some((row, deaths.unwrap_or(0)));
            continue;
        }
        for (side, &mode) in AreaMode::ALL[..shown].iter().enumerate() {
            if chapter.mode(mode).is_none() {
                row.push(Cell::figure("-", 0.5));
                continue;
            }
            let deaths = fewest(id, stats, side);
            is_whole[side] &= deaths.is_some();
            sums[side] += deaths.unwrap_or(0);
            row.push(figure(deaths));
        }
        rows.push(row);
    }
    // Quirk: one side that is whole shows the sums of all, unlike for times.
    if is_whole.contains(&true) {
        let mut row = vec![Cell::name(art.words("journal_totals"), 0.7)];
        let sums = sums[..shown].iter();
        row.extend(sums.map(|&sum| Cell::figure(format_deaths(sum), 0.6)));
        rows.extend([vec![], row, vec![]]);
    }
    let mut sum = sums.iter().sum::<i32>();
    if let Some((row, deaths)) = farewell {
        rows.extend([row, vec![]]);
        sum += deaths;
    }
    if is_whole == [true; 3] {
        rows.push(vec![
            Cell::name(art.words("journal_grandtotal"), 0.7),
            Cell::figure(format_deaths(sum), 0.6).over(3),
        ]);
    }
    Table(rows)
}

struct PoemLine {
    text: String,
    /// It came with the heart of a B-side.
    is_remix: bool,
    /// How far it stands out while selected, from 0 to 1.
    hover: f32,
    /// How far it has grown while held.
    grip: f32,
}

/// The lines that came with the hearts, which the player can put in any order.
struct PoemPage {
    lines: Vec<PoemLine>,
    selected: usize,
    /// The arrow's place, in lines. It follows `selected`.
    slider: f32,
    is_holding: bool,
    /// Two lines trading places: how far along, from 0 to 1, and which.
    trade: Option<(f32, [usize; 2])>,
    wiggler: Wiggler,
}

impl PoemPage {
    fn new(art: &MenuArt, poem: &[String]) -> Self {
        let b_sides = CHAPTERS.iter().filter_map(|c| c.mode(AreaMode::BSide));
        let remixes: Vec<&str> = b_sides.filter_map(|side| side.poem_id).collect();
        let line = |id: &String| PoemLine {
            text: art.words(&format!("poem_{id}")).replace('\n', " - "),
            is_remix: remixes.iter().any(|remix| remix.eq_ignore_ascii_case(id)),
            hover: 0.0,
            grip: 0.0,
        };
        Self {
            lines: poem.iter().map(line).collect(),
            selected: 0,
            slider: 0.0,
            is_holding: false,
            trade: None,
            wiggler: Wiggler::new(0.4, 4.0),
        }
    }

    /// `poem` is the save's, in the order of `lines`.
    fn tick(&mut self, press: &Press, poem: &mut [String], sounds: &mut Vec<&'static str>) {
        if self.lines.is_empty() {
            return;
        }
        if let Some((progress, _)) = &mut self.trade {
            *progress += DELTA / 0.125;
            if *progress >= 1.0 {
                self.trade = None;
            }
        }
        let can_move = self.trade.is_none();
        if press.way[DOWN] && self.selected + 1 < self.lines.len() && can_move {
            sounds.push(match self.is_holding {
                true => "event:/ui/world_map/journal/heart_shift_down",
                false => "event:/ui/world_map/journal/heart_roll",
            });
            self.select(self.selected + 1, poem);
        } else if press.way[UP] && self.selected > 0 && can_move {
            sounds.push(match self.is_holding {
                true => "event:/ui/world_map/journal/heart_shift_up",
                false => "event:/ui/world_map/journal/heart_roll",
            });
            self.select(self.selected - 1, poem);
        } else if press.confirm {
            sounds.push("event:/ui/world_map/journal/heart_grab");
            self.is_holding = true;
            self.wiggler.start();
        } else if !press.holds_confirm && self.is_holding {
            sounds.push("event:/ui/world_map/journal/heart_release");
            self.is_holding = false;
            self.wiggler.start();
        }
        for (index, line) in self.lines.iter_mut().enumerate() {
            let is_selected = index == self.selected;
            let is_held = is_selected && self.is_holding;
            approach(&mut line.hover, flag(is_selected), DELTA * 8.0);
            approach(&mut line.grip, flag(is_held), DELTA * 8.0);
        }
        approach(&mut self.slider, self.selected as f32, DELTA * 16.0);
        self.wiggler.update();
    }

    /// Moves to another line, and takes a held one along.
    fn select(&mut self, to: usize, poem: &mut [String]) {
        if self.is_holding {
            self.lines.swap(self.selected, to);
            poem.swap(self.selected, to);
            self.trade = Some((0.0, [self.selected, to]));
        }
        self.selected = to;
    }

    /// Where a line is, in lines from the top.
    fn place(&self, index: usize) -> f32 {
        match self.trade {
            Some((progress, pair)) if pair.contains(&index) => {
                let from = (pair[0] + pair[1] - index) as f32;
                from + (index as f32 - from) * cube_in_out(progress)
            }
            _ => index as f32,
        }
    }

    /// The middle of a line. A gap follows every fourth place.
    fn line_y(place: f32) -> f32 {
        let stanza = (place as usize / 4) as f32;
        120.0 + 44.0 * (place + 0.5) + 4.0 * place + stanza * 16.0
    }

    fn draw(&self, canvas: &mut Canvas<'_>) {
        let art = canvas.art;
        let title = Ink::plain(BLACK, 0.6).justify(0.0, 0.5);
        canvas.text(art.words("journal_poem"), vec2(60.0, 60.0), title);
        for (index, line) in self.lines.iter().enumerate() {
            let left = 100.0 + cube_in_out(line.hover) * 20.0;
            let y = Self::line_y(self.place(index));
            canvas.fill(vec2(left, y - 22.0), vec2(810.0, 44.0), WHITE, 0.25);
            let heart = art.picture(match line.is_remix {
                true => "journal:heartgem1",
                false => "journal:heartgem0",
            });
            canvas.stamp(Stamp {
                scale: vec2(1.0, 1.0) * (0.6 + line.grip * 0.4),
                ..Stamp::new(heart, vec2(left + 20.0, y))
            });
            let ink = Ink::plain(BLACK, 0.7 + line.hover * 0.3).justify(0.0, 0.5);
            let ink = ink.scale(0.5 + line.grip * 0.1);
            canvas.text(&line.text, vec2(left + 60.0, y), ink);
        }
        if !self.lines.is_empty() {
            let pointer = art.picture(match self.is_holding {
                true => "journal:poemslider",
                false => "journal:poemarrow",
            });
            canvas.stamp(Stamp {
                scale: vec2(1.0, 1.0) * (1.0 + 0.25 * self.wiggler.value()),
                ..Stamp::new(pointer, vec2(50.0, Self::line_y(self.slider)))
            });
        }
    }
}

enum Writing {
    Cover(String),
    Table(Table),
    Poem(PoemPage),
}

struct Leaf {
    text: Writing,
    /// The finished front. Drawing one takes a while, so it is kept until the
    /// text changes.
    front: OnceCell<Picture>,
}

impl Leaf {
    fn new(text: Writing) -> Self {
        Self {
            text,
            front: OnceCell::new(),
        }
    }

    fn paper<'a>(&self, art: &'a MenuArt) -> &'a Picture {
        art.picture(match self.text {
            Writing::Cover(_) => "journal:cover",
            _ => "journal:page",
        })
    }

    /// The paper with its text, as one picture that can tilt and fold.
    fn front(&self, art: &MenuArt) -> &Picture {
        self.front.get_or_init(|| {
            let mut canvas = Canvas {
                art,
                image: blank(),
                time: 0.0,
            };
            canvas.stamp(Stamp {
                justify: Vec2::ZERO,
                ..Stamp::new(self.paper(art), Vec2::ZERO)
            });
            match &self.text {
                Writing::Cover(title) => {
                    let ink = Ink::plain(BLACK, 0.5).scale(2.0);
                    canvas.text(title, vec2(805.0, 400.0), ink);
                }
                Writing::Table(table) => table.draw(&mut canvas, vec2(60.0, 20.0)),
                Writing::Poem(poem) => poem.draw(&mut canvas),
            }
            Picture {
                image: canvas.image,
                pixel: SCREEN.x / CANVAS.0 as f32,
                offset: Vec2::ZERO,
                size: SCREEN,
            }
        })
    }
}

/// The records of a file, in a book. The game can also show the player's
/// statistics from Steam, but the version that this follows never has any.
struct Journal {
    drawer: Drawer,
    leaves: [Leaf; 5],
    /// The leaf on the right. While one turns, that one.
    index: usize,
    /// How far that leaf is turned, from 1, not at all, to -1.
    fold: f32,
    /// Where `fold` is going, while a leaf turns.
    turning: Option<f32>,
    /// The bright dot's place below the book, in leaves.
    dot: f32,
    /// How far the arrows beside the dots are in.
    arrows: [f32; 2],
}

impl Journal {
    fn new(art: &MenuArt, save: &SaveData, name: &str, berries: &BerryFacts) -> Self {
        let mut title = art.words("journal_of").to_owned();
        if !title.is_empty() {
            title.push('\n');
        }
        title.push_str(name);
        Self {
            drawer: Drawer::default(),
            leaves: [
                Writing::Cover(title),
                Writing::Table(progress_table(art, save, berries)),
                Writing::Table(speedrun_table(art, save)),
                Writing::Table(deaths_table(art, save, berries)),
                Writing::Poem(PoemPage::new(art, &save.poem)),
            ]
            .map(Leaf::new),
            index: 0,
            fold: 1.0,
            turning: None,
            dot: 0.0,
            arrows: [0.0; 2],
        }
    }

    /// The leaf that is on the right, or will be once the turn is over.
    fn target(&self) -> usize {
        self.index + usize::from(self.turning == Some(-1.0))
    }

    /// Returns whether to close it. Only for ticks in which it has the focus.
    fn tick(&mut self, press: &Press, poem: &mut [String], sounds: &mut Vec<&'static str>) -> bool {
        if self.turning.is_some() {
            return false;
        }
        let leaf = &mut self.leaves[self.index];
        if let Writing::Poem(page) = &mut leaf.text {
            leaf.front.take();
            page.tick(press, poem, sounds);
            if page.is_holding {
                return false;
            }
        }
        if press.way[LEFT] && self.index > 0 {
            sounds.push(match self.index {
                1 => "event:/ui/world_map/journal/page_cover_back",
                _ => "event:/ui/world_map/journal/page_main_back",
            });
            self.index -= 1;
            self.fold = -1.0;
            self.turning = Some(1.0);
        } else if press.way[RIGHT] && self.index + 1 < self.leaves.len() {
            sounds.push(match self.index {
                0 => "event:/ui/world_map/journal/page_cover_forward",
                _ => "event:/ui/world_map/journal/page_main_forward",
            });
            self.turning = Some(-1.0);
        }
        press.journal || press.cancel
    }

    fn update(&mut self) {
        self.drawer.update(0.4);
        if let Some(goal) = self.turning {
            approach(&mut self.fold, goal, DELTA * 8.0);
            if self.fold == goal {
                self.index = self.target();
                self.fold = 1.0;
                self.turning = None;
            }
        }
        let target = self.target();
        approach(&mut self.dot, target as f32, DELTA * 8.0);
        let has_more = [target > 0, target + 1 < self.leaves.len()];
        for (arrow, has_more) in self.arrows.iter_mut().zip(has_more) {
            approach(arrow, flag(has_more), DELTA * 5.0);
            *arrow *= self.drawer.progress;
        }
    }

    /// The top of the spine.
    fn corner(&self) -> Vec2 {
        let away = 1.0 - cube_in_out(self.drawer.progress);
        vec2(128.0 - SCREEN.x * away, 120.0)
    }

    /// A sheet hangs from its left edge, and turns by getting narrower.
    fn sheet<'a>(&self, picture: &'a Picture, width: f32) -> Stamp<'a> {
        let progress = self.drawer.progress;
        let tilt = match self.drawer.open {
            true => 1.0 - back_in(1.0 - progress),
            false => back_in(progress),
        };
        Stamp {
            justify: Vec2::ZERO,
            scale: vec2(width, 1.0),
            rotation: -0.025 * tilt,
            ..Stamp::new(picture, self.corner())
        }
    }

    fn draw_front(&self, canvas: &mut Canvas<'_>, index: usize, width: f32) {
        let front = self.leaves[index].front(canvas.art);
        canvas.stamp(self.sheet(front, width));
    }

    /// The backs of leaves lie in shadow.
    fn draw_back(&self, canvas: &mut Canvas<'_>, index: usize, width: f32) {
        canvas.stamp(Stamp {
            color: Color::rgb(204, 204, 204),
            ..self.sheet(self.leaves[index].paper(canvas.art), -width)
        });
    }

    fn draw(&self, canvas: &mut Canvas<'_>, save: &SaveData) {
        if self.drawer.progress <= 0.0 {
            return;
        }
        let (art, corner) = (canvas.art, self.corner());
        for (is_on, name, at) in [
            (save.cheat_mode, "file:cheatmode", vec2(80.0, 360.0)),
            (save.assist_mode, "file:assist", vec2(100.0, 370.0)),
        ] {
            if is_on {
                canvas.stamp(Stamp {
                    rotation: std::f32::consts::FRAC_PI_2,
                    ..Stamp::new(art.picture(name), corner + at)
                });
            }
        }
        let edge = art.picture("journal:edge");
        canvas.stamp(Stamp {
            position: corner + vec2(-edge.size.x, 0.0),
            ..self.sheet(edge, 1.0)
        });
        if self.index > 0 {
            self.draw_back(canvas, self.index - 1, 1.0);
        }
        if self.turning.is_some() {
            self.draw_front(canvas, self.index + 1, 1.0);
        }
        let width = cube_in_out(self.fold.abs());
        if self.fold < 0.0 {
            self.draw_back(canvas, self.index, width);
        } else {
            self.draw_front(canvas, self.index, width);
        }
        self.draw_dots(canvas);
    }

    fn draw_dots(&self, canvas: &mut Canvas<'_>) {
        let art = canvas.art;
        let dot = art.picture("gui:dot_outline");
        let half = dot.size.x * self.leaves.len() as f32 / 2.0;
        let middle = vec2(960.0, 1040.0 - 40.0 * cube_out(self.drawer.progress));
        let place = |index: f32| middle + vec2(dot.size.x * (index + 0.5) - half, 0.0);
        for index in 0..self.leaves.len() {
            canvas.stamp(Stamp {
                alpha: 0.25,
                ..Stamp::new(dot, place(index as f32))
            });
        }
        // It is five times as wide halfway between two places.
        let stretch = 1.0 - (self.dot.fract() * 2.0 - 1.0).abs();
        canvas.stamp(Stamp {
            scale: vec2(1.0 + stretch * 4.0, 1.0),
            ..Stamp::new(dot, place(self.dot))
        });
        for (way, ease) in [-1.0, 1.0].into_iter().zip(self.arrows) {
            let below = 32.0 * (1.0 - cube_out(ease));
            canvas.stamp(Stamp {
                scale: vec2(way, 1.0),
                alpha: ease,
                ..Stamp::new(
                    art.picture("gui:dotarrow_outline"),
                    middle + vec2(way * (half + 50.0), below),
                )
            });
        }
    }

    fn trace(&self, line: &mut String) {
        let _ = write!(line, "\tpage={}", self.target());
        if let Writing::Poem(page) = &self.leaves[self.index].text {
            let _ = write!(line, "\tline={}\theld={}", page.selected, page.is_holding);
        }
    }
}

impl Menu {
    /// Fills the journal for the chosen file. It stays out of sight for now.
    fn write_journal(&mut self) -> Result<(), String> {
        let save = self.save();
        let mut berries = BerryFacts::default();
        for (id, _, stats) in listed_chapters(save) {
            for mode in AreaMode::ALL {
                let run = &stats.modes[mode as usize];
                // Reading a map takes a while, so skip those that change nothing.
                let may_be_golden = run.best_deaths > 0 && !run.strawberries.is_empty();
                if mode != AreaMode::Normal && !may_be_golden {
                    continue;
                }
                let facts = SideFacts::load(&self.content, AreaKey::new(id, mode))?;
                if mode == AreaMode::Normal {
                    berries.totals[id] = facts.total();
                }
                let mut golden = facts.golden.iter();
                berries.golden[id][mode as usize] = golden.any(|id| run.strawberries.contains(id));
            }
        }
        let name = match self.art.can_write(&save.name) {
            true => &save.name,
            false => self.art.words("FILE_DEFAULT"),
        };
        self.journal = Some(Journal::new(&self.art, save, name, &berries));
        Ok(())
    }

    fn control_journal(&mut self, press: Press) {
        let journal = self.journal.as_mut().expect("this screen has it");
        let (_, save) = self.file.as_mut().expect("a file was chosen");
        let mut sounds = Vec::new();
        let is_done = journal.tick(&press, &mut save.poem, &mut sounds);
        self.actions.extend(sounds.into_iter().map(Action::Sound));
        if is_done {
            self.go(Screen::Chapters);
        }
    }
}

// ---------------------------------------------------------------------------
// Credits
// ---------------------------------------------------------------------------

/// A part of the credits. The words are the game's, which has them in its code
/// and not in its files, and in English only.
enum Credit {
    /// A name, and what they did.
    Role(&'static str, &'static str),
    /// A name, its members, and what they did.
    Team(&'static str, &'static [&'static str], &'static str),
    Thanks(&'static str, &'static [&'static str]),
    /// A title, then names under a smaller title each.
    Parts(
        &'static str,
        &'static [(&'static str, &'static [&'static str])],
    ),
    /// Pictures side by side.
    Logos(&'static [&'static str]),
}

/// Stands among the names for one that is a picture.
const SEIJI: &str = "gui:matthewseiji";
const REMIXERS: &[&str] = &[
    "Maxo",
    "Ben Prunty",
    "Christa Lee",
    "in love with a ghost",
    "2 Mello",
    "Jukio Kallio",
    "Kuraine",
    SEIJI,
];

/// What comes between the title at the top and the thanks at the end.
const CREDITS: &[Credit] = &[
    Credit::Role(
        "Maddy Thorson",
        "Director, Designer, Writer, Gameplay Coder",
    ),
    Credit::Role("Noel Berry", "Co-Creator, Programmer, Artist"),
    Credit::Role("Amora B.", "Concept Artist, High Res Artist"),
    Credit::Role("Pedro Medeiros", "Pixel Artist, UI Artist"),
    Credit::Role("Lena Raine", "Composer"),
    Credit::Team(
        "Power Up Audio",
        &[
            "Kevin Regamey",
            "Jeff Tangsoc",
            "Joey Godard",
            "Cole Verderber",
        ],
        "Sound Designers",
    ),
    Credit::Role("Gabby DaRienzo", "3D Artist"),
    Credit::Role("Sven Bergström", "3D Lighting Artist"),
    Credit::Thanks(
        "Writing Assistance",
        &[
            "Noel Berry",
            "Amora B.",
            "Greg Lobanov",
            "Lena Raine",
            "Nick Suttner",
        ],
    ),
    Credit::Thanks("Script Editor", &["Nick Suttner"]),
    Credit::Thanks(
        "Narrative Consulting",
        &[
            "Silverstring Media",
            "Claris Cyarron",
            "with Lucas JW Johnson",
            "and Tanya Kan",
        ],
    ),
    Credit::Thanks("Remixers", REMIXERS),
    Credit::Parts(
        "Musical Performances",
        &[
            ("Violin, Viola", &["Michaela Nachtigall"]),
            ("Cello", &["SungHa Hong"]),
            ("Drums", &["Doug Perry"]),
        ],
    ),
    Credit::Thanks("Operations Manager", &["Heidy Motta"]),
    Credit::Thanks("Porting", &["Sickhead Games, LLC", "Ethan Lee"]),
    Credit::Parts(
        "Localization",
        &[
            (
                "French, Italian, Korean, Russian,\n\
                 Simplified Chinese, Spanish,\n\
                 Brazilian Portuguese, German",
                &["EDS Wordland, Ltd."],
            ),
            (
                "Japanese",
                &[
                    "8-4, Ltd",
                    "Keiko Fukuichi",
                    "Graeme Howard",
                    "John Ricciardi",
                ],
            ),
            (
                "German, Additional Brazilian Portuguese",
                &[
                    "Shloc, Ltd.",
                    "Oli Chance",
                    "Isabel Sterner",
                    "Nadine Leonhardt",
                ],
            ),
            ("Additional Brazilian Portuguese", &["Amora B."]),
        ],
    ),
    Credit::Thanks(
        "Contributors & Playtesters",
        &[
            "Nels Anderson",
            "Liam & Graeme Berry",
            "Tamara Bruketta",
            "Allan Defensor",
            "Grayson Evans",
            "Jada Gibbs",
            "Em Halberstadt",
            "Justin Jaffray",
            "Chevy Ray Johnston",
            "Will Lacerda",
            "Myriame Lachapelle",
            "Greg Lobanov",
            "Rafinha Martinelli",
            "Shane Neville",
            "Kyle Pulver",
            "Murphy Pyan",
            "Garret Randell",
            "Kevin Regamey",
            "Atlas Regaudie",
            "Stefano Strapazzon",
            "Nick Suttner",
            "Ryan Thorson",
            "Greg Wohlwend",
            "Justin Yngelmo",
            "baldjared",
            "zep",
            "DevilSquirrel",
            "Covert_Muffin",
            "buhbai",
            "Chaikitty",
            "Msushi",
            "TGH",
        ],
    ),
    Credit::Thanks(
        "Community",
        &[
            "Speedrunners & Tool Assisted Speedrunners",
            "Everest Modding Community",
            "The Celeste Discord",
        ],
    ),
    Credit::Thanks(
        "Special Thanks",
        &[
            "Fe Angelo",
            "Bruce Berry & Marilyn Firth",
            "Josephine Baird",
            "Liliane Carpinski",
            "Yvonne Hanson",
            "Katherine Elaine Jones",
            "Clint 'halfcoordinated' Lexa",
            "Greg Lobanov",
            "Gabi 'Platy' Madureira",
            "Rodrigo Monteiro",
            "Fernando Piovesan",
            "Paulo Szyszko Pita",
            "Zoe Si",
            "Julie, Richard, & Ryan Thorson",
            "Davey Wreden",
        ],
    ),
    Credit::Thanks(
        "Production Kitties",
        &[
            "Jiji, Mr Satan, Peridot",
            "Azzy, Phil, Furiosa",
            "Fred, Bastion, Meredith",
            "Bobbin, Finn",
        ],
    ),
    Credit::Logos(&["misc:fmod"]),
    Credit::Logos(&["misc:monogame"]),
    Credit::Logos(&["misc:fna", "misc:xna"]),
];

/// The four pictures that the Summit credits put between the names, from the
/// Portraits atlas. Their padding below and tilt are `Credits.CreateCredits`'s.
const POLAROIDS: [(&str, f32, f32, bool); 4] = [
    ("portraits:credits/a", 64.0, -0.05, false),
    ("portraits:credits/b", 64.0, 0.05, false),
    ("portraits:credits/c", 64.0, -0.05, false),
    ("portraits:credits/d", 0.0, 0.05, true),
];

#[derive(Clone)]
pub(crate) enum RollItem {
    Text(String, Ink),
    /// A picture, its tilt, and whether the screen centres it.
    Picture {
        name: &'static str,
        rotation: f32,
        centered: bool,
    },
    /// Outlined and dimmed as names are.
    PictureName(&'static str),
    /// A row of pictures side by side.
    Row(Vec<&'static str>),
    /// Thanks to the player, in their own language. True keeps the gap that
    /// the title menu's roll has before it.
    Ending(bool),
}

/// The long sheet that the credits are on. Both the title menu and the
/// Summit's credits scroll this same roster, laid out at the requested scale.
#[derive(Clone)]
pub(crate) struct Roll {
    /// The top and height of each item, from the top of the sheet.
    items: Vec<(f32, f32, RollItem)>,
    height: f32,
    line_height: f32,
    scale: f32,
}

impl Roll {
    /// The size of most names.
    const NAME: f32 = 1.15;
    const SPACING: f32 = 64.0;

    /// `title` puts the game's title at the top, `polaroids` the four pictures
    /// of the Summit's roll, and `scale` is the scale of the whole sheet.
    pub(crate) fn new(art: &MenuArt, title: bool, polaroids: bool, scale: f32) -> Self {
        let mut roll = Self {
            items: Vec::new(),
            height: 0.0,
            line_height: art.line_height(),
            scale,
        };
        let bright = |size: f32| Ink::outlined(WHITE).justify(0.5, 0.0).scale(size * scale);
        // Only the letters are fainter, not their outline.
        let dim = |size: f32| Ink {
            alpha: 0.8,
            ..bright(size)
        };
        let subtitle = Ink::outlined(hex(0xA8A694))
            .justify(0.5, 0.0)
            .scale(0.7 * scale);

        if title {
            roll.image(art, "gui:title", 320.0, 0.0, false);
            roll.height += Self::SPACING * scale;
        }
        for (index, credit) in CREDITS.iter().enumerate() {
            // `Credits.CreateCredits` places one picture after the first six
            // roles and the next after Musical Performances.
            if polaroids {
                let photo = match index {
                    6 => Some(POLAROIDS[0]),
                    13 => Some(POLAROIDS[1]),
                    19 => Some(POLAROIDS[2]),
                    _ => None,
                };
                if let Some(photo) = photo {
                    roll.photo(art, photo);
                    roll.height += Self::SPACING * scale;
                }
            }
            match credit {
                Credit::Role(name, roles) => {
                    roll.text(name, bright(1.8));
                    roll.height += 8.0 * scale;
                    roll.text(roles, dim(1.0));
                    roll.height += 64.0 * scale;
                }
                Credit::Team(name, members, roles) => {
                    roll.text(name, bright(1.8));
                    roll.height += 8.0 * scale;
                    for member in *members {
                        roll.text(member, bright(1.4));
                    }
                    roll.text(roles, dim(1.0));
                    roll.height += 64.0 * scale;
                }
                Credit::Thanks(title, names) => {
                    roll.text(title, bright(1.4));
                    roll.height += 8.0 * scale;
                    for &name in *names {
                        if name == SEIJI {
                            // Quirk: it gets the room of a line, not its own.
                            let height = roll.line_height * Self::NAME * scale;
                            roll.add(height, RollItem::PictureName(name));
                        } else {
                            roll.text(name, dim(Self::NAME));
                        }
                    }
                }
                Credit::Parts(title, parts) => {
                    roll.text(title, bright(1.4));
                    roll.height += 8.0 * scale;
                    for (index, (heading, names)) in parts.iter().enumerate() {
                        roll.height += if index > 0 { 32.0 * scale } else { 0.0 };
                        roll.text(&heading.to_uppercase(), subtitle);
                        for name in *names {
                            roll.text(name, dim(Self::NAME));
                        }
                    }
                }
                Credit::Logos(names) => roll.logos(art, names),
            }
            roll.height += Self::SPACING * scale;
        }
        // `new Break(540f)`.
        roll.height += 540.0 * scale;
        roll.height += Self::SPACING * scale;
        if polaroids {
            roll.photo(art, POLAROIDS[3]);
            roll.height += Self::SPACING * scale;
        }
        // `new Ending(CREDITS_THANKYOU, !polaroids)`: the title menu keeps a
        // 540 gap before the thanks, the Summit's roll does not.
        let spacing = !polaroids;
        let ending_height = if spacing {
            540.0
        } else {
            roll.line_height * 1.5 * scale
        };
        roll.add(ending_height, RollItem::Ending(spacing));
        roll.height += Self::SPACING * scale;
        roll.height += 476.0;
        if polaroids {
            roll.height -= 280.0;
        }
        roll
    }

    pub(crate) fn height(&self) -> f32 {
        self.height
    }

    /// The sheet's items in order, for controls that check its layout.
    #[cfg(test)]
    pub(crate) fn outline(&self) -> Vec<String> {
        self.items
            .iter()
            .map(|(_, _, item)| match item {
                RollItem::Text(text, _) => format!("text:{text}"),
                RollItem::Picture { name, .. } => format!("picture:{name}"),
                RollItem::Row(names) => format!("row:{}", names.join(",")),
                RollItem::PictureName(name) => format!("picture-name:{name}"),
                RollItem::Ending(_) => "ending".to_owned(),
            })
            .collect()
    }

    fn add(&mut self, height: f32, item: RollItem) {
        self.items.push((self.height, height, item));
        self.height += height;
    }

    fn text(&mut self, text: &str, ink: Ink) {
        let lines = text.split('\n').count() as f32;
        let height = lines * self.line_height * ink.scale;
        self.add(height, RollItem::Text(text.to_owned(), ink));
    }

    fn image(
        &mut self,
        art: &MenuArt,
        name: &'static str,
        bottom_padding: f32,
        rotation: f32,
        centered: bool,
    ) {
        let size = art.picture(name).size;
        let height = (size.y + bottom_padding) * self.scale;
        self.add(
            height,
            RollItem::Picture {
                name,
                rotation,
                centered,
            },
        );
    }

    fn photo(
        &mut self,
        art: &MenuArt,
        (name, bottom_padding, rotation, centered): (&'static str, f32, f32, bool),
    ) {
        self.image(art, name, bottom_padding, rotation, centered);
    }

    fn logos(&mut self, art: &MenuArt, names: &[&'static str]) {
        let size = |name: &str| art.picture(name).size;
        let height = names.iter().map(|name| size(name).y).fold(0.0, f32::max);
        self.items.push((
            self.height,
            height * self.scale,
            RollItem::Row(names.to_vec()),
        ));
        self.height += height * self.scale;
    }

    /// Draws the sheet, scrolled to `scroll` from its top, with its text
    /// anchored at `position.x` by `alignment` (0 left, 1 right).
    fn draw<'a>(
        &self,
        canvas: &mut Canvas<'a>,
        english: &'a MenuArt,
        own_art: &'a MenuArt,
        position: Vec2,
        alignment: f32,
        scroll: f32,
        scale: f32,
    ) {
        let own = canvas.art;
        for (top, height, item) in &self.items {
            let y = (SCREEN.y - scroll + top).floor();
            // Leaves room for outlines, and for thanks of any height.
            if y + height < -100.0 || y > SCREEN.y + 100.0 {
                continue;
            }
            match item {
                RollItem::Text(text, ink) => {
                    canvas.art = english;
                    canvas.text(text, vec2(position.x, y), *ink);
                    canvas.art = own;
                }
                RollItem::Picture {
                    name,
                    rotation,
                    centered,
                } => {
                    let picture = own_art.picture(*name);
                    let x = if *centered {
                        960.0
                    } else {
                        position.x + picture.size.x * (0.5 - alignment) * scale
                    };
                    let at = vec2(x, y + picture.size.y * 0.5 * scale);
                    canvas.stamp(Stamp {
                        position: at,
                        scale: vec2(scale, scale),
                        rotation: *rotation,
                        ..Stamp::new(picture, at)
                    });
                }
                RollItem::Row(names) => {
                    const GAP: f32 = 32.0;
                    let size = |name: &str| own_art.picture(name).size;
                    let width = names.iter().map(|name| size(name).x + GAP).sum::<f32>() - GAP;
                    let mut left = position.x - alignment * width * scale;
                    for &name in names.iter() {
                        let picture = own_art.picture(name);
                        let at = vec2(
                            left + picture.size.x * 0.5 * scale,
                            y + height * 0.5,
                        );
                        canvas.stamp(Stamp {
                            position: at,
                            scale: vec2(scale, scale),
                            ..Stamp::new(picture, at)
                        });
                        left += (picture.size.x + GAP) * scale;
                    }
                }
                RollItem::PictureName(name) => {
                    let how = Stamp {
                        justify: vec2(alignment, 0.0),
                        scale: vec2(Roll::NAME * scale, Roll::NAME * scale),
                        ..Stamp::new(own_art.picture(*name), vec2(position.x, y))
                    };
                    for (x, y) in [(0.0, -2.0), (0.0, 2.0), (-2.0, 0.0), (2.0, 0.0)] {
                        canvas.stamp(Stamp {
                            position: how.position + vec2(x, y),
                            color: BLACK,
                            ..how
                        });
                    }
                    canvas.stamp(Stamp { alpha: 0.8, ..how });
                }
                RollItem::Ending(spacing) => {
                    let mut at = y;
                    if *spacing {
                        at += 540.0;
                    } else {
                        at += self.line_height * 1.5 * scale * 0.5;
                    }
                    // Quirk: it does not slide out with the rest.
                    canvas.art = own_art;
                    let ink = Ink::outlined(WHITE).scale(1.5 * scale);
                    canvas.text(own_art.words("CREDITS_THANKYOU"), vec2(960.0, at), ink);
                    canvas.art = own;
                }
            }
        }
    }
}

struct Credits {
    drawer: Drawer,
    /// With the letters of English, for the names.
    art: Rc<MenuArt>,
    roll: Roll,
    scroll: f32,
    /// Units a second.
    speed: f32,
    /// Seconds until it scrolls by itself again.
    delay: f32,
    /// Seconds since it reached the end.
    rest: f32,
    /// How visible the scroll bar and the dark edges are.
    bar: f32,
    vignette: f32,
}

impl Credits {
    const SPEED: f32 = 100.0;

    fn new(art: Rc<MenuArt>) -> Self {
        Self {
            drawer: Drawer {
                open: true,
                wait: 1,
                progress: 0.0,
            },
            roll: Roll::new(&art, true, false, 1.0),
            art,
            scroll: 0.0,
            speed: Self::SPEED,
            delay: 0.0,
            rest: 0.0,
            bar: 0.0,
            vignette: 0.0,
        }
    }

    /// Scrolls. Only for ticks in which it has the focus.
    fn tick(&mut self, press: &Press) {
        const FASTEST: f32 = 600.0;
        const CHANGE: f32 = 1800.0 * DELTA;
        self.scroll += self.speed * DELTA;
        if self.delay <= 0.0 {
            approach(&mut self.speed, Self::SPEED, CHANGE);
        } else {
            self.delay -= DELTA;
        }
        if press.held[DOWN] || press.held[UP] {
            self.delay = 1.0;
            let way = if press.held[DOWN] { 1.0 } else { -1.0 };
            approach(&mut self.speed, way * FASTEST, CHANGE);
        } else if self.delay > 0.0 {
            approach(&mut self.speed, 0.0, CHANGE);
        }
        let end = self.roll.height;
        if self.scroll < 0.0 || self.scroll > end {
            self.speed = 0.0;
        }
        self.scroll = self.scroll.clamp(0.0, end);
        if self.scroll >= end {
            self.rest += DELTA;
        } else {
            self.rest = 0.0;
        }
    }

    fn update(&mut self) {
        self.drawer.update(0.25);
        let is_open = self.drawer.open;
        approach(
            &mut self.bar,
            flag(is_open && self.delay > 0.0),
            DELTA * 2.0,
        );
        let pace = if is_open { 1.0 } else { 4.0 };
        approach(&mut self.vignette, flag(is_open), DELTA * pace);
    }

    fn draw<'a>(&'a self, canvas: &mut Canvas<'a>) {
        let own_art = canvas.art;
        canvas.cover(BLACK, self.vignette * 0.4);
        canvas.stamp(Stamp {
            alpha: cube_in_out(self.vignette),
            ..Stamp::new(own_art.picture("overworld:vignette"), SCREEN * 0.5)
        });
        let middle = 960.0 + 2880.0 * self.drawer.away();
        self.roll.draw(
            canvas,
            self.art.as_ref(),
            own_art,
            vec2(middle, 0.0),
            0.5,
            self.scroll,
            1.0,
        );
        const TOP: f32 = 64.0;
        const TRACK: f32 = SCREEN.y - TOP * 2.0;
        let length = TRACK * TRACK / self.roll.height;
        let y = TOP + self.scroll / self.roll.height * (TRACK - length);
        canvas.fill(vec2(1844.0, TOP), vec2(12.0, TRACK), WHITE, 0.2 * self.bar);
        canvas.fill(vec2(1844.0, y), vec2(12.0, length), WHITE, 0.5 * self.bar);
    }
}

/// A roll of the Summit's credits: no title, four pictures, and the thanks at
/// the end. The names are drawn with English letters and the thanks in the
/// player's own language, as the original's `Credits` does.
#[derive(Clone)]
pub(crate) struct SummitRoll {
    roll: Roll,
    english: Rc<MenuArt>,
    own: Rc<MenuArt>,
    scale: f32,
    scroll: f32,
    speed: f32,
    bottom_timer: f32,
}

impl SummitRoll {
    /// `art` is the game's art in the player's language. `english` is its
    /// English letters. The roll starts at the top and scrolls at 100 units a
    /// second times its 0.6 scale, with no input allowed.
    pub(crate) fn new(own: Rc<MenuArt>, english: Rc<MenuArt>) -> Self {
        let scale = 0.6;
        let roll = Roll::new(&english, false, true, scale);
        Self {
            roll,
            english,
            own,
            scale,
            scroll: 0.0,
            speed: 100.0,
            bottom_timer: 0.0,
        }
    }

    pub(crate) fn bottom_timer(&self) -> f32 {
        self.bottom_timer
    }

    /// `Credits.Update` without the input of its title menu version.
    pub(crate) fn update(&mut self, enabled: bool) {
        if !enabled {
            return;
        }
        self.scroll += self.speed * DELTA * self.scale;
        self.speed = approach_value(self.speed, 100.0, 1800.0 * DELTA);
        let end = self.roll.height();
        if self.scroll < 0.0 || self.scroll > end {
            self.speed = 0.0;
        }
        self.scroll = self.scroll.clamp(0.0, end);
        if self.scroll >= end {
            self.bottom_timer += DELTA;
        } else {
            self.bottom_timer = 0.0;
        }
    }
}

#[cfg(test)]
impl SummitRoll {
    pub(crate) fn height(&self) -> f32 {
        self.roll.height()
    }

    pub(crate) fn scale(&self) -> f32 {
        self.scale
    }

    pub(crate) fn outline(&self) -> Vec<String> {
        self.roll.outline()
    }

    pub(crate) fn thanks(&self) -> &str {
        self.own.words("CREDITS_THANKYOU")
    }

    pub(crate) fn scroll(&self) -> f32 {
        self.scroll
    }
}

fn approach_value(value: f32, target: f32, step: f32) -> f32 {
    if value > target {
        (value - step).max(target)
    } else {
        (value + step).min(target)
    }
}

/// Draws `CS07_Credits.Render`: the black fill, the centre row of the GUI
/// gradient, the scene fade, then the roll, and the final fade over all of it.
/// A pause hides the gradient and the roll, but not the fades.
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_credits_overlay(
    frame: &mut Frame,
    roll: &SummitRoll,
    fill_alpha: f32,
    fade: f32,
    end_wipe: f32,
    mirror: bool,
    paused: bool,
) {
    let own_art = roll.own.as_ref();
    let mut canvas = Canvas {
        art: own_art,
        image: blank(),
        time: 0.0,
    };
    if fill_alpha > 0.0 {
        canvas.cover(BLACK, fill_alpha);
    }
    if !paused {
        let picture = own_art.picture("gui:creditsgradient");
        let at = vec2(if mirror { 1720.0 } else { 200.0 }, -10.0);
        canvas.stamp(Stamp {
            rows: (1.0, 1.0),
            position: at,
            justify: Vec2::ZERO,
            scale: vec2(if mirror { -1.0 } else { 1.0 }, 1100.0),
            alpha: 0.6,
            ..Stamp::new(picture, at)
        });
    }
    if fade > 0.0 {
        canvas.cover(BLACK, cube_in_out(fade));
    }
    if !paused {
        let alignment = if mirror { 0.0 } else { 1.0 };
        let x = if mirror { 100.0 } else { 1820.0 };
        roll.roll.draw(
            &mut canvas,
            roll.english.as_ref(),
            own_art,
            vec2(x, 0.0),
            alignment,
            roll.scroll,
            roll.scale,
        );
    }
    if end_wipe > 0.0 {
        canvas.cover(BLACK, cube_out(end_wipe));
    }
    canvas.put(frame);
}

impl Menu {
    fn enter_credits(&mut self) -> u32 {
        // Most languages share their letters with English.
        let english = self.art.languages.select("english");
        let art = if english.font_face == self.art.language.font_face {
            Ok(self.art.clone())
        } else {
            self.art.translate(&self.content, "english").map(Rc::new)
        };
        let art = art.unwrap_or_else(|error| {
            self.actions.push(Action::Error(error));
            self.art.clone()
        });
        self.credits = Some(Credits::new(art));
        self.actions.push(Action::StartMusic);
        16
    }

    fn control_credits(&mut self, press: Press) {
        let credits = self.credits.as_mut().expect("this screen has them");
        if press.cancel || credits.rest > 3.0 {
            self.go(Screen::Main);
        } else {
            credits.tick(&press);
        }
    }

    fn leave_credits(&mut self) -> u32 {
        self.sound("event:/ui/main/whoosh_large_out");
        self.actions.push(Action::StartMusic);
        let credits = self.credits.as_mut().expect("this screen has them");
        credits.drawer.slide(false, 1);
        15
    }
}

// ---------------------------------------------------------------------------
// Options
// ---------------------------------------------------------------------------

/// How the player leaves the options.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Exit {
    Back,
    /// Straight to the game.
    Resume,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pref {
    Language,
    Rumble,
    GrabMode,
    CrouchDashMode,
    Keys,
    Pad,
    Fullscreen,
    WindowScale,
    Vsync,
    DisableFlashes,
    ScreenShake,
    Viewport,
    Music,
    Sounds,
    SpeedrunClock,
}

/// The options, on the main menu and over a paused chapter.
#[derive(Clone)]
struct OptionsScreen {
    list: List<Pref>,
    in_game: bool,
    over: Option<Overlay>,
}

/// What covers the options while the player changes one of them.
#[derive(Clone)]
enum Overlay {
    Languages(LanguageScreen),
    Bindings(BindingScreen),
    Viewport(ViewportScreen),
}

fn words(art: &MenuArt, keys: &[&str]) -> Vec<String> {
    keys.iter().map(|key| art.words(key).to_owned()).collect()
}

fn off_on(art: &MenuArt) -> Vec<String> {
    words(art, &["options_off", "options_on"])
}

impl OptionsScreen {
    fn new(art: &MenuArt, in_game: bool) -> Self {
        let mut options = Self {
            list: Self::list(art, in_game),
            in_game,
            over: None,
        };
        options.hide_useless(&art.console);
        options.list.open(None, art.line_height());
        options
    }

    /// Writes the list again in a new language.
    fn relabel(&mut self, art: &MenuArt) {
        let (selected, y) = (self.list.selected, self.list.y);
        self.list = Self::list(art, self.in_game);
        (self.list.selected, self.list.y) = (selected, y);
        self.hide_useless(&art.console);
    }

    fn list(art: &MenuArt, in_game: bool) -> List<Pref> {
        let settings = art.console.settings.borrow();
        let mut list = List::new();
        list.add(art.words("options_title"), Look::Title, None);
        if !in_game && art.languages.ordered().len() > 1 {
            list.heading("");
            let label = art.words("options_language");
            list.add(label, Look::Language, Some(Pref::Language));
        }
        let choice = |list: &mut List<Pref>, key, values, index, pref| {
            list.add(art.words(key), Look::choice(values, index), Some(pref));
        };
        let button = |list: &mut List<Pref>, key, pref| {
            list.add(art.words(key), Look::BUTTON, Some(pref));
        };
        let strengths = [
            "OPTIONS_RUMBLE_OFF",
            "OPTIONS_RUMBLE_HALF",
            "OPTIONS_RUMBLE_ON",
        ];
        let volumes = || (0..=10).map(|volume: i32| volume.to_string()).collect();
        let scales = WINDOW_SCALES.map(|scale| format!("{scale}x")).collect();

        // Each index below is the value's place in its enum's `ALL`, which
        // `change` relies on too.
        list.heading(art.words("options_controls"));
        let rumble = settings.rumble as usize;
        let values = words(art, &strengths);
        choice(&mut list, "options_rumble_PC", values, rumble, Pref::Rumble);
        let grab_modes = [
            "OPTIONS_BUTTON_HOLD",
            "OPTIONS_BUTTON_INVERT",
            "OPTIONS_BUTTON_TOGGLE",
        ];
        choice(
            &mut list,
            "OPTIONS_GRAB_MODE",
            words(art, &grab_modes),
            settings.grab_mode as usize,
            Pref::GrabMode,
        );
        choice(
            &mut list,
            "OPTIONS_CROUCH_DASH_MODE",
            words(art, &["OPTIONS_BUTTON_PRESS", "OPTIONS_BUTTON_HOLD"]),
            settings.crouch_dash_mode as usize,
            Pref::CrouchDashMode,
        );
        button(&mut list, "options_keyconfig", Pref::Keys);
        button(&mut list, "options_btnconfig", Pref::Pad);

        list.heading(art.words("options_video"));
        for (key, is_on, pref) in [
            ("options_fullscreen", settings.fullscreen, Pref::Fullscreen),
            ("options_vsync", settings.vsync, Pref::Vsync),
            (
                "OPTIONS_DISABLE_FLASH",
                settings.disable_flashes,
                Pref::DisableFlashes,
            ),
        ] {
            choice(&mut list, key, off_on(art), usize::from(is_on), pref);
            if pref == Pref::Fullscreen {
                let scale = (settings.window_scale - WINDOW_SCALES.start()) as usize;
                let label = art.words("options_window");
                let look = Look::choice(Vec::clone(&scales), scale);
                list.add(label, look, Some(Pref::WindowScale));
            }
        }
        choice(
            &mut list,
            "OPTIONS_DISABLE_SHAKE",
            words(art, &strengths),
            settings.screen_shake as usize,
            Pref::ScreenShake,
        );
        button(&mut list, "OPTIONS_VIEWPORT_PC", Pref::Viewport);

        list.heading(art.words("options_audio"));
        let music = settings.music_volume as usize;
        choice(&mut list, "options_music", volumes(), music, Pref::Music);
        let sounds = settings.sfx_volume as usize;
        choice(&mut list, "options_sounds", volumes(), sounds, Pref::Sounds);

        list.heading(art.words("options_gameplay"));
        let clocks = [
            "OPTIONS_OFF",
            "OPTIONS_SPEEDRUN_CHAPTER",
            "OPTIONS_SPEEDRUN_FILE",
        ];
        choice(
            &mut list,
            "options_speedrun",
            words(art, &clocks),
            settings.speedrun_clock as usize,
            Pref::SpeedrunClock,
        );
        list
    }

    /// Hides the options that would do nothing as things are.
    fn hide_useless(&mut self, console: &Console) {
        let settings = console.settings.borrow();
        for row in &mut self.list.rows {
            row.hidden = match row.id {
                Some(Pref::CrouchDashMode) => !settings.offers_crouch_dash_mode(),
                Some(Pref::WindowScale) => settings.fullscreen,
                Some(Pref::Viewport) => !settings.fullscreen,
                _ => false,
            };
        }
    }

    /// Hands a new value to the settings, and says what it affects.
    fn change(pref: Pref, to: usize, settings: &mut Settings) -> Change {
        let is_on = to == 1;
        match pref {
            Pref::Rumble => {
                settings.rumble = Rumble::ALL[to];
                return Change::Rumble;
            }
            Pref::Fullscreen => {
                settings.fullscreen = is_on;
                return Change::Screen;
            }
            Pref::WindowScale => {
                settings.window_scale = WINDOW_SCALES.start() + to as i32;
                return Change::Screen;
            }
            Pref::Vsync => {
                settings.vsync = is_on;
                return Change::Vsync;
            }
            Pref::Music => {
                settings.music_volume = to as i32;
                return Change::Volume;
            }
            Pref::Sounds => {
                settings.sfx_volume = to as i32;
                return Change::Volume;
            }
            Pref::GrabMode => settings.grab_mode = GrabMode::ALL[to],
            Pref::CrouchDashMode => settings.crouch_dash_mode = CrouchDashMode::ALL[to],
            Pref::DisableFlashes => settings.disable_flashes = is_on,
            Pref::ScreenShake => settings.screen_shake = ScreenShake::ALL[to],
            Pref::SpeedrunClock => settings.speedrun_clock = SpeedrunClock::ALL[to],
            Pref::Language | Pref::Keys | Pref::Pad | Pref::Viewport => {
                unreachable!("buttons have no value")
            }
        }
        Change::Play
    }

    fn tick(
        &mut self,
        press: &Press,
        art: &MenuArt,
        sounds: &mut Vec<&'static str>,
    ) -> Option<Exit> {
        let mut exit = None;
        let mut event = None;
        if let Some(over) = &mut self.over {
            let is_open = match over {
                Overlay::Languages(screen) => screen.tick(press, art, sounds),
                Overlay::Bindings(screen) => screen.tick(press, art, sounds),
                Overlay::Viewport(screen) => screen.tick(press, &art.console),
            };
            if !is_open {
                self.over = None;
            }
        } else {
            event = self.list.control(press, sounds);
            if press.confirm {
                // Nothing leaves on the same press.
            } else if press.cancel || self.in_game && press.escape {
                exit = Some(Exit::Back);
            } else if press.pause {
                exit = Some(Exit::Resume);
            }
        }
        match event {
            Some(Event::Change { id, to, .. }) => {
                let change = Self::change(id, to, &mut art.console.settings.borrow_mut());
                art.console.push(change);
            }
            Some(Event::Press(pref)) => {
                self.over = match pref {
                    Pref::Language => Some(Overlay::Languages(LanguageScreen::new(art))),
                    Pref::Keys => Some(Overlay::Bindings(BindingScreen::new(art, false))),
                    Pref::Pad => Some(Overlay::Bindings(BindingScreen::new(art, true))),
                    Pref::Viewport => Some(Overlay::Viewport(ViewportScreen::new(&art.console))),
                    _ => None,
                };
            }
            Some(Event::Clear(_)) | None => {}
        }
        self.hide_useless(&art.console);
        self.list.update(art.line_height());
        exit
    }

    fn hides_hints(&self) -> bool {
        matches!(self.over, Some(Overlay::Viewport(_)))
    }

    fn is_pad_config(&self) -> bool {
        matches!(&self.over, Some(Overlay::Bindings(screen)) if screen.of_pad)
    }

    /// Draws everything `shift` to the right.
    fn draw(&self, canvas: &mut Canvas<'_>, shift: f32) {
        if !self.hides_hints() {
            let x = SCREEN.x / 2.0 + shift;
            self.list.draw(canvas, x, 1.0, self.over.is_none());
        }
        match &self.over {
            Some(Overlay::Languages(screen)) => screen.draw(canvas),
            Some(Overlay::Bindings(screen)) => screen.draw(canvas),
            Some(Overlay::Viewport(screen)) => screen.draw(canvas, self.in_game),
            None => {}
        }
    }

    fn trace(&self, line: &mut String) {
        line.push('\t');
        self.list.trace(line);
        match &self.over {
            Some(Overlay::Languages(screen)) => {
                line.push('\t');
                screen.list.trace(line);
            }
            Some(Overlay::Bindings(screen)) => {
                line.push('\t');
                screen.list.trace(line);
                line.push_str(if screen.is_asking { "\tasking" } else { "" });
            }
            Some(Overlay::Viewport(screen)) => {
                let _ = write!(line, "\tpadding={}", screen.padding as i32);
            }
            None => {}
        }
    }
}

// -- Language --

#[derive(Clone)]
struct LanguageScreen {
    /// Each stands for its place in [`Languages::ordered`].
    list: List<usize>,
    is_open: bool,
    alpha: f32,
}

impl LanguageScreen {
    fn new(art: &MenuArt) -> Self {
        let mut list = List::new();
        let mut current = 0;
        for (index, language) in art.languages.ordered().iter().enumerate() {
            let name = language_icon(language);
            list.add("", Look::Icon { name, ease: 0.0 }, Some(index))
                .sound = None;
            if language.id == art.language.id {
                current = index;
            }
        }
        list.open(Some(current), art.line_height());
        Self {
            list,
            is_open: true,
            alpha: 0.0,
        }
    }

    /// Returns whether it is still there.
    fn tick(&mut self, press: &Press, art: &MenuArt, sounds: &mut Vec<&'static str>) -> bool {
        if self.is_open && self.alpha > 0.0 {
            if let Some(Event::Press(index)) = self.list.control(press, sounds) {
                self.is_open = false;
                let id = &art.languages.ordered()[index].id;
                if *id != art.language.id {
                    // The menu, which has the content, changes over to it.
                    art.console.settings.borrow_mut().language.clone_from(id);
                }
            } else if press.cancel || press.escape || press.pause {
                self.is_open = false;
            }
        }
        self.list.update(art.line_height());
        approach(&mut self.alpha, flag(self.is_open), DELTA * 8.0);
        self.is_open || self.alpha > 0.0
    }

    fn draw(&self, canvas: &mut Canvas<'_>) {
        canvas.cover(BLACK, cube_out(self.alpha));
        self.list
            .draw(canvas, SCREEN.x / 2.0, self.alpha, self.is_open);
    }
}

// -- Bindings --

#[derive(Clone, Copy)]
enum Bind {
    Action(settings::Action),
    Reset,
}

/// Which keys, or which buttons of the controller, do what.
#[derive(Clone)]
struct BindingScreen {
    of_pad: bool,
    list: List<Bind>,
    is_closing: bool,
    alpha: f32,
    /// Whether it waits for an input to add to `action`.
    is_asking: bool,
    /// How far in the question is, which outlasts it.
    ask_ease: f32,
    action: settings::Action,
    /// What the question calls that action.
    name: String,
    /// Seconds until it gives up waiting.
    timeout: f32,
    /// Seconds until the list takes input again. Without a pause, the key that
    /// was just added would also act on the list.
    delay: f32,
    /// How long the player has held "reset", while they do.
    reset: Option<f32>,
}

impl BindingScreen {
    const RESET_HOLD: f32 = 1.5;

    fn new(art: &MenuArt, of_pad: bool) -> Self {
        use settings::Action::*;
        const PLAY: [(&str, settings::Action); 8] = [
            ("KEY_CONFIG_LEFT", Left),
            ("KEY_CONFIG_RIGHT", Right),
            ("KEY_CONFIG_UP", Up),
            ("KEY_CONFIG_DOWN", Down),
            ("KEY_CONFIG_JUMP", Jump),
            ("KEY_CONFIG_DASH", Dash),
            ("KEY_CONFIG_GRAB", Grab),
            ("KEY_CONFIG_TALK", Talk),
        ];
        const MENUS: [(&str, settings::Action); 8] = [
            ("KEY_CONFIG_LEFT", MenuLeft),
            ("KEY_CONFIG_RIGHT", MenuRight),
            ("KEY_CONFIG_UP", MenuUp),
            ("KEY_CONFIG_DOWN", MenuDown),
            ("KEY_CONFIG_CONFIRM", Confirm),
            ("KEY_CONFIG_CANCEL", Cancel),
            ("KEY_CONFIG_JOURNAL", Journal),
            ("KEY_CONFIG_PAUSE", Pause),
        ];
        const ADVANCED: [(&str, settings::Action); 2] = [
            ("KEY_CONFIG_QUICKRESTART", QuickRestart),
            ("KEY_CONFIG_DEMO", DemoDash),
        ];
        const MOVE_ONLY: [(&str, settings::Action); 4] = [
            ("KEY_CONFIG_LEFT", LeftMoveOnly),
            ("KEY_CONFIG_RIGHT", RightMoveOnly),
            ("KEY_CONFIG_UP", UpMoveOnly),
            ("KEY_CONFIG_DOWN", DownMoveOnly),
        ];
        const DASH_ONLY: [(&str, settings::Action); 4] = [
            ("KEY_CONFIG_LEFT", LeftDashOnly),
            ("KEY_CONFIG_RIGHT", RightDashOnly),
            ("KEY_CONFIG_UP", UpDashOnly),
            ("KEY_CONFIG_DOWN", DownDashOnly),
        ];
        let mut list = List::new();
        let title = match of_pad {
            true => "BTN_CONFIG_TITLE",
            false => "KEY_CONFIG_TITLE",
        };
        list.add(art.words(title), Look::Title, None);
        let guide = Look::Guide { of_pad, ease: 0.0 };
        list.add(art.words("BTN_CONFIG_INFO"), guide, None);
        let add = |list: &mut List<Bind>, rows: &[(&str, settings::Action)]| {
            for &(key, action) in rows {
                let look = Look::Binding { action, of_pad };
                list.add(art.words(key), look, Some(Bind::Action(action)));
            }
        };
        list.heading(art.words("KEY_CONFIG_GAMEPLAY"));
        add(&mut list, &PLAY);
        list.heading(art.words("KEY_CONFIG_MENUS"));
        let notice = art.words("KEY_CONFIG_MENU_NOTICE");
        list.add(notice, Look::Heading { gap: false }, None);
        add(&mut list, &MENUS);
        list.heading("");
        let reset = Look::Button { centered: true };
        list.add(art.words("KEY_CONFIG_RESET"), reset, Some(Bind::Reset))
            .sound = Some("event:/ui/main/button_lowkey");
        list.heading(art.words("KEY_CONFIG_ADVANCED"));
        add(&mut list, &ADVANCED);
        list.heading(art.words("KEY_CONFIG_MOVE_ONLY"));
        add(&mut list, &MOVE_ONLY);
        list.heading(art.words("KEY_CONFIG_DASH_ONLY"));
        add(&mut list, &DASH_ONLY);
        list.min_width = 600.0;
        list.open(None, art.line_height());
        Self {
            of_pad,
            list,
            is_closing: false,
            alpha: 0.0,
            is_asking: false,
            ask_ease: 0.0,
            action: Left,
            name: String::new(),
            timeout: 0.0,
            delay: 0.0,
            reset: None,
        }
    }

    /// Returns whether it is still there.
    fn tick(&mut self, press: &Press, art: &MenuArt, sounds: &mut Vec<&'static str>) -> bool {
        let console = &*art.console;
        if let Some(held) = &mut self.reset {
            *held += DELTA;
            if *held > Self::RESET_HOLD {
                self.reset = None;
                self.reset_all(console);
                console.push(Change::Bindings);
                sounds.push("event:/ui/main/button_select");
            } else if *held > 0.3 && !press.holds_confirm {
                self.reset = None;
                sounds.push("event:/ui/main/button_invalid");
            }
            return true;
        }
        let (has_pad, uses_pad) = {
            let devices = console.devices.borrow();
            (devices.pad.is_some(), devices.uses_pad)
        };
        let can_change = !self.is_closing && !self.is_asking;
        if can_change && self.delay <= 0.0 && (has_pad || !self.of_pad) {
            match self.list.control(press, sounds) {
                Some(Event::Press(Bind::Reset)) => self.reset = Some(0.0),
                // A controller that is lying around cannot answer.
                Some(Event::Press(Bind::Action(action))) if uses_pad || !self.of_pad => {
                    self.action = action;
                    self.name
                        .clone_from(&self.list.rows[self.list.selected].text);
                    self.is_asking = true;
                    self.timeout = 5.0;
                }
                Some(Event::Clear(Bind::Action(action))) => {
                    let mut settings = console.settings.borrow_mut();
                    let is_cleared = match self.of_pad {
                        true => settings.clear::<PadButton>(action),
                        false => settings.clear::<Key>(action),
                    };
                    if is_cleared {
                        console.push(Change::Bindings);
                    } else {
                        sounds.push("event:/ui/main/button_invalid");
                    }
                }
                _ => {}
            }
        }
        if can_change && !press.confirm && (press.cancel || press.escape) {
            self.is_closing = true;
        }
        self.list.update(art.line_height());

        if !self.is_asking {
            self.delay -= DELTA;
        }
        approach(&mut self.ask_ease, flag(self.is_asking), DELTA * 4.0);
        if self.is_asking && self.ask_ease >= 0.25 {
            let is_lost = self.of_pad && !uses_pad;
            if press.escape || self.timeout <= 0.0 || is_lost {
                self.is_asking = false;
            } else if let Some(is_added) = self.add(press, console) {
                self.is_asking = false;
                self.delay = 0.25;
                // Even in vain, it can push out the oldest binding.
                console.push(Change::Bindings);
                if !is_added {
                    sounds.push("event:/ui/main/button_invalid");
                }
            }
            self.timeout -= DELTA;
        }
        approach(&mut self.alpha, flag(!self.is_closing), DELTA * 8.0);
        !self.is_closing || self.alpha > 0.0
    }

    /// Binds what was pressed, if anything. Returns whether that worked.
    fn add(&self, press: &Press, console: &Console) -> Option<bool> {
        let mut settings = console.settings.borrow_mut();
        match self.of_pad {
            true => press.button.map(|input| settings.remap(self.action, input)),
            false => press.key.map(|input| settings.remap(self.action, input)),
        }
    }

    fn reset_all(&self, console: &Console) {
        let mut settings = console.settings.borrow_mut();
        if self.of_pad {
            settings.reset_buttons();
        } else {
            // The runtime reads keys by their place, so none are translated.
            settings.reset_keys(settings::Host {
                display: (0, 0),
                translate: &|key| key,
            });
        }
    }

    fn draw(&self, canvas: &mut Canvas<'_>) {
        let art = canvas.art;
        let center = SCREEN * 0.5;
        canvas.cover(BLACK, cube_out(self.alpha));
        if self.of_pad && canvas.art.console.devices.borrow().pad.is_none() {
            let ink = Ink::plain(WHITE, cube_out(self.alpha));
            canvas.text(art.words("BTN_CONFIG_NOCONTROLLER"), center, ink);
            return;
        }
        let has_focus = !self.is_closing && !self.is_asking;
        self.list.draw(canvas, center.x, self.alpha, has_focus);
        if self.ask_ease > 0.0 {
            canvas.cover(BLACK, 0.95 * cube_in_out(self.ask_ease));
            let question = match self.of_pad {
                true => "BTN_CONFIG_CHANGING",
                false => "KEY_CONFIG_CHANGING",
            };
            let alpha = cube_in(self.ask_ease);
            let ink = Ink::plain(Color::LIGHT_GRAY, alpha)
                .justify(0.5, 1.0)
                .scale(0.7);
            canvas.text(art.words(question), center + vec2(0.0, -8.0), ink);
            let ink = Ink::plain(WHITE, alpha).justify(0.5, 0.0).scale(2.0);
            canvas.text(&self.name, center + vec2(0.0, 8.0), ink);
        }
        if let Some(held) = self.reset {
            const BAR: Vec2 = vec2(480.0, 20.0);
            let ease = cube_in_out((held / 0.2).min(1.0));
            let filled = sine_out((held / Self::RESET_HOLD).min(1.0));
            canvas.cover(BLACK, 0.95 * ease);
            let corner = center + BAR * -0.5;
            canvas.fill(corner, BAR, WHITE, 0.25 * ease);
            canvas.fill(corner, vec2(BAR.x * filled, BAR.y), WHITE, ease);
        }
    }
}

// -- Viewport --

/// Sets the border for screens that crop the picture. The settings change as
/// the player goes, so that the host can show it.
#[derive(Clone)]
struct ViewportScreen {
    padding: f32,
    /// The border to go back to.
    old: i32,
    /// Seconds until it takes input.
    delay: f32,
    is_closing: bool,
    alpha: f32,
    /// Opacity of the arrows, dim at either end.
    arrows: [f32; 2],
}

impl ViewportScreen {
    const MOST: f32 = 128.0;

    fn new(console: &Console) -> Self {
        let old = console.settings.borrow().viewport_padding;
        Self {
            padding: old as f32,
            old,
            delay: 0.25,
            is_closing: false,
            alpha: 0.0,
            arrows: [1.0; 2],
        }
    }

    /// Returns whether it is still there.
    fn tick(&mut self, press: &Press, console: &Console) -> bool {
        if !self.is_closing {
            // Right makes the picture larger.
            self.padding -= press.lean * 48.0 * DELTA;
            self.padding = self.padding.clamp(0.0, Self::MOST);
            self.delay -= DELTA;
            if self.delay < 0.0 {
                let is_cancelled = press.cancel || press.escape;
                if is_cancelled {
                    self.padding = self.old as f32;
                }
                self.is_closing = is_cancelled || press.confirm;
            }
            let mut settings = console.settings.borrow_mut();
            settings.set_viewport_once |= self.is_closing;
            if settings.viewport_padding != self.padding as i32 {
                settings.viewport_padding = self.padding as i32;
                console.push(Change::Padding);
            }
        }
        let can_move = [self.padding < Self::MOST, self.padding > 0.0];
        for (arrow, can_move) in self.arrows.iter_mut().zip(can_move) {
            approach(arrow, if can_move { 1.0 } else { 0.25 }, DELTA * 4.0);
        }
        approach(&mut self.alpha, flag(!self.is_closing), DELTA * 4.0);
        !self.is_closing || self.alpha > 0.0
    }

    fn draw(&self, canvas: &mut Canvas<'_>, in_game: bool) {
        const EDGE: f32 = 16.0;
        const CORNER: f32 = 128.0;
        let art = canvas.art;
        let alpha = sine_in_out(self.alpha);
        if !in_game {
            canvas.cover(BLACK, 0.75 * alpha);
        }
        let inner = SCREEN.y - EDGE * 2.0;
        for (x, y, width, height) in [
            (0.0, 0.0, SCREEN.x, EDGE),
            (0.0, EDGE, EDGE, inner),
            (SCREEN.x - EDGE, EDGE, EDGE, inner),
            (0.0, SCREEN.y - EDGE, SCREEN.x, EDGE),
        ] {
            canvas.fill(vec2(x, y), vec2(width, height), WHITE, alpha);
        }
        // A line from each corner towards the middle.
        let dot = Picture::whole(Image {
            width: 1,
            height: 1,
            rgba: vec![255; 4],
        });
        for (x, y) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
            let corner =
                SCREEN * 0.5 + vec2(x * (SCREEN.x / 2.0 - 8.0), y * (SCREEN.y / 2.0 - 8.0));
            canvas.stamp(Stamp {
                justify: vec2(0.0, 0.5),
                scale: vec2(CORNER, EDGE),
                rotation: f32::atan2(-y, -x),
                alpha,
                ..Stamp::new(&dot, corner)
            });
        }

        let center = SCREEN * 0.5;
        let title = Ink::plain(WHITE, alpha).scale(1.2);
        let above = center + vec2(0.0, -60.0);
        canvas.text(art.words("OPTIONS_VIEWPORT_PC"), above, title);
        let confirm = settings::Action::Confirm;
        let below = center + vec2(0.0, 60.0);
        let width = canvas.hint_width("ui_confirm", confirm) * 0.8;
        let right = below + vec2(width / 2.0, 0.0);
        canvas.hint("ui_confirm", confirm, right, 0.8, alpha);
        let away = width * 0.6 + 88.0 + (canvas.time * 2.0).sin() * 16.0;
        for (side, name, arrow) in [
            (-1.0, "gui:adjustarrowleft", self.arrows[0]),
            (1.0, "gui:adjustarrowright", self.arrows[1]),
        ] {
            canvas.stamp(Stamp {
                alpha: alpha * arrow,
                ..Stamp::new(art.picture(name), below + vec2(side * away, 4.0))
            });
        }
    }
}

// ---------------------------------------------------------------------------
// Pause
// ---------------------------------------------------------------------------

/// What the chapter allows while paused.
#[derive(Clone, Copy, Debug)]
pub struct PauseRules {
    /// False while the player is dead, frozen or done, or the room forbids it.
    pub can_retry: bool,
    pub can_save_and_quit: bool,
    /// A cutscene that can be skipped replaces "retry".
    pub in_cutscene: bool,
}

/// What a row of the pause menu does.
#[derive(Clone)]
enum Choice {
    /// At once.
    Do(PauseAction),
    /// After a fade to black.
    Leave(PauseAction),
    AskRestart,
    AskReturn,
    /// From a question to the menu.
    Back,
    /// Assists or variants, whichever the file has.
    Modes,
    Options,
    /// Changes one of [`Assists`].
    Speed,
    Dashes,
    Switch(Switch),
}

/// One of the assists or variants that are on or off.
type Switch = fn(&mut Assists) -> &mut bool;

/// The variants that assist mode does not have, in order.
const VARIANTS: [(&str, Switch); 8] = [
    ("MENU_VARIANT_MIRROR", |assists| &mut assists.mirror_mode),
    ("MENU_VARIANT_360DASHING", |assists| {
        &mut assists.three_sixty_dashing
    }),
    ("MENU_VARIANT_INVISMOTION", |assists| {
        &mut assists.invisible_motion
    }),
    ("MENU_VARIANT_NOGRABBING", |assists| {
        &mut assists.no_grabbing
    }),
    ("MENU_VARIANT_LOWFRICTION", |assists| {
        &mut assists.low_friction
    }),
    ("MENU_VARIANT_SUPERDASHING", |assists| {
        &mut assists.super_dashing
    }),
    ("MENU_VARIANT_HICCUPS", |assists| &mut assists.hiccups),
    ("MENU_VARIANT_PLAYASBADELINE", |assists| {
        &mut assists.play_as_badeline
    }),
];

/// What the pause menu shows.
#[derive(Clone)]
enum Page {
    Main,
    Question {
        /// Whether it is about returning to the map.
        returns: bool,
    },
    Modes,
    Options(OptionsScreen),
}

/// Which of the two modes with extra options the file is in.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Assist,
    Variant,
}

/// The slowest speed on offer, in tenths, which is the first in the list.
const SLOWEST: i32 = 5;

/// The menu over a paused chapter. Make one when pause is pressed; drop it on
/// [`PauseAction::Resume`]. Tick it instead of the chapter.
#[derive(Clone)]
pub struct PauseMenu {
    art: Rc<MenuArt>,
    rules: PauseRules,
    can_return: bool,
    mode: Option<Mode>,
    assists: Assists,
    /// The Prologue has no dashes to add to.
    can_dash: bool,
    /// The photo that the question about returning shows.
    photo: Option<(AreaKey, Option<&'static str>)>,
    page: Page,
    /// The rows of every page but the options, which have their own.
    list: List<Choice>,
    /// The row of the main page to go back to.
    came_from: usize,
    keys: Keys,
    shade: f32,
    clock: u32,
    /// The chapter, whose wipe closes the screen.
    area: usize,
    kind: PauseKind,
    leaving: Option<Leaving>,
}

/// What the main page offers.
#[derive(Clone, Copy, PartialEq)]
enum PauseKind {
    Level,
    /// The Summit credits' pause: no header and only Resume, Skip Cutscene
    /// and Options.
    Credits,
    /// That of the words before a chapter: no header and only Continue, Skip
    /// and Quit.
    Words,
}

/// The way out of the level, over the menu.
#[derive(Clone)]
struct Leaving {
    /// How far it is.
    wipe: crate::sides::Wipe,
    /// The chapter's own shape, which closes at the same pace.
    shape: LevelWipe,
    /// Comes in over all of it on the way to the map.
    snow: Option<Snowfall>,
    then: PauseAction,
}

impl Leaving {
    fn new(area: usize, then: PauseAction) -> Self {
        let mut shape = LevelWipe::default();
        shape.close(area);
        let snow = crate::sides::Snow {
            alpha: 0.0,
            ..crate::sides::Snow::CALM
        };
        let mut leaving = Self {
            wipe: crate::sides::Wipe::new(false, Wipe::LENGTH),
            shape,
            snow: (then != PauseAction::RestartChapter)
                .then(|| Snowfall::new(snow, crate::runtime::Random::new(2))),
            then,
        };
        // Screen wipes get their first update on the tick that creates them.
        leaving.update();
        leaving
    }

    /// Returns whether the screen has been covered.
    fn update(&mut self) -> bool {
        let is_over = self.wipe.update();
        self.shape.update();
        if let Some(snow) = &mut self.snow {
            snow.update(crate::sides::Snow {
                alpha: self.wipe.progress,
                ..crate::sides::Snow::CALM
            });
        }
        is_over
    }
}

impl PauseMenu {
    /// `save` must have a running session. The host plays the pause sound,
    /// because what it is depends on the level.
    pub fn new(art: Rc<MenuArt>, save: &SaveData, rules: PauseRules) -> Self {
        // The press of pause that opened this must not close it again.
        art.console.forget_presses();
        let session = save.session();
        let area = session.area;
        let known = CHAPTERS[area.id].mode(area.mode);
        let found = save.checkpoints(area);
        let furthest = known
            .map_or(&[][..], |side| side.checkpoints)
            .iter()
            .rfind(|info| session.level_flags.contains(info.level) && found.contains(&info.level))
            .map(|info| info.level);
        let mode = match (save.assist_mode, save.variant_mode) {
            // Nobody would copy the changes to the chapter.
            _ if !art.console.has_host => None,
            (true, _) => Some(Mode::Assist),
            (_, true) => Some(Mode::Variant),
            _ => None,
        };
        let mut menu = Self {
            photo: art.photo(area, furthest).map(|_| (area, furthest)),
            art,
            rules,
            can_return: has_finished(save, AreaKey::new(0, AreaMode::Normal)),
            mode,
            assists: save.assists,
            can_dash: area.id != 0,
            page: Page::Main,
            list: List::new(),
            came_from: 0,
            keys: Keys::default(),
            shade: 0.0,
            clock: 0,
            area: area.id,
            kind: PauseKind::Level,
            leaving: None,
        };
        menu.open_main(None);
        menu
    }

    /// The pause that the Summit's credits offer (`Level.Pause(0, minimal:
    /// true)`): no header, and only Resume, Skip Cutscene and Options.
    /// `save` must have a running session.
    pub fn new_minimal(art: Rc<MenuArt>, save: &SaveData) -> Self {
        let mut menu = Self::new(
            art,
            save,
            PauseRules {
                can_retry: false,
                can_save_and_quit: false,
                in_cutscene: true,
            },
        );
        menu.kind = PauseKind::Credits;
        menu.open_main(None);
        menu
    }

    /// The pause of the words before a chapter.
    pub(crate) fn new_words(art: Rc<MenuArt>, save: &SaveData) -> Self {
        let mut menu = Self::new_minimal(art, save);
        menu.kind = PauseKind::Words;
        menu.open_main(None);
        menu
    }

    /// Whether it opened in this tick.
    pub(crate) fn is_new(&self) -> bool {
        self.clock == 0
    }

    /// Adds a button, which is dim without a choice.
    fn button(&mut self, key: &str, choice: Option<Choice>) -> &mut Row<Choice> {
        self.list.add(self.art.words(key), Look::BUTTON, choice)
    }

    /// Starts the rows of another page.
    fn clear(&mut self, page: Page, title: &str) {
        self.page = page;
        self.list = List::new();
        self.list.add(self.art.words(title), Look::Title, None);
    }

    fn open_main(&mut self, selected: Option<usize>) {
        const ASKS: &str = "event:/ui/main/message_confirm";
        if self.kind == PauseKind::Words {
            self.page = Page::Main;
            self.list = List::new();
            for (key, action) in [
                ("intro_vignette_resume", PauseAction::Resume),
                ("intro_vignette_skip", PauseAction::SkipCutscene),
                ("intro_vignette_quit", PauseAction::ReturnToMap),
            ] {
                self.button(key, Some(Choice::Do(action)));
            }
            self.list.open(selected, self.art.line_height());
            return;
        }
        if self.kind == PauseKind::Credits {
            self.page = Page::Main;
            self.list = List::new();
            self.button("menu_pause_resume", Some(Choice::Do(PauseAction::Resume)));
            let skip = Choice::Do(PauseAction::SkipCutscene);
            self.button("menu_pause_skip_cutscene", Some(skip));
            self.button("menu_pause_options", Some(Choice::Options));
            self.list.open(selected, self.art.line_height());
            return;
        }
        self.clear(Page::Main, "menu_pause_title");
        self.button("menu_pause_resume", Some(Choice::Do(PauseAction::Resume)));
        if self.rules.in_cutscene {
            let skip = Choice::Do(PauseAction::SkipCutscene);
            self.button("menu_pause_skip_cutscene", Some(skip));
        } else {
            let retry = Choice::Do(PauseAction::Retry);
            let retry = self.rules.can_retry.then_some(retry);
            self.button("menu_pause_retry", retry);
        }
        if let Some(mode) = self.mode {
            let key = match mode {
                Mode::Assist => "menu_pause_assist",
                Mode::Variant => "menu_pause_variant",
            };
            self.button(key, Some(Choice::Modes));
        }
        if self.art.console.has_host {
            self.button("menu_pause_options", Some(Choice::Options));
        }
        let quit = Choice::Leave(PauseAction::SaveAndQuit);
        let quit = self.rules.can_save_and_quit.then_some(quit);
        self.button("menu_pause_savequit", quit);
        self.list.heading("");
        self.button("menu_pause_restartarea", Some(Choice::AskRestart))
            .sound = Some(ASKS);
        if self.can_return {
            self.button("menu_pause_return", Some(Choice::AskReturn))
                .sound = Some(ASKS);
        }
        self.list.open(selected, self.art.line_height());
    }

    fn ask(&mut self, [title, yes, no]: [&str; 3], act: PauseAction) {
        let returns = act == PauseAction::ReturnToMap;
        self.clear(Page::Question { returns }, title);
        self.button(yes, Some(Choice::Leave(act)));
        self.button(no, Some(Choice::Back));
        self.list.open(None, self.art.line_height());
        self.list.y = SCREEN.y / 2.0 - 100.0;
        self.list.is_fixed = true;
    }

    fn open_modes(&mut self) {
        let art = self.art.clone();
        let assists = self.assists;
        let is_variant = self.mode == Some(Mode::Variant);
        let (title, fastest) = match is_variant {
            true => ("MENU_VARIANT_TITLE", 16),
            false => ("MENU_ASSIST_TITLE", 10),
        };
        self.clear(Page::Modes, title);
        let list = &mut self.list;
        let switch = |list: &mut List<Choice>, key: &str, switch: Switch| {
            let is_on = *switch(&mut assists.clone());
            let look = Look::choice(off_on(&art), usize::from(is_on));
            list.add(art.words(key), look, Some(Choice::Switch(switch)));
        };

        if is_variant {
            list.heading(art.words("MENU_VARIANT_SUBTITLE"));
        }
        let speeds = (SLOWEST..=fastest).map(|speed| format!("{}%", speed * 10));
        let speed = (assists.game_speed.clamp(SLOWEST, fastest) - SLOWEST) as usize;
        let look = Look::choice(speeds.collect(), speed);
        list.add(
            art.words("MENU_ASSIST_GAMESPEED"),
            look,
            Some(Choice::Speed),
        );
        if is_variant {
            for (key, variant) in VARIANTS {
                switch(list, key, variant);
            }
            list.heading(art.words("MENU_ASSIST_SUBTITLE"));
        }
        switch(list, "MENU_ASSIST_INFINITE_STAMINA", |assists| {
            &mut assists.infinite_stamina
        });
        let amounts = [
            "MENU_ASSIST_AIR_DASHES_NORMAL",
            "MENU_ASSIST_AIR_DASHES_TWO",
            "MENU_ASSIST_AIR_DASHES_INFINITE",
        ];
        let look = Look::choice(words(&art, &amounts), assists.dash_mode as usize);
        let dashes = self.can_dash.then_some(Choice::Dashes);
        list.add(art.words("MENU_ASSIST_AIR_DASHES"), look, dashes);
        switch(list, "MENU_ASSIST_DASH_ASSIST", |assists| {
            &mut assists.dash_assist
        });
        switch(list, "MENU_ASSIST_INVINCIBLE", |assists| {
            &mut assists.invincible
        });
        list.open(None, art.line_height());
    }

    pub fn tick(&mut self, input: &Input) -> Vec<PauseAction> {
        let press = self.keys.read(input, &self.art.console);
        self.clock += 1;
        approach(&mut self.shade, 1.0, DELTA * 8.0);
        let mut actions = Vec::new();
        if let Some(leaving) = &mut self.leaving {
            if leaving.update() {
                actions.push(leaving.then);
            }
            return actions;
        }
        let mut sounds = Vec::new();
        if let Page::Options(options) = &mut self.page {
            let exit = options.tick(&press, &self.art, &mut sounds);
            actions.extend(sounds.into_iter().map(PauseAction::Sound));
            if let Some(exit) = exit {
                actions.push(PauseAction::Sound("event:/ui/main/button_back"));
                self.art.console.save();
                actions.push(PauseAction::SettingsSaved);
                match exit {
                    Exit::Back => self.open_main(Some(self.came_from)),
                    Exit::Resume => actions.push(PauseAction::Resume),
                }
            }
            return actions;
        }
        let event = self.list.control(&press, &mut sounds);
        actions.extend(sounds.into_iter().map(PauseAction::Sound));
        match event {
            Some(Event::Press(choice)) => self.choose(choice, &mut actions),
            Some(Event::Change { id, from, to }) => {
                self.change(&id, from, to);
                self.art.console.push(Change::Assists(self.assists));
            }
            Some(Event::Clear(_)) | None => {}
        }
        if !press.confirm {
            self.leave_page(&press, &mut actions);
        }
        self.list.update(self.art.line_height());
        actions
    }

    /// Cancel goes back a page, and so does Escape from the modes. Pause always
    /// goes on with the chapter.
    fn leave_page(&mut self, press: &Press, actions: &mut Vec<PauseAction>) {
        const BACK: PauseAction = PauseAction::Sound("event:/ui/main/button_back");
        let in_modes = matches!(self.page, Page::Modes);
        let in_main = matches!(self.page, Page::Main);
        if !in_main && (press.cancel || in_modes && press.escape) {
            actions.push(BACK);
            self.open_main(Some(self.came_from));
        } else if in_modes && press.pause {
            actions.extend([BACK, PauseAction::Resume]);
        } else if press.cancel || press.escape || press.pause {
            Self::resume(actions);
        }
    }

    fn resume(actions: &mut Vec<PauseAction>) {
        actions.push(PauseAction::Sound("event:/ui/game/unpause"));
        actions.push(PauseAction::Resume);
    }

    /// Takes a new value from a row of the modes.
    fn change(&mut self, row: &Choice, from: usize, to: usize) {
        match row {
            Choice::Speed => {
                let mut speed = SLOWEST + to as i32;
                if self.mode == Some(Mode::Variant) {
                    // Some of the speeds in the list are skipped.
                    speed = step_variant_speed(SLOWEST + from as i32, to > from);
                }
                self.assists.game_speed = speed;
                let row = &mut self.list.rows[self.list.selected];
                if let Look::Choice { index, .. } = &mut row.look {
                    *index = (speed - SLOWEST) as usize;
                }
            }
            Choice::Dashes => {
                self.assists.dash_mode = [DashMode::Normal, DashMode::Two, DashMode::Infinite][to];
            }
            Choice::Switch(switch) => *switch(&mut self.assists) = to == 1,
            _ => unreachable!("buttons have no value"),
        }
    }

    fn choose(&mut self, choice: Choice, actions: &mut Vec<PauseAction>) {
        if let Page::Main = self.page {
            self.came_from = self.list.selected;
        }
        match choice {
            Choice::Do(PauseAction::Resume) => Self::resume(actions),
            Choice::Do(action) => actions.push(action),
            Choice::Leave(action) => {
                self.leaving = Some(Leaving::new(self.area, action));
            }
            Choice::AskRestart => self.ask(
                [
                    "menu_restart_title",
                    "menu_restart_continue",
                    "menu_restart_cancel",
                ],
                PauseAction::RestartChapter,
            ),
            Choice::AskReturn => self.ask(
                [
                    "menu_return_title",
                    "menu_return_continue",
                    "menu_return_cancel",
                ],
                PauseAction::ReturnToMap,
            ),
            Choice::Back => {
                actions.push(PauseAction::Sound("event:/ui/main/button_back"));
                self.open_main(Some(self.came_from));
            }
            Choice::Modes => self.open_modes(),
            Choice::Options => {
                let options = OptionsScreen::new(&self.art, true);
                self.page = Page::Options(options);
            }
            Choice::Speed | Choice::Dashes | Choice::Switch(_) => {
                unreachable!("a value changes, it is not pressed")
            }
        }
    }

    /// The pause fade is the first layer of the HUD, beneath scenes that
    /// keep drawing while the menu is open.
    pub(crate) fn draw_background(&self, frame: &mut Frame) {
        let fade = (255.0 * self.shade) as u8;
        let black = [0, 0, 0, (f32::from(fade) * 0.7) as u8];
        frame.hud().rgba.as_chunks_mut::<4>().0.fill(black);
    }

    /// Draws over the paused chapter, which must already be on `frame`.
    pub fn draw(&self, frame: &mut Frame) {
        self.draw_with_shade(frame, self.shade * 0.7);
    }

    /// Draw the menu above the HUD. Some scenes add a second shade here.
    pub(crate) fn draw_with_shade(&self, frame: &mut Frame, shade: f32) {
        let mut canvas = Canvas {
            art: &self.art,
            image: blank(),
            time: self.clock as f32 * DELTA,
        };
        canvas.cover(BLACK, shade);
        if let Page::Options(options) = &self.page {
            options.draw(&mut canvas, 0.0);
        } else {
            if let Page::Question { returns: true } = self.page {
                self.draw_return_hint(&mut canvas);
            }
            let has_focus = self.leaving.is_none();
            self.list.draw(&mut canvas, SCREEN.x / 2.0, 1.0, has_focus);
        }
        canvas.put(frame);
    }

    /// Draws the way out, over the menu and the rest of the interface.
    pub(crate) fn draw_leaving(&self, frame: &mut Frame) {
        let Some(leaving) = &self.leaving else { return };
        leaving.shape.draw_shape(frame.hud());
        if let Some(snow) = &leaving.snow {
            snow.draw_over(frame, &self.art);
        }
    }

    /// The snow that came in on the way out, for the scene after the level.
    pub(crate) fn take_snow(&mut self) -> Option<Snowfall> {
        self.leaving.as_mut()?.snow.take()
    }

    /// Says that checkpoints are kept, with a photo of the last one.
    fn draw_return_hint(&self, canvas: &mut Canvas<'_>) {
        const SCALE: f32 = 0.75;
        const PHOTO: f32 = 0.25;
        let art = canvas.art;
        let text = art.words("MENU_RETURN_INFO");
        let text_width = art.width(text) * SCALE;
        let flag_icon = art.picture("gui:checkpoint");
        let polaroid = art.picture("photo:polaroid");
        let photo = self
            .photo
            .and_then(|(area, checkpoint)| art.photo(area, checkpoint));
        let width = match photo {
            Some(_) => polaroid.size.x * PHOTO,
            None => flag_icon.size.x * SCALE,
        };
        let left = (SCREEN.x - text_width - width - 64.0) / 2.0;
        let ink = Ink::outlined(Color::LIGHT_GRAY).scale(SCALE);
        canvas.text(text, vec2(left + text_width / 2.0, 730.0), ink);
        let right = left + text_width + 64.0;
        let mut flag_at = vec2(right + width * 0.5, 730.0);
        if let Some(photo) = photo {
            for (picture, scale) in [(polaroid, PHOTO), (photo, PHOTO * 720.0 / photo.size.x)] {
                canvas.stamp(Stamp {
                    scale: vec2(scale, scale),
                    rotation: 0.1,
                    ..Stamp::new(picture, flag_at)
                });
            }
            flag_at = vec2(right + width * 0.8, 730.0 + polaroid.size.y * PHOTO * 0.4);
        }
        canvas.stamp(Stamp {
            scale: vec2(SCALE, SCALE),
            ..Stamp::new(flag_icon, flag_at)
        });
    }

    /// Appends the selected row, as [`crate::runtime::Game::trace`] does.
    pub fn trace(&self, line: &mut String) {
        match &self.page {
            Page::Options(options) => {
                line.push_str("Options");
                options.trace(line);
            }
            _ => self.list.trace(line),
        }
    }

    pub(crate) fn saving(&self) -> bool {
        let leaving = self.leaving.as_ref();
        leaving.is_some_and(|leaving| leaving.then == PauseAction::SaveAndQuit)
    }

    /// The action Confirm directly triggers on the selected main-page row.
    /// Observation only: menu navigation and action ownership are unchanged.
    #[doc(hidden)]
    pub fn selected_action(&self) -> Option<PauseAction> {
        if !matches!(self.page, Page::Main) || self.leaving.is_some() {
            return None;
        }
        match self.list.rows[self.list.selected].id.as_ref()? {
            Choice::Do(action) | Choice::Leave(action) => Some(*action),
            _ => None,
        }
    }

    /// Whether the selected main-page row asks to restart the area.
    #[doc(hidden)]
    pub fn asks_to_restart_area(&self) -> bool {
        matches!(self.page, Page::Main)
            && self.leaving.is_none()
            && matches!(
                self.list.rows[self.list.selected].id.as_ref(),
                Some(Choice::AskRestart)
            )
    }
}

#[cfg(test)]
#[path = "pico8/menu-controls.rs"]
mod pico8_controls;

#[cfg(test)]
mod timing_tests {
    use super::*;

    #[test]
    fn a_pause_takes_the_tick_that_goes_on() {
        let ticks = [0.0, 0.01, 0.02, 0.1, 0.2, 0.25, 0.3, 0.5, 1.0, 1.2].map(pause);
        assert_eq!(ticks, [1, 2, 3, 7, 13, 16, 19, 31, 61, 73]);
    }

    fn main_menu() -> MainMenu {
        let settings = Settings::new(settings::Host {
            display: (1920, 1080),
            translate: &|key| key,
        });
        let mut main = MainMenu::new(&Console::new(settings, None));
        main.slide_in(0);
        for _ in 0..12 {
            main.update();
        }
        assert_eq!((main.climb.progress, main.others.progress), (1.0, 1.0));
        main
    }

    /// Ticks until each part of the list starts to go, and until it is gone.
    fn goes(main: &mut MainMenu, part: fn(&MainMenu) -> &Drawer) -> (u32, u32) {
        let mut starts = None;
        for tick in 1..60 {
            main.update();
            if part(main).progress < 1.0 && starts.is_none() {
                starts = Some(tick);
            }
            if part(main).progress == 0.0 {
                return (starts.unwrap(), tick);
            }
        }
        panic!("it stays");
    }

    #[test]
    fn climb_stays_on_the_way_to_the_files() {
        let mut main = main_menu();
        main.slide_out(Screen::Files);
        assert_eq!(goes(&mut main, |main| &main.others), (1, 12));
        let mut main = main_menu();
        main.slide_out(Screen::Files);
        assert_eq!(goes(&mut main, |main| &main.climb), (27, 38));
        // Going back to the title takes it along at once.
        let mut main = main_menu();
        main.slide_out(Screen::Title);
        assert_eq!(goes(&mut main, |main| &main.climb), (1, 12));
        let mut main = main_menu();
        main.select(1);
        main.slide_out(Screen::Options);
        assert_eq!(goes(&mut main, |main| &main.climb), (1, 12));
    }

    #[test]
    fn icons_take_turns_and_turn_over_with_a_sound() {
        let mut icon = Icon::default();
        icon.next = Some((Cue::Show, 2));
        assert_eq!((icon.update(1, 1), icon.update(1, 1)), (None, None));
        assert!(icon.hidden);
        icon.update(1, 1);
        assert!(!icon.hidden && icon.position.y > Icon::HIDDEN_Y);
        for _ in 0..20 {
            icon.update(1, 1);
        }
        assert_eq!(icon.position, Icon::row_position(1, 1));
        icon.next = Some((Cue::ToPanel, 0));
        assert_eq!(icon.update(1, 1), Some("event:/ui/world_map/icon/flip_right"));
        assert!(icon.selected && icon.rotation < 0.0);
        for _ in 0..40 {
            assert_eq!(icon.update(1, 1), None);
        }
        assert_eq!(icon.position, Panel::OPEN + Panel::ICON);
        icon.next = Some((Cue::FromPanel, 0));
        assert_eq!(icon.update(1, 1), Some("event:/ui/world_map/icon/flip_left"));
        assert!(!icon.selected && icon.rotation > 0.0, "it leans back the other way");
    }
}

#[cfg(test)]
mod count_up_tests {
    use super::*;
    use crate::dialog::Languages;
    use crate::runtime::Replay;
    use crate::save::{AreaKey, MapFacts, TheoSisterNames};
    use std::fs;
    use std::path::{Path, PathBuf};

    const NAMES: TheoSisterNames<'static> = TheoSisterNames {
        usual: "Alex",
        alternate: "Maddy",
    };

    struct TestFolder(PathBuf);

    impl TestFolder {
        fn new(name: &str) -> Self {
            use std::sync::atomic::{AtomicU64, Ordering};
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let unique = NEXT.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!(
                "strawberry-count-up-{name}-{}-{unique}",
                std::process::id()
            ));
            assert!(!root.exists(), "test folder already exists: {root:?}");
            fs::create_dir(&root).unwrap();
            Self(root)
        }
    }

    impl Drop for TestFolder {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    fn content() -> Content {
        let game = std::env::var_os("CELESTE_GAME").expect("CELESTE_GAME is not set");
        Content::open(Path::new(&game)).unwrap()
    }

    fn menu(content: Content, store: SaveStore) -> Menu {
        let languages = Languages::load(&content.root().join("Dialog")).unwrap();
        let art = MenuArt::load(&content, languages.select("english")).unwrap();
        let settings = Settings::new(settings::Host {
            display: (1920, 1080),
            translate: &|key| key,
        });
        let art = art.with_console(Rc::new(Console::new(settings, None)));
        Menu::new(Rc::new(art), content, store)
    }

    fn save() -> SaveData {
        let area = AreaKey::new(1, AreaMode::BSide);
        let mut save = SaveData::new("Madeline", NAMES);
        // Chapter select can roll from chapter 1 to the next unlocked chapter.
        save.unlocked_areas = 2;
        save.begin_session(
            area,
            None,
            MapFacts {
                start_level: "04",
                strawberries: 0,
            },
        )
        .unwrap();
        save.collect_cassette((8.0, 8.0));
        save.record_death();
        save
    }

    fn pressed(button: Button) -> Input {
        let mut input = Input::default();
        input.pressed.insert(button);
        input.held.insert(button);
        input
    }

    fn tick(
        menu: &mut Menu,
        input: Input,
        key: Option<Key>,
        button: Option<PadButton>,
    ) -> Vec<Action> {
        let console = menu.art.console.clone();
        if let Some(key) = key {
            console.key(key, true);
        }
        if let Some(button) = button {
            console.button(button, true);
        }
        let actions = menu.tick(&input);
        if let Some(key) = key {
            console.key(key, false);
        }
        if let Some(button) = button {
            console.button(button, false);
        }
        actions
    }

    #[test]
    #[ignore = "needs a Celeste install in CELESTE_GAME"]
    fn failed_panel_handoff_does_not_gate_chapter_select() {
        let folder = TestFolder::new("failed-panel");
        let content = content();
        let mut menu = menu(content, SaveStore::new(&folder.0));
        menu.counting = Some(CountUp::after(&save()).unwrap());
        let incomplete = folder.0.join("content");
        fs::create_dir(&incomplete).unwrap();
        fs::create_dir(incomplete.join("Maps")).unwrap();
        fs::create_dir_all(incomplete.join("Graphics/Atlases")).unwrap();
        menu.content = Content::open(&incomplete).unwrap();

        menu.return_to_map(Slot::First, save(), false);

        assert_eq!(menu.screen, Screen::Chapters);
        assert!(menu.counting.is_none());
        assert!(menu.save().current_session.is_none());
        assert!(menu
            .actions
            .iter()
            .any(|action| matches!(action, Action::Error(_))));
        menu.actions.clear();
        menu.busy = 0;
        menu.wipe = None;
        menu.chapters.wait = 0.0;
        let before = menu.save().last_area.id;
        assert_eq!(before, 1);
        let actions = tick(&mut menu, pressed(Button::Right), None, None);
        assert_eq!(menu.save().last_area.id, before + 1);
        assert!(actions.iter().any(|action| matches!(
            action,
            Action::Sound("event:/ui/world_map/icon/roll_right")
        )));
    }

    #[test]
    #[ignore = "needs a Celeste install in CELESTE_GAME"]
    fn pause_navigation_skips_disabled_retry_before_save_and_quit() {
        let folder = TestFolder::new("pause-navigation");
        let content = content();
        let art = menu(content, SaveStore::new(&folder.0)).art().clone();
        let save = save();
        let rules = PauseRules {
            can_retry: false,
            can_save_and_quit: true,
            in_cutscene: false,
        };
        let mut pause = PauseMenu::new(art, &save, rules);
        assert_eq!(pause.selected_action(), Some(PauseAction::Resume));

        let down = Replay::parse("1 menu-down\n9\n").unwrap();
        for input in &down.0 {
            pause.tick(&input.for_menus());
        }
        assert_eq!(pause.selected_action(), None, "the next row is Options");
        for input in &down.0 {
            pause.tick(&input.for_menus());
        }
        assert_eq!(pause.selected_action(), Some(PauseAction::SaveAndQuit));

        // The stale proof's third down passes Save and Quit because disabled
        // rows are skipped in the original and here alike.
        for input in &down.0 {
            pause.tick(&input.for_menus());
        }
        assert!(pause.asks_to_restart_area());
        assert_eq!(pause.selected_action(), None);
        let actions = pause.tick(&pressed(Button::Confirm).for_menus());
        assert!(matches!(&pause.page, Page::Question { returns: false }));
        assert!(!actions.contains(&PauseAction::RestartChapter));
    }

    #[test]
    #[ignore = "needs a Celeste install in CELESTE_GAME"]
    fn count_up_skip_excludes_escape_and_preserves_replay_pause() {
        let folder = TestFolder::new("skip-input");
        let content = content();
        let mut menu = menu(content, SaveStore::new(&folder.0));
        menu.return_to_map(Slot::First, save(), false);
        assert!(menu.counting.is_some());
        menu.busy = 0;
        menu.wipe = None;

        // Tick 51 starts the death display; these probes begin while it can be skipped.
        for _ in 0..51 {
            tick(&mut menu, Input::default(), None, None);
        }
        assert!(menu.counting.is_some());

        tick(
            &mut menu,
            pressed(Button::Pause),
            Some(Key::Escape),
            None,
        );
        assert!(menu.counting.is_some(), "Escape must not skip");

        // The original removes the display coroutine on this update, then
        // yields before restoring Focused. Cancel therefore cannot leave yet.
        let mut skip = pressed(Button::Pause);
        skip.pressed.insert(Button::Cancel);
        skip.held.insert(Button::Cancel);
        let actions = tick(&mut menu, skip, None, None);
        let counting = menu.counting.as_ref().expect("focus is still closed");
        assert!(counting.is_at_end(), "logical Pause must skip");
        assert!(menu.turn.is_none(), "Cancel arrived before focus returned");
        assert!(!actions.iter().any(|action| matches!(
            action,
            Action::Sound("event:/ui/world_map/chapter/back")
        )));

        // The next update completes that yield and restores focus before the
        // panel reads input, so this is the first update that can take Cancel.
        let actions = tick(&mut menu, pressed(Button::Cancel), None, None);
        assert!(menu.counting.is_none(), "the focus handoff must finish");
        assert!(actions.iter().any(|action| matches!(
            action,
            Action::Sound("event:/ui/world_map/chapter/back")
        )));
        assert!(menu.turn.as_ref().is_some_and(|turn| turn.to == Screen::Chapters));

        // Reopening clears the previous panel transition before another Escape probe.
        menu.return_to_map(Slot::First, save(), false);
        assert!(menu.turn.is_none());
        assert!(menu.counting.is_some());
        menu.busy = 0;
        menu.wipe = None;
        for _ in 0..51 {
            tick(&mut menu, Input::default(), None, None);
        }
        tick(
            &mut menu,
            pressed(Button::Pause),
            Some(Key::Escape),
            None,
        );
        assert!(menu.counting.is_some(), "Escape must not skip after reopening");
    }
}

#[cfg(test)]
mod mountain_render_tests {
    use super::*;
    use crate::dialog::Languages;
    use crate::save::{MapFacts, TheoSisterNames};
    use std::collections::HashSet;
    use std::fs;
    use std::path::{Path, PathBuf};

    struct TestFolder(PathBuf);

    impl TestFolder {
        fn new(name: &str) -> Self {
            use std::sync::atomic::{AtomicU64, Ordering};
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let unique = NEXT.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!(
                "strawberry-mountain-render-{name}-{}-{unique}",
                std::process::id()
            ));
            assert!(!root.exists(), "test folder already exists: {root:?}");
            fs::create_dir(&root).unwrap();
            Self(root)
        }
    }

    impl Drop for TestFolder {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    fn content() -> Content {
        let game = std::env::var_os("CELESTE_GAME").expect("CELESTE_GAME is not set");
        Content::open(Path::new(&game)).unwrap()
    }

    fn menu(content: Content, store: SaveStore) -> Menu {
        let languages = Languages::load(&content.root().join("Dialog")).unwrap();
        let art = MenuArt::load(&content, languages.select("english")).unwrap();
        let settings = Settings::new(settings::Host {
            display: (1920, 1080),
            translate: &|key| key,
        });
        let art = art.with_console(Rc::new(Console::new(settings, None)));
        Menu::new(Rc::new(art), content, store)
    }

    fn mountain_image(menu: &Menu) -> Image {
        let mut canvas = Canvas {
            art: &menu.art,
            image: blank(),
            time: 0.0,
        };
        menu.mountain.draw(&mut canvas);
        canvas.image
    }

    fn fingerprint(image: &Image) -> (u64, usize, usize) {
        let mut hash = 0xcbf2_9ce4_8422_2325_u64;
        let mut colors = HashSet::new();
        let mut colored = 0usize;
        for pixel in image.rgba.as_chunks::<4>().0 {
            for &byte in pixel {
                hash ^= u64::from(byte);
                hash = hash.wrapping_mul(0x0100_0000_01b3);
            }
            colors.insert(*pixel);
            if pixel[0] != pixel[1] || pixel[1] != pixel[2] {
                colored += 1;
            }
        }
        (hash, colors.len(), colored)
    }

    fn save_in(area: AreaKey) -> SaveData {
        let mut save = SaveData::new(
            "Madeline",
            TheoSisterNames {
                usual: "Alex",
                alternate: "Maddy",
            },
        );
        save.unlocked_areas = 10;
        save.revealed_chapter_9 = true;
        save.last_area = area;
        save.begin_session(
            area,
            None,
            MapFacts {
                start_level: "1",
                strawberries: 0,
            },
        )
        .unwrap();
        save
    }

    fn screen(menu: &Menu) -> Vec<[u8; 4]> {
        let mut frame = Frame::default();
        menu.draw(&mut frame);
        frame.hud().rgba.as_chunks::<4>().0.to_vec()
    }

    fn wait(menu: &mut Menu, ticks: usize) {
        for _ in 0..ticks {
            menu.tick(&Input::default());
        }
    }

    /// A chapter closes the map with its own shape: black where it is, and
    /// nothing dimmed around it.
    #[test]
    #[ignore = "needs a Celeste install in CELESTE_GAME"]
    fn a_chapter_closes_the_map_with_its_own_shape() {
        let folder = TestFolder::new("wipes");
        for area in [1, 2, 4, 5, 7] {
            let mut menu = menu(content(), SaveStore::new(&folder.0));
            menu.return_to_map(Slot::First, save_in(AreaKey::new(area, AreaMode::Normal)), false);
            wait(&mut menu, 200);
            menu.start_chapter(None);
            // Its wait, and then about half of the way that it takes.
            wait(&mut menu, 12 + 14);
            let covered = screen(&menu);
            assert!(menu.hints > 0.9, "the hints stay until they are covered");
            menu.wipe = None;
            let open = screen(&menu);
            let mut black = 0;
            for (covered, open) in covered.iter().zip(&open) {
                black += usize::from(*covered == [0, 0, 0, 255]);
                assert!(covered == open || *covered == [0, 0, 0, 255], "area {area} dims the map");
            }
            let share = black * 100 / open.len();
            assert!((3..98).contains(&share), "area {area} covers {share}%");
        }
    }

    /// Ticks from the key that leaves one screen to the focus of the next.
    fn turn(menu: &mut Menu, to: Screen) -> u32 {
        menu.go(to);
        for tick in 1..200 {
            menu.tick(&Input::default());
            if menu.turn.is_none() && menu.busy == 0 {
                assert_eq!(menu.screen, to);
                return tick;
            }
        }
        panic!("{to:?} never took the focus");
    }

    /// The numbers come from the original, which ran the same keys.
    #[test]
    #[ignore = "needs a Celeste install in CELESTE_GAME"]
    fn screens_take_the_focus_on_the_ticks_of_the_original() {
        let folder = TestFolder::new("turns");
        let store = SaveStore::new(&folder.0);
        let mut save = save_in(AreaKey::new(1, AreaMode::Normal));
        save.current_session = None;
        store.save(Slot::First, &mut save.clone()).unwrap();
        let mut menu = menu(content(), store);
        wait(&mut menu, 60);
        for (to, ticks) in [
            (Screen::Main, 95),
            (Screen::Options, 33),
            (Screen::Main, 36),
            (Screen::Credits, 33),
            (Screen::Main, 34),
            (Screen::Files, 57),
            (Screen::Naming, 42),
            (Screen::Files, 35),
            (Screen::Assist, 29),
            (Screen::Files, 20),
            (Screen::Main, 35),
            // The files have been read, and now only pause.
            (Screen::Files, 40),
            (Screen::Main, 35),
            (Screen::Title, 81),
        ] {
            assert_eq!(turn(&mut menu, to), ticks, "{to:?}");
        }

        menu.return_to_map(Slot::First, save, false);
        wait(&mut menu, 60);
        for (to, ticks) in [
            (Screen::Chapters, 43),
            (Screen::Panel, 44),
            (Screen::Chapters, 43),
        ] {
            assert_eq!(turn(&mut menu, to), ticks, "{to:?}");
        }
        menu.write_journal().unwrap();
        for (to, ticks) in [
            (Screen::Journal, 53),
            (Screen::Chapters, 53),
            (Screen::Main, 43),
        ] {
            assert_eq!(turn(&mut menu, to), ticks, "{to:?}");
        }
    }

    /// The camera waits for the screen before it to leave, as the icons do.
    #[test]
    #[ignore = "needs a Celeste install in CELESTE_GAME"]
    fn the_camera_and_icons_wait_for_the_screen_before() {
        let folder = TestFolder::new("camera");
        let mut menu = menu(content(), SaveStore::new(&folder.0));
        let save = save_in(AreaKey::new(1, AreaMode::Normal));
        menu.return_to_map(Slot::First, save, false);
        wait(&mut menu, 200);
        menu.go(Screen::Chapters);
        wait(&mut menu, 120);
        let rests = menu.mountain.test_camera_eye();
        let row = menu.chapters.icons[2].position;
        menu.open_panel().unwrap();
        menu.go(Screen::Panel);
        wait(&mut menu, 6);
        assert_eq!(menu.chapters.icons[2].position, row, "the third icon waits its turn");
        assert_ne!(menu.chapters.icons[1].position, row);
        wait(&mut menu, 21);
        assert_eq!(menu.mountain.test_camera_eye(), rests);
        wait(&mut menu, 1);
        assert_ne!(menu.mountain.test_camera_eye(), rests);
        assert_eq!(menu.panel.drawer.progress, 0.0, "the panel follows the camera");
    }

    /// A new file's camera first waits for the files, and the runner never shows.
    #[test]
    #[ignore = "needs a Celeste install in CELESTE_GAME"]
    fn the_camera_leaves_for_the_prologue_after_the_files() {
        let folder = TestFolder::new("departure");
        let mut menu = menu(content(), SaveStore::new(&folder.0));
        wait(&mut menu, 60);
        turn(&mut menu, Screen::Main);
        turn(&mut menu, Screen::Files);
        wait(&mut menu, 60);
        menu.begin_file();
        wait(&mut menu, 10);
        assert!(menu.mountain.test_area().is_none());
        wait(&mut menu, 1);
        assert_eq!(menu.mountain.test_area(), Some(0));
        let mut closed = 0;
        while !menu.away {
            wait(&mut menu, 1);
            closed += 1;
            assert!(closed < 200);
        }
        // Its travel, the rest at the cabin, the zoom and the wipe.
        assert!((100..=125).contains(&closed), "{closed}");
    }

    /// Chapters list their checkpoints without hints, and what only reads has
    /// no way to confirm.
    #[test]
    #[ignore = "needs a Celeste install in CELESTE_GAME"]
    fn the_checkpoint_list_has_no_hints() {
        let folder = TestFolder::new("hints");
        let mut menu = menu(content(), SaveStore::new(&folder.0));
        let mut save = save_in(AreaKey::new(1, AreaMode::Normal));
        save.areas[1].modes[0].checkpoints.insert("6".to_owned());
        menu.return_to_map(Slot::First, save, false);
        wait(&mut menu, 200);
        assert_eq!(menu.hints, 1.0);
        menu.swap();
        wait(&mut menu, 40);
        assert!(menu.panel.picks_checkpoint);
        assert_eq!(menu.hints, 0.0);
        menu.swap();
        wait(&mut menu, 40);
        assert_eq!(menu.hints, 1.0);
    }

    /// The results open from black over their snow, not with it on the black.
    #[test]
    #[ignore = "needs a Celeste install in CELESTE_GAME"]
    fn the_snow_of_the_results_fades_in() {
        let folder = TestFolder::new("snow");
        let mut menu = menu(content(), SaveStore::new(&folder.0));
        let save = save_in(AreaKey::new(1, AreaMode::Normal));
        assert!(menu.show_ending(Slot::First, save, crate::sides::Outcome::Completed, 7).is_ok());
        wait(&mut menu, 1);
        let light = |menu: &Menu| -> usize {
            screen(menu).iter().map(|pixel| usize::from(pixel[1])).sum()
        };
        let first = light(&menu);
        wait(&mut menu, 40);
        let last = light(&menu);
        assert!(first * 50 < last, "{first} at first, {last} at last");
    }

    #[test]
    #[ignore = "needs a Celeste install in CELESTE_GAME"]
    fn supplied_mountain_states_render_distinct_pixels() {
        let folder = TestFolder::new("states");
        let mut menu = menu(content(), SaveStore::new(&folder.0));

        let title = mountain_image(&menu);

        let mut confirm = Input::default();
        confirm.pressed.insert(Button::Confirm);
        confirm.held.insert(Button::Confirm);
        menu.tick(&confirm);
        for _ in 0..150 {
            menu.tick(&Input::default());
        }
        assert_eq!(menu.screen, Screen::Main);
        for _ in 0..40 {
            menu.tick(&Input::default());
        }
        assert!(menu.mountain.test_orbit_main());
        let main = mountain_image(&menu);

        let mut save = SaveData::new(
            "Madeline",
            TheoSisterNames {
                usual: "Alex",
                alternate: "Maddy",
            },
        );
        save.unlocked_areas = 10;
        save.revealed_chapter_9 = true;
        save.last_area = AreaKey::new(0, AreaMode::Normal);
        menu.file = Some((Slot::First, save));
        menu.go(Screen::Chapters);
        for _ in 0..120 {
            menu.tick(&Input::default());
        }
        assert_eq!(menu.screen, Screen::Chapters);
        let chapters = mountain_image(&menu);

        menu.save_mut().last_area.id = 9;
        menu.mountain.idle(&menu.art.mountain, 9);
        for _ in 0..140 {
            menu.tick(&Input::default());
        }
        assert!(menu.mountain.test_door() > 0.99, "{}", menu.mountain.test_door());
        let core = mountain_image(&menu);

        menu.save_mut().last_area.id = 10;
        menu.mountain.idle(&menu.art.mountain, 10);
        for _ in 0..260 {
            menu.tick(&Input::default());
        }
        assert_eq!(menu.mountain.test_area(), Some(10));
        let farewell = mountain_image(&menu);

        let back = save_in(AreaKey::new(1, AreaMode::Normal));
        menu.return_to_map(Slot::First, back, false);
        assert_eq!(menu.screen, Screen::Panel);
        let eye = menu.mountain.test_camera_eye();
        let zoom = menu.art.mountain.view_zoom_eye(1);
        assert!(
            (eye.0 - zoom.0).abs() < 1e-3
                && (eye.1 - zoom.1).abs() < 1e-3
                && (eye.2 - zoom.2).abs() < 1e-3,
            "{eye:?} vs {zoom:?}"
        );
        let zoom_image = mountain_image(&menu);
        for _ in 0..140 {
            menu.tick(&Input::default());
        }
        let returned = mountain_image(&menu);

        let states = [
            ("title", &title),
            ("main", &main),
            ("chapters", &chapters),
            ("core", &core),
            ("farewell", &farewell),
            ("returned", &returned),
        ];
        let mut seen = HashSet::new();
        for (name, image) in states {
            let (hash, colors, colored) = fingerprint(image);
            assert!(colors > 64, "{name} has only {colors} colors");
            assert!(colored > 1000, "{name} has only {colored} colored pixels");
            assert!(seen.insert(hash), "{name} matches another state");
        }
        let (zoom_hash, _, _) = fingerprint(&zoom_image);
        let (returned_hash, _, _) = fingerprint(&returned);
        assert_ne!(zoom_hash, returned_hash, "return did not leave the zoom view");
    }
}
