//! The wind of Celeste 1.4: how it builds up, gusts and pushes, the snowballs
//! that fly in it, and the snow, dust, flags and flowers that show it.
//!
//! Nothing here moves the player. [`Weather::blow`] says how far the wind blows
//! them, and the [`Effect`]s say what else to do, in order. The caller drives it
//! like this:
//!
//! ```ignore
//! let mut weather = Weather::new(&map, &atlas, &mut sample)?;
//! let entry = Entry::Start(triggers.room_wind());
//! weather.enter_room(room, entry, &atlas, &mut sample, &mut effects)?;
//! // Each tick, unless the game is paused or held still by a hit:
//! weather.before_player(delta, &around, &mut effects);
//! // Whoever came by a spawn is blown by `push` before their update. Whoever
//! // walked in is blown after it, and after their triggers and the camera.
//! let push = weather.blow(delta, &around, &mut effects);
//! // For the triggers' `Action::Wind` call `set_pattern`, for
//! // `Action::StartSnowballs` call `start_snowballs`. After the player's
//! // update, unless they are dead:
//! weather.touch(player.hurtbox(), &mut effects);
//! // Once the player and camera have moved:
//! weather.after_player(delta, &around, &mut sample, &mut effects);
//! ```
//!
//! A respawn calls `enter_room` after `after_player`, at the end of its tick.
//! In a room change the original waits for the tick after the one in which the
//! player leaves, then calls `enter_room` between `blow` and `after_player`,
//! with `Around::transitioning` set. It ends in the same place with
//! [`Weather::finish_transition`].
//!
//! The game computes in f64 and rounds to f32 whenever it stores or passes a
//! value. The code below does the same, so states match it bit for bit.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use crate::motion::Tour;
use crate::atlas::{self, Atlas, Image, Sprite};
use crate::maps::{Backdrop, Decal, Map, Point, Rect, Room};
use crate::player::{Vec2, vec2};
use crate::rooms::Body;
use crate::runtime::{Frame, HEIGHT, Random, WIDTH, calc};
use crate::triggers::WindPattern;

/// Pixels a second. The player moves at a tenth of the wind's speed.
const WEAK: f32 = 400.0;
const STRONG: f32 = 800.0;
const CRAZY: f32 = 1200.0;
const DOWN: f32 = 300.0;
const UP: f32 = -400.0;
const SPACE: f32 = -600.0;
/// How fast the wind changes, in pixels a second, each second.
const ACCELERATION: f32 = 1000.0;
const PUSH: f32 = 0.1;

const SNOWBALL_SPEED: f32 = 200.0;
/// Seconds between a snowball leaving the screen and the next one.
const SNOWBALL_RESET_TIME: f32 = 0.8;
/// The timer's value after a snowball could not start, so it soon tries again.
const SNOWBALL_RETRY_TIMER: f32 = 0.05;
/// No snowball starts when the player is this close to the room's right edge.
const SNOWBALL_MARGIN: i32 = 64;
const SNOWBALL_FRAMES: usize = 17;
/// The first image in which the snowball falls apart.
const SNOWBALL_BREAK: usize = 12;
const SNOWBALL_SPAWN_SOUND: &str = "event:/game/04_cliffside/snowball_spawn";
const SNOWBALL_HIT_SOUND: &str = "event:/game/04_cliffside/snowball_impact";
const SNOWBALL_BOUNCE_SOUND: &str = "event:/game/general/thing_booped";

/// The area over which the snow repeats.
const SNOW_LOOP: (f32, f32) = (640.0, 360.0);
const SNOWFLAKES: usize = 240;
const DUST_SPECKS: usize = 50;
const DUST_COLORS: [[u8; 3]; 3] = [[0x4c, 0xcc, 0xef], [0xf2, 0x43, 0xbd], [0x42, 0xf1, 0xdd]];

/// A source of numbers from 0 up to but not including 1: `NextDouble` of the
/// .NET generator, for a match with the game.
pub type Sample<'a> = &'a mut dyn FnMut() -> f64;

/// Something for the rest of the game to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// Call `Music::set_wind`, after the room's own ambience has started.
    Ambience {
        target: Vec2,
        strong: bool,
    },
    /// Play a sound once.
    Sound {
        event: &'static str,
        position: Point,
    },
    /// Play a sound that stays with [`Weather::snowball`] as it moves. It
    /// replaces the one before.
    SnowballSound {
        event: &'static str,
        position: Point,
    },
    StopSnowballSound,
    /// Call `Player::die`. The snowball breaks even if they cannot die.
    Kill {
        direction: Vec2,
    },
    /// Call `Player::bounce`.
    Bounce {
        from_y: f32,
    },
    /// Hold the game still for this many seconds, unless it already is for longer.
    Freeze(f32),
}

/// How the player comes into a room, with the wind to start there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Entry {
    /// `Triggers::room_wind`. The wind builds up from nothing.
    Start(WindPattern),
    /// `Triggers::room_wind`. The wind is at full strength at once.
    Respawn(WindPattern),
    /// `Triggers::arrival_wind`. The wind turns from that of the old room,
    /// whose flags and flowers stay until [`Weather::finish_transition`].
    Transition(WindPattern),
}

/// What the weather needs to know about the rest of the game.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Around {
    /// The player's hitbox, or `None` from the tick after they die.
    pub player: Option<Body>,
    /// The camera's top left corner, not rounded.
    pub camera: Point,
    /// A room change was under way when the tick began, even if it ends in it.
    pub transitioning: bool,
    /// The player held a strawberry seed when the tick began. Seeds that have
    /// just joined into a berry still count.
    pub seed_held: bool,
}

/// Where in the picture something belongs, from back to front.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    /// With the map's `backgrounds`.
    Background,
    /// Over the background decals, behind the player.
    BehindPlayer,
    /// With the foreground decals.
    BeforePlayer,
    /// With the map's `foregrounds`.
    Foreground,
}

#[derive(Clone)]
pub struct Weather {
    /// Speed of the wind, in pixels a second. Cutscenes may set it.
    pub wind: Vec2,
    controller: Controller,
    room: Rect,
    snowball: Option<Snowball>,
    snowball_waits: bool,
    scenery: Scenery,
    /// Of the room being left.
    old_scenery: Scenery,
    falls: Vec<Fall>,
    clock: f32,
    sway: f32,
    snow_sprite: Sprite,
    snowball_sprites: Vec<Sprite>,
}

