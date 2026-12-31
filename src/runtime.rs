//! The fixed-timestep host every game mode runs in.
//!
//! A [`Game`] sees only per-tick [`Input`] and a [`Frame`] to draw into. It
//! never sees wall-clock time, so the same inputs give the same run in a
//! window ([`Window`]) and without one ([`run_headless`]).

use std::cell::Cell;
use std::fmt::{self, Write as _};
use std::future::Future;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::task::Poll;
use std::time::Duration;

use crate::atlas::{Atlas, AtlasFormat, Image};
use crate::menu::Change;

pub mod calc;
pub mod ease;

/// Gameplay resolution. The window scales it by whole numbers.
pub const WIDTH: usize = 320;
pub const HEIGHT: usize = 180;
/// The interface has this many pixels for each one of gameplay, each way. Text
/// is laid out for 1920x1080.
pub const HUD_SCALE: usize = 6;

/// One tick. XNA stores a 60 Hz step as 166,667 units of 100 ns, slightly more
/// than 1/60 s, and the original's physics integrate that rounded value.
pub const TICK: Duration = Duration::from_nanos(16_666_700);
/// [`TICK`] in seconds, for game code to integrate with.
pub const DELTA: f32 = 0.016_666_7;

/// A screen wipe without an end hold. The owner steps it after the scene's
/// scripts and receives the requested action once, on removal.
#[derive(Clone)]
pub(crate) struct ScreenWipe<A> {
    pub(crate) percent: f32,
    duration: f32,
    kind: WipeKind,
    phase: WipePhase,
    on_complete: Option<A>,
}

#[derive(Clone)]
enum WipeKind {
    FadeOut,
    FadeIn,
    Spotlight,
}

#[derive(Clone)]
enum WipePhase {
    Queued,
    Running,
    Completed,
}

impl<A> ScreenWipe<A> {
    fn new(kind: WipeKind, duration: f32, on_complete: Option<A>) -> Self {
        Self {
            percent: 0.0,
            duration,
            kind,
            phase: WipePhase::Queued,
            on_complete,
        }
    }

    pub(crate) fn fade(action: A) -> Self {
        Self::new(WipeKind::FadeOut, 0.5, Some(action))
    }

    pub(crate) fn spotlight(action: A) -> Self {
        Self::new(WipeKind::Spotlight, 1.8, Some(action))
    }

    pub(crate) fn skip_out() -> Self {
        Self::new(WipeKind::FadeOut, 0.25, None)
    }

    pub(crate) fn skip_in() -> Self {
        // SkipCutsceneRoutine flushes the renderer list before waiting on this fade.
        Self {
            phase: WipePhase::Running,
            ..Self::new(WipeKind::FadeIn, 0.25, None)
        }
    }

    pub(crate) fn opacity(&self) -> f32 {
        match self.kind {
            WipeKind::FadeOut => 1.0 - (1.0 - self.percent).powi(3),
            WipeKind::FadeIn => 1.0 - self.percent.powi(3),
            WipeKind::Spotlight => self.percent,
        }
    }

    /// The skip coroutine waits for full progress, before the completion callback.
    pub(crate) fn wait(&self) -> Poll<()> {
        if self.percent < 1.0 {
            Poll::Pending
        } else {
            Poll::Ready(())
        }
    }

    /// The level clears its current wipe on removal. An opening vignette
    /// keeps the last black frame until the level loads.
    pub(crate) fn update_level(current: &mut Option<Self>) -> Option<A> {
        let action = current.as_mut()?.update()?;
        *current = None;
        Some(action)
    }

    pub(crate) fn update(&mut self) -> Option<A> {
        match self.phase {
            // Scene.BeforeUpdate adds the queued renderer on the next tick.
            WipePhase::Queued => self.phase = WipePhase::Running,
            WipePhase::Running if self.percent < 1.0 => {
                self.percent = calc::approach(self.percent, 1.0, DELTA / self.duration);
            }
            // Wait observes full progress before Completed and the callback.
            WipePhase::Running => self.phase = WipePhase::Completed,
            WipePhase::Completed => return self.on_complete.take(),
        }
        None
    }
}

/// A scene's running script. The compiler keeps what it has yet to do in a
/// form that nothing can copy, so its copy stands in for it and does nothing.
/// [`copy_whole`] finds out about that.
pub(crate) trait Routine: Future<Output = ()> {}

impl<T: Future<Output = ()>> Routine for T {}

impl Clone for Box<dyn Routine> {
    fn clone(&self) -> Self {
        MISSED.set(true);
        Box::new(std::future::pending())
    }
}

/// What cannot be copied but is run only once. As with a [`Routine`], its copy
/// is empty and [`copy_whole`] knows.
pub(crate) struct Once<T>(pub(crate) Option<T>);

impl<T> Clone for Once<T> {
    fn clone(&self) -> Self {
        if self.0.is_some() {
            MISSED.set(true);
        }
        Once(None)
    }
}

thread_local! {
    /// Whether something that cannot be copied was met since the last look.
    static MISSED: Cell<bool> = const { Cell::new(false) };
}

/// The result of `copy`, or `None` if a script runs in what it copied.
pub(crate) fn copy_whole<T>(copy: impl FnOnce() -> T) -> Option<T> {
    MISSED.set(false);
    let copied = copy();
    (!MISSED.get()).then_some(copied)
}

/// Most ticks to run between two presents. After a long stall (a suspended
/// laptop, a dragged window) the game slows down instead of racing to catch up.
#[cfg(feature = "display")]
const MAX_CATCH_UP: u32 = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Button {
    Left,
    Right,
    Up,
    Down,
    Jump,
    Dash,
    Grab,
    Talk,
    Confirm,
    Cancel,
    Pause,
    Journal,
    CrouchDash,
    // The menus have directions of their own. See [`Input::for_menus`].
    MenuLeft,
    MenuRight,
    MenuUp,
    MenuDown,
}

impl Button {
    const ALL: [(Button, &'static str); 17] = [
        (Button::Left, "left"),
        (Button::Right, "right"),
        (Button::Up, "up"),
        (Button::Down, "down"),
        (Button::Jump, "jump"),
        (Button::Dash, "dash"),
        (Button::Grab, "grab"),
        (Button::Talk, "talk"),
        (Button::Confirm, "confirm"),
        (Button::Cancel, "cancel"),
        (Button::Pause, "pause"),
        (Button::Journal, "journal"),
        (Button::CrouchDash, "crouch-dash"),
        (Button::MenuLeft, "menu-left"),
        (Button::MenuRight, "menu-right"),
        (Button::MenuUp, "menu-up"),
        (Button::MenuDown, "menu-down"),
    ];
}

/// A set of [`Button`]s.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Buttons(u32);

impl Buttons {
    pub fn has(self, button: Button) -> bool {
        self.0 & (1 << button as u8) != 0
    }

    pub fn insert(&mut self, button: Button) {
        self.0 |= 1 << button as u8;
    }
}

/// Everything the player did in one tick.
///
/// Directional keys and the d-pad arrive as buttons. The left stick is raw
/// (positive y is down). The game reads it through [`Input::stick_position`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Input {
    pub held: Buttons,
    /// Went down this tick. A second key bound to a held button counts too.
    pub pressed: Buttons,
    pub stick: (i16, i16),
}

impl Input {
    /// The left stick from -1 to 1 on each axis, as the original's framework
    /// gives it to the game. Each axis has a dead zone of its own, and what lies
    /// outside is stretched to the whole range, which turns the angle as well.
    pub fn stick_position(&self) -> (f32, f32) {
        const DEAD_ZONE: f32 = 7849.0 / 32768.0;
        // Rounded to f32 only where the original stores or returns a value.
        let axis = |raw: i16| {
            let value = (f64::from(raw) / f64::from(i16::MAX)) as f32;
            if value.abs() <= DEAD_ZONE {
                return 0.0;
            }
            let dead_zone = f64::from(DEAD_ZONE);
            let beyond = (f64::from(value) - dead_zone.copysign(f64::from(value))) as f32;
            ((f64::from(beyond) / (1.0 - dead_zone)) as f32).clamp(-1.0, 1.0)
        };
        (axis(self.stick.0), axis(self.stick.1))
    }

    /// What a menu should see, which steers by [`Button::Left`] and so on: the
    /// player can bind other keys to its directions than to the game's.
    pub fn for_menus(&self) -> Input {
        const DIRECTIONS: [(Button, Button); 4] = [
            (Button::MenuLeft, Button::Left),
            (Button::MenuRight, Button::Right),
            (Button::MenuUp, Button::Up),
            (Button::MenuDown, Button::Down),
        ];
        let turn = |buttons: Buttons| {
            let mut turned = buttons;
            for (menus, games) in DIRECTIONS {
                turned.0 &= !(1 << games as u8);
                if buttons.has(menus) {
                    turned.insert(games);
                }
            }
            turned
        };
        Input {
            held: turn(self.held),
            pressed: turn(self.pressed),
            stick: self.stick,
        }
    }
}

