//! The game's 320x180 light pass, in software.
//!
//! The original renders each vertex light's gradient and occluders into one
//! channel of one cell of a 1024x1024 buffer, accumulates the cells into a
//! 320x180 light target with additive blending, blurs it with two clamped
//! nine-tap passes, and subtracts the inverted, dithered result from the
//! gameplay layer. This module keeps that order and its fixed-point
//! boundaries so a frame can be composed without a GPU.

use crate::color_grade::nine_taps;
use crate::maps::{Map, Room};
use crate::runtime::ease;
use crate::runtime::{Frame, HEIGHT, WIDTH};
use crate::save::Session;
use crate::solids::{Rect, AIR, TILE_SIZE};

/// The original's `MaxLights`.
pub const MAX_LIGHTS: usize = 64;
/// The original clamps gradient radii to this before drawing the cell.
pub const GRADIENT_LIMIT: f32 = 120.0;
const CIRCLE_SEGMENTS: usize = 20;

/// An XNA `Color` as its four bytes.
pub type Color = [u8; 4];

pub const WHITE: Color = [255, 255, 255, 255];
/// `Color.Lerp(Color.White, Color.Cyan, 0.5f)`.
pub const TORCH_COLOR: Color = [127, 255, 255, 255];
/// `Color.Lerp(Color.White, Color.Orange, 0.5f)`.
pub const TORCH_START_LIT_COLOR: Color = [255, 210, 127, 255];
/// `Color.LightSeaGreen`.
pub const LIGHT_SEA_GREEN: Color = [32, 178, 170, 255];
/// `Color.PaleVioletRed`, which campfires and Badeline give off.
pub const PALE_VIOLET_RED: Color = [219, 112, 147, 255];
/// `Color.Teal`.
pub const TEAL: Color = [0, 128, 128, 255];
/// `Color.Aqua`.
pub const AQUA: Color = [0, 255, 255, 255];
/// `Color.AliceBlue`.
pub const ALICE_BLUE: Color = [240, 248, 255, 255];
/// Between which radii the light of a `BirdNPC` fades.
pub const BIRD_FADES: (f32, f32) = (8.0, 32.0);
/// `Color.LawnGreen`.
pub const LAWN_GREEN: Color = [124, 252, 0, 255];

/// The original's 4x4 Bayer offsets, already in units of 1/256 as the
/// `InvertDither` shader adds them.
const DITHER: [f32; 16] = [
    -0.4375, 0.3125, -0.25, 0.5,
    0.0625, -0.1875, 0.25, 0.0,
    -0.3125, 0.4375, -0.375, 0.375,
    0.1875, -0.0625, 0.125, -0.125,
];

/// One `VertexLight` as the renderer needs it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Light {
    /// Centre in world pixels, already including the component offset.
    pub x: f32,
    pub y: f32,
    pub color: Color,
    pub alpha: f32,
    pub start: f32,
    pub end: f32,
    pub visible: bool,
}

impl Light {
    /// A light that starts to fade `start` pixels from its middle and ends at
    /// `end`.
    pub fn new((x, y): (f32, f32), color: Color, alpha: f32, (start, end): (f32, f32)) -> Light {
        Light {
            x,
            y,
            color,
            alpha,
            start,
            end,
            visible: true,
        }
    }

    /// The light of a bird whose feet are here.
    pub fn bird((x, y): (f32, f32)) -> Light {
        Light::new((x, y - 8.0), WHITE, 1.0, BIRD_FADES)
    }
}

/// One `LightOcclude` rectangle, in world pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Occluder {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    /// Opacity of the occluder. One blocks all light, zero none.
    pub alpha: f32,
}

/// One `EffectCutout` rectangle, in world pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cutout {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    /// Opacity of the cutout. One blocks all light, zero none.
    pub alpha: f32,
}

/// The map's hand-placed foreground scenery tiles, which cut light fully.
#[derive(Clone, Debug, Default)]
pub struct ForegroundTiles {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    cells: Vec<bool>,
}

impl ForegroundTiles {
    pub fn from_map(map: &Map) -> Self {
        let mut left = i32::MAX;
        let mut top = i32::MAX;
        let mut right = i32::MIN;
        let mut bottom = i32::MIN;
        for room in &map.rooms {
            let x = room.bounds.x / TILE_SIZE;
            let y = room.bounds.y / TILE_SIZE;
            let width = (room.bounds.width + TILE_SIZE - 1) / TILE_SIZE;
            let height = (room.bounds.height + TILE_SIZE - 1) / TILE_SIZE;
            left = left.min(x);
            top = top.min(y);
            right = right.max(x + width);
            bottom = bottom.max(y + height);
        }
        if left >= right || top >= bottom {
            return Self::default();
        }
        let (width, height) = (right - left, bottom - top);
        let mut cells = vec![false; (width * height) as usize];
        for room in &map.rooms {
            let ox = room.bounds.x / TILE_SIZE;
            let oy = room.bounds.y / TILE_SIZE;
            for y in 0..room.foreground_tiles.height {
                for x in 0..room.foreground_tiles.width {
                    if room.foreground_tiles.get(x as i32, y as i32) >= 0 {
                        let tx = ox + x as i32 - left;
                        let ty = oy + y as i32 - top;
                        if (0..width).contains(&tx) && (0..height).contains(&ty) {
                            cells[(ty * width + tx) as usize] = true;
                        }
                    }
                }
            }
        }
        ForegroundTiles {
            x: left,
            y: top,
            width,
            height,
            cells,
        }
    }

    pub fn has(&self, tile_x: i32, tile_y: i32) -> bool {
        let x = tile_x - self.x;
        let y = tile_y - self.y;
        (0..self.width).contains(&x)
            && (0..self.height).contains(&y)
            && self.cells[(y * self.width + x) as usize]
    }

    /// How many world tiles hold a foreground scenery tile.
    pub fn len(&self) -> usize {
        self.cells.iter().filter(|&&cell| cell).count()
    }

