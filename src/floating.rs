//! Farewell's floating blocks, `floatySpaceBlock` in the maps.
//!
//! Blocks with the same tiles that touch, or that a one-way platform joins,
//! make one group. A group bobs, sinks under the player and gives way to dashes
//! as one, and has one piece of art.
//!
//! When a room loads:
//!
//! 1. add every other platform to the [`World`], one-way platforms included;
//! 2. call [`Floating::load`];
//! 3. call `Entities::load`, which fixes springs and spikes to the blocks;
//! 4. call [`Floating::settle`]. Blocks do not start where the map has them, so
//!    before step 3 this would leave springs hanging in the air.
//!
//! Each unfrozen tick, once the player, the springs and the holdables are done:
//!
//! 1. for each spring that threw something, call [`Floating::spring_bounced`];
//! 2. call [`Floating::update`]. It moves the player and the holdables itself,
//!    so nothing else may carry them along with these platforms.
//!
//! `player::World::dashed_into` must forward to [`Floating::dashed_into`].

use std::f32::consts::{PI, TAU};

use crate::entities::Direction;
use crate::holdables::{Holdable, Holdables, Scene};
use crate::maps::{self, Entity, Map, Room, TILE_SIZE};
use crate::player::{
    DELTA, DashCollision, Player, PlayerInput, Rect as PlayerRect, Solid, SolidId, State, Vec2,
    World as PlayerWorld, vec2,
};
use crate::runtime::Frame;
use crate::solids::{Axis, Platform, PlatformId, PlatformKind, Rect, World};
use crate::runtime::Random;
use crate::terrain::{Terrain, Tile, TileArt};

/// Every map entity name that [`Floating::load`] understands.
pub const HANDLED: [&str; 1] = ["floatySpaceBlock"];
/// The game's drawing depth. Higher is further back; ground is at -10000.
pub const DEPTH: i32 = -9000;

const BOB_HEIGHT: f32 = 4.0;
const SINK_DEPTH: f32 = 12.0;
/// How long a group goes on sinking after the player leaves it.
const SINK_TIME: f32 = 0.3;
const SPRING_SINK_TIME: f32 = 0.5;
const NUDGE_DISTANCE: f32 = 8.0;
/// How much of a nudge fades each second.
const NUDGE_FADE: f32 = 1.5;
/// A dash does nothing while more than this is left of the last nudge.
const NUDGE_BLOCKS_DASH: f32 = 0.2;

/// Who may ride the blocks.
pub struct Riders<'a> {
    /// `None` while there is no player. A dead one counts as none.
    pub player: Option<&'a mut Player>,
    pub input: &'a PlayerInput,
    /// Theo and the jellyfish.
    pub things: Option<(&'a mut Holdables, Scene<'a>)>,
}

/// The floating blocks of one room.
#[derive(Clone, Debug, Default)]
pub struct Floating {
    groups: Vec<Group>,
}

/// Blocks and one-way platforms that move as one.
#[derive(Clone, Debug)]
pub struct Group {
    /// The tileset ID of its blocks.
    pub tile: char,
    /// The entity ID of its first block.
    id: i32,
    /// In the order they were found, which is the order they move in. The first
    /// is the block that leads the group.
    members: Vec<Member>,
    /// Goes round every 2 pi seconds.
    bob: f32,
    /// From 0 to 1, before easing.
    sunk: f32,
    sink_timer: f32,
    /// What is left of the last nudge, from 1 to 0.
    nudge: f32,
    nudge_direction: Vec2,
}

#[derive(Clone, Copy, Debug)]
struct Member {
    platform: PlatformId,
    kind: PlatformKind,
    /// Where the map puts it.
    home: Rect,
}

/// A block that has yet to find its group.
struct Loose {
    member: Member,
    tile: char,
    id: i32,
    bob: f32,
}