/// What the runtime should do after a tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    Continue,
    Quit,
}

/// A single controller request. Game ticks may produce more than one, and an
/// ongoing stronger pulse wins until its remaining time runs out.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vibration {
    strength: f32,
    seconds: f32,
}

impl Vibration {
    pub(crate) fn request(&mut self, strength: f32, seconds: f32) {
        if strength > self.strength || (strength == self.strength && seconds > self.seconds) {
            *self = Self { strength, seconds };
        }
    }

    pub(crate) fn bird(&mut self, kind: crate::fling_birds::Rumble) {
        use crate::fling_birds::Rumble::*;
        self.request(
            match kind {
                Light => 0.15,
                Strong => 1.0,
            },
            0.25,
        );
    }

    pub(crate) fn gem(&mut self, kind: crate::summit_gems::Rumble) {
        use crate::summit_gems::Rumble::*;
        match kind {
            Light => self.request(0.15, 0.1),
            Medium => self.request(0.4, 0.25),
        }
    }

    pub(crate) fn held(&mut self, kind: crate::holdables::Rumble) {
        use crate::holdables::Rumble::*;
        match kind {
            Climb => self.request(0.05, 0.1),
            Short => self.request(0.4, 0.1),
            Medium => self.request(0.4, 0.25),
        }
    }

    pub(crate) fn impact(&mut self, strong: bool, long: bool) {
        self.request(
            if strong { 1.0 } else { 0.4 },
            if long { 0.5 } else { 0.25 },
        );
    }

    pub(crate) fn wall_sound(&mut self, event: &str) {
        // Walls delays manual quakes until the breaker settles. Onset, unlike
        // the trigger itself, is emitted on the tick the quake actually starts.
        if event == "event:/new_content/game/10_farewell/quake_onset" {
            self.impact(false, false);
        }
    }

    #[cfg(any(feature = "display", test))]
    fn advance(&mut self, request: Self, amount: crate::settings::Rumble) -> Option<(f32, u32)> {
        self.seconds -= DELTA;
        let gain = amount.strength();
        if self.seconds <= 0.0 || gain == 0.0 {
            *self = Self::default();
        }
        let scaled = request.strength * gain;
        if scaled <= 0.0 {
            return None;
        }
        let previous = *self;
        self.request(scaled, request.seconds);
        (*self != previous).then_some((scaled, (request.seconds * 1000.0).round() as u32))
    }
}

#[cfg(test)]
mod vibration_tests {
    use super::*;
    use crate::settings::Rumble::*;

    #[test]
    fn pad_vibration_obeys_gain_duration_and_priority() {
        let mut active = Vibration::default();
        let mut quake = Vibration::default();
        quake.wall_sound("event:/new_content/game/10_farewell/quake_onset");
        assert_eq!(active.advance(quake, Off), None);
        assert_eq!(active.advance(quake, Half), Some((0.2, 250)));
        assert_eq!(active.advance(quake, On), Some((0.4, 250)));
        let mut strong = Vibration::default();
        strong.impact(true, true);
        strong.held(crate::holdables::Rumble::Climb);
        assert_eq!(active.advance(strong, On), Some((1.0, 500)));
        assert_eq!(active.advance(quake, On), None);
        for _ in 0..30 {
            active.advance(Vibration::default(), On);
        }
        assert_eq!(active.advance(quake, On), Some((0.4, 250)));
    }
}

pub trait Game {
    fn take_vibration(&mut self) -> Vibration {
        Vibration::default()
    }

    /// Advances exactly one [`TICK`]. Must depend only on `self` and `input`.
    fn tick(&mut self, input: &Input) -> Flow;

    /// The settings that the last tick changed and that are the window's to
    /// apply.
    fn take_changes(&mut self) -> Vec<Change> {
        Vec::new()
    }

    /// Draws the current state. The frame keeps its previous contents, so
    /// clear it first. Not called for every tick when the display lags.
    fn draw(&self, frame: &mut Frame);

    /// Notes where things are, for [`Game::draw_interpolated`]. Only called
    /// before a tick, and only if pictures between ticks are wanted.
    fn mark_motion(&mut self) {}

    /// Draws what moves `alpha` of the way from where it was at the mark, at 0,
    /// to where it is now, at 1. What went to another room, came back from a
    /// death or was put elsewhere is drawn where it is. The next tick must not
    /// be able to tell that this was called.
    fn draw_interpolated(&mut self, _alpha: f32, frame: &mut Frame) {
        self.draw(frame);
    }

    /// Stands in for [`Game::draw`] after a tick that nobody will see. Does what
    /// a draw does to the game's own state, if anything.
    fn skip_draw(&self) {}

    /// Appends tab-separated state (position, speed, room...) to a trace line.
    fn trace(&self, _line: &mut String) {}
}

/// A [`WIDTH`] x [`HEIGHT`] image of RGBA pixels, in rows from the top, and the
/// interface that goes over it.
pub struct Frame {
    pub pixels: Vec<[u8; 4]>,
    /// [`HUD_SCALE`] times the size, premultiplied. Empty until something draws
    /// on it, since most frames have no interface.
    hud: Image,
    /// Whether anything has drawn on `hud` since the last clear.
    has_hud: bool,
}

impl Default for Frame {
    fn default() -> Self {
        Frame {
            pixels: vec![[0, 0, 0, 255]; WIDTH * HEIGHT],
            hud: Image {
                width: (WIDTH * HUD_SCALE) as u32,
                height: (HEIGHT * HUD_SCALE) as u32,
                rgba: Vec::new(),
            },
            has_hud: false,
        }
    }
}

/// Puts a premultiplied colour over another. Works for see-through ones too.
pub fn blend(under: &mut [u8; 4], over: [u8; 4]) {
    let keep = 255 - u16::from(over[3]);
    for (under, over) in under.iter_mut().zip(over) {
        *under = over.saturating_add((u16::from(*under) * keep / 255) as u8);
    }
}

impl Frame {
    /// Fills the frame and empties the interface.
    pub fn clear(&mut self, color: [u8; 4]) {
        self.pixels.fill(color);
        self.has_hud = false;
    }

    /// The interface, to draw on.
    pub fn hud(&mut self) -> &mut Image {
        if !self.has_hud {
            self.has_hud = true;
            self.hud.rgba.clear();
            let pixels = WIDTH * HEIGHT * HUD_SCALE * HUD_SCALE;
            self.hud.rgba.resize(pixels * 4, 0);
        }
        &mut self.hud
    }

    /// Fades everything drawn so far to black. `amount` is from 0 to 1.
    pub fn darken(&mut self, amount: f32) {
        let keep = 256 - (amount.clamp(0.0, 1.0) * 256.0) as u32;
        if keep == 256 {
            return;
        }
        // The interface keeps its alpha, so that it goes on covering the frame.
        let hud = if self.has_hud {
            self.hud.rgba.as_chunks_mut::<4>().0
        } else {
            &mut []
        };
        for [r, g, b, _] in self.pixels.iter_mut().chain(hud) {
            for channel in [r, g, b] {
                *channel = (u32::from(*channel) * keep / 256) as u8;
            }
        }
    }

    /// The frame with its interface over it, at the interface's size. `None`
    /// if there is no interface: the frame itself then shows everything.
    pub fn with_hud(&self) -> Option<Image> {
        if !self.has_hud {
            return None;
        }
        let mut full = self.hud.clone();
        let rows = full.rgba.as_chunks_mut::<4>().0;
        for (y, row) in rows.chunks_exact_mut(WIDTH * HUD_SCALE).enumerate() {
            let below = &self.pixels[y / HUD_SCALE * WIDTH..][..WIDTH];
            let cells = row.as_chunks_mut::<HUD_SCALE>().0;
            for (over, below) in cells.iter_mut().zip(below) {
                // Most of the interface is clear, and shows what is below as is.
                if *over == [[0; 4]; HUD_SCALE] {
                    *over = [*below; HUD_SCALE];
                    continue;
                }
                for over in over {
                    let mut pixel = *below;
                    blend(&mut pixel, *over);
                    *over = pixel;
                }
            }
        }
        Some(full)
    }

    /// Draws one pixel over what is there. Colours are premultiplied, as the
    /// game's textures are stored. Points outside the frame are ignored, so
    /// callers can draw shapes that hang over the edge.
    pub fn blend(&mut self, x: i32, y: i32, color: [u8; 4]) {
        if (0..WIDTH as i32).contains(&x) && (0..HEIGHT as i32).contains(&y) {
            blend(&mut self.pixels[y as usize * WIDTH + x as usize], color);
        }
    }

    pub fn bytes(&self) -> &[u8] {
        self.pixels.as_flattened()
    }

