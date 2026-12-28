//! Celeste Classic runs on its own clock and random stream. The host keeps the
//! original level or menu alive and does not tick it while the cartridge runs.
mod classic;
mod screen;

use crate::audio::{self, Audio, Stop};
use crate::player::{Controls, Facing, PlayerInput, Vec2, vec2};
use crate::runtime::{Button, Content, Frame, Input, Random, ScreenWipe};
use crate::save::Assists;
use crate::settings::{ScreenShake, Settings};
use classic::Classic;
use screen::{Map, Screen};

pub const MACHINE: &str = "event:/env/local/03_resort/pico8_machine";
const CLOSEUP: &str = "event:/env/amb/03_pico8_closeup";
const BOOT: &str = "event:/classic/pico8_boot";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cue {
    Music(i32),
    Effect(u8),
    Boot,
    Pause,
    Resume,
    Reset,
    Exit,
}

fn music(index: i32) -> &'static str {
    match index {
        -1 => "",
        0 => "event:/classic/pico8_mus_01",
        10 => "event:/classic/pico8_mus_03",
        20 => "event:/classic/pico8_mus_02",
        30 => "event:/classic/sfx61",
        40 => "event:/classic/pico8_mus_00",
        _ => unreachable!("unknown cartridge music {index}"),
    }
}

fn effect(index: u8) -> &'static str {
    match index {
        0 => "event:/classic/sfx0",
        1 => "event:/classic/sfx1",
        2 => "event:/classic/sfx2",
        3 => "event:/classic/sfx3",
        4 => "event:/classic/sfx4",
        5 => "event:/classic/sfx5",
        6 => "event:/classic/sfx6",
        7 => "event:/classic/sfx7",
        8 => "event:/classic/sfx8",
        9 => "event:/classic/sfx9",
        13 => "event:/classic/sfx13",
        14 => "event:/classic/sfx14",
        15 => "event:/classic/sfx15",
        16 => "event:/classic/sfx16",
        23 => "event:/classic/sfx23",
        35 => "event:/classic/sfx35",
        37 => "event:/classic/sfx37",
        38 => "event:/classic/sfx38",
        51 => "event:/classic/sfx51",
        54 => "event:/classic/sfx54",
        55 => "event:/classic/sfx55",
        _ => unreachable!("unknown cartridge effect {index}"),
    }
}

#[derive(Default, Clone, Copy)]
struct Pad {
    x: i32,
    y: i32,
    aim: Vec2,
    jump: bool,
    dash: bool,
}

fn sign(v: f32) -> i32 {
    i32::from(v > 0.0) - i32::from(v < 0.0)
}

impl Pad {
    fn read(input: &Input, axes: &mut PlayerInput, assists: Assists) -> Self {
        let direction = |button, axis: f32| {
            if input.held.has(button) {
                1.0
            } else {
                (axis / i16::MAX as f32).clamp(0.0, 1.0)
            }
        };
        let (x, y) = (input.stick.0 as f32, input.stick.1 as f32);
        let mut controls = Controls {
            left: direction(Button::Left, -x),
            right: direction(Button::Right, x),
            up: direction(Button::Up, -y),
            down: direction(Button::Down, y),
            jump: input.held.has(Button::Jump),
            dash: input.held.has(Button::Dash),
            ..Controls::default()
        };
        if assists.mirror_mode {
            std::mem::swap(&mut controls.left, &mut controls.right);
        }
        axes.update(&controls);
        let mut aim = axes.aim();
        if aim != Vec2::ZERO && !assists.three_sixty_dashing {
            aim = axes.dash_aim(Facing::Right);
        }
        Self {
            x: i32::from(controls.right >= 0.3) - i32::from(controls.left >= 0.3),
            y: i32::from(controls.down >= 0.7) - i32::from(controls.up >= 0.7),
            aim: vec2(sign(aim.x) as f32, sign(aim.y) as f32),
            jump: controls.jump,
            dash: controls.dash,
        }
    }
}

pub struct Emulator {
    map: Map,
    screen: Screen,
    rng: Random,
    game: Option<Classic>,
    boot_frame: i32,
    skip: bool,
    closing: Option<ScreenWipe<Cue>>,
    fade_in: u8,
    resume_delay: u8,
    pause: Option<usize>,
    stick: i32,
    axes: PlayerInput,
    assists: Assists,
    shake: ScreenShake,
    calm: bool,
    cues: Vec<Cue>,
}

impl Emulator {
    pub fn load(content: &Content, settings: &Settings, assists: Assists) -> Result<Self, String> {
        let path = content.root().join("../Celeste.exe");
        let bytes = std::fs::read(&path)
            .map_err(|e| format!("Cannot read Classic map from {}: {e}", path.display()))?;
        let map = Map::decode(&bytes)
            .ok_or_else(|| format!("No Celeste 1.4 Classic map in {}", path.display()))?;
        Ok(Self {
            map,
            screen: Screen::load(content)?,
            rng: Random::new(8),
            game: None,
            boot_frame: 0,
            skip: true,
            closing: None,
            fade_in: 30,
            resume_delay: 0,
            pause: None,
            stick: 0,
            axes: PlayerInput::default(),
            assists,
            shake: settings.screen_shake,
            calm: settings.disable_flashes,
            cues: Vec::new(),
        })
    }

