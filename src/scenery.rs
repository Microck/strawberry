//! Street lamps, hanging wires, and the smoke of chimneys and vents. Several
//! chapters share them. Nothing here touches the player.
//!
//! One [`Scenery`] lives as long as the level:
//!
//! 1. when a room loads, call [`Scenery::enter_room`] after `Traversal::load`,
//!    which reads the room's wires;
//! 2. each tick that is not frozen, paused or part of a room change, call
//!    [`Scenery::update`];
//! 3. when a room change ends, call [`Scenery::finish_transition`];
//! 4. in each frame, call [`Scenery::draw`] with the depths that belong between
//!    the other things, as in the constants below.
//!
//! The vents of the resort and the summit use the emitter of the cabin's
//! chimney, but smoke in front of everything.
//!
//! Lamps that work also glow. [`Scenery::glows`] says where, for a bloom pass.

use std::f32::consts::{FRAC_PI_2, TAU};
use std::ops::RangeBounds;

use crate::atlas::{self, Atlas, Image, Sprite};
use crate::maps::{Point, Rect, Room};
use crate::player::{Vec2, vec2};
use crate::runtime::{Frame, HEIGHT, WIDTH};
use crate::runtime::Random;
use crate::traversal::Rope;
use crate::weather::Sample;

/// Over the background decals.
pub const CHIMNEY_SMOKE_DEPTH: i32 = 8000;
pub const WIRE_DEPTH: i32 = 2000;
/// Right behind the player.
pub const LAMP_DEPTH: i32 = 5;
/// Before the player, but behind the foreground tiles at -10000.
pub const WIRE_ABOVE_DEPTH: i32 = -8500;
/// Over the foreground decals.
pub const VENT_SMOKE_DEPTH: i32 = -50_000;

/// Opacity and radius of a lamp's glow.
pub const GLOW_ALPHA: f32 = 1.0;
pub const GLOW_RADIUS: f32 = 16.0;
/// The glow's height above the lamp's foot.
const GLOW_HEIGHT: f32 = 66.0;

/// `scenery/lamp` holds a working lamp and, to its right, a broken one.
const LAMP_SIZE: (u32, u32) = (16, 80);

/// How far the middle of a wire swings in a wind of 1.
const SWING: f32 = 8.0;

const HOUSE: &str = "decals/0-prologue/house";
/// The top of the chimney, from the middle of [`HOUSE`].
const CHIMNEY: Vec2 = vec2(36.0, -28.0);
const VENT: &str = "decals/3-resort/vent";

const PUFF_INTERVAL: f32 = 0.2;
/// How far from the chimney's middle a puff may start.
const PUFF_SPREAD: Vec2 = vec2(4.0, 1.0);
const PUFF_ACCELERATION: Vec2 = vec2(-4.0, 1.0);
/// The least and the most, in seconds.
const PUFF_LIFE: (f32, f32) = (2.0, 4.0);
const PUFF_SPEED: (f32, f32) = (4.0, 12.0);
const PUFF_ANGLE_RANGE: f32 = 0.5;
const PUFF_SIZE_RANGE: f32 = 0.25;
const PUFF_IMAGES: usize = 4;
/// The step in which the original works out the smoke that is there already
/// when a room loads: its 16.67 ms tick, cut to whole milliseconds.
const HEAD_START_DELTA: f32 = 0.016;

/// How many particles the original keeps behind and before the player.
const BACK_PARTICLES: usize = 400;
const FRONT_PARTICLES: usize = 800;
/// Particles this far outside the room survive the way into it.
const KEEP_MARGIN: f32 = 16.0;

/// What wires hang in: `Weather`'s, which goes on during room changes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Wind {
    /// Seconds since the level began, less those frozen or paused.
    pub clock: f32,
    /// `Weather::visual_wind`.
    pub visual: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lamp {
    /// Its foot.
    pub position: Vec2,
    pub is_broken: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Wire {
    pub rope: Rope,
    /// Makes wires swing apart from each other, sideways and up and down.
    phase: Vec2,
}

impl Wire {
    fn new(rope: Rope) -> Wire {
        // .NET ignores the seed's sign.
        let mut random = Random::new((rope.from.x.min(rope.to.x) as i32).abs());
        let mut phase = || (f64::from(random.next()) * (1.0 / f64::from(i32::MAX))) as f32 * 4.0;
        let phase = vec2(phase(), phase());
        Wire { rope, phase }
    }

    /// The points that its lines join.
    pub fn points(&self, wind: Wind) -> [Vec2; 17] {
        let swing = |phase, rate| (wide(phase) + wide(wind.clock) * wide(rate)).sin() as f32;
        let swing = vec2(swing(self.phase.x, 2.0), swing(self.phase.y, 2.8));
        self.rope.points(swing * SWING * wind.visual)
    }
}

/// Smoke rises from here.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Chimney {
    top: Vec2,
    is_vent: bool,
    timer: f32,
}