    /// A hash of the frame without its interface: FNV-1a. Written out because std's hasher may change between releases,
    /// and traces have to stay comparable across toolchains.
    pub fn hash(&self) -> u64 {
        self.bytes()
            .iter()
            .fold(0xcbf2_9ce4_8422_2325, |hash, &byte| {
                (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
            })
    }

    /// Writes what a player would see as a binary PPM, which needs no image
    /// library.
    pub fn write_ppm(&self, out: &mut dyn Write) -> io::Result<()> {
        let full = self.with_hud();
        let (width, height, pixels) = match &full {
            Some(full) => (full.width, full.height, full.rgba.as_chunks::<4>().0),
            None => (WIDTH as u32, HEIGHT as u32, &self.pixels[..]),
        };
        write!(out, "P6\n{width} {height}\n255\n")?;
        let rgb: Vec<u8> = pixels.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
        out.write_all(&rgb)
    }
}

/// How a window shows the game. The default is as the original does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Presentation {
    /// Puts the interface over the picture, and scales both, on the graphics
    /// card. The picture itself is always drawn by the processor.
    pub gpu: bool,
    pub rate: Rate,
}

/// How often to draw. The game itself always runs at 60 ticks a second.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Rate {
    /// Once for each tick.
    #[default]
    Tick,
    /// As often as the display shows a picture, with those between ticks.
    Display,
    /// This many times a second.
    Limit(u32),
    Unlimited,
}

/// Finds `Content` in the game folder or in the macOS app. A path with neither
/// comes back as it is, since it should be `Content` itself.
pub(crate) fn content_root(path: &Path) -> PathBuf {
    [
        "Content",
        "Contents/Resources/Content",
        "Contents/MacOS/Content",
    ]
    .iter()
    .map(|nested| path.join(nested))
    .find(|nested| nested.is_dir())
    .unwrap_or_else(|| path.to_path_buf())
}

/// The player's own copy of the game's `Content` directory.
#[derive(Clone, Debug)]
pub struct Content {
    root: PathBuf,
    has_pixels: bool,
}

impl Content {
    /// Accepts the game folder, `Celeste.app` on macOS, or the `Content` folder
    /// in either. Checks the layout, so a wrong path fails here instead of
    /// midway through loading.
    pub fn open(path: &Path) -> Result<Content, String> {
        let root = content_root(path);
        for needed in ["Maps", "Graphics/Atlases"] {
            if !root.join(needed).is_dir() {
                return Err(format!(
                    "{} is not Celeste's content: it has no {needed} folder. \
                     Pass the folder that holds Celeste.exe, Celeste.app on macOS, \
                     or the Content folder in either.",
                    root.display()
                ));
            }
        }
        Ok(Content {
            root,
            has_pixels: true,
        })
    }

    /// For a run that never draws. Art keeps its names, frames and sizes, which
    /// play goes by, and its pixels stay on disk.
    pub fn without_pixels(self) -> Content {
        Content {
            has_pixels: false,
            ..self
        }
    }

    /// Opens the atlas of this name, with or without its pixels.
    pub fn atlas(&self, name: &str, format: AtlasFormat) -> Result<Atlas, String> {
        let path = self.atlases().join(format!("{name}.meta"));
        let atlas = Atlas::load(&path, format).map_err(|e| e.to_string())?;
        Ok(atlas.with_pixels(self.has_pixels))
    }

    /// `name` is a map file without its extension, such as `1-ForsakenCity`.
    pub fn map(&self, name: &str) -> PathBuf {
        self.root.join("Maps").join(format!("{name}.bin"))
    }

    pub fn atlases(&self) -> PathBuf {
        self.root.join("Graphics/Atlases")
    }

    pub fn root(&self) -> &Path {
        &self.root
    }
}

/// Recorded input: one [`Input`] per tick.
///
/// The text form has one line per run of identical input. Each line is a tick
/// count, then the held buttons, then `x=`/`y=` for the stick if it is off
/// centre. `+jump` means jump was also pressed on the first tick of the line;
/// it is only needed when the button was already held on the line before.
///
/// ```text
/// # walk right, then jump
/// 30 right
/// 12 right jump
/// ```
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Replay(pub Vec<Input>);

impl Replay {
    pub fn parse(text: &str) -> Result<Replay, String> {
        let mut ticks: Vec<Input> = Vec::new();
        for (index, line) in text.lines().enumerate() {
            let line = line.split('#').next().unwrap_or_default();
            let mut words = line.split_whitespace();
            let Some(count) = words.next() else { continue };
            let fail = |what: String| format!("line {}: {what}", index + 1);
            let count: u32 = count
                .parse()
                .map_err(|_| fail(format!("expected a tick count, found {count:?}")))?;
            let mut input = Input::default();
            for word in words {
                if let Some((axis @ ("x" | "y"), value)) = word.split_once('=') {
                    let value = value
                        .parse()
                        .map_err(|_| fail(format!("{word:?} is not a stick position")))?;
                    if axis == "x" {
                        input.stick.0 = value;
                    } else {
                        input.stick.1 = value;
                    }
                    continue;
                }
                let (name, again) = match word.strip_prefix('+') {
                    Some(name) => (name, true),
                    None => (word, false),
                };
                let (button, _) = Button::ALL
                    .into_iter()
                    .find(|(_, known)| *known == name)
                    .ok_or_else(|| fail(format!("unknown button {name:?}")))?;
                input.held.insert(button);
                if again {
                    input.pressed.insert(button);
                }
            }
            for _ in 0..count {
                let before = ticks.last().map_or(Buttons(0), |last| last.held);
                input.pressed.0 |= input.held.0 & !before.0;
                ticks.push(input);
                input.pressed = Buttons(0);
            }
        }
        Ok(Replay(ticks))
    }
}

impl fmt::Display for Replay {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let mut rest = &self.0[..];
        let mut before = Buttons(0);
        while let Some(first) = rest.first() {
            // A run continues while nothing changes and nothing is pressed.
            let same = |next: &&Input| {
                next.pressed.0 == 0 && next.held == first.held && next.stick == first.stick
            };
            let count = 1 + rest[1..].iter().take_while(same).count();
            write!(f, "{count}")?;
            for (button, name) in Button::ALL {
                if first.held.has(button) {
                    let again = first.pressed.has(button) && before.has(button);
                    write!(f, " {}{name}", if again { "+" } else { "" })?;
                }
            }
            for (axis, value) in [("x", first.stick.0), ("y", first.stick.1)] {
                if value != 0 {
                    write!(f, " {axis}={value}")?;
                }
            }
            writeln!(f)?;
            before = first.held;
            rest = &rest[count..];
        }
        Ok(())
    }
}

/// Runs `game` through `replay` as fast as it will go, with no window, clock
/// or SDL. Writes one line per tick: tick number, frame hash, then whatever
/// [`Game::trace`] adds. Returns the last frame.
pub fn run_headless(
    game: &mut dyn Game,
    replay: &Replay,
    trace: &mut dyn Write,
) -> io::Result<Frame> {
    let mut frame = Frame::default();
    replay_ticks(game, replay, trace, Some(&mut frame))?;
    Ok(frame)
}

/// As [`run_headless`], but never draws. The trace has zeros for the hash.
pub fn run_undrawn(game: &mut dyn Game, replay: &Replay, trace: &mut dyn Write) -> io::Result<()> {
    replay_ticks(game, replay, trace, None)
}

fn replay_ticks(
    game: &mut dyn Game,
    replay: &Replay,
    trace: &mut dyn Write,
    mut frame: Option<&mut Frame>,
) -> io::Result<()> {
    let mut line = String::new();
    for (index, input) in replay.0.iter().enumerate() {
        let flow = game.tick(input);
        let hash = if let Some(frame) = &mut frame {
            game.draw(frame);
            frame.hash()
        } else {
            game.skip_draw();
            0
        };
        line.clear();
        let _ = write!(line, "{}\t{hash:016x}", index + 1);
        let start = line.len();
        game.trace(&mut line);
        if line.len() > start {
            line.insert(start, '\t');
        }
        writeln!(trace, "{line}")?;
        if flow == Flow::Quit {
            break;
        }
    }
    trace.flush()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RandomError {
    NegativeMax,
    MinGreaterThanMax,
}

/// .NET's `System.Random`, including the subtractive generator and the
/// separate large-range path used by `Next(min, max)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Random {
    state: [i32; 55],
    index: usize,
}

impl Random {
    pub fn new(seed: i32) -> Random {
        // The supplied mscorlib special-cases int.MinValue before Math.Abs.
        let seed = if seed == i32::MIN { i32::MAX } else { seed.abs() };
        // .NET keeps slots 1 to 55 of a 56 slot array. Here slot n is n - 1.
        let mut state = [0; 55];
        let mut last = 161_803_398_i32.wrapping_sub(seed);
        let mut next = 1;
        state[54] = last;
        for step in 1..55 {
            let slot = 21 * step % 55 - 1;
            state[slot] = next;
            next = Self::subtract(last, next);
            last = state[slot];
        }
        for _ in 0..4 {
            for slot in 0..55 {
                state[slot] = Self::subtract(state[slot], state[(slot + 31) % 55]);
            }
        }
        Random { state, index: 0 }
    }

