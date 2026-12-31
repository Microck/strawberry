//! Color grading and bloom, as the original 320x180 renderer draws them.
//!
//! Color grading is a 16x16x16 3D lookup table packed into a 256x16 PNG: the
//! blue slice runs along x, red within each slice, and green along y. The
//! shader's exact coordinates are reproduced by [`Lut::sample`]. An identity
//! table (`none`, or any file whose texels are the identity grid) at 100% is
//! bypassed.
//!
//! Bloom is the original software pass: the level is blurred with two clamped
//! nine-tap passes, a mask is built from bloom points, cutouts and `Base`, and
//! the blurred picture is added through that mask `Strength` times.

use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use crate::atlas::{Atlas, Image};
use crate::maps::Backdrop;
use crate::runtime::calc::approach;
use crate::runtime::{Frame, HEIGHT, WIDTH};
use crate::save::{CoreMode, Session};

/// The ten lookup tables shipped under `Graphics/ColorGrading`.
pub const GRADES: [&str; 10] = [
    "cold",
    "credits",
    "feelingdown",
    "golden",
    "hot",
    "none",
    "oldsite",
    "panicattack",
    "reflection",
    "templevoid",
];

/// Side of the 3D lookup grid.
pub const LUT_SIZE: usize = 16;
/// Width and height of a packed lookup table.
pub const LUT_WIDTH: usize = 256;
pub const LUT_HEIGHT: usize = 16;
const LUT_TEXELS: usize = LUT_WIDTH * LUT_HEIGHT;

/// `AreaData.BloomBase`, indexed by chapter id.
pub const AREA_BLOOM_BASE: [f32; 11] = [0.0, 0.0, 0.5, 0.0, 0.25, 0.0, 0.2, 0.2, 0.0, 0.0, 0.5];

/// `AreaData.BloomBase` for a chapter.
pub fn area_bloom_base(area_id: usize) -> f32 {
    AREA_BLOOM_BASE.get(area_id).copied().unwrap_or(0.0)
}

/// `AreaData.BloomStrength`. Every chapter has 1.
pub fn area_bloom_strength(_area_id: usize) -> f32 {
    1.0
}

/// `AreaData.ColorGrade` for a chapter. Checkpoints can override it in the
/// session, which `save` already applies.
pub fn area_color_grade(area_id: usize) -> Option<&'static str> {
    match area_id {
        2 => Some("oldsite"),
        6 => Some("reflection"),
        _ => None,
    }
}

/// One packed 16x16x16 lookup table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lut {
    texels: Vec<[u8; 3]>,
    identity: bool,
}

impl Lut {
    /// A lookup table that returns each channel unchanged.
    pub fn identity() -> Lut {
        let mut texels = vec![[0u8; 3]; LUT_TEXELS];
        for b in 0..LUT_SIZE {
            for g in 0..LUT_SIZE {
                for r in 0..LUT_SIZE {
                    texels[g * LUT_WIDTH + b * LUT_SIZE + r] =
                        [(r * 17) as u8, (g * 17) as u8, (b * 17) as u8];
                }
            }
        }
        Lut {
            texels,
            identity: true,
        }
    }

    /// Builds a table from 256x16 RGB texels.
    pub fn from_texels(texels: Vec<[u8; 3]>) -> Result<Lut, String> {
        if texels.len() != LUT_TEXELS {
            return Err(format!(
                "a color grade has {LUT_TEXELS} texels, not {}",
                texels.len()
            ));
        }
        let identity = (0..LUT_TEXELS).all(|index| {
            let y = index / LUT_WIDTH;
            let x = index % LUT_WIDTH;
            let b = x / LUT_SIZE;
            let r = x % LUT_SIZE;
            let g = y;
            texels[index] == [(r * 17) as u8, (g * 17) as u8, (b * 17) as u8]
        });
        Ok(Lut { texels, identity })
    }

    /// Loads a `Graphics/ColorGrading/<name>.png` table.
    pub fn load_png(path: &Path) -> Result<Lut, String> {
        let fail = |error: &dyn std::fmt::Display| format!("{}: {error}", path.display());
        let file = std::fs::File::open(path).map_err(|e| fail(&e))?;
        let mut reader = png::Decoder::new(std::io::BufReader::new(file))
            .read_info()
            .map_err(|e| fail(&e))?;
        let (color, depth) = reader.output_color_type();
        if depth != png::BitDepth::Eight
            || !matches!(color, png::ColorType::Rgb | png::ColorType::Rgba)
        {
            return Err(fail(&"color grades must be 8-bit RGB or RGBA PNGs"));
        }
        let size = reader
            .output_buffer_size()
            .ok_or_else(|| fail(&"the image is too large"))?;
        let mut data = vec![0u8; size];
        reader.next_frame(&mut data).map_err(|e| fail(&e))?;
        let (width, height) = reader.info().size();
        if width as usize != LUT_WIDTH || height as usize != LUT_HEIGHT {
            return Err(fail(&format!(
                "a color grade is {LUT_WIDTH}x{LUT_HEIGHT}, not {width}x{height}"
            )));
        }
        let channels = match color {
            png::ColorType::Rgb => 3,
            png::ColorType::Rgba => 4,
            _ => return Err(fail(&"color grades must be RGB or RGBA")),
        };
        if data.len() < LUT_TEXELS * channels {
            return Err(fail(&"the image has too few pixels"));
        }
        let texels = data
            .chunks_exact(channels)
            .take(LUT_TEXELS)
            .map(|pixel| [pixel[0], pixel[1], pixel[2]])
            .collect();
        Lut::from_texels(texels).map_err(|e| fail(&e))
    }

