//! Map scenery. Every random choice here belongs to the room, except for the
//! lamps that a player bumps into.
use super::*;
use crate::runtime::calc;
use crate::solids::{Rect, World};

const FILL: [u8; 4] = [40, 61, 75, 76];
const SURFACE: [u8; 4] = [108, 164, 200, 204];

fn point(v: Vec2) -> Point {
    Point { x: v.x, y: v.y }
}
fn xy(v: Vec2) -> (f32, f32) {
    (v.x, v.y)
}
fn around(at: Vec2, size: i32) -> Rect {
    Rect::new(at.x as i32 - size / 2, at.y as i32 - size / 2, size, size)
}
fn color(hex: u32) -> [u8; 4] {
    [(hex >> 16) as u8, (hex >> 8) as u8, hex as u8, 255]
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Landing {
    Deep,
    Shallow,
    Solid,
    Bottom,
}

#[derive(Clone)]
struct Fall {
    at: Vec2,
    height: i32,
    landing: Landing,
}
impl Fall {
    fn trace(
        at: Vec2,
        bottom: i32,
        water: impl Fn(Rect) -> bool,
        solid: impl Fn(Rect) -> bool,
    ) -> Self {
        let mut height = 8;
        let landing = loop {
            let probe = Rect::new(at.x as i32, at.y as i32 + height, 8, 8);
            if probe.y >= bottom {
                break Landing::Bottom;
            }
            if water(probe) {
                break if solid(Rect {
                    height: 16,
                    ..probe
                }) {
                    Landing::Shallow
                } else {
                    Landing::Deep
                };
            }
            if solid(probe) {
                break Landing::Solid;
            }
            height += 8;
        };
        Self {
            at,
            height,
            landing,
        }
    }
}

#[derive(Clone)]
struct Column {
    at: Vec2,
    size: Vec2,
    front: bool,
    lines: Vec<f32>,
}
impl Column {
    fn x(&self, camera: Vec2) -> f32 {
        self.at.x + (self.at.x + self.size.x * 0.5 - camera.x) * if self.front { 0.2 } else { -0.6 }
    }
}

#[derive(Clone)]
enum Fixture {
    Hanging {
        length: i32,
        speed: f32,
    },
    Lantern {
        mirror: bool,
        wiggle: f32,
        direction: f32,
    },
}

/// What the player touches things with: their hitbox and hurtbox, both empty
/// once they are dead.
fn reach(player: &Player) -> (Rect, Rect) {
    if player.state() == State::Dead {
        (Rect::new(0, 0, 0, 0), Rect::new(0, 0, 0, 0))
    } else {
        (to_solids(player.hitbox()), to_solids(player.hurtbox()))
    }
}

#[derive(Clone)]
struct Lamp {
    at: Vec2,
    angle: f32,
    cooldown: f32,
    kind: Fixture,
}
impl Lamp {
    fn light(&self, t: f32) -> lighting::Light {
        let (at, alpha, start, end) = match self.kind {
            Fixture::Hanging { length, .. } => (
                self.at + calc::angle_to_vector(self.angle + FRAC_PI_2, (length - 4) as f32),
                1.,
                24.,
                48.,
            ),
            Fixture::Lantern { .. } => (self.at, 0.95 + t.sin() * 0.05, 32., 64.),
        };
        lighting::Light {
            x: at.x,
            y: at.y,
            color: lighting::WHITE,
            alpha,
            start,
            end,
            visible: true,
        }
    }
    fn update(
        &mut self,
        hit: Rect,
        hurt: Rect,
        feet: Vec2,
        speed: Vec2,
        r: &mut Random,
    ) -> Option<&'static str> {
        self.cooldown -= DELTA;
        match &mut self.kind {
            Fixture::Lantern {
                wiggle, direction, ..
            } => {
                let mut event = None;
                if hurt.overlaps(around(self.at, 8)) {
                    if self.cooldown > 0.0 {
                        self.cooldown = 0.5
                    } else if speed != Vec2::ZERO {
                        self.cooldown = 0.5;
                        *direction = r.facing() as f32;
                        *wiggle = 2.5;
                        event = Some("event:/game/03_resort/lantern_bump");
                    }
                }
                self.angle =
                    *direction * (PI / 6.) * (*wiggle / 2.5) * ((2.5 - *wiggle) * TAU * 1.2).sin();
                *wiggle = (*wiggle - DELTA).max(0.);
                event
            }
            Fixture::Hanging {
                length,
                speed: angular,
            } => {
                let mut bump = false;
                if hit.overlaps(Rect::new(
                    self.at.x as i32 - 4,
                    self.at.y as i32,
                    8,
                    *length,
                )) {
                    *angular = -speed.x * 0.005 * ((feet.y - self.at.y) / *length as f32);
                    if angular.abs() < 0.1 {
                        *angular = 0.
                    } else {
                        bump = true
                    }
                }
                let sign = |v: f32| calc::sign(v).unwrap() as f32;
                let was = self.angle;
                let mut strength = if sign(was) == sign(*angular) { 8. } else { 6. };
                if was.abs() < 0.5 {
                    strength *= 0.5
                }
                if was.abs() < 0.25 {
                    strength *= 0.5
                }
                *angular -= sign(was) * strength * DELTA;
                self.angle = (was + *angular * DELTA).clamp(-0.4, 0.4);
                if self.angle.abs() < 0.02 && angular.abs() < 0.2 {
                    self.angle = 0.;
                    *angular = 0.;
                } else if sign(was) != sign(self.angle) && angular.abs() > 0.5 {
                    bump = true
                }
                if bump && self.cooldown <= 0. {
                    self.cooldown = 0.25;
                    Some("event:/game/02_old_site/lantern_hit")
                } else {
                    None
                }
            }
        }
    }
}