impl Floating {
    /// Adds a room's blocks to `world` and groups them.
    ///
    /// `present` says whether the room has an entity at all. Leave out those in
    /// the session's `do_not_load`, and `lightning` without `perLevel` once the
    /// session has the flag `disable_lightning`. This matters for every entity,
    /// not just for blocks. See [`random_draws`].
    pub fn load(room: &Room, world: &mut World, present: impl Fn(&Entity) -> bool) -> Floating {
        let seed = room.name.encode_utf16().map(i32::from).sum();
        let mut random = Random::new(seed);
        let mut blocks = Vec::new();
        for entity in room.entities.iter().filter(|entity| present(entity)) {
            if !HANDLED.contains(&entity.name.as_str()) {
                for _ in 0..random_draws(entity) {
                    random.next();
                }
                continue;
            }
            let home = Rect::new(
                room.bounds.x + entity.position.x as i32,
                room.bounds.y + entity.position.y as i32,
                entity.width,
                entity.height,
            );
            let still = entity.attributes.bool("disableSpawnOffset") == Some(true);
            let tiles = entity.attributes.text("tiletype");
            blocks.push(Loose {
                member: Member {
                    platform: world.add_solid(home),
                    kind: PlatformKind::Solid,
                    home,
                },
                tile: tiles.and_then(|id| id.chars().next()).unwrap_or('3'),
                id: entity.id,
                bob: if still {
                    0.0
                } else {
                    random_angle(&mut random)
                },
            });
        }
        let groups = group(blocks, world);
        for group in &groups {
            let index = crate::gameplay::footsteps::tile_sound_index(group.tile);
            for member in &group.members {
                if member.kind == PlatformKind::Solid {
                    world.set_surface_sound(member.platform, index);
                }
            }
        }
        Floating { groups }
    }

    /// Moves every block from its place in the map to where its group floats.
    pub fn settle(&mut self, world: &mut World, riders: &mut Riders) {
        for group in &self.groups {
            group.move_to_target(world, riders);
        }
    }

    pub fn update(&mut self, world: &mut World, riders: &mut Riders) {
        for group in &mut self.groups {
            group.set_lift_speed(world, |_| true);
            group.update(world, riders);
            // The original's one-way platforms keep theirs until the next tick.
            group.set_lift_speed(world, |member| member.kind == PlatformKind::Solid);
        }
    }

    /// Tells the blocks that a spring fixed to `platform` threw something,
    /// whether that was the player or a holdable. `direction` is the way it
    /// throws, and the group gives way the other way.
    ///
    /// Returns whether the group reacts. As in the original, it only does so
    /// for springs on the block that leads it. Any other platform is fine to
    /// pass, and does nothing.
    pub fn spring_bounced(&mut self, platform: PlatformId, direction: Direction) -> bool {
        let mut groups = self.groups.iter_mut();
        let Some(group) = groups.find(|group| group.members[0].platform == platform) else {
            return false;
        };
        match direction {
            Direction::Up => group.sink_timer = SPRING_SINK_TIME,
            Direction::Left => group.start_nudge(vec2(1.0, 0.0)),
            Direction::Right => group.start_nudge(vec2(-1.0, 0.0)),
            // The game has no springs on ceilings.
            Direction::Down => return false,
        }
        true
    }

    /// For `player::World::dashed_into`. The whole group moves off in the
    /// direction of the dash, whichever of its blocks or one-way platforms the
    /// player hits. Returns `None` for platforms of other modules.
    pub fn dashed_into(
        &mut self,
        platform: PlatformId,
        direction: (i32, i32),
    ) -> Option<DashCollision> {
        let group = self.groups.iter_mut().find(|group| group.has(platform))?;
        if group.nudge <= NUDGE_BLOCKS_DASH {
            group.start_nudge(vec2(direction.0 as f32, direction.1 as f32));
        }
        // The original's `NormalOverride`.
        Some(DashCollision::StopRed)
    }

    pub fn groups(&self) -> &[Group] {
        &self.groups
    }

    /// The group that a platform is in, for its footstep sounds.
    pub fn group_of(&self, platform: PlatformId) -> Option<&Group> {
        self.groups.iter().find(|group| group.has(platform))
    }

    /// Picks the art of each group, in the order of [`Floating::groups`]. Call
    /// it once per room; `room` is the one given to [`Floating::load`].
    ///
    /// Which of several equal variants a tile shows can differ from the game,
    /// where the room's other entities draw on the same random sequence.
    pub fn art(&self, room: &Room, art: &TileArt) -> Result<Vec<GroupArt>, String> {
        // `Terrain` tiles whole maps, so each group gets a map to itself.
        let mut map = Map {
            package: String::new(),
            rooms: vec![Room {
                entities: Vec::new(),
                triggers: Vec::new(),
                ..room.clone()
            }],
            fillers: Vec::new(),
            foregrounds: Vec::new(),
            backgrounds: Vec::new(),
            background_color: None,
        };
        let alone = &mut map.rooms[0];
        clear(&mut alone.background);
        clear(&mut alone.foreground_tiles);
        clear(&mut alone.background_tiles);
        self.groups.iter().map(|it| it.art(&mut map, art)).collect()
    }

