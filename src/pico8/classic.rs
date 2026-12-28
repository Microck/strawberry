//! The cartridge's 30 Hz update and draw passes. Draw is a simulation step
//! too (notably for the chest and orb), even if the host skips presentation.
use super::screen::flag;
use super::{Cue, Map, Pad, Random, Screen, ScreenShake, Vec2, sign, vec2};
use crate::runtime::calc::approach;
use std::f32::consts::{FRAC_1_SQRT_2, TAU};

fn sin(t: f32) -> f32 {
    ((1.0 - t) * TAU).sin()
}
fn cos(t: f32) -> f32 {
    ((1.0 - t) * TAU).cos()
}

fn pixels(rem: &mut f32, speed: f32) -> i32 {
    *rem += speed;
    let amount = (*rem + 0.5).floor();
    *rem -= amount;
    amount as i32
}

#[derive(Clone, Copy, Default)]
struct Body {
    pos: Vec2,
    speed: Vec2,
    rem: Vec2,
}

impl Body {
    fn advance(&mut self) {
        self.pos.x += pixels(&mut self.rem.x, self.speed.x) as f32;
        self.pos.y += pixels(&mut self.rem.y, self.speed.y) as f32;
    }
}

#[derive(Clone, Copy, Default)]
struct Player {
    body: Body,
    left: bool,
    last_jump: bool,
    last_dash: bool,
    grounded: bool,
    grace: u8,
    buffer: u8,
    dashes: u8,
    dash: u8,
    effect: u8,
    target: Vec2,
    accel: Vec2,
    animation: usize,
    sprite: usize,
}

impl Player {
    fn hits(&self, at: Vec2, w: f32, h: f32) -> bool {
        let p = self.body.pos;
        p.x + 7.0 > at.x && p.y + 8.0 > at.y && p.x + 1.0 < at.x + w && p.y + 3.0 < at.y + h
    }

    fn tiles(&self, map: &Map, room: usize, offset: Vec2, test: impl Fn(u8, Vec2) -> bool) -> bool {
        let corner = self.body.pos + vec2(1.0, 3.0) + offset;
        let range = |a: f32, size: f32| {
            ((a / 8.0).floor() as i32).max(0)..=(((a + size - 1.0) / 8.0).floor() as i32).min(15)
        };
        for x in range(corner.x, 6.0) {
            for y in range(corner.y, 5.0) {
                if test(map.tile(room, x as usize, y as usize), corner) {
                    return true;
                }
            }
        }
        false
    }

    fn spikes(&self, map: &Map, room: usize) -> bool {
        let v = self.body.speed;
        self.tiles(map, room, Vec2::ZERO, |id, p| match id {
            17 => (p.y + 4.0).rem_euclid(8.0) >= 6.0 && v.y >= 0.0,
            27 => p.y.rem_euclid(8.0) <= 2.0 && v.y <= 0.0,
            43 => p.x.rem_euclid(8.0) <= 2.0 && v.x <= 0.0,
            59 => (p.x + 5.0) % 8.0 >= 6.0 && v.x >= 0.0,
            _ => false,
        })
    }

    fn solid(&self, map: &Map, g: &Classic, dx: i32, dy: i32) -> bool {
        let offset = vec2(dx as f32, dy as f32);
        if self.tiles(map, g.room, offset, |tile, _| flag(tile, 0)) {
            return true;
        }
        let platform = |delta: Vec2| {
            g.objects
                .iter()
                .any(|o| matches!(o.kind, Platform { .. }) && self.hits(o.at - delta, 16.0, 8.0))
        };
        if dy > 0 && !platform(vec2(offset.x, 0.0)) && platform(offset) {
            return true;
        }
        g.objects.iter().any(|o| match o.kind {
            Floor(t) if t >= 0 => self.hits(o.at - offset, 8.0, 8.0),
            Wall => self.hits(o.at - offset, 16.0, 16.0),
            _ => false,
        })
    }

    // ClassicObject.move_x/move_y use inclusive loops starting at zero.
    // Moving platforms carry riders starting at one instead.
    fn move_axis(&mut self, map: &Map, g: &Classic, amount: i32, vertical: bool, carry: bool) {
        let step = amount.signum();
        let (x, y) = if vertical { (0, step) } else { (step, 0) };
        for _ in i32::from(carry)..=amount.abs() {
            if self.solid(map, g, x, y) {
                if vertical {
                    self.body.speed.y = 0.0;
                    self.body.rem.y = 0.0;
                } else {
                    self.body.speed.x = 0.0;
                    self.body.rem.x = 0.0;
                }
                break;
            }
            self.body.pos += vec2(x as f32, y as f32);
        }
    }

