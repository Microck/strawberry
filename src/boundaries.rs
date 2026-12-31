//! Areas that bound where the player can go: water to swim in (`water`), walls
//! that nobody sees (`invisibleBarrier`), and floors that kill (`killbox`).
//!
//! [`Boundaries`] owns one room's. The walls live in the shared
//! [`solids::World`], so call [`Boundaries::load`] with the room's other
//! platforms. Each tick, unless the game is frozen:
//!
//! 1. call [`Boundaries::before_player`];
//! 2. call `Player::update` with a `World` that passes the hooks named under
//!    "Answers for the player's `World`" on to the [`Boundaries`];
//! 3. call [`Boundaries::touch`], unless the player is dead or in
//!    `State::CassetteFlight`;
//! 4. move the camera, by way of [`Boundaries::limit_camera`];
//! 5. call [`Boundaries::update`], after everything else in the room.
//!
//! While a transition runs, call [`Boundaries::update_transition`] alone, before
//! the player moves.
//!
//! Reflection also reads the water positions during its long fall.
//!
//! Left out, because the original never shows them: the drips that
//! `WaterInteraction` describes, whose update nothing calls, and rooms that are
//! under water as a whole, which no map has.

use crate::maps::{Room, TILE_SIZE};
use crate::player::{DELTA, Player, State, Vec2, vec2};
use crate::runtime::{Frame, HEIGHT, WIDTH, Random, calc};
use crate::solids::{PlatformId, Rect, World};

/// Every map entity name that [`Boundaries::load`] understands.
pub const HANDLED: [&str; 3] = ["water", "invisibleBarrier", "killbox"];

/// Something for the caller to do. All positions are in world pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Effect {
    /// Play this with the parameter `deep`, which is 1 or 0.
    Splash {
        event: &'static str,
        position: Vec2,
        deep: bool,
    },
    /// Kill the player, with no knockback.
    Kill,
    /// Play `event:/game/general/assist_screenbottom` and call `Player::bounce`
    /// with this height. Only the invincible get this.
    Bounce { from_y: f32 },
}

/// Who can disturb the water.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Swimmer {
    Player,
    /// A crush block.
    Block(PlatformId),
}

/// Someone who may be in the water in this tick.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Body {
    pub who: Swimmer,
    pub hitbox: Rect,
    /// Whether they dash. A crush block does while it attacks, but not as it goes
    /// back, and so does the player in Reflection's long fall.
    pub is_dashing: bool,
}

impl Body {
    pub fn player(player: &Player) -> Body {
        Body {
            who: Swimmer::Player,
            hitbox: to_solids(player.hitbox()),
            is_dashing: player.state() == State::Dash,
        }
    }

    fn center(&self) -> Vec2 {
        center(self.hitbox)
    }
}

fn to_solids(rect: crate::player::Rect) -> Rect {
    Rect::new(rect.x, rect.y, rect.width, rect.height)
}

fn center(rect: Rect) -> Vec2 {
    vec2(
        rect.x as f32 + rect.width as f32 / 2.0,
        rect.y as f32 + rect.height as f32 / 2.0,
    )
}

/// `Calc.ClampedMap`.
fn map(value: f32, from: (f32, f32), to: (f32, f32)) -> f32 {
    calc::clamped_map(value, from.0, from.1, to.0, to.1)
}

/// From 0 up to but not including 1.
fn fraction(random: &mut Random) -> f32 {
    (f64::from(random.next()) * (1.0 / f64::from(i32::MAX))) as f32
}

/// Light sky blue, premultiplied. The original cuts off the fractions too.
const fn blue(alpha: f32) -> [u8; 4] {
    [
        (135.0 * alpha) as u8,
        (206.0 * alpha) as u8,
        (250.0 * alpha) as u8,
        (255.0 * alpha) as u8,
    ]
}

const FILL: [u8; 4] = blue(0.3);
const RAY: [u8; 4] = blue(0.6);
const SURFACE: [u8; 4] = blue(0.8);

/// A wave that runs along the surface and comes back from its ends.
#[derive(Clone, Debug)]
struct Ripple {
    position: f32,
    speed: f32,
    height: f32,
    percent: f32,
    duration: f32,
}

/// A ray of light that shines down from the surface. Where they are is up to
/// chance, and does not follow the original's random numbers.
#[derive(Clone, Debug)]
struct Ray {
    position: f32,
    percent: f32,
    duration: f32,
    width: f32,
    length: f32,
}

