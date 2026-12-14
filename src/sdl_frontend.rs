//! Linux-only SDL2 debug viewport; game mechanics remain in the Rust library.

#[path = "old_site_heart_preview.rs"]
mod old_site_heart_preview;
pub(crate) use old_site_heart_preview::OldSiteHeartPreview;

use std::cell::OnceCell;
use std::{
    collections::{btree_map::Entry, BTreeMap},
    ffi::{c_char, c_int, c_void, CStr, CString},
    path::Path,
    ptr::NonNull,
    thread,
    time::{Duration, Instant},
};

use strawberry_parity::room_run::{BreathView, ClutterColor, LobbyPhase, PhoneKind};
use strawberry_parity::{
    atlas::{Atlas, Sprite, Texture},
    climb::ClimbMotion,
    map::Map,
    movement::Direction,
    room_run::{
        DashButtons, DashInput, GripInput, LifecycleEvent, RoomInput, RoomRun, SideExit,
        TempleBFirstRedDash, TempleBFirstRedPhase, TempleBFirstRedStatus, REFERENCE_DT,
    },
    terrain::RoomTiles,
};

#[path = "sdl_terrain.rs"]
mod terrain_preview;
use terrain_preview::{RoomPicture, TerrainArt};
#[path = "sdl_dialogue.rs"]
mod dialogue_preview;
use dialogue_preview::ridge_first_page;
use dialogue_preview::{DialogueAssets, DialogueKind, DialogueScene, LocalResultsHeading};
pub(super) use ridge_first_page::Content as RidgeFirstContent;

#[path = "farewell_opening_camera.rs"]
mod farewell_opening_camera;
#[path = "sdl_gameplay_pad.rs"]
mod gameplay_pad;
#[path = "sdl_audio.rs"]
mod local_audio;

#[path = "sdl_menu.rs"]
pub(super) mod chapter_menu;

const WIDTH: i32 = 320;
const HEIGHT: i32 = 180;
const INIT_VIDEO: u32 = 0x20;
const WINDOW_CENTERED: i32 = 0x2fff0000;
const WINDOW_RESIZABLE: u32 = 0x20;
const RENDER_SOFTWARE: u32 = 1;
// SDL_PIXELFORMAT_RGBA32 is the byte-order alias, not a native-endian u32 pixel.
#[cfg(target_endian = "little")]
const RGBA32: u32 = 0x1676_2004;
#[cfg(target_endian = "big")]
const RGBA32: u32 = 0x1646_2004;
const BLEND_ALPHA: c_int = 1;
const FLIP_HORIZONTAL: c_int = 1;
const PLAYER_ORIGIN: [i32; 2] = [16, 32];
const EVENT_QUIT: u32 = 0x100;
const EVENT_WINDOW: u32 = 0x200;
const EVENT_KEY_DOWN: u32 = 0x300;
const EVENT_KEY_UP: u32 = 0x301;
const FOCUS_GAINED: u8 = 12;
const FOCUS_LOST: u8 = 13;
const SCAN_R: i32 = 21;
const SCAN_P: i32 = 19;
#[path = "preview_pause_save.rs"]
mod preview_pause_save;
use strawberry_parity::room_run::old_site_registration::{
    Earned as OldSiteEarned, RunSeal as OldSiteRun,
};
const SCAN_X: i32 = 27;
const SCAN_C: i32 = 6;
const SCAN_RETURN: i32 = 40;
const SCAN_ESCAPE: i32 = 41;
const SCAN_SPACE: i32 = 44;
const SCAN_RIGHT: i32 = 79;
const SCAN_LEFT: i32 = 80;
const SCAN_DOWN: i32 = 81;
const SCAN_UP: i32 = 82;
const SCAN_LEFT_SHIFT: i32 = 225;
const SCAN_RIGHT_SHIFT: i32 = 229;
const FRAME: Duration = Duration::from_nanos(16_666_667);
// Native prologue captures accepted the edge at this update and rejected
// the same Up + Right + Dash input one update earlier.
const DASH_PROMPT_TICKS: u16 = 339;

#[repr(C)]
#[derive(Clone, Copy)]
struct Rect {
    x: c_int,
    y: c_int,
    w: c_int,
    h: c_int,
}

// SDL2's event union occupies 56 bytes on Linux with 32/64-bit pointers.
// Only type, the window subtype, and the keyboard scancode are consumed.
#[repr(C)]
union Event {
    kind: u32,
    pad: [u64; 7],
    bytes: [u8; 56],
}

#[link(name = "libSDL2-2.0.so.0", kind = "dylib", modifiers = "+verbatim")]
extern "C" {
    fn SDL_Init(flags: u32) -> c_int;
    fn SDL_Quit();
    fn SDL_GetError() -> *const c_char;
    fn SDL_CreateWindow(
        title: *const c_char,
        x: c_int,
        y: c_int,
        w: c_int,
        h: c_int,
        flags: u32,
    ) -> *mut c_void;
    fn SDL_DestroyWindow(window: *mut c_void);
    fn SDL_GetWindowTitle(window: *mut c_void) -> *const c_char;
    fn SDL_SetWindowTitle(window: *mut c_void, title: *const c_char);
    fn SDL_CreateRenderer(window: *mut c_void, index: c_int, flags: u32) -> *mut c_void;
    fn SDL_DestroyRenderer(renderer: *mut c_void);
    fn SDL_RenderSetLogicalSize(renderer: *mut c_void, w: c_int, h: c_int) -> c_int;
    fn SDL_SetRenderDrawColor(renderer: *mut c_void, r: u8, g: u8, b: u8, a: u8) -> c_int;
    fn SDL_RenderClear(renderer: *mut c_void) -> c_int;
    fn SDL_RenderFillRect(renderer: *mut c_void, rect: *const Rect) -> c_int;
    fn SDL_RenderPresent(renderer: *mut c_void);
    fn SDL_CreateTexture(
        renderer: *mut c_void,
        format: u32,
        access: c_int,
        w: c_int,
        h: c_int,
    ) -> *mut c_void;
    fn SDL_DestroyTexture(texture: *mut c_void);
    fn SDL_UpdateTexture(
        texture: *mut c_void,
        rect: *const Rect,
        pixels: *const c_void,
        pitch: c_int,
    ) -> c_int;
    fn SDL_SetTextureColorMod(texture: *mut c_void, r: u8, g: u8, b: u8) -> c_int;
    fn SDL_SetTextureBlendMode(texture: *mut c_void, mode: c_int) -> c_int;
    fn SDL_RenderCopyEx(
        renderer: *mut c_void,
        texture: *mut c_void,
        src: *const Rect,
        dest: *const Rect,
        angle: f64,
        center: *const c_void,
        flip: c_int,
    ) -> c_int;
    fn SDL_PollEvent(event: *mut Event) -> c_int;
}

fn sdl_error() -> String {
    // SDL returns an owned-by-SDL null-terminated string valid until the next error call.
    let p = unsafe { SDL_GetError() };
    if p.is_null() {
        "SDL error".into()
    } else {
        unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
    }
}

fn check(status: c_int) -> Result<(), String> {
    if status == 0 {
        Ok(())
    } else {
        Err(sdl_error())
    }
}

struct Sdl;
impl Drop for Sdl {
    fn drop(&mut self) {
        unsafe { SDL_Quit() };
    }
}

struct Window(NonNull<c_void>);
impl Drop for Window {
    fn drop(&mut self) {
        unsafe { SDL_DestroyWindow(self.0.as_ptr()) };
    }
}

struct Renderer(NonNull<c_void>);
impl Drop for Renderer {
    fn drop(&mut self) {
        unsafe { SDL_DestroyRenderer(self.0.as_ptr()) };
    }
}

struct FrameTexture<'a> {
    handle: NonNull<c_void>,
    renderer: &'a Renderer,
    sprite: Sprite,
}

impl Drop for FrameTexture<'_> {
    fn drop(&mut self) {
        unsafe { SDL_DestroyTexture(self.handle.as_ptr()) };
    }
}

fn frame_offset(sprite: Sprite, left: bool, [ox, oy]: [i32; 2]) -> [i32; 2] {
    let [x, y] = sprite.draw_offset;
    let x = if left {
        ox - x - i32::from(sprite.rect.width)
    } else {
        x - ox
    };
    [x, y - oy]
}

impl FrameTexture<'_> {
    fn draw_region(&self, src: &Rect, dest: &Rect, (r, g, b): (u8, u8, u8)) -> Result<(), String> {
        check(unsafe { SDL_SetTextureColorMod(self.handle.as_ptr(), r, g, b) })?;
        check(unsafe {
            SDL_RenderCopyEx(
                self.renderer.0.as_ptr(),
                self.handle.as_ptr(),
                src,
                dest,
                0.0,
                std::ptr::null(),
                0,
            )
        })
    }

    fn draw_scaled(&self, dest: &Rect, flip: bool) -> Result<(), String> {
        check(unsafe {
            SDL_RenderCopyEx(
                self.renderer.0.as_ptr(),
                self.handle.as_ptr(),
                std::ptr::null(),
                dest,
                0.0,
                std::ptr::null(),
                if flip { FLIP_HORIZONTAL } else { 0 },
            )
        })
    }

    fn draw(&self, x: i32, y: i32, left: bool) -> Result<(), String> {
        self.draw_at(x, y, left, PLAYER_ORIGIN)
    }

    fn draw_at(&self, x: i32, y: i32, left: bool, origin: [i32; 2]) -> Result<(), String> {
        let [dx, dy] = frame_offset(self.sprite, left, origin);
        let dest = Rect {
            x: x.saturating_add(dx),
            y: y.saturating_add(dy),
            w: i32::from(self.sprite.rect.width),
            h: i32::from(self.sprite.rect.height),
        };
        check(unsafe {
            SDL_RenderCopyEx(
                self.renderer.0.as_ptr(),
                self.handle.as_ptr(),
                std::ptr::null(),
                &dest,
                0.0,
                std::ptr::null(),
                if left { FLIP_HORIZONTAL } else { 0 },
            )
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pose {
    Idle,
    Run,
    Rise,
    Fall,
}

impl Pose {
    fn frame(self, ticks: u32) -> usize {
        match self {
            Self::Idle => (ticks / 6 % 9) as usize,
            Self::Run => 9 + (ticks / 3 % 12) as usize,
            Self::Rise => 21 + (ticks / 6 % 2) as usize,
            Self::Fall => 23 + (ticks / 6).min(1) as usize,
        }
    }
}

struct Animation {
    pose: Pose,
    left: bool,
    ticks: u32,
}

impl Default for Animation {
    fn default() -> Self {
        Self {
            pose: Pose::Idle,
            left: false,
            ticks: 0,
        }
    }
}

impl Animation {
    fn at_entry(room: &RoomRun) -> Self {
        Self {
            left: room.mirror_entrance_facing() == Some(Direction::Left),
            ..Self::default()
        }
    }

    fn update(&mut self, direction: Direction, grounded: bool, vx: f32, vy: f32) {
        match direction {
            Direction::Left => self.left = true,
            Direction::Right => self.left = false,
            Direction::Neutral => {}
        }
        let pose = if !grounded {
            if vy < 0.0 {
                Pose::Rise
            } else {
                Pose::Fall
            }
        } else if vx.abs() > 0.0 {
            Pose::Run
        } else {
            Pose::Idle
        };
        self.ticks = if pose != self.pose {
            0
        } else {
            let next = self.ticks + 1;
            match pose {
                Pose::Idle => next % 54,
                Pose::Run => next % 36,
                Pose::Rise => next % 12,
                Pose::Fall => next.min(6),
            }
        };
        self.pose = pose;
    }
}

struct GameplayAssets<'a> {
    dir: &'a Path,
    atlas: Atlas,
    pages: BTreeMap<usize, Texture>,
}

impl<'a> GameplayAssets<'a> {
    fn open(dir: &'a Path) -> Result<Self, String> {
        Self::open_named(dir, "Gameplay")
    }

    fn open_named(dir: &'a Path, name: &str) -> Result<Self, String> {
        let meta = super::read_limit(
            &dir.join(format!("{name}.meta")),
            4 * 1024 * 1024,
            "atlas metadata",
        )?;
        let atlas = Atlas::decode(&meta).map_err(|e| e.to_string())?;
        Ok(Self {
            dir,
            atlas,
            pages: BTreeMap::new(),
        })
    }

    fn upload<'r>(
        &mut self,
        renderer: &'r Renderer,
        key: &str,
        valid: impl FnOnce(Sprite) -> bool,
    ) -> Result<FrameTexture<'r>, String> {
        let sprite = *self
            .atlas
            .sprites
            .get(key)
            .ok_or_else(|| format!("missing atlas texture: {key}"))?;
        if !valid(sprite) {
            return Err(format!("invalid atlas texture dimensions: {key}"));
        }
        if !self.pages.contains_key(&sprite.page) && self.pages.len() >= 4 {
            return Err("textures span too many gameplay pages".into());
        }
        let page = match self.pages.entry(sprite.page) {
            Entry::Occupied(e) => e.into_mut(),
            Entry::Vacant(e) => {
                let stem = &self.atlas.page_stems[sprite.page];
                let data = super::read_limit(
                    &self.dir.join(format!("{stem}.data")),
                    80 * 1024 * 1024,
                    "gameplay atlas page",
                )?;
                e.insert(Texture::decode(&data).map_err(|e| e.to_string())?)
            }
        };
        let rgba: Vec<_> = page
            .region(sprite.rect)
            .ok_or_else(|| format!("texture outside atlas: {key}"))?
            .flatten()
            .copied()
            .collect();
        renderer.upload(sprite, &rgba)
    }
}

struct PlayerFrames<'a> {
    normal: Vec<FrameTexture<'a>>,
    phone_duck: Option<FrameTexture<'a>>,
}

impl<'a> PlayerFrames<'a> {
    fn load(
        renderer: &'a Renderer,
        assets: &mut GameplayAssets<'_>,
        mirror_temple: bool,
    ) -> Result<Self, String> {
        let mut frames = Vec::new();
        for (prefix, count) in [("idle", 9), ("runFast", 12), ("jumpSlow", 4)] {
            for index in 0..count {
                let key = format!("characters/player/{prefix}{index:02}");
                frames.push(assets.upload(renderer, &key, |sprite| {
                    sprite.untrimmed_size == [32, 32]
                        && sprite.rect.width <= 32
                        && sprite.rect.height <= 32
                })?);
            }
        }
        let phone_duck = mirror_temple
            .then(|| {
                assets.upload(renderer, "characters/player/duck", |sprite| {
                    sprite.untrimmed_size == [32, 32]
                        && sprite.rect.width <= 32
                        && sprite.rect.height <= 32
                })
            })
            .transpose()?;
        Ok(Self {
            normal: frames,
            phone_duck,
        })
    }

    fn draw(&self, animation: &Animation, x: i32, y: i32, phone_duck: bool) -> Result<(), String> {
        let normal = &self.normal[animation.pose.frame(animation.ticks)];
        let frame = if phone_duck {
            self.phone_duck.as_ref().unwrap_or(normal)
        } else {
            normal
        };
        frame.draw(x, y, animation.left)
    }
}

struct CampfireFrames<'a> {
    fire: Vec<FrameTexture<'a>>,
    bird_fall: Vec<FrameTexture<'a>>,
    bird_croak: Vec<FrameTexture<'a>>,
    bird_sleep: Vec<FrameTexture<'a>>,
    player_sleep: Vec<FrameTexture<'a>>,
    player_duck: FrameTexture<'a>,
}

impl<'a> CampfireFrames<'a> {
    fn load(renderer: &'a Renderer, assets: &mut GameplayAssets<'_>) -> Result<Self, String> {
        let mut frames = |prefix: &str, range: std::ops::Range<usize>| {
            range
                .map(|index| {
                    assets.upload(renderer, &format!("{prefix}{index:02}"), |sprite| {
                        sprite
                            .untrimmed_size
                            .iter()
                            .all(|&size| (1..=96).contains(&size))
                    })
                })
                .collect::<Result<Vec<_>, _>>()
        };
        Ok(Self {
            fire: frames("objects/campfire/fire", 0..16)?,
            bird_fall: frames("characters/bird/crow", 42..45)?,
            bird_croak: frames("characters/bird/crow", 0..14)?,
            bird_sleep: frames("characters/bird/crow", 45..49)?,
            player_sleep: frames("characters/player/sleep", 0..24)?,
            player_duck: assets.upload(renderer, "characters/player/duck", |sprite| {
                sprite.untrimmed_size == [32, 32]
            })?,
        })
    }

    fn fire(&self, x: i32, y: i32, age: Option<u16>) -> Result<(), String> {
        let index = match age {
            None => 0,
            Some(age) if age < 42 => usize::from(age) / 6,
            Some(age) => 7 + (usize::from(age) - 42) * 5 / 27 % 9,
        };
        let frame = &self.fire[index];
        let [w, h] = frame.sprite.untrimmed_size.map(i32::from);
        frame.draw_at(x, y, false, [w / 2, h])
    }

    fn bird(&self, x: i32, y: i32, age: u16) -> Result<(), String> {
        let frame = match age {
            0..=119 => &self.bird_fall[(usize::from(age) * 5 / 21) % 3],
            120..=150 => &self.bird_croak[0],
            151..=215 => &self.bird_croak[((usize::from(age) - 151) * 5 / 24).min(13)],
            _ => &self.bird_sleep[((usize::from(age) - 216) / 9).min(3)],
        };
        frame.draw_at(x, y, true, [16, 24])
    }

    fn player(
        &self,
        x: i32,
        y: i32,
        left: bool,
        pose: strawberry_parity::room_run::CityCampfirePose,
    ) -> Result<(), String> {
        use strawberry_parity::room_run::CityCampfirePose;
        let frame = match pose {
            CityCampfirePose::Duck => &self.player_duck,
            CityCampfirePose::Sleep(ticks) => {
                let frame = usize::from(ticks) / 6;
                let index = if frame <= 10 {
                    frame
                } else {
                    frame.saturating_sub(5).clamp(10, 23)
                };
                &self.player_sleep[index]
            }
        };
        frame.draw(x, y, left)
    }
}

struct MirrorFrames<'a> {
    glass: FrameTexture<'a>,
    broken: FrameTexture<'a>,
    frame: FrameTexture<'a>,
}

impl<'a> MirrorFrames<'a> {
    fn load(renderer: &'a Renderer, assets: &mut GameplayAssets<'_>) -> Result<Self, String> {
        let fit = |s: Sprite| s.untrimmed_size.iter().all(|&d| (1..=128).contains(&d));
        Ok(Self {
            glass: assets.upload(renderer, "objects/mirror/glassbg", fit)?,
            broken: assets.upload(renderer, "objects/mirror/glassbreak09", fit)?,
            frame: assets.upload(renderer, "objects/mirror/frame", fit)?,
        })
    }

    fn draw(&self, x: i32, y: i32, broken: bool) -> Result<(), String> {
        if broken { &self.broken } else { &self.glass }.draw(x, y, false)?;
        self.frame.draw(x, y, false)
    }
}