impl Weather {
    /// Shows what moves: see [`crate::motion`].
    pub(crate) fn moves(&mut self, tour: &mut Tour) {
        tour.all("snowball", self.snowball.iter_mut().map(|ball| &mut ball.position));
        for (id, fall) in self.falls.iter_mut().enumerate() {
            let flakes: Vec<_> = match &mut fall.kind {
                FallKind::Snow(snow) => snow.flakes.iter_mut().collect(),
                FallKind::Dust(dust) => dust.specks.iter_mut().map(|it| &mut it.position).collect(),
            };
            let first = id * 10_000;
            for (index, flake) in flakes.into_iter().enumerate() {
                tour.with_id("weather", first + index, flake);
            }
        }
    }

    /// Sets up the snow and dust of a map. They live as long as the level.
    pub fn new(map: &Map, atlas: &Atlas, sample: Sample) -> Result<Weather, String> {
        let mut falls = Vec::new();
        for (layer, backdrops) in [
            (Layer::Background, &map.backgrounds),
            (Layer::Foreground, &map.foregrounds),
        ] {
            for backdrop in backdrops {
                let kind = match backdrop.name.to_ascii_lowercase().as_str() {
                    "windsnow" => FallKind::Snow(WindSnow::new(sample)),
                    "stardust" => FallKind::Dust(Stardust::new(sample)),
                    _ => continue,
                };
                falls.push(Fall::new(layer, backdrop, kind));
            }
        }
        let snowball_sprites = (0..SNOWBALL_FRAMES)
            .map(|index| find_frame(atlas, "danger/snowball", index))
            .collect::<Result<_, _>>()?;
        Ok(Weather {
            wind: Vec2::ZERO,
            controller: Controller::default(),
            room: Rect::default(),
            snowball: None,
            snowball_waits: false,
            scenery: Scenery::default(),
            old_scenery: Scenery::default(),
            falls,
            clock: 0.0,
            sway: 0.0,
            snow_sprite: find_frame(atlas, "particles/snow", 0)?,
            snowball_sprites,
        })
    }

    /// Loads a room. The game's flags and flowers share its generator with all
    /// other entities, so their phases match it only if `sample` does too.
    pub fn enter_room(
        &mut self,
        room: &Room,
        entry: Entry,
        atlas: &Atlas,
        sample: Sample,
        effects: &mut Vec<Effect>,
    ) -> Result<(), String> {
        let scenery = Scenery::load(room, atlas, self.wind.x, sample)?;
        let old_scenery = std::mem::replace(&mut self.scenery, scenery);
        self.room = room.bounds;
        for fall in &mut self.falls {
            fall.belongs = fall.rooms.include(&room.name);
        }
        if self.snowball.is_some() {
            effects.push(Effect::StopSnowballSound);
        }
        self.controller = Controller::default();
        match entry {
            Entry::Transition(pattern) => {
                self.old_scenery = old_scenery;
                self.controller.set_pattern(pattern, effects);
            }
            Entry::Start(pattern) | Entry::Respawn(pattern) => {
                self.finish_transition();
                self.controller.set_pattern(pattern, effects);
                if let Entry::Respawn(_) = entry {
                    // Gusts take their first step now rather than next tick.
                    self.controller.update_gusts(0.0, effects);
                    self.wind = self.controller.target;
                }
            }
        }
        Ok(())
    }

    /// Drops what was left of the old room once the player is in the new one.
    pub fn finish_transition(&mut self) {
        self.old_scenery = Scenery::default();
        self.snowball = None;
        self.snowball_waits = false;
        for fall in &mut self.falls {
            fall.is_visible = fall.belongs;
        }
    }

    /// Carries out `Action::Wind`. The pattern that already blows goes on.
    pub fn set_pattern(&mut self, pattern: WindPattern, effects: &mut Vec<Effect>) {
        self.controller.set_pattern(pattern, effects);
    }

    /// Carries out `Action::StartSnowballs`. The first comes on the next tick,
    /// and more follow until the player leaves the room or dies.
    pub fn start_snowballs(&mut self) {
        self.snowball_waits = self.snowball.is_none();
    }

    /// The first part of a tick: what is behind the player, and the snowball that
    /// the last tick has asked for.
    pub fn before_player(&mut self, delta: f32, around: &Around, effects: &mut Vec<Effect>) {
        if std::mem::take(&mut self.snowball_waits) {
            let mut snowball = Snowball {
                is_solid: true,
                ..Snowball::default()
            };
            snowball.reset(around, self.room, effects);
            self.snowball = Some(snowball);
        }
        // These are behind the player, so they see last tick's wind.
        for scenery in [&mut self.old_scenery, &mut self.scenery] {
            if !around.transitioning {
                scenery.update_flowers(true, self.wind.x, delta);
            }
            for flag in &mut scenery.flags {
                flag.update(self.wind.x, delta);
            }
        }
    }

    /// The wind's own tick. Returns how far it blows things, in pixels, if it
    /// does.
    pub fn blow(&mut self, delta: f32, around: &Around, effects: &mut Vec<Effect>) -> Option<Vec2> {
        self.controller.update(delta, around.seed_held, effects);
        self.wind = approach_point(self.wind, self.controller.target, ACCELERATION * delta);
        (self.wind != Vec2::ZERO && !around.transitioning).then(|| self.wind * PUSH * delta)
    }

    /// Lets the snowball hit the player, or the player jump on it. Not for
    /// players who are dead or in the long fall in Reflection.
    pub fn touch(&mut self, hurtbox: Body, effects: &mut Vec<Effect>) {
        if let Some(snowball) = &mut self.snowball {
            snowball.touch(hurtbox, effects);
        }
    }

    /// The last part of a tick.
    pub fn after_player(
        &mut self,
        delta: f32,
        around: &Around,
        sample: Sample,
        effects: &mut Vec<Effect>,
    ) {
        if !around.transitioning {
            self.scenery.update_flowers(false, self.wind.x, delta);
            if let Some(snowball) = &mut self.snowball {
                snowball.update(delta, around, self.room, effects);
            }
        }
        for fall in &mut self.falls {
            fall.update(self.wind, delta, around.transitioning, sample);
        }
        self.clock += delta;
        self.sway = (wide(self.clock).sin() + 1.0) as f32 / 2.0;
    }

    /// The speed the wind is heading for.
    pub fn target(&self) -> Vec2 {
        self.controller.target
    }

    pub fn pattern(&self) -> WindPattern {
        self.controller.pattern.unwrap_or_default()
    }