    fn update(
        &mut self,
        g: &mut Classic,
        map: &Map,
        pad: Pad,
        rng: &mut Random,
        cues: &mut Vec<Cue>,
    ) {
        let dx = pixels(&mut self.body.rem.x, self.body.speed.x);
        self.move_axis(map, g, dx, false, false);
        let dy = pixels(&mut self.body.rem.y, self.body.speed.y);
        self.move_axis(map, g, dy, true, false);
        if g.opening {
            return;
        }
        let pos = self.body.pos;
        if pos.y > 128.0 || self.spikes(map, g.room) {
            g.deaths += 1;
            g.restart = 15;
            g.shake = 10;
            g.special(cues, 0, 12);
            g.death = Some((pos + vec2(4.0, 4.0), 0));
            return;
        }
        let ground = self.solid(map, g, 0, 1);
        let ice =
            |x: i32, y: i32| self.tiles(map, g.room, vec2(x as f32, y as f32), |t, _| flag(t, 4));
        let icy_ground = ice(0, 1);
        let icy_side = ice(pad.x, 0);
        if ground && !self.grounded {
            g.smoke(pos + vec2(0.0, 4.0), rng);
        }
        self.buffer = if pad.jump && !self.last_jump {
            4
        } else {
            self.buffer.saturating_sub(1)
        };
        let dash = pad.dash && !self.last_dash;
        self.last_jump = pad.jump;
        self.last_dash = pad.dash;
        if ground {
            self.grace = 6;
            if self.dashes < g.max_dash {
                g.sfx(cues, 54);
                self.dashes = g.max_dash;
            }
        } else {
            self.grace = self.grace.saturating_sub(1);
        }
        self.effect = self.effect.saturating_sub(1);
        let mut v = self.body.speed;
        if self.dash > 0 {
            g.smoke(pos, rng);
            self.dash -= 1;
            v.x = approach(v.x, self.target.x, self.accel.x);
            v.y = approach(v.y, self.target.y, self.accel.y);
        } else {
            let accel = if !ground {
                0.4
            } else if icy_ground {
                0.05
            } else {
                0.6
            };
            v.x = if v.x.abs() > 1.0 {
                approach(v.x, v.x.signum(), 0.15)
            } else {
                approach(v.x, pad.x as f32, accel)
            };
            if v.x != 0.0 {
                self.left = v.x < 0.0;
            }
            let slide = pad.x != 0 && self.solid(map, g, pad.x, 0) && !icy_side;
            if slide && rng.next_f32() * 10.0 < 2.0 {
                g.smoke(pos + vec2((pad.x * 6) as f32, 0.0), rng);
            }
            if !ground {
                v.y = approach(
                    v.y,
                    if slide { 0.4 } else { 2.0 },
                    if v.y.abs() <= 0.15 { 0.105 } else { 0.21 },
                );
            }
            if self.buffer > 0 {
                if self.grace > 0 {
                    self.buffer = 0;
                    self.grace = 0;
                    v.y = -2.0;
                    g.sfx(cues, 1);
                    g.smoke(pos + vec2(0.0, 4.0), rng);
                } else if let Some(side) = [-1, 1]
                    .into_iter()
                    .find(|&side| self.solid(map, g, side * 3, 0))
                {
                    self.buffer = 0;
                    v = vec2((-side * 2) as f32, -2.0);
                    g.sfx(cues, 2);
                    if !self.tiles(map, g.room, vec2((side * 3) as f32, 0.0), |t, _| flag(t, 4)) {
                        g.smoke(pos + vec2((side * 6) as f32, 0.0), rng);
                    }
                }
            }
            if dash {
                g.smoke(pos, rng);
                if self.dashes > 0 {
                    self.dashes -= 1;
                    self.dash = 4;
                    self.effect = 10;
                    g.dashed = true;
                    // With no aim Classic sets only a unit horizontal speed.
                    v = if pad.aim == Vec2::ZERO {
                        vec2(if self.left { -1.0 } else { 1.0 }, 0.0)
                    } else if pad.aim.x != 0.0 && pad.aim.y != 0.0 {
                        pad.aim * (5.0 * FRAC_1_SQRT_2)
                    } else {
                        pad.aim * 5.0
                    };
                    g.sfx(cues, 3);
                    g.freeze = 2;
                    g.shake = 6;
                    self.target = vec2(
                        2.0 * sign(v.x) as f32,
                        if v.y < 0.0 {
                            -1.5
                        } else {
                            2.0 * sign(v.y) as f32
                        },
                    );
                    let accel = |other: f32| {
                        if other != 0.0 {
                            1.5 * FRAC_1_SQRT_2
                        } else {
                            1.5
                        }
                    };
                    self.accel = vec2(accel(v.y), accel(v.x));
                } else {
                    g.sfx(cues, 9);
                }
            }
        }
        self.body.speed = v;
        self.animation += 1;
        self.sprite = if !ground {
            if self.solid(map, g, pad.x, 0) { 5 } else { 3 }
        } else if pad.y > 0 {
            6
        } else if pad.y < 0 {
            7
        } else if v.x == 0.0 || pad.x == 0 {
            1
        } else {
            1 + self.animation / 4 % 4
        };
        self.grounded = ground;
    }
}

#[derive(Clone, Copy)]
struct Spawn {
    body: Body,
    target: f32,
    phase: u8,
    delay: i32,
}

