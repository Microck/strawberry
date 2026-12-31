//! Pixel collision: terrain, one-way platforms, moving solids and the actors
//! they carry, push and crush.
//!
//! Everything sits on whole pixels, with y pointing down. Movement in fractions
//! of a pixel builds up in a remainder until it rounds to a whole one. A [`Rect`]
//! covers `x..x + width` and `y..y + height`, so touching rects do not overlap.
//!
//! The caller owns its [`Actor`]s and lends them to [`World::move_platform`].
//! Code that only needs answers can use the [`World`] queries, which take plain
//! rects.
//!
//! When several platforms overlap a rect, terrain comes first and the rest
//! follow in the order they were added. Add them in the order the map lists
//! them to get the same answers as the original game.

use std::rc::Rc;

use crate::motion::Tour;

/// Side of a terrain tile in pixels.
pub const TILE_SIZE: i32 = 8;
/// The tile that is not solid.
pub const AIR: char = '0';
/// Default height of a one-way platform.
pub const ONE_WAY_HEIGHT: i32 = 5;

/// How far [`World::wall_at`] should look for each player move.
pub const CLIMB_REACH: i32 = 2;
pub const WALL_JUMP_REACH: i32 = 3;
/// Wall jump reach during an upward dash.
pub const SUPER_WALL_JUMP_REACH: i32 = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    X = 0,
    Y = 1,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, width: i32, height: i32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    pub const fn right(self) -> i32 {
        self.x + self.width
    }

    pub const fn bottom(self) -> i32 {
        self.y + self.height
    }

    #[must_use]
    pub const fn offset(self, x: i32, y: i32) -> Rect {
        Rect::new(self.x + x, self.y + y, self.width, self.height)
    }

    pub const fn overlaps(self, other: Rect) -> bool {
        self.x < other.right()
            && other.x < self.right()
            && self.y < other.bottom()
            && other.y < self.bottom()
    }

    const fn along(self, axis: Axis, amount: i32) -> Rect {
        match axis {
            Axis::X => self.offset(amount, 0),
            Axis::Y => self.offset(0, amount),
        }
    }

    /// The near and far edge on one axis.
    const fn span(self, axis: Axis) -> (i32, i32) {
        match axis {
            Axis::X => (self.x, self.right()),
            Axis::Y => (self.y, self.bottom()),
        }
    }

    /// The tiles this rect touches. Room sizes need not be whole tiles.
    const fn to_tiles(self) -> Rect {
        Rect::new(
            self.x / TILE_SIZE,
            self.y / TILE_SIZE,
            (self.width + TILE_SIZE - 1) / TILE_SIZE,
            (self.height + TILE_SIZE - 1) / TILE_SIZE,
        )
    }
}

/// One room's foreground terrain, as the map stores it.
#[derive(Clone, Copy, Debug)]
pub struct RoomTiles<'a> {
    /// World pixels.
    pub bounds: Rect,
    /// Tiles per row in `cells`. May be less than the room is wide.
    pub columns: usize,
    /// Row by row from the room's top left. Missing rows are air.
    pub cells: &'a [char],
}

/// The terrain of a whole map. Outside its area everything is air.
#[derive(Clone, Debug, Default)]
pub struct TileMap {
    /// World tiles.
    area: Rect,
    /// Shared by copies, as only [`TileMap::new`] changes it and a map can
    /// have millions.
    cells: Rc<[char]>,
}

impl TileMap {
    /// Joins the rooms and the solid `fillers` between them. Unlike rooms,
    /// fillers are in world tiles.
    ///
    /// Terrain at a room's edge continues up to 3 tiles into unused space, so
    /// an actor just outside the room still meets the wall it could see.
    pub fn new(rooms: &[RoomTiles], fillers: &[Rect]) -> TileMap {
        let mut map = TileMap::empty(map_area(rooms, fillers));
        // Tiles that edge terrain must not spread into.
        let mut used = TileMap::empty(map.area);

        for room in rooms {
            let area = room.bounds.to_tiles();
            // `max` because a room without terrain has no columns.
            for (row, cells) in (area.y..).zip(room.cells.chunks(room.columns.max(1))) {
                for (column, &tile) in (area.x..).zip(cells) {
                    map.set(column, row, tile);
                }
            }
            used.fill(area, '1');
        }

        for &filler in fillers {
            for x in filler.x..filler.right() {
                for y in filler.y..filler.bottom() {
                    // Take the tile type of whatever the filler touches.
                    let tile = [
                        (x, filler.y - 1),
                        (filler.x - 1, y),
                        (filler.right(), y),
                        (x, filler.bottom()),
                    ]
                    .into_iter()
                    .map(|(x, y)| map.tile(x, y))
                    .find(|tile| *tile != AIR)
                    .unwrap_or('1');
                    map.set(x, y, tile);
                }
            }
            used.fill(filler, '1');
        }

        let areas: Vec<Rect> = rooms.iter().map(|room| room.bounds.to_tiles()).collect();
        // Keep the space above and below a gap open. Otherwise a wall in the
        // next room could spread across the way out.
        for area in &areas {
            for x in area.x..area.right() {
                if map.tile(x, area.y) == AIR {
                    used.fill(Rect::new(x, area.y - 7, 1, 7), '1');
                }
                if map.tile(x, area.bottom() - 1) == AIR {
                    used.fill(Rect::new(x, area.bottom(), 1, 7), '1');
                }
            }
        }
        // Columns go first: the rows then carry their new tiles sideways, which
        // fills the corners.
        for area in &areas {
            for x in area.x..area.right() {
                map.spread(&used, (x, area.y), (0, -1));
                map.spread(&used, (x, area.bottom() - 1), (0, 1));
            }
            for y in area.y - 4..area.bottom() + 4 {
                map.spread(&used, (area.x, y), (-1, 0));
                map.spread(&used, (area.right() - 1, y), (1, 0));
            }
        }
        map
    }

