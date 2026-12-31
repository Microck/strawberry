//! LostLevels' revolving portal. The backdrop list owns its visibility and
//! opacity. Its strength, spin and particles outlive individual rooms.

use std::f32::consts::TAU;

use crate::atlas::{Atlas, Image, Sprite};
use crate::player::{Vec2, vec2};
use crate::runtime::{Frame, HEIGHT, Random, WIDTH, blend, calc, ease};
use crate::save::{BLACKHOLE_STRENGTH as STRENGTH, Session, blackhole_strength};
use crate::triggers::BlackHole as Strength;

const MIDDLE: Vec2 = vec2(WIDTH as f32 * 0.5, HEIGHT as f32 * 0.5);
const BLACK: Color = [0, 0, 0, 255];
const WHITE: Color = [255; 4];
type Color = [u8; 4];

fn fade(color: Color, amount: f32) -> Color {
    color.map(|part| (f32::from(part) * amount) as u8)
}

fn mix(from: Color, to: Color, amount: f32) -> Color {
    std::array::from_fn(|i| calc::lerp(from[i] as f32, to[i] as f32, amount) as u8)
}

#[derive(Clone)]
pub(crate) struct Blackhole {
    rings: Rings,
    portal: Mask,
    images: Vec<Mask>,
}

impl Blackhole {
    pub(crate) fn new(
        game: &Atlas,
        textures: &[Image],
        random: &mut Random,
    ) -> Result<Box<Self>, String> {
        let portal = game.sprite("objects/temple/portal/portal").ok_or("missing portal texture")?;
        let portal = Mask::new(portal, textures)?;
        let images = game
            .frames("bgs/10/blackhole/particle")
            .map(|sprite| Mask::new(sprite, textures))
            .collect::<Result<Vec<_>, _>>()?;
        if images.is_empty() {
            return Err("missing black hole particles".into());
        }
        Ok(Box::new(Self {
            rings: Rings::new(images.len(), random),
            portal,
            images,
        }))
    }

    pub(crate) fn restart(&mut self, random: &mut Random) {
        self.rings = Rings::new(self.images.len(), random);
    }

    pub(crate) fn next_strength(&mut self, session: &mut Session, strength: Strength) {
        self.set_strength(session, strength as i32);
    }

    fn set_strength(&mut self, session: &mut Session, value: i32) {
        let strength = blackhole_strength(value);
        self.rings.target = 1.0 + strength as f32;
        session.set_counter(STRENGTH, strength);
    }

    pub(crate) fn launch(&mut self, session: &mut Session) {
        self.next_strength(session, Strength::High);
        self.rings.strength = self.rings.target;
        self.rings.direction = -2.5;
        self.rings.center_offset.y = 100.0;
        self.rings.offset_offset.y = -50.0;
    }

    pub(crate) fn update(
        &mut self,
        session: &mut Session,
        visible: bool,
        fade: f32,
        wind: Vec2,
        now: f32,
        delta: f32,
        random: &mut Random,
    ) {
        // BlackholeBG restores the session counter even in an excluded room.
        if !self.rings.checked {
            let strength = session.counter(STRENGTH);
            self.set_strength(session, strength);
            self.rings.strength = self.rings.target;
            self.rings.checked = true;
        }
        if visible {
            self.rings.update(fade, wind, now, delta, random);
        }
    }

    pub(crate) fn draw(&self, frame: &mut Frame, alpha: f32) {
        // The black clear is opaque. Only a fade needs a separate target
        // to preserve earlier backdrops beneath the complete portal.
        if alpha >= 1.0 {
            self.rings.draw(frame, &self.portal, &self.images);
        } else if alpha > 0.0 {
            let mut layer = Frame::default();
            self.rings.draw(&mut layer, &self.portal, &self.images);
            let tint = (255.0 * alpha) as u16;
            for (dst, src) in frame.pixels.iter_mut().zip(layer.pixels) {
                blend(dst, src.map(|channel| (u16::from(channel) * tint / 255) as u8));
            }
        }
    }
}

#[derive(Clone)]
struct Stream {
    image: usize,
    speed: f32,
    star: Star,
}

#[derive(Clone)]
struct Star {
    amount: f32,
    normal: Vec2,
    color: usize,
}