    /// The sideways wind that hanging wires swing in, which is never quite still.
    pub fn visual_wind(&self) -> f32 {
        self.wind.x + self.sway
    }

    pub fn snowball(&self) -> Option<&Snowball> {
        self.snowball.as_ref()
    }

    pub fn flags(&self) -> &[WindFlag] {
        &self.scenery.flags
    }

    pub fn flowers(&self) -> &[WindFlower] {
        &self.scenery.flowers
    }

    pub fn snow(&self) -> impl Iterator<Item = &WindSnow> {
        self.falls.iter().filter_map(|fall| match &fall.kind {
            FallKind::Snow(snow) => Some(snow),
            FallKind::Dust(_) => None,
        })
    }

    pub fn dust(&self) -> impl Iterator<Item = &Stardust> {
        self.falls.iter().filter_map(|fall| match &fall.kind {
            FallKind::Dust(dust) => Some(dust),
            FallKind::Snow(_) => None,
        })
    }

    /// The snow in front of the player, for the scenes that fade or move it.
    pub fn foreground_snow(&mut self) -> Option<&mut WindSnow> {
        self.falls.iter_mut().find_map(|fall| match &mut fall.kind {
            FallKind::Snow(snow) if fall.layer == Layer::Foreground => Some(snow),
            _ => None,
        })
    }

    /// `AscendManager.SetSnowAlpha` for the first foreground `windsnow` fall.
    pub(crate) fn set_foreground_snow_alpha(&mut self, alpha: f32) {
        if let Some(snow) = self.foreground_snow() {
            snow.alpha = alpha;
        }
    }

    /// Draws one authored backdrop fall, for the ordered backdrop list.
    pub(crate) fn draw_fall(
        &self,
        index: usize,
        frame: &mut Frame,
        textures: &[Image],
        camera: Point,
        dim: f32,
        fade_multiplier: f32,
    ) {
        let Some(fall) = self.falls.get(index) else {
            return;
        };
        if !fall.is_visible {
            return;
        }
        match &fall.kind {
            FallKind::Snow(snow) => {
                snow.draw(frame, textures, &self.snow_sprite, self.wind, camera, dim);
            }
            FallKind::Dust(dust) => dust.draw(frame, camera, dim, fade_multiplier),
        }
    }

    /// Draws one layer. `textures` are those of the gameplay atlas.
    pub fn draw(&self, layer: Layer, frame: &mut Frame, textures: &[Image], camera: Point) {
        for fall in self.falls.iter().filter(|fall| fall.layer == layer) {
            match &fall.kind {
                _ if !fall.is_visible => {}
                FallKind::Snow(snow) => {
                    snow.draw(frame, textures, &self.snow_sprite, self.wind, camera, 1.0);
                }
                FallKind::Dust(dust) => dust.draw(frame, camera, 1.0, 1.0),
            }
        }
        let view = vec2(-camera.x.floor(), -camera.y.floor());
        let is_behind = match layer {
            Layer::BehindPlayer => true,
            Layer::BeforePlayer => false,
            Layer::Background | Layer::Foreground => return,
        };
        for scenery in [&self.old_scenery, &self.scenery] {
            for flower in &scenery.flowers {
                if flower.is_behind == is_behind {
                    flower.draw(frame, textures, view);
                }
            }
            if is_behind {
                for flag in &scenery.flags {
                    flag.draw(frame, textures, view);
                }
            }
        }
        if let Some(snowball) = self.snowball.as_ref().filter(|_| !is_behind) {
            snowball.draw(frame, textures, &self.snowball_sprites, view);
        }
    }
}

// The wind itself

#[derive(Clone, Default)]
struct Controller {
    /// `None` until the room has set one.
    pattern: Option<WindPattern>,
    target: Vec2,
    gusts: Option<Gusts>,
}

/// A wind that comes and goes.
#[derive(Clone)]
struct Gusts {
    /// Target speed sideways and seconds to keep it, over and over.
    steps: &'static [(f32, f32)],
    next: usize,
    wait: f32,
}

impl Controller {
    fn set_pattern(&mut self, pattern: WindPattern, effects: &mut Vec<Effect>) {
        if self.pattern == Some(pattern) {
            return;
        }
        self.pattern = Some(pattern);
        self.gusts = None;
        let gusts = |steps| {
            Some(Gusts {
                steps,
                next: 0,
                wait: 0.0,
            })
        };
        // Each pattern sets one axis and leaves the other as it was, so going
        // from `Up` to `Left` blows both ways. Only `None` clears both.
        match pattern {
            WindPattern::None => self.target = Vec2::ZERO,
            WindPattern::Left => self.target.x = -WEAK,
            WindPattern::Right => self.target.x = WEAK,
            WindPattern::LeftStrong => self.target.x = -STRONG,
            WindPattern::RightStrong => self.target.x = STRONG,
            WindPattern::RightCrazy => self.target.x = CRAZY,
            WindPattern::Down => self.target.y = DOWN,
            WindPattern::Up => self.target.y = UP,
            WindPattern::Space => self.target.y = SPACE,
            WindPattern::LeftOnOff => self.gusts = gusts(&[(-STRONG, 3.0), (0.0, 3.0)]),
            WindPattern::RightOnOff => self.gusts = gusts(&[(STRONG, 3.0), (0.0, 3.0)]),
            WindPattern::LeftOnOffFast => self.gusts = gusts(&[(-STRONG, 2.0), (0.0, 2.0)]),
            WindPattern::RightOnOffFast => self.gusts = gusts(&[(STRONG, 2.0), (0.0, 2.0)]),
            WindPattern::Alternating => {
                self.gusts = gusts(&[(-WEAK, 3.0), (0.0, 2.0), (WEAK, 3.0), (0.0, 2.0)]);
            }
            WindPattern::LeftGemsOnly => {}
        }
        // The others say so once they pick a speed.
        if self.gusts.is_none() && pattern != WindPattern::LeftGemsOnly {
            self.announce(effects);
        }
    }

    fn update(&mut self, delta: f32, seed_held: bool, effects: &mut Vec<Effect>) {
        self.update_gusts(delta, effects);
        if self.pattern == Some(WindPattern::LeftGemsOnly) {
            self.target.x = if seed_held { -WEAK } else { 0.0 };
            self.announce(effects);
        }
    }

    fn update_gusts(&mut self, delta: f32, effects: &mut Vec<Effect>) {
        let Some(gusts) = &mut self.gusts else {
            return;
        };
        // The tick on which the wait runs out does nothing else.
        if gusts.wait > 0.0 {
            gusts.wait -= delta;
            return;
        }
        (self.target.x, gusts.wait) = gusts.steps[gusts.next];
        gusts.next = (gusts.next + 1) % gusts.steps.len();
        self.announce(effects);
    }