    /// Whether the table returns every grid value unchanged.
    pub fn is_identity(&self) -> bool {
        self.identity
    }

    pub fn texels(&self) -> &[[u8; 3]] {
        &self.texels
    }

    /// One grid texel: blue slice, green row, red column.
    pub fn texel(&self, b: usize, g: usize, r: usize) -> [u8; 3] {
        self.texels[g * LUT_WIDTH + b * LUT_SIZE + r]
    }

    /// The shader's lookup, with the screen colour's channels in 0..=1.
    ///
    /// Red runs across 15 intervals of a slice (`(r * 15 + 0.5) / 256`).
    /// Green is sampled at `g + 0.5 / 16`, so it runs 16 rows with the last
    /// clamped. Blue takes `floor(b * 16)` and the next clamped slice and
    /// blends them by `frac(b * 16)`. The result is in 0..=1.
    pub fn sample(&self, r: f32, g: f32, b: f32) -> [f32; 3] {
        let r = r.clamp(0.0, 1.0);
        let g = g.clamp(0.0, 1.0);
        let b = b.clamp(0.0, 1.0);
        let x = 15.0 * r;
        let y = (16.0 * g).min(15.0);
        let blue = 16.0 * b;
        let floor_blue = blue.floor();
        let b0 = floor_blue.min(15.0) as usize;
        let b1 = (b0 + 1).min(LUT_SIZE - 1);
        let wb = blue - floor_blue;
        let from = self.sample_slice(b0, x, y);
        let to = self.sample_slice(b1, x, y);
        [
            from[0] + (to[0] - from[0]) * wb,
            from[1] + (to[1] - from[1]) * wb,
            from[2] + (to[2] - from[2]) * wb,
        ]
    }

    fn sample_slice(&self, slice: usize, x: f32, y: f32) -> [f32; 3] {
        let x = x.clamp(0.0, 15.0);
        let y = y.clamp(0.0, 15.0);
        let x0 = x.floor() as usize;
        let x1 = (x0 + 1).min(LUT_SIZE - 1);
        let tx = x - x0 as f32;
        let y0 = y.floor() as usize;
        let y1 = (y0 + 1).min(LUT_SIZE - 1);
        let ty = y - y0 as f32;
        let at = |column: usize, row: usize| {
            let texel = self.texels[row * LUT_WIDTH + slice * LUT_SIZE + column];
            [
                f32::from(texel[0]) / 255.0,
                f32::from(texel[1]) / 255.0,
                f32::from(texel[2]) / 255.0,
            ]
        };
        let p00 = at(x0, y0);
        let p10 = at(x1, y0);
        let p01 = at(x0, y1);
        let p11 = at(x1, y1);
        let mut out = [0.0; 3];
        for channel in 0..3 {
            let top = p00[channel] + (p10[channel] - p00[channel]) * tx;
            let bottom = p01[channel] + (p11[channel] - p01[channel]) * tx;
            out[channel] = top + (bottom - top) * ty;
        }
        out
    }
}

/// Applies one lookup table. An identity table is skipped entirely.
pub fn apply_single(pixels: &mut [[u8; 4]], lut: &Lut) {
    if lut.identity {
        return;
    }
    for pixel in pixels {
        *pixel = grade_pixel(lut, None, 0.0, *pixel);
    }
}

/// Blends two lookup tables by `percent`, as `ColorGrade` does.
pub fn apply_crossfade(pixels: &mut [[u8; 4]], from: &Lut, to: &Lut, percent: f32) {
    let percent = percent.clamp(0.0, 1.0);
    if percent <= 0.0 {
        apply_single(pixels, from);
        return;
    }
    if percent >= 1.0 {
        apply_single(pixels, to);
        return;
    }
    for pixel in pixels {
        *pixel = grade_pixel(from, Some(to), percent, *pixel);
    }
}

/// The `ColorGrade.Set` choice: one table, or two blended by `percent`.
pub fn apply_grade(pixels: &mut [[u8; 4]], from: &Lut, to: &Lut, same: bool, percent: f32) {
    let percent = percent.clamp(0.0, 1.0);
    if same || percent <= 0.0 {
        apply_single(pixels, from);
    } else if percent >= 1.0 {
        apply_single(pixels, to);
    } else {
        apply_crossfade(pixels, from, to, percent);
    }
}

fn grade_pixel(from: &Lut, to: Option<&Lut>, percent: f32, pixel: [u8; 4]) -> [u8; 4] {
    let [r, g, b, a] = pixel;
    let inv = 1.0 / 255.0;
    let first = from.sample(f32::from(r) * inv, f32::from(g) * inv, f32::from(b) * inv);
    let graded = match to {
        Some(to) => {
            let second = to.sample(f32::from(r) * inv, f32::from(g) * inv, f32::from(b) * inv);
            [
                first[0] + (second[0] - first[0]) * percent,
                first[1] + (second[1] - first[1]) * percent,
                first[2] + (second[2] - first[2]) * percent,
            ]
        }
        None => first,
    };
    // The shader multiplies the graded colour by the screen alpha, which is
    // premultiplied in the render target.
    let alpha = f32::from(a) * inv;
    let channel = |value: f32| (value * alpha * 255.0).round().clamp(0.0, 255.0) as u8;
    [
        channel(graded[0]),
        channel(graded[1]),
        channel(graded[2]),
        a,
    ]
}

