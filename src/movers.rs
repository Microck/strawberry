//! Bumpers, sinking platforms, the car and the belts on the Core's walls.
//!
//! [`Movers`] owns one room's. The platforms live in the shared
//! [`solids::World`], so call [`Movers::load`] with the room's other platforms,
//! before `Entities::load`. Each tick, unless the game is frozen:
//!
//! 1. call [`Movers::before_player`];
//! 2. call [`Player::update`] with a [`World`] that passes the hooks named under
//!    "Answers for the player's `World`" on to the [`Movers`];
//! 3. call [`Movers::touch`], unless the player is dead or in
//!    [`State::CassetteFlight`], and [`Movers::carry_sound`];
//! 4. call [`Movers::update`].
//!
//! While a transition runs, call [`Movers::update_transition`] alone. Whenever
//! the core changes, call [`Movers::set_core_mode`] at once.
//!
//! These change the player directly, as the original's objects do. What is left
//! for the caller comes back as [`Effect`]s.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use crate::motion::Tour;
use crate::maps::{self, Entity, Room, TILE_SIZE};
use crate::player::{
    DELTA, Facing, Player, PlayerInput, Rect, Solid, SolidId, State, Vec2, World, vec2,
};
use crate::save::{CoreMode, EntityId};
use crate::solids::{self, Axis, PlatformId};
use crate::runtime::{Random, calc, ease};

/// Every map entity name that [`Movers::load`] understands.
pub const HANDLED: [&str; 4] = ["bigSpinner", "sinkingPlatform", "wallBooster", "introCar"];

/// The chapter whose bumpers have sounds of their own.
const CORE: usize = 9;

/// Something for the caller to do. All positions are in world pixels.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    Sound {
        event: &'static str,
        position: Vec2,
    },
    /// Go on with this entity's one loop, starting it if need be. `None` lets it
    /// fade out. Stop them all when the room goes.
    SoundLoop {
        entity_id: i32,
        event: Option<&'static str>,
        position: Vec2,
        parameters: Vec<(&'static str, f32)>,
    },
    /// `event:/game/09_core/conveyor_activate`, which follows the player. Start
    /// it with its parameter `end` at 0. Once it is not `playing`, set `end` to
    /// 1 and let it run out.
    Conveyor {
        playing: bool,
        position: Vec2,
    },
    /// Kill the player, knocking the body this way.
    Kill {
        direction: Vec2,
    },
    /// Shake the screen to and fro along `direction`.
    Shake {
        direction: Vec2,
        seconds: f32,
    },
    /// Bend the picture in a ring that grows from 8 to 32 pixels in 0.3 seconds,
    /// at an opacity of 0.8.
    Ripple(Vec2),
    /// Emit `count` particles within `spread` of `at`, on both sides.
    Particles {
        kind: Particle,
        count: u32,
        at: Vec2,
        spread: f32,
        angle: f32,
    },
}

/// The original's particle types, all of which belong to `Bumper`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Particle {
    /// `P_Ambience`
    Ambience,
    /// `P_FireAmbience`
    FireAmbience,
    /// `P_Launch`
    Launch,
    /// `P_FireHit`
    FireHit,
}

// Arithmetic. The original works out a whole expression in 64 bits and rounds
// what it stores or passes on to 32. That decides on which tick things happen.

fn wide(value: f32) -> f64 {
    f64::from(value)
}

fn approach(value: f32, target: f32, step: f32) -> f32 {
    if value > target {
        (value - step).max(target)
    } else {
        (value + step).min(target)
    }
}

fn lerp(from: f32, to: f32, amount: f32) -> f32 {
    (wide(from) + (wide(to) - wide(from)) * wide(amount)) as f32
}

fn cube_in_out(t: f32) -> f32 {
    ease::cube_in_out(t)
}

fn minus(a: Vec2, b: Vec2) -> Vec2 {
    vec2(a.x - b.x, a.y - b.y)
}

/// Scales a vector to length 1. One of no length stays.
fn unit(vector: Vec2) -> Vec2 {
    if vector == Vec2::ZERO {
        return vector;
    }
    vector * (1.0 / vector.length())
}

/// From 0 up to but not including 1.
fn fraction(random: &mut Random) -> f32 {
    (f64::from(random.next()) * (1.0 / f64::from(i32::MAX))) as f32
}

// Images

