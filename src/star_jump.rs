//! The platforms of the void that ends the Core and of Reflection's dream,
//! `starJumpBlock` in the maps. Some sink under the player and rise again.
//!
//! When a room loads, call [`StarJump::load`] with its other platforms. Then
//! each unfrozen tick, after the player has moved, call [`StarJump::update`].
//! It moves the player itself, so nothing else may carry them along with these
//! platforms.
//!
//! In a room with low gravity, also call [`wrap_in_space`] each tick, just
//! before the player moves.
//!
//! Reflection's dream has its own copy of the platforms, in
//! [`crate::reflection`], because a scene there takes them away. Do not load
//! both. [`Art`] and [`Sky`] take plain areas, and so can draw those as well.

use std::f32::consts::PI;

use crate::atlas::{Atlas, Image, Sprite};
use crate::maps::{Point, Room, TILE_SIZE};
use crate::player::{
    DELTA, Player, PlayerInput, Rect as PlayerRect, Solid, SolidId, State, World as PlayerWorld,
    vec2,
};
use crate::runtime::{Frame, HEIGHT, WIDTH};
use crate::solids::{Axis, Platform, PlatformId, Rect, World};
use crate::runtime::Random;

/// Every map entity name that [`StarJump::load`] understands.
pub const HANDLED: [&str; 1] = ["starJumpBlock"];
/// The game's drawing depth. Higher is further back; ground is at -10000 too.
pub const DEPTH: i32 = -10000;
/// The `surface_index` of steps and landings on the platforms.
pub const SURFACE: i32 = 32;

const SINK_DEPTH: f32 = 12.0;
/// How long a platform goes on sinking after the player leaves it.
const SINK_TIME: f32 = 0.1;

/// The platforms of one room.
#[derive(Clone, Debug, Default)]
pub struct StarJump {
    blocks: Vec<Block>,
}

#[derive(Clone, Debug)]
struct Block {
    platform: PlatformId,
    sinks: bool,
    start_y: f32,
    sink_timer: f32,
    /// From 0 to 1, before easing.
    sunk: f32,
}

impl StarJump {
    /// Adds a room's platforms to `world`.
    pub fn load(room: &Room, world: &mut World) -> StarJump {
        let entities = room.entities.iter();
        let ours = entities.filter(|entity| HANDLED.contains(&entity.name.as_str()));
        let blocks = ours.map(|entity| {
            let area = Rect::new(
                room.bounds.x + entity.position.x as i32,
                room.bounds.y + entity.position.y as i32,
                entity.width,
                entity.height,
            );
            let platform = world.add_solid(area);
            world.set_surface_sound(platform, SURFACE);
            Block {
                platform,
                sinks: entity.attributes.bool("sinks") == Some(true),
                start_y: area.y as f32,
                sink_timer: 0.0,
                sunk: 0.0,
            }
        });
        StarJump {
            blocks: blocks.collect(),
        }
    }

    /// Sinks or raises each platform. `player` is `None` while there is none.
    pub fn update(
        &mut self,
        world: &mut World,
        mut player: Option<&mut Player>,
        input: &PlayerInput,
    ) {
        for block in self.blocks.iter_mut().filter(|block| block.sinks) {
            let area = to_player(existing(world, block.platform).rect);
            let ridden = player.as_ref().is_some_and(|player| {
                player.state() != State::Dead && player.is_riding_solid(area)
            });
            if ridden {
                block.sink_timer = SINK_TIME;
            } else if block.sink_timer > 0.0 {
                block.sink_timer -= DELTA;
            }
            let depth = if block.sink_timer > 0.0 { 1.0 } else { 0.0 };
            block.sunk = approach(block.sunk, depth, DELTA);
            let y = lerp(
                block.start_y,
                block.start_y + SINK_DEPTH,
                sine_in_out(block.sunk),
            );
            move_to(world, block.platform, y, player.as_deref_mut(), input);
        }
    }

    pub fn platforms(&self) -> impl Iterator<Item = PlatformId> + '_ {
        self.blocks.iter().map(|block| block.platform)
    }

    /// Where the platforms are now, for [`Art::draw`].
    pub fn areas(&self, world: &World) -> Vec<Rect> {
        let platforms = self.platforms();
        platforms.map(|id| existing(world, id).rect).collect()
    }
}