#[derive(Clone, Copy)]
enum Kind {
    Platform {
        dir: f32,
        rem: f32,
        moving: bool,
    },
    Spring {
        bounce: u8,
        hide: i32,
    },
    // Positive while breaking, negative while absent.
    Floor(i32),
    Balloon {
        start: f32,
        phase: f32,
        wait: i32,
    },
    Fruit {
        start: f32,
        age: u32,
    },
    Wing {
        start: f32,
        step: f32,
        fly: bool,
        delay: u8,
        speed: f32,
        rem: f32,
    },
    Wall,
    Key {
        sprite: usize,
        flip: bool,
    },
    Chest {
        start: f32,
        timer: u8,
    },
    Memorial(usize),
    BigChest(i32),
    Orb {
        speed: f32,
        rem: f32,
    },
    Flag(bool),
    Life {
        age: u8,
        rem: f32,
    },
    Smoke {
        speed: f32,
        rem: Vec2,
        flip: (bool, bool),
        age: u8,
    },
    Gone,
}
use Kind::*;

#[derive(Clone, Copy)]
struct Object {
    at: Vec2,
    kind: Kind,
}

struct Cloud {
    pos: Vec2,
    speed: f32,
    width: f32,
}
struct Particle {
    pos: Vec2,
    size: i32,
    speed: f32,
    phase: f32,
    color: usize,
}
struct Beam {
    pos: Vec2,
    height: f32,
    speed: f32,
}

pub(super) struct Classic {
    room: usize,
    objects: Vec<Object>,
    player: Option<Player>,
    spawn: Option<Spawn>,
    hair: [Vec2; 5],
    fruit: u32,
    deaths: u32,
    seconds: u32,
    frame: i32,
    flash: Option<i32>,
    title: i32,
    pub freeze: u8,
    shake: u8,
    offset: (i32, i32),
    restart: u8,
    mute: u8,
    music_timer: u8,
    max_dash: u8,
    dashed: bool,
    key: bool,
    opening: bool,
    new_bg: bool,
    clouds: Vec<Cloud>,
    particles: Vec<Particle>,
    beams: Vec<Beam>,
    death: Option<(Vec2, i32)>,
}

impl Classic {
    pub fn new(map: &Map, rng: &mut Random, cues: &mut Vec<Cue>) -> Self {
        let mut rand = |max| rng.next_f32() * max;
        let clouds = (0..17)
            .map(|_| Cloud {
                pos: vec2(rand(128.0), rand(128.0)),
                speed: 1.0 + rand(4.0),
                width: 32.0 + rand(32.0),
            })
            .collect();
        let particles = (0..33)
            .map(|_| Particle {
                pos: vec2(rand(128.0), rand(128.0)),
                size: (rand(5.0) / 4.0) as i32,
                speed: 0.25 + rand(5.0),
                phase: rand(1.0),
                color: 6 + (0.5 + rand(1.0)) as usize,
            })
            .collect();
        let mut game = Self {
            room: 31,
            objects: Vec::new(),
            player: None,
            spawn: None,
            hair: [Vec2::ZERO; 5],
            fruit: 0,
            deaths: 0,
            seconds: 0,
            frame: 0,
            flash: None,
            title: 0,
            freeze: 0,
            shake: 0,
            offset: (0, 0),
            restart: 0,
            mute: 0,
            music_timer: 0,
            max_dash: 1,
            dashed: false,
            key: false,
            opening: false,
            new_bg: false,
            clouds,
            particles,
            beams: Vec::new(),
            death: None,
        };
        cues.push(Cue::Music(40));
        game.load(31, map, rng, cues);
        game
    }

    fn sfx(&self, cues: &mut Vec<Cue>, id: u8) {
        if self.mute == 0 {
            cues.push(Cue::Effect(id));
        }
    }
    fn special(&mut self, cues: &mut Vec<Cue>, id: u8, ticks: u8) {
        self.mute = ticks;
        cues.push(Cue::Effect(id));
    }

    fn load(&mut self, room: usize, map: &Map, rng: &mut Random, cues: &mut Vec<Cue>) {
        self.room = room;
        self.dashed = false;
        self.key = false;
        self.objects.clear();
        self.spawn = None;
        self.player = None;
        self.title = 5;
        let collected = self.fruit & (1 << room) != 0;
        for x in 0..16 {
            for y in 0..16 {
                let mut at = vec2((x * 8) as f32, (y * 8) as f32);
                let tile = map.tile(room, x, y);
                let kind = match tile {
                    1 => {
                        let pos = vec2(at.x, 128.0);
                        self.spawn = Some(Spawn {
                            body: Body {
                                pos,
                                speed: vec2(0.0, -4.0),
                                ..Body::default()
                            },
                            target: at.y,
                            phase: 0,
                            delay: 0,
                        });
                        self.hair = [pos; 5];
                        cues.push(Cue::Effect(4));
                        continue;
                    }
                    11 | 12 => {
                        at.x -= 4.0;
                        Platform {
                            dir: if tile == 11 { -1.0 } else { 1.0 },
                            rem: 0.0,
                            moving: false,
                        }
                    }
                    18 => Spring { bounce: 0, hide: 0 },
                    22 => Balloon {
                        start: at.y,
                        phase: rng.next_f32(),
                        wait: -1,
                    },
                    23 => Floor(0),
                    86 => Memorial(0),
                    96 => BigChest(61),
                    118 => {
                        at.x += 5.0;
                        Flag(false)
                    }
                    _ if collected => continue,
                    26 => Fruit {
                        start: at.y,
                        age: 0,
                    },
                    28 => Wing {
                        start: at.y,
                        step: 0.5,
                        fly: false,
                        delay: 8,
                        speed: 0.0,
                        rem: 0.0,
                    },
                    64 => Wall,
                    8 => Key {
                        sprite: 8,
                        flip: false,
                    },
                    20 => {
                        at.x -= 4.0;
                        Chest {
                            start: at.x,
                            timer: 20,
                        }
                    }
                    _ => continue,
                };
                self.objects.push(Object { kind, at });
            }
        }
    }