/// An image of the gameplay atlas: its prefix and frame, for `Atlas::frame`.
pub type Image = (&'static str, usize);

/// One animation from `Sprites.xml`.
#[derive(Debug)]
struct Clip {
    path: &'static str,
    delay: f32,
    first: usize,
    length: usize,
    /// Shows its first image throughout, as iced belts do between shines.
    still: bool,
    next: Next,
}

#[derive(Debug)]
enum Next {
    Then(&'static Clip),
    /// The iced belt shines once in six times.
    MayShine {
        still: &'static Clip,
        shine: &'static Clip,
    },
}

const fn clip(
    path: &'static str,
    delay: f32,
    first: usize,
    length: usize,
    next: &'static Clip,
) -> Clip {
    Clip {
        path,
        delay,
        first,
        length,
        still: false,
        next: Next::Then(next),
    }
}

/// What a bumper shows in one of its two forms.
struct BumperClips {
    on: Clip,
    idle: Clip,
    hit: Clip,
    off: Clip,
}

static COOL: BumperClips = BumperClips {
    on: clip("objects/bumper/idle", 0.06, 42, 3, &COOL.idle),
    idle: clip("objects/bumper/idle", 0.06, 0, 34, &COOL.idle),
    hit: clip("objects/bumper/idle", 0.06, 34, 9, &COOL.off),
    off: clip("objects/bumper/idle", 0.06, 42, 1, &COOL.off),
};
static FIERY: BumperClips = BumperClips {
    on: clip("objects/bumper/evil", 0.06, 40, 3, &FIERY.idle),
    idle: clip("objects/bumper/evil", 0.06, 0, 32, &FIERY.idle),
    hit: clip("objects/bumper/evil", 0.06, 32, 9, &FIERY.off),
    off: clip("objects/bumper/evil", 0.06, 40, 1, &FIERY.off),
};

/// What one tile of a belt shows.
struct BeltClips {
    hot: Clip,
    ice: Clip,
    shine: Clip,
}

macro_rules! belt_clips {
    ($($name:ident: $hot:literal, $ice:literal;)*) => {
        $(static $name: BeltClips = BeltClips {
            hot: clip($hot, 0.035, 0, 8, &$name.hot),
            ice: Clip {
                path: $ice,
                delay: 0.08,
                first: 0,
                length: 10,
                still: true,
                next: Next::MayShine { still: &$name.ice, shine: &$name.shine },
            },
            shine: clip($ice, 0.08, 0, 5, &$name.ice),
        };)*
    };
}

belt_clips! {
    TOP: "objects/wallBooster/fireTop", "objects/wallBooster/iceTop";
    MIDDLE: "objects/wallBooster/fireMid", "objects/wallBooster/iceMid";
    BOTTOM: "objects/wallBooster/fireBottom", "objects/wallBooster/iceBottom";
}

/// A [`Clip`] being played.
#[derive(Clone, Debug)]
struct Animation {
    clip: &'static Clip,
    frame: usize,
    timer: f32,
}

impl Animation {
    fn new(clip: &'static Clip) -> Animation {
        Animation {
            clip,
            frame: 0,
            timer: 0.0,
        }
    }

    fn plays(&self, clip: &'static Clip) -> bool {
        std::ptr::eq(self.clip, clip)
    }

    fn update(&mut self, delta: f32, random: &mut Random) {
        self.timer += delta;
        if self.timer < self.clip.delay {
            return;
        }
        self.timer -= self.clip.delay;
        self.frame += 1;
        if self.frame == self.clip.length {
            self.frame = 0;
            self.clip = match self.clip.next {
                Next::Then(next) => next,
                Next::MayShine { still, shine } => match random.below(6) {
                    5 => shine,
                    _ => still,
                },
            };
        }
    }

    fn image(&self) -> Image {
        let frame = if self.clip.still { 0 } else { self.frame };
        (self.clip.path, self.clip.first + frame)
    }
}

// Bumpers

/// There and back between a bumper's two ends.
#[derive(Clone, Debug)]
struct Patrol {
    from: Vec2,
    to: Vec2,
    left: f32,
    back: bool,
}

/// The wiggle of a fiery bumper that was touched.
#[derive(Clone, Copy, Debug, Default)]
struct Recoil {
    direction: Vec2,
    value: f32,
    /// From 1 down to 0.
    left: f32,
    angle: f32,
}

/// Throws the player away and is off for a moment. In a hot core it burns.
#[derive(Clone, Debug)]
pub struct Bumper {
    pub id: i32,
    /// Its middle. It never rests, so this is seldom on a whole pixel.
    pub position: Vec2,
    /// Whether it burns, and so kills.
    pub fiery: bool,
    anchor: Vec2,
    /// The angle of its sway, up to four turns.
    sway: f32,
    patrol: Option<Patrol>,
    /// Whether to give it a teal light, from 16 to 32 pixels, and a glow of
    /// radius 16 at half opacity. A throw puts them out for as long as it is off.
    pub lit: bool,
    /// Until it is on again.
    off_timer: f32,
    recoil: Recoil,
    /// Both forms play at all times, whichever shows.
    cool_look: Animation,
    fiery_look: Animation,
}

impl Bumper {
    const RADIUS: f32 = 12.0;
    const OFF_TIME: f32 = 0.6;
    const PATROL_TIME: f32 = 1.818_181_9;
    const SWAYS_PER_SECOND: f32 = 0.44;
    const RECOIL_TIME: f32 = 1.2;
    const RECOILS_PER_SECOND: f32 = 2.0;
    const SHAKE_TIME: f32 = 0.15;

    fn new(
        id: i32,
        position: Vec2,
        node: Option<Vec2>,
        fiery: bool,
        random: &mut Random,
    ) -> Bumper {
        let mut bumper = Bumper {
            id,
            position,
            fiery,
            anchor: position,
            sway: 0.0,
            patrol: node.map(|to| Patrol {
                from: position,
                to,
                left: Self::PATROL_TIME,
                back: false,
            }),
            lit: true,
            off_timer: 0.0,
            recoil: Recoil::default(),
            cool_look: Animation::new(&COOL.idle),
            fiery_look: Animation::new(&FIERY.idle),
        };
        bumper.set_sway((wide(fraction(random)) * wide(TAU) * 2.0) as f32);
        bumper.settle();
        bumper
    }

    fn set_sway(&mut self, angle: f32) {
        let turn = wide(PI * 8.0);
        self.sway = ((wide(angle) + turn) % turn) as f32;
    }

    fn settle(&mut self) {
        let across = wide(self.sway).sin() as f32 * 3.0;
        let along = (wide(self.sway) / 2.0).sin() as f32 * 2.0;
        self.position = self.anchor + vec2(across, along);
    }

    /// The image to draw, and where its middle goes.
    pub fn image(&self) -> (Image, Vec2) {
        if self.fiery {
            let Recoil {
                direction, value, ..
            } = self.recoil;
            let by = |part: f32| (wide(part * value) * 8.0) as f32;
            let offset = vec2(by(direction.x), by(direction.y));
            (self.fiery_look.image(), self.position + offset)
        } else {
            (self.cool_look.image(), self.position)
        }
    }

    fn touches(&self, area: Rect) -> bool {
        let nearest = vec2(
            self.position.x.clamp(area.x as f32, area.right() as f32),
            self.position.y.clamp(area.y as f32, area.bottom() as f32),
        );
        let (x, y) = (
            wide(self.position.x) - wide(nearest.x),
            wide(self.position.y) - wide(nearest.y),
        );
        ((x * x + y * y) as f32) < Self::RADIUS * Self::RADIUS
    }

    /// Runs what happens when the player touches it. Returns whether that kills.
    fn hit<W: World>(
        &mut self,
        world: &mut W,
        player: &mut Player,
        input: &PlayerInput,
        rules: Rules,
        effects: &mut Vec<Effect>,
    ) -> bool {
        let sound = |event| Effect::Sound {
            event,
            position: self.position,
        };
        if self.fiery {
            if rules.invincible {
                return false;
            }
            // It burns even while it is off.
            let direction = unit(minus(player.center(), self.position));
            effects.push(sound("event:/game/09_core/hotpinball_activate"));
            effects.push(Effect::Kill { direction });
            effects.push(Effect::Particles {
                kind: Particle::FireHit,
                count: 12,
                at: self.position + direction * 12.0,
                spread: 3.0,
                angle: direction.y.atan2(direction.x),
            });
            self.recoil = Recoil {
                direction: direction * -1.0,
                value: 1.0,
                left: 1.0,
                angle: 0.0,
            };
            self.off_timer = Self::OFF_TIME;
            return true;
        }
        if self.off_timer > 0.0 {
            return false;
        }
        effects.push(sound(if rules.area == CORE {
            "event:/game/09_core/pinballbumper_hit"
        } else {
            "event:/game/06_reflection/pinballbumper_hit"
        }));
        self.off_timer = Self::OFF_TIME;
        let direction = player.explode_launch(world, input, self.position, false, false);
        self.cool_look = Animation::new(&COOL.hit);
        self.fiery_look = Animation::new(&FIERY.hit);
        self.lit = false;
        effects.push(Effect::Shake {
            direction,
            seconds: Self::SHAKE_TIME,
        });
        effects.push(Effect::Ripple(self.position));
        effects.push(Effect::Particles {
            kind: Particle::Launch,
            count: 12,
            at: self.position + direction * 12.0,
            spread: 3.0,
            angle: direction.y.atan2(direction.x),
        });
        false
    }

    fn update(&mut self, clock: f32, delta: f32, random: &mut Random, effects: &mut Vec<Effect>) {
        let step = wide(TAU) * wide(Self::SWAYS_PER_SECOND) * wide(delta);
        self.set_sway((wide(self.sway) + step) as f32);
        self.cool_look.update(delta, random);
        self.fiery_look.update(delta, random);
        if let Some(patrol) = &mut self.patrol {
            patrol.left -= delta;
            let left = (wide(patrol.left.max(0.0)) / wide(Self::PATROL_TIME)) as f32;
            let eased = cube_in_out((1.0 - wide(left)) as f32);
            let (from, to) = match patrol.back {
                false => (patrol.from, patrol.to),
                true => (patrol.to, patrol.from),
            };
            self.anchor = vec2(lerp(from.x, to.x, eased), lerp(from.y, to.y, eased));
            if patrol.left <= 0.0 {
                patrol.left = Self::PATROL_TIME;
                patrol.back = !patrol.back;
            }
        }
        self.recoil.update(delta);
        if self.off_timer > 0.0 {
            self.off_timer -= delta;
            if self.off_timer <= 0.0 {
                self.cool_look = Animation::new(&COOL.on);
                self.fiery_look = Animation::new(&FIERY.on);
                self.lit = true;
                if !self.fiery {
                    // It has yet to sway on in this tick.
                    effects.push(Effect::Sound {
                        event: "event:/game/06_reflection/pinballbumper_reset",
                        position: self.position,
                    });
                }
            }
        } else if calc::scene_interval(clock, delta, 0.05) {
            let angle = (wide(fraction(random)) * wide(TAU)) as f32;
            let (kind, reach, heading) = if self.fiery {
                (Particle::FireAmbience, 12.0, -FRAC_PI_2)
            } else {
                (Particle::Ambience, 8.0, angle)
            };
            // What the particle takes: its place, size, flight and spin.
            for _ in 0..7 {
                random.next();
            }
            effects.push(Effect::Particles {
                kind,
                count: 1,
                at: self.position + vec2(angle.cos(), angle.sin()) * reach,
                spread: 2.0,
                angle: heading,
            });
        }
        self.settle();
    }
}

impl Recoil {
    fn update(&mut self, delta: f32) {
        if self.left <= 0.0 {
            return;
        }
        let turn = wide((wide(TAU) * wide(Bumper::RECOILS_PER_SECOND)) as f32);
        self.angle = (wide(self.angle) + turn * wide(delta)) as f32;
        let step = wide(1.0 / Bumper::RECOIL_TIME) * wide(delta);
        self.left = ((wide(self.left) - step) as f32).max(0.0);
        self.value = (wide(wide(self.angle).cos() as f32) * wide(self.left)) as f32;
    }
}

/// The wheels stay at `home` while the roof and hood move together.
#[derive(Clone, Debug)]
pub struct IntroCar {
    pub platform: PlatformId,
    pub home: Vec2,
    /// Pavement tiles and the two barriers only exist in the Prologue.
    pub pavement: Vec<u32>,
    had_rider: bool,
    pub(crate) player_rider: bool,
}

impl IntroCar {
    fn new(world: &mut solids::World, home: Vec2, road: Option<i32>, random: &mut Random) -> Self {
        let (x, y) = (home.x as i32, home.y as i32);
        let roof = solids::Rect::new(x - 15, y - 17, 25, 4);
        let hood = solids::Rect::new(x + 8, y - 11, 19, 4);
        let platform = world.add_stepped_one_way(roof, hood);
        world.set_surface_sound(platform, 2);
        let mut pavement = Vec::new();
        if let Some(left) = road {
            let width = x - left - 48;
            let pavement_platform = world.add_solid(solids::Rect::new(left, y, width, TILE_SIZE));
            world.set_surface_sound(pavement_platform, 1);
            world.set_surface_sound_priority(pavement_platform, 10);
            let columns = width / TILE_SIZE;
            pavement.extend((0..columns - 2).map(|_| random.below(2) as u32));
            pavement.extend([2, 3]);
        }
        Self {
            platform,
            home,
            pavement,
            had_rider: false,
            player_rider: false,
        }
    }

    pub fn position(&self, world: &solids::World) -> Vec2 {
        let roof = world.platform(self.platform).unwrap().rect;
        vec2(self.home.x, (roof.y + 17) as f32)
    }

    fn update(
        &mut self,
        mover: &mut Mover,
        actors: &mut [&mut solids::Actor],
        holds_object: bool,
    ) {
        let platform = mover.platform(self.platform);
        platform.lift_speed = [0.0; 2];
        let platform = mover.world.platform(self.platform).unwrap();
        self.player_rider = mover.player.as_ref().is_some_and(|p| p.is_riding_jump_through(platform));
        let occupied = self.player_rider || holds_object
            || actors.iter().any(|actor| actor.is_riding(mover.world, self.platform));
        let y = self.position(mover.world).y;
        if y > self.home.y && (!occupied || y > self.home.y + 1.0) {
            mover.move_down(self.platform, -10.0 * mover.delta, actors);
        }
        if self.position(mover.world).y <= self.home.y && !self.had_rider && occupied {
            mover.move_down(self.platform, 2.0, actors);
        }
        if self.had_rider && !occupied {
            mover.sound("event:/game/00_prologue/car_up", self.position(mover.world));
        }
        self.had_rider = occupied;
    }
}

// Sinking platforms

/// A one-way platform that sinks under the player, faster if they duck, and
/// rises again without them.
#[derive(Clone, Debug)]
pub struct SinkingPlatform {
    pub id: i32,
    pub platform: PlatformId,
    /// How far to draw it from its place, while it shakes.
    pub shake: Vec2,
    start_y: f32,
    /// The bottom of the room, where its line ends.
    floor: f32,
    speed: f32,
    /// Until it notices that the player has left.
    rise_timer: f32,
    shake_timer: f32,
    /// The loop that plays.
    sound: Option<&'static str>,
}

impl SinkingPlatform {
    /// It lies between the player, at 0, and the walls.
    pub const DEPTH: i32 = 1;
    pub const LINE_DEPTH: i32 = 9001;
    /// Draw it as a moving platform, from the four tiles of this image: 0 is the
    /// left end, 1 fills, 3 is the right end, and 2 goes over the middle.
    pub const IMAGE: &'static str = "objects/woodPlatform/default";
    /// The original's number for how it sounds underfoot.
    pub const SURFACE: i32 = 15;
    pub const LINE_EDGE: [u8; 3] = [0x2a, 0x19, 0x23];
    pub const LINE_INNER: [u8; 3] = [0x16, 0x0b, 0x12];

    const SINK_LOOP: &'static str = "event:/game/03_resort/platform_vert_down_loop";
    const RISE_LOOP: &'static str = "event:/game/03_resort/platform_vert_up_loop";

    /// The line that it hangs on, which stays where it is: first the edge, then
    /// what goes over it. The latter pokes a pixel out of the room.
    pub fn line(&self, world: &solids::World) -> Option<[solids::Rect; 2]> {
        let rect = world.platform(self.platform)?.rect;
        let x = rect.x as f32 + rect.width as f32 / 2.0;
        let top = self.start_y + solids::ONE_WAY_HEIGHT as f32 / 2.0;
        // Both are cut to whole pixels, as the original's rectangles are.
        let part = |x: f32, y: f32, width| {
            solids::Rect::new(x as i32, y as i32, width, (self.floor - top) as i32)
        };
        Some([part(x - 1.0, top, 3), part(x, top + 1.0, 1)])
    }

    fn update(&mut self, mover: &mut Mover, clock: f32, random: &mut Random) {
        let delta = mover.delta;
        self.update_shake(clock, delta, random);
        let (rect, exact) = {
            let platform = mover.platform(self.platform);
            platform.lift_speed = [0.0; 2];
            (
                platform.rect,
                platform.rect.y as f32 + platform.remainder[1],
            )
        };
        let at = vec2(rect.x as f32, rect.y as f32);
        // `None` without a rider, or whether they duck.
        let rider = mover
            .player
            .as_ref()
            .filter(|player| player.is_riding_jump_through(to_player(rect)))
            .map(|player| player.is_ducking());
        if let Some(ducks) = rider {
            if self.rise_timer <= 0.0 {
                if exact <= self.start_y {
                    mover.sound("event:/game/03_resort/platform_vert_start", at);
                }
                self.shake_timer = 0.15;
            }
            self.rise_timer = 0.1;
            let most = if ducks { 60.0 } else { 30.0 };
            self.speed = approach(self.speed, most, 400.0 * delta);
        } else if self.rise_timer > 0.0 {
            self.rise_timer -= delta;
            self.speed = approach(self.speed, 45.0, 600.0 * delta);
        } else {
            self.speed = approach(self.speed, -50.0, 400.0 * delta);
        }

        let mut parameters = Vec::new();
        if self.speed > 0.0 {
            self.sound = Some(Self::SINK_LOOP);
            let ducks = rider == Some(true);
            parameters.push(("ducking", f32::from(u8::from(ducks))));
            mover.move_down(self.platform, self.speed * delta, &mut []);
        } else if self.speed < 0.0 && exact > self.start_y {
            self.sound = Some(Self::RISE_LOOP);
            let to = approach(exact, self.start_y, -self.speed * delta);
            mover.move_down(self.platform, to - exact, &mut []);
            let platform = mover.platform(self.platform);
            if platform.rect.y as f32 + platform.remainder[1] <= self.start_y {
                let at = vec2(at.x, platform.rect.y as f32);
                self.sound = None;
                mover.effects.push(Effect::SoundLoop {
                    entity_id: self.id,
                    event: None,
                    position: at,
                    parameters: Vec::new(),
                });
                mover.sound("event:/game/03_resort/platform_vert_end", at);
                self.shake_timer = 0.1;
            }
        }
        if self.sound.is_some() {
            mover.effects.push(Effect::SoundLoop {
                entity_id: self.id,
                event: self.sound,
                position: at,
                parameters,
            });
        }
    }

    fn update_shake(&mut self, clock: f32, delta: f32, random: &mut Random) {
        if self.shake_timer <= 0.0 {
            return;
        }
        self.shake_timer -= delta;
        if self.shake_timer <= 0.0 {
            self.shake = Vec2::ZERO;
        } else if calc::scene_interval(clock, delta, 0.05) {
            let mut offset = || [-1.0, -1.0, 0.0, 1.0, 1.0][random.below(5)];
            self.shake = vec2(offset(), offset());
        }
    }
}

// Wall boosters

/// A belt on a wall that carries a clinging player up. Iced, it is too slick to
/// climb instead.
#[derive(Clone, Debug)]
pub struct WallBooster {
    pub id: i32,
    /// Which way a player faces who clings to it.
    pub facing: Facing,
    pub iced: bool,
    x: i32,
    y: i32,
    height: i32,
    tiles: Vec<Animation>,
    /// Whether its loop plays, as far as the caller knows.
    hums: bool,
    /// How far down it hums: beside the player.
    hum_at: f32,
}

impl WallBooster {
    pub const DEPTH: i32 = 1999;
    const LOOP: &'static str = "event:/env/local/09_core/conveyor_idle";

    /// The area that the player has to touch.
    pub fn area(&self) -> Rect {
        let inset = match self.facing {
            Facing::Left => 0,
            Facing::Right => 6,
        };
        Rect::new(self.x + inset, self.y, 2, self.height)
    }

    /// The images to draw and where their top left goes, from top to bottom.
    ///
    /// Mirror them if it faces right. The original then turns the trimmed image
    /// round but leaves the space beside it as it is. To do the same with a
    /// scale of -1, put the origin at twice the sprite's `draw_offset` plus the
    /// width of its `clip`.
    pub fn images(&self) -> impl Iterator<Item = (Image, Vec2)> {
        let inset = match self.facing {
            Facing::Left => 0,
            Facing::Right => 4,
        };
        let x = (self.x + inset) as f32;
        self.tiles.iter().zip(0..).map(move |(tile, row)| {
            let y = self.y + row * TILE_SIZE;
            (tile.image(), vec2(x, y as f32))
        })
    }

    fn clips(&self, tile: usize) -> &'static BeltClips {
        let y = tile as i32 * TILE_SIZE;
        if y == 0 {
            &TOP
        } else if y + 2 * TILE_SIZE > self.height {
            &BOTTOM
        } else {
            &MIDDLE
        }
    }

    fn set_iced(&mut self, iced: bool) {
        self.iced = iced;
        for index in 0..self.tiles.len() {
            let clips = self.clips(index);
            let clip = if iced { &clips.ice } else { &clips.hot };
            if !self.tiles[index].plays(clip) {
                self.tiles[index] = Animation::new(clip);
            }
        }
    }

    fn follow(&mut self, player: Option<&Player>, effects: &mut Vec<Effect>) {
        if let Some(player) = player {
            let height = self.height as f32;
            let gone = player.center().y - self.y as f32;
            let part = (wide(gone * height) / wide(height * height)) as f32;
            self.hum_at = height * part.clamp(0.0, 1.0);
        }
        if self.hums || !self.iced {
            self.hum(effects);
        }
    }

    fn hum(&mut self, effects: &mut Vec<Effect>) {
        self.hums = !self.iced;
        effects.push(Effect::SoundLoop {
            entity_id: self.id,
            event: self.hums.then_some(Self::LOOP),
            position: vec2(self.x as f32, self.y as f32 + self.hum_at),
            parameters: Vec::new(),
        });
    }
}

// Moving a platform with its rider

impl crate::player::JumpThrough for &solids::Platform {
    fn top(self) -> i32 {
        self.rect.y
    }

    fn overlaps(self, area: Rect) -> bool {
        solids::Platform::overlaps(self, to_solids(area))
    }
}

/// The platforms as the player sees them while one moves them. Only collision
/// matters then, so everything else keeps its default.
struct Solids<'a>(&'a solids::World);

