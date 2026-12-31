//! The black shapes that close the screen over a death and open it on a room.
//!
//! Every chapter has a shape of its own. A chapter that begins opens with a
//! circle around the player instead. The map closes with the shape of the chapter
//! that it leads to. All of this is visual: a wipe is never
//! waited for here, and the shapes that chance picks have a random stream of
//! their own, so that the level's stream does not depend on them.

use std::f32::consts::{FRAC_PI_2, PI};

use crate::atlas::Image;
use crate::maps::Point;
use crate::old_site::Spotlight;
use crate::runtime::calc::{angle_to_vector, approach};
use crate::runtime::ease::{cube_in, cube_in_out, sine_in_out};
use crate::runtime::{DELTA, Frame, Random};

/// The shapes are laid out on a screen of this size, as the interface is.
const SCREEN: (f32, f32) = (1920.0, 1080.0);
/// The shapes reach this far past the screen's edges.
const LEFT: f32 = -10.0;
const TOP: f32 = -10.0;
const RIGHT: f32 = SCREEN.0 + 10.0;
const BOTTOM: f32 = SCREEN.1 + 10.0;
const BLACK: [u8; 4] = [0, 0, 0, 255];

type Corner = (f32, f32);

/// The one wipe of a level or the map. Starting another replaces it.
#[derive(Clone)]
pub(crate) struct LevelWipe {
    random: Random,
    current: Option<Wipe>,
}

impl Default for LevelWipe {
    fn default() -> Self {
        LevelWipe {
            random: Random::new(10),
            current: None,
        }
    }
}

#[derive(Clone)]
struct Wipe {
    shape: Shape,
    /// From black to the room, not the other way.
    opens: bool,
    /// How often it has moved. The tick that starts it shows it at rest.
    ticks: u32,
    /// From 0 to 1.
    percent: f32,
}

#[derive(Clone)]
enum Shape {
    /// A circle around this point of the 320x180 screen.
    Spotlight(Point),
    Curtain,
    Angled,
    Dream(Vec<Circle>),
    KeyDoor,
    Wind,
    /// Where the two halves of each column meet, from 0 to 1 down the screen.
    Drop([f32; 10]),
    Fall,
    Mountain,
    Heart,
    Starfield(Box<[Star; 64]>),
}

#[derive(Clone)]
struct Circle {
    at: Corner,
    /// Seconds until it grows, or by which it is ahead as it shrinks.
    delay: f32,
}

#[derive(Clone)]
struct Star {
    x: f32,
    y: f32,
    scale: f32,
    phase: f32,
    rotation: f32,
}

impl LevelWipe {
    /// Closes the screen with the shape of chapter `area`.
    pub(crate) fn close(&mut self, area: usize) {
        self.start(false, |random| Shape::of_chapter(area, false, random));
    }

    /// Opens the screen with the shape of chapter `area`.
    pub(crate) fn open(&mut self, area: usize) {
        self.start(true, |random| Shape::of_chapter(area, true, random));
    }

    /// Opens the screen from a point of the 320x180 view.
    pub(crate) fn open_around(&mut self, at: Point) {
        self.start(true, |_| Shape::Spotlight(at));
    }

    /// Moves the middle of an opening circle, which goes on opening. Returns
    /// whether there is one: a chapter's own shape has no middle to move.
    pub(crate) fn focus(&mut self, at: Point) -> bool {
        match &mut self.current {
            Some(Wipe {
                shape: Shape::Spotlight(middle),
                ..
            }) => {
                *middle = at;
                true
            }
            _ => false,
        }
    }

    pub(crate) fn cancel(&mut self) {
        self.current = None;
    }

    fn start(&mut self, opens: bool, shape: impl FnOnce(&mut Random) -> Shape) {
        self.current = Some(Wipe {
            shape: shape(&mut self.random),
            opens,
            ticks: 0,
            percent: 0.0,
        });
    }

    /// Moves it on by a tick. One that has opened the screen is over. One that
    /// has closed it stays, until the room behind it is replaced.
    pub(crate) fn update(&mut self) {
        let Some(wipe) = &mut self.current else {
            return;
        };
        wipe.ticks += 1;
        if wipe.percent < 1.0 {
            wipe.percent = approach(wipe.percent, 1.0, DELTA / wipe.shape.seconds());
        } else if wipe.opens {
            self.current = None;
        }
    }