    fn smoke(&mut self, pos: Vec2, rng: &mut Random) {
        let speed = 0.3 + rng.next_f32() * 0.2;
        let at = vec2(
            pos.x.trunc() - 1.0 + rng.next_f32() * 2.0,
            pos.y.trunc() - 1.0 + rng.next_f32() * 2.0,
        );
        self.objects.push(Object {
            at,
            kind: Smoke {
                speed,
                rem: Vec2::ZERO,
                flip: (rng.next_f32() < 0.5, rng.next_f32() < 0.5),
                age: 0,
            },
        });
    }

    fn update_spawn(&mut self, rng: &mut Random, cues: &mut Vec<Cue>) {
        let Some(mut spawn) = self.spawn.take() else {
            return;
        };
        spawn.body.advance();
        match spawn.phase {
            0 if spawn.body.pos.y < spawn.target + 16.0 => {
                spawn.phase = 1;
                spawn.delay = 3;
            }
            1 => {
                spawn.body.speed.y += 0.5;
                if spawn.body.speed.y > 0.0 && spawn.delay > 0 {
                    spawn.body.speed.y = 0.0;
                    spawn.delay -= 1;
                }
                if spawn.body.speed.y > 0.0 && spawn.body.pos.y > spawn.target {
                    spawn.body.pos.y = spawn.target;
                    spawn.body.speed = Vec2::ZERO;
                    spawn.phase = 2;
                    spawn.delay = 5;
                    self.shake = 5;
                    self.smoke(spawn.body.pos + vec2(0.0, 4.0), rng);
                    cues.push(Cue::Effect(5));
                }
            }
            2 => {
                spawn.delay -= 1;
                if spawn.delay < 0 {
                    self.player = Some(Player {
                        body: Body {
                            pos: spawn.body.pos,
                            ..Body::default()
                        },
                        dashes: self.max_dash,
                        sprite: 1,
                        ..Player::default()
                    });
                    return;
                }
            }
            _ => {}
        }
        self.spawn = Some(spawn);
    }

    fn crack(&mut self, index: usize, rng: &mut Random, cues: &mut Vec<Cue>) {
        if !matches!(self.objects[index].kind, Floor(0)) {
            return;
        }
        self.objects[index].kind = Floor(15);
        let at = self.objects[index].at;
        self.sfx(cues, 15);
        self.smoke(at, rng);
        for o in &mut self.objects {
            if let Spring { hide, .. } = &mut o.kind
                && o.at == at - vec2(0.0, 8.0)
            {
                *hide = 15;
            }
        }
    }

    fn collect(&mut self, at: Vec2, cues: &mut Vec<Cue>) {
        self.fruit |= 1 << self.room;
        self.player.as_mut().unwrap().dashes = self.max_dash;
        self.special(cues, 13, 20);
        self.objects.push(Object {
            at: vec2(at.x.trunc() - 2.0, at.y.trunc() - 4.0),
            kind: Life { age: 0, rem: 0.0 },
        });
    }

    fn update_objects(&mut self, mut i: usize, map: &Map, rng: &mut Random, cues: &mut Vec<Cue>) {
        while i < self.objects.len() {
            self.update_object(i, map, rng, cues);
            i += 1;
        }
    }

