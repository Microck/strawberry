//! Save slots, chapter progression and the running session, as in Celeste 1.4.
//!
//! Three layers, top to bottom:
//! - [`SaveStore`] keeps slot files under a folder the caller names. It never
//!   works out where the player's real saves live, so nothing here can touch
//!   them by accident.
//! - [`SaveData`] is one slot: totals, per-chapter records, unlocks and the
//!   [`Session`] in progress. Its methods are the game's own progression rules.
//! - A small XML layer reads and writes the `.celeste` format the game uses.
//!
//! Map contents are not known here. Rules that depend on them take [`MapFacts`].
//!
//! Methods that act on the running session panic when there is none, and
//! methods that take an [`AreaKey`] panic when its chapter does not exist. Both
//! are caller mistakes; [`SaveData::decode`] rejects files that would cause them.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Written to every saved file, as the game does with its own version.
pub const GAME_VERSION: &str = "1.4.0.0";
/// Playtime is counted in .NET ticks of 100 ns.
pub const TICKS_PER_SECOND: i64 = 10_000_000;
const TICKS_PER_MILLISECOND: i64 = 10_000;
/// The last chapter's ID. The prologue is 0, the epilogue 8 and Farewell 10.
pub const MAX_AREA: usize = CHAPTERS.len() - 1;
const EPILOGUE: usize = 8;
const SUMMIT: usize = 7;
const SUMMIT_GEMS: usize = 6;
pub(crate) const BLACKHOLE_STRENGTH: &str = "blackhole_strength";

/// The four saved `BlackHole` values run from Mild to Wild.
pub(crate) fn blackhole_strength(value: i32) -> i32 {
    value.clamp(0, 3)
}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    /// The bytes are not well-formed XML. `offset` is where reading stopped.
    Format {
        offset: usize,
        message: &'static str,
    },
    /// The XML is well-formed but does not describe a usable save.
    Data(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(error) => write!(f, "cannot access save: {error}"),
            Error::Format { offset, message } => {
                write!(f, "invalid save file at byte {offset}: {message}")
            }
            Error::Data(message) => write!(f, "invalid save data: {message}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Error::Io(error)
    }
}

// ---------------------------------------------------------------------------
// Values shared by saves and sessions
// ---------------------------------------------------------------------------

/// The side of a chapter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AreaMode {
    #[default]
    Normal,
    BSide,
    CSide,
}

impl AreaMode {
    pub const ALL: [AreaMode; 3] = [AreaMode::Normal, AreaMode::BSide, AreaMode::CSide];
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct AreaKey {
    pub id: usize,
    pub mode: AreaMode,
}

impl AreaKey {
    pub const fn new(id: usize, mode: AreaMode) -> Self {
        AreaKey { id, mode }
    }
}

/// An entity, named by its room and its ID within the map.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct EntityId {
    pub level: String,
    pub id: i32,
}

impl EntityId {
    pub fn new(level: impl Into<String>, id: i32) -> Self {
        EntityId {
            level: level.into(),
            id,
        }
    }
}

/// A set that remembers insertion order, because the file format does too.
///
/// Lookups scan. The largest set a real save holds is one chapter's 47 berries.
#[derive(Clone, Debug, PartialEq)]
pub struct OrderedSet<T>(Vec<T>);

impl<T> Default for OrderedSet<T> {
    fn default() -> Self {
        OrderedSet(Vec::new())
    }
}

impl<T: PartialEq> OrderedSet<T> {
    /// Returns whether the item is new.
    pub fn insert(&mut self, item: T) -> bool {
        let is_new = !self.0.contains(&item);
        if is_new {
            self.0.push(item);
        }
        is_new
    }

    /// Accepts borrowed forms, so string sets take `&str`.
    pub fn contains<Q: ?Sized>(&self, item: &Q) -> bool
    where
        T: PartialEq<Q>,
    {
        self.0.iter().any(|existing| existing == item)
    }

    /// Returns whether the item was present.
    pub fn remove<Q: ?Sized>(&mut self, item: &Q) -> bool
    where
        T: PartialEq<Q>,
    {
        let before = self.0.len();
        self.0.retain(|existing| existing != item);
        self.0.len() != before
    }

    pub fn iter(&self) -> std::slice::Iter<'_, T> {
        self.0.iter()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CoreMode {
    #[default]
    None,
    Hot,
    Cold,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DashMode {
    #[default]
    Normal,
    Two,
    Infinite,
}

/// Assist and variant options. `game_speed` is in tenths: 10 is full speed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Assists {
    pub game_speed: i32,
    pub invincible: bool,
    pub dash_mode: DashMode,
    pub dash_assist: bool,
    pub infinite_stamina: bool,
    pub mirror_mode: bool,
    pub three_sixty_dashing: bool,
    pub invisible_motion: bool,
    pub no_grabbing: bool,
    pub low_friction: bool,
    pub super_dashing: bool,
    pub hiccups: bool,
    pub play_as_badeline: bool,
}

impl Default for Assists {
    fn default() -> Self {
        Assists {
            game_speed: 10,
            invincible: false,
            dash_mode: DashMode::Normal,
            dash_assist: false,
            infinite_stamina: false,
            mirror_mode: false,
            three_sixty_dashing: false,
            invisible_motion: false,
            no_grabbing: false,
            low_friction: false,
            super_dashing: false,
            hiccups: false,
            play_as_badeline: false,
        }
    }
}

/// What the player carries into a session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Inventory {
    pub dashes: i32,
    pub dream_dash: bool,
    pub backpack: bool,
    pub no_refills: bool,
}

impl Inventory {
    const fn new(dashes: i32, dream_dash: bool, backpack: bool, no_refills: bool) -> Self {
        Inventory {
            dashes,
            dream_dash,
            backpack,
            no_refills,
        }
    }

    pub const PROLOGUE: Self = Self::new(0, false, true, false);
    pub const STANDARD: Self = Self::new(1, true, true, false);
    pub const OLD_SITE: Self = Self::new(1, false, true, false);
    pub const REFLECTION_END: Self = Self::new(2, true, true, false);
    pub const SUMMIT: Self = Self::new(2, true, false, false);
    pub const CORE: Self = Self::new(2, true, true, true);
    pub const FAREWELL: Self = Self::new(1, true, false, false);
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AudioParameter {
    pub key: String,
    pub value: f32,
}

/// One music or ambience event and its parameters.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AudioTrack {
    event: Option<String>,
    parameters: Vec<AudioParameter>,
}

impl AudioTrack {
    pub fn event(&self) -> Option<&str> {
        self.event.as_deref()
    }

    /// Changing the event drops its parameters. Setting the same one keeps them.
    pub fn set_event(&mut self, event: Option<&str>) {
        if self.event() != event {
            self.event = event.map(str::to_owned);
            self.parameters.clear();
        }
    }

    pub fn parameters(&self) -> &[AudioParameter] {
        &self.parameters
    }

    /// Unset parameters read as 0. Keys ignore case.
    pub fn parameter(&self, key: &str) -> f32 {
        self.parameters
            .iter()
            .find(|parameter| parameter.key.eq_ignore_ascii_case(key))
            .map_or(0.0, |parameter| parameter.value)
    }

    pub fn set_parameter(&mut self, key: &str, value: f32) {
        match self
            .parameters
            .iter_mut()
            .find(|parameter| parameter.key.eq_ignore_ascii_case(key))
        {
            Some(parameter) => parameter.value = value,
            None => self.parameters.push(AudioParameter {
                key: key.to_owned(),
                value,
            }),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AudioState {
    pub music: AudioTrack,
    pub ambience: AudioTrack,
}

// ---------------------------------------------------------------------------
// Chapter table
// ---------------------------------------------------------------------------

/// An audio event a chapter or checkpoint starts with.
#[derive(Clone, Copy, Debug)]
pub struct TrackInfo {
    pub event: &'static str,
    pub parameters: &'static [(&'static str, f32)],
}

impl TrackInfo {
    fn to_track(self) -> AudioTrack {
        AudioTrack {
            event: Some(self.event.to_owned()),
            parameters: self
                .parameters
                .iter()
                .map(|&(key, value)| AudioParameter {
                    key: key.to_owned(),
                    value,
                })
                .collect(),
        }
    }
}

/// Music and ambience to start with. A missing track means silence.
#[derive(Clone, Copy, Debug)]
pub struct AudioInfo {
    pub music: TrackInfo,
    pub ambience: Option<TrackInfo>,
}

impl AudioInfo {
    fn to_state(self) -> AudioState {
        AudioState {
            music: self.music.to_track(),
            ambience: self
                .ambience
                .map_or_else(AudioTrack::default, TrackInfo::to_track),
        }
    }
}

/// A place a chapter can be started from. `None` keeps the chapter's setting.
#[derive(Clone, Copy, Debug)]
pub struct CheckpointInfo {
    /// The room to start in. Saves record checkpoints by this name.
    pub level: &'static str,
    /// The dialog key of the checkpoint's title.
    pub name: &'static str,
    pub inventory: Option<Inventory>,
    /// Replaces the chapter's setting even when false.
    pub dreaming: bool,
    /// Replaces both tracks, so a missing ambience silences the chapter's.
    pub audio: Option<AudioInfo>,
    pub color_grade: Option<&'static str>,
    pub core_mode: Option<CoreMode>,
    /// A session flag that starts set.
    pub flag: Option<&'static str>,
}

/// One side of a chapter.
#[derive(Clone, Copy, Debug)]
pub struct ModeInfo {
    /// Names the poem line earned with this side's heart.
    pub poem_id: Option<&'static str>,
    /// The map's path below `Content/Maps`, without its extension.
    pub path: &'static str,
    pub checkpoints: &'static [CheckpointInfo],
    pub inventory: Inventory,
    pub audio: AudioInfo,
}

#[derive(Clone, Copy, Debug)]
pub struct ChapterInfo {
    /// Interludes have no collectibles and do not count towards completion.
    pub interlude: bool,
    pub can_full_clear: bool,
    pub dreaming: bool,
    pub color_grade: Option<&'static str>,
    pub core_mode: CoreMode,
    /// Indexed by [`AreaMode`]. Shorter when a chapter lacks the later sides.
    modes: &'static [ModeInfo],
}

impl ChapterInfo {
    pub fn mode(&self, mode: AreaMode) -> Option<&'static ModeInfo> {
        self.modes.get(mode as usize)
    }
}

const fn track(event: &'static str) -> TrackInfo {
    track_with(event, &[])
}