#[derive(Clone)]
struct Web {
    a: Vec2,
    b: Vec2,
    spurs: Vec<(Vec2, f32)>,
    phase: f32,
    color: [u8; 4],
    anchored: bool,
}
#[derive(Clone)]
struct Cloth {
    color: [u8; 4],
    width: usize,
    height: f32,
    gap: f32,
}
#[derive(Clone)]
struct Line {
    a: Vec2,
    b: Vec2,
    cloths: [Cloth; 10],
    phase: f32,
    droop: f32,
}
#[derive(Clone)]
struct Beam {
    at: Vec2,
    width: i32,
    length: f32,
    angle: f32,
    flag: String,
    alpha: f32,
    phase: f32,
}
#[derive(Clone)]
struct Rock {
    home: Vec2,
    at: Vec2,
    push: Vec2,
    deceleration: f32,
    phase: f32,
    spin: f32,
    tile: usize,
}
#[derive(Clone)]
struct Foreground {
    at: Vec2,
    name: &'static str,
    parallax: f32,
    phase: f32,
}
#[derive(Clone)]
struct Cloud {
    at: Vec2,
    parallax: f32,
    phase: f32,
    frequency: f32,
    frame: usize,
    flip: f32,
}
#[derive(Clone)]
struct Number {
    at: Vec2,
    collected: bool,
    timer: f32,
}

#[derive(Clone)]
struct Creature {
    home: Vec2,
    at: Vec2,
    target: Vec2,
    change: f32,
    follow: f32,
    offset: Vec2,
    velocity: Vec2,
    bump: Vec2,
    trail: [Vec2; 10],
    color: [u8; 4],
}
impl Creature {
    fn target(home: Vec2, last: Vec2, r: &mut Random) -> Vec2 {
        loop {
            let distance = r.next_f32() * 32.;
            let to = home + calc::angle_to_vector(r.next_angle(), distance);
            if (to - last).length() >= 8. {
                return to;
            }
        }
    }
    fn new(home: Vec2, r: &mut Random) -> Self {
        let at = Self::target(home, Vec2::ZERO, r);
        Self {
            home,
            at,
            target: at,
            change: 0.,
            follow: 0.,
            offset: Vec2::ZERO,
            velocity: Vec2::ZERO,
            bump: Vec2::ZERO,
            trail: [at; 10],
            color: color([0xc34fc7, 0x4f95c7, 0x53c74f][r.below(3)]),
        }
    }
    fn update(&mut self, r: &mut Random, bounds: maps::Rect, hurt: Rect, center: Vec2, speed: f32) {
        if hurt.overlaps(around(self.at, 20)) && speed * 0.3 > self.bump.length() {
            self.bump = calc::safe_normalize_len(self.at - center, speed * 0.3);
            if (center - self.home).length() < 200. {
                self.follow = r.range_f32(6., 12.);
                self.change = 0.;
            }
        }
        self.change -= DELTA;
        let follows = self.follow > 0.;
        if follows {
            self.follow -= DELTA;
            if self.change <= 0. {
                self.change = r.range_f32(0.8, 2.);
                let side = r.facing() as f32;
                self.offset = vec2(side * (8 + r.below(8)) as f32, r.range_f32(-20., 0.));
            }
            self.target = center + self.offset;
            if (self.at - self.home).length() > 200. || self.follow <= 0. {
                self.follow = 0.;
                self.change = 0.;
            }
        } else if self.change <= 0. {
            self.change = r.range_f32(0.8, 4.);
            self.target = Self::target(self.home, self.target, r);
        }
        let (accel, max) = if follows { (120., 70.) } else { (90., 40.) };
        self.velocity += calc::safe_normalize_len(self.target - self.at, accel * DELTA);
        self.velocity = calc::safe_normalize_len(self.velocity, self.velocity.length().min(max));
        self.bump = calc::approach_vector(self.bump, Vec2::ZERO, 80. * DELTA);
        self.at += (self.velocity + self.bump) * DELTA;
        let mut last = self.at;
        for node in &mut self.trail {
            let dir = calc::safe_normalize_or(*node - last, vec2(0., 1.)) + vec2(0., 0.05);
            *node = calc::approach_vector(*node, last + dir * 2., 128. * DELTA);
            last = *node;
        }
        self.at.x = self
            .at
            .x
            .clamp((bounds.x + 4) as f32, (bounds.x + bounds.width - 4) as f32);
        self.at.y = self
            .at
            .y
            .clamp((bounds.y + 4) as f32, (bounds.y + bounds.height - 4) as f32);
    }
}