    /// `spotlight` leaves only a circle of the frame lit.
    pub(crate) fn draw(
        &self,
        frame: &mut Frame,
        mirror: bool,
        spotlight: fn(&mut Frame, Spotlight),
    ) {
        let Some(wipe) = &self.current else {
            return;
        };
        if let Some(light) = wipe.spotlight(mirror) {
            spotlight(frame, light);
        } else {
            wipe.draw(frame.hud());
        }
    }

    /// Draws a chapter's own shape on a picture of the interface. A circle is
    /// left out, as only a level has one.
    pub(crate) fn draw_shape(&self, screen: &mut Image) {
        if let Some(wipe) = &self.current {
            wipe.draw(screen);
        }
    }
}

impl Shape {
    fn of_chapter(area: usize, opens: bool, random: &mut Random) -> Shape {
        match area {
            0 | 8 => Shape::Curtain,
            1 => Shape::Angled,
            2 => Shape::Dream(circles(opens, random)),
            3 => Shape::KeyDoor,
            5 => Shape::Drop(std::array::from_fn(|_| 0.05 + random.next_f32() * 0.9)),
            6 => Shape::Fall,
            7 => Shape::Mountain,
            9 => Shape::Heart,
            10 => Shape::Starfield(Box::new(std::array::from_fn(|index| {
                Star::new((index as f32 / 64.0).powi(5), random)
            }))),
            // Chapter 4's, and the original's for a map that names none.
            _ => Shape::Wind,
        }
    }

    fn seconds(&self) -> f32 {
        match self {
            Shape::Spotlight(_) => 1.8,
            _ => 0.5,
        }
    }
}

const DREAM_COLUMNS: usize = 15;
const DREAM_ROWS: usize = 8;
/// How fast a circle grows or shrinks, in pixels a second.
const DREAM_SPEED: f32 = 400.0;

/// A grid of circles, each somewhat off its place. Those on the side that the
/// wipe comes from go first.
fn circles(opens: bool, random: &mut Random) -> Vec<Circle> {
    let tile = (
        SCREEN.0 / DREAM_COLUMNS as f32,
        SCREEN.1 / DREAM_ROWS as f32,
    );
    let mut circles = Vec::with_capacity((DREAM_COLUMNS + 2) * (DREAM_ROWS + 2));
    for x in 0..DREAM_COLUMNS + 2 {
        for y in 0..DREAM_ROWS + 2 {
            let mut place = |cell: usize, size: f32| {
                (cell as f32 - 1.0 + 0.2 + random.next_f32() * 0.6) * size
            };
            let at = (place(x, tile.0), place(y, tile.1));
            let turn = if opens {
                DREAM_COLUMNS as f32 - x as f32
            } else {
                x as f32
            };
            let delay = random.next_f32() * 0.05 + turn * 0.018;
            circles.push(Circle { at, delay });
        }
    }
    circles
}

impl Circle {
    /// Its radius after so many ticks.
    fn radius(&self, opens: bool, ticks: u32) -> f32 {
        if opens {
            let full = DREAM_SPEED * (Shape::Wind.seconds() - self.delay);
            return (full - DREAM_SPEED * DELTA * ticks as f32).max(0.0);
        }
        // It grows by a whole tick from the one on which its delay runs out.
        let waits = (self.delay / DELTA).ceil().max(1.0);
        (ticks as f32 - waits + 1.0).max(0.0) * DREAM_SPEED * DELTA
    }
}

impl Wipe {
    fn spotlight(&self, mirror: bool) -> Option<Spotlight> {
        const HELD: f32 = 288.0;
        let Shape::Spotlight(at) = self.shape else {
            return None;
        };
        let open = if self.opens {
            self.percent
        } else {
            1.0 - self.percent
        };
        let radius = if open < 0.2 {
            HELD * cube_in_out(open / 0.2)
        } else {
            HELD + (SCREEN.0 - HELD) * ((open - 0.8) / 0.2).max(0.0)
        };
        let x = if mirror { 320.0 - at.x } else { at.x };
        Some(Spotlight {
            focus: Point {
                x: x * 6.0,
                y: at.y * 6.0,
            },
            radius,
        })
    }