/// A bit of smoke.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Puff {
    pub position: Vec2,
    pub speed: Vec2,
    /// Which `particles/smoke` it is.
    pub image: usize,
    pub is_gray: bool,
    pub size: f32,
    pub rotation: f32,
    /// Seconds left.
    pub life: f32,
    first_size: f32,
    first_life: f32,
}

impl Puff {
    fn new(chimney: Vec2, sample: Sample) -> Puff {
        let mut below = |limit: f32| sample() as f32 * limit;
        let corner = vec2(chimney.x - PUFF_SPREAD.x, chimney.y - PUFF_SPREAD.y);
        let position = corner + vec2(below(PUFF_SPREAD.x * 2.0), below(PUFF_SPREAD.y * 2.0));
        let image = below(PUFF_IMAGES as f32) as usize;
        let size = (1.0 - wide(PUFF_SIZE_RANGE) * 0.5 + wide(below(PUFF_SIZE_RANGE))) as f32;
        let is_gray = below(2.0) >= 1.0;
        let turn = wide(below(1.0)) * wide(PUFF_ANGLE_RANGE);
        let angle = (-wide(FRAC_PI_2) - wide(PUFF_ANGLE_RANGE) / 2.0 + turn) as f32;
        let speed = PUFF_SPEED.0 + below(PUFF_SPEED.1 - PUFF_SPEED.0);
        let life = PUFF_LIFE.0 + below(PUFF_LIFE.1 - PUFF_LIFE.0);
        let rotation = below(TAU);
        // The original draws a spin too, though smoke has none.
        below(0.0);
        Puff {
            position,
            speed: vec2(
                wide(angle).cos() as f32 * speed,
                wide(angle).sin() as f32 * speed,
            ),
            image,
            is_gray,
            size,
            rotation,
            life,
            first_size: size,
            first_life: life,
        }
    }

    /// Returns whether it is still there.
    fn update(&mut self, delta: f32) -> bool {
        // It shrinks a tick behind its life.
        let left = self.life / self.first_life;
        self.life -= delta;
        if self.life <= 0.0 {
            return false;
        }
        self.position = self.position + self.speed * delta;
        self.speed = self.speed + PUFF_ACCELERATION * delta;
        let gone = 1.0 - left;
        let gone = (wide(gone) * wide(gone) * wide(gone)) as f32;
        self.size = self.first_size * (1.0 - gone);
        true
    }
}

/// A ring of particles. Later slots are drawn over earlier ones, so a puff can
/// go behind an older one, as in the original.
#[derive(Clone, Debug)]
struct Smoke {
    slots: Vec<Option<Puff>>,
    next: usize,
}

impl Smoke {
    fn new(size: usize) -> Smoke {
        Smoke {
            slots: vec![None; size],
            next: 0,
        }
    }

    fn add(&mut self, puff: Option<Puff>) {
        self.slots[self.next] = puff;
        self.next = (self.next + 1) % self.slots.len();
    }

    /// Adds what the chimney has given off in the time that a puff can last.
    fn fill(&mut self, chimney: Vec2, sample: Sample) {
        let longest = PUFF_LIFE.1;
        for index in 0..(longest / PUFF_INTERVAL) as i32 {
            let mut puff = Puff::new(chimney, sample);
            let age = (wide(longest) - wide(PUFF_INTERVAL) * f64::from(index)) as f32;
            if age > puff.life {
                continue;
            }
            let (mut time, mut lives) = (0.0, true);
            while time < age {
                lives = lives && puff.update(HEAD_START_DELTA);
                time += HEAD_START_DELTA;
            }
            // One that has just gone still takes up a slot.
            self.add(lives.then_some(puff));
        }
    }

    fn update(&mut self, delta: f32) {
        for slot in &mut self.slots {
            if slot.as_mut().is_some_and(|puff| !puff.update(delta)) {
                *slot = None;
            }
        }
    }