/// Every loaded lookup table, with the fallback `none` used by missing names.
#[derive(Debug)]
pub struct Luts {
    map: HashMap<String, Arc<Lut>>,
    none: Arc<Lut>,
}

impl Luts {
    /// No tables: every name falls back to identity.
    pub fn empty() -> Luts {
        Luts {
            map: HashMap::new(),
            none: Arc::new(Lut::identity()),
        }
    }

    /// Loads every PNG under `<content>/Graphics/ColorGrading`.
    pub fn load(root: &Path) -> Result<Luts, String> {
        let directory = root.join("Graphics").join("ColorGrading");
        if !directory.is_dir() {
            return Ok(Luts::empty());
        }
        let entries = std::fs::read_dir(&directory)
            .map_err(|error| format!("{}: {error}", directory.display()))?;
        let mut files = Vec::new();
        for entry in entries {
            let path = entry
                .map_err(|error| format!("{}: {error}", directory.display()))?
                .path();
            let is_png = path
                .extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| extension.eq_ignore_ascii_case("png"));
            if is_png && path.is_file() {
                files.push(path);
            }
        }
        files.sort();
        let mut map = HashMap::new();
        for path in files {
            let name = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .ok_or_else(|| format!("{}: invalid color grade name", path.display()))?
                .to_owned();
            let lut = Lut::load_png(&path)?;
            map.insert(name, Arc::new(lut));
        }
        let none = map
            .get("none")
            .cloned()
            .unwrap_or_else(|| Arc::new(Lut::identity()));
        Ok(Luts { map, none })
    }

    /// Loads a content folder's tables once per process.
    pub fn load_cached(root: &Path) -> Result<Arc<Luts>, String> {
        static CACHE: OnceLock<Mutex<HashMap<PathBuf, Arc<Luts>>>> = OnceLock::new();
        let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
        let key = root.to_path_buf();
        {
            let guard = cache.lock().unwrap_or_else(|error| error.into_inner());
            if let Some(found) = guard.get(&key) {
                return Ok(found.clone());
            }
        }
        let luts = Arc::new(Luts::load(root)?);
        let mut guard = cache.lock().unwrap_or_else(|error| error.into_inner());
        Ok(guard.entry(key).or_insert(luts).clone())
    }

    /// A table by name, if its file was loaded.
    pub fn get(&self, name: &str) -> Option<Arc<Lut>> {
        self.map.get(name).cloned()
    }

    /// Resolves a grade name the way `GFX.ColorGrades.GetOrDefault` does:
    /// null, empty and unknown names become `none`.
    pub fn resolve(&self, name: Option<&str>) -> Arc<Lut> {
        name.filter(|name| !name.is_empty())
            .and_then(|name| self.map.get(name))
            .cloned()
            .unwrap_or_else(|| self.none.clone())
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
}

/// The `Level` color grade fields: `lastColorGrade`, `colorGradeEase`,
/// `colorGradeEaseSpeed`, the live `CoreMode` and `HeatWave.wasShow`.
#[derive(Clone, Debug)]
pub struct GradeState {
    luts: Arc<Luts>,
    pub last: Option<String>,
    pub ease: f32,
    pub speed: f32,
    pub core_mode: CoreMode,
    pub heatwave_shown: bool,
}

impl GradeState {
    pub fn new(luts: Arc<Luts>, session_grade: Option<&str>, core_mode: CoreMode) -> GradeState {
        GradeState {
            luts,
            last: session_grade.map(str::to_owned),
            ease: 0.0,
            speed: 1.0,
            core_mode,
            heatwave_shown: false,
        }
    }

    /// `LoadLevel`: starts again from the session's grade.
    pub fn reset(&mut self, session_grade: Option<&str>, core_mode: CoreMode) {
        self.last = session_grade.map(str::to_owned);
        self.ease = 0.0;
        self.speed = 1.0;
        self.core_mode = core_mode;
    }

    /// `Level.CoreMode = mode`.
    pub fn set_core_mode(&mut self, mode: CoreMode) {
        self.core_mode = mode;
    }

    /// `Level.SnapColorGrade`.
    pub fn snap(&mut self, session_grade: &mut Option<String>, next: Option<&str>) {
        if session_grade.as_deref() != next {
            self.last = next.map(str::to_owned);
            self.ease = 0.0;
            self.speed = 1.0;
            *session_grade = next.map(str::to_owned);
        }
    }

    /// `Level.NextColorGrade`.
    pub fn next(&mut self, session_grade: &mut Option<String>, next: Option<&str>, speed: f32) {
        if session_grade.as_deref() != next {
            self.ease = 0.0;
            self.speed = speed;
            *session_grade = next.map(str::to_owned);
        }
    }

    /// The end-of-`Level.Update` ease step.
    pub fn update(&mut self, session_grade: Option<&str>, delta: f32) {
        if self.last.as_deref() != session_grade {
            if self.ease >= 1.0 {
                self.ease = 0.0;
                self.last = session_grade.map(str::to_owned);
            } else {
                self.ease = approach(self.ease, 1.0, delta * self.speed);
            }
        }
    }