#[derive(Clone)]
struct Spiral {
    image: usize,
    amount: f32,
    angle: f32,
}

#[derive(Clone)]
struct Rings {
    checked: bool,
    strength: f32,
    target: f32,
    direction: f32,
    center: Vec2,
    center_offset: Vec2,
    offset: Vec2,
    offset_offset: Vec2,
    shake: Vec2,
    spin: f32,
    streams: [Stream; 50],
    spirals: [Spiral; 10],
    stars: [Star; 220],
    to_black: [[Color; 20]; 3],
    to_clear: [[Color; 20]; 3],
}

fn normal(random: &mut Random) -> Vec2 {
    calc::angle_to_vector(random.next_angle(), 1.0)
}

/// Percent is stored as a float, but the expression up to the store is wider.
/// A wrap in either direction chooses a new radial line.
fn advance(amount: &mut f32, step: f64) -> bool {
    *amount = (f64::from(*amount) + step) as f32;
    if *amount >= 1.0 && step > 0.0 {
        *amount -= 1.0;
    } else if *amount < 0.0 && step < 0.0 {
        *amount += 1.0;
    } else {
        return false;
    }
    true
}

impl Rings {
    fn new(images: usize, random: &mut Random) -> Self {
        let streams = std::array::from_fn(|_| {
            let image = random.below(images);
            let amount = random.next_f32();
            let speed = random.range_f32(0.2, 0.4);
            let star = Star { amount, normal: normal(random), color: random.below(3) };
            Stream { image, speed, star }
        });
        let spirals = std::array::from_fn(|_| {
            // The original has already written the stream UVs. This second
            // texture choice only affects the twelve segments of the spiral.
            let image = random.below(images);
            let amount = random.next_f32();
            let angle = random.next_angle();
            let _unused_color = random.below(3);
            Spiral { image, amount, angle }
        });
        let stars = std::array::from_fn(|_| Star {
            amount: random.next_f32(),
            normal: normal(random),
            color: random.below(3),
        });
        Self {
            checked: false,
            strength: 1.0,
            target: 1.0,
            direction: 1.0,
            center: MIDDLE,
            center_offset: Vec2::ZERO,
            offset: Vec2::ZERO,
            offset_offset: Vec2::ZERO,
            shake: Vec2::ZERO,
            spin: 0.0,
            streams,
            spirals,
            stars,
            to_black: [[[0; 4]; 20]; 3],
            to_clear: [[[0; 4]; 20]; 3],
        }
    }

    fn amount(&self) -> f32 {
        (self.strength - 1.0) / 3.0
    }

    fn counts(&self) -> (usize, usize, usize) {
        let amount = self.amount();
        (
            calc::lerp(30.0, 50.0, amount) as usize,
            calc::lerp(150.0, 220.0, amount) as usize,
            calc::lerp(0.0, 10.0, amount) as usize,
        )
    }

    fn palette(&mut self, alpha: f32) {
        let mild = [[0x6e, 0x31, 0x99, 255], [0x85, 0x1f, 0x91, 255], [0x30, 0x26, 0xb0, 255]];
        let wild = [[0xca, 0x4c, 0xa7, 255], [0xb1, 0x4c, 0xca, 255], [0xca, 0x4c, 0xa7, 255]];
        for i in 0..3 {
            let tint = mix(fade(mild[i], 0.8), wild[i], self.amount());
            for j in 0..20 {
                let t = j as f32 / 19.0;
                self.to_black[i][j] = fade(mix(tint, BLACK, t), alpha);
                self.to_clear[i][j] = fade(mix(tint, [0; 4], t), alpha);
            }
        }
    }