    fn announce(&self, effects: &mut Vec<Effect>) {
        effects.push(Effect::Ambience {
            target: self.target,
            // Up and down never count as strong, whatever blows sideways.
            strong: self.target.x.abs() >= STRONG
                && !matches!(
                    self.pattern,
                    Some(WindPattern::Down | WindPattern::Up | WindPattern::Space)
                ),
        });
    }
}

// Snowballs

/// The one snowball, which starts again from the right each time it has passed.
#[derive(Clone, Debug, Default)]
pub struct Snowball {
    pub position: Point,
    /// The height it bobs around.
    base_y: f32,
    bob: Wave,
    /// Whole, so it can hit the player.
    pub is_solid: bool,
    /// Index of its image. From [`SNOWBALL_BREAK`] on it falls apart.
    pub image: usize,
    image_timer: f32,
    reset_timer: f32,
}

impl Snowball {
    /// Starts again beside the screen, level with the player.
    fn reset(&mut self, around: &Around, room: Rect, effects: &mut Vec<Effect>) {
        let limit = (room.x + room.width - SNOWBALL_MARGIN) as f32;
        let Some(player) = around.player.filter(|body| body.x + body.width < limit) else {
            self.reset_timer = SNOWBALL_RETRY_TIMER;
            return;
        };
        self.position = Point {
            x: around.camera.x.floor() + WIDTH as f32 + 10.0,
            y: player.y + player.height / 2.0,
        };
        effects.push(Effect::SnowballSound {
            event: SNOWBALL_SPAWN_SOUND,
            position: self.position,
        });
        self.base_y = self.position.y;
        self.bob = Wave::default();
        self.is_solid = true;
        self.reset_timer = 0.0;
        // One that is still whole keeps spinning from the image it has.
        if self.image >= SNOWBALL_BREAK {
            self.image = 0;
            self.image_timer = 0.0;
        }
    }

    fn touch(&mut self, hurtbox: Body, effects: &mut Vec<Effect>) {
        let Point { x, y } = self.position;
        let area = |x, y, width, height| Body {
            x,
            y,
            width,
            height,
        };
        if !self.is_solid {
            return;
        }
        if overlaps(area(x - 5.0, y - 2.0, 12.0, 9.0), hurtbox) {
            effects.push(Effect::Kill {
                direction: vec2(-1.0, 0.0),
            });
            self.shatter(SNOWBALL_HIT_SOUND, effects);
        } else if overlaps(area(x - 6.0, y - 8.0, 16.0, 6.0), hurtbox) {
            effects.push(Effect::Freeze(0.1));
            effects.push(Effect::Bounce {
                from_y: y - 2.0 - 2.0,
            });
            self.shatter(SNOWBALL_BOUNCE_SOUND, effects);
        }
    }

    fn shatter(&mut self, event: &'static str, effects: &mut Vec<Effect>) {
        self.is_solid = false;
        self.image = SNOWBALL_BREAK;
        self.image_timer = 0.0;
        effects.push(Effect::Sound {
            event,
            position: self.position,
        });
    }

    fn update(&mut self, delta: f32, around: &Around, room: Rect, effects: &mut Vec<Effect>) {
        self.bob.update(0.5, delta);
        self.animate(delta);
        self.position.x = (wide(self.position.x) - wide(SNOWBALL_SPEED) * wide(delta)) as f32;
        self.position.y = (wide(self.base_y) + 4.0 * wide(self.bob.value)) as f32;
        if self.position.x < around.camera.x.floor() - 60.0 {
            self.reset_timer += delta;
            if self.reset_timer >= SNOWBALL_RESET_TIME {
                self.reset(around, room, effects);
            }
        }
    }

    fn animate(&mut self, delta: f32) {
        let is_whole = self.image < SNOWBALL_BREAK;
        let delay = if is_whole { 0.08 } else { 0.04 };
        self.image_timer += delta;
        if self.image_timer < delay {
            return;
        }
        self.image_timer -= delay;
        self.image = if is_whole {
            (self.image + 1) % SNOWBALL_BREAK
        } else {
            (self.image + 1).min(SNOWBALL_FRAMES - 1)
        };
    }

    fn draw(&self, frame: &mut Frame, textures: &[Image], sprites: &[Sprite], view: Vec2) {
        let sprite = &sprites[self.image];
        let stamp = Stamp {
            image: &textures[sprite.source],
            part: Part::whole(sprite),
            origin: (sprite.width as f32 / 2.0, sprite.height as f32 / 2.0),
            scale: Vec2 { x: 1.0, y: 1.0 },
            rotation: 0.0,
        };
        let at = vec2(self.position.x, self.position.y) + view;
        for x in [-1.0, 0.0, 1.0] {
            for y in [-1.0, 0.0, 1.0] {
                if (x, y) != (0.0, 0.0) {
                    stamp.draw(frame, at + vec2(x, y), [0, 0, 0, 255]);
                }
            }
        }
        stamp.draw(frame, at, [255; 4]);
    }
}

// Flags and flowers

#[derive(Clone, Default)]
struct Scenery {
    flags: Vec<WindFlag>,
    flowers: Vec<WindFlower>,
}

impl Scenery {
    fn load(room: &Room, atlas: &Atlas, wind: f32, sample: Sample) -> Result<Scenery, String> {
        let mut scenery = Scenery::default();
        let corner = vec2(room.bounds.x as f32, room.bounds.y as f32);
        let in_world = |at: Point| corner + vec2(at.x, at.y);
        for entity in room
            .entities
            .iter()
            .filter(|it| it.name == "cliffside_flag")
        {
            let index = entity.attributes.int("index").unwrap_or(0);
            let sprite = find_frame(atlas, "scenery/cliffside/flag", index as usize)?;
            let position = in_world(entity.position);
            let flag = WindFlag::new(position, sprite, wind, sample);
            scenery.flags.push(flag);
        }
        for (is_behind, decals) in [
            (false, &room.foreground_decals),
            (true, &room.background_decals),
        ] {
            for decal in decals.iter().filter(|decal| is_wind_flower(decal)) {
                scenery.flowers.push(WindFlower {
                    position: in_world(decal.position),
                    scale: vec2(decal.scale.x, decal.scale.y),
                    is_behind,
                    timer: sample() as f32,
                    strength: 1.0,
                    lean: 2.0,
                    sprite: find_frame(atlas, flower_name(decal), 0)?,
                });
            }
        }
        Ok(scenery)
    }