    /// `HeatWave.Update`: switches between `hot`, `cold` and `none`. A map
    /// without the backdrop has no `HeatWave` component and changes nothing.
    pub fn heatwave(&mut self, heatwave: &Heatwave, room: &str, session: &mut Session) {
        if !heatwave.present {
            return;
        }
        let show = self.core_mode != CoreMode::None && heatwave.is_visible(room, session);
        let target = match self.core_mode {
            CoreMode::Hot => Some("hot"),
            CoreMode::Cold => Some("cold"),
            CoreMode::None => None,
        };
        if show {
            if self.heatwave_shown {
                self.snap(&mut session.color_grade, target);
            } else {
                self.next(&mut session.color_grade, target, 1.0);
            }
        } else {
            self.next(&mut session.color_grade, Some("none"), 1.0);
        }
        self.heatwave_shown = show;
    }

    pub fn luts(&self) -> &Arc<Luts> {
        &self.luts
    }

    /// Draws the final level frame through `ColorGrade.Set`.
    pub fn render(&self, pixels: &mut [[u8; 4]], session_grade: Option<&str>) {
        let last = self.luts.resolve(self.last.as_deref());
        let next = self.luts.resolve(session_grade);
        if self.ease > 0.0 && !Arc::ptr_eq(&last, &next) {
            apply_grade(pixels, &last, &next, false, self.ease);
        } else {
            apply_single(pixels, &next);
        }
    }
}

/// Whether the map's foreground `heatwave` backdrop applies to this room.
#[derive(Clone, Debug, Default)]
pub struct Heatwave {
    present: bool,
    only: Option<String>,
    exclude: Option<String>,
    only_if_flag: Option<String>,
    only_if_not_flag: Option<String>,
    also_if_flag: Option<String>,
    dreaming: Option<bool>,
}

impl Heatwave {
    pub fn from_foregrounds(foregrounds: &[Backdrop]) -> Heatwave {
        let Some(backdrop) = foregrounds
            .iter()
            .find(|backdrop| backdrop.name.eq_ignore_ascii_case("heatwave"))
        else {
            return Heatwave::default();
        };
        let text = |key: &str| backdrop.attributes.text(key).map(|text| text.into_owned());
        Heatwave {
            present: true,
            only: text("only"),
            exclude: text("exclude"),
            only_if_flag: text("flag"),
            only_if_not_flag: text("notflag"),
            also_if_flag: text("always"),
            dreaming: backdrop.attributes.bool("dreaming"),
        }
    }

    pub fn is_visible(&self, room: &str, session: &Session) -> bool {
        if !self.present {
            return false;
        }
        if self
            .only_if_not_flag
            .as_deref()
            .is_some_and(|flag| session.flag(flag))
        {
            return false;
        }
        if self
            .also_if_flag
            .as_deref()
            .is_some_and(|flag| session.flag(flag))
        {
            return true;
        }
        if let Some(dreaming) = self.dreaming
            && dreaming != session.dreaming
        {
            return false;
        }
        if self
            .only_if_flag
            .as_deref()
            .is_some_and(|flag| !session.flag(flag))
        {
            return false;
        }
        if self
            .exclude
            .as_deref()
            .is_some_and(|list| room_list_matches(list, room))
        {
            return false;
        }
        if self
            .only
            .as_deref()
            .is_some_and(|list| !room_list_matches(list, room))
        {
            return false;
        }
        true
    }
}

fn room_list_matches(list: &str, room: &str) -> bool {
    list.split(',').any(|name| match name.split_once('*') {
        Some((start, end)) => {
            room.len() >= start.len() + end.len() && room.starts_with(start) && room.ends_with(end)
        }
        None => name == room,
    })
}

/// One `BloomPoint`, in world pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BloomPoint {
    pub x: f32,
    pub y: f32,
    pub alpha: f32,
    pub radius: f32,
}

/// One `EffectCutout`, in world pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BloomCutout {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
    pub alpha: f32,
}

/// What `BloomRenderer.Apply` reads from the scene.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BloomScene {
    pub points: Vec<BloomPoint>,
    pub cutouts: Vec<BloomCutout>,
    pub base: f32,
    pub strength: f32,
}

impl BloomScene {
    pub fn new(base: f32, strength: f32) -> BloomScene {
        BloomScene {
            points: Vec::new(),
            cutouts: Vec::new(),
            base,
            strength,
        }
    }

    pub fn add_point(&mut self, x: f32, y: f32, alpha: f32, radius: f32) {
        self.points.push(BloomPoint {
            x,
            y,
            alpha,
            radius,
        });
    }

    pub fn add_cutout(&mut self, left: i32, top: i32, right: i32, bottom: i32, alpha: f32) {
        self.cutouts.push(BloomCutout {
            left,
            top,
            right,
            bottom,
            alpha,
        });
    }
}

/// `util/bloomgradient`, clipped from the gameplay atlas.
#[derive(Clone, Debug)]
struct Gradient {
    width: u32,
    height: u32,
    /// Premultiplied RGBA, as the atlas stores it.
    pixels: Vec<u8>,
    /// `MTexture.Center - DrawOffset`.
    origin: (f32, f32),
    frame_width: f32,
}

/// The original `BloomRenderer`.
#[derive(Clone, Debug)]
pub struct BloomRenderer {
    gradient: Option<Gradient>,
}