const fn track_with(event: &'static str, parameters: &'static [(&'static str, f32)]) -> TrackInfo {
    TrackInfo { event, parameters }
}

const fn audio(music: &'static str, ambience: &'static str) -> AudioInfo {
    AudioInfo {
        music: track(music),
        ambience: Some(track(ambience)),
    }
}

const fn music_only(music: TrackInfo) -> AudioInfo {
    AudioInfo {
        music,
        ambience: None,
    }
}

const fn checkpoint(level: &'static str, name: &'static str) -> CheckpointInfo {
    CheckpointInfo {
        level,
        name,
        inventory: None,
        dreaming: false,
        audio: None,
        color_grade: None,
        core_mode: None,
        flag: None,
    }
}

const fn checkpoint_with_audio(
    level: &'static str,
    name: &'static str,
    audio: AudioInfo,
) -> CheckpointInfo {
    CheckpointInfo {
        audio: Some(audio),
        ..checkpoint(level, name)
    }
}

const fn side(
    poem_id: Option<&'static str>,
    path: &'static str,
    checkpoints: &'static [CheckpointInfo],
    inventory: Inventory,
    audio: AudioInfo,
) -> ModeInfo {
    ModeInfo {
        poem_id,
        path,
        checkpoints,
        inventory,
        audio,
    }
}

const fn chapter(modes: &'static [ModeInfo]) -> ChapterInfo {
    ChapterInfo {
        interlude: false,
        can_full_clear: true,
        dreaming: false,
        color_grade: None,
        core_mode: CoreMode::None,
        modes,
    }
}

const fn interlude(modes: &'static [ModeInfo]) -> ChapterInfo {
    ChapterInfo {
        interlude: true,
        can_full_clear: false,
        ..chapter(modes)
    }
}

const TEMPLE_DARK: &str = "event:/env/amb/05_interior_dark";
const SUMMIT_MUSIC: &str = "event:/music/lvl7/main";
const FAREWELL_CASSETTE: &str = "event:/new_content/music/lvl10/cassette_rooms";

/// Every chapter, indexed by ID.
pub static CHAPTERS: [ChapterInfo; 11] = [
    interlude(&[side(
        None,
        "0-Intro",
        &[],
        Inventory::PROLOGUE,
        audio("event:/music/lvl0/intro", "event:/env/amb/00_prologue"),
    )]),
    chapter(&[
        side(
            Some("fc"),
            "1-ForsakenCity",
            &[
                checkpoint("6", "checkpoint_1_0"),
                checkpoint("9b", "checkpoint_1_1"),
            ],
            Inventory::STANDARD,
            audio("event:/music/lvl1/main", "event:/env/amb/01_main"),
        ),
        side(
            Some("fcr"),
            "1H-ForsakenCity",
            &[
                checkpoint("04", "checkpoint_1h_0"),
                checkpoint("08", "checkpoint_1h_1"),
            ],
            Inventory::STANDARD,
            audio(
                "event:/music/remix/01_forsaken_city",
                "event:/env/amb/01_main",
            ),
        ),
        side(
            None,
            "1X-ForsakenCity",
            &[],
            Inventory::STANDARD,
            audio(
                "event:/music/remix/01_forsaken_city",
                "event:/env/amb/01_main",
            ),
        ),
    ]),
    ChapterInfo {
        dreaming: true,
        color_grade: Some("oldsite"),
        ..chapter(&[
            side(
                Some("os"),
                "2-OldSite",
                &[
                    CheckpointInfo {
                        inventory: Some(Inventory::STANDARD),
                        dreaming: true,
                        ..checkpoint("3", "checkpoint_2_0")
                    },
                    checkpoint("end_3", "checkpoint_2_1"),
                ],
                Inventory::OLD_SITE,
                audio("event:/music/lvl2/beginning", "event:/env/amb/02_dream"),
            ),
            side(
                Some("osr"),
                "2H-OldSite",
                &[
                    CheckpointInfo {
                        dreaming: true,
                        ..checkpoint("03", "checkpoint_2h_0")
                    },
                    CheckpointInfo {
                        dreaming: true,
                        ..checkpoint("08b", "checkpoint_2h_1")
                    },
                ],
                Inventory::STANDARD,
                audio("event:/music/remix/02_old_site", "event:/env/amb/02_dream"),
            ),
            side(
                None,
                "2X-OldSite",
                &[],
                Inventory::STANDARD,
                audio("event:/music/remix/02_old_site", "event:/env/amb/02_dream"),
            ),
        ])
    },
    chapter(&[
        side(
            Some("cr"),
            "3-CelestialResort",
            &[
                checkpoint_with_audio(
                    "08-a",
                    "checkpoint_3_0",
                    AudioInfo {
                        music: track_with("event:/music/lvl3/explore", &[("progress", 3.0)]),
                        ambience: Some(track("event:/env/amb/03_interior")),
                    },
                ),
                checkpoint_with_audio(
                    "09-d",
                    "checkpoint_3_1",
                    AudioInfo {
                        music: track_with("event:/music/lvl3/clean", &[("progress", 3.0)]),
                        ambience: Some(track("event:/env/amb/03_interior")),
                    },
                ),
                checkpoint("00-d", "checkpoint_3_2"),
            ],
            Inventory::STANDARD,
            audio("event:/music/lvl3/intro", "event:/env/amb/03_exterior"),
        ),
        side(
            Some("crr"),
            "3H-CelestialResort",
            &[
                checkpoint("06", "checkpoint_3h_0"),
                checkpoint("11", "checkpoint_3h_1"),
                checkpoint("16", "checkpoint_3h_2"),
            ],
            Inventory::STANDARD,
            audio("event:/music/remix/03_resort", "event:/env/amb/03_exterior"),
        ),
        side(
            None,
            "3X-CelestialResort",
            &[],
            Inventory::STANDARD,
            audio("event:/music/remix/03_resort", "event:/env/amb/03_exterior"),
        ),
    ]),
    chapter(&[
        side(
            Some("cs"),
            "4-GoldenRidge",
            &[
                checkpoint("b-00", "checkpoint_4_0"),
                checkpoint("c-00", "checkpoint_4_1"),
                checkpoint("d-00", "checkpoint_4_2"),
            ],
            Inventory::STANDARD,
            audio("event:/music/lvl4/main", "event:/env/amb/04_main"),
        ),
        side(
            Some("csr"),
            "4H-GoldenRidge",
            &[
                checkpoint("b-00", "checkpoint_4h_0"),
                checkpoint("c-00", "checkpoint_4h_1"),
                checkpoint("d-00", "checkpoint_4h_2"),
            ],
            Inventory::STANDARD,
            audio("event:/music/remix/04_cliffside", "event:/env/amb/04_main"),
        ),
        side(
            None,
            "4X-GoldenRidge",
            &[],
            Inventory::STANDARD,
            audio("event:/music/remix/04_cliffside", "event:/env/amb/04_main"),
        ),
    ]),
    chapter(&[
        side(
            Some("t"),
            "5-MirrorTemple",
            &[
                checkpoint("b-00", "checkpoint_5_0"),
                CheckpointInfo {
                    dreaming: true,
                    ..checkpoint_with_audio(
                        "c-00",
                        "checkpoint_5_1",
                        audio("event:/music/lvl5/middle_temple", TEMPLE_DARK),
                    )
                },
                CheckpointInfo {
                    dreaming: true,
                    ..checkpoint_with_audio(
                        "d-00",
                        "checkpoint_5_2",
                        audio("event:/music/lvl5/middle_temple", TEMPLE_DARK),
                    )
                },
                CheckpointInfo {
                    dreaming: true,
                    ..checkpoint_with_audio(
                        "e-00",
                        "checkpoint_5_3",
                        audio("event:/music/lvl5/mirror", TEMPLE_DARK),
                    )
                },
            ],
            Inventory::STANDARD,
            audio(
                "event:/music/lvl5/normal",
                "event:/env/amb/05_interior_main",
            ),
        ),
        side(
            Some("tr"),
            "5H-MirrorTemple",
            &[
                checkpoint("b-00", "checkpoint_5h_0"),
                checkpoint("c-00", "checkpoint_5h_1"),
                checkpoint("d-00", "checkpoint_5h_2"),
            ],
            Inventory::STANDARD,
            audio(
                "event:/music/remix/05_mirror_temple",
                "event:/env/amb/05_interior_main",
            ),
        ),
        side(
            None,
            "5X-MirrorTemple",
            &[],
            Inventory::STANDARD,
            audio(
                "event:/music/remix/05_mirror_temple",
                "event:/env/amb/05_interior_main",
            ),
        ),
    ]),
    ChapterInfo {
        color_grade: Some("reflection"),
        ..chapter(&[
            side(
                Some("tf"),
                "6-Reflection",
                &[
                    checkpoint("00", "checkpoint_6_0"),
                    checkpoint("04", "checkpoint_6_1"),
                    checkpoint("b-00", "checkpoint_6_2"),
                    checkpoint("boss-00", "checkpoint_6_3"),
                    CheckpointInfo {
                        inventory: Some(Inventory::REFLECTION_END),
                        flag: Some("badeline_connection"),
                        ..checkpoint_with_audio(
                            "after-00",
                            "checkpoint_6_4",
                            AudioInfo {
                                music: track_with(
                                    "event:/music/lvl6/badeline_acoustic",
                                    &[("levelup", 2.0)],
                                ),
                                ambience: Some(track("event:/env/amb/06_main")),
                            },
                        )
                    },
                ],
                Inventory::STANDARD,
                audio("event:/music/lvl6/main", "event:/env/amb/06_main"),
            ),
            side(
                Some("tfr"),
                "6H-Reflection",
                &[
                    checkpoint("b-00", "checkpoint_6h_0"),
                    checkpoint("c-00", "checkpoint_6h_1"),
                    checkpoint("d-00", "checkpoint_6h_2"),
                ],
                Inventory::STANDARD,
                audio("event:/music/remix/06_reflection", "event:/env/amb/06_main"),
            ),
            side(
                None,
                "6X-Reflection",
                &[],
                Inventory::STANDARD,
                audio("event:/music/remix/06_reflection", "event:/env/amb/06_main"),
            ),
        ])
    },
    chapter(&[
        side(
            Some("ts"),
            "7-Summit",
            &[
                checkpoint_with_audio(
                    "b-00",
                    "checkpoint_7_0",
                    music_only(track_with(SUMMIT_MUSIC, &[("progress", 1.0)])),
                ),
                checkpoint_with_audio(
                    "c-00",
                    "checkpoint_7_1",
                    music_only(track_with(SUMMIT_MUSIC, &[("progress", 2.0)])),
                ),
                checkpoint_with_audio(
                    "d-00",
                    "checkpoint_7_2",
                    music_only(track_with(SUMMIT_MUSIC, &[("progress", 3.0)])),
                ),
                checkpoint_with_audio(
                    "e-00b",
                    "checkpoint_7_3",
                    music_only(track_with(SUMMIT_MUSIC, &[("progress", 4.0)])),
                ),
                checkpoint_with_audio(
                    "f-00",
                    "checkpoint_7_4",
                    music_only(track_with(SUMMIT_MUSIC, &[("progress", 5.0)])),
                ),
                checkpoint_with_audio(
                    "g-00",
                    "checkpoint_7_5",
                    music_only(track("event:/music/lvl7/final_ascent")),
                ),
            ],
            Inventory::SUMMIT,
            music_only(track(SUMMIT_MUSIC)),
        ),
        side(
            Some("tsr"),
            "7H-Summit",
            &[
                checkpoint("b-00", "checkpoint_7H_0"),
                checkpoint("c-01", "checkpoint_7H_1"),
                checkpoint("d-00", "checkpoint_7H_2"),
                checkpoint("e-00", "checkpoint_7H_3"),
                checkpoint("f-00", "checkpoint_7H_4"),
                checkpoint("g-00", "checkpoint_7H_5"),
            ],
            Inventory::SUMMIT,
            music_only(track("event:/music/remix/07_summit")),
        ),
        side(
            None,
            "7X-Summit",
            &[],
            Inventory::SUMMIT,
            music_only(track("event:/music/remix/07_summit")),
        ),
    ]),
    interlude(&[side(
        None,
        "8-Epilogue",
        &[],
        Inventory::SUMMIT,
        audio("event:/music/lvl8/main", "event:/env/amb/00_prologue"),
    )]),
    ChapterInfo {
        core_mode: CoreMode::Hot,
        ..chapter(&[
            side(
                Some("mc"),
                "9-Core",
                &[
                    checkpoint("a-00", "checkpoint_8_0"),
                    CheckpointInfo {
                        core_mode: Some(CoreMode::Cold),
                        ..checkpoint("c-00", "checkpoint_8_1")
                    },
                    checkpoint("d-00", "checkpoint_8_2"),
                ],
                Inventory::CORE,
                audio("event:/music/lvl9/main", "event:/env/amb/09_main"),
            ),
            side(
                Some("mcr"),
                "9H-Core",
                &[
                    checkpoint("a-00", "checkpoint_8H_0"),
                    checkpoint("b-00", "checkpoint_8H_1"),
                    checkpoint("c-01", "checkpoint_8H_2"),
                ],
                Inventory::CORE,
                audio("event:/music/remix/09_core", "event:/env/amb/09_main"),
            ),
            side(
                None,
                "9X-Core",
                &[],
                Inventory::CORE,
                audio("event:/music/remix/09_core", "event:/env/amb/09_main"),
            ),
        ])
    },
    ChapterInfo {
        can_full_clear: false,
        ..chapter(&[side(
            Some("fw"),
            "LostLevels",
            &[
                checkpoint_with_audio(
                    "a-00",
                    "checkpoint_9_0",
                    music_only(track_with(
                        "event:/new_content/music/lvl10/part01",
                        &[("progress", 1.0)],
                    )),
                ),
                checkpoint_with_audio(
                    "c-00",
                    "checkpoint_9_1",
                    music_only(track_with(
                        "event:/new_content/music/lvl10/part01",
                        &[("progress", 1.0)],
                    )),
                ),
                checkpoint_with_audio(
                    "e-00z",
                    "checkpoint_9_2",
                    music_only(track("event:/new_content/music/lvl10/part02")),
                ),
                checkpoint_with_audio(
                    "f-door",
                    "checkpoint_9_3",
                    music_only(track(
                        "event:/new_content/music/lvl10/intermission_heartgroove",
                    )),
                ),
                checkpoint_with_audio(
                    "h-00b",
                    "checkpoint_9_4",
                    music_only(track("event:/new_content/music/lvl10/part03")),
                ),
                CheckpointInfo {
                    color_grade: Some("feelingdown"),
                    ..checkpoint_with_audio(
                        "i-00",
                        "checkpoint_9_5",
                        music_only(track_with(FAREWELL_CASSETTE, &[("sixteenth_note", 7.0)])),
                    )
                },
                CheckpointInfo {
                    color_grade: Some("feelingdown"),
                    ..checkpoint_with_audio(
                        "j-00",
                        "checkpoint_9_6",
                        music_only(track_with(
                            FAREWELL_CASSETTE,
                            &[("sixteenth_note", 7.0), ("progress", 3.0)],
                        )),
                    )
                },
                checkpoint_with_audio(
                    "j-16",
                    "checkpoint_9_7",
                    music_only(track_with(
                        "event:/new_content/music/lvl10/final_run",
                        &[("progress", 3.0)],
                    )),
                ),
            ],
            Inventory::FAREWELL,
            AudioInfo {
                music: track_with(
                    "event:/new_content/music/lvl10/part01",
                    &[("progress", 1.0)],
                ),
                ambience: Some(track("event:/env/amb/00_prologue")),
            },
        )])
    },
];

fn mode_info(area: AreaKey) -> Result<&'static ModeInfo> {
    CHAPTERS
        .get(area.id)
        .and_then(|chapter| chapter.mode(area.mode))
        .ok_or_else(|| Error::Data(format!("chapter {} has no {:?} mode", area.id, area.mode)))
}

/// What the progression rules need to know about the current map.
#[derive(Clone, Copy, Debug)]
pub struct MapFacts<'a> {
    /// The room containing the world origin, where the chapter begins.
    pub start_level: &'a str,
    /// Berries needed for a full clear: `strawberry` and `snowberry` entities.
    /// Golden berries do not count.
    pub strawberries: usize,
}

// ---------------------------------------------------------------------------
// Chapter records
// ---------------------------------------------------------------------------

/// Records for one side of a chapter. Times are in ticks, and 0 means unset.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AreaModeStats {
    pub total_strawberries: i32,
    pub completed: bool,
    pub single_run_completed: bool,
    pub full_clear: bool,
    pub deaths: i32,
    pub time_played: i64,
    pub best_time: i64,
    pub best_full_clear_time: i64,
    pub best_dashes: i32,
    pub best_deaths: i32,
    pub heart_gem: bool,
    pub strawberries: OrderedSet<EntityId>,
    pub checkpoints: OrderedSet<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AreaStats {
    pub id: usize,
    pub cassette: bool,
    /// Indexed by [`AreaMode`], including sides the chapter does not have.
    pub modes: [AreaModeStats; 3],
}

impl AreaStats {
    pub fn new(id: usize) -> Self {
        AreaStats {
            id,
            ..Default::default()
        }
    }

    pub fn total_strawberries(&self) -> i32 {
        self.modes.iter().map(|mode| mode.total_strawberries).sum()
    }

    pub fn total_deaths(&self) -> i32 {
        self.modes.iter().map(|mode| mode.deaths).sum()
    }

    pub fn total_time_played(&self) -> i64 {
        self.modes.iter().map(|mode| mode.time_played).sum()
    }

    pub fn best_total_deaths(&self) -> i32 {
        self.modes.iter().map(|mode| mode.best_deaths).sum()
    }