impl Ray {
    fn new(reach: f32, percent: Option<f32>, random: &mut Random) -> Ray {
        // The original draws the age of a room's first rays before the rest.
        let percent = percent.unwrap_or_else(|| fraction(random));
        Ray {
            position: fraction(random) * reach,
            percent,
            duration: 2.0 + fraction(random) * 6.0,
            width: (2 + random.below(14)) as f32,
            length: 8.0 + fraction(random) * 120.0,
        }
    }
}

/// A ray as the last tick left it: its corners, clockwise from the top left,
/// each as how far along the surface and how far out of the water it is.
#[derive(Clone, Copy, Debug)]
struct Beam {
    corners: [Vec2; 4],
    color: [u8; 4],
}

/// The top or the bottom of a body of water. Places on it are measured along
/// it, from the left at the top and from the right at the bottom.
#[derive(Clone, Debug)]
struct Surface {
    is_top: bool,
    /// Eight pixels into the water. Waves rise from here.
    base: i32,
    left: i32,
    width: i32,
    depth: i32,
    ripples: Vec<Ripple>,
    rays: Vec<Ray>,
    /// Where the player bulges it out from inside, and how much.
    bulge: Option<(f32, f32)>,
    clock: f32,
    /// What the last tick made of all this. Empty before the first, when the
    /// original does not draw a surface either.
    heights: Vec<f32>,
    beams: Vec<Beam>,
}

impl Surface {
    /// Pixels between two heights.
    const STEP: i32 = 4;
    const INSET: i32 = 8;

    fn new(water: Rect, is_top: bool, random: &mut Random) -> Surface {
        let width = water.width as f32;
        let rays = (f64::from(width) * f64::from(0.2_f32)) as i32;
        Surface {
            is_top,
            base: match is_top {
                true => water.y + Surface::INSET,
                false => water.bottom() - Surface::INSET,
            },
            left: water.x,
            width: water.width,
            depth: water.height,
            ripples: Vec::new(),
            rays: (0..rays).map(|_| Ray::new(width, None, random)).collect(),
            bulge: None,
            clock: 0.0,
            heights: Vec::new(),
            beams: Vec::new(),
        }
    }

    fn along(&self, x: f32) -> f32 {
        let from_left = x - self.left as f32;
        let along = match self.is_top {
            true => from_left,
            false => self.width as f32 - from_left,
        };
        along.clamp(0.0, self.width as f32)
    }

    fn ripple(&mut self, x: f32) {
        let width = self.width as f32;
        // Both are 1 from a width of 200 on.
        let duration = 3.0 * map(width, (0.0, 200.0), (0.25, 1.0));
        let height = 2.0 * map(width, (0.0, 200.0), (0.5, 1.0));
        let position = self.along(x);
        for speed in [-80.0, 80.0] {
            self.ripples.push(Ripple {
                position,
                speed,
                height,
                percent: 0.0,
                duration,
            });
        }
    }

    /// How far the surface stands out from its base.
    fn height(&self, along: f32) -> f32 {
        let width = self.width as f32;
        if !(0.0..=width).contains(&along) {
            return 0.0;
        }
        let mut height = 0.0;
        for ripple in &self.ripples {
            let away = (ripple.position - along).abs();
            let shape = match away < 12.0 {
                true => map(away, (0.0, 16.0), (1.0, -0.75)),
                false => map(away, (16.0, 32.0), (-0.75, 0.0)),
            };
            height += shape * ripple.height * (1.0 - ripple.percent).powi(3);
        }
        height = height.clamp(-4.0, 4.0);
        if let Some((at, strength)) = self.bulge {
            let near = map((at - along).abs(), (0.0, 24.0), (1.0, 0.0));
            height += (1.0 - (1.0 - near).powi(3)) * strength * 12.0;
        }
        let part = along / width;
        height *= map(part, (0.0, 0.1), (0.5, 1.0));
        height *= map(part, (0.9, 1.0), (1.0, 0.5));
        height + (self.clock + along * 0.1).sin() + 6.0
    }