impl BloomRenderer {
    pub fn new(atlas: &Atlas, textures: &[Image]) -> BloomRenderer {
        let gradient = atlas.sprite("util/bloomgradient").and_then(|sprite| {
            let image = textures.get(sprite.source)?.region(sprite.clip).ok()?;
            let origin = (
                sprite.width as f32 / 2.0 - sprite.draw_offset.0 as f32,
                sprite.height as f32 / 2.0 - sprite.draw_offset.1 as f32,
            );
            Some(Gradient {
                width: image.width,
                height: image.height,
                pixels: image.rgba,
                origin,
                frame_width: sprite.width as f32,
            })
        });
        BloomRenderer { gradient }
    }

    pub fn has_gradient(&self) -> bool {
        self.gradient.is_some()
    }

    /// `BloomRenderer.Apply` on the level frame.
    pub fn apply(&self, frame: &mut Frame, scene: &BloomScene, view: (i32, i32)) {
        // Each full pass adds at least one byte to a channel or leaves it
        // unchanged. No channel can benefit from more than 255 passes.
        if !(scene.strength > 0.0 && scene.strength <= 255.0) {
            return;
        }
        let mut mask = vec![0u8; WIDTH * HEIGHT];
        if scene.base < 1.0 {
            if let Some(gradient) = &self.gradient {
                for point in &scene.points {
                    if point.radius > 0.0 && point.alpha > 0.0 {
                        draw_point(&mut mask, gradient, point, view);
                    }
                }
            }
            for cutout in &scene.cutouts {
                let value = ((1.0 - cutout.alpha).clamp(0.0, 1.0) * 255.0).round() as u8;
                let x0 = (cutout.left - view.0).max(0);
                let x1 = (cutout.right - view.0).min(WIDTH as i32);
                let y0 = (cutout.top - view.1).max(0);
                let y1 = (cutout.bottom - view.1).min(HEIGHT as i32);
                for y in y0..y1 {
                    for x in x0..x1 {
                        let slot = &mut mask[y as usize * WIDTH + x as usize];
                        *slot = (*slot).min(value);
                    }
                }
            }
        }
        let base = (scene.base.clamp(0.0, 1.0) * 255.0).round() as u8;
        if base > 0 {
            for slot in &mut mask {
                *slot = blend_over(*slot, base);
            }
        }
        // Only the rows that glow need the blurred picture.
        let glows = |row: &[u8]| row.iter().any(|&alpha| alpha != 0);
        let Some(first) = mask.chunks_exact(WIDTH).position(glows) else {
            return;
        };
        let last = mask.chunks_exact(WIDTH).rposition(glows).unwrap_or(first);
        let blurred = blur9_rows(&frame.pixels, first..last + 1);
        let mut remaining = scene.strength;
        while remaining > 0.0 {
            let scale = if remaining > 1.0 { 1.0 } else { remaining };
            // Where the mask is zero this adds nothing, so it needs no branch.
            for ((pixel, blurred), &mask) in frame.pixels.iter_mut().zip(&blurred).zip(&mask) {
                let factor = (f32::from(mask) / 255.0) * scale;
                let (glow, under) = (blurred.map(f32::from), pixel.map(f32::from));
                let sum: [i32; 4] = std::array::from_fn(|i| {
                    let add = (glow[i] / 255.0) * factor;
                    round_up_from_half((under[i] / 255.0 + add).clamp(0.0, 1.0) * 255.0)
                });
                *pixel = [sum[0] as u8, sum[1] as u8, sum[2] as u8, pixel[3]];
            }
            remaining -= 1.0;
        }
    }
}

fn blend_over(dst: u8, src: u8) -> u8 {
    let src = u16::from(src);
    let dst = u16::from(dst);
    (src + (dst * (255 - src) + 127) / 255).min(255) as u8
}

fn draw_point(mask: &mut [u8], gradient: &Gradient, point: &BloomPoint, view: (i32, i32)) {
    let scale = point.radius * 2.0 / gradient.frame_width;
    if !(scale > 0.0) {
        return;
    }
    let px = point.x - view.0 as f32;
    let py = point.y - view.1 as f32;
    let alpha = point.alpha.clamp(0.0, 1.0);
    let left = px - gradient.origin.0 * scale;
    let right = px + (gradient.width as f32 - gradient.origin.0) * scale;
    let top = py - gradient.origin.1 * scale;
    let bottom = py + (gradient.height as f32 - gradient.origin.1) * scale;
    let x0 = (left.floor() as i32).max(0);
    let x1 = (right.ceil() as i32).min(WIDTH as i32);
    let y0 = (top.floor() as i32).max(0);
    let y1 = (bottom.ceil() as i32).min(HEIGHT as i32);
    let inverse = 1.0 / scale;
    let width = gradient.width as usize;
    for y in y0..y1 {
        let ly = gradient.origin.1 + (y as f32 + 0.5 - py) * inverse;
        if ly < 0.0 || ly >= gradient.height as f32 {
            continue;
        }
        let ty = ly.floor() as usize;
        for x in x0..x1 {
            let lx = gradient.origin.0 + (x as f32 + 0.5 - px) * inverse;
            if lx < 0.0 || lx >= gradient.width as f32 {
                continue;
            }
            let tx = lx.floor() as usize;
            let texel_alpha = gradient.pixels[(ty * width + tx) * 4 + 3];
            let source = (f32::from(texel_alpha) * alpha).round() as u8;
            let slot = &mut mask[y as usize * WIDTH + x as usize];
            *slot = blend_over(*slot, source);
        }
    }
}

