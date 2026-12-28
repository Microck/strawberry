//! Collision queries and simplex noise. Vector operations store their
//! components as floats. Longer scalar expressions stay wide until a store.

use crate::player::{Vec2, vec2};
use crate::runtime::calc;
use crate::solids::{AIR, PlatformKind, Rect, TILE_SIZE, World};

fn wide(x: f32) -> f64 {
    f64::from(x)
}

fn cross(a: Vec2, b: Vec2) -> f64 {
    wide(a.x) * wide(b.y) - wide(a.y) * wide(b.x)
}

/// The fraction along the first segment. Parallel segments never cross,
/// even if they overlap. Endpoints count on both segments.
fn crossing(a: Vec2, b: Vec2, from: Vec2, to: Vec2) -> Option<f32> {
    let edge = b - a;
    let line = to - from;
    let area = cross(edge, line) as f32;
    if area == 0.0 {
        return None;
    }
    let between = from - a;
    // Keep the two ordered comparisons. An unordered parameter passes both
    // tests in Monocle, unlike a Rust range membership check.
    let outside = |t: f32| t < 0.0 || t > 1.0;
    let t = (cross(between, line) / wide(area)) as f32;
    if outside(t) || outside((cross(between, edge) / wide(area)) as f32) {
        return None;
    }
    Some(t)
}

/// Whether the segments cross and where. A miss leaves the point at zero.
pub fn line_check(a: Vec2, b: Vec2, from: Vec2, to: Vec2) -> (bool, Vec2) {
    match crossing(a, b, from, to) {
        Some(t) => (true, a + (b - a) * t),
        None => (false, Vec2::ZERO),
    }
}

/// A circle attached to an entity. Its center is relative to the entity.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Circle {
    pub position: Vec2,
    pub offset: Vec2,
    pub radius: f32,
}

impl Circle {
    pub fn new(center: Vec2, radius: f32) -> Self {
        Self {
            position: center,
            offset: Vec2::ZERO,
            radius,
        }
    }

    pub fn center(self) -> Vec2 {
        self.position + self.offset
    }

    /// Tangency alone does not count.
    pub fn intersects_line(self, from: Vec2, to: Vec2) -> bool {
        let center = self.center();
        let closest = calc::closest_point_on_line(from, to, center);
        // FNA's by-value DistanceSquared stores only the Y difference.
        // X stays on the evaluation stack until the sum returns as a float.
        let dx = wide(center.x) - wide(closest.x);
        let dy = wide(center.y - closest.y);
        let distance_squared = (dx * dx + dy * dy) as f32;
        wide(distance_squared) < wide(self.radius) * wide(self.radius)
    }
}

/// Bits returned by [`Hitbox::sector`]. A corner combines two bits.
pub mod sector {
    pub const CENTER: u8 = 0;
    pub const TOP: u8 = 1;
    pub const BOTTOM: u8 = 2;
    pub const RIGHT: u8 = 4;
    pub const LEFT: u8 = 8;
}

/// A rectangular collider. The offset is measured from the entity's position.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hitbox {
    pub position: Vec2,
    pub offset: Vec2,
    pub size: Vec2,
}

impl From<Rect> for Hitbox {
    fn from(rect: Rect) -> Self {
        Self::new(
            vec2(rect.x as f32, rect.y as f32),
            vec2(rect.width as f32, rect.height as f32),
        )
    }
}

impl Hitbox {
    pub fn new(position: Vec2, size: Vec2) -> Self {
        Self {
            position,
            offset: Vec2::ZERO,
            size,
        }
    }

    pub fn top_left(self) -> Vec2 {
        self.position + self.offset
    }

    pub fn bottom_right(self) -> Vec2 {
        // AbsoluteRight and AbsoluteBottom add the owner after rounding the
        // collider's local right and bottom edges.
        self.position + (self.offset + self.size)
    }

    /// Grid collision truncates the position and size separately.
    pub fn bounds(self) -> Rect {
        let start = self.top_left();
        Rect::new(
            calc::conv_i32(wide(start.x)),
            calc::conv_i32(wide(start.y)),
            calc::conv_i32(wide(self.size.x)),
            calc::conv_i32(wide(self.size.y)),
        )
    }

    pub fn intersects(self, other: Self) -> bool {
        let (a, b) = (self.top_left(), self.bottom_right());
        let (c, d) = (other.top_left(), other.bottom_right());
        a.x < d.x && b.x > c.x && b.y > c.y && a.y < d.y
    }