    fn update(&mut self, fade: f32, wind: Vec2, now: f32, delta: f32, random: &mut Random) {
        self.strength = calc::approach(self.strength, self.target, delta * 0.1);
        if calc::scene_interval(now, delta, 0.05) {
            self.palette(fade);
        }
        let (streams, stars, spirals) = self.counts();
        let change = |speed: f32, multiplier: f32| {
            f64::from(speed) * f64::from(delta) * f64::from(multiplier) * f64::from(self.direction)
        };
        let scale = (1.0 + (f64::from(self.strength) - 1.0) * f64::from(0.7f32)) as f32;
        for stream in &mut self.streams[..streams] {
            if advance(&mut stream.star.amount, change(stream.speed, scale)) {
                stream.star.normal = normal(random);
            }
        }
        let step = change(1.0, self.strength * 0.25);
        for star in &mut self.stars[..stars] {
            if advance(&mut star.amount, step) {
                star.normal = normal(random);
            }
        }
        let scale = (f64::from(0.2f32) + (f64::from(self.strength) - 1.0) * f64::from(0.1f32)) as f32;
        for (i, spiral) in self.spirals[..spirals].iter_mut().enumerate() {
            if advance(&mut spiral.amount, change(self.streams[i].speed, scale)) {
                spiral.angle = random.next_angle();
            }
        }
        let follow = 1.0 - f64::from(0.01f32).powf(f64::from(delta)) as f32;
        self.center += (MIDDLE + wind * 0.15 + self.center_offset - self.center) * follow;
        self.offset += (wind * -0.25 + self.offset_offset - self.offset) * follow;
        if calc::scene_interval(now, delta, 0.025) {
            self.shake = calc::angle_to_vector(random.next_angle(), 2.0 * (self.strength - 1.0));
        }
        self.spin = (f64::from(self.spin) + (2.0 + f64::from(self.strength)) * f64::from(delta)) as f32;
    }

    fn draw(&self, frame: &mut Frame, portal: &Mask, images: &[Mask]) {
        frame.pixels.fill(BLACK);
        let outer = mix([0x51, 0x2a, 0x8b, 255], [0xbd, 0x21, 0x92, 255], self.amount());
        for i in 0..20 {
            let t = ((1.0 - f64::from(self.spin) % 1.0) * f64::from(0.05f32) + i as f64 / 20.0) as f32;
            let at = self.center + self.offset * t + self.shake * (1.0 - t);
            let tint = mix(BLACK, outer, ease::sine_out(t));
            portal.spin(frame, at, calc::clamped_map(t, 0.0, 1.0, 0.1, 4.0), TAU * t, tint);
        }
        let (streams, stars, spirals) = self.counts();
        let color = fade(mix(outer, WHITE, 0.1), 0.8);
        for spiral in &self.spirals[..spirals] {
            let section = |i: usize| {
                let lead = calc::percent(spiral.amount, 0.0, 0.8);
                let t = 1.0 - calc::lerp(lead, spiral.amount, i as f32 / 12.0);
                let angle = (f64::from(t) * (20.0 + i as f64 * f64::from(0.2f32))
                    + f64::from(spiral.angle)) as f32;
                let ray = calc::angle_to_vector(angle, 1.0);
                let at = ray * t * 200.0;
                let width = ray * (t * (4.0 + self.strength * 4.0));
                let tint = mix(color, BLACK, (1.0 - t) * 0.5);
                (self.center + (at + width), self.center + (at - width), tint)
            };
            let mut last = section(0);
            for i in 0..12 {
                let next = section(i + 1);
                images[spiral.image].quad(
                    frame,
                    [last.0, next.0, next.1, last.1],
                    [last.2, next.2, next.2, last.2],
                    (i as f32 / 12.0, (i + 1) as f32 / 12.0),
                );
                last = next;
            }
        }
        for stream in &self.streams[..streams] {
            let star = &stream.star;
            let ray = star.normal;
            let end = |from, to, length| {
                let t = ease::cube_in(calc::percent(star.amount, from, to));
                let at = ray * 16.0 + ray * (1.0 - t) * length;
                let width = vec2(-ray.y, ray.x) * ((1.0 - t) * 8.0);
                let tint = self.to_black[star.color][(f64::from(t) * f64::from(0.6f32) * 19.0) as usize];
                (self.center + (at - width), self.center + (at + width), tint)
            };
            let (a, b, near) = end(0.0, 0.8, 200.0);
            let (d, c, far) = end(0.2, 1.0, 280.0);
            images[stream.image].quad(frame, [a, b, c, d], [near, near, far, far], (0.0, 1.0));
        }
        for star in &self.stars[..stars] {
            let t = ease::cube_in(star.amount.clamp(0.0, 1.0));
            let at = self.center + star.normal * calc::clamped_map(t, 1.0, 0.0, 8.0, 220.0);
            let color = self.to_clear[star.color][(f64::from(t) * 19.0) as usize];
            let size = (1.0 + (1.0 - f64::from(t)) * 1.5) as f32;
            // Monocle.Draw.Rect truncates position and dimensions separately.
            let corner = at - vec2(size, size) * 0.5;
            for y in 0..size as i32 {
                for x in 0..size as i32 {
                    frame.blend(corner.x as i32 + x, corner.y as i32 + y, color);
                }
            }
        }
    }
}

