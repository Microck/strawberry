//! Preferences, key bindings and the variants unlock, as in Celeste 1.4.
//!
//! [`SettingsStore`] keeps `settings.celeste` under a folder the caller names,
//! next to the save slots. [`Settings`] is its contents plus the game's rules
//! for changing them.
//!
//! Two things come from the machine, so the caller supplies them in a [`Host`]:
//! the display size and the keyboard layout. Applying a preference to a window,
//! a mixer or a gamepad is also the caller's part.
//!
//! The switches for each variant belong to a save, in
//! [`Assists`](crate::save::Assists). Settings only record that the player has
//! earned access to them.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::save::{Error, GAME_VERSION, Result, SaveData};

/// Most keys, and most buttons, that one action can have.
pub const MAX_BINDINGS: usize = 8;
/// The language used when the chosen one is not installed.
pub const DEFAULT_LANGUAGE: &str = "english";
/// Window sizes on offer, as multiples of 320x180.
pub const WINDOW_SCALES: std::ops::RangeInclusive<i32> = 3..=10;
const MAX_VOLUME: i32 = 10;
/// Up to this version the game had variants but did not record the unlock.
const LAST_VERSION_WITHOUT_UNLOCK: [u32; 4] = [1, 2, 4, 2];

// ---------------------------------------------------------------------------
// Named values
// ---------------------------------------------------------------------------

/// Declares an enum whose variants have a name in the file. The name is the
/// variant's own unless one is given.
macro_rules! named {
    ($(#[$meta:meta])* $type:ident { $($variant:ident $(= $name:literal)?),* $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum $type { $($variant),* }

        impl $type {
            pub const ALL: &[$type] = &[$($type::$variant),*];

            /// The value's name in the settings file.
            pub fn name(self) -> &'static str {
                match self { $($type::$variant => named!(@name $variant $($name)?)),* }
            }

            pub fn from_name(name: &str) -> Option<Self> {
                match name {
                    $(named!(@name $variant $($name)?) => Some($type::$variant),)*
                    _ => None,
                }
            }
        }
    };
    (@name $variant:ident $name:literal) => { $name };
    (@name $variant:ident) => { stringify!($variant) };
}

// "true" and "false" are left from versions where these were on/off options.
named! { ScreenShake { Off = "false", Half = "true", On = "On" } }
named! { Rumble { Off = "false", Half = "Half", On = "true" } }
named! { SpeedrunClock { Off = "false", Chapter = "true", File = "File" } }
named! { GrabMode { Hold, Invert, Toggle } }
named! { CrouchDashMode { Press, Hold } }

named! {
    /// Something a key or button can do, in file order.
    ///
    /// `DemoDash` is the crouch dash. The `MoveOnly` and `DashOnly` directions
    /// add to the plain ones, for either moving or aiming.
    Action {
        Left, Right, Down, Up, MenuLeft, MenuRight, MenuDown, MenuUp, Grab, Jump, Dash, Talk,
        Pause, Confirm, Cancel, Journal, QuickRestart, DemoDash, RightMoveOnly, LeftMoveOnly,
        UpMoveOnly, DownMoveOnly, RightDashOnly, LeftDashOnly, UpDashOnly, DownDashOnly,
    }
}

named! {
    /// A keyboard key, under its XNA name.
    #[allow(clippy::enum_variant_names, reason = "XNA calls one of them ProcessKey")]
    Key {
        None, Back, Tab, Enter, Pause, CapsLock, Kana, Kanji, Escape, ImeConvert, ImeNoConvert,
        Space, PageUp, PageDown, End, Home, Left, Up, Right, Down, Select, Print, Execute,
        PrintScreen, Insert, Delete, Help, D0, D1, D2, D3, D4, D5, D6, D7, D8, D9, A, B, C, D, E,
        F, G, H, I, J, K, L, M, N, O, P, Q, R, S, T, U, V, W, X, Y, Z, LeftWindows, RightWindows,
        Apps, Sleep, NumPad0, NumPad1, NumPad2, NumPad3, NumPad4, NumPad5, NumPad6, NumPad7,
        NumPad8, NumPad9, Multiply, Add, Separator, Subtract, Decimal, Divide, F1, F2, F3, F4, F5,
        F6, F7, F8, F9, F10, F11, F12, F13, F14, F15, F16, F17, F18, F19, F20, F21, F22, F23, F24,
        NumLock, Scroll, LeftShift, RightShift, LeftControl, RightControl, LeftAlt, RightAlt,
        BrowserBack, BrowserForward, BrowserRefresh, BrowserStop, BrowserSearch, BrowserFavorites,
        BrowserHome, VolumeMute, VolumeDown, VolumeUp, MediaNextTrack, MediaPreviousTrack,
        MediaStop, MediaPlayPause, LaunchMail, SelectMedia, LaunchApplication1, LaunchApplication2,
        OemSemicolon, OemPlus, OemComma, OemMinus, OemPeriod, OemQuestion, OemTilde, ChatPadGreen,
        ChatPadOrange, OemOpenBrackets, OemPipe, OemCloseBrackets, OemQuotes, Oem8, OemBackslash,
        ProcessKey, OemCopy, OemAuto, OemEnlW, Attn, Crsel, Exsel, EraseEof, Play, Zoom, Pa1,
        OemClear,
    }
}

named! {
    /// A gamepad button or stick direction, under its XNA name.
    PadButton {
        DPadUp, DPadDown, DPadLeft, DPadRight, Start, Back, LeftStick, RightStick, LeftShoulder,
        RightShoulder, Misc1EXT, BigButton, A, B, X, Y, Paddle1EXT, Paddle2EXT, Paddle3EXT,
        Paddle4EXT, TouchPadEXT, LeftThumbstickLeft, RightTrigger, LeftTrigger, RightThumbstickUp,
        RightThumbstickDown, RightThumbstickRight, RightThumbstickLeft, LeftThumbstickUp,
        LeftThumbstickDown, LeftThumbstickRight,
    }
}

