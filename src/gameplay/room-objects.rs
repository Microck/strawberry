//! Room-local platforms and actors with no chapter script of their own.
use super::*;
use crate::runtime::calc;

#[derive(Clone)]
pub(super) struct WhiteBlock {
    platform: PlatformId,
    at: Point,
    duck: f32,
    disabled: bool,
    activated: bool,
    background: Vec<PlatformId>,
}

impl WhiteBlock {
    pub(super) fn load(room: &Room, world: &mut solids::World, disabled: bool) -> Option<Self> {
        let entity = room.entities.iter().find(|it| it.name == "whiteblock")?;
        let (x, y) = whole(entity.position);
        let (x, y) = (room.bounds.x + x, room.bounds.y + y);
        let platform = world.add_one_way(x, y, 48);
        world.set_surface_sound(platform, 27);
        world.platform_mut(platform).unwrap().collidable = !disabled;
        Some(Self {
            platform,
            at: Point {
                x: x as f32,
                y: y as f32,
            },
            duck: 0.0,
            disabled,
            activated: false,
            background: Vec::new(),
        })
    }

    pub(super) fn active(&self) -> bool {
        self.activated && !self.disabled
    }

    fn crouch(&mut self, riding: bool, delta: f32) -> bool {
        self.duck = if riding { self.duck + delta } else { 0.0 };
        self.duck >= 3.0
    }

    // One horizontal run per solid span of the background grid. Keep the
    // foreground terrain in place and give each new collider a player ID.
    fn activate(
        &mut self,
        room: &Room,
        world: &mut solids::World,
        platforms: &mut Vec<PlatformId>,
    ) {
        self.activated = true;
        world.platform_mut(self.platform).unwrap().collidable = false;
        let bounds = room.bounds;
        let width = bounds.width / TILE_SIZE;
        for row in 0..bounds.height / TILE_SIZE {
            let mut start = None;
            for x in 0..=width {
                if x < width && room.background.get(x, row) != maps::AIR {
                    start.get_or_insert(x);
                } else if let Some(left) = start.take() {
                    let rect = solids::Rect::new(
                        bounds.x + left * TILE_SIZE,
                        bounds.y + row * TILE_SIZE,
                        (x - left) * TILE_SIZE,
                        TILE_SIZE,
                    );
                    let id = world.add_solid(rect);
                    self.background.push(id);
                    platforms.push(id);
                }
            }
        }
    }
}

impl Level {
    pub(super) fn update_white_block(&mut self, delta: f32) {
        let Some(block) = &mut self.place.white_block else {
            return;
        };
        if block.disabled {
            return;
        }
        let world = &mut self.place.solids;
        if block.active() {
            if self.place.collectibles.heart().is_none() {
                for id in block.background.drain(..) {
                    world.remove(id);
                }
                block.disabled = true;
            }
        } else if self.save.session().heart_gem {
            world.platform_mut(block.platform).unwrap().collidable = false;
            block.disabled = true;
        } else {
            let platform = world.platform(block.platform).unwrap();
            let riding = self.player.is_ducking()
                && self.player.state() != State::Dead
                && self.player.is_riding_jump_through(to_player(platform.rect));
            if block.crouch(riding, delta) {
                block.activate(&self.map.rooms[self.room], world, &mut self.place.platforms);
                let center = Point {
                    x: block.at.x + 24.0,
                    y: block.at.y + 2.5,
                };
                self.play_sound("event:/game/04_cliffside/whiteblock_fallthru", center, &[]);
            }
        }
    }

    pub(super) fn draw_white_block(&self, frame: &mut Frame, front: bool) {
        if let Some(block) = &self.place.white_block
            && block.activated == front
        {
            self.draw_scaled(
                frame,
                ("objects/whiteblock", 0),
                block.at,
                (0.0, 0.0),
                (1.0, 1.0),
                0.0,
                if block.disabled { 0.25 } else { 1.0 },
            );
        }
    }
}

const ROLL: &str = "event:/new_content/game/10_farewell/bird_flyuproll";

#[derive(Clone)]
struct Curve {
    start: Vec2,
    anchor: Vec2,
    end: Vec2,
}

impl Curve {
    fn at(&self, t: f32) -> Vec2 {
        let s = 1.0 - t;
        self.start * (s * s) + self.anchor * (2.0 * s * t) + self.end * (t * t)
    }

    fn length(&self) -> f32 {
        let mut last = self.start;
        let mut length = 0.0;
        for step in 1..=32 {
            let at = self.at(step as f32 / 32.0);
            length += (at - last).length();
            last = at;
        }
        length
    }
}

#[derive(Clone, Copy)]
struct BirdImage {
    position: Vec2,
    rotation: f32,
    frame: usize,
}