    fn empty(area: Rect) -> TileMap {
        TileMap {
            area,
            cells: std::iter::repeat_n(AIR, (area.width * area.height) as usize).collect(),
        }
    }

    /// The tile at a position in world tiles.
    pub fn tile(&self, x: i32, y: i32) -> char {
        self.index(x, y).map_or(AIR, |index| self.cells[index])
    }

    /// Whether any solid tile overlaps a rect in world pixels.
    pub fn overlaps(&self, rect: Rect) -> bool {
        let columns = tiles_across(rect.x, rect.right(), self.area.x, self.area.right());
        tiles_across(rect.y, rect.bottom(), self.area.y, self.area.bottom())
            .any(|y| columns.clone().any(|x| self.tile(x, y) != AIR))
    }

    fn index(&self, x: i32, y: i32) -> Option<usize> {
        let area = self.area;
        ((area.x..area.right()).contains(&x) && (area.y..area.bottom()).contains(&y))
            .then(|| ((y - area.y) * area.width + (x - area.x)) as usize)
    }

    fn set(&mut self, x: i32, y: i32, tile: char) {
        if let Some(index) = self.index(x, y) {
            Rc::make_mut(&mut self.cells)[index] = tile;
        }
    }

    fn fill(&mut self, area: Rect, tile: char) {
        for y in area.y..area.bottom() {
            for x in area.x..area.right() {
                self.set(x, y, tile);
            }
        }
    }

    /// Copies one tile outwards, stopping at the first used one.
    fn spread(&mut self, used: &TileMap, from: (i32, i32), step: (i32, i32)) {
        let tile = self.tile(from.0, from.1);
        for distance in 1..=3 {
            let (x, y) = (from.0 + step.0 * distance, from.1 + step.1 * distance);
            if used.tile(x, y) != AIR {
                break;
            }
            self.set(x, y, tile);
        }
    }
}

/// The tiles between two pixels on one axis, kept inside the map.
fn tiles_across(from: i32, to: i32, first: i32, end: i32) -> std::ops::Range<i32> {
    from.div_euclid(TILE_SIZE).max(first)..((to - 1).div_euclid(TILE_SIZE) + 1).min(end)
}

/// The area the original game gives a map, in tiles: everything in it plus an
/// 8 tile margin. It compares filler tiles with room pixels as if they were the
/// same unit. That is kept, because it decides where terrain is cut off.
fn map_area(rooms: &[RoomTiles], fillers: &[Rect]) -> Rect {
    const MARGIN: i32 = 64;
    let all = || rooms.iter().map(|room| &room.bounds).chain(fillers);
    let (Some(left), Some(top), Some(right), Some(bottom)) = (
        all().map(|rect| rect.x).min(),
        all().map(|rect| rect.y).min(),
        all().map(|rect| rect.right()).max(),
        all().map(|rect| rect.bottom()).max(),
    ) else {
        return Rect::default();
    };
    Rect::new(
        left - MARGIN,
        top - MARGIN,
        right - left + 2 * MARGIN,
        bottom - top + 2 * MARGIN,
    )
    .to_tiles()
}

/// Names one platform for as long as it exists. Ids are never reused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PlatformId(u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlatformKind {
    /// Blocks from every side.
    Solid,
    /// Only stops actors that enter it from above.
    OneWay,
}

#[derive(Clone, Debug)]
pub struct Platform {
    pub id: PlatformId,
    pub kind: PlatformKind,
    pub rect: Rect,
    /// A second hitbox relative to the upper one. Both move as one platform.
    lower: Option<Rect>,
    /// Movement still owed, less than a pixel on each axis.
    pub remainder: [f32; 2],
    /// Pixels per second. Actors it moves inherit this.
    pub lift_speed: [f32; 2],
    /// When false, nothing touches it and it moves without carrying anyone.
    pub collidable: bool,
    /// `Platform.SurfaceSoundIndex`: the original's sound underfoot.
    pub surface_sound_index: i32,
    /// `Platform.SurfaceSoundPriority`: higher wins among overlapping platforms.
    pub surface_sound_priority: i32,
}

impl Platform {
    pub(crate) fn parts_at(&self, upper: Rect) -> impl Iterator<Item = Rect> + use<> {
        let lower = self.lower.map(|part| part.offset(upper.x, upper.y));
        std::iter::once(upper).chain(lower)
    }

    pub(crate) fn overlaps(&self, area: Rect) -> bool {
        self.parts_at(self.rect).any(|part| part.overlaps(area))
    }
}

/// What an actor or platform ran into.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    Terrain,
    Platform(PlatformId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit {
    pub surface: Surface,
    pub axis: Axis,
    /// Pixels covered before the hit. Negative means left or up.
    pub moved: i32,
    /// Where the whole movement would have ended.
    pub target: Rect,
}

/// An actor that a solid pushed into something. The actor stays where it got
/// stuck, still overlapping the solid. The caller decides what happens next,
/// usually with [`World::squeeze_out`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Crush {
    /// Index into the actors passed to the call.
    pub actor: usize,
    pub pusher: PlatformId,
    pub hit: Hit,
}