/// Weights of `GaussianBlur9`, from the first tap to the last.
pub const BLUR_WEIGHTS: [f32; 9] = [0.05, 0.09, 0.12, 0.15, 0.18, 0.15, 0.12, 0.09, 0.05];

/// The weighted sum of nine rows, for each place in them. Adds in the order of
/// the shader, as the sum is not the same in another. Written as one plain loop
/// over whole rows, which the compiler turns into vector code.
pub(crate) fn nine_taps(taps: [&[f32]; 9], sums: &mut [f32]) {
    let count = sums.len();
    let [a, b, c, d, e, f, g, h, i] = taps.map(|tap| &tap[..count]);
    let w = BLUR_WEIGHTS;
    for at in 0..count {
        sums[at] = a[at] * w[0]
            + b[at] * w[1]
            + c[at] * w[2]
            + d[at] * w[3]
            + e[at] * w[4]
            + f[at] * w[5]
            + g[at] * w[6]
            + h[at] * w[7]
            + i[at] * w[8];
    }
}

/// `f32::round` for values that fit an `i32` and are not negative. The library's
/// is a call for each value on processors without an instruction for it.
fn round_up_from_half(value: f32) -> i32 {
    let whole = value as i32;
    whole + i32::from(value - whole as f32 >= 0.5)
}

/// `GaussianBlur.Blur` with the nine-tap technique and no fade.
/// Returns an empty buffer unless the input is exactly one gameplay frame.
pub fn blur9(pixels: &[[u8; 4]]) -> Vec<[u8; 4]> {
    if pixels.len() != WIDTH * HEIGHT {
        return Vec::new();
    }
    blur9_rows(pixels, 0..HEIGHT)
}