    fn update(&mut self, random: &mut Random) {
        self.clock += DELTA;
        let width = self.width as f32;
        self.ripples.retain_mut(|ripple| {
            if ripple.percent > 1.0 {
                return false;
            }
            ripple.position += ripple.speed * DELTA;
            if !(0.0..=width).contains(&ripple.position) {
                ripple.speed = -ripple.speed;
                ripple.position = ripple.position.clamp(0.0, width);
            }
            ripple.percent += DELTA / ripple.duration;
            true
        });
        self.heights = (0..=self.width / Surface::STEP)
            .map(|column| self.height((column * Surface::STEP) as f32))
            .collect();
        for ray in &mut self.rays {
            if ray.percent > 1.0 {
                *ray = Ray::new(width, Some(0.0), random);
            }
            ray.percent += DELTA / ray.duration;
        }
        self.beams = self.rays.iter().map(|ray| self.beam(ray)).collect();
    }

    fn beam(&self, ray: &Ray) -> Beam {
        let alpha = if ray.percent < 0.1 {
            map(ray.percent, (0.0, 0.1), (0.0, 1.0))
        } else {
            map(ray.percent, (0.9, 1.0), (1.0, 0.0))
        };
        let left = (ray.position - ray.width / 2.0).max(0.0);
        let right = (ray.position + ray.width / 2.0).min(self.width as f32);
        let down = (0.7 * ray.length).min(self.depth as f32);
        let aside = 0.3 * ray.length;
        Beam {
            corners: [
                vec2(left, self.height(left)),
                vec2(right, self.height(right)),
                vec2(right - aside, -down),
                vec2(left - aside, -down),
            ],
            color: RAY.map(|part| (f32::from(part) * alpha) as u8),
        }
    }

    /// Draws the waves above the base, the rays, and the bright line on top.
    fn draw(&self, frame: &mut Frame, view: (i32, i32)) {
        if self.heights.is_empty() {
            return;
        }
        // The rows between the base and the middle of the line, per column.
        let rows: Vec<(i32, i32)> = (0..self.width)
            .map(|x| {
                let along = match self.is_top {
                    true => x as f32 + 0.5,
                    false => (self.width - x) as f32 - 0.5,
                };
                let column = (along / Surface::STEP as f32) as usize;
                let part = along / Surface::STEP as f32 - column as f32;
                let (from, to) = (self.heights[column], self.heights[column + 1]);
                // A row belongs to a shape that covers its middle.
                let height = (from + (to - from) * part + 0.5).floor() as i32;
                match self.is_top {
                    true => (self.base - height, self.base),
                    false => (self.base, self.base + height),
                }
            })
            .collect();
        let left = self.left - view.0;
        for (x, &(top, bottom)) in (left..).zip(&rows) {
            for y in top..bottom {
                frame.blend(x, y - view.1, FILL);
            }
        }
        for beam in &self.beams {
            let corners = beam.corners.map(|corner| match self.is_top {
                true => vec2(left as f32 + corner.x, self.base as f32 - corner.y),
                false => vec2(
                    (left + self.width) as f32 - corner.x,
                    self.base as f32 + corner.y,
                ),
            });
            let corners = corners.map(|corner| vec2(corner.x, corner.y - view.1 as f32));
            draw_beam(frame, corners, beam.color);
        }
        for (x, &(top, bottom)) in (left..).zip(&rows) {
            let y = if self.is_top { top - 1 } else { bottom };
            frame.blend(x, y - view.1, SURFACE);
        }
    }
}

/// Draws a four-sided shape that has its colour along the first two corners and
/// fades to nothing at the others. As in the original it is two triangles, so
/// the colour bends a little where they meet.
fn draw_beam(frame: &mut Frame, [a, b, c, d]: [Vec2; 4], color: [u8; 4]) {
    let mut xs = [a.x, b.x, c.x, d.x];
    let mut ys = [a.y, b.y, c.y, d.y];
    xs.sort_by(f32::total_cmp);
    ys.sort_by(f32::total_cmp);
    let columns = (xs[0].floor() as i32).max(0)..(xs[3].ceil() as i32).min(WIDTH as i32);
    for y in (ys[0].floor() as i32).max(0)..(ys[3].ceil() as i32).min(HEIGHT as i32) {
        for x in columns.clone() {
            let middle = vec2(x as f32 + 0.5, y as f32 + 0.5);
            let strength = match shares(middle, [a, b, d]) {
                Some([a, b, _]) => a + b,
                None => match shares(middle, [b, c, d]) {
                    Some([b, ..]) => b,
                    None => continue,
                },
            };
            frame.blend(
                x,
                y,
                color.map(|part| (f32::from(part) * strength).round() as u8),
            );
        }
    }
}