    fn update_flowers(&mut self, is_behind: bool, wind: f32, delta: f32) {
        for flower in &mut self.flowers {
            if flower.is_behind == is_behind {
                flower.update(wind, delta);
            }
        }
    }
}

fn flower_name(decal: &Decal) -> &str {
    decal.texture.trim_end_matches(|c: char| c.is_ascii_digit())
}

/// Whether [`Weather`] draws this decal, so that nothing else should.
pub fn is_wind_flower(decal: &Decal) -> bool {
    let name = flower_name(decal).to_ascii_lowercase();
    name.strip_prefix("decals/4-cliffside/flower_")
        .is_some_and(|kind| matches!(kind, "a" | "b" | "c" | "d"))
}

/// A `cliffside_flag`, cut into upright strips a pixel wide.
#[derive(Clone, Debug)]
pub struct WindFlag {
    position: Vec2,
    sprite: Sprite,
    /// Where each strip hangs, from the pole outwards.
    pub strips: Vec<Vec2>,
    phase: f32,
    /// From 0 to 1. Makes flags differ.
    vigor: f32,
    /// The side it last blew to.
    side: f32,
}

impl WindFlag {
    fn new(position: Vec2, sprite: Sprite, wind: f32, sample: Sample) -> WindFlag {
        let mut flag = WindFlag {
            position,
            strips: vec![Vec2::ZERO; sprite.width as usize],
            sprite,
            phase: sample() as f32 * TAU,
            vigor: sample() as f32,
            side: 1.0,
        };
        let strength = flag.face(wind);
        for index in 0..flag.strips.len() {
            flag.strips[index] = flag.rest(index, strength);
        }
        flag
    }

    /// Turns with the wind and returns its strength, from 0 to 1.
    fn face(&mut self, wind: f32) -> f32 {
        let strength = clamped_map(wind.abs(), (0.0, STRONG), (0.0, 1.0));
        if strength != 0.0 {
            self.side = wind.signum();
        }
        strength
    }

    fn update(&mut self, wind: f32, delta: f32) {
        let strength = self.face(wind);
        let turn = wide(delta) * (4.0 + wide(strength) * 4.0) * self.liveliness();
        self.phase = (wide(self.phase) + turn) as f32;
        let step = delta * 40.0;
        for index in 0..self.strips.len() {
            let goal = self.rest(index, strength);
            let strip = &mut self.strips[index];
            strip.x = approach(strip.x, goal.x, step);
            strip.y = approach(strip.y, goal.y, step);
        }
    }

    fn liveliness(&self) -> f64 {
        wide(0.8) + wide(self.vigor) * wide(0.2)
    }

    /// Where a strip is heading.
    fn rest(&self, index: usize, strength: f32) -> Vec2 {
        let i = index as f64;
        let along = i / self.strips.len() as f64;
        let blown = i
            * wide(self.side)
            * (wide(0.2) + wide(strength) * wide(0.8) * self.liveliness())
            * (wide(0.9) + wide(back_sine(wide(self.phase))) * wide(0.1));
        let hanging = wide(back_sine(wide(self.phase) * 0.5 - i * wide(0.1)));
        let hanging = hanging * along * i * wide(0.2);
        // Any wind at all blows it out.
        let x = if strength > 0.0 {
            // The game mixes the two at full strength, which can round.
            let (hanging, blown) = (hanging as f32, blown as f32);
            (wide(hanging) + (wide(blown) - wide(hanging))) as f32
        } else {
            hanging as f32
        };
        let y = along * wide((1.0 - strength).max(0.1)) * 16.0;
        vec2(x, y as f32)
    }

    fn draw(&self, frame: &mut Frame, textures: &[Image], view: Vec2) {
        for (index, strip) in self.strips.iter().enumerate() {
            let i = index as f64;
            let ripple = back_sine(-i * wide(0.1) + wide(self.phase));
            let ripple = (i / self.strips.len() as f64 * wide(ripple) * 2.0) as f32;
            let column = (index as i32, 0, 1, self.sprite.height as i32);
            let stamp = Stamp {
                image: &textures[self.sprite.source],
                part: Part::cut(&self.sprite, column),
                origin: (index as f32, 0.0),
                scale: vec2(1.0, 1.0),
                rotation: 0.0,
            };
            let at = self.position + *strip + vec2(0.0, ripple) + view;
            stamp.draw(frame, at, [255; 4]);
        }
    }
}

/// `sin(-x)`, rounding its argument as the game does.
fn back_sine(x: f64) -> f32 {
    (-wide(x as f32)).sin() as f32
}

/// A decal that sways only in the wind, cut into rows a pixel high.
#[derive(Clone, Debug)]
pub struct WindFlower {
    position: Vec2,
    scale: Vec2,
    is_behind: bool,
    sprite: Sprite,
    pub timer: f32,
    pub strength: f32,
    /// How far the wind bends it, with the sign of its direction.
    pub lean: f32,
}

impl WindFlower {
    fn update(&mut self, wind: f32, delta: f32) {
        let strength = (wind.abs() * 0.004).min(3.0);
        self.strength = approach(self.strength, strength, delta * 4.0);
        if wind != 0.0 {
            self.lean = self.lean.abs().copysign(wind);
        }
        self.timer = (wide(self.timer) + wide(delta) * wide(self.strength)) as f32;
    }

    fn draw(&self, frame: &mut Frame, textures: &[Image], view: Vec2) {
        let (width, height) = (self.sprite.width as i32, self.sprite.height as i32);
        for row in 0..height {
            let ease = (1.0 - f64::from(row) / f64::from(height)) * wide(self.strength);
            let ease = wide(ease as f32);
            let wave = (wide(self.timer) * 2.0 + f64::from(row) * wide(0.05)).sin();
            let sway = (wave * ease * 2.0 + ease * wide(self.lean)) as f32;
            let stamp = Stamp {
                image: &textures[self.sprite.source],
                part: Part::cut(&self.sprite, (0, row, width, 1)),
                origin: ((width / 2) as f32, (height / 2) as f32),
                scale: self.scale,
                rotation: 0.0,
            };
            stamp.draw(frame, self.position + vec2(sway, 0.0) + view, [255; 4]);
        }
    }
}

// Snow and dust