impl Action {
    /// Actions used in menus. Each must keep an input that no other one has, or
    /// the player could lock themselves out of the menu that would fix it.
    pub const EXCLUSIVE: [Action; 8] = [
        Action::MenuLeft,
        Action::MenuRight,
        Action::MenuUp,
        Action::MenuDown,
        Action::Confirm,
        Action::Cancel,
        Action::Journal,
        Action::Pause,
    ];

    fn default_keys(self) -> &'static [Key] {
        match self {
            Action::Left | Action::MenuLeft => &[Key::Left],
            Action::Right | Action::MenuRight => &[Key::Right],
            Action::Down | Action::MenuDown => &[Key::Down],
            Action::Up | Action::MenuUp => &[Key::Up],
            Action::Grab => &[Key::Z, Key::V, Key::LeftShift],
            Action::Jump | Action::Confirm => &[Key::C],
            Action::Dash | Action::Talk => &[Key::X],
            Action::Pause => &[Key::Enter],
            Action::Cancel => &[Key::X, Key::Back],
            Action::Journal => &[Key::Tab],
            Action::QuickRestart => &[Key::R],
            _ => &[],
        }
    }

    fn default_buttons(self) -> &'static [PadButton] {
        use PadButton::*;
        match self {
            Action::Left | Action::MenuLeft => &[LeftThumbstickLeft, DPadLeft],
            Action::Right | Action::MenuRight => &[LeftThumbstickRight, DPadRight],
            Action::Down | Action::MenuDown => &[LeftThumbstickDown, DPadDown],
            Action::Up | Action::MenuUp => &[LeftThumbstickUp, DPadUp],
            Action::Grab => &[LeftTrigger, RightTrigger, LeftShoulder, RightShoulder],
            Action::Jump => &[A, Y],
            Action::Dash => &[X, B],
            Action::Talk => &[B],
            Action::Pause => &[Start],
            Action::Confirm => &[A],
            Action::Cancel => &[B, X],
            Action::Journal => &[LeftTrigger],
            _ => &[],
        }
    }
}

impl Rumble {
    /// What to multiply rumble strength by.
    pub fn strength(self) -> f32 {
        match self {
            Rumble::Off => 0.0,
            Rumble::Half => 0.5,
            Rumble::On => 1.0,
        }
    }
}

impl GrabMode {
    /// Whether to grab. `toggled` flips on each press of the grab input and
    /// starts out false, also after this mode changes. Only `Toggle` reads it.
    pub fn is_grabbing(self, held: bool, toggled: bool) -> bool {
        match self {
            GrabMode::Hold => held,
            GrabMode::Invert => !held,
            GrabMode::Toggle => toggled,
        }
    }
}

impl CrouchDashMode {
    /// Whether to start a plain dash and a crouch dash, in that order.
    pub fn dashes(
        self,
        dash_pressed: bool,
        crouch_pressed: bool,
        crouch_held: bool,
    ) -> (bool, bool) {
        match self {
            CrouchDashMode::Press => (dash_pressed, crouch_pressed),
            CrouchDashMode::Hold => (dash_pressed && !crouch_held, dash_pressed && crouch_held),
        }
    }
}

// ---------------------------------------------------------------------------
// Bindings
// ---------------------------------------------------------------------------

/// The inputs that trigger an action.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Binding {
    keys: Vec<Key>,
    buttons: Vec<PadButton>,
}

impl Binding {
    pub fn keys(&self) -> &[Key] {
        &self.keys
    }

    pub fn buttons(&self) -> &[PadButton] {
        &self.buttons
    }

    pub fn has_input(&self) -> bool {
        !self.keys.is_empty() || !self.buttons.is_empty()
    }
}

/// A [`Key`] or a [`PadButton`]. The two have separate lists but share rules.
pub trait Input: Copy + PartialEq + 'static {
    fn list(binding: &Binding) -> &Vec<Self>;
    fn list_mut(binding: &mut Binding) -> &mut Vec<Self>;
    fn defaults(action: Action) -> &'static [Self];
}

impl Input for Key {
    fn list(binding: &Binding) -> &Vec<Self> {
        &binding.keys
    }
    fn list_mut(binding: &mut Binding) -> &mut Vec<Self> {
        &mut binding.keys
    }
    fn defaults(action: Action) -> &'static [Self] {
        action.default_keys()
    }
}

impl Input for PadButton {
    fn list(binding: &Binding) -> &Vec<Self> {
        &binding.buttons
    }
    fn list_mut(binding: &mut Binding) -> &mut Vec<Self> {
        &mut binding.buttons
    }
    fn defaults(action: Action) -> &'static [Self] {
        action.default_buttons()
    }
}

// ---------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------

/// What settings need to know about the machine they load on.
#[derive(Clone, Copy)]
pub struct Host<'a> {
    /// Size of the current display mode in pixels.
    pub display: (i32, i32),
    /// Turns a key position on a US keyboard into the key the player's layout
    /// has there. Pass `&|key| key` to leave bindings alone.
    ///
    /// The game applies this to every binding each time it loads or resets the
    /// keyboard, including keys it has translated before. On a layout such as
    /// AZERTY, saving and loading can therefore move bindings around.
    pub translate: &'a dyn Fn(Key) -> Key,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// Version of the game that last loaded the file.
    pub version: Option<String>,
    /// Suggested name for a new save, or empty for the language's own.
    pub default_file_name: String,
    pub fullscreen: bool,
    /// Size of the window as a multiple of 320x180.
    pub window_scale: i32,
    /// Black border in fullscreen, for screens that crop the picture.
    pub viewport_padding: i32,
    pub vsync: bool,
    pub disable_flashes: bool,
    pub screen_shake: ScreenShake,
    pub rumble: Rumble,
    pub grab_mode: GrabMode,
    pub crouch_dash_mode: CrouchDashMode,
    /// From 0 to 10.
    pub music_volume: i32,
    /// From 0 to 10.
    pub sfx_volume: i32,
    pub speedrun_clock: SpeedrunClock,
    pub last_save_file: i32,
    pub language: String,
    pub pico8_on_main_menu: bool,
    pub set_viewport_once: bool,
    /// Set once a save has earned variants. It then holds for every save.
    pub variants_unlocked: bool,
    pub launch_with_fmod_live_update: bool,
    pub launch_in_debug_mode: bool,
    /// In [`Action`] order.
    bindings: [Binding; Action::ALL.len()],
    /// The file's version before loading replaced it. Not saved.
    previous_version: Option<String>,
}

