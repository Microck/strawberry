//! Farewell's café and the tutorial screens outside it.

use std::collections::HashMap;
use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, PI};
use std::fs;
use std::io::{self, Read};
use std::rc::Rc;

use super::{
    Atlas, AtlasFormat, Brush, Color, Content, DELTA, Frame, HEIGHT, HUD_SCALE, Image, Interface,
    Language, Lasting, Layout, Level, Map, Node, PlayerArt, PlayerRenderer, Point, Room, Sound,
    Sprite, State, TILE_SIZE, TalkPrompt, Text, TextStyle, Vec2, WIDTH, Zoom, audio, draw_text, fill, piece,
    runtime, solids, to_solids, vec2, whole,
};
use crate::dialog::Metrics;
use crate::player::{Event, Jump};
use crate::player_render::SpriteMode;
use crate::runtime::{calc, ease};
use crate::sides::Title;
use crate::solids::{PlatformId, Rect};

const CAFE_SIGN: &str = "event:/new_content/env/local/cafe_sign";
const INSIDE_CAFE: &str = "snapshot:/game_10_inside_cafe";
const PRESENTATION_MUSIC: &str = "event:/new_content/music/lvl10/intermission_powerpoint";

pub(super) struct Cafe {
    at: Vec2,
    roof: PlatformId,
    wall: PlatformId,
    inside: bool,
    front: f32,
    camera_ease: f32,
    zoom: f32,
    start_zoom: f32,
    noise: Loop,
    neon: Loop,
    flip: (f32, f32),
    hover: TalkPrompt,
    talk_disabled_for: f32,
    talk_cooldown: f32,
    lesson: Option<Lesson>,
    wipe: Option<CafeWipe>,
}

#[derive(Default)]
struct Loop {
    index: usize,
    time: f32,
}

impl Loop {
    fn advance(&mut self, step: f32, interval: f32, count: usize) {
        self.time += step;
        if self.time >= interval {
            self.time -= interval;
            self.index = (self.index + 1) % count;
        }
    }
}

#[derive(Clone, Copy)]
enum CafeWipe {
    Start,
    Out(f32),
    Black,
    In(f32),
    Finish,
}

enum Lesson {
    Lock,
    Pan(Point, f32),
    StartZoom,
    ZoomIn(f32),
    StartComputer,
    Present(Box<Presentation>),
    Return,
    ZoomOut(f32),
    Unlock,
}

impl Cafe {
    pub(super) fn load(room: &Room, world: &mut solids::World) -> Option<Self> {
        let entity = room.entities.iter().find(|e| e.name == "wavedashmachine")?;
        let (x, y) = whole(entity.position);
        let (x, y) = (room.bounds.x + x, room.bounds.y + y);
        let front = Rect::new(x - 41, y - 59, 88, 38);
        // Only the wall opens. The roof still catches a player falling back down.
        let roof = world.add_one_way(front.x, front.y, front.width);
        world.set_surface_sound(roof, 42);
        let wall = world.add_solid(front);
        world.set_surface_sound(wall, 42);
        Some(Self {
            at: vec2(x as f32, y as f32),
            roof,
            wall,
            inside: false,
            front: 1.0,
            camera_ease: 0.0,
            zoom: 1.0,
            start_zoom: 1.0,
            noise: Loop::default(),
            neon: Loop::default(),
            flip: (1.0, 1.0),
            hover: TalkPrompt {
                age: Some(0.0),
                alpha: 1.0,
                ..TalkPrompt::default()
            },
            talk_disabled_for: 0.0,
            talk_cooldown: 0.0,
            lesson: None,
            wipe: None,
        })
    }

    fn sign(&self) -> Point {
        Point {
            x: self.at.x + 8.0,
            y: self.at.y - 16.0,
        }
    }

    fn hovering(&self, level: &Level) -> bool {
        let player = &level.player;
        let bounds = Rect::new(self.at.x as i32 - 12, self.at.y as i32 - 8, 24, 8);
        let distance = self.at.x - player.place().x;
        self.talk_disabled_for < 0.05
            && player.state() == State::Normal
            && bounds.overlaps(to_solids(player.hitbox()))
            && player.touches_ground(&level.place)
            && player.place().y < self.at.y + 4.0
            && (distance.abs() <= 16.0 || player.facing.sign() as f32 == distance.signum())
    }

    fn update_talk(&mut self, level: &mut Level) -> bool {
        let hovering = self.hovering(level);
        let display = self.inside && !matches!(level.player.state(), State::Dummy | State::Dead);
        let interact = hovering
            && self.inside
            && self.talk_cooldown <= 0.0
            && level.talk_press.is_live()
            && self.lesson.is_none();
        if interact {
            self.talk_cooldown = 0.1;
        }
        if hovering {
            self.talk_cooldown -= level.tick;
        }
        self.talk_disabled_for = if self.inside {
            0.0
        } else {
            self.talk_disabled_for + level.tick
        };
        self.hover.highlight(level, hovering, display);
        interact
    }

    fn animate(&mut self, level: &mut Level) {
        let step = level.tick;
        let target = if self.inside { 1.0 } else { 0.0 };
        self.front = calc::approach(self.front, 1.0 - target, step * 4.0);
        self.camera_ease = calc::approach(self.camera_ease, target, step * 2.0);
        let art = level.tutorials.deck.as_ref().unwrap();
        self.noise.advance(step, 0.05, art.noise.len());
        self.neon.advance(step, 0.07, art.neon.len());
        if calc::scene_interval(level.now, step, 0.05) {
            let flip = level.random.below(4);
            self.flip = (
                if flip & 1 == 0 { 1.0 } else { -1.0 },
                if flip & 2 == 0 { 1.0 } else { -1.0 },
            );
        }
    }

    fn update(&mut self, level: &mut Level, confirm: bool) {
        // Components update before the machine checks the wall. A coroutine
        // added by the talk component first runs on the following tick.
        if self.update_talk(level) {
            self.start_zoom = self.zoom;
            self.lesson = Some(Lesson::Lock);
        } else if let Some(lesson) = self.lesson.take() {
            self.lesson = self.advance_lesson(level, lesson, confirm);
        }
        if self.lesson.is_none() {
            if level.player.state() != State::Dead {
                let player = level.player.place();
                // Use the wall's rectangle even while its collision is disabled.
                let wall = level.place.solids.platform(self.wall).unwrap();
                let inside = (player.x > self.at.x - 37.0
                    && player.x < self.at.x + 46.0
                    && player.y > self.at.y - 58.0)
                    || wall.rect.overlaps(to_solids(level.player.hitbox()));
                if self.inside != inside {
                    self.inside = inside;
                    if inside {
                        level.stop_lasting(Lasting::CafeSign);
                        level.start_lasting(Lasting::InsideCafe, INSIDE_CAFE, self.sign());
                    } else {
                        level.start_lasting(Lasting::CafeSign, CAFE_SIGN, self.sign());
                        level.stop_lasting(Lasting::InsideCafe);
                    }
                }
            }
            self.zoom = 1.0 + ease::quad_in_out(self.camera_ease) * 0.75;
        }
        level
            .place
            .solids
            .platform_mut(self.wall)
            .unwrap()
            .collidable = !self.inside;
        self.animate(level);
        if level.transition.is_none() {
            let display =
                self.inside && !matches!(level.player.state(), State::Dummy | State::Dead);
            self.hover.advance(level.tick, display);
        }
    }

    fn advance_lesson(
        &mut self,
        level: &mut Level,
        lesson: Lesson,
        confirm: bool,
    ) -> Option<Lesson> {
        use Lesson::*;
        let step = level.tick;
        Some(match lesson {
            Lock => {
                level.player.start_dummy(&mut level.place);
                Pan(level.camera, 0.0)
            }
            Pan(from, progress) => {
                let target = Point {
                    x: self.at.x - 160.0,
                    y: self.at.y - 120.0,
                };
                if progress < 1.0 {
                    let p = ease::cube_out(progress);
                    level.camera = Point {
                        x: from.x + (target.x - from.x) * p,
                        y: from.y + (target.y - from.y) * p,
                    };
                    Pan(from, progress + step / 0.25)
                } else {
                    level.camera = target;
                    StartZoom
                }
            }
            StartZoom => ZoomIn(0.0),
            ZoomIn(progress) if progress < 1.0 => {
                self.zoom = calc::lerp(self.start_zoom, 10.0, ease::sine_in_out(progress));
                ZoomIn(progress + step)
            }
            ZoomIn(_) => {
                self.zoom = 10.0;
                StartComputer
            }
            StartComputer => {
                level.start_computer();
                Present(Box::new(Presentation::new(level)))
            }
            Present(mut show) => {
                if show.update(level, confirm) {
                    Return
                } else {
                    Present(show)
                }
            }
            Return => ZoomOut(0.0),
            ZoomOut(progress) if progress < 1.0 => {
                self.zoom = calc::lerp(10.0, self.start_zoom, ease::sine_in_out(progress));
                ZoomOut(progress + step)
            }
            ZoomOut(_) => {
                self.zoom = self.start_zoom;
                Unlock
            }
            Unlock => {
                level.player.stop_dummy(&mut level.place);
                level.with_music(|_, audio, _| audio.set_alt_music(""));
                return None;
            }
        })
    }

    fn draw(&self, level: &Level, frame: &mut Frame, front: bool) {
        let art = level.tutorials.deck.as_ref().unwrap();
        let building = |frame: &mut Frame, sprite: &Sprite, alpha| {
            level.paint(
                frame,
                sprite,
                Brush {
                    at: (self.at.x, self.at.y),
                    origin: (sprite.width as f32 * 0.5, sprite.height as f32),
                    tint: [alpha; 4],
                    ..Brush::default()
                },
            );
        };
        if !front {
            building(frame, &art.back, 1.0);
            let noise = &art.noise[self.noise.index];
            level.paint(
                frame,
                noise,
                Brush {
                    at: (self.at.x, self.at.y - 30.0),
                    origin: (noise.width as f32 * 0.5, noise.height as f32 * 0.5),
                    scale: self.flip,
                    tint: [0.5; 4],
                    ..Brush::default()
                },
            );
            if self.front > 0.0 {
                building(frame, &art.left, self.front);
            }
        } else if self.front > 0.0 {
            building(frame, &art.right, self.front);
            building(frame, &art.neon[self.neon.index], self.front);
        }
    }
}

impl Level {
    pub(super) fn update_cafe(&mut self, confirm: bool) {
        if let Some(mut old) = self.tutorials.leaving_cafe.take() {
            old.animate(self);
            self.tutorials.leaving_cafe = Some(old);
        }
        if let Some(mut cafe) = self.place.cafe.take() {
            cafe.update(self, confirm);
            self.place.cafe = Some(cafe);
        }
    }