#[derive(Clone, Default)]
pub(crate) struct Props {
    bounds: maps::Rect,
    time: f32,
    falls: Vec<Fall>,
    columns: Vec<Column>,
    lamps: Vec<Lamp>,
    webs: Vec<Web>,
    lines: Vec<Line>,
    beams: Vec<Beam>,
    rocks: Vec<Rock>,
    foreground: Vec<Foreground>,
    clouds: Vec<Cloud>,
    creatures: Vec<Creature>,
    numbers: Vec<Number>,
    pc: Option<Vec2>,
}

impl Props {
    pub(crate) fn load(
        room: &Room,
        session: &Session,
        world: &World,
        water: &Boundaries,
        r: &mut Random,
    ) -> Self {
        let mut props = Self {
            bounds: room.bounds,
            ..Self::default()
        };
        let place = |p: Point| vec2(room.bounds.x as f32 + p.x, room.bounds.y as f32 + p.y);
        let solid = |area| world.solid_at(area).is_some();
        for e in &room.entities {
            let at = place(e.position);
            let attr = &e.attributes;
            match e.name.as_str() {
                "waterfall" => props.falls.push(Fall::trace(
                    at,
                    room.bounds.y + room.bounds.height,
                    |rect| water.water_in(rect).is_some(),
                    solid,
                )),
                "bigWaterfall" => {
                    let front = attr.text("layer").as_deref() == Some("FG");
                    let w = e.width as f32;
                    let mut lines = if front {
                        vec![3., w - 4.]
                    } else {
                        vec![6., w - 7.]
                    };
                    if w > 16. {
                        for _ in 0..r.below(e.width as usize / 16) {
                            lines.push(r.range_f32(8., w - 8.))
                        }
                    }
                    props.columns.push(Column {
                        at,
                        size: vec2(w, e.height as f32),
                        front,
                        lines,
                    });
                }
                "hanginglamp" | "resortLantern" => {
                    let (at, kind) = if e.name == "hanginglamp" {
                        (
                            at + vec2(4., 0.),
                            Fixture::Hanging {
                                length: e.height.max(16),
                                speed: 0.,
                            },
                        )
                    } else {
                        (
                            at,
                            Fixture::Lantern {
                                mirror: solid(around(at + vec2(8., 0.), 8)),
                                wiggle: 0.,
                                direction: 1.,
                            },
                        )
                    };
                    props.lamps.push(Lamp {
                        at,
                        angle: 0.,
                        cooldown: 0.,
                        kind,
                    });
                }
                "cobweb" => {
                    let b = place(e.nodes[0]);
                    let attached = |p| solid(around(p, 4));
                    let spurs = e.nodes[1..]
                        .iter()
                        .map(|p| place(*p))
                        .filter(|p| attached(*p))
                        .map(|p| (p, r.range_f32(0.3, 0.7)))
                        .collect();
                    let tint = match session.area.id {
                        5 => 0x9f2166,
                        10 => [0x42c192, 0xaf36a8, 0x3474a6][r.below(3)],
                        _ => 0x696a6a,
                    };
                    props.webs.push(Web {
                        a: at,
                        b,
                        spurs,
                        phase: r.next_f32(),
                        color: color(tint),
                        anchored: attached(at) && attached(b),
                    });
                }
                "clothesline" | "cliffflag" => {
                    let cliff = e.name == "cliffflag";
                    let palette = if cliff {
                        [0xd85f2f, 0xd82f63, 0x2fd8a2, 0xd8d62f]
                    } else {
                        [0x0d2e6b, 0x3d2688, 0x4f6e9d, 0x47194a]
                    };
                    let b = place(e.nodes[0]);
                    let (a, b) = if at.x <= b.x { (at, b) } else { (b, at) };
                    let cloths = std::array::from_fn(|_| Cloth {
                        color: color(palette[r.below(4)]),
                        height: if cliff { 10. } else { (8 + r.below(12)) as f32 },
                        width: if cliff { 10 } else { 8 + r.below(8) },
                        gap: (2 + r.below(6)) as f32,
                    });
                    props.lines.push(Line {
                        a,
                        b,
                        cloths,
                        phase: r.next_angle(),
                        droop: if cliff { 0.2 } else { 0.6 },
                    });
                }
                "lightbeam" => props.beams.push(Beam {
                    at,
                    width: e.width,
                    length: e.height as f32,
                    angle: attr.float("rotation").unwrap_or_default().to_radians(),
                    flag: attr.text("flag").unwrap_or_default().into_owned(),
                    alpha: 0.,
                    phase: r.next_f32() * 1000.,
                }),
                "floatingDebris" => props.rocks.push(Rock {
                    home: at,
                    at,
                    push: Vec2::ZERO,
                    deceleration: 64.,
                    tile: r.below(8),
                    spin: [-2., -1., 0., 0., 0., 0., 0., 0., 0., 1., 2.][r.below(11)]
                        * 40f32.to_radians(),
                    phase: r.next_angle(),
                }),
                "foregroundDebris" => props.foreground.push(Foreground {
                    at,
                    name: ["scenery/fgdebris/rock_a", "scenery/fgdebris/rock_b"][r.below(2)],
                    parallax: r.range_f32(0.05, 0.13),
                    phase: r.next_angle(),
                }),
                "summitcloud" => props.clouds.push(Cloud {
                    at,
                    parallax: r.range_f32(0.2, 0.3),
                    phase: r.next_angle(),
                    frequency: r.range_f32(0.05, 0.15),
                    frame: r.below(3),
                    flip: r.facing() as f32,
                }),
                "moonCreature" => {
                    let first = Creature::new(at, r);
                    let start = first.at;
                    props.creatures.push(first);
                    for _ in 1..attr.int("number").unwrap_or(1) {
                        let home = start + vec2(r.below(8) as f32 - 4., r.below(8) as f32 - 4.);
                        props.creatures.push(Creature::new(home, r));
                    }
                }
                "powerSourceNumber" => {
                    // The shipped implementation always uses the same glyph. The key IDs differ.
                    let collected = attr.text("keys").unwrap_or_default().split(',').all(|key| {
                        let (room, id) = key.split_once(':').expect("map key room:id");
                        session
                            .do_not_load
                            .contains(&EntityId::new(room, id.parse().expect("map key id")))
                    });
                    props.numbers.push(Number {
                        at,
                        collected,
                        timer: 0.,
                    });
                }
                "kevins_pc" => props.pc = Some(at),
                _ => {}
            }
        }
        props
    }