/// The portal and all six streaks are white alpha masks. Keep a texel of
/// atlas padding on each side for linear sampling at the edges of a clip.
#[derive(Clone)]
struct Mask {
    width: usize,
    height: usize,
    alpha: Vec<u8>,
}

impl Mask {
    fn new(sprite: &Sprite, textures: &[Image]) -> Result<Self, String> {
        let image = textures.get(sprite.source).ok_or("missing black hole texture")?;
        let rect = sprite.clip;
        if rect.x == 0
            || rect.y == 0
            || rect.width == 0
            || rect.height == 0
            || rect.x.saturating_add(rect.width) >= image.width
            || rect.y.saturating_add(rect.height) >= image.height
        {
            return Err(format!("{} needs a nonempty clip with one pixel of padding", sprite.name));
        }
        let (width, height) = (rect.width as usize, rect.height as usize);
        let mut alpha = Vec::with_capacity((width + 2) * (height + 2));
        // A run without drawing has the clip's size and no pixels.
        let rows = if image.rgba.is_empty() { 0 } else { rect.height + 2 };
        for y in (rect.y - 1..).take(rows as usize) {
            let at = (y * image.width + rect.x - 1) as usize;
            let row = &image.rgba.as_chunks::<4>().0[at..at + width + 2];
            alpha.extend(row.iter().map(|pixel| pixel[3]));
        }
        Ok(Self { width, height, alpha })
    }

    fn sample(&self, x: f32, y: f32) -> f32 {
        // Atlas coordinates address texel edges. The first stored center
        // belongs to the padding at -0.5.
        let (x, y) = (x + 0.5, y + 0.5);
        let stride = self.width + 2;
        let at = y as usize * stride + x as usize;
        let (fx, fy) = (x.fract(), y.fract());
        let pair = |i: usize| {
            let left = self.alpha[i] as f32;
            left + (self.alpha[i + 1] as f32 - left) * fx
        };
        let top = pair(at);
        (top + (pair(at + stride) - top) * fy) / 255.0
    }

    fn spin(&self, frame: &mut Frame, at: Vec2, scale: f32, angle: f32, tint: Color) {
        let (sin, cos) = angle.sin_cos();
        let mid = vec2(self.width as f32, self.height as f32) * 0.5;
        let span = vec2(
            cos.abs() * mid.x + sin.abs() * mid.y,
            sin.abs() * mid.x + cos.abs() * mid.y,
        ) * scale;
        let left = (at.x - span.x).floor() as usize;
        let right = ((at.x + span.x).ceil() as usize).min(WIDTH);
        let top = (at.y - span.y).floor() as usize;
        let bottom = ((at.y + span.y).ceil() as usize).min(HEIGHT);
        for y in top..bottom {
            let dy = y as f32 + 0.5 - at.y;
            for x in left..right {
                let dx = x as f32 + 0.5 - at.x;
                let u = (dx * cos + dy * sin) / scale + mid.x;
                let v = (dy * cos - dx * sin) / scale + mid.y;
                if u >= 0.0 && u < self.width as f32 && v >= 0.0 && v < self.height as f32 {
                    let alpha = self.sample(u, v);
                    let dst = &mut frame.pixels[y * WIDTH + x];
                    if alpha == 1.0 {
                        *dst = tint;
                    } else if alpha > 0.0 {
                        blend(dst, fade(tint, alpha));
                    }
                }
            }
        }
    }

    fn quad(&self, frame: &mut Frame, points: [Vec2; 4], colors: [Color; 4], u: (f32, f32)) {
        let (left, right) = (u.0 * self.width as f32, u.1 * self.width as f32);
        let bottom = self.height as f32;
        let uv = [vec2(left, 0.0), vec2(right, 0.0), vec2(right, bottom), vec2(left, bottom)];
        for indices in [[0, 1, 2], [0, 2, 3]] {
            let triangle = indices.map(|i| Vertex { at: points[i], uv: uv[i], color: colors[i] });
            self.triangle(frame, triangle);
        }
    }