/// A backdrop that the wind drives.
#[derive(Clone)]
struct Fall {
    layer: Layer,
    rooms: RoomFilter,
    /// The current room is one of its rooms.
    belongs: bool,
    /// Stays on while the player leaves a room that it belongs to.
    is_visible: bool,
    kind: FallKind,
}

#[derive(Clone)]
enum FallKind {
    Snow(WindSnow),
    Dust(Stardust),
}

impl Fall {
    /// Reads only the attributes that the game's maps give these two backdrops.
    fn new(layer: Layer, backdrop: &Backdrop, kind: FallKind) -> Fall {
        let list = |key: &str| backdrop.attributes.text(key).map(|list| list.into_owned());
        Fall {
            layer,
            rooms: RoomFilter {
                only: list("only"),
                exclude: list("exclude"),
            },
            belongs: true,
            is_visible: true,
            kind,
        }
    }

    fn update(&mut self, wind: Vec2, delta: f32, transitioning: bool, sample: Sample) {
        self.is_visible = self.belongs || (transitioning && self.is_visible);
        match &mut self.kind {
            FallKind::Snow(snow) => snow.update(wind, delta, self.belongs),
            FallKind::Dust(dust) => dust.update(wind, delta, self.is_visible, sample),
        }
    }
}

/// Lists of room names, split by commas. A `*` stands for any text.
#[derive(Clone)]
struct RoomFilter {
    only: Option<String>,
    exclude: Option<String>,
}

impl RoomFilter {
    fn include(&self, room: &str) -> bool {
        let lists = |list: &String| {
            list.split(',').any(|name| match name.split_once('*') {
                Some((start, end)) => {
                    room.len() >= start.len() + end.len()
                        && room.starts_with(start)
                        && room.ends_with(end)
                }
                None => name == room,
            })
        };
        !self.exclude.as_ref().is_some_and(lists) && self.only.as_ref().is_none_or(lists)
    }
}

/// The `windsnow` backdrop: flakes that stretch into streaks as the wind rises.
#[derive(Clone, Debug)]
pub struct WindSnow {
    pub alpha: f32,
    pub camera_offset: Vec2,
    pub flakes: Vec<Vec2>,
    /// Frequencies and waves, shared out among the flakes.
    waves: Vec<(f32, Wave)>,
    pub scale: Vec2,
    pub rotation: f32,
    pub fade: f32,
}

impl WindSnow {
    fn new(sample: Sample) -> WindSnow {
        let mut next = || sample() as f32;
        let flakes = (0..SNOWFLAKES)
            .map(|_| {
                let x = next() * SNOW_LOOP.0;
                vec2(x, next() * SNOW_LOOP.1)
            })
            .collect();
        let waves = (0..16)
            .map(|_| {
                let frequency = 0.8 + next() * (1.2 - 0.8);
                (frequency, Wave::at(next() * TAU * 2.0))
            })
            .collect();
        WindSnow {
            alpha: 1.0,
            camera_offset: Vec2::ZERO,
            flakes,
            waves,
            scale: vec2(1.0, 1.0),
            rotation: 0.0,
            fade: 1.0,
        }
    }

    fn update(&mut self, wind: Vec2, delta: f32, belongs: bool) {
        self.fade = approach(self.fade, if belongs { 1.0 } else { 0.0 }, delta * 2.0);
        for (frequency, wave) in &mut self.waves {
            wave.update(*frequency, delta);
        }
        let is_level = wind.y == 0.0;
        let (stretch, rotation) = if is_level {
            (wind.x.abs() / 100.0, 0.0)
        } else {
            (wind.y.abs() / 40.0, -FRAC_PI_2)
        };
        self.scale.x = stretch.max(1.0);
        self.scale.y = 1.0 / (self.scale.x * 0.25).max(1.0);
        self.rotation = approach(self.rotation, rotation, delta * 8.0);
        for (index, flake) in self.flakes.iter_mut().enumerate() {
            let sway = wide(self.waves[index % self.waves.len()].1.value) * 10.0;
            let speed = if is_level {
                vec2((wide(wind.x) + sway) as f32, 20.0)
            } else {
                vec2(0.0, (wide(wind.y) * 3.0 + sway) as f32)
            };
            *flake += speed * delta;
        }
    }

    fn draw(
        &self,
        frame: &mut Frame,
        textures: &[Image],
        sprite: &Sprite,
        wind: Vec2,
        camera: Point,
        dim: f32,
    ) {
        if self.alpha <= 0.0 || dim <= 0.0 {
            return;
        }
        let mut tint = fade_color(fade_color([255; 4], self.fade), self.alpha);
        if dim != 1.0 {
            tint = fade_color(tint, dim);
        }
        // Fewer flakes when it blows up or down, as they are much longer then.
        let count = if wind.y == 0.0 {
            SNOWFLAKES
        } else {
            SNOWFLAKES * 6 / 10
        };
        let stamp = Stamp {
            image: &textures[sprite.source],
            part: Part::whole(sprite),
            origin: (sprite.width as f32 / 2.0, sprite.height as f32 / 2.0),
            scale: self.scale,
            rotation: self.rotation,
        };
        for flake in &self.flakes[..count] {
            let x = wide(flake.x) - (wide(camera.x) + wide(self.camera_offset.x));
            let y = wide(flake.y) - (wide(camera.y) + wide(self.camera_offset.y));
            let at = vec2(
                (x as f32).rem_euclid(SNOW_LOOP.0),
                (y as f32).rem_euclid(SNOW_LOOP.1),
            );
            stamp.draw(frame, at, tint);
        }
    }
}

/// The `stardust` backdrop of Farewell: coloured specks that come and go.
#[derive(Clone, Debug)]
pub struct Stardust {
    pub specks: Vec<Speck>,
    pub fade: f32,
    /// Size of every speck, in pixels.
    pub size: Vec2,
}

#[derive(Clone, Copy, Debug)]
pub struct Speck {
    pub position: Vec2,
    /// How much of its life is over, from 0 to 1.
    pub age: f32,
    lifetime: f32,
    drift: Vec2,
    color: [u8; 4],
}

impl Speck {
    fn new(age: f32, sample: Sample) -> Speck {
        let x = (sample() * 320.0).floor() as f32;
        let y = (sample() * 180.0).floor() as f32;
        let speed = 4.0 + (sample() * 10.0).floor() as f32;
        // The game picks a spin here, but its turning code has no effect.
        sample();
        let lifetime = 1.0 + sample() as f32 * 3.0;
        let angle = wide(sample() as f32 * TAU);
        let color = DUST_COLORS[(sample() * DUST_COLORS.len() as f64) as usize];
        // The game goes through fractions and cuts off the rest.
        let part = |byte: u8| (wide(f32::from(byte) / 255.0) * 255.0) as u8;
        Speck {
            position: vec2(x, y),
            age,
            lifetime,
            drift: vec2(angle.cos() as f32, angle.sin() as f32) * speed,
            color: [part(color[0]), part(color[1]), part(color[2]), 255],
        }
    }
}

