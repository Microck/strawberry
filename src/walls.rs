//! Walls that are not what they seem: those that vanish once the player is
//! behind them (`fakeWall`), that close behind the player (`exitBlock`, and
//! `conditionBlock` if its condition is met), that only cover something up
//! (`coverupWall`), and that a quake breaks (`crumbleWallOnRumble`).
//!
//! [`Walls`] owns one room's. The solid ones live in the shared
//! [`solids::World`], so call [`Walls::load`] with the room's other platforms,
//! before whatever can be fixed to one. Their tiles come from
//! [`Terrain::room_blocks`], by way of [`Walls::has`] and [`Walls::dress`].
//!
//! Each tick, unless the game is frozen:
//!
//! 1. call [`Walls::before_player`];
//! 2. move the player and everything else, and run the triggers. Pass their
//!    `Action::Quake` on to [`Walls::start_quake`];
//! 3. call [`Walls::update`].
//!
//! While a transition runs, call [`Walls::update_transition`] alone, and
//! [`Walls::arrive`] as it ends. Call [`Walls::take_effects`] after loading and
//! after each step.
//!
//! [`solids::World`]: crate::solids::World
//! [`Terrain::room_blocks`]: crate::terrain::Terrain::room_blocks

use crate::maps::{self, Decal, Entity, Room, TILE_SIZE};
use crate::player::{DELTA, Player, State, Vec2, vec2};
use crate::runtime::{Frame, HEIGHT, WIDTH};
use crate::save::{EntityId, Session};
use crate::solids::{PlatformId, Rect, World};
use crate::runtime::Random;
use crate::terrain::{Block, BlockTiles, TileArt};

/// Every map entity name that [`Walls::load`] understands.
pub const HANDLED: [&str; 5] = [
    "fakeWall",
    "exitBlock",
    "conditionBlock",
    "coverupWall",
    "crumbleWallOnRumble",
];

const REVEAL_SOUND: &str = "event:/game/general/secret_revealed";
const CLOSE_SOUND: &str = "event:/game/general/passage_closed_behind";
const QUAKE_SOUND: &str = "event:/new_content/game/10_farewell/quake_onset";
const BREAK_SOUND: &str = "event:/new_content/game/10_farewell/quake_rockbreak";

/// How long after its breaker box a quake starts, in seconds. Quakes that a
/// trigger or a scene sets off start at once.
pub const BREAKER_DELAY: f32 = 1.2;
/// Seconds from one breaking wall to the next.
const BREAK_INTERVAL: f32 = 0.05;

/// The game keeps triggers and entities apart by adding this to a trigger's ID.
const TRIGGER_ID_BASE: i32 = 10_000_000;

/// Something for the caller to do. All positions are in world pixels.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    Sound {
        event: &'static str,
        position: Vec2,
    },
    /// Add this to the session's `do_not_load`: it never comes back.
    DoNotLoad(EntityId),
    /// A piece of the tileset `tile` flies from `at` away from `from`.
    Debris {
        at: (i32, i32),
        tile: char,
        from: Vec2,
    },
}

#[derive(Clone, Debug, PartialEq)]
enum Kind {
    /// Set `is_found` and it fades away.
    Fake {
        is_found: bool,
    },
    Exit(PlatformId),
    Cover,
    Crumble {
        platform: PlatformId,
        tile: char,
        /// Whether it stays broken when the room is loaded again.
        is_permanent: bool,
    },
}

#[derive(Clone)]
struct Wall {
    kind: Kind,
    id: EntityId,
    /// Index into [`Room::entities`].
    entity: usize,
    area: Rect,
    /// From 0 to 1.
    alpha: f32,
    /// Neither there nor drawn. It keeps its place in the list, because quakes
    /// take their time over broken walls too, and its platform, because spinners
    /// stay where a wall held them.
    is_gone: bool,
    /// Broken in this tick. The game still draws it once more.
    lingers: bool,
    /// Drawing depth and tiles. `None` until [`Walls::dress`].
    art: Option<(i32, BlockTiles)>,
    /// How visible it was when a transition began that fades it.
    fades_from: Option<f32>,
}

impl Wall {
    fn center(&self) -> Vec2 {
        center(self.area)
    }

    fn holds(&self, player: Option<Rect>) -> bool {
        player.is_some_and(|player| self.area.overlaps(player))
    }

    /// Whether it fades with a transition, if it reaches into the other room.
    fn can_fade(&self) -> bool {
        matches!(self.kind, Kind::Fake { .. } | Kind::Exit(_))
    }
}