    pub fn is_empty(&self) -> bool {
        !self.cells.iter().any(|&cell| cell)
    }
}

/// World terrain as the lighting pass asks for it.
pub trait TileMask {
    fn solid(&self, tile_x: i32, tile_y: i32) -> bool;
}

impl TileMask for crate::solids::TileMap {
    fn solid(&self, tile_x: i32, tile_y: i32) -> bool {
        self.tile(tile_x, tile_y) != AIR
    }
}

/// Everything outside the lights that masks them.
pub struct Mask<'a> {
    pub tiles: &'a dyn TileMask,
    pub foreground: &'a ForegroundTiles,
    pub occluders: &'a [Occluder],
    pub cutouts: &'a [Cutout],
}

/// A rectangle in the original's integer pixel coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct IRect {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

impl IRect {
    const fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        IRect {
            x,
            y,
            width,
            height,
        }
    }

    const fn right(self) -> i32 {
        self.x + self.width
    }

    const fn bottom(self) -> i32 {
        self.y + self.height
    }

    const fn center_x(self) -> i32 {
        self.x + self.width / 2
    }

    const fn center_y(self) -> i32 {
        self.y + self.height / 2
    }

    fn intersects(self, other: IRect) -> bool {
        self.x < other.right()
            && self.right() > other.x
            && self.y < other.bottom()
            && self.bottom() > other.y
    }

    fn clamp_to(self, other: IRect) -> IRect {
        let left = self.x.max(other.x);
        let top = self.y.max(other.y);
        let right = self.right().min(other.right());
        let bottom = self.bottom().min(other.bottom());
        IRect::new(left, top, (right - left).max(0), (bottom - top).max(0))
    }
}

/// One shadow polygon's edge, relative to the light cell's centre.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Shadow {
    sx: f32,
    sy: f32,
    ex: f32,
    ey: f32,
    /// Shortest sweep from the start ray to the end ray, in (-pi, pi].
    dir: f32,
    mask: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct CutoutMask {
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    mask: f32,
}

/// `Calc.AngleDiff`.
fn angle_diff(from: f32, to: f32) -> f32 {
    let mut diff = to - from;
    while diff > std::f32::consts::PI {
        diff -= std::f32::consts::TAU;
    }
    while diff <= -std::f32::consts::PI {
        diff += std::f32::consts::TAU;
    }
    diff
}

/// The value of the original's 20-segment gradient at a cell offset.
///
/// The gradient is a fan of triangles whose inner ring has value one and
/// whose outer ring has value zero. Between the rings the value is linear
/// along each ray, between the two rings' polygon boundaries.
pub fn gradient_value(px: f32, py: f32, start: f32, end: f32) -> f32 {
    let r = (px * px + py * py).sqrt();
    if r <= 0.0 {
        return 1.0;
    }
    let step = std::f32::consts::TAU / CIRCLE_SEGMENTS as f32;
    let half = step * 0.5;
    // The inner polygon never reaches past start*cos(half) and the outer
    // polygon never reaches past end, so most pixels skip the angle.
    if r <= start * half.cos() {
        return 1.0;
    }
    if r >= end {
        return 0.0;
    }
    let angle = py.atan2(px);
    let mut around = angle % std::f32::consts::TAU;
    if around < 0.0 {
        around += std::f32::consts::TAU;
    }
    let sector = (around / step).floor();
    let middle = (sector + 0.5) * step;
    let delta = around - middle;
    let scale = half.cos() / delta.cos();
    let inner = start * scale;
    let outer = end * scale;
    if r <= inner {
        return 1.0;
    }
    if r >= outer || outer <= inner {
        return 0.0;
    }
    (outer - r) / (outer - inner)
}

/// Makes a shadow from two cell-relative edge vectors, as `SetOccluder` does.
fn make_shadow(sx: f32, sy: f32, ex: f32, ey: f32, mask: f32) -> Option<Shadow> {
    if (sx == 0.0 && sy == 0.0) || (ex == 0.0 && ey == 0.0) || (sx == ex && sy == ey) {
        return None;
    }
    let dir = angle_diff(sy.atan2(sx), ey.atan2(ex));
    if dir == 0.0 {
        return None;
    }
    Some(Shadow {
        sx,
        sy,
        ex,
        ey,
        dir,
        mask,
    })
}

/// Whether a cell offset falls inside the shadow polygon of one edge.
fn shadow_hits(shadow: &Shadow, px: f32, py: f32) -> bool {
    let cs = shadow.sx * py - shadow.sy * px;
    let ce = shadow.ex * py - shadow.ey * px;
    let within = if shadow.dir > 0.0 {
        cs >= 0.0 && ce <= 0.0
    } else {
        cs <= 0.0 && ce >= 0.0
    };
    if !within {
        return false;
    }
    let dx = shadow.ex - shadow.sx;
    let dy = shadow.ey - shadow.sy;
    let origin_side = dx * (-shadow.sy) - dy * (-shadow.sx);
    if origin_side == 0.0 {
        return false;
    }
    let point_side = dx * (py - shadow.sy) - dy * (px - shadow.sx);
    origin_side * point_side <= 0.0
}

/// Converts an edge in world pixels to the cell-relative shadow the original
/// builds with `(edge - light).Floor()`.
fn push_shadow(
    out: &mut Vec<Shadow>,
    position: (f32, f32),
    edge_a: (i32, i32),
    edge_b: (i32, i32),
    mask: f32,
) {
    let sx = (edge_a.0 as f32 - position.0).floor();
    let sy = (edge_a.1 as f32 - position.1).floor();
    let ex = (edge_b.0 as f32 - position.0).floor();
    let ey = (edge_b.1 as f32 - position.1).floor();
    if let Some(shadow) = make_shadow(sx, sy, ex, ey, mask) {
        out.push(shadow);
    }
}