/// Terrain and platforms.
#[derive(Clone, Debug, Default)]
pub struct World {
    terrain: TileMap,
    /// Sorted by id, which is also the order they were added in.
    platforms: Vec<Platform>,
    next_id: u32,
}

impl World {
    pub fn new(terrain: TileMap) -> World {
        World {
            terrain,
            ..World::default()
        }
    }

    pub fn terrain(&self) -> &TileMap {
        &self.terrain
    }

    pub fn add_solid(&mut self, rect: Rect) -> PlatformId {
        self.add(PlatformKind::Solid, rect)
    }

    pub fn add_one_way(&mut self, x: i32, y: i32, width: i32) -> PlatformId {
        self.add(PlatformKind::OneWay, Rect::new(x, y, width, ONE_WAY_HEIGHT))
    }

    /// Both pieces share one identity. An actor already inside the upper piece
    /// can fall through the lower one without landing a second time.
    pub(crate) fn add_stepped_one_way(&mut self, upper: Rect, lower: Rect) -> PlatformId {
        let id = self.add(PlatformKind::OneWay, upper);
        self.platforms.last_mut().unwrap().lower = Some(lower.offset(-upper.x, -upper.y));
        id
    }

    fn add(&mut self, kind: PlatformKind, rect: Rect) -> PlatformId {
        let id = PlatformId(self.next_id);
        self.next_id += 1;
        self.platforms.push(Platform {
            id,
            kind,
            rect,
            lower: None,
            remainder: [0.0; 2],
            lift_speed: [0.0; 2],
            collidable: true,
            surface_sound_index: 8,
            surface_sound_priority: 0,
        });
        id
    }

    pub fn remove(&mut self, id: PlatformId) -> Option<Platform> {
        let index = self.index(id)?;
        Some(self.platforms.remove(index))
    }

    pub fn platforms(&self) -> &[Platform] {
        &self.platforms
    }

    /// Shows what moves: see [`crate::motion`].
    pub(crate) fn moves(&mut self, tour: &mut Tour) {
        for platform in &mut self.platforms {
            tour.with_id("platform", platform.id.0 as usize, &mut platform.rect);
        }
    }

    pub fn platform(&self, id: PlatformId) -> Option<&Platform> {
        self.index(id).map(|index| &self.platforms[index])
    }

    /// For switching a platform on or off, or placing it without moving anyone.
    pub fn platform_mut(&mut self, id: PlatformId) -> Option<&mut Platform> {
        self.index(id).map(|index| &mut self.platforms[index])
    }

    /// Sets the original `Platform.SurfaceSoundIndex` of a loaded platform.
    pub fn set_surface_sound(&mut self, id: PlatformId, index: i32) {
        if let Some(platform) = self.platform_mut(id) {
            platform.surface_sound_index = index;
        }
    }

    /// Sets the original `Platform.SurfaceSoundPriority` of a loaded platform.
    pub fn set_surface_sound_priority(&mut self, id: PlatformId, priority: i32) {
        if let Some(platform) = self.platform_mut(id) {
            platform.surface_sound_priority = priority;
        }
    }

    fn index(&self, id: PlatformId) -> Option<usize> {
        self.platforms
            .binary_search_by_key(&id, |platform| platform.id)
            .ok()
    }

    /// Like [`World::index`], for calls that make no sense without the platform.
    fn existing(&self, id: PlatformId) -> usize {
        self.index(id)
            .unwrap_or_else(|| panic!("{id:?} is not in this world"))
    }

    fn touching(&self, kind: PlatformKind, rect: Rect) -> impl Iterator<Item = &Platform> {
        self.platforms
            .iter()
            .filter(move |p| p.kind == kind && p.collidable && p.overlaps(rect))
    }

    /// Assist mode can disable several overlapping blocks at once.
    pub(crate) fn overlapping_solids_mut(&mut self, area: Rect) -> impl Iterator<Item = &mut Platform> {
        self.platforms.iter_mut().filter(move |platform| {
            platform.kind == PlatformKind::Solid && platform.collidable && platform.overlaps(area)
        })
    }

    /// The first solid overlapping a rect. For a single point, use a 1x1 rect.
    pub fn solid_at(&self, rect: Rect) -> Option<Surface> {
        self.solid_except(rect, None)
    }

    fn solid_except(&self, rect: Rect, skip: Option<PlatformId>) -> Option<Surface> {
        if self.terrain.overlaps(rect) {
            return Some(Surface::Terrain);
        }
        self.touching(PlatformKind::Solid, rect)
            .find(|platform| Some(platform.id) != skip)
            .map(|platform| Surface::Platform(platform.id))
    }

    /// Every one-way platform overlapping a rect, including those that would
    /// not stop it. The player rises through these and snaps on top of them.
    pub fn one_ways_at(&self, rect: Rect) -> impl Iterator<Item = &Platform> {
        self.touching(PlatformKind::OneWay, rect)
    }

    /// The first one-way platform that `to` overlaps and `from` does not.
    pub fn one_way_entered(&self, from: Rect, to: Rect) -> Option<Surface> {
        self.one_ways_at(to)
            .find(|platform| !platform.overlaps(from))
            .map(|platform| Surface::Platform(platform.id))
    }

