//! Plays Celeste's sound through the FMOD runtime that ships with the game
//! (FMOD Studio 1.10.14) on Linux, macOS and Windows.
//!
//! FMOD is proprietary, so nothing here links to it: [`Audio::open`] loads the
//! libraries and sound banks from the player's own copy at run time.
//!
//! ```ignore
//! let mut audio = Audio::open(game_folder, Output::Speakers)?;
//! audio.set_music("event:/music/lvl1/main", &[("layer1", 1.0)])?;
//! // Each tick:
//! audio.set_camera((camera_x, camera_y), false);
//! audio.play("event:/char/madeline/jump", Some((x, y)), &[])?;
//! audio.update()?;
//! ```
//!
//! The libraries must be for the same processor type as this program. On Linux,
//! `libfmod.so.10` also asks for an executable stack, which glibc 2.41 and later
//! refuse; see [`AudioError::Library`].

use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
use std::path::{Path, PathBuf};
use std::{fmt, mem, ptr};

use crate::runtime::content_root;

/// The FMOD headers the game was built with: 1.10.14. FMOD refuses to start if
/// its library disagrees, which also protects the signatures below.
const FMOD_VERSION: c_uint = 0x0001_1014;

/// In the order the game loads them. The strings bank is what lets FMOD look
/// events up by path.
const BANKS: [&str; 7] = [
    "Master Bank.bank",
    "Master Bank.strings.bank",
    "music.bank",
    "sfx.bank",
    "ui.bank",
    "dlc_music.bank",
    "dlc_sfx.bank",
];

/// Where each version of the game keeps FMOD, relative to `Content`, in the
/// order to look.
#[cfg(all(unix, not(target_os = "macos")))]
const LIBRARY_FOLDERS: &[&str] = &["../lib64"];
/// In the bundle, `Content` is in `Contents/Resources` and FMOD in
/// `Contents/MacOS/osx`. The rest covers copies unpacked by hand.
#[cfg(target_os = "macos")]
const LIBRARY_FOLDERS: &[&str] = &[
    "../../MacOS/osx",
    "../../MacOS",
    "../../Frameworks",
    "../osx",
    "..",
    "../lib64",
    "../lib",
];
#[cfg(windows)]
const LIBRARY_FOLDERS: &[&str] = &["..", "../x64", "../x86"];

/// The core library, then the Studio library that needs it.
#[cfg(all(unix, not(target_os = "macos")))]
const LIBRARIES: [&str; 2] = ["libfmod.so.10", "libfmodstudio.so.10"];
#[cfg(target_os = "macos")]
const LIBRARIES: [&str; 2] = ["libfmod.dylib", "libfmodstudio.dylib"];
#[cfg(windows)]
const LIBRARIES: [&str; 2] = ["fmod.dll", "fmodstudio.dll"];

/// The game's own SDL2 output for FMOD, which only the Linux version has. FMOD
/// itself plays through CoreAudio on macOS and WASAPI on Windows.
const SDL_OUTPUT: Option<&str> = if cfg!(all(unix, not(target_os = "macos"))) {
    Some("libfmod_SDL.so")
} else {
    None
};

const MAX_CHANNELS: c_int = 1024;
/// Half the gameplay resolution: sounds are placed relative to the view's centre.
const VIEW_CENTER: (f32, f32) = (160.0, 90.0);
/// How far the listener stands back from the gameplay plane.
const LISTENER_Z: f32 = -345.0;

const OK: c_int = 0;
const ERR_HEADER_MISMATCH: c_int = 20;
const ERR_FILE_NOTFOUND: c_int = 18;
const ERR_OUTPUT_INIT: c_int = 51;
const ERR_VERSION: c_int = 69;
const ERR_EVENT_NOTFOUND: c_int = 74;

const OUTPUT_NOSOUND_NRT: c_int = 4;
const STUDIO_INIT_NORMAL: c_uint = 0;
const STUDIO_INIT_SYNCHRONOUS_UPDATE: c_uint = 4;
const INIT_NORMAL: c_uint = 0;
/// Streams decode inside the update rather than on a thread of their own. An
/// update without a device takes no real time, so that thread falls behind and
/// the mixer plays the stream's 400 ms buffer over again.
const INIT_STREAM_FROM_UPDATE: c_uint = 1;
/// One tick of audio at FMOD's default 48 kHz.
const SAMPLES_PER_TICK: c_uint = 800;

type Handle = *mut c_void;

/// Where the mix goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    /// The default device. On Linux, through SDL2 like the original.
    Speakers,
    /// Nowhere, and no audio device is opened. Each [`Audio::update`] mixes one
    /// tick of sound, so events advance with game time, not the wall clock.
    Silent,
}

#[derive(Debug)]
pub enum AudioError {
    /// The system could not load a library or find a function in it.
    ///
    /// glibc 2.41 and later reject `libfmod.so.10` because it asks for an
    /// executable stack. From glibc 2.42, starting the program with
    /// `GLIBC_TUNABLES=glibc.rtld.execstack=2` allows it.
    Library(String),
    /// No loaded bank has an event with this path.
    UnknownEvent(String),
    /// Any other FMOD failure, with FMOD's own result code.
    Fmod { action: String, code: i32 },
}

pub type Result<T> = std::result::Result<T, AudioError>;

impl fmt::Display for AudioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Library(reason) => write!(f, "cannot load FMOD: {reason}"),
            Self::UnknownEvent(path) => write!(f, "no sound event named {path}"),
            Self::Fmod { action, code } => {
                write!(f, "FMOD could not {action}: ")?;
                match *code {
                    ERR_FILE_NOTFOUND => f.write_str("file not found"),
                    ERR_HEADER_MISMATCH => f.write_str("the library is not FMOD 1.10"),
                    ERR_OUTPUT_INIT => f.write_str("the audio device did not open"),
                    ERR_VERSION => f.write_str("the file is for another FMOD version"),
                    code => write!(f, "error {code}"),
                }
            }
        }
    }
}

impl std::error::Error for AudioError {}

/// Turns an FMOD result code into a `Result`. `action` completes "could not ...".
fn check(code: c_int, action: impl FnOnce() -> String) -> Result<()> {
    if code == OK {
        Ok(())
    } else {
        Err(AudioError::Fmod {
            action: action(),
            code,
        })
    }
}

fn c_string(text: &str) -> Result<CString> {
    CString::new(text).map_err(|_| AudioError::UnknownEvent(text.escape_debug().to_string()))
}

/// A path as FMOD and `dlopen` take it. The bytes are the path's own on Unix and
/// UTF-8 on Windows, where FMOD expects it.
fn c_path(path: &Path) -> Result<CString> {
    CString::new(path.as_os_str().as_encoded_bytes())
        .map_err(|_| AudioError::Library(format!("{} has a zero byte", path.display())))
}

/// The system's dynamic loader. Neither version unloads a library: FMOD keeps
/// threads and global state.
#[cfg(unix)]
mod loader {
    use super::*;