    pub(crate) fn sounds(&self, camera: Point) -> Vec<(&'static str, Point)> {
        let mut sounds = Vec::new();
        let center = vec2(camera.x + 160., camera.y + 90.);
        for fall in &self.falls {
            let bottom = fall.at.y + fall.height as f32;
            sounds.push((
                "event:/env/local/waterfall_small_main",
                Point {
                    x: fall.at.x,
                    y: center.y.clamp(fall.at.y, bottom),
                },
            ));
            let entry = if fall.landing == Landing::Deep {
                "event:/env/local/waterfall_small_in_deep"
            } else {
                "event:/env/local/waterfall_small_in_shallow"
            };
            sounds.push((
                entry,
                Point {
                    x: fall.at.x,
                    y: bottom,
                },
            ));
        }
        for col in self.columns.iter().filter(|c| c.front) {
            sounds.push((
                "event:/env/local/waterfall_big_main",
                Point {
                    x: col.x(center),
                    y: center.y.clamp(col.at.y, col.at.y + col.size.y),
                },
            ));
        }
        if let Some(at) = self.pc {
            sounds.push((
                "event:/new_content/env/local/kevinpc",
                point(at - vec2(0., 16.)),
            ))
        }
        sounds
    }

    pub(crate) fn explode(&mut self, blast: &puffers::Blast) {
        for rock in &mut self.rocks {
            if blast.reaches(around(rock.at, 12)) {
                rock.push = calc::safe_normalize_len(rock.at - blast.at, 160.);
                rock.deceleration = 256.;
            }
        }
    }

    /// Lets the player set lamps swinging. This is part of the player's own turn,
    /// and `r` the level's stream.
    pub(crate) fn swing_lamps(
        &mut self,
        player: &Player,
        r: &mut Random,
    ) -> Vec<(&'static str, Point)> {
        let (hit, hurt) = reach(player);
        let mut cues = Vec::new();
        for lamp in &mut self.lamps {
            if let Some(event) = lamp.update(hit, hurt, player.place(), player.speed, r) {
                let light = lamp.light(self.time);
                cues.push((
                    event,
                    Point {
                        x: light.x,
                        y: light.y,
                    },
                ));
            }
        }
        cues
    }

    pub(crate) fn update(
        &mut self,
        player: &Player,
        session: &Session,
        r: &mut Random,
    ) {
        self.time += DELTA;
        let center = player.center();
        let (_, hurt) = reach(player);
        for beam in &mut self.beams {
            if beam.flag.is_empty() || session.flag(&beam.flag) {
                let dir = calc::angle_to_vector(beam.angle + FRAC_PI_2, 1.);
                let along = calc::dot(center - beam.at, dir).clamp(0., 10000.);
                let target = if (beam.at + dir * along - center).length() > beam.width as f32 * 0.5
                {
                    1.
                } else {
                    ((along - 8.) / beam.length).clamp(0., 1.)
                };
                beam.alpha = calc::approach(beam.alpha, target, 4. * DELTA);
            }
        }
        for rock in &mut self.rocks {
            if hurt.overlaps(around(rock.at, 12)) {
                let speed = player.speed.length() * 0.2;
                if speed > rock.push.length() {
                    rock.push = calc::safe_normalize_len(rock.at - center, speed);
                }
                rock.deceleration = 64.;
            }
            if rock.push != Vec2::ZERO {
                rock.at += rock.push * DELTA;
                rock.push = calc::approach_vector(rock.push, Vec2::ZERO, rock.deceleration * DELTA);
            } else {
                rock.at = calc::approach_vector(rock.at, rock.home, 6. * DELTA)
            }
        }
        for c in &mut self.creatures {
            c.update(r, self.bounds, hurt, center, player.speed.length())
        }
        if session.flag("disable_lightning") {
            for n in &mut self.numbers {
                if !n.collected {
                    n.timer += DELTA
                }
            }
        }
    }