/// Moves a platform up or down, and with it the player on it or in its way.
fn move_to(
    world: &mut World,
    id: PlatformId,
    y: f32,
    player: Option<&mut Player>,
    input: &PlayerInput,
) {
    let platform = existing(world, id);
    let from = platform.rect;
    let amount = y - (from.y as f32 + platform.remainder[Axis::Y as usize]);
    // The world's own actors are not used here, so nobody is crushed.
    let _ = world.move_platform(id, Axis::Y, amount, amount / DELTA, &mut []);
    let platform = existing(world, id);
    let pixels = platform.rect.y - from.y;
    let lift = vec2(platform.lift_speed[0], platform.lift_speed[1]);
    if let Some(player) = player.filter(|_| pixels != 0) {
        set_collidable(world, id, false);
        player.solid_moved(
            &mut Solids(world),
            input,
            to_player(from),
            (0, pixels),
            lift,
        );
        set_collidable(world, id, true);
    }
}

/// In a room with low gravity, a player who falls out of view comes back in at
/// the top, and the other way round. `camera_y` is the top of the view.
pub fn wrap_in_space(player: &mut Player, camera_y: f32) {
    let body = player.hitbox();
    let (x, feet) = player.position();
    let above = camera_y - 4.0;
    let below = camera_y + HEIGHT as f32 + 12.0;
    if body.y as f32 > below {
        player.set_position((x, above.round_ties_even() as i32 + feet - body.bottom()));
    } else if (body.bottom() as f32) < above {
        player.set_position((x, below.round_ties_even() as i32 + feet - body.y));
    }
}

/// What the player can collide with while a platform moves them.
struct Solids<'a>(&'a World);

impl PlayerWorld for Solids<'_> {
    fn bounds(&self) -> PlayerRect {
        PlayerRect::default()
    }

    fn solid_in(&self, area: PlayerRect) -> Option<SolidId> {
        self.0.solid_at(to_solids(area)).map(|_| SolidId(0))
    }

    fn solid(&self, _id: SolidId) -> Option<Solid> {
        None
    }

    fn jump_throughs_in(&self, area: PlayerRect) -> Vec<PlayerRect> {
        let one_ways = self.0.one_ways_at(to_solids(area));
        one_ways.map(|platform| to_player(platform.rect)).collect()
    }
}

// ---------------------------------------------------------------------------
// Looks
// ---------------------------------------------------------------------------

/// The edges and railings of a room's platforms. A side that touches another
/// platform has none, so that platforms side by side look like one.
#[derive(Clone, Debug)]
pub struct Art {
    blocks: Vec<Vec<Piece>>,
}

/// One 8x8 image, at `x` and `y` from its platform's corner.
#[derive(Clone, Debug)]
pub struct Piece {
    pub sprite: Sprite,
    pub x: i32,
    pub y: i32,
    pub flip_x: bool,
    pub flip_y: bool,
}

/// The images that pieces come from.
struct Kit {
    edge_h: Vec<Sprite>,
    edge_v: Vec<Sprite>,
    corner: Vec<Sprite>,
    railing: Vec<Sprite>,
    left_railing: Vec<Sprite>,
    right_railing: Vec<Sprite>,
}

impl Kit {
    fn load(atlas: &Atlas) -> Result<Kit, String> {
        let images = |name: &str| {
            let path = format!("objects/starjumpBlock/{name}");
            let images: Vec<Sprite> = atlas.frames(&path).cloned().collect();
            if images.is_empty() {
                return Err(format!("the atlas has no {path}"));
            }
            Ok(images)
        };
        Ok(Kit {
            edge_h: images("edgeH")?,
            edge_v: images("edgeV")?,
            corner: images("corner")?,
            railing: images("railing")?,
            left_railing: images("leftrailing")?,
            right_railing: images("rightrailing")?,
        })
    }
}