impl Settings {
    /// Settings for a player who has none yet.
    pub fn new(host: Host<'_>) -> Self {
        let mut settings = Self::unprepared();
        settings.version = Some(GAME_VERSION.into());
        settings.prepare(host);
        settings
    }

    /// The defaults for whatever a file leaves out.
    fn unprepared() -> Self {
        Settings {
            version: None,
            default_file_name: String::new(),
            fullscreen: true,
            window_scale: 6,
            viewport_padding: 0,
            vsync: true,
            disable_flashes: false,
            screen_shake: ScreenShake::Half,
            rumble: Rumble::On,
            grab_mode: GrabMode::Hold,
            crouch_dash_mode: CrouchDashMode::Press,
            music_volume: MAX_VOLUME,
            sfx_volume: MAX_VOLUME,
            speedrun_clock: SpeedrunClock::Off,
            last_save_file: 0,
            language: DEFAULT_LANGUAGE.into(),
            pico8_on_main_menu: false,
            set_viewport_once: false,
            variants_unlocked: false,
            launch_with_fmod_live_update: false,
            launch_in_debug_mode: false,
            bindings: Default::default(),
            previous_version: None,
        }
    }

    /// Brings values into range and gives every action without input its
    /// default one.
    fn prepare(&mut self, host: Host<'_>) {
        self.music_volume = self.music_volume.clamp(0, MAX_VOLUME);
        self.sfx_volume = self.sfx_volume.clamp(0, MAX_VOLUME);
        let largest = (host.display.0 / 320).min(host.display.1 / 180);
        self.window_scale =
            (self.window_scale.min(largest)).clamp(*WINDOW_SCALES.start(), *WINDOW_SCALES.end());
        self.fill_defaults::<Key>();
        self.translate_keys(host);
        self.fill_defaults::<PadButton>();
        self.previous_version = self.version.replace(GAME_VERSION.into());
    }

    /// Adds default inputs where there are none, as far as the menu actions
    /// can share them. File order decides who gets a contested one.
    fn fill_defaults<I: Input>(&mut self) {
        for &action in Action::ALL {
            if I::list(self.binding(action)).is_empty() {
                for &input in I::defaults(action) {
                    self.bind(action, input);
                }
            }
        }
    }

    fn translate_keys(&mut self, host: Host<'_>) {
        for key in self.bindings.iter_mut().flat_map(|b| &mut b.keys) {
            *key = (host.translate)(*key);
        }
    }

    // --- Bindings ---

    pub fn binding(&self, action: Action) -> &Binding {
        &self.bindings[action as usize]
    }

    /// Adds an input. Returns false if the action already has it, or if a menu
    /// action would lose its last input of its own.
    pub fn bind<I: Input>(&mut self, action: Action, input: I) -> bool {
        if I::list(self.binding(action)).contains(&input)
            || rivals(action).any(|rival| self.needs(rival, input))
        {
            return false;
        }
        I::list_mut(&mut self.bindings[action as usize]).push(input);
        true
    }

    /// Adds an input the way the remapping screen does, dropping the oldest
    /// ones to stay within [`MAX_BINDINGS`]. As in the game, those stay dropped
    /// even when this returns false.
    pub fn remap<I: Input>(&mut self, action: Action, input: I) -> bool {
        let list = I::list_mut(&mut self.bindings[action as usize]);
        list.drain(..(list.len() + 1).saturating_sub(MAX_BINDINGS));
        self.bind(action, input)
    }

    /// Removes an action's keys or buttons. A menu action keeps one, and this
    /// returns false if it had no more than that.
    pub fn clear<I: Input>(&mut self, action: Action) -> bool {
        let list = I::list(self.binding(action));
        let kept = if !Action::EXCLUSIVE.contains(&action) {
            None
        } else if list.len() <= 1 {
            return false;
        } else {
            // The newest input of its own, or the oldest if all are shared.
            let own = list.iter().rfind(|&&input| self.is_own(action, input));
            Some(*own.unwrap_or(&list[0]))
        };
        *I::list_mut(&mut self.bindings[action as usize]) = kept.into_iter().collect();
        true
    }

    /// Puts all keyboard bindings back to their defaults.
    pub fn reset_keys(&mut self, host: Host<'_>) {
        self.reset::<Key>();
        self.translate_keys(host);
    }

    /// Puts all gamepad bindings back to their defaults.
    pub fn reset_buttons(&mut self) {
        self.reset::<PadButton>();
    }

    fn reset<I: Input>(&mut self) {
        // One action at a time, because the game checks each default against
        // the old inputs of the actions after it. A reset can be incomplete.
        for &action in Action::ALL {
            I::list_mut(&mut self.bindings[action as usize]).clear();
            for &input in I::defaults(action) {
                self.bind(action, input);
            }
        }
    }