    fn triangle(&self, frame: &mut Frame, [a, mut b, mut c]: [Vertex; 3]) {
        let edge = |from: Vec2, to: Vec2, p: Vec2| {
            (to.x - from.x) * (p.y - from.y) - (to.y - from.y) * (p.x - from.x)
        };
        let area = edge(a.at, b.at, c.at);
        if area == 0.0 {
            return;
        }
        // CullNone. Orient both windings alike and cover shared edges once.
        if area < 0.0 {
            std::mem::swap(&mut b, &mut c);
        }
        let covers = |from: Vec2, to: Vec2, v: f32| {
            v > 0.0 || v == 0.0 && (from.y > to.y || from.y == to.y && from.x < to.x)
        };
        let span = |a: f32, b: f32, c: f32, size| {
            a.min(b).min(c).floor() as usize..(a.max(b).max(c).ceil() as usize).min(size)
        };
        let columns = span(a.at.x, b.at.x, c.at.x, WIDTH);
        for y in span(a.at.y, b.at.y, c.at.y, HEIGHT) {
            for x in columns.clone() {
                let p = vec2(x as f32 + 0.5, y as f32 + 0.5);
                let wa = edge(b.at, c.at, p);
                let wb = edge(c.at, a.at, p);
                let wc = edge(a.at, b.at, p);
                if !covers(b.at, c.at, wa) || !covers(c.at, a.at, wb) || !covers(a.at, b.at, wc) {
                    continue;
                }
                let inv = 1.0 / (wa + wb + wc);
                let uv = (a.uv * wa + b.uv * wb + c.uv * wc) * inv;
                let mask = self.sample(uv.x, uv.y);
                if mask > 0.0 {
                    let tint = std::array::from_fn(|i| {
                        let channel = a.color[i] as f32 * wa + b.color[i] as f32 * wb + c.color[i] as f32 * wc;
                        (channel * inv * mask).round() as u8
                    });
                    blend(&mut frame.pixels[y * WIDTH + x], tint);
                }
            }
        }
    }
}

struct Vertex {
    at: Vec2,
    uv: Vec2,
    color: Color,
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::atlas::AtlasFormat;
    use crate::runtime::DELTA;

    #[test]
    fn the_hole_uses_the_original_particle_ranges_and_intervals() {
        let mut random = Random::new(1);
        let mut rings = Rings::new(6, &mut random);
        let mut expected = Random::new(1);
        for _ in 0..50 * 5 + 10 * 4 + 220 * 3 {
            expected.next();
        }
        assert_eq!(random.next(), expected.next());
        for (strength, counts) in [
            (1.0, (30, 150, 0)),
            (2.0, (36, 173, 3)),
            (3.0, (43, 196, 6)),
            (4.0, (50, 220, 10)),
        ] {
            rings.strength = strength;
            assert_eq!(rings.counts(), counts);
        }
        rings.strength = 1.0;
        for tick in 1..=3 {
            rings.update(1.0, Vec2::ZERO, tick as f32 * DELTA, DELTA, &mut random);
            let tint = if tick < 3 { [0; 4] } else { [88, 39, 122, 204] };
            assert_eq!(rings.to_black[0][0], tint);
        }
        assert_eq!(rings.to_black[0][19], BLACK);
        assert_eq!(rings.to_clear[0][19], [0; 4]);
        rings.target = 4.0;
        let before = rings.stars[0].amount;
        rings.direction = -2.5;
        rings.update(1.0, Vec2::ZERO, 4.0 * DELTA, DELTA, &mut random);
        assert_eq!(rings.strength, 1.0 + DELTA * 0.1);
        let moved = (before - rings.stars[0].amount).rem_euclid(1.0);
        assert!((moved - DELTA * rings.strength * 0.25 * 2.5).abs() < 1e-6);
    }