#[derive(Default)]
struct StageFrames<'a> {
    campfire: Option<CampfireFrames<'a>>,
    wake: Option<Vec<FrameTexture<'a>>>,
    mirror: Option<MirrorFrames<'a>>,
    badeline: Option<[FrameTexture<'a>; 2]>,
    payphone: Option<[FrameTexture<'a>; 2]>,
    resort_locks: Option<[FrameTexture<'a>; 2]>,
    resort_dust: Option<FrameTexture<'a>>,
    resort_lobby: Option<[FrameTexture<'a>; 2]>,
    rooftop_boss: Option<FrameTexture<'a>>,
    farewell: Option<[FrameTexture<'a>; 3]>,
}

impl<'a> StageFrames<'a> {
    fn load(
        renderer: &'a Renderer,
        assets: &mut GameplayAssets<'_>,
        campfire: bool,
        waking: bool,
        dream_scene: bool,
        old_site_story: bool,
        scene: Option<&SceneContent<'_>>,
    ) -> Result<Self, String> {
        let resort = matches!(scene, Some(SceneContent::Resort(_)));
        let temple = matches!(scene, Some(SceneContent::MirrorTemple(_)));
        let badeline = if old_site_story {
            let fit = |s: Sprite| s.untrimmed_size.iter().all(|&d| (1..=128).contains(&d));
            Some([
                assets.upload(renderer, "characters/badeline/idle00", fit)?,
                assets.upload(renderer, "characters/badeline/laugh00", fit)?,
            ])
        } else {
            None
        };
        let mirror = dream_scene
            .then(|| MirrorFrames::load(renderer, assets))
            .transpose()?;
        let campfire = campfire
            .then(|| CampfireFrames::load(renderer, assets))
            .transpose()?;
        let wake = waking
            .then(|| {
                (0..15)
                    .map(|i| {
                        assets.upload(
                            renderer,
                            &format!("characters/player/wakeUp/{i:02}"),
                            |sprite| {
                                sprite
                                    .untrimmed_size
                                    .iter()
                                    .all(|&d| (1..=128).contains(&d))
                            },
                        )
                    })
                    .collect::<Result<Vec<_>, _>>()
            })
            .transpose()?;
        let payphone = if old_site_story {
            let fit = |s: Sprite| s.untrimmed_size.iter().all(|&d| (1..=256).contains(&d));
            Some([
                assets.upload(renderer, "cutscenes/payphone/phone00", fit)?,
                assets.upload(renderer, "cutscenes/payphone/phone11", fit)?,
            ])
        } else {
            None
        };
        let resort_locks = if resort || temple {
            let fit = |s: Sprite| s.untrimmed_size.iter().all(|&d| (1..=128).contains(&d));
            Some([
                assets.upload(
                    renderer,
                    if temple {
                        "objects/door/lockdoorTempleA00"
                    } else {
                        "objects/door/lockdoor00"
                    },
                    fit,
                )?,
                assets.upload(renderer, "collectables/key/idle00", fit)?,
            ])
        } else {
            None
        };
        let resort_dust = resort
            .then(|| {
                assets.upload(renderer, "danger/dustcreature/base00", |s: Sprite| {
                    s.untrimmed_size.iter().all(|&d| (1..=128).contains(&d))
                })
            })
            .transpose()?;
        let resort_lobby = if resort {
            let fit = |s: Sprite| s.untrimmed_size.iter().all(|&d| (1..=128).contains(&d));
            Some([
                assets.upload(renderer, "characters/oshiro/oshiro31", fit)?,
                assets.upload(renderer, "objects/door/ghost_door00", fit)?,
            ])
        } else {
            None
        };
        let rooftop_boss = resort
            .then(|| {
                assets.upload(renderer, "characters/oshiro/boss00", |s: Sprite| {
                    s.untrimmed_size.iter().all(|&d| (1..=192).contains(&d))
                })
            })
            .transpose()?;
        Ok(Self {
            campfire,
            wake,
            mirror,
            badeline,
            payphone,
            resort_locks,
            resort_dust,
            resort_lobby,
            rooftop_boss,
            farewell: if matches!(scene, Some(SceneContent::Farewell(_))) {
                let fit = |s: Sprite| s.untrimmed_size.iter().all(|&d| (1..=256).contains(&d));
                Some([
                    assets.upload(renderer, "decals/10-farewell/grave", fit)?,
                    assets.upload(renderer, "objects/badelineboost/idle00", fit)?,
                    assets.upload(renderer, "objects/clouds/cloud00", fit)?,
                ])
            } else {
                None
            },
        })
    }
}

use strawberry_parity::tileset::ResultsChapter;

enum ResultLayer<'a> {
    Art {
        frame: FrameTexture<'a>,
        position: [f32; 2],
        scroll: [f32; 2],
        scale: f32,
    },
    Heading([f32; 2]),
}

struct ChapterResults<'a> {
    start: [f32; 2],
    center: [f32; 2],
    offset: [f32; 2],
    layers: Vec<ResultLayer<'a>>,
}

impl<'a> ChapterResults<'a> {
    const WIPE_TICKS: u16 = 108;

    fn load(
        renderer: &'a Renderer,
        content: &Path,
        chapter: ResultsChapter,
    ) -> Result<Self, String> {
        use strawberry_parity::tileset::{decode_chapter_results, ChapterResultLayer};
        let key = chapter.asset_key();
        let graphics = content.join("Graphics");
        let text = crate::read_limit(
            &graphics.join("CompleteScreens.xml"),
            1024 * 1024,
            "chapter completion layout",
        )?;
        let layout = decode_chapter_results(&text, chapter).map_err(|e| e.to_string())?;
        let atlas = graphics.join("Atlases");
        let assets = GameplayAssets::open_named(&atlas, key)?;
        if assets.atlas.page_stems != [key] {
            return Err("unsupported chapter results atlas layout".into());
        }
        let mut layers = Vec::new();
        for layer in layout.layers {
            layers.push(match layer {
                ChapterResultLayer::Art {
                    image,
                    position,
                    scroll,
                    scale,
                } => {
                    let sprite = *assets
                        .atlas
                        .sprites
                        .get(image)
                        .ok_or_else(|| format!("missing chapter results sprite: {image}"))?;
                    let bytes = crate::read_limit(
                        &atlas.join(key).join(format!("{image}.data")),
                        16 * 1024 * 1024,
                        "chapter results layer",
                    )?;
                    let texture = Texture::decode(&bytes).map_err(|e| e.to_string())?;
                    if sprite.rect.x != 0
                        || sprite.rect.y != 0
                        || texture.width != u32::from(sprite.rect.width)
                        || texture.height != u32::from(sprite.rect.height)
                    {
                        return Err("unsupported separately stored chapter results layer".into());
                    }
                    ResultLayer::Art {
                        frame: renderer.upload(sprite, &texture.pixels)?,
                        position,
                        scroll,
                        scale,
                    }
                }
                ChapterResultLayer::Heading { scroll } => ResultLayer::Heading(scroll),
            });
        }
        Ok(Self {
            start: layout.start,
            center: layout.center,
            offset: layout.offset,
            layers,
        })
    }

    fn draw(
        &self,
        renderer: &Renderer,
        age: u16,
        heading: impl Fn(f32, f32, u16) -> Result<(), String>,
    ) -> Result<(), String> {
        renderer.color((0, 0, 0))?;
        renderer.fill(0, 0, WIDTH, HEIGHT)?;
        let phase = f32::from(age.min(60)) / 60.0;
        let t = (phase * std::f32::consts::FRAC_PI_2).sin();
        let scroll: [f32; 2] =
            std::array::from_fn(|i| self.start[i] + (self.center[i] - self.start[i]) * t);
        for layer in &self.layers {
            match layer {
                ResultLayer::Art {
                    frame,
                    position,
                    scroll: factor,
                    scale,
                } => {
                    let p: [f32; 2] = std::array::from_fn(|i| {
                        (position[i] - scroll[i] * factor[i]).floor()
                            + frame.sprite.draw_offset[i] as f32 * scale
                    });
                    let size = [frame.sprite.rect.width, frame.sprite.rect.height]
                        .map(|n| f32::from(n) * scale);
                    let [x, y] = p.map(|x| (x / 6.0).round() as i32);
                    let [r, b] = std::array::from_fn(|i| ((p[i] + size[i]) / 6.0).round() as i32);
                    frame.draw_scaled(
                        &Rect {
                            x,
                            y,
                            w: r - x,
                            h: b - y,
                        },
                        false,
                    )?;
                }
                ResultLayer::Heading(factor) if age >= 42 => {
                    let drift = self.center[1] - scroll[1];
                    heading(
                        960.0 + self.offset[0],
                        120.0 + self.offset[1] + drift * factor[1],
                        age - 42,
                    )?;
                }
                ResultLayer::Heading(_) => {}
            }
        }
        Ok(())
    }
}

const RESORT_RAIN_TICKS: u16 = 252;

fn chapter_results_visible(
    city_age: Option<u16>,
    resort_age: Option<u16>,
    ridge_age: Option<u16>,
) -> bool {
    city_age.is_some_and(|age| age >= ChapterResults::WIPE_TICKS)
        || resort_age.is_some_and(|age| age >= RESORT_RAIN_TICKS)
        || ridge_age.is_some_and(|age| age >= ChapterResults::WIPE_TICKS)
}

fn resort_rain_light(age: u16) -> f32 {
    let in_fraction = f32::from(age.min(24)) / 24.0;
    let out_fraction = f32::from(RESORT_RAIN_TICKS.saturating_sub(age).min(42)) / 42.0;
    in_fraction.min(out_fraction)
}

fn resort_rain_drop(index: u16, age: u16) -> [i32; 4] {
    let i = i32::from(index);
    let len = 4 + (i * 11) % 18;
    let speed = 3 + (i * 13) % 5;
    let phase = (i * 109 + i * i * 19) % (HEIGHT + 24);
    let y = (phase + i32::from(age) * speed) % (HEIGHT + 24) - 24;
    let x = (i * 97 + i * i * 17) % WIDTH;
    [x, y, len, speed]
}

fn spotlight_radius(age: u16, duration: u16) -> f32 {
    let open = 1.0 - f32::from(age.min(duration)) / f32::from(duration);
    if open >= 0.8 {
        48.0 + (open - 0.8) * (320.0 - 48.0) / 0.2
    } else if open >= 0.2 {
        48.0
    } else {
        let v = open / 0.2;
        let eased = if v < 0.5 {
            4.0 * v * v * v
        } else {
            1.0 - 4.0 * (1.0 - v).powi(3)
        };
        48.0 * eased
    }
}

impl Renderer {
    fn color(&self, (r, g, b): (u8, u8, u8)) -> Result<(), String> {
        check(unsafe { SDL_SetRenderDrawColor(self.0.as_ptr(), r, g, b, 255) })
    }

    fn fill(&self, x: i32, y: i32, w: i32, h: i32) -> Result<(), String> {
        let rect = Rect { x, y, w, h };
        check(unsafe { SDL_RenderFillRect(self.0.as_ptr(), &rect) })
    }

    fn draw_old_site_target(
        &self,
        bounds: [i32; 4],
        [origin_x, origin_y]: [i64; 2],
    ) -> Result<(), String> {
        let [l, t, r, b] = bounds.map(i64::from);
        let put = |x: i64, y: i64, w: i64, h: i64| {
            let left = (x - origin_x).max(0);
            let top = (y - origin_y).max(0);
            let right = (x + w - origin_x).min(i64::from(WIDTH));
            let bottom = (y + h - origin_y).min(i64::from(HEIGHT));
            if left < right && top < bottom {
                self.fill(
                    left as i32,
                    top as i32,
                    (right - left) as i32,
                    (bottom - top) as i32,
                )?;
            }
            Ok::<(), String>(())
        };
        self.color((237, 172, 226))?;
        for x in [l, r - 5] {
            for y in [t, b - 1] {
                put(x, y, 5, 1)?;
            }
        }
        for x in [l, r - 1] {
            for y in [t + 1, b - 5] {
                put(x, y, 1, 4)?;
            }
        }
        Ok(())
    }

    fn draw_old_site_earned(&self) -> Result<(), String> {
        let x = WIDTH / 2 - 9;
        self.color((31, 41, 57))?;
        self.fill(x, 6, 18, 12)?;
        self.color((105, 223, 186))?;
        for (dx, dy) in [
            (0, 2),
            (1, 3),
            (2, 4),
            (3, 5),
            (4, 4),
            (5, 3),
            (6, 2),
            (7, 1),
            (8, 0),
        ] {
            self.fill(x + 4 + dx, 9 + dy, 1, 2)?;
        }
        Ok(())
    }

    fn draw_gondola_breath(&self, view: BreathView) -> Result<(), String> {
        let middle = WIDTH / 2;
        let y = |offset: f32| HEIGHT / 2 - 7 + (offset * 0.145).round() as i32;
        let top = y(view.target_center - view.target_half_height).clamp(17, 148);
        let bottom = y(view.target_center + view.target_half_height).clamp(top, 148);
        let feather = y(view.feather).clamp(20, 145);

        self.color((19, 27, 45))?;
        self.fill(middle - 39, 12, 78, 156)?;
        self.color((45, 59, 81))?;
        self.fill(middle - 25, 16, 50, 133)?;
        self.fill(middle - 33, 155, 66, 5)?;
        self.color((57, 118, 122))?;
        self.fill(middle - 25, top, 50, bottom - top + 1)?;
        self.color((118, 209, 195))?;
        self.fill(middle - 25, top, 50, 1)?;
        self.fill(middle - 25, bottom, 50, 1)?;
        let progress = (66.0 * view.progress).round() as i32;
        if progress > 0 {
            self.fill(middle - 33, 155, progress, 5)?;
        }

        // Own geometric marker for the preview; no art or text assets required.
        self.color((245, 215, 136))?;
        self.fill(middle - 8, feather - 3, 14, 2)?;
        self.fill(middle - 5, feather - 1, 13, 2)?;
        self.fill(middle - 1, feather + 1, 8, 2)?;
        self.color((255, 246, 211))?;
        self.fill(middle - 7, feather - 1, 10, 1)
    }

    fn draw_resort_rain(&self, age: u16) -> Result<(), String> {
        let light = resort_rain_light(age);
        let shade = |r: f32, g: f32, b: f32| {
            (
                (r * light).round() as u8,
                (g * light).round() as u8,
                (b * light).round() as u8,
            )
        };
        // A low-resolution color field behind falling streaks. Both are sampled
        // from the scene clock so resets reproduce the same opening.
        for y in (0..HEIGHT).step_by(6) {
            let fy = y as f32 / HEIGHT as f32;
            for x in (0..WIDTH).step_by(16) {
                let fx = x as f32 / WIDTH as f32;
                self.color(shade(
                    13.0 + 29.0 * fx * (1.0 - fy),
                    18.0 + 17.0 * fy * (1.0 - fx),
                    36.0 + 11.0 * fx,
                ))?;
                self.fill(x, y, 16.min(WIDTH - x), 6.min(HEIGHT - y))?;
            }
        }
        for i in 0..64 {
            let [x, y, len, speed] = resort_rain_drop(i, age);
            let top = y.clamp(0, HEIGHT);
            let bottom = (y + len).clamp(0, HEIGHT);
            if top < bottom {
                let value = 49.0 + 13.0 * speed as f32;
                self.color(shade(value * 0.79, value * 0.92, value))?;
                self.fill(x, top, 1, bottom - top)?;
            }
        }
        Ok(())
    }

    fn draw_results_spotlight(&self, room: &RoomRun, age: u16) -> Result<(), String> {
        let x = room
            .actor
            .horizontal
            .position()
            .saturating_sub(room.bounds.left);
        let y = room
            .actor
            .vertical
            .axis
            .position()
            .saturating_sub(room.bounds.top);
        let camera_x = x
            .saturating_sub(WIDTH / 2)
            .clamp(0, (room.bounds.right - room.bounds.left - WIDTH).max(0));
        let camera_y = y
            .saturating_sub(HEIGHT / 2)
            .clamp(0, (room.bounds.bottom - room.bounds.top - HEIGHT).max(0));
        let center_x = (x - camera_x) as f32;
        let center_y = (y - camera_y - 8) as f32;
        self.draw_spotlight_at(
            [center_x, center_y],
            spotlight_radius(age, ChapterResults::WIPE_TICKS),
        )
    }

    fn draw_spotlight_at(&self, [center_x, center_y]: [f32; 2], radius: f32) -> Result<(), String> {
        self.color((0, 0, 0))?;
        for row in 0..HEIGHT {
            let square = radius * radius - (row as f32 + 0.5 - center_y).powi(2);
            if square <= 0.0 {
                self.fill(0, row, WIDTH, 1)?;
            } else {
                let edge = square.sqrt();
                let left = ((center_x - edge).ceil() as i32).clamp(0, WIDTH);
                let right = ((center_x + edge).floor() as i32).clamp(0, WIDTH);
                if left > 0 {
                    self.fill(0, row, left, 1)?;
                }
                if right < WIDTH {
                    self.fill(right, row, WIDTH - right, 1)?;
                }
            }
        }
        Ok(())
    }

    fn upload(&self, sprite: Sprite, pixels: &[[u8; 4]]) -> Result<FrameTexture<'_>, String> {
        let w = i32::from(sprite.rect.width);
        let h = i32::from(sprite.rect.height);
        if pixels.len() != w as usize * h as usize {
            return Err("pixel buffer does not match texture bounds".into());
        }
        let handle = NonNull::new(unsafe { SDL_CreateTexture(self.0.as_ptr(), RGBA32, 0, w, h) })
            .ok_or_else(sdl_error)?;
        let frame = FrameTexture {
            handle,
            renderer: self,
            sprite,
        };
        check(unsafe {
            SDL_UpdateTexture(
                handle.as_ptr(),
                std::ptr::null(),
                pixels.as_ptr().cast(),
                w * 4,
            )
        })?;
        check(unsafe { SDL_SetTextureBlendMode(handle.as_ptr(), BLEND_ALPHA) })?;
        Ok(frame)
    }

    fn follow_camera(room: &RoomRun) -> [i32; 2] {
        let x = room
            .actor
            .horizontal
            .position()
            .saturating_sub(room.bounds.left);
        let y = room
            .actor
            .vertical
            .axis
            .position()
            .saturating_sub(room.bounds.top);
        let seeker = room.temple_void_seeker_center();
        let [camera_focus_x, camera_focus_y] = seeker.map_or([x, y], |[sx, sy]| {
            [
                sx.saturating_sub(room.bounds.left),
                sy.saturating_sub(room.bounds.top),
            ]
        });
        let room_w = room.bounds.right - room.bounds.left;
        let room_h = room.bounds.bottom - room.bounds.top;
        let camera_x = room.rooftop_camera_left().map_or_else(
            || {
                camera_focus_x
                    .saturating_sub(WIDTH / 2)
                    .clamp(0, (room_w - WIDTH).max(0))
            },
            |left| left.saturating_sub(room.bounds.left),
        );
        let camera_y = camera_focus_y
            .saturating_sub(HEIGHT / 2)
            .clamp(0, (room_h - HEIGHT).max(0));
        [camera_x, camera_y]
    }

    fn draw(
        &self,
        room: &RoomRun,
        terrain: Option<&RoomPicture<'_>>,
        frames: Option<&PlayerFrames<'_>>,
        stage: &StageFrames<'_>,
        animation: &Animation,
        view: (bool, Option<i32>),
    ) -> Result<(), String> {
        let (player_visible, opening_y) = view;
        let x = room
            .actor
            .horizontal
            .position()
            .saturating_sub(room.bounds.left);
        let y = room
            .actor
            .vertical
            .axis
            .position()
            .saturating_sub(room.bounds.top);
        let seeker = room.temple_void_seeker_center();
        let [camera_x, follow_y] = room
            .ridge_viewport_camera()
            .unwrap_or_else(|| Self::follow_camera(room));
        let camera_y = opening_y.unwrap_or(follow_y);
        self.color((21, 25, 38))?;
        check(unsafe { SDL_RenderClear(self.0.as_ptr()) })?;
        if let Some(terrain) = terrain {
            terrain.draw(camera_x, camera_y)?;
        } else {
            self.color((91, 111, 148))?;
            for ty in camera_y / 8..=(camera_y + HEIGHT) / 8 {
                for tx in camera_x / 8..=(camera_x + WIDTH) / 8 {
                    if room.collision.terrain.tile_is_solid(tx, ty) {
                        self.fill(tx * 8 - camera_x, ty * 8 - camera_y, 8, 8)?;
                    }
                }
            }
        }
        self.color((235, 202, 105))?;
        for (left, right, top) in room.collision.one_way_spans() {
            if left < camera_x + WIDTH
                && right > camera_x
                && top >= camera_y - 5
                && top < camera_y + HEIGHT
            {
                if let Some([_, _, cloud]) = &stage.farewell {
                    if room.farewell_inlet_clouds() {
                        let [w, h] = cloud.sprite.untrimmed_size.map(i32::from);
                        cloud.draw_at(
                            left + (right - left) / 2 - camera_x,
                            top - camera_y,
                            false,
                            [w / 2, h / 2],
                        )?;
                        continue;
                    }
                }
                let left = left.max(camera_x);
                let right = right.min(camera_x + WIDTH);
                self.fill(left - camera_x, top - camera_y, right - left, 5)?;
            }
        }
        let origin_x = i64::from(room.bounds.left) + i64::from(camera_x);
        let origin_y = i64::from(room.bounds.top) + i64::from(camera_y);
        let strips = room
            .dormant_dream_rectangles()
            .map(|r| (r, (73, 79, 105)))
            .chain(room.spike_rectangles().map(|r| (r, (244, 98, 91))))
            .chain(
                room.resort_c_dust_markers()
                    .filter(|_| stage.resort_dust.is_none())
                    .map(|r| (r, (222, 129, 158))),
            )
            .chain(room.resort_tendril_markers().map(|(r, stage)| {
                let color = match stage {
                    0 => (63, 49, 65),
                    1 => (131, 80, 107),
                    2 => (191, 110, 142),
                    _ => (244, 98, 91),
                };
                (r, color)
            }))
            .chain(room.spring_rectangles().map(|r| (r, (90, 225, 133))))
            .chain(room.ridge_gate_rectangles().map(|r| (r, (138, 150, 182))))
            .chain(
                room.core_closed_gate_rectangles()
                    .enumerate()
                    .map(|(i, r)| {
                        (
                            r,
                            if i == 0 {
                                (138, 119, 158)
                            } else {
                                (113, 95, 137)
                            },
                        )
                    }),
            )
            .chain(room.gondola_floor_marker().map(|r| (r, (138, 150, 182))))
            .chain(room.ridge_mover_rectangles().map(|r| (r, (93, 186, 132))))
            .chain(room.swap_block_rectangles().map(|(r, moving)| {
                (
                    r,
                    if moving {
                        (114, 198, 104)
                    } else {
                        (205, 97, 88)
                    },
                )
            }))
            .chain(room.green_booster_markers().map(|r| (r, (75, 181, 123))))
            .chain(room.red_booster_markers().map(|r| (r, (223, 70, 76))))
            .chain(room.temple_passage_markers().map(|r| (r, (188, 94, 125))))
            .chain(seeker.map(|[sx, sy]| {
                let (sx, sy) = (i64::from(sx), i64::from(sy));
                ([sx - 5, sy - 5, sx + 5, sy + 5], (235, 119, 205))
            }))
            .chain(room.zip_rectangles().map(|r| (r, (227, 164, 95))))
            .chain(room.falling_rectangles().map(|(r, warning)| {
                (
                    r,
                    if warning {
                        (239, 191, 142)
                    } else {
                        (164, 113, 92)
                    },
                )
            }))
            .chain(room.old_site_switch_markers().map(|(r, active)| {
                let color = match active {
                    None => (165, 133, 188),
                    Some(false) => (178, 103, 163),
                    Some(true) => (101, 224, 219),
                };
                (r, color)
            }))
            .chain(room.resort_clutter_markers().map(|(r, color)| {
                (
                    r,
                    match color {
                        ClutterColor::Red => (151, 77, 82),
                        ClutterColor::Green => (92, 148, 106),
                        ClutterColor::Yellow => (186, 146, 82),
                    },
                )
            }))
            .chain(
                room.temple_crystal_centers()
                    .map(|[x, y]| ([x - 8, y - 3, x + 8, y + 1], (187, 153, 241))),
            )
            .chain(room.dash_refill_markers().map(|r| (r, (98, 228, 213))))
            .chain(room.dash_block_rectangles().map(|r| (r, (188, 144, 110))))
            .chain(
                room.reflection_crush_rectangle()
                    .map(|r| (r, (143, 163, 186))),
            )
            .chain(room.crumble_rectangles().map(|(r, warning)| {
                (
                    r,
                    if warning {
                        (254, 192, 154)
                    } else {
                        (164, 158, 238)
                    },
                )
            }));
        for ([left, top, right, bottom], color) in strips {
            let left = (left - origin_x).max(0);
            let top = (top - origin_y).max(0);
            let right = (right - origin_x).min(i64::from(WIDTH));
            let bottom = (bottom - origin_y).min(i64::from(HEIGHT));
            if left < right && top < bottom {
                self.color(color)?;
                self.fill(
                    left as i32,
                    top as i32,
                    (right - left) as i32,
                    (bottom - top) as i32,
                )?;
            }
        }
        if let Some(bounds) = room.old_site_registration_bounds() {
            self.draw_old_site_target(bounds, [origin_x, origin_y])?;
        }
        let local = |x: i64, y: i64| {
            (
                i32::try_from(x - origin_x).unwrap_or(i32::MAX),
                i32::try_from(y - origin_y).unwrap_or(i32::MAX),
            )
        };
        if let (Some(frames), Some(visual)) = (&stage.resort_lobby, room.resort_lobby_positions()) {
            if let Some([x, y]) = visual.npc {
                let (x, y) = local(i64::from(x), i64::from(y));
                let [w, h] = frames[0].sprite.untrimmed_size.map(i32::from);
                frames[0].draw_at(x, y, false, [w / 2, (h * 2 + 1) / 3])?;
            }
            if let Some([x, y]) = visual.door {
                let (x, y) = local(i64::from(x), i64::from(y));
                let [w, h] = frames[1].sprite.untrimmed_size.map(i32::from);
                frames[1].draw_at(x, y, false, [w / 2, h / 2])?;
            }
        }
        if let (Some(sprite), Some(([x, y], charging))) =
            (&stage.rooftop_boss, room.rooftop_pursuer())
        {
            let (x, y) = local(x.round() as i64, y.round() as i64);
            let [w, h] = sprite.sprite.untrimmed_size.map(i32::from);
            if charging {
                self.color((239, 191, 142))?;
                self.fill(x - 9, y - 15, 18, 2)?;
            }
            sprite.draw_at(x, y, false, [w / 2, h / 2])?;
        }
        if let Some(dust) = &stage.resort_dust {
            let [w, h] = dust.sprite.untrimmed_size.map(i32::from);
            for center in room.resort_dust_centers() {
                let (x, y) = local(center[0].round() as i64, center[1].round() as i64);
                dust.draw_at(x, y, false, [w / 2, h / 2])?;
            }
        }
        if let Some(frames) = &stage.resort_locks {
            for ([left, top, right, bottom], key) in room.resort_lock_markers() {
                let (x, y) = local(left + (right - left) / 2, top + (bottom - top) / 2);
                let sprite = &frames[usize::from(key)];
                let [w, h] = sprite.sprite.untrimmed_size.map(i32::from);
                sprite.draw_at(x, y, false, [w / 2, h / 2])?;
            }
            if player_visible {
                let sprite = &frames[1];
                let [w, h] = sprite.sprite.untrimmed_size.map(i32::from);
                for i in 0..room.resort_key_count().min(6) {
                    sprite.draw_at(
                        x.saturating_sub(camera_x).saturating_sub(14 + 9 * i as i32),
                        y.saturating_sub(camera_y).saturating_sub(23),
                        false,
                        [w / 2, h / 2],
                    )?;
                }
            }
        }
        if let Some([grave, boost, _]) = &stage.farewell {
            for (sprite, position) in [
                (grave, room.farewell_grave()),
                (boost, room.farewell_boost()),
            ] {
                if let Some([x, y]) = position {
                    let (x, y) = local(i64::from(x), i64::from(y));
                    let [w, h] = sprite.sprite.untrimmed_size.map(i32::from);
                    sprite.draw_at(x, y, false, [w / 2, h / 2])?;
                }
            }
        }
        if let Some((feet, broken)) = room.dream_mirror_visual() {
            if let Some(mirror) = &stage.mirror {
                let (x, y) = local(i64::from(feet[0]), i64::from(feet[1]));
                mirror.draw(x, y, broken)?;
            }
        }
        if let (Some(frames), Some((_, feet, handset, shadow))) =
            (&stage.payphone, room.old_site_phone_view())
        {
            let (x, y) = local(i64::from(feet[0]), i64::from(feet[1]));
            let sprite = &frames[usize::from(handset)];
            let [w, h] = sprite.sprite.untrimmed_size.map(i32::from);
            sprite.draw_at(x, y, false, [w / 2, h])?;
            if shadow {
                if let Some(frames) = &stage.badeline {
                    frames[0].draw(x + 24, y, true)?;
                }
            }
        }
        if let (Some(frames), Some((feet, laughing))) =
            (&stage.badeline, room.badeline_intro_visual())
        {
            let (x, y) = local(i64::from(feet[0]), i64::from(feet[1]));
            frames[usize::from(laughing)].draw(x, y, false)?;
        }
        if let Some(frames) = &stage.badeline {
            for (feet, left) in room.badeline_ghosts() {
                let (x, y) = local(feet[0].round() as i64, feet[1].round() as i64);
                frames[0].draw(x, y, left)?;
            }
        }
        let campfire = stage.campfire.as_ref();
        let campfire_visual = room.city_campfire_visual();
        if let (Some(art), Some(visual)) = (campfire, campfire_visual) {
            let (x, y) = local(i64::from(visual.fire[0]), i64::from(visual.fire[1]));
            art.fire(x, y, visual.fire_age)?;
        }
        if let Some([npc_x, npc_y]) = room.ridge_visible_guide_position() {
            let (x, y) = local(npc_x, npc_y);
            self.color((82, 219, 67))?;
            self.fill(x.saturating_sub(3), y.saturating_sub(10), 6, 10)?;
        }
        let x = x.saturating_sub(camera_x);
        let y = y.saturating_sub(camera_y);
        if player_visible {
            if let Some((wake, frame)) = stage.wake.as_ref().zip(room.old_site_wake_frame()) {
                wake[frame].draw(x, y, false)?;
            } else if let Some((art, pose)) = campfire.zip(campfire_visual.and_then(|v| v.pose)) {
                art.player(x, y, animation.left, pose)?;
            } else if let Some(frames) = frames {
                frames.draw(animation, x, y, room.mirror_phone_ducking())?;
            } else {
                self.color((241, 107, 137))?;
                let height = room.collider_height();
                self.fill(x.saturating_sub(4), y.saturating_sub(height), 8, height)?;
            }
        }
        if let (Some(art), Some((pos, age))) = (campfire, campfire_visual.and_then(|v| v.bird)) {
            let (x, y) = local(pos[0].round() as i64, pos[1].round() as i64);
            art.bird(x, y, age)?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum GrabMode {
    #[default]
    Hold,
    Invert,
    Toggle,
}

impl GrabMode {
    pub(super) fn parse(text: &str) -> Option<Self> {
        match text {
            "hold" => Some(Self::Hold),
            "invert" => Some(Self::Invert),
            "toggle" => Some(Self::Toggle),
            _ => None,
        }
    }
}

#[derive(Default)]
struct GrabControl {
    mode: GrabMode,
    last_keys: [bool; 2],
    latched: bool,
}

impl GrabControl {
    fn active(&self, keys: [bool; 2]) -> bool {
        let held = keys[0] || keys[1];
        match self.mode {
            GrabMode::Hold => held,
            GrabMode::Invert => !held,
            GrabMode::Toggle => self.latched,
        }
    }

    fn finish_tick(&mut self, keys: [bool; 2]) {
        // The player sees the old latch this tick. Either binding can register
        // a press, but two presses in the same tick flip the latch only once.
        if self.mode == GrabMode::Toggle
            && ((keys[0] && !self.last_keys[0]) || (keys[1] && !self.last_keys[1]))
        {
            self.latched = !self.latched;
        }
        self.last_keys = keys;
    }

    fn reset(&mut self) {
        self.latched = false;
    }
}

#[derive(Default)]
struct Keys {
    left: bool,
    right: bool,
    jump: bool,
    up: bool,
    down: bool,
    left_shift: bool,
    right_shift: bool,
    confirm: bool,
    confirm_edge: bool,
    dash: bool,
    dash_edge: bool,
    crouch_dash: bool,
    crouch_dash_edge: bool,
}

impl Keys {
    fn capture_confirm(&mut self, held: bool, repeat: bool, focused: bool, linked_result: bool) {
        // Focus changes later in this event drain cannot make a background
        // press eligible. Always accept release so it cannot leave a held key.
        if !held || focused || !linked_result {
            self.set_confirm(held, repeat);
        }
    }

    fn set_confirm(&mut self, held: bool, repeat: bool) {
        self.confirm_edge |= held && !self.confirm && !repeat;
        self.confirm = held;
    }

    fn set_dash(&mut self, held: bool, repeat: bool) {
        self.dash_edge |= held && !self.dash && !repeat;
        self.dash = held;
    }

    fn set_crouch_dash(&mut self, held: bool, repeat: bool) {
        self.crouch_dash_edge |= held && !self.crouch_dash && !repeat;
        self.crouch_dash = held;
    }

    fn input(&self) -> RoomInput {
        let direction = match (self.left, self.right) {
            (true, false) => Direction::Left,
            (false, true) => Direction::Right,
            _ => Direction::Neutral,
        };
        RoomInput {
            direction,
            jump_held: self.jump,
        }
    }
    fn grip(&self, held: bool) -> GripInput {
        GripInput {
            held,
            motion: match (self.up, self.down) {
                (true, false) => ClimbMotion::Up,
                (false, true) => ClimbMotion::Down,
                _ => ClimbMotion::Hold,
            },
        }
    }
}

// Repeatable preview timing. Native replay supplies captured random durations
// instead; the game's global random stream is not reproduced here.
struct ShakeRng(u32);

impl Default for ShakeRng {
    fn default() -> Self {
        Self(0xd23e_ac19)
    }
}

impl ShakeRng {
    fn sample(&mut self, min: f32, max: f32) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        let fraction = (self.0 >> 8) as f32 / 16_777_216.0;
        min + (max - min) * fraction
    }
}

#[derive(Default)]
struct BridgeCoda {
    age: Option<u16>,
}

impl BridgeCoda {
    const RISE_START: u16 = 242;
    const SCENE_END: u16 = 482;
    const WIPE_START: u16 = 663;
    const EXIT: u16 = 696;

    fn step(&mut self, grounded: bool) {
        self.age = match self.age {
            Some(age) => Some((age + 1).min(Self::EXIT)),
            None if grounded => Some(0),
            None => None,
        };
    }

    fn visual(&self) -> Option<(f32, f32)> {
        let age = self.age.filter(|&age| age >= Self::RISE_START)?;
        let ramp = |start, stop| f32::from(age.saturating_sub(start)) / f32::from(stop - start);
        Some((
            ramp(Self::RISE_START, Self::SCENE_END).min(1.0),
            ramp(Self::WIPE_START, Self::EXIT).min(1.0),
        ))
    }
}

pub enum SceneContent<'a> {
    Prologue(&'a Path),
    Campfire(&'a Path),
    OldSite(&'a Path),
    Resort(&'a Path),
    Ridge(&'a Path),
    MirrorTemple(&'a Path),
    Epilogue(&'a Path),
    Farewell(&'a Path),
}

fn scene_track(
    content: Option<&SceneContent<'_>>,
    room: &RoomRun,
    ridge_track: Option<local_audio::Track>,
) -> Option<local_audio::Track> {
    use local_audio::Track;
    match content? {
        SceneContent::Resort(_) if room.resort_lobby_completed() => Some(Track::ResortExplore),
        SceneContent::Resort(_)
            if matches!(
                room.resort_lobby_phase(),
                Some(LobbyPhase::Dialogue | LobbyPhase::Leaving)
            ) =>
        {
            Some(Track::ResortOshiro)
        }
        SceneContent::Resort(_) => Some(Track::ResortIntro),
        SceneContent::Ridge(_) => ridge_track,
        SceneContent::Epilogue(_) | SceneContent::Farewell(_) => None,
        SceneContent::MirrorTemple(_) => local_audio::temple_tracks(&room.name).0,
        SceneContent::Prologue(_) => Some(Track::Prologue),
        SceneContent::Campfire(_) => Some(Track::City),
        SceneContent::OldSite(_) if room.name.starts_with("lvl_end_") => Some(Track::OldSiteAwake),
        SceneContent::OldSite(_) if room.old_site_phone_dialogue(PhoneKind::Dream) => {
            Some(Track::OldSiteDreamPhone)
        }
        SceneContent::OldSite(_) if room.old_site_phone_ending() => {
            Some(Track::OldSiteDreamPhoneEnd)
        }
        SceneContent::OldSite(_)
            if room
                .old_site_phone_state()
                .is_some_and(|(_, active, _)| active) =>
        {
            None
        }
        SceneContent::OldSite(_) if room.badeline_intro_active() => {
            Some(Track::OldSiteIntroduction)
        }
        SceneContent::OldSite(_) if room.badeline_intro_seen() => Some(Track::OldSitePursuit),
        SceneContent::OldSite(_) if room.dream_mirror_cinematic() => None,
        SceneContent::OldSite(_) if room.dream_dash_unlocked() => Some(Track::OldSiteMirror),
        SceneContent::OldSite(_) => Some(Track::OldSiteBeginning),
    }
}

#[derive(Default)]
pub(super) struct PreviewExit {
    pub(super) old_site_save: Option<OldSiteEarned>,
    pub(super) completed: bool,
    pub(super) advance: bool,
}

fn accepts_room_reset(held: bool, repeat: bool, campaign: bool, exit: &PreviewExit) -> bool {
    held && !repeat && !(campaign && exit.completed)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TempleBRedStop {
    Continue,
    Held,
    WestBoundary,
    Recaptured,
    ReturnBoundary,
}

fn temple_b_red_stop(
    spawn: [i32; 2],
    anchor_x: i32,
    position: [i32; 2],
    phase: LifecycleEvent,
    first_hold: bool,
) -> Result<TempleBRedStop, &'static str> {
    temple_b_red_hard_bounds(spawn, anchor_x, position, phase)?;
    let [x, y] = position.map(i64::from);
    let [west, floor] = spawn.map(i64::from);
    let anchor = i64::from(anchor_x);
    if first_hold {
        Ok(TempleBRedStop::Held)
    } else if !(west - 31..anchor - 7).contains(&x) || !(floor - 96..floor + 36).contains(&y) {
        Ok(TempleBRedStop::WestBoundary)
    } else {
        Ok(TempleBRedStop::Continue)
    }
}

fn temple_b_red_hard_bounds(
    spawn: [i32; 2],
    anchor_x: i32,
    position: [i32; 2],
    phase: LifecycleEvent,
) -> Result<(), &'static str> {
    if phase != LifecycleEvent::Active {
        return Err("Mirror Temple B preview encountered an out-of-scope lifecycle");
    }
    let [x, y] = position.map(i64::from);
    let [west, floor] = spawn.map(i64::from);
    let anchor = i64::from(anchor_x);
    // Relative limits of the independently verified west sweep, not collision.
    if !(west - 42..=anchor + 12).contains(&x) || !(floor - 106..=floor + 48).contains(&y) {
        return Err("Mirror Temple B preview exceeded its west approach");
    }
    Ok(())
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum TempleBRedPreview {
    FirstHold,
    Return,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum TempleBReturnCourse {
    #[default]
    Approach,
    WaitingForFlight,
    Rising,
    Ceiling,
    Returning {
        rest: u8,
    },
    Aiming {
        remaining: u8,
    },
    Catching {
        remaining: u8,
    },
}

impl TempleBReturnCourse {
    fn observe(
        &mut self,
        before_dash: TempleBFirstRedDash,
        status: TempleBFirstRedStatus,
        rising: bool,
        blocked_y: bool,
        supported_west: bool,
        spent_fresh_right_dash: bool,
    ) -> TempleBRedStop {
        use TempleBFirstRedDash as Dash;
        use TempleBFirstRedPhase as Red;
        use TempleBReturnCourse as Course;
        *self = match (*self, status.phase) {
            (Course::Approach, Red::InitialHold) => Course::WaitingForFlight,
            (Course::Approach, Red::Ready) => Course::Approach,
            (Course::WaitingForFlight, Red::InitialHold | Red::Held | Red::Startup) => {
                Course::WaitingForFlight
            }
            (Course::WaitingForFlight, Red::Flight) if rising => Course::Rising,
            (Course::WaitingForFlight, Red::Flight) => Course::WaitingForFlight,
            (Course::Rising, Red::Flight) => Course::Rising,
            (Course::Rising, Red::Impact) if blocked_y => Course::Ceiling,
            (Course::Ceiling, Red::Impact) => Course::Ceiling,
            (Course::Ceiling | Course::Returning { .. }, Red::Returning) => {
                Course::Returning { rest: 0 }
            }
            (Course::Returning { rest: 2 }, Red::Ready)
                if spent_fresh_right_dash
                    && before_dash == Dash::Inactive
                    && status.dash == Dash::Windup =>
            {
                Course::Aiming { remaining: 24 }
            }
            (Course::Returning { rest }, Red::Ready) => Course::Returning {
                rest: if supported_west { (rest + 1).min(2) } else { 0 },
            },
            // The input at charge spend is not necessarily the launch aim.
            // Observe resolution and keep the same attack continuously active.
            (Course::Aiming { remaining }, Red::Ready)
                if remaining > 1 && before_dash == Dash::Windup =>
            {
                match status.dash {
                    Dash::Windup => Course::Aiming {
                        remaining: remaining - 1,
                    },
                    Dash::Right => Course::Catching {
                        remaining: remaining - 1,
                    },
                    _ => return TempleBRedStop::ReturnBoundary,
                }
            }
            (Course::Catching { remaining }, Red::Ready)
                if remaining > 1 && before_dash == Dash::Right && status.dash == Dash::Right =>
            {
                Course::Catching {
                    remaining: remaining - 1,
                }
            }
            (Course::Catching { .. }, Red::InitialHold)
                if before_dash == Dash::Right && status.dash_charged =>
            {
                return TempleBRedStop::Recaptured;
            }
            _ => return TempleBRedStop::ReturnBoundary,
        };
        TempleBRedStop::Continue
    }
}

fn temple_b_has_west_support(room: &RoomRun, floor: i32, anchor: i32) -> bool {
    let [x, y] = temple_b_position(room);
    if y != floor
        || x >= anchor
        || room.collider_height() != 11
        || room.actor.horizontal_speed != 0.0
        || room.actor.vertical.speed != 0.0
    {
        return false;
    }
    let (Some(x), Some(y)) = (
        x.checked_sub(room.bounds.left),
        y.checked_sub(room.bounds.top),
    ) else {
        return false;
    };
    (x - 4..x + 4).all(|column| {
        room.collision
            .terrain
            .overlaps(column, y, column + 1, y + 1)
    })
}

fn temple_b_position(room: &RoomRun) -> [i32; 2] {
    [
        room.actor.horizontal.position(),
        room.actor.vertical.axis.position(),
    ]
}

fn temple_b_return_sample(
    room: &RoomRun,
    spawn: [i32; 2],
    phase: LifecycleEvent,
) -> Result<(i32, TempleBFirstRedStatus), &'static str> {
    if room.name != "lvl_a-00" {
        return Err("Mirror Temple B preview crossed its supported room");
    }
    let [anchor, _] = room
        .temple_b_first_red_anchor()
        .ok_or("Mirror Temple B preview lost its first actor")?;
    temple_b_red_hard_bounds(spawn, anchor, temple_b_position(room), phase)?;
    let status = room
        .temple_b_first_red_status()
        .ok_or("Mirror Temple B preview lost its first actor")?;
    Ok((anchor, status))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RidgeFirstContinuation {
    Camera,
    GuideArrival,
    GuideSecondStop,
}

pub(super) struct PlayConfig<'a> {
    pub(super) old_site_save: Option<&'a OldSiteRun>,
    pub(super) campaign: bool,
    pub(super) core_b_first: bool,
    pub(super) temple_b_red: Option<TempleBRedPreview>,
    pub(super) old_site_c_first: bool,
    pub(super) old_site_heart: OldSiteHeartPreview,
    pub(super) ridge_first_page: Option<&'a RidgeFirstContent>,
    pub(super) ridge_first_continuation: Option<RidgeFirstContinuation>,
    pub(super) core_preview_assists:
        Option<strawberry_parity::room_run::core_runtime_session::PreviewAssists>,
    pub(super) farewell_opening_camera: bool,
    pub(super) grab_mode: GrabMode,
    pub(super) atlas_dir: Option<&'a Path>,
    pub(super) graphics_dir: Option<&'a Path>,
    pub(super) summit_checkpoint: bool,
    pub(super) summit_third_room: bool,
    pub(super) summit_intro: Option<strawberry_parity::room_summit_intro::SummitIntroRooms>,
    pub(super) story_content: Option<SceneContent<'a>>,
}

pub fn play(
    map: &Map<'_>,
    config: PlayConfig<'_>,
    mut background: impl FnMut(&str) -> Result<RoomTiles, String>,
    mut load: impl FnMut() -> Result<RoomRun, String>,
    mut follow: impl FnMut(&RoomRun, SideExit) -> Result<Option<RoomRun>, String>,
) -> Result<PreviewExit, String> {
    let PlayConfig {
        campaign,
        old_site_save,
        core_b_first,
        temple_b_red,
        old_site_c_first,
        old_site_heart,
        ridge_first_page,
        ridge_first_continuation,
        core_preview_assists,
        farewell_opening_camera,
        grab_mode,
        atlas_dir,
        graphics_dir,
        summit_checkpoint,
        summit_intro: summit_rooms,
        summit_third_room,
        story_content,
    } = config;
    if farewell_opening_camera
        && (campaign
            || map.name != "LostLevels"
            || !matches!(story_content, Some(SceneContent::Farewell(_))))
    {
        return Err("opening camera requires the standalone Farewell preview".into());
    }
    if old_site_save.is_some()
        && (!campaign
            || map.name != "2-OldSite"
            || !matches!(story_content, Some(SceneContent::OldSite(_))))
    {
        return Err("Old Site Save & Quit requires the linked Old Site A preview".into());
    }
    if summit_third_room && (campaign || !(summit_checkpoint || summit_rooms.is_some())) {
        return Err("third room requires a standalone Summit preview".into());
    }
    let temple_b_west = if temple_b_red.is_some() {
        if campaign || map.name != "5H-MirrorTemple" {
            return Err("Mirror Temple B red endpoint requires the standalone B preview".into());
        }
        Some(RoomRun::spawn_at(map, "lvl_a-00", 0).map_err(|e| e.to_string())?)
    } else {
        None
    };
    let temple_b_return = temple_b_red == Some(TempleBRedPreview::Return);
    let mut temple_b_course = TempleBReturnCourse::default();
    if core_b_first && (campaign || map.name != "9H-Core") {
        return Err("Core B endpoint requires the standalone B preview".into());
    }
    if old_site_c_first && (campaign || map.name != "2X-OldSite") {
        return Err(super::old_site_c_preview::ERROR.into());
    }
    check(unsafe { SDL_Init(INIT_VIDEO) })?;
    let _sdl = Sdl;
    let mut input_source = gameplay_pad::InputSource::open();
    let mut room = load()?;
    use strawberry_parity::room_run::core_runtime_session::PreviewSession;
    let mut core_session = core_preview_assists.map(PreviewSession::new);
    let mut core_preview_focused = true;
    let mut core_right_permit = None;
    if let Some(session) = core_session.as_mut() {
        if map.name != "9-Core"
            || campaign
            || !room.has_ordinary_dash()
            || !session.enter(&mut room)
        {
            return Err("unsupported Core A preview session entrance".into());
        }
    }
    let ridge_first = ridge_first_page.is_some();
    let ridge_first_camera = ridge_first_continuation.is_some();
    let ridge_first_guide = matches!(
        ridge_first_continuation,
        Some(RidgeFirstContinuation::GuideArrival | RidgeFirstContinuation::GuideSecondStop)
    );
    let ridge_guide_second_stop =
        ridge_first_continuation == Some(RidgeFirstContinuation::GuideSecondStop);
    if ridge_first
        && (campaign
            || story_content.is_some()
            || atlas_dir.is_some()
            || graphics_dir.is_some()
            || map.name != "4-GoldenRidge"
            || room.name != "lvl_d-10"
            || !room.has_ordinary_dash()
            || RoomRun::single_spawn(map, &room.name).ok()
                != Some([
                    room.actor.horizontal.position(),
                    room.actor.vertical.axis.position(),
                ]))
    {
        return Err("first station requires the supported standalone entrance".into());
    }
    let mut heart_cue = old_site_heart_preview::Director::from_entry(
        map,
        &room,
        campaign,
        story_content.is_some(),
        old_site_heart,
    )?;
    let reflection_preview = room.reflection_crush_rectangle().is_some();
    use strawberry_parity::room_summit_intro::{
        SummitIntroEvent, SummitIntroPhase, SummitIntroPreview,
    };
    let mut summit_intro = summit_rooms.map(SummitIntroPreview::new);
    use strawberry_parity::room_run::SummitPassage;
    let begin_summit = |room: &mut RoomRun| {
        if summit_third_room {
            SummitPassage::begin_onward(map, room)
        } else {
            SummitPassage::begin(map, room)
        }
        .map_err(|e| e.to_string())
    };
    let checkpoint = |room: &mut RoomRun| summit_checkpoint.then(|| begin_summit(room)).transpose();
    let mut passage = checkpoint(&mut room)?;
    let title = if summit_intro.is_some() {
        c"Strawberry debug | Summit intro, R reset, Esc quit"
    } else if room.has_ordinary_dash() {
        c"Strawberry debug | Arrows, Space, Shift grab, X dash, C crouch dash, R reset, Esc quit"
    } else if story_content.is_some() {
        c"Strawberry debug | Arrows, Space, Shift grab, Enter dialogue, R reset, Esc quit"
    } else {
        c"Strawberry debug | Arrows, Space, Shift grab, R reset, Esc quit"
    };
    let window = Window(
        NonNull::new(unsafe {
            SDL_CreateWindow(
                title.as_ptr(),
                WINDOW_CENTERED,
                WINDOW_CENTERED,
                WIDTH * 2,
                HEIGHT * 2,
                WINDOW_RESIZABLE,
            )
        })
        .ok_or_else(sdl_error)?,
    );
    let mut audio = local_audio::GameAudio::from_environment().unwrap_or_else(|error| {
        eprintln!("Strawberry local audio: {error}");
        None
    });
    let renderer = Renderer(
        NonNull::new(unsafe { SDL_CreateRenderer(window.0.as_ptr(), -1, RENDER_SOFTWARE) })
            .ok_or_else(sdl_error)?,
    );
    check(unsafe { SDL_RenderSetLogicalSize(renderer.0.as_ptr(), WIDTH, HEIGHT) })?;
    let (story_path, dialogue_kind) = match story_content {
        Some(SceneContent::Campfire(dir)) => (Some(dir), DialogueKind::Campfire),
        Some(SceneContent::OldSite(dir)) => (Some(dir), DialogueKind::Badeline),
        Some(SceneContent::MirrorTemple(dir)) => (Some(dir), DialogueKind::MirrorEntrance),
        Some(SceneContent::Prologue(dir)) => (Some(dir), DialogueKind::Prologue),
        Some(SceneContent::Farewell(dir)) => (Some(dir), DialogueKind::Gravestone),
        Some(SceneContent::Resort(_) | SceneContent::Ridge(_) | SceneContent::Epilogue(_))
        | None => (None, DialogueKind::Prologue),
    };
    let dialogue = story_path
        .map(|dir| DialogueAssets::load(&renderer, dir, dialogue_kind))
        .transpose()?;
    let mut ridge_music = matches!(story_content, Some(SceneContent::Ridge(_)))
        .then(|| local_audio::RidgeMusic::from_map(map));
    let phone_assets = [OnceCell::new(), OnceCell::new()];
    let temple_phone_assets = OnceCell::new();
    let mut temple_phone_dialogue: Option<DialogueScene<'_>> = None;
    let mut temple_phone_prompt = false;
    let temple_theo_assets = OnceCell::new();
    let mut temple_theo_dialogue: Option<DialogueScene<'_>> = None;
    let cabin_content = match story_content.as_ref() {
        Some(SceneContent::Epilogue(content)) => Some(*content),
        _ => None,
    };
    let cabin_assets = OnceCell::new();
    let mut cabin_dialogue = None;
    let temple_badeline_assets = OnceCell::new();
    let mut temple_badeline_dialogue: Option<DialogueScene<'_>> = None;
    let fourth_badeline_assets = OnceCell::new();
    let mut fourth_badeline_dialogue = None;
    let third_badeline_assets = OnceCell::new();
    let mut third_badeline_dialogue = None;
    let second_badeline_assets = OnceCell::new();
    let mut second_badeline_dialogue = None;
    let lobby_assets = OnceCell::new();
    let mut lobby_dialogue: Option<DialogueScene<'_>> = None;
    let hallway_assets: [OnceCell<DialogueAssets<'_>>; 2] =
        std::array::from_fn(|_| OnceCell::new());
    let mut hallway_dialogue: Option<(usize, DialogueScene<'_>)> = None;
    let clutter_assets: [OnceCell<DialogueAssets<'_>>; 4] =
        std::array::from_fn(|_| OnceCell::new());
    let mut clutter_dialogue: Option<(usize, DialogueScene<'_>)> = None;
    let suite_assets = OnceCell::new();
    let mut suite_dialogue: Option<DialogueScene<'_>> = None;
    let roof_assets = OnceCell::new();
    let mut roof_dialogue: Option<DialogueScene<'_>> = None;
    let ending_assets = [OnceCell::new(), OnceCell::new()];
    let mut ending_dialogue: Option<(usize, DialogueScene<'_>)> = None;
    let mut phone_dialogues: [Option<DialogueScene<'_>>; 2] = [None, None];
    let mut city_results_age: Option<u16> = None;
    let mut city_results_art = None;
    let mut resort_results_age: Option<u16> = None;
    let mut resort_results_art = None;
    let mut ridge_results_age = None::<u16>;
    let mut ridge_results = None;
    let mut scene = dialogue
        .as_ref()
        .map(|assets| DialogueScene::new(assets, dialogue_kind));
    let graphics_atlas = graphics_dir.map(|dir| dir.join("Atlases"));
    let rules = graphics_dir.map(TerrainArt::rules).transpose()?;
    let (frames, art, stage) = if let Some(dir) = atlas_dir.or(graphics_atlas.as_deref()) {
        let mut assets = GameplayAssets::open(dir)?;
        let frames = PlayerFrames::load(
            &renderer,
            &mut assets,
            dialogue_kind == DialogueKind::MirrorEntrance,
        )?;
        let art = rules
            .as_ref()
            .map(|(fg, bg)| TerrainArt::load(&renderer, &mut assets, fg, bg))
            .transpose()?;
        let stage = StageFrames::load(
            &renderer,
            &mut assets,
            dialogue_kind == DialogueKind::Campfire,
            dialogue_kind == DialogueKind::Badeline,
            room.dream_blocks_enabled(),
            dialogue_kind == DialogueKind::Badeline,
            story_content.as_ref(),
        )?;
        (Some(frames), art, stage)
    } else {
        (None, None, StageFrames::default())
    };
    let mut picture = |room: &RoomRun| -> Result<Option<RoomPicture<'_>>, String> {
        art.as_ref()
            .map(|art| art.prepare(room, background(&room.name)?))
            .transpose()
    };
    let mut animation = Animation::at_entry(&room);
    let mut terrain = picture(&room)?;
    let ridge_provider = OnceCell::new();
    let mut ridge_station = ridge_first_page::Station::default();
    let mut ridge_space_edge = false;
    let mut ridge_focused = true;
    let mut keys = Keys::default();
    let mut grab = GrabControl {
        mode: grab_mode,
        ..GrabControl::default()
    };
    let mut ended = false;
    let mut exit = PreviewExit::default();
    let mut player_visible = true;
    let mut dash_wait = 0u16;
    let mut dash_active = false;
    let mut coda = BridgeCoda::default();
    let mut shake = ShakeRng::default();
    let mut next = Instant::now();
    let mut opening_camera = farewell_opening_camera::OpeningCamera::default();
    let mut opening_visit = if farewell_opening_camera {
        opening_camera.begin(map, &room)
    } else {
        None
    };
    renderer.draw(
        &room,
        terrain.as_ref(),
        frames.as_ref(),
        &stage,
        &animation,
        (
            player_visible,
            opening_camera.local_y(&room, opening_visit.as_ref(), HEIGHT),
        ),
    )?;
    if room.old_site_wake_frame().is_some() {
        unsafe {
            SDL_SetWindowTitle(
                window.0.as_ptr(),
                c"Strawberry debug | Old Site wake-up".as_ptr(),
            )
        };
    } else if room.mirror_entrance_facing().is_some() {
        unsafe {
            SDL_SetWindowTitle(
                window.0.as_ptr(),
                c"Strawberry debug | Mirror Temple entrance, Enter for dialogue".as_ptr(),
            )
        };
    } else if matches!(story_content, Some(SceneContent::Ridge(_))) {
        unsafe {
            SDL_SetWindowTitle(
                window.0.as_ptr(),
                c"Strawberry debug | Golden Ridge arrival".as_ptr(),
            )
        };
    } else if matches!(story_content, Some(SceneContent::Resort(_))) {
        unsafe {
            SDL_SetWindowTitle(
                window.0.as_ptr(),
                c"Strawberry debug | Celestial Resort arrival".as_ptr(),
            )
        };
    }
    unsafe { SDL_RenderPresent(renderer.0.as_ptr()) };
    let mut pause = None::<preview_pause_save::Pause<'_>>;
    let mut room_pause = preview_pause_save::RoomPause::default();
    let mut ordinary_pause_cleared_keys = false;
    let mut resume_escape = preview_pause_save::ResumeEscape::default();
    let mut earned = None;
    let mut registration = old_site_save;
    let mut pause_focused = true;
    loop {
        let mut input_restarted = false;
        let mut reset_without_tick = false;
        let mut event = Event { pad: [0; 7] };
        while input_source.poll(
            &mut event,
            if pause.is_some() || room_pause.active() {
                gameplay_pad::PadContext::Pause
            } else if ridge_first {
                gameplay_pad::PadContext::RidgeFirstPage
            } else {
                gameplay_pad::PadContext::Room
            },
            old_site_save.is_none() && room.has_ordinary_dash(),
        ) == 1
        {
            // SDL always writes the event type at offset zero. SDL_KeyboardEvent stores
            // SDL_Keysym starting at byte 16, and its scancode is its first 32-bit field.
            match unsafe { event.kind } {
                EVENT_QUIT => return Ok(exit),
                EVENT_WINDOW if unsafe { event.bytes[12] } == FOCUS_LOST => {
                    keys = Keys::default();
                    ridge_space_edge = false;
                    ridge_focused = false;
                    pause_focused = false;
                    core_preview_focused = false;
                    core_right_permit = None;
                    resume_escape.focus_lost();
                    if let Some(p) = pause.as_mut() {
                        p.focus(false);
                    }
                }
                EVENT_WINDOW if unsafe { event.bytes[12] } == FOCUS_GAINED => {
                    pause_focused = true;
                    if ridge_first || old_site_save.is_some() {
                        // SDL_WINDOWEVENT_FOCUS_GAINED starts a new eligible edge.
                        ridge_focused = true;
                        if let Some(p) = pause.as_mut() {
                            p.focus(true);
                        }
                    } else if core_session.is_some() {
                        core_preview_focused = true;
                    }
                }
                kind @ (EVENT_KEY_DOWN | EVENT_KEY_UP | gameplay_pad::ORDINARY_PAUSE_START) => {
                    let bytes = unsafe { event.bytes };
                    let controller_pause = kind == gameplay_pad::ORDINARY_PAUSE_START;
                    let scancode = if controller_pause {
                        SCAN_P
                    } else {
                        i32::from_ne_bytes(bytes[16..20].try_into().unwrap())
                    };
                    let held = controller_pause || kind == EVENT_KEY_DOWN;
                    let repeat = !controller_pause && bytes[13] != 0;
                    if old_site_save.is_some()
                        && resume_escape.consumes(scancode, held, repeat, pause_focused)
                    {
                        continue;
                    }
                    if let Some(p) = pause.as_mut() {
                        if scancode == SCAN_R && held && !repeat && pause_focused {
                            pause = None; // Fall through to the same ordinary reset.
                        } else {
                            match p.event(scancode, held, repeat, earned.is_some()) {
                                Some(preview_pause_save::Decision::Resume) => {
                                    resume_escape.resumed_with(scancode);
                                    pause = None;
                                    keys = Keys::default();
                                    input_source.discard_held();
                                    input_restarted = true;
                                    next = Instant::now();
                                    unsafe {
                                        SDL_SetWindowTitle(window.0.as_ptr(), title.as_ptr())
                                    };
                                }
                                Some(preview_pause_save::Decision::SaveQuit) => {
                                    exit.old_site_save = earned.take();
                                    return Ok(exit);
                                }
                                None => {}
                            }
                            continue;
                        }
                    }
                    if !input_restarted
                        && scancode == SCAN_P
                        && held
                        && !repeat
                        && registration.is_some()
                        && pause_focused
                        && !exit.completed
                    {
                        let content = story_path.ok_or("missing Old Site pause font")?;
                        pause = Some(preview_pause_save::Pause::open(
                            &renderer,
                            content,
                            keys.confirm,
                        )?);
                        keys = Keys::default();
                        input_source.discard_held();
                        next = Instant::now();
                        continue;
                    }
                    if scancode == SCAN_P && old_site_save.is_none() && room.has_ordinary_dash() {
                        let eligible = pause_focused
                            && !input_restarted
                            && !ended
                            && !exit.completed
                            && !chapter_results_visible(
                                city_results_age,
                                resort_results_age,
                                ridge_results_age,
                            );
                        let toggle = if controller_pause {
                            room_pause.accepts_start(eligible)
                        } else {
                            room_pause.press(held, repeat, eligible)
                        };
                        if toggle {
                            room_pause.toggle(&window, title);
                            keys = Keys::default();
                            ordinary_pause_cleared_keys = true;
                            ridge_space_edge = false;
                            core_right_permit = None;
                            input_source.discard_held();
                            input_restarted = true;
                            next = Instant::now();
                        }
                        continue;
                    }
                    if room_pause.active() && scancode != SCAN_ESCAPE {
                        continue;
                    }
                    // A repeat may arrive in a later drain, after pause cleared
                    // the held keys. Only a fresh keydown can rearm gameplay.
                    if held
                        && repeat
                        && (summit_intro.is_some()
                            || reflection_preview
                            || ((ordinary_pause_cleared_keys
                                || room.has_resort_c_preview_dust()
                                || temple_b_return
                                || ridge_first)
                                && scancode != SCAN_ESCAPE))
                    {
                        continue;
                    }
                    // These scoped resets start from all controls released.
                    // A later non-repeat press is the next deliberate input.
                    if input_restarted && scancode != SCAN_ESCAPE {
                        continue;
                    }
                    match scancode {
                        SCAN_ESCAPE if held => return Ok(exit),
                        SCAN_LEFT => keys.left = held,
                        SCAN_RIGHT => {
                            if !held {
                                core_right_permit = None;
                            } else if !repeat && !keys.right && core_preview_focused {
                                core_right_permit =
                                    core_session.as_ref().and_then(|s| s.fresh_permit(&room));
                            }
                            keys.right = held;
                        }
                        SCAN_SPACE => {
                            ridge_space_edge |= ridge_first
                                && ridge_focused
                                && held
                                && !keys.jump
                                && bytes[13] == 0;
                            if !ridge_first || ridge_focused {
                                keys.jump = held;
                            }
                        }
                        SCAN_RETURN if !ridge_first => keys.capture_confirm(
                            held,
                            repeat,
                            pause_focused,
                            campaign && exit.completed,
                        ),
                        SCAN_X => keys.set_dash(held, bytes[13] != 0),
                        SCAN_C => keys.set_crouch_dash(held, bytes[13] != 0),
                        SCAN_UP => keys.up = held,
                        SCAN_DOWN => keys.down = held,
                        SCAN_LEFT_SHIFT => keys.left_shift = held,
                        SCAN_RIGHT_SHIFT => keys.right_shift = held,
                        SCAN_R if accepts_room_reset(held, repeat, campaign, &exit) => {
                            heart_cue.retire();
                            registration = None;
                            earned = None;
                            core_right_permit = None;
                            if let Some(s) = &core_session {
                                s.retire(&mut room);
                            }
                            room = load()?;
                            if farewell_opening_camera {
                                opening_visit = opening_camera.begin(map, &room);
                            }
                            if let Some(s) = &mut core_session {
                                if !s.enter(&mut room) {
                                    return Err("could not bind Core A retry visit".into());
                                }
                            }
                            passage = checkpoint(&mut room)?;
                            if let Some(rooms) = summit_rooms {
                                summit_intro = Some(SummitIntroPreview::new(rooms));
                                keys = Keys::default();
                                input_source.discard_held();
                            }
                            reset_without_tick =
                                room.has_resort_c_preview_dust() || temple_b_return || ridge_first;
                            if ridge_first {
                                ridge_station = ridge_first_page::Station::default();
                                ridge_space_edge = false;
                            }
                            temple_b_course = TempleBReturnCourse::default();
                            if reflection_preview || temple_b_red.is_some() || reset_without_tick {
                                keys = Keys::default();
                                input_source.discard_held();
                                input_restarted = true;
                            }
                            grab.reset();
                            terrain = picture(&room)?;
                            animation = Animation::at_entry(&room);
                            ended = false;
                            phone_dialogues = [None, None];
                            temple_phone_dialogue = None;
                            temple_theo_dialogue = None;
                            temple_badeline_dialogue = None;
                            second_badeline_dialogue = None;
                            third_badeline_dialogue = None;
                            fourth_badeline_dialogue = None;
                            cabin_dialogue = None;
                            temple_phone_prompt = false;
                            lobby_dialogue = None;
                            hallway_dialogue = None;
                            clutter_dialogue = None;
                            suite_dialogue = None;
                            roof_dialogue = None;
                            ending_dialogue = None;
                            player_visible = true;
                            dash_wait = 0;
                            dash_active = false;
                            coda = BridgeCoda::default();
                            city_results_age = None;
                            resort_results_age = None;
                            ridge_results_age = None;
                            shake = ShakeRng::default();
                            scene = dialogue
                                .as_ref()
                                .map(|assets| DialogueScene::new(assets, dialogue_kind));
                            next = Instant::now();
                            let label = if room.old_site_wake_frame().is_some() {
                                c"Strawberry debug | Old Site wake-up"
                            } else if room.mirror_entrance_facing().is_some() {
                                c"Strawberry debug | Mirror Temple entrance, Enter for dialogue"
                            } else {
                                title
                            };
                            unsafe { SDL_SetWindowTitle(window.0.as_ptr(), label.as_ptr()) };
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        if input_restarted {
            // Events rejected by this restarted drain must not leave the
            // adapter owning a hold the viewport never accepted.
            input_source.discard_held();
        }
        let now = Instant::now();
        if now >= next {
            if room_pause.active() {
                room_pause.draw(&renderer)?;
                next = now + FRAME;
                continue;
            }
            if let Some(p) = pause.as_mut() {
                p.draw(&renderer, &window, earned.is_some())?;
                next = now + FRAME;
                continue;
            }
            if ridge_first_camera && ridge_focused {
                // Consume only an already completed camera child, never the tick that ends it.
                if ridge_first_guide {
                    use strawberry_parity::room_run::RidgeGuideStep;
                    let edge =
                        room.advance_ridge_first_guide_scene(REFERENCE_DT, ridge_guide_second_stop);
                    let title = match edge {
                        RidgeGuideStep::FirstArrival => Some(
                            c"Strawberry preview | Cliffside guide arrived, R reset, Esc quit",
                        ),
                        RidgeGuideStep::HoldStarted => Some(
                            c"Strawberry preview | Cliffside guide waiting, R reset, Esc quit",
                        ),
                        RidgeGuideStep::SecondWalkStarted => Some(
                            c"Strawberry preview | Cliffside guide continuing, R reset, Esc quit",
                        ),
                        RidgeGuideStep::SecondArrival => Some(
                            c"Strawberry preview | Cliffside guide reached second stop, R reset, Esc quit",
                        ),
                        RidgeGuideStep::None => None,
                    };
                    if let Some(title) = title {
                        unsafe { SDL_SetWindowTitle(window.0.as_ptr(), title.as_ptr()) };
                    }
                }
                room.tick_ridge_level_camera(REFERENCE_DT);
                if ridge_station.continue_owned(&mut room, REFERENCE_DT)
                    && room.begin_ridge_level_camera(Renderer::follow_camera(&room))
                {
                    unsafe {
                        SDL_SetWindowTitle(
                            window.0.as_ptr(),
                            c"Strawberry preview | Gondola first camera pan, R reset, Esc quit"
                                .as_ptr(),
                        )
                    };
                }
            }
            let ridge_fresh = std::mem::take(&mut ridge_space_edge);
            let confirm = std::mem::take(&mut keys.confirm_edge);
            if campaign && exit.completed && confirm {
                exit.advance = true;
                return Ok(exit);
            }
            let dash_edge = std::mem::take(&mut keys.dash_edge);
            let crouch_dash_edge = std::mem::take(&mut keys.crouch_dash_edge);
            let input = keys.input();
            let raw_grab = [keys.left_shift, keys.right_shift];
            let grip = keys.grip(grab.active(raw_grab));
            let summit_step = summit_intro
                .as_mut()
                .filter(|_| !ended)
                .map(|intro| intro.advance(map, &mut room))
                .transpose()
                .map_err(|e| e.to_string())?;
            let summit_locked = summit_step.filter(|step| !step.accepts_input);
            if let Some(step) = summit_locked {
                let label = match step.event {
                    Some(SummitIntroEvent::Launch) => Some(c"Strawberry debug | Summit launch"),
                    Some(SummitIntroEvent::Handoff) => {
                        terrain = picture(&room)?;
                        animation = Animation::at_entry(&room);
                        Some(c"Strawberry debug | lvl_a-00")
                    }
                    Some(SummitIntroEvent::Land) => {
                        Some(c"Strawberry debug | Summit checkpoint landed")
                    }
                    Some(SummitIntroEvent::Unlock) => {
                        passage = Some(begin_summit(&mut room)?);
                        Some(c"Strawberry debug | Summit checkpoint ready")
                    }
                    None => None,
                };
                if let Some(label) = label {
                    unsafe { SDL_SetWindowTitle(window.0.as_ptr(), label.as_ptr()) };
                }
                animation.update(
                    Direction::Neutral,
                    matches!(
                        step.phase,
                        SummitIntroPhase::LandedDelay | SummitIntroPhase::Normal
                    ),
                    room.actor.horizontal_speed,
                    room.actor.vertical.speed,
                );
            } else if !ended && dash_active {
                let landed = room
                    .step_bridge_tutorial_dash()
                    .map_err(|e| e.to_string())?;
                room.advance_bridge_world(true, REFERENCE_DT, |min, max| shake.sample(min, max));
                animation.update(
                    Direction::Right,
                    landed,
                    room.actor.horizontal_speed,
                    room.actor.vertical.speed,
                );
                coda.step(room.bridge_tutorial_grounded());
                match coda.age {
                    Some(BridgeCoda::RISE_START) => unsafe {
                        SDL_SetWindowTitle(
                            window.0.as_ptr(),
                            c"Strawberry debug | Prologue end card".as_ptr(),
                        );
                    },
                    Some(BridgeCoda::EXIT) => {
                        ended = true;
                        exit.completed = true;
                        if campaign {
                            exit.advance = true;
                            return Ok(exit);
                        }
                        unsafe {
                            SDL_SetWindowTitle(
                                window.0.as_ptr(),
                                c"Strawberry debug | Prologue preview ends here, R reset".as_ptr(),
                            );
                        }
                    }
                    _ => {}
                }
            } else if !ended && scene.is_some() && room.bridge_rescue_frozen() {
                dash_wait = dash_wait.saturating_add(1);
                if dash_wait == DASH_PROMPT_TICKS {
                    unsafe {
                        SDL_SetWindowTitle(
                            window.0.as_ptr(),
                            c"Strawberry debug | Hold Up + Right, then press X to dash".as_ptr(),
                        );
                    }
                }
                if dash_wait >= DASH_PROMPT_TICKS
                    && dash_edge
                    && keys.up
                    && !keys.down
                    && input.direction == Direction::Right
                {
                    if !room.start_bridge_tutorial_dash() {
                        return Err("could not start the prologue dash lesson".into());
                    }
                    dash_active = true;
                    unsafe {
                        SDL_SetWindowTitle(
                            window.0.as_ptr(),
                            c"Strawberry debug | Dash lesson".as_ptr(),
                        );
                    }
                }
            } else if !ended && !reset_without_tick {
                let temple_b_before = temple_b_west
                    .filter(|_| temple_b_return)
                    .map(|spawn| {
                        let (anchor, status) =
                            temple_b_return_sample(&room, spawn, LifecycleEvent::Active)?;
                        Ok::<_, &'static str>((
                            status,
                            temple_b_position(&room)[1],
                            temple_b_has_west_support(&room, spawn[1], anchor),
                        ))
                    })
                    .transpose()?;
                let waking_before = room.old_site_wake_frame().is_some();
                let farewell_ready = room.farewell_talk_ready();
                let launching = room.farewell_launching();
                let farewell_facing = room.farewell_visit_facing();
                let cabin_before = room.epilogue_cabin_locked();
                let cabin_inside_before = room.epilogue_inside_cabin_locked();
                let cabin_textbox_before = room.epilogue_cabin_textbox_ready();
                let mirror_before = room.dream_mirror_cinematic();
                let badeline_before = room.badeline_intro_active();
                let lobby_before = room.resort_lobby_phase();
                let hallway_before = room.resort_hallway_phase();
                if confirm && room.resort_lobby_talk() {
                    unsafe {
                        SDL_SetWindowTitle(
                            window.0.as_ptr(),
                            c"Strawberry debug | Meeting Oshiro".as_ptr(),
                        )
                    };
                }
                if confirm && room.resort_clutter_talk(false) {
                    unsafe {
                        SDL_SetWindowTitle(
                            window.0.as_ptr(),
                            c"Strawberry debug | Meeting Oshiro in the Huge Mess".as_ptr(),
                        );
                    }
                }
                let keys_before = room.resort_key_count();
                let unlock_before = room.resort_lock_opening();
                let clutter_press_before = room.resort_clutter_press_locked();
                let clutter_controls_before = room.resort_clutter_controls_locked();
                let suite_controls_before = room.resort_suite_locked();
                let roof_controls_before = room.resort_rooftop_locked();
                let gondola_before = room.gondola_phase();
                if confirm {
                    room.gondola_cue();
                }
                let ending_approach_before = room.resort_ending_approach_active();
                let ending_fall_before = room.resort_ending_collapsing();
                let ending_exit_before = room.resort_ending_exit_running();
                let ending_wipe_before = room.resort_exit_wipe_age().is_some();
                let ending_boundary_before = room.resort_ending_at_preview_boundary();
                let phone_before = room
                    .old_site_phone_state()
                    .is_some_and(|(_, active, _)| active);
                let city_before = room.city_campfire_phase();
                let theo_before = room.mirror_theo_locked();
                let temple_badeline_before = room.temple_badeline_intro_locked();
                let temple_badeline_second_before = room.temple_badeline_second_locked();
                let temple_badeline_third_before = room.temple_badeline_third_locked();
                let temple_badeline_fourth_before = room.temple_badeline_fourth_locked();
                let temple_talk = dash_edge
                    && dialogue_kind == DialogueKind::MirrorEntrance
                    && room.begin_mirror_phone();
                if temple_talk {
                    temple_phone_prompt = false;
                    unsafe {
                        SDL_SetWindowTitle(
                            window.0.as_ptr(),
                            c"Strawberry debug | Mirror Temple phone, Enter for dialogue".as_ptr(),
                        )
                    };
                }
                let (row, phase) = if room.has_ordinary_dash() {
                    if confirm {
                        room.confirm_respawn();
                    }
                    let buttons = DashButtons {
                        ordinary: DashInput {
                            pressed: dash_edge && !temple_talk,
                            held: keys.dash && !temple_talk,
                        },
                        crouch: DashInput {
                            pressed: crouch_dash_edge,
                            held: keys.crouch_dash,
                        },
                    };
                    if let Some(passage) = &mut passage {
                        passage.step(&mut room, map, input, grip, buttons)
                    } else {
                        room.step_with_dash_buttons_lifecycle(map, input, grip, buttons)
                    }
                    .map_err(|e| e.to_string())?
                } else if room.has_fall_lifecycle() {
                    let (row, phase, dt) = if scene.is_some() {
                        room.step_prologue_bridge(map, input, grip)
                            .map_err(|e| e.to_string())?
                    } else {
                        let (row, phase) = room
                            .step_playable_lifecycle(map, input, grip)
                            .map_err(|e| e.to_string())?;
                        (row, phase, REFERENCE_DT)
                    };
                    let actor_present = !matches!(
                        phase,
                        LifecycleEvent::Died | LifecycleEvent::Absent | LifecycleEvent::Spawned
                    );
                    room.advance_bridge_world(actor_present, dt, |min, max| shake.sample(min, max));
                    (row, phase)
                } else if let Some(scene) = &mut scene {
                    let row = room
                        .step_with_story(input, grip)
                        .ok_or("invalid story room motion")?;
                    scene.advance(&mut room, confirm)?;
                    (row, LifecycleEvent::Active)
                } else {
                    (
                        room.step_with_grip(input, grip)
                            .ok_or("invalid room motion")?,
                        LifecycleEvent::Active,
                    )
                };
                if let Some(session) = &core_session {
                    if phase != LifecycleEvent::Active {
                        session.retire(&mut room);
                    }
                    if let Some(permit) = core_right_permit.take() {
                        if phase == LifecycleEvent::Active
                            && row.side_exit.is_none()
                            && input.direction == Direction::Right
                            && core_preview_focused
                        {
                            if let Some(selection) = session.admit_input(&mut room, permit) {
                                let title = CString::new(format!(
                                    "Core A preview policy {} | {} | actor {} visit {}",
                                    selection.assists.name(),
                                    room.name,
                                    selection.actor,
                                    selection.visit
                                ))
                                .map_err(|_| "invalid Core A preview session title")?;
                                unsafe { SDL_SetWindowTitle(window.0.as_ptr(), title.as_ptr()) };
                            }
                        }
                    }
                }
                let temple_b_stop = if let Some([west, floor]) = temple_b_west {
                    if room.name != "lvl_a-00" || row.left_bounds || row.side_exit.is_some() {
                        return Err("Mirror Temple B preview crossed its supported room".into());
                    }
                    let spawn = [west, floor];
                    let position = temple_b_position(&room);
                    if let Some((before, previous_y, previously_supported)) = temple_b_before {
                        let (anchor, status) = temple_b_return_sample(&room, spawn, phase)?;
                        let mut stop = temple_b_course.observe(
                            before.dash,
                            status,
                            position[1] < previous_y,
                            row.motion.blocked_y,
                            temple_b_has_west_support(&room, floor, anchor),
                            dash_edge
                                && !crouch_dash_edge
                                && input.direction == Direction::Right
                                && previously_supported
                                && before.phase == TempleBFirstRedPhase::Ready
                                && before.dash_charged
                                && !status.dash_charged,
                        );
                        if stop == TempleBRedStop::Continue {
                            if temple_b_course == TempleBReturnCourse::Approach {
                                stop = temple_b_red_stop(spawn, anchor, position, phase, false)?;
                            } else {
                                let [x, y] = position.map(i64::from);
                                let [west, floor] = spawn.map(i64::from);
                                if !(west - 34..=i64::from(anchor) + 4).contains(&x)
                                    || !(floor - 98..=floor + 40).contains(&y)
                                {
                                    stop = TempleBRedStop::ReturnBoundary;
                                }
                            }
                        }
                        Some(stop)
                    } else {
                        let [anchor, _] = room
                            .temple_b_first_red_anchor()
                            .ok_or("Mirror Temple B preview lost its first actor")?;
                        Some(temple_b_red_stop(
                            spawn,
                            anchor,
                            position,
                            phase,
                            room.temple_b_first_red_held(),
                        )?)
                    }
                } else {
                    None
                };
                if phase != LifecycleEvent::Active {
                    heart_cue.invalidate_live_contact(&mut room);
                    if room.retire_old_site_registration() {
                        earned = None;
                        registration = None;
                    }
                } else if let Some(run) = registration {
                    if let Some(receipt) = room.finish_old_site_registration(run) {
                        earned = Some(receipt);
                    }
                }
                if dialogue_kind == DialogueKind::Gravestone {
                    if let Some(dialogue) = &mut scene {
                        dialogue.advance(&mut room, confirm)?;
                    }
                    let label = if confirm && farewell_ready && room.begin_farewell_visit() {
                        Some(c"Strawberry debug | Farewell, gravestone walk")
                    } else if !launching && room.farewell_launching() {
                        Some(c"Strawberry debug | Farewell, launch")
                    } else if farewell_ready != room.farewell_talk_ready() {
                        Some(if farewell_ready {
                            c"Strawberry debug | Farewell, lvl_intro-01-future"
                        } else {
                            c"Strawberry debug | Farewell, Enter to talk"
                        })
                    } else if farewell_facing != room.farewell_visit_facing()
                        && room.farewell_visit_facing() == Some(Direction::Right)
                    {
                        Some(c"Strawberry debug | Farewell, Enter for dialogue")
                    } else if farewell_facing.is_some() && room.farewell_visit_facing().is_none() {
                        Some(c"Strawberry debug | Farewell, controls restored")
                    } else {
                        None
                    };
                    if let Some(label) = label {
                        unsafe { SDL_SetWindowTitle(window.0.as_ptr(), label.as_ptr()) };
                    }
                }
                if !cabin_before && room.epilogue_cabin_locked() {
                    unsafe {
                        SDL_SetWindowTitle(
                            window.0.as_ptr(),
                            c"Strawberry debug | Epilogue cabin controls locked".as_ptr(),
                        )
                    };
                }
                if !cabin_inside_before && room.epilogue_inside_cabin_locked() {
                    unsafe {
                        SDL_SetWindowTitle(
                            window.0.as_ptr(),
                            c"Strawberry debug | Epilogue cabin interior controls locked".as_ptr(),
                        )
                    };
                }
                if !cabin_textbox_before && room.epilogue_cabin_textbox_ready() {
                    unsafe {
                        SDL_SetWindowTitle(
                            window.0.as_ptr(),
                            c"Strawberry debug | Epilogue cabin first textbox cue".as_ptr(),
                        )
                    };
                }
                if let Some(content) = cabin_content.filter(|_| room.epilogue_cabin_textbox_ready())
                {
                    let kind = DialogueKind::EpilogueCabin;
                    if cabin_assets.get().is_none() {
                        let _ = cabin_assets.set(DialogueAssets::load(&renderer, content, kind)?);
                    }
                    let assets = cabin_assets
                        .get()
                        .ok_or("missing Epilogue cabin dialogue")?;
                    let dialogue =
                        cabin_dialogue.get_or_insert_with(|| DialogueScene::new(assets, kind));
                    let before = dialogue.cabin_boundary();
                    dialogue.advance(&mut room, confirm)?;
                    let after = dialogue.cabin_boundary();
                    if before != after {
                        if after == Some(9) {
                            room.dispatch_epilogue_oshiro_enters(map)
                                .ok_or("could not dispatch the Epilogue cabin reposition")?;
                        }
                        let title = match after {
                            Some(0) => c"Strawberry debug | Epilogue cabin first textbox ready",
                            Some(1) => c"Strawberry debug | Epilogue cabin second page boundary",
                            Some(9) => c"Strawberry debug | Epilogue cabin reposition",
                            Some(10) => c"Strawberry debug | Epilogue cabin left response",
                            Some(11) => c"Strawberry debug | Epilogue cabin reply",
                            Some(12) => c"Strawberry debug | Epilogue cabin next reply",
                            Some(13) => c"Strawberry debug | Epilogue cabin page 13",
                            Some(14) => c"Strawberry debug | Epilogue cabin page 14",
                            Some(15) => c"Strawberry debug | Epilogue cabin page 15",
                            Some(16) => c"Strawberry debug | Epilogue cabin page 16",
                            Some(17) => c"Strawberry debug | Epilogue cabin page 17",
                            Some(18) => c"Strawberry debug | Epilogue cabin page 18",
                            Some(19) => c"Strawberry debug | Epilogue cabin page 19",
                            Some(20) => c"Strawberry debug | Epilogue cabin page 20",
                            Some(21) => c"Strawberry debug | Epilogue cabin page 21",
                            Some(22) => c"Strawberry debug | Epilogue cabin page 22",
                            Some(23) => c"Strawberry debug | Epilogue cabin page 23",
                            Some(24) => c"Strawberry debug | Epilogue cabin page 24",
                            Some(25) => c"Strawberry debug | Epilogue cabin page 25",
                            Some(26) => c"Strawberry debug | Epilogue cabin page 26",
                            _ => c"Strawberry debug | Epilogue cabin first textbox cue",
                        };
                        unsafe { SDL_SetWindowTitle(window.0.as_ptr(), title.as_ptr()) };
                    }
                }
                if row.motion.jumped && row.motion.before_move_grounded && room.has_ordinary_dash()
                {
                    if let Some(audio) = &audio {
                        if let Err(error) = audio.cue(local_audio::Cue::Jump) {
                            eprintln!("Strawberry local audio: {error}");
                        }
                    }
                }
                player_visible = !matches!(phase, LifecycleEvent::Died | LifecycleEvent::Absent);
                match phase {
                    LifecycleEvent::Active => animation.update(
                        room.mirror_entrance_facing()
                            .or_else(|| room.temple_descent_facing())
                            .or_else(|| room.farewell_visit_facing())
                            .or_else(|| room.mirror_phone_facing())
                            .or_else(|| room.mirror_theo_facing())
                            .or_else(|| room.gondola_facing())
                            .or_else(|| room.city_campfire_facing())
                            .or_else(|| room.badeline_intro_facing())
                            .or_else(|| room.old_site_phone_facing())
                            .or_else(|| {
                                cabin_dialogue
                                    .as_ref()
                                    .and_then(DialogueScene::cabin_facing)
                            })
                            .unwrap_or(input.direction),
                        row.motion.before_move_grounded && !row.motion.jumped,
                        room.actor.horizontal_speed,
                        room.actor.vertical.speed,
                    ),
                    LifecycleEvent::Died => unsafe {
                        let death = if room.is_badeline_respawn() {
                            c"Strawberry debug | Badeline caught up"
                        } else if room.is_rooftop_respawn() {
                            c"Strawberry debug | Oshiro caught up"
                        } else if room.is_temple_crystal_respawn() {
                            if map.name == "7-Summit" {
                                c"Strawberry debug | Hit Summit crystal"
                            } else {
                                c"Strawberry debug | Hit Temple crystal"
                            }
                        } else if room.is_dust_respawn() {
                            c"Strawberry debug | Hit resort dust"
                        } else if room.is_fall_respawn() {
                            c"Strawberry debug | Fell"
                        } else {
                            c"Strawberry debug | Spikes"
                        };
                        SDL_SetWindowTitle(window.0.as_ptr(), death.as_ptr());
                    },
                    LifecycleEvent::Spawned => {
                        grab.reset();
                        animation = Animation::default();
                        unsafe {
                            SDL_SetWindowTitle(
                                window.0.as_ptr(),
                                c"Strawberry debug | Respawning".as_ptr(),
                            )
                        };
                    }
                    LifecycleEvent::ControlsReady => unsafe {
                        let ready = if room.temple_void_wake_released() {
                            c"Strawberry debug | Mirror Temple wake controls restored"
                        } else if room.temple_descent_released() {
                            c"Strawberry debug | Mirror Temple descent controls restored"
                        } else {
                            title
                        };
                        SDL_SetWindowTitle(window.0.as_ptr(), ready.as_ptr());
                    },
                    LifecycleEvent::Absent | LifecycleEvent::Recovering => {}
                }
                if matches!(
                    dialogue_kind,
                    DialogueKind::Campfire | DialogueKind::Badeline | DialogueKind::MirrorEntrance
                ) {
                    if let Some(scene) = &mut scene {
                        let temple_before = room.mirror_entrance_facing().is_some();
                        scene.advance(&mut room, confirm)?;
                        if temple_before && room.mirror_entrance_facing().is_none() {
                            unsafe {
                                SDL_SetWindowTitle(
                                    window.0.as_ptr(),
                                    c"Strawberry debug | Mirror Temple controls restored".as_ptr(),
                                );
                            }
                        }
                    }
                }
                if room.mirror_phone_facing().is_some() {
                    let kind = DialogueKind::MirrorPhone;
                    if temple_phone_assets.get().is_none() {
                        let content = story_path.ok_or("missing Mirror Temple phone content")?;
                        let _ = temple_phone_assets
                            .set(DialogueAssets::load(&renderer, content, kind)?);
                    }
                    let assets = temple_phone_assets
                        .get()
                        .ok_or("missing Mirror Temple phone dialogue")?;
                    let dialogue = temple_phone_dialogue
                        .get_or_insert_with(|| DialogueScene::new(assets, kind));
                    dialogue.advance(&mut room, confirm)?;
                    if room.mirror_phone_facing().is_none() {
                        temple_phone_dialogue = None;
                        unsafe {
                            SDL_SetWindowTitle(
                                window.0.as_ptr(),
                                c"Strawberry debug | Mirror Temple phone finished, controls restored".as_ptr(),
                            )
                        };
                    }
                } else if dialogue_kind == DialogueKind::MirrorEntrance {
                    let prompt = room.mirror_phone_ready();
                    if prompt != temple_phone_prompt {
                        temple_phone_prompt = prompt;
                        let status = if prompt {
                            c"Strawberry debug | X to talk at the phone"
                        } else {
                            title
                        };
                        if phase == LifecycleEvent::Active {
                            unsafe { SDL_SetWindowTitle(window.0.as_ptr(), status.as_ptr()) };
                        }
                    }
                }
                if !temple_badeline_second_before && room.temple_badeline_second_locked() {
                    unsafe {
                        SDL_SetWindowTitle(
                            window.0.as_ptr(),
                            c"Strawberry debug | Mirror Temple second Badeline controls locked"
                                .as_ptr(),
                        )
                    };
                }
                if temple_badeline_second_before && !room.temple_badeline_second_locked() {
                    unsafe {
                        SDL_SetWindowTitle(
                            window.0.as_ptr(),
                            c"Strawberry debug | Mirror Temple second Badeline controls restored"
                                .as_ptr(),
                        )
                    };
                }
                if !temple_badeline_fourth_before && room.temple_badeline_fourth_locked() {
                    unsafe {
                        SDL_SetWindowTitle(
                            window.0.as_ptr(),
                            c"Strawberry debug | Mirror Temple fourth Badeline controls locked"
                                .as_ptr(),
                        )
                    };
                }
                if !temple_badeline_third_before && room.temple_badeline_third_locked() {
                    unsafe {
                        SDL_SetWindowTitle(
                            window.0.as_ptr(),
                            c"Strawberry debug | Mirror Temple third Badeline controls locked"
                                .as_ptr(),
                        )
                    };
                }
                if temple_badeline_third_before && !room.temple_badeline_third_locked() {
                    unsafe {
                        SDL_SetWindowTitle(
                            window.0.as_ptr(),
                            c"Strawberry debug | Mirror Temple third Badeline controls restored"
                                .as_ptr(),
                        )
                    };
                }
                if let Some(content) = story_path.filter(|_| room.temple_badeline_third_dialogue())
                {
                    let kind = DialogueKind::TempleBadelineThird;
                    if third_badeline_assets.get().is_none() {
                        let _ = third_badeline_assets
                            .set(DialogueAssets::load(&renderer, content, kind)?);
                    }
                    let assets = third_badeline_assets
                        .get()
                        .ok_or("missing third Temple Badeline dialogue")?;
                    let dialogue = third_badeline_dialogue.get_or_insert_with(|| {
                        unsafe {
                            SDL_SetWindowTitle(
                                window.0.as_ptr(),
                                c"Strawberry debug | Mirror Temple third Badeline dialogue"
                                    .as_ptr(),
                            )
                        };
                        DialogueScene::new(assets, kind)
                    });
                    dialogue.advance(&mut room, confirm)?;
                    if !room.temple_badeline_third_dialogue() {
                        third_badeline_dialogue = None;
                    }
                }
                if let Some(content) = story_path.filter(|_| room.temple_badeline_second_dialogue())
                {
                    let kind = DialogueKind::TempleBadelineSecond;
                    if second_badeline_assets.get().is_none() {
                        let _ = second_badeline_assets
                            .set(DialogueAssets::load(&renderer, content, kind)?);
                    }
                    let assets = second_badeline_assets
                        .get()
                        .ok_or("missing second Temple Badeline dialogue")?;
                    let dialogue = second_badeline_dialogue.get_or_insert_with(|| {
                        unsafe {
                            SDL_SetWindowTitle(
                                window.0.as_ptr(),
                                c"Strawberry debug | Mirror Temple second Badeline dialogue"
                                    .as_ptr(),
                            )
                        };
                        DialogueScene::new(assets, kind)
                    });
                    dialogue.advance(&mut room, confirm)?;
                    if !room.temple_badeline_second_dialogue() {
                        second_badeline_dialogue = None;
                    }
                }
                if temple_badeline_fourth_before && !room.temple_badeline_fourth_locked() {
                    unsafe {
                        SDL_SetWindowTitle(
                            window.0.as_ptr(),
                            c"Strawberry debug | Mirror Temple fourth Badeline controls restored"
                                .as_ptr(),
                        )
                    };
                }
                if let Some(content) = story_path.filter(|_| room.temple_badeline_fourth_dialogue())
                {
                    let kind = DialogueKind::TempleBadelineFourth;
                    if fourth_badeline_assets.get().is_none() {
                        let _ = fourth_badeline_assets
                            .set(DialogueAssets::load(&renderer, content, kind)?);
                    }
                    let assets = fourth_badeline_assets
                        .get()
                        .ok_or("missing fourth Temple Badeline dialogue")?;
                    let dialogue = fourth_badeline_dialogue.get_or_insert_with(|| {
                        unsafe {
                            SDL_SetWindowTitle(
                                window.0.as_ptr(),
                                c"Strawberry debug | Mirror Temple fourth Badeline dialogue"
                                    .as_ptr(),
                            )
                        };
                        DialogueScene::new(assets, kind)
                    });
                    dialogue.advance(&mut room, confirm)?;
                    if !room.temple_badeline_fourth_dialogue() {
                        fourth_badeline_dialogue = None;
                    }
                }
                if !temple_badeline_before && room.temple_badeline_intro_locked() {
                    unsafe {
                        SDL_SetWindowTitle(
                            window.0.as_ptr(),
                            c"Strawberry debug | Mirror Temple Badeline controls locked".as_ptr(),
                        );
                    }
                }
                if temple_badeline_before && !room.temple_badeline_intro_locked() {
                    unsafe {
                        SDL_SetWindowTitle(
                            window.0.as_ptr(),
                            c"Strawberry debug | Mirror Temple Badeline controls restored".as_ptr(),
                        )
                    };
                }
                if room.temple_badeline_intro_dialogue() {
                    let kind = DialogueKind::TempleBadeline;
                    if temple_badeline_assets.get().is_none() {
                        let content = story_path.ok_or("missing Temple Badeline content")?;
                        let _ = temple_badeline_assets
                            .set(DialogueAssets::load(&renderer, content, kind)?);
                    }
                    let assets = temple_badeline_assets
                        .get()
                        .ok_or("missing Temple Badeline dialogue")?;
                    let dialogue = temple_badeline_dialogue.get_or_insert_with(|| {
                        unsafe {
                            SDL_SetWindowTitle(
                                window.0.as_ptr(),
                                c"Strawberry debug | Mirror Temple Badeline dialogue".as_ptr(),
                            )
                        };
                        DialogueScene::new(assets, kind)
                    });
                    dialogue.advance(&mut room, confirm)?;
                    if !room.temple_badeline_intro_dialogue() {
                        temple_badeline_dialogue = None;
                    }
                }
                if !theo_before && room.mirror_theo_locked() {
                    unsafe {
                        SDL_SetWindowTitle(
                            window.0.as_ptr(),
                            c"Strawberry debug | Theo mirror approach".as_ptr(),
                        )
                    };
                } else if theo_before && !room.mirror_theo_locked() {
                    unsafe {
                        SDL_SetWindowTitle(
                            window.0.as_ptr(),
                            c"Strawberry debug | Theo mirror scene finished, controls restored"
                                .as_ptr(),
                        )
                    };
                }
                if room.mirror_theo_dialogue() {
                    let kind = DialogueKind::MirrorTheo;
                    if temple_theo_assets.get().is_none() {
                        let content = story_path.ok_or("missing Theo mirror content")?;
                        let _ =
                            temple_theo_assets.set(DialogueAssets::load(&renderer, content, kind)?);
                    }
                    let assets = temple_theo_assets
                        .get()
                        .ok_or("missing Theo mirror dialogue")?;
                    let dialogue = temple_theo_dialogue.get_or_insert_with(|| {
                        unsafe {
                            SDL_SetWindowTitle(
                                window.0.as_ptr(),
                                c"Strawberry debug | Theo in the mirror, Enter for dialogue"
                                    .as_ptr(),
                            )
                        };
                        DialogueScene::new(assets, kind)
                    });
                    dialogue.advance(&mut room, confirm)?;
                    if !room.mirror_theo_dialogue() {
                        temple_theo_dialogue = None;
                    }
                }
                use strawberry_parity::room_run::CityCampfirePhase;
                if waking_before && room.old_site_wake_frame().is_none() {
                    unsafe {
                        SDL_SetWindowTitle(window.0.as_ptr(), title.as_ptr());
                    }
                }
                if room.resort_lobby_phase() == Some(LobbyPhase::Dialogue) {
                    if lobby_assets.get().is_none() {
                        let Some(SceneContent::Resort(content)) = story_content.as_ref() else {
                            return Err("missing resort lobby content".into());
                        };
                        let assets = DialogueAssets::load(&renderer, content, DialogueKind::Lobby)?;
                        let _ = lobby_assets.set(assets);
                        unsafe {
                            SDL_SetWindowTitle(
                                window.0.as_ptr(),
                                c"Strawberry debug | Oshiro dialogue, Enter to continue".as_ptr(),
                            )
                        };
                    }
                    let assets = lobby_assets.get().ok_or("missing resort lobby dialogue")?;
                    let dialogue = lobby_dialogue
                        .get_or_insert_with(|| DialogueScene::new(assets, DialogueKind::Lobby));
                    dialogue.advance(&mut room, confirm)?;
                }
                if lobby_before != Some(LobbyPhase::Open)
                    && room.resort_lobby_phase() == Some(LobbyPhase::Open)
                {
                    unsafe {
                        SDL_SetWindowTitle(
                            window.0.as_ptr(),
                            c"Strawberry debug | Oshiro opened the lobby door".as_ptr(),
                        )
                    };
                }
                if let Some(section) = room.resort_hallway_dialogue() {
                    let index = usize::from(section);
                    let cell = &hallway_assets[index];
                    if cell.get().is_none() {
                        let Some(SceneContent::Resort(content)) = story_content.as_ref() else {
                            return Err("missing resort hallway content".into());
                        };
                        let assets = DialogueAssets::load(
                            &renderer,
                            content,
                            DialogueKind::ResortHallway(section),
                        )?;
                        let _ = cell.set(assets);
                    }
                    if hallway_before != Some(LobbyPhase::Dialogue) {
                        unsafe {
                            SDL_SetWindowTitle(
                                window.0.as_ptr(),
                                c"Strawberry debug | Oshiro hallway dialogue, Enter to continue"
                                    .as_ptr(),
                            );
                        }
                    }
                    let assets = cell.get().ok_or("missing resort hallway dialogue")?;
                    if hallway_dialogue
                        .as_ref()
                        .is_none_or(|(current, _)| *current != index)
                    {
                        hallway_dialogue = Some((
                            index,
                            DialogueScene::new(assets, DialogueKind::ResortHallway(section)),
                        ));
                    }
                    if let Some((_, scene)) = &mut hallway_dialogue {
                        scene.advance(&mut room, confirm)?;
                    }
                } else if hallway_before == Some(LobbyPhase::Leaving)
                    && room.resort_hallway_phase() == Some(LobbyPhase::Open)
                {
                    hallway_dialogue = None;
                    unsafe {
                        SDL_SetWindowTitle(window.0.as_ptr(), title.as_ptr());
                    }
                }
                if let Some(section) = room.resort_clutter_dialogue() {
                    let index = usize::from(section);
                    let cell = &clutter_assets[index];
                    if cell.get().is_none() {
                        let Some(SceneContent::Resort(content)) = story_content.as_ref() else {
                            return Err("missing Huge Mess dialogue content".into());
                        };
                        let assets = DialogueAssets::load(
                            &renderer,
                            content,
                            DialogueKind::HugeMess(section),
                        )?;
                        let _ = cell.set(assets);
                    }
                    let assets = cell.get().ok_or("missing Huge Mess dialogue")?;
                    if clutter_dialogue
                        .as_ref()
                        .is_none_or(|(current, _)| *current != index)
                    {
                        clutter_dialogue = Some((
                            index,
                            DialogueScene::new(assets, DialogueKind::HugeMess(section)),
                        ));
                        unsafe {
                            SDL_SetWindowTitle(
                                window.0.as_ptr(),
                                c"Strawberry debug | Huge Mess dialogue, Enter to continue"
                                    .as_ptr(),
                            );
                        }
                    }
                    if let Some((_, scene)) = &mut clutter_dialogue {
                        scene.advance(&mut room, confirm)?;
                    }
                } else {
                    clutter_dialogue = None;
                }
                if clutter_controls_before && !room.resort_clutter_controls_locked() {
                    unsafe { SDL_SetWindowTitle(window.0.as_ptr(), title.as_ptr()) };
                }
                if room.resort_suite_dialogue() {
                    let kind = DialogueKind::ResortSuite;
                    if suite_assets.get().is_none() {
                        let Some(SceneContent::Resort(content)) = story_content.as_ref() else {
                            return Err("missing suite dialogue content".into());
                        };
                        let _ = suite_assets.set(DialogueAssets::load(&renderer, content, kind)?);
                        unsafe {
                            SDL_SetWindowTitle(
                                window.0.as_ptr(),
                                c"Strawberry debug | Resort suite dialogue, Enter to continue"
                                    .as_ptr(),
                            )
                        };
                    }
                    let data = suite_assets.get().ok_or("missing suite assets")?;
                    let scene =
                        suite_dialogue.get_or_insert_with(|| DialogueScene::new(data, kind));
                    scene.advance(&mut room, confirm)?;
                } else {
                    suite_dialogue = None;
                }
                if suite_controls_before && !room.resort_suite_locked() {
                    unsafe {
                        SDL_SetWindowTitle(
                            window.0.as_ptr(),
                            c"Strawberry debug | Resort suite controls restored".as_ptr(),
                        )
                    };
                }
                let gondola_after = room.gondola_phase();
                if ridge_first {
                    if ridge_first_camera {
                        if phase == LifecycleEvent::Spawned {
                            ridge_station = ridge_first_page::Station::default();
                            ridge_space_edge = false;
                        }
                        if phase == LifecycleEvent::Active {
                            room.update_ridge_npc();
                        }
                    }
                    ridge_station.observe(gondola_before, &room);
                }
                if gondola_before != gondola_after {
                    use strawberry_parity::room_run::GondolaPhase;
                    let status = match gondola_after {
                        GondolaPhase::Exploring => title,
                        GondolaPhase::Approach => c"Strawberry debug | Gondola approach",
                        GondolaPhase::Waiting if ridge_first => {
                            c"Strawberry preview | Gondola parked, first page revealing"
                        }
                        GondolaPhase::Waiting => {
                            c"Strawberry debug | Gondola parked, Enter to continue"
                        }
                        GondolaPhase::SteppingAside => c"Strawberry debug | Gondola stepping aside",
                        GondolaPhase::Aside => {
                            c"Strawberry debug | Gondola aside, Enter to continue"
                        }
                        GondolaPhase::Boarding => c"Strawberry debug | Gondola boarding",
                        GondolaPhase::Departure => {
                            c"Strawberry debug | Gondola ready, Enter to ride"
                        }
                        GondolaPhase::Riding => c"Strawberry debug | Gondola first ride",
                        GondolaPhase::Center => {
                            c"Strawberry debug | Gondola midpoint, Enter to breathe"
                        }
                        GondolaPhase::Breathing => {
                            c"Strawberry debug | Hold Space to rise, release to fall"
                        }
                        GondolaPhase::BreathComplete => {
                            c"Strawberry debug | Breathing trial complete, Enter to ride"
                        }
                        GondolaPhase::RidingFar => c"Strawberry debug | Gondola second ride",
                        GondolaPhase::Docking => c"Strawberry debug | Gondola docking",
                        GondolaPhase::FarDock => {
                            c"Strawberry debug | Gondola far dock, Enter to walk off"
                        }
                        GondolaPhase::Disembarking => c"Strawberry debug | Walking off the gondola",
                        GondolaPhase::OnShore => {
                            c"Strawberry debug | Golden Ridge shore, Enter to continue"
                        }
                        GondolaPhase::SteppingBack => {
                            c"Strawberry debug | Golden Ridge farewell step"
                        }
                        GondolaPhase::Finished => c"Strawberry debug | Golden Ridge exit wipe",
                    };
                    unsafe { SDL_SetWindowTitle(window.0.as_ptr(), status.as_ptr()) };
                }
                if room.resort_rooftop_dialogue() {
                    let kind = DialogueKind::ResortRooftop;
                    if roof_assets.get().is_none() {
                        let Some(SceneContent::Resort(content)) = story_content.as_ref() else {
                            return Err("missing rooftop dialogue content".into());
                        };
                        let _ = roof_assets.set(DialogueAssets::load(&renderer, content, kind)?);
                        unsafe {
                            SDL_SetWindowTitle(
                                window.0.as_ptr(),
                                c"Strawberry debug | Rooftop dialogue, Enter to continue".as_ptr(),
                            )
                        };
                    }
                    let data = roof_assets.get().ok_or("missing rooftop assets")?;
                    let scene = roof_dialogue.get_or_insert_with(|| DialogueScene::new(data, kind));
                    scene.advance(&mut room, confirm)?;
                } else {
                    roof_dialogue = None;
                }
                if roof_controls_before && !room.resort_rooftop_locked() {
                    unsafe {
                        SDL_SetWindowTitle(
                            window.0.as_ptr(),
                            c"Strawberry debug | Rooftop pursuit preview".as_ptr(),
                        )
                    };
                }
                if ending_approach_before && !room.resort_ending_approach_active() {
                    unsafe {
                        SDL_SetWindowTitle(
                            window.0.as_ptr(),
                            c"Strawberry debug | Resort ending approach preview".as_ptr(),
                        )
                    };
                }
                let ending_kind = if room.resort_ending_dialogue() {
                    Some((
                        0,
                        DialogueKind::ResortEnding,
                        c"Strawberry debug | Resort ending dialogue, Enter to continue",
                    ))
                } else if room.resort_farewell_dialogue() {
                    Some((
                        1,
                        DialogueKind::ResortFarewell,
                        c"Strawberry debug | Resort farewell dialogue, Enter to continue",
                    ))
                } else {
                    None
                };
                if let Some((index, kind, title)) = ending_kind {
                    let assets = &ending_assets[index];
                    if assets.get().is_none() {
                        let Some(SceneContent::Resort(content)) = story_content.as_ref() else {
                            return Err("missing Resort ending dialogue content".into());
                        };
                        let _ = assets.set(DialogueAssets::load(&renderer, content, kind)?);
                    }
                    let data = assets.get().ok_or("missing Resort ending assets")?;
                    if ending_dialogue
                        .as_ref()
                        .is_none_or(|(current, _)| *current != index)
                    {
                        ending_dialogue = Some((index, DialogueScene::new(data, kind)));
                        unsafe { SDL_SetWindowTitle(window.0.as_ptr(), title.as_ptr()) };
                    }
                    if let Some((_, scene)) = &mut ending_dialogue {
                        let impact_before = room.resort_ending_impact_active();
                        scene.advance(&mut room, confirm)?;
                        if !impact_before && room.resort_ending_impact_active() {
                            unsafe {
                                SDL_SetWindowTitle(
                                    window.0.as_ptr(),
                                    c"Strawberry debug | Resort roof impact cue".as_ptr(),
                                )
                            };
                        }
                    }
                } else {
                    ending_dialogue = None;
                }
                let collapse_status = if !ending_fall_before && room.resort_ending_collapsing() {
                    Some(c"Strawberry debug | Resort roof collapse")
                } else if ending_fall_before && room.resort_ending_on_lower_floor() {
                    Some(c"Strawberry debug | Resort ending landing preview")
                } else if !ending_wipe_before && room.resort_exit_wipe_age().is_some() {
                    Some(c"Strawberry debug | Resort spotlight begins")
                } else if !ending_exit_before && room.resort_ending_exit_running() {
                    Some(c"Strawberry debug | Resort ending exit run")
                } else if !ending_boundary_before && room.resort_ending_at_preview_boundary() {
                    Some(c"Strawberry debug | Resort ending exit preview boundary")
                } else {
                    None
                };
                if let Some(label) = collapse_status {
                    unsafe { SDL_SetWindowTitle(window.0.as_ptr(), label.as_ptr()) };
                }
                let keys_after = room.resort_key_count();
                let clutter_press_after = room.resort_clutter_press_locked();
                if clutter_press_before != clutter_press_after {
                    let status = if clutter_press_after {
                        c"Strawberry debug | Resort color switch pressed"
                    } else {
                        c"Strawberry debug | Resort color switch released controls"
                    };
                    unsafe { SDL_SetWindowTitle(window.0.as_ptr(), status.as_ptr()) };
                }
                if let Some(audio) = &audio {
                    for (cue, fired) in [
                        (local_audio::Cue::KeyCollected, keys_after > keys_before),
                        (
                            local_audio::Cue::ResortUnlock,
                            !unlock_before && room.resort_lock_opening(),
                        ),
                    ] {
                        if fired {
                            if let Err(error) = audio.cue(cue) {
                                eprintln!("Strawberry local audio: {error}");
                            }
                        }
                    }
                }

                if keys_after != keys_before {
                    let status = if keys_after > keys_before {
                        if map.name == "5-MirrorTemple" {
                            c"Strawberry debug | Mirror Temple key collected"
                        } else {
                            c"Strawberry debug | Resort key collected"
                        }
                    } else if map.name == "5-MirrorTemple" {
                        c"Strawberry debug | Mirror Temple key used"
                    } else {
                        c"Strawberry debug | Resort lock opened"
                    };
                    unsafe { SDL_SetWindowTitle(window.0.as_ptr(), status.as_ptr()) };
                }
                let badeline_after = room.badeline_intro_active();
                if badeline_before != badeline_after {
                    let status = if badeline_after {
                        c"Strawberry debug | Old Site introduction, Enter for dialogue"
                    } else {
                        c"Strawberry debug | Old Site introduction finished"
                    };
                    unsafe {
                        SDL_SetWindowTitle(window.0.as_ptr(), status.as_ptr());
                    }
                }
                let mirror_after = room.dream_mirror_cinematic();
                if mirror_after && !mirror_before {
                    if let Some(audio) = &audio {
                        if let Err(error) = audio.cue(local_audio::Cue::MirrorStart) {
                            eprintln!("Strawberry local audio: {error}");
                        }
                    }
                }
                if mirror_before != mirror_after {
                    let status = if mirror_after {
                        c"Strawberry debug | Old Site mirror"
                    } else {
                        c"Strawberry debug | Dream dash unlocked"
                    };
                    unsafe { SDL_SetWindowTitle(window.0.as_ptr(), status.as_ptr()) };
                }
                let city_after = room.city_campfire_phase();
                if city_after != city_before {
                    let status = match city_after {
                        CityCampfirePhase::Exploring => title,
                        CityCampfirePhase::Approach => c"Strawberry debug | Campfire approach",
                        CityCampfirePhase::Rest => c"Strawberry debug | Campfire rest",
                        CityCampfirePhase::SceneFinished => {
                            c"Strawberry debug | Campfire scene finished, R reset"
                        }
                        CityCampfirePhase::Dialogue if scene.is_some() => {
                            c"Strawberry debug | Campfire dialogue, Enter to continue"
                        }
                        CityCampfirePhase::Dialogue => {
                            c"Strawberry debug | Campfire dialogue not yet ported, R reset"
                        }
                    };
                    unsafe { SDL_SetWindowTitle(window.0.as_ptr(), status.as_ptr()) };
                }
                ended = row.left_bounds || row.side_exit.is_some();
                if let Some((kind, true, done)) = room.old_site_phone_state() {
                    let index = usize::from(kind == PhoneKind::Awake);
                    let kind_tag = if index == 0 {
                        DialogueKind::DreamPhone
                    } else {
                        DialogueKind::AwakePhone
                    };
                    if !phone_before {
                        unsafe {
                            SDL_SetWindowTitle(
                                window.0.as_ptr(),
                                c"Strawberry debug | Old Site phone call".as_ptr(),
                            )
                        };
                    }
                    if room.old_site_phone_dialogue(kind) {
                        if phone_assets[index].get().is_none() {
                            let content = story_path.ok_or("missing Old Site story content")?;
                            let assets = DialogueAssets::load(&renderer, content, kind_tag)?;
                            let _ = phone_assets[index].set(assets);
                            unsafe {
                                SDL_SetWindowTitle(
                                    window.0.as_ptr(),
                                    c"Strawberry debug | Phone dialogue, Enter to continue"
                                        .as_ptr(),
                                )
                            };
                        }
                        let assets = phone_assets[index]
                            .get()
                            .ok_or("missing Old Site phone dialogue")?;
                        let dialogue = phone_dialogues[index]
                            .get_or_insert_with(|| DialogueScene::new(assets, kind_tag));
                        dialogue.advance(&mut room, confirm)?;
                    }
                    if done {
                        if kind == PhoneKind::Dream {
                            opening_camera.retire(&mut opening_visit);
                            room = room.old_site_awake_room(map).map_err(|e| e.to_string())?;
                            terrain = picture(&room)?;
                            animation = Animation::default();
                            phone_dialogues[index] = None;
                            unsafe {
                                SDL_SetWindowTitle(
                                    window.0.as_ptr(),
                                    c"Strawberry debug | Old Site awake".as_ptr(),
                                )
                            };
                        } else {
                            ended = true;
                            exit.completed = true;
                            unsafe {
                                SDL_SetWindowTitle(
                                    window.0.as_ptr(),
                                    c"Strawberry debug | Old Site preview complete".as_ptr(),
                                )
                            };
                        }
                    }
                }

                if let Some(next_room) = room.farewell_arrival(map).map_err(|e| e.to_string())? {
                    opening_camera.retire(&mut opening_visit);
                    room = next_room;
                    terrain = picture(&room)?;
                    ended = false;
                    let label = if room.farewell_grave().is_some() {
                        c"Strawberry debug | Farewell, lvl_intro-01-future"
                    } else {
                        c"Strawberry debug | Farewell, lvl_intro-02-launch"
                    };
                    unsafe { SDL_SetWindowTitle(window.0.as_ptr(), label.as_ptr()) };
                } else if let Some(next_room) =
                    room.mirror_b16_void_room(map).map_err(|e| e.to_string())?
                {
                    opening_camera.retire(&mut opening_visit);
                    room = next_room;
                    terrain = picture(&room)?;
                    animation = Animation::default();
                    ended = false;
                    unsafe {
                        SDL_SetWindowTitle(
                            window.0.as_ptr(),
                            c"Strawberry debug | lvl_void".as_ptr(),
                        )
                    };
                } else if let Some(next_room) = room
                    .mirror_void_return_room(map)
                    .map_err(|e| e.to_string())?
                {
                    opening_camera.retire(&mut opening_visit);
                    room = next_room;
                    terrain = picture(&room)?;
                    animation = Animation::default();
                    ended = false;
                    unsafe {
                        SDL_SetWindowTitle(
                            window.0.as_ptr(),
                            c"Strawberry debug | lvl_c-00".as_ptr(),
                        )
                    };
                } else if let Some(next_room) = room
                    .epilogue_cabin_arrival(map)
                    .map_err(|e| e.to_string())?
                {
                    opening_camera.retire(&mut opening_visit);
                    room = next_room;
                    terrain = picture(&room)?;
                    animation = Animation::default();
                    ended = false;
                    unsafe {
                        SDL_SetWindowTitle(
                            window.0.as_ptr(),
                            c"Strawberry debug | lvl_inside".as_ptr(),
                        )
                    };
                } else if let Some(side) = row.side_exit {
                    let destination = match &passage {
                        Some(passage) => passage
                            .follow(&room, map, side)
                            .map_err(|e| e.to_string())?,
                        None => follow(&room, side)?,
                    };
                    if let Some(mut next_room) = destination {
                        heart_cue.follow(&room, &mut next_room, side, map)?;
                        if let Some(s) = &mut core_session {
                            core_right_permit = None;
                            if !s.follow(&mut room, &mut next_room, side) {
                                s.retire(&mut room);
                                s.retire(&mut next_room);
                            }
                        }
                        if room.retire_old_site_registration() {
                            earned = None;
                            registration = None;
                        }
                        if let Some(run) = registration {
                            if room.name == "lvl_s1"
                                && next_room.name == "lvl_s2"
                                && side == SideExit::Up
                            {
                                next_room
                                    .attach_old_site_registration(map, run)
                                    .map_err(|e| e.to_string())?;
                            }
                        }
                        opening_camera.retire(&mut opening_visit);
                        room = next_room;
                        terrain = picture(&room)?;
                        ended = false;
                        let status = CString::new(format!(
                            "Strawberry debug | {}",
                            room.name.escape_default()
                        ))
                        .map_err(|_| "invalid viewport title")?;
                        unsafe { SDL_SetWindowTitle(window.0.as_ptr(), status.as_ptr()) };
                    }
                }
                if let Some(stop) = temple_b_stop {
                    if ended || exit.completed {
                        return Err("Mirror Temple B preview crossed its supported room".into());
                    }
                    let title = match stop {
                        TempleBRedStop::Continue => None,
                        TempleBRedStop::Held => Some(c"Strawberry debug | First red booster held: preview ends here, R to reset"),
                        TempleBRedStop::WestBoundary => Some(c"Strawberry debug | Mirror Temple B west preview boundary, R to reset"),
                        TempleBRedStop::Recaptured => Some(c"Strawberry debug | Same red booster recaptured: preview ends here, R to reset"),
                        TempleBRedStop::ReturnBoundary => Some(c"Strawberry debug | Mirror Temple B return preview boundary, R to reset"),
                    };
                    if let Some(title) = title {
                        ended = true;
                        unsafe { SDL_SetWindowTitle(window.0.as_ptr(), title.as_ptr()) };
                    }
                } else if old_site_c_first {
                    if room.name != "lvl_00" || ended || exit.completed {
                        return Err("Old Site C preview crossed its supported room".into());
                    }
                    if phase == LifecycleEvent::Active
                        && super::old_site_c_preview::endpoint(
                            room.actor.horizontal.position(),
                            room.actor.vertical.axis.position(),
                        )?
                    {
                        ended = true;
                        unsafe {
                            SDL_SetWindowTitle(
                                window.0.as_ptr(),
                                c"Strawberry debug | Old Site C preview boundary, R to reset"
                                    .as_ptr(),
                            )
                        };
                    }
                } else if core_b_first
                    && room.name == "lvl_01"
                    && !room.core_b_closed_preview_stays_west()
                {
                    return Err("Core B preview exceeded the closed approach".into());
                } else if scene.is_some() && room.bridge_rescue_frozen() {
                    unsafe {
                        SDL_SetWindowTitle(
                            window.0.as_ptr(),
                            c"Strawberry debug | Bridge rescue reached".as_ptr(),
                        )
                    };
                } else if ended && !exit.completed {
                    unsafe {
                        SDL_SetWindowTitle(
                            window.0.as_ptr(),
                            preview_terminal_title(row.side_exit).as_ptr(),
                        )
                    };
                }
            }
            if dialogue_kind == DialogueKind::Campfire
                && room.city_campfire_phase()
                    == strawberry_parity::room_run::CityCampfirePhase::SceneFinished
            {
                city_results_age = Some(city_results_age.map_or(0, |age| age.saturating_add(1)));
            }
            if room.resort_ending_at_preview_boundary() {
                resort_results_age =
                    Some(resort_results_age.map_or(0, |age| age.saturating_add(1)));
            }
            if matches!(story_content, Some(SceneContent::Ridge(_)))
                && room.gondola_phase() == strawberry_parity::room_run::GondolaPhase::Finished
            {
                ridge_results_age = Some(ridge_results_age.map_or(0, |age| age.saturating_add(1)));
            }
            if let Some(age) = ridge_results_age.filter(|&age| age >= ChapterResults::WIPE_TICKS) {
                if ridge_results.is_none() {
                    let Some(SceneContent::Ridge(content)) = story_content.as_ref() else {
                        return Err("missing Golden Ridge results content".into());
                    };
                    ridge_results = Some((
                        ChapterResults::load(&renderer, content, ResultsChapter::Ridge)?,
                        LocalResultsHeading::load(&renderer, content)?,
                    ));
                }
                let (art, heading) = ridge_results
                    .as_ref()
                    .ok_or("missing Golden Ridge results")?;
                art.draw(
                    &renderer,
                    age - ChapterResults::WIPE_TICKS,
                    |x, y, ticks| heading.draw(x, y, ticks),
                )?;
                if age == ChapterResults::WIPE_TICKS {
                    if campaign {
                        exit.completed = true;
                    }
                    let status = if campaign {
                        c"Strawberry preview | Golden Ridge complete, Enter for Mirror Temple"
                    } else {
                        c"Strawberry debug | Golden Ridge results preview, R reset"
                    };
                    unsafe { SDL_SetWindowTitle(window.0.as_ptr(), status.as_ptr()) };
                }
            } else if let Some(age) = resort_results_age.filter(|&age| age < RESORT_RAIN_TICKS) {
                if age == 0 {
                    unsafe {
                        SDL_SetWindowTitle(
                            window.0.as_ptr(),
                            c"Strawberry debug | Celestial Resort rain interlude".as_ptr(),
                        );
                    }
                }
                renderer.draw_resort_rain(age)?;
            } else if let Some(age) = resort_results_age {
                let age = age - RESORT_RAIN_TICKS;
                if resort_results_art.is_none() {
                    let Some(SceneContent::Resort(content)) = story_content.as_ref() else {
                        return Err("missing Resort results content".into());
                    };
                    resort_results_art = Some(ChapterResults::load(
                        &renderer,
                        content,
                        ResultsChapter::Resort,
                    )?);
                }
                if age == 0 {
                    unsafe {
                        SDL_SetWindowTitle(
                            window.0.as_ptr(),
                            c"Strawberry debug | Celestial Resort results illustration preview"
                                .as_ptr(),
                        );
                    }
                }
                let art = resort_results_art
                    .as_ref()
                    .ok_or("missing Resort results art")?;
                let heading = ending_assets[1]
                    .get()
                    .ok_or("missing Resort results heading")?;
                art.draw(&renderer, age, |x, y, ticks| {
                    heading.draw_results_heading(x, y, ticks)
                })?;
                if campaign && !exit.completed {
                    exit.completed = true;
                    unsafe {
                        SDL_SetWindowTitle(
                            window.0.as_ptr(),
                            c"Strawberry preview | Celestial Resort complete, Enter for Golden Ridge"
                                .as_ptr(),
                        );
                    }
                }
            } else if let Some(age) =
                city_results_age.filter(|&age| age >= ChapterResults::WIPE_TICKS)
            {
                if city_results_art.is_none() {
                    let content = story_path.ok_or("missing City results content")?;
                    city_results_art = Some(ChapterResults::load(
                        &renderer,
                        content,
                        ResultsChapter::City,
                    )?);
                }
                if age == ChapterResults::WIPE_TICKS {
                    unsafe {
                        SDL_SetWindowTitle(
                            window.0.as_ptr(),
                            c"Strawberry debug | Forsaken City results preview, R reset".as_ptr(),
                        );
                    }
                }
                if campaign && !exit.completed {
                    exit.completed = true;
                    unsafe {
                        SDL_SetWindowTitle(
                            window.0.as_ptr(),
                            c"Strawberry preview | Chapter complete, Enter for Old Site".as_ptr(),
                        );
                    }
                }
                if let (Some(art), Some(dialogue)) = (&city_results_art, &dialogue) {
                    art.draw(
                        &renderer,
                        age - ChapterResults::WIPE_TICKS,
                        |x, y, ticks| dialogue.draw_results_heading(x, y, ticks),
                    )?;
                }
            } else {
                renderer.draw(
                    &room,
                    terrain.as_ref(),
                    frames.as_ref(),
                    &stage,
                    &animation,
                    (
                        player_visible,
                        opening_camera.local_y(&room, opening_visit.as_ref(), HEIGHT),
                    ),
                )?;
                if let (Some(dialogue), Some(scene)) = (&dialogue, &scene) {
                    dialogue.draw(scene)?;
                }
                if let (Some(assets), Some(dialogue)) = (lobby_assets.get(), &lobby_dialogue) {
                    assets.draw(dialogue)?;
                }
                if let Some((index, dialogue)) = &hallway_dialogue {
                    if let Some(assets) = hallway_assets[*index].get() {
                        assets.draw(dialogue)?;
                    }
                }
                if let Some((index, dialogue)) = &clutter_dialogue {
                    if let Some(assets) = clutter_assets[*index].get() {
                        assets.draw(dialogue)?;
                    }
                }
                if let (Some(assets), Some(dialogue)) = (suite_assets.get(), &suite_dialogue) {
                    assets.draw(dialogue)?;
                }
                if let (Some(assets), Some(dialogue)) = (roof_assets.get(), &roof_dialogue) {
                    assets.draw(dialogue)?;
                }
                if let Some((index, dialogue)) = &ending_dialogue {
                    if let Some(assets) = ending_assets[*index].get() {
                        assets.draw(dialogue)?;
                    }
                }
                if let (Some(assets), Some(dialogue)) =
                    (temple_phone_assets.get(), &temple_phone_dialogue)
                {
                    assets.draw(dialogue)?;
                }
                if let (Some(assets), Some(dialogue)) =
                    (temple_theo_assets.get(), &temple_theo_dialogue)
                {
                    assets.draw(dialogue)?;
                }
                if let (Some(assets), Some(dialogue)) =
                    (temple_badeline_assets.get(), &temple_badeline_dialogue)
                {
                    assets.draw(dialogue)?;
                }
                if room.temple_badeline_third_dialogue() {
                    if let (Some(assets), Some(dialogue)) =
                        (third_badeline_assets.get(), &third_badeline_dialogue)
                    {
                        assets.draw(dialogue)?;
                    }
                }
                if room.temple_badeline_second_dialogue() {
                    if let (Some(assets), Some(dialogue)) =
                        (second_badeline_assets.get(), &second_badeline_dialogue)
                    {
                        assets.draw(dialogue)?;
                    }
                }
                if room.temple_badeline_fourth_dialogue() {
                    if let (Some(assets), Some(dialogue)) =
                        (fourth_badeline_assets.get(), &fourth_badeline_dialogue)
                    {
                        assets.draw(dialogue)?;
                    }
                }
                if room.epilogue_cabin_textbox_ready() {
                    if let (Some(assets), Some(dialogue)) = (cabin_assets.get(), &cabin_dialogue) {
                        assets.draw(dialogue)?;
                    }
                }
                for (assets, dialogue) in phone_assets.iter().zip(&phone_dialogues) {
                    if let (Some(assets), Some(dialogue)) = (assets.get(), dialogue) {
                        assets.draw(dialogue)?;
                    }
                }
                if let (Some(dialogue), Some((rise, fade))) = (&dialogue, coda.visual()) {
                    dialogue.draw_end_card(rise, fade)?;
                }
                if let Some(age) = city_results_age.or(ridge_results_age) {
                    renderer.draw_results_spotlight(&room, age)?;
                }
                if let Some(view) = room.gondola_breath_view() {
                    renderer.draw_gondola_breath(view)?;
                }
                if let Some(age) = room.resort_exit_wipe_age() {
                    renderer.draw_spotlight_at(
                        [192.0, 120.0],
                        spotlight_radius(age, RoomRun::RESORT_EXIT_WIPE_TICKS),
                    )?;
                }
            }
            if summit_locked.is_none() {
                grab.finish_tick(raw_grab);
            }
            if let Some(content) = ridge_first_page {
                if ridge_station.needs_provider() && ridge_provider.get().is_none() {
                    let p = ridge_first_page::Provider::load(&renderer, content)?;
                    let _ = ridge_provider.set(p);
                }
                let event = ridge_station.tick(
                    &renderer,
                    ridge_provider.get(),
                    !ended && player_visible && ridge_first_page::supported_park(&room),
                    ridge_fresh,
                    REFERENCE_DT,
                )?;
                let title = match event {
                    Some(ridge_first_page::BoxEvent::Ready) => {
                        Some(c"Strawberry preview | Gondola first page ready, Space to close")
                    }
                    Some(ridge_first_page::BoxEvent::Acknowledged) => {
                        Some(c"Strawberry preview | Gondola first page closed, R reset, Esc quit")
                    }
                    None => None,
                };
                if let Some(title) = title {
                    unsafe { SDL_SetWindowTitle(window.0.as_ptr(), title.as_ptr()) };
                }
            }
            if earned.is_some() && player_visible {
                renderer.draw_old_site_earned()?;
            }
            let rendered_cue = heart_cue.draw(&renderer, &room, player_visible)?;
            unsafe { SDL_RenderPresent(renderer.0.as_ptr()) };
            heart_cue.after_present(rendered_cue, &mut room)?;
            let audio_error = audio.as_mut().and_then(|audio| {
                let ridge_track = ridge_music
                    .as_mut()
                    .and_then(|music| music.enter(&room.name));
                audio
                    .set_track(scene_track(story_content.as_ref(), &room, ridge_track))
                    .and_then(|()| {
                        let ambience =
                            if matches!(story_content, Some(SceneContent::MirrorTemple(_))) {
                                local_audio::temple_tracks(&room.name).1
                            } else {
                                ridge_music
                                    .is_some()
                                    .then_some(local_audio::Track::RidgeAmbience)
                            };
                        audio.set_ambience(ambience)
                    })
                    .and_then(|()| audio.update())
                    .err()
            });
            if let Some(error) = audio_error {
                eprintln!("Strawberry local audio: {error}");
                audio = None;
            }
            next = next.checked_add(FRAME).unwrap_or(now);
            if now.saturating_duration_since(next) > FRAME * 4 {
                next = now + FRAME;
            }
        } else {
            thread::sleep(Duration::from_millis(1));
        }
    }
}

fn preview_terminal_title(side_exit: Option<SideExit>) -> &'static CStr {
    if side_exit.is_some() {
        c"Strawberry debug | Room exit reached, R to reset"
    } else {
        c"Strawberry debug | Preview boundary reached, R to reset"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use strawberry_parity::atlas::SpriteRect;

    #[test]
    fn earned_linked_result_keeps_its_room_until_fresh_confirm_or_close() {
        for campaign in [false, true] {
            for completed in [false, true] {
                let exit = PreviewExit {
                    completed,
                    ..Default::default()
                };
                for held in [false, true] {
                    for repeat in [false, true] {
                        assert_eq!(
                            accepts_room_reset(held, repeat, campaign, &exit),
                            held && !repeat && (!campaign || !completed)
                        );
                    }
                }
                assert_eq!(exit.completed, completed);
                assert!(!exit.advance);
            }
        }
        let mut keys = Keys::default();
        keys.set_confirm(true, true);
        assert!(!keys.confirm_edge);
        keys.set_confirm(false, false);
        keys.set_confirm(true, false);
        assert!(keys.confirm_edge);
    }

    #[test]
    fn linked_result_confirm_only_admits_fresh_focused_presses() {
        let mut keys = Keys::default();
        keys.capture_confirm(true, false, false, true);
        assert!(!keys.confirm);
        assert!(!keys.confirm_edge);

        keys.capture_confirm(true, false, true, true);
        assert!(keys.confirm);
        assert!(std::mem::take(&mut keys.confirm_edge));
        keys.capture_confirm(true, true, true, true);
        assert!(!keys.confirm_edge);
        keys.capture_confirm(false, false, false, true);
        assert!(!keys.confirm);
        keys.capture_confirm(true, false, true, true);
        assert!(std::mem::take(&mut keys.confirm_edge));

        let mut standalone = Keys::default();
        standalone.capture_confirm(true, false, false, false);
        assert!(standalone.confirm_edge);
    }

    #[test]
    fn terminal_title_distinguishes_no_side_exit() {
        assert_eq!(
            preview_terminal_title(None),
            c"Strawberry debug | Preview boundary reached, R to reset"
        );
        for side in [
            SideExit::Left,
            SideExit::Right,
            SideExit::Up,
            SideExit::Down,
        ] {
            assert_eq!(
                preview_terminal_title(Some(side)),
                c"Strawberry debug | Room exit reached, R to reset"
            );
        }
    }

    #[test]
    fn resort_rain_has_its_own_fade_and_moving_streaks() {
        assert_eq!(resort_rain_light(0), 0.0);
        assert_eq!(resort_rain_light(12), 0.5);
        assert_eq!(resort_rain_light(24), 1.0);
        assert_eq!(resort_rain_light(RESORT_RAIN_TICKS - 21), 0.5);
        assert_eq!(resort_rain_light(RESORT_RAIN_TICKS), 0.0);
        let [x, y, len, speed] = resort_rain_drop(0, 20);
        assert_eq!(resort_rain_drop(0, 21), [x, y + speed, len, speed]);
    }

    #[test]
    fn result_presentation_is_distinct_from_the_preceding_transition() {
        let before_wipe = Some(ChapterResults::WIPE_TICKS - 1);
        let before_rain = Some(RESORT_RAIN_TICKS - 1);
        assert!(!chapter_results_visible(None, None, None));
        assert!(!chapter_results_visible(
            before_wipe,
            before_rain,
            before_wipe
        ));
        assert!(chapter_results_visible(
            Some(ChapterResults::WIPE_TICKS),
            None,
            None
        ));
        assert!(chapter_results_visible(None, Some(RESORT_RAIN_TICKS), None));
        assert!(chapter_results_visible(
            None,
            None,
            Some(ChapterResults::WIPE_TICKS)
        ));
        assert!(chapter_results_visible(None, None, Some(u16::MAX)));
    }

    #[test]
    fn city_spotlight_closes_after_its_hold() {
        assert!((spotlight_radius(0, ChapterResults::WIPE_TICKS) - 320.0).abs() < 0.001);
        assert_eq!(spotlight_radius(25, ChapterResults::WIPE_TICKS), 48.0);
        assert_eq!(spotlight_radius(80, ChapterResults::WIPE_TICKS), 48.0);
        assert!((0.0..48.0).contains(&spotlight_radius(101, ChapterResults::WIPE_TICKS)));
        assert_eq!(spotlight_radius(108, ChapterResults::WIPE_TICKS), 0.0);
        assert_eq!(spotlight_radius(110, ChapterResults::WIPE_TICKS), 0.0);
    }

    #[test]
    fn end_card_timing_is_anchored_at_ground_contact() {
        let mut coda = BridgeCoda::default();
        for _ in 0..55 {
            coda.step(false);
        }
        assert_eq!(coda.age, None);
        coda.step(true);
        assert_eq!(coda.age, Some(0));
        for _ in 0..BridgeCoda::RISE_START - 1 {
            coda.step(false);
        }
        assert_eq!(coda.visual(), None);
        coda.step(false);
        assert_eq!(coda.visual(), Some((0.0, 0.0)));
        for _ in BridgeCoda::RISE_START..BridgeCoda::SCENE_END {
            coda.step(false);
        }
        assert_eq!(coda.visual(), Some((1.0, 0.0)));
        for _ in BridgeCoda::SCENE_END..BridgeCoda::EXIT + 2 {
            coda.step(false);
        }
        assert_eq!(coda.age, Some(BridgeCoda::EXIT));
        assert_eq!(coda.visual(), Some((1.0, 1.0)));
    }

    #[test]
    fn confirm_accepts_short_taps_and_ignores_repeat() {
        let mut keys = Keys::default();
        keys.set_confirm(true, false);
        keys.set_confirm(false, false);
        assert!(std::mem::take(&mut keys.confirm_edge));
        keys.set_confirm(true, true);
        assert!(!keys.confirm_edge);
        keys.set_confirm(false, false);
        keys.set_confirm(true, false);
        assert!(std::mem::take(&mut keys.confirm_edge));
        keys.set_confirm(true, true);
        assert!(!keys.confirm_edge);
    }

    #[test]
    fn grab_modes_use_raw_levels_or_the_preceding_ticks_toggle() {
        let keys = [
            true, true, true, false, false, true, false, true, true, false,
        ];
        for (mode, expected) in [
            (
                GrabMode::Hold,
                [
                    true, true, true, false, false, true, false, true, true, false,
                ],
            ),
            (
                GrabMode::Invert,
                [
                    false, false, false, true, true, false, true, false, false, true,
                ],
            ),
            (
                GrabMode::Toggle,
                [
                    false, true, true, true, true, true, false, false, true, true,
                ],
            ),
        ] {
            let mut grab = GrabControl {
                mode,
                ..GrabControl::default()
            };
            for (down, active) in keys.into_iter().zip(expected) {
                let input = [down, false];
                assert_eq!(grab.active(input), active);
                grab.finish_tick(input);
            }
        }
    }

    #[test]
    fn either_grab_binding_can_flip_once_and_respawn_only_clears_the_latch() {
        let mut grab = GrabControl {
            mode: GrabMode::Toggle,
            ..GrabControl::default()
        };
        grab.finish_tick([true, true]);
        assert!(grab.active([true, false]));
        grab.finish_tick([true, false]);
        assert!(grab.active([true, true]));
        grab.finish_tick([true, true]);
        assert!(!grab.active([true, true]));
        grab.finish_tick([false, false]);
        grab.finish_tick([false, true]);
        assert!(grab.active([false, true]));

        grab.reset();
        grab.finish_tick([false, true]);
        assert!(
            !grab.active([false, true]),
            "still-held key is not another edge"
        );
        grab.finish_tick([false, false]);
        grab.finish_tick([true, false]);
        assert!(grab.active([true, false]));
    }

    #[test]
    fn preview_shake_samples_are_repeatable_and_bounded() {
        let mut a = ShakeRng::default();
        let mut b = ShakeRng::default();
        let first = a.sample(0.1, 0.5);
        assert_eq!(first, b.sample(0.1, 0.5));
        assert_ne!(first, a.sample(0.1, 0.5));
        for _ in 0..100 {
            assert!((0.1..=0.3).contains(&b.sample(0.1, 0.3)));
        }
    }

    #[test]
    fn asymmetric_trim_mirrors_around_the_player_pivot() {
        let sprite = Sprite {
            page: 0,
            rect: SpriteRect {
                x: 70,
                y: 210,
                width: 9,
                height: 13,
            },
            draw_offset: [10, 17],
            untrimmed_size: [32, 32],
        };
        assert_eq!(frame_offset(sprite, false, PLAYER_ORIGIN), [-6, -15]);
        assert_eq!(frame_offset(sprite, true, PLAYER_ORIGIN), [-3, -15]);
    }

    #[test]
    fn preview_switches_ranges_and_retains_facing_without_input() {
        let mut a = Animation::default();
        for _ in 0..6 {
            a.update(Direction::Neutral, true, 0.0, 0.0);
        }
        assert_eq!(a.pose.frame(a.ticks), 1);
        a.update(Direction::Left, true, -3.0, 0.0);
        assert!(a.left);
        assert_eq!(a.pose.frame(a.ticks), 9);
        a.update(Direction::Neutral, false, -1.0, -3.0);
        assert!(a.left);
        assert_eq!(a.pose.frame(a.ticks), 21);
        a.update(Direction::Neutral, false, 0.0, 3.0);
        assert_eq!(a.pose.frame(a.ticks), 23);
        for _ in 0..80 {
            a.update(Direction::Neutral, false, 0.0, 3.0);
        }
        assert_eq!(a.pose.frame(a.ticks), 24);
        a.update(Direction::Right, true, 1.0, 0.0);
        assert!(!a.left);
        assert_eq!(a.pose.frame(a.ticks), 9);
    }
}

#[cfg(test)]
mod temple_b_red_stop_tests {
    use super::*;
    #[test]
    fn return_requires_physical_flight_release_and_steady_supported_dash() {
        use TempleBFirstRedDash as Dash;
        use TempleBFirstRedPhase as Red;
        let observe = |course: &mut TempleBReturnCourse, phase, rising, blocked, support| {
            course.observe(
                Dash::Inactive,
                TempleBFirstRedStatus {
                    phase,
                    dash: Dash::Inactive,
                    dash_charged: phase == Red::InitialHold,
                },
                rising,
                blocked,
                support,
                false,
            )
        };
        let mut course = TempleBReturnCourse::default();
        for (phase, rising, blocked, support) in [
            (Red::Ready, false, false, false),
            (Red::InitialHold, false, false, false),
            (Red::Startup, false, false, false),
            (Red::Flight, true, false, false),
            (Red::Impact, false, true, false),
            (Red::Returning, false, false, true),
            (Red::Ready, false, false, true),
            (Red::Ready, false, false, true),
        ] {
            assert_eq!(
                observe(&mut course, phase, rising, blocked, support),
                TempleBRedStop::Continue
            );
        }
        let mut omitted = course;
        assert_eq!(
            observe(&mut omitted, Red::InitialHold, false, false, false),
            TempleBRedStop::ReturnBoundary
        );
        let mut lost_support = course;
        observe(&mut lost_support, Red::Ready, false, false, false);
        assert_eq!(
            observe(&mut lost_support, Red::InitialHold, false, false, false),
            TempleBRedStop::ReturnBoundary
        );
        let status = |phase, dash, dash_charged| TempleBFirstRedStatus {
            phase,
            dash,
            dash_charged,
        };
        assert_eq!(
            course.observe(
                Dash::Inactive,
                status(Red::Ready, Dash::Windup, false),
                false,
                false,
                false,
                true
            ),
            TempleBRedStop::Continue
        );
        for (before, phase, dash) in [
            (Dash::Windup, Red::Ready, Dash::Other),
            (Dash::Windup, Red::InitialHold, Dash::Inactive),
            (Dash::Inactive, Red::Ready, Dash::Right),
        ] {
            let mut disqualified = course;
            assert_eq!(
                disqualified.observe(
                    before,
                    status(phase, dash, true),
                    false,
                    false,
                    false,
                    false
                ),
                TempleBRedStop::ReturnBoundary
            );
        }
        assert_eq!(
            course.observe(
                Dash::Windup,
                status(Red::Ready, Dash::Right, false),
                false,
                false,
                false,
                false
            ),
            TempleBRedStop::Continue
        );
        let mut stale_dash = course;
        assert_eq!(
            stale_dash.observe(
                Dash::Inactive,
                status(Red::InitialHold, Dash::Inactive, true),
                false,
                false,
                false,
                false
            ),
            TempleBRedStop::ReturnBoundary
        );
        assert_eq!(
            course.observe(
                Dash::Right,
                status(Red::InitialHold, Dash::Inactive, true),
                false,
                false,
                false,
                false
            ),
            TempleBRedStop::Recaptured
        );
        course = TempleBReturnCourse::default();
        assert_eq!(
            observe(&mut course, Red::InitialHold, false, false, false),
            TempleBRedStop::Continue
        );
    }

    #[test]
    fn return_does_not_infer_flight_or_impact_from_a_holder() {
        use TempleBFirstRedDash as Dash;
        use TempleBFirstRedPhase as Red;
        let status = |phase| TempleBFirstRedStatus {
            phase,
            dash: Dash::Inactive,
            dash_charged: true,
        };
        for phase in [Red::Impact, Red::Returning, Red::Ready] {
            let mut course = TempleBReturnCourse::default();
            course.observe(
                Dash::Inactive,
                status(Red::InitialHold),
                false,
                false,
                false,
                false,
            );
            course.observe(
                Dash::Inactive,
                status(Red::Flight),
                false,
                false,
                false,
                false,
            );
            assert_eq!(
                course.observe(Dash::Inactive, status(phase), false, true, false, false),
                TempleBRedStop::ReturnBoundary
            );
        }
    }

    #[test]
    fn endpoint_separates_progress_hold_soft_miss_and_hard_rejection() {
        let gate = |x, y, phase, hold| temple_b_red_stop([200, 140], 249, [x, y], phase, hold);
        assert_eq!(
            gate(200, 140, LifecycleEvent::Active, false),
            Ok(TempleBRedStop::Continue)
        );
        assert_eq!(
            gate(241, 140, LifecycleEvent::Active, false),
            Ok(TempleBRedStop::Continue)
        );
        assert_eq!(
            gate(242, 140, LifecycleEvent::Active, false),
            Ok(TempleBRedStop::WestBoundary)
        );
        assert_eq!(
            gate(242, 140, LifecycleEvent::Active, true),
            Ok(TempleBRedStop::Held)
        );
        assert_eq!(
            gate(261, 188, LifecycleEvent::Active, false),
            Ok(TempleBRedStop::WestBoundary)
        );
        assert!(gate(262, 140, LifecycleEvent::Active, true).is_err());
        assert!(gate(200, 189, LifecycleEvent::Active, false).is_err());
        assert!(gate(157, 140, LifecycleEvent::Active, false).is_err());
        for phase in [
            LifecycleEvent::Died,
            LifecycleEvent::Absent,
            LifecycleEvent::Spawned,
            LifecycleEvent::Recovering,
            LifecycleEvent::ControlsReady,
        ] {
            assert!(gate(200, 140, phase, false).is_err());
        }
    }
}