#[derive(Clone)]
pub(super) struct PathBird {
    pub(super) waiting: bool,
    curves: std::vec::IntoIter<Curve>,
    current: Curve,
    duration: f32,
    progress: f32,
    multiplier: f32,
    velocity: Vec2,
    time: f32,
    image: BirdImage,
    last_trail: Vec2,
    trails: Vec<(BirdImage, f32)>,
}

impl PathBird {
    pub(super) fn load(room: &Room, session: &mut Session, player_x: f32) -> Option<Self> {
        let entity = room.entities.iter().find(|it| it.name == "birdPath")?;
        let id = EntityId::new(&room.name, entity.id);
        if session.do_not_load.contains(&id) {
            return None;
        }
        let flags = &entity.attributes;
        if flags.bool("only_once") == Some(true) {
            session.do_not_load.insert(id);
        }
        let world = |p: Point| vec2(room.bounds.x as f32 + p.x, room.bounds.y as f32 + p.y);
        let position = world(entity.position);
        if flags.bool("onlyIfLeft") == Some(true) && player_x > position.x {
            return None;
        }
        let mut start = position;
        let mut curves = entity
            .nodes
            .chunks_exact(2)
            .map(|pair| {
                let end = world(pair[1]);
                let segment = Curve {
                    start,
                    anchor: world(pair[0]),
                    end,
                };
                start = end;
                segment
            })
            .collect::<Vec<_>>()
            .into_iter();
        let current = curves.next()?;
        let multiplier = flags.float("speedMult").unwrap_or(1.0);
        Some(Self {
            waiting: flags.bool("waitForTrigger") == Some(true)
                || room.triggers.iter().any(|it| it.name == "birdPathTrigger"),
            duration: current.length() / (150.0 * multiplier),
            curves,
            current,
            multiplier,
            progress: 0.0,
            velocity: Vec2::ZERO,
            time: 0.0,
            image: BirdImage {
                position,
                rotation: 0.0,
                frame: 0,
            },
            last_trail: Vec2::ZERO,
            trails: Vec::new(),
        })
    }

    pub(super) fn at(&self) -> Point {
        let Vec2 { x, y } = self.image.position;
        Point { x, y }
    }

    fn advance(&mut self, delta: f32) -> Option<bool> {
        if self.waiting {
            return Some(false);
        }
        let max_speed = 150.0 * self.multiplier;
        if self.progress >= 1.0 {
            self.current = self.curves.next()?;
            self.duration = self.current.length() / max_speed;
            self.progress = 0.0;
        }
        self.time += delta;
        let rolls = self.progress > 0.9 && self.time >= 1.6;
        if rolls {
            self.time = 0.0;
        }
        let frame = (self.time / 0.1) as usize;
        self.image.frame = if frame < 16 {
            frame
        } else {
            10 + (frame - 16) % 6
        };
        let target = self.current.at(self.progress);
        self.progress += delta * self.multiplier / self.duration;
        let toward = target - self.image.position;
        self.velocity += calc::safe_normalize(toward) * 800.0 * delta;
        if self.velocity.length() > max_speed {
            self.velocity = calc::safe_normalize_len(self.velocity, max_speed);
        }
        self.image.position += self.velocity * delta;
        let remaining = target - self.image.position;
        if calc::sign(toward.x) != calc::sign(remaining.x) {
            self.velocity.x *= 0.75;
        }
        self.image.rotation =
            FRAC_PI_2 + calc::angle_lerp(calc::angle(self.velocity), calc::angle(remaining), 0.5);
        self.trails.retain_mut(|(_, age)| {
            *age += delta;
            *age < 1.0
        });
        if (self.image.position - self.last_trail).length() > 32.0 {
            self.last_trail = self.image.position;
            self.trails.push((self.image, 0.0));
        }
        Some(rolls)
    }
}

impl Level {
    pub(super) fn begin_path_bird(&mut self) {
        self.place.path_bird = PathBird::load(
            &self.map.rooms[self.room],
            self.save.session_mut(),
            self.player.place().x,
        );
        if let Some(bird) = &self.place.path_bird
            && !bird.waiting
        {
            self.play_sound(ROLL, bird.at(), &[]);
        }
    }

    pub(super) fn release_path_bird(&mut self) {
        if let Some(bird) = &mut self.place.path_bird
            && std::mem::take(&mut bird.waiting)
        {
            let at = bird.at();
            self.play_sound(ROLL, at, &[]);
        }
    }

    pub(super) fn update_path_bird(&mut self, delta: f32) {
        let Some(bird) = &mut self.place.path_bird else {
            return;
        };
        match bird.advance(delta) {
            None => self.place.path_bird = None,
            Some(true) => {
                let at = bird.at();
                self.play_sound(ROLL, at, &[]);
            }
            Some(false) => {}
        }
    }