    /// Whether `action` would have no input of its own without this one.
    fn needs<I: Input>(&self, action: Action, input: I) -> bool {
        let list = I::list(self.binding(action));
        list.contains(&input)
            && (list.len() == 1
                || self.is_own(action, input)
                    && !list
                        .iter()
                        .any(|&other| other != input && self.is_own(action, other)))
    }

    /// Whether no rival has this input.
    fn is_own<I: Input>(&self, action: Action, input: I) -> bool {
        !rivals(action).any(|rival| I::list(self.binding(rival)).contains(&input))
    }

    // --- Preferences ---

    /// Music volume from 0 to 1.
    pub fn music_gain(&self) -> f32 {
        self.music_volume as f32 / 10.0
    }

    /// Sound volume from 0 to 1.
    pub fn sfx_gain(&self) -> f32 {
        self.sfx_volume as f32 / 10.0
    }

    /// Size of the window in pixels when not in fullscreen.
    pub fn window_size(&self) -> (i32, i32) {
        (320 * self.window_scale, 180 * self.window_scale)
    }

    /// The border to draw now. A window never has one.
    pub fn view_padding(&self) -> i32 {
        if self.fullscreen {
            self.viewport_padding
        } else {
            0
        }
    }

    /// Falls back to English if the chosen language is not installed.
    pub fn check_language(&mut self, is_installed: impl Fn(&str) -> bool) {
        if !is_installed(&self.language) {
            self.language = DEFAULT_LANGUAGE.into();
        }
    }

    /// The options menu hides [`crouch_dash_mode`](Self::crouch_dash_mode)
    /// until the crouch dash has an input.
    pub fn offers_crouch_dash_mode(&self) -> bool {
        self.binding(Action::DemoDash).has_input()
    }

    // --- Variants ---

    /// Whether this save may turn variants on.
    pub fn offers_variants(&self, save: &SaveData) -> bool {
        self.variants_unlocked || save.cheat_mode
    }

    /// Unlocks variants if this save has earned them. Returns whether that is
    /// news. The game then saves the settings, and shows a postcard unless it
    /// found out on the file select screen.
    pub fn unlock_variants(&mut self, save: &SaveData) -> bool {
        let is_news = !self.variants_unlocked && save.earns_variants();
        self.variants_unlocked |= is_news;
        is_news
    }

    /// Whether to try [`unlock_variants`](Self::unlock_variants) on every slot
    /// at the title screen, because an older game last wrote these settings.
    pub fn owes_variants_check(&self) -> bool {
        // An unreadable version crashes the game here. It counts as old.
        let version: Option<Vec<u32>> = self
            .previous_version
            .as_ref()
            .and_then(|version| version.split('.').map(|part| part.parse().ok()).collect());
        !self.variants_unlocked
            && version.is_none_or(|version| version[..] <= LAST_VERSION_WITHOUT_UNLOCK[..])
    }

    /// Returns true on the visit that needs to save and show the unlock.
    pub fn unlock_pico8(&mut self) -> bool {
        !std::mem::replace(&mut self.pico8_on_main_menu, true)
    }

    /// What the unlock-everything cheat does to settings. The rest is
    /// [`SaveData::unlock_everything`].
    pub fn unlock_everything(&mut self) {
        self.variants_unlocked = true;
        self.unlock_pico8();
    }

    // --- File format ---

    /// The contents of a settings file, byte for byte as the game writes them.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = String::from(HEADER);
        self.write_before_bindings(&mut out);
        for &action in Action::ALL {
            let (name, binding) = (action.name(), self.binding(action));
            out.push_str(&format!("  <{name}>\n"));
            write_list(
                &mut out,
                "Keyboard",
                "Keys",
                binding.keys.iter().map(|k| k.name()),
            );
            let buttons = binding.buttons.iter().map(|b| b.name());
            write_list(&mut out, "Controller", "Buttons", buttons);
            out.push_str(&format!("  </{name}>\n"));
        }
        self.write_after_bindings(&mut out);
        out.push_str(FOOTER);
        out.into_bytes()
    }

    /// Reads a settings file and gets it ready to use, as the game does on
    /// launch. Elements it does not know are ignored.
    pub fn decode(bytes: &[u8], host: Host<'_>) -> Result<Self> {
        let root = parse_xml(bytes)?;
        if root.name != "Settings" {
            return Err(Error::Data(format!(
                "<{}> is not a settings file",
                root.name
            )));
        }
        let mut settings = Self::unprepared();
        for (index, node) in root.children.iter().enumerate() {
            // The first of a repeated element wins.
            if root.children[..index].iter().any(|n| n.name == node.name) {
                continue;
            }
            match Action::from_name(&node.name) {
                Some(action) => settings.bindings[action as usize] = read_binding(node)?,
                None => settings.read_field(node)?,
            }
        }
        settings.prepare(host);
        Ok(settings)
    }
}

/// The actions that must not take `action`'s last input, and the reverse.
fn rivals(action: Action) -> impl Iterator<Item = Action> {
    let is_exclusive = Action::EXCLUSIVE.contains(&action);
    Action::EXCLUSIVE
        .into_iter()
        .filter(move |&rival| is_exclusive && rival != action)
}

/// The speed the variants menu moves to from `speed`, in tenths of normal
/// speed. It covers 5 to 16, in steps of 2 above 10. The assist menu goes from
/// 5 to 10 in steps of 1.
pub fn step_variant_speed(speed: i32, faster: bool) -> i32 {
    match (speed, faster) {
        (10.., true) => (speed + 2).min(16),
        (..10, true) => speed + 1,
        (11.., false) => speed - 2,
        (..11, false) => (speed - 1).max(5),
    }
}

// ---------------------------------------------------------------------------
// The file
// ---------------------------------------------------------------------------

/// The settings file in `Saves` and its copy in `Backups`, below one folder.
#[derive(Clone, Debug)]
pub struct SettingsStore {
    root: PathBuf,
}