    fn clear_outside(&mut self, room: Rect) {
        let (left, top) = (room.x as f32 - KEEP_MARGIN, room.y as f32 - KEEP_MARGIN);
        let right = (room.x + room.width) as f32 + KEEP_MARGIN;
        let bottom = (room.y + room.height) as f32 + KEEP_MARGIN;
        for slot in &mut self.slots {
            *slot = slot.filter(|puff| {
                let at = puff.position;
                at.x > left && at.x < right && at.y > top && at.y < bottom
            });
        }
    }

    fn puffs(&self) -> impl Iterator<Item = &Puff> {
        self.slots.iter().flatten()
    }
}

/// What stands still in a room.
#[derive(Clone, Debug, Default)]
struct Fixtures {
    lamps: Vec<Lamp>,
    wires: Vec<Wire>,
}

#[derive(Clone)]
pub struct Scenery {
    /// The working lamp and the broken one.
    lamp_images: [Stencil; 2],
    puff_images: Vec<Stencil>,
    here: Fixtures,
    /// Of the room being left.
    leaving: Fixtures,
    chimneys: Vec<Chimney>,
    back_smoke: Smoke,
    front_smoke: Smoke,
    room: Rect,
}

impl Scenery {
    pub fn new(atlas: &Atlas) -> Result<Scenery, String> {
        let find = |name: &str| {
            let sprite = atlas.sprite(name);
            sprite.ok_or_else(|| format!("the atlas has no image {name}"))
        };
        let lamp = find("scenery/lamp")?;
        let puff_images = (0..PUFF_IMAGES)
            .map(|index| find(&format!("particles/smoke{index}")).map(Stencil::particle))
            .collect::<Result<_, _>>()?;
        Ok(Scenery {
            lamp_images: [Stencil::lamp(lamp, 0), Stencil::lamp(lamp, LAMP_SIZE.0)],
            puff_images,
            here: Fixtures::default(),
            leaving: Fixtures::default(),
            chimneys: Vec::new(),
            back_smoke: Smoke::new(BACK_PARTICLES),
            front_smoke: Smoke::new(FRONT_PARTICLES),
            room: Rect::default(),
        })
    }

    /// Loads a room with its `Traversal::ropes`. In a transition the old room's
    /// things stay until [`Scenery::finish_transition`]; otherwise they and all
    /// smoke go at once, as when the player dies.
    ///
    /// Chimneys share the game's generator with everything else, so their smoke
    /// matches it only if `sample` does too.
    pub fn enter_room(
        &mut self,
        room: &Room,
        ropes: &[Rope],
        is_transition: bool,
        sample: Sample,
    ) {
        let corner = vec2(room.bounds.x as f32, room.bounds.y as f32);
        let place = |point: Point| corner + vec2(point.x, point.y);
        let lamps = room.entities.iter().filter(|entity| entity.name == "lamp");
        let lamps = lamps.map(|entity| Lamp {
            position: place(entity.position),
            is_broken: entity.attributes.bool("broken").unwrap_or(false),
        });
        let here = Fixtures {
            lamps: lamps.collect(),
            wires: ropes.iter().cloned().map(Wire::new).collect(),
        };
        let leaving = std::mem::replace(&mut self.here, here);
        if is_transition {
            self.leaving = leaving;
        } else {
            self.leaving = Fixtures::default();
            self.back_smoke.slots.fill(None);
            self.front_smoke.slots.fill(None);
        }
        self.room = room.bounds;

        // Nothing smokes during a transition, so the old chimneys can go now.
        let decals = room.foreground_decals.iter().chain(&room.background_decals);
        self.chimneys = decals
            .filter_map(|decal| {
                let (offset, is_vent) = match decal.texture.as_str() {
                    HOUSE => (CHIMNEY, false),
                    VENT => (Vec2::ZERO, true),
                    _ => return None,
                };
                Some(Chimney {
                    top: place(decal.position) + offset,
                    is_vent,
                    timer: 0.0,
                })
            })
            .collect();
        for chimney in &self.chimneys {
            let smoke = match chimney.is_vent {
                true => &mut self.front_smoke,
                false => &mut self.back_smoke,
            };
            smoke.fill(chimney.top, sample);
        }
    }

    /// Drops what was left of the old room once the player is in the new one.
    pub fn finish_transition(&mut self) {
        self.leaving = Fixtures::default();
        self.back_smoke.clear_outside(self.room);
        self.front_smoke.clear_outside(self.room);
    }