/// A `rumbleTrigger`'s reach: world x from the first to the second, both
/// included.
type Reach = (f32, f32);

fn reaches(reach: &Reach, x: f32) -> bool {
    (reach.0..=reach.1).contains(&x)
}

/// Cracks in the scenery that nobody sees before the quake that makes them.
#[derive(Clone, Default)]
struct Cracks {
    /// The room's name.
    room: String,
    waiting: Vec<Reach>,
    shown: Vec<Reach>,
}

impl Cracks {
    fn hide(&self, x: f32) -> bool {
        let any = |list: &[Reach]| list.iter().any(|reach| reaches(reach, x));
        any(&self.waiting) && !any(&self.shown)
    }
}

/// What a quake does next, once its wait is over.
#[derive(Clone)]
enum Step {
    /// Wait for this long.
    Delay(f32),
    Onset,
    /// Break the wall with this index into its list.
    Break(usize),
}

#[derive(Clone)]
struct Quake {
    position: Vec2,
    reach: Reach,
    step: Step,
    /// Seconds left before `step`.
    wait: f32,
    /// How much the picture sways, from 0 to 1.
    strength: f32,
    /// Indices of the walls it breaks, in that order.
    walls: Vec<usize>,
}

/// The walls of a room that the player leaves. The game draws them until the
/// player has arrived in the next.
#[derive(Clone)]
pub struct Leaving {
    bounds: Rect,
    walls: Vec<Wall>,
    cracks: Cracks,
}

/// The walls of one room, and the quakes in it.
#[derive(Clone)]
pub struct Walls {
    bounds: Rect,
    walls: Vec<Wall>,
    quakes: Vec<Quake>,
    cracks: Cracks,
    leaving: Option<Leaving>,
    /// Whether the player updates before the triggers do, as they do in every
    /// room that they walk into.
    player_leads: bool,
    /// Decides the order in which walls break and nothing else. It does not
    /// follow the original's random numbers.
    random: Random,
    effects: Vec<Effect>,
}

impl Default for Walls {
    /// Those of a room that has none.
    fn default() -> Walls {
        Walls {
            bounds: Rect::default(),
            walls: Vec::new(),
            quakes: Vec::new(),
            cracks: Cracks::default(),
            leaving: None,
            player_leads: false,
            random: Random::new(0),
            effects: Vec::new(),
        }
    }
}

impl Walls {
    /// Loads `room` and adds its solid walls to `world`. `player` is the hitbox
    /// of whoever comes in, where they are now. `from` is what
    /// [`Walls::leave`] gave if they walk in from another room.
    ///
    /// Fails if a `conditionBlock` asks for something unknown.
    pub fn load(
        room: &Room,
        session: &Session,
        world: &mut World,
        player: Option<Rect>,
        from: Option<Leaving>,
    ) -> Result<Walls, String> {
        let mut walls = Walls {
            bounds: rect(room.bounds),
            player_leads: from.is_some(),
            random: Random::new(room.name.encode_utf16().map(i32::from).sum()),
            leaving: from,
            ..Walls::default()
        };
        for (index, entity) in room.entities.iter().enumerate() {
            let id = EntityId::new(&room.name, entity.id);
            if session.do_not_load.contains(&id) {
                continue;
            }
            let area = Rect::new(
                room.bounds.x + entity.position.x as i32,
                room.bounds.y + entity.position.y as i32,
                entity.width,
                entity.height,
            );
            let flag = |key: &str| entity.attributes.bool(key) == Some(true);
            let mut is_gone = false;
            let kind = match entity.name.as_str() {
                "fakeWall" => Kind::Fake { is_found: false },
                "coverupWall" => Kind::Cover,
                "exitBlock" => {
                    let id = world.add_solid(area);
                    let tile = letter(entity, "tileType").unwrap_or('3');
                    world.set_surface_sound(
                        id,
                        crate::gameplay::footsteps::tile_sound_index(tile),
                    );
                    Kind::Exit(id)
                }
                "conditionBlock" => {
                    let is_met = condition_met(entity, session)
                        .map_err(|e| format!("room {}: {e}", room.name))?;
                    if !is_met {
                        continue;
                    }
                    let id = world.add_solid(area);
                    let tile = letter(entity, "tileType").unwrap_or('3');
                    world.set_surface_sound(
                        id,
                        crate::gameplay::footsteps::tile_sound_index(tile),
                    );
                    Kind::Exit(id)
                }
                "crumbleWallOnRumble" => {
                    is_gone = player.is_some_and(|player| area.overlaps(player));
                    let tile = letter(entity, "tiletype").unwrap_or('m');
                    let platform = world.add_solid(area);
                    world.set_surface_sound(
                        platform,
                        crate::gameplay::footsteps::tile_sound_index(tile),
                    );
                    Kind::Crumble {
                        platform,
                        tile,
                        is_permanent: flag("persistent"),
                    }
                }
                _ => continue,
            };
            let mut wall = Wall {
                kind,
                id,
                entity: index,
                area,
                alpha: 1.0,
                is_gone,
                lingers: false,
                art: None,
                fades_from: None,
            };
            let is_inside = wall.holds(player);
            match &mut wall.kind {
                Kind::Fake { is_found } if is_inside => {
                    *is_found = true;
                    wall.alpha = 0.0;
                    if flag("playTransitionReveal") {
                        walls.effects.push(Effect::Sound {
                            event: REVEAL_SOUND,
                            position: center(area),
                        });
                    }
                    walls.effects.push(Effect::DoNotLoad(wall.id.clone()));
                }
                Kind::Exit(platform) if is_inside => {
                    switch_off(world, *platform);
                    wall.alpha = 0.0;
                }
                _ => {}
            }
            walls.walls.push(wall);
        }
        walls.load_cracks(room, session);
        for wall in &walls.walls {
            if let (true, Kind::Crumble { platform, .. }) = (wall.is_gone, &wall.kind) {
                switch_off(world, *platform);
            }
        }
        walls.begin_transition(player);
        Ok(walls)
    }