/// The four loops of `DrawLightOccluders` over solid terrain tiles.
fn tile_shadows(tiles: &dyn TileMask, bounds: IRect, position: (f32, f32), out: &mut Vec<Shadow>) {
    let left = bounds.x / TILE_SIZE;
    let top = bounds.y / TILE_SIZE;
    let width = bounds.width / TILE_SIZE;
    let height = bounds.height / TILE_SIZE;
    let right = left + width;
    let bottom = top + height;

    // Solid above air, in the top half: its bottom edge casts upwards.
    let mut ty = top;
    while ty < top + height / 2 {
        let mut tx = left;
        while tx < right {
            if tiles.solid(tx, ty) && !tiles.solid(tx, ty + 1) {
                let start = tx;
                tx += 1;
                while tx < right && tiles.solid(tx, ty) && !tiles.solid(tx, ty + 1) {
                    tx += 1;
                }
                let y = (ty + 1) * TILE_SIZE;
                push_shadow(
                    out,
                    position,
                    (start * TILE_SIZE, y),
                    (tx * TILE_SIZE, y),
                    0.0,
                );
            } else {
                tx += 1;
            }
        }
        ty += 1;
    }

    // Solid left of air, in the left half: its right edge casts leftwards.
    let mut i = left;
    while i < left + width / 2 {
        let mut j = top;
        while j < bottom {
            if tiles.solid(i, j) && !tiles.solid(i + 1, j) {
                let start = j;
                j += 1;
                while j < bottom && tiles.solid(i, j) && !tiles.solid(i + 1, j) {
                    j += 1;
                }
                let x = (i + 1) * TILE_SIZE;
                push_shadow(
                    out,
                    position,
                    (x, start * TILE_SIZE),
                    (x, j * TILE_SIZE),
                    0.0,
                );
            } else {
                j += 1;
            }
        }
        i += 1;
    }

    // Solid below air, in the bottom half: its top edge casts downwards.
    let mut k = top + height / 2;
    while k < bottom {
        let mut l = left;
        while l < right {
            if tiles.solid(l, k) && !tiles.solid(l, k - 1) {
                let start = l;
                l += 1;
                while l < right && tiles.solid(l, k) && !tiles.solid(l, k - 1) {
                    l += 1;
                }
                let y = k * TILE_SIZE;
                push_shadow(
                    out,
                    position,
                    (start * TILE_SIZE, y),
                    (l * TILE_SIZE, y),
                    0.0,
                );
            } else {
                l += 1;
            }
        }
        k += 1;
    }

    // Solid right of air, in the right half: its left edge casts rightwards.
    let mut m = left + width / 2;
    while m < right {
        let mut n = top;
        while n < bottom {
            if tiles.solid(m, n) && !tiles.solid(m - 1, n) {
                let start = n;
                n += 1;
                while n < bottom && tiles.solid(m, n) && !tiles.solid(m - 1, n) {
                    n += 1;
                }
                let x = m * TILE_SIZE;
                push_shadow(
                    out,
                    position,
                    (x, start * TILE_SIZE),
                    (x, n * TILE_SIZE),
                    0.0,
                );
            } else {
                n += 1;
            }
        }
        m += 1;
    }
}

/// A light's colour times its alpha, quantized the way `Color * float` does.
fn scaled_color(color: Color, alpha: f32) -> [f32; 4] {
    let mut out = [0.0_f32; 4];
    for (slot, &channel) in out.iter_mut().zip(&color) {
        let value = (f32::from(channel) * alpha) as i32;
        *slot = value.clamp(0, 255) as f32 / 255.0;
    }
    out
}

/// A vertex-colour or mask byte from a float in 0..1, truncating as XNA does.
fn color_byte(value: f32) -> f32 {
    let byte = (value.clamp(0.0, 1.0) * 255.0) as u8;
    f32::from(byte) / 255.0
}

/// Rounds a 0..1 value to a UNORM byte.
fn quantize(value: f32) -> u8 {
    // The cast drops the fraction, as the value is not negative.
    (value.clamp(0.0, 1.0) * 255.0 + 0.5) as i32 as u8
}

/// One pass of the blur over whole rows. The rest of `output` stays as it is.
fn blur_rows(
    input: &[[u8; 3]],
    output: &mut [[u8; 3]],
    horizontal: bool,
    rows: std::ops::Range<usize>,
) {
    const ROW: usize = WIDTH * 3;
    // Four pixels more on each side, which repeat the one at the edge.
    const PAD: usize = 4 * 3;
    let load = |to: &mut [f32], y: usize| {
        let row = input[y * WIDTH..][..WIDTH].as_flattened();
        for (to, from) in to.iter_mut().zip(row) {
            *to = f32::from(*from) / 255.0;
        }
    };
    let mut store = |y: usize, sums: &[f32; ROW]| {
        let row = output[y * WIDTH..][..WIDTH].as_flattened_mut();
        for (to, sum) in row.iter_mut().zip(sums) {
            *to = quantize(*sum);
        }
    };
    let mut sums = [0.0_f32; ROW];
    if horizontal {
        let mut padded = [0.0_f32; ROW + PAD * 2];
        for y in rows {
            load(&mut padded[PAD..][..ROW], y);
            for pad in 0..PAD {
                padded[pad] = padded[PAD + pad % 3];
                padded[PAD + ROW + pad] = padded[PAD + ROW - 3 + pad % 3];
            }
            nine_taps(std::array::from_fn(|tap| &padded[tap * 3..]), &mut sums);
            store(y, &sums);
        }
        return;
    }
    let first = rows.start.saturating_sub(4);
    let last = (rows.end + 4).min(HEIGHT);
    let mut loaded = vec![0.0_f32; ROW * (last - first)];
    for y in first..last {
        load(&mut loaded[(y - first) * ROW..][..ROW], y);
    }
    for y in rows {
        let taps = std::array::from_fn(|tap: usize| {
            let from = (y + tap).saturating_sub(4).min(HEIGHT - 1);
            &loaded[(from - first) * ROW..][..ROW]
        });
        nine_taps(taps, &mut sums);
        store(y, &sums);
    }
}