    pub fn update(&mut self, delta: f32, sample: Sample) {
        for chimney in &mut self.chimneys {
            chimney.timer -= delta;
            if chimney.timer <= 0.0 {
                chimney.timer = PUFF_INTERVAL;
                let smoke = match chimney.is_vent {
                    true => &mut self.front_smoke,
                    false => &mut self.back_smoke,
                };
                smoke.add(Some(Puff::new(chimney.top, sample)));
            }
        }
        self.back_smoke.update(delta);
        self.front_smoke.update(delta);
    }

    /// Moves the start of the room's first wire, for `OldSite::wire_start`.
    pub fn set_wire_start(&mut self, at: Vec2) {
        if let Some(wire) = self.here.wires.first_mut() {
            wire.rope.from = at;
        }
    }

    /// Those of the room being left come first.
    pub fn lamps(&self) -> impl Iterator<Item = &Lamp> {
        self.leaving.lamps.iter().chain(&self.here.lamps)
    }

    /// Those of the room being left come first.
    pub fn wires(&self) -> impl Iterator<Item = &Wire> {
        self.leaving.wires.iter().chain(&self.here.wires)
    }

    /// The smoke behind the player, from back to front.
    pub fn chimney_smoke(&self) -> impl Iterator<Item = &Puff> {
        self.back_smoke.puffs()
    }

    /// The smoke before the player, from back to front.
    pub fn vent_smoke(&self) -> impl Iterator<Item = &Puff> {
        self.front_smoke.puffs()
    }

    /// The middles of the lamps' glows, each with [`GLOW_ALPHA`] and
    /// [`GLOW_RADIUS`].
    pub fn glows(&self) -> impl Iterator<Item = Vec2> {
        let lit = self.lamps().filter(|lamp| !lamp.is_broken);
        lit.map(|lamp| vec2(lamp.position.x, lamp.position.y - GLOW_HEIGHT))
    }

    /// Draws what has its depth in the range, from back to front. `textures`
    /// are those of the gameplay atlas, and `view` is the world's pixel in the
    /// frame's top left corner.
    pub fn draw(
        &self,
        frame: &mut Frame,
        textures: &[Image],
        view: (i32, i32),
        wind: Wind,
        depths: impl RangeBounds<i32>,
    ) {
        let on_screen = |at: Vec2| vec2(at.x - view.0 as f32, at.y - view.1 as f32);
        let draw_smoke = |frame: &mut Frame, smoke: &Smoke| {
            for puff in smoke.puffs() {
                // The original cuts the fraction off, even below zero.
                let at = on_screen(vec2(puff.position.x.trunc(), puff.position.y.trunc()));
                let tint = if puff.is_gray { 211 } else { 255 };
                let scale = vec2(puff.size, puff.size);
                let paint = Paint::Image(&self.puff_images[puff.image], textures, tint);
                paint.draw(frame, at, scale, puff.rotation);
            }
        };
        let draw_wires = |frame: &mut Frame, above: bool| {
            for wire in self.wires().filter(|wire| wire.rope.above == above) {
                for ends in wire.points(wind).windows(2) {
                    let (x, y) = (ends[1].x - ends[0].x, ends[1].y - ends[0].y);
                    let scale = vec2(vec2(x, y).length(), 1.0);
                    let angle = wide(y).atan2(wide(x)) as f32;
                    let [r, g, b] = Rope::COLOR;
                    let paint = Paint::Color([r, g, b, 255]);
                    paint.draw(frame, on_screen(ends[0]), scale, angle);
                }
            }
        };
        if depths.contains(&CHIMNEY_SMOKE_DEPTH) {
            draw_smoke(frame, &self.back_smoke);
        }
        if depths.contains(&WIRE_DEPTH) {
            draw_wires(frame, false);
        }
        if depths.contains(&LAMP_DEPTH) {
            for lamp in self.lamps() {
                let image = &self.lamp_images[usize::from(lamp.is_broken)];
                let paint = Paint::Image(image, textures, 255);
                paint.draw(frame, on_screen(lamp.position), vec2(1.0, 1.0), 0.0);
            }
        }
        if depths.contains(&WIRE_ABOVE_DEPTH) {
            draw_wires(frame, true);
        }
        if depths.contains(&VENT_SMOKE_DEPTH) {
            draw_smoke(frame, &self.front_smoke);
        }
    }
}

// Drawing

/// The stored pixels of an image and where they go.
#[derive(Clone, Debug)]
struct Stencil {
    source: usize,
    clip: atlas::Rect,
    /// The point that is placed, from the corner of `clip`.
    origin: Vec2,
}