    // The standard library already links the dynamic loader, so this needs no crate.
    unsafe extern "C" {
        fn dlopen(path: *const c_char, flags: c_int) -> Handle;
        fn dlsym(library: Handle, name: *const c_char) -> Handle;
        fn dlerror() -> *const c_char;
    }
    const RTLD_NOW: c_int = 2;

    fn error() -> AudioError {
        // SAFETY: `dlerror` returns null or a string valid until this thread's next
        // loader call, and it is copied before then.
        let message = unsafe {
            let message = dlerror();
            if message.is_null() {
                "unknown error".to_owned()
            } else {
                CStr::from_ptr(message).to_string_lossy().into_owned()
            }
        };
        AudioError::Library(message)
    }

    pub fn load_library(path: &Path) -> Result<Handle> {
        let c_path = c_path(path)?;
        // SAFETY: `c_path` is a valid string. Loading runs the library's own setup
        // code, which the caller accepted by pointing us at this game folder.
        let library = unsafe { dlopen(c_path.as_ptr(), RTLD_NOW) };
        if library.is_null() {
            Err(error())
        } else {
            Ok(library)
        }
    }

    /// `_argument_bytes` only matters on 32-bit Windows.
    pub fn find_function(library: Handle, name: &CStr, _argument_bytes: usize) -> Result<Handle> {
        // SAFETY: `library` came from `load_library`, which never unloads it.
        let function = unsafe { dlsym(library, name.as_ptr()) };
        if function.is_null() {
            Err(error())
        } else {
            Ok(function)
        }
    }
}

#[cfg(windows)]
mod loader {
    use super::*;
    use std::io;
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryW(path: *const u16) -> Handle;
        fn GetProcAddress(library: Handle, name: *const c_char) -> Handle;
    }
    const ERROR_BAD_EXE_FORMAT: i32 = 193;

    pub fn load_library(path: &Path) -> Result<Handle> {
        // `LoadLibraryW` needs backslashes, and searches the system for a path
        // that is not absolute. This settles both, and any `..`. It only fails
        // for an empty path, which then fails to load.
        let full = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        let wide: Vec<u16> = full.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: `wide` ends in a zero. Loading runs the library's own setup
        // code, which the caller accepted by pointing us at this game folder.
        let library = unsafe { LoadLibraryW(wide.as_ptr()) };
        if !library.is_null() {
            return Ok(library);
        }
        // This is `GetLastError`, with the system's text for the code.
        let error = io::Error::last_os_error();
        let reason = match error.raw_os_error() {
            // The system's own text does not say what is wrong.
            Some(ERROR_BAD_EXE_FORMAT) => format!(
                "not a {}-bit library, which this build of strawberry needs",
                usize::BITS
            ),
            _ => error.to_string(),
        };
        Err(AudioError::Library(format!("{}: {reason}", full.display())))
    }

    /// `argument_bytes` is the size of all the function's arguments. 32-bit
    /// libraries may put it in the exported name, as in `_FMOD_System_Close@4`.
    pub fn find_function(library: Handle, name: &CStr, argument_bytes: usize) -> Result<Handle> {
        // SAFETY: `library` came from `load_library`, which never unloads it.
        let find = |name: &CStr| unsafe { GetProcAddress(library, name.as_ptr()) };
        let mut function = find(name);
        if function.is_null() && cfg!(target_arch = "x86") {
            let decorated = format!("_{}@{argument_bytes}", name.to_string_lossy());
            function = find(&c_string(&decorated)?);
        }
        if function.is_null() {
            let error = io::Error::last_os_error();
            let name = name.to_string_lossy();
            Err(AudioError::Library(format!("{name}: {error}")))
        } else {
            Ok(function)
        }
    }
}
use loader::{find_function, load_library};

/// Loads FMOD's core and Studio libraries from the first folder whose copies
/// work, and returns that folder too.
fn load_fmod(content: &Path) -> Result<(Handle, Handle, PathBuf)> {
    let folders = || LIBRARY_FOLDERS.iter().map(|folder| content.join(folder));
    let mut present: Vec<_> = folders()
        .filter(|folder| folder.join(LIBRARIES[0]).is_file())
        .collect();
    if present.is_empty() {
        // Let the system say what is wrong with the usual place.
        present.extend(folders().next());
    }
    let mut failure = None;
    for folder in present {
        // Core first: the other libraries need it, and the loader then finds it
        // by name although it is outside the system folders.
        let loaded = load_library(&folder.join(LIBRARIES[0]))
            .and_then(|core| Ok((core, load_library(&folder.join(LIBRARIES[1]))?)));
        match loaded {
            Ok((core, studio)) => return Ok((core, studio, folder)),
            // A later folder may hold copies for this processor type.
            Err(error) => failure = failure.or(Some(error)),
        }
    }
    Err(failure.expect("at least one folder was tried"))
}

/// Declares the FMOD functions this module uses as a struct of pointers, so
/// each name and signature appears once. All of them return a result code.
/// `extern "system"` is FMOD's `F_API`: stdcall on 32-bit Windows, C elsewhere.
macro_rules! fmod_functions {
    ($($library:ident { $($field:ident = $symbol:literal ($($argument:ty),*);)* })*) => {
        struct Fmod { $($($field: unsafe extern "system" fn($($argument),*) -> c_int,)*)* }

        impl Fmod {
            fn find($($library: Handle),*) -> Result<Fmod> {
                Ok(Fmod {
                    $($($field: {
                        // Every argument takes a whole number of 4-byte stack slots.
                        let argument_bytes = 0 $(+ mem::size_of::<$argument>())*;
                        let function = find_function($library, $symbol, argument_bytes)?;
                        // SAFETY: the signature is the one the game itself
                        // declares for this symbol in FMOD 1.10.14.
                        unsafe {
                            mem::transmute::<Handle, unsafe extern "system" fn($($argument),*) -> c_int>(
                                function,
                            )
                        }
                    },)*)*
                })
            }
        }
    };
}