    /// What holds up a rect if it drops by `distance`, normally 1.
    pub fn ground_below(&self, rect: Rect, distance: i32, one_ways: bool) -> Option<Surface> {
        let below = rect.offset(0, distance);
        self.solid_at(below).or_else(|| {
            one_ways
                .then(|| self.one_way_entered(rect, below))
                .flatten()
        })
    }

    /// The wall within `reach` pixels of a rect. `side` is -1 for left and 1
    /// for right. Nothing beside the edge of `room` counts as a wall, whatever
    /// the reach. To test a step up or down, offset the rect first.
    pub fn wall_at(&self, rect: Rect, side: i32, reach: i32, room: Rect) -> Option<Surface> {
        let near = rect.offset(side * CLIMB_REACH, 0);
        if near.x < room.x || near.right() >= room.right() {
            return None;
        }
        self.solid_at(rect.offset(side * reach, 0))
    }

    /// Moves a rect one pixel at a time until something stops it. One-way
    /// platforms only stop downward movement, and only if `one_ways` is set.
    pub fn slide(&self, rect: &mut Rect, axis: Axis, amount: i32, one_ways: bool) -> Option<Hit> {
        self.slide_except(rect, axis, amount, one_ways, None)
    }

    fn slide_except(
        &self,
        rect: &mut Rect,
        axis: Axis,
        amount: i32,
        one_ways: bool,
        skip: Option<PlatformId>,
    ) -> Option<Hit> {
        let target = rect.along(axis, amount);
        let one_ways = one_ways && axis == Axis::Y && amount > 0;
        for step in 0..amount.abs() {
            let next = rect.along(axis, amount.signum());
            let surface = self.solid_except(next, skip).or_else(|| {
                one_ways
                    .then(|| self.one_way_entered(*rect, next))
                    .flatten()
            });
            if let Some(surface) = surface {
                return Some(Hit {
                    surface,
                    axis,
                    moved: step * amount.signum(),
                    target,
                });
            }
            *rect = next;
        }
        None
    }

    /// Finds the nearest free spot for a crushed rect. It searches around where
    /// the rect got stuck, then around `target`, the end of the push. `None`
    /// means there is no way out. The original game allows 3 by 3 pixels, or 3
    /// by 5 for the player.
    pub fn squeeze_out(&self, stuck: Rect, target: Rect, reach: (i32, i32)) -> Option<Rect> {
        // The search order decides which way an actor pops out: small x first,
        // then small y, then right before left and down before up.
        let offsets = move || {
            (0..=reach.0).flat_map(move |x| {
                (0..=reach.1).flat_map(move |y| [(x, y), (x, -y), (-x, y), (-x, -y)])
            })
        };
        [stuck, target].into_iter().find_map(|from| {
            offsets()
                .filter(|offset| *offset != (0, 0))
                .map(|(x, y)| from.offset(x, y))
                .find(|spot| self.solid_at(*spot).is_none())
        })
    }

    /// Moves a platform through anything in its way, taking `actors` with it.
    ///
    /// Actors it runs into are pushed out in front. Actors riding it move by
    /// the same amount. Both inherit its lift speed. `lift_speed` is normally
    /// `amount` divided by the tick's length, or 0 when time stands still.
    ///
    /// To reach a position, pass its distance from `rect` plus `remainder`.
    ///
    /// # Panics
    /// If the platform was removed.
    #[must_use = "crushed actors are left inside the solid"]
    pub fn move_platform(
        &mut self,
        id: PlatformId,
        axis: Axis,
        amount: f32,
        lift_speed: f32,
        actors: &mut [&mut Actor],
    ) -> Vec<Crush> {
        match self.start_move(id, axis, amount, lift_speed) {
            0 => Vec::new(),
            pixels => self.move_platform_exact(id, axis, pixels, actors),
        }
    }

    /// Like [`World::move_platform`], but another solid stops the platform. So
    /// does a one-way platform it falls onto.
    ///
    /// # Panics
    /// If the platform was removed.
    #[must_use = "crushed actors are left inside the solid"]
    pub fn move_platform_until_blocked(
        &mut self,
        id: PlatformId,
        axis: Axis,
        amount: f32,
        lift_speed: f32,
        actors: &mut [&mut Actor],
    ) -> (Vec<Crush>, Option<Hit>) {
        let pixels = self.start_move(id, axis, amount, lift_speed);
        if pixels == 0 {
            return (Vec::new(), None);
        }
        let mut path = self.platforms[self.existing(id)].rect;
        let hit = self.slide_except(&mut path, axis, pixels, true, Some(id));
        let free = hit.map_or(pixels, |hit| hit.moved);
        // Even a move of 0 passes lift speed to the riders.
        (self.move_platform_exact(id, axis, free, actors), hit)
    }

    /// Sets the lift speed and returns the whole pixels to move now.
    fn start_move(&mut self, id: PlatformId, axis: Axis, amount: f32, lift_speed: f32) -> i32 {
        let index = self.existing(id);
        let platform = &mut self.platforms[index];
        platform.lift_speed[axis as usize] = lift_speed;
        take_pixels(&mut platform.remainder[axis as usize], amount)
    }