    fn update_object(&mut self, index: usize, map: &Map, rng: &mut Random, cues: &mut Vec<Cue>) {
        // Keep the slot stable while this object spawns others. An appended
        // object gets its first update in this same pass.
        let Object { mut at, mut kind } = self.objects[index];
        let player = self.player;
        let hit = |pos| player.is_some_and(|p| p.hits(pos, 8.0, 8.0));
        match &mut kind {
            Platform { dir, rem, moving } => {
                let old = at.x;
                if *moving {
                    at.x += pixels(rem, *dir * 0.65) as f32;
                }
                *moving = true;
                if at.x < -16.0 {
                    at.x = 128.0;
                } else if at.x > 128.0 {
                    at.x = -16.0;
                }
                if let Some(mut p) = player
                    && !p.hits(at, 16.0, 8.0)
                    && p.hits(at - vec2(0.0, 1.0), 16.0, 8.0)
                {
                    p.move_axis(map, self, (at.x - old) as i32, false, true);
                    self.player = Some(p);
                }
            }
            Spring { bounce, hide } => {
                if *hide < 0 {
                    *hide += 1;
                    *bounce = 0;
                } else {
                    if *bounce > 0 {
                        *bounce -= 1;
                    } else if let Some(p) = &mut self.player
                        && hit(at)
                        && p.body.speed.y >= 0.0
                    {
                        p.body.pos.y = at.y - 4.0;
                        p.body.speed.x *= 0.2;
                        p.body.speed.y = -3.0;
                        p.dashes = self.max_dash;
                        *bounce = 10;
                        self.smoke(at, rng);
                        if let Some(i) = self
                            .objects
                            .iter()
                            .position(|o| o.at == at + vec2(0.0, 8.0) && matches!(o.kind, Floor(0)))
                        {
                            self.crack(i, rng, cues);
                            *hide = 15;
                        }
                        self.sfx(cues, 8);
                    }
                    if *hide > 0 {
                        *hide -= 1;
                        if *hide == 0 {
                            *hide = -60;
                        }
                    }
                }
            }
            Floor(timer) => {
                if *timer == 0 {
                    if hit(at - vec2(0.0, 1.0))
                        || hit(at - vec2(1.0, 0.0))
                        || hit(at + vec2(1.0, 0.0))
                    {
                        self.crack(index, rng, cues);
                        return;
                    }
                } else if *timer > 0 {
                    *timer -= 1;
                    if *timer == 0 {
                        *timer = -60;
                    }
                } else if *timer < -1 {
                    *timer += 1;
                } else if !hit(at) {
                    *timer = 0;
                    self.sfx(cues, 7);
                    self.smoke(at, rng);
                }
            }
            Balloon { start, phase, wait } => {
                if *wait < 0 {
                    *phase += 0.01;
                    at.y = *start + sin(*phase) * 2.0;
                    if let Some(p) = &mut self.player
                        && p.dashes < self.max_dash
                        && p.hits(at - vec2(1.0, 1.0), 10.0, 10.0)
                    {
                        p.dashes = self.max_dash;
                        *wait = 60;
                        self.sfx(cues, 6);
                        self.smoke(at, rng);
                    }
                } else if *wait > 0 {
                    *wait -= 1;
                } else {
                    *wait = -1;
                    self.sfx(cues, 7);
                    self.smoke(at, rng);
                }
            }
            Fruit { start, age } => {
                if hit(at) {
                    self.collect(at, cues);
                    kind = Gone;
                } else {
                    *age += 1;
                    at.y = *start + sin(*age as f32 / 40.0) * 2.5;
                }
            }
            Wing {
                step,
                fly,
                delay,
                speed,
                rem,
                ..
            } => {
                at.y += pixels(rem, *speed) as f32;
                if *fly {
                    if *delay > 0 {
                        *delay -= 1;
                        if *delay == 0 {
                            self.special(cues, 14, 20);
                        }
                    }
                    *speed = approach(*speed, -3.5, 0.25);
                } else {
                    *fly = self.dashed;
                    *step += 0.05;
                    *speed = sin(*step) * 0.5;
                }
                if hit(at) {
                    self.collect(at, cues);
                    kind = Gone;
                } else if at.y < -16.0 {
                    kind = Gone;
                }
            }
            Wall => {
                if let Some(p) = &mut self.player
                    && p.effect > 0
                    && p.hits(at - vec2(1.0, 1.0), 18.0, 18.0)
                {
                    p.body.speed = vec2(-1.5 * sign(p.body.speed.x) as f32, -1.5);
                    p.dash = 0;
                    self.special(cues, 16, 20);
                    kind = Gone;
                    for y in [0.0, 8.0] {
                        for x in [0.0, 8.0] {
                            self.smoke(at + vec2(x, y), rng);
                        }
                    }
                    self.objects.push(Object {
                        at: at + vec2(4.0, 4.0),
                        kind: Fruit {
                            start: at.y + 4.0,
                            age: 0,
                        },
                    });
                }
            }
            Key { sprite, flip } => {
                let next = (9.0 + (sin(self.frame as f32 / 30.0) + 0.5)) as usize;
                if next == 10 && *sprite != next {
                    *flip = !*flip;
                }
                *sprite = next;
                if hit(at) {
                    self.special(cues, 23, 20);
                    self.key = true;
                    kind = Gone;
                }
            }
            Chest { start, timer } if self.key => {
                *timer -= 1;
                at.x = *start - 1.0 + rng.next_f32() * 3.0;
                if *timer == 0 {
                    self.special(cues, 16, 20);
                    kind = Gone;
                    self.objects.push(Object {
                        at: vec2(at.x.trunc(), at.y - 4.0),
                        kind: Fruit {
                            start: at.y - 4.0,
                            age: 0,
                        },
                    });
                }
            }
            Orb { speed, rem } => at.y += pixels(rem, *speed) as f32,
            Life { age, rem } => {
                at.y += pixels(rem, -0.25) as f32;
                *age += 1;
                if *age >= 30 {
                    kind = Gone;
                }
            }
            Smoke {
                speed, rem, age, ..
            } => {
                at.x += pixels(&mut rem.x, *speed) as f32;
                at.y += pixels(&mut rem.y, -0.1) as f32;
                *age += 1;
                if *age >= 15 {
                    kind = Gone;
                }
            }
            _ => {}
        }
        self.objects[index] = Object { at, kind };
    }