#[cfg(test)]
fn dither_subtract(pixel: &mut [u8; 4], light: [u8; 3], alpha: f32, x: usize, y: usize) {
    let mut row = [*pixel; 8];
    dither_subtract_row(&mut row, &[light; 8], alpha, y);
    *pixel = row[x];
}

#[cfg(test)]
fn blur_pass(input: &[[u8; 3]], output: &mut [[u8; 3]], horizontal: bool) {
    blur_rows(input, output, horizontal, 0..HEIGHT);
}

/// `DestinationTransparencySubtract` with `InvertDither`, on row `y`.
fn dither_subtract_row(pixels: &mut [[u8; 4]], light: &[[u8; 3]], alpha: f32, y: usize) {
    let alpha_byte = (alpha.clamp(0.0, 1.0) * 255.0) as u32;
    let alpha = alpha_byte as f32 / 255.0;
    let offsets: [f32; 4] = std::array::from_fn(|x| DITHER[(y % 4) * 4 + x] / 256.0);
    for (pixels, light) in pixels.chunks_mut(4).zip(light.chunks(4)) {
        for ((pixel, light), offset) in pixels.iter_mut().zip(light).zip(offsets) {
            let [r, g, b] = light.map(f32::from);
            let [to_r, to_g, to_b, _] = pixel.map(f32::from);
            // Four channels at a time, of which the last is not used.
            let lit = [r, g, b, 0.0];
            let to = [to_r, to_g, to_b, 0.0];
            let kept: [i32; 4] = std::array::from_fn(|i| {
                let source = ((1.0 - lit[i] / 255.0) * alpha + offset).clamp(0.0, 1.0);
                ((to[i] / 255.0 - source).clamp(0.0, 1.0) * 255.0 + 0.5) as i32
            });
            *pixel = [kept[0] as u8, kept[1] as u8, kept[2] as u8, pixel[3]];
        }
    }
}