    /// [`World::move_platform`] in whole pixels, leaving the platform's
    /// remainder and lift speed alone.
    ///
    /// # Panics
    /// If the platform was removed.
    #[must_use = "crushed actors are left inside the solid"]
    pub fn move_platform_exact(
        &mut self,
        id: PlatformId,
        axis: Axis,
        amount: i32,
        actors: &mut [&mut Actor],
    ) -> Vec<Crush> {
        let index = self.existing(id);
        match self.platforms[index].kind {
            PlatformKind::Solid => self.move_solid(index, axis, amount, actors),
            PlatformKind::OneWay => {
                self.move_one_way(index, axis, amount, actors);
                Vec::new()
            }
        }
    }

    fn move_solid(
        &mut self,
        index: usize,
        axis: Axis,
        amount: i32,
        actors: &mut [&mut Actor],
    ) -> Vec<Crush> {
        let Platform {
            id,
            rect: from,
            lift_speed,
            collidable,
            ..
        } = self.platforms[index];
        // Decide who rides before anything moves.
        let riders: Vec<bool> = actors
            .iter()
            .map(|actor| actor.is_riding(self, id))
            .collect();

        // An actor running just ahead of a solid whose top is level with its
        // feet drops a pixel. The solid then pushes it along instead of sliding
        // under its feet.
        // A blocked platform moves by 0, which does the same to an actor standing
        // still. The original game does this too.
        if axis == Axis::X {
            let raised = from.offset(amount, -1);
            for (actor, _) in actors.iter_mut().zip(&riders).filter(|(_, rides)| !**rides) {
                let races = actor.running == Some(amount.signum()) && actor.collidable;
                if races && raised.overlaps(actor.rect) {
                    actor.move_by(self, Axis::Y, 1.0);
                }
            }
        }

        let to = from.along(axis, amount);
        self.platforms[index].rect = to;
        if !collidable {
            return Vec::new();
        }

        let mut crushes = Vec::new();
        // The solid must not block the actors it is moving.
        self.platforms[index].collidable = false;
        for (actor_index, (actor, rides)) in actors.iter_mut().zip(riders).enumerate() {
            if !actor.pushable {
                continue;
            }
            if !actor.naive && to.overlaps(actor.rect) {
                let (near, far) = actor.rect.span(axis);
                let push = if amount > 0 {
                    to.span(axis).1 - near
                } else {
                    to.span(axis).0 - far
                };
                if let Some(hit) = actor.move_exact(self, axis, push) {
                    crushes.push(Crush {
                        actor: actor_index,
                        pusher: id,
                        hit,
                    });
                }
            } else if rides {
                actor.carry(self, axis, amount);
            } else {
                continue;
            }
            actor.set_lift_speed(lift_speed);
        }
        self.platforms[index].collidable = true;
        crushes
    }

    fn move_one_way(&mut self, index: usize, axis: Axis, amount: i32, actors: &mut [&mut Actor]) {
        let Platform {
            id,
            rect: from,
            lift_speed,
            collidable,
            ..
        } = self.platforms[index];
        let to = from.along(axis, amount);
        // Unlike a solid, it moves after its riders. An uncollidable platform
        // has none, and must not scoop anyone up.
        for actor in actors.iter_mut().filter(|_| collidable) {
            let rides = actor.is_riding(self, id);
            // Rising into an actor's feet lifts it.
            let scoops = axis == Axis::Y
                && amount < 0
                && !actor.naive
                && actor.collidable
                && self.platforms[index].overlaps(actor.rect.offset(0, -amount))
                && !self.platforms[index].overlaps(actor.rect);
            if axis == Axis::X {
                // Sideways movement gives no lift speed. The original game
                // leaves it out too.
                if rides {
                    actor.carry(self, axis, amount);
                }
                continue;
            }
            self.platforms[index].collidable = false;
            if rides {
                actor.carry(self, axis, amount);
            } else if scoops {
                actor.move_exact(self, axis, to.y - actor.rect.bottom());
            }
            self.platforms[index].collidable = true;
            if rides || scoops {
                actor.set_lift_speed(lift_speed);
            }
        }
        self.platforms[index].rect = to;
    }
}

/// Adds to a remainder and takes out the whole pixels. Halves round to even, as
/// in the original game.
fn take_pixels(remainder: &mut f32, amount: f32) -> i32 {
    *remainder += amount;
    let whole = remainder.round_ties_even();
    *remainder -= whole;
    whole as i32
}

/// How an actor holds on to solids.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Grip {
    /// Stands on them.
    #[default]
    Feet,
    /// Clings to a wall on its left (-1) or right (1).
    Side(i32),
    /// Is inside them, like a player in a dream block.
    Inside,
    Nothing,
}

/// A body that platforms can carry, push and crush.
#[derive(Clone, Debug)]
pub struct Actor {
    pub rect: Rect,
    /// Movement still owed, less than a pixel on each axis.
    pub remainder: [f32; 2],
    pub grip: Grip,
    /// Whether it rides one-way platforms at all right now. The player does not
    /// while climbing or moving up.
    pub rides_one_ways: bool,
    /// Falls through one-way platforms.
    pub ignores_one_ways: bool,
    /// The sign of its horizontal speed, if it is steered the same way: -1, 1,
    /// or 0 when both are still. `None` if they differ. Only the player sets
    /// this, to be pushed along by a solid it runs ahead of.
    pub running: Option<i32>,
    /// Solids push and carry it only when this is set. One-way platforms do so
    /// regardless.
    pub pushable: bool,
    /// Solids push it either way. One-way platforms need this to lift it.
    pub collidable: bool,
    /// Moves through solids and is never pushed, only carried.
    pub naive: bool,
    /// Seconds for which it keeps the last lift speed after leaving a platform.
    pub lift_grace: f32,
    lift_now: [f32; 2],
    lift_last: [f32; 2],
    lift_timer: f32,
}