    pub fn update(
        &mut self,
        map: &Map,
        pad: Pad,
        rng: &mut Random,
        cues: &mut Vec<Cue>,
        shake: ScreenShake,
    ) {
        self.frame = (self.frame + 1) % 30;
        if self.frame == 0 && self.room < 30 {
            self.seconds += 1;
        }
        if self.music_timer > 0 {
            self.music_timer -= 1;
            if self.music_timer == 0 {
                cues.push(Cue::Music(10));
            }
        }
        self.mute = self.mute.saturating_sub(1);
        if self.freeze > 0 {
            self.freeze -= 1;
            return;
        }
        if self.shake > 0 && shake != ScreenShake::Off {
            self.shake -= 1;
            self.offset = if self.shake == 0 {
                (0, 0)
            } else {
                let r = if shake == ScreenShake::On { 2.0 } else { 1.0 };
                let mut axis = || (-r + rng.next_f32() * (r * 2.0 + 1.0)).round_ties_even() as i32;
                (axis(), axis())
            };
        }
        if self.restart > 0 {
            self.restart -= 1;
            if self.restart == 0 {
                self.load(self.room, map, rng, cues);
            }
        }
        if self.room == 31 {
            if self.flash.is_none() && (pad.jump || pad.dash) {
                self.flash = Some(50);
                cues.extend([Cue::Music(-1), Cue::Effect(38)]);
            }
            if let Some(t) = &mut self.flash {
                *t -= 1;
                if *t <= -30 {
                    self.flash = None;
                    self.frame = 0;
                    self.seconds = 0;
                    cues.push(Cue::Music(0));
                    self.load(0, map, rng, cues);
                }
            }
            return;
        }
        loop {
            self.update_spawn(rng, cues);
            self.update_objects(0, map, rng, cues);
            let i = self.objects.len();
            if let Some(mut player) = self.player.take() {
                player.update(self, map, pad, rng, cues);
                if player.body.pos.y < -4.0 && self.room < 30 {
                    match self.room {
                        10 | 20 | 29 => cues.push(Cue::Music(30)),
                        11 => cues.push(Cue::Music(20)),
                        _ => {}
                    }
                    self.load(self.room + 1, map, rng, cues);
                    continue;
                }
                if self.restart == 0 {
                    self.player = Some(player);
                }
            }
            self.update_objects(i, map, rng, cues);
            self.objects.retain(|o| !matches!(o.kind, Gone));
            break;
        }
    }

    pub fn trace(&self, line: &mut String) {
        if self.room == 31 {
            line.push_str("Title");
            return;
        }
        line.push_str(&format!(
            "room={}\tberries={}\tdeaths={}",
            self.room + 1,
            self.fruit.count_ones(),
            self.deaths
        ));
        if let Some(p) = self.player {
            line.push_str(&format!(
                "\tx={}\ty={}\tdashes={}",
                p.body.pos.x, p.body.pos.y, p.dashes
            ));
        }
    }

    fn draw_chest(
        &mut self,
        i: usize,
        map: &Map,
        s: &mut Screen,
        rng: &mut Random,
        cues: &mut Vec<Cue>,
    ) {
        let Object {
            at,
            kind: BigChest(mut timer),
        } = self.objects[i]
        else {
            return;
        };
        let (x, y) = (at.x as i32, at.y as i32);
        if timer == 61 {
            if let Some(mut p) = self.player
                && p.hits(at + vec2(0.0, 8.0), 16.0, 8.0)
                && p.solid(map, self, 0, 1)
            {
                cues.extend([Cue::Music(-1), Cue::Effect(37)]);
                p.body.speed = Vec2::ZERO;
                self.player = Some(p);
                self.opening = true;
                self.smoke(at, rng);
                self.smoke(at + vec2(8.0, 0.0), rng);
                timer = 60;
            }
            s.sprite(96, x, y);
            s.sprite(97, x + 8, y);
        } else if timer >= 0 {
            timer -= 1;
            self.shake = 5;
            if timer <= 45 && self.beams.len() < 50 {
                self.beams.push(Beam {
                    pos: vec2(1.0 + rng.next_f32() * 14.0, 0.0),
                    height: 32.0 + rng.next_f32() * 32.0,
                    speed: 8.0 + rng.next_f32() * 8.0,
                });
            }
            if timer < 0 {
                self.beams.clear();
                self.opening = false;
                self.new_bg = true;
                self.objects.push(Object {
                    at: at + vec2(4.0, 4.0),
                    kind: Orb {
                        speed: -4.0,
                        rem: 0.0,
                    },
                });
            }
            for b in &mut self.beams {
                b.pos.y += b.speed;
                let left = x + b.pos.x as i32;
                let top = at.y + 8.0 - b.pos.y;
                s.rect(
                    left,
                    top as i32,
                    left,
                    (top + b.height).min(at.y + 8.0) as i32,
                    7,
                );
            }
        }
        self.objects[i].kind = BigChest(timer);
        s.sprite(112, x, y + 8);
        s.sprite(113, x + 8, y + 8);
    }