/// Composes the light pass onto a 320x180 gameplay layer.
pub fn render(
    frame: &mut Frame,
    view: (i32, i32),
    alpha: f32,
    lights: &[Light],
    mask: &Mask,
) {
    let mut buffer = vec![[0_u8; 3]; WIDTH * HEIGHT];
    let mut any = false;
    let (mut min_y, mut max_y) = (HEIGHT, 0_usize);

    // BeforeRender fills the 64 slots in tracker order and keeps only what
    // can touch the view. The draw loop then skips lights that are too small.
    let mut active: Vec<&Light> = Vec::new();
    for light in lights {
        if active.len() == MAX_LIGHTS {
            break;
        }
        if !light.visible
            || light.alpha <= 0.0
            || light.color[3] == 0
            || light.x + light.end <= view.0 as f32
            || light.y + light.end <= view.1 as f32
            || light.x - light.end >= view.0 as f32 + WIDTH as f32
            || light.y - light.end >= view.1 as f32 + HEIGHT as f32
        {
            continue;
        }
        active.push(light);
    }

    let mut shadows: Vec<Shadow> = Vec::new();
    let mut cutout_masks: Vec<CutoutMask> = Vec::new();
    for light in active {
        if light.end < 2.0 {
            continue;
        }
        let v1 = scaled_color(light.color, light.alpha);
        let start = light.start.clamp(0.0, GRADIENT_LIMIT);
        let end = light.end.clamp(0.0, GRADIENT_LIMIT);
        if end <= 0.0 {
            continue;
        }
        let position = (light.x, light.y);

        let light_bounds = IRect::new(
            (position.0 - light.end) as i32,
            (position.1 - light.end) as i32,
            light.end as i32 * 2,
            light.end as i32 * 2,
        );

        shadows.clear();
        cutout_masks.clear();

        for occluder in mask.occluders {
            if occluder.alpha <= 0.0 {
                continue;
            }
            let bounds = IRect::new(
                occluder.x,
                occluder.y,
                occluder.width,
                occluder.height,
            );
            if !bounds.intersects(light_bounds) {
                continue;
            }
            let bounds = bounds.clamp_to(light_bounds);
            let shadow_mask = color_byte(1.0 - occluder.alpha);
            if bounds.bottom() > light_bounds.y && bounds.bottom() < light_bounds.center_y() {
                push_shadow(
                    &mut shadows,
                    position,
                    (bounds.x, bounds.bottom()),
                    (bounds.right(), bounds.bottom()),
                    shadow_mask,
                );
            }
            if bounds.y < light_bounds.bottom() && bounds.y > light_bounds.center_y() {
                push_shadow(
                    &mut shadows,
                    position,
                    (bounds.x, bounds.y),
                    (bounds.right(), bounds.y),
                    shadow_mask,
                );
            }
            if bounds.right() > light_bounds.x && bounds.right() < light_bounds.center_x() {
                push_shadow(
                    &mut shadows,
                    position,
                    (bounds.right(), bounds.y),
                    (bounds.right(), bounds.bottom()),
                    shadow_mask,
                );
            }
            if bounds.x < light_bounds.right() && bounds.x > light_bounds.center_x() {
                push_shadow(
                    &mut shadows,
                    position,
                    (bounds.x, bounds.y),
                    (bounds.x, bounds.bottom()),
                    shadow_mask,
                );
            }
        }

        tile_shadows(mask.tiles, light_bounds, position, &mut shadows);

        let add_cutout = |out: &mut Vec<CutoutMask>, bounds: IRect, value: f32| {
            out.push(CutoutMask {
                x0: bounds.x as f32 - position.0,
                y0: bounds.y as f32 - position.1,
                x1: bounds.right() as f32 - position.0,
                y1: bounds.bottom() as f32 - position.1,
                mask: value,
            });
        };

        for cutout in mask.cutouts {
            if cutout.alpha <= 0.0 {
                continue;
            }
            let bounds = IRect::new(cutout.x, cutout.y, cutout.width, cutout.height);
            if !bounds.intersects(light_bounds) {
                continue;
            }
            let bounds = bounds.clamp_to(light_bounds);
            add_cutout(
                &mut cutout_masks,
                bounds,
                color_byte(1.0 - cutout.alpha),
            );
        }

        let left = light_bounds.x / TILE_SIZE;
        let top = light_bounds.y / TILE_SIZE;
        let width = light_bounds.width / TILE_SIZE;
        let height = light_bounds.height / TILE_SIZE;
        for ty in top..top + height {
            for tx in left..left + width {
                if mask.foreground.has(tx, ty) {
                    add_cutout(
                        &mut cutout_masks,
                        IRect::new(
                            tx * TILE_SIZE,
                            ty * TILE_SIZE,
                            TILE_SIZE,
                            TILE_SIZE,
                        ),
                        0.0,
                    );
                }
            }
        }

        let reach = end * 1.02 + 1.0;
        let left_screen = ((position.0 - view.0 as f32 - reach).floor() as i32).max(0);
        let right_screen =
            ((position.0 - view.0 as f32 + reach).ceil() as i32).min(WIDTH as i32);
        let top_screen = ((position.1 - view.1 as f32 - reach).floor() as i32).max(0);
        let bottom_screen =
            ((position.1 - view.1 as f32 + reach).ceil() as i32).min(HEIGHT as i32);
        if left_screen >= right_screen || top_screen >= bottom_screen {
            continue;
        }

        for sy in top_screen..bottom_screen {
            let world_y = view.1 as f32 + sy as f32 + 0.5;
            let ky = (world_y - position.1).floor();
            let py = ky + 0.5;
            for sx in left_screen..right_screen {
                let world_x = view.0 as f32 + sx as f32 + 0.5;
                let kx = (world_x - position.0).floor();
                let px = kx + 0.5;
                let mut value = gradient_value(px, py, start, end);
                if value <= 0.0 {
                    continue;
                }
                for cutout in &cutout_masks {
                    if px >= cutout.x0
                        && px < cutout.x1
                        && py >= cutout.y0
                        && py < cutout.y1
                        && cutout.mask < value
                    {
                        value = cutout.mask;
                        if value <= 0.0 {
                            break;
                        }
                    }
                }
                if value <= 0.0 {
                    continue;
                }
                for shadow in &shadows {
                    if shadow.mask >= value {
                        continue;
                    }
                    if shadow_hits(shadow, px, py) {
                        value = shadow.mask;
                        if value <= 0.0 {
                            break;
                        }
                    }
                }
                if value <= 0.0 {
                    continue;
                }
                let sum = f32::from(quantize(value)) / 255.0;
                let amount = sum * sum * v1[3];
                let (ux, uy) = (sx as usize, sy as usize);
                let index = uy * WIDTH + ux;
                if amount > 0.0 && (v1[0] > 0.0 || v1[1] > 0.0 || v1[2] > 0.0) {
                    any = true;
                    min_y = min_y.min(uy);
                    max_y = max_y.max(uy);
                }
                for channel in 0..3 {
                    let contribution = amount * v1[channel];
                    let destination = f32::from(buffer[index][channel]) / 255.0;
                    buffer[index][channel] = quantize((destination + contribution).clamp(0.0, 1.0));
                }
            }
        }
    }

    let mut temp = vec![[0_u8; 3]; WIDTH * HEIGHT];
    if any {
        blur_rows(&buffer, &mut temp, true, min_y..max_y + 1);
        let near = min_y.saturating_sub(4)..(max_y + 5).min(HEIGHT);
        blur_rows(&temp, &mut buffer, false, near);
    }

    let rows = frame.pixels.chunks_exact_mut(WIDTH);
    for (y, (pixels, light)) in rows.zip(buffer.chunks_exact(WIDTH)).enumerate() {
        dither_subtract_row(pixels, light, alpha, y);
    }
}

/// One `cancel_ch5_see_theo` brightening tick: four per second toward base.
pub fn brighten(current: f32, target: f32) -> f32 {
    crate::runtime::calc::approach(current, target, 4.0 * crate::runtime::DELTA)
}

/// XNA's `Color.Lerp`, byte by byte.
pub fn lerp_color(from: Color, to: Color, amount: f32) -> Color {
    let amount = amount.clamp(0.0, 1.0);
    let channel = |a: u8, b: u8| -> u8 {
        (f32::from(a) + (f32::from(b) - f32::from(a)) * amount) as i32 as u8
    };
    [
        channel(from[0], to[0]),
        channel(from[1], to[1]),
        channel(from[2], to[2]),
        channel(from[3], to[3]),
    ]
}

/// A room's `Torch` entities and their lights.
#[derive(Clone, Debug)]
pub struct Torch {
    pub id: i32,
    pub x: f32,
    pub y: f32,
    start_lit: bool,
    lit: bool,
    /// Seconds into the one-second turn-on tween.
    turning_on: Option<f32>,
    /// Seconds into the looping "on" animation.
    on_time: f32,
    /// Seconds into the current clip.
    anim_time: f32,
}

impl Torch {
    pub fn load_room(room: &Room, session: &Session) -> Vec<Torch> {
        let mut torches = Vec::new();
        for entity in &room.entities {
            if entity.name != "torch" {
                continue;
            }
            let id = crate::save::EntityId::new(&room.name, entity.id);
            if session.do_not_load.contains(&id) {
                continue;
            }
            let start_lit = entity.attributes.bool("startLit").unwrap_or(false);
            let lit_by_flag = session.flag(&format!("torch_{}:{}", room.name, entity.id));
            torches.push(Torch {
                id: entity.id,
                x: room.bounds.x as f32 + entity.position.x,
                y: room.bounds.y as f32 + entity.position.y,
                start_lit,
                lit: start_lit || lit_by_flag,
                turning_on: None,
                on_time: 0.0,
                anim_time: 0.0,
            });
        }
        torches
    }