    pub fn best_total_dashes(&self) -> i32 {
        self.modes.iter().map(|mode| mode.best_dashes).sum()
    }

    pub fn best_total_time(&self) -> i64 {
        self.modes.iter().map(|mode| mode.best_time).sum()
    }
}

// ---------------------------------------------------------------------------
// Session
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Counter {
    pub key: String,
    pub value: i32,
}

/// One run through a chapter. It is saved with the slot, so quitting mid-run
/// and continuing later picks up in the same room.
#[derive(Clone, Debug, PartialEq)]
pub struct Session {
    pub area: AreaKey,
    /// World pixels. `None` until the first room loads.
    pub respawn_point: Option<(f32, f32)>,
    pub audio: AudioState,
    pub inventory: Inventory,
    pub flags: OrderedSet<String>,
    /// Rooms visited in this session.
    pub level_flags: OrderedSet<String>,
    pub strawberries: OrderedSet<EntityId>,
    /// Entities already used up, which rooms must not spawn again.
    pub do_not_load: OrderedSet<EntityId>,
    /// Keys held right now.
    pub keys: OrderedSet<EntityId>,
    pub counters: Vec<Counter>,
    pub summit_gems: [bool; SUMMIT_GEMS],
    /// The chapter's records from before this session, for showing what changed.
    pub old_stats: Option<AreaStats>,
    pub unlocked_c_side: bool,
    pub furthest_seen_level: Option<String>,
    pub beat_best_time: bool,
    /// The current room.
    pub level: String,
    /// Chapter time in ticks.
    pub time: i64,
    pub started_from_beginning: bool,
    pub deaths: i32,
    pub dashes: i32,
    pub dashes_at_level_start: i32,
    pub deaths_in_current_level: i32,
    /// Whether continuing the slot goes straight back into this session.
    pub in_area: bool,
    pub start_checkpoint: Option<String>,
    /// Whether the player has yet to leave the first room.
    pub first_level: bool,
    pub cassette: bool,
    pub heart_gem: bool,
    pub dreaming: bool,
    pub color_grade: Option<String>,
    pub lighting_alpha_add: f32,
    pub bloom_base_add: f32,
    pub dark_room_alpha: f32,
    pub core_mode: CoreMode,
    pub grabbed_golden: bool,
    pub hit_checkpoint: bool,
    /// Not saved. True until the first room has loaded, and again after a load
    /// from disk; the level loader clears it.
    pub just_started: bool,
}

/// The values a field keeps when a file leaves it out.
impl Default for Session {
    fn default() -> Self {
        Session {
            area: AreaKey::default(),
            respawn_point: None,
            audio: AudioState::default(),
            inventory: Inventory::default(),
            flags: OrderedSet::default(),
            level_flags: OrderedSet::default(),
            strawberries: OrderedSet::default(),
            do_not_load: OrderedSet::default(),
            keys: OrderedSet::default(),
            counters: Vec::new(),
            summit_gems: [false; SUMMIT_GEMS],
            old_stats: None,
            unlocked_c_side: false,
            furthest_seen_level: None,
            beat_best_time: false,
            level: String::new(),
            time: 0,
            started_from_beginning: false,
            deaths: 0,
            dashes: 0,
            dashes_at_level_start: 0,
            deaths_in_current_level: 0,
            in_area: true,
            start_checkpoint: None,
            first_level: true,
            cassette: false,
            heart_gem: false,
            dreaming: false,
            color_grade: None,
            lighting_alpha_add: 0.0,
            bloom_base_add: 0.0,
            dark_room_alpha: 0.75,
            core_mode: CoreMode::None,
            grabbed_golden: false,
            hit_checkpoint: false,
            just_started: true,
        }
    }
}

impl Session {
    /// Starts a chapter from its beginning, or from the checkpoint room named.
    ///
    /// A room that is not a checkpoint is allowed and keeps the chapter's own
    /// settings, as in the game.
    pub fn new(
        area: AreaKey,
        checkpoint: Option<&str>,
        map: MapFacts<'_>,
        old_stats: AreaStats,
    ) -> Result<Self> {
        let mode = mode_info(area)?;
        let chapter = &CHAPTERS[area.id];
        let mut session = Session {
            area,
            audio: mode.audio.to_state(),
            inventory: mode.inventory,
            old_stats: Some(old_stats),
            level: checkpoint.unwrap_or(map.start_level).to_owned(),
            started_from_beginning: checkpoint.is_none(),
            start_checkpoint: checkpoint.map(str::to_owned),
            dreaming: chapter.dreaming,
            color_grade: chapter.color_grade.map(str::to_owned),
            core_mode: chapter.core_mode,
            ..Default::default()
        };
        let start = mode
            .checkpoints
            .iter()
            .find(|info| Some(info.level) == checkpoint);
        if let Some(info) = start {
            session.dreaming = info.dreaming;
            session.inventory = info.inventory.unwrap_or(session.inventory);
            session.core_mode = info.core_mode.unwrap_or(session.core_mode);
            if let Some(audio) = info.audio {
                session.audio = audio.to_state();
            }
            if let Some(color_grade) = info.color_grade {
                session.color_grade = Some(color_grade.to_owned());
            }
            if let Some(flag) = info.flag {
                session.set_flag(flag, true);
            }
        }
        Ok(session)
    }

    pub fn flag(&self, flag: &str) -> bool {
        self.flags.contains(flag)
    }

    pub fn set_flag(&mut self, flag: &str, on: bool) {
        if on {
            self.flags.insert(flag.to_owned());
        } else {
            self.flags.remove(flag);
        }
    }

    /// Unset counters read as 0.
    pub fn counter(&self, key: &str) -> i32 {
        self.counters
            .iter()
            .find(|counter| counter.key == key)
            .map_or(0, |counter| counter.value)
    }

    pub fn set_counter(&mut self, key: &str, value: i32) {
        match self.counters.iter_mut().find(|counter| counter.key == key) {
            Some(counter) => counter.value = value,
            None => self.counters.push(Counter {
                key: key.to_owned(),
                value,
            }),
        }
    }

    pub fn has_all_summit_gems(&self) -> bool {
        self.summit_gems.iter().all(|&collected| collected)
    }

    /// Whether this run has everything the A-side holds.
    pub fn is_full_clear(&self, map: MapFacts<'_>) -> bool {
        self.area.mode == AreaMode::Normal
            && self.cassette
            && self.heart_gem
            && self.strawberries.len() >= map.strawberries
            && (self.area.id != SUMMIT || self.has_all_summit_gems())
    }

    /// Makes the current dash count the one a respawn returns to. Rooms,
    /// respawn points and pickups do this, so dashes lost to a death are not
    /// counted but dashes already banked are.
    pub fn bank_dashes(&mut self) {
        self.dashes_at_level_start = self.dashes;
    }

    /// Moves the respawn point, for a respawn trigger.
    pub fn set_respawn(&mut self, point: (f32, f32)) {
        if self.respawn_point != Some(point) {
            self.hit_checkpoint = true;
            self.respawn_point = Some(point);
            self.bank_dashes();
        }
    }

    /// Raises a numbered Summit flag. `landed` is false when the player simply
    /// spawned on it, which must not count as progress.
    pub fn raise_summit_flag(&mut self, number: i32, respawn: (f32, f32), landed: bool) {
        self.set_flag(&format!("summit_checkpoint_{number}"), true);
        self.respawn_point = Some(respawn);
        if landed {
            self.bank_dashes();
            self.hit_checkpoint = true;
        }
    }

    pub fn collect_key(&mut self, key: EntityId) {
        self.do_not_load.insert(key.clone());
        self.keys.insert(key);
        self.bank_dashes();
    }

    /// Spends a key on a lock. Neither appears again in this session.
    pub fn use_key(&mut self, key: &EntityId, lock: EntityId) {
        self.do_not_load.insert(lock);
        self.keys.remove(key);
    }

    /// Records arrival in a room, whether by loading or by transition.
    fn visit_level(&mut self) {
        if self.level_flags.insert(self.level.clone()) {
            self.furthest_seen_level = Some(self.level.clone());
        }
        self.bank_dashes();
    }
}

// ---------------------------------------------------------------------------
// Timer
// ---------------------------------------------------------------------------

/// Timer state that belongs to the loaded level rather than to the session.
/// Use a fresh one whenever a level is loaded from the overworld or restarted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LevelTimer {
    /// The chapter clock waits for the player to first gain control.
    pub started: bool,
    /// Set by endings that stop both clocks. Loading a room clears it.
    pub stopped: bool,
    pub completed: bool,
}

/// What the level is doing this frame, as far as the clocks care.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameState {
    pub in_credits: bool,
    pub in_cutscene: bool,
    /// The player exists and is not in a state that holds the clock.
    pub player_active: bool,
}

/// The ticks one frame adds. The game rounds each frame to a whole
/// millisecond, so its 60 Hz frames count 17 ms rather than 16.67 ms.
pub fn frame_ticks(raw_delta_seconds: f32) -> i64 {
    (f64::from(raw_delta_seconds) * 1000.0 + 0.5) as i64 * TICKS_PER_MILLISECOND
}

/// Formats ticks as the file clock does: `h:mm:ss.fff`, or `mm:ss.fff`.
pub fn format_file_time(ticks: i64) -> String {
    let (hours, minutes, seconds, millis) = split_ticks(ticks);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}.{millis:03}")
    } else {
        format!("{minutes:02}:{seconds:02}.{millis:03}")
    }
}

/// Formats ticks as the chapter clock does: `h:mm:ss.fff`, or `m:ss.fff`.
pub fn format_chapter_time(ticks: i64) -> String {
    let (hours, minutes, seconds, millis) = split_ticks(ticks);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}.{millis:03}")
    } else {
        format!("{minutes}:{seconds:02}.{millis:03}")
    }
}

fn split_ticks(ticks: i64) -> (i64, i64, i64, i64) {
    let millis = ticks / TICKS_PER_MILLISECOND;
    let seconds = millis / 1000;
    (
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60,
        millis % 1000,
    )
}

// ---------------------------------------------------------------------------
// Save slot
// ---------------------------------------------------------------------------

/// The localized names of Theo's sister, from the `THEO_SISTER_NAME` and
/// `THEO_SISTER_ALT_NAME` dialog entries.
#[derive(Clone, Copy, Debug)]
pub struct TheoSisterNames<'a> {
    pub usual: &'a str,
    /// Used when the player's own name contains the usual one.
    pub alternate: &'a str,
}

/// Where choosing "continue" on a slot leads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resume {
    /// Back into [`SaveData::current_session`].
    Session,
    ChapterSelect,
    /// The prologue has not been finished, so start it.
    Prologue,
}

/// Everything in one save slot.
#[derive(Clone, Debug, PartialEq)]
pub struct SaveData {
    pub version: Option<String>,
    pub name: String,
    /// File time in ticks.
    pub time: i64,
    /// Kept as written. The game stores this field but never sets it.
    pub last_save: String,
    pub cheat_mode: bool,
    pub assist_mode: bool,
    pub variant_mode: bool,
    pub assists: Assists,
    pub theo_sister_name: Option<String>,
    /// The highest chapter ID the player may enter.
    pub unlocked_areas: i32,
    pub total_deaths: i32,
    pub total_strawberries: i32,
    pub total_golden_strawberries: i32,
    pub total_jumps: i32,
    pub total_wall_jumps: i32,
    pub total_dashes: i32,
    pub flags: OrderedSet<String>,
    /// Poem line IDs in the order they were earned.
    pub poem: Vec<String>,
    /// `None` until the first gem is found.
    pub summit_gems: Option<[bool; SUMMIT_GEMS]>,
    pub revealed_chapter_9: bool,
    pub last_area: AreaKey,
    pub current_session: Option<Session>,
    /// Indexed by chapter ID.
    pub areas: Vec<AreaStats>,
    /// Not saved. Set for the debug slot, which has everything unlocked.
    pub debug_mode: bool,
}

/// The values a field keeps when a file leaves it out. Use [`SaveData::new`]
/// to start a slot, since this has no chapter records.
impl Default for SaveData {
    fn default() -> Self {
        SaveData {
            version: None,
            name: "Madeline".to_owned(),
            time: 0,
            last_save: "0001-01-01T00:00:00".to_owned(),
            cheat_mode: false,
            assist_mode: false,
            variant_mode: false,
            assists: Assists::default(),
            theo_sister_name: None,
            unlocked_areas: 0,
            total_deaths: 0,
            total_strawberries: 0,
            total_golden_strawberries: 0,
            total_jumps: 0,
            total_wall_jumps: 0,
            total_dashes: 0,
            flags: OrderedSet::default(),
            poem: Vec::new(),
            summit_gems: None,
            revealed_chapter_9: false,
            last_area: AreaKey::default(),
            current_session: None,
            areas: Vec::new(),
            debug_mode: false,
        }
    }
}

impl SaveData {
    /// Starts an empty slot.
    pub fn new(name: impl Into<String>, names: TheoSisterNames<'_>) -> Self {
        let mut save = SaveData {
            name: name.into(),
            ..Default::default()
        };
        save.initialize(names);
        save
    }

