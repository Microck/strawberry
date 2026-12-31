//! The Summit's six gems (`summitgem`) and the altar that trades them for its
//! crystal heart (`summitGemManager`), as in Celeste 1.4.
//!
//! [`SummitGems`] owns one room's. A dash breaks a gem, which counts for the
//! run and for the save. At the altar each gem breaks open one of six slots,
//! and the sixth brings the heart down to where the player can reach it. The
//! heart itself belongs to `collectibles.rs`.
//!
//! Load the room's gems with its other things. Each tick, unless the game is
//! frozen, a heart holds it still or a transition runs:
//!
//! 1. call [`SummitGems::before_player`];
//! 2. update the player, unless they are dead;
//! 3. call [`SummitGems::touch`];
//! 4. call [`SummitGems::update`].
//!
//! `delta` is the length of the tick: [`DELTA`] times every time rate in force,
//! [`SummitGems::time_rate`] among them, as they were when the tick began.
//!
//! On the way to another room, pass what [`SummitGems::leave`] gives on to the
//! next [`SummitGems::load`]. After a death, pass `None`.
//!
//! These change the player and the save directly, as the original's objects do.
//! What is left for the caller comes back as [`Effect`]s, in order.

use std::f32::consts::{FRAC_PI_2, TAU};

use crate::collectibles::Entry;
use crate::maps::{Entity, Point, Room};
use crate::player::{DELTA, MAX_STAMINA, Player, Rect, State, Vec2, World, vec2};
use crate::save::{AreaMode, EntityId, SaveData};
use crate::runtime::{Random, ease};

/// Every map entity name that [`SummitGems::load`] understands.
pub const HANDLED: [&str; 2] = [GEM, ALTAR];

const GEM: &str = "summitgem";
const ALTAR: &str = "summitGemManager";

/// How many gems there are, and slots at the altar.
const GEMS: usize = 6;
/// The images of a gem as it turns. All six have as many.
const GEM_FRAMES: usize = 14;
const GEM_IMAGES: [&str; GEMS] = [
    "collectables/summitgems/0/gem",
    "collectables/summitgems/1/gem",
    "collectables/summitgems/2/gem",
    "collectables/summitgems/3/gem",
    "collectables/summitgems/4/gem",
    "collectables/summitgems/5/gem",
];
const SLOT_IMAGES: [&str; GEMS] = [
    "collectables/summitgems/0/bg",
    "collectables/summitgems/1/bg",
    "collectables/summitgems/2/bg",
    "collectables/summitgems/3/bg",
    "collectables/summitgems/4/bg",
    "collectables/summitgems/5/bg",
];
const UNLOCK_SOUNDS: [&str; GEMS] = [
    "event:/game/07_summit/gem_unlock_1",
    "event:/game/07_summit/gem_unlock_2",
    "event:/game/07_summit/gem_unlock_3",
    "event:/game/07_summit/gem_unlock_4",
    "event:/game/07_summit/gem_unlock_5",
    "event:/game/07_summit/gem_unlock_6",
];
/// The colours of the shards.
const COLORS: [[u8; 3]; GEMS] = [
    [0x9e, 0xe9, 0xff],
    [0x54, 0xba, 0xff],
    [0x90, 0xff, 0x2d],
    [0xff, 0xd3, 0x00],
    [0xff, 0x60, 0x9d],
    [0xc5, 0xe1, 0xba],
];

/// How close to the altar the player wakes it.
const ALTAR_REACH: f32 = 64.0;
/// How far above the altar the heart comes to rest.
const HEART_HEIGHT: f32 = 16.0;

/// Something for the caller to do. All positions are in world pixels.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// Every sound here plays once, and goes on if the player leaves the room.
    Sound {
        event: &'static str,
        position: Vec2,
    },
    Rumble(Rumble),
    /// Shake the screen at random, for 0.3 seconds.
    Shake,
    /// Pause the game for this many seconds.
    Freeze(f32),
    /// Flash the screen white, with the player drawn over it.
    Flash,
    /// The burst of lines that `SlashFx.Burst` draws.
    Slash {
        position: Vec2,
        angle: f32,
    },
    /// Draw ten orbs out of this place, into the player.
    Orbs(Vec2),
    /// Emit one `SummitGem.P_Shatter` in front for each place and angle.
    Shards {
        color: [u8; 3],
        shards: Vec<(Vec2, f32)>,
    },
    /// Put the room's crystal heart here.
    MoveHeart(Point),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rumble {
    /// `Light`, for a short time.
    Light,
    /// `Medium`, for a medium time.
    Medium,
}