    pub fn update(&mut self, delta: f32) {
        if !self.lit {
            return;
        }
        self.anim_time += delta;
        if let Some(elapsed) = &mut self.turning_on {
            *elapsed += delta;
            if *elapsed >= 1.0 {
                let on_time = *elapsed - 0.24;
                self.on_time = on_time;
                self.turning_on = None;
            }
        } else {
            self.on_time += delta;
        }
    }

    /// Whether the player touches this unlit torch, lighting it.
    pub fn try_light(&mut self, player: Rect) -> bool {
        if self.lit {
            return false;
        }
        let area = Rect::new(self.x as i32 - 16, self.y as i32 - 16, 32, 32);
        if !area.overlaps(player) {
            return false;
        }
        self.lit = true;
        self.turning_on = Some(0.0);
        self.on_time = 0.0;
        self.anim_time = 0.0;
        true
    }

    pub fn id(&self) -> i32 {
        self.id
    }

    pub fn is_lit(&self) -> bool {
        self.lit
    }

    pub fn light(&self) -> Option<Light> {
        if !self.lit {
            return None;
        }
        if let Some(elapsed) = self.turning_on {
            if elapsed == 0.0 {
                return Some(Light {
                    x: self.x,
                    y: self.y,
                    color: TORCH_COLOR,
                    alpha: 1.0,
                    start: 48.0,
                    end: 64.0,
                    visible: true,
                });
            }
            let eased = ease::back_out(elapsed.min(1.0));
            Some(Light {
                x: self.x,
                y: self.y,
                color: lerp_color(WHITE, TORCH_COLOR, eased),
                alpha: 1.0,
                start: 48.0 + (1.0 - eased) * 32.0,
                end: 64.0 + (1.0 - eased) * 32.0,
                visible: true,
            })
        } else {
            Some(Light {
                x: self.x,
                y: self.y,
                color: if self.start_lit {
                    TORCH_START_LIT_COLOR
                } else {
                    TORCH_COLOR
                },
                alpha: 1.0,
                start: 48.0,
                end: 64.0,
                visible: true,
            })
        }
    }

    /// Opacity of its bloom, 8 pixels wide: twice as strong as it catches fire.
    pub fn bloom(&self) -> Option<f32> {
        // The light is larger by the same measure.
        self.light()
            .map(|light| 0.5 + 0.5 * (light.start - 48.0) / 32.0)
    }