    /// Brings loaded data in line with the current chapters and rules.
    /// [`SaveStore::load`] has already done this. Running it again is harmless,
    /// and needed after changing `debug_mode` or `cheat_mode`.
    pub fn initialize(&mut self, names: TheoSisterNames<'_>) {
        self.areas.truncate(CHAPTERS.len());
        while self.areas.len() < CHAPTERS.len() {
            self.areas.push(AreaStats::new(self.areas.len()));
        }

        // Finishing a chapter on either of its first two sides opens the next.
        let after_last_completed = self
            .areas
            .iter()
            .rposition(|area| area.modes[0].completed || area.modes[1].completed)
            .map_or(0, |id| id + 1);
        if after_last_completed <= MAX_AREA {
            self.unlocked_areas = self.unlocked_areas.max(after_last_completed as i32);
        }
        if self.debug_mode {
            self.current_session = None;
            self.revealed_chapter_9 = true;
        }
        if self.has_cheats() {
            self.unlocked_areas = MAX_AREA as i32;
        }

        if self.theo_sister_name.as_deref().unwrap_or("").is_empty() {
            let taken = self
                .name
                .to_lowercase()
                .contains(&names.usual.to_lowercase());
            let name = if taken { names.alternate } else { names.usual };
            self.theo_sister_name = Some(name.to_owned());
        }
        self.enforce_assist_rules();

        // Keep only checkpoints that exist, in map order.
        for (chapter, area) in CHAPTERS.iter().zip(&mut self.areas) {
            for (index, stats) in area.modes.iter_mut().enumerate() {
                let known = chapter.modes.get(index).map_or(&[][..], |m| m.checkpoints);
                let found = std::mem::take(&mut stats.checkpoints);
                stats.checkpoints.0 = known
                    .iter()
                    .filter(|info| found.contains(info.level))
                    .map(|info| info.level.to_owned())
                    .collect();
            }
        }

        // Versions before 1.2.1.1 timed runs differently, so their best times
        // are dropped, though having one still proves a complete run.
        let old_timing = self
            .version
            .as_deref()
            .and_then(parse_version)
            .is_some_and(|version| version < [1, 2, 1, 1]);
        if old_timing {
            for stats in self.areas.iter_mut().flat_map(|area| &mut area.modes) {
                stats.single_run_completed |= stats.best_time > 0;
                stats.best_time = 0;
                stats.best_full_clear_time = 0;
            }
        }
    }

    /// Resets the options the current mode does not allow. Call after changing
    /// `assist_mode`, `variant_mode` or `assists`.
    pub fn enforce_assist_rules(&mut self) {
        if !self.variant_mode {
            self.assists = if self.assist_mode {
                Assists {
                    game_speed: self.assists.game_speed.clamp(5, 10),
                    invincible: self.assists.invincible,
                    dash_mode: self.assists.dash_mode,
                    dash_assist: self.assists.dash_assist,
                    infinite_stamina: self.assists.infinite_stamina,
                    ..Assists::default()
                }
            } else {
                Assists::default()
            };
        }
        if !(5..=20).contains(&self.assists.game_speed) {
            self.assists.game_speed = 10;
        }
    }

    fn has_cheats(&self) -> bool {
        self.debug_mode || self.cheat_mode
    }

    pub fn mode_stats(&self, area: AreaKey) -> &AreaModeStats {
        &self.areas[area.id].modes[area.mode as usize]
    }

    fn mode_stats_mut(&mut self, area: AreaKey) -> &mut AreaModeStats {
        &mut self.areas[area.id].modes[area.mode as usize]
    }

    // -- Totals and unlocks --

    pub fn total_heart_gems(&self) -> usize {
        self.areas
            .iter()
            .flat_map(|area| &area.modes)
            .filter(|stats| stats.heart_gem)
            .count()
    }

    fn count_chapters(&self, counts: impl Fn(&AreaStats) -> bool) -> usize {
        CHAPTERS
            .iter()
            .zip(&self.areas)
            .filter(|(chapter, area)| !chapter.interlude && counts(area))
            .count()
    }

    pub fn total_cassettes(&self) -> usize {
        self.count_chapters(|area| area.cassette)
    }

    /// Chapters finished on the A-side.
    pub fn total_completions(&self) -> usize {
        self.count_chapters(|area| area.modes[0].completed)
    }

    pub fn has_all_full_clears(&self) -> bool {
        CHAPTERS
            .iter()
            .zip(&self.areas)
            .all(|(chapter, area)| !chapter.can_full_clear || area.modes[0].full_clear)
    }

    /// Hearts are worth 24%, berries 55%, cassettes 7% and completions 14%.
    pub fn completion_percent(&self) -> i32 {
        let share = |have: f32, of: f32, worth: f32| (have / of).min(1.0) * worth;
        let percent = share(self.total_heart_gems() as f32, 24.0, 24.0)
            + share(self.total_strawberries as f32, 175.0, 55.0)
            + share(self.total_cassettes() as f32, 8.0, 7.0)
            + share(self.total_completions() as f32, 8.0, 14.0);
        percent.clamp(0.0, 100.0) as i32
    }

    /// How many sides the file has access to at all, from 1 to 3.
    pub fn unlocked_modes(&self) -> usize {
        if self.has_cheats() || self.total_heart_gems() >= 16 {
            3
        } else if self.areas.iter().skip(1).any(|area| area.cassette) {
            2
        } else {
            1
        }
    }

    /// The sides of a chapter the player may choose. The cassette opens a
    /// chapter's B-side; 16 hearts across the file open every C-side.
    pub fn available_modes(&self, id: usize) -> Vec<AreaMode> {
        let chapter = &CHAPTERS[id];
        AreaMode::ALL
            .into_iter()
            .filter(|&mode| chapter.mode(mode).is_some())
            .filter(|mode| match mode {
                AreaMode::Normal => true,
                AreaMode::BSide => self.areas[id].cassette || self.has_cheats(),
                AreaMode::CSide => self.unlocked_modes() >= 3,
            })
            .collect()
    }

    /// Whether this file earns variant mode, which the game keeps in its
    /// settings rather than in the slot.
    pub fn earns_variants(&self) -> bool {
        self.total_heart_gems() >= 24
    }

    /// The chapter assist mode offers to skip ahead to, if any.
    pub fn assist_unlockable(&self) -> Option<usize> {
        let next = self.unlocked_areas as usize + 1;
        (self.assist_mode && next <= MAX_AREA).then_some(next)
    }

    /// Takes the offer in [`SaveData::assist_unlockable`].
    pub fn assist_unlock(&mut self) {
        if let Some(next) = self.assist_unlockable() {
            self.unlocked_areas = next as i32;
            self.revealed_chapter_9 |= next == MAX_AREA;
        }
    }

    /// Whether chapter select still owes the player Farewell's reveal. Set
    /// `revealed_chapter_9` once it has played.
    pub fn owes_farewell_reveal(&self) -> bool {
        self.unlocked_areas as usize == MAX_AREA && !self.revealed_chapter_9
    }

    /// The hidden "unlock everything" reward. It also ends the session.
    pub fn unlock_everything(&mut self) {
        self.revealed_chapter_9 = true;
        self.unlocked_areas = MAX_AREA as i32;
        self.cheat_mode = true;
        if let Some(session) = &mut self.current_session {
            session.in_area = false;
        }
    }

    /// The checkpoints the player may start a side from, in map order, or in
    /// the order found if some were found since loading.
    pub fn checkpoints(&self, area: AreaKey) -> Vec<&str> {
        if self.has_cheats() {
            let mode = CHAPTERS[area.id].mode(area.mode);
            mode.map_or(&[][..], |mode| mode.checkpoints)
                .iter()
                .map(|info| info.level)
                .collect()
        } else {
            let found = &self.mode_stats(area).checkpoints;
            found.iter().map(String::as_str).collect()
        }
    }

    pub fn has_strawberry(&self, area: AreaKey, berry: &EntityId) -> bool {
        self.mode_stats(area).strawberries.contains(berry)
    }

    pub fn set_flag(&mut self, flag: &str) {
        self.flags.insert(flag.to_owned());
    }

    // -- Starting and leaving sessions --

    /// Enters a chapter. Does not check that the player has unlocked it.
    pub fn begin_session(
        &mut self,
        area: AreaKey,
        checkpoint: Option<&str>,
        map: MapFacts<'_>,
    ) -> Result<()> {
        mode_info(area)?;
        let session = Session::new(area, checkpoint, map, self.areas[area.id].clone())?;
        self.start_session(session);
        Ok(())
    }

    fn start_session(&mut self, mut session: Session) {
        let area = session.area;
        self.last_area = area;
        if self.debug_mode {
            // Debug runs start without the side's berries, so they can be
            // collected again.
            let stats = self.mode_stats_mut(area);
            stats.strawberries.clear();
            let removed = std::mem::take(&mut stats.total_strawberries);
            self.total_strawberries -= removed;
            if let Some(old) = &mut session.old_stats {
                old.modes[area.mode as usize].strawberries.clear();
                old.modes[area.mode as usize].total_strawberries = 0;
            }
        }
        self.current_session = Some(session);
    }

    /// Restarts from where the session began, keeping the records it is
    /// compared with. Dying with a golden berry restarts into the berry's room,
    /// which `into_level` names; a menu restart passes `None`.
    pub fn restart_session(&mut self, into_level: Option<&str>, map: MapFacts<'_>) -> Result<()> {
        let old = self.session();
        // Files always carry the old records; without them, compare with now.
        let old_stats = old.old_stats.clone();
        let mut session = Session::new(
            old.area,
            old.start_checkpoint.as_deref(),
            map,
            old_stats.unwrap_or_else(|| self.areas[old.area.id].clone()),
        )?;
        session.unlocked_c_side = old.unlocked_c_side;
        if let Some(level) = into_level {
            session.level = level.to_owned();
            session.started_from_beginning &= level == map.start_level;
        }
        self.start_session(session);
        Ok(())
    }

    /// Prepares to save and leave mid-chapter. This counts as a death, since
    /// the player comes back at the respawn point.
    pub fn save_and_quit(&mut self) {
        self.session_mut().in_area = true;
        self.record_death();
    }

    /// Prepares to leave for the map, or to restart from the menu. The game
    /// saves after this and before [`SaveData::restart_session`].
    pub fn give_up(&mut self) {
        self.session_mut().in_area = false;
    }

    /// Decides where "continue" leads, and clears a session that is over.
    pub fn resume(&mut self) -> Resume {
        if self.current_session.as_ref().is_some_and(|s| s.in_area) {
            return Resume::Session;
        }
        if !self.areas[0].modes[0].completed && !self.cheat_mode {
            return Resume::Prologue;
        }
        if self.should_advance() {
            self.last_area.id = self.unlocked_areas as usize;
        }
        self.current_session = None;
        Resume::ChapterSelect
    }

    /// Whether the session is a first A-side run, after which the map moves on
    /// to the next chapter. It means "completed" only once the run has ended.
    pub fn should_advance(&self) -> bool {
        self.current_session.as_ref().is_some_and(|session| {
            session.area.mode == AreaMode::Normal
                && session.area.id < MAX_AREA
                && !session
                    .old_stats
                    .as_ref()
                    .is_some_and(|old| old.modes[0].completed)
        })
    }

    /// The running session.
    pub fn session(&self) -> &Session {
        self.current_session.as_ref().expect("no running session")
    }

    pub fn session_mut(&mut self) -> &mut Session {
        self.current_session.as_mut().expect("no running session")
    }

    // -- Events during a session --

    /// Records that the session's current room has loaded. Moving between rooms
    /// uses [`SaveData::transition_to`] instead.
    pub fn load_level(&mut self, timer: &mut LevelTimer) {
        timer.stopped = false;
        self.session_mut().visit_level();
    }

    /// Moves to an adjoining room. `respawn` is its spawn nearest the player.
    pub fn transition_to(&mut self, level: &str, respawn: (f32, f32), timer: &mut LevelTimer) {
        let session = self.session_mut();
        session.level = level.to_owned();
        session.first_level = false;
        session.deaths_in_current_level = 0;
        session.respawn_point = Some(respawn);
        self.load_level(timer);
    }

    /// Resets the session for a respawn, then reloads the room. Dying before
    /// achieving anything restarts the chapter clock and death count.
    pub fn respawn(&mut self, timer: &mut LevelTimer) {
        if timer.completed {
            return;
        }
        let session = self.session_mut();
        if session.first_level
            && session.strawberries.is_empty()
            && !session.cassette
            && !session.heart_gem
            && !session.hit_checkpoint
        {
            session.time = 0;
            session.deaths = 0;
            timer.started = false;
        }
        session.dashes = session.dashes_at_level_start;
        self.load_level(timer);
    }

    /// Advances both clocks by one frame of unscaled time.
    pub fn update_time(
        &mut self,
        timer: &mut LevelTimer,
        raw_delta_seconds: f32,
        frame: FrameState,
    ) {
        let area = self.session().area;
        if frame.in_credits || area.id == EPILOGUE || timer.stopped {
            return;
        }
        let ticks = frame_ticks(raw_delta_seconds);
        self.time += ticks;
        self.mode_stats_mut(area).time_played += ticks;
        timer.started |= !frame.in_cutscene && frame.player_active;
        if timer.started && !timer.completed {
            self.session_mut().time += ticks;
        }
    }

    pub fn record_death(&mut self) {
        let session = self.session_mut();
        session.deaths += 1;
        session.deaths_in_current_level += 1;
        let area = session.area;
        self.total_deaths += 1;
        self.mode_stats_mut(area).deaths += 1;
    }

    /// Counts a dash. Dashes out of a booster do not count.
    pub fn record_dash(&mut self) {
        self.total_dashes += 1;
        self.session_mut().dashes += 1;
    }

    /// Notes that the player has touched a golden berry, even if it is lost.
    pub fn grab_golden_strawberry(&mut self) {
        self.session_mut().grabbed_golden = true;
    }

    /// Collects a berry. The totals count each one once per file.
    pub fn collect_strawberry(&mut self, berry: EntityId, golden: bool) {
        let session = self.session_mut();
        session.do_not_load.insert(berry.clone());
        session.strawberries.insert(berry.clone());
        session.bank_dashes();
        let area = session.area;
        let stats = self.mode_stats_mut(area);
        if stats.strawberries.insert(berry) {
            stats.total_strawberries += 1;
            self.total_strawberries += 1;
            self.total_golden_strawberries += i32::from(golden);
        }
    }

    /// Collects the cassette. `respawn` is where its bubble drops the player.
    pub fn collect_cassette(&mut self, respawn: (f32, f32)) {
        let session = self.session_mut();
        session.cassette = true;
        session.respawn_point = Some(respawn);
        session.bank_dashes();
        let id = session.area.id;
        self.areas[id].cassette = true;
    }