    /// Finds the cracks that wait for a quake, and takes away the walls that a
    /// quake broke for good.
    fn load_cracks(&mut self, room: &Room, session: &Session) {
        self.cracks.room.clone_from(&room.name);
        for trigger in quake_triggers(room) {
            let reach = reach(room, trigger);
            let is_over = trigger.attributes.bool("persistent") == Some(true)
                && session.flag(&format!("{}:{}", room.name, trigger.id + TRIGGER_ID_BASE));
            if is_over {
                for wall in &mut self.walls {
                    let is_crumble = matches!(wall.kind, Kind::Crumble { .. });
                    wall.is_gone |= is_crumble && reaches(&reach, wall.area.x as f32);
                }
            } else {
                self.cracks.waiting.push(reach);
            }
        }
    }

    /// Readies the walls that both rooms share a place for to fade over.
    fn begin_transition(&mut self, player: Option<Rect>) {
        let Some(leaving) = &mut self.leaving else {
            return;
        };
        for wall in &mut leaving.walls {
            if wall.can_fade() && wall.area.overlaps(self.bounds) {
                wall.fades_from = Some(wall.alpha);
            }
        }
        for wall in &mut self.walls {
            if wall.can_fade() && wall.area.overlaps(leaving.bounds) && !wall.holds(player) {
                wall.fades_from = Some(0.0);
                wall.alpha = 0.0;
            }
        }
    }

    /// Whether this entity's tiles belong in the room. False for a
    /// `conditionBlock` whose condition is not met, and true for everything
    /// that this module does not know.
    pub fn has(&self, entity: &Entity) -> bool {
        entity.name != "conditionBlock" || self.walls.iter().any(|wall| wall.id.id == entity.id)
    }

    /// Takes the tiles of these walls and gives back the other blocks.
    #[must_use]
    pub fn dress(&mut self, room: &Room, blocks: Vec<Block>) -> Vec<Block> {
        let mut others = Vec::new();
        for block in blocks {
            if !HANDLED.contains(&room.entities[block.entity].name.as_str()) {
                others.push(block);
                continue;
            }
            let mut walls = self.walls.iter_mut();
            if let Some(wall) = walls.find(|wall| wall.entity == block.entity) {
                wall.art = Some((block.depth, block.tiles));
            }
        }
        others
    }

    /// Leaves the room, for [`Walls::load`] of the next. The caller removes the
    /// platforms.
    pub fn leave(self) -> Leaving {
        Leaving {
            bounds: self.bounds,
            walls: self.walls,
            cracks: self.cracks,
        }
    }