    /// The atlas prefix and frame for the torch's sprite.
    pub fn sprite(&self) -> (&'static str, usize) {
        let prefix = if self.start_lit {
            "objects/temple/litTorch"
        } else {
            "objects/temple/torch"
        };
        if !self.lit {
            return (prefix, 0);
        }
        if let Some(elapsed) = self.turning_on {
            let frame = if elapsed < 0.08 {
                1
            } else if elapsed < 0.16 {
                2
            } else if elapsed < 0.24 {
                3
            } else {
                3 + (((elapsed - 0.24) / 0.08) as usize % 6)
            };
            (prefix, frame)
        } else {
            (prefix, 3 + ((self.on_time / 0.08) as usize % 6))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::DELTA;

    struct Grid {
        cells: Vec<(i32, i32)>,
    }

    impl TileMask for Grid {
        fn solid(&self, tile_x: i32, tile_y: i32) -> bool {
            self.cells.contains(&(tile_x, tile_y))
        }
    }

    fn empty_mask<'a>(tiles: &'a dyn TileMask, foreground: &'a ForegroundTiles) -> Mask<'a> {
        Mask {
            tiles,
            foreground,
            occluders: &[],
            cutouts: &[],
        }
    }

    #[test]
    fn gradient_is_one_inside_start_and_zero_outside_end() {
        assert!((gradient_value(0.5, 0.5, 32.0, 64.0) - 1.0).abs() < 1e-5);
        assert!((gradient_value(33.5, 33.5, 32.0, 64.0) - 0.50104).abs() < 1e-3);
        assert!((gradient_value(48.5, 0.5, 32.0, 64.0) - 0.4819).abs() < 1e-3);
        assert_eq!(gradient_value(64.5, 0.5, 32.0, 64.0), 0.0);
        assert_eq!(gradient_value(64.5, 64.5, 32.0, 64.0), 0.0);
        // The 20-gon boundary is a little nearer at the middle of an edge
        // than at a vertex, so the same radius holds a lower value there.
        let at_vertex = gradient_value(40.5, 0.5, 32.0, 64.0);
        let at_middle = gradient_value(28.5, 28.5, 32.0, 64.0);
        assert!(at_middle < at_vertex);
        assert!((0.0..=1.0).contains(&at_vertex));
        // Equal rings collapse to a hard circle.
        assert_eq!(gradient_value(15.5, 0.5, 20.0, 20.0), 1.0);
        assert_eq!(gradient_value(25.5, 0.5, 20.0, 20.0), 0.0);
    }

    #[test]
    fn occluder_shadows_cover_beyond_an_edge_and_not_before_it() {
        let above = make_shadow(-20.0, -40.0, 20.0, -40.0, 0.0).unwrap();
        assert!(shadow_hits(&above, 0.5, -80.5));
        assert!(!shadow_hits(&above, 0.5, -20.5));
        assert!(!shadow_hits(&above, 80.5, -80.5));
        assert!(!shadow_hits(&above, -80.5, -80.5));
        let left = make_shadow(-40.0, -20.0, -40.0, 20.0, 0.0).unwrap();
        assert!(shadow_hits(&left, -80.5, 0.5));
        assert!(!shadow_hits(&left, -20.5, 0.5));
        let below = make_shadow(-20.0, 40.0, 20.0, 40.0, 0.0).unwrap();
        assert!(shadow_hits(&below, 0.5, 80.5));
        assert!(!shadow_hits(&below, 0.5, 20.5));
        let right = make_shadow(40.0, -20.0, 40.0, 20.0, 0.0).unwrap();
        assert!(shadow_hits(&right, 80.5, 0.5));
        assert!(!shadow_hits(&right, 20.5, 0.5));
        // A degenerate edge casts nothing.
        assert!(make_shadow(4.0, 4.0, 4.0, 4.0, 0.0).is_none());
    }

    #[test]
    fn tile_edges_cast_one_shadow_per_exposed_run() {
        // Two solid tiles in a row above the light: one bottom edge.
        let tiles = Grid {
            cells: vec![(-1, -2), (0, -2)],
        };
        let bounds = IRect::new(-32, -32, 64, 64);
        let mut shadows = Vec::new();
        tile_shadows(&tiles, bounds, (0.0, 0.0), &mut shadows);
        assert_eq!(shadows.len(), 1);
        assert_eq!((shadows[0].sx, shadows[0].sy), (-8.0, -8.0));
        assert_eq!((shadows[0].ex, shadows[0].ey), (8.0, -8.0));
        assert_eq!(shadows[0].mask, 0.0);

        // A vertical wall to the left casts one shadow from its right edge.
        let tiles = Grid {
            cells: vec![(-2, -1), (-2, 0)],
        };
        let mut shadows = Vec::new();
        tile_shadows(&tiles, bounds, (0.0, 0.0), &mut shadows);
        assert_eq!(shadows.len(), 1);
        assert_eq!((shadows[0].sx, shadows[0].sy), (-8.0, -8.0));
        assert_eq!((shadows[0].ex, shadows[0].ey), (-8.0, 8.0));

        // A fully enclosed solid has no air-facing edge inside the box.
        let tiles = Grid {
            cells: vec![(-1, -1), (0, -1), (-1, 0), (0, 0)],
        };
        let mut shadows = Vec::new();
        tile_shadows(&tiles, bounds, (0.0, 0.0), &mut shadows);
        assert!(shadows.is_empty());
    }

    #[test]
    fn blur_is_two_clamped_nine_tap_passes() {
        assert!((crate::color_grade::BLUR_WEIGHTS.iter().sum::<f32>() - 1.0).abs() < 1e-6);
        let mut input = vec![[0_u8; 3]; WIDTH * HEIGHT];
        input[90 * WIDTH + 100] = [255; 3];
        let mut temp = vec![[0_u8; 3]; WIDTH * HEIGHT];
        let mut output = vec![[0_u8; 3]; WIDTH * HEIGHT];
        blur_pass(&input, &mut temp, true);
        assert_eq!(temp[90 * WIDTH + 100][0], 46);
        assert_eq!(temp[90 * WIDTH + 101][0], 38);
        assert_eq!(temp[90 * WIDTH + 102][0], 31);
        assert_eq!(temp[90 * WIDTH + 103][0], 23);
        assert_eq!(temp[90 * WIDTH + 104][0], 13);
        blur_pass(&temp, &mut output, false);
        assert_eq!(output[90 * WIDTH + 100], [8; 3]);
        assert_eq!(output[90 * WIDTH + 101], [7; 3]);
        assert_eq!(output[91 * WIDTH + 100], [7; 3]);

        // At the corner, PointClamp repeats the edge sample.
        let mut edge = vec![[0_u8; 3]; WIDTH * HEIGHT];
        edge[0] = [255; 3];
        let mut temp = vec![[0_u8; 3]; WIDTH * HEIGHT];
        let mut output = vec![[0_u8; 3]; WIDTH * HEIGHT];
        blur_pass(&edge, &mut temp, true);
        assert_eq!(temp[0][0], 150);
        blur_pass(&temp, &mut output, false);
        assert_eq!(output[0][0], 89);
    }

    #[test]
    fn dither_subtracts_inverted_light_and_keeps_alpha() {
        let mut pixel = [200, 200, 200, 255];
        dither_subtract(&mut pixel, [128, 128, 128], 0.75, 0, 0);
        assert_eq!(pixel, [105, 105, 105, 255]);
        let mut pixel = [200, 200, 200, 255];
        dither_subtract(&mut pixel, [128, 128, 128], 0.75, 3, 0);
        assert_eq!(pixel, [104, 104, 104, 255]);
        // No light in a dark room subtracts the whole alpha, saturating.
        let mut pixel = [255, 255, 255, 255];
        dither_subtract(&mut pixel, [0, 0, 0], 0.75, 0, 0);
        assert_eq!(pixel, [64, 64, 64, 255]);
        let mut pixel = [128, 128, 128, 255];
        dither_subtract(&mut pixel, [0, 0, 0], 0.75, 1, 1);
        assert_eq!(pixel, [0, 0, 0, 255]);
        // Full light leaves the pixel alone, and alpha is never touched.
        let mut pixel = [255, 255, 255, 7];
        dither_subtract(&mut pixel, [255, 255, 255], 0.75, 2, 2);
        assert_eq!(pixel, [255, 255, 255, 7]);
        // The Bayer offsets repeat every four pixels.
        let mut a = [200, 200, 200, 255];
        let mut b = [200, 200, 200, 255];
        dither_subtract(&mut a, [128, 128, 128], 0.75, 0, 0);
        dither_subtract(&mut b, [128, 128, 128], 0.75, 4, 4);
        assert_eq!(a, b);
    }

    #[test]
    fn a_white_light_keeps_its_centre_and_the_corner_stays_dark() {
        let tiles = Grid { cells: Vec::new() };
        let foreground = ForegroundTiles::default();
        let mask = empty_mask(&tiles, &foreground);
        let light = Light {
            x: 160.0,
            y: 90.0,
            color: WHITE,
            alpha: 1.0,
            start: 32.0,
            end: 64.0,
            visible: true,
        };
        let mut frame = Frame::default();
        frame.pixels.fill([255, 255, 255, 255]);
        render(&mut frame, (0, 0), 0.75, &[light], &mask);
        assert_eq!(frame.pixels[0], [64, 64, 64, 255]);
        assert_eq!(frame.pixels[90 * WIDTH + 160], [255, 255, 255, 255]);
        assert!(frame.pixels.iter().all(|pixel| pixel[3] == 255));
        // The corners stay dark in the light target.
        assert!(frame.pixels[0][0] < 70);
    }

    #[test]
    fn lights_can_be_occluded_by_a_cutout_or_shadow() {
        let tiles = Grid { cells: Vec::new() };
        let foreground = ForegroundTiles::default();
        let light = Light {
            x: 160.0,
            y: 90.0,
            color: WHITE,
            alpha: 1.0,
            start: 32.0,
            end: 64.0,
            visible: true,
        };
        let mut open = Frame::default();
        open.pixels.fill([255, 255, 255, 255]);
        render(&mut open, (0, 0), 0.75, &[light], &empty_mask(&tiles, &foreground));

        let tiles_mask: &dyn TileMask = &tiles;
        let cutouts = [Cutout {
            x: 150,
            y: 80,
            width: 20,
            height: 20,
            alpha: 1.0,
        }];
        let mask = Mask {
            tiles: tiles_mask,
            foreground: &foreground,
            occluders: &[],
            cutouts: &cutouts,
        };
        let mut closed = Frame::default();
        closed.pixels.fill([255, 255, 255, 255]);
        render(&mut closed, (0, 0), 0.75, &[light], &mask);
        let centre = 90 * WIDTH + 160;
        assert!(closed.pixels[centre][0] < open.pixels[centre][0]);

        // An edge above the light casts a shadow upwards, capping the light
        // at 1 - 0.2 there while the light's centre is untouched.
        let occluders = [Occluder {
            x: 140,
            y: 70,
            width: 40,
            height: 10,
            alpha: 0.2,
        }];
        let mask = Mask {
            tiles: tiles_mask,
            foreground: &foreground,
            occluders: &occluders,
            cutouts: &[],
        };
        let mut dimmed = Frame::default();
        dimmed.pixels.fill([255, 255, 255, 255]);
        render(&mut dimmed, (0, 0), 0.75, &[light], &mask);
        assert_eq!(dimmed.pixels[centre][0], open.pixels[centre][0]);
        let shadowed = 75 * WIDTH + 160;
        assert!(dimmed.pixels[shadowed][0] + 20 < open.pixels[shadowed][0]);
    }

    #[test]
    fn a_birds_light_is_small_and_above_its_feet() {
        let light = Light::bird((40.0, 50.0));
        assert_eq!((light.x, light.y), (40.0, 42.0));
        assert_eq!((light.start, light.end, light.alpha), (8.0, 32.0, 1.0));
        assert_eq!(light.color, WHITE);
    }

    #[test]
    fn a_torchs_bloom_is_strongest_as_it_catches_fire() {
        let mut torch = Torch {
            id: 1,
            x: 0.0,
            y: 0.0,
            start_lit: false,
            lit: false,
            turning_on: None,
            on_time: 0.0,
            anim_time: 0.0,
        };
        assert_eq!(torch.bloom(), None);
        assert!(torch.try_light(Rect::new(0, 0, 8, 11)));
        torch.update(0.01);
        let first = torch.bloom().unwrap();
        assert!(first > 0.9 && first <= 1.0, "{first}");
        torch.update(1.0);
        assert_eq!(torch.bloom(), Some(0.5));
    }

    #[test]
    fn torch_lights_follow_start_lit_activation_and_the_flag() {
        let start_lit = Torch {
            id: 1,
            x: 10.0,
            y: 20.0,
            start_lit: true,
            lit: true,
            turning_on: None,
            on_time: 0.0,
            anim_time: 0.0,
        };
        let light = start_lit.light().unwrap();
        assert_eq!(light.color, TORCH_START_LIT_COLOR);
        assert_eq!((light.start, light.end), (48.0, 64.0));
        assert_eq!(start_lit.bloom(), Some(0.5));
        assert_eq!(start_lit.sprite(), ("objects/temple/litTorch", 3));

        let mut unlit = Torch {
            id: 2,
            x: 10.0,
            y: 20.0,
            start_lit: false,
            lit: false,
            turning_on: None,
            on_time: 0.0,
            anim_time: 0.0,
        };
        assert!(unlit.light().is_none());
        assert_eq!(unlit.sprite(), ("objects/temple/torch", 0));
        assert!(!unlit.try_light(Rect::new(200, 200, 8, 11)));
        assert!(unlit.try_light(Rect::new(8, 12, 8, 11)));
        let light = unlit.light().unwrap();
        assert_eq!(light.color, TORCH_COLOR);
        assert_eq!((light.start, light.end), (48.0, 64.0));
        assert_eq!(unlit.sprite(), ("objects/temple/torch", 1));
        unlit.update(DELTA);
        let light = unlit.light().unwrap();
        assert!(light.start > 48.0 && light.end > 64.0);
        for _ in 0..80 {
            unlit.update(DELTA);
        }
        let light = unlit.light().unwrap();
        assert_eq!(light.color, TORCH_COLOR);
        assert_eq!((light.start, light.end), (48.0, 64.0));
        assert!(unlit.turning_on.is_none());
        assert_eq!(unlit.sprite().0, "objects/temple/torch");
    }

    #[test]
    fn brighten_approaches_base_lighting_at_four_per_second() {
        let target = 0.15;
        let mut light = 0.75;
        for _ in 0..8 {
            light = brighten(light, target);
            assert!(light > target);
        }
        light = brighten(light, target);
        assert_eq!(light, target);
        assert_eq!(brighten(target, target), target);
        assert_eq!(lerp_color(WHITE, [0, 255, 255, 255], 0.5), TORCH_COLOR);
        assert_eq!(lerp_color(WHITE, [255, 165, 0, 255], 0.5), TORCH_START_LIT_COLOR);
    }
}