/// How much each corner of a triangle counts at a point, if that is inside.
fn shares(point: Vec2, [a, b, c]: [Vec2; 3]) -> Option<[f32; 3]> {
    let side = |from: Vec2, to: Vec2, at: Vec2| {
        (to.x - from.x) * (at.y - from.y) - (to.y - from.y) * (at.x - from.x)
    };
    let area = side(a, b, c);
    if area == 0.0 {
        return None;
    }
    let shares = [
        side(b, c, point) / area,
        side(c, a, point) / area,
        side(a, b, point) / area,
    ];
    shares.iter().all(|share| *share >= 0.0).then_some(shares)
}

/// A body of water. It is drawn at depth -9999, just behind the ground.
#[derive(Clone, Debug)]
struct Water {
    area: Rect,
    top: Surface,
    bottom: Option<Surface>,
    /// Which tiles held no solid as the room came in, in rows. Only those waver.
    open: Vec<bool>,
    inside: Vec<Swimmer>,
}

impl Water {
    fn new(area: Rect, has_bottom: bool, world: &World, random: &mut Random) -> Water {
        let (columns, rows) = (area.width / TILE_SIZE, area.height / TILE_SIZE);
        let is_open = |index: i32| {
            let (x, y) = (index % columns * TILE_SIZE, index / columns * TILE_SIZE);
            let tile = Rect::new(area.x + x, area.y + y, TILE_SIZE, TILE_SIZE);
            world.solid_at(tile).is_none()
        };
        Water {
            area,
            top: Surface::new(area, true, random),
            bottom: has_bottom.then(|| Surface::new(area, false, random)),
            open: (0..columns * rows).map(is_open).collect(),
            inside: Vec::new(),
        }
    }

    fn update(
        &mut self,
        world: &World,
        bodies: &[Body],
        random: &mut Random,
        effects: &mut Vec<Effect>,
    ) {
        self.top.update(random);
        if let Some(bottom) = &mut self.bottom {
            bottom.update(random);
        }
        for body in bodies {
            let was_inside = self.inside.contains(&body.who);
            let is_inside = self.area.overlaps(body.hitbox);
            if was_inside != is_inside {
                effects.push(self.disturb(world, body, was_inside));
                match was_inside {
                    true => self.inside.retain(|who| *who != body.who),
                    false => self.inside.push(body.who),
                }
            }
            if let Some(bottom) = &mut self.bottom
                && body.who == Swimmer::Player
            {
                let feet = body.hitbox.bottom() as f32;
                let edge = self.area.bottom() as f32;
                bottom.bulge = (is_inside && feet > edge - 8.0).then(|| {
                    let strength = map(feet, (edge - 8.0, edge + 4.0), (0.0, 1.0));
                    (bottom.along(body.center().x), strength)
                });
            }
        }
    }

    /// Someone goes in, or out if they were inside.
    fn disturb(&mut self, world: &World, body: &Body, was_inside: bool) -> Effect {
        let (at, middle) = (body.center(), center(self.area));
        if at.y <= middle.y {
            self.top.ripple(at.x);
        } else if let Some(bottom) = &mut self.bottom {
            bottom.ripple(at.x);
        }
        let below = Rect::new(at.x as i32 - 4, at.y as i32, 8, 16);
        let deep = at.y < middle.y && world.solid_at(below).is_none();
        let event = match (was_inside, body.is_dashing) {
            (true, true) => "event:/char/madeline/water_dash_out",
            (true, false) => "event:/char/madeline/water_out",
            (false, true) if deep => "event:/char/madeline/water_dash_in",
            (false, _) => "event:/char/madeline/water_in",
        };
        Effect::Splash {
            event,
            position: at,
            deep,
        }
    }

    fn draw(&self, frame: &mut Frame, view: (i32, i32)) {
        let bottom = self
            .bottom
            .as_ref()
            .map_or(self.area.bottom(), |bottom| bottom.base);
        let left = self.area.x - view.0;
        // Only what the frame shows, for some of this water is large.
        let rows = (self.top.base - view.1).max(0)..(bottom - view.1).min(HEIGHT as i32);
        for y in rows {
            for x in left.max(0)..(left + self.area.width).min(WIDTH as i32) {
                frame.blend(x, y, FILL);
            }
        }
        self.top.draw(frame, view);
        if let Some(bottom) = &self.bottom {
            bottom.draw(frame, view);
        }
    }