    /// RectToPoint compares the unrounded sums, including the near edges
    /// and excluding the far ones.
    pub fn contains(self, point: Vec2) -> bool {
        let start = self.top_left();
        point.x >= start.x
            && point.y >= start.y
            && wide(point.x) < wide(start.x) + wide(self.size.x)
            && wide(point.y) < wide(start.y) + wide(self.size.y)
    }

    pub fn sector(self, point: Vec2) -> u8 {
        let start = self.top_left();
        let mut sides = sector::CENTER;
        if point.x < start.x {
            sides |= sector::LEFT;
        } else if wide(point.x) >= wide(start.x) + wide(self.size.x) {
            sides |= sector::RIGHT;
        }
        if point.y < start.y {
            sides |= sector::TOP;
        } else if wide(point.y) >= wide(start.y) + wide(self.size.y) {
            sides |= sector::BOTTOM;
        }
        sides
    }

    fn any_edge(self, sides: u8, hit: impl Fn(Vec2, Vec2) -> bool) -> bool {
        // RectToLine and RectToCircle construct vectors from the absolute
        // origin and size, rounding each endpoint when passed to the test.
        let start = self.top_left();
        let end = start + self.size;
        let top_right = vec2(end.x, start.y);
        let bottom_left = vec2(start.x, end.y);
        (sides & sector::TOP != 0 && hit(start, top_right))
            || (sides & sector::BOTTOM != 0 && hit(bottom_left, end))
            || (sides & sector::LEFT != 0 && hit(start, bottom_left))
            || (sides & sector::RIGHT != 0 && hit(top_right, end))
    }

    pub fn intersects_line(self, from: Vec2, to: Vec2) -> bool {
        let (a, b) = (self.sector(from), self.sector(to));
        a == sector::CENTER
            || b == sector::CENTER
            || (a & b == 0 && self.any_edge(a | b, |p, q| crossing(p, q, from, to).is_some()))
    }

    pub fn intersects_circle(self, circle: Circle) -> bool {
        let center = circle.center();
        self.contains(center)
            || self.any_edge(self.sector(center), |p, q| circle.intersects_line(p, q))
    }
}

/// A raw map or permutation lookup addressed a nonexistent array element.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IndexOutOfRange;

const SEGMENT: usize = 50;
type Segment = [[bool; SEGMENT]; SEGMENT];

/// A grid of collidable cells. The owner and collider offset can move
/// independently without changing the map.
#[derive(Clone, Debug)]
pub struct Grid {
    pub position: Vec2,
    pub offset: Vec2,
    pub cell_size: Vec2,
    columns: i32,
    rows: i32,
    segments: Vec<Vec<Option<Box<Segment>>>>,
}

impl Grid {
    /// Load newline-separated rows. Only a newline commits a row's width,
    /// so the last row can fill existing columns but cannot add new ones.
    pub fn from_bitstring(position: Vec2, cell_size: Vec2, bits: &str) -> Self {
        let mut terminated = bits.split('\n');
        terminated.next_back();
        let mut columns = 0;
        let mut rows = 1;
        for row in terminated {
            columns = columns.max(row.encode_utf16().count());
            rows += 1;
        }

        let mut segments = vec![vec![None; columns / SEGMENT + 1]; rows / SEGMENT + 1];
        for (y, row) in bits.split('\n').enumerate() {
            let mut cells = row.encode_utf16();
            for x in 0..columns {
                let solid = match cells.next() {
                    Some(c) => c != u16::from(b'0'),
                    None if y + 1 == rows => break,
                    None => false,
                };
                // Even writing an empty cell allocates its VirtualMap segment.
                let segment = segments[y / SEGMENT][x / SEGMENT]
                    .get_or_insert_with(|| Box::new([[false; SEGMENT]; SEGMENT]));
                segment[y % SEGMENT][x % SEGMENT] = solid;
            }
        }
        Self {
            position,
            offset: Vec2::ZERO,
            cell_size,
            columns: columns as i32,
            rows: rows as i32,
            segments,
        }
    }

    pub fn dimensions(&self) -> (i32, i32) {
        (self.columns, self.rows)
    }

    fn extent(&self) -> Hitbox {
        Hitbox {
            position: self.position,
            offset: self.offset,
            size: vec2(
                self.columns as f32 * self.cell_size.x,
                self.rows as f32 * self.cell_size.y,
            ),
        }
    }