    /// Collects the side's crystal heart and its line of the poem.
    pub fn collect_heart_gem(&mut self) {
        let had_c_sides = self.unlocked_modes() >= 3;
        let session = self.session_mut();
        session.heart_gem = true;
        session.bank_dashes();
        let area = session.area;
        self.mode_stats_mut(area).heart_gem = true;
        let poem_id = CHAPTERS[area.id].mode(area.mode).and_then(|m| m.poem_id);
        if let Some(id) = poem_id
            && !self.poem.iter().any(|line| line == id)
        {
            self.poem.push(id.to_owned());
        }
        if !had_c_sides && self.unlocked_modes() >= 3 {
            self.session_mut().unlocked_c_side = true;
        }
    }

    /// Collects one of the six Summit gems, numbered from 0.
    pub fn collect_summit_gem(&mut self, number: usize, entity: EntityId) {
        let session = self.session_mut();
        session.do_not_load.insert(entity);
        session.summit_gems[number] = true;
        self.summit_gems.get_or_insert_default()[number] = true;
    }

    /// Records the current room as a checkpoint. Returns whether it is new, in
    /// which case the game saves the file.
    #[must_use = "a new checkpoint should be saved"]
    pub fn reach_checkpoint(&mut self) -> bool {
        let session = self.session();
        let (area, level) = (session.area, session.level.clone());
        self.mode_stats_mut(area).checkpoints.insert(level)
    }

    /// Finishes the chapter. Berries still following the player are collected
    /// first; each is paired with whether it is golden. Does nothing the second
    /// time, because some endings call it early and then again.
    pub fn complete_area(
        &mut self,
        timer: &mut LevelTimer,
        following: impl IntoIterator<Item = (EntityId, bool)>,
        map: MapFacts<'_>,
    ) {
        if timer.completed {
            return;
        }
        for (berry, golden) in following {
            self.collect_strawberry(berry, golden);
        }
        timer.completed = true;

        let session = self.session();
        let area = session.area;
        let (time, deaths, dashes) = (session.time, session.deaths, session.dashes);
        let (golden, whole_run) = (session.grabbed_golden, session.started_from_beginning);
        let full_clear = session.is_full_clear(map);

        let stats = self.mode_stats_mut(area);
        // `best_time` tells a first run from a later one, so it must change
        // after the other records.
        let first_run = stats.best_time <= 0;
        let mut beat_best_time = false;
        if golden {
            stats.best_deaths = 0;
        }
        if whole_run {
            stats.single_run_completed = true;
            if first_run || deaths < stats.best_deaths {
                stats.best_deaths = deaths;
            }
            if first_run || dashes < stats.best_dashes {
                stats.best_dashes = dashes;
            }
            if first_run || time < stats.best_time {
                beat_best_time = !first_run;
                stats.best_time = time;
            }
            if full_clear {
                stats.full_clear = true;
                if stats.best_full_clear_time <= 0 || time < stats.best_full_clear_time {
                    stats.best_full_clear_time = time;
                }
            }
        }
        stats.completed = true;
        if area.id < MAX_AREA {
            self.unlocked_areas = self.unlocked_areas.max(area.id as i32 + 1);
        }
        let session = self.session_mut();
        session.beat_best_time |= beat_best_time;
        session.in_area = false;
    }

    // -- File format --

    /// Writes the game's own file format.
    pub fn encode(&self) -> Vec<u8> {
        let mut root = Node::new("SaveData");
        root.attributes = vec![
            (
                "xmlns:xsd".into(),
                "http://www.w3.org/2001/XMLSchema".into(),
            ),
            (
                "xmlns:xsi".into(),
                "http://www.w3.org/2001/XMLSchema-instance".into(),
            ),
        ];
        self.write_record(&mut root);
        let mut text = String::from("<?xml version=\"1.0\"?>\n");
        root.print(0, &mut text);
        text.into_bytes()
    }

    /// Reads the game's own file format. The result still needs
    /// [`SaveData::initialize`], which [`SaveStore::load`] takes care of.
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let root = parse_xml(bytes)?;
        if root.name != "SaveData" {
            return Err(Error::Data(format!("unexpected root <{}>", root.name)));
        }
        let mut save = SaveData::default();
        save.read_record(&root)?;

        // The rest of this module indexes by these, so check them once here. The
        // last area may name a side its chapter lacks, because chapter select
        // changes only the ID.
        mode_info(AreaKey::new(save.last_area.id, AreaMode::Normal))?;
        if let Some(session) = &mut save.current_session {
            mode_info(session.area)?;
            for counter in &mut session.counters {
                if counter.key == BLACKHOLE_STRENGTH {
                    counter.value = blackhole_strength(counter.value);
                }
            }
        }
        if !(0..=MAX_AREA as i32).contains(&save.unlocked_areas) {
            let message = format!("cannot unlock up to chapter {}", save.unlocked_areas);
            return Err(Error::Data(message));
        }
        if let Some(version) = &save.version
            && parse_version(version).is_none()
        {
            return Err(Error::Data(format!("invalid version `{version}`")));
        }
        Ok(save)
    }
}

/// Reads two to four dotted numbers. Absent ones sort below 0, as in .NET.
fn parse_version(text: &str) -> Option<[i32; 4]> {
    let mut version = [-1; 4];
    let mut count = 0;
    for part in text.split('.') {
        let number: u32 = part.trim().parse().ok()?;
        *version.get_mut(count)? = i32::try_from(number).ok()?;
        count += 1;
    }
    (count >= 2).then_some(version)
}

// ---------------------------------------------------------------------------
// Slot files
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    First,
    Second,
    Third,
    /// Loads with [`SaveData::debug_mode`] set.
    Debug,
}

impl Slot {
    /// The slots on the file select screen.
    pub const FILES: [Slot; 3] = [Slot::First, Slot::Second, Slot::Third];

    fn file_name(self) -> &'static str {
        match self {
            Slot::First => "0.celeste",
            Slot::Second => "1.celeste",
            Slot::Third => "2.celeste",
            Slot::Debug => "debug.celeste",
        }
    }
}

/// Slot files in `Saves` and `Backups` below one folder.
#[derive(Clone, Debug)]
pub struct SaveStore {
    root: PathBuf,
    /// Test-only count of entries into the real save boundary. Clones share it
    /// so Application, Level, Menu, and test reopen handles observe one total.
    #[cfg(feature = "save-proof")]
    #[doc(hidden)]
    pub save_calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    /// Goes through the motions of a write and leaves the files alone.
    rehearses: bool,
}

impl SaveStore {
    /// For ticks that run a second time, whose saves are written already.
    pub(crate) fn rehearsal(&self) -> Self {
        SaveStore {
            rehearses: true,
            ..self.clone()
        }
    }

    /// Uses `root`, which need not exist yet. There is no default on purpose:
    /// the original game's folder holds the player's real progress.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        SaveStore {
            root: root.into(),
            rehearses: false,
            #[cfg(feature = "save-proof")]
            save_calls: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        }
    }

    /// Observation of entries into the real save boundary. Available only with
    /// the explicit `save-proof` feature so the library dependency used by
    /// binary tests shares the same instrumented implementation.
    #[cfg(feature = "save-proof")]
    #[doc(hidden)]
    pub fn save_call_count(&self) -> usize {
        self.save_calls.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn path(&self, slot: Slot) -> PathBuf {
        self.root.join("Saves").join(slot.file_name())
    }

    pub fn backup_path(&self, slot: Slot) -> PathBuf {
        self.root.join("Backups").join(slot.file_name())
    }

    /// Reads a slot, ready to play. `None` is an empty slot; an error other
    /// than [`Error::Io`] is a corrupt one.
    pub fn load(&self, slot: Slot, names: TheoSisterNames<'_>) -> Result<Option<SaveData>> {
        Self::load_file(&self.path(slot), slot, names)
    }

    /// Reads the copy kept by the last save. The game never falls back to this
    /// by itself, so offering it for a corrupt slot is up to the caller.
    pub fn load_backup(&self, slot: Slot, names: TheoSisterNames<'_>) -> Result<Option<SaveData>> {
        Self::load_file(&self.backup_path(slot), slot, names)
    }

    fn load_file(path: &Path, slot: Slot, names: TheoSisterNames<'_>) -> Result<Option<SaveData>> {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let mut save = SaveData::decode(&bytes)?;
        save.debug_mode = slot == Slot::Debug;
        save.initialize(names);
        Ok(Some(save))
    }

    /// Writes a slot. The backup is written and read back first, so a failure
    /// at any point leaves at least one good file.
    pub fn save(&self, slot: Slot, save: &mut SaveData) -> Result<()> {
        let mut work = SlotWrite::Prepare;
        while let Some(next) = self.advance_write(slot, save, work)? {
            work = next;
        }
        Ok(())
    }

    /// Drive the same write to completion here or one operation per update
    /// in a running level. Disk latency must not change replay timing.
    pub(crate) fn advance_write(
        &self,
        slot: Slot,
        save: &mut SaveData,
        work: SlotWrite,
    ) -> Result<Option<SlotWrite>> {
        let next = match work {
            SlotWrite::Prepare => {
                #[cfg(feature = "save-proof")]
                self.save_calls
                    .fetch_add((!self.rehearses).into(), std::sync::atomic::Ordering::SeqCst);
                save.version = Some(GAME_VERSION.to_owned());
                SlotWrite::Backup(save.encode())
            }
            SlotWrite::Backup(bytes) if self.rehearses => SlotWrite::Verify(bytes),
            SlotWrite::Verify(bytes) if self.rehearses => SlotWrite::Publish(bytes),
            SlotWrite::Publish(_) if self.rehearses => return Ok(None),
            SlotWrite::Backup(bytes) => {
                fs::create_dir_all(self.root.join("Saves"))?;
                fs::create_dir_all(self.root.join("Backups"))?;
                fs::write(self.backup_path(slot), &bytes)?;
                SlotWrite::Verify(bytes)
            }
            SlotWrite::Verify(bytes) => {
                let backup = fs::read(self.backup_path(slot))?;
                if backup != bytes {
                    return Err(Error::Data("backup differs from the saved slot".into()));
                }
                SaveData::decode(&backup)?;
                SlotWrite::Publish(bytes)
            }
            SlotWrite::Publish(bytes) => {
                // Rename into place, so an interrupted write cannot truncate the slot.
                let path = self.path(slot);
                let partial = path.with_extension("partial");
                fs::write(&partial, bytes)?;
                fs::rename(&partial, &path)?;
                return Ok(None);
            }
        };
        Ok(Some(next))
    }

    /// Empties a slot and returns whether it held anything. The backup stays,
    /// as in the game, until the slot is next saved.
    pub fn delete(&self, slot: Slot) -> Result<bool> {
        match fs::remove_file(self.path(slot)) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error.into()),
        }
    }
}

/// The snapshot belongs to the write, so play can continue without changing it.
#[derive(Clone)]
pub(crate) enum SlotWrite {
    Prepare,
    Backup(Vec<u8>),
    Verify(Vec<u8>),
    Publish(Vec<u8>),
}

// ---------------------------------------------------------------------------
// Mapping between values and XML
// ---------------------------------------------------------------------------

/// A value written as plain text.
trait Scalar: Sized {
    fn to_text(&self) -> String;
    fn from_text(text: &str) -> Option<Self>;
}

/// A value written as an attribute.
trait Attribute {
    fn write_attribute(&self, name: &str, node: &mut Node);
    fn read_attribute(&mut self, text: &str) -> Result<()>;
}

/// A value written as a child element.
trait Element {
    fn write_element(&self, name: &str, parent: &mut Node);
    /// Fills in `self`, which starts at its defaults. Fields the file leaves out
    /// are never read, so they keep them.
    fn read_element(&mut self, node: &Node) -> Result<()>;
}

/// A value written as attributes and child elements of a given node.
trait Record {
    fn write_record(&self, node: &mut Node);
    fn read_record(&mut self, node: &Node) -> Result<()>;
}

/// A value that can stand in a list, and the element name it uses there.
trait Item: Element + Default {
    const NAME: &'static str;
}

fn invalid(name: &str, text: &str) -> Error {
    Error::Data(format!("<{name}> cannot be `{text}`"))
}

impl Scalar for String {
    fn to_text(&self) -> String {
        self.clone()
    }
    fn from_text(text: &str) -> Option<Self> {
        Some(text.to_owned())
    }
}

impl Scalar for bool {
    fn to_text(&self) -> String {
        self.to_string()
    }
    fn from_text(text: &str) -> Option<Self> {
        match text.trim() {
            "true" | "1" => Some(true),
            "false" | "0" => Some(false),
            _ => None,
        }
    }
}

macro_rules! integer_scalars {
    ($($type:ty),*) => {$(
        impl Scalar for $type {
            fn to_text(&self) -> String {
                self.to_string()
            }
            fn from_text(text: &str) -> Option<Self> {
                text.trim().parse().ok()
            }
        }
    )*};
}
integer_scalars!(i32, i64, usize);

impl Scalar for f32 {
    /// Matches .NET's round-trip format: 7 significant digits if they are
    /// enough to get the value back and 9 if not, switching to an exponent
    /// when the point falls outside those digits.
    fn to_text(&self) -> String {
        if self.is_nan() {
            return "NaN".into();
        }
        if self.is_infinite() {
            return if *self > 0.0 { "INF" } else { "-INF" }.into();
        }
        if *self == 0.0 {
            return if self.is_sign_negative() { "-0" } else { "0" }.into();
        }
        let (mut precision, mut rounded) = (7, round_decimal(self.abs(), 7));
        let (digits, exponent) = &rounded;
        if format!("{digits}e{}", exponent - 6).parse() != Ok(self.abs()) {
            (precision, rounded) = (9, round_decimal(self.abs(), 9));
        }
        let (digits, exponent) = rounded;
        let digits = digits.to_string();
        let digits = digits.trim_end_matches('0');

        // How many digits come before the point.
        let point = exponent + 1;
        let sign = if *self < 0.0 { "-" } else { "" };
        if point > precision || point < -3 {
            let (first, rest) = digits.split_at(1);
            let separator = if rest.is_empty() { "" } else { "." };
            let exponent_sign = if exponent < 0 { '-' } else { '+' };
            let size = exponent.abs();
            format!("{sign}{first}{separator}{rest}E{exponent_sign}{size:02}")
        } else if point <= 0 {
            let zeros = "0".repeat(point.unsigned_abs() as usize);
            format!("{sign}0.{zeros}{digits}")
        } else if digits.len() <= point as usize {
            format!("{sign}{digits:0<width$}", width = point as usize)
        } else {
            let (whole, fraction) = digits.split_at(point as usize);
            format!("{sign}{whole}.{fraction}")
        }
    }