    /// Whether the picture wavers at this pixel of the world.
    fn wavers(&self, x: i32, y: i32) -> bool {
        // The first row of tiles starts late, below the waves.
        const LATE: i32 = 3;
        let (x, y) = (x - self.area.x, y - self.area.y);
        let columns = self.area.width / TILE_SIZE;
        let (column, row) = (x.div_euclid(TILE_SIZE), y.div_euclid(TILE_SIZE));
        y >= LATE
            && (0..columns).contains(&column)
            && self.open.get((row * columns + column) as usize) == Some(&true)
    }
}

/// A wall that lets out whoever stands in it as it comes up.
#[derive(Clone, Copy, Debug)]
struct Barrier {
    platform: PlatformId,
    /// Cleared for good once it has caught the player. Transitions do not care.
    is_active: bool,
}

impl Barrier {
    fn update(&mut self, world: &mut World, player: Option<Rect>) {
        let platform = world
            .platform_mut(self.platform)
            .expect("barriers stay as long as their room");
        platform.collidable = player.is_none_or(|player| !platform.rect.overlaps(player));
        self.is_active &= platform.collidable;
    }
}

/// A floor that kills. It is there only once the player has been well above it,
/// so that they can come up through it.
#[derive(Clone, Copy, Debug)]
struct Killbox {
    area: Rect,
    is_there: bool,
}

impl Killbox {
    const HEIGHT: i32 = 32;
    /// How far past it the player must be for it to come or go.
    const MARGIN: i32 = 32;

    fn update(&mut self, player: Rect) {
        self.is_there = match self.is_there {
            false => player.bottom() < self.area.y - Killbox::MARGIN,
            true => player.y <= self.area.bottom() + Killbox::MARGIN,
        };
    }
}

/// The water, invisible walls and killboxes of one room.
#[derive(Clone)]
pub struct Boundaries {
    waters: Vec<Water>,
    barriers: Vec<Barrier>,
    killboxes: Vec<Killbox>,
    /// At equal depth an existing player precedes the new room's killboxes.
    walks_in: bool,
    /// Depth changes during the player's turn take effect on the next tick.
    player_after_platforms: bool,
    /// Decides how the light falls and nothing else.
    random: Random,
}

impl Default for Boundaries {
    /// Those of a room that has none.
    fn default() -> Boundaries {
        Boundaries {
            waters: Vec::new(),
            barriers: Vec::new(),
            killboxes: Vec::new(),
            walks_in: false,
            player_after_platforms: false,
            random: Random::new(0),
        }
    }
}

impl Boundaries {
    /// Loads `room` and adds its walls to `world`. Nothing
    /// touches them before their first update. `walks_in` is whether the player
    /// comes from another room.
    pub fn load(room: &Room, walks_in: bool, world: &mut World) -> Boundaries {
        let seed = room.name.encode_utf16().map(i32::from).sum();
        let mut boundaries = Boundaries {
            walks_in,
            random: Random::new(seed),
            ..Boundaries::default()
        };
        for entity in &room.entities {
            let rect = |height| {
                Rect::new(
                    room.bounds.x + entity.position.x as i32,
                    room.bounds.y + entity.position.y as i32,
                    entity.width,
                    height,
                )
            };
            match entity.name.as_str() {
                "water" => {
                    let has_bottom = entity.attributes.bool("hasBottom") == Some(true);
                    let random = &mut boundaries.random;
                    let water = Water::new(rect(entity.height), has_bottom, world, random);
                    boundaries.waters.push(water);
                }
                "invisibleBarrier" => {
                    let platform = world.add_solid(rect(entity.height));
                    world.set_surface_sound(platform, 33);
                    let solid = world.platform_mut(platform).expect("just added");
                    solid.collidable = false;
                    boundaries.barriers.push(Barrier {
                        platform,
                        is_active: true,
                    });
                }
                "killbox" => boundaries.killboxes.push(Killbox {
                    area: rect(Killbox::HEIGHT),
                    is_there: false,
                }),
                _ => {}
            }
        }
        boundaries
    }

    // Answers for the player's `World`

    /// For `World::water_in`. Crush blocks ask this too.
    pub fn water_in(&self, area: Rect) -> Option<Rect> {
        let mut areas = self.waters.iter().map(|water| water.area);
        areas.find(|water| water.overlaps(area))
    }