    /// VirtualMap divides toward zero. It checks the segment coordinates
    /// first and only checks local indices if the segment has been written.
    pub fn raw_cell(&self, x: i32, y: i32) -> Result<bool, IndexOutOfRange> {
        let span = SEGMENT as i32;
        let segment = self
            .segments
            .get((y / span) as usize)
            .and_then(|row| row.get((x / span) as usize))
            .ok_or(IndexOutOfRange)?;
        let Some(segment) = segment else {
            return Ok(false);
        };
        segment
            .get((y % span) as usize)
            .and_then(|row| row.get((x % span) as usize))
            .copied()
            .ok_or(IndexOutOfRange)
    }

    /// The public grid indexer considers cells outside the grid empty.
    pub fn cell(&self, x: i32, y: i32) -> bool {
        (0..self.columns).contains(&x)
            && (0..self.rows).contains(&y)
            && self.raw_cell(x, y).expect("cell inside the map")
    }

    pub fn contains(&self, point: Vec2) -> Result<bool, IndexOutOfRange> {
        let extent = self.extent();
        let (start, end) = (extent.top_left(), extent.bottom_right());
        if point.x >= start.x && point.y >= start.y && point.x < end.x && point.y < end.y {
            self.raw_cell(
                calc::conv_i32((wide(point.x) - wide(start.x)) / wide(self.cell_size.x)),
                calc::conv_i32((wide(point.y) - wide(start.y)) / wide(self.cell_size.y)),
            )
        } else {
            Ok(false)
        }
    }