    fn from_text(text: &str) -> Option<Self> {
        match text.trim() {
            "INF" => Some(f32::INFINITY),
            "-INF" => Some(f32::NEG_INFINITY),
            "NaN" => Some(f32::NAN),
            // Rust also accepts words such as `inf`, which the game does not.
            number if number.contains(|c: char| c.is_ascii_digit()) => number.parse().ok(),
            _ => None,
        }
    }
}

/// Rounds a positive number to `precision` significant digits. Returns them as
/// an integer, with the power of ten of the first one.
///
/// Exact ties round up, as in .NET. Rust's own formatting rounds them to even,
/// which would write 1223070.125 differently from the game.
fn round_decimal(value: f32, precision: usize) -> (u64, i32) {
    // No `f32` has more than 112 significant digits, so this is exact.
    let exact = format!("{value:.112e}").replace('.', "");
    let (digits, exponent) = exact.split_once('e').expect("`e` format");
    let mut exponent: i32 = exponent.parse().expect("`e` format");
    let mut rounded: u64 = digits[..precision].parse().expect("only digits");
    if digits.as_bytes()[precision] >= b'5' {
        rounded += 1;
        if rounded == 10_u64.pow(precision as u32) {
            rounded /= 10;
            exponent += 1;
        }
    }
    (rounded, exponent)
}

macro_rules! enum_scalar {
    ($type:ident: $($variant:ident),*) => {
        impl Scalar for $type {
            fn to_text(&self) -> String {
                match self { $($type::$variant => stringify!($variant).into()),* }
            }
            fn from_text(text: &str) -> Option<Self> {
                match text {
                    $(stringify!($variant) => Some($type::$variant),)*
                    _ => None,
                }
            }
        }
    };
}
enum_scalar!(AreaMode: Normal, BSide, CSide);
enum_scalar!(CoreMode: None, Hot, Cold);
enum_scalar!(DashMode: Normal, Two, Infinite);

impl<T: Scalar> Attribute for T {
    fn write_attribute(&self, name: &str, node: &mut Node) {
        node.attributes.push((name.to_owned(), self.to_text()));
    }
    fn read_attribute(&mut self, text: &str) -> Result<()> {
        *self = T::from_text(text).ok_or_else(|| invalid("attribute", text))?;
        Ok(())
    }
}

impl Attribute for Option<String> {
    fn write_attribute(&self, name: &str, node: &mut Node) {
        if let Some(text) = self {
            text.write_attribute(name, node);
        }
    }
    fn read_attribute(&mut self, text: &str) -> Result<()> {
        *self = Some(text.to_owned());
        Ok(())
    }
}

impl<T: Scalar> Element for T {
    fn write_element(&self, name: &str, parent: &mut Node) {
        let mut node = Node::new(name);
        node.text = self.to_text();
        parent.children.push(node);
    }
    fn read_element(&mut self, node: &Node) -> Result<()> {
        *self = T::from_text(&node.text).ok_or_else(|| invalid(&node.name, &node.text))?;
        Ok(())
    }
}

impl Element for Option<String> {
    fn write_element(&self, name: &str, parent: &mut Node) {
        if let Some(text) = self {
            text.write_element(name, parent);
        }
    }
    fn read_element(&mut self, node: &Node) -> Result<()> {
        *self = (!node.is_nil()).then(|| node.text.clone());
        Ok(())
    }
}

/// The respawn point is the one field that is written even when it is unset.
impl Element for Option<(f32, f32)> {
    fn write_element(&self, name: &str, parent: &mut Node) {
        let mut node = Node::new(name);
        match self {
            Some((x, y)) => {
                x.write_element("X", &mut node);
                y.write_element("Y", &mut node);
            }
            None => node.attributes.push(("xsi:nil".into(), "true".into())),
        }
        parent.children.push(node);
    }
    fn read_element(&mut self, node: &Node) -> Result<()> {
        *self = None;
        if !node.is_nil() {
            let (x, y) = self.insert((0.0, 0.0));
            for child in &node.children {
                match child.name.as_str() {
                    "X" => x.read_element(child)?,
                    "Y" => y.read_element(child)?,
                    _ => {}
                }
            }
        }
        Ok(())
    }
}

impl<T: Item> Element for Vec<T> {
    fn write_element(&self, name: &str, parent: &mut Node) {
        let mut node = Node::new(name);
        for item in self {
            item.write_element(T::NAME, &mut node);
        }
        parent.children.push(node);
    }
    fn read_element(&mut self, node: &Node) -> Result<()> {
        self.clear();
        for child in node.children.iter().filter(|child| child.name == T::NAME) {
            let mut item = T::default();
            item.read_element(child)?;
            self.push(item);
        }
        Ok(())
    }
}

impl<T: Item + PartialEq> Element for OrderedSet<T> {
    fn write_element(&self, name: &str, parent: &mut Node) {
        self.0.write_element(name, parent);
    }
    fn read_element(&mut self, node: &Node) -> Result<()> {
        let mut items = Vec::new();
        items.read_element(node)?;
        self.clear();
        for item in items {
            self.insert(item);
        }
        Ok(())
    }
}

/// Fixed-size lists. The game would accept another length here and crash on it
/// later, so this counts as corrupt.
impl<T: Item + Clone, const N: usize> Element for [T; N] {
    fn write_element(&self, name: &str, parent: &mut Node) {
        self.to_vec().write_element(name, parent);
    }
    fn read_element(&mut self, node: &Node) -> Result<()> {
        let mut items = Vec::new();
        items.read_element(node)?;
        *self = items.try_into().map_err(|items: Vec<T>| {
            let count = items.len();
            Error::Data(format!("<{}> has {count} entries, not {N}", node.name))
        })?;
        Ok(())
    }
}

impl Element for Option<[bool; SUMMIT_GEMS]> {
    fn write_element(&self, name: &str, parent: &mut Node) {
        if let Some(gems) = self {
            gems.write_element(name, parent);
        }
    }
    fn read_element(&mut self, node: &Node) -> Result<()> {
        *self = None;
        if !node.is_nil() {
            self.insert([false; SUMMIT_GEMS]).read_element(node)?;
        }
        Ok(())
    }
}

/// Written as a single `level:id` attribute.
impl Element for EntityId {
    fn write_element(&self, name: &str, parent: &mut Node) {
        let mut node = Node::new(name);
        format!("{}:{}", self.level, self.id).write_attribute("Key", &mut node);
        parent.children.push(node);
    }
    fn read_element(&mut self, node: &Node) -> Result<()> {
        for (_, key) in node.attributes.iter().filter(|(name, _)| name == "Key") {
            let mut parts = key.split(':');
            let level = parts.next().unwrap_or_default();
            let id = parts.next().and_then(i32::from_text);
            *self = EntityId::new(level, id.ok_or_else(|| invalid(&node.name, key))?);
        }
        Ok(())
    }
}

/// Derives both directions of a struct's XML from one list of its fields, so
/// that reading and writing cannot drift apart. The order is the file's order.
macro_rules! record {
    ($type:ty {
        $(@$attribute:literal: $attribute_field:ident,)*
        $($element:literal: $element_field:ident,)*
    }) => {
        impl Record for $type {
            fn write_record(&self, node: &mut Node) {
                $(self.$attribute_field.write_attribute($attribute, node);)*
                $(self.$element_field.write_element($element, node);)*
            }
            // Some records have only attributes and others only elements.
            #[allow(clippy::match_single_binding)]
            fn read_record(&mut self, node: &Node) -> Result<()> {
                for (name, _text) in &node.attributes {
                    match name.as_str() {
                        $($attribute => self.$attribute_field.read_attribute(_text)?,)*
                        _ => {}
                    }
                }
                for child in &node.children {
                    match child.name.as_str() {
                        $($element => self.$element_field.read_element(child)?,)*
                        _ => {}
                    }
                }
                Ok(())
            }
        }

        impl Element for $type {
            fn write_element(&self, name: &str, parent: &mut Node) {
                let mut node = Node::new(name);
                self.write_record(&mut node);
                parent.children.push(node);
            }
            fn read_element(&mut self, node: &Node) -> Result<()> {
                self.read_record(node)
            }
        }
    };
}

/// Records that are left out when unset.
impl<T: Record + Element + Default> Element for Option<T> {
    fn write_element(&self, name: &str, parent: &mut Node) {
        if let Some(record) = self {
            record.write_element(name, parent);
        }
    }
    fn read_element(&mut self, node: &Node) -> Result<()> {
        *self = None;
        if !node.is_nil() {
            self.insert(T::default()).read_element(node)?;
        }
        Ok(())
    }
}