    /// For `World::unclimbable_in`, whatever its `edge`: these walls rule out
    /// climbing, wall slides and wall jumps alike.
    pub fn unclimbable_in(&self, world: &World, area: Rect) -> bool {
        self.barriers.iter().any(|barrier| {
            let platform = world.platform(barrier.platform);
            platform.is_some_and(|it| it.collidable && it.rect.overlaps(area))
        })
    }

    // The tick

    /// Invisible barriers are platforms at depth -9000. Killboxes and the
    /// ordinary player are at depth zero. A respawning player follows both.
    pub fn before_player(&mut self, world: &mut World, player: Option<&Player>) {
        self.player_after_platforms = player.is_some_and(Player::updates_after_platforms);
        let hitbox = player.map(|it| to_solids(it.hitbox()));
        if self.player_after_platforms {
            self.update_barriers(world, hitbox);
        }
        if self.player_after_platforms || !self.walks_in {
            self.update_killboxes(hitbox);
        }
    }

    fn update_barriers(&mut self, world: &mut World, player: Option<Rect>) {
        for barrier in self.barriers.iter_mut().filter(|it| it.is_active) {
            barrier.update(world, player);
        }
    }

    fn update_killboxes(&mut self, player: Option<Rect>) {
        if let Some(player) = player {
            for killbox in &mut self.killboxes {
                killbox.update(player);
            }
        }
    }

    /// What a killbox does to a player with this hurtbox.
    #[must_use]
    pub fn touch(&self, hurtbox: Rect, is_invincible: bool) -> Option<Effect> {
        let mut killboxes = self.killboxes.iter();
        let hit = killboxes.find(|it| it.is_there && it.area.overlaps(hurtbox))?;
        Some(match is_invincible {
            true => Effect::Bounce {
                from_y: hit.area.y as f32,
            },
            false => Effect::Kill,
        })
    }

    /// Keeps the view from showing what is below a killbox. `top` is where the
    /// view of a player with this hitbox would start, after all other limits.
    pub fn limit_camera(&self, hitbox: Rect, top: f32) -> f32 {
        self.killboxes
            .iter()
            .filter(|it| {
                it.is_there
                    && hitbox.y < it.area.bottom()
                    && hitbox.right() > it.area.x
                    && hitbox.x < it.area.right()
            })
            .fold(top, |top, it| top.min((it.area.y - HEIGHT as i32) as f32))
    }

    /// Runs what comes after the player. `bodies` are all who can disturb the
    /// water: the player, unless dead, and the room's crush blocks.
    #[must_use]
    pub fn update(&mut self, world: &mut World, bodies: &[Body]) -> Vec<Effect> {
        if !self.player_after_platforms {
            let hitbox = player_in(bodies);
            self.update_barriers(world, hitbox);
            if self.walks_in {
                self.update_killboxes(hitbox);
            }
        }
        self.update_water(world, bodies)
    }

    /// Runs a tick in which the player comes into this room. Killboxes wait. A
    /// wall in the way comes up once the player is through.
    #[must_use]
    pub fn update_transition(&mut self, world: &mut World, bodies: &[Body]) -> Vec<Effect> {
        // Even those that have caught the player, unlike in play.
        for barrier in &mut self.barriers {
            barrier.update(world, player_in(bodies));
        }
        self.update_water(world, bodies)
    }

    fn update_water(&mut self, world: &World, bodies: &[Body]) -> Vec<Effect> {
        let mut effects = Vec::new();
        for water in &mut self.waters {
            water.update(world, bodies, &mut self.random, &mut effects);
        }
        effects
    }

    /// Whether to go on with `event:/char/madeline/water_move_shallow`, the
    /// sound of a player who wades or swims at the surface.
    pub fn wades(&self, player: &Player) -> bool {
        let hitbox = to_solids(player.hitbox());
        player.speed.x != 0.0
            && match player.state() {
                State::Swim => self.water_in(hitbox.offset(0, -9)).is_none(),
                State::Normal => self.water_in(hitbox).is_some(),
                _ => false,
            }
    }

    // For drawing. `view` is the top left of the frame in the world.

    /// Draws the water, which is at depth -9999: after everything but the
    /// ground and what goes over that.
    pub fn draw(&self, frame: &mut Frame, view: (i32, i32)) {
        for water in &self.waters {
            water.draw(frame, view);
        }
    }

