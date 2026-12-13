//! Optional playback from the user's local game installation. No banks or
//! proprietary runtime files are bundled with the preview.

use std::{
    ffi::{c_char, c_int, c_uint, c_void, CStr, CString},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    ptr::{self, NonNull},
};

#[link(name = "dl")]
extern "C" {
    fn dlopen(name: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(library: *mut c_void, name: *const c_char) -> *mut c_void;
    fn dlerror() -> *const c_char;
    fn dlclose(library: *mut c_void) -> c_int;
}

type Handle = *mut c_void;

struct Library(NonNull<c_void>);

fn path_cstr(path: &Path) -> Result<CString, String> {
    CString::new(path.as_os_str().as_bytes()).map_err(|_| "invalid audio path".to_owned())
}

fn loader_error() -> String {
    let detail = unsafe { dlerror() };
    if detail.is_null() {
        "audio library not available".to_owned()
    } else {
        unsafe { CStr::from_ptr(detail) }
            .to_string_lossy()
            .into_owned()
    }
}

impl Library {
    fn open(path: &Path, global: bool) -> Result<Self, String> {
        let path = path_cstr(path)?;
        let flags = 2 | if global { 0x100 } else { 0 };
        NonNull::new(unsafe { dlopen(path.as_ptr(), flags) })
            .map(Self)
            .ok_or_else(loader_error)
    }

    fn symbol(&self, name: &CStr) -> Result<NonNull<c_void>, String> {
        NonNull::new(unsafe { dlsym(self.0.as_ptr(), name.as_ptr()) }).ok_or_else(loader_error)
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        unsafe {
            dlclose(self.0.as_ptr());
        }
    }
}

macro_rules! api {
    ($lib:expr, $name:literal, $signature:ty) => {{
        let addr =
            $lib.symbol(CStr::from_bytes_with_nul(concat!($name, "\0").as_bytes()).unwrap())?;
        // Each declared signature below matches the local FMOD 1.10 ABI.
        unsafe { std::mem::transmute::<*mut c_void, $signature>(addr.as_ptr()) }
    }};
}

fn check(result: c_int, method: &str) -> Result<(), String> {
    if result == 0 {
        Ok(())
    } else {
        Err(format!("{method} (audio status {result})"))
    }
}

#[derive(Clone, Copy)]
pub(super) enum Cue {
    Jump,
    MirrorStart,
    KeyCollected,
    ResortUnlock,
}

impl Cue {
    const EVENTS: [&'static CStr; 4] = [
        c"event:/char/madeline/jump",
        c"event:/music/lvl2/dreamblock_sting_pt1",
        c"event:/game/general/key_get",
        c"event:/game/03_resort/key_unlock",
    ];
}

// A missing event in one chapter must not silence unrelated tracks or cues.
// Keep unavailable descriptions out of the instance API.
fn load_cue_descriptions(
    studio: Handle,
    get_event: unsafe extern "C" fn(Handle, *const c_char, *mut Handle) -> c_int,
    load_samples: unsafe extern "C" fn(Handle) -> c_int,
) -> [Result<NonNull<c_void>, String>; Cue::EVENTS.len()] {
    Cue::EVENTS.map(|cue| {
        let mut description = ptr::null_mut();
        let loaded = (|| {
            check(
                unsafe { get_event(studio, cue.as_ptr(), &mut description) },
                "look up audio cue",
            )?;
            let description =
                NonNull::new(description).ok_or("missing local audio cue".to_owned())?;
            check(
                unsafe { load_samples(description.as_ptr()) },
                "load local audio cue samples",
            )?;
            Ok::<_, String>(description)
        })();
        loaded.map_err(|error| format!("{}: {error}", cue.to_string_lossy()))
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Track {
    Prologue,
    City,
    ResortIntro,
    RidgeMain,
    RidgeWind,
    RidgeAmbience,
    TempleNormal,
    TempleInterior,
    ResortExplore,
    ResortOshiro,
    OldSiteBeginning,
    OldSiteMirror,
    OldSiteIntroduction,
    OldSitePursuit,
    OldSiteDreamPhone,
    OldSiteDreamPhoneEnd,
    OldSiteAwake,
}

impl Track {
    fn event(self) -> &'static CStr {
        match self {
            Self::Prologue => c"event:/music/lvl0/intro",
            Self::City => c"event:/music/lvl1/main",
            Self::RidgeMain => c"event:/music/lvl4/main",
            Self::RidgeWind => c"event:/music/lvl4/heavy_winds",
            Self::RidgeAmbience => c"event:/env/amb/04_main",
            Self::TempleNormal => c"event:/music/lvl5/normal",
            Self::TempleInterior => c"event:/env/amb/05_interior_main",
            Self::ResortIntro => c"event:/music/lvl3/intro",
            Self::ResortExplore => c"event:/music/lvl3/explore",
            Self::ResortOshiro => c"event:/music/lvl3/oshiro_theme",
            Self::OldSiteBeginning => c"event:/music/lvl2/beginning",
            Self::OldSiteMirror => c"event:/music/lvl2/mirror",
            Self::OldSiteIntroduction => c"event:/music/lvl2/evil_madeline",
            Self::OldSitePursuit => c"event:/music/lvl2/chase",
            Self::OldSiteDreamPhone => c"event:/music/lvl2/phone_loop",
            Self::OldSiteDreamPhoneEnd => c"event:/music/lvl2/phone_end",
            Self::OldSiteAwake => c"event:/music/lvl2/awake",
        }
    }
}

/// Keep the same instances across the reference-observed rooms.
pub(super) fn temple_tracks(room: &str) -> (Option<Track>, Option<Track>) {
    if matches!(
        room,
        "lvl_a-00b"
            | "lvl_a-00d"
            | "lvl_a-00c"
            | "lvl_a-00"
            | "lvl_a-01"
            | "lvl_a-02"
            | "lvl_a-03"
            | "lvl_a-04"
            | "lvl_a-05"
            | "lvl_a-08"
            | "lvl_a-12"
            | "lvl_a-13"
            | "lvl_b-00"
            | "lvl_b-01"
            | "lvl_b-01b"
            | "lvl_b-02"
            | "lvl_b-03"
            | "lvl_b-04"
            | "lvl_b-06"
            | "lvl_b-07"
            | "lvl_b-08"
            | "lvl_b-09"
            | "lvl_b-11"
            | "lvl_b-13"
            | "lvl_b-14"
            | "lvl_b-16"
            | "lvl_b-17"
            | "lvl_b-19"
            | "lvl_b-22"
    ) {
        (Some(Track::TempleNormal), Some(Track::TempleInterior))
    } else {
        (None, None)
    }
}

/// Empty room fields retain the current session theme, including silence.
pub(super) struct RidgeMusic<'a> {
    overrides: std::collections::BTreeMap<&'a str, Option<Track>>,
    current: Option<Track>,
}

impl<'a> RidgeMusic<'a> {
    pub(super) fn from_map(map: &'a strawberry_parity::map::Map<'_>) -> Self {
        use strawberry_parity::map::Value;

        let overrides = map
            .root
            .children
            .iter()
            .filter(|node| node.name == "levels")
            .flat_map(|node| &node.children)
            .filter_map(|room| {
                let text = |attribute| {
                    room.attributes.iter().find_map(|(key, value)| {
                        if *key == attribute {
                            if let Value::Text(value) = value {
                                return Some(value.as_ref());
                            }
                        }
                        None
                    })
                };
                let name = text("name")?;
                let track = match text("music")? {
                    "music_cliffside_heavywinds" => Some(Track::RidgeWind),
                    "null" => None,
                    _ => return None,
                };
                Some((name, track))
            })
            .collect();

        Self {
            overrides,
            current: Some(Track::RidgeMain),
        }
    }

    pub(super) fn enter(&mut self, room: &str) -> Option<Track> {
        if let Some(track) = self.overrides.get(room) {
            self.current = *track;
        }
        self.current
    }
}

#[derive(Clone, Copy)]
enum Voice {
    Music,
    Ambience,
}

pub(super) struct GameAudio {
    studio: NonNull<c_void>,
    update: unsafe extern "C" fn(Handle) -> c_int,
    release: unsafe extern "C" fn(Handle) -> c_int,
    descriptions: [Result<NonNull<c_void>, String>; Cue::EVENTS.len()],
    get_event: unsafe extern "C" fn(Handle, *const c_char, *mut Handle) -> c_int,
    stop: unsafe extern "C" fn(Handle, c_int) -> c_int,
    music: Option<(Track, NonNull<c_void>)>,
    ambience: Option<(Track, NonNull<c_void>)>,
    create: unsafe extern "C" fn(Handle, *mut Handle) -> c_int,
    start: unsafe extern "C" fn(Handle) -> c_int,
    release_event: unsafe extern "C" fn(Handle) -> c_int,
    // Studio depends on Core. Keep both resident until the system is released.
    _wav_name: Option<CString>,
    _studio_library: Library,
    _core_library: Library,
}

impl GameAudio {
    pub(super) fn from_environment() -> Result<Option<Self>, String> {
        let Some(root) = std::env::var_os("STRAWBERRY_AUDIO_GAME") else {
            return Ok(None);
        };
        let core = std::env::var_os("STRAWBERRY_AUDIO_CORE").map(PathBuf::from);
        let wav = std::env::var_os("STRAWBERRY_AUDIO_WAV").map(PathBuf::from);
        Self::open(Path::new(&root), core.as_deref(), wav.as_deref()).map(Some)
    }

    fn open(root: &Path, core_path: Option<&Path>, wav: Option<&Path>) -> Result<Self, String> {
        let native = root.join("lib64");
        let default_core = native.join("libfmod.so.10");
        let core_library = Library::open(core_path.unwrap_or(&default_core), true)?;
        let studio_library = Library::open(&native.join("libfmodstudio.so.10"), false)?;
        let release = api!(
            studio_library,
            "FMOD_Studio_System_Release",
            unsafe extern "C" fn(Handle) -> c_int
        );
        let update = api!(
            studio_library,
            "FMOD_Studio_System_Update",
            unsafe extern "C" fn(Handle) -> c_int
        );
        let get_event = api!(
            studio_library,
            "FMOD_Studio_System_GetEvent",
            unsafe extern "C" fn(Handle, *const c_char, *mut Handle) -> c_int
        );
        let create = api!(
            studio_library,
            "FMOD_Studio_EventDescription_CreateInstance",
            unsafe extern "C" fn(Handle, *mut Handle) -> c_int
        );
        let start = api!(
            studio_library,
            "FMOD_Studio_EventInstance_Start",
            unsafe extern "C" fn(Handle) -> c_int
        );
        let release_event = api!(
            studio_library,
            "FMOD_Studio_EventInstance_Release",
            unsafe extern "C" fn(Handle) -> c_int
        );
        let stop = api!(
            studio_library,
            "FMOD_Studio_EventInstance_Stop",
            unsafe extern "C" fn(Handle, c_int) -> c_int
        );
        let init = api!(
            studio_library,
            "FMOD_Studio_System_Initialize",
            unsafe extern "C" fn(Handle, c_int, c_uint, c_uint, Handle) -> c_int
        );
        let studio_create = api!(
            studio_library,
            "FMOD_Studio_System_Create",
            unsafe extern "C" fn(*mut Handle, c_uint) -> c_int
        );
        let get_core = api!(
            studio_library,
            "FMOD_Studio_System_GetLowLevelSystem",
            unsafe extern "C" fn(Handle, *mut Handle) -> c_int
        );
        let load = api!(
            studio_library,
            "FMOD_Studio_System_LoadBankFile",
            unsafe extern "C" fn(Handle, *const c_char, c_uint, *mut Handle) -> c_int
        );
        let load_samples = api!(
            studio_library,
            "FMOD_Studio_EventDescription_LoadSampleData",
            unsafe extern "C" fn(Handle) -> c_int
        );
        let flush_samples = api!(
            studio_library,
            "FMOD_Studio_System_FlushSampleLoading",
            unsafe extern "C" fn(Handle) -> c_int
        );
        let set_output = api!(
            core_library,
            "FMOD_System_SetOutput",
            unsafe extern "C" fn(Handle, c_int) -> c_int
        );
        let wav_name = wav.map(path_cstr).transpose()?;
        let mut raw = ptr::null_mut();
        check(
            unsafe { studio_create(&mut raw, 0x0001_1014) },
            "create audio system",
        )?;
        let studio = NonNull::new(raw).ok_or("missing audio system")?;
        let mut this = Self {
            studio,
            update,
            release,
            descriptions: std::array::from_fn(|_| Err("cue not loaded".to_owned())),
            get_event,
            stop,
            music: None,
            ambience: None,
            create,
            start,
            release_event,
            _wav_name: wav_name,
            _studio_library: studio_library,
            _core_library: core_library,
        };
        let studio = this.studio.as_ptr();
        let wav_name = this._wav_name.as_ref();
        if wav_name.is_some() {
            let mut core = ptr::null_mut();
            check(unsafe { get_core(studio, &mut core) }, "open audio output")?;
            check(
                unsafe { set_output(core, 5) },
                "select diagnostic WAV output",
            )?;
        }
        let output = wav_name
            .as_ref()
            .map_or_else(ptr::null_mut, |p| p.as_ptr().cast_mut().cast());
        check(
            unsafe { init(studio, 64, 4, 0, output) },
            "initialize audio output",
        )?;
        let banks = root.join("Content/FMOD/Desktop");
        for name in ["Master Bank", "Master Bank.strings", "sfx", "music"] {
            let path = path_cstr(&banks.join(format!("{name}.bank")))?;
            let mut bank = ptr::null_mut();
            check(unsafe { load(studio, path.as_ptr(), 0, &mut bank) }, name)?;
        }
        this.descriptions = load_cue_descriptions(studio, get_event, load_samples);
        check(
            unsafe { flush_samples(studio) },
            "finish local sample loading",
        )?;
        Ok(this)
    }

    pub(super) fn cue(&self, cue: Cue) -> Result<(), String> {
        let event = self.descriptions[cue as usize]
            .as_ref()
            .map_err(Clone::clone)?;
        let mut instance = ptr::null_mut();
        check(
            unsafe { (self.create)(event.as_ptr(), &mut instance) },
            "create audio cue",
        )?;
        if instance.is_null() {
            return Err("missing audio cue instance".to_owned());
        }
        let started = check(unsafe { (self.start)(instance) }, "start audio cue");
        let released = check(
            unsafe { (self.release_event)(instance) },
            "release audio cue",
        );
        started.and(released)
    }

    pub(super) fn set_track(&mut self, track: Option<Track>) -> Result<(), String> {
        self.set_voice(Voice::Music, track)
    }

    pub(super) fn set_ambience(&mut self, track: Option<Track>) -> Result<(), String> {
        self.set_voice(Voice::Ambience, track)
    }

    fn set_voice(&mut self, voice: Voice, track: Option<Track>) -> Result<(), String> {
        let playing = match voice {
            Voice::Music => &mut self.music,
            Voice::Ambience => &mut self.ambience,
        };
        if playing.map(|(current, _)| current) == track {
            return Ok(());
        }
        let next = if let Some(track) = track {
            let mut description = ptr::null_mut();
            check(
                unsafe {
                    (self.get_event)(
                        self.studio.as_ptr(),
                        track.event().as_ptr(),
                        &mut description,
                    )
                },
                "look up local track",
            )?;
            if description.is_null() {
                return Err("missing local track description".to_owned());
            }
            let mut raw = ptr::null_mut();
            check(
                unsafe { (self.create)(description, &mut raw) },
                "create local track",
            )?;
            let next = NonNull::new(raw).ok_or("missing local track instance")?;
            if let Err(error) = check(unsafe { (self.start)(raw) }, "start local track") {
                unsafe {
                    (self.release_event)(raw);
                }
                return Err(error);
            }
            Some((track, next))
        } else {
            None
        };
        let old = std::mem::replace(playing, next);
        if let Some((_, instance)) = old {
            let stopped = check(
                unsafe { (self.stop)(instance.as_ptr(), 0) },
                "stop previous track",
            );
            let released = check(
                unsafe { (self.release_event)(instance.as_ptr()) },
                "release previous track",
            );
            stopped.and(released)
        } else {
            Ok(())
        }
    }

    pub(super) fn update(&self) -> Result<(), String> {
        check(
            unsafe { (self.update)(self.studio.as_ptr()) },
            "refresh audio output",
        )
    }
}

impl Drop for GameAudio {
    fn drop(&mut self) {
        unsafe {
            (self.release)(self.studio.as_ptr());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use strawberry_parity::map::{Map, Node, Value};

    #[test]
    fn unavailable_cues_do_not_discard_a_healthy_cue() {
        unsafe extern "C" fn lookup(_: Handle, cue: *const c_char, slot: *mut Handle) -> c_int {
            let cue = unsafe { CStr::from_ptr(cue) };
            match Cue::EVENTS.iter().position(|event| *event == cue) {
                Some(0) => unsafe { *slot = cue.as_ptr().cast_mut().cast() },
                Some(1) => unsafe { *slot = ptr::null_mut() },
                Some(2) => return 17,
                Some(3) => unsafe { *slot = cue.as_ptr().cast_mut().cast() },
                _ => panic!("unexpected synthetic cue"),
            }
            0
        }

        unsafe extern "C" fn preload(description: Handle) -> c_int {
            let event = unsafe { CStr::from_ptr(description.cast()) };
            if event == Cue::EVENTS[Cue::ResortUnlock as usize] {
                23
            } else {
                0
            }
        }

        let [jump, mirror, key, unlock] = load_cue_descriptions(ptr::null_mut(), lookup, preload);
        assert!(jump.is_ok());
        assert!(mirror.unwrap_err().contains("missing local audio cue"));
        assert!(key.unwrap_err().contains("audio status 17"));
        assert!(unlock.unwrap_err().contains("audio status 23"));
    }

    #[test]
    fn ridge_room_overrides_distinguish_inherit_from_stop() {
        let room = |name, music| Node {
            name: "level",
            attributes: vec![("name", Value::Text(name)), ("music", Value::Text(music))],
            children: vec![],
        };
        let map = Map {
            name: "synthetic",
            root: Node {
                name: "Map",
                attributes: vec![],
                children: vec![Node {
                    name: "levels",
                    attributes: vec![],
                    children: vec![
                        room("start".into(), "".into()),
                        room("winds".into(), "music_cliffside_heavywinds".into()),
                        room("middle".into(), "".into()),
                        room("stop".into(), "null".into()),
                        room("unknown".into(), "not-a-supported-event".into()),
                    ],
                }],
            },
        };
        let mut music = RidgeMusic::from_map(&map);
        assert_eq!(music.enter("start"), Some(Track::RidgeMain));
        assert_eq!(music.enter("winds"), Some(Track::RidgeWind));
        assert_eq!(music.enter("middle"), Some(Track::RidgeWind));
        assert_eq!(music.enter("unknown"), Some(Track::RidgeWind));
        assert_eq!(music.enter("stop"), None);
        assert_eq!(music.enter("middle"), None);
        assert_eq!(music.enter("winds"), Some(Track::RidgeWind));
    }
}

#[cfg(test)]
mod temple_tests {
    use super::*;
    #[test]
    fn temple_tracks_continue_through_the_verified_key_loop() {
        let expected = (Some(Track::TempleNormal), Some(Track::TempleInterior));
        assert_eq!(temple_tracks("lvl_a-00b"), expected);
        assert_eq!(temple_tracks("lvl_a-00d"), expected);
        assert_eq!(temple_tracks("lvl_a-00c"), expected);
        assert_eq!(temple_tracks("lvl_a-00"), expected);
        assert_eq!(temple_tracks("lvl_a-01"), expected);
        assert_eq!(temple_tracks("lvl_start"), (None, None));
        assert_eq!(temple_tracks("lvl_a-02"), expected);
        assert_eq!(temple_tracks("lvl_a-03"), expected);
        assert_eq!(temple_tracks("lvl_a-04"), expected);
        assert_eq!(temple_tracks("lvl_a-05"), expected);
        assert_eq!(temple_tracks("lvl_a-08"), expected);
        for room in ["lvl_a-12", "lvl_a-13", "lvl_b-00"] {
            assert_eq!(temple_tracks(room), expected);
        }
        for room in [
            "lvl_b-01",
            "lvl_b-01b",
            "lvl_b-02",
            "lvl_b-03",
            "lvl_b-04",
            "lvl_b-06",
            "lvl_b-07",
            "lvl_b-08",
            "lvl_b-09",
            "lvl_b-11",
            "lvl_b-13",
            "lvl_b-14",
            "lvl_b-16",
            "lvl_b-17",
            "lvl_b-19",
            "lvl_b-22",
        ] {
            assert_eq!(temple_tracks(room), expected);
        }
        assert_eq!(temple_tracks("lvl_b-05"), (None, None));
        assert_eq!(temple_tracks("lvl_b-10"), (None, None));
        assert_eq!(temple_tracks("lvl_b-12"), (None, None));
        assert_eq!(temple_tracks("lvl_a-06"), (None, None));
    }
}