    /// Draws every group. `art` comes from [`Floating::art`], and `camera` is
    /// the view's top left in world pixels. One-way platforms are not drawn.
    pub fn draw(
        &self,
        world: &World,
        tile_art: &TileArt,
        art: &[GroupArt],
        camera: (i32, i32),
        frame: &mut Frame,
    ) {
        for (group, art) in self.groups.iter().zip(art) {
            // The art follows the leader, even where rounding or a crush would
            // put another block a pixel off.
            let leader = group.members[0];
            let now = existing(world, leader.platform).rect;
            let moved = (now.x - leader.home.x, now.y - leader.home.y);
            art.draw(tile_art, (camera.0 - moved.0, camera.1 - moved.1), frame);
        }
    }
}

impl Group {
    /// Its blocks and one-way platforms. The first leads the group.
    pub fn platforms(&self) -> impl Iterator<Item = PlatformId> + '_ {
        self.members.iter().map(|member| member.platform)
    }

    fn has(&self, platform: PlatformId) -> bool {
        self.platforms().any(|id| id == platform)
    }

    fn start_nudge(&mut self, direction: Vec2) {
        self.nudge = 1.0;
        self.nudge_direction = direction;
    }

    fn set_lift_speed(&self, world: &mut World, stops: impl Fn(&Member) -> bool) {
        for member in self.members.iter().filter(|member| stops(member)) {
            existing_mut(world, member.platform).lift_speed = [0.0; 2];
        }
    }

    fn update(&mut self, world: &mut World, riders: &mut Riders) {
        let ridden = self
            .platforms()
            .any(|id| riders.player_rides(existing(world, id)));
        if ridden {
            self.sink_timer = SINK_TIME;
        } else if self.sink_timer > 0.0 {
            self.sink_timer -= DELTA;
        }
        let depth = if self.sink_timer > 0.0 { 1.0 } else { 0.0 };
        self.sunk = approach(self.sunk, depth, DELTA);
        self.bob += DELTA;
        self.nudge = approach(self.nudge, 0.0, DELTA * NUDGE_FADE);
        self.move_to_target(world, riders);
    }

    /// Moves what someone rides first, as the original does. It can matter to a
    /// rider who touches two members at once.
    fn move_to_target(&self, world: &mut World, riders: &mut Riders) {
        let bob = f64::from(self.bob).sin() as f32 * BOB_HEIGHT;
        let push = there_and_back(self.nudge * self.nudge);
        let nudge = self.nudge_direction * push * NUDGE_DISTANCE;
        for ridden_turn in [true, false] {
            for member in &self.members {
                // The first turn can change who rides what, so ask again.
                if riders.ride(existing(world, member.platform)) != ridden_turn {
                    continue;
                }
                let (x, y) = (member.home.x as f32, member.home.y as f32);
                let y = lerp(y, y + SINK_DEPTH, sine_in_out(self.sunk)) + bob;
                riders.move_to(world, member.platform, Axis::Y, y + nudge.y);
                riders.move_to(world, member.platform, Axis::X, x + nudge.x);
            }
        }
    }

    fn art(&self, map: &mut Map, art: &TileArt) -> Result<GroupArt, String> {
        // Tiles are picked in squares of 50, counted from 8 tiles before the
        // room. This margin puts the group's corner at the corner of a square,
        // and also keeps the room's edge away from the group.
        const MARGIN: i32 = 42;
        let blocks = || {
            let blocks = self.members.iter();
            let blocks = blocks.filter(|member| member.kind == PlatformKind::Solid);
            blocks.map(|member| member.home)
        };
        let tiles = |pixels: i32| pixels / TILE_SIZE;
        let left = tiles(blocks().map(|it| it.x).min().unwrap_or(0));
        let top = tiles(blocks().map(|it| it.y).min().unwrap_or(0));
        let right = tiles(blocks().map(Rect::right).max().unwrap_or(0));
        let bottom = tiles(blocks().map(Rect::bottom).max().unwrap_or(0));
        let (width, height) = (right - left + 2 * MARGIN, bottom - top + 2 * MARGIN);

        // Equal groups would all look the same if they had the same seed, which
        // comes from the number in the map's name.
        map.package = self.id.unsigned_abs().to_string();
        let room = &mut map.rooms[0];
        room.bounds = maps::Rect {
            x: 0,
            y: 0,
            width: width * TILE_SIZE,
            height: height * TILE_SIZE,
        };
        room.solids.width = width as usize;
        room.solids.height = height as usize;
        room.solids.cells = vec![maps::AIR; (width * height) as usize];
        for block in blocks() {
            for y in 0..tiles(block.height) {
                for x in 0..tiles(block.width) {
                    let x = tiles(block.x) - left + MARGIN + x;
                    let y = tiles(block.y) - top + MARGIN + y;
                    room.solids.cells[(y * width + x) as usize] = self.tile;
                }
            }
        }
        let terrain = Terrain::new(map, art)?;
        let mut tiles = Vec::new();
        for y in 0..bottom - top {
            for x in 0..right - left {
                if let Some(tile) = terrain.foreground.tile(MARGIN + x, MARGIN + y) {
                    tiles.push(((left + x, top + y), tile));
                }
            }
        }
        Ok(GroupArt { tiles })
    }
}