    /// Makes what is under water waver, as the `Displace` shader does. Call it
    /// once the room is drawn, before the weather in front and the interface.
    /// `seconds` is how long the level has run.
    pub fn distort(&self, frame: &mut Frame, view: (i32, i32), seconds: f32) {
        // A quarter and a half as bytes, which is how they reach the shader.
        const DEPTH: f32 = 63.0 / 255.0;
        const LEAN: f32 = (127.0 / 255.0 * 2.0 - 1.0) * 0.044 * WIDTH as f32;
        const SWAY: f32 = 0.004 * WIDTH as f32;
        for (row, pixels) in frame.pixels.chunks_exact_mut(WIDTH).enumerate() {
            let y = view.1 + row as i32;
            let crosses = |it: &&Water| (it.area.y..it.area.bottom()).contains(&y);
            let waters: Vec<&Water> = self.waters.iter().filter(crosses).collect();
            if waters.is_empty() {
                continue;
            }
            let wave = ((y as f32 + 0.5) * 0.3 - DEPTH * seconds * 16.0).sin();
            let still = pixels.to_vec();
            for (x, pixel) in pixels.iter_mut().enumerate() {
                if waters.iter().any(|it| it.wavers(view.0 + x as i32, y)) {
                    let from = (x as f32 + 0.5 + LEAN + wave * SWAY).floor();
                    *pixel = still[from.clamp(0.0, (WIDTH - 1) as f32) as usize];
                }
            }
        }
    }
}