    pub(super) fn draw_path_bird(&self, frame: &mut Frame) {
        let Some(bird) = &self.place.path_bird else {
            return;
        };
        if bird.waiting {
            return;
        }
        let mut draw = |image: BirdImage, tint| {
            if let Some(sprite) = self.atlas.frame("characters/bird/flyup", image.frame) {
                self.paint(
                    frame,
                    sprite,
                    Brush {
                        at: (image.position.x, image.position.y),
                        origin: (sprite.width as f32 * 0.5, sprite.height as f32 * 0.75),
                        angle: image.rotation,
                        tint,
                        ..Brush::default()
                    },
                );
            }
        };
        for &(image, age) in &bird.trails {
            draw(image, rgb(0x639bff).map(|c| c * 0.75 * (1.0 - age).powi(3)));
        }
        draw(bird.image, [1.0; 4]);
    }
}

const FLAG: &str = "decals/10-farewell/finalflag";

#[derive(Clone)]
struct Confetti {
    at: Vec2,
    speed: Vec2,
    color: [f32; 4],
    timer: f32,
    duration: f32,
    sway: f32,
}

#[derive(Clone)]
pub(super) struct FinalFlag {
    at: Point,
    elapsed: f32,
    raised: Option<f32>,
    pieces: Vec<Confetti>,
}

impl FinalFlag {
    pub(super) fn load(room: &Room) -> Option<Self> {
        let decal = room
            .foreground_decals
            .iter()
            .chain(&room.background_decals)
            .find(|it| Self::is_flag(it))?;
        Some(Self {
            at: Point {
                x: room.bounds.x as f32 + decal.position.x,
                y: room.bounds.y as f32 + decal.position.y,
            },
            elapsed: 0.0,
            raised: None,
            pieces: Vec::new(),
        })
    }

    pub(super) fn is_flag(decal: &Decal) -> bool {
        decal
            .texture
            .eq_ignore_ascii_case("decals/10-farewell/finalflag00")
    }

    pub(super) fn raise(&mut self) {
        self.raised = Some(0.0);
        let mut random = Random::new(64);
        let center = vec2(calc::snap(self.at.x, 8.0) - 8.0, self.at.y + 6.0);
        self.pieces = (0..30)
            .map(|_| {
                let at = center + vec2(random.below(6) as f32 - 3.0, random.below(6) as f32 - 3.0);
                let color = rgb([0xfe2074, 0x205efe, 0xcefe20][random.below(3)]);
                let timer = random.next_f32();
                let duration = 2.0 + random.below(2) as f32;
                let angle = -FRAC_PI_2 + random.range_f32(-0.5, 0.5);
                let speed = calc::angle_to_vector(angle, 140.0 + random.below(80) as f32);
                Confetti {
                    at,
                    speed,
                    color,
                    timer,
                    duration,
                    sway: 0.0,
                }
            })
            .collect();
    }

    pub(super) fn update(&mut self, delta: f32) {
        self.elapsed += delta;
        let Some(age) = &mut self.raised else { return };
        *age += delta;
        self.pieces.retain_mut(|piece| {
            piece.at += piece.speed * delta;
            piece.speed.x = calc::approach(piece.speed.x, 0.0, 80.0 * delta);
            piece.speed.y = calc::approach(piece.speed.y, 20.0, 500.0 * delta);
            piece.timer += delta;
            if piece.speed.y > 0.0 {
                piece.sway = calc::approach(piece.sway, 5.0, 16.0 * delta);
            }
            *age < piece.duration
        });
    }

    pub(super) fn rotation(&self) -> f32 {
        self.raised.map_or(0.0, |time| {
            PI / 15.0 * (TAU * 4.0 * time).cos() * (1.0 - time).max(0.0)
        })
    }

    pub(super) fn draw(&self, level: &Level, frame: &mut Frame) {
        let index = (self.elapsed * 6.0) as usize % 3;
        if let Some(sprite) = level.atlas.frame(FLAG, index) {
            let height = sprite.height as f32;
            level.paint(
                frame,
                sprite,
                Brush {
                    at: (self.at.x, self.at.y + (height * 0.5).floor()),
                    origin: (sprite.width as f32 * 0.5, height),
                    angle: self.rotation(),
                    ..Brush::default()
                },
            );
        }
    }

    pub(super) fn draw_confetti(&self, level: &Level, frame: &mut Frame) {
        let Some(age) = self.raised else { return };
        for piece in &self.pieces {
            let mut at = piece.at;
            let angle = if piece.speed.y < 0.0 {
                calc::angle(piece.speed)
            } else {
                let turn = (piece.timer * 4.0).sin();
                at += calc::angle_to_vector(FRAC_PI_2 + turn, piece.sway);
                turn
            };
            let alpha = ((1.0 - age / piece.duration) * 10.0).clamp(0.0, 1.0);
            let image = ("particles/confetti", 0);
            level.draw_centered(
                frame,
                image,
                (at.x, at.y + 1.0),
                angle,
                [0.0, 0.0, 0.0, alpha * 0.5],
            );
            level.draw_centered(
                frame,
                image,
                (at.x, at.y),
                angle,
                piece.color.map(|c| c * alpha),
            );
        }
    }
}