/// The tiles of one group.
#[derive(Clone, Debug)]
pub struct GroupArt {
    /// With their places in the map, in world tiles.
    tiles: Vec<((i32, i32), Tile)>,
}

impl GroupArt {
    /// Each tile and its place in the map, in world tiles.
    pub fn tiles(&self) -> &[((i32, i32), Tile)] {
        &self.tiles
    }

    fn draw(&self, art: &TileArt, camera: (i32, i32), frame: &mut Frame) {
        for ((x, y), tile) in &self.tiles {
            let (left, top) = (x * TILE_SIZE - camera.0, y * TILE_SIZE - camera.1);
            let image = &art.sheets[usize::from(tile.sheet)].image;
            let pixels = image.rgba.as_chunks::<4>().0;
            for y in 0..TILE_SIZE {
                let row = (i32::from(tile.y) * TILE_SIZE + y) as usize * image.width as usize;
                for x in 0..TILE_SIZE {
                    let pixel = pixels[row + (i32::from(tile.x) * TILE_SIZE + x) as usize];
                    frame.blend(left + x, top + y, pixel);
                }
            }
        }
    }
}

impl Riders<'_> {
    fn player_rides(&self, platform: &Platform) -> bool {
        let area = to_player(platform.rect);
        self.player.as_ref().is_some_and(|player| {
            player.state() != State::Dead
                && match platform.kind {
                    PlatformKind::Solid => player.is_riding_solid(area),
                    PlatformKind::OneWay => player.is_riding_jump_through(area),
                }
        })
    }

    /// Whether anyone at all rides a platform.
    fn ride(&self, platform: &Platform) -> bool {
        let things = self.things.iter().flat_map(|(things, _)| things.things());
        self.player_rides(platform) || things.into_iter().any(|thing| thing_rides(thing, platform))
    }

    /// Moves a platform along one axis, and everyone on it or in its way.
    fn move_to(&mut self, world: &mut World, id: PlatformId, axis: Axis, target: f32) {
        let platform = existing(world, id);
        let (from, kind) = (platform.rect, platform.kind);
        let at = match axis {
            Axis::X => from.x,
            Axis::Y => from.y,
        };
        let amount = target - (at as f32 + platform.remainder[axis as usize]);
        // The world's own actors are not used here, so nobody is crushed.
        let _ = world.move_platform(id, axis, amount, amount / DELTA, &mut []);
        let platform = existing(world, id);
        let to = platform.rect;
        let lift = vec2(platform.lift_speed[0], platform.lift_speed[1]);
        if to == from {
            return;
        }
        if let Some(player) = &mut self.player {
            existing_mut(world, id).collidable = false;
            let (was, pixels) = (to_player(from), (to.x - from.x, to.y - from.y));
            let solids = &mut Solids(world);
            match kind {
                PlatformKind::Solid => player.solid_moved(solids, self.input, was, pixels, lift),
                PlatformKind::OneWay => player.jump_through_moved(solids, was, pixels, lift),
            }
            existing_mut(world, id).collidable = true;
        }
        if let Some((things, scene)) = &mut self.things {
            things.platform_moved(world, *scene, id, from, to, lift);
        }
    }
}