impl Stencil {
    /// One of the two lamps, `left` pixels into the image, held by its foot.
    fn lamp(sprite: &Sprite, left: u32) -> Stencil {
        let (width, height) = LAMP_SIZE;
        // The packer has cut off empty borders.
        let span = |from: u32, size: u32, offset: i32, stored: u32| {
            let start = (from as i32 - offset).clamp(0, stored as i32);
            let end = ((from + size) as i32 - offset).clamp(0, stored as i32);
            (start as u32, (end - start) as u32)
        };
        let (x, clip_width) = span(left, width, sprite.draw_offset.0, sprite.clip.width);
        let (y, clip_height) = span(0, height, sprite.draw_offset.1, sprite.clip.height);
        let corner = vec2(
            (sprite.draw_offset.0 + x as i32 - left as i32) as f32,
            (sprite.draw_offset.1 + y as i32) as f32,
        );
        Stencil {
            source: sprite.source,
            clip: atlas::Rect {
                x: sprite.clip.x + x,
                y: sprite.clip.y + y,
                width: clip_width,
                height: clip_height,
            },
            origin: vec2(width as f32 / 2.0 - corner.x, height as f32 - corner.y),
        }
    }

    /// Particles turn about the middle of the whole image, but the original
    /// forgets to make up for the borders cut off.
    fn particle(sprite: &Sprite) -> Stencil {
        Stencil {
            source: sprite.source,
            clip: sprite.clip,
            origin: vec2(sprite.width as f32 / 2.0, sprite.height as f32 / 2.0),
        }
    }
}

enum Paint<'a> {
    /// A pixel of one colour, held by its top left corner.
    Color([u8; 4]),
    /// An image, the textures it is in, and its brightness.
    Image(&'a Stencil, &'a [Image], u8),
}

impl Paint<'_> {
    /// Stretches it about its origin, turns it clockwise and puts the origin at
    /// `at` in the frame. Draws one texel for each pixel centre covered, as the
    /// game's point sampling does.
    fn draw(&self, frame: &mut Frame, at: Vec2, scale: Vec2, rotation: f32) {
        let (origin, width, height) = match self {
            Paint::Color(_) => (Vec2::ZERO, 1, 1),
            Paint::Image(stencil, ..) => (stencil.origin, stencil.clip.width, stencil.clip.height),
        };
        if scale.x <= 0.0 || scale.y <= 0.0 {
            return;
        }
        let (sin, cos) = rotation.sin_cos();
        let (left, top) = (-origin.x, -origin.y);
        let (right, bottom) = (left + width as f32, top + height as f32);
        let corners = [(left, top), (right, top), (left, bottom), (right, bottom)].map(|(x, y)| {
            let (x, y) = (x * scale.x, y * scale.y);
            (at.x + x * cos - y * sin, at.y + x * sin + y * cos)
        });
        let covered = |ends: [f32; 4], size: usize| {
            let start = ends.into_iter().fold(f32::INFINITY, f32::min);
            let end = ends.into_iter().fold(f32::NEG_INFINITY, f32::max);
            (start.floor() as i32).max(0)..(end.ceil() as i32).min(size as i32)
        };
        let columns = covered(corners.map(|(x, _)| x), WIDTH);
        for y in covered(corners.map(|(_, y)| y), HEIGHT) {
            for x in columns.clone() {
                let (dx, dy) = (x as f32 + 0.5 - at.x, y as f32 + 0.5 - at.y);
                let column = ((dx * cos + dy * sin) / scale.x - left).floor();
                let row = ((dy * cos - dx * sin) / scale.y - top).floor();
                if (0.0..width as f32).contains(&column) && (0.0..height as f32).contains(&row) {
                    frame.blend(x, y, self.texel(column as u32, row as u32));
                }
            }
        }
    }

    fn texel(&self, column: u32, row: u32) -> [u8; 4] {
        match *self {
            Paint::Color(color) => color,
            Paint::Image(stencil, textures, brightness) => {
                let image = &textures[stencil.source];
                let pixel = (stencil.clip.y + row) * image.width + stencil.clip.x + column;
                let [r, g, b, alpha] = image.rgba.as_chunks::<4>().0[pixel as usize];
                let tint = |part| ((u16::from(part) * u16::from(brightness) + 127) / 255) as u8;
                [tint(r), tint(g), tint(b), alpha]
            }
        }
    }
}

// The game's Mono runtime works out a whole expression in `f64` and rounds only
// what it stores or passes on. These do the same.
fn wide(value: f32) -> f64 {
    f64::from(value)
}