    fn subtract(a: i32, b: i32) -> i32 {
        let difference = a.wrapping_sub(b);
        if difference < 0 {
            difference.wrapping_add(i32::MAX)
        } else {
            difference
        }
    }

    /// `InternalSample`: any value from 0 up to but not including `i32::MAX`.
    pub fn next(&mut self) -> i32 {
        let mut value = Self::subtract(self.state[self.index], self.state[(self.index + 21) % 55]);
        if value == i32::MAX {
            value -= 1;
        }
        self.state[self.index] = value;
        self.index = (self.index + 1) % 55;
        value
    }

    /// `NextDouble`, using the constant in the supplied mscorlib.
    pub fn next_f64(&mut self) -> f64 {
        f64::from(self.next()) * 4.656_612_875_245_797E-10
    }

    /// `Calc.NextFloat`: the double is rounded once on return.
    pub fn next_f32(&mut self) -> f32 {
        self.next_f64() as f32
    }

    /// `Random.Next(maxValue)` for a nonnegative bound that fits in `usize`.
    pub fn below(&mut self, limit: usize) -> usize {
        (self.next_f64() * limit as f64) as usize
    }

    pub fn next_i32(&mut self, max: i32) -> Result<i32, RandomError> {
        if max < 0 {
            return Err(RandomError::NegativeMax);
        }
        Ok((self.next_f64() * f64::from(max)) as i32)
    }

    /// `Random.Next(minValue, maxValue)`, including the large-range draw.
    pub fn range_i32(&mut self, min: i32, max: i32) -> Result<i32, RandomError> {
        if min > max {
            return Err(RandomError::MinGreaterThanMax);
        }
        let span = i64::from(max) - i64::from(min);
        if span <= i64::from(i32::MAX) {
            return Ok((self.next_f64() * span as f64) as i32 + min);
        }
        let mut sample = self.next();
        if self.next() % 2 == 0 {
            sample = -sample;
        }
        let unit = (f64::from(sample) + 2_147_483_646.0) / 4_294_967_293.0;
        Ok(((unit * span as f64) as i64 + i64::from(min)) as i32)
    }

    /// `Calc.Range(float, float)`, with each IL float operation rounded.
    pub fn range_f32(&mut self, min: f32, max: f32) -> f32 {
        min + self.next_f32() * (max - min)
    }

    pub fn next_angle(&mut self) -> f32 {
        self.next_f32() * std::f32::consts::TAU
    }

    pub fn chance(&mut self, chance: f32) -> bool {
        self.next_f32() < chance
    }

    pub fn facing(&mut self) -> i32 {
        if self.next_f32() < 0.5 { -1 } else { 1 }
    }

    pub fn shake_vector(&mut self) -> (f32, f32) {
        const OFFSETS: [f32; 5] = [-1.0, -1.0, 0.0, 1.0, 1.0];
        (OFFSETS[self.below(5)], OFFSETS[self.below(5)])
    }

    pub fn shuffle<T>(&mut self, items: &mut [T]) {
        for last in (1..items.len()).rev() {
            items.swap(last, self.below(last + 1));
        }
    }
}

#[cfg(feature = "display")]
pub use display::Window;

#[cfg(feature = "display")]
mod display {
    use super::*;
    use sdl2::controller::{Axis, Button as Pad, GameController};
    use sdl2::event::Event;
    use sdl2::keyboard::Scancode;
    use sdl2::pixels::{Color, PixelFormatEnum};
    use sdl2::rect::Rect;
    use sdl2::render::{Texture, TextureCreator, WindowCanvas};
    use sdl2::video::{FullscreenType, WindowContext, WindowPos};
    use std::ops::Range;
    use std::time::Instant;

    use crate::menu::{Console, Pad as Make};
    use crate::settings::{Action, Key, PadButton, Settings};

    /// A physical control. Several can drive one [`Button`].
    #[derive(Clone, Copy, PartialEq)]
    pub(super) enum Control {
        Key(Scancode),
        Pad(Pad),
        /// A trigger or a stick pushed one way, `true` for right or down.
        /// Pressed past [`AXIS_POINT`].
        Axis(Axis, bool),
    }

    const AXIS_POINT: i32 = i16::MAX as i32 / 4;

    /// Which control drives which button.
    type Bindings = Vec<(Control, Button)>;

    /// Reads the player's bindings. Settings name keys by their place on a US
    /// keyboard, as scancodes do, so the layout does not matter.
    pub(super) fn bindings(settings: &Settings) -> Bindings {
        const ACTIONS: [(Action, Button); 17] = [
            (Action::Left, Button::Left),
            (Action::Right, Button::Right),
            (Action::Up, Button::Up),
            (Action::Down, Button::Down),
            (Action::Jump, Button::Jump),
            (Action::Dash, Button::Dash),
            (Action::Grab, Button::Grab),
            (Action::Talk, Button::Talk),
            (Action::Confirm, Button::Confirm),
            (Action::Cancel, Button::Cancel),
            (Action::Pause, Button::Pause),
            (Action::Journal, Button::Journal),
            (Action::DemoDash, Button::CrouchDash),
            (Action::MenuLeft, Button::MenuLeft),
            (Action::MenuRight, Button::MenuRight),
            (Action::MenuUp, Button::MenuUp),
            (Action::MenuDown, Button::MenuDown),
        ];
        // Escape pauses whatever the settings say, as in the original.
        let mut bindings = vec![(Control::Key(Scancode::Escape), Button::Pause)];
        for (action, button) in ACTIONS {
            let binding = settings.binding(action);
            let keys = binding.keys().iter().filter_map(|key| scancode(*key));
            bindings.extend(keys.map(|key| (Control::Key(key), button)));
            let steers = matches!(
                button,
                Button::Left
                    | Button::Right
                    | Button::Up
                    | Button::Down
                    | Button::MenuLeft
                    | Button::MenuRight
                    | Button::MenuUp
                    | Button::MenuDown
            );
            for control in binding.buttons().iter().filter_map(|pad| pad_control(*pad)) {
                // The left stick steers through `Input::stick`, which knows how
                // far it is pushed. A button too would make that all or nothing.
                let is_stick = matches!(control, Control::Axis(Axis::LeftX | Axis::LeftY, _));
                if !(steers && is_stick) {
                    bindings.push((control, button));
                }
            }
        }
        bindings
    }

    /// `None` for keys that only consoles or old keyboards have.
    fn scancode(key: Key) -> Option<Scancode> {
        // SDL names most keys as XNA does. The rest are listed here.
        let name = match key {
            Key::Back => "Backspace",
            Key::Enter => "Return",
            Key::PageUp => "PageUp",
            Key::PageDown => "PageDown",
            Key::LeftShift => "Left Shift",
            Key::RightShift => "Right Shift",
            Key::LeftControl => "Left Ctrl",
            Key::RightControl => "Right Ctrl",
            Key::LeftAlt => "Left Alt",
            Key::RightAlt => "Right Alt",
            Key::LeftWindows => "Left GUI",
            Key::RightWindows => "Right GUI",
            Key::NumLock => "Numlock",
            Key::Scroll => "ScrollLock",
            Key::Multiply => "Keypad *",
            Key::Add => "Keypad +",
            Key::Subtract => "Keypad -",
            Key::Decimal => "Keypad .",
            Key::Divide => "Keypad /",
            Key::OemSemicolon => ";",
            Key::OemPlus => "=",
            Key::OemComma => ",",
            Key::OemMinus => "-",
            Key::OemPeriod => ".",
            Key::OemQuestion => "/",
            Key::OemTilde => "`",
            Key::OemOpenBrackets => "[",
            Key::OemCloseBrackets => "]",
            Key::OemPipe => "\\",
            Key::OemQuotes => "'",
            _ => match key.name().split_at(1) {
                // D0 to D9, and NumPad0 to NumPad9.
                ("D", digit) if digit.len() == 1 => digit,
                ("N", rest) if rest.starts_with("umPad") => {
                    return Scancode::from_name(&format!("Keypad {}", &rest[5..]));
                }
                _ => key.name(),
            },
        };
        Scancode::from_name(name)
    }