    /// The push-off happens before the jump moves the player. A grab or
    /// landing, in contrast, is at the end of the move that made contact.
    pub(super) fn cafe_contact(&self, event: Event, before: Vec2) -> Option<&'static str> {
        let cafe = self.place.cafe.as_ref()?;
        let body = to_solids(self.player.hitbox());
        let (contact, sound) = match event {
            Event::Jumped(Jump::Wall(to)) => {
                let offset = before - self.player.place();
                (
                    body.offset(offset.x as i32 - 4 * to.sign(), offset.y as i32),
                    "landing",
                )
            }
            Event::Landed(_) => (body.offset(0, 1), "landing"),
            Event::Grabbed => (body.offset(self.player.facing.sign(), 0), "grab"),
            _ => return None,
        };
        let touches = |id| {
            let platform = self.place.solids.platform(id).unwrap();
            platform.collidable && platform.rect.overlaps(contact)
        };
        (touches(cafe.wall) || !matches!(event, Event::Grabbed) && touches(cafe.roof))
            .then_some(sound)
    }

    pub(super) fn can_use_cafe(&self) -> bool {
        self.place
            .cafe
            .as_ref()
            .is_some_and(|c| c.inside && c.hovering(self))
    }

    pub(super) fn using_cafe(&self) -> bool {
        self.place
            .cafe
            .as_ref()
            .is_some_and(|c| c.lesson.is_some() || c.wipe.is_some())
    }

    pub(super) fn skipping_cafe(&self) -> bool {
        self.place.cafe.as_ref().is_some_and(|c| c.wipe.is_some())
    }

    pub(super) fn skip_cafe(&mut self) {
        self.place.cafe.as_mut().unwrap().wipe = Some(CafeWipe::Start);
    }

    pub(super) fn update_cafe_skip(&mut self) {
        use CafeWipe::*;
        // Wait finishes one update before its parent resumes. Only the
        // incoming wipe joins the renderer list on the tick it is created.
        let step = DELTA / 0.25;
        let wipe = self.place.cafe.as_ref().unwrap().wipe.unwrap();
        let next = match wipe {
            Start => Some(Out(0.0)),
            Out(t) if t < 1.0 => Some(Out(calc::approach(t, 1.0, step))),
            Out(_) => Some(Black),
            Black => {
                self.with_music(|_, audio, _| audio.set_alt_music(""));
                self.stop_computer("end");
                let cafe = self.place.cafe.as_mut().unwrap();
                cafe.lesson = None;
                cafe.zoom = cafe.start_zoom;
                self.player.stop_dummy(&mut self.place);
                Some(In(step))
            }
            In(t) if t < 1.0 => Some(In(calc::approach(t, 1.0, step))),
            In(_) => Some(Finish),
            Finish => None,
        };
        self.place.cafe.as_mut().unwrap().wipe = next;
    }

    pub(super) fn draw_cafe_wipe(&self, frame: &mut Frame) {
        use CafeWipe::*;
        let Some(wipe) = self.place.cafe.as_ref().and_then(|c| c.wipe) else {
            return;
        };
        frame.darken(match wipe {
            Start | Finish => 0.0,
            Out(t) => ease::cube_out(t),
            Black => 1.0,
            In(t) => 1.0 - ease::cube_in(t),
        });
    }

    fn cafe_cue(&mut self, event: &'static str) {
        self.with_music(|_, audio, _| audio.play(event, None, &[]).map(drop));
    }

    fn start_computer(&mut self) {
        let at = self.player.place();
        if let Some((audio, _)) = &mut self.sound {
            let playing = audio.play("event:/state/cafe_computer_active", Some((at.x, at.y)), &[]);
            match playing {
                Ok(sound) => self.tutorials.computer = Some(sound),
                Err(error) => self.check_sound(Err(error)),
            }
        }
        let at = Point { x: at.x, y: at.y };
        self.play_sound(
            "event:/new_content/game/10_farewell/cafe_computer_on",
            at,
            &[],
        );
        self.play_sound(
            "event:/new_content/game/10_farewell/cafe_computer_startupsfx",
            at,
            &[],
        );
    }

    fn stop_computer(&mut self, parameter: &str) {
        if let (Some((audio, _)), Some(sound)) = (&self.sound, self.tutorials.computer.take()) {
            audio.set_parameter(sound, parameter, 1.0);
        }
    }

    pub(super) fn leave_cafe(&mut self, transition: bool) {
        if self.using_cafe() {
            self.with_music(|_, audio, _| audio.set_alt_music(""));
        }
        self.stop_computer("quit");
        self.stop_lasting(Lasting::CafeSign);
        self.stop_lasting(Lasting::InsideCafe);
        if transition {
            self.tutorials.leaving_cafe = self.place.cafe.take();
        }
    }

    pub(super) fn draw_cafe(&self, frame: &mut Frame, front: bool) {
        for cafe in [&self.place.cafe, &self.tutorials.leaving_cafe]
            .into_iter()
            .flatten()
        {
            cafe.draw(self, frame, front);
        }
    }

    pub(super) fn zoom_cafe(&self, frame: &mut Frame) {
        if let Some(cafe) = &self.place.cafe {
            self.zoom(
                frame,
                Zoom {
                    factor: cafe.zoom,
                    ..Zoom::default()
                },
            );
        }
    }

    pub(super) fn draw_cafe_hud(&self, frame: &mut Frame) {
        let Some(cafe) = &self.place.cafe else { return };
        let hover = &cafe.hover;
        if self.pause.is_none() && self.freeze <= 0.0 && hover.slide > 0.0 {
            let mut x = cafe.at.x - self.camera.x.floor();
            if self.save.assists.mirror_mode {
                x = WIDTH as f32 - x;
            }
            let y = cafe.at.y - 50.0 - self.camera.y.floor();
            let scale = HUD_SCALE as f32;
            let bob = (hover.age.unwrap_or_default() * 4.0).sin() * 12.0;
            let at = (x * scale, y * scale + bob);
            self.interface
                .draw_prompt(frame.hud(), at, hover.highlighted, false, Some(hover));
        }
        if let Some(Lesson::Present(show)) = &cafe.lesson {
            show.draw(self, frame.hud());
        }
    }
}

type Timeline = Rc<[Sample]>;

struct Sample {
    offset: Vec2,
    time: f32,
    animation: String,
    hair: [u8; 4],
    scale: Vec2,
    dash: Vec2,
}

/// A .NET BinaryWriter file. OpenWrite leaves bytes from an earlier, longer
/// recording in several shipped tutorials, so only the count ends the stream.
fn timeline(mut bytes: &[u8]) -> io::Result<Timeline> {
    fn read<const N: usize>(bytes: &mut &[u8]) -> io::Result<[u8; N]> {
        let mut value = [0; N];
        bytes.read_exact(&mut value)?;
        Ok(value)
    }

    fn vector(bytes: &mut &[u8]) -> io::Result<Vec2> {
        Ok(vec2(
            f32::from_le_bytes(read(bytes)?),
            f32::from_le_bytes(read(bytes)?),
        ))
    }

    fn string(bytes: &mut &[u8]) -> io::Result<String> {
        let mut len = 0usize;
        for shift in (0..35).step_by(7) {
            let [byte] = read(bytes)?;
            len |= usize::from(byte & 127) << shift;
            if byte < 128 {
                let (name, rest) = bytes
                    .split_at_checked(len)
                    .ok_or(io::ErrorKind::UnexpectedEof)?;
                *bytes = rest;
                return std::str::from_utf8(name)
                    .map(str::to_owned)
                    .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e));
            }
        }
        Err(io::ErrorKind::InvalidData.into())
    }

    // The presentation's wavedashppt file predates the TIMELINE header.
    let version = if let Some(after) = bytes.strip_prefix(b"\x08TIMELINE") {
        bytes = after;
        i32::from_le_bytes(read(&mut bytes)?)
    } else {
        1
    };
    let count = i32::from_le_bytes(read(&mut bytes)?);
    if count <= 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "empty tutorial"));
    }
    let mut samples = Vec::new();
    for _ in 0..count {
        let offset = vector(&mut bytes)?;
        let time = f32::from_le_bytes(read(&mut bytes)?);
        let animation = string(&mut bytes)?;
        let facing = i32::from_le_bytes(read(&mut bytes)?);
        // Ground and depth describe the recorded player. The ghost checks the
        // current room for landings and always has its own layer.
        let [_ground, r, g, b] = read(&mut bytes)?;
        let _depth = i32::from_le_bytes(read(&mut bytes)?);
        let (scale, dash) = if version == 1 {
            (vec2(facing as f32, 1.0), Vec2::ZERO)
        } else {
            (vector(&mut bytes)?, vector(&mut bytes)?)
        };
        samples.push(Sample {
            offset,
            time,
            animation,
            hair: [r, g, b, 255],
            scale,
            dash,
        });
    }
    Ok(samples.into())
}

#[derive(Default)]
pub(super) struct Tutorials {
    clips: HashMap<String, Timeline>,
    deck: Option<Rc<Deck>>,
    leaving_cafe: Option<Cafe>,
    computer: Option<Sound>,
    here: Screens,
    leaving: Screens,
    trails: Vec<Trail>,
}

impl Tutorials {
    pub(super) fn load(content: &Content, map: &Map, atlas: &Atlas) -> Result<Self, String> {
        let mut tutorials = Self::default();
        let mut actors = map
            .rooms
            .iter()
            .flat_map(|room| &room.entities)
            .filter(|entity| entity.name == "playbackTutorial")
            .peekable();
        if actors.peek().is_none() {
            return Ok(tutorials);
        }
        let directory = content.root().join("Tutorials");
        let files =
            fs::read_dir(&directory).map_err(|e| format!("{}: {e}", directory.display()))?;
        for entry in files {
            let entry = entry.map_err(|e| e.to_string())?;
            if !entry.file_type().map_err(|e| e.to_string())?.is_file() {
                continue;
            }
            let path = entry.path();
            let name = path
                .file_stem()
                .and_then(|s| s.to_str())
                .ok_or_else(|| format!("invalid tutorial name {}", path.display()))?;
            let clip = fs::read(&path)
                .and_then(|bytes| timeline(&bytes))
                .map_err(|e| format!("{}: {e}", path.display()))?;
            tutorials.clips.insert(name.to_owned(), clip);
        }
        for actor in actors {
            let name = actor.attributes.text("tutorial").unwrap_or_default();
            if !tutorials.clips.contains_key(name.as_ref()) {
                return Err(format!(
                    "playbackTutorial {} has no recording {name:?}",
                    actor.id
                ));
            }
        }
        for key in ["scenery/tvSlices", "util/noise"] {
            if atlas.sprite(key).is_none() {
                return Err(format!("Gameplay has no {key}"));
            }
        }
        Ok(tutorials)
    }

    pub(super) fn leave(&mut self, transition: bool) {
        if transition {
            self.leaving = std::mem::take(&mut self.here);
        } else {
            self.leaving = Screens::default();
            self.trails.clear();
        }
    }

    pub(super) fn arrive(&mut self) {
        self.leaving_cafe = None;
        self.leaving = Screens::default();
    }
}

struct Actor {
    clip: Timeline,
    sprite: PlayerRenderer,
    origin: Vec2,
    at: Vec2,
    range: (f32, f32),
    visible: bool,
    index: usize,
    time: f32,
    start_delay: f32,
    loop_delay: f32,
}

impl Actor {
    fn new(clip: Timeline, origin: Vec2, mode: SpriteMode, art: &PlayerArt) -> Self {
        let mut sprite = PlayerRenderer::for_playback(mode, origin);
        let first = &clip[0];
        let at = origin + first.offset;
        sprite.set_playback_frame(art, &first.animation, first.scale, first.hair);
        for _ in 0..10 {
            sprite
                .update_hair(art, at, true, DELTA)
                .expect("loaded tutorial pose");
        }
        Self {
            index: clip.len(),
            clip,
            sprite,
            origin,
            at,
            range: (f32::MIN, f32::MAX),
            visible: false,
            time: 0.0,
            start_delay: if mode == SpriteMode::Playback {
                1.0
            } else {
                0.0
            },
            loop_delay: 0.0,
        }
    }