impl World for Solids<'_> {
    fn bounds(&self) -> Rect {
        Rect::default()
    }

    fn solid_in(&self, area: Rect) -> Option<SolidId> {
        self.0.solid_at(to_solids(area)).map(|_| SolidId(0))
    }

    fn solid(&self, _: SolidId) -> Option<Solid> {
        None
    }

    fn jump_through_below(&self, hitbox: Rect, distance: i32) -> bool {
        let from = to_solids(hitbox);
        self.0.one_way_entered(from, from.offset(0, distance)).is_some()
    }

    fn jump_throughs_in(&self, area: Rect) -> Vec<Rect> {
        self.0
            .one_ways_at(to_solids(area))
            .map(|platform| to_player(platform.rect))
            .collect()
    }
}

fn to_player(rect: solids::Rect) -> Rect {
    Rect::new(rect.x, rect.y, rect.width, rect.height)
}

fn to_solids(rect: Rect) -> solids::Rect {
    solids::Rect::new(rect.x, rect.y, rect.width, rect.height)
}

struct Mover<'a> {
    world: &'a mut solids::World,
    player: Option<&'a mut Player>,
    effects: &'a mut Vec<Effect>,
    delta: f32,
}

impl Mover<'_> {
    fn platform(&mut self, id: PlatformId) -> &mut solids::Platform {
        self.world
            .platform_mut(id)
            .expect("the platforms last as long as their room")
    }

    fn sound(&mut self, event: &'static str, position: Vec2) {
        self.effects.push(Effect::Sound { event, position });
    }

    fn move_down(&mut self, id: PlatformId, amount: f32, actors: &mut [&mut solids::Actor]) {
        let from = self.platform(id).clone();
        let speed = amount / self.delta;
        // One-way platforms can carry, but never crush, the other actors.
        let crushed = self.world.move_platform(id, Axis::Y, amount, speed, actors);
        debug_assert!(crushed.is_empty());
        let platform = self.platform(id);
        let pixels = platform.rect.y - from.rect.y;
        if pixels == 0 {
            return;
        }
        let lift = vec2(0.0, platform.lift_speed[1]);
        // It must not get in the way of a player it moves.
        platform.collidable = false;
        if let Some(player) = &mut self.player {
            player.jump_through_moved(&mut Solids(self.world), &from, (0, pixels), lift);
        }
        self.platform(id).collidable = true;
    }
}