    /// What there is to do since the last call.
    #[must_use]
    pub fn take_effects(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.effects)
    }

    // The tick

    pub fn before_player(&mut self, world: &mut World) {
        for wall in &mut self.walls {
            wall.lingers = false;
        }
        if !self.player_leads {
            self.update_quakes(world);
        }
    }

    /// Starts a quake that shakes the picture, shows its cracks and breaks the
    /// `crumbleWallOnRumble` walls whose left edge is from `left` to `right`.
    /// `delay` is 0 or [`BREAKER_DELAY`]. Call it between
    /// [`Walls::before_player`] and [`Walls::update`].
    pub fn start_quake(&mut self, position: Vec2, left: f32, right: f32, delay: f32) {
        let reach = (left, right);
        let mut walls: Vec<usize> = (0..self.walls.len())
            .filter(|&index| {
                let wall = &self.walls[index];
                matches!(wall.kind, Kind::Crumble { .. }) && reaches(&reach, wall.area.x as f32)
            })
            .collect();
        for last in (1..walls.len()).rev() {
            walls.swap(last, self.random.below(last + 1));
        }
        self.quakes.push(Quake {
            position,
            reach,
            step: Step::Delay(delay),
            wait: 0.0,
            strength: 0.0,
            walls,
        });
    }

    fn update_quakes(&mut self, world: &mut World) {
        for index in 0..self.quakes.len() {
            self.update_quake(index, world);
            let quake = &mut self.quakes[index];
            quake.strength = (quake.strength - DELTA * 0.7).max(0.0);
        }
    }

    fn update_quake(&mut self, index: usize, world: &mut World) {
        let quake = &mut self.quakes[index];
        if quake.wait > 0.0 {
            quake.wait -= DELTA;
            return;
        }
        let next = match quake.step {
            Step::Delay(delay) => {
                quake.wait = delay;
                quake.step = Step::Onset;
                return;
            }
            Step::Onset => {
                quake.strength = 1.0;
                self.effects.push(Effect::Sound {
                    event: QUAKE_SOUND,
                    position: quake.position,
                });
                self.cracks.shown.push(quake.reach);
                0
            }
            Step::Break(next) => next,
        };
        if let Some(&wall) = quake.walls.get(next) {
            quake.wait = BREAK_INTERVAL;
            quake.step = Step::Break(next + 1);
            self.smash(wall, world);
        } else {
            // Nothing is left to break, and a later look finds the same.
            quake.step = Step::Break(next);
        }
    }

    fn smash(&mut self, index: usize, world: &mut World) {
        let wall = &mut self.walls[index];
        let Kind::Crumble {
            platform,
            tile,
            is_permanent,
        } = wall.kind
        else {
            unreachable!("quakes list only these");
        };
        if wall.is_gone {
            return;
        }
        wall.is_gone = true;
        wall.lingers = true;
        switch_off(world, platform);
        let area = wall.area;
        self.effects.push(Effect::Sound {
            event: BREAK_SOUND,
            position: vec2(area.x as f32, area.y as f32),
        });
        let from = vec2(area.x as f32 + area.width as f32 / 2.0, area.y as f32);
        for x in (area.x..area.right()).step_by(TILE_SIZE as usize) {
            for y in (area.y..area.bottom()).step_by(TILE_SIZE as usize) {
                let cell = Rect::new(x, y, TILE_SIZE, TILE_SIZE);
                if world.solid_at(cell).is_none() {
                    let at = (x + TILE_SIZE / 2, y + TILE_SIZE / 2);
                    self.effects.push(Effect::Debris { at, tile, from });
                }
            }
        }
        if is_permanent {
            self.effects.push(Effect::DoNotLoad(wall.id.clone()));
        }
    }

    /// Runs what comes after the player and everything else. `player` is
    /// `None` once they are dead.
    pub fn update(&mut self, world: &mut World, player: Option<&Player>) {
        if self.player_leads {
            self.update_quakes(world);
        }
        let hitbox = player.map(|player| {
            let hitbox = player.hitbox();
            Rect::new(hitbox.x, hitbox.y, hitbox.width, hitbox.height)
        });
        let is_dreaming = player.is_some_and(|player| player.state() == State::DreamDash);
        for wall in &mut self.walls {
            let is_inside = wall.holds(hitbox);
            let middle = wall.center();
            match &mut wall.kind {
                Kind::Fake { is_found: true } => {
                    wall.alpha = (wall.alpha - 2.0 * DELTA).max(0.0);
                    wall.is_gone = wall.alpha <= 0.0;
                }
                Kind::Fake { is_found } => {
                    if is_inside && !is_dreaming {
                        *is_found = true;
                        self.effects.push(Effect::DoNotLoad(wall.id.clone()));
                        self.effects.push(Effect::Sound {
                            event: REVEAL_SOUND,
                            position: middle,
                        });
                    }
                }
                Kind::Exit(platform) => {
                    let platform = world
                        .platform_mut(*platform)
                        .expect("exits stay as long as their room");
                    if platform.collidable {
                        wall.alpha = (wall.alpha + DELTA).min(1.0);
                    } else if !is_inside {
                        platform.collidable = true;
                        self.effects.push(Effect::Sound {
                            event: CLOSE_SOUND,
                            position: middle,
                        });
                    }
                }
                Kind::Cover | Kind::Crumble { .. } => {}
            }
        }
    }

    /// Runs a tick in which the player comes into this room, `progress` being
    /// how far the view has moved, from 0 to 1. Nothing closes or shows itself
    /// meanwhile.
    pub fn update_transition(&mut self, progress: f32) {
        for wall in &mut self.walls {
            if wall.fades_from.is_some() {
                wall.alpha = progress;
            }
        }
        let leaving = self.leaving.iter_mut().flat_map(|it| &mut it.walls);
        for wall in leaving {
            wall.lingers = false;
            if let Some(from) = wall.fades_from {
                wall.alpha = from * (1.0 - progress);
            }
        }
    }

    /// Ends the transition. The walls of the old room go.
    pub fn arrive(&mut self) {
        self.leaving = None;
    }

    // For drawing. `view` is the top left of the frame in the world.

    /// Where fake walls are, until they have faded away. Talk prompts and
    /// Badeline's orbs behind one do not show, and water there does not waver.
    pub fn fakes(&self) -> impl Iterator<Item = Rect> {
        self.walls
            .iter()
            .filter(|wall| matches!(wall.kind, Kind::Fake { .. }) && !wall.is_gone)
            .map(|wall| wall.area)
    }

    /// Whether this decal of `room` is a crack that is not there yet.
    pub fn hides_decal(&self, room: &Room, decal: &Decal) -> bool {
        if !decal.texture.contains("crack") {
            return false;
        }
        let x = room.bounds.x as f32 + decal.position.x;
        let leaving = self.leaving.as_ref().map(|leaving| &leaving.cracks);
        match leaving.filter(|cracks| cracks.room == room.name) {
            _ if self.cracks.room == room.name => self.cracks.hide(x),
            // The new room's triggers hide whatever they reach, in both rooms.
            Some(cracks) => cracks.hide(x) || self.cracks.hide(x),
            // No quake has been in a room that is merely in view.
            None => quake_triggers(room).any(|trigger| reaches(&reach(room, trigger), x)),
        }
    }

    /// Draws the walls, which are at depths from -10501 to -13000: after the
    /// ground and the decals in front of it. `shake` is how far the view shakes
    /// in this tick, which `view` includes.
    pub fn draw(&self, frame: &mut Frame, art: &TileArt, view: (i32, i32), shake: Vec2) {
        let leaving = self.leaving.iter().flat_map(|it| &it.walls);
        let mut seen: Vec<(&Wall, i32, &BlockTiles)> = leaving
            .chain(&self.walls)
            .filter(|wall| !wall.is_gone || wall.lingers)
            .filter_map(|wall| wall.art.as_ref().map(|(depth, it)| (wall, *depth, it)))
            .collect();
        seen.sort_by_key(|(_, depth, _)| -depth);
        for (wall, _, tiles) in seen {
            let at = (wall.area.x, wall.area.y);
            for (x, y) in self.shaken_copies(wall, view, shake) {
                tiles.draw(art, (at.0 + x, at.1 + y), wall.alpha, view, frame);
            }
            tiles.draw(art, at, wall.alpha, view, frame);
        }
    }

    /// Where to draw a wall once more, as an offset, so that a shake does not
    /// bare the gap past the room's edge.
    fn shaken_copies(
        &self,
        wall: &Wall,
        view: (i32, i32),
        shake: Vec2,
    ) -> impl Iterator<Item = (i32, i32)> + use<> {
        let is_shaken = match wall.kind {
            Kind::Fake { .. } => true,
            Kind::Exit(_) => wall.alpha >= 1.0,
            Kind::Cover | Kind::Crumble { .. } => false,
        };
        let (area, room) = (wall.area, self.bounds);
        let (right, bottom) = (view.0 + WIDTH as i32, view.1 + HEIGHT as i32);
        [
            (
                shake.x < 0.0 && view.0 <= room.x && area.x <= room.x,
                (-3, 0),
            ),
            (
                shake.x > 0.0 && right >= room.right() && area.right() >= room.right(),
                (3, 0),
            ),
            (
                shake.y < 0.0 && view.1 <= room.y && area.y <= room.y,
                (0, -3),
            ),
            (
                shake.y > 0.0 && bottom >= room.bottom() && area.bottom() >= room.bottom(),
                (0, 3),
            ),
        ]
        .into_iter()
        .filter(move |(applies, _)| is_shaken && *applies)
        .map(|(_, offset)| offset)
    }

    /// Makes the picture sway in a quake, as the `Displace` shader does. Call it
    /// once the room is drawn, before the weather in front and the interface,
    /// but not if the player has turned screen shake off. `seconds` is how long
    /// the level has run.
    pub fn distort(&self, frame: &mut Frame, view: (i32, i32), seconds: f32) {
        // The last one covers up the others.
        let Some(quake) = self.quakes.iter().rfind(|quake| quake.strength > 0.0) else {
            return;
        };
        let still = frame.pixels.clone();
        let fakes: Vec<Rect> = self.fakes().collect();
        for x in 0..WIDTH as i32 {
            let column = (view.0 + x).div_euclid(TILE_SIZE);
            let wave = (seconds * 60.0 + column as f32 * 0.4).sin();
            // The shift goes through a texture, as one of 256 levels.
            let level = ((0.5 + wave * 0.06 * quake.strength) * 255.0).floor() / 255.0;
            let shift = (level * 2.0 - 1.0) * 0.078 * HEIGHT as f32;
            for y in 0..HEIGHT as i32 {
                let pixel = Rect::new(view.0 + x, view.1 + y, 1, 1);
                if fakes.iter().any(|fake| fake.overlaps(pixel)) {
                    continue;
                }
                let from = (y as f32 + 0.5 + shift).floor();
                let from = from.clamp(0.0, (HEIGHT - 1) as f32) as usize;
                frame.pixels[y as usize * WIDTH + x as usize] = still[from * WIDTH + x as usize];
            }
        }
    }
}