// FMOD's booleans are 32-bit integers.
fmod_functions! {
    core {
        set_output = c"FMOD_System_SetOutput" (Handle, c_int);
        set_buffer_size = c"FMOD_System_SetDSPBufferSize" (Handle, c_uint, c_int);
    }
    studio {
        system_create = c"FMOD_Studio_System_Create" (*mut Handle, c_uint);
        system_initialize = c"FMOD_Studio_System_Initialize" (Handle, c_int, c_uint, c_uint, Handle);
        system_core = c"FMOD_Studio_System_GetLowLevelSystem" (Handle, *mut Handle);
        system_update = c"FMOD_Studio_System_Update" (Handle);
        system_unload = c"FMOD_Studio_System_UnloadAll" (Handle);
        system_release = c"FMOD_Studio_System_Release" (Handle);
        system_listener = c"FMOD_Studio_System_SetListenerAttributes" (Handle, c_int, *const Placement);
        system_load_bank = c"FMOD_Studio_System_LoadBankFile" (Handle, *const c_char, c_uint, *mut Handle);
        system_event = c"FMOD_Studio_System_GetEvent" (Handle, *const c_char, *mut Handle);
        system_bus = c"FMOD_Studio_System_GetBus" (Handle, *const c_char, *mut Handle);
        system_vca = c"FMOD_Studio_System_GetVCA" (Handle, *const c_char, *mut Handle);
        bank_load_samples = c"FMOD_Studio_Bank_LoadSampleData" (Handle);
        event_load_samples = c"FMOD_Studio_EventDescription_LoadSampleData" (Handle);
        event_is_3d = c"FMOD_Studio_EventDescription_Is3D" (Handle, *mut c_int);
        event_create = c"FMOD_Studio_EventDescription_CreateInstance" (Handle, *mut Handle);
        sound_start = c"FMOD_Studio_EventInstance_Start" (Handle);
        sound_stop = c"FMOD_Studio_EventInstance_Stop" (Handle, c_int);
        sound_release = c"FMOD_Studio_EventInstance_Release" (Handle);
        sound_state = c"FMOD_Studio_EventInstance_GetPlaybackState" (Handle, *mut c_int);
        sound_set_paused = c"FMOD_Studio_EventInstance_SetPaused" (Handle, c_int);
        sound_set_parameter = c"FMOD_Studio_EventInstance_SetParameterValue" (Handle, *const c_char, f32);
        sound_cue = c"FMOD_Studio_EventInstance_TriggerCue" (Handle);
        sound_place = c"FMOD_Studio_EventInstance_Set3DAttributes" (Handle, *const Placement);
        bus_set_paused = c"FMOD_Studio_Bus_SetPaused" (Handle, c_int);
        bus_set_mute = c"FMOD_Studio_Bus_SetMute" (Handle, c_int);
        bus_stop = c"FMOD_Studio_Bus_StopAllEvents" (Handle, c_int);
        vca_set_volume = c"FMOD_Studio_VCA_SetVolume" (Handle, f32);
    }
}

/// `FMOD_3D_ATTRIBUTES`.
#[repr(C)]
struct Placement {
    position: [f32; 3],
    velocity: [f32; 3],
    forward: [f32; 3],
    up: [f32; 3],
}

impl Placement {
    fn at(position: [f32; 3]) -> Placement {
        Placement {
            position,
            velocity: [0.0; 3],
            forward: [0.0, 0.0, 1.0],
            up: [0.0, 1.0, 0.0],
        }
    }
}

/// One instance of an event. Pass it back to [`Audio`] to control it.
///
/// It is safe to keep after the sound has ended: FMOD checks every handle, so
/// controlling a sound that is gone does nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sound {
    handle: Handle,
    is_3d: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Playback {
    Playing,
    /// Held at a sustain point until told to go on.
    Sustaining,
    /// Ended, never started, or no longer exists.
    Stopped,
    Starting,
    /// Fading out.
    Stopping,
}

/// How a sound ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum Stop {
    Fade = 0,
    Cut = 1,
}

/// A long-running event of which one plays at a time, such as the music.
#[derive(Default)]
struct Track {
    path: String,
    sound: Option<Sound>,
}

/// The sound system. Dropping it stops all sound.
///
/// With [`Output::Speakers`], drop it before the SDL context.
pub struct Audio {
    fmod: Fmod,
    system: Handle,
    /// Events already looked up, with whether each is 3D.
    events: HashMap<String, (Handle, bool)>,
    camera: (f32, f32),
    mirrored: bool,
    music: Track,
    alt_music: Track,
    ambience: Track,
    /// Snapshots are mixer presets that FMOD treats as events. Each is created
    /// on first use, then restarted.
    mains_mute: Option<Sound>,
    underwater: Option<Sound>,
    is_underwater: bool,
    /// Unlike the other snapshots, made anew for each pause, as in the game.
    pause_mix: Option<Sound>,
    updates: u64,
}

impl Audio {
    /// Starts FMOD and loads every bank. `path` is anything [`Content::open`]
    /// accepts. Runs native code from that folder.
    ///
    /// [`Content::open`]: crate::runtime::Content::open
    ///
    /// Sample data goes on loading in the background afterwards. A sound
    /// played before its samples arrive starts once they do.
    ///
    /// Fails if there is no audio device. The game can go on without sound.
    pub fn open(path: &Path, output: Output) -> Result<Audio> {
        let content = content_root(path);
        let (core, studio, libraries) = load_fmod(&content)?;
        let fmod = Fmod::find(core, studio)?;

        let mut system = ptr::null_mut();
        // SAFETY: `system` is a valid place for the new handle.
        let code = unsafe { (fmod.system_create)(&mut system, FMOD_VERSION) };
        check(code, || "start".to_owned())?;
        // From here on, dropping `audio` releases the system on any error.
        let audio = Audio {
            fmod,
            system,
            events: HashMap::new(),
            camera: (0.0, 0.0),
            mirrored: false,
            music: Track::default(),
            alt_music: Track::default(),
            ambience: Track::default(),
            mains_mute: None,
            underwater: None,
            is_underwater: false,
            pause_mix: None,
            updates: 0,
        };
        audio.initialize(output, &libraries)?;
        for bank in BANKS {
            audio.load_bank(&content.join("FMOD/Desktop").join(bank))?;
        }
        Ok(audio)
    }

    fn initialize(&self, output: Output, libraries: &Path) -> Result<()> {
        let mut core = ptr::null_mut();
        // SAFETY: `self.system` is live, and `core` is a valid place for a handle.
        let code = unsafe { (self.fmod.system_core)(self.system, &mut core) };
        check(code, || "reach its mixer".to_owned())?;

        // The output has to be chosen before the system is initialized.
        let (studio_flags, core_flags) = match output {
            Output::Speakers => {
                if let Some(plugin) = SDL_OUTPUT {
                    // If SDL has no audio it logs that and leaves FMOD to look
                    // for a device itself, so the failure shows up when the
                    // system is initialized.
                    let plugin = load_library(&libraries.join(plugin))?;
                    let register =
                        find_function(plugin, c"FMOD_SDL_Register", mem::size_of::<Handle>())?;
                    // SAFETY: the game declares it as `void FMOD_SDL_Register(system)`.
                    unsafe {
                        mem::transmute::<Handle, unsafe extern "C" fn(Handle)>(register)(core);
                    }
                }
                (STUDIO_INIT_NORMAL, INIT_NORMAL)
            }
            Output::Silent => {
                // SAFETY: `core` is a live system that is not initialized yet.
                let (output, buffer) = unsafe {
                    (
                        (self.fmod.set_output)(core, OUTPUT_NOSOUND_NRT),
                        (self.fmod.set_buffer_size)(core, SAMPLES_PER_TICK, 4),
                    )
                };
                check(output, || "turn its output off".to_owned())?;
                check(buffer, || "set its buffer size".to_owned())?;
                (STUDIO_INIT_SYNCHRONOUS_UPDATE, INIT_STREAM_FROM_UPDATE)
            }
        };

        let listener = Placement::at([0.0, 0.0, LISTENER_Z]);
        // SAFETY: `self.system` is live. FMOD copies the listener's placement.
        unsafe {
            let code = (self.fmod.system_initialize)(
                self.system,
                MAX_CHANNELS,
                studio_flags,
                core_flags,
                ptr::null_mut(),
            );
            check(code, || "open its output".to_owned())?;
            let code = (self.fmod.system_listener)(self.system, 0, &listener);
            check(code, || "place the listener".to_owned())
        }
    }