// The room

/// What [`Movers::load`] needs to know about the session.
#[derive(Clone, Copy, Debug, Default)]
pub struct Setup<'a> {
    /// The chapter's number.
    pub area: usize,
    pub core_mode: CoreMode,
    /// Whether the player walks in from another room, rather than appearing.
    pub walks_in: bool,
    /// The session's `do_not_load`.
    pub gone: &'a [EntityId],
    /// The session's flag `disable_lightning`.
    pub lightning_off: bool,
}

/// What decides how a bumper treats the player.
#[derive(Clone, Copy)]
struct Rules {
    area: usize,
    invincible: bool,
}

/// One room's bumpers, sinking platforms, cars and wall boosters.
#[derive(Clone)]
pub struct Movers {
    area: usize,
    bumpers: Vec<Bumper>,
    platforms: Vec<SinkingPlatform>,
    cars: Vec<IntroCar>,
    boosters: Vec<WallBooster>,
    /// Bumpers and the wind share the player's depth, and there the original
    /// moves whoever got that depth first. That is the player only if they walked
    /// in, and only until something draws them at another depth for a while.
    player_leads: bool,
    conveyor_plays: bool,
    /// Whether the player already clung to a wall at the last tick.
    was_climbing: bool,
    /// Where they were before their update, which is where a belt sounds.
    player_at: Vec2,
    /// How long the coming tick is.
    step: f32,
}