/// [`blur9`] for some rows of the frame. The others stay clear.
fn blur9_rows(pixels: &[[u8; 4]], rows: Range<usize>) -> Vec<[u8; 4]> {
    const ROW: usize = WIDTH * 4;
    // Four pixels more on each side, which repeat the one at the edge.
    const PAD: usize = 4 * 4;
    let mut across = vec![0.0f32; ROW * HEIGHT];
    let mut padded = [0.0f32; ROW + PAD * 2];
    let near = rows.start.saturating_sub(4)..(rows.end + 4).min(HEIGHT);
    for y in near {
        let row = pixels[y * WIDTH..][..WIDTH].as_flattened();
        for (to, from) in padded[PAD..].iter_mut().zip(row) {
            *to = f32::from(*from);
        }
        for pad in 0..PAD {
            padded[pad] = f32::from(row[pad % 4]);
            padded[PAD + ROW + pad] = f32::from(row[ROW - 4 + pad % 4]);
        }
        let taps = std::array::from_fn(|tap| &padded[tap * 4..]);
        let sums = &mut across[y * ROW..][..ROW];
        nine_taps(taps, sums);
        // The first pass goes through a buffer of whole bytes.
        for sum in sums {
            *sum = round_up_from_half(*sum) as f32;
        }
    }
    let mut output = vec![[0u8; 4]; WIDTH * HEIGHT];
    let mut sums = [0.0f32; ROW];
    for y in rows {
        let taps = std::array::from_fn(|tap: usize| {
            let from = (y + tap).saturating_sub(4).min(HEIGHT - 1);
            &across[from * ROW..][..ROW]
        });
        nine_taps(taps, &mut sums);
        let row = output[y * WIDTH..][..WIDTH].as_flattened_mut();
        for (to, sum) in row.iter_mut().zip(sums) {
            *to = round_up_from_half(sum) as u8;
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lut_from(texel: impl Fn(usize, usize, usize) -> [u8; 3]) -> Lut {
        let mut texels = vec![[0u8; 3]; LUT_TEXELS];
        for b in 0..LUT_SIZE {
            for g in 0..LUT_SIZE {
                for r in 0..LUT_SIZE {
                    texels[g * LUT_WIDTH + b * LUT_SIZE + r] = texel(b, g, r);
                }
            }
        }
        Lut::from_texels(texels).unwrap()
    }

    #[test]
    fn lut_lookup_interpolates_texels_like_the_shader() {
        let lut = lut_from(|b, g, r| [(r * 16) as u8, (g * 16) as u8, (b * 16) as u8]);
        let close =
            |a: [f32; 3], b: [f32; 3]| (0..3).all(|channel| (a[channel] - b[channel]).abs() < 1e-4);
        // Red reaches 15 intervals, green and blue 16 with the last clamped.
        assert!(close(
            lut.sample(2.0 / 15.0, 1.0 / 16.0, 1.0 / 16.0),
            [32.0 / 255.0, 16.0 / 255.0, 16.0 / 255.0,]
        ));
        // Half red interpolates columns 7 and 8; green sits on row 8; blue
        // picks slice 8 exactly.
        let half = lut.sample(0.5, 0.5, 0.5);
        assert!((half[0] - 120.0 / 255.0).abs() < 1e-4);
        assert!((half[1] - 128.0 / 255.0).abs() < 1e-4);
        assert!((half[2] - 128.0 / 255.0).abs() < 1e-4);
        // Blue half way between slices 7 and 8.
        let slices = lut.sample(0.0, 0.0, 7.5 / 16.0);
        assert!((slices[2] - 120.0 / 255.0).abs() < 1e-4);
        // One clamps green to row 15 and blue to slice 15.
        let top = lut.sample(1.0, 1.0, 1.0);
        assert!(close(top, [240.0 / 255.0; 3]));
    }

    #[test]
    fn identity_lut_is_preserved_and_bypassed() {
        let identity = Lut::identity();
        assert!(identity.is_identity());
        assert_eq!(identity.texel(3, 5, 7), [7 * 17, 5 * 17, 3 * 17]);
        let original = vec![
            [10, 128, 240, 255],
            [0, 0, 0, 255],
            [255, 255, 255, 255],
            [200, 50, 75, 123],
        ];
        let mut pixels = original.clone();
        apply_single(&mut pixels, &identity);
        assert_eq!(pixels, original);
        let state = GradeState::new(
            Arc::new(Luts {
                map: HashMap::from([("none".to_owned(), Arc::new(identity))]),
                none: Arc::new(Lut::identity()),
            }),
            Some("none"),
            CoreMode::None,
        );
        state.render(&mut pixels, Some("none"));
        assert_eq!(pixels, original);
    }

    #[test]
    fn two_lut_crossfade_blends_percent_and_keeps_alpha() {
        let black = lut_from(|_, _, _| [0, 0, 0]);
        let white = lut_from(|_, _, _| [255, 255, 255]);
        let original = vec![[100, 50, 25, 200]];
        let mut pixels = original.clone();
        apply_crossfade(&mut pixels, &black, &white, 0.25);
        assert_eq!(pixels, vec![[50, 50, 50, 200]]);
        pixels = original.clone();
        apply_crossfade(&mut pixels, &black, &white, 0.5);
        assert_eq!(pixels, vec![[100, 100, 100, 200]]);
        pixels = original.clone();
        apply_grade(&mut pixels, &black, &white, false, 0.0);
        assert_eq!(pixels, vec![[0, 0, 0, 200]]);
        pixels = original.clone();
        apply_grade(&mut pixels, &black, &white, false, 1.0);
        assert_eq!(pixels, vec![[200, 200, 200, 200]]);
        pixels = original.clone();
        apply_grade(&mut pixels, &white, &black, true, 0.5);
        assert_eq!(pixels, vec![[200, 200, 200, 200]]);
    }

    #[test]
    fn gaussian_blur_uses_the_nine_tap_weights_and_clamps() {
        let mut frame = vec![[0u8; 4]; WIDTH * HEIGHT];
        frame[5 * WIDTH + 5] = [255, 255, 255, 255];
        let blurred = blur9(&frame);
        assert_eq!(blurred[5 * WIDTH + 5][0], 8);
        assert_eq!(blurred[5 * WIDTH + 6][0], 7);
        assert_eq!(blurred[5 * WIDTH + 7][0], 6);
        assert_eq!(blurred[5 * WIDTH + 8][0], 4);
        assert_eq!(blurred[5 * WIDTH + 9][0], 2);
        assert_eq!(
            blurred[4 * WIDTH + 4][0],
            (255.0 * 0.15 * 0.15_f32).round() as u8
        );
        assert_eq!(blurred[0][0], 0);
        // At the edge the outside taps clamp onto the first pixel.
        let mut edge = vec![[0u8; 4]; WIDTH * HEIGHT];
        edge[0] = [255, 255, 255, 255];
        let blurred = blur9(&edge);
        assert_eq!(blurred[0][0], 89);
        assert_eq!(blurred[1][0], 62);
    }

    fn test_gradient() -> Gradient {
        Gradient {
            width: 1,
            height: 1,
            pixels: vec![255, 255, 255, 255],
            origin: (0.5, 0.5),
            frame_width: 1.0,
        }
    }

    #[test]
    fn bloom_mask_composes_points_cutouts_base_and_strength() {
        let renderer = BloomRenderer {
            gradient: Some(test_gradient()),
        };
        let flat = |value: u8| {
            let mut frame = Frame::default();
            frame.pixels.fill([value, value, value, 255]);
            frame
        };
        let at = |frame: &Frame, x: usize, y: usize| frame.pixels[y * WIDTH + x][0];

        let mut scene = BloomScene::new(0.0, 1.0);
        scene.add_point(10.0, 10.0, 1.0, 4.0);
        let mut frame = flat(100);
        renderer.apply(&mut frame, &scene, (0, 0));
        assert_eq!(at(&frame, 10, 10), 200);
        assert_eq!(at(&frame, 0, 0), 100);

        let mut cut = scene.clone();
        cut.add_cutout(8, 8, 12, 12, 1.0);
        let mut frame = flat(100);
        renderer.apply(&mut frame, &cut, (0, 0));
        assert_eq!(at(&frame, 10, 10), 100);
        assert_eq!(at(&frame, 1, 10), 100);

        let mut base = BloomScene::new(0.5, 1.0);
        let mut frame = flat(100);
        renderer.apply(&mut frame, &base, (0, 0));
        assert_eq!(at(&frame, 0, 0), 150);

        base.add_point(10.0, 10.0, 1.0, 4.0);
        let mut frame = flat(100);
        renderer.apply(&mut frame, &base, (0, 0));
        assert_eq!(at(&frame, 10, 10), 200);
        assert_eq!(at(&frame, 0, 0), 150);

        let mut full = BloomScene::new(1.0, 0.5);
        let mut frame = flat(100);
        renderer.apply(&mut frame, &full, (0, 0));
        assert_eq!(at(&frame, 0, 0), 150);
        full.strength = 2.0;
        let mut frame = flat(100);
        renderer.apply(&mut frame, &full, (0, 0));
        assert_eq!(at(&frame, 0, 0), 255);
        full.strength = 0.0;
        let mut frame = flat(100);
        renderer.apply(&mut frame, &full, (0, 0));
        assert_eq!(at(&frame, 0, 0), 100);
    }

    #[test]
    fn color_grade_state_snaps_next_and_steps_by_speed() {
        let state =
            |grade: Option<&str>| GradeState::new(Arc::new(Luts::empty()), grade, CoreMode::None);
        let mut grade = state(Some("oldsite"));
        let mut session = Some("oldsite".to_owned());
        grade.ease = 0.4;
        grade.snap(&mut session, Some("oldsite"));
        assert_eq!(grade.ease, 0.4);
        grade.snap(&mut session, Some("none"));
        assert_eq!(session.as_deref(), Some("none"));
        assert_eq!(grade.last.as_deref(), Some("none"));
        assert_eq!(grade.ease, 0.0);
        assert_eq!(grade.speed, 1.0);

        grade.next(&mut session, Some("reflection"), 0.5);
        assert_eq!(session.as_deref(), Some("reflection"));
        assert_eq!(grade.last.as_deref(), Some("none"));
        assert_eq!(grade.ease, 0.0);
        assert_eq!(grade.speed, 0.5);
        for step in 1..=4 {
            grade.update(session.as_deref(), 0.5);
            assert!((grade.ease - 0.25 * step as f32).abs() < 1e-6);
        }
        assert_eq!(grade.ease, 1.0);
        grade.update(session.as_deref(), 0.5);
        assert_eq!(grade.ease, 0.0);
        assert_eq!(grade.last.as_deref(), Some("reflection"));
        grade.ease = 0.3;
        grade.speed = 0.7;
        grade.next(&mut session, Some("reflection"), 0.1);
        assert_eq!(grade.ease, 0.3);
        assert_eq!(grade.speed, 0.7);
        grade.reset(Some("feelingdown"), CoreMode::Cold);
        assert_eq!(grade.last.as_deref(), Some("feelingdown"));
        assert_eq!(grade.ease, 0.0);
        assert_eq!(grade.speed, 1.0);
        assert_eq!(grade.core_mode, CoreMode::Cold);
    }

    #[test]
    fn heatwave_switching_follows_core_mode_and_room_filter() {
        use crate::maps::{Attributes, Value};
        let backdrop = Backdrop {
            name: "heatwave".to_owned(),
            attributes: Attributes(vec![(
                "only".to_owned(),
                Value::Text("a-*,b-*,c-*,d-*".to_owned()),
            )]),
            tags: Vec::new(),
        };
        let heatwave = Heatwave::from_foregrounds(std::slice::from_ref(&backdrop));
        let mut session = Session::default();
        assert!(heatwave.is_visible("a-00", &session));
        assert!(!heatwave.is_visible("e-00", &session));
        let absent = Heatwave::from_foregrounds(&[]);
        assert!(!absent.is_visible("a-00", &session));
        let mut untouched =
            GradeState::new(Arc::new(Luts::empty()), Some("oldsite"), CoreMode::Hot);
        untouched.heatwave(&absent, "a-00", &mut session);
        assert_eq!(session.color_grade, None);
        assert_eq!(untouched.last.as_deref(), Some("oldsite"));

        let mut grade = GradeState::new(Arc::new(Luts::empty()), None, CoreMode::Hot);
        grade.heatwave(&heatwave, "a-00", &mut session);
        assert_eq!(session.color_grade.as_deref(), Some("hot"));
        assert_eq!(grade.last, None);
        assert_eq!(grade.ease, 0.0);
        assert!(grade.heatwave_shown);
        grade.update(session.color_grade.as_deref(), 0.5);
        assert!((grade.ease - 0.5).abs() < 1e-6);

        grade.set_core_mode(CoreMode::Cold);
        grade.heatwave(&heatwave, "a-00", &mut session);
        assert_eq!(session.color_grade.as_deref(), Some("cold"));
        assert_eq!(grade.last.as_deref(), Some("cold"));
        assert_eq!(grade.ease, 0.0);

        grade.heatwave(&heatwave, "e-00", &mut session);
        assert_eq!(session.color_grade.as_deref(), Some("none"));
        assert_eq!(grade.last.as_deref(), Some("cold"));
        assert!(!grade.heatwave_shown);
        grade.update(session.color_grade.as_deref(), 0.25);
        let ease = grade.ease;
        grade.heatwave(&heatwave, "e-00", &mut session);
        grade.update(session.color_grade.as_deref(), 0.25);
        assert!(grade.ease > ease);

        let defaults: Vec<f32> = (0..11).map(area_bloom_base).collect();
        assert_eq!(defaults, AREA_BLOOM_BASE.to_vec());
        assert_eq!(area_color_grade(2), Some("oldsite"));
        assert_eq!(area_color_grade(6), Some("reflection"));
        assert_eq!(area_color_grade(9), None);
    }
}