    fn load_bank(&self, path: &Path) -> Result<()> {
        let action = || format!("load {}", path.display());
        let c_path = c_path(path)?;
        let mut bank = ptr::null_mut();
        // SAFETY: the system is live, the path is a valid string, and `bank` is
        // a valid place for the handle the second call uses.
        unsafe {
            let code = (self.fmod.system_load_bank)(self.system, c_path.as_ptr(), 0, &mut bank);
            check(code, action)?;
            check((self.fmod.bank_load_samples)(bank), action)
        }
    }

    /// Sends this tick's changes to the mixer. Call once per tick.
    pub fn update(&mut self) -> Result<()> {
        self.updates += 1;
        // SAFETY: `self.system` is live.
        check(unsafe { (self.fmod.system_update)(self.system) }, || {
            "update".to_owned()
        })
    }

    /// How often [`Audio::update`] ran. A tick of the game adds exactly one, or
    /// sound and picture drift apart.
    pub fn updates(&self) -> u64 {
        self.updates
    }

    /// Sets the view's top left corner, which places sounds from now on.
    /// `mirrored` is the Mirror Mode variant, which swaps left and right.
    pub fn set_camera(&mut self, camera: (f32, f32), mirrored: bool) {
        self.camera = camera;
        self.mirrored = mirrored;
    }

    pub(crate) fn camera(&self) -> (f32, f32) {
        self.camera
    }

    /// Starts an event that ends by itself. `at` is in level pixels and has no
    /// effect on events that are not 3D.
    pub fn play(
        &mut self,
        path: &str,
        at: Option<(f32, f32)>,
        parameters: &[(&str, f32)],
    ) -> Result<Sound> {
        let sound = self.play_loop(path, at, parameters)?;
        // Releasing a playing sound only tells FMOD to free it when it ends.
        // SAFETY: `sound` is an instance handle.
        unsafe { (self.fmod.sound_release)(sound.handle) };
        Ok(sound)
    }

    /// Starts an event that lasts until [`Audio::stop`], which also frees it.
    pub fn play_loop(
        &mut self,
        path: &str,
        at: Option<(f32, f32)>,
        parameters: &[(&str, f32)],
    ) -> Result<Sound> {
        let sound = self.create(path)?;
        if let Some(at) = at {
            self.set_position(sound, at);
        }
        self.set_parameters(sound, parameters);
        self.start(sound)?;
        Ok(sound)
    }

    fn start(&self, sound: Sound) -> Result<()> {
        // SAFETY: `sound` is an instance handle.
        check(unsafe { (self.fmod.sound_start)(sound.handle) }, || {
            "start a sound".to_owned()
        })
    }

    fn create(&mut self, path: &str) -> Result<Sound> {
        let (event, is_3d) = match self.events.get(path) {
            Some(&known) => known,
            None => {
                let found = self.find_event(path)?;
                self.events.insert(path.to_owned(), found);
                found
            }
        };
        let mut handle = ptr::null_mut();
        // SAFETY: `event` stays valid while the banks are loaded, which is as
        // long as `self` lives.
        let code = unsafe { (self.fmod.event_create)(event, &mut handle) };
        check(code, || format!("create {path}"))?;
        Ok(Sound { handle, is_3d })
    }

    fn find_event(&self, path: &str) -> Result<(Handle, bool)> {
        let c_path = c_string(path)?;
        let (mut event, mut is_3d) = (ptr::null_mut(), 0);
        // SAFETY: the system is live and every pointer is valid for its call.
        unsafe {
            let code = (self.fmod.system_event)(self.system, c_path.as_ptr(), &mut event);
            if code == ERR_EVENT_NOTFOUND {
                return Err(AudioError::UnknownEvent(path.to_owned()));
            }
            check(code, || format!("find {path}"))?;
            check((self.fmod.event_load_samples)(event), || {
                format!("load the samples of {path}")
            })?;
            check((self.fmod.event_is_3d)(event, &mut is_3d), || {
                format!("inspect {path}")
            })?;
        }
        Ok((event, is_3d != 0))
    }

    /// Ends a sound and frees it.
    pub fn stop(&self, sound: Sound, how: Stop) {
        // SAFETY: `sound` is an instance handle, which FMOD checks.
        unsafe {
            (self.fmod.sound_stop)(sound.handle, how as c_int);
            (self.fmod.sound_release)(sound.handle);
        }
    }

    pub fn set_paused(&self, sound: Sound, paused: bool) {
        // SAFETY: `sound` is an instance handle, which FMOD checks.
        unsafe { (self.fmod.sound_set_paused)(sound.handle, paused.into()) };
    }

    /// Moves a sound to a point in level pixels. A sound does not follow the
    /// camera, so call this each tick for one that lasts.
    pub fn set_position(&self, sound: Sound, at: (f32, f32)) {
        if !sound.is_3d {
            return;
        }
        let x = at.0 - (self.camera.0 + VIEW_CENTER.0);
        let y = at.1 - (self.camera.1 + VIEW_CENTER.1);
        let placement = Placement::at([if self.mirrored { -x } else { x }, y, 0.0]);
        // SAFETY: `sound` is an instance handle, which FMOD checks, and FMOD
        // copies the placement.
        unsafe { (self.fmod.sound_place)(sound.handle, &placement) };
    }

    /// Returns whether the event has this parameter. The game sets some, such
    /// as music layers, on events that lack them, so that is not an error.
    pub fn set_parameter(&self, sound: Sound, name: &str, value: f32) -> bool {
        let Ok(name) = CString::new(name) else {
            return false;
        };
        // SAFETY: `sound` is an instance handle, which FMOD checks, and `name`
        // is a valid string.
        unsafe { (self.fmod.sound_set_parameter)(sound.handle, name.as_ptr(), value) == OK }
    }

    fn set_parameters(&self, sound: Sound, parameters: &[(&str, f32)]) {
        for &(name, value) in parameters {
            self.set_parameter(sound, name, value);
        }
    }

    pub fn playback(&self, sound: Sound) -> Playback {
        let mut state = 0;
        // SAFETY: `sound` is an instance handle, which FMOD checks, and `state`
        // is a valid place for the answer.
        let code = unsafe { (self.fmod.sound_state)(sound.handle, &mut state) };
        match state {
            _ if code != OK => Playback::Stopped,
            0 => Playback::Playing,
            1 => Playback::Sustaining,
            3 => Playback::Starting,
            4 => Playback::Stopping,
            _ => Playback::Stopped,
        }
    }

    /// Makes `path` the music, fading out what played before. If it is already
    /// playing, only the parameters change. An empty path stops the music.
    ///
    /// Rooms name their music by handle; see [`event_for_handle`].
    pub fn set_music(&mut self, path: &str, parameters: &[(&str, f32)]) -> Result<()> {
        let mut track = mem::take(&mut self.music);
        let result = self.set_track(&mut track, path, parameters);
        self.music = track;
        result
    }