    #[test]
    #[ignore = "needs a Celeste install"]
    fn the_portal_and_six_streams_sample_the_actual_atlas_clips() {
        let root = std::env::var_os("CELESTE_GAME").unwrap();
        let content = crate::runtime::Content::open(Path::new(&root)).unwrap();
        let file = content.root().join("Graphics/Atlases/Gameplay.meta");
        let game = Atlas::load(&file, AtlasFormat::Packed).unwrap();
        let images = game.load_textures().unwrap();
        let mut frame = Frame::default();
        let portal = game.sprite("objects/temple/portal/portal").unwrap();
        let mask = Mask::new(portal, &images).unwrap();
        mask.spin(&mut frame, MIDDLE, 1.0, 0.0, WHITE);
        let expected = images[portal.source].region(portal.clip).unwrap();
        for y in 0..HEIGHT {
            let at = (y + 30) * 240;
            for x in 0..240 {
                assert_eq!(frame.pixels[y * WIDTH + 40 + x][0], expected.rgba[(at + x) * 4]);
            }
        }
        let mut count = 0;
        for sprite in game.frames("bgs/10/blackhole/particle") {
            count += 1;
            let mask = Mask::new(sprite, &images).unwrap();
            let (w, h) = (mask.width as f32, mask.height as f32);
            frame.clear(BLACK);
            mask.quad(
                &mut frame,
                [Vec2::ZERO, vec2(w, 0.0), vec2(w, h), vec2(0.0, h)],
                [WHITE; 4],
                (0.0, 1.0),
            );
            let expected = images[sprite.source].region(sprite.clip).unwrap();
            for y in 0..mask.height {
                for x in 0..mask.width {
                    let source = expected.rgba[(y * mask.width + x) * 4];
                    assert_eq!(frame.pixels[y * WIDTH + x][0], source, "{} {x},{y}", sprite.name);
                }
            }
        }
        assert_eq!(count, 6);
    }

    #[test]
    #[ignore = "needs a Celeste install"]
    fn a_hidden_portal_restores_strength_and_the_launch_reverses_it() {
        let root = std::env::var_os("CELESTE_GAME").unwrap();
        let content = crate::runtime::Content::open(Path::new(&root)).unwrap();
        let file = content.root().join("Graphics/Atlases/Gameplay.meta");
        let game = Atlas::load(&file, AtlasFormat::Packed).unwrap();
        let mut random = Random::new(1);
        let mut hole = Blackhole::new(&game, &game.load_textures().unwrap(), &mut random).unwrap();
        let mut session = Session::default();
        session.set_counter(STRENGTH, 1);
        let mut untouched = random.clone();
        hole.update(&mut session, false, 1.0, Vec2::ZERO, DELTA, DELTA, &mut random);
        assert_eq!(hole.rings.strength, 2.0);
        assert_eq!(hole.rings.spin, 0.0);
        assert_eq!(random.next(), untouched.next());
        hole.next_strength(&mut session, Strength::Wild);
        assert_eq!(session.counter(STRENGTH), 3);
        hole.update(&mut session, true, 1.0, Vec2::ZERO, 2.0 * DELTA, DELTA, &mut random);
        assert_eq!(hole.rings.strength, 2.0 + DELTA * 0.1);
        hole.launch(&mut session);
        assert_eq!(session.counter(STRENGTH), 2);
        assert_eq!(hole.rings.strength, 3.0);
        assert_eq!(hole.rings.direction, -2.5);
        hole.update(&mut session, true, 0.5, Vec2::ZERO, 3.0 * DELTA, DELTA, &mut random);
        assert!(hole.rings.center.y > MIDDLE.y && hole.rings.offset.y < 0.0);
        assert_eq!(hole.rings.to_black[0][19], [0, 0, 0, 127]);

        let mut frame = Frame::default();
        hole.draw(&mut frame, 1.0);
        assert!(frame.pixels.iter().any(|pixel| pixel[2] > pixel[1]));
        let opaque = frame.pixels.clone();
        frame.clear(WHITE);
        hole.draw(&mut frame, 0.0);
        assert!(frame.pixels.iter().all(|pixel| *pixel == WHITE));
        hole.draw(&mut frame, 0.5);
        for (src, dst) in opaque.iter().zip(&frame.pixels) {
            assert_eq!(dst[2], 128 + (u16::from(src[2]) * 127 / 255) as u8);
        }
        hole.restart(&mut random);
        assert_eq!(hole.rings.direction, 1.0);
        assert_eq!(hole.rings.center, MIDDLE);
        hole.update(&mut session, false, 1.0, Vec2::ZERO, DELTA, DELTA, &mut random);
        assert_eq!(hole.rings.strength, 3.0);
    }
}