    /// The range only gates restarts. The first second holds a visible opening
    /// pose if the player is already in range. Later loops have no such hold.
    fn update(
        &mut self,
        art: &PlayerArt,
        delta: f32,
        player_x: Option<f32>,
        world: Option<&solids::World>,
        mut sound: impl FnMut(&'static str, Vec2),
    ) {
        if self.start_delay > 0.0 {
            self.start_delay -= delta;
        }
        self.sprite
            .advance_animation(art, delta)
            .expect("loaded tutorial animation");
        let last = self.clip.len() - 1;
        let ended = self.index >= last || self.time >= self.clip[last].time;
        if ended {
            if self.visible {
                sound("disappear", self.at);
            }
            self.visible = false;
            self.at = self.origin;
            self.loop_delay -= delta;
            if self.loop_delay <= 0.0
                && player_x.is_none_or(|x| x > self.range.0 && x < self.range.1)
            {
                sound("appear", self.at);
                self.visible = true;
                self.time = 0.0;
                self.index = 0;
                self.loop_delay = 0.25;
            }
        }

        if self.visible && (ended || self.start_delay <= 0.0) {
            let sample = &self.clip[self.index];
            let before = self.at;
            self.at = self.origin + sample.offset;
            let changed =
                self.sprite
                    .set_playback_frame(art, &sample.animation, sample.scale, sample.hair);
            if let Some(world) = world {
                let grounded = |p: Vec2| {
                    world
                        .solid_at(Rect::new(p.x as i32 - 4, p.y as i32 - 3, 8, 4))
                        .is_some()
                };
                if !grounded(before) && grounded(self.at) {
                    sound("land", self.at);
                }
                if changed && let Some(event) = sample.cue() {
                    sound(event, self.at);
                }
            }
            // Restart displays frame zero without stepping the clock. A normal
            // tick applies the old cursor before advancing over elapsed samples.
            if !ended {
                self.time += delta;
                while self.index < last && self.time >= self.clip[self.index + 1].time {
                    self.index += 1;
                }
            }
        }
        self.sprite
            .update_hair(art, self.at, true, delta)
            .expect("loaded tutorial pose");
    }
}

impl Sample {
    fn cue(&self) -> Option<&'static str> {
        Some(match self.animation.as_str() {
            "jumpFast" | "jumpSlow" => "jump",
            "dreamDashIn" => "dreamblock_sequence",
            "dash" if self.dash.y != 0.0 => "jump_super",
            "dash" if self.scale.x > 0.0 => "dash_red_right",
            "dash" => "dash_red_left",
            "climbUp" | "climbDown" | "wallslide" => "grab",
            "runSlow_carry" | "runFast" | "runSlow" | "walk" | "runWind" | "carryTheoWalk" => {
                "footstep"
            }
            _ => return None,
        })
    }
}

/// A trail keeps the silhouette captured at emission, independent of later
/// changes to the actor's hair, direction or animation.
struct Trail {
    at: (i32, i32),
    mask: Vec<(i8, i8, u8)>,
    color: [u8; 4],
    age: f32,
}

impl Trail {
    fn capture(
        actor: &Actor,
        art: &PlayerArt,
        atlas: &Atlas,
        textures: &[Image],
        color: [u8; 4],
    ) -> Self {
        let at = (actor.at.x.floor() as i32, actor.at.y.floor() as i32);
        let mut alpha = [0u8; 64 * 64];
        actor
            .sprite
            .draw_pose(
                art,
                atlas,
                textures,
                (at.0 - 32, at.1 - 32),
                &mut |x, y, pixel| {
                    if x < 64 && y < 64 {
                        let under = &mut alpha[(y * 64 + x) as usize];
                        *under = pixel[3]
                            + (u16::from(*under) * (255 - u16::from(pixel[3])) / 255) as u8;
                    }
                },
            )
            .expect("loaded tutorial textures");
        let mask = alpha
            .into_iter()
            .enumerate()
            .filter(|(_, a)| *a > 0)
            .map(|(i, a)| ((i % 64) as i8 - 32, (i / 64) as i8 - 32, a))
            .collect();
        Self {
            at,
            mask,
            color,
            age: 0.0,
        }
    }

    fn draw(&self, mut paint: impl FnMut(i32, i32, [u8; 4])) {
        let opacity = 0.75 * (1.0 - self.age).powi(3);
        for &(x, y, a) in &self.mask {
            let color = self
                .color
                .map(|c| (c as f32 * opacity * (a as f32 / 255.0)) as u8);
            paint(self.at.0 + x as i32, self.at.1 + y as i32, color);
        }
    }
}

#[derive(Default)]
struct Screens {
    actors: Vec<Actor>,
    boards: Vec<Rect>,
    rim: Vec<Border>,
    seed: u32,
}

struct Border {
    at: (i32, i32),
    tile: (i32, i32),
}

impl Screens {
    fn new(room: &Room, clips: &HashMap<String, Timeline>, art: &PlayerArt) -> Self {
        let origin = vec2(room.bounds.x as f32, room.bounds.y as f32);
        let mut screens = Self::default();
        for entity in &room.entities {
            let at = origin + vec2(entity.position.x, entity.position.y);
            match entity.name.as_str() {
                "playbackTutorial" => {
                    let name = entity.attributes.text("tutorial").unwrap();
                    let mut actor =
                        Actor::new(clips[name.as_ref()].clone(), at, SpriteMode::Playback, art);
                    if !entity.nodes.is_empty() {
                        actor.range = entity.nodes.iter().fold((at.x, at.x), |(min, max), node| {
                            let x = origin.x + node.x;
                            (min.min(x), max.max(x))
                        });
                    }
                    screens.actors.push(actor);
                }
                "playbackBillboard" => screens.boards.push(Rect::new(
                    at.x as i32,
                    at.y as i32,
                    entity.width,
                    entity.height,
                )),
                _ => {}
            }
        }
        // Adjacent rectangles make one screen, including its concave corners.
        for board in &screens.boards {
            let mut add = |x, y| {
                let at = (board.x + x * TILE_SIZE, board.y + y * TILE_SIZE);
                if let Some(tile) = border_tile(at, &screens.boards) {
                    screens.rim.push(Border { at, tile });
                }
            };
            let (cols, rows) = (board.width / TILE_SIZE, board.height / TILE_SIZE);
            for x in -1..=cols {
                add(x, -1);
                add(x, rows);
            }
            for y in 0..rows {
                add(-1, y);
                add(cols, y);
            }
        }
        screens
    }

    fn draw_boards(&self, level: &Level, frame: &mut Frame, front: bool) {
        if self.boards.is_empty() {
            return;
        }
        let view = level.view();
        let visible = Rect::new(view.0, view.1, WIDTH as i32, HEIGHT as i32);
        if !front {
            for tile in &self.rim {
                let (x, y) = tile.at;
                if visible.overlaps(Rect::new(x, y, TILE_SIZE, TILE_SIZE)) {
                    level.draw_part(
                        frame,
                        "scenery/tvSlices",
                        tile.tile,
                        (x as f32, y as f32),
                        [1.0; 4],
                    );
                }
            }
        }
        let noise = level.atlas.sprite("util/noise").unwrap();
        let mut seed = self.seed;
        // The billboard shader's CPU counterpart uses two shifts, unlike the
        // presentation's three-shift dissolve. Both layers sample the same area.
        let mut offset = |limit: i32| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            ((seed % 1000) as f32 / 1000.0 * limit as f32) as i32
        };
        let (w, h) = (noise.width as i32 / 2, noise.height as i32 / 2);
        let source = (offset(w), offset(h));
        for board in self.boards.iter().filter(|b| b.overlaps(visible)) {
            if !front {
                level.fill(
                    frame,
                    (board.x, board.y, board.width, board.height),
                    [28.0 / 255.0, 24.0 / 255.0, 55.0 / 255.0, 1.0],
                );
            }
            for x in (board.x..board.right()).step_by(w as usize) {
                for y in (board.y..board.bottom()).step_by(h as usize) {
                    let size = (w.min(board.right() - x), h.min(board.bottom() - y));
                    level.paint(
                        frame,
                        &piece(noise, source, size),
                        Brush {
                            at: (x as f32, y as f32),
                            tint: [0.1; 4],
                            ..Brush::default()
                        },
                    );
                }
            }
            if front {
                for y in (board.y..board.bottom()).step_by(2) {
                    let alpha = 0.05 + (1.0 + (y as f32 / 16.0 + level.now * 2.0).sin()) * 0.1;
                    let teal = alpha * 128.0 / 255.0;
                    level.fill(
                        frame,
                        (board.x, y, board.width, 1),
                        [0.0, teal, teal, alpha],
                    );
                }
            }
        }
    }
}

fn border_tile((x, y): (i32, i32), boards: &[Rect]) -> Option<(i32, i32)> {
    let filled = |dx, dy| {
        let area = Rect::new(x + dx * TILE_SIZE, y + dy * TILE_SIZE, TILE_SIZE, TILE_SIZE);
        boards.iter().any(|b| b.overlaps(area))
    };
    if filled(0, 0) {
        return None;
    }
    let (left, right, up, down) = (filled(-1, 0), filled(1, 0), filled(0, -1), filled(0, 1));
    Some(match () {
        _ if !right && !down && filled(1, 1) => (0, 0),
        _ if !left && !down && filled(-1, 1) => (2, 0),
        _ if !up && !right && filled(1, -1) => (0, 2),
        _ if !up && !left && filled(-1, -1) => (2, 2),
        _ if right && down => (3, 0),
        _ if left && down => (4, 0),
        _ if right && up => (3, 2),
        _ if left && up => (4, 2),
        _ if down => (1, 0),
        _ if right => (0, 1),
        _ if left => (2, 1),
        _ if up => (1, 2),
        _ => return None,
    })
}

impl Level {
    pub(super) fn begin_playback(&mut self) {
        let room = &self.map.rooms[self.room];
        self.tutorials.here = Screens::new(room, &self.tutorials.clips, &self.player_art);
        if self.sound.is_none() {
            return;
        }
        let sources: Vec<_> = room
            .entities
            .iter()
            .filter(|e| e.name == "soundSource")
            .filter_map(|e| {
                let event = audio::event_for_handle(&e.attributes.text("sound")?)?;
                let at = Point {
                    x: room.bounds.x as f32 + e.position.x,
                    y: room.bounds.y as f32 + e.position.y,
                };
                Some((e.id, event, at))
            })
            .collect();
        if let Some(cafe) = &self.place.cafe {
            self.start_lasting(Lasting::CafeSign, CAFE_SIGN, cafe.sign());
        }
        for (id, event, at) in sources {
            self.start_lasting(Lasting::Source(id), event, at);
        }
    }

    pub(super) fn update_tutorials(&mut self) {
        let screens = &mut self.tutorials.here;
        let trails = &mut self.tutorials.trails;
        if screens.boards.is_empty() && screens.actors.is_empty() && trails.is_empty() {
            return;
        }
        let beat = calc::scene_interval(self.now, self.tick, 0.1);
        if beat {
            screens.seed = screens.seed.wrapping_add(1);
        }
        trails.retain_mut(|trail| {
            trail.age += self.tick;
            trail.age < 1.0
        });
        let player_x = (self.player.state() != State::Dead).then(|| self.player.place().x);
        let mut cues = Vec::new();
        for actor in &mut screens.actors {
            actor.update(
                &self.player_art,
                self.tick,
                player_x,
                Some(&self.place.solids),
                |name, at| cues.push((name, at)),
            );
            if beat && actor.visible {
                trails.push(Trail::capture(
                    actor,
                    &self.player_art,
                    &self.atlas,
                    &self.textures,
                    actor.sprite.hair_color(),
                ));
            }
        }
        for (name, at) in cues {
            self.ghost_cue(name, at);
        }
    }

    fn ghost_cue(&mut self, name: &str, at: Vec2) {
        self.play_sound(
            &format!("event:/new_content/char/tutorial_ghost/{name}"),
            Point { x: at.x, y: at.y },
            &[],
        );
    }