macro_rules! items {
    ($($type:ty: $name:literal),* $(,)?) => {
        $(impl Item for $type { const NAME: &'static str = $name; })*
    };
}
items!(
    String: "string",
    bool: "boolean",
    EntityId: "EntityID",
    Counter: "Counter",
    AudioParameter: "MEP",
    AreaStats: "AreaStats",
    AreaModeStats: "AreaModeStats",
);

record!(AreaKey { @"ID": id, @"Mode": mode, });
record!(Counter { @"key": key, @"value": value, });
record!(AudioParameter { @"Key": key, @"Value": value, });
record!(AudioTrack { @"Event": event, "Parameters": parameters, });
record!(AudioState { "Music": music, "Ambience": ambience, });
record!(Inventory {
    "Dashes": dashes,
    "DreamDash": dream_dash,
    "Backpack": backpack,
    "NoRefills": no_refills,
});
record!(Assists {
    "GameSpeed": game_speed,
    "Invincible": invincible,
    "DashMode": dash_mode,
    "DashAssist": dash_assist,
    "InfiniteStamina": infinite_stamina,
    "MirrorMode": mirror_mode,
    "ThreeSixtyDashing": three_sixty_dashing,
    "InvisibleMotion": invisible_motion,
    "NoGrabbing": no_grabbing,
    "LowFriction": low_friction,
    "SuperDashing": super_dashing,
    "Hiccups": hiccups,
    "PlayAsBadeline": play_as_badeline,
});
record!(AreaModeStats {
    @"TotalStrawberries": total_strawberries,
    @"Completed": completed,
    @"SingleRunCompleted": single_run_completed,
    @"FullClear": full_clear,
    @"Deaths": deaths,
    @"TimePlayed": time_played,
    @"BestTime": best_time,
    @"BestFullClearTime": best_full_clear_time,
    @"BestDashes": best_dashes,
    @"BestDeaths": best_deaths,
    @"HeartGem": heart_gem,
    "Strawberries": strawberries,
    "Checkpoints": checkpoints,
});
record!(AreaStats { @"ID": id, @"Cassette": cassette, "Modes": modes, });
record!(Session {
    @"Level": level,
    @"Time": time,
    @"StartedFromBeginning": started_from_beginning,
    @"Deaths": deaths,
    @"Dashes": dashes,
    @"DashesAtLevelStart": dashes_at_level_start,
    @"DeathsInCurrentLevel": deaths_in_current_level,
    @"InArea": in_area,
    @"StartCheckpoint": start_checkpoint,
    @"FirstLevel": first_level,
    @"Cassette": cassette,
    @"HeartGem": heart_gem,
    @"Dreaming": dreaming,
    @"ColorGrade": color_grade,
    @"LightingAlphaAdd": lighting_alpha_add,
    @"BloomBaseAdd": bloom_base_add,
    @"DarkRoomAlpha": dark_room_alpha,
    @"CoreMode": core_mode,
    @"GrabbedGolden": grabbed_golden,
    @"HitCheckpoint": hit_checkpoint,
    "Area": area,
    "RespawnPoint": respawn_point,
    "Audio": audio,
    "Inventory": inventory,
    "Flags": flags,
    "LevelFlags": level_flags,
    "Strawberries": strawberries,
    "DoNotLoad": do_not_load,
    "Keys": keys,
    "Counters": counters,
    "SummitGems": summit_gems,
    "OldStats": old_stats,
    "UnlockedCSide": unlocked_c_side,
    "FurthestSeenLevel": furthest_seen_level,
    "BeatBestTime": beat_best_time,
});
record!(SaveData {
    "Version": version,
    "Name": name,
    "Time": time,
    "LastSave": last_save,
    "CheatMode": cheat_mode,
    "AssistMode": assist_mode,
    "VariantMode": variant_mode,
    "Assists": assists,
    "TheoSisterName": theo_sister_name,
    "UnlockedAreas": unlocked_areas,
    "TotalDeaths": total_deaths,
    "TotalStrawberries": total_strawberries,
    "TotalGoldenStrawberries": total_golden_strawberries,
    "TotalJumps": total_jumps,
    "TotalWallJumps": total_wall_jumps,
    "TotalDashes": total_dashes,
    "Flags": flags,
    "Poem": poem,
    "SummitGems": summit_gems,
    "RevealedChapter9": revealed_chapter_9,
    "LastArea": last_area,
    "CurrentSession": current_session,
    "Areas": areas,
});

// ---------------------------------------------------------------------------
// XML text
// ---------------------------------------------------------------------------

/// Real saves nest 8 deep. The limit keeps hostile files from using up the
/// stack when the tree is walked or dropped.
const MAX_DEPTH: usize = 64;

/// An element. Text is only kept apart from children, not in order with them,
/// because the format never mixes the two.
#[derive(Debug, Default)]
struct Node {
    name: String,
    attributes: Vec<(String, String)>,
    children: Vec<Node>,
    text: String,
}

impl Node {
    fn new(name: &str) -> Self {
        Node {
            name: name.to_owned(),
            ..Default::default()
        }
    }

    fn is_nil(&self) -> bool {
        self.attributes
            .iter()
            .any(|(name, value)| name == "xsi:nil" && bool::from_text(value) == Some(true))
    }

    fn print(&self, depth: usize, out: &mut String) {
        let indent = "  ".repeat(depth);
        out.push_str(&indent);
        out.push('<');
        out.push_str(&self.name);
        for (name, value) in &self.attributes {
            out.push(' ');
            out.push_str(name);
            out.push_str("=\"");
            escape(value, true, out);
            out.push('"');
        }
        if self.children.is_empty() && self.text.is_empty() {
            out.push_str(" />");
            return;
        }
        out.push('>');
        escape(&self.text, false, out);
        if !self.children.is_empty() {
            for child in &self.children {
                out.push('\n');
                child.print(depth + 1, out);
            }
            out.push('\n');
            out.push_str(&indent);
        }
        out.push_str("</");
        out.push_str(&self.name);
        out.push('>');
    }
}

fn escape(text: &str, in_attribute: bool, out: &mut String) {
    for c in text.chars() {
        match c {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            '"' if in_attribute => out.push_str("&quot;"),
            '\t' => out.push(c),
            '\n' | '\r' if !in_attribute => out.push(c),
            // XML cannot hold most of these, so reading them back fails, and
            // with it the save, instead of the text silently changing.
            c if c < ' ' => out.push_str(&format!("&#x{:X};", c as u32)),
            c => out.push(c),
        }
    }
}

struct Parser<'a> {
    text: &'a str,
    offset: usize,
}

/// Reads the XML the game writes, plus the comments, CDATA and entities other
/// tools may add. Document types are refused, as the game does.
fn parse_xml(bytes: &[u8]) -> Result<Node> {
    let text = std::str::from_utf8(bytes).map_err(|error| Error::Format {
        offset: error.valid_up_to(),
        message: "text is not UTF-8",
    })?;
    let mut parser = Parser { text, offset: 0 };
    parser.eat("\u{feff}");
    let mut open: Vec<Node> = Vec::new();
    let mut root: Option<Node> = None;

    while parser.offset < text.len() {
        if parser.eat("<?") {
            parser.take_until("?>")?;
        } else if parser.eat("<!--") {
            parser.take_until("-->")?;
        } else if parser.eat("<![CDATA[") {
            let data = parser.take_until("]]>")?;
            match open.last_mut() {
                Some(node) => node.text.push_str(data),
                None => return parser.fail("text outside the root element"),
            }
        } else if parser.eat("<!") {
            return parser.fail("document types are not supported");
        } else if parser.eat("</") {
            let name = parser.name()?;
            parser.skip_space();
            parser.expect(">")?;
            match open.pop() {
                Some(node) if node.name == name => close(node, &mut open, &mut root),
                _ => return parser.fail("mismatched closing tag"),
            }
        } else if parser.eat("<") {
            if root.is_some() {
                return parser.fail("more than one root element");
            }
            if open.len() == MAX_DEPTH {
                return parser.fail("elements nest too deeply");
            }
            let (node, is_closed) = parser.start_tag()?;
            if is_closed {
                close(node, &mut open, &mut root);
            } else {
                open.push(node);
            }
        } else {
            let end = parser.rest().find('<').unwrap_or(parser.rest().len());
            let raw = &parser.rest()[..end];
            match open.last_mut() {
                Some(node) => parser.unescape(raw, false, &mut node.text)?,
                None if raw.trim().is_empty() => {}
                None => return parser.fail("text outside the root element"),
            }
            parser.offset += end;
        }
    }
    match root {
        Some(root) => Ok(root),
        None => parser.fail("file ends early"),
    }
}

/// Attaches a finished element to its parent, or makes it the root.
fn close(mut node: Node, open: &mut [Node], root: &mut Option<Node>) {
    // Blank text is layout, even in a leaf: the game reads `<Name> </Name>` as
    // an empty name.
    if node.text.trim_matches([' ', '\t', '\r', '\n']).is_empty() {
        node.text.clear();
    }
    match open.last_mut() {
        Some(parent) => parent.children.push(node),
        None => *root = Some(node),
    }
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
        match self.rest().find(end) {
            Some(length) => {
                let taken = &self.rest()[..length];
                self.offset += length + end.len();
                Ok(taken)
            }
            None => self.fail("file ends early"),
        }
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
        let mut node = Node::new(self.name()?);
        loop {
            self.skip_space();
            if self.eat("/>") {
                return Ok((node, true));
            }
            if self.eat(">") {
                return Ok((node, false));
            }
            let name = self.name()?;
            self.skip_space();
            self.expect("=")?;
            self.skip_space();
            let quote = if self.eat("\"") {
                "\""
            } else {
                self.expect("'")?;
                "'"
            };
            let raw = self.take_until(quote)?;
            if node.attributes.iter().any(|(existing, _)| existing == name) {
                return self.fail("repeated attribute");
            }
            let mut value = String::new();
            self.unescape(raw, true, &mut value)?;
            node.attributes.push((name.to_owned(), value));
        }
    }

    /// Resolves entities and normalizes line breaks.
    fn unescape(&self, raw: &str, in_attribute: bool, out: &mut String) -> Result<()> {
        if raw.contains(if in_attribute { "<" } else { "]]>" }) {
            return self.fail("character is not allowed here");
        }
        let mut chars = raw.char_indices();
        while let Some((index, c)) = chars.next() {
            match c {
                '&' => {
                    let entity = raw[index + 1..].split_once(';').map(|(name, _)| name);
                    let Some((entity, c)) =
                        entity.and_then(|name| Some((name, resolve_entity(name)?)))
                    else {
                        return self.fail("unknown entity");
                    };
                    out.push(c);
                    // Skip the name and its semicolon.
                    chars.nth(entity.chars().count());
                }
                '\r' if raw[index + 1..].starts_with('\n') => {}
                '\r' if !in_attribute => out.push('\n'),
                '\t' | '\r' | '\n' if in_attribute => out.push(' '),
                c if is_xml_char(c) => out.push(c),
                _ => return self.fail("character is not allowed in XML"),
            }
        }
        Ok(())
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
            char::from_u32(code.ok()?).filter(|&c| is_xml_char(c))
        }
    }
}