impl Actor {
    pub fn new(rect: Rect) -> Actor {
        Actor {
            rect,
            remainder: [0.0; 2],
            grip: Grip::Feet,
            rides_one_ways: true,
            ignores_one_ways: false,
            running: None,
            pushable: true,
            collidable: true,
            naive: false,
            lift_grace: 0.16,
            lift_now: [0.0; 2],
            lift_last: [0.0; 2],
            lift_timer: 0.0,
        }
    }

    /// Call once per tick, before the actor moves itself.
    pub fn tick(&mut self, delta_time: f32) {
        self.lift_now = [0.0; 2];
        if self.lift_timer > 0.0 {
            self.lift_timer -= delta_time;
            if self.lift_timer <= 0.0 {
                self.lift_last = [0.0; 2];
            }
        }
    }

    /// Speed inherited from platforms, in pixels per second.
    pub fn lift_speed(&self) -> [f32; 2] {
        if self.lift_now == [0.0; 2] {
            self.lift_last
        } else {
            self.lift_now
        }
    }

    pub fn set_lift_speed(&mut self, speed: [f32; 2]) {
        self.lift_now = speed;
        if speed != [0.0; 2] && self.lift_grace > 0.0 {
            self.lift_last = speed;
            self.lift_timer = self.lift_grace;
        }
    }

    pub fn reset_lift_speed(&mut self) {
        self.lift_now = [0.0; 2];
        self.lift_last = [0.0; 2];
        self.lift_timer = 0.0;
    }

    pub fn on_ground(&self, world: &World) -> bool {
        world
            .ground_below(self.rect, 1, !self.ignores_one_ways)
            .is_some()
    }

    /// Whether the platform would carry this actor. False if it was removed.
    pub fn is_riding(&self, world: &World, id: PlatformId) -> bool {
        let Some(platform) = world.platform(id).filter(|platform| platform.collidable) else {
            return false;
        };
        let reaches = |x, y| platform.overlaps(self.rect.offset(x, y));
        match platform.kind {
            PlatformKind::Solid => match self.grip {
                Grip::Feet => reaches(0, 1),
                Grip::Side(side) => reaches(side, 0),
                Grip::Inside => reaches(0, 0),
                Grip::Nothing => false,
            },
            PlatformKind::OneWay => {
                self.rides_one_ways && !self.ignores_one_ways && !reaches(0, 0) && reaches(0, 1)
            }
        }
    }

    /// Moves until something stops it. A hit drops the remainder on that axis.
    pub fn move_by(&mut self, world: &World, axis: Axis, amount: f32) -> Option<Hit> {
        let pixels = take_pixels(&mut self.remainder[axis as usize], amount);
        self.move_exact(world, axis, pixels)
    }

    /// [`Actor::move_by`] in whole pixels, leaving out the remainder.
    pub fn move_exact(&mut self, world: &World, axis: Axis, amount: i32) -> Option<Hit> {
        let hit = world.slide(&mut self.rect, axis, amount, !self.ignores_one_ways);
        if hit.is_some() {
            self.remainder[axis as usize] = 0.0;
        }
        hit
    }

    /// Moves through everything.
    pub fn move_naive(&mut self, amount: [f32; 2]) {
        let x = take_pixels(&mut self.remainder[0], amount[0]);
        let y = take_pixels(&mut self.remainder[1], amount[1]);
        self.rect = self.rect.offset(x, y);
    }