    pub(crate) fn lights(&self) -> impl Iterator<Item = (lighting::Light, f32)> + '_ {
        self.lamps.iter().map(|lamp| {
            (
                lamp.light(self.time),
                if matches!(lamp.kind, Fixture::Hanging { .. }) {
                    48.
                } else {
                    8.
                },
            )
        })
    }
}

fn curve(a: Vec2, b: Vec2, sag: f32, p: f32) -> Vec2 {
    a + (b - a) * p + vec2(0., 2. * sag * p * (1. - p))
}

struct Canvas<'a> {
    level: &'a Level,
    frame: &'a mut Frame,
    view: (i32, i32),
}
impl Canvas<'_> {
    fn rect(&mut self, at: Vec2, w: f32, h: f32, tint: [u8; 4]) {
        let x = at.x.floor() as i32 - self.view.0;
        let y = at.y.floor() as i32 - self.view.1;
        for row in y.max(0)..(y + h.ceil() as i32).min(HEIGHT as i32) {
            for col in x.max(0)..(x + w.ceil() as i32).min(WIDTH as i32) {
                self.frame.blend(col, row, tint);
            }
        }
    }
    fn line(&mut self, a: Vec2, b: Vec2, tint: [u8; 4]) {
        self.level
            .draw_segment(self.frame, a, b, tint.map(|v| v as f32 / 255.));
    }
    fn web(&mut self, web: &Web, t: f32) {
        let sag = 8. + (web.phase + t).sin() * 4.;
        let edge = lighting::lerp_color(web.color, color(0x0f0e17), 0.2);
        let mut strand = |a, b, steps| {
            let mut last = a;
            for i in 1..=steps {
                let next = curve(a, b, sag, i as f32 / steps as f32);
                self.line(
                    last,
                    next,
                    if i <= 2 || i >= steps - 1 {
                        edge
                    } else {
                        web.color
                    },
                );
                last = next + calc::safe_normalize(last - next);
            }
        };
        for &(p, along) in &web.spurs {
            strand(p, curve(web.a, web.b, sag, along), 4)
        }
        strand(web.a, web.b, 12);
    }
    fn clothes(&mut self, line: &Line, t: f32) {
        let length = (line.b - line.a).length();
        let phase = t + line.phase;
        let sag = length / 8. * (1. + phase.sin() * 0.3);
        let mut p = 0.;
        let mut last = line.a;
        for cloth in line.cloths.iter().cycle() {
            p += cloth.gap / length;
            let a = curve(line.a, line.b, sag, p.min(1.));
            self.line(last, a, color(0x606082));
            if p >= 1. {
                break;
            }
            p += cloth.width as f32 / length;
            let b = curve(line.a, line.b, sag, p.min(1.));
            self.line(a, b, color(0x606082));
            if p >= 1. {
                break;
            }
            let sag = cloth.width as f32 * line.droop * (1. + (phase * 2. + p).sin() * 0.4);
            let mut prev = a;
            for i in 1..=cloth.width {
                let next = curve(a, b, sag, i as f32 / cloth.width as f32);
                self.rect(prev, next.x - prev.x + 1., cloth.height, cloth.color);
                prev = next;
            }
            for end in [a, b] {
                self.rect(
                    end,
                    1.,
                    cloth.height,
                    lighting::lerp_color(cloth.color, lighting::WHITE, 0.1),
                );
                self.rect(end - vec2(0., 1.), 1., 3., color(0x808080));
            }
            last = b;
        }
    }
    fn waterfall(&mut self, f: &Fall, t: f32) {
        let wet = matches!(f.landing, Landing::Deep | Landing::Shallow);
        for x in -1..=8 {
            let edge = !(1..7).contains(&x);
            let wave = if wet {
                (t * TAU / 0.3 - x as f32 * 0.65).sin() * 1.5 + 1.5
            } else {
                0.
            };
            self.rect(
                f.at + vec2(x as f32, 0.),
                1.,
                f.height as f32 + wave,
                if edge { SURFACE } else { FILL },
            );
        }
        if f.landing != Landing::Bottom {
            let base = f.at + vec2(4., f.height as f32 + 2.);
            for i in 0..8 {
                let age = (t * 4. + i as f32 / 8.).fract();
                let dx = (i as f32 * 3.7).sin() * (4. + age * 4.);
                self.rect(base + vec2(dx, -24. * age * (1. - age)), 1., 1., SURFACE);
            }
            if wet {
                let span = (t / 0.3).fract() * 12.;
                for side in [-1., 1.] {
                    self.rect(base + vec2(side * span - 1., -2.), 3., 1., SURFACE)
                }
            }
        }
    }
    fn column(&mut self, col: &Column, camera: Vec2, t: f32, fade: f32) {
        let x = col.x(camera);
        let y = col.at.y;
        let (w, h) = xy(col.size);
        let (fill, edge) = if col.front {
            (FILL, SURFACE)
        } else {
            ([12, 50, 70, 76], [68, 109, 120, 127])
        };
        let fade_color = |c: [u8; 4]| c.map(|v| (v as f32 * fade) as u8);
        let edge = fade_color(edge);
        self.rect(vec2(x, y), w, h, fade_color(fill));
        if col.front {
            for dx in [-1., w - 2.] {
                self.rect(vec2(x + dx, y), 3., h, edge)
            }
            for dx in &col.lines {
                self.rect(vec2(x + dx, y), 1., h, edge)
            }
        } else {
            let mut row = y.max((self.view.1 as f32 / 3.).floor() * 3.);
            while row < (y + h).min(self.view.1 as f32 + 180.) {
                let wave = ((row / 6. - t * 8.).sin() * 2.).trunc();
                self.rect(vec2(x, row), 4. + wave, 3., edge);
                self.rect(vec2(x + w - 4. + wave, row), 4. - wave, 3., edge);
                for dx in &col.lines {
                    self.rect(vec2(x + wave + dx, row), 1., 3., edge)
                }
                row += 3.;
            }
        }
    }
    fn lamp(&mut self, lamp: &Lamp, t: f32) {
        let at = lamp.at;
        let level = self.level;
        match lamp.kind {
            Fixture::Lantern { mirror, .. } => {
                let flip = if mirror { -1. } else { 1. };
                level.draw_scaled(
                    self.frame,
                    ("objects/resortLantern/holder", 0),
                    point(at),
                    (0.5, 0.5),
                    (flip, 1.),
                    0.,
                    1.,
                );
                let image = [0, 0, 1, 2, 1][(t / 0.3) as usize % 5];
                if let Some(sprite) = level.atlas.frame("objects/resortLantern/lantern", image) {
                    level.paint(
                        self.frame,
                        sprite,
                        Brush {
                            at: xy(at - vec2(flip, 5.)),
                            origin: (7., 7.),
                            scale: (flip, 1.),
                            angle: lamp.angle,
                            ..Brush::default()
                        },
                    );
                }
            }
            Fixture::Hanging { length, .. } => {
                if let Some(sheet) = level.atlas.sprite("objects/hanginglamp") {
                    for outline in [true, false] {
                        for i in (0..length).step_by(8).chain([-8]) {
                            let row = if i < 0 {
                                0
                            } else if i == length - 8 {
                                16
                            } else {
                                8
                            };
                            let sprite = piece(sheet, (0, row), (8, 8));
                            let offsets: &[(f32, f32)] = if outline {
                                &[(-1., 0.), (1., 0.), (0., -1.), (0., 1.)]
                            } else {
                                &[(0., 0.)]
                            };
                            for &(dx, dy) in offsets {
                                level.paint(
                                    self.frame,
                                    &sprite,
                                    Brush {
                                        at: (at.x + dx, at.y + dy),
                                        origin: (4., -i.max(0) as f32),
                                        angle: if i < 0 { 0. } else { lamp.angle },
                                        tint: if outline { [0., 0., 0., 1.] } else { [1.; 4] },
                                        ..Brush::default()
                                    },
                                );
                            }
                        }
                    }
                }
            }
        }
    }
    fn beam(&mut self, b: &Beam, t: f32) {
        let Some(sprite) = self.level.atlas.sprite("util/lightbeam") else {
            return;
        };
        let time = t + b.phase;
        let mut strip = |offset: f32, w: f32, len: f32, alpha: f32| {
            if w < 1. {
                return;
            }
            let opacity = b.alpha * alpha;
            self.level.paint(
                self.frame,
                sprite,
                Brush {
                    at: xy(b.at + calc::angle_to_vector(b.angle, offset)),
                    origin: (0., 0.5),
                    scale: (len / sprite.width as f32, w),
                    angle: b.angle + FRAC_PI_2,
                    tint: [0.8 * opacity, opacity, opacity, opacity],
                },
            );
        };
        strip(
            0.,
            b.width as f32,
            b.length - 4. + (time * 2.).sin() * 4.,
            0.4,
        );
        for i in (0..b.width).step_by(4) {
            let i = i as f32;
            let off = time + i * 0.6;
            let w = 4. + (off * 0.5 + 1.2).sin() * 4.;
            let x = ((off + i * 32.) * 0.1 + (off * 0.05 + i * 0.1).sin() * 0.25).sin()
                * (b.width as f32 - w)
                * 0.5;
            strip(
                x,
                w,
                b.length + (off * 0.25).sin() * 8.,
                0.6 + (off + 0.8).sin() * 0.3,
            );
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Layer {
    Background,
    Back,
    Lamps,
    Front,
    Water,
    Overlay,
}

impl Props {
    pub(crate) fn draw(&self, level: &Level, frame: &mut Frame, layer: Layer, fade: f32) {
        let view = level.view();
        let camera = vec2(view.0 as f32 + 160., view.1 as f32 + 90.);
        let mut canvas = Canvas { level, frame, view };
        let t = self.time;
        match layer {
            Layer::Background => {
                for c in self.columns.iter().filter(|c| !c.front) {
                    canvas.column(c, camera, t, fade)
                }
            }
            Layer::Back => {
                for l in &self.lines {
                    canvas.clothes(l, t)
                }
                if let Some(at) = self.pc {
                    level.draw_named(canvas.frame, "objects/kevinspc/pc", xy(at), (0.5, 1.), 0);
                    if let Some(sheet) = level.atlas.sprite("objects/kevinspc/spectogram") {
                        let x = ((t / 22.).fract() * (sheet.width - 32) as f32) as i32;
                        let window = piece(sheet, (x, 0), (32, 18));
                        let corner = at - vec2(16., 39.);
                        level.paint(
                            canvas.frame,
                            &window,
                            Brush {
                                at: xy(corner),
                                ..Brush::default()
                            },
                        );
                        canvas.rect(corner, 32., 18., [0, 0, 0, 63]);
                    }
                }
            }
            Layer::Lamps => {
                for lamp in &self.lamps {
                    canvas.lamp(lamp, t)
                }
            }
            Layer::Front => {
                for web in self.webs.iter().filter(|w| w.anchored) {
                    canvas.web(web, t)
                }
                if !self.rocks.is_empty()
                    && let Some(sheet) = level.atlas.sprite("scenery/debris")
                {
                    for rock in &self.rocks {
                        let at = rock.at + vec2(0., (t * 0.4 * TAU + rock.phase).sin() * 2.);
                        if (at.x - camera.x).abs() > 168. || (at.y - camera.y).abs() > 98. {
                            continue;
                        }
                        let x = rock.tile * 8;
                        let tile = piece(sheet, (x as i32, 0), (8, 8));
                        level.paint(
                            canvas.frame,
                            &tile,
                            Brush {
                                at: xy(at),
                                origin: (4., 4.),
                                angle: t * rock.spin,
                                ..Brush::default()
                            },
                        );
                    }
                }
            }
            Layer::Water => {
                for beam in self.beams.iter().filter(|b| b.alpha > 0.) {
                    canvas.beam(beam, t)
                }
                for fall in &self.falls {
                    canvas.waterfall(fall, t)
                }
            }
            Layer::Overlay => {
                for n in &self.numbers {
                    level.draw_named(
                        canvas.frame,
                        "scenery/powersource_numbers/1",
                        xy(n.at),
                        (0., 0.),
                        0,
                    );
                    if n.timer > 0. {
                        let a = (n.timer * 4.).min(1.) * calc::sine_map(n.timer * 2., 0.5, 0.9);
                        level.draw_scaled(
                            canvas.frame,
                            ("scenery/powersource_numbers/1_glow", 0),
                            point(n.at),
                            (0., 0.),
                            (1., 1.),
                            0.,
                            a,
                        );
                    }
                }
                if !self.clouds.is_empty() {
                    let name = "scenery/summitclouds/cloud";
                    let frames = [0, 1, 3]; // The atlas skips cloud02.
                    for cloud in &self.clouds {
                        let at = cloud.at
                            + (cloud.at + vec2(64., 32.) - camera) * cloud.parallax
                            + vec2(0., (t * TAU * cloud.frequency + cloud.phase).sin() * 8.);
                        level.draw_scaled(
                            canvas.frame,
                            (name, frames[cloud.frame]),
                            point(at),
                            (0.5, 0.5),
                            (cloud.flip, 1.),
                            0.,
                            1.,
                        );
                    }
                }
                for c in &self.creatures {
                    for (i, &node) in c.trail.iter().enumerate().rev() {
                        let f = i as f32 / 9.;
                        let size = 3. - 2. * f;
                        let tint = lighting::lerp_color(
                            c.color,
                            lighting::lerp_color(color(0xbde4ee), color(0x2f2941), f),
                            0.5,
                        );
                        canvas.rect(node - vec2(size * 0.5, size * 0.5), size, size, tint);
                    }
                    level.draw_framed(
                        canvas.frame,
                        ("scenery/moon_creatures/tiny", (t / 0.08) as usize % 6),
                        point(calc::floor_vector(c.at)),
                        (0.5, 0.5),
                        false,
                    );
                }
                for col in self.columns.iter().filter(|c| c.front) {
                    canvas.column(col, camera, t, fade)
                }
                for f in &self.foreground {
                    let at = f.at + (f.at - camera) * f.parallax;
                    for i in (0..level.atlas.frames(f.name).count()).rev() {
                        let y = (t * 0.4 * TAU + f.phase + i as f32 * 2.4).sin() * 2.;
                        level.draw_framed(
                            canvas.frame,
                            (f.name, i),
                            point(at + vec2(0., y)),
                            (0.5, 0.5),
                            false,
                        );
                    }
                }
            }
        }
    }
}

impl Props {
    pub(crate) fn transition(&mut self, player: &Player, r: &mut Random) {
        self.time += DELTA;
        for b in &mut self.beams {
            b.alpha = calc::approach(b.alpha, 0., 4. * DELTA);
        }
        for c in &mut self.creatures {
            c.update(
                r,
                self.bounds,
                to_solids(player.hurtbox()),
                player.center(),
                player.speed.length(),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn falling_water_checks_two_tiles_for_depth() {
        let trace = |floor| {
            Fall::trace(
                vec2(8., 8.),
                80,
                |rect| rect.y >= 32,
                |rect| rect.bottom() > floor,
            )
        };
        assert_eq!(trace(24).landing, Landing::Solid);
        assert_eq!(trace(40).landing, Landing::Shallow);
        assert_eq!(trace(48).landing, Landing::Deep);
        assert_eq!(trace(48).height, 24);
        let dry = Fall::trace(Vec2::ZERO, 32, |_| false, |_| false);
        assert_eq!((dry.height, dry.landing), (32, Landing::Bottom));
    }

    #[test]
    fn hanging_light_follows_its_bulb_and_lantern_debounces_contact() {
        let mut lamp = Lamp {
            at: vec2(4., 0.),
            angle: 0.,
            cooldown: 0.,
            kind: Fixture::Hanging {
                length: 32,
                speed: 0.,
            },
        };
        let mut r = Random::new(1);
        let contact = Rect::new(0, 20, 8, 11);
        assert_eq!(lamp.light(0.).y, 28.);
        let bump = |l: &mut Lamp, r: &mut Random| {
            l.update(contact, contact, vec2(4., 31.), vec2(200., 0.), r)
        };
        assert_eq!(
            bump(&mut lamp, &mut r),
            Some("event:/game/02_old_site/lantern_hit")
        );
        let light = lamp.light(0.);
        assert!(light.x > 4.);
        assert_eq!((light.start, light.end), (24., 48.));
        lamp.kind = Fixture::Lantern {
            mirror: false,
            wiggle: 0.,
            direction: 1.,
        };
        lamp.at = vec2(4., 24.);
        lamp.cooldown = 0.;
        assert_eq!(
            bump(&mut lamp, &mut r),
            Some("event:/game/03_resort/lantern_bump")
        );
        assert_eq!(bump(&mut lamp, &mut r), None);
        let light = lamp.light(0.);
        assert_eq!((light.start, light.end, light.alpha), (32., 64., 0.95));
        assert_ne!(lamp.angle, 0.);
    }

    #[test]
    #[ignore = "needs a Celeste install"]
    fn all_map_props_and_lights_load() {
        let game = std::env::var_os("CELESTE_GAME").unwrap();
        let content = Content::open(std::path::Path::new(&game)).unwrap();
        let mut totals = [0usize; 14];
        let mut maps_read = 0;
        for entry in std::fs::read_dir(content.root().join("Maps")).unwrap() {
            let path = entry.unwrap().path();
            let Some(area) = path
                .file_stem()
                .and_then(|s| s.to_str())
                .and_then(area_for_map)
            else {
                continue;
            };
            let map = maps::load(&path).unwrap();
            let mut session = Session::default();
            session.area = area;
            maps_read += 1;
            let terrain = collision(&map);
            for room in &map.rooms {
                let mut world = terrain.clone();
                let boundaries = Boundaries::load(room, false, &mut world);
                let p = Props::load(room, &session, &world, &boundaries, &mut Random::new(4));
                if path.file_stem().unwrap() == "3-CelestialResort" && room.name == "12-x" {
                    let trace = |x: i32| {
                        let f = p
                            .falls
                            .iter()
                            .find(|f| f.at.x as i32 == room.bounds.x + x)
                            .unwrap();
                        (f.height, f.landing)
                    };
                    assert_eq!(trace(264), (128, Landing::Shallow));
                    assert_eq!(trace(72), (56, Landing::Deep));
                }
                let lanterns = p.lights().filter(|(l, _)| l.end == 64.).count();
                let lamps = p.lights().filter(|(l, _)| l.end == 48.).count();
                let flags = p.lines.iter().filter(|l| l.droop == 0.2).count();
                let counts = [
                    p.falls.len(),
                    p.columns.len(),
                    lanterns,
                    lamps,
                    p.webs.len(),
                    p.lines.len() - flags,
                    flags,
                    p.beams.len(),
                    p.clouds.len(),
                    p.creatures.len(),
                    p.rocks.len(),
                    p.foreground.len(),
                    p.numbers.len(),
                    usize::from(p.pc.is_some()),
                ];
                for (total, n) in totals.iter_mut().zip(counts) {
                    *total += n
                }
            }
        }
        assert_eq!(maps_read, 27);
        // The 23 creature placements include groups of two and three.
        assert_eq!(
            totals,
            [37, 23, 111, 37, 217, 49, 41, 19, 30, 38, 2056, 13, 5, 1]
        );
    }

    #[test]
    #[ignore = "needs a Celeste install"]
    fn both_swinging_lights_reach_the_level_renderer() {
        for (map, room, start, end) in [
            ("2-OldSite", "0", 24., 48.),
            ("3-CelestialResort", "00-a", 32., 64.),
        ] {
            let level = crate::gameplay::tests::start(map, Some(room), None);
            let sources = level.light_sources();
            let lamp = level.place.actors.props.lights().next().unwrap().0;
            assert_eq!((lamp.start, lamp.end), (start, end));
            assert!(sources.contains(&lamp));
        }
    }
}