    pub fn stop_music(&mut self, how: Stop) {
        if let Some(sound) = mem::take(&mut self.music).sound {
            self.stop(sound, how);
        }
    }

    /// Lets the music go on past the sustain point where it is held, or skip
    /// the next one it reaches. The Prologue does this at the first dash.
    /// Returns whether there is music that has such a point.
    pub fn cue_music(&self) -> bool {
        self.music.sound.is_some_and(|music| {
            // SAFETY: `music` is an instance handle, which FMOD checks.
            unsafe { (self.fmod.sound_cue)(music.handle) == OK }
        })
    }

    /// Like [`Audio::set_music`], for the background ambience.
    pub fn set_ambience(&mut self, path: &str, parameters: &[(&str, f32)]) -> Result<()> {
        let mut track = mem::take(&mut self.ambience);
        let result = self.set_track(&mut track, path, parameters);
        self.ambience = track;
        result
    }

    /// Plays `path` over the main music, which goes quiet until this is called
    /// again with an empty path.
    pub fn set_alt_music(&mut self, path: &str) -> Result<()> {
        if path.is_empty() {
            self.fade_snapshot(self.mains_mute);
        } else if !self.alt_music.path.eq_ignore_ascii_case(path) {
            self.mains_mute =
                Some(self.start_snapshot(self.mains_mute, "snapshot:/music_mains_mute")?);
        }
        let mut track = mem::take(&mut self.alt_music);
        let result = self.set_track(&mut track, path, &[]);
        self.alt_music = track;
        result
    }

    /// The path of the current music, empty when there is none.
    pub fn music(&self) -> &str {
        &self.music.path
    }

    /// The current music's handle, for parameters such as `end` at a results
    /// screen. `None` when no music is playing.
    pub fn music_sound(&self) -> Option<Sound> {
        self.music.sound
    }