    /// `None` for buttons that SDL's game controllers do not report.
    fn pad_control(button: PadButton) -> Option<Control> {
        use PadButton as P;
        Some(match button {
            P::DPadUp => Control::Pad(Pad::DPadUp),
            P::DPadDown => Control::Pad(Pad::DPadDown),
            P::DPadLeft => Control::Pad(Pad::DPadLeft),
            P::DPadRight => Control::Pad(Pad::DPadRight),
            P::Start => Control::Pad(Pad::Start),
            P::Back => Control::Pad(Pad::Back),
            P::BigButton => Control::Pad(Pad::Guide),
            P::LeftStick => Control::Pad(Pad::LeftStick),
            P::RightStick => Control::Pad(Pad::RightStick),
            P::LeftShoulder => Control::Pad(Pad::LeftShoulder),
            P::RightShoulder => Control::Pad(Pad::RightShoulder),
            P::A => Control::Pad(Pad::A),
            P::B => Control::Pad(Pad::B),
            P::X => Control::Pad(Pad::X),
            P::Y => Control::Pad(Pad::Y),
            P::Misc1EXT => Control::Pad(Pad::Misc1),
            P::Paddle1EXT => Control::Pad(Pad::Paddle1),
            P::Paddle2EXT => Control::Pad(Pad::Paddle2),
            P::Paddle3EXT => Control::Pad(Pad::Paddle3),
            P::Paddle4EXT => Control::Pad(Pad::Paddle4),
            P::TouchPadEXT => Control::Pad(Pad::Touchpad),
            P::LeftTrigger => Control::Axis(Axis::TriggerLeft, true),
            P::RightTrigger => Control::Axis(Axis::TriggerRight, true),
            P::LeftThumbstickLeft => Control::Axis(Axis::LeftX, false),
            P::LeftThumbstickRight => Control::Axis(Axis::LeftX, true),
            P::LeftThumbstickUp => Control::Axis(Axis::LeftY, false),
            P::LeftThumbstickDown => Control::Axis(Axis::LeftY, true),
            P::RightThumbstickLeft => Control::Axis(Axis::RightX, false),
            P::RightThumbstickRight => Control::Axis(Axis::RightX, true),
            P::RightThumbstickUp => Control::Axis(Axis::RightY, false),
            P::RightThumbstickDown => Control::Axis(Axis::RightY, true),
        })
    }

    /// Turns SDL events into one [`Input`] per tick.
    ///
    /// A press stays `fresh` until a tick has read it, so a tap that starts and
    /// ends between two ticks still reaches the game.
    pub(super) struct Controls {
        bound: Vec<Bound>,
        /// Every control that is down, bound or not.
        down: Vec<Control>,
        stick: (i16, i16),
        pad: Option<GameController>,
        vibration: Vibration,
    }

    struct Bound {
        control: Control,
        button: Button,
        is_down: bool,
        is_fresh: bool,
    }

    impl Controls {
        pub(super) fn new(settings: &Settings) -> Controls {
            let bound = |(control, button)| Bound {
                control,
                button,
                is_down: false,
                is_fresh: false,
            };
            Controls {
                bound: bindings(settings).into_iter().map(bound).collect(),
                down: Vec::new(),
                stick: (0, 0),
                pad: None,
                vibration: Vibration::default(),
            }
        }

        /// Takes on new bindings. What is held stays held, without a new press.
        pub(super) fn rebind(&mut self, settings: &Settings) {
            let bound = |(control, button)| Bound {
                control,
                button,
                is_down: self.down.contains(&control),
                is_fresh: false,
            };
            self.bound = bindings(settings).into_iter().map(bound).collect();
        }

        /// `strength` is from 0 to 1.
        fn rumble(&mut self, strength: f32, milliseconds: u32) {
            if let Some(pad) = &mut self.pad {
                let strength = (strength * f32::from(u16::MAX)) as u16;
                // Not every controller can.
                let _ = pad.set_rumble(strength, strength, milliseconds);
            }
        }

        /// Tells the menus which control went down or up.
        fn report(control: Control, is_down: bool, console: &Console) {
            if let Control::Key(code) = control {
                let key = Key::ALL.iter().find(|&&key| scancode(key) == Some(code));
                key.inspect(|&&key| console.key(key, is_down));
            } else {
                let is_it = |&&pad: &&PadButton| pad_control(pad) == Some(control);
                let button = PadButton::ALL.iter().find(is_it);
                button.inspect(|&&button| console.button(button, is_down));
            }
        }

        fn set(&mut self, control: Control, is_down: bool, console: &Console) {
            // A stick reports every small move, but only crossing the point counts.
            if self.down.contains(&control) != is_down {
                self.down.retain(|other| *other != control);
                if is_down {
                    self.down.push(control);
                }
                Self::report(control, is_down, console);
            }
            for bound in self.bound.iter_mut().filter(|b| b.control == control) {
                bound.is_fresh |= is_down && !bound.is_down;
                bound.is_down = is_down;
            }
        }

        /// Uses the first controller that opens. A second one is ignored until
        /// the first is unplugged, so two pads cannot fight over one player.
        fn connect(&mut self, pads: &sdl2::GameControllerSubsystem, console: &Console) {
            if self.pad.is_none() {
                self.pad = (0..pads.num_joysticks().unwrap_or(0))
                    .filter(|&index| pads.is_game_controller(index))
                    .find_map(|index| pads.open(index).ok());
                let make = |pad: &GameController| {
                    let numbers = (pad.vendor_id(), pad.product_id());
                    Make::identify(numbers.0.unwrap_or(0), numbers.1.unwrap_or(0))
                };
                console.connect(self.pad.as_ref().map(make));
            }
        }

        fn is_ours(&self, which: u32) -> bool {
            self.pad
                .as_ref()
                .is_some_and(|pad| pad.instance_id() == which)
        }

        pub(super) fn handle(
            &mut self,
            event: &Event,
            pads: &sdl2::GameControllerSubsystem,
            console: &Console,
        ) {
            match *event {
                Event::KeyDown {
                    scancode: Some(key),
                    repeat: false,
                    ..
                } => {
                    self.set(Control::Key(key), true, console);
                }
                Event::KeyUp {
                    scancode: Some(key),
                    ..
                } => self.set(Control::Key(key), false, console),
                Event::ControllerDeviceAdded { .. } => self.connect(pads, console),
                Event::ControllerDeviceRemoved { which, .. } if self.is_ours(which) => {
                    // SDL sends no release for what was held at the unplug.
                    for bound in &mut self.bound {
                        bound.is_down &= matches!(bound.control, Control::Key(_));
                    }
                    self.down
                        .retain(|control| matches!(control, Control::Key(_)));
                    self.stick = (0, 0);
                    self.pad = None;
                    self.vibration = Vibration::default();
                    self.connect(pads, console);
                }
                Event::ControllerButtonDown { which, button, .. } if self.is_ours(which) => {
                    self.set(Control::Pad(button), true, console);
                }
                Event::ControllerButtonUp { which, button, .. } if self.is_ours(which) => {
                    self.set(Control::Pad(button), false, console);
                }
                Event::ControllerAxisMotion {
                    which, axis, value, ..
                } if self.is_ours(which) => {
                    match axis {
                        Axis::LeftX => self.stick.0 = value,
                        Axis::LeftY => self.stick.1 = value,
                        _ => {}
                    }
                    let value = i32::from(value);
                    self.set(Control::Axis(axis, true), value > AXIS_POINT, console);
                    self.set(Control::Axis(axis, false), value < -AXIS_POINT, console);
                }
                _ => {}
            }
        }

        /// The input for the next tick.
        pub(super) fn take(&mut self) -> Input {
            let mut input = Input {
                stick: self.stick,
                ..Input::default()
            };
            for bound in &mut self.bound {
                if bound.is_down || bound.is_fresh {
                    input.held.insert(bound.button);
                }
                if std::mem::take(&mut bound.is_fresh) {
                    input.pressed.insert(bound.button);
                }
            }
            input
        }
    }

    /// Holds SDL. Create it before a game that plays sound through SDL, so that
    /// the game is dropped first.
    pub struct Window {
        sdl: sdl2::Sdl,
    }

    impl Window {
        pub fn new() -> Result<Window, String> {
            Ok(Window { sdl: sdl2::init()? })
        }

        /// The size of the main display. It limits the size of the window.
        pub fn display_size(&self) -> Result<(i32, i32), String> {
            let mode = self.sdl.video()?.desktop_display_mode(0)?;
            Ok((mode.w, mode.h))
        }

        /// Runs `game` in a window until it quits or the player closes it.
        /// Returns the input of every tick, ready for [`run_headless`].
        pub fn run(
            &self,
            game: &mut dyn Game,
            title: &str,
            console: &Console,
            presentation: Presentation,
        ) -> Result<Replay, String> {
            run(&self.sdl, game, title, console, presentation)
        }
    }

    /// Where the picture goes: as large as fits, less a border of `padding`.
    fn picture(output: (u32, u32), padding: i32) -> Rect {
        let (width, height) = (output.0 as i32, output.1 as i32);
        let (across, down) = (WIDTH as i32, HEIGHT as i32);
        let (w, h) = if width * down > height * across {
            (height * across / down, height)
        } else {
            (width, width * down / across)
        };
        let (w, h) = (w - padding * 2, h - h * padding * 2 / w.max(1));
        let corner = ((width - w) / 2, (height - h) / 2);
        Rect::new(corner.0, corner.1, w.max(1) as u32, h.max(1) as u32)
    }