/// Whether a platform would carry a thing, by the rule that
/// [`Holdables::platform_moved`] uses.
fn thing_rides(thing: &Holdable, platform: &Platform) -> bool {
    let (position, rect) = (thing.position(), platform.rect);
    // A thing is 8 wide and 10 high, with its position at the middle of its foot.
    let overlaps = |bottom: f32| {
        position.x - 4.0 < rect.right() as f32
            && position.x + 4.0 > rect.x as f32
            && bottom - 10.0 < rect.bottom() as f32
            && bottom > rect.y as f32
    };
    let below = overlaps(position.y + 1.0);
    match platform.kind {
        PlatformKind::Solid => below && !(thing.is_heavy() && thing.speed.y != 0.0),
        PlatformKind::OneWay => below && !overlaps(position.y),
    }
}

/// What the player can collide with while a block moves them.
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

/// Sorts blocks into groups. The first block without one starts the next.
fn group(blocks: Vec<Loose>, world: &World) -> Vec<Group> {
    let mut taken = vec![false; blocks.len()];
    let mut groups = Vec::new();
    for (index, block) in blocks.iter().enumerate() {
        if !taken[index] {
            let mut members = Vec::new();
            add_block(index, &blocks, world, &mut taken, &mut members);
            groups.push(Group {
                tile: block.tile,
                id: block.id,
                members,
                bob: block.bob,
                sunk: 0.0,
                sink_timer: 0.0,
                nudge: 0.0,
                nudge_direction: Vec2::ZERO,
            });
        }
    }
    groups
}

/// Adds a block, the one-way platforms that touch it, the blocks beside those,
/// and then the blocks that touch it, each with all of its own.
fn add_block(
    index: usize,
    blocks: &[Loose],
    world: &World,
    taken: &mut [bool],
    members: &mut Vec<Member>,
) {
    let block = &blocks[index];
    taken[index] = true;
    members.push(block.member);
    // Corners do not count as touching.
    let home = block.member.home;
    let wide = Rect::new(home.x - 1, home.y, home.width + 2, home.height);
    let tall = Rect::new(home.x, home.y - 1, home.width, home.height + 2);
    for one_way in [wide, tall]
        .iter()
        .flat_map(|area| world.one_ways_at(*area))
    {
        if members.iter().any(|member| member.platform == one_way.id) {
            continue;
        }
        members.push(Member {
            platform: one_way.id,
            kind: PlatformKind::OneWay,
            home: one_way.rect,
        });
        let area = one_way.rect;
        let beside = Rect::new(area.x - 1, area.y, area.width + 2, area.height);
        add_neighbours(&[beside], block.tile, blocks, world, taken, members);
    }
    add_neighbours(&[wide, tall], block.tile, blocks, world, taken, members);
}

fn add_neighbours(
    areas: &[Rect],
    tile: char,
    blocks: &[Loose],
    world: &World,
    taken: &mut [bool],
    members: &mut Vec<Member>,
) {
    for (index, block) in blocks.iter().enumerate() {
        let touches = areas.iter().any(|area| area.overlaps(block.member.home));
        if !taken[index] && block.tile == tile && touches {
            add_block(index, blocks, world, taken, members);
        }
    }
}

/// How many random numbers the original uses up when it makes an entity.
///
/// It makes a room's entities in map order, on one random sequence that starts
/// from the room's name. Where a block starts to bob is one of those numbers, so
/// it depends on everything before the block. This covers every entity in the
/// rooms of the game that have floating blocks. Those not listed use none.
fn random_draws(entity: &Entity) -> i32 {
    let (width, height) = (entity.width, entity.height);
    match entity.name.as_str() {
        "eyebomb" | "fallingBlock" | "infiniteStar" | "lightbeam" | "lightning" | "refill"
        | "rotateSpinner" | "trackSpinner" => 1,
        "dreamBlock" | "spinner" => 2,
        "floatingDebris" | "moonCreature" => 3,
        // A position for each particle.
        "seekerBarrier" => 2 * ((width * height + 15) / 16),
        // A column for each tile that is not at the left or right, a row for
        // each that is not at the top or bottom, for the hot and the cold look.
        "bounceBlock" => {
            let (columns, rows) = (width / TILE_SIZE, height / TILE_SIZE);
            2 * ((columns - 2).max(0) * rows + (rows - 2).max(0) * columns)
        }
        _ => 0,
    }
}

fn random_angle(random: &mut Random) -> f32 {
    (f64::from(random.next()) * (1.0 / f64::from(i32::MAX))) as f32 * TAU
}