    pub fn intersects_hitbox(&self, hitbox: Hitbox) -> Result<bool, IndexOutOfRange> {
        let rect = hitbox.bounds();
        let grid = self.extent().bounds();
        let right = rect.x.wrapping_add(rect.width);
        let bottom = rect.y.wrapping_add(rect.height);
        if grid.x >= right
            || grid.y >= bottom
            || rect.x >= grid.x.wrapping_add(grid.width)
            || rect.y >= grid.y.wrapping_add(grid.height)
        {
            return Ok(false);
        }

        let start = self.position + self.offset;
        let (x, width) = cell_span(rect.x, right, start.x, self.cell_size.x, self.columns);
        let (y, height) = cell_span(rect.y, bottom, start.y, self.cell_size.y, self.rows);
        for col in 0..width {
            for row in 0..height {
                if self.raw_cell(x.wrapping_add(col), y.wrapping_add(row))? {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    /// Walk the longer axis, taking the next row at a half-cell of error.
    /// The endpoints truncate toward zero, including just outside the grid.
    pub fn intersects_line(&self, from: Vec2, to: Vec2) -> bool {
        let start = self.position + self.offset;
        let local = |point: Vec2| {
            let p = point - start;
            vec2(p.x / self.cell_size.x, p.y / self.cell_size.y)
        };
        let line = CellLine::new(local(from), local(to));
        // Math.Abs receives a float. The denominator has no such round trip.
        let rise = wide((line.to.y - line.from.y).abs());
        line.hits(rise, |v| calc::conv_i32(wide(v)), |x, y| self.cell(x, y))
    }
}

/// Terrain and solid platforms that block line of sight or a blast.
pub(crate) fn solid_between(world: &World, from: Vec2, to: Vec2) -> bool {
    // TileMap is indexed in world tiles. Its negative coordinates floor,
    // and the rise stays wide in the existing puffer and seeker queries.
    let scale = 1.0 / TILE_SIZE as f32;
    let line = CellLine::new(from * scale, to * scale);
    let rise = (wide(line.to.y) - wide(line.from.y)).abs();
    let terrain = world.terrain();
    line.hits(rise, |v| v.floor() as i32, |x, y| terrain.tile(x, y) != AIR)
        || world.platforms().iter().any(|platform| {
            platform.kind == PlatformKind::Solid
                && platform.collidable
                && Hitbox::from(platform.rect).intersects_line(from, to)
        })
}

struct CellLine {
    from: Vec2,
    to: Vec2,
    steep: bool,
}

impl CellLine {
    fn new(mut from: Vec2, mut to: Vec2) -> Self {
        let steep = (to.y - from.y).abs() > (to.x - from.x).abs();
        if steep {
            from = vec2(from.y, from.x);
            to = vec2(to.y, to.x);
        }
        if from.x > to.x {
            (from, to) = (to, from);
        }
        Self { from, to, steep }
    }

    fn hits(
        self,
        rise: f64,
        index: impl Fn(f32) -> i32,
        occupied: impl Fn(i32, i32) -> bool,
    ) -> bool {
        let Self { from, to, steep } = self;
        let slope = (rise / (wide(to.x) - wide(from.x))) as f32;
        let step = if from.y < to.y { 1 } else { -1 };
        let mut y = index(from.y);
        let mut error = 0.0_f32;
        for x in index(from.x)..=index(to.x) {
            let (col, row) = if steep { (y, x) } else { (x, y) };
            if occupied(col, row) {
                return true;
            }
            error += slope;
            if error >= 0.5 {
                y = y.wrapping_add(step);
                error -= 1.0;
            }
        }
        false
    }
}

/// Grid.CheckRect clips the starting cell before counting the remaining
/// columns or rows. The far edge is exclusive in pixels, even for small cells.
fn cell_span(near: i32, far: i32, origin: f32, size: f32, limit: i32) -> (i32, i32) {
    let first = calc::conv_i32((wide(near as f32) - wide(origin)) / wide(size)).max(0);
    let last = calc::conv_i32((wide(far as f32) - wide(origin) - 1.0) / wide(size));
    let end = last.wrapping_add(1).min(limit);
    (first, end.wrapping_sub(first))
}

// The standard Perlin permutation. The 512 slots in the simplex lookup
// repeat this sequence twice.
const PERMUTATION: [u8; 256] = [
    151, 160, 137, 91, 90, 15, 131, 13, 201, 95, 96, 53, 194, 233, 7, 225, 140, 36, 103, 30, 69,
    142, 8, 99, 37, 240, 21, 10, 23, 190, 6, 148, 247, 120, 234, 75, 0, 26, 197, 62, 94, 252, 219,
    203, 117, 35, 11, 32, 57, 177, 33, 88, 237, 149, 56, 87, 174, 20, 125, 136, 171, 168, 68, 175,
    74, 165, 71, 134, 139, 48, 27, 166, 77, 146, 158, 231, 83, 111, 229, 122, 60, 211, 133, 230,
    220, 105, 92, 41, 55, 46, 245, 40, 244, 102, 143, 54, 65, 25, 63, 161, 1, 216, 80, 73, 209, 76,
    132, 187, 208, 89, 18, 169, 200, 196, 135, 130, 116, 188, 159, 86, 164, 100, 109, 198, 173,
    186, 3, 64, 52, 217, 226, 250, 124, 123, 5, 202, 38, 147, 118, 126, 255, 82, 85, 212, 207, 206,
    59, 227, 47, 16, 58, 17, 182, 189, 28, 42, 223, 183, 170, 213, 119, 248, 152, 2, 44, 154, 163,
    70, 221, 153, 101, 155, 167, 43, 172, 9, 129, 22, 39, 253, 19, 98, 108, 110, 79, 113, 224, 232,
    178, 185, 112, 104, 218, 246, 97, 228, 251, 34, 242, 193, 238, 210, 144, 12, 191, 179, 162,
    241, 81, 51, 145, 235, 249, 14, 239, 107, 49, 192, 214, 31, 181, 199, 106, 157, 184, 84, 204,
    176, 115, 121, 50, 45, 127, 4, 150, 254, 138, 236, 205, 93, 222, 114, 67, 29, 24, 72, 243, 141,
    128, 195, 78, 66, 215, 61, 156, 180,
];

fn perm(index: i32) -> i32 {
    i32::from(PERMUTATION[(index & 255) as usize])
}

/// The original FastFloor takes the lower cell even at exact nonpositive
/// integers, including both representations of zero.
fn fast_floor(x: f32) -> i32 {
    let cell = calc::conv_i32(wide(x));
    if x > 0.0 { cell } else { cell.wrapping_sub(1) }
}

/// One-dimensional simplex noise.
pub fn noise_1d(x: f32) -> f32 {
    fn corner(i: i32, distance: f32) -> f32 {
        let hash = perm(i);
        let magnitude = (1 + (hash & 7)) as f32;
        let slope = if hash & 8 == 0 { magnitude } else { -magnitude };
        let gradient = slope * distance;
        // The two squares are stack operations. In 1D there is no float
        // store between computing the attenuation and weighting the gradient.
        let t = 1.0 - wide(distance) * wide(distance);
        let squared = t * t;
        (squared * squared * wide(gradient)) as f32
    }

    let i = fast_floor(x);
    let distance = x - i as f32;
    let left = corner(i, distance);
    let right = corner(i.wrapping_add(1), distance - 1.0);
    (wide(0.395) * (wide(left) + wide(right))) as f32
}

// Higher dimensions store both the attenuation and its square as floats.
fn contribution(attenuation: f32, gradient: f32) -> f32 {
    let squared = attenuation * attenuation;
    (wide(squared) * wide(squared) * wide(gradient)) as f32
}

fn shifted(value: f32, step: i32, unskew: f32) -> f32 {
    (wide(value) - f64::from(step) + wide(unskew)) as f32
}

fn corner_2d(i: i32, j: i32, x: f32, y: f32) -> Result<f32, IndexOutOfRange> {
    let t = (0.5 - wide(x) * wide(x) - wide(y) * wide(y)) as f32;
    if t < 0.0 {
        return Ok(0.0);
    }
    // Only contributing corners read the table. The signed remainders in
    // this overload can put either lookup before the start of the array.
    let lookup = |index| {
        if (0..512).contains(&index) {
            Ok(perm(index))
        } else {
            Err(IndexOutOfRange)
        }
    };
    let hash = lookup(i + lookup(j)?)? & 7;
    let (u, v) = if hash < 4 { (x, y) } else { (y, x) };
    let first = if hash & 1 == 0 { u } else { -u };
    let scale = if hash & 2 == 0 { 2.0 } else { -2.0 };
    Ok(contribution(t, (wide(first) + scale * wide(v)) as f32))
}

/// Two-dimensional simplex noise. A signed permutation index can be out of
/// range in this overload, even when both input coordinates are finite.
pub fn noise_2d(x: f32, y: f32) -> Result<f32, IndexOutOfRange> {
    const SKEW: f32 = 0.366_025_4;
    const UNSKEW: f32 = 0.211_324_87;
    let skew = ((wide(x) + wide(y)) * wide(SKEW)) as f32;
    let i = fast_floor(x + skew);
    let j = fast_floor(y + skew);
    let unskew = i.wrapping_add(j) as f32 * UNSKEW;
    let x = x - (i as f32 - unskew);
    let y = y - (j as f32 - unskew);
    let (dx, dy) = if x > y { (1, 0) } else { (0, 1) };
    let (i, j) = (i % 256, j % 256);
    let a = corner_2d(i, j, x, y)?;
    let b = corner_2d(
        i + dx,
        j + dy,
        shifted(x, dx, UNSKEW),
        shifted(y, dy, UNSKEW),
    )?;
    let c = corner_2d(
        i + 1,
        j + 1,
        shifted(x, 1, 2.0 * UNSKEW),
        shifted(y, 1, 2.0 * UNSKEW),
    )?;
    Ok((40.0 * (wide(a) + wide(b) + wide(c))) as f32)
}

fn corner_3d([i, j, k]: [i32; 3], [x, y, z]: [f32; 3]) -> f32 {
    let t = (wide(0.6) - wide(x) * wide(x) - wide(y) * wide(y) - wide(z) * wide(z)) as f32;
    if t < 0.0 {
        return 0.0;
    }
    let hash = perm(i + perm(j + perm(k))) & 15;
    let u = if hash < 8 { x } else { y };
    let v = match hash {
        0..=3 => y,
        12 | 14 => x,
        _ => z,
    };
    let first = if hash & 1 == 0 { u } else { -u };
    let second = if hash & 2 == 0 { v } else { -v };
    contribution(t, first + second)
}

/// Three-dimensional simplex noise with nonnegative lattice indices.
pub fn noise_3d(x: f32, y: f32, z: f32) -> f32 {
    const SKEW: f32 = 1.0 / 3.0;
    const UNSKEW: f32 = 1.0 / 6.0;
    let skew = ((wide(x) + wide(y) + wide(z)) * wide(SKEW)) as f32;
    let i = fast_floor(x + skew);
    let j = fast_floor(y + skew);
    let k = fast_floor(z + skew);
    let unskew = i.wrapping_add(j).wrapping_add(k) as f32 * UNSKEW;
    let x = x - (i as f32 - unskew);
    let y = y - (j as f32 - unskew);
    let z = z - (k as f32 - unskew);

    // The ordering selects the two intermediate vertices of the tetrahedron.
    let (first, second) = if x >= y {
        if y >= z {
            ([1, 0, 0], [1, 1, 0])
        } else if x >= z {
            ([1, 0, 0], [1, 0, 1])
        } else {
            ([0, 0, 1], [1, 0, 1])
        }
    } else if y < z {
        ([0, 0, 1], [0, 1, 1])
    } else if x < z {
        ([0, 1, 0], [0, 1, 1])
    } else {
        ([0, 1, 0], [1, 1, 0])
    };

    let (i, j, k) = (i.rem_euclid(256), j.rem_euclid(256), k.rem_euclid(256));
    let corner = |[dx, dy, dz]: [i32; 3], offset| {
        corner_3d(
            [i + dx, j + dy, k + dz],
            [
                shifted(x, dx, offset),
                shifted(y, dy, offset),
                shifted(z, dz, offset),
            ],
        )
    };
    let a = corner_3d([i, j, k], [x, y, z]);
    let b = corner(first, UNSKEW);
    let c = corner(second, SKEW);
    let d = corner([1, 1, 1], 0.5);
    (32.0 * (wide(a) + wide(b) + wide(c) + wide(d))) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_endpoints_cross_but_parallel_segments_miss() {
        let a = vec2(-3.0, 2.0);
        let b = vec2(5.0, 2.0);
        assert_eq!(line_check(a, b, b, vec2(5.0, 3.0)), (true, b));
        assert_eq!(line_check(a, b, b, a), (false, Vec2::ZERO));
        assert_eq!(
            line_check(a, b, vec2(6.0, 1.0), vec2(6.0, 4.0)),
            (false, Vec2::ZERO)
        );
    }

    #[test]
    fn rectangular_edges_and_circle_tangency() {
        let rect = Hitbox::new(vec2(-2.0, 1.0), vec2(4.0, 3.0));
        assert!(rect.contains(vec2(-2.0, 1.0)));
        assert!(!rect.contains(vec2(2.0, 1.0)));
        assert_eq!(rect.sector(vec2(-3.0, 4.0)), 10);
        assert!(rect.intersects_line(vec2(-3.0, 3.0), vec2(3.0, 3.0)));
        assert!(!rect.intersects_line(vec2(-3.0, 4.0), vec2(3.0, 4.0)));
        assert!(!rect.intersects_circle(Circle::new(vec2(5.0, 8.0), 5.0)));
        assert!(rect.intersects_circle(Circle::new(vec2(5.0, 8.0), 5.01)));
        assert!(rect.intersects_circle(Circle::new(vec2(0.0, 2.0), 0.0)));
    }

    #[test]
    fn circle_distance_keeps_the_horizontal_difference_wide() {
        // 1 - 2^-25 rounds to 1, but its square rounds just below 1.
        let inset = 1.0 / 33_554_432.0;
        let right = Circle::new(vec2(1.0, 0.0), 1.0);
        let below = Circle::new(vec2(0.0, 1.0), 1.0);
        assert!(right.intersects_line(vec2(inset, -1.0), vec2(inset, 1.0)));
        assert!(!below.intersects_line(vec2(-1.0, inset), vec2(1.0, inset)));
    }

    #[test]
    fn hitbox_offsets_round_before_translation() {
        let a = Hitbox {
            position: vec2(-16_777_216.0, 8.0),
            offset: vec2(16_777_216.0, -4.0),
            size: vec2(1.0, 4.0),
        };
        assert_eq!(a.bottom_right(), vec2(0.0, 8.0));
        assert!(!a.intersects(Hitbox::new(vec2(0.0, 4.0), vec2(4.0, 4.0))));
        assert!(a.intersects_circle(Circle {
            position: vec2(10.0, 8.0),
            offset: vec2(-9.5, -2.0),
            radius: 0.25,
        }));
    }

    #[test]
    fn only_terminated_rows_set_width_and_empty_writes_allocate_segments() {
        let grid = |bits| Grid::from_bitstring(Vec2::ZERO, vec2(8.0, 8.0), bits);
        let single = grid("111");
        assert_eq!(single.dimensions(), (0, 1));
        assert_eq!(single.raw_cell(-1, 0), Ok(false));
        let map = grid("00\n0x1");
        assert_eq!(map.dimensions(), (2, 2));
        assert!(map.cell(1, 1));
        assert!(!map.cell(2, 1));
        assert!(!map.cell(-1, 0));
        assert_eq!(map.raw_cell(-1, 0), Err(IndexOutOfRange));
        assert_eq!(map.raw_cell(49, 0), Ok(false));
        assert_eq!(map.raw_cell(50, 0), Err(IndexOutOfRange));
        let exact = grid(&format!("{}\n", "0".repeat(50)));
        assert_eq!(exact.raw_cell(-1, 0), Err(IndexOutOfRange));
        assert_eq!(exact.raw_cell(50, -1), Ok(false));
    }

    #[test]
    fn point_and_hitbox_use_wide_cell_coordinates_after_bounds_checks() {
        let grid = Grid::from_bitstring(vec2(1e-8, 0.0), vec2(1.0, 1.0), "10\n00");
        // Rounding 1 - 1e-8 to a float would select the next column.
        assert_eq!(grid.contains(vec2(1.0, 0.0)), Ok(true));
        assert_eq!(grid.contains(vec2(2.0, 0.0)), Ok(false));
        let query = |x, w| grid.intersects_hitbox(Hitbox::new(vec2(x, 0.0), vec2(w, 1.0)));
        assert_eq!(query(1.9, 1.9), Ok(true));
        assert_eq!(query(-2.0, 2.0), Ok(false));
        assert_eq!(query(-2.0, 3.0), Ok(true));
    }

    #[test]
    fn grid_lines_step_at_half_a_cell_and_include_the_last_cell() {
        let grid = Grid::from_bitstring(vec2(-4.0, 2.0), vec2(8.0, 4.0), "000\n010\n000");
        let start = vec2(-4.0, 2.0);
        assert!(grid.intersects_line(start, vec2(12.0, 6.0)));
        assert!(grid.intersects_line(vec2(4.0, 10.0), start));
        assert!(grid.intersects_line(start, vec2(4.0, 6.0)));
        assert!(!grid.intersects_line(start, vec2(12.0, 5.0)));
        let edge = Grid::from_bitstring(Vec2::ZERO, vec2(1.0, 1.0), "1\n0");
        assert!(edge.intersects_line(vec2(-0.75, 0.0), vec2(-0.25, 0.0)));
        assert!(!edge.intersects_line(vec2(-1.75, 0.0), vec2(-1.25, 0.0)));
    }

    #[test]
    fn sight_uses_world_tiles_left_of_zero() {
        use crate::solids::{RoomTiles, TileMap};

        let room = RoomTiles {
            bounds: Rect::new(-8, 0, 16, 8),
            columns: 2,
            cells: &['1', AIR],
        };
        let world = World::new(TileMap::new(&[room], &[]));
        assert!(solid_between(&world, vec2(-7.5, 2.0), vec2(-0.5, 2.0)));
        assert!(!solid_between(&world, vec2(0.0, 2.0), vec2(7.5, 2.0)));
    }

    #[test]
    fn simplex_at_known_lattice_distances() {
        // At the midpoint the two gradients are 4 and -1/2. Each has
        // weight (3/4)^4, giving 567/512 before scaling.
        assert_eq!(noise_1d(0.5), 0.395_f32 * (567.0 / 512.0));
        // At 2^-13 the first attenuation is 1 - 2^-26. Storing that as
        // a float too early loses the one-bit drop after the fourth power.
        assert_eq!(
            noise_1d(1.0 / 8192.0).to_bits(),
            (0.395_f32 / 1024.0).to_bits() - 1
        );
        assert_eq!(fast_floor(-1.0), -2);
        assert_eq!(fast_floor(0.0), -1);

        // Only the origin contributes, with gradient 1/16 and weight (63/128)^4.
        let weight = 15_752_961.0_f32 / 268_435_456.0;
        assert_eq!(noise_2d(0.0625, 0.0625), Ok(2.5 * weight));
        assert_eq!(noise_2d(0.0, 0.0), Ok(0.0));
        assert_eq!(noise_2d(0.0, -1.0), Err(IndexOutOfRange));

        // The origin's 3D gradient is x + z. Shifting by whole permutation
        // periods whose sum is zero leaves both the skew and gradient intact.
        let decay = 0.6_f32 - 3.0 / 1024.0;
        let expected = 2.0 * (decay * decay) * (decay * decay);
        assert_eq!(noise_3d(0.03125, 0.03125, 0.03125), expected);
        assert_eq!(noise_3d(-255.96875, 256.03125, 0.03125), expected);
    }
}