impl Default for Movers {
    /// Those of a room without any.
    fn default() -> Movers {
        Movers {
            area: 0,
            bumpers: Vec::new(),
            platforms: Vec::new(),
            cars: Vec::new(),
            boosters: Vec::new(),
            player_leads: false,
            conveyor_plays: false,
            was_climbing: false,
            player_at: Vec2::ZERO,
            step: DELTA,
        }
    }
}

impl Movers {
    /// Shows what moves: see [`crate::motion`].
    pub(crate) fn moves(&mut self, tour: &mut Tour) {
        tour.all("bumper", self.bumpers.iter_mut().map(|bumper| &mut bumper.position));
    }

    /// Loads `room` and adds its sinking platforms to `world`.
    pub fn load(room: &Room, setup: Setup, world: &mut solids::World) -> Movers {
        let mut movers = Movers {
            area: setup.area,
            player_leads: setup.walks_in,
            ..Movers::default()
        };
        // The game seeds each room's random sequence with its name.
        let mut random = Random::new(room.name.encode_utf16().map(i32::from).sum());
        let making = Making {
            area: setup.area,
            room: &room.name,
            lightning_off: setup.lightning_off,
        };
        let fiery = setup.core_mode == CoreMode::Hot;
        let is_there = |entity: &&Entity| {
            let mut gone = setup.gone.iter();
            !gone.any(|gone| gone.id == entity.id && gone.level == room.name)
        };
        for entity in room.entities.iter().filter(is_there) {
            let position = place(room, entity.position);
            let mut own = random.clone();
            pass_over(entity, making, &mut random);
            match entity.name.as_str() {
                "bigSpinner" => {
                    let node = entity.nodes.first().map(|node| place(room, *node));
                    let bumper = Bumper::new(entity.id, position, node, fiery, &mut own);
                    movers.bumpers.push(bumper);
                }
                "introCar" => {
                    let road = (setup.area == 0).then_some(room.bounds.x);
                    movers.cars.push(IntroCar::new(world, position, road, &mut own));
                }
                "sinkingPlatform" => {
                    let platform =
                        world.add_one_way(position.x as i32, position.y as i32, entity.width);
                    world.set_surface_sound(platform, SinkingPlatform::SURFACE);
                    movers.platforms.push(SinkingPlatform {
                        id: entity.id,
                        platform,
                        shake: Vec2::ZERO,
                        start_y: position.y,
                        floor: (room.bounds.y + room.bounds.height) as f32,
                        speed: 0.0,
                        rise_timer: 0.0,
                        shake_timer: 0.0,
                        sound: None,
                    });
                }
                "wallBooster" => {
                    let flag = |key| entity.attributes.bool(key).unwrap_or(false);
                    let left = flag("left");
                    let mut booster = WallBooster {
                        id: entity.id,
                        facing: if left { Facing::Left } else { Facing::Right },
                        iced: false,
                        x: position.x as i32,
                        y: position.y as i32,
                        height: entity.height,
                        tiles: Vec::new(),
                        hums: false,
                        hum_at: 0.0,
                    };
                    let tiles = (entity.height + TILE_SIZE - 1) / TILE_SIZE;
                    booster.tiles = (0..tiles as usize)
                        .map(|tile| Animation::new(&booster.clips(tile).hot))
                        .collect();
                    booster.set_iced(setup.core_mode == CoreMode::Cold || flag("notCoreMode"));
                    movers.boosters.push(booster);
                }
                _ => {}
            }
        }
        movers
    }