    pub fn start_audio(audio: &mut Audio) -> audio::Result<()> {
        audio.stop_music(Stop::Fade);
        audio.set_ambience(CLOSEUP, &[])
    }

    pub fn update_audio(&self, audio: &mut Audio) -> audio::Result<()> {
        for &cue in &self.cues {
            match cue {
                Cue::Music(index) => audio.set_music(music(index), &[])?,
                Cue::Effect(index) => {
                    audio.play(effect(index), None, &[])?;
                }
                Cue::Boot => {
                    audio.play(BOOT, None, &[])?;
                }
                Cue::Pause => audio.enter_pause()?,
                Cue::Resume => audio.leave_pause()?,
                Cue::Reset | Cue::Exit => {
                    audio.stop_bus("bus:/gameplay_sfx", Stop::Cut)?;
                    audio.leave_pause()?;
                    if cue == Cue::Exit {
                        audio.set_ambience("", &[])?;
                    }
                }
            }
        }
        audio.update()
    }

    pub fn paused_row(&self) -> Option<usize> {
        self.pause
    }

    /// Returns true only for the pause menu's exit action.
    pub fn tick(&mut self, input: &Input) -> bool {
        self.cues.clear();
        let pressed = |key| input.pressed.has(key);
        let pad = Pad::read(input, &mut self.axes, self.assists);
        self.skip = !self.skip;
        if self.closing.is_some() {
            if let Some(action) = ScreenWipe::update_level(&mut self.closing) {
                self.cues.push(action);
                if action == Cue::Exit {
                    return true;
                }
                self.game = None;
                self.boot_frame = 0;
                self.resume_delay = 0;
                self.fade_in = 30;
                self.screen.clear();
            }
            return false;
        }
        self.fade_in = self.fade_in.saturating_sub(1);
        if let Some(row) = self.pause {
            let stick = i32::from(input.stick.1 > 13106) - i32::from(input.stick.1 < -13106);
            let edge = std::mem::replace(&mut self.stick, stick) != stick;
            if pressed(Button::Pause)
                || pressed(Button::Cancel)
                || (pressed(Button::Confirm) && row == 0)
            {
                self.pause = None;
                self.cues.push(Cue::Resume);
                self.resume_delay = 6;
            } else if pressed(Button::Confirm) {
                self.pause = None;
                self.cues.push(Cue::Music(-1));
                self.closing = Some(ScreenWipe::fade(if row == 2 {
                    Cue::Exit
                } else {
                    Cue::Reset
                }));
            } else if pressed(Button::MenuUp) || (edge && stick < 0) {
                self.pause = Some((row + 2) % 3);
            } else if pressed(Button::MenuDown) || (edge && stick > 0) {
                self.pause = Some((row + 1) % 3);
            }
            return false;
        }
        if pressed(Button::Pause) {
            self.pause = Some(0);
            self.stick = 0;
            self.cues.push(Cue::Pause);
            return false;
        }
        if self.skip {
            return false;
        }
        if self.resume_delay > 0 {
            self.resume_delay -= 1;
            if self.resume_delay > 0 {
                return false;
            }
        }
        if let Some(game) = &mut self.game {
            game.update(&self.map, pad, &mut self.rng, &mut self.cues, self.shake);
            if game.freeze == 0 {
                game.draw(
                    &self.map,
                    &mut self.screen,
                    pad,
                    &mut self.rng,
                    &mut self.cues,
                    self.calm,
                );
            }
        } else {
            self.boot_frame += 1;
            let t = self.boot_frame - 20;
            self.screen.boot(t, &mut self.rng);
            if t == 30 {
                self.cues.push(Cue::Boot);
            }
            if t == 90 {
                self.game = Some(Classic::new(&self.map, &mut self.rng, &mut self.cues));
            }
        }
        false
    }

    pub fn draw(&self, frame: &mut Frame) {
        self.screen.draw(frame, self.assists.mirror_mode);
        if let Some(wipe) = &self.closing {
            frame.darken(wipe.opacity());
        } else if self.fade_in > 0 {
            frame.darken(1.0 - (1.0 - self.fade_in as f32 / 30.0).powi(3));
        }
    }

    pub fn trace(&self, line: &mut String) {
        line.push_str("PICO-8\t");
        if let Some(row) = self.pause {
            line.push_str(&format!("Pause\t{row}"));
        } else if let Some(game) = &self.game {
            game.trace(line);
        } else {
            line.push_str(&format!("Boot\t{}", self.boot_frame));
        }
    }
}