impl SettingsStore {
    /// Uses `root`, which need not exist yet. There is no default on purpose:
    /// the original game's folder holds the player's real settings.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        SettingsStore { root: root.into() }
    }

    pub fn path(&self) -> PathBuf {
        self.root.join("Saves").join("settings.celeste")
    }

    pub fn backup_path(&self) -> PathBuf {
        self.root.join("Backups").join("settings.celeste")
    }

    /// Reads the settings. `None` means there are none yet.
    ///
    /// The game also treats a file it cannot read as missing, and overwrites it
    /// on the next save. Here that is an error, so the caller can choose between
    /// [`Settings::new`] and [`load_backup`](Self::load_backup).
    pub fn load(&self, host: Host<'_>) -> Result<Option<Settings>> {
        Self::load_file(&self.path(), host)
    }

    pub fn load_backup(&self, host: Host<'_>) -> Result<Option<Settings>> {
        Self::load_file(&self.backup_path(), host)
    }

    fn load_file(path: &Path, host: Host<'_>) -> Result<Option<Settings>> {
        match fs::read(path) {
            Ok(bytes) => Settings::decode(&bytes, host).map(Some),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    /// Writes the settings. The backup goes first and is read back, so a
    /// failure at any point leaves at least one good file.
    pub fn save(&self, settings: &Settings) -> Result<()> {
        let bytes = settings.encode();
        let (path, backup) = (self.path(), self.backup_path());
        fs::create_dir_all(self.root.join("Saves"))?;
        fs::create_dir_all(self.root.join("Backups"))?;
        fs::write(&backup, &bytes)?;
        let host = Host {
            display: (0, 0),
            translate: &|key| key,
        };
        Settings::decode(&fs::read(&backup)?, host)?;
        // Rename into place, so an interrupted write cannot truncate the file.
        let partial = path.with_extension("partial");
        fs::write(&partial, &bytes)?;
        fs::rename(&partial, &path)?;
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Mapping between values and XML
// ---------------------------------------------------------------------------

const HEADER: &str = concat!(
    "<?xml version=\"1.0\"?>\n",
    "<Settings xmlns:xsd=\"http://www.w3.org/2001/XMLSchema\" ",
    "xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\">\n",
);

/// The game explains its two launch options to people who edit the file.
const FOOTER: &str = concat!(
    "  <!--\n",
    "\t\tLaunchWithFMODLiveUpdate:\n",
    "\t\t\tThis Enables FMOD Studio Live Update so you can interact with the sounds in real time.\n",
    "\t\t\tNote this will also require access to the private network.\n",
    "\t\t\n",
    "\t\tLaunchInDebugMode:\n",
    "\t\t\tDebug Mode can destroy save files, crash the game, and do other unwanted behaviour.\n",
    "\t\t\tIt is not documented. Use at own risk.\n",
    "\t-->\n",
    "</Settings>",
);

/// A value written as the text of one element. `None` leaves the element out.
trait Scalar: Sized {
    fn to_text(&self) -> Option<String>;
    fn from_text(text: &str) -> Option<Self>;
}

impl Scalar for String {
    fn to_text(&self) -> Option<String> {
        Some(self.clone())
    }
    fn from_text(text: &str) -> Option<Self> {
        Some(text.to_owned())
    }
}

impl Scalar for Option<String> {
    fn to_text(&self) -> Option<String> {
        self.clone()
    }
    fn from_text(text: &str) -> Option<Self> {
        Some(Some(text.to_owned()))
    }
}

impl Scalar for bool {
    fn to_text(&self) -> Option<String> {
        Some(self.to_string())
    }
    fn from_text(text: &str) -> Option<Self> {
        match text.trim() {
            "true" | "1" => Some(true),
            "false" | "0" => Some(false),
            _ => None,
        }
    }
}

impl Scalar for i32 {
    fn to_text(&self) -> Option<String> {
        Some(self.to_string())
    }
    fn from_text(text: &str) -> Option<Self> {
        text.trim().parse().ok()
    }
}

macro_rules! enum_scalars {
    ($($type:ident),*) => {$(
        impl Scalar for $type {
            fn to_text(&self) -> Option<String> {
                Some(self.name().to_owned())
            }
            fn from_text(text: &str) -> Option<Self> {
                $type::from_name(text)
            }
        }
    )*};
}
enum_scalars!(ScreenShake, Rumble, SpeedrunClock, GrabMode, CrouchDashMode);

/// Pairs each plain field with its element, in file order, for both directions.
macro_rules! fields {
    ($($before:ident: $before_name:literal,)* [bindings], $($after:ident: $after_name:literal,)*) => {
        impl Settings {
            fn write_before_bindings(&self, out: &mut String) {
                $(write_scalar(out, $before_name, &self.$before);)*
            }

            fn write_after_bindings(&self, out: &mut String) {
                $(write_scalar(out, $after_name, &self.$after);)*
            }

            fn read_field(&mut self, node: &Node) -> Result<()> {
                match node.name.as_str() {
                    $($before_name => self.$before = node.scalar()?,)*
                    $($after_name => self.$after = node.scalar()?,)*
                    _ => {}
                }
                Ok(())
            }
        }
    };
}
fields! {
    version: "Version",
    default_file_name: "DefaultFileName",
    fullscreen: "Fullscreen",
    window_scale: "WindowScale",
    viewport_padding: "ViewportPadding",
    vsync: "VSync",
    disable_flashes: "DisableFlashes",
    screen_shake: "ScreenShake",
    rumble: "Rumble",
    grab_mode: "GrabMode",
    crouch_dash_mode: "CrouchDashMode",
    music_volume: "MusicVolume",
    sfx_volume: "SFXVolume",
    speedrun_clock: "SpeedrunClock",
    last_save_file: "LastSaveFile",
    language: "Language",
    pico8_on_main_menu: "Pico8OnMainMenu",
    set_viewport_once: "SetViewportOnce",
    variants_unlocked: "VariantsUnlocked",
    [bindings],
    launch_with_fmod_live_update: "LaunchWithFMODLiveUpdate",
    launch_in_debug_mode: "LaunchInDebugMode",
}

fn write_scalar(out: &mut String, name: &str, value: &impl Scalar) {
    let Some(text) = value.to_text() else { return };
    if text.is_empty() {
        out.push_str(&format!("  <{name} />\n"));
        return;
    }
    out.push_str(&format!("  <{name}>"));
    for c in text.chars() {
        match c {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            '\t' | '\n' | '\r' => out.push(c),
            // XML cannot hold most of these, so reading them back fails, and
            // with it the save, instead of the text silently changing.
            c if c < ' ' => out.push_str(&format!("&#x{:X};", c as u32)),
            c => out.push(c),
        }
    }
    out.push_str(&format!("</{name}>\n"));
}

fn write_list<'a>(
    out: &mut String,
    name: &str,
    item: &str,
    values: impl ExactSizeIterator<Item = &'a str>,
) {
    if values.len() == 0 {
        out.push_str(&format!("    <{name} />\n"));
        return;
    }
    out.push_str(&format!("    <{name}>\n"));
    for value in values {
        out.push_str(&format!("      <{item}>{value}</{item}>\n"));
    }
    out.push_str(&format!("    </{name}>\n"));
}

fn read_binding(node: &Node) -> Result<Binding> {
    let mut binding = Binding::default();
    // Repeated lists add up, unlike other repeated elements.
    for list in &node.children {
        for item in &list.children {
            match (list.name.as_str(), item.name.as_str()) {
                ("Keyboard", "Keys") => {
                    let key = Key::from_name(&item.text).ok_or_else(|| item.invalid())?;
                    binding.keys.push(key);
                }
                // The game would also take several names here and store them as
                // one combined button, which nothing can then press.
                ("Controller", "Buttons") => {
                    let button =
                        PadButton::from_name(item.text.trim()).ok_or_else(|| item.invalid())?;
                    binding.buttons.push(button);
                }
                _ => {}
            }
        }
    }
    Ok(binding)
}

// ---------------------------------------------------------------------------
// XML
//
// `save.rs` has a fuller version of this for its own format, private to it.
// ---------------------------------------------------------------------------

const MAX_DEPTH: usize = 64;

/// An element. Attributes are checked but not kept, because settings use none.
#[derive(Debug, Default)]
struct Node {
    name: String,
    children: Vec<Node>,
    text: String,
}

impl Node {
    fn scalar<T: Scalar>(&self) -> Result<T> {
        if !self.children.is_empty() {
            return Err(self.invalid());
        }
        T::from_text(&self.text).ok_or_else(|| self.invalid())
    }

    fn invalid(&self) -> Error {
        Error::Data(format!("<{}> cannot be `{}`", self.name, self.text))
    }
}

struct Parser<'a> {
    text: &'a str,
    offset: usize,
}

fn parse_xml(bytes: &[u8]) -> Result<Node> {
    let text = std::str::from_utf8(bytes).map_err(|error| Error::Format {
        offset: error.valid_up_to(),
        message: "text is not UTF-8",
    })?;
    let mut parser = Parser { text, offset: 0 };
    parser.eat("\u{feff}");
    // The bottom entry stands for the document and collects the root element.
    let mut open = vec![Node::default()];

    while parser.offset < text.len() {
        let inside = open.len() > 1;
        if parser.eat("<?") {
            parser.take_until("?>")?;
        } else if parser.eat("<!--") {
            parser.take_until("-->")?;
        } else if inside && parser.eat("<![CDATA[") {
            let data = parser.take_until("]]>")?;
            open.last_mut().expect("inside an element").text += data;
        } else if parser.eat("<!") {
            return parser.fail("document types are not supported");
        } else if inside && parser.eat("</") {
            let name = parser.name()?;
            parser.skip_space();
            parser.expect(">")?;
            if open.last().is_some_and(|node| node.name != name) {
                return parser.fail("mismatched closing tag");
            }
            close(&mut open);
        } else if parser.eat("<") {
            if !inside && !open[0].children.is_empty() {
                return parser.fail("more than one root element");
            }
            if open.len() > MAX_DEPTH {
                return parser.fail("elements nest too deeply");
            }
            let (node, is_closed) = parser.start_tag()?;
            open.push(node);
            if is_closed {
                close(&mut open);
            }
        } else {
            let rest = parser.rest();
            let raw = &rest[..rest.find('<').unwrap_or(rest.len())];
            if inside {
                let text = parser.unescape(raw)?;
                open.last_mut().expect("inside an element").text += &text;
            } else if !raw.trim().is_empty() {
                return parser.fail("text outside the root element");
            }
            parser.offset += raw.len();
        }
    }
    match open.pop().and_then(|mut last| last.children.pop()) {
        Some(root) if open.is_empty() => Ok(root),
        _ => parser.fail("file ends early"),
    }
}

/// Moves the innermost open element into its parent.
fn close(open: &mut Vec<Node>) {
    let mut node = open.pop().expect("an open element");
    // Blank text is layout, even in a leaf: the game reads `<Language> ` as an
    // empty language.
    if node.text.trim_matches([' ', '\t', '\r', '\n']).is_empty() {
        node.text.clear();
    }
    open.last_mut().expect("the document").children.push(node);
}

impl<'a> Parser<'a> {
    fn rest(&self) -> &'a str {
        &self.text[self.offset..]
    }

    fn fail<T>(&self, message: &'static str) -> Result<T> {
        Err(Error::Format {
            offset: self.offset,
            message,
        })
    }

    fn eat(&mut self, token: &str) -> bool {
        let found = self.rest().starts_with(token);
        if found {
            self.offset += token.len();
        }
        found
    }

    fn expect(&mut self, token: &str) -> Result<()> {
        if self.eat(token) {
            Ok(())
        } else {
            self.fail("malformed tag")
        }
    }

    fn take_until(&mut self, end: &str) -> Result<&'a str> {
        let Some(length) = self.rest().find(end) else {
            return self.fail("file ends early");
        };
        let taken = &self.rest()[..length];
        self.offset += length + end.len();
        Ok(taken)
    }

    fn skip_space(&mut self) {
        let rest = self.rest();
        self.offset += rest.len() - rest.trim_start().len();
    }

    fn name(&mut self) -> Result<&'a str> {
        let rest = self.rest();
        let end = rest
            .find(|c: char| c.is_whitespace() || "<>/=\"'&".contains(c))
            .unwrap_or(rest.len());
        if end == 0 {
            return self.fail("expected a name");
        }
        self.offset += end;
        Ok(&rest[..end])
    }

    /// Reads a tag after its `<`. Returns whether it closes itself.
    fn start_tag(&mut self) -> Result<(Node, bool)> {
        let node = Node {
            name: self.name()?.to_owned(),
            ..Node::default()
        };
        loop {
            self.skip_space();
            if self.eat("/>") {
                return Ok((node, true));
            }
            if self.eat(">") {
                return Ok((node, false));
            }
            self.name()?;
            self.skip_space();
            self.expect("=")?;
            self.skip_space();
            let quote = if self.eat("\"") { "\"" } else { "'" };
            if quote == "'" {
                self.expect(quote)?;
            }
            let value = self.take_until(quote)?;
            self.unescape(value)?;
        }
    }

    /// Resolves entities and turns every line break into `\n`.
    fn unescape(&self, raw: &str) -> Result<String> {
        if raw.contains("]]>") || raw.contains('<') {
            return self.fail("character is not allowed here");
        }
        let raw = raw.replace("\r\n", "\n").replace('\r', "\n");
        let mut pieces = raw.split('&');
        let mut out = pieces.next().unwrap_or_default().to_owned();
        for piece in pieces {
            let entity = piece.split_once(';');
            let Some((c, text)) =
                entity.and_then(|(name, text)| Some((resolve_entity(name)?, text)))
            else {
                return self.fail("unknown entity");
            };
            out.push(c);
            out.push_str(text);
        }
        if out.chars().all(is_xml_char) {
            Ok(out)
        } else {
            self.fail("character is not allowed in XML")
        }
    }
}