    /// As [`Player::set_step`], for the same ticks.
    pub fn set_step(&mut self, seconds: f32) {
        self.step = seconds;
    }

    /// In the order the map lists them, as are the other two.
    pub fn bumpers(&self) -> &[Bumper] {
        &self.bumpers
    }

    pub fn platforms(&self) -> &[SinkingPlatform] {
        &self.platforms
    }

    pub fn cars(&self) -> &[IntroCar] {
        &self.cars
    }

    /// The car also carries debris and loose objects brought in from other rooms.
    pub(crate) fn update_cars(
        &mut self,
        world: &mut solids::World,
        player: Option<&mut Player>,
        actors: &mut [&mut solids::Actor],
        rides: impl Fn(&solids::Platform) -> bool,
        effects: &mut Vec<Effect>,
    ) {
        let mut mover = Mover { world, player, effects, delta: self.step };
        for car in &mut self.cars {
            let loaded = rides(mover.platform(car.platform));
            car.update(&mut mover, actors, loaded);
        }
    }

    pub fn boosters(&self) -> &[WallBooster] {
        &self.boosters
    }

    pub fn set_core_mode(&mut self, mode: CoreMode) {
        for bumper in &mut self.bumpers {
            bumper.fiery = mode == CoreMode::Hot;
        }
        for booster in &mut self.boosters {
            booster.set_iced(mode == CoreMode::Cold);
        }
    }

    // Answers for the player's `World`

    /// For [`World::wall_booster_in`].
    pub fn wall_booster_in(&self, area: Rect, facing: Facing) -> bool {
        let mut boosters = self.boosters.iter();
        boosters.any(|it| it.facing == facing && it.area().overlaps(area))
    }

    /// For [`World::unclimbable_in`]. Ice does not rule out wall jumps, so with
    /// `edge` there is never any.
    pub fn unclimbable_in(&self, area: Rect, edge: bool) -> bool {
        let mut boosters = self.boosters.iter();
        !edge && boosters.any(|it| it.iced && it.area().overlaps(area))
    }

    /// Whether the player stands on a sinking platform, where they cannot
    /// collect berries. `hitbox` is theirs.
    pub fn safe_ground_blocked(&self, world: &solids::World, hitbox: Rect) -> bool {
        let below = to_solids(hitbox.offset(0, 1));
        world.solid_at(below).is_none()
            && world
                .one_way_entered(to_solids(hitbox), below)
                .is_some_and(|found| {
                    let mut platforms = self.platforms.iter();
                    platforms.any(|it| found == solids::Surface::Platform(it.platform))
                })
    }

    // The tick

    /// Whether the player moves before whatever shares their depth. Ask before
    /// they move, as a new depth counts from the next tick on.
    pub fn player_leads(&mut self, player: &Player) -> bool {
        self.player_leads &= !matches!(
            player.state(),
            State::DreamDash | State::CassetteFlight | State::Respawn | State::SummitLand
        );
        self.player_leads
    }

    /// Runs what comes before the player's update. `player` is `None` while
    /// they are dead. `clock` is how long the level has run, across rooms,
    /// counting this tick, and `random` is the level's stream.
    #[must_use]
    pub fn before_player(
        &mut self,
        world: &mut solids::World,
        mut player: Option<&mut Player>,
        clock: f32,
        random: &mut Random,
    ) -> Vec<Effect> {
        let mut effects = Vec::new();
        for booster in &mut self.boosters {
            booster.follow(player.as_deref(), &mut effects);
            for tile in &mut booster.tiles {
                tile.update(self.step, random);
            }
        }
        let mut mover = Mover {
            world,
            player: player.as_deref_mut(),
            effects: &mut effects,
            delta: self.step,
        };
        for platform in &mut self.platforms {
            platform.update(&mut mover, clock, random);
        }
        if let Some(player) = &player {
            self.player_at = player.place();
        }
        if let Some(player) = player {
            self.player_leads(player);
        }
        if !self.player_leads {
            self.update_bumpers(clock, random, &mut effects);
        }
        effects
    }

    /// Lets the player run into bumpers. With `invincible`, the assist option,
    /// fire does nothing.
    #[must_use]
    pub fn touch<W: World>(
        &mut self,
        world: &mut W,
        player: &mut Player,
        input: &PlayerInput,
        invincible: bool,
    ) -> Vec<Effect> {
        let mut effects = Vec::new();
        let rules = Rules {
            area: self.area,
            invincible,
        };
        player.touch(|player| {
            for bumper in &mut self.bumpers {
                if bumper.touches(player.hitbox())
                    && bumper.hit(world, player, input, rules, &mut effects)
                {
                    break;
                }
            }
        });
        effects
    }

    /// Runs what comes after the player's update.
    #[must_use]
    pub fn update(&mut self, clock: f32, random: &mut Random) -> Vec<Effect> {
        let mut effects = Vec::new();
        if self.player_leads {
            self.update_bumpers(clock, random, &mut effects);
        }
        // Those that the player has just turned hot or cold.
        for booster in &mut self.boosters {
            if booster.hums == booster.iced {
                booster.hum(&mut effects);
            }
        }
        effects
    }