impl Art {
    /// `areas` are where the map has the platforms, in its order.
    ///
    /// The edges come in a few variants, picked at random from a seed. The last
    /// room of the Core's A-Side gets the same ones as in the game. Elsewhere
    /// they can differ, as other entities draw on the same sequence first.
    pub fn new(room: &Room, areas: &[Rect], atlas: &Atlas) -> Result<Art, String> {
        let kit = Kit::load(atlas)?;
        let mut random = Random::new(room.name.encode_utf16().map(i32::from).sum());
        let blocks = areas.iter();
        let blocks = blocks.map(|area| pieces(*area, areas, &kit, &mut random));
        Ok(Art {
            blocks: blocks.collect(),
        })
    }

    /// The pieces of each platform, back to front.
    pub fn blocks(&self) -> &[Vec<Piece>] {
        &self.blocks
    }

    /// Draws every platform where `areas` now has it. `textures` are those of
    /// the atlas, `camera` is the view's top left in world pixels, and `sky` is
    /// what shows inside. The Core has none, and its platforms are see-through.
    pub fn draw(
        &self,
        areas: &[Rect],
        textures: &[Image],
        sky: Option<&Sky>,
        camera: (i32, i32),
        frame: &mut Frame,
    ) {
        let view = Rect::new(camera.0, camera.1, WIDTH as i32, HEIGHT as i32);
        // Painting it is slow, so do it once, and only if it shows.
        let sky = sky.filter(|_| areas.iter().any(|area| area.overlaps(view)));
        let sky = sky.map(Sky::paint);
        for (area, pieces) in areas.iter().zip(&self.blocks) {
            let (left, top) = (area.x - camera.0, area.y - camera.1);
            if let Some(sky) = &sky {
                for y in top.max(0)..(top + area.height).min(HEIGHT as i32) {
                    for x in left.max(0)..(left + area.width).min(WIDTH as i32) {
                        frame.blend(x, y, sky[y as usize * WIDTH + x as usize]);
                    }
                }
            }
            for piece in pieces {
                piece.draw(&textures[piece.sprite.source], (left, top), frame);
            }
        }
    }
}

impl Piece {
    fn draw(&self, texture: &Image, block: (i32, i32), frame: &mut Frame) {
        let (clip, pixels) = (self.sprite.clip, texture.rgba.as_chunks::<4>().0);
        for row in 0..clip.height {
            for column in 0..clip.width {
                let mut x = self.sprite.draw_offset.0 + column as i32;
                let mut y = self.sprite.draw_offset.1 + row as i32;
                if self.flip_x {
                    x = TILE_SIZE - 1 - x;
                }
                if self.flip_y {
                    y = TILE_SIZE - 1 - y;
                }
                let pixel = pixels[((clip.y + row) * texture.width + clip.x + column) as usize];
                frame.blend(block.0 + self.x + x, block.1 + self.y + y, pixel);
            }
        }
    }
}

/// Picks what one platform is made of, in the original's order, which decides
/// what each random number goes to.
fn pieces(area: Rect, areas: &[Rect], kit: &Kit, random: &mut Random) -> Vec<Piece> {
    let (width, height) = (area.width, area.height);
    let (right, bottom) = (width - TILE_SIZE, height - TILE_SIZE);
    // Whether no platform has the tile at a place, counted from this one.
    let open = |x: i32, y: i32| {
        let middle = Rect::new(area.x + x + 4, area.y + y + 4, 1, 1);
        !areas.iter().any(|other| other.overlaps(middle))
    };
    let mut pieces = Vec::new();
    let mut put = |sprite: &Sprite, (x, y), (flip_x, flip_y)| {
        pieces.push(Piece {
            sprite: sprite.clone(),
            x,
            y,
            flip_x,
            flip_y,
        });
    };
    // Railings run on from one platform to the next.
    let rail = |images: &[Sprite], x: i32| {
        let count = images.len() as i32;
        images[((area.x + x) / TILE_SIZE).rem_euclid(count) as usize].clone()
    };
    let mut choose = |images: &[Sprite]| images[random.below(images.len())].clone();

    for x in (TILE_SIZE..right).step_by(TILE_SIZE as usize) {
        if open(x, -TILE_SIZE) {
            put(&choose(&kit.edge_h), (x, 0), (false, false));
            put(&rail(&kit.railing, x), (x, -TILE_SIZE), (false, false));
        }
        if open(x, height) {
            put(&choose(&kit.edge_h), (x, bottom), (false, true));
        }
    }
    for y in (TILE_SIZE..bottom).step_by(TILE_SIZE as usize) {
        if open(-TILE_SIZE, y) {
            put(&choose(&kit.edge_v), (0, y), (true, false));
        }
        if open(width, y) {
            put(&choose(&kit.edge_v), (right, y), (false, false));
        }
    }
    for (is_top, y) in [(true, 0), (false, bottom)] {
        for (is_left, x) in [(true, 0), (false, right)] {
            let side = open(if is_left { -TILE_SIZE } else { width }, y);
            let end = open(x, if is_top { -TILE_SIZE } else { height });
            let images = match (side, end) {
                (true, true) => &kit.corner,
                (true, false) => &kit.edge_v,
                (false, true) => &kit.edge_h,
                // The original stops working here. No map does this.
                (false, false) => continue,
            };
            let corner = choose(images);
            if is_top && end {
                let railing = match (side, is_left) {
                    (false, _) => &kit.railing,
                    (true, true) => &kit.left_railing,
                    (true, false) => &kit.right_railing,
                };
                put(&rail(railing, x), (x, -TILE_SIZE), (false, false));
            }
            put(&corner, (x, y), (is_left && side, !is_top));
        }
    }
    pieces
}