    /// Applies a setting that [`Game::take_changes`] reports.
    fn apply(
        change: &Change,
        settings: &Settings,
        controls: &mut Controls,
        canvas: &mut WindowCanvas,
    ) -> Result<(), String> {
        match change {
            Change::Bindings => controls.rebind(settings),
            Change::Rumble => controls.rumble(settings.rumble.strength() * 0.4, 250),
            Change::Screen if settings.fullscreen => {
                canvas
                    .window_mut()
                    .set_fullscreen(FullscreenType::Desktop)?;
            }
            Change::Screen => {
                let window = canvas.window_mut();
                window.set_fullscreen(FullscreenType::Off)?;
                let (width, height) = settings.window_size();
                window
                    .set_size(width as u32, height as u32)
                    .map_err(|e| e.to_string())?;
                window.set_position(WindowPos::Centered, WindowPos::Centered);
            }
            Change::Vsync => {
                // SAFETY: the canvas owns the renderer and outlives the call.
                // A driver without the choice keeps what it has.
                unsafe { sdl2::sys::SDL_RenderSetVSync(canvas.raw(), settings.vsync.into()) };
            }
            // The loop reads the border for every frame. The rest is the game's.
            _ => {}
        }
        Ok(())
    }

    /// What `--gpu` keeps on the graphics card.
    pub(super) struct Card<'a> {
        picture: Texture<'a>,
        interface: Texture<'a>,
        /// Both together, at the interface's size.
        both: Texture<'a>,
        /// The rows of `interface` that are not clear.
        used: Range<usize>,
    }

    // SDL gives composed blend modes numbers of their own, which its Rust enum
    // for them cannot hold.
    unsafe extern "C" {
        fn SDL_ComposeCustomBlendMode(
            from: u32,
            to: u32,
            how: u32,
            alpha_from: u32,
            alpha_to: u32,
            alpha_how: u32,
        ) -> u32;
        fn SDL_SetTextureBlendMode(texture: *mut sdl2::sys::SDL_Texture, mode: u32) -> i32;
    }

    impl<'a> Card<'a> {
        pub(super) fn new(
            canvas: &WindowCanvas,
            textures: &'a TextureCreator<WindowContext>,
        ) -> Result<Card<'a>, String> {
            use sdl2::sys::{SDL_BlendFactor as Factor, SDL_BlendOperation as How};
            let info = canvas.info();
            let software = sdl2::sys::SDL_RendererFlags::SDL_RENDERER_SOFTWARE as u32;
            if info.flags & software != 0 || !canvas.render_target_supported() {
                return Err(format!("the {} renderer has no graphics card", info.name));
            }
            let format = PixelFormatEnum::RGBA32;
            let (width, height) = (WIDTH as u32, HEIGHT as u32);
            let (wide, high) = (width * HUD_SCALE as u32, height * HUD_SCALE as u32);
            let failed = |e: sdl2::render::TextureValueError| e.to_string();
            let picture = textures
                .create_texture_streaming(format, width, height)
                .map_err(failed)?;
            let mut interface = textures
                .create_texture_streaming(format, wide, high)
                .map_err(failed)?;
            let mut both = textures
                .create_texture_target(format, wide, high)
                .map_err(failed)?;
            both.set_scale_mode(sdl2::render::ScaleMode::Linear);
            // As `blend`: colours are premultiplied.
            let one = Factor::SDL_BLENDFACTOR_ONE as u32;
            let rest = Factor::SDL_BLENDFACTOR_ONE_MINUS_SRC_ALPHA as u32;
            let add = How::SDL_BLENDOPERATION_ADD as u32;
            // SAFETY: plain numbers, and a texture that outlives the call.
            let is_set = unsafe {
                let over = SDL_ComposeCustomBlendMode(one, rest, add, one, rest, add);
                SDL_SetTextureBlendMode(interface.raw(), over) == 0
            };
            if !is_set {
                return Err(format!("the {} renderer cannot blend the interface", info.name));
            }
            let clear = vec![0; (wide * high * 4) as usize];
            interface
                .update(None, &clear, wide as usize * 4)
                .map_err(|e| e.to_string())?;
            eprintln!("strawberry: --gpu uses the {} renderer", info.name);
            Ok(Card {
                picture,
                interface,
                both,
                used: 0..0,
            })
        }

        /// Puts a frame with an interface on the canvas.
        pub(super) fn show(
            &mut self,
            canvas: &mut WindowCanvas,
            frame: &Frame,
            place: Rect,
        ) -> Result<(), String> {
            let failed = |e: sdl2::render::UpdateTextureError| e.to_string();
            self.picture
                .update(None, frame.bytes(), WIDTH * 4)
                .map_err(failed)?;
            // Only the rows in use now, or in the last frame, have to go there.
            const ROW: usize = WIDTH * HUD_SCALE * 4;
            let rows = || frame.hud.rgba.chunks_exact(ROW);
            let is_used = |row: &[u8]| row.as_chunks::<8>().0.iter().any(|it| *it != [0; 8]);
            let used = match rows().position(is_used) {
                Some(first) => first..rows().rposition(is_used).unwrap_or(first) + 1,
                None => 0..0,
            };
            let changed = match (used.is_empty(), self.used.is_empty()) {
                (_, true) => used.clone(),
                (true, _) => self.used.clone(),
                _ => used.start.min(self.used.start)..used.end.max(self.used.end),
            };
            if !changed.is_empty() {
                let (top, high) = (changed.start as i32, changed.len() as u32);
                let area = Rect::new(0, top, (WIDTH * HUD_SCALE) as u32, high);
                self.interface
                    .update(area, &frame.hud.rgba[changed.start * ROW..], ROW)
                    .map_err(failed)?;
            }
            self.used = used;

            let (picture, interface) = (&self.picture, &self.interface);
            let mut result = Ok(());
            canvas
                .with_texture_canvas(&mut self.both, |canvas| {
                    result = canvas
                        .copy(picture, None, None)
                        .and_then(|()| canvas.copy(interface, None, None));
                })
                .map_err(|e| e.to_string())?;
            result?;
            canvas.clear();
            canvas.copy(&self.both, None, place)
        }
    }

    fn run(
        sdl: &sdl2::Sdl,
        game: &mut dyn Game,
        title: &str,
        console: &Console,
        presentation: Presentation,
    ) -> Result<Replay, String> {
        let mut controls = Controls::new(&console.settings.borrow());
        let video = sdl.video()?;
        let pads = sdl.game_controller()?;
        let (width, height) = (WIDTH as u32, HEIGHT as u32);
        let builder = {
            let settings = console.settings.borrow();
            let (width, height) = settings.window_size();
            let mut builder = video.window(title, width as u32, height as u32);
            builder.position_centered().resizable();
            // From the start, so that no small window flashes up first.
            if settings.fullscreen {
                builder.fullscreen_desktop();
            }
            builder
        };
        let window = builder
            .build()
            .map_err(|e| format!("cannot open a window: {e}"))?;
        let mut canvas = window
            .into_canvas()
            .build()
            .map_err(|e| format!("cannot start the renderer: {e}"))?;
        apply(
            &Change::Vsync,
            &console.settings.borrow(),
            &mut controls,
            &mut canvas,
        )?;
        let between_ticks = presentation.rate != Rate::Tick;
        // How long a picture stays, if it is not the display that decides.
        let mut period = None;
        if between_ticks {
            let vsync = presentation.rate == Rate::Display && console.settings.borrow().vsync;
            // SAFETY: the canvas owns the renderer and outlives the call.
            let is_set = unsafe { sdl2::sys::SDL_RenderSetVSync(canvas.raw(), vsync.into()) } == 0;
            period = match presentation.rate {
                Rate::Limit(rate) => Some(rate),
                Rate::Display if !(vsync && is_set) => {
                    Some(canvas.window().display_mode()?.refresh_rate.max(60) as u32)
                }
                _ => None,
            }
            .map(|rate| Duration::from_secs(1) / rate);
        }
        canvas.set_draw_color(Color::BLACK);
        let textures = canvas.texture_creator();
        let mut screen = textures
            .create_texture_streaming(PixelFormatEnum::RGBA32, width, height)
            .map_err(|e| e.to_string())?;
        let scale = HUD_SCALE as u32;
        let mut full_screen = textures
            .create_texture_streaming(PixelFormatEnum::RGBA32, width * scale, height * scale)
            .map_err(|e| e.to_string())?;
        // Text suffers from being shrunk by dropping pixels.
        full_screen.set_scale_mode(sdl2::render::ScaleMode::Linear);

        let mut card = match presentation.gpu {
            true => Card::new(&canvas, &textures)
                .inspect_err(|e| eprintln!("strawberry: {e}. Going on without --gpu"))
                .ok(),
            false => None,
        };

        let mut events = sdl.event_pump()?;
        let mut frame = Frame::default();
        let mut replay = Replay::default();
        let mut due = Instant::now();
        let mut next_picture = due;
        loop {
            // Sleep first: input is then read as late as possible before the
            // tick, and the loop idles on displays with no working vsync.
            let wake = if between_ticks { next_picture } else { due };
            std::thread::sleep(wake.saturating_duration_since(Instant::now()));
            if let Some(period) = period {
                // After a delay, go on from now instead of catching up.
                next_picture = (next_picture + period).max(Instant::now());
            }
            for event in events.poll_iter() {
                if let Event::Quit { .. } = event {
                    return Ok(replay);
                }
                controls.handle(&event, &pads, console);
            }

            let mut ran = 0;
            while due <= Instant::now() {
                if ran == MAX_CATCH_UP {
                    due = Instant::now() + TICK;
                    break;
                }
                let input = controls.take();
                replay.0.push(input);
                if between_ticks {
                    game.mark_motion();
                }
                if game.tick(&input) == Flow::Quit {
                    return Ok(replay);
                }
                let pulse = game.take_vibration();
                if controls.pad.is_some()
                    && let Some((strength, millis)) = controls
                        .vibration
                        .advance(pulse, console.settings.borrow().rumble)
                {
                    controls.rumble(strength, millis);
                }
                for change in game.take_changes() {
                    if between_ticks && matches!(change, Change::Vsync) {
                        // The rate has settled that until the next start.
                        continue;
                    }
                    apply(
                        &change,
                        &console.settings.borrow(),
                        &mut controls,
                        &mut canvas,
                    )?;
                }
                due += TICK;
                ran += 1;
            }

            if between_ticks {
                // The last tick was that long before the next one is due.
                let left = due.saturating_duration_since(Instant::now());
                let alpha = 1.0 - left.as_secs_f32() / TICK.as_secs_f32();
                game.draw_interpolated(alpha.clamp(0.0, 1.0), &mut frame);
            } else {
                game.draw(&mut frame);
            }
            let padding = console.settings.borrow().view_padding();
            let place = picture(canvas.output_size()?, padding);
            if let Some(card) = card.as_mut().filter(|_| frame.has_hud) {
                card.show(&mut canvas, &frame, place)?;
            } else {
                let full = frame.with_hud();
                let (texture, bytes, width) = match &full {
                    Some(full) => (&mut full_screen, &full.rgba[..], WIDTH * HUD_SCALE),
                    None => (&mut screen, frame.bytes(), WIDTH),
                };
                texture
                    .update(None, bytes, width * 4)
                    .map_err(|e| e.to_string())?;
                canvas.clear();
                canvas.copy(texture, None, place)?;
            }
            canvas.present();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_opens_from_a_game_folder_an_app_or_itself() {
        let root = std::env::temp_dir().join(format!("strawberry-content-{}", std::process::id()));
        for (game, nested) in [
            ("game", "Content"),
            ("Celeste.app", "Contents/Resources/Content"),
            ("Old.app", "Contents/MacOS/Content"),
        ] {
            let game = root.join(game);
            let content = game.join(nested);
            assert!(Content::open(&game).is_err());
            std::fs::create_dir_all(content.join("Maps")).unwrap();
            std::fs::create_dir_all(content.join("Graphics/Atlases")).unwrap();
            assert_eq!(Content::open(&game).unwrap().root(), content);
            assert_eq!(Content::open(&content).unwrap().root(), content);
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_stick_leaves_out_its_dead_zone_and_stretches_the_rest() {
        let at = |x, y| Input { stick: (x, y), ..Input::default() }.stick_position();
        assert_eq!(at(7848, -7848), (0.0, 0.0));
        assert!(at(7849, 0).0 > 0.0);
        assert_eq!(at(i16::MAX, i16::MIN), (1.0, -1.0));
        // Half of the range beyond the dead zone, not half of the whole.
        let (x, y) = at(20308, -20308);
        assert!((x - 0.5).abs() < 1e-4 && y == -x, "{x} {y}");
        // The same place without the dead zone would point 20 degrees up.
        let (x, y) = at(30000, -10919);
        let degrees = (-y).atan2(x).to_degrees();
        assert!((degrees - 7.9).abs() < 0.1, "{degrees}");
    }

    #[test]
    fn a_copy_with_a_running_script_does_not_count() {
        let script = || -> std::pin::Pin<Box<dyn Routine>> { Box::pin(std::future::ready(())) };
        assert!(copy_whole(|| vec![script(), script()].len()).is_some());
        let scripts = vec![script()];
        assert!(copy_whole(|| scripts.clone()).is_none());
        assert!(copy_whole(|| vec![1].clone()).is_some());
        assert!(copy_whole(|| Once(Some(1)).clone()).is_none());
        assert!(copy_whole(|| Once::<i32>(None).clone()).is_some());
    }

    #[test]
    fn an_undrawn_run_has_the_same_trace_but_for_the_hash() {
        let replay = Replay::parse("30 right\n5 right jump\n9").unwrap();
        let (mut drawn, mut undrawn) = (Vec::new(), Vec::new());
        run_headless(&mut Dot::default(), &replay, &mut drawn).unwrap();
        run_undrawn(&mut Dot::default(), &replay, &mut undrawn).unwrap();
        let (drawn, undrawn) = (
            String::from_utf8(drawn).unwrap(),
            String::from_utf8(undrawn).unwrap(),
        );
        assert_eq!(drawn.lines().count(), 44);
        for (drawn, undrawn) in drawn.lines().zip(undrawn.lines()) {
            let mut drawn: Vec<_> = drawn.split('\t').collect();
            assert_ne!(drawn[1], "0000000000000000");
            drawn[1] = "0000000000000000";
            assert_eq!(undrawn, drawn.join("\t"));
        }
    }

    #[test]
    fn the_interface_lies_over_the_enlarged_picture() {
        let mut frame = Frame::default();
        frame.clear([100, 50, 10, 255]);
        assert!(frame.with_hud().is_none());
        // One solid pixel, one half clear, and the rest clear.
        frame.hud().rgba[..8].copy_from_slice(&[9, 8, 7, 255, 40, 0, 0, 128]);
        let full = frame.with_hud().unwrap();
        let pixels = full.rgba.as_chunks::<4>().0;
        assert_eq!(pixels[0], [9, 8, 7, 255]);
        assert_eq!(pixels[1], [89, 24, 4, 255]);
        assert!(pixels[2..].iter().all(|pixel| *pixel == [100, 50, 10, 255]));
    }

    /// Moves a dot, so that both the frame and the trace depend on every input.
    #[derive(Default)]
    struct Dot {
        x: i32,
        presses: u32,
    }

    impl Game for Dot {
        fn tick(&mut self, input: &Input) -> Flow {
            self.x += i32::from(input.held.has(Button::Right)) + i32::from(input.stick.0 / 16_000);
            self.presses += u32::from(input.pressed.has(Button::Jump));
            if input.pressed.has(Button::Pause) {
                Flow::Quit
            } else {
                Flow::Continue
            }
        }

        fn draw(&self, frame: &mut Frame) {
            frame.clear([0, 0, 0, 255]);
            frame.blend(self.x, 0, [255; 4]);
        }

        fn trace(&self, line: &mut String) {
            let _ = write!(line, "{}\t{}", self.x, self.presses);
        }
    }

    const SCRIPT: &str = "3 right\n2 right jump\n1 right +jump x=-16000\n4\n1 pause\n5 right\n";

    fn reference_random(seed: i32) -> ([i32; 56], usize, usize) {
        let mut seeds = [0; 56];
        let mut mj = 161_803_398_i32.wrapping_sub(if seed == i32::MIN { i32::MAX } else { seed.abs() });
        seeds[55] = mj;
        let mut mk = 1;
        for i in 1..55 {
            let ii = 21 * i % 55;
            seeds[ii] = mk;
            mk = mj.wrapping_sub(mk);
            if mk < 0 {
                mk = mk.wrapping_add(i32::MAX);
            }
            mj = seeds[ii];
        }
        for _ in 1..5 {
            for k in 1..56 {
                seeds[k] = seeds[k].wrapping_sub(seeds[1 + (k + 30) % 55]);
                if seeds[k] < 0 {
                    seeds[k] = seeds[k].wrapping_add(i32::MAX);
                }
            }
        }
        (seeds, 0, 21)
    }

    fn reference_next(state: &mut ([i32; 56], usize, usize)) -> i32 {
        let (seeds, next, nextp) = state;
        *next = if *next + 1 >= 56 { 1 } else { *next + 1 };
        *nextp = if *nextp + 1 >= 56 { 1 } else { *nextp + 1 };
        let mut value = seeds[*next].wrapping_sub(seeds[*nextp]);
        if value == i32::MAX {
            value -= 1;
        }
        if value < 0 {
            value = value.wrapping_add(i32::MAX);
        }
        seeds[*next] = value;
        value
    }

    #[test]
    fn random_matches_reference_seeds_and_large_ranges() {
        for seed in [0, 1, -1, 42, i32::MAX, i32::MIN] {
            let mut actual = Random::new(seed);
            let mut expected = reference_random(seed);
            for _ in 0..128 {
                assert_eq!(actual.next(), reference_next(&mut expected), "seed {seed}");
            }
        }

        let mut actual = Random::new(7);
        let mut expected = reference_random(7);
        let first = reference_next(&mut expected);
        let second = reference_next(&mut expected);
        let signed = if second % 2 == 0 { -first } else { first };
        let unit = (f64::from(signed) + 2_147_483_646.0) / 4_294_967_293.0;
        let span = i64::from(i32::MAX) - i64::from(i32::MIN);
        let expected_range = ((unit * span as f64) as i64 + i64::from(i32::MIN)) as i32;
        assert_eq!(actual.range_i32(i32::MIN, i32::MAX), Ok(expected_range));
        assert_eq!(actual.next(), reference_next(&mut expected));
        assert_eq!(actual.range_i32(2, 1), Err(RandomError::MinGreaterThanMax));
        assert_eq!(actual.next_i32(-1), Err(RandomError::NegativeMax));
    }

    #[test]
    fn random_helpers_keep_draw_order_and_float_rounding() {
        let mut actual = Random::new(42);
        let mut expected = reference_random(42);
        let mut sample = || reference_next(&mut expected) as f64 * 4.656_612_875_245_797E-10;
        assert_eq!(actual.next_f64(), sample());
        assert_eq!(actual.next_f32(), sample() as f32);
        assert_eq!(actual.next_angle(), sample() as f32 * std::f32::consts::TAU);
        assert_eq!(actual.chance(0.5), (sample() as f32) < 0.5);
        assert_eq!(actual.facing(), if (sample() as f32) < 0.5 { -1 } else { 1 });
        assert_eq!(actual.range_f32(-3.0, 7.0), -3.0 + (sample() as f32) * (7.0 - -3.0));

        const OFFSETS: [f32; 5] = [-1.0, -1.0, 0.0, 1.0, 1.0];
        let x = OFFSETS[(sample() * 5.0) as usize];
        let y = OFFSETS[(sample() * 5.0) as usize];
        assert_eq!(actual.shake_vector(), (x, y));

        let mut items: Vec<i32> = (0..8).collect();
        let mut expected_items = items.clone();
        for last in (1..expected_items.len()).rev() {
            expected_items.swap(last, (sample() * (last + 1) as f64) as usize);
        }
        actual.shuffle(&mut items);
        assert_eq!(items, expected_items);
        let mut empty: [i32; 0] = [];
        actual.shuffle(&mut empty);
        assert_eq!(actual.next(), reference_next(&mut expected));
    }

    #[test]
    fn replay_text_round_trips() {
        let replay = Replay::parse(SCRIPT).unwrap();
        assert_eq!(replay.0.len(), 16);
        assert_eq!(replay.to_string(), SCRIPT);
        assert_eq!(Replay::parse("# note\n\n2 # idle").unwrap().0.len(), 2);
        assert_eq!(
            Replay::parse("1\n2 jmp").unwrap_err(),
            "line 2: unknown button \"jmp\""
        );
    }

    #[test]
    fn headless_runs_repeat_exactly_and_stop_on_quit() {
        let replay = Replay::parse(SCRIPT).unwrap();
        let run = || {
            let mut trace = Vec::new();
            run_headless(&mut Dot::default(), &replay, &mut trace).unwrap();
            String::from_utf8(trace).unwrap()
        };
        let trace = run();
        assert_eq!(trace, run());
        assert_eq!(trace.lines().count(), 11);
        // Five steps right, one cancelled by the stick, and two jump presses.
        assert!(trace.ends_with("\t5\t2\n"), "{trace}");
    }

    /// Sends real SDL events, including from a virtual controller, through the
    /// same path a player's input takes.
    #[cfg(feature = "display")]
    #[test]
    fn sdl_input_reaches_the_next_tick() {
        use crate::menu::Console;
        use crate::settings;
        use sdl2::event::Event;
        use sdl2::keyboard::{Mod, Scancode};
        use sdl2::sys;

        sdl2::hint::set("SDL_VIDEODRIVER", "dummy");
        sdl2::hint::set("SDL_JOYSTICK_ALLOW_BACKGROUND_EVENTS", "1");
        let sdl = sdl2::init().unwrap();
        let _video = sdl.video().unwrap();
        let pads = sdl.game_controller().unwrap();
        let queue = sdl.event().unwrap();
        let mut events = sdl.event_pump().unwrap();
        let host = settings::Host {
            display: (1920, 1080),
            translate: &|key| key,
        };
        let mut settings = settings::Settings::new(host);
        assert!(settings.clear::<settings::Key>(settings::Action::Jump));
        assert!(settings.bind(settings::Action::Jump, settings::Key::Space));
        let console = Console::new(settings, None);
        let mut controls = display::Controls::new(&console.settings.borrow());
        let mut next = || {
            for event in events.poll_iter() {
                controls.handle(&event, &pads, &console);
            }
            controls.take()
        };
        let key = |down: bool| {
            let (timestamp, window_id, repeat) = (0, 0, false);
            let (keycode, scancode, keymod) = (None, Some(Scancode::Space), Mod::empty());
            queue
                .push_event(if down {
                    Event::KeyDown {
                        timestamp,
                        window_id,
                        keycode,
                        scancode,
                        keymod,
                        repeat,
                    }
                } else {
                    Event::KeyUp {
                        timestamp,
                        window_id,
                        keycode,
                        scancode,
                        keymod,
                        repeat,
                    }
                })
                .unwrap();
        };

        // A tap between two ticks lasts exactly one tick.
        key(true);
        key(false);
        let tap = next();
        assert!(tap.pressed.has(Button::Jump) && tap.held.has(Button::Jump));
        assert_eq!(next(), Input::default());

        // SAFETY: SDL is initialised and `stick` is used only while attached.
        unsafe {
            let kind = sys::SDL_JoystickType::SDL_JOYSTICK_TYPE_GAMECONTROLLER;
            let index = sys::SDL_JoystickAttachVirtual(kind, 6, 15, 0);
            assert!(index >= 0, "{}", sdl2::get_error());
            next();
            let stick = sys::SDL_JoystickOpen(index);
            assert!(!stick.is_null());

            // Button 0 is A and axis 0 is left X in SDL's virtual layout.
            sys::SDL_JoystickSetVirtualButton(stick, 0, 1);
            sys::SDL_JoystickSetVirtualAxis(stick, 0, 20_000);
            let first = next();
            assert!(first.pressed.has(Button::Jump) && first.held.has(Button::Jump));
            assert_eq!(first.stick.0, 20_000);
            let second = next();
            assert!(!second.pressed.has(Button::Jump) && second.held.has(Button::Jump));

            // Unplugging releases everything the controller held.
            sys::SDL_JoystickDetachVirtual(index);
            assert_eq!(next(), Input::default());
            sys::SDL_JoystickClose(stick);
        }
    }

    #[test]
    fn the_interface_covers_the_frame_until_cleared() {
        let mut frame = Frame::default();
        frame.clear([100, 0, 0, 255]);
        assert!(frame.with_hud().is_none());
        // Half-transparent green on the interface pixel at (6, 0), which lies
        // over the second pixel of the frame.
        frame.hud().rgba[6 * 4..][..4].copy_from_slice(&[0, 128, 0, 128]);
        let full = frame.with_hud().unwrap();
        let pixels = full.rgba.as_chunks::<4>().0;
        assert_eq!(pixels[5], [100, 0, 0, 255]);
        assert_eq!(pixels[6], [49, 128, 0, 255]);
        frame.darken(1.0);
        let dark = frame.with_hud().unwrap();
        assert!(
            dark.rgba
                .as_chunks::<4>()
                .0
                .iter()
                .all(|p| *p == [0, 0, 0, 255])
        );
        frame.clear([0; 4]);
        assert!(frame.with_hud().is_none());
    }

    /// Every key a player can bind must reach the game, except those that no
    /// current keyboard has.
    #[cfg(feature = "display")]
    #[test]
    fn default_and_remapped_keys_have_scancodes() {
        use crate::settings::{Action, Host, Key, Settings};
        let host = Host {
            display: (1920, 1080),
            translate: &|key| key,
        };
        let count = |settings: &Settings| display::bindings(settings).len();
        let defaults = Settings::new(host);
        let mut lost = Vec::new();
        for &key in Key::ALL {
            let mut settings = defaults.clone();
            // Neither Z, V nor the left shift can be added to Grab again.
            if settings.bind(Action::Grab, key) && count(&settings) == count(&defaults) {
                lost.push(key.name());
            }
        }
        // Keys of XNA that `scancode` has no match for. No default uses one.
        let expected = "None Kana Kanji ImeConvert ImeNoConvert Print Apps BrowserBack \
            BrowserForward BrowserRefresh BrowserStop BrowserSearch BrowserFavorites \
            BrowserHome VolumeMute MediaNextTrack MediaPreviousTrack MediaStop \
            MediaPlayPause LaunchMail SelectMedia LaunchApplication1 LaunchApplication2 \
            ChatPadGreen ChatPadOrange Oem8 OemBackslash ProcessKey OemCopy OemAuto \
            OemEnlW Attn EraseEof Play Zoom Pa1 OemClear";
        assert_eq!(lost.join(" "), expected);
    }
}