    /// Runs while the player walks in from another room. Only the hum of the
    /// belts moves.
    #[must_use]
    pub fn update_transition(&mut self, player: &Player) -> Vec<Effect> {
        let mut effects = Vec::new();
        for booster in &mut self.boosters {
            booster.follow(Some(player), &mut effects);
        }
        effects
    }

    /// The sound of a belt that carries the player. Call this after their
    /// update, with whether a belt last carried them.
    #[must_use]
    pub fn carry_sound(&mut self, was_carried: bool, player: &Player) -> Option<Effect> {
        // As they take hold of a wall, that still tells of the last one.
        let climbs = player.state() == State::Climb;
        let playing = climbs && self.was_climbing && was_carried;
        self.was_climbing = climbs;
        let was_playing = std::mem::replace(&mut self.conveyor_plays, playing);
        (playing || was_playing).then_some(Effect::Conveyor {
            playing,
            position: self.player_at,
        })
    }

    fn update_bumpers(&mut self, clock: f32, random: &mut Random, effects: &mut Vec<Effect>) {
        for bumper in &mut self.bumpers {
            bumper.update(clock, self.step, random, effects);
        }
    }
}

/// Turns a point of the map file into a place in the world.
fn place(room: &Room, point: maps::Point) -> Vec2 {
    vec2(
        room.bounds.x as f32 + point.x,
        room.bounds.y as f32 + point.y,
    )
}

/// Farewell's number, the only chapter with lightning, fish and floating blocks.
pub(crate) const FAREWELL: usize = 10;

/// What a room's entities have in common when they are made.
#[derive(Clone, Copy)]
pub(crate) struct Making<'a> {
    pub area: usize,
    pub room: &'a str,
    /// The session's flag `disable_lightning`.
    pub lightning_off: bool,
}

/// Uses up the random numbers that the original does when it makes an entity.
///
/// It makes a room's entities in map order on one random sequence, which starts
/// from the room's name. Where a bumper starts to sway and when a spinner looks
/// for the player are among those numbers, so they depend on every entity before
/// them. This covers all that come before one of those, or before a fish, a
/// floating block or lightning, in the game's maps. Those not listed use none.
/// Whoever wants the numbers of an entity takes them from a copy of `random`.
pub(crate) fn pass_over(entity: &Entity, making: Making, random: &mut Random) {
    let Making { area, room, lightning_off } = making;
    let flag = |key| entity.attributes.bool(key) == Some(true);
    let (columns, rows) = (entity.width / TILE_SIZE, entity.height / TILE_SIZE);
    let inner = (columns - 2).max(0) + (rows - 2).max(0);
    let is_dusty = area == 3 || area == 7 && room.starts_with("d-");
    // A dust creature's middle, sway, age, gaze, eyes and seed.
    const DUST: i32 = 6;
    let draws = match entity.name.as_str() {
        "lightning" if lightning_off && !flag("perLevel") => 0,
        "floatySpaceBlock" if flag("disableSpawnOffset") => 0,
        "bigSpinner" | "cloud" | "eyebomb" | "fallingBlock" | "finalBossFallingBlock"
        | "finalBossMovingBlock" | "floatySpaceBlock" | "infiniteStar" | "lightbeam"
        | "lightning" | "refill" => 1,
        "cliffside_flag" | "dreamBlock" => 2,
        "floatingDebris" | "moonCreature" => 3,
        "summitcloud" => 5,
        // These also look around by themselves.
        "spinner" if is_dusty => 1 + DUST + 2,
        "spinner" => 2,
        "rotateSpinner" | "trackSpinner" if area == 10 => 1,
        "rotateSpinner" | "trackSpinner" if is_dusty => DUST,
        // Its wave, and four numbers for each of ten cloths.
        "cliffflag" | "clothesline" => 41,
        // Its wave, and the end of each thread but the one it hangs by.
        "cobweb" => entity.nodes.len() as i32,
        // A look for each tile of the four sides.
        "crushBlock" => 2 * inner,
        // A column for each tile that is not at the left or right, a row for
        // each that is not at the top or bottom, for the hot and the cold look.
        "bounceBlock" => 2 * ((columns - 2).max(0) * rows + (rows - 2).max(0) * columns),
        // Five numbers for each ray of light under a surface.
        "water" => {
            let surfaces = 1 + i32::from(flag("hasBottom"));
            5 * surfaces * (f64::from(entity.width) * wide(0.2)) as i32
        }
        // A position for each particle.
        "seekerBarrier" => 2 * ((entity.width * entity.height + 15) / 16),
        "fireBarrier" | "iceBlock" => lava_draws(entity.width, entity.height),
        "risingLava" => lava_draws(400, 200),
        "sandwichLava" => 2 * lava_draws(400, 200),
        // Two for each place it retreats to. The strands come below.
        "tentacles" => 2 * (1 + entity.nodes.len() as i32),
        // How far away it is. The lines in a wide one come below.
        "bigWaterfall" => 1,
        _ => 0,
    };
    for _ in 0..draws {
        random.next();
    }
    if entity.name == "bigWaterfall" && entity.width > 16 {
        for _ in 0..random.below(entity.width as usize / 16) {
            random.next();
        }
    }
    if entity.name == "tentacles" {
        // Seven for each strand, the third of which is its width. Strands go on
        // until they fill 440 pixels.
        let mut filled = 0.0;
        for _ in 0..100 {
            if filled >= 440.0 {
                break;
            }
            random.next();
            random.next();
            filled += 4.0 + fraction(random) * 16.0;
            for _ in 0..4 {
                random.next();
            }
        }
    }
}