const RAYS: usize = 100;
const RAY_COLOR: [u8; 3] = [0xa3, 0xff, 0xff];
/// Black with 0.3 of `LightSkyBlue`.
const SKY_COLOR: [u8; 4] = [40, 61, 75, 255];
/// Rays wrap around in an area larger than the view.
const RAYS_WIDTH: f32 = 320.0;
const RAYS_HEIGHT: f32 = 580.0;
const RAYS_TOP: f32 = -200.0;
const RAY_ANGLE: f32 = -1.670_796_4;

/// The light that shines inside the platforms of Reflection's dream, the
/// original's `StarJumpController`. Make one when the dream starts, and drop it
/// when the scene at the top does.
#[derive(Clone)]
pub struct Sky {
    random: Random,
    rays: Vec<Ray>,
    camera: Point,
}

#[derive(Clone, Copy, Debug, Default)]
struct Ray {
    x: f32,
    y: f32,
    percent: f32,
    duration: f32,
    width: f32,
    length: f32,
}

impl Ray {
    fn new(random: &mut Random) -> Ray {
        let mut next = || (f64::from(random.next()) * (1.0 / f64::from(i32::MAX))) as f32;
        let (x, y) = (next() * RAYS_WIDTH, next() * RAYS_HEIGHT);
        let duration = 4.0 + next() * 8.0;
        Ray {
            x,
            y,
            percent: 0.0,
            duration,
            width: (8 + random.below(72)) as f32,
            length: (20 + random.below(180)) as f32,
        }
    }
}

impl Sky {
    /// Any `seed` will do.
    pub fn new(seed: i32) -> Sky {
        let mut random = Random::new(seed);
        let rays = (0..RAYS).map(|_| {
            let mut ray = Ray::new(&mut random);
            ray.percent = (f64::from(random.next()) * (1.0 / f64::from(i32::MAX))) as f32;
            ray
        });
        Sky {
            rays: rays.collect(),
            random,
            camera: Point { x: 0.0, y: 0.0 },
        }
    }

    /// Call once a tick, after the camera has moved. `camera` is the view's top
    /// left, with its fraction.
    pub fn update(&mut self, camera: Point) {
        self.camera = camera;
        for ray in &mut self.rays {
            if ray.percent >= 1.0 {
                *ray = Ray::new(&mut self.random);
            }
            ray.percent += DELTA / ray.duration;
            ray.y += 8.0 * DELTA;
        }
    }