fn player_in(bodies: &[Body]) -> Option<Rect> {
    let mut bodies = bodies.iter();
    bodies
        .find(|body| body.who == Swimmer::Player)
        .map(|body| body.hitbox)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::solids::TileMap;

    const PLAYER: Rect = Rect::new(20, 0, 8, 11);

    fn respawning(area: Rect) -> Player {
        Player::respawning((area.x + 4, area.bottom()), Default::default())
    }

    fn water() -> (World, Boundaries) {
        let world = World::new(TileMap::default());
        let mut boundaries = Boundaries::default();
        let area = Rect::new(0, 40, 320, 80);
        let water = Water::new(area, true, &world, &mut Random::new(1));
        boundaries.waters.push(water);
        (world, boundaries)
    }

    fn body(y: i32) -> Body {
        Body {
            who: Swimmer::Player,
            hitbox: Rect::new(156, y, 8, 11),
            is_dashing: false,
        }
    }

    #[test]
    fn a_wall_lets_out_whom_it_catches_and_holds_everyone_else() {
        let mut world = World::new(TileMap::default());
        let platform = world.add_solid(Rect::new(24, 0, 8, 40));
        world.platform_mut(platform).unwrap().collidable = false;
        let mut boundaries = Boundaries::default();
        boundaries.barriers.push(Barrier {
            platform,
            is_active: true,
        });
        let away = PLAYER.offset(-10, 0);
        assert!(!boundaries.unclimbable_in(&world, PLAYER));

        // During a transition it only waits for the player to be through.
        let caught = Body {
            hitbox: PLAYER,
            ..body(0)
        };
        let through = Body {
            hitbox: away,
            ..caught
        };
        assert!(
            boundaries
                .update_transition(&mut world, &[caught])
                .is_empty()
        );
        assert!(world.solid_at(PLAYER).is_none());
        assert!(
            boundaries
                .update_transition(&mut world, &[through])
                .is_empty()
        );
        assert!(boundaries.unclimbable_in(&world, PLAYER));

        // In play it goes for good.
        boundaries.barriers[0].is_active = true;
        boundaries.before_player(&mut world, Some(&respawning(PLAYER)));
        boundaries.before_player(&mut world, Some(&respawning(away)));
        assert!(world.solid_at(PLAYER).is_none());
    }

    #[test]
    fn a_killbox_waits_until_the_player_is_above_it() {
        let mut world = World::new(TileMap::default());
        let mut boundaries = Boundaries::default();
        boundaries.killboxes.push(Killbox {
            area: Rect::new(0, 200, 100, 32),
            is_there: false,
        });
        let inside = PLAYER.offset(0, 195);
        let mut see = |boundaries: &mut Boundaries, bottom: i32| {
            boundaries.before_player(&mut world, Some(&respawning(PLAYER.offset(0, bottom - 11))));
            boundaries.touch(inside, false)
        };
        assert_eq!(see(&mut boundaries, 210), None);
        assert_eq!(see(&mut boundaries, 168), None);
        assert_eq!(boundaries.limit_camera(PLAYER, 90.0), 90.0);
        assert_eq!(see(&mut boundaries, 167), Some(Effect::Kill));
        assert_eq!(boundaries.limit_camera(PLAYER, 90.0), 20.0);
        assert_eq!(boundaries.limit_camera(PLAYER.offset(80, 0), 90.0), 90.0);
        let bounce = Effect::Bounce { from_y: 200.0 };
        assert_eq!(boundaries.touch(inside, true), Some(bounce));
        // Its lower edge is at 232, and the player's top must pass 264.
        assert_eq!(see(&mut boundaries, 264 + 11), Some(Effect::Kill));
        assert_eq!(see(&mut boundaries, 265 + 11), None);
    }

    #[test]
    fn water_ripples_and_sounds_as_someone_goes_in_and_out() {
        let (mut world, mut boundaries) = water();
        assert!(boundaries.update(&mut world, &[body(29)]).is_empty());
        let calm = boundaries.waters[0].top.height(160.0);
        let splash = |event, y, deep| Effect::Splash {
            event,
            position: vec2(160.0, y),
            deep,
        };
        let went_in = splash("event:/char/madeline/water_in", 35.5, true);
        assert_eq!(boundaries.update(&mut world, &[body(30)]), [went_in]);
        assert!(boundaries.waters[0].top.height(160.0) > calm + 1.9);
        assert!(boundaries.update(&mut world, &[body(30)]).is_empty());

        // Near the bottom the player bulges the surface below.
        assert!(boundaries.update(&mut world, &[body(105)]).is_empty());
        let (at, strength) = boundaries.waters[0].bottom.as_ref().unwrap().bulge.unwrap();
        assert_eq!(
            (at, strength),
            (160.0, map(116.0, (112.0, 124.0), (0.0, 1.0)))
        );
        let dash = Body {
            is_dashing: true,
            ..body(120)
        };
        let went_out = splash("event:/char/madeline/water_dash_out", 125.5, false);
        assert_eq!(boundaries.update(&mut world, &[dash]), [went_out]);
        assert!(
            boundaries.waters[0]
                .bottom
                .as_ref()
                .unwrap()
                .bulge
                .is_none()
        );

        // Waves die down, and 3 seconds is their whole life here.
        for _ in 0..190 {
            assert!(boundaries.update(&mut world, &[]).is_empty());
        }
        assert!(boundaries.waters[0].top.ripples.is_empty());
    }

    #[test]
    fn water_is_drawn_between_its_waves_and_wavers() {
        let (mut world, mut boundaries) = water();
        let still = &mut boundaries.waters[0];
        still.top.rays.clear();
        still.bottom.as_mut().unwrap().rays.clear();
        let _ = boundaries.update(&mut world, &[]);
        let mut frame = Frame::default();
        boundaries.draw(&mut frame, (0, 0));
        let column: Vec<[u8; 4]> = (0..180).map(|y| frame.pixels[y * WIDTH + 100]).collect();
        let lines: Vec<usize> = (0..180)
            .filter(|y| column[*y] == [108, 164, 200, 255])
            .collect();
        let [top, bottom] = lines[..] else {
            panic!("{lines:?}")
        };
        // Waves reach from 5 to 7 pixels out of a base 8 pixels in.
        assert!((40..=43).contains(&top) && (117..=119).contains(&bottom));
        assert!((top + 1..bottom).all(|y| column[y] == [40, 61, 75, 255]));
        assert!(
            column[..top]
                .iter()
                .chain(&column[bottom + 1..])
                .all(|it| *it == [0, 0, 0, 255])
        );

        for (index, pixel) in frame.pixels.iter_mut().enumerate() {
            *pixel = [(index % WIDTH) as u8, 0, 0, 255];
        }
        boundaries.distort(&mut frame, (0, 0), 0.0);
        let shifts: Vec<i32> = (0..180)
            .map(|y| i32::from(frame.pixels[y * WIDTH + 100][0]) - 100)
            .collect();
        assert!(
            shifts[..43]
                .iter()
                .chain(&shifts[120..])
                .all(|shift| *shift == 0)
        );
        for shift in [-1, 0, 1] {
            assert!(shifts[43..120].contains(&shift));
        }
        assert!(shifts.iter().all(|shift| shift.abs() <= 1));
    }
}