fn is_xml_char(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r') || (c >= ' ' && !matches!(c, '\u{fffe}' | '\u{ffff}'))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAMES: TheoSisterNames<'static> = TheoSisterNames {
        usual: "Alex",
        alternate: "Ali",
    };
    const MAP: MapFacts<'static> = MapFacts {
        start_level: "1",
        strawberries: 2,
    };
    const PROLOGUE: AreaKey = AreaKey::new(0, AreaMode::Normal);
    const CITY: AreaKey = AreaKey::new(1, AreaMode::Normal);
    const FRAME: f32 = 1.0 / 60.0;
    const PLAYING: FrameState = FrameState {
        in_credits: false,
        in_cutscene: false,
        player_active: true,
    };

    fn new_save() -> SaveData {
        SaveData::new("Madeline", NAMES)
    }

    fn save_in(area: AreaKey) -> SaveData {
        let mut save = new_save();
        save.begin_session(area, None, MAP).unwrap();
        save
    }

    fn berry(id: i32) -> EntityId {
        EntityId::new("3b", id)
    }

    /// Plays a side for some frames and finishes it.
    fn finish(save: &mut SaveData, area: AreaKey, frames: usize, deaths: i32, golden: bool) {
        save.begin_session(area, None, MAP).unwrap();
        let mut timer = LevelTimer::default();
        for _ in 0..frames {
            save.update_time(&mut timer, FRAME, PLAYING);
        }
        for _ in 0..deaths {
            save.record_death();
        }
        if golden {
            save.grab_golden_strawberry();
        }
        save.complete_area(&mut timer, [], MAP);
    }

    /// A store in its own temporary folder, which goes away with it.
    struct TestStore(SaveStore);

    impl TestStore {
        fn new(name: &str) -> Self {
            let folder = format!("strawberry-save-{}-{name}", std::process::id());
            TestStore(SaveStore::new(std::env::temp_dir().join(folder)))
        }
    }

    impl Drop for TestStore {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0.root);
        }
    }

    /// The expected text came from the game's own serializer, run on the same
    /// save.
    #[test]
    fn writes_the_games_file_format() {
        let mut save = SaveData::new("<A&B \"é\">", NAMES);
        save.begin_session(CITY, None, MAP).unwrap();

        let modes = |indent: &str| {
            let mode = format!(
                "{indent}    <AreaModeStats TotalStrawberries=\"0\" Completed=\"false\" \
                 SingleRunCompleted=\"false\" FullClear=\"false\" Deaths=\"0\" TimePlayed=\"0\" \
                 BestTime=\"0\" BestFullClearTime=\"0\" BestDashes=\"0\" BestDeaths=\"0\" \
                 HeartGem=\"false\">\n\
                 {indent}      <Strawberries />\n\
                 {indent}      <Checkpoints />\n\
                 {indent}    </AreaModeStats>\n"
            );
            format!("{indent}  <Modes>\n{}{indent}  </Modes>\n", mode.repeat(3))
        };
        let head = r#"<?xml version="1.0"?>
<SaveData xmlns:xsd="http://www.w3.org/2001/XMLSchema" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">
  <Name>&lt;A&amp;B "é"&gt;</Name>
  <Time>0</Time>
  <LastSave>0001-01-01T00:00:00</LastSave>
  <CheatMode>false</CheatMode>
  <AssistMode>false</AssistMode>
  <VariantMode>false</VariantMode>
  <Assists>
    <GameSpeed>10</GameSpeed>
    <Invincible>false</Invincible>
    <DashMode>Normal</DashMode>
    <DashAssist>false</DashAssist>
    <InfiniteStamina>false</InfiniteStamina>
    <MirrorMode>false</MirrorMode>
    <ThreeSixtyDashing>false</ThreeSixtyDashing>
    <InvisibleMotion>false</InvisibleMotion>
    <NoGrabbing>false</NoGrabbing>
    <LowFriction>false</LowFriction>
    <SuperDashing>false</SuperDashing>
    <Hiccups>false</Hiccups>
    <PlayAsBadeline>false</PlayAsBadeline>
  </Assists>
  <TheoSisterName>Alex</TheoSisterName>
  <UnlockedAreas>0</UnlockedAreas>
  <TotalDeaths>0</TotalDeaths>
  <TotalStrawberries>0</TotalStrawberries>
  <TotalGoldenStrawberries>0</TotalGoldenStrawberries>
  <TotalJumps>0</TotalJumps>
  <TotalWallJumps>0</TotalWallJumps>
  <TotalDashes>0</TotalDashes>
  <Flags />
  <Poem />
  <RevealedChapter9>false</RevealedChapter9>
  <LastArea ID="1" Mode="Normal" />
  <CurrentSession Level="1" Time="0" StartedFromBeginning="true" Deaths="0" Dashes="0" DashesAtLevelStart="0" DeathsInCurrentLevel="0" InArea="true" FirstLevel="true" Cassette="false" HeartGem="false" Dreaming="false" LightingAlphaAdd="0" BloomBaseAdd="0" DarkRoomAlpha="0.75" CoreMode="None" GrabbedGolden="false" HitCheckpoint="false">
    <Area ID="1" Mode="Normal" />
    <RespawnPoint xsi:nil="true" />
    <Audio>
      <Music Event="event:/music/lvl1/main">
        <Parameters />
      </Music>
      <Ambience Event="event:/env/amb/01_main">
        <Parameters />
      </Ambience>
    </Audio>
    <Inventory>
      <Dashes>1</Dashes>
      <DreamDash>true</DreamDash>
      <Backpack>true</Backpack>
      <NoRefills>false</NoRefills>
    </Inventory>
    <Flags />
    <LevelFlags />
    <Strawberries />
    <DoNotLoad />
    <Keys />
    <Counters />
    <SummitGems>
      <boolean>false</boolean>
      <boolean>false</boolean>
      <boolean>false</boolean>
      <boolean>false</boolean>
      <boolean>false</boolean>
      <boolean>false</boolean>
    </SummitGems>
    <OldStats ID="1" Cassette="false">
"#;
        let mut expected = head.to_owned() + &modes("    ");
        expected += "    </OldStats>\n    <UnlockedCSide>false</UnlockedCSide>\n    \
                     <BeatBestTime>false</BeatBestTime>\n  </CurrentSession>\n  <Areas>\n";
        for id in 0..=MAX_AREA {
            expected += &format!("    <AreaStats ID=\"{id}\" Cassette=\"false\">\n");
            expected += &modes("    ");
            expected += "    </AreaStats>\n";
        }
        expected += "  </Areas>\n</SaveData>";
        assert_eq!(String::from_utf8(save.encode()).unwrap(), expected);
    }

    /// Expected text from the game's runtime.
    #[test]
    fn writes_floats_as_the_game_does() {
        for (value, text) in [
            (0.1, "0.1"),
            (0.75, "0.75"),
            (-0.0, "-0"),
            (1e-5, "1E-05"),
            (0.0001, "0.0001"),
            (0.333_333_34, "0.333333343"),
            (123_456.7, "123456.7"),
            (12_345_678.0, "12345678"),
            (1e7, "1E+07"),
            // Stored as 1223070.125, a tie, which rounds up.
            (1_223_070.1, "1223070.13"),
            (f32::MAX, "3.40282347E+38"),
            (f32::INFINITY, "INF"),
        ] {
            assert_eq!(value.to_text(), text);
            assert_eq!(f32::from_text(text), Some(value));
        }
    }

    #[test]
    fn keeps_a_session_across_the_file() {
        let mut save = save_in(AreaKey::new(7, AreaMode::Normal));
        let mut timer = LevelTimer::default();
        save.transition_to("b-00", (-12.5, 1_223_070.1), &mut timer);
        assert!(save.reach_checkpoint());
        save.collect_strawberry(berry(4), true);
        save.collect_summit_gem(2, berry(9));
        save.collect_heart_gem();
        save.set_flag("MetTheo");
        let session = save.session_mut();
        session.collect_key(EntityId::new("k", -3));
        session.set_flag("a < b & \"c\"\n\t'd'", true);
        session.set_counter("times", -2);
        session.audio.music.set_parameter("Progress", 3.0);
        session.start_checkpoint = Some(" x\n\"y\" ".into());
        session.just_started = true;

        assert_eq!(SaveData::decode(&save.encode()).unwrap(), save);
    }

    #[test]
    fn rejects_unusable_files() {
        let good = String::from_utf8(save_in(CITY).encode()).unwrap();
        assert!(SaveData::decode(good.as_bytes()).is_ok());
        for (from, to) in [
            ("</SaveData>", ""),
            ("SaveData", "Settings"),
            ("<Time>0</Time>", "<Time>soon</Time>"),
            ("<Time>0</Time>", "<Time>0</Tim>"),
            ("<Name>Madeline</Name>", "<Name>&who;</Name>"),
            ("<Name>Madeline</Name>", "<Name>&#1;</Name>"),
            ("<?xml version=\"1.0\"?>", "<!DOCTYPE x>"),
            ("<LastArea ID=\"1\"", "<LastArea ID=\"11\""),
            ("<UnlockedAreas>0<", "<UnlockedAreas>99<"),
            ("      <boolean>false</boolean>\n", ""),
            ("Mode=\"Normal\"", "Mode=\"DSide\""),
        ] {
            assert!(good.contains(from), "{from}");
            let bad = good.replace(from, to);
            assert!(SaveData::decode(bad.as_bytes()).is_err(), "{from} -> {to}");
        }
        for depth in [10, 100_000] {
            let deep = "<a>".repeat(depth) + &"</a>".repeat(depth);
            let text = format!("<SaveData>{deep}</SaveData>");
            assert_eq!(SaveData::decode(text.as_bytes()).is_ok(), depth == 10);
        }
    }

    #[test]
    fn slots_persist_and_recover() {
        let test = TestStore::new("slots");
        let store = &test.0;
        assert!(store.load(Slot::First, NAMES).unwrap().is_none());
        assert!(!store.delete(Slot::First).unwrap());

        let mut save = save_in(CITY);
        store.save(Slot::First, &mut save).unwrap();
        assert_eq!(save.version.as_deref(), Some("1.4.0.0"));
        assert_eq!(store.load(Slot::First, NAMES).unwrap(), Some(save.clone()));
        assert!(store.load(Slot::Second, NAMES).unwrap().is_none());

        // A damaged slot reads as corrupt, and the backup still has the data.
        fs::write(store.path(Slot::First), "<SaveData>").unwrap();
        let error = store.load(Slot::First, NAMES).unwrap_err();
        assert!(matches!(error, Error::Format { .. }));
        assert_eq!(
            store.load_backup(Slot::First, NAMES).unwrap(),
            Some(save.clone())
        );

        // Data that could not be read back never replaces a good slot.
        store.save(Slot::First, &mut save).unwrap();
        let mut unreadable = save.clone();
        unreadable.name = "\u{1}".into();
        assert!(store.save(Slot::First, &mut unreadable).is_err());
        assert_eq!(store.load(Slot::First, NAMES).unwrap(), Some(save));

        assert!(store.delete(Slot::First).unwrap());
        assert!(store.load(Slot::First, NAMES).unwrap().is_none());
    }

    #[test]
    fn autosave_verifies_its_snapshot_before_replacing_the_slot() {
        let test = TestStore::new("autosave");
        let store = &test.0;
        let slot = Slot::First;
        let mut save = save_in(CITY);
        store.save(slot, &mut save).unwrap();
        let original = save.clone();
        save.total_deaths = 1;
        let advance = |save: &mut SaveData, work| store.advance_write(slot, save, work).unwrap();
        let write = advance(&mut save, SlotWrite::Prepare).unwrap();
        save.total_deaths = 2;
        let verify = advance(&mut save, write).unwrap();
        assert_eq!(store.load_backup(slot, NAMES).unwrap().unwrap().total_deaths, 1);
        assert_eq!(store.load(slot, NAMES).unwrap(), Some(original.clone()));
        let publish = advance(&mut save, verify).unwrap();
        assert!(advance(&mut save, publish).is_none());
        assert_eq!(store.load(slot, NAMES).unwrap().unwrap().total_deaths, 1);

        // A different, well-formed file is not the snapshot we just backed up.
        let write = advance(&mut save, SlotWrite::Prepare).unwrap();
        let verify = advance(&mut save, write).unwrap();
        fs::write(store.backup_path(slot), original.encode()).unwrap();
        assert!(store.advance_write(slot, &mut save, verify).is_err());
        assert_eq!(store.load(slot, NAMES).unwrap().unwrap().total_deaths, 1);
    }

    #[test]
    fn debug_slot_has_everything_open() {
        let test = TestStore::new("debug");
        let mut save = save_in(CITY);
        save.collect_strawberry(berry(1), false);
        test.0.save(Slot::Debug, &mut save).unwrap();

        let mut debug = test.0.load(Slot::Debug, NAMES).unwrap().unwrap();
        assert_eq!(debug.current_session, None);
        assert_eq!(debug.unlocked_areas, 10);
        assert_eq!(debug.checkpoints(CITY), ["6", "9b"]);
        assert_eq!(debug.available_modes(1), AreaMode::ALL);
        assert_eq!(debug.available_modes(10), [AreaMode::Normal]);
        // Its berries come back each time the chapter starts.
        debug.begin_session(CITY, None, MAP).unwrap();
        assert_eq!(debug.total_strawberries, 0);
        assert!(!debug.has_strawberry(CITY, &berry(1)));
    }

    #[test]
    fn finishing_chapters_opens_the_next() {
        let mut save = save_in(PROLOGUE);
        assert_eq!(save.resume(), Resume::Session);
        save.give_up();
        assert_eq!(save.resume(), Resume::Prologue);

        finish(&mut save, PROLOGUE, 10, 0, false);
        assert_eq!(save.unlocked_areas, 1);
        assert_eq!(save.total_completions(), 0, "interludes do not count");
        assert!(save.should_advance());
        assert_eq!(save.resume(), Resume::ChapterSelect);
        assert_eq!(save.last_area.id, 1);
        assert_eq!(save.current_session, None);

        // Replaying a finished chapter opens nothing and stays put.
        finish(&mut save, PROLOGUE, 10, 0, false);
        assert!(!save.should_advance());
        assert_eq!(save.unlocked_areas, 1);

        save.assist_mode = true;
        save.unlocked_areas = 9;
        save.assist_unlock();
        assert_eq!((save.unlocked_areas, save.assist_unlockable()), (10, None));
        assert!(!save.owes_farewell_reveal());
    }

    #[test]
    fn keeps_the_best_of_each_record() {
        let mut save = new_save();
        finish(&mut save, CITY, 100, 5, false);
        assert!(!save.session().beat_best_time);
        finish(&mut save, CITY, 50, 9, false);
        assert!(save.session().beat_best_time);
        finish(&mut save, CITY, 80, 2, false);
        assert!(!save.session().beat_best_time);

        let stats = save.mode_stats(CITY);
        assert_eq!(stats.best_time, 50 * 170_000);
        assert_eq!(stats.time_played, 230 * 170_000);
        assert_eq!((stats.best_deaths, stats.deaths), (2, 16));
        assert_eq!((save.total_deaths, save.time), (16, 230 * 170_000));

        finish(&mut save, CITY, 90, 3, true);
        assert_eq!(save.mode_stats(CITY).best_deaths, 0);

        // A run from a checkpoint completes the chapter but sets no records.
        let mut save = new_save();
        save.begin_session(CITY, Some("6"), MAP).unwrap();
        save.complete_area(&mut LevelTimer::default(), [], MAP);
        let stats = save.mode_stats(CITY);
        assert!(stats.completed && !stats.single_run_completed);
    }

    #[test]
    fn full_clear_needs_everything_in_one_run() {
        let mut save = save_in(CITY);
        let mut timer = LevelTimer::default();
        save.update_time(&mut timer, FRAME, PLAYING);
        save.collect_strawberry(berry(1), false);
        save.collect_strawberry(berry(1), false);
        save.collect_cassette((8.0, 8.0));
        save.collect_heart_gem();
        assert!(!save.session().is_full_clear(MAP));
        // The last berry is still following the player at the finish.
        save.complete_area(&mut timer, [(berry(2), false)], MAP);
        let stats = save.mode_stats(CITY);
        assert!(stats.full_clear);
        assert_eq!(stats.best_full_clear_time, 170_000);
        assert_eq!((stats.total_strawberries, save.total_strawberries), (2, 2));
        assert_eq!(save.poem, ["fc"]);
        assert_eq!(save.available_modes(1), [AreaMode::Normal, AreaMode::BSide]);

        // Finishing twice must not record twice.
        let once = save.clone();
        save.complete_area(&mut timer, [(berry(3), false)], MAP);
        assert_eq!(save, once);
    }

    #[test]
    fn sixteen_hearts_open_the_c_sides() {
        let mut save = new_save();
        let mut hearts = 0;
        for id in [1, 2, 3, 4, 5, 6, 7, 9] {
            for mode in [AreaMode::Normal, AreaMode::BSide] {
                assert!(!save.available_modes(1).contains(&AreaMode::CSide));
                save.begin_session(AreaKey::new(id, mode), None, MAP)
                    .unwrap();
                save.collect_heart_gem();
                hearts += 1;
                assert_eq!(save.session().unlocked_c_side, hearts == 16);
            }
        }
        assert!(save.available_modes(1).contains(&AreaMode::CSide));
        assert_eq!(save.completion_percent(), 16);
    }

    #[test]
    fn early_deaths_restart_the_clock() {
        let mut save = save_in(CITY);
        let mut timer = LevelTimer::default();
        save.load_level(&mut timer);
        save.update_time(&mut timer, FRAME, PLAYING);
        save.record_dash();
        save.record_death();
        save.respawn(&mut timer);
        let session = save.session();
        assert_eq!((session.time, session.deaths, session.dashes), (0, 0, 0));
        assert!(!timer.started);
        // The file remembers what the session forgets.
        assert_eq!((save.total_deaths, save.total_dashes), (1, 1));
        assert_eq!(save.time, 170_000);

        // After progress, a death costs only the dashes since the last bank.
        save.update_time(&mut timer, FRAME, PLAYING);
        save.record_dash();
        save.session_mut().set_respawn((16.0, 24.0));
        save.record_dash();
        save.record_death();
        save.respawn(&mut timer);
        let session = save.session();
        assert_eq!((session.time, session.deaths), (170_000, 1));
        assert_eq!(session.dashes, 1);
        assert_eq!(session.respawn_point, Some((16.0, 24.0)));
    }

    #[test]
    fn clocks_run_only_when_they_should() {
        let mut save = save_in(CITY);
        let mut timer = LevelTimer::default();
        let mut tick = |timer: &mut LevelTimer, frame| {
            let before = (save.time, save.session().time);
            save.update_time(timer, FRAME, frame);
            (save.time > before.0, save.session().time > before.1)
        };
        let cutscene = FrameState {
            in_cutscene: true,
            ..PLAYING
        };
        assert_eq!(tick(&mut timer, cutscene), (true, false), "not started");
        assert_eq!(tick(&mut timer, PLAYING), (true, true));
        assert_eq!(tick(&mut timer, cutscene), (true, true), "started");
        timer.completed = true;
        assert_eq!(tick(&mut timer, PLAYING), (true, false));
        timer.stopped = true;
        assert_eq!(tick(&mut timer, PLAYING), (false, false));

        let mut save = save_in(AreaKey::new(8, AreaMode::Normal));
        save.update_time(&mut LevelTimer::default(), FRAME, PLAYING);
        assert_eq!(save.time, 0, "the epilogue is not timed");
    }

    #[test]
    fn formats_times() {
        for (ticks, file, chapter) in [
            (0, "00:00.000", "0:00.000"),
            (619_999_999, "01:01.999", "1:01.999"),
            (36_000_000_000, "1:00:00.000", "1:00:00.000"),
        ] {
            assert_eq!(format_file_time(ticks), file);
            assert_eq!(format_chapter_time(ticks), chapter);
        }
    }

    #[test]
    fn checkpoints_set_up_the_session() {
        let mut save = new_save();
        let reflection = AreaKey::new(6, AreaMode::Normal);
        save.begin_session(reflection, Some("after-00"), MAP)
            .unwrap();
        let session = save.session();
        assert_eq!(session.level, "after-00");
        assert_eq!(session.inventory, Inventory::REFLECTION_END);
        assert_eq!(session.audio.music.parameter("levelup"), 2.0);
        assert!(session.flag("badeline_connection"));
        assert!(!session.started_from_beginning);

        // Dying with a golden berry restarts the run in the berry's room.
        save.begin_session(CITY, None, MAP).unwrap();
        save.record_death();
        save.restart_session(Some("1"), MAP).unwrap();
        assert!(save.session().started_from_beginning);
        assert_eq!(save.session().deaths, 0);
        save.restart_session(Some("4"), MAP).unwrap();
        assert_eq!(save.session().level, "4");
        assert!(!save.session().started_from_beginning);

        let missing = AreaKey::new(0, AreaMode::BSide);
        assert!(save.begin_session(missing, None, MAP).is_err());
    }

    #[test]
    fn loading_repairs_old_records() {
        let mut save = save_in(CITY);
        for level in ["9b", "removed", "6"] {
            save.session_mut().level = level.into();
            assert!(save.reach_checkpoint());
            assert!(!save.reach_checkpoint());
        }
        finish(&mut save, CITY, 10, 0, false);
        save.version = Some("1.2.1.0".into());
        save.unlocked_areas = 0;
        save.initialize(NAMES);
        assert_eq!(save.checkpoints(CITY), ["6", "9b"]);
        assert_eq!(save.unlocked_areas, 2);
        let stats = save.mode_stats(CITY);
        assert!(stats.single_run_completed);
        assert_eq!(stats.best_time, 0);
    }

    #[test]
    fn assist_mode_limits_the_options() {
        let mut save = new_save();
        save.assist_mode = true;
        save.assists.game_speed = 15;
        save.assists.invincible = true;
        save.assists.hiccups = true;
        save.enforce_assist_rules();
        assert_eq!(save.assists.game_speed, 10);
        assert!(save.assists.invincible && !save.assists.hiccups);
        save.assist_mode = false;
        save.enforce_assist_rules();
        assert_eq!(save.assists, Assists::default());
    }
}
