//! BirdNPC modes outside the story-specific sequences.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Dream,
    Wall,
    Hyper,
    Fly,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Waiting,
    Caw,
    Show,
    Second,
    Closing,
    Rest,
    Startle,
    Flying,
    Gone,
}

pub(crate) struct Bird {
    mode: Mode,
    phase: Phase,
    at: Vec2,
    age: f32,
    scale: f32,
    velocity: Vec2,
    face: f32,
    flag: String,
    top: f32,
    peck: f32,
    croak: f32,
    look_up: f32,
}
impl Bird {
    pub(crate) fn load(room: &Room, session: &Session, player: Vec2) -> Option<Self> {
        let e = room.entities.iter().find(|e| e.name == "bird")?;
        let at = vec2(
            room.bounds.x as f32 + e.position.x,
            room.bounds.y as f32 + e.position.y,
        );
        let flag = format!("bird_fly_away_{}", room.name);
        let mode = match e.attributes.text("mode").as_deref()? {
            "DreamJumpTutorial" => Mode::Dream,
            "SuperWallJumpTutorial" if player.y >= at.y + 32. => Mode::Wall,
            "HyperJumpTutorial" => Mode::Hyper,
            "FlyAway" if !session.flag(&flag) => Mode::Fly,
            _ => return None,
        };
        Some(Self {
            mode,
            at,
            flag,
            top: room.bounds.y as f32,
            phase: Phase::Waiting,
            age: 0.,
            scale: 0.,
            velocity: Vec2::ZERO,
            face: if mode == Mode::Wall { 1. } else { -1. },
            peck: 0.,
            croak: 0.,
            look_up: 0.,
        })
    }
    // Credits.EventWait holds this pose for two seconds before setting AutoFly.
    pub(crate) fn credits_wait(&mut self, pose: Option<&str>) {
        if pose == Some("lookUp") {
            self.look_up += DELTA;
        }
    }
    fn enter(&mut self, phase: Phase) {
        self.phase = phase;
        self.age = 0.;
    }
    fn step(
        &mut self,
        feet: Vec2,
        center: Vec2,
        r: &mut Random,
        camera: f32,
    ) -> Option<&'static str> {
        use Phase::*;
        self.age += DELTA;
        let mut cue = None;
        self.croak = (self.croak - DELTA).max(0.);
        match self.phase {
            Waiting => {
                let ready = match self.mode {
                    Mode::Fly => self.look_up >= 2. || (feet.x - self.at.x).abs() < 120.,
                    Mode::Dream => true,
                    Mode::Wall => self.age >= 0.25,
                    Mode::Hyper => self.age >= 0.3,
                };
                if ready {
                    self.enter(Caw)
                }
            }
            Caw if self.age >= 0.72 => {
                self.enter(if self.mode == Mode::Fly { Rest } else { Show });
                // Caw returns on frame 9, while the sprite finishes through frame 13.
                self.croak = 0.4;
                cue = Some("event:/game/general/bird_squawk");
            }
            Show => {
                self.scale = (self.scale + 8. * DELTA).min(1.);
                if self.scale == 1. {
                    if self.mode == Mode::Dream
                        && (feet.x > self.at.x || (feet - self.at).length() < 32.)
                    {
                        self.enter(Closing)
                    }
                    if self.mode == Mode::Wall && self.age >= 2.125 {
                        self.enter(Second)
                    }
                }
            }
            Second if self.age >= 2. => self.enter(Closing),
            Closing => {
                self.scale = (self.scale - 8. * DELTA).max(0.);
                if self.scale == 0. {
                    self.enter(Rest)
                }
            }
            Rest => {
                let flies = match self.mode {
                    Mode::Fly => self.look_up >= 2. || (center - self.at).length() < 32.,
                    Mode::Dream => (feet - self.at).length() < 24.,
                    Mode::Wall => {
                        self.age >= 2. && feet.y <= self.at.y && feet.x > self.at.x + 144.
                    }
                    Mode::Hyper => false,
                };
                if flies {
                    self.enter(Startle);
                    cue = Some("event:/game/general/bird_startle");
                } else if self.mode == Mode::Wall && self.age >= 2. {
                    self.enter(Show)
                }
            }
            Startle => {
                let v = 20. + 80. * (1. - (self.age / 0.8).min(1.)).powi(3);
                self.at += vec2(-self.face * v, -v) * DELTA;
                if self.age >= 0.8 {
                    self.enter(Flying);
                    self.face = -self.face;
                    self.velocity = vec2(20. * self.face, -40.);
                }
            }
            Flying => {
                self.velocity += vec2(140. * self.face, -120.) * DELTA;
                self.at += self.velocity * DELTA;
                if self.at.y <= self.top {
                    self.enter(Gone)
                }
            }
            _ => {}
        }
        if self.croak <= 0. && matches!(self.phase, Waiting | Show | Second | Rest | Closing) {
            let old = self.peck;
            self.peck += DELTA;
            if old < 1.48
                && self.peck >= 1.48
                && self.at.x > camera + 64.
                && self.at.x < camera + 256.
            {
                cue = Some("event:/game/general/bird_peck")
            }
            let idle_weight = if self.mode == Mode::Wall { 0.8 } else { 0.5 };
            if (old < 1. && self.peck >= 1. && r.next_f64() < idle_weight) || self.peck >= 2.04 {
                self.peck = 0.;
            }
        } else {
            self.peck = 0.;
        }
        cue
    }
    pub(crate) fn update(
        &mut self,
        player: &Player,
        session: &mut Session,
        r: &mut Random,
        camera: f32,
    ) -> Option<(&'static str, Point)> {
        let event = self.step(player.place(), player.center(), r, camera)?;
        if self.phase == Phase::Startle {
            session.set_flag(&self.flag, true)
        }
        Some((
            event,
            Point {
                x: self.at.x,
                y: self.at.y,
            },
        ))
    }

    pub(crate) fn startle_draws(&self, now: f32, delta: f32) -> u32 {
        if self.phase != Phase::Startle {
            return 0;
        }
        // BirdNPC.Startle emits eight dust particles when it creates the
        // tween, then two feathers per interval in the first half of CubeOut.
        if self.age == 0.0 {
            return 8 * 9;
        }
        let eased = runtime::ease::cube_out(self.age / 0.8);
        if eased < 0.5 && runtime::calc::scene_interval(now, delta, 0.05) {
            return 2 * 8;
        }
        0
    }

    pub(crate) fn light(&self) -> Option<lighting::Light> {
        (self.phase != Phase::Gone).then_some(lighting::Light {
            x: self.at.x,
            y: self.at.y - 8.,
            alpha: 1.,
            color: lighting::WHITE,
            start: 8.,
            end: 32.,
            visible: true,
        })
    }
    pub(crate) fn draw(&self, level: &Level, frame: &mut Frame, front: bool) {
        use Phase::*;
        if self.phase == Gone || front != matches!(self.phase, Startle | Flying) {
            return;
        }
        let (name, index) = match self.phase {
            Caw => ("characters/bird/crow", (self.age / 0.08) as usize),
            Startle if self.age < 0.56 => ("characters/bird/crow", 29 + (self.age / 0.08) as usize),
            Startle | Flying => (
                "characters/bird/fly",
                [3, 0, 1, 2][(self.age / 0.1) as usize % 4],
            ),
            _ if self.croak > 0. => (
                "characters/bird/crow",
                9 + ((0.4 - self.croak) / 0.08) as usize,
            ),
            _ if self.peck >= 1. => (
                "characters/bird/crow",
                14 + ((self.peck - 1.) / 0.08) as usize,
            ),
            _ => ("characters/bird/crow", 0),
        };
        if let Some(sprite) = level.atlas.frame(name, index) {
            level.paint(
                frame,
                sprite,
                Brush {
                    at: (self.at.x, self.at.y),
                    origin: (16., 24.),
                    scale: (self.face, 1.),
                    ..Brush::default()
                },
            );
        }
    }
    fn prompt(&self) -> Option<Hint> {
        if self.scale <= 0. {
            return None;
        }
        Some(match self.mode {
            Mode::Dream => Hint::Dream,
            Mode::Wall if matches!(self.phase, Phase::Second | Phase::Closing) => Hint::WallJump,
            Mode::Wall => Hint::WallDash,
            Mode::Hyper => Hint::Hyper,
            Mode::Fly => return None,
        })
    }
    pub(crate) fn draw_prompt(&self, level: &Level, frame: &mut Frame) {
        let Some(hint) = self.prompt() else { return };
        let view = level.view();
        let x = self.at.x - view.0 as f32;
        let x = if level.save.assists.mirror_mode {
            WIDTH as f32 - x
        } else {
            x
        };
        let at = (
            x * HUD_SCALE as f32,
            (self.at.y - view.1 as f32 - 16.) * HUD_SCALE as f32,
        );
        let ui = &level.interface;
        let jump = &ui.bird_art.jump;
        let dash = &ui.bird_art.dash;
        let direction =
            |name: &str| Part::Icon(ui.atlas.sprite(name).expect("bird tutorial direction"));
        let mirror = level.save.assists.mirror_mode;
        let plus = Part::Text("+");
        let step = Part::Text(jump);
        let key = Part::Icon(&ui.bird_art.key);
        match hint {
            Hint::Dream => ui.bird_sign(
                frame.hud(),
                at,
                self.scale,
                step,
                &[
                    direction(if mirror {
                        "controls/directions/-1x0"
                    } else {
                        "controls/directions/1x0"
                    }),
                    plus,
                    key,
                ],
            ),
            Hint::WallDash => ui.bird_sign(
                frame.hud(),
                at,
                self.scale,
                direction("hyperjump/tutorial00"),
                &[Part::Text(dash), direction("controls/directions/0x-1")],
            ),
            Hint::WallJump => ui.bird_sign(
                frame.hud(),
                at,
                self.scale,
                direction("hyperjump/tutorial01"),
                &[step],
            ),
            Hint::Hyper => ui.bird_sign(
                frame.hud(),
                at,
                self.scale,
                step,
                &[
                    direction(if mirror {
                        "controls/directions/-1x1"
                    } else {
                        "controls/directions/1x1"
                    }),
                    plus,
                    Part::Icon(&ui.dash),
                    Part::Arrow(ui.atlas.sprite("tinyarrow").unwrap()),
                    key,
                ],
            ),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hint {
    Dream,
    WallDash,
    WallJump,
    Hyper,
}

pub(crate) struct Art {
    key: Sprite,
    jump: String,
    dash: String,
}
impl Art {
    pub(crate) fn new(key: Sprite, language: &Language) -> Self {
        Self {
            key,
            jump: language.clean("TUTORIAL_DREAMJUMP").to_owned(),
            dash: language.clean("TUTORIAL_DASH").to_owned(),
        }
    }
}

#[derive(Clone, Copy)]
enum Part<'a> {
    Text(&'a str),
    Icon(&'a Sprite),
    Arrow(&'a Sprite),
}
impl Interface {
    pub(crate) fn draw_sign(&self, screen: &mut Image, sign: &Sign, at: (f32, f32)) {
        let items: Vec<_> = sign
            .controls
            .iter()
            .filter_map(|control| {
                Some(match control {
                    Control::Text(text) => Part::Text(text),
                    Control::Direction(x, y) => {
                        Part::Icon(self.atlas.sprite(&format!("controls/directions/{x}x{y}"))?)
                    }
                    Control::Grab => Part::Icon(&self.grab),
                    Control::Dash => Part::Icon(&self.dash),
                })
            })
            .collect();
        self.bird_sign(screen, at, sign.scale, Part::Text(&sign.label), &items);
    }
    fn bird_sign(
        &self,
        screen: &mut Image,
        at: (f32, f32),
        scale: f32,
        label: Part<'_>,
        controls: &[Part<'_>],
    ) {
        const TEXT: Color = Color::rgb(0x61, 0x79, 0xe2);
        const BACK: [u8; 4] = [0x06, 0x15, 0x26, 255];
        let line = self.font.size(self.font_size).line_height() as f32;
        let width_of = |part: &Part<'_>| match part {
            Part::Text(s) => self.line(s, TEXT).1,
            Part::Icon(s) => s.width as f32 + 16.,
            Part::Arrow(s) => s.width as f32,
        };
        let row: f32 = controls.iter().map(width_of).sum();
        let (info, h) = match label {
            Part::Text(s) => (self.line(s, TEXT).1, line),
            Part::Icon(s) | Part::Arrow(s) => (s.width as f32, s.height as f32),
        };
        let w = (row.max(info) + 64.) * scale;
        let height = h + line + 32.;
        let (left, top) = (at.0 - w / 2., at.1 - height - 32.);
        fill(
            screen,
            (left - 6., top - 6.),
            (w + 12., height + 12.),
            [255; 4],
        );
        fill(screen, (left, top), (w, height), BACK);
        for i in 0..=36 {
            let width = (73. - i as f32 * 2.) * scale;
            let (x, y) = (at.0 - width / 2., top + height + i as f32);
            fill(screen, (x, y), (width, 1.), [255; 4]);
            if width > 12. {
                fill(screen, (x + 6., y), (width - 12., 1.), BACK)
            }
        }
        if w <= 3. {
            return;
        }
        let pos = (at.0, top + 16.);
        match label {
            Part::Text(s) => self.draw_line(screen, s, TEXT, pos, (0.5, 0.), scale),
            Part::Icon(s) | Part::Arrow(s) => self.draw_picture(
                screen,
                s,
                &Brush {
                    at: pos,
                    origin: (info / 2., 0.),
                    scale: (scale, 1.),
                    ..Brush::default()
                },
            ),
        }
        let y = pos.1 + h + line / 2.;
        let mut x = -row / 2.;
        for item in controls {
            let width = width_of(item);
            match item {
                Part::Text(s) => {
                    for (dy, tint) in [(2., TEXT), (-2., Color::rgb(255, 255, 255))] {
                        self.draw_line(
                            screen,
                            s,
                            tint,
                            (at.0 + 1., y + dy),
                            (-x / width, 0.5),
                            scale,
                        );
                    }
                    x += 1.;
                }
                Part::Icon(s) | Part::Arrow(s) => self.draw_picture(
                    screen,
                    s,
                    &Brush {
                        at: (at.0, y),
                        origin: (-(x + (width - s.width as f32) / 2.), (s.height / 2) as f32),
                        scale: (scale, 1.),
                        ..Brush::default()
                    },
                ),
            }
            x += width;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "needs a Celeste install"]
    fn fly_away_rolls_once_per_idle_and_emits_only_during_early_startle() {
        let mut level = crate::gameplay::tests::start("9H-Core", Some("00"), None);
        let mut bird = level.place.actors.bird.take().unwrap();
        let far = bird.at + vec2(-160.0, 0.0);
        let mut random = Random::new(1);
        let mut expected = random.clone();
        for _ in 0..60 {
            bird.step(far, far, &mut random, 0.0);
        }
        expected.next();
        assert_eq!(random.next(), expected.next());
        let at = bird.at;
        bird.enter(Phase::Rest);
        bird.step(at, at, &mut random, 0.0);
        assert_eq!(bird.startle_draws(0.0, DELTA), 72);
        bird.step(at, at, &mut random, 0.0);
        assert_eq!(bird.startle_draws(DELTA, DELTA), 0);
        assert_eq!(bird.startle_draws(0.05, DELTA), 16);
        for _ in 0..12 {
            bird.step(at, at, &mut random, 0.0);
        }
        assert_eq!(bird.startle_draws(0.25, DELTA), 0);
    }

    #[test]
    #[ignore = "needs a Celeste install"]
    fn tutorial_rooms_show_their_inputs_and_wall_sequence() {
        for (map, room, expected) in [
            ("2H-OldSite", "01", Hint::Dream),
            ("7H-Summit", "g-02", Hint::WallDash),
            ("9X-Core", "00", Hint::Hyper),
        ] {
            let mut level = crate::gameplay::tests::start(map, Some(room), None);
            let mut bird = level.place.actors.bird.take().unwrap();
            let feet = bird.at + vec2(-64., 80.);
            let mut r = Random::new(12);
            for _ in 0..90 {
                bird.step(feet, feet, &mut r, 0.);
            }
            assert_eq!(bird.prompt(), Some(expected), "{map}");
            level.camera = Point {
                x: bird.at.x - 160.,
                y: bird.at.y - 90.,
            };
            let mut frame = Frame::default();
            bird.draw_prompt(&level, &mut frame);
            assert!(frame.hud().rgba.chunks_exact(4).any(|p| p[3] > 0));
            if expected == Hint::WallDash {
                for _ in 0..120 {
                    bird.step(feet, feet, &mut r, 0.);
                }
                assert_eq!(bird.prompt(), Some(Hint::WallJump));
                for _ in 0..160 {
                    bird.step(feet, feet, &mut r, 0.);
                }
                assert_eq!(bird.prompt(), None);
            }
        }
    }

    #[test]
    #[ignore = "needs a Celeste install"]
    fn fly_away_sets_the_room_flag_and_stays_gone() {
        let mut level = crate::gameplay::tests::start("9-Core", Some("00"), None);
        let mut bird = level.place.actors.bird.take().unwrap();
        let at = bird.at;
        level.player.set_place(at);
        let mut r = Random::new(7);
        let mut heard = Vec::new();
        for _ in 0..300 {
            if let Some((event, _)) =
                bird.update(&level.player, level.save.session_mut(), &mut r, 0.)
            {
                heard.push(event)
            }
        }
        assert_eq!(
            heard,
            [
                "event:/game/general/bird_squawk",
                "event:/game/general/bird_startle"
            ]
        );
        assert!(bird.light().is_none());
        assert!(Bird::load(&level.map.rooms[level.room], level.save.session(), at).is_none());
    }
}