fn existing(world: &World, id: PlatformId) -> &Platform {
    world
        .platform(id)
        .expect("blocks last as long as their room")
}

fn existing_mut(world: &mut World, id: PlatformId) -> &mut Platform {
    world
        .platform_mut(id)
        .expect("blocks last as long as their room")
}

fn clear<T>(tiles: &mut maps::TileGrid<T>) {
    (tiles.width, tiles.height) = (0, 0);
    tiles.cells.clear();
}

fn to_player(rect: Rect) -> PlayerRect {
    PlayerRect::new(rect.x, rect.y, rect.width, rect.height)
}

fn to_solids(rect: PlayerRect) -> Rect {
    Rect::new(rect.x, rect.y, rect.width, rect.height)
}

// The original works these out in f64 and rounds the result, which decides on
// which tick a block moves a pixel.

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
        (1.0 - (f64::from(at) - 0.5) * 2.0) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Blocks of tileset `m`, unless given as `n`, and one-way platforms.
    fn floating(blocks: &[(Rect, char)], one_ways: &[(i32, i32, i32)]) -> (World, Floating) {
        let mut world = World::default();
        for (x, y, width) in one_ways {
            world.add_one_way(*x, *y, *width);
        }
        let blocks = blocks.iter().map(|(home, tile)| Loose {
            member: Member {
                platform: world.add_solid(*home),
                kind: PlatformKind::Solid,
                home: *home,
            },
            tile: *tile,
            id: 0,
            bob: 0.0,
        });
        let blocks = blocks.collect();
        let groups = group(blocks, &world);
        (world, Floating { groups })
    }

    fn update(floating: &mut Floating, world: &mut World) {
        let input = &PlayerInput::default();
        let mut riders = Riders {
            player: None,
            input,
            things: None,
        };
        floating.update(world, &mut riders);
    }

    #[test]
    fn one_way_platforms_join_blocks_but_corners_and_other_tiles_do_not() {
        let block = |x, y| Rect::new(x, y, 16, 16);
        let blocks = [
            (block(0, 0), 'm'),
            (block(48, 0), 'm'),  // Across the one-way platform.
            (block(64, 16), 'm'), // Only shares a corner with the last.
            (block(0, 16), 'n'),
            (block(48, 16), 'm'), // Touches the last two of its tile.
        ];
        let (world, floating) = floating(&blocks, &[(16, 0, 32)]);
        let ids: Vec<PlatformId> = world.platforms().iter().map(|it| it.id).collect();
        let groups: Vec<Vec<PlatformId>> = (floating.groups().iter())
            .map(|group| group.platforms().collect())
            .collect();
        // `ids[0]` is the one-way platform, and the blocks follow.
        let joined = vec![ids[1], ids[0], ids[2], ids[5], ids[3]];
        assert_eq!(groups, [joined, vec![ids[4]]]);
    }

    #[test]
    fn only_springs_on_the_leading_block_move_the_group() {
        let blocks = [
            (Rect::new(0, 0, 16, 16), 'm'),
            (Rect::new(16, 0, 16, 16), 'm'),
        ];
        let (mut world, mut floating) = floating(&blocks, &[]);
        let ids: Vec<PlatformId> = floating.groups()[0].platforms().collect();
        assert!(!floating.spring_bounced(ids[1], Direction::Right));
        assert!(floating.spring_bounced(ids[0], Direction::Right));
        for _ in 0..12 {
            update(&mut floating, &mut world);
        }
        // Halfway through, a nudge has gone the furthest, and away from what
        // the spring threw.
        assert!(world.platforms()[1].rect.x < 16 - 6);
    }

    #[test]
    fn a_dash_waits_for_the_last_nudge_to_fade() {
        let (mut world, mut floating) = floating(&[(Rect::new(0, 0, 16, 16), 'm')], &[]);
        let id = world.platforms()[0].id;
        let direction = |floating: &Floating| floating.groups[0].nudge_direction;
        let stop = Some(DashCollision::StopRed);
        assert_eq!(floating.dashed_into(id, (0, 1)), stop);
        update(&mut floating, &mut world);
        assert_eq!(floating.dashed_into(id, (1, 0)), stop);
        assert_eq!(direction(&floating), vec2(0.0, 1.0));
        for _ in 0..40 {
            update(&mut floating, &mut world);
        }
        assert_eq!(floating.dashed_into(id, (1, 0)), stop);
        assert_eq!(direction(&floating), vec2(1.0, 0.0));
    }
}