fn resolve_entity(name: &str) -> Option<char> {
    match name {
        "lt" => Some('<'),
        "gt" => Some('>'),
        "amp" => Some('&'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        _ => {
            let number = name.strip_prefix('#')?;
            let code = match number.strip_prefix('x') {
                Some(hex) => u32::from_str_radix(hex, 16),
                None => number.parse(),
            };
            char::from_u32(code.ok()?)
        }
    }
}

fn is_xml_char(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r') || (c >= ' ' && !matches!(c, '\u{fffe}' | '\u{ffff}'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::save::{AreaMode, CHAPTERS, TheoSisterNames};

    const HOST: Host<'static> = Host {
        display: (1920, 1080),
        translate: &|key| key,
    };

    fn decode(body: &str) -> Result<Settings> {
        Settings::decode(format!("<Settings>{body}</Settings>").as_bytes(), HOST)
    }

    fn save_with_hearts(count: usize) -> SaveData {
        let names = TheoSisterNames {
            usual: "Alex",
            alternate: "Ali",
        };
        let mut save = SaveData::new("Madeline", names);
        let sides = CHAPTERS.iter().enumerate().flat_map(|(id, chapter)| {
            AreaMode::ALL
                .into_iter()
                .filter(|&mode| chapter.mode(mode).is_some())
                .map(move |mode| (id, mode))
        });
        for (id, mode) in sides.take(count) {
            save.areas[id].modes[mode as usize].heart_gem = true;
        }
        assert_eq!(save.total_heart_gems(), count);
        save
    }

    #[test]
    fn new_settings_survive_the_file_format() {
        let mut settings = Settings::new(HOST);
        settings.default_file_name = " <Madeline> & \"é\"\n".into();
        settings.screen_shake = ScreenShake::On;
        settings.viewport_padding = -3;
        assert!(settings.bind(Action::DemoDash, PadButton::Paddle1EXT));
        assert_eq!(
            Settings::decode(&settings.encode(), HOST).unwrap(),
            settings
        );
    }

    #[test]
    fn missing_values_get_defaults_and_wild_ones_are_limited() {
        let empty = decode("").unwrap();
        assert_eq!(empty.version.as_deref(), Some(GAME_VERSION));
        assert_eq!(empty.encode(), Settings::new(HOST).encode());

        let wild = decode(
            "<WindowScale>99</WindowScale><MusicVolume>-4</MusicVolume><SFXVolume>11</SFXVolume>",
        )
        .unwrap();
        assert_eq!(
            (wild.window_scale, wild.music_volume, wild.sfx_volume),
            (6, 0, 10)
        );
        assert_eq!(wild.window_size(), (1920, 1080));
    }

    #[test]
    fn damaged_files_are_errors() {
        for body in [
            "<VSync>True</VSync>",
            "<WindowScale>5.0</WindowScale>",
            "<GrabMode>hold</GrabMode>",
            "<Jump><Keyboard><Keys>q</Keys></Keyboard></Jump>",
            "<Language>x<b/>y</Language>",
        ] {
            assert!(matches!(decode(body), Err(Error::Data(_))), "{body}");
        }
        for bytes in [
            "",
            "junk",
            "<Settings>",
            "<Settings></settings>",
            "<Settings/><x/>",
            "</a>",
        ] {
            let result = Settings::decode(bytes.as_bytes(), HOST);
            assert!(matches!(result, Err(Error::Format { .. })), "{bytes}");
        }
        assert!(Settings::decode(b"<SaveData />", HOST).is_err());
    }

    #[test]
    fn menu_actions_keep_an_input_of_their_own() {
        let mut settings = Settings::new(HOST);
        // Confirm has only C, so no other menu action may take it.
        assert!(!settings.bind(Action::Pause, Key::C));
        // Gameplay actions share freely.
        assert!(settings.bind(Action::Grab, Key::C));
        assert!(settings.bind(Action::Confirm, Key::Space));
        assert!(settings.bind(Action::Pause, Key::C));
        // Space is now the only key Confirm does not share.
        assert!(!settings.bind(Action::Cancel, Key::Space));

        assert!(settings.clear::<Key>(Action::Confirm));
        assert_eq!(settings.binding(Action::Confirm).keys(), [Key::Space]);
        assert!(!settings.clear::<Key>(Action::Confirm));
        assert!(settings.clear::<Key>(Action::Jump));
        assert!(settings.binding(Action::Jump).keys().is_empty());
        assert_eq!(settings.binding(Action::Jump).buttons().len(), 2);
    }

    #[test]
    fn remapping_drops_the_oldest_input() {
        let mut settings = Settings::new(HOST);
        for key in [
            Key::D1,
            Key::D2,
            Key::D3,
            Key::D4,
            Key::D5,
            Key::D6,
            Key::D7,
            Key::D8,
        ] {
            assert!(settings.remap(Action::Jump, key));
        }
        let keys = settings.binding(Action::Jump).keys();
        assert_eq!((keys.len(), keys[0]), (MAX_BINDINGS, Key::D1));
        // Refused as a repeat, but the oldest is gone all the same.
        assert!(!settings.remap(Action::Jump, Key::D8));
        assert_eq!(settings.binding(Action::Jump).keys()[0], Key::D2);

        settings.reset_keys(HOST);
        assert_eq!(settings, Settings::new(HOST));
    }

    #[test]
    fn keys_follow_the_keyboard_layout() {
        let azerty = Host {
            translate: &|key| match key {
                Key::Z => Key::W,
                Key::W => Key::Z,
                other => other,
            },
            ..HOST
        };
        let settings = Settings::new(azerty);
        let grab = [Key::W, Key::V, Key::LeftShift];
        assert_eq!(settings.binding(Action::Grab).keys(), grab);
        // The game's own quirk: loading translates again.
        let loaded = Settings::decode(&settings.encode(), azerty).unwrap();
        assert_eq!(loaded.binding(Action::Grab).keys()[0], Key::Z);
    }

    #[test]
    fn variants_unlock_at_24_hearts_and_stay_unlocked() {
        let mut settings = Settings::new(HOST);
        let mut save = save_with_hearts(23);
        assert!(!settings.unlock_variants(&save) && !settings.offers_variants(&save));
        save.cheat_mode = true;
        assert!(settings.offers_variants(&save));

        assert!(settings.unlock_variants(&save_with_hearts(24)));
        assert!(!settings.unlock_variants(&save_with_hearts(24)));
        assert!(settings.offers_variants(&SaveData::default()));
    }

    #[test]
    fn old_settings_owe_a_variants_check() {
        let owes = |body: &str| decode(body).unwrap().owes_variants_check();
        assert!(!Settings::new(HOST).owes_variants_check());
        assert!(owes(""));
        assert!(owes("<Version>1.2.4.2</Version>"));
        assert!(owes("<Version>1.2.4</Version>"));
        assert!(!owes("<Version>1.2.4.3</Version>"));
        assert!(!owes("<Version>1.2.10</Version>"));
        assert!(!owes("<VariantsUnlocked>true</VariantsUnlocked>"));
    }

    #[test]
    fn variant_speed_takes_double_steps_above_normal() {
        let walk = |mut speed, faster| {
            let mut seen = vec![speed];
            while step_variant_speed(speed, faster) != speed {
                speed = step_variant_speed(speed, faster);
                seen.push(speed);
            }
            seen
        };
        assert_eq!(walk(5, true), [5, 6, 7, 8, 9, 10, 12, 14, 16]);
        assert_eq!(walk(16, false), [16, 14, 12, 10, 9, 8, 7, 6, 5]);
    }

    #[test]
    fn input_modes_match_the_game() {
        assert!(GrabMode::Invert.is_grabbing(false, false));
        assert!(GrabMode::Toggle.is_grabbing(false, true));
        assert_eq!(CrouchDashMode::Press.dashes(true, true, true), (true, true));
        assert_eq!(
            CrouchDashMode::Hold.dashes(true, false, true),
            (false, true)
        );
        assert_eq!(
            CrouchDashMode::Hold.dashes(false, true, true),
            (false, false)
        );
    }

    #[test]
    fn store_keeps_a_backup_and_reports_damage() {
        let root = std::env::temp_dir().join(format!("strawberry-settings-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let store = SettingsStore::new(&root);
        assert!(store.load(HOST).unwrap().is_none());

        let settings = Settings::new(HOST);
        store.save(&settings).unwrap();
        assert_eq!(store.load(HOST).unwrap().as_ref(), Some(&settings));

        fs::write(store.path(), "junk").unwrap();
        assert!(store.load(HOST).is_err());
        assert_eq!(store.load_backup(HOST).unwrap(), Some(settings.clone()));

        // Text XML cannot hold fails the save and leaves the main file alone.
        let mut unwritable = settings;
        unwritable.default_file_name = "\u{1}".into();
        assert!(store.save(&unwritable).is_err());
        assert_eq!(fs::read(store.path()).unwrap(), b"junk");
        fs::remove_dir_all(&root).unwrap();
    }
}