impl Stardust {
    fn new(sample: Sample) -> Stardust {
        let specks = (0..DUST_SPECKS)
            .map(|_| {
                let age = sample() as f32;
                Speck::new(age, sample)
            })
            .collect();
        Stardust {
            specks,
            fade: 0.0,
            size: vec2(1.0, 1.0),
        }
    }

    fn update(&mut self, wind: Vec2, delta: f32, is_visible: bool, sample: Sample) {
        let wind = if wind.y == 0.0 {
            self.size = vec2((wind.x.abs() / 100.0).max(1.0), 1.0);
            vec2(wind.x, 0.0)
        } else {
            self.size = vec2(1.0, (wind.y.abs() / 40.0).max(1.0));
            vec2(0.0, wind.y * 2.0)
        };
        for speck in &mut self.specks {
            if speck.age >= 1.0 {
                *speck = Speck::new(0.0, sample);
            }
            speck.age = (wide(speck.age) + wide(delta) / wide(speck.lifetime)) as f32;
            speck.position += (speck.drift + wind) * delta;
        }
        self.fade = approach(self.fade, if is_visible { 1.0 } else { 0.0 }, delta);
    }

    fn draw(&self, frame: &mut Frame, camera: Point, dim: f32, fade_multiplier: f32) {
        let wrap = |at: f32, size: usize| {
            let size = size as f64;
            ((wide(at) % size + size) % size) as f32 as i32
        };
        for speck in &self.specks {
            let mut alpha = if speck.age < 0.7 {
                clamped_map(speck.age, (0.0, 0.3), (0.0, 1.0))
            } else {
                clamped_map(speck.age, (0.7, 1.0), (1.0, 0.0))
            };
            if fade_multiplier != 1.0 {
                alpha *= fade_multiplier;
            }
            if dim != 1.0 {
                alpha *= dim;
            }
            let color = fade_color(speck.color, self.fade * alpha);
            let left = wrap(speck.position.x - camera.x, WIDTH);
            let top = wrap(speck.position.y - camera.y, HEIGHT);
            for y in top..top + self.size.y as i32 {
                for x in left..left + self.size.x as i32 {
                    frame.blend(x, y, color);
                }
            }
        }
    }
}

// Shared pieces

/// Monocle's `SineWave`.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Wave {
    angle: f32,
    /// From -1 to 1.
    pub(crate) value: f32,
}

impl Wave {
    /// `SineWave.Randomize`, for a wave that only the picture shows. The place
    /// decides the angle, so that the level's random stream is left alone.
    pub(crate) fn scattered(x: f32, y: f32) -> Wave {
        let seed = (x as i32).wrapping_mul(31).wrapping_add(y as i32);
        Wave::at(Random::new(seed).next_f32() * TAU * 2.0)
    }

    fn at(angle: f32) -> Wave {
        let turn = wide(PI * 8.0);
        let angle = ((wide(angle) + turn) % turn) as f32;
        Wave {
            angle,
            value: wide(angle).sin() as f32,
        }
    }

    pub(crate) fn update(&mut self, frequency: f32, delta: f32) {
        let step = wide(TAU) * wide(frequency) * wide(delta);
        *self = Wave::at((wide(self.angle) + step) as f32);
    }
}

fn wide(value: f32) -> f64 {
    f64::from(value)
}

fn approach(value: f32, target: f32, step: f32) -> f32 {
    calc::approach(value, target, step)
}

/// Moves in a straight line, so a turn of the wind takes in both axes at once.
fn approach_point(value: Vec2, target: Vec2, step: f32) -> Vec2 {
    let way = vec2(target.x - value.x, target.y - value.y);
    let length = way.length();
    if step == 0.0 || value == target {
        value
    } else if length < step {
        target
    } else {
        value + way * (1.0 / length) * step
    }
}

fn clamped_map(value: f32, from: (f32, f32), to: (f32, f32)) -> f32 {
    calc::clamped_map(value, from.0, from.1, to.0, to.1)
}

fn overlaps(a: Body, b: Body) -> bool {
    a.x < b.x + b.width && a.x + a.width > b.x && a.y < b.y + b.height && a.y + a.height > b.y
}

fn fade_color(color: [u8; 4], by: f32) -> [u8; 4] {
    color.map(|part| (f64::from(part) * wide(by)) as u8)
}

fn find_frame(atlas: &Atlas, name: &str, index: usize) -> Result<Sprite, String> {
    atlas
        .frame(name, index)
        .cloned()
        .ok_or_else(|| format!("the atlas has no image {name} {index}"))
}

/// Some of a sprite's stored pixels.
struct Part {
    clip: atlas::Rect,
    /// Where they sit in the full image.
    offset: (i32, i32),
}

impl Part {
    fn whole(sprite: &Sprite) -> Part {
        Part {
            clip: sprite.clip,
            offset: sprite.draw_offset,
        }
    }

    /// Cuts out `(x, y, width, height)` of the full image. Borders that the
    /// atlas left out stay empty.
    fn cut(sprite: &Sprite, (x, y, width, height): (i32, i32, i32, i32)) -> Part {
        let (clip, offset) = (sprite.clip, sprite.draw_offset);
        let span = |from: i32, size: i32, offset: i32, stored: u32| {
            let start = (from - offset).clamp(0, stored as i32);
            let end = (from + size - offset).clamp(0, stored as i32);
            (start, (end - start) as u32)
        };
        let (left, width) = span(x, width, offset.0, clip.width);
        let (top, height) = span(y, height, offset.1, clip.height);
        Part {
            clip: atlas::Rect {
                x: clip.x + left as u32,
                y: clip.y + top as u32,
                width,
                height,
            },
            offset: (offset.0 + left, offset.1 + top),
        }
    }
}

/// An image to draw stretched about its origin and then turned.
struct Stamp<'a> {
    image: &'a Image,
    part: Part,
    origin: (f32, f32),
    scale: Vec2,
    /// Radians, clockwise.
    rotation: f32,
}