    /// Follows a platform it rides.
    fn carry(&mut self, world: &World, axis: Axis, amount: i32) {
        if self.naive {
            let mut both = [0.0; 2];
            both[axis as usize] = amount as f32;
            self.move_naive(both);
        } else {
            self.move_exact(world, axis, amount);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOM: Rect = Rect::new(0, 0, 320, 184);

    /// A one-room world with the given tiles, one string per row.
    fn world(rows: &[&str]) -> World {
        let columns = rows.iter().map(|row| row.len()).max().unwrap_or(0);
        let cells: Vec<char> = rows
            .iter()
            .flat_map(|row| row.chars().chain(std::iter::repeat(AIR)).take(columns))
            .collect();
        World::new(TileMap::new(
            &[RoomTiles {
                bounds: ROOM,
                columns,
                cells: &cells,
            }],
            &[],
        ))
    }

    /// The standing player's box, placed by its feet.
    fn player(x: i32, feet: i32) -> Actor {
        Actor::new(Rect::new(x, feet - 11, 8, 11))
    }

    #[test]
    fn terrain_blocks_on_tile_edges() {
        let world = world(&["000", "010"]);
        let tile = Rect::new(8, 8, 8, 8);
        for (rect, solid) in [
            (tile, true),
            (tile.offset(-8, 0), false),
            (tile.offset(-7, -7), true),
            (tile.offset(8, 0), false),
            (tile.offset(0, 8), false),
            (Rect::new(15, 15, 1, 1), true),
            (Rect::new(16, 15, 1, 1), false),
            (Rect::new(-500, 9, 1000, 1), true),
            (Rect::new(-500, -500, 8, 8), false),
        ] {
            assert_eq!(world.solid_at(rect).is_some(), solid, "{rect:?}");
        }
    }

    #[test]
    fn edge_terrain_spreads_into_unused_space_only() {
        let left = Rect::new(0, 0, 16, 16);
        let rooms = [
            RoomTiles {
                bounds: left,
                columns: 2,
                cells: &['a', AIR, 'b', AIR],
            },
            // Touches the first room, so neither spreads into the other.
            RoomTiles {
                bounds: left.offset(16, 0),
                columns: 0,
                cells: &[],
            },
        ];
        let map = TileMap::new(&rooms, &[Rect::new(-1, 1, 1, 1)]);
        let picture: Vec<String> = (-4..6)
            .map(|y| (-5..5).map(|x| map.tile(x, y)).collect())
            .collect();
        assert_eq!(
            picture,
            [
                "0000000000",
                "00aaaa0000",
                "00aaaa0000",
                "00aaaa0000",
                "00aaaa0000",
                // The filler took its tile from the room on its right, and
                // stops the row beside it from spreading.
                "0000bb0000",
                "00bbbb0000",
                "00bbbb0000",
                "00bbbb0000",
                "0000000000",
            ]
        );
    }

    #[test]
    fn remainders_round_halves_to_even() {
        let world = World::default();
        let mut actor = player(0, 0);
        let mut path = Vec::new();
        for _ in 0..4 {
            actor.move_by(&world, Axis::X, 0.5);
            path.push((actor.rect.x, actor.remainder[0]));
        }
        assert_eq!(path, [(0, 0.5), (1, 0.0), (1, 0.5), (2, 0.0)]);
    }

    #[test]
    fn a_hit_stops_movement_and_drops_the_remainder() {
        let world = world(&["", "", "00001"]);
        let mut actor = player(10, 24);
        actor.remainder = [0.25, 0.25];
        let hit = actor.move_by(&world, Axis::X, 30.0).unwrap();
        assert_eq!((hit.surface, hit.moved), (Surface::Terrain, 14));
        assert_eq!(hit.target.x, 40);
        assert_eq!((actor.rect.right(), actor.remainder), (32, [0.0, 0.25]));
    }

    #[test]
    fn one_way_platforms_only_stop_falls_from_above() {
        let mut world = World::default();
        let shelf = Surface::Platform(world.add_one_way(0, 100, 24));
        let mut actor = player(8, 120);
        assert_eq!(actor.move_exact(&world, Axis::Y, -18), None);
        // Overlapping it is not standing on it.
        assert!(!actor.on_ground(&world));
        assert_eq!(world.one_ways_at(actor.rect).count(), 1);
        actor.move_exact(&world, Axis::Y, -10);
        let hit = actor.move_exact(&world, Axis::Y, 50).unwrap();
        assert_eq!((hit.surface, hit.moved), (shelf, 8));
        assert!(actor.on_ground(&world));
        actor.ignores_one_ways = true;
        assert!(!actor.on_ground(&world));
        assert_eq!(actor.move_exact(&world, Axis::Y, 50), None);
    }

    #[test]
    fn walls_count_up_to_their_reach_and_not_at_the_room_edge() {
        let world = world(&["", "00001"]);
        let wall = |gap, reach| {
            let rect = Rect::new(32 - 8 - gap, 8, 8, 8);
            world.wall_at(rect, 1, reach, ROOM).is_some()
        };
        assert!(wall(1, CLIMB_REACH) && !wall(2, CLIMB_REACH));
        assert!(wall(2, WALL_JUMP_REACH) && !wall(3, WALL_JUMP_REACH));
        assert!(wall(4, SUPER_WALL_JUMP_REACH) && !wall(5, SUPER_WALL_JUMP_REACH));
        // The same wall, seen from a room that ends at it.
        let narrow = Rect::new(0, 0, 32, 184);
        let rect = Rect::new(24, 8, 8, 8);
        assert_eq!(world.wall_at(rect, 1, CLIMB_REACH, narrow), None);
    }

    #[test]
    fn solids_carry_riders_and_leave_others() {
        let mut world = World::default();
        let lift = world.add_solid(Rect::new(0, 100, 24, 8));
        let mut standing = player(8, 100);
        let mut climbing = player(24, 106);
        climbing.grip = Grip::Side(-1);
        let mut beside = player(24, 106);
        let speed = [0.0, -120.0];
        let mut actors = [&mut standing, &mut climbing, &mut beside];
        let crushes = world.move_platform(lift, Axis::Y, -2.0, speed[1], &mut actors);
        assert_eq!(crushes, []);
        assert_eq!(standing.rect.bottom(), 98);
        assert_eq!(climbing.rect.bottom(), 104);
        assert_eq!(beside.rect.bottom(), 106);
        assert_eq!(standing.lift_speed(), speed);
        assert_eq!(beside.lift_speed(), [0.0; 2]);

        // The lift speed outlives the ride by 0.16 seconds.
        for _ in 0..9 {
            standing.tick(1.0 / 60.0);
        }
        assert_eq!(standing.lift_speed(), speed);
        standing.tick(1.0 / 60.0);
        assert_eq!(standing.lift_speed(), [0.0; 2]);
    }

    #[test]
    fn a_wall_holds_back_a_rider() {
        let mut world = world(&["", "0001"]);
        let lift = world.add_solid(Rect::new(0, 19, 24, 8));
        let mut rider = player(12, 19);
        assert_eq!(
            world.move_platform(lift, Axis::X, 9.0, 0.0, &mut [&mut rider]),
            []
        );
        assert_eq!(rider.rect.right(), 24);
    }

    #[test]
    fn solids_push_to_their_front_edge() {
        let mut world = World::default();
        let block = world.add_solid(Rect::new(0, 0, 16, 16));
        let mut actor = player(18, 14);
        let mut held = player(18, 14);
        held.pushable = false;
        let mut push = |world: &mut World, amount| {
            assert_eq!(
                world.move_platform_exact(block, Axis::X, amount, &mut [&mut actor, &mut held]),
                []
            );
            actor.rect.x
        };
        assert_eq!(push(&mut world, 5), 21);
        world.platform_mut(block).unwrap().rect.x = 30;
        assert_eq!(push(&mut world, -5), 25 - 8);
        assert_eq!(held.rect.x, 18);
    }

    #[test]
    fn a_crushed_actor_is_reported_and_can_squeeze_out() {
        // A ceiling press over a floor with a hole at x = 16..32.
        let mut world = world(&["", "", "", "", "110011"]);
        let press = world.add_solid(Rect::new(0, 0, 16, 16));
        let mut actor = player(0, 32);
        let crushes = world.move_platform_exact(press, Axis::Y, 6, &mut [&mut actor]);
        let [crush] = crushes[..] else {
            panic!("expected one crush, got {crushes:?}")
        };
        assert_eq!((crush.actor, crush.pusher), (0, press));
        assert_eq!(crush.hit.surface, Surface::Terrain);
        assert_eq!((crush.hit.moved, crush.hit.target.y), (0, 22));
        assert_eq!(actor.rect.y, 21);
        // Standing, there is no way out. Ducking there is room.
        let escape = |rect| world.squeeze_out(rect, crush.hit.target, (3, 5));
        assert_eq!(escape(actor.rect), None);
        assert_eq!(world.solid_at(Rect::new(0, 26, 8, 6)), None);
        // Three pixels from the press's side, the actor slips past it.
        assert_eq!(
            escape(actor.rect.offset(13, 0)),
            Some(actor.rect.offset(16, 0))
        );
    }

    #[test]
    fn a_solid_pushes_along_whoever_runs_ahead_of_it() {
        // Its top is level with the actor's feet, one pixel behind them.
        for (running, end) in [
            (None, (25, 100)),
            (Some(-1), (25, 100)),
            (Some(1), (26, 101)),
        ] {
            let mut world = World::default();
            let block = world.add_solid(Rect::new(0, 100, 24, 8));
            let mut actor = player(25, 100);
            actor.running = running;
            assert_eq!(
                world.move_platform_exact(block, Axis::X, 2, &mut [&mut actor]),
                []
            );
            assert_eq!(
                (actor.rect.x, actor.rect.bottom()),
                end,
                "running {running:?}"
            );
        }
    }

    #[test]
    fn one_way_platforms_lift_and_scoop_but_never_crush() {
        let mut world = world(&["1111"]);
        let shelf = world.add_one_way(0, 30, 32);
        let mut riding = player(0, 30);
        let mut hovering = player(10, 28);
        let mut inside = player(20, 32);
        let mut actors = [&mut riding, &mut hovering, &mut inside];
        assert_eq!(
            world.move_platform(shelf, Axis::Y, -4.0, -240.0, &mut actors),
            []
        );
        assert_eq!(riding.rect.bottom(), 26);
        assert_eq!(hovering.rect.bottom(), 26);
        assert_eq!(inside.rect.bottom(), 32);
        // The ceiling stops the riders and the shelf passes through them.
        assert_eq!(
            world.move_platform(shelf, Axis::Y, -10.0, 0.0, &mut [&mut riding]),
            []
        );
        assert_eq!(riding.rect.y, 8);
        assert_eq!(world.platform(shelf).unwrap().rect.y, 16);
    }

    #[test]
    fn a_falling_block_lands_with_its_rider() {
        let mut world = world(&["", "", "", "", "1111"]);
        let block = world.add_solid(Rect::new(0, 11, 16, 16));
        let mut rider = player(4, 11);
        let (crushes, hit) =
            world.move_platform_until_blocked(block, Axis::Y, 9.0, 540.0, &mut [&mut rider]);
        assert_eq!(crushes, []);
        let hit = hit.unwrap();
        assert_eq!((hit.surface, hit.moved), (Surface::Terrain, 5));
        assert_eq!(world.platform(block).unwrap().rect.bottom(), 32);
        assert_eq!(rider.rect.bottom(), 16);
    }

    #[test]
    fn uncollidable_platforms_touch_nobody() {
        let mut world = World::default();
        let block = world.add_solid(Rect::new(0, 100, 24, 8));
        world.platform_mut(block).unwrap().collidable = false;
        let mut actor = player(8, 100);
        assert_eq!(
            world.move_platform(block, Axis::Y, -5.0, 0.0, &mut [&mut actor]),
            []
        );
        assert_eq!(actor.rect.bottom(), 100);
        assert_eq!(world.platform(block).unwrap().rect.y, 95);
        assert!(!actor.on_ground(&world));
        assert!(world.remove(block).is_some() && world.platform(block).is_none());
    }
}