    fn draw(&self, screen: &mut Image) {
        // How far the screen is closed.
        let closed = if self.opens {
            1.0 - self.percent
        } else {
            self.percent
        };
        match &self.shape {
            // The caller draws it, with the light of the scenes' own circles.
            Shape::Spotlight(_) => {}
            Shape::Curtain => draw_curtain(screen, closed),
            Shape::Angled => draw_angled(screen, self.percent, self.opens),
            Shape::Dream(circles) => {
                for circle in circles {
                    fill_circle(screen, circle.at, circle.radius(self.opens, self.ticks));
                }
            }
            Shape::KeyDoor => draw_key_door(screen, closed),
            Shape::Wind => draw_wind(screen, closed, self.opens),
            Shape::Drop(meetings) => draw_drop(screen, meetings, closed, self.opens),
            Shape::Fall => draw_mountain(screen, self.percent, self.opens, true),
            Shape::Mountain => draw_mountain(screen, self.percent, self.opens, false),
            Shape::Heart => draw_heart(screen, 1.0 - closed),
            Shape::Starfield(stars) => {
                draw_stars(screen, stars, self.ticks, self.percent, self.opens);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// The shapes
// ---------------------------------------------------------------------------

/// Two halves that swing in from the top corners.
fn draw_curtain(screen: &mut Image, closed: f32) {
    let p = cube_in_out(closed);
    let slide = (p / 0.3).min(1.0);
    let ease = ((p - 0.1) / 0.9 / 0.9).clamp(0.0, 1.0);
    let start = (0.0, 540.0 * slide);
    let end = (960.0, 796.0);
    let bend = ((start.0 + end.0) / 2.0, (start.1 + end.1) / 2.0 + 270.0);
    let top = (896.0 + 200.0 * p, -350.0 + 256.0 * slide);
    let middle = curve(start, end, bend, ease);
    let bottom = (middle.0 + 64.0 * p, BOTTOM);
    let mut half = vec![
        [(LEFT, TOP), (top.0, TOP), top],
        [(LEFT, TOP), (LEFT, middle.1), middle],
        [middle, (LEFT, middle.1), (LEFT, BOTTOM)],
        [middle, (LEFT, BOTTOM), bottom],
    ];
    // The inner edge hangs in a curve of 60 parts.
    let sag = (
        (top.0 + middle.0) / 2.0,
        (top.1 + middle.1) / 2.0 + 384.0 * ease,
    );
    let mut last = top;
    for step in 0..60 {
        let next = curve(top, middle, sag, step as f32 / 59.0);
        half.push([(LEFT, TOP), last, next]);
        last = next;
    }
    fill_both_sides(screen, &half);
}

/// Six slanted bars, one after the other.
fn draw_angled(screen: &mut Image, percent: f32, opens: bool) {
    const ROWS: usize = 6;
    const HEIGHT: f32 = 183.333_33;
    const SLANT: f32 = 64.0;
    for row in 0..ROWS {
        let across = row as f32 / ROWS as f32;
        let turn = if opens { 1.0 - across } else { across };
        let ease = ((percent - turn * 0.3) / 0.7).clamp(0.0, 1.0);
        let closed = if opens { 1.0 - ease } else { ease };
        let width = 1984.0 * closed;
        let (x, y) = (-SLANT, TOP + row as f32 * HEIGHT);
        // Opening, they come from the other corner.
        let place = |(x, y): Corner| match opens {
            true => (SCREEN.0 - x, SCREEN.1 - y),
            false => (x, y),
        };
        let corners = [
            (x, y),
            (x + width, y),
            (x + width + SLANT, y + HEIGHT),
            (x, y + HEIGHT),
        ]
        .map(place);
        fill_quad(screen, corners);
    }
}

/// Two halves that leave a keyhole, which then shrinks.
fn draw_key_door(screen: &mut Image, closed: f32) {
    const HALF: f32 = SCREEN.1 / 2.0;
    let slide = sine_in_out((closed / 0.5).min(1.0));
    let key = sine_in_out(1.0 - ((closed - 0.5) / 0.3).clamp(0.0, 1.0));
    let stretch = 1.0 + (1.0 - slide) * 0.5;
    let center = (960.0 * slide, HALF - HALF * 0.3 * key * stretch);
    let radius = (128.0 * key * slide, 128.0 * key * stretch);
    let key_bottom = HALF + HALF * 0.5 * key * stretch;
    let rim = |angle: f32| {
        let way = angle_to_vector(angle, 1.0);
        (center.0 + way.x * radius.0, center.1 + way.y * radius.1)
    };
    let mut half = vec![[
        (LEFT, TOP),
        (center.0, TOP),
        (center.0, center.1 - radius.1),
    ]];
    let step = FRAC_PI_2 / 8.0;
    for part in 0..8 {
        let angle = -FRAC_PI_2 - part as f32 * step;
        half.push([(LEFT, TOP), rim(angle), rim(angle - step)]);
    }
    half.push([(LEFT, TOP), (center.0 - radius.0, center.1), (LEFT, BOTTOM)]);
    for part in 0..6 {
        let angle = PI - part as f32 * step;
        half.push([(LEFT, BOTTOM), rim(angle), rim(angle - step)]);
    }
    let foot = (center.0 - radius.0 * 0.8, key_bottom);
    half.push([(LEFT, BOTTOM), rim(PI - 6.0 * step), foot]);
    half.push([(LEFT, BOTTOM), foot, (center.0, key_bottom)]);
    half.push([(LEFT, BOTTOM), (center.0, key_bottom), (center.0, BOTTOM)]);
    fill_both_sides(screen, &half);
}

/// Tiles that open up from one side to the other, every other one later.
fn draw_wind(screen: &mut Image, closed: f32, opens: bool) {
    const TILE: f32 = 40.0;
    const COLUMNS: usize = 49;
    const ROWS: usize = 28;
    let total = (COLUMNS * ROWS) as f32;
    for x in 0..COLUMNS {
        for y in 0..ROWS {
            let turn = if opens { COLUMNS - x - 1 } else { x };
            let row = match (y + turn % 2) % 2 {
                0 => y / 2,
                _ => ROWS + y / 2,
            };
            let from = (row + turn * ROWS) as f32 / total * 0.5;
            let size = ((closed - from) / (300.0 / total)).clamp(0.0, 1.0);
            let left = (x as f32 - 0.5) * TILE;
            let top = (y as f32 - 0.5) * TILE - TILE * 0.5 * size;
            fill_rect(screen, (left, top), (left + TILE, top + TILE * size));
        }
    }
}

/// Ten columns, whose halves fall and rise to where they meet.
fn draw_drop(screen: &mut Image, meetings: &[f32; 10], closed: f32, opens: bool) {
    const WIDTH: f32 = 192.0;
    if closed >= 0.995 {
        return fill_rect(screen, (LEFT, TOP), (RIGHT, BOTTOM));
    }
    for (column, meeting) in meetings.iter().enumerate() {
        let across = column as f32 / 10.0;
        let turn = if opens { 1.0 - across } else { across };
        let delay = turn * 0.3;
        if closed > delay {
            let ease = cube_in(((closed - delay) / 0.7).min(1.0));
            let left = column as f32 * WIDTH - 1.0;
            let right = left + WIDTH + 2.0;
            let above = SCREEN.1 * meeting * ease;
            let below = SCREEN.1 * (1.0 - meeting) * ease;
            fill_rect(screen, (left, TOP), (right, above));
            fill_rect(screen, (left, SCREEN.1 - below), (right, BOTTOM));
        }
    }
}

/// A peak that rises over the screen, or what is above it and leaves. Upside
/// down, it falls.
fn draw_mountain(screen: &mut Image, percent: f32, opens: bool, falls: bool) {
    let tip = (960.0, SCREEN.1 - 2.0 * SCREEN.1 * percent);
    let foot = 2.0 * SCREEN.1 * (1.0 - percent);
    let (left, right) = ((LEFT, foot), (RIGHT, foot));
    let triangles = if opens {
        let top = tip.1 - SCREEN.1 - 10.0;
        [
            [(LEFT, top), (RIGHT, top), tip],
            [(LEFT, top), tip, left],
            [(RIGHT, top), right, tip],
        ]
    } else {
        let bottom = foot + SCREEN.1 + 10.0;
        [
            [tip, left, right],
            [left, right, (LEFT, bottom)],
            [right, (LEFT, bottom), (RIGHT, bottom)],
        ]
    };
    for triangle in triangles {
        let turn = |(x, y): Corner| (x, if falls { SCREEN.1 - y } else { y });
        fill_triangle(screen, triangle.map(turn));
    }
}

/// All but a heart in the middle.
fn draw_heart(screen: &mut Image, open: f32) {
    let p = (open - 0.2) / 0.8;
    if p <= 0.0 {
        return fill_rect(screen, (LEFT, TOP), (RIGHT, BOTTOM));
    }
    const STEPS: usize = 16;
    const START: f32 = -0.25;
    const SWEEP: f32 = PI * 0.75;
    let middle = (SCREEN.0 / 2.0, SCREEN.1 / 2.0);
    let radius = SCREEN.0 * 0.75 * p;
    let edge = -SCREEN.0 * p;
    let below = SCREEN.1 - edge;
    // The middle of the heart's left half.
    let center = (
        middle.0 - START.cos() * radius,
        middle.1 - radius / 2.0,
    );
    let rim = |angle: f32| {
        let way = angle_to_vector(angle, radius);
        (center.0 + way.x, center.1 + way.y)
    };
    let mut half = Vec::with_capacity(2 * STEPS + 5);
    let inner = |step: usize| rim(START + (-FRAC_PI_2 - START) * (step as f32 / STEPS as f32));
    for step in 0..STEPS {
        half.push([(middle.0, edge), inner(step), inner(step + 1)]);
    }
    let top = (center.0, center.1 - radius);
    half.push([(middle.0, edge), top, (edge, edge)]);
    half.push([(edge, edge), top, (edge, center.1)]);
    let outer = |step: usize| rim(-FRAC_PI_2 - step as f32 / STEPS as f32 * SWEEP);
    for step in 0..STEPS {
        half.push([(edge, center.1), outer(step), outer(step + 1)]);
    }
    let point = (middle.0, middle.1 + radius * 1.8);
    half.push([(edge, center.1), outer(STEPS), (edge, below)]);
    half.push([(edge, below), outer(STEPS), point]);
    half.push([(edge, below), point, (middle.0, below)]);
    fill_both_sides(screen, &half);
}

/// Stars that drift and grow, and at the end a band that covers what is left.
/// They show the room as the screen opens, and hide it as it closes.
fn draw_stars(screen: &mut Image, stars: &[Star; 64], ticks: u32, percent: f32, opens: bool) {
    let closed = if opens { 1.0 - percent } else { percent };
    if closed >= 0.99 {
        return fill_rect(screen, (LEFT, TOP), (RIGHT, BOTTOM));
    }
    let band = (percent - 0.8) * 5.0 * 541.0;
    let width = screen.width as usize;
    let mut covered = vec![false; width * screen.height as usize];
    for star in stars {
        star.cover(&mut covered, width, ticks as f32 * DELTA, percent);
    }
    let rows = screen.rgba.chunks_exact_mut(width * 4);
    for (y, (row, covered)) in rows.zip(covered.chunks_exact(width)).enumerate() {
        let banded = (y as f32 + 0.5 - 540.0).abs() <= band;
        for (pixel, &covered) in row.as_chunks_mut::<4>().0.iter_mut().zip(covered) {
            if (covered || banded) != opens {
                *pixel = BLACK;
            }
        }
    }
}

impl Star {
    fn new(scale: f32, random: &mut Random) -> Star {
        let x = random.below(2920) as f32;
        let side = if random.below(2) == 0 { -1.0 } else { 1.0 };
        Star {
            x,
            y: SCREEN.1 * (0.5 + side * (1.0 - scale) * random.range_f32(0.25, 0.5)),
            scale,
            phase: random.next_angle(),
            rotation: random.next_angle(),
        }
    }

    /// Fills the five points and their centre by intersecting the ten edges
    /// with each scanline.
    fn cover(&self, mask: &mut [bool], width: usize, seconds: f32, percent: f32) {
        let drift = (1.0 - self.scale) * seconds;
        let x = -500.0 + (self.x + (seconds + drift) * 48.0) % 2920.0;
        let y = self.y + (self.phase + drift * 8.0).sin() * self.scale * 54.0;
        let size = (0.1 + 0.9 * self.scale) * 864.0 * cube_in(percent);
        let vertices: [Corner; 10] = std::array::from_fn(|i| {
            let angle = self.rotation + drift + i as f32 * PI / 5.0;
            let radius = size * if i % 2 == 0 { 1.0 } else { 1.809017 };
            (x + radius * angle.cos(), y + radius * angle.sin())
        });
        let bottom = ((y + size * 1.81).ceil() as usize).min(mask.len() / width);
        for row in (y - size * 1.81) as usize..bottom {
            let scan = row as f32 + 0.5;
            let mut crossings = [0usize; 10];
            let mut count = 0;
            let mut prev = vertices[9];
            for v in vertices {
                if (prev.1 > scan) != (v.1 > scan) {
                    let u = (scan - prev.1) / (v.1 - prev.1);
                    crossings[count] = ((prev.0 + (v.0 - prev.0) * u).round() as usize).min(width);
                    count += 1;
                }
                prev = v;
            }
            crossings[..count].sort_unstable();
            for pair in crossings[..count].chunks_exact(2) {
                mask[row * width + pair[0]..row * width + pair[1]].fill(true);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Filling
// ---------------------------------------------------------------------------

/// A point of the curve that `bend` pulls towards itself.
fn curve(from: Corner, to: Corner, bend: Corner, at: f32) -> Corner {
    let rest = 1.0 - at;
    let mix = |from: f32, to: f32, bend: f32| {
        rest * rest * from + 2.0 * rest * at * bend + at * at * to
    };
    (mix(from.0, to.0, bend.0), mix(from.1, to.1, bend.1))
}

/// Fills these pixels of a row, given where their left and right edges are.
fn fill_row(screen: &mut Image, y: usize, left: f32, right: f32) {
    let width = screen.width as usize;
    // A pixel counts if its middle is inside. Casts of negative numbers give 0.
    let edge = |x: f32| ((x - 0.5).ceil() as usize).min(width);
    let (left, right) = (edge(left), edge(right));
    if left < right {
        screen.rgba.as_chunks_mut::<4>().0[y * width..][left..right].fill(BLACK);
    }
}

/// The rows whose middles are between these heights.
fn rows(screen: &Image, top: f32, bottom: f32) -> std::ops::Range<usize> {
    let edge = |y: f32| ((y - 0.5).ceil() as usize).min(screen.height as usize);
    edge(top)..edge(bottom)
}

fn fill_rect(screen: &mut Image, (left, top): Corner, (right, bottom): Corner) {
    for y in rows(screen, top, bottom) {
        fill_row(screen, y, left, right);
    }
}

fn fill_circle(screen: &mut Image, (x, y): Corner, radius: f32) {
    for row in rows(screen, y - radius, y + radius) {
        let down = row as f32 + 0.5 - y;
        let half = (radius * radius - down * down).max(0.0).sqrt();
        fill_row(screen, row, x - half, x + half);
    }
}

fn fill_quad(screen: &mut Image, [a, b, c, d]: [Corner; 4]) {
    fill_triangle(screen, [a, b, c]);
    fill_triangle(screen, [a, c, d]);
}

/// The triangles, and their mirror image on the right.
fn fill_both_sides(screen: &mut Image, half: &[[Corner; 3]]) {
    for &triangle in half {
        fill_triangle(screen, triangle);
        fill_triangle(screen, triangle.map(|(x, y)| (SCREEN.0 - x, y)));
    }
}

fn fill_triangle(screen: &mut Image, corners: [Corner; 3]) {
    let heights = corners.map(|corner| corner.1);
    let top = heights.into_iter().fold(f32::MAX, f32::min);
    let bottom = heights.into_iter().fold(f32::MIN, f32::max);
    for y in rows(screen, top, bottom) {
        let scan = y as f32 + 0.5;
        let (mut left, mut right) = (f32::MAX, f32::MIN);
        for index in 0..3 {
            let (a, b) = (corners[index], corners[(index + 1) % 3]);
            if (a.1 > scan) != (b.1 > scan) {
                let x = a.0 + (b.0 - a.0) * (scan - a.1) / (b.1 - a.1);
                (left, right) = (left.min(x), right.max(x));
            }
        }
        fill_row(screen, y, left, right);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHAPTERS: std::ops::Range<usize> = 0..11;
    const PIXELS: usize = 1920 * 1080;

    /// How many pixels of the interface the wipe has blacked out.
    fn covered(wipe: &LevelWipe) -> usize {
        let mut frame = Frame::default();
        wipe.draw(&mut frame, false, |_, _| unreachable!("not a circle"));
        let pixels = frame.hud().rgba.as_chunks::<4>().0;
        pixels.iter().filter(|pixel| **pixel == BLACK).count()
    }

    fn run(wipe: &mut LevelWipe, ticks: usize) {
        for _ in 0..ticks {
            wipe.update();
        }
    }

    #[test]
    fn every_chapter_closes_and_opens_the_whole_screen_in_half_a_second() {
        for area in CHAPTERS {
            let mut wipe = LevelWipe::default();
            wipe.close(area);
            assert_eq!(covered(&wipe), 0, "chapter {area} starts closed");
            run(&mut wipe, 20);
            let part = covered(&wipe);
            assert!(part > 0 && part < PIXELS, "chapter {area} covers {part}");
            // The last circles of the dream do not quite meet, as in the
            // original: they have time to reach 65 pixels on a grid of 128.
            let closed = if area == 2 { PIXELS / 100 * 98 } else { PIXELS };
            run(&mut wipe, 10);
            assert!(covered(&wipe) >= closed, "chapter {area} leaves gaps");
            // The room is replaced two ticks later, and never shows meanwhile.
            run(&mut wipe, 2);
            assert!(covered(&wipe) >= closed, "chapter {area} opens early");

            wipe.open(area);
            assert!(covered(&wipe) >= closed, "chapter {area} opens at once");
            run(&mut wipe, 12);
            let part = covered(&wipe);
            assert!(part > 0 && part < PIXELS, "chapter {area} covers {part}");
            run(&mut wipe, 18);
            assert_eq!(covered(&wipe), 0, "chapter {area} never opens");
            run(&mut wipe, 1);
            assert!(wipe.current.is_none(), "chapter {area} is not over");
        }
    }

    #[test]
    fn no_two_chapters_but_the_prologue_and_epilogue_share_a_shape() {
        let shapes: Vec<usize> = CHAPTERS
            .map(|area| {
                let mut wipe = LevelWipe::default();
                wipe.close(area);
                run(&mut wipe, 18);
                covered(&wipe)
            })
            .collect();
        for a in CHAPTERS {
            for b in a + 1..CHAPTERS.end {
                // A fall is the mountain upside down, so it covers as much.
                let same = matches!((a, b), (0, 8) | (6, 7));
                assert_eq!(shapes[a] == shapes[b], same, "chapters {a} and {b}");
            }
        }
    }

    #[test]
    fn the_circle_follows_its_focus_and_the_mirror_without_starting_over() {
        let light = |wipe: &LevelWipe, mirror| wipe.current.as_ref().unwrap().spotlight(mirror);
        let mut wipe = LevelWipe::default();
        wipe.open_around(Point { x: 10.0, y: 20.0 });
        assert_eq!(light(&wipe, false).unwrap().radius, 0.0);
        run(&mut wipe, 45);
        assert!(wipe.focus(Point { x: 120.0, y: 64.0 }));
        let lit = light(&wipe, false).unwrap();
        assert_eq!((lit.focus.x, lit.focus.y, lit.radius), (720.0, 384.0, 288.0));
        assert_eq!(light(&wipe, true).unwrap().focus.x, 1200.0);
        run(&mut wipe, 63);
        assert!(light(&wipe, false).unwrap().radius > 1900.0);
        run(&mut wipe, 1);
        assert!(wipe.current.is_none());

        wipe.open(10);
        assert!(light(&wipe, false).is_none());
        // A chapter's own shape goes on as it is.
        assert!(!wipe.focus(Point { x: 1.0, y: 1.0 }));
        assert!(light(&wipe, false).is_none());
        wipe.cancel();
        assert!(wipe.current.is_none());
    }

    #[test]
    fn a_dream_grows_from_the_left_and_shrinks_towards_it() {
        let mut random = Random::new(1);
        let closing = circles(false, &mut random);
        assert_eq!(closing.len(), 17 * 10);
        assert!(closing[0].radius(false, 10) > closing[169].radius(false, 10));
        assert_eq!(closing[169].radius(false, 1), 0.0);
        let opening = circles(true, &mut random);
        assert!(opening[0].radius(true, 5) < opening[169].radius(true, 5));
        // Every circle has gone before the wipe is over.
        assert!(opening.iter().all(|circle| circle.radius(true, 30) < 8.0));
    }
}