fn rect(rect: maps::Rect) -> Rect {
    Rect::new(rect.x, rect.y, rect.width, rect.height)
}

fn center(area: Rect) -> Vec2 {
    vec2(
        area.x as f32 + area.width as f32 / 2.0,
        area.y as f32 + area.height as f32 / 2.0,
    )
}

fn switch_off(world: &mut World, platform: PlatformId) {
    let platform = world.platform_mut(platform);
    platform
        .expect("walls stay as long as their room")
        .collidable = false;
}

/// An attribute that names a tileset. Like the game, this ignores anything that
/// is not a single character.
fn letter(entity: &Entity, key: &str) -> Option<char> {
    let text = entity.attributes.text(key)?;
    let mut letters = text.chars();
    letters.next().filter(|_| letters.next().is_none())
}

fn quake_triggers(room: &Room) -> impl Iterator<Item = &Entity> {
    let triggers = room.triggers.iter();
    triggers.filter(|trigger| trigger.name == "rumbleTrigger")
}

fn reach(room: &Room, trigger: &Entity) -> Reach {
    match trigger.nodes[..] {
        [a, b, ..] => {
            let left = room.bounds.x as f32;
            (left + a.x.min(b.x), left + a.x.max(b.x))
        }
        _ => (0.0, 0.0),
    }
}

/// Whether the player has done what makes a `conditionBlock` a real one: taken
/// a key, pressed a switch or collected a strawberry, by default a key.
fn condition_met(entity: &Entity, session: &Session) -> Result<bool, String> {
    let fault = |what: &str| format!("conditionBlock {} has {what}", entity.id);
    let text = entity.attributes.text("conditionID").unwrap_or_default();
    let (level, id) = text
        .split_once(':')
        .and_then(|(level, id)| Some((level, id.parse().ok()?)))
        .ok_or_else(|| fault(&format!("the bad ID {text:?}")))?;
    let id = EntityId::new(level, id);
    let condition = entity.attributes.text("condition").unwrap_or_default();
    match condition.to_ascii_lowercase().as_str() {
        "" | "key" => Ok(session.do_not_load.contains(&id)),
        "button" => Ok(session.flag(&format!("dashSwitch_{}:{}", id.level, id.id))),
        "strawberry" => Ok(session.strawberries.contains(&id)),
        _ => Err(fault(&format!("the unknown condition {condition:?}"))),
    }
}