    pub(super) fn draw_tutorials(&self, frame: &mut Frame) {
        let rooms = [&self.tutorials.leaving, &self.tutorials.here];
        for room in rooms {
            room.draw_boards(self, frame, false);
        }
        let view = self.view();
        for trail in &self.tutorials.trails {
            trail.draw(|x, y, color| frame.blend(x - view.0, y - view.1, color));
        }
        for room in rooms {
            for actor in room.actors.iter().filter(|actor| actor.visible) {
                actor
                    .sprite
                    .draw_pose(
                        &self.player_art,
                        &self.atlas,
                        &self.textures,
                        view,
                        &mut |x, y, color| frame.blend(x, y, color),
                    )
                    .expect("loaded tutorial textures");
            }
        }
        for room in rooms {
            room.draw_boards(self, frame, true);
        }
    }
}

struct Deck {
    atlas: Atlas,
    back: Sprite,
    left: Sprite,
    right: Sprite,
    noise: Vec<Sprite>,
    neon: Vec<Sprite>,
    slash: [Sprite; 4],
    platforms: Vec<Sprite>,
    icons: [String; 3],
    start: String,
    title: String,
    subtitle: String,
    question: Vec<String>,
    points: Text,
    impossible: String,
    introducing: String,
    info: Text,
    easy: String,
    how: String,
    steps: Text,
    trouble: String,
    mistakes: [Text; 2],
    ending: String,
}

impl Tutorials {
    pub(super) fn load_cafe(
        &mut self,
        content: &Content,
        map: &Map,
        game: &Atlas,
        interface: &Interface,
        language: &Language,
    ) -> Result<(), String> {
        if !map
            .rooms
            .iter()
            .any(|room| room.entities.iter().any(|e| e.name == "wavedashmachine"))
        {
            return Ok(());
        }
        for name in ["wavedashppt", "too_close", "too_far"] {
            if !self.clips.contains_key(name) {
                return Err(format!("the café presentation has no recording {name:?}"));
            }
        }
        let atlas = Atlas::load(
            &content.atlases().join("WaveDashing.meta"),
            AtlasFormat::Packed,
        )
        .map_err(|error| error.to_string())?;
        for key in [
            "desktop/cursor",
            "desktop/startberry",
            "desktop/mymountain_icon",
            "desktop/recyclebin_icon",
            "desktop/wavedashing_icon",
            "moveset",
            "Guy Clip Art",
            "Bird Clip Art",
        ] {
            if atlas.sprite(key).is_none() {
                return Err(format!("WaveDashing has no {key}"));
            }
        }
        let strip = |atlas: &Atlas, name: &str| {
            let frames: Vec<_> = atlas.frames(name).cloned().collect();
            if frames.is_empty() {
                Err(format!("no animation frames for {name}"))
            } else {
                Ok(frames)
            }
        };
        let building = |name| {
            let key = format!("objects/wavedashtutorial/building_{name}");
            game.sprite(&key)
                .cloned()
                .ok_or_else(|| format!("Gameplay has no {key}"))
        };
        let clean = |key| language.clean(key).to_owned();
        let mut random = runtime::Random::new(0);
        let mut fancy = |key, width, lines| {
            let layout = Layout {
                language,
                metrics: interface.font.size(interface.font_size),
                max_line_width: width,
                lines_per_page: Some(lines),
                start_fade: 1.0,
                color: BLACK,
                save: None,
                random: &mut |limit| random.below(limit),
            };
            Text::parse(language.get(key), layout).map_err(|error| error.to_string())
        };
        self.deck = Some(Rc::new(Deck {
            back: building("back")?,
            left: building("front_left")?,
            right: building("front_right")?,
            noise: strip(game, "objects/wavedashtutorial/noise")?,
            neon: strip(game, "objects/wavedashtutorial/neon_")?,
            slash: strip(game, "effects/slash/")?
                .try_into()
                .map_err(|_| "Gameplay needs four effects/slash/ frames")?,
            platforms: strip(&atlas, "playback/platforms")?,
            atlas,
            icons: [
                "WAVEDASH_DESKTOP_MYPC",
                "WAVEDASH_DESKTOP_RECYCLEBIN",
                "WAVEDASH_DESKTOP_POWERPOINT",
            ]
            .map(clean),
            start: clean("WAVEDASH_DESKTOP_STARTBUTTON"),
            title: clean("WAVEDASH_PAGE1_TITLE"),
            subtitle: clean("WAVEDASH_PAGE1_SUBTITLE"),
            question: language
                .clean("WAVEDASH_PAGE2_TITLE")
                .split('|')
                .map(str::to_owned)
                .collect(),
            points: fancy("WAVEDASH_PAGE2_LIST", 1920, 32)?,
            impossible: clean("WAVEDASH_PAGE2_IMPOSSIBLE"),
            introducing: clean("WAVEDASH_PAGE3_TITLE"),
            info: fancy("WAVEDASH_PAGE3_INFO", 1680, 32)?,
            easy: clean("WAVEDASH_PAGE3_EASY"),
            how: clean("WAVEDASH_PAGE4_TITLE"),
            steps: fancy("WAVEDASH_PAGE4_LIST", 1920, 32)?,
            trouble: clean("WAVEDASH_PAGE5_TITLE"),
            mistakes: [
                fancy("WAVEDASH_PAGE5_INFO1", 896, 8)?,
                fancy("WAVEDASH_PAGE5_INFO2", 896, 8)?,
            ],
            ending: clean("WAVEDASH_PAGE6_TITLE"),
        }));
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Page {
    Desktop,
    Title,
    Question,
    Introducing,
    How,
    Trouble,
    End,
}

const ICON: Vec2 = vec2(600.0, 500.0);
const CLICK: &str = "event:/new_content/game/10_farewell/ppt_mouseclick";

impl Page {
    fn next(self) -> Option<Self> {
        use Page::*;
        match self {
            Desktop => Some(Title),
            Title => Some(Question),
            Question => Some(Introducing),
            Introducing => Some(How),
            How => Some(Trouble),
            Trouble => Some(End),
            End => None,
        }
    }

    fn duration(self) -> f32 {
        match self {
            Self::Question | Self::End => 1.5,
            Self::Introducing => 1.0,
            _ => 0.5,
        }
    }

    fn turn_sound(self) -> Option<&'static str> {
        match self {
            Self::Question | Self::End => {
                Some("event:/new_content/game/10_farewell/ppt_cube_transition")
            }
            Self::Introducing => {
                Some("event:/new_content/game/10_farewell/ppt_dissolve_transition")
            }
            Self::Trouble => Some("event:/new_content/game/10_farewell/ppt_spinning_transition"),
            _ => None,
        }
    }
}

// A numeric wait and a nested routine both yield to the following scene update.
// Build the waits from the translated text, including explicit and wrapped lines.
#[derive(Clone, Copy)]
enum Cue {
    Wait(f32),
    Confirm,
    Sound(&'static str),
    Music,
    Move(Vec2, f32),
    Select(bool),
    Heading,
    Show(usize),
    Stamp(usize),
    Ease,
    Info,
}

fn sequence(page: Page, deck: &Deck) -> Vec<Cue> {
    use Cue::*;
    fn ask(steps: &mut Vec<Cue>) {
        steps.extend([Wait(0.0), Confirm]);
    }
    fn list(steps: &mut Vec<Cue>, text: &Text) {
        let mut delay = 0.0;
        for (index, node) in text.nodes.iter().enumerate() {
            if matches!(node, Node::NewLine) {
                ask(steps);
            } else {
                delay += 0.008;
                if delay >= 0.016 {
                    delay -= 0.016;
                    steps.push(Wait(0.016));
                }
            }
            steps.push(Show(index + 1));
        }
    }
    let mut steps = Vec::new();
    match page {
        Page::Desktop => steps.extend([
            Wait(1.0),
            Wait(0.0),
            Move(vec2(1000.0, 620.0), 0.3),
            Wait(0.2),
            Wait(0.0),
            Move(ICON, 0.8),
            Wait(0.7),
            Select(true),
            Sound("event:/new_content/game/10_farewell/ppt_doubleclick"),
            Wait(0.1),
            Select(false),
            Wait(0.1),
            Select(true),
            Wait(0.08),
            Select(false),
            Wait(0.5),
        ]),
        Page::Title => steps.extend([Music, Wait(1.0), Heading, Wait(1.0), Ease, Wait(0.1)]),
        Page::Question => {
            for index in 0..deck.question.len() {
                steps.extend([Wait(0.0), Stamp(index), Wait(0.2), Wait(0.0)]);
            }
            ask(&mut steps);
            list(&mut steps, &deck.points);
            ask(&mut steps);
            steps.extend([
                Sound("event:/new_content/game/10_farewell/ppt_impossible"),
                Ease,
            ]);
        }
        Page::Introducing => {
            for (index, c) in deck.introducing.char_indices() {
                steps.extend([Show(index + c.len_utf8()), Wait(0.05)]);
            }
            ask(&mut steps);
            steps.extend([
                Sound("event:/new_content/game/10_farewell/ppt_wavedash_whoosh"),
                Ease,
                Wait(0.25),
                Info,
            ]);
            ask(&mut steps);
            steps.extend([
                Sound("event:/new_content/game/10_farewell/ppt_its_easy"),
                Heading,
                Wait(1.0),
            ]);
        }
        Page::How => {
            steps.push(Wait(0.5));
            list(&mut steps, &deck.steps);
        }
        Page::Trouble => steps.push(Wait(0.5)),
        Page::End => steps.extend([
            Wait(1.0),
            Sound("event:/new_content/game/10_farewell/ppt_happy_wavedashing"),
            Heading,
            Wait(1.5),
        ]),
    }
    steps
}

struct Slide {
    page: Page,
    cursor: Vec2,
    selected: bool,
    heading: Option<Title>,
    stamps: Vec<f32>,
    impossible: Option<Image>,
    shown: usize,
    progress: f32,
    info: bool,
    time: f32,
    demos: Vec<Demo>,
}

impl Slide {
    fn new(page: Page, level: &Level, deck: &Deck) -> Self {
        let demo = |name: &str, x, y, slow| {
            let clip = level.tutorials.clips[name].clone();
            Demo::new(clip, vec2(x, y), &level.player_art, slow)
        };
        let demos = match page {
            Page::How => vec![demo("wavedashppt", -126.0, 0.0, false)],
            Page::Trouble => vec![
                demo("too_close", -50.0, 20.0, true),
                demo("too_far", -50.0, -35.0, true),
            ],
            _ => Vec::new(),
        };
        Self {
            page,
            cursor: vec2(1000.0, 700.0),
            selected: false,
            heading: None,
            stamps: vec![0.0; deck.question.len()],
            impossible: (page == Page::Question).then(|| {
                // It rotates as one line. Keep its largest raster until this slide leaves.
                let ui = &level.interface;
                let (letters, width) = ui.line(&deck.impossible, BLACK);
                let height = ui.font.size(ui.font_size).line_height() as f32;
                let mut ink = blank(
                    (width * 2.5).ceil() as u32 + 32,
                    (height * 2.5).ceil() as u32 + 32,
                );
                let origin = vec2(ink.width as f32 * 0.5, ink.height as f32 * 0.5);
                draw_text(
                    &mut ink,
                    &ui.font,
                    ui.font_size,
                    &letters,
                    &style(origin, MID, 2.5),
                );
                ink
            }),
            shown: 0,
            progress: 0.0,
            info: false,
            time: 0.0,
            demos,
        }
    }