    /// An event that fails to start leaves the track empty, not on the old one.
    fn set_track(
        &mut self,
        track: &mut Track,
        path: &str,
        parameters: &[(&str, f32)],
    ) -> Result<()> {
        // The game also treats the word "null" as no event.
        let path = if path == "null" { "" } else { path };
        if !path.is_empty() && track.path.eq_ignore_ascii_case(path) {
            if let Some(sound) = track.sound {
                self.set_parameters(sound, parameters);
            }
            return Ok(());
        }
        if let Some(old) = mem::take(track).sound {
            self.stop(old, Stop::Fade);
        }
        if !path.is_empty() {
            *track = Track {
                sound: Some(self.play_loop(path, None, parameters)?),
                path: path.to_owned(),
            };
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn has_loaded_event(&self, path: &str) -> bool {
        self.events.contains_key(path)
    }

    #[cfg(test)]
    pub(crate) fn is_underwater(&self) -> bool {
        self.is_underwater
    }

    /// Muffles the mix while the player is under water.
    pub fn set_underwater(&mut self, underwater: bool) -> Result<()> {
        if underwater && !self.is_underwater {
            self.underwater = Some(self.start_snapshot(self.underwater, "snapshot:/underwater")?);
        } else if !underwater {
            self.fade_snapshot(self.underwater);
        }
        self.is_underwater = underwater;
        Ok(())
    }

    /// Pauses the level's sounds, plays the pause sound and softens the music.
    /// The music of the Prologue's collapsing bridge pauses instead, because
    /// it is timed to the action. Call it when the level pauses.
    pub fn enter_pause(&mut self) -> Result<()> {
        if self.music.path == "event:/music/lvl0/bridge" {
            self.pause_music(true)?;
        }
        self.pause_gameplay(true)?;
        self.play("event:/ui/game/pause", None, &[])?;
        if self.pause_mix.is_none() {
            self.pause_mix = Some(self.start_snapshot(None, "snapshot:/pause_menu")?);
        }
        Ok(())
    }

    /// Undoes [`Audio::enter_pause`]. Call it on every way out of the pause
    /// menu and when the level ends; it does no harm if the level is not
    /// paused. Resuming also plays `event:/ui/game/unpause`, but other ways out
    /// do not, so that is left to the menu.
    ///
    /// The game waits for the 0.15 s after resuming in which play stays frozen.
    pub fn leave_pause(&mut self) -> Result<()> {
        if let Some(mix) = self.pause_mix.take() {
            self.stop(mix, Stop::Fade);
        }
        self.pause_music(false)?;
        self.pause_gameplay(false)
    }

    /// Lifts the softening while a volume slider in the pause menu's options is
    /// selected, so the player hears the real volume. Does nothing outside a
    /// pause.
    pub fn preview_volume(&self, preview: bool) -> Result<()> {
        match self.pause_mix {
            Some(mix) if !preview => self.start(mix),
            mix => {
                self.fade_snapshot(mix);
                Ok(())
            }
        }
    }

    fn start_snapshot(&mut self, snapshot: Option<Sound>, path: &str) -> Result<Sound> {
        let snapshot = match snapshot {
            Some(snapshot) => snapshot,
            None => self.create(path)?,
        };
        self.start(snapshot)?;
        Ok(snapshot)
    }

    /// Ends a snapshot but keeps it, so it can start again.
    fn fade_snapshot(&self, snapshot: Option<Sound>) {
        if let Some(snapshot) = snapshot {
            // SAFETY: `snapshot` is an instance handle, which FMOD checks.
            unsafe { (self.fmod.sound_stop)(snapshot.handle, Stop::Fade as c_int) };
        }
    }

    /// From 0 to 1. The game's settings menu stores tenths of this.
    pub fn set_music_volume(&self, volume: f32) -> Result<()> {
        self.set_volume("vca:/music", volume)
    }

    /// Covers gameplay and menu sounds, from 0 to 1.
    pub fn set_sound_volume(&self, volume: f32) -> Result<()> {
        self.set_volume("vca:/gameplay_sfx", volume)?;
        self.set_volume("vca:/ui_sfx", volume)
    }

    fn set_volume(&self, path: &str, volume: f32) -> Result<()> {
        let vca = self.find_mixer(self.fmod.system_vca, path)?;
        // SAFETY: `vca` was just looked up.
        check(unsafe { (self.fmod.vca_set_volume)(vca, volume) }, || {
            format!("set the volume of {path}")
        })
    }

    pub fn pause_music(&self, paused: bool) -> Result<()> {
        self.pause_bus("bus:/music", paused)
    }

    /// Pauses the sounds of the level, including its musical stings, for the
    /// pause menu. Music and menu sounds go on.
    pub fn pause_gameplay(&self, paused: bool) -> Result<()> {
        self.pause_bus("bus:/gameplay_sfx", paused)?;
        self.pause_bus("bus:/music/stings", paused)
    }

    pub fn pause_menu_sounds(&self, paused: bool) -> Result<()> {
        self.pause_bus("bus:/ui_sfx", paused)
    }

    /// Pauses a group of sounds, such as `bus:/gameplay_sfx/ambience`.
    pub fn pause_bus(&self, path: &str, paused: bool) -> Result<()> {
        let bus = self.find_mixer(self.fmod.system_bus, path)?;
        // SAFETY: `bus` was just looked up.
        check(
            unsafe { (self.fmod.bus_set_paused)(bus, paused.into()) },
            || format!("pause {path}"),
        )
    }

    pub fn mute_bus(&self, path: &str, muted: bool) -> Result<()> {
        let bus = self.find_mixer(self.fmod.system_bus, path)?;
        // SAFETY: `bus` was just looked up.
        check(
            unsafe { (self.fmod.bus_set_mute)(bus, muted.into()) },
            || format!("mute {path}"),
        )
    }

    /// Stops every sound in a group.
    pub fn stop_bus(&self, path: &str, how: Stop) -> Result<()> {
        let bus = self.find_mixer(self.fmod.system_bus, path)?;
        // SAFETY: `bus` was just looked up.
        check(unsafe { (self.fmod.bus_stop)(bus, how as c_int) }, || {
            format!("stop {path}")
        })
    }

    /// Looks up a bus or a volume control with the matching FMOD function.
    fn find_mixer(
        &self,
        find: unsafe extern "system" fn(Handle, *const c_char, *mut Handle) -> c_int,
        path: &str,
    ) -> Result<Handle> {
        let c_path = c_string(path)?;
        let mut found = ptr::null_mut();
        // SAFETY: the system is live and both pointers are valid for the call.
        let code = unsafe { find(self.system, c_path.as_ptr(), &mut found) };
        check(code, || format!("find {path}"))?;
        Ok(found)
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        // SAFETY: this is the last use of the system. Every handle from it
        // goes stale here.
        unsafe {
            (self.fmod.system_unload)(self.system);
            (self.fmod.system_release)(self.system);
        }
    }
}

/// Owns the handle until a different path (including silence) replaces it.
#[derive(Default)]
struct Channel(Option<(&'static str, Sound)>);

impl Channel {
    fn select(&mut self, audio: &mut Audio, path: Option<&'static str>, stop: Stop) -> Result<()> {
        if self.0.map(|(current, _)| current) == path {
            return Ok(());
        }
        if let Some((_, sound)) = self.0.take() {
            audio.stop(sound, stop);
        }
        if let Some(path) = path {
            self.0 = Some((path, audio.play_loop(path, None, &[])?));
        }
        Ok(())
    }
}

fn speed_snapshot(speed: i32) -> Option<&'static str> {
    Some(match speed {
        5 => "snapshot:/assist_game_speed/assist_speed_50",
        6 => "snapshot:/assist_game_speed/assist_speed_60",
        7 => "snapshot:/assist_game_speed/assist_speed_70",
        8 => "snapshot:/assist_game_speed/assist_speed_80",
        9 => "snapshot:/assist_game_speed/assist_speed_90",
        12 => "snapshot:/variant_speed/variant_speed_120",
        14 => "snapshot:/variant_speed/variant_speed_140",
        16 => "snapshot:/variant_speed/variant_speed_160",
        _ => return None,
    })
}

fn speech_parameters(expression: u8) -> [(&'static str, f32); 2] {
    [
        ("dialogue_portrait", f32::from(expression)),
        ("dialogue_end", if expression == 0 { 1.0 } else { 0.0 }),
    ]
}

#[derive(Default)]
pub(crate) struct LevelMix {
    speed: Channel,
    snapshot: Channel,
    phone: Channel,
    voices: HashMap<&'static str, Sound>,
    current: Option<crate::dialog::Talker>,
}

impl LevelMix {
    pub fn speed(&mut self, audio: &mut Audio, speed: i32) -> Result<()> {
        self.speed.select(audio, speed_snapshot(speed), Stop::Fade)
    }

    pub fn dialogue(
        &mut self,
        audio: &mut Audio,
        words: Option<crate::dialog::Dialogue>,
    ) -> Result<()> {
        self.snapshot.select(
            audio,
            words.map(|_| "snapshot:/dialogue_in_progress"),
            Stop::Fade,
        )?;
        let next = words.and_then(|words| words.0);
        if self.current != next {
            if let Some(old) = self.current.take()
                && next.is_none_or(|speaker| speaker.event != old.event)
            {
                audio.set_parameters(self.voices[old.event], &speech_parameters(0));
            }
            self.phone
                .select(audio, next.and_then(|speaker| speaker.phone), Stop::Cut)?;
            if let Some(speaker) = next {
                let parameters = speech_parameters(speaker.expression);
                // Reuse a speaker across pauses, expressions and turns in this box.
                if let Some(&voice) = self.voices.get(speaker.event) {
                    audio.set_parameters(voice, &parameters);
                    if speaker.expression != 0 && audio.playback(voice) == Playback::Stopped {
                        audio.start(voice)?;
                    }
                } else {
                    let voice = audio.play_loop(speaker.event, None, &parameters)?;
                    self.voices.insert(speaker.event, voice);
                }
                self.current = Some(speaker);
            }
        }
        if words.is_none() && !self.voices.is_empty() {
            for (_, sound) in self.voices.drain() {
                audio.stop(sound, Stop::Cut);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod mix_tests {
    use super::*;
    use crate::dialog::{Dialogue, Talker};

    #[test]
    fn missing_libraries_are_named() {
        let folder = std::env::temp_dir().join("strawberry-no-such-game/Content");
        let message = load_fmod(&folder).unwrap_err().to_string();
        assert!(message.starts_with("cannot load FMOD: "), "{message}");
        assert!(message.contains(LIBRARIES[0]), "{message}");
    }

    #[test]
    fn only_authored_speeds_have_snapshots() {
        let speeds: Vec<_> = (0..=20)
            .filter(|&value| speed_snapshot(value).is_some())
            .collect();
        assert_eq!(speeds, [5, 6, 7, 8, 9, 12, 14, 16]);
        for speed in speeds {
            let path = speed_snapshot(speed).unwrap();
            assert!(path.ends_with((speed * 10).to_string().as_str()));
            assert_eq!(path.contains("variant_speed"), speed > 10);
        }
        assert_eq!(
            speech_parameters(0),
            [("dialogue_portrait", 0.0), ("dialogue_end", 1.0)]
        );
        assert_eq!(
            speech_parameters(8),
            [("dialogue_portrait", 8.0), ("dialogue_end", 0.0)]
        );
    }

    #[test]
    #[ignore = "requires CELESTE_GAME libraries and sound banks"]
    fn dialogue_and_speed_handles_are_reused_and_released() {
        let game = std::env::var_os("CELESTE_GAME").unwrap();
        let mut audio = Audio::open(Path::new(&game), Output::Silent).unwrap();
        let mut mix = LevelMix::default();
        for speed in [5, 6, 7, 8, 9, 12, 14, 16] {
            mix.speed(&mut audio, speed).unwrap();
            let handle = mix.speed.0.unwrap();
            audio.update().unwrap();
            mix.speed(&mut audio, speed).unwrap();
            assert_eq!(mix.speed.0, Some(handle));
        }
        let before_pause = mix.speed.0;
        audio.enter_pause().unwrap();
        mix.speed(&mut audio, 16).unwrap();
        assert_eq!(mix.speed.0, before_pause);
        mix.speed(&mut audio, 5).unwrap();
        assert_ne!(mix.speed.0, before_pause);
        audio.leave_pause().unwrap();
        mix.speed(&mut audio, 10).unwrap();
        assert!(mix.speed.0.is_none());
        let caller = Talker {
            event: "event:/char/dialogue/mom",
            phone: Some("event:/char/dialogue/sfx_support/phone_static_mom"),
            expression: 2,
        };
        let speak = |talker| Some(Dialogue(Some(talker)));
        mix.dialogue(&mut audio, speak(caller)).unwrap();
        let first = mix.voices[caller.event];
        assert!(audio.set_parameter(first, "dialogue_portrait", 2.0));
        assert!(audio.set_parameter(first, "dialogue_end", 0.0));
        let phone = mix.phone.0.unwrap();
        let snapshot = mix.snapshot.0.unwrap();
        audio.update().unwrap();
        mix.dialogue(
            &mut audio,
            speak(Talker {
                expression: 0,
                ..caller
            }),
        )
        .unwrap();
        assert_eq!(mix.phone.0, Some(phone));
        assert_eq!(mix.voices[caller.event], first);
        mix.dialogue(
            &mut audio,
            speak(Talker {
                event: "event:/char/dialogue/madeline",
                phone: None,
                expression: 1,
            }),
        )
        .unwrap();
        assert!(mix.phone.0.is_none());
        assert_eq!(mix.snapshot.0, Some(snapshot));
        mix.dialogue(&mut audio, speak(caller)).unwrap();
        assert_eq!(mix.voices.len(), 2);
        assert_eq!(mix.voices[caller.event], first);
        mix.dialogue(&mut audio, None).unwrap();
        mix.dialogue(&mut audio, None).unwrap();
        audio.update().unwrap();
        assert_eq!(audio.playback(first), Playback::Stopped);
        assert!(mix.voices.is_empty() && mix.phone.0.is_none() && mix.snapshot.0.is_none());
    }
}

/// Resolves the short names that maps use for sounds, such as a room's
/// `music_city_theo`, to event paths. `None` for an unknown name, which the
/// game treats as silence.
pub fn event_for_handle(handle: &str) -> Option<&'static str> {
    EVENT_HANDLES
        .iter()
        .find(|(name, _)| *name == handle)
        .map(|&(_, path)| path)
}

/// Every name the game's own maps use. The full list in Celeste.exe has some
/// 730 more, which only its code refers to.
const EVENT_HANDLES: &[(&str, &str)] = &[
    ("music_prologue_beginning", "event:/music/lvl0/intro"),
    ("music_city_theo", "event:/music/lvl1/theo"),
    ("music_oldsite_chase", "event:/music/lvl2/chase"),
    (
        "music_oldsite_payphone_loop",
        "event:/music/lvl2/phone_loop",
    ),
    ("music_oldsite_awake", "event:/music/lvl2/awake"),
    (
        "music_cliffside_heavywinds",
        "event:/music/lvl4/heavy_winds",
    ),
    ("music_temple_middle", "event:/music/lvl5/middle_temple"),
    ("music_temple_mirror", "event:/music/lvl5/mirror"),
    (
        "music_reflection_fight_glitch",
        "event:/music/lvl6/badeline_glitch",
    ),
    (
        "music_reflection_fight_finish",
        "event:/music/lvl6/badeline_acoustic",
    ),
    (
        "music_reflection_secretroom",
        "event:/music/lvl6/secret_room",
    ),
    ("music_summit_finalascent", "event:/music/lvl7/final_ascent"),
    (
        "music_farewell_part01",
        "event:/new_content/music/lvl10/part01",
    ),
    (
        "music_farewell_part02",
        "event:/new_content/music/lvl10/part02",
    ),
    (
        "music_farewell_part03",
        "event:/new_content/music/lvl10/part03",
    ),
    (
        "music_farewell_intermission_heartgroove",
        "event:/new_content/music/lvl10/intermission_heartgroove",
    ),
    (
        "music_farewell_cassette",
        "event:/new_content/music/lvl10/cassette_rooms",
    ),
    (
        "music_farewell_final_run",
        "event:/new_content/music/lvl10/final_run",
    ),
    (
        "music_farewell_granny",
        "event:/new_content/music/lvl10/granny_farewell",
    ),
    (
        "music_farewell_golden_room",
        "event:/new_content/music/lvl10/golden_room",
    ),
    (
        "game_10_key_unlock_1",
        "event:/new_content/game/10_farewell/key_unlock_1",
    ),
    (
        "game_10_key_unlock_2",
        "event:/new_content/game/10_farewell/key_unlock_2",
    ),
    (
        "game_10_key_unlock_3",
        "event:/new_content/game/10_farewell/key_unlock_3",
    ),
    (
        "game_10_key_unlock_4",
        "event:/new_content/game/10_farewell/key_unlock_4",
    ),
    (
        "game_10_key_unlock_5",
        "event:/new_content/game/10_farewell/key_unlock_5",
    ),
    ("env_amb_00_main", "event:/env/amb/00_prologue"),
    ("env_amb_01_main", "event:/env/amb/01_main"),
    ("env_amb_02_dream", "event:/env/amb/02_dream"),
    ("env_amb_02_awake", "event:/env/amb/02_awake"),
    ("env_amb_03_exterior", "event:/env/amb/03_exterior"),
    ("env_amb_03_interior", "event:/env/amb/03_interior"),
    ("env_amb_04_main", "event:/env/amb/04_main"),
    (
        "env_amb_05_interior_main",
        "event:/env/amb/05_interior_main",
    ),
    (
        "env_amb_05_interior_dark",
        "event:/env/amb/05_interior_dark",
    ),
    (
        "env_amb_05_mirror_sequence",
        "event:/env/amb/05_mirror_sequence",
    ),
    ("env_amb_06_lake", "event:/env/amb/06_lake"),
    ("env_amb_06_main", "event:/env/amb/06_main"),
    ("env_amb_10_rain", "event:/new_content/env/10_rain"),
    (
        "env_amb_10_rushingvoid",
        "event:/new_content/env/10_rushingvoid",
    ),
    (
        "env_amb_10_space_underwater",
        "event:/new_content/env/10_space_underwater",
    ),
    (
        "env_amb_10_voidspiral",
        "event:/new_content/env/10_voidspiral",
    ),
    (
        "env_amb_10_grannyclouds",
        "event:/new_content/env/10_grannyclouds",
    ),
    (
        "env_loc_03_brokenwindow_large_loop",
        "event:/env/local/03_resort/broken_window_large",
    ),
    (
        "env_loc_03_brokenwindow_small_loop",
        "event:/env/local/03_resort/broken_window_small",
    ),
    (
        "env_loc_10_cafe_computer",
        "event:/new_content/env/local/cafe_computer",
    ),
    (
        "env_loc_10_tutorial_static_left",
        "event:/new_content/env/local/tutorial_static_left",
    ),
    (
        "env_loc_10_tutorial_static_right",
        "event:/new_content/env/local/tutorial_static_right",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn tick(audio: &mut Audio, ticks: usize) {
        for _ in 0..ticks {
            audio.update().unwrap();
        }
    }

    /// Opens no audio device. Run with `CELESTE_GAME=<game folder>` and
    /// `--ignored --nocapture`. One test, because loading the banks is slow.
    #[test]
    #[ignore = "needs the FMOD libraries and banks of a Celeste install"]
    fn plays_the_supplied_game_silently() {
        let game = std::env::var_os("CELESTE_GAME").expect("CELESTE_GAME is not set");
        let mut audio = Audio::open(Path::new(&game), Output::Silent).unwrap();
        // Samples load in the background, which would make timing vary.
        let flush = find_function(
            load_fmod(&content_root(Path::new(&game))).unwrap().1,
            c"FMOD_Studio_System_FlushSampleLoading",
            mem::size_of::<Handle>(),
        )
        .unwrap();
        // SAFETY: the game declares it as `RESULT f(system)`.
        let flush: unsafe extern "system" fn(Handle) -> c_int = unsafe { mem::transmute(flush) };
        assert_eq!(unsafe { flush(audio.system) }, OK);

        for (handle, path) in EVENT_HANDLES {
            audio
                .find_event(path)
                .unwrap_or_else(|error| panic!("{handle}: {error}"));
        }
        assert!(matches!(
            audio.play("event:/no/such/event", None, &[]),
            Err(AudioError::UnknownEvent(_))
        ));

        // A one-shot starts, ends by itself, and leaves a harmless handle.
        audio.set_camera((100.0, 0.0), false);
        let jump = audio
            .play("event:/char/madeline/jump", Some((300.0, 90.0)), &[])
            .unwrap();
        assert!(jump.is_3d);
        tick(&mut audio, 2);
        assert_eq!(audio.playback(jump), Playback::Playing);
        tick(&mut audio, 300);
        assert_eq!(audio.playback(jump), Playback::Stopped);
        audio.stop(jump, Stop::Cut);
        assert!(!audio.set_parameter(jump, "layer1", 1.0));

        // Asking for the same music again keeps the instance that is playing.
        let city = "event:/music/lvl1/main";
        audio.set_music(city, &[("layer1", 1.0)]).unwrap();
        let first = audio.music.sound.unwrap();
        assert!(audio.set_parameter(first, "layer1", 0.5));
        assert!(!audio.set_parameter(first, "no_such_parameter", 1.0));
        tick(&mut audio, 10);
        audio.set_music(city, &[("layer1", 0.0)]).unwrap();
        assert_eq!(audio.music.sound, Some(first));
        assert_eq!(audio.playback(first), Playback::Playing);

        // Changing it fades the old one out and frees it.
        audio
            .set_music(event_for_handle("music_city_theo").unwrap(), &[])
            .unwrap();
        tick(&mut audio, 2);
        assert_eq!(audio.playback(first), Playback::Stopping);
        tick(&mut audio, 1200);
        assert_eq!(audio.playback(first), Playback::Stopped);
        assert_eq!(audio.music(), "event:/music/lvl1/theo");

        // An event that does not exist leaves no music, as in the game.
        assert!(audio.set_music("event:/no/such/event", &[]).is_err());
        assert_eq!((audio.music(), audio.music.sound), ("", None));

        // The snapshots start, and start again after they end.
        for _ in 0..2 {
            audio.set_alt_music("event:/music/lvl2/chase").unwrap();
            audio.set_underwater(true).unwrap();
            tick(&mut audio, 10);
            for snapshot in [audio.mains_mute, audio.underwater] {
                let state = audio.playback(snapshot.unwrap());
                assert!(matches!(state, Playback::Playing | Playback::Sustaining));
            }
            audio.set_alt_music("").unwrap();
            audio.set_underwater(false).unwrap();
            tick(&mut audio, 600);
            for snapshot in [audio.mains_mute, audio.underwater] {
                assert_eq!(audio.playback(snapshot.unwrap()), Playback::Stopped);
            }
        }

        audio.set_ambience("event:/env/amb/01_main", &[]).unwrap();
        audio.set_ambience("null", &[]).unwrap();
        assert_eq!(audio.ambience.sound, None);

        // The Prologue's bridge music holds after 9.2 s until it is cued.
        // Pausing stops it and the level's sounds, but not the pause sound.
        assert!(!audio.cue_music());
        audio.set_music("event:/music/lvl0/bridge", &[]).unwrap();
        let bridge = audio.music.sound.unwrap();
        let jump = audio.play("event:/char/madeline/jump", None, &[]).unwrap();
        tick(&mut audio, 2);
        audio.enter_pause().unwrap();
        let mix = audio.pause_mix.unwrap();
        tick(&mut audio, 600);
        assert_eq!(audio.playback(bridge), Playback::Playing);
        assert_eq!(audio.playback(jump), Playback::Playing);
        assert_eq!(audio.playback(mix), Playback::Playing);
        audio.preview_volume(true).unwrap();
        tick(&mut audio, 600);
        assert_eq!(audio.playback(mix), Playback::Stopped);
        audio.preview_volume(false).unwrap();
        tick(&mut audio, 2);
        assert_eq!(audio.playback(mix), Playback::Playing);
        audio.leave_pause().unwrap();
        tick(&mut audio, 600);
        assert_eq!(audio.playback(mix), Playback::Stopped);
        assert_eq!(audio.playback(jump), Playback::Stopped);
        assert_eq!(audio.playback(bridge), Playback::Sustaining);
        assert!(audio.cue_music());
        tick(&mut audio, 60);
        assert_eq!(audio.playback(bridge), Playback::Playing);
        // Its ending varies in length, from about 5 s to over 30 s.
        let ends = (0..7200).any(|_| {
            tick(&mut audio, 1);
            audio.playback(bridge) == Playback::Stopped
        });
        assert!(ends);

        // Music with no such point refuses the cue. Leaving twice is harmless.
        audio.set_music(city, &[]).unwrap();
        assert!(!audio.cue_music());
        audio.leave_pause().unwrap();
        audio.preview_volume(false).unwrap();
        assert_eq!(audio.pause_mix, None);

        // Every mixer path the game uses exists.
        audio.set_music_volume(0.5).unwrap();
        audio.set_sound_volume(0.5).unwrap();
        audio.pause_music(true).unwrap();
        audio.pause_gameplay(true).unwrap();
        audio.pause_menu_sounds(true).unwrap();
        for bus in [
            "bus:/",
            "bus:/gameplay_sfx/ambience",
            "bus:/gameplay_sfx/char",
            "bus:/gameplay_sfx/game/chapters",
            "bus:/gameplay_sfx/game/general/yes_pause",
        ] {
            audio.mute_bus(bus, false).unwrap();
            audio.stop_bus(bus, Stop::Cut).unwrap();
        }
        tick(&mut audio, 1);
    }
}