    /// The whole view full of light, in rows from the top.
    pub fn paint(&self) -> Vec<[u8; 4]> {
        let mut pixels = vec![SKY_COLOR; WIDTH * HEIGHT];
        let along = vec2(
            f64::from(RAY_ANGLE).cos() as f32,
            f64::from(RAY_ANGLE).sin() as f32,
        );
        let across = vec2(-along.y, along.x);
        for ray in &self.rays {
            let wrap = |at: f32, size: f32| ((at % size) + size) % size;
            let x = wrap(ray.x - self.camera.x * 0.9, RAYS_WIDTH);
            let y = RAYS_TOP + wrap(ray.y - self.camera.y * 0.7, RAYS_HEIGHT);
            let at = vec2(x.trunc(), y.trunc());
            let light = cube_in_out(there_and_back(ray.percent));
            // Each product is cut to a whole byte, as the original's colours are.
            let faint = |byte: u8| ((f32::from(byte) * 0.25) as u8 as f32 * light) as u8;
            let [r, g, b] = RAY_COLOR.map(faint);
            let color = [r, g, b, faint(255)];
            let (side, end) = (across * ray.width, along * ray.length);
            let corners = [at + side + end, at - side, at + side, at - side - end];
            fill(&mut pixels, [corners[0], corners[1], corners[2]], color);
            fill(&mut pixels, [corners[1], corners[2], corners[3]], color);
        }
        pixels
    }
}

/// Fills the pixels whose middle a triangle covers.
fn fill(pixels: &mut [[u8; 4]], corners: [crate::player::Vec2; 3], color: [u8; 4]) {
    let top = corners.iter().map(|at| at.y).fold(f32::MAX, f32::min);
    let bottom = corners.iter().map(|at| at.y).fold(f32::MIN, f32::max);
    // The first pixel whose middle is at or past a place.
    let first = |at: f32, size: usize| (at - 0.5).ceil().clamp(0.0, size as f32) as usize;
    for row in first(top, HEIGHT)..first(bottom, HEIGHT) {
        let y = row as f32 + 0.5;
        let (mut left, mut right) = (f32::MAX, f32::MIN);
        for (from, to) in [(0, 1), (1, 2), (2, 0)] {
            let (from, to) = (corners[from], corners[to]);
            if (from.y <= y) != (to.y <= y) {
                let x = from.x + (to.x - from.x) * ((y - from.y) / (to.y - from.y));
                (left, right) = (left.min(x), right.max(x));
            }
        }
        let (left, right) = (first(left, WIDTH), first(right, WIDTH));
        for pixel in pixels[row * WIDTH..].iter_mut().take(right).skip(left) {
            for (under, over) in pixel.iter_mut().zip(color) {
                let keep = u32::from(*under) * u32::from(255 - color[3]);
                *under = over.saturating_add(((keep + 127) / 255) as u8);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Arithmetic
// ---------------------------------------------------------------------------

fn existing(world: &World, id: PlatformId) -> &Platform {
    world
        .platform(id)
        .expect("platforms last as long as their room")
}

fn set_collidable(world: &mut World, id: PlatformId, collidable: bool) {
    if let Some(platform) = world.platform_mut(id) {
        platform.collidable = collidable;
    }
}

fn to_player(rect: Rect) -> PlayerRect {
    PlayerRect::new(rect.x, rect.y, rect.width, rect.height)
}

fn to_solids(rect: PlayerRect) -> Rect {
    Rect::new(rect.x, rect.y, rect.width, rect.height)
}

// The original works these out in f64 and rounds the result, which decides on
// which tick a platform moves a pixel.

fn approach(value: f32, target: f32, step: f32) -> f32 {
    if value > target {
        (value - step).max(target)
    } else {
        (value + step).min(target)
    }
}

fn lerp(from: f32, to: f32, amount: f32) -> f32 {
    let (from, to) = (f64::from(from), f64::from(to));
    (from + (to - from) * f64::from(amount)) as f32
}

fn sine_in_out(at: f32) -> f32 {
    let cosine = (f64::from(PI) * f64::from(at)).cos() as f32;
    (-f64::from(cosine) / 2.0 + 0.5) as f32
}

/// Up from 0 to 1 and back down, as `at` goes from 0 to 1.
fn there_and_back(at: f32) -> f32 {
    if at <= 0.5 {
        at * 2.0
    } else {
        1.0 - (at - 0.5) * 2.0
    }
}

fn cube_in_out(at: f32) -> f32 {
    if at <= 0.5 {
        let double = at * 2.0;
        double * double * double / 2.0
    } else {
        let rest = 1.0 - (at * 2.0 - 1.0);
        (1.0 - rest * rest * rest) / 2.0 + 0.5
    }
}