/// A wave, and four numbers for each bubble.
fn lava_draws(width: i32, height: i32) -> i32 {
    1 + 4 * (f64::from(width) * f64::from(height) * wide(0.005)) as i32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::{Controls, Inventory};
    use crate::solids::TileMap;

    const CLOCK: f32 = 0.01;

    fn player(x: i32, y: i32) -> Player {
        let inventory = Inventory {
            dashes: 1,
            refills: true,
        };
        Player::new((x, y), inventory)
    }

    fn room_with(bumper: Option<Bumper>, booster: Option<WallBooster>) -> Movers {
        Movers {
            bumpers: bumper.into_iter().collect(),
            boosters: booster.into_iter().collect(),
            ..Movers::default()
        }
    }

    fn bumper(fiery: bool) -> Bumper {
        Bumper::new(1, vec2(100.0, 100.0), None, fiery, &mut Random::new(7))
    }

    fn booster() -> WallBooster {
        let mut booster = WallBooster {
            id: 2,
            facing: Facing::Right,
            iced: false,
            x: 80,
            y: 40,
            height: 24,
            tiles: Vec::new(),
            hums: false,
            hum_at: 0.0,
        };
        booster.tiles = (0..3)
            .map(|tile| Animation::new(&booster.clips(tile).hot))
            .collect();
        booster
    }

    fn touch(movers: &mut Movers, player: &mut Player, invincible: bool) -> Vec<Effect> {
        let world = solids::World::new(TileMap::default());
        movers.touch(
            &mut Solids(&world),
            player,
            &PlayerInput::default(),
            invincible,
        )
    }

    fn sounds(effects: &[Effect]) -> Vec<&str> {
        let sound = |effect: &Effect| match effect {
            Effect::Sound { event, .. } => event.rsplit('/').next(),
            _ => None,
        };
        effects.iter().filter_map(sound).collect()
    }

    #[test]
    fn a_bumper_throws_once_and_is_off_for_36_ticks() {
        let mut movers = room_with(Some(bumper(false)), None);
        let mut world = solids::World::new(TileMap::default());
        let mut player = player(100, 92);
        let effects = touch(&mut movers, &mut player, false);
        assert_eq!(sounds(&effects), ["pinballbumper_hit"]);
        assert_eq!(player.state(), State::Launch);
        assert!(player.speed.y < -200.0);
        assert!(!movers.bumpers()[0].lit);

        let mut ticks = 0;
        while !movers.bumpers()[0].lit {
            assert_eq!(touch(&mut movers, &mut player, false), []);
            let _ = movers.before_player(&mut world, None, CLOCK, &mut Random::new(0));
            ticks += 1;
        }
        assert_eq!(ticks, 36);
        let again = touch(&mut movers, &mut player, false);
        assert_eq!(sounds(&again), ["pinballbumper_hit"]);
    }

    #[test]
    fn a_hot_bumper_kills_all_but_the_invincible() {
        let mut movers = room_with(Some(bumper(false)), None);
        let _ = touch(&mut movers, &mut player(100, 92), false);
        // It kills even while it is off.
        movers.set_core_mode(CoreMode::Hot);
        let mut player = player(100, 92);
        assert_eq!(touch(&mut movers, &mut player, true), []);
        let effects = touch(&mut movers, &mut player, false);
        let kills =
            |effect: &Effect| matches!(effect, Effect::Kill { direction } if direction.y < -0.9);
        assert!(effects.iter().any(kills));
        assert_eq!(player.state(), State::Normal, "the caller does the killing");
    }

    #[test]
    fn whoever_walks_in_moves_before_the_bumpers() {
        let mut world = solids::World::new(TileMap::default());
        for walks_in in [false, true] {
            let mut movers = room_with(Some(bumper(false)), None);
            movers.player_leads = walks_in;
            let start = movers.bumpers()[0].position;
            let _ = movers.before_player(&mut world, None, CLOCK, &mut Random::new(0));
            assert_eq!(movers.bumpers()[0].position == start, walks_in);
            let _ = movers.update(CLOCK, &mut Random::new(0));
            assert_ne!(movers.bumpers()[0].position, start);
        }
    }

    #[test]
    fn whoever_leaves_their_depth_moves_last_from_then_on() {
        let (at, walker) = ((100, 92), player(100, 92));
        let inventory = Inventory {
            dashes: 1,
            refills: true,
        };
        for elsewhere in [
            Player::respawning(at, inventory),
            Player::flying_in(at, 200, inventory),
        ] {
            let mut movers = Movers {
                player_leads: true,
                ..Movers::default()
            };
            assert!(movers.player_leads(&walker));
            assert!(!movers.player_leads(&elsewhere));
            assert!(!movers.player_leads(&walker), "back, but behind the others");
        }
    }

    #[test]
    fn a_platform_sinks_faster_under_a_duck_and_comes_back() {
        let mut sunk = Vec::new();
        for ducks in [false, true] {
            let mut world = solids::World::new(TileMap::default());
            let mut movers = Movers::default();
            movers.platforms.push(SinkingPlatform {
                id: 3,
                platform: world.add_one_way(88, 100, 24),
                shake: Vec2::ZERO,
                start_y: 100.0,
                floor: 180.0,
                speed: 0.0,
                rise_timer: 0.0,
                shake_timer: 0.0,
                sound: None,
            });
            let mut player = player(100, 100);
            let mut input = PlayerInput::default();
            let mut heard = Vec::new();
            for _ in 0..60 {
                let effects = movers.before_player(&mut world, Some(&mut player), CLOCK, &mut Random::new(0));
                heard.extend(sounds(&effects).into_iter().map(str::to_owned));
                input.update(&Controls {
                    down: f32::from(u8::from(ducks)),
                    ..Controls::default()
                });
                player.update(&mut Solids(&world), &mut input);
            }
            let id = movers.platforms()[0].platform;
            let top = world.platform(id).unwrap().rect.y;
            assert_eq!(player.position().1, top, "it carries the player");
            assert!(movers.safe_ground_blocked(&world, player.hitbox()));
            sunk.push(top - 100);
            for _ in 0..200 {
                let effects = movers.before_player(&mut world, None, CLOCK, &mut Random::new(0));
                heard.extend(sounds(&effects).into_iter().map(str::to_owned));
            }
            assert_eq!(world.platform(id).unwrap().rect.y, 100);
            assert_eq!(heard, ["platform_vert_start", "platform_vert_end"]);
        }
        assert!(sunk[0] > 20 && sunk[1] > sunk[0] * 3 / 2, "{sunk:?}");
    }

    #[test]
    fn only_ice_is_slick_and_only_for_climbing() {
        let mut movers = room_with(None, Some(booster()));
        let beside = Rect::new(80, 45, 8, 11);
        assert!(movers.wall_booster_in(beside, Facing::Right));
        assert!(!movers.wall_booster_in(beside, Facing::Left));
        assert!(!movers.unclimbable_in(beside, false));
        movers.set_core_mode(CoreMode::Cold);
        assert!(movers.wall_booster_in(beside, Facing::Right));
        assert!(movers.unclimbable_in(beside, false));
        assert!(!movers.unclimbable_in(beside, true));
        let images: Vec<Image> = movers.boosters()[0]
            .images()
            .map(|(image, _)| image)
            .collect();
        assert_eq!(
            images,
            [
                ("objects/wallBooster/iceTop", 0),
                ("objects/wallBooster/iceMid", 0),
                ("objects/wallBooster/iceBottom", 0)
            ]
        );
    }

    #[test]
    fn lava_leaves_out_the_bubble_that_rounding_costs_it() {
        // 400 * 200 * 0.005 is 399.99999 in the original's arithmetic.
        assert_eq!(lava_draws(400, 200), 1 + 4 * 399);
    }
}