/// An image to draw around its middle, evenly scaled.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    /// Its prefix and frame in the gameplay atlas, for `Atlas::frame`.
    pub image: (&'static str, usize),
    pub at: Vec2,
    pub scale: f32,
    pub alpha: f32,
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

/// `from + by * amount`, rounded once.
fn add_product(from: f32, by: f32, amount: f32) -> f32 {
    (wide(from) + wide(by) * wide(amount)) as f32
}

fn cube_out(t: f32) -> f32 {
    ease::cube_out(t)
}

fn lerp(from: f32, to: f32, amount: f32) -> f32 {
    (wide(from) + (wide(to) - wide(from)) * wide(amount)) as f32
}

/// From 0 up to but not including 1.
fn fraction(random: &mut Random) -> f32 {
    (f64::from(random.next()) * (1.0 / f64::from(i32::MAX))) as f32
}

/// A damped cosine, for things that wobble when touched.
#[derive(Clone, Copy, Debug)]
struct Wiggler {
    decay: f32,
    turn: f32,
    /// Where in its turn it starts.
    start: f32,
    counter: f32,
    sine: f32,
    value: f32,
}

impl Wiggler {
    fn new(seconds: f32, frequency: f32, start: f32) -> Wiggler {
        Wiggler {
            decay: 1.0 / seconds,
            turn: TAU * frequency,
            start,
            counter: 0.0,
            sine: 0.0,
            value: 0.0,
        }
    }

    fn start(&mut self) {
        self.counter = 1.0;
        self.sine = self.start;
        self.value = if self.start == 0.0 { 1.0 } else { 0.0 };
    }

    fn update(&mut self, delta: f32) {
        if self.counter <= 0.0 {
            return;
        }
        self.sine = add_product(self.sine, self.turn, delta);
        self.counter = add_product(self.counter, -self.decay, delta).max(0.0);
        self.value = wide(self.sine).cos() as f32 * self.counter;
    }
}

/// Counts the images of a gem as it turns.
#[derive(Clone, Copy, Debug, Default)]
struct Spin {
    timer: f32,
    frame: usize,
}

impl Spin {
    fn update(&mut self, delta: f32, seconds_per_frame: f32) {
        self.timer += delta;
        if self.timer >= seconds_per_frame {
            self.timer -= seconds_per_frame;
            self.frame += 1;
        }
    }
}

// The gems

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GemState {
    Whole,
    /// Hit by a dash. It breaks in its own next update.
    Hit,
    /// Unseen, while it brings time back up to speed.
    Broken,
    Gone,
}

#[derive(Clone, Debug)]
struct Gem {
    id: EntityId,
    number: usize,
    position: Vec2,
    /// In the save from before the room was loaded, so it is drawn faint.
    is_ghost: bool,
    state: GemState,
    spin: Spin,
    swell: Wiggler,
    push: Wiggler,
    push_direction: Vec2,
    offset: Vec2,
    /// Seconds until a bounce sounds again.
    sound_delay: f32,
}

impl Gem {
    fn new(entity: &Entity, id: EntityId, position: Vec2, save: &SaveData) -> Option<Gem> {
        let number = usize::try_from(entity.attributes.int("gem").unwrap_or(0)).ok()?;
        (number < GEMS).then(|| Gem {
            id,
            number,
            position,
            is_ghost: save.summit_gems.is_some_and(|gems| gems[number]),
            state: GemState::Whole,
            spin: Spin::default(),
            swell: Wiggler::new(0.5, 4.0, 0.0),
            push: Wiggler::new(0.8, 2.0, FRAC_PI_2),
            push_direction: Vec2::ZERO,
            offset: Vec2::ZERO,
            sound_delay: 0.0,
        })
    }

    fn touch<W: World>(&mut self, world: &mut W, player: &mut Player, effects: &mut Vec<Effect>) {
        let at = self.position;
        let area = Rect::new(at.x as i32 - 6, at.y as i32 - 6, 12, 12);
        if self.state != GemState::Whole || !player.hurtbox().overlaps(area) {
            return;
        }
        if player.is_dash_attacking() {
            self.state = GemState::Hit;
            return;
        }
        let center = player.touch(|player| {
            player.point_bounce(world, at);
            player.center()
        });
        self.push.start();
        self.swell.start();
        let way = at - center;
        self.push_direction = if way == Vec2::ZERO {
            vec2(0.0, 1.0)
        } else {
            way * (1.0 / way.length())
        };
        effects.push(Effect::Rumble(Rumble::Medium));
        if self.sound_delay <= 0.0 {
            effects.push(Effect::Sound {
                event: "event:/game/general/crystalheart_bounce",
                position: at,
            });
            self.sound_delay = 0.1;
        }
    }

    fn look(&self) -> Look {
        Look {
            image: (GEM_IMAGES[self.number], self.spin.frame),
            at: self.position + self.offset,
            scale: add_product(1.0, self.swell.value, 0.3),
            alpha: if self.is_ghost { 0.5 } else { 1.0 },
        }
    }
}

// The altar

#[derive(Clone, Copy, Debug)]
enum AltarStep {
    Start,
    /// Waits for the player to come near.
    Asleep,
    /// Looks from this slot on for the next one to break.
    Next(usize),
    Spin(usize),
    Break(usize),
    CallHeart,
    PullHeart {
        from: Point,
        progress: f32,
    },
    Done,
}

/// One gem of the altar in its socket.
#[derive(Clone, Debug)]
struct Slot {
    position: Vec2,
    has_gem: bool,
    /// `None` while the gem lies still.
    spin: Option<Spin>,
    /// How far the gem has risen, as a negative height.
    rise: f32,
    shake: Vec2,
    glow: f32,
    /// Where the glow is, which trails the gem by nothing but its shaking.
    glow_rise: f32,
}

impl Slot {
    fn update(&mut self, delta: f32) {
        self.glow_rise = self.rise;
        if let Some(spin) = &mut self.spin {
            spin.update(delta, 0.05);
            if spin.frame >= GEM_FRAMES {
                self.spin = None;
            }
        }
    }
}

#[derive(Clone, Debug)]
struct Altar {
    position: Vec2,
    slots: Vec<Slot>,
    step: AltarStep,
    wait: f32,
    broken: usize,
}

impl Altar {
    fn new(position: Vec2, slots: Vec<Vec2>) -> Altar {
        let slot = |position| Slot {
            position,
            has_gem: true,
            spin: None,
            rise: 0.0,
            shake: Vec2::ZERO,
            glow: 0.0,
            glow_rise: 0.0,
        };
        Altar {
            position,
            slots: slots.into_iter().take(GEMS).map(slot).collect(),
            step: AltarStep::Start,
            wait: 0.0,
            broken: 0,
        }
    }

    fn pause(&mut self, seconds: f32, next: AltarStep) {
        self.wait = seconds;
        self.step = next;
    }

    /// Goes on until the scene waits for another tick, as a coroutine does.
    fn advance(
        &mut self,
        player: &Player,
        save: &SaveData,
        heart: Option<Point>,
        delta: f32,
        random: &mut Random,
        effects: &mut Vec<Effect>,
    ) {
        if self.wait > 0.0 {
            self.wait -= delta;
            return;
        }
        let session = save.session();
        loop {
            match self.step {
                AltarStep::Start if session.heart_gem => {
                    for slot in &mut self.slots {
                        slot.has_gem = false;
                    }
                    self.step = AltarStep::Done;
                }
                AltarStep::Start => self.step = AltarStep::Asleep,
                AltarStep::Asleep => {
                    let (x, y) = player.position();
                    let away = (vec2(x as f32, y as f32) - self.position).length();
                    if player.state() != State::Dead && away < ALTAR_REACH {
                        self.pause(0.5, AltarStep::Next(0));
                    }
                    return;
                }
                AltarStep::Next(index) if index == self.slots.len() => {
                    self.step = AltarStep::Done;
                    if self.broken >= GEMS
                        && let Some(heart) = heart
                    {
                        effects.push(Effect::Sound {
                            event: "event:/game/07_summit/gem_unlock_complete",
                            position: vec2(heart.x, heart.y),
                        });
                        self.pause(0.1, AltarStep::CallHeart);
                        return;
                    }
                }
                AltarStep::Next(index) => {
                    // Once the heart has been taken, only the gems of this very
                    // run count, so that every run has to find them again.
                    let normal = AreaMode::Normal as usize;
                    let had_heart = session.old_stats.as_ref();
                    let had_heart = had_heart.is_some_and(|stats| stats.modes[normal].heart_gem);
                    let is_saved = save.summit_gems.is_some_and(|gems| gems[index]);
                    if session.summit_gems[index] || (is_saved && !had_heart) {
                        effects.push(Effect::Sound {
                            event: UNLOCK_SOUNDS[index],
                            position: self.slots[index].position,
                        });
                        self.slots[index].spin = Some(Spin::default());
                        self.step = AltarStep::Spin(index);
                    } else {
                        self.step = AltarStep::Next(index + 1);
                    }
                }
                AltarStep::Spin(index) => {
                    let slot = &mut self.slots[index];
                    if slot.spin.is_none() {
                        self.pause(0.2, AltarStep::Break(index));
                        return;
                    }
                    slot.glow = approach(slot.glow, 1.0, delta * 3.0);
                    if slot.glow > 0.5 {
                        // The original's list, which seldom keeps it still.
                        let mut side = || [-1.0, -1.0, 0.0, 1.0, 1.0][random.below(5)];
                        slot.shake = vec2(side(), side());
                    }
                    slot.rise -= delta * 8.0;
                    return;
                }
                AltarStep::Break(index) => {
                    let slot = &mut self.slots[index];
                    slot.has_gem = false;
                    let at = slot.position;
                    let mut shard = || {
                        let mut side = || random.below(16) as f32 - 8.0;
                        let place = at + vec2(side(), side());
                        (place, fraction(random) * TAU)
                    };
                    let shards = (0..20).map(|_| shard()).collect();
                    let color = COLORS[index];
                    effects.extend([
                        Effect::Shake,
                        Effect::Rumble(Rumble::Light),
                        Effect::Shards { color, shards },
                    ]);
                    self.broken += 1;
                    self.pause(0.25, AltarStep::Next(index + 1));
                    return;
                }
                AltarStep::CallHeart => {
                    self.step = heart.map_or(AltarStep::Done, |from| {
                        self.pull_heart(from, 0.0, effects);
                        AltarStep::PullHeart {
                            from,
                            progress: 0.0,
                        }
                    });
                    return;
                }
                AltarStep::PullHeart { from, progress } => {
                    let progress = progress + delta;
                    self.step = if progress < 1.0 && heart.is_some() {
                        self.pull_heart(from, progress, effects);
                        AltarStep::PullHeart { from, progress }
                    } else {
                        AltarStep::Done
                    };
                    return;
                }
                AltarStep::Done => return,
            }
        }
    }

    fn pull_heart(&self, from: Point, progress: f32, effects: &mut Vec<Effect>) {
        let amount = cube_out(progress);
        effects.push(Effect::MoveHeart(Point {
            x: lerp(from.x, self.position.x, amount),
            y: lerp(from.y, self.position.y - HEART_HEIGHT, amount),
        }));
    }
}

/// The dark behind everything after a gem breaks. It outlasts the room.
#[derive(Clone, Copy, Debug)]
pub struct Darkness(f32);

/// The gems and the altar of one room.
#[derive(Clone)]
pub struct SummitGems {
    gems: Vec<Gem>,
    altar: Option<Altar>,
    darkness: Option<Darkness>,
    /// Whether the player joined the room's depth after the gems, and so
    /// updates after them and is drawn in front.
    gems_lead: bool,
    time_rate: f32,
    random: Random,
}

impl SummitGems {
    pub fn load(
        room: &Room,
        save: &SaveData,
        entry: Entry,
        darkness: Option<Darkness>,
    ) -> SummitGems {
        let place = |local: Point| {
            let (x, y) = (room.bounds.x as f32, room.bounds.y as f32);
            vec2(x + local.x, y + local.y)
        };
        let mut gems = Vec::new();
        let mut altar = None;
        for entity in &room.entities {
            let position = place(entity.position);
            match entity.name.as_str() {
                GEM => {
                    let id = EntityId::new(room.name.as_str(), entity.id);
                    if !save.session().do_not_load.contains(&id) {
                        gems.extend(Gem::new(entity, id, position, save));
                    }
                }
                ALTAR => {
                    let slots = entity.nodes.iter().copied().map(place).collect();
                    altar = Some(Altar::new(position, slots));
                }
                _ => {}
            }
        }
        SummitGems {
            gems,
            altar,
            darkness,
            gems_lead: entry == Entry::Spawn,
            time_rate: 1.0,
            // The original's generator is seeded by the clock. A fixed seed
            // keeps replays exact.
            random: Random::new(7),
        }
    }

    /// What goes on in the next room.
    pub fn leave(self) -> Option<Darkness> {
        self.darkness
    }

    /// Runs what comes before the player's update. A dead player still counts
    /// for a gem that they have broken.
    #[must_use]
    pub fn before_player(
        &mut self,
        player: &mut Player,
        save: &mut SaveData,
        delta: f32,
    ) -> Vec<Effect> {
        if let Some(Darkness(alpha)) = &mut self.darkness {
            *alpha = approach(*alpha, 0.0, delta * 0.5);
            if *alpha <= 0.0 {
                self.darkness = None;
            }
        }
        // These bring the player to the front. Coming back from there makes
        // them the newest at their depth, for as long as they are in the room.
        if matches!(player.state(), State::DreamDash | State::Respawn) {
            self.gems_lead = true;
        }
        let mut effects = Vec::new();
        if self.gems_lead {
            self.update_gems(player, save, delta, &mut effects);
        }
        effects
    }

    /// Lets the player touch the gems. Does nothing if they are dead or fly
    /// with a cassette.
    #[must_use]
    pub fn touch<W: World>(&mut self, world: &mut W, player: &mut Player) -> Vec<Effect> {
        let mut effects = Vec::new();
        if !matches!(player.state(), State::Dead | State::CassetteFlight) {
            for gem in &mut self.gems {
                gem.touch(world, player, &mut effects);
            }
        }
        effects
    }

    /// Runs what comes after the player's update. `heart` is where the room's
    /// crystal heart is, until it is gone for good.
    #[must_use]
    pub fn update(
        &mut self,
        player: &mut Player,
        save: &mut SaveData,
        heart: Option<Point>,
        delta: f32,
    ) -> Vec<Effect> {
        let mut effects = Vec::new();
        if !self.gems_lead {
            self.update_gems(player, save, delta, &mut effects);
        }
        if let Some(altar) = &mut self.altar {
            altar.advance(player, save, heart, delta, &mut self.random, &mut effects);
            for slot in &mut altar.slots {
                slot.update(delta);
            }
        }
        effects
    }

    fn update_gems(
        &mut self,
        player: &mut Player,
        save: &mut SaveData,
        delta: f32,
        effects: &mut Vec<Effect>,
    ) {
        for gem in &mut self.gems {
            gem.spin.update(delta, 0.08);
            gem.spin.frame %= GEM_FRAMES;
            gem.swell.update(delta);
            gem.push.update(delta);
            match gem.state {
                GemState::Whole | GemState::Gone => {}
                GemState::Hit => {
                    gem.state = GemState::Broken;
                    player.stamina = MAX_STAMINA;
                    save.collect_summit_gem(gem.number, gem.id.clone());
                    let position = gem.position;
                    let (x, y) = (wide(player.speed.x), wide(player.speed.y));
                    let angle = y.atan2(x) as f32;
                    let random = &mut self.random;
                    let mut side = || fraction(random) * 8.0 - 4.0;
                    let ways = [-FRAC_PI_2, FRAC_PI_2].into_iter();
                    let shards = ways
                        .flat_map(|way| [angle + way; 5])
                        .map(|angle| (position + vec2(side(), side()), angle))
                        .collect();
                    let color = COLORS[gem.number];
                    effects.extend([
                        Effect::Sound {
                            event: "event:/game/07_summit/gem_get",
                            position,
                        },
                        Effect::Shake,
                        Effect::Freeze(0.1),
                        Effect::Shards { color, shards },
                        Effect::Slash { position, angle },
                        Effect::Orbs(position),
                        Effect::Flash,
                    ]);
                    self.darkness = Some(Darkness(1.0));
                    self.time_rate = 0.5 + DELTA * 0.5;
                }
                // By the clock on the wall, or it would never get there.
                GemState::Broken if self.time_rate < 1.0 => self.time_rate += DELTA * 0.5,
                GemState::Broken => gem.state = GemState::Gone,
            }
            gem.sound_delay -= delta;
            gem.offset = gem.push_direction * gem.push.value * -8.0;
        }
    }

    /// How fast the game runs. A broken gem leaves it 0.8 percent above 1, as
    /// in the original, until the room is left or loaded again.
    pub fn time_rate(&self) -> f32 {
        self.time_rate
    }

    /// How dark it is behind everything, at depth 10100: the opacity of a black
    /// sheet over the whole view.
    pub fn darkness(&self) -> Option<f32> {
        // It shows from the tick after the gem breaks, once it has faded a bit.
        let alpha = self.darkness.map(|Darkness(alpha)| alpha);
        alpha.filter(|alpha| *alpha < 1.0)
    }

    /// Gems behind the player already had their turn and break on the next one.
    pub(crate) fn smashes_after_player(&self) -> usize {
        if self.gems_lead {
            return 0;
        }
        self.gems.iter().filter(|gem| gem.state == GemState::Hit).count()
    }

    /// Whether the gems are drawn behind the player, whose depth they share.
    pub fn is_behind_player(&self) -> bool {
        self.gems_lead
    }

    /// The gems to collect, at depth 0.
    pub fn gems(&self) -> impl Iterator<Item = Look> + '_ {
        let whole = |gem: &&Gem| matches!(gem.state, GemState::Whole | GemState::Hit);
        self.gems.iter().filter(whole).map(Gem::look)
    }

    /// The altar, at depth -10010 and so in front of the terrain: each socket
    /// with its gem, in the order to draw them.
    pub fn altar(&self) -> impl Iterator<Item = Look> + '_ {
        let slots = self.altar.iter().flat_map(|altar| &altar.slots);
        slots.enumerate().flat_map(|(index, slot)| {
            let socket = Look {
                image: (SLOT_IMAGES[index], 0),
                at: slot.position,
                scale: 1.0,
                alpha: 1.0,
            };
            let gem = slot.has_gem.then(|| Look {
                image: (GEM_IMAGES[index], slot.spin.map_or(0, |spin| spin.frame)),
                at: slot.position + (vec2(0.0, slot.rise) + slot.shake),
                scale: add_product(1.0, slot.glow, 0.1),
                alpha: 1.0,
            });
            [Some(socket), gem].into_iter().flatten()
        })
    }

    /// The bloom of the altar's gems: where, and how strong from 0 to 1. Its
    /// radius is 20.
    pub fn glows(&self) -> impl Iterator<Item = (Vec2, f32)> + '_ {
        let slots = self.altar.iter().flat_map(|altar| &altar.slots);
        slots
            .filter(|slot| slot.has_gem && slot.glow > 0.0)
            .map(|slot| (slot.position + vec2(0.0, slot.glow_rise), slot.glow))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::maps::{Attributes, Value};
    use crate::player::{Inventory, Solid, SolidId};
    use crate::save::{AreaKey, MapFacts, TheoSisterNames};

    /// Open air.
    struct Air;

    impl World for Air {
        fn bounds(&self) -> Rect {
            Rect::new(0, 0, 320, 180)
        }
        fn solid_in(&self, _: Rect) -> Option<SolidId> {
            None
        }
        fn solid(&self, _: SolidId) -> Option<Solid> {
            None
        }
        fn jump_throughs_in(&self, _: Rect) -> Vec<Rect> {
            Vec::new()
        }
    }

    fn save() -> SaveData {
        let names = TheoSisterNames {
            usual: "Alex",
            alternate: "Alexis",
        };
        let mut save = SaveData::new("Madeline", names);
        let map = MapFacts {
            start_level: "a",
            strawberries: 0,
        };
        let area = AreaKey::new(7, AreaMode::Normal);
        save.begin_session(area, None, map).unwrap();
        save
    }

    fn scene(gems: Vec<Gem>, altar: Option<Altar>) -> SummitGems {
        SummitGems {
            gems,
            altar,
            darkness: None,
            gems_lead: false,
            time_rate: 1.0,
            random: Random::new(1),
        }
    }

    fn player() -> Player {
        let inventory = Inventory {
            dashes: 2,
            refills: true,
        };
        Player::new((100, 100), inventory)
    }

    #[test]
    fn a_dash_takes_a_gem_and_slows_time_for_a_second() {
        let mut save = save();
        let id = EntityId::new("a", 5);
        let entity = Entity {
            name: GEM.into(),
            id: 5,
            position: Point::default(),
            width: 0,
            height: 0,
            origin: Point::default(),
            nodes: Vec::new(),
            attributes: Attributes(vec![("gem".into(), Value::Int(3))]),
        };
        let mut gem = Gem::new(&entity, id.clone(), vec2(100.0, 94.0), &save).unwrap();
        let mut player = player();

        // Without a dash it only throws the player off.
        let mut effects = Vec::new();
        gem.touch(&mut Air, &mut player, &mut effects);
        assert_eq!(gem.state, GemState::Whole);
        assert!(player.speed != Vec2::ZERO && save.summit_gems.is_none());

        gem.state = GemState::Hit;
        let mut room = scene(vec![gem], None);
        let effects = room.update(&mut player, &mut save, None, DELTA);
        assert!(effects.contains(&Effect::Freeze(0.1)));
        assert_eq!(room.gems().count(), 0);
        assert!(save.session().do_not_load.contains(&id));
        let only_the_fourth = [false, false, false, true, false, false];
        assert_eq!(save.session().summit_gems, only_the_fourth);
        assert_eq!(save.summit_gems, Some(only_the_fourth));

        let mut ticks = 0;
        while room.time_rate() < 1.0 {
            let _ = room.update(&mut player, &mut save, None, DELTA);
            ticks += 1;
        }
        assert_eq!(ticks, 60);
    }

    /// Which slots break for a player at the altar, and whether the heart comes.
    fn unlock(save: &mut SaveData) -> (Vec<usize>, bool) {
        let slots = (0..6).map(|slot| vec2(slot as f32 * 24.0, 90.0)).collect();
        let mut room = scene(Vec::new(), Some(Altar::new(vec2(100.0, 90.0), slots)));
        let mut heart = Point { x: 100.0, y: 0.0 };
        let (mut player, mut broken) = (player(), Vec::new());
        for _ in 0..600 {
            for effect in room.update(&mut player, save, Some(heart), DELTA) {
                match effect {
                    Effect::Sound { event, .. } => {
                        broken.extend(UNLOCK_SOUNDS.iter().position(|sound| *sound == event));
                    }
                    Effect::MoveHeart(to) => heart = to,
                    _ => {}
                }
            }
        }
        (broken, (heart.y - 74.0).abs() < 0.1)
    }

    #[test]
    fn gems_of_earlier_runs_open_the_altar_until_its_heart_is_taken() {
        let mut save = save();
        save.summit_gems = Some([true, true, false, true, true, true]);
        assert_eq!(unlock(&mut save), (vec![0, 1, 3, 4, 5], false));
        save.session_mut().summit_gems[2] = true;
        assert_eq!(unlock(&mut save), (vec![0, 1, 2, 3, 4, 5], true));

        let old = save.session_mut().old_stats.as_mut().unwrap();
        old.modes[0].heart_gem = true;
        assert_eq!(unlock(&mut save), (vec![2], false));
    }
}