    fn update(&mut self, level: &mut Level, active: bool) {
        if active {
            self.time += level.tick;
            if let Some(title) = &mut self.heading {
                title.update();
            }
        }
        for demo in &mut self.demos {
            demo.update(level, active);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Presenting {
    Open,
    Turning,
    Running,
    PageDone,
    Close,
}

struct Presentation {
    deck: Rc<Deck>,
    textures: std::cell::OnceCell<Vec<Image>>,
    buffer: std::cell::RefCell<Image>,
    clock: String,
    phase: Presenting,
    open: f32,
    turn: f32,
    previous: Option<Slide>,
    current: Slide,
    steps: std::collections::VecDeque<Cue>,
    wait: f32,
    move_from: Vec2,
    waiting: bool,
    prompt: f32,
}

impl Presentation {
    fn new(level: &Level) -> Self {
        let deck = level.tutorials.deck.as_ref().unwrap().clone();
        // The fixed-step host has no wall clock. Capture the session time once,
        // like the desktop taking its one snapshot when the computer starts.
        let minutes = level.save.session().time / crate::save::TICKS_PER_SECOND / 60;
        let hour = minutes / 60 % 24;
        let clock = format!(
            "{}:{:02} {}",
            (hour + 11) % 12 + 1,
            minutes % 60,
            if hour < 12 { "AM" } else { "PM" }
        );
        let current = Slide::new(Page::Desktop, level, &deck);
        let steps = sequence(current.page, &deck).into();
        Self {
            deck,
            textures: std::cell::OnceCell::new(),
            buffer: std::cell::RefCell::new(blank(1920, 1080)),
            clock,
            phase: Presenting::Open,
            open: 0.0,
            turn: 0.0,
            previous: None,
            current,
            steps,
            wait: 0.0,
            move_from: Vec2::ZERO,
            waiting: false,
            prompt: 0.0,
        }
    }

    fn advance_page(&mut self, level: &mut Level) {
        if let Some(page) = self.current.page.next() {
            let next = Slide::new(page, level, &self.deck);
            self.previous = Some(std::mem::replace(&mut self.current, next));
            self.steps = sequence(page, &self.deck).into();
            self.turn = 0.0;
            self.wait = page.duration() * 0.8;
            self.phase = Presenting::Turning;
        } else {
            level.stop_computer("end");
            level.cafe_cue("event:/new_content/game/10_farewell/cafe_computer_off");
            self.phase = Presenting::Close;
            self.open = calc::approach(self.open, 0.0, level.tick * 2.0);
        }
    }

    /// The page iterator and the turn animation overlap for the final fifth.
    fn update(&mut self, level: &mut Level, confirm: bool) -> bool {
        let step = level.tick;
        if let Some(previous) = &mut self.previous {
            if self.turn < 1.0 {
                if self.turn == 0.0
                    && let Some(sound) = self.current.page.turn_sound()
                {
                    level.cafe_cue(sound);
                }
                self.turn += step / self.current.page.duration();
                previous.update(level, false);
            } else {
                self.previous = None;
            }
        }
        self.waiting = false;
        match self.phase {
            Presenting::Open if self.open < 1.0 => {
                self.open = calc::approach(self.open, 1.0, step * 2.0);
            }
            // The desktop cannot start until the renderer has loaded its atlas.
            // A burst of updates before the first frame must not run the lesson.
            Presenting::Open if self.textures.get().is_none() => return false,
            Presenting::Turning if self.wait > 0.0 => self.wait -= step,
            Presenting::Open | Presenting::Turning => self.phase = Presenting::Running,
            Presenting::Running => {
                if self.run(level, confirm) {
                    self.phase = Presenting::PageDone;
                }
            }
            Presenting::PageDone => {
                if self.current.page == Page::Desktop {
                    self.advance_page(level);
                } else if confirm {
                    level.cafe_cue(CLICK);
                    self.advance_page(level);
                } else {
                    self.waiting = true;
                }
            }
            Presenting::Close if self.open > 0.0 => {
                self.open = calc::approach(self.open, 0.0, step * 2.0);
            }
            Presenting::Close => return true,
        }
        self.prompt = if self.waiting {
            self.prompt + step
        } else {
            0.0
        };
        let active = matches!(self.phase, Presenting::Running | Presenting::PageDone);
        self.current.update(level, active);
        false
    }

    /// Resume the page up to its next yield. A press can satisfy only one
    /// nested prompt, even if the next line has no characters.
    fn run(&mut self, level: &mut Level, confirm: bool) -> bool {
        if self.wait > 0.0 {
            self.wait -= level.tick;
            return false;
        }
        let slide = &mut self.current;
        while let Some(cue) = self.steps.front().copied() {
            match cue {
                Cue::Wait(seconds) => {
                    self.wait = seconds;
                    self.steps.pop_front();
                    return false;
                }
                Cue::Confirm => {
                    self.waiting = !confirm;
                    if confirm {
                        level.cafe_cue(CLICK);
                        self.steps.pop_front();
                    }
                    return false;
                }
                Cue::Move(target, seconds) => {
                    if slide.progress < 1.0 {
                        if slide.progress == 0.0 {
                            self.move_from = slide.cursor;
                        }
                        slide.cursor = self.move_from
                            + (target - self.move_from) * ease::sine_out(slide.progress);
                        slide.progress += level.tick / seconds;
                    } else {
                        slide.progress = 0.0;
                        self.steps.pop_front();
                    }
                    return false;
                }
                Cue::Select(selected) => slide.selected = selected,
                Cue::Sound(event) => level.cafe_cue(event),
                Cue::Music => {
                    level.with_music(|_, audio, _| audio.set_alt_music(PRESENTATION_MUSIC))
                }
                Cue::Heading => {
                    let text = match slide.page {
                        Page::Title => &self.deck.title,
                        Page::Introducing => &self.deck.easy,
                        Page::End => &self.deck.ending,
                        _ => unreachable!("a rainbow title belongs to a title page"),
                    };
                    slide.heading = Some(Title::new(text));
                }
                Cue::Show(index) => slide.shown = index,
                Cue::Info => slide.info = true,
                Cue::Stamp(index) if slide.stamps[index] < 1.0 => {
                    slide.stamps[index] =
                        calc::approach(slide.stamps[index], 1.0, level.tick * 4.0);
                    return false;
                }
                Cue::Ease if slide.progress < 1.0 => {
                    slide.progress = calc::approach(slide.progress, 1.0, level.tick);
                    return false;
                }
                Cue::Ease | Cue::Stamp(_) => {}
            }
            self.steps.pop_front();
        }
        true
    }
}

#[derive(Default)]
struct Mistake {
    odd: bool,
    clock: f32,
    phase: ExamplePhase,
    cross: f32,
}

#[derive(Default, Clone, Copy)]
enum ExamplePhase {
    #[default]
    Playing,
    Hold,
    BeforeCross(f32),
    DrawCross,
    AfterCross(f32),
}

impl Mistake {
    fn advance(&mut self, step: f32) -> bool {
        use ExamplePhase::*;
        self.clock += step;
        self.phase = match self.phase {
            Playing => {
                self.odd = !self.odd;
                return self.odd;
            }
            Hold if self.clock < 3.0 => Hold,
            Hold => BeforeCross(0.1),
            BeforeCross(left) if left > 0.0 => BeforeCross(left - step),
            BeforeCross(_) | DrawCross if self.cross < 1.0 => {
                self.cross = calc::approach(self.cross, 1.0, step * 4.0);
                DrawCross
            }
            BeforeCross(_) | DrawCross => AfterCross(0.5),
            AfterCross(left) if left > 0.0 => AfterCross(left - step),
            AfterCross(_) => {
                self.cross = 0.0;
                self.clock = 0.0;
                Playing
            }
        };
        false
    }

    fn draw_cross(&self, screen: &mut Image, center: Vec2) {
        if self.cross > 0.0 {
            let angle = (1.0 - self.cross) * 0.1 + FRAC_PI_4;
            let scale = 1.0 - self.cross * 0.5;
            for angle in [angle, angle + FRAC_PI_2] {
                let delta = calc::angle_to_vector(angle, 300.0 * scale);
                stroke(
                    screen,
                    center - delta,
                    center + delta,
                    64.0 * scale,
                    [255, 0, 0, 255],
                );
            }
        }
    }
}

struct Burst {
    at: Vec2,
    direction: Vec2,
    age: f32,
}

struct Demo {
    actor: Actor,
    mistake: Option<Mistake>,
    dashing: bool,
    first: bool,
    trail_wait: f32,
    trail_count: u8,
    launch_wait: f32,
    launch: Option<f32>,
    trails: Vec<Trail>,
    slashes: Vec<Burst>,
    rings: Vec<Burst>,
}

impl Demo {
    fn new(clip: Timeline, at: Vec2, art: &PlayerArt, slow: bool) -> Self {
        Self {
            actor: Actor::new(clip, at, SpriteMode::MadelineNoBackpack, art),
            mistake: slow.then(Mistake::default),
            dashing: false,
            first: true,
            trail_wait: 0.0,
            trail_count: 0,
            launch_wait: 0.0,
            launch: None,
            trails: Vec::new(),
            slashes: Vec::new(),
            rings: Vec::new(),
        }
    }

    fn trail(&mut self, level: &Level) {
        self.trails.push(Trail::capture(
            &self.actor,
            &level.player_art,
            &level.atlas,
            &level.textures,
            crate::player_render::USED_HAIR,
        ));
    }

    fn update(&mut self, level: &mut Level, active: bool) {
        // Effects are scene entities. They keep moving on the ticks that the
        // mistake pages hold their player still, and while the page turns.
        let step = level.tick;
        self.trails.retain_mut(|trail| {
            trail.age += step;
            trail.age < 1.0
        });
        self.slashes.retain_mut(|burst| {
            burst.at += burst.direction * (8.0 * step);
            burst.age += step;
            burst.age < 0.4
        });
        self.rings.retain_mut(|burst| {
            burst.at += burst.direction * (10.0 * step);
            burst.age += 3.0 * step;
            burst.age < 1.0
        });
        if !active || self.mistake.as_mut().is_some_and(|m| !m.advance(step)) {
            return;
        }

        let last = self.actor.at;
        let old_index = self.actor.index;
        let mut cues = Vec::new();
        self.actor
            .update(&level.player_art, step, None, None, |name, at| {
                cues.push((name, at))
            });
        for (name, at) in cues {
            level.ghost_cue(name, at);
        }
        if let Some(mistake) = &mut self.mistake
            && old_index != self.actor.index
            && self.actor.index == self.actor.clip.len() - 1
        {
            mistake.phase = ExamplePhase::Hold;
        }
        let center = self.actor.at + vec2(0.0, -2.0);
        let dash = self.actor.sprite.current_animation_id() == "dash"
            && self.actor.sprite.animation_frame() == 0;
        if dash && !self.dashing {
            level.hold(0.05);
            let angle = if self.first || self.mistake.is_some() {
                FRAC_PI_4
            } else {
                -FRAC_PI_4
            };
            self.slashes.push(Burst {
                at: center,
                direction: calc::angle_to_vector(angle, 1.0),
                age: 0.0,
            });
            self.trail_wait = 0.1;
            self.trail_count = 2;
            self.trail(level);
            if self.first {
                self.launch_wait = 0.15;
            }
            self.first = !self.first;
        }
        self.dashing = dash;
        if self.trail_wait > 0.0 {
            self.trail_wait -= step;
            if self.trail_wait <= 0.0 {
                self.trail(level);
                self.trail_count -= 1;
                if self.trail_count > 0 {
                    self.trail_wait = 0.1;
                }
            }
        }
        if self.launch_wait > 0.0 {
            self.launch_wait -= step;
            if self.launch_wait <= 0.0 {
                self.launch = Some(0.0);
            }
        }
        if let Some(elapsed) = self.launch {
            let time = elapsed + step;
            self.launch = (time < 0.5).then_some(time);
            if time < 0.5 && calc::on_interval(time, elapsed, 0.15) {
                let angle = calc::angle(self.actor.at - last);
                self.rings.push(Burst {
                    at: center,
                    direction: calc::angle_to_vector(angle, 1.0),
                    age: 0.0,
                });
            }
        }
    }

    fn draw(&self, screen: &mut Image, center: Vec2, level: &Level, deck: &Deck) {
        let pixel = |screen: &mut Image, x: i32, y: i32, color: [u8; 4]| {
            let at = center + vec2(x as f32, y as f32) * 4.0;
            if color[3] != 0 {
                blend_rect(screen, at, (4.0, 4.0), color);
            }
        };
        for trail in &self.trails {
            trail.draw(|x, y, color| pixel(screen, x, y, color));
        }
        for slash in &self.slashes {
            let sprite = &deck.slash[(slash.age / 0.1) as usize];
            let brush = Brush {
                at: pair(center + slash.at * 4.0),
                origin: (sprite.width as f32 * 0.5, sprite.height as f32 * 0.5),
                angle: calc::angle(slash.direction),
                scale: (4.0, 4.0),
                ..Brush::default()
            };
            paint(screen, &level.textures[sprite.source], sprite, &brush);
        }
        for ring in &self.rings {
            let radius = calc::lerp(4.0, 14.0, ring.age);
            let color = [(255.0 * (0.6 - 0.6 * ring.age)) as u8; 4];
            let edge = |index| {
                let dir = calc::angle_to_vector(index as f32 * (PI / 8.0), 1.0);
                dir * calc::lerp(radius, radius * 0.5, calc::dot(dir, ring.direction).abs())
            };
            let mut last = edge(0);
            for index in 1..=8 {
                let next = edge(index);
                for sign in [-1.0, 1.0] {
                    let a = center + (ring.at + last * sign) * 4.0;
                    let b = center + (ring.at + next * sign) * 4.0;
                    stroke(screen, a, b, 4.0, color);
                }
                last = next;
            }
        }
        if self.actor.visible {
            let view = (
                self.actor.at.x.floor() as i32 - 32,
                self.actor.at.y.floor() as i32 - 32,
            );
            self.actor
                .sprite
                .draw_pose(
                    &level.player_art,
                    &level.atlas,
                    &level.textures,
                    view,
                    &mut |x, y, color| pixel(screen, view.0 + x, view.1 + y, color),
                )
                .expect("loaded presentation pose");
        }
        if self.mistake.is_some() {
            fill(
                screen,
                pair(center + vec2(-256.0, 78.0)),
                (512.0, 4.0),
                [0, 0, 0, 255],
            );
        }
    }
}

const BLACK: Color = Color::rgb(0, 0, 0);
const WHITE: Color = Color::rgb(255, 255, 255);
const MID: (f32, f32) = (0.5, 0.5);
const TOP_LEFT: (f32, f32) = (0.0, 0.0);

fn pair(v: Vec2) -> (f32, f32) {
    (v.x, v.y)
}

fn blank(width: u32, height: u32) -> Image {
    Image {
        width,
        height,
        rgba: vec![0; width as usize * height as usize * 4],
    }
}

fn paint(screen: &mut Image, image: &Image, sprite: &Sprite, brush: &Brush) {
    brush.paint(
        screen.rgba.as_chunks_mut::<4>().0,
        screen.width as usize,
        image,
        sprite,
    );
}

fn paint_buffer(screen: &mut Image, image: &Image, brush: Brush) {
    let (width, height) = (image.width, image.height);
    let whole = Sprite {
        name: String::new(),
        source: 0,
        clip: crate::atlas::Rect {
            x: 0,
            y: 0,
            width,
            height,
        },
        draw_offset: (0, 0),
        width,
        height,
    };
    paint(screen, image, &whole, &brush);
}

fn blend_rect(screen: &mut Image, pos: Vec2, size: (f32, f32), color: [u8; 4]) {
    if color[3] == 255 {
        fill(screen, pair(pos), size, color);
        return;
    }
    let width = screen.width as usize;
    let left = (pos.x.round() as usize).min(width);
    let right = ((pos.x + size.0).round() as usize).min(width);
    let bottom = ((pos.y + size.1).round() as usize).min(screen.height as usize);
    let pixels = screen.rgba.as_chunks_mut::<4>().0;
    for y in pos.y.round() as usize..bottom {
        for pixel in &mut pixels[y * width + left..y * width + right] {
            runtime::blend(pixel, color);
        }
    }
}

fn stroke(screen: &mut Image, a: Vec2, b: Vec2, thickness: f32, color: [u8; 4]) {
    let length = calc::length(b - a);
    let axis = (b - a) * (1.0 / length);
    let half = thickness * 0.5;
    let width = screen.width as usize;
    let pixels = screen.rgba.as_chunks_mut::<4>().0;
    let rows = (a.y.min(b.y) - half).floor() as usize
        ..((a.y.max(b.y) + half).ceil() as usize).min(screen.height as usize);
    let cols =
        (a.x.min(b.x) - half).floor() as usize..((a.x.max(b.x) + half).ceil() as usize).min(width);
    for y in rows {
        for x in cols.clone() {
            let v = vec2(x as f32 + 0.5, y as f32 + 0.5) - a;
            let along = v.x * axis.x + v.y * axis.y;
            if along >= 0.0 && along < length && (v.x * axis.y - v.y * axis.x).abs() <= half {
                runtime::blend(&mut pixels[y * width + x], color);
            }
        }
    }
}

fn style(at: Vec2, justify: (f32, f32), scale: f32) -> TextStyle {
    TextStyle {
        position: pair(at),
        justify,
        scale: (scale, scale),
        alpha: 1.0,
        time: 0.0,
        shake_seed: 0,
    }
}

struct Canvas<'a> {
    show: &'a Presentation,
    textures: &'a [Image],
    level: &'a Level,
    screen: &'a mut Image,
}

impl Canvas<'_> {
    fn picture(&mut self, sprite: &Sprite, at: Vec2, scale: f32, angle: f32, alpha: f32) {
        let brush = Brush {
            at: pair(at),
            origin: (sprite.width as f32 * 0.5, sprite.height as f32 * 0.5),
            scale: (scale, scale),
            angle,
            tint: [alpha; 4],
        };
        paint(self.screen, &self.textures[sprite.source], sprite, &brush);
    }

    fn width(&self, text: &str) -> f32 {
        self.level.interface.line(text, WHITE).1
    }

    fn height(&self) -> f32 {
        let ui = &self.level.interface;
        ui.font.size(ui.font_size).line_height() as f32
    }

    fn nodes(&mut self, nodes: &[Node], mut style: TextStyle) {
        let ui = &self.level.interface;
        style.time = self.level.now;
        draw_text(self.screen, &ui.font, ui.font_size, nodes, &style);
    }

    fn text(&mut self, text: &str, color: Color, style: TextStyle) {
        let (nodes, _) = self.level.interface.line(text, color);
        self.nodes(&nodes, style);
    }

    fn outlined(&mut self, text: &str, color: Color, border: Color, mut style: TextStyle) {
        let ui = &self.level.interface;
        let (outline, _) = ui.line(text, border);
        let at = style.position;
        for x in [-2.0, 0.0, 2.0] {
            for y in [-2.0, 0.0, 2.0] {
                if (x, y) != (0.0, 0.0) {
                    style.position = (at.0 + x, at.1 + y);
                    draw_text(self.screen, &ui.font, ui.font_size, &outline, &style);
                }
            }
        }
        style.position = at;
        self.text(text, color, style);
    }

    fn heading(&mut self, slide: &Slide, text: &str, y: f32) {
        let Some(title) = &slide.heading else { return };
        let mut left = 960.0 - self.width(text);
        let baseline = y + self.height();
        let count = text.chars().count() as f32;
        let mut letters = title.letters.iter();
        let level = self.level;
        let metrics = level.interface.font.size(level.interface.font_size);
        for (index, c) in text.chars().enumerate() {
            let mut utf8 = [0; 4];
            let character = c.encode_utf8(&mut utf8);
            let width = metrics.advance(c).unwrap_or_default() as f32;
            let x = left + width;
            left += 2.0 * width;
            if c == ' ' {
                continue;
            }
            let letter = letters.next().unwrap();
            if letter.ease <= 0.0 {
                continue;
            }
            let at = vec2(x, baseline + letter.offset().y);
            let tint = calc::hsv_to_color(index as f32 / count, 0.8, 0.9);
            let shadow = |c: u8| (c as f32 * 0.3) as u8;
            let shadow = Color::rgb(shadow(tint.r), shadow(tint.g), shadow(tint.b));
            let size = (letter.scale.x * 2.0, letter.scale.y * 2.0);
            let mut label = style(at, (0.5, 1.0), 2.0);
            label.scale = size;
            if letter.ease * 3.0 < 1.0 {
                label.alpha = letter.ease * 3.0;
                self.text(character, tint, label);
            } else {
                let mut below = style(at + vec2(0.0, 7.0), (0.5, 1.0), 2.0);
                below.scale = size;
                self.text(character, shadow, below);
                self.outlined(character, tint, shadow, label);
            }
        }
    }

    fn desktop(&mut self, slide: &Slide) {
        let show = self.show;
        let deck = &show.deck;
        let art = &deck.atlas;
        let icons = [
            (vec2(160.0, 120.0), "desktop/mymountain_icon"),
            (vec2(160.0, 320.0), "desktop/recyclebin_icon"),
            (ICON, "desktop/wavedashing_icon"),
        ];
        for ((at, key), label) in icons.into_iter().zip(&deck.icons) {
            let offset = slide.cursor - at;
            let over = offset.x.abs() < 64.0 && offset.y > -64.0 && offset.y < 80.0;
            if over {
                let p = at - vec2(80.0, 80.0);
                if slide.selected {
                    blend_rect(self.screen, p, (160.0, 200.0), [63; 4]);
                }
                for dy in [0.0, 196.0] {
                    fill(self.screen, (p.x, p.y + dy), (160.0, 4.0), [255; 4]);
                }
                for dx in [0.0, 156.0] {
                    fill(self.screen, (p.x + dx, p.y), (4.0, 200.0), [255; 4]);
                }
                if !slide.selected {
                    let mut dot = |x, y| {
                        fill(
                            self.screen,
                            (p.x + x, p.y + y),
                            (4.0, 4.0),
                            [0x11, 0x84, 0x75, 255],
                        )
                    };
                    for x in (4..160).step_by(8) {
                        dot(x as f32, 0.0);
                        dot(160.0 - x as f32, 196.0);
                    }
                    for y in (4..200).step_by(8) {
                        dot(0.0, y as f32);
                        dot(156.0, 200.0 - y as f32);
                    }
                }
            }
            let icon = art.sprite(key).unwrap();
            self.picture(icon, at, 128.0 / icon.height as f32, 0.0, 1.0);
            let color = if over && slide.selected { BLACK } else { WHITE };
            self.text(label, color, style(at + vec2(0.0, 80.0), (0.5, 0.0), 0.6));
        }
        fill(
            self.screen,
            (0.0, 1000.0),
            (1920.0, 80.0),
            [0xd9, 0xd3, 0xb1, 255],
        );
        blend_rect(self.screen, vec2(0.0, 1000.0), (1920.0, 4.0), [127; 4]);
        let berry = art.sprite("desktop/startberry").unwrap();
        let scale = 64.0 / berry.height as f32 * 0.7;
        let width = berry.width as f32 * scale;
        let button = width + self.width(&deck.start) * 0.6 + 32.0;
        blend_rect(self.screen, vec2(8.0, 1008.0), (button, 64.0), [127; 4]);
        self.picture(berry, vec2(16.0 + width * 0.5, 1040.0), scale, 0.0, 1.0);
        for (text, x, justify) in [(&deck.start, width + 24.0, 0.0), (&show.clock, 1896.0, 1.0)] {
            let mut label = style(vec2(x, 1040.0), (justify, 0.5), 0.6);
            label.alpha = 0.8;
            self.text(text, BLACK, label);
        }
        self.picture(
            art.sprite("desktop/cursor").unwrap(),
            slide.cursor,
            1.0,
            0.0,
            1.0,
        );
    }

    fn question(&mut self, slide: &Slide) {
        let show = self.show;
        let deck = &show.deck;
        let mut x = 128.0;
        let space = self.width(" ") * 1.5;
        let y = 128.0 + self.height() * 0.75;
        for (text, &progress) in deck.question.iter().zip(&slide.stamps) {
            if progress <= 0.0 {
                break;
            }
            let width = self.width(text) * 1.5;
            let size = (2.0 - ease::cube_out(progress)) * 1.5;
            self.outlined(
                text,
                WHITE,
                BLACK,
                style(vec2(x + width * 0.5, y), MID, size),
            );
            x += width + space;
        }
        let mut list = style(vec2(160.0, 260.0), TOP_LEFT, 1.0);
        list.alpha = 0.7;
        self.nodes(&deck.points.nodes[..slide.shown], list);
        let t = slide.progress;
        if t > 0.0 {
            let guy = deck.atlas.sprite("Guy Clip Art").unwrap();
            let at = vec2(
                1920.0 - guy.width as f32 * 0.375,
                1080.0 - 640.0 * t + guy.height as f32 * 0.375,
            );
            self.picture(guy, at, 0.75, 0.0, 1.0);
            let ink = slide.impossible.as_ref().unwrap();
            let scale = (2.0 + (1.0 - t) * 0.5) / 2.5;
            paint_buffer(
                self.screen,
                ink,
                Brush {
                    at: (1420.0, 480.0),
                    origin: (ink.width as f32 * 0.5, ink.height as f32 * 0.5),
                    scale: (scale, scale),
                    angle: -0.5 + ease::cube_in(1.0 - t) * 8.0,
                    tint: [t; 4],
                    ..Brush::default()
                },
            );
        }
    }

    fn draw(&mut self, slide: &Slide) {
        let show = self.show;
        let deck = &show.deck;
        let background = match slide.page {
            Page::Desktop => [0x11, 0x84, 0x75, 255],
            Page::Title => [0x9f, 0xc5, 0xe8, 255],
            Page::Question | Page::Trouble => [0xff, 0xf2, 0xcc, 255],
            Page::Introducing => [0xd9, 0xea, 0xd3, 255],
            Page::How => [0xf4, 0xcc, 0xcc, 255],
            Page::End => [0xd9, 0xd2, 0xe9, 255],
        };
        self.screen.rgba.as_chunks_mut::<4>().0.fill(background);
        let title = || style(vec2(128.0, 100.0), TOP_LEFT, 1.5);
        let t = slide.progress;
        match slide.page {
            Page::Desktop => self.desktop(slide),
            Page::Title => {
                self.heading(slide, &deck.title, 440.0);
                if t > 0.0 {
                    let mut subtitle = style(vec2(960.0, 620.0), MID, 1.0);
                    subtitle.scale = (
                        1.0 + 2.0 * ease::big_back_in(1.0 - t),
                        0.25 + 0.75 * ease::big_back_in(t),
                    );
                    subtitle.alpha = 0.8;
                    self.text(&deck.subtitle, BLACK, subtitle);
                }
            }
            Page::Question => self.question(slide),
            Page::Introducing => {
                self.outlined(&deck.introducing[..slide.shown], WHITE, BLACK, title());
                if t > 0.0 {
                    let moves = deck.atlas.sprite("moveset").unwrap();
                    self.picture(
                        moves,
                        vec2(960.0, 450.0),
                        (1.0 + (1.0 - t) * 3.0) * 0.8,
                        (1.0 - t) * 8.0,
                        t,
                    );
                }
                if slide.info {
                    let mut info = style(vec2(960.0, 730.0), (0.5, 0.0), 1.0);
                    info.alpha = 0.7;
                    self.nodes(&deck.info.nodes, info);
                }
                self.heading(slide, &deck.easy, 930.0);
            }
            Page::How => {
                self.outlined(&deck.how, WHITE, BLACK, title());
                let center = vec2(960.0, 440.0);
                slide.demos[0].draw(self.screen, center, self.level, deck);
                let frame = (slide.time * 4.0) as usize % deck.platforms.len();
                self.picture(&deck.platforms[frame], center, 4.0, 0.0, 1.0);
                let mut steps = style(vec2(160.0, 680.0), TOP_LEFT, 1.0);
                steps.alpha = 0.7;
                self.nodes(&deck.steps.nodes[..slide.shown], steps);
            }
            Page::Trouble => {
                self.outlined(&deck.trouble, WHITE, BLACK, title());
                for ((demo, text), x) in slide.demos.iter().zip(&deck.mistakes).zip([0.28, 0.72]) {
                    let center = vec2(1920.0 * x, 480.0);
                    demo.draw(self.screen, center, self.level, deck);
                    let mut y = center.y + 200.0;
                    for row in text.nodes.split(|n| matches!(n, Node::NewLine)) {
                        let mut info = style(vec2(center.x, y), (0.5, 0.0), 0.8);
                        if row
                            .iter()
                            .any(|n| matches!(n, Node::Glyph(g) if g.color == BLACK))
                        {
                            info.alpha = 0.6;
                        }
                        self.nodes(row, info);
                        y += self.height() * 0.8;
                    }
                    demo.mistake
                        .as_ref()
                        .unwrap()
                        .draw_cross(self.screen, center);
                }
            }
            Page::End => {
                self.picture(
                    deck.atlas.sprite("Bird Clip Art").unwrap(),
                    vec2(960.0, 540.0),
                    1.5,
                    0.0,
                    1.0,
                );
                self.heading(slide, &deck.ending, 150.0);
            }
        }
    }
}

// Invert the original Y-rotated quad projection one column at a time. Both
// faces meet at the same projected edge, so their visible spans do not overlap.
fn cube_face(screen: &mut Image, source: &Image, turn: f32, angle: f32) {
    let (width, height) = (screen.width as usize, screen.height as usize);
    let half = height as f32 * 0.5;
    let aspect = width as f32 / height as f32;
    let focal = half / (PI / 8.0).tan();
    let distance = 4.15 + calc::yo_yo(turn) * 1.7;
    let (sin, cos) = angle.sin_cos();
    if distance * cos <= aspect {
        return;
    }
    let pixels = screen.rgba.as_chunks_mut::<4>().0;
    let input = source.rgba.as_chunks::<4>().0;
    for x in 0..width {
        let p = (x as f32 + 0.5 - width as f32 * 0.5) / focal;
        let u = (p * (distance - aspect * cos) - aspect * sin) / (cos - p * sin);
        if !(-aspect..aspect).contains(&u) {
            continue;
        }
        let depth = distance - aspect * cos + u * sin;
        let column = ((u + aspect) * half) as usize;
        let size = focal / depth;
        let top = (half - size).round() as usize;
        let bottom = ((half + size).round() as usize).min(height);
        for y in top..bottom {
            let v = (y as f32 + 0.5 - half) / size;
            let row = ((v + 1.0) * half) as usize;
            pixels[y * width + x] = input[row.min(height - 1) * width + column.min(width - 1)];
        }
    }
}

fn dissolve(screen: &mut Image, source: &Image, turn: f32) {
    let width = screen.width as usize;
    let height = screen.height as usize;
    let block = width / 60;
    let mut seed = 1u32;
    for x in (0..width).step_by(block) {
        for y in (0..height).step_by(block) {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            if (seed % 1000) as f32 / 1000.0 <= turn {
                for row in y..(y + block).min(height) {
                    let start = (row * width + x) * 4;
                    let range = start..start + block * 4;
                    screen.rgba[range.clone()].copy_from_slice(&source.rgba[range]);
                }
            }
        }
    }
}

impl Presentation {
    fn draw(&self, level: &Level, screen: &mut Image) {
        if self.open <= 0.0 {
            return;
        }
        let textures = self.textures.get_or_init(|| {
            self.deck
                .atlas
                .load_textures()
                .expect("WaveDashing presentation art")
        });
        let draw = |screen: &mut Image, slide: &Slide| {
            Canvas {
                screen,
                show: self,
                textures,
                level,
            }
            .draw(slide)
        };
        let w = 1920.0 * ease::cube_out(calc::percent(self.open, 0.0, 0.5));
        let h = 1080.0 * ease::cube_in_out(calc::clamped_map(self.open, 0.5, 1.0, 0.2, 1.0));
        let at = vec2(((1920.0 - w) * 0.5).trunc(), ((1080.0 - h) * 0.5).trunc());
        if let Some(previous) = &self.previous {
            let mut buffer = self.buffer.borrow_mut();
            let turn = self.turn.min(1.0);
            if matches!(self.current.page, Page::Question | Page::End) {
                let angle = -FRAC_PI_2 * turn;
                screen.rgba.as_chunks_mut::<4>().0.fill([0, 0, 0, 255]);
                draw(&mut buffer, previous);
                cube_face(screen, &buffer, turn, angle);
                draw(&mut buffer, &self.current);
                cube_face(screen, &buffer, turn, FRAC_PI_2 + angle);
            } else {
                draw(screen, previous);
                draw(&mut buffer, &self.current);
                match self.current.page {
                    Page::Title => paint_buffer(
                        screen,
                        &buffer,
                        Brush {
                            at: pair(ICON),
                            origin: pair(ICON),
                            scale: (turn, turn),
                            ..Brush::default()
                        },
                    ),
                    Page::Introducing => dissolve(screen, &buffer, turn),
                    Page::How => {
                        for (under, over) in screen.rgba.iter_mut().zip(&buffer.rgba) {
                            *under = calc::lerp(*under as f32, *over as f32, turn) as u8;
                        }
                    }
                    Page::Trouble => paint_buffer(
                        screen,
                        &buffer,
                        Brush {
                            at: (960.0, 540.0),
                            origin: (960.0, 540.0),
                            scale: (turn, turn),
                            angle: (1.0 - turn) * 12.0,
                            ..Brush::default()
                        },
                    ),
                    _ => unreachable!("the desktop has no entrance and cube faces draw together"),
                }
            }
        } else if self.open < 1.0 {
            let mut buffer = self.buffer.borrow_mut();
            draw(&mut buffer, &self.current);
            paint_buffer(
                screen,
                &buffer,
                Brush {
                    at: pair(at),
                    scale: (w.trunc() / 1920.0, h.trunc() / 1080.0),
                    ..Brush::default()
                },
            );
        } else {
            draw(screen, &self.current);
        }
        if self.prompt > 0.2
            && let Some(sprite) = level.interface.atlas.sprite("textboxbutton")
        {
            let y = if level.now % 1.0 < 0.25 {
                1022.0
            } else {
                1016.0
            };
            level.interface.draw_picture(
                screen,
                sprite,
                &Brush {
                    at: (1856.0, y),
                    origin: (sprite.width as f32 * 0.5, sprite.height as f32 * 0.5),
                    tint: [0.0, 0.0, 0.0, 1.0],
                    ..Brush::default()
                },
            );
        }
        if level.pause.is_some() {
            blend_rect(screen, at, (w.trunc(), h.trunc()), [0, 0, 0, 178]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{play, start};
    use super::*;
    use crate::audio::{Audio, Output};
    use crate::maps;
    use crate::menu::PauseAction;
    use crate::runtime::{Game, Input, Replay};
    use std::path::Path;

    #[test]
    #[ignore = "needs a Celeste install"]
    fn farewell_recordings_follow_the_authored_ranges_and_clocks() {
        let path = std::env::var_os("CELESTE_GAME").unwrap();
        let content = Content::open(Path::new(&path)).unwrap();
        let map = maps::load(&content.map("LostLevels")).unwrap();
        let world = super::super::collision(&map);
        let atlas = Atlas::load(
            &content.atlases().join("Gameplay.meta"),
            AtlasFormat::Packed,
        )
        .unwrap();
        let art = PlayerArt::load(&content.root().join("Graphics"), &atlas).unwrap();
        let bank = Tutorials::load(&content, &map, &atlas).unwrap();
        for (name, len, last) in [
            ("wavedash", 168, vec2(177.0, -88.0)),
            ("superwalljump", 241, vec2(243.0, -48.0)),
            ("combo", 222, vec2(316.0, -87.0)),
            ("wavedashppt", 157, vec2(241.0, 0.0)),
            ("too_close", 57, vec2(108.0, -10.0)),
            ("too_far", 58, vec2(123.0, 38.0)),
        ] {
            let clip = &bank.clips[name];
            assert_eq!(clip.len(), len);
            assert_eq!(clip.last().unwrap().offset, last);
        }
        let ppt = &bank.clips["wavedashppt"];
        assert!(ppt.iter().all(|s| s.scale.y == 1.0 && s.dash == Vec2::ZERO));
        assert!(
            art.frame_path(SpriteMode::Playback, "idle", 0)
                .unwrap()
                .starts_with("characters/player_playback/")
        );
        let mut a = Screens::new(map.room("f-00").unwrap(), &bank.clips, &art);
        let b = Screens::new(map.room("f-01").unwrap(), &bank.clips, &art);
        assert_eq!((a.boards.len(), b.boards.len()), (16, 16));
        assert_eq!((a.actors.len(), b.actors.len()), (2, 1));
        assert_eq!(a.actors[1].range, (20568.0, 20896.0));
        assert_eq!(b.actors[0].range, (20928.0, 21296.0));
        assert!(
            a.rim
                .iter()
                .any(|tile| tile.at == (20216, -6304) && tile.tile == (0, 0))
        );
        assert!(a.rim.iter().all(|tile| {
            let cell = Rect::new(tile.at.0, tile.at.1, 8, 8);
            !a.boards.iter().any(|b| b.overlaps(cell))
        }));
        let actor = &mut a.actors[0];
        let (min, max) = actor.range;
        assert_eq!((min, max), (20200.0, 20456.0));
        let mut events = Vec::new();
        let step = |actor: &mut Actor, x, events: &mut Vec<_>| {
            actor.update(&art, DELTA, Some(x), Some(&world), |name, at| {
                events.push((name, at))
            });
        };
        for x in [min, max] {
            step(actor, x, &mut events);
            assert!(!actor.visible);
        }
        let origin = actor.origin;
        assert_eq!(origin, vec2(20240.0, -6248.0));
        for _ in 2..59 {
            step(actor, origin.x, &mut events);
        }
        assert!(actor.visible);
        assert_eq!(events, [("appear", origin)]);
        assert_eq!(actor.time, 0.0);
        step(actor, max, &mut events);
        assert_eq!(actor.time, DELTA);
        // Crossing the boundary cannot interrupt a running clip.
        for _ in 0..actor.clip.len() {
            step(actor, max, &mut events);
            if !actor.visible {
                break;
            }
        }
        assert!(!actor.visible);
        assert!(events.contains(&("jump", origin + vec2(0.0, -4.0))));
        assert!(events.iter().any(|(cue, _)| *cue == "land"));
        assert!(events.contains(&("dreamblock_sequence", origin + vec2(177.0, -13.0))));
        assert_eq!(events.last().unwrap().0, "disappear");
        for _ in 0..13 {
            step(actor, origin.x, &mut events);
            assert!(!actor.visible);
        }
        step(actor, origin.x, &mut events);
        assert!(actor.visible);
        step(actor, origin.x, &mut events);
        assert_eq!(actor.time, DELTA);
    }

    fn enter_cafe() -> Level {
        let path = std::env::var_os("CELESTE_GAME").unwrap();
        let audio = Audio::open(Path::new(&path), Output::Silent).unwrap();
        let mut level = start("LostLevels", Some("f-00"), Some(audio));
        assert!(level.lasting.contains_key(&Lasting::CafeSign));
        assert!(level.lasting.contains_key(&Lasting::Source(92)));
        level.player.set_position((20120, -6256));
        play(&mut level, "40", |_| {});
        let cafe = level.place.cafe.as_ref().unwrap();
        assert_eq!((cafe.front, cafe.zoom), (0.0, 1.75));
        assert!(cafe.hover.highlighted && level.can_use_cafe());
        assert!(!level.lasting.contains_key(&Lasting::CafeSign));
        assert!(level.lasting.contains_key(&Lasting::InsideCafe));
        play(&mut level, "1 talk dash", |_| {});
        assert!(level.using_cafe());
        assert_eq!(
            level.player.state(),
            State::Normal,
            "a shared key must not dash"
        );
        play(&mut level, "1", |_| {});
        assert_eq!(level.player.state(), State::Dummy);
        play(&mut level, "120", |_| {});
        assert_eq!(
            level.camera,
            Point {
                x: 19960.0,
                y: -6376.0
            }
        );
        assert_eq!(level.place.cafe.as_ref().unwrap().zoom, 10.0);
        assert!(level.tutorials.computer.is_some());
        level
    }

    fn show(level: &Level) -> &Presentation {
        let Some(Lesson::Present(show)) = &level.place.cafe.as_ref().unwrap().lesson else {
            panic!("expected the café presentation");
        };
        show
    }

    #[test]
    #[ignore = "needs a Celeste install with FMOD"]
    fn farewell_cafe_waits_for_the_atlas_before_running_pages() {
        let mut level = enter_cafe();
        play(&mut level, "540\n1 jump confirm\n1", |_| {});
        let pending = show(&level);
        assert_eq!(pending.current.page, Page::Desktop);
        assert_eq!(pending.current.time, 0.0);
        assert_eq!(level.player.state(), State::Dummy);

        level.draw(&mut Frame::default());
        play(&mut level, "540", |_| {});
        assert_eq!(show(&level).current.page, Page::Title);
        assert!(show(&level).waiting);
        play(&mut level, "1 jump confirm", |_| {});
        assert_eq!(show(&level).current.page, Page::Question);
    }

    #[test]
    #[ignore = "needs a Celeste install with FMOD"]
    fn farewell_cafe_skip_restores_zoom_control_and_room_audio() {
        let mut level = enter_cafe();
        let cursor = show(&level).current.cursor;
        play(&mut level, "1 pause\n10\n1 menu-down\n9", |_| {});
        assert_eq!(
            level.selected_pause_action(),
            Some(PauseAction::SkipCutscene)
        );
        assert_eq!(show(&level).current.cursor, cursor);
        play(&mut level, "1 confirm", |_| {});
        assert!(level.is_skipping());
        play(&mut level, "17", |_| {});
        assert!(level.is_skipping());
        assert_eq!(level.player.state(), State::Dummy);
        play(&mut level, "1", |_| {});
        assert_eq!(level.player.state(), State::Normal);
        let cafe = level.place.cafe.as_ref().unwrap();
        assert!(cafe.lesson.is_none());
        assert_eq!(cafe.zoom, 1.75);
        assert!(level.tutorials.computer.is_none());
        assert!(level.lasting.contains_key(&Lasting::InsideCafe));
        play(&mut level, "15", |_| {});
        assert!(level.is_skipping());
        play(&mut level, "1", |_| {});
        assert!(!level.is_skipping() && level.cutscene().is_none());
        play(&mut level, "52 right\n35", |_| {});
        let cafe = level.place.cafe.as_ref().unwrap();
        assert_eq!((cafe.front, cafe.zoom), (1.0, 1.0));
        assert!(level.lasting.contains_key(&Lasting::CafeSign));
        assert!(!level.lasting.contains_key(&Lasting::InsideCafe));
        assert!(level.lasting.contains_key(&Lasting::Source(92)));
        assert!(level.sound.is_some());
    }

    #[test]
    #[ignore = "needs a Celeste install with FMOD"]
    fn farewell_cafe_plays_all_seven_pages_and_returns_to_gameplay() {
        let mut level = enter_cafe();
        let mut frame = Frame::default();
        level.draw(&mut frame);
        assert_eq!(&frame.hud().rgba[..4], &[0x11, 0x84, 0x75, 255]);
        let confirm = Replay::parse("1 confirm").unwrap().0[0];
        let idle = Input::default();
        for (page, prompts, background) in [
            (Page::Title, 1, [0x9f, 0xc5, 0xe8, 255]),
            (Page::Question, 7, [0xff, 0xf2, 0xcc, 255]),
            (Page::Introducing, 3, [0xd9, 0xea, 0xd3, 255]),
            (Page::How, 5, [0xf4, 0xcc, 0xcc, 255]),
            (Page::Trouble, 1, [0xff, 0xf2, 0xcc, 255]),
            (Page::End, 1, [0xd9, 0xd2, 0xe9, 255]),
        ] {
            for index in 0..prompts {
                for _ in 0..720 {
                    level.tick(&idle);
                    if show(&level).prompt > 0.2 && level.freeze <= 0.0 {
                        break;
                    }
                }
                let slide = show(&level);
                assert_eq!(slide.current.page, page);
                assert!(
                    slide.waiting && slide.prompt > 0.2,
                    "{page:?} prompt {index}"
                );
                assert_eq!(level.player.state(), State::Dummy);
                if index == 0 {
                    level.draw(&mut frame);
                    assert_eq!(&frame.hud().rgba[..4], &background);
                }
                if index == 0 && page == Page::How {
                    let mut saw_dash = false;
                    let mut saw_ring = false;
                    for _ in 0..120 {
                        level.tick(&idle);
                        let demo = &show(&level).current.demos[0];
                        saw_dash |= level.freeze > 0.0
                            && !demo.trails.is_empty()
                            && !demo.slashes.is_empty();
                        saw_ring |= !demo.rings.is_empty();
                    }
                    assert!(saw_dash && saw_ring);
                }
                if page == Page::Trouble {
                    for _ in 0..240 {
                        level.tick(&idle);
                        if show(&level)
                            .current
                            .demos
                            .iter()
                            .all(|d| d.mistake.as_ref().unwrap().cross > 0.1)
                        {
                            break;
                        }
                    }
                    for demo in &show(&level).current.demos {
                        assert_eq!(demo.actor.index, demo.actor.clip.len() - 1);
                        assert!(demo.actor.visible && demo.mistake.as_ref().unwrap().cross > 0.1);
                    }
                    level.draw(&mut frame);
                    for x in [538, 1382] {
                        assert_eq!(
                            frame.hud().rgba.as_chunks::<4>().0[480 * 1920 + x],
                            [255, 0, 0, 255]
                        );
                    }
                }
                assert!(level.freeze <= 0.0);
                level.tick(&confirm);
                assert!(!show(&level).waiting, "one press advances one prompt");
            }
        }
        assert!(level.tutorials.computer.is_none());
        play(&mut level, "105", |_| {});
        assert_eq!(level.player.state(), State::Normal);
        assert!(level.cutscene().is_none());
        assert_eq!(level.place.cafe.as_ref().unwrap().zoom, 1.75);
        assert!(level.lasting.contains_key(&Lasting::InsideCafe));
        assert!(level.sound.is_some());
    }
}