impl Stamp<'_> {
    /// Draws with the origin at `at` on the screen, one texel for each pixel
    /// centre covered, as the game's point sampling does.
    fn draw(&self, frame: &mut Frame, at: Vec2, tint: [u8; 4]) {
        let clip = self.part.clip;
        if clip.width == 0 || clip.height == 0 || self.scale.x == 0.0 || self.scale.y == 0.0 {
            return;
        }
        let (sin, cos) = self.rotation.sin_cos();
        let left = self.part.offset.0 as f32 - self.origin.0;
        let top = self.part.offset.1 as f32 - self.origin.1;
        let (right, bottom) = (left + clip.width as f32, top + clip.height as f32);
        let corners = [(left, top), (right, top), (left, bottom), (right, bottom)].map(|(x, y)| {
            let (x, y) = (x * self.scale.x, y * self.scale.y);
            (at.x + x * cos - y * sin, at.y + x * sin + y * cos)
        });
        let covered = |pick: fn((f32, f32)) -> f32, size: usize| {
            let ends = corners.map(pick);
            let start = ends.iter().copied().fold(f32::INFINITY, f32::min);
            let end = ends.iter().copied().fold(f32::NEG_INFINITY, f32::max);
            (start.floor() as i32).max(0)..(end.ceil() as i32).min(size as i32)
        };
        let columns = covered(|(x, _)| x, WIDTH);
        for y in covered(|(_, y)| y, HEIGHT) {
            for x in columns.clone() {
                let (dx, dy) = (x as f32 + 0.5 - at.x, y as f32 + 0.5 - at.y);
                let texel_x = ((dx * cos + dy * sin) / self.scale.x - left).floor();
                let texel_y = ((dy * cos - dx * sin) / self.scale.y - top).floor();
                if (0.0..clip.width as f32).contains(&texel_x)
                    && (0.0..clip.height as f32).contains(&texel_y)
                {
                    let row = (clip.y + texel_y as u32) * self.image.width;
                    let start = (row + clip.x + texel_x as u32) as usize * 4;
                    let mut color = tint;
                    for (part, texel) in color.iter_mut().zip(&self.image.rgba[start..]) {
                        *part = ((u16::from(*part) * u16::from(*texel) + 127) / 255) as u8;
                    }
                    frame.blend(x, y, color);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::DELTA;

    const ROOM: Rect = Rect {
        x: 0,
        y: 0,
        width: 640,
        height: 184,
    };

    fn around(player_x: f32) -> Around {
        Around {
            player: Some(Body {
                x: player_x,
                y: 89.0,
                width: 8.0,
                height: 11.0,
            }),
            camera: Point::default(),
            transitioning: false,
            seed_held: false,
        }
    }

    /// Ticks from each change of target to the next.
    fn gusts(pattern: WindPattern, count: usize) -> Vec<(f32, usize)> {
        let mut controller = Controller::default();
        let mut changes: Vec<(f32, usize)> = Vec::new();
        controller.set_pattern(pattern, &mut Vec::new());
        while changes.len() <= count {
            let mut effects = Vec::new();
            controller.update(DELTA, false, &mut effects);
            if !effects.is_empty() {
                changes.push((controller.target.x, 0));
            }
            changes.last_mut().expect("starts on the first tick").1 += 1;
        }
        changes.truncate(count);
        changes
    }

    #[test]
    fn gusts_keep_their_time() {
        assert_eq!(
            gusts(WindPattern::RightOnOff, 3),
            [(800.0, 181), (0.0, 181), (800.0, 181)]
        );
        assert_eq!(
            gusts(WindPattern::Alternating, 4),
            [(-400.0, 181), (0.0, 121), (400.0, 181), (0.0, 121)]
        );
    }

    #[test]
    fn only_none_stops_the_other_axis() {
        let mut controller = Controller::default();
        let mut set = |pattern| {
            controller.set_pattern(pattern, &mut Vec::new());
            controller.target
        };
        assert_eq!(set(WindPattern::Up), vec2(0.0, -400.0));
        assert_eq!(set(WindPattern::LeftStrong), vec2(-800.0, -400.0));
        assert_eq!(set(WindPattern::None), Vec2::ZERO);
    }

    #[test]
    fn a_held_seed_starts_the_wind() {
        let mut controller = Controller::default();
        controller.set_pattern(WindPattern::LeftGemsOnly, &mut Vec::new());
        controller.update(DELTA, false, &mut Vec::new());
        assert_eq!(controller.target.x, 0.0);
        controller.update(DELTA, true, &mut Vec::new());
        assert_eq!(controller.target.x, -400.0);
    }

    #[test]
    fn a_snowball_kills_from_the_side_and_breaks_underfoot() {
        let hit = |feet: f32| {
            let mut snowball = Snowball::default();
            snowball.reset(&around(100.0), ROOM, &mut Vec::new());
            let mut effects = Vec::new();
            let hurtbox = Body {
                x: snowball.position.x,
                y: feet - 9.0,
                width: 8.0,
                height: 9.0,
            };
            snowball.touch(hurtbox, &mut effects);
            assert_eq!(snowball.is_solid, effects.is_empty());
            effects.into_iter().next()
        };
        // It flies at the height of the player's middle, 94.5.
        let direction = vec2(-1.0, 0.0);
        assert_eq!(hit(94.5), Some(Effect::Kill { direction }));
        assert_eq!(hit(92.0), Some(Effect::Freeze(0.1)));
        assert_eq!(hit(86.0), None);
    }

    #[test]
    fn snowballs_come_back_until_the_player_nears_the_exit() {
        let mut snowball = Snowball::default();
        snowball.reset(&around(100.0), ROOM, &mut Vec::new());
        let mut ticks_to_next = |player_x| {
            (1..1000).find(|_| {
                let mut effects = Vec::new();
                snowball.update(DELTA, &around(player_x), ROOM, &mut effects);
                !effects.is_empty()
            })
        };
        // 390 pixels at 200 a second, then the 0.8 seconds of rest.
        assert_eq!(ticks_to_next(100.0), Some(164));
        assert_eq!(ticks_to_next(600.0), None);
    }

    #[test]
    fn room_lists_accept_wildcards() {
        let filter = |only: Option<&str>, exclude: Option<&str>| RoomFilter {
            only: only.map(str::to_owned),
            exclude: exclude.map(str::to_owned),
        };
        assert!(filter(Some("e-*,g-*"), None).include("g-01"));
        assert!(!filter(Some("e-*,g-*"), None).include("f-01"));
        assert!(!filter(None, Some("b-*")).include("b-00"));
        assert!(filter(None, Some("b-0")).include("b-00"));
    }
}