    fn time(&self, s: &mut Screen, x: i32, y: i32) {
        let t = self.seconds;
        s.rect(x, y, x + 32, y + 6, 0);
        s.print(
            &format!("{:02}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60),
            x + 1,
            y + 1,
            7,
        );
    }

    fn draw_object(&mut self, i: usize, s: &mut Screen, cues: &mut Vec<Cue>) {
        let Object { at, kind } = self.objects[i];
        let (x, y) = (at.x.floor() as i32, at.y.floor() as i32);
        match kind {
            Spring { bounce, hide } if hide >= 0 => {
                s.sprite(if bounce > 0 { 19 } else { 18 }, x, y)
            }
            Floor(t) if t >= 0 => s.sprite(
                if t == 0 {
                    23
                } else {
                    23 + (15 - t as usize) / 5
                },
                x,
                y,
            ),
            Balloon { phase, wait, .. } if wait < 0 => {
                s.sprite(13 + (phase * 8.0 % 3.0) as usize, x, y + 6);
                s.sprite(22, x, y);
            }
            Fruit { .. } => s.sprite(26, x, y),
            Wing {
                start, step, fly, ..
            } => {
                let wing = if !fly && sin(step) < 0.0 {
                    46 + usize::from(at.y > start)
                } else {
                    45
                };
                s.flipped(wing, x - 6, y - 2, true, false);
                s.sprite(28, x, y);
                s.sprite(wing, x + 6, y - 2);
            }
            Wall => {
                s.sprite(64, x, y);
                s.sprite(65, x + 8, y);
                s.sprite(80, x, y + 8);
                s.sprite(81, x + 8, y + 8);
            }
            Key { sprite, flip } => s.flipped(sprite, x, y, flip, false),
            Chest { .. } => s.sprite(20, x, y),
            Smoke { age, flip, .. } => s.flipped(29 + age as usize / 5, x, y, flip.0, flip.1),
            Life { age, .. } => s.print("1000", x - 2, y, 7 + (age as usize + 1) / 2 % 2),
            Memorial(mut ticks) => {
                const TEXT: &str =
                    "-- celeste mountain --#this memorial to those# perished on the climb";
                if self
                    .player
                    .is_some_and(|p| p.hits(at + vec2(4.0, 0.0), 8.0, 8.0))
                {
                    if ticks < TEXT.len() * 2 {
                        ticks += 1;
                        if ticks % 2 == 0 {
                            cues.push(Cue::Effect(35));
                        }
                    }
                    let (mut left, mut top) = (8, 96);
                    for (n, c) in TEXT.bytes().take(ticks.div_ceil(2)).enumerate() {
                        if c == b'#' {
                            left = 8;
                            top += 7;
                            continue;
                        }
                        s.rect(left - 2, top - 2, left + 7, top + 6, 7);
                        s.print(&TEXT[n..n + 1], left, top, 0);
                        left += 5;
                    }
                } else {
                    ticks = 0;
                }
                self.objects[i].kind = Memorial(ticks);
            }
            Orb { speed, rem } => {
                let speed = approach(speed, 0.0, 0.5);
                self.objects[i].kind = Orb { speed, rem };
                if speed == 0.0
                    && let Some(p) = &mut self.player
                    && p.hits(at, 8.0, 8.0)
                {
                    self.music_timer = 45;
                    cues.push(Cue::Effect(51));
                    self.freeze = 10;
                    self.shake = 10;
                    self.objects[i].kind = Gone;
                    self.max_dash = 2;
                    p.dashes = 2;
                }
                s.sprite(102, x, y);
                for n in 0..8 {
                    let a = self.frame as f32 / 30.0 + n as f32 / 8.0;
                    s.circle(at + vec2(4.0, 4.0) + vec2(cos(a), sin(a)) * 8.0, 1, 7);
                }
            }
            Flag(show) => {
                s.sprite(118 + (self.frame as usize / 5) % 3, x, y);
                if show {
                    s.rect(32, 2, 96, 31, 0);
                    s.sprite(26, 55, 6);
                    s.print(&format!("x{}", self.fruit.count_ones()), 64, 9, 7);
                    self.time(s, 49, 16);
                    s.print(&format!("deaths:{}", self.deaths), 48, 24, 7);
                } else if self.player.is_some_and(|p| p.hits(at, 8.0, 8.0)) {
                    self.special(cues, 55, 30);
                    self.objects[i].kind = Flag(true);
                }
            }
            _ => {}
        }
    }

    fn draw_player(&mut self, s: &mut Screen, down: bool) {
        let (at, left, dashes, sprite) = if let Some(spawn) = self.spawn {
            (
                spawn.body.pos,
                false,
                self.max_dash,
                if spawn.phase == 2 && spawn.delay < 5 {
                    6
                } else {
                    3
                },
            )
        } else if let Some(p) = &mut self.player {
            if !(-1.0..=121.0).contains(&p.body.pos.x) {
                p.body.pos.x = p.body.pos.x.clamp(-1.0, 121.0);
                p.body.speed.x = 0.0;
            }
            (p.body.pos, p.left, p.dashes, p.sprite)
        } else {
            return;
        };
        let (color, base) = match dashes {
            0 => (12, 128),
            2 if self.frame / 3 % 2 == 0 => (7, 160),
            2 => (11, 144),
            _ => (8, 0),
        };
        let mut last = at + vec2(if left { 6.0 } else { 2.0 }, if down { 4.0 } else { 3.0 });
        for (i, node) in self.hair.iter_mut().enumerate() {
            node.x += (last.x - node.x) / 1.5;
            node.y += (last.y + 0.5 - node.y) / 1.5;
            s.circle(*node, if i < 2 { 2 } else { 1 }, color);
            last = *node;
        }
        s.flipped(base + sprite, at.x as i32, at.y as i32, left, false);
    }

    pub fn draw(
        &mut self,
        map: &Map,
        s: &mut Screen,
        pad: Pad,
        rng: &mut Random,
        cues: &mut Vec<Cue>,
        calm: bool,
    ) {
        s.clear();
        s.offset = self.offset;
        let bg = if self.opening && !calm {
            self.frame as usize / 5
        } else if self.new_bg {
            2
        } else {
            0
        };
        s.rect(0, 0, 128, 128, bg);
        if self.room != 31 {
            for c in &mut self.clouds {
                c.pos.x += c.speed;
                s.rect(
                    c.pos.x as i32,
                    c.pos.y as i32,
                    (c.pos.x + c.width) as i32,
                    (c.pos.y + 4.0 + (1.0 - c.width / 64.0) * 12.0) as i32,
                    if self.new_bg { 14 } else { 1 },
                );
                if c.pos.x > 128.0 {
                    c.pos = vec2(-c.width, rng.next_f32() * 120.0);
                }
            }
        }
        s.layer(map, self.room, 2);
        for i in 0..self.objects.len() {
            let o = self.objects[i];
            match o.kind {
                Platform { .. } => {
                    let (x, y) = (o.at.x as i32, o.at.y as i32 - 1);
                    s.sprite(11, x, y);
                    s.sprite(12, x + 8, y);
                }
                BigChest(_) => self.draw_chest(i, map, s, rng, cues),
                _ => {}
            }
        }
        s.layer(map, self.room, 1);
        for i in 0..self.objects.len() {
            self.draw_object(i, s, cues);
        }
        if self.room != 31 {
            if self.spawn.is_some() {
                self.draw_player(s, pad.y > 0);
            }
            if self.title >= -30 {
                self.title -= 1;
            }
            if (-30..0).contains(&self.title) {
                s.rect(24, 58, 104, 70, 0);
                match self.room {
                    11 => s.print("old site", 48, 62, 7),
                    30 => s.print("summit", 52, 62, 7),
                    n => s.print(
                        &format!("{}m", (n + 1) * 100),
                        if n < 9 { 54 } else { 52 },
                        62,
                        7,
                    ),
                }
                self.time(s, 4, 4);
            }
            if self.player.is_some() {
                self.draw_player(s, pad.y > 0);
            }
        }
        s.layer(map, self.room, 3);
        for p in &mut self.particles {
            p.pos.x += p.speed;
            p.pos.y += sin(p.phase);
            p.phase += (p.speed / 32.0).min(0.05);
            let (x, y) = (p.pos.x as i32, p.pos.y as i32);
            s.rect(x, y, x + p.size, y + p.size, p.color);
            if p.pos.x > 132.0 {
                p.pos = vec2(-4.0, rng.next_f32() * 128.0);
            }
        }
        if let Some((at, age)) = self.death {
            let age = age + 1;
            let r = (10 - age) / 5;
            for n in 0..8 {
                let a = n as f32 / 8.0;
                let pos = at + vec2(cos(a), sin(a + 0.5)) * (3.0 * age as f32);
                let (x, y) = (pos.x as i32, pos.y as i32);
                s.rect(x - r, y - r, x + r, y + r, 14 + age as usize % 2);
            }
            self.death = (age < 10).then_some((at, age));
        }
        s.rect(-5, -5, -1, 133, 0);
        s.rect(-5, -5, 133, -1, 0);
        s.rect(-5, 128, 133, 133, 0);
        s.rect(128, -5, 133, 133, 0);
        if self.room == 31 {
            s.print("press button", 42, 96, 5);
            if let Some(t) = self.flash {
                let color = match t {
                    ..=0 => 0,
                    1..=5 => 1,
                    6..=10 => 2,
                    _ if !calm && self.frame % 10 < 5 => 7,
                    _ => return,
                };
                s.swap(color);
            }
        } else if self.room == 30
            && let Some(p) = self.player
        {
            let width = (40.0 - (p.body.pos.x - 60.0).abs()).min(24.0) as i32;
            s.rect(0, 0, width, 128, 0);
            s.rect(128 - width, 0, 128, 128, 0);
        }
    }
}

#[cfg(test)]
#[path = "controls.rs"]
mod controls;
