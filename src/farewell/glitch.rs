//! MoonGlitchBackgroundTrigger's fade routine and the screen distortion it
//! drives. The distortion is the two-pass `Effects/Glitch.xnb` pixel shader.

use std::f32::consts::{PI, TAU};

use crate::runtime::{Frame, HEIGHT, WIDTH};
use crate::triggers::GlitchLength;

/// `Glitch.Value` while a pulse is on.
pub(crate) const PULSE_VALUE: f32 = 0.3;
const PULSE: f32 = 0.2;
const FADE: f32 = 0.1;
const AMPLITUDE: f32 = TAU;
const MINIMUM: f32 = -1.0;

/// What the routine asks the level to do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Event {
    Value(f32),
    Force(bool),
    Fade { value: f32, max: bool },
}

/// One `MoonGlitchBackgroundTrigger.GlitchRoutine` call. `start` runs on the
/// invoking tick and `tick` once on every later tick, with the original
/// coroutine's one-tick waits.
#[derive(Clone, Debug)]
pub(crate) struct Routine {
    duration: f32,
    stays: bool,
    flashes: bool,
    phase: Phase,
}

#[derive(Clone, Debug)]
enum Phase {
    Done,
    Wait(Wait, Next),
    FadeIn(f32),
    FadeOut(f32),
}

/// A `yield return seconds` wait. The first tick after it starts passes before
/// subtracting, as `Coroutine` does.
#[derive(Clone, Debug)]
struct Wait {
    remaining: f32,
    delay: bool,
}

impl Wait {
    fn new(seconds: f32) -> Self {
        Wait {
            remaining: seconds,
            delay: true,
        }
    }

    /// True on the tick the wait ends.
    fn tick(&mut self, delta: f32) -> bool {
        if self.delay {
            self.delay = false;
            self.remaining -= delta;
            false
        } else if self.remaining <= 0.0 {
            true
        } else {
            self.remaining -= delta;
            false
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Next {
    ShortOff,
    PulseOff,
    PulseRest,
    PulseEnd,
    FadeOutStart,
}

/// Only an accepted invocation has initial backdrop events. A story may have
/// already invoked the same trigger before the player's first contact.
pub(crate) fn cue(length: GlitchLength, events: &[Event]) -> Option<&'static str> {
    (!events.is_empty()).then_some(match length {
        GlitchLength::Short => "event:/new_content/game/10_farewell/glitch_short",
        GlitchLength::Medium => "event:/new_content/game/10_farewell/glitch_medium",
        GlitchLength::Long => "event:/new_content/game/10_farewell/glitch_long",
    })
}

fn seconds(length: GlitchLength) -> f32 {
    match length {
        GlitchLength::Short => 0.2,
        GlitchLength::Medium => 0.5,
        GlitchLength::Long => 1.25,
    }
}

impl Routine {
    pub(crate) fn new(length: GlitchLength, stays: bool, flashes: bool) -> Self {
        Self::from_seconds(seconds(length), stays, flashes)
    }

    pub(crate) fn from_seconds(duration: f32, stays: bool, flashes: bool) -> Self {
        Routine {
            duration,
            stays,
            flashes,
            phase: Phase::Done,
        }
    }

    pub(crate) fn is_running(&self) -> bool {
        !matches!(self.phase, Phase::Done)
    }

    /// The events of the tick that invokes the routine.
    pub(crate) fn start(&mut self) -> Vec<Event> {
        let mut events = vec![Event::Force(true)];
        if !self.flashes {
            events.push(Event::Fade {
                value: 0.0,
                max: true,
            });
            self.phase = Phase::FadeIn(0.0);
        } else if self.duration <= 0.4 {
            events.push(Event::Value(PULSE_VALUE));
            self.phase = Phase::Wait(Wait::new(self.duration), Next::ShortOff);
        } else {
            events.push(Event::Value(PULSE_VALUE));
            self.phase = Phase::Wait(Wait::new(PULSE), Next::PulseOff);
        }
        events
    }

    pub(crate) fn tick(&mut self, delta: f32) -> Vec<Event> {
        let mut events = Vec::new();
        let duration = self.duration;
        let mut next_phase = None;
        let mut next_step = None;
        match &mut self.phase {
            Phase::Done => {}
            Phase::Wait(wait, next) => {
                if wait.tick(delta) {
                    next_step = Some(*next);
                }
            }
            Phase::FadeIn(a) => {
                *a += delta / FADE;
                if *a < 1.0 {
                    events.push(Event::Fade {
                        value: *a,
                        max: true,
                    });
                } else {
                    events.push(Event::Fade {
                        value: 1.0,
                        max: false,
                    });
                    next_phase = Some(Phase::Wait(Wait::new(duration), Next::FadeOutStart));
                }
            }
            Phase::FadeOut(a) => {
                *a += delta / FADE;
                if *a < 1.0 {
                    events.push(Event::Fade {
                        value: 1.0 - *a,
                        max: false,
                    });
                } else {
                    events.push(Event::Fade {
                        value: 1.0,
                        max: false,
                    });
                    events.push(Event::Force(false));
                    next_phase = Some(Phase::Done);
                }
            }
        }
        if let Some(phase) = next_phase {
            self.phase = phase;
        }
        if let Some(next) = next_step {
            self.advance_next(next, &mut events);
        }
        events
    }

    fn advance_next(&mut self, next: Next, events: &mut Vec<Event>) {
        match next {
            Next::ShortOff => {
                events.push(Event::Value(0.0));
                if !self.stays {
                    events.push(Event::Force(false));
                }
                self.phase = Phase::Done;
            }
            Next::PulseOff => {
                events.push(Event::Value(0.0));
                self.phase = Phase::Wait(Wait::new(self.duration - 0.4), Next::PulseRest);
            }
            Next::PulseRest => {
                if !self.stays {
                    events.push(Event::Value(PULSE_VALUE));
                }
                self.phase = Phase::Wait(Wait::new(PULSE), Next::PulseEnd);
            }
            Next::PulseEnd => {
                events.push(Event::Value(0.0));
                if !self.stays {
                    events.push(Event::Force(false));
                }
                self.phase = Phase::Done;
            }
            Next::FadeOutStart => {
                if self.stays {
                    self.phase = Phase::Done;
                } else {
                    events.push(Event::Fade {
                        value: 1.0,
                        max: false,
                    });
                    self.phase = Phase::FadeOut(0.0);
                }
            }
        }
    }

    /// `Removed`: stop a running routine and release the backdrops.
    #[allow(dead_code)]
    pub(crate) fn cancel(&mut self) -> Vec<Event> {
        if !self.is_running() {
            return Vec::new();
        }
        self.phase = Phase::Done;
        let mut events = vec![
            Event::Value(0.0),
            Event::Fade {
                value: 1.0,
                max: false,
            },
        ];
        if !self.stays {
            events.push(Event::Force(false));
        }
        events
    }
}

/// `Glitch.Value`, its shader clocks and the room's running routines.
#[derive(Clone, Debug, Default)]
pub(crate) struct Glitch {
    value: f32,
    timer: f32,
    seed: f32,
    routines: Vec<Routine>,
    triggered: bool,
    manual: bool,
    room: Option<usize>,
}

impl Glitch {
    pub(crate) fn value(&self) -> f32 {
        self.value
    }

    pub(crate) fn set_value(&mut self, value: f32) {
        self.value = value;
    }

    fn enter(&mut self, room: usize) {
        if self.room != Some(room) {
            self.room = Some(room);
            self.triggered = false;
            self.manual = false;
        }
    }

    fn note(&mut self, events: &[Event]) {
        for event in events {
            if let Event::Value(value) = event {
                self.value = *value;
            }
        }
    }

    fn start(&mut self, mut routine: Routine) -> Vec<Event> {
        let events = routine.start();
        self.routines.push(routine);
        self.note(&events);
        events
    }

    /// A map trigger's `OnEnter`. A trigger touched after the room's first
    /// trigger was invoked from a scene does nothing.
    pub(crate) fn invoke_trigger(
        &mut self,
        length: GlitchLength,
        stays: bool,
        flashes: bool,
        room: usize,
    ) -> Vec<Event> {
        self.enter(room);
        if self.manual {
            return Vec::new();
        }
        self.triggered = true;
        self.start(Routine::new(length, stays, flashes))
    }

    /// `TriggerEnvironmentalEvents`' `Invoke` of the room's first trigger.
    pub(crate) fn invoke_background(
        &mut self,
        length: GlitchLength,
        stays: bool,
        flashes: bool,
        room: usize,
    ) -> Vec<Event> {
        self.enter(room);
        if self.triggered {
            return Vec::new();
        }
        self.triggered = true;
        self.manual = true;
        self.start(Routine::new(length, stays, flashes))
    }

    /// One tick of `Level.Update`: the shader clocks and every running routine.
    pub(crate) fn advance(&mut self, delta: f32, seed: f32, room: usize) -> Vec<Event> {
        self.enter(room);
        self.timer += delta;
        self.seed = seed;
        let mut events = Vec::new();
        for routine in &mut self.routines {
            events.extend(routine.tick(delta));
        }
        self.routines.retain(Routine::is_running);
        self.note(&events);
        events
    }

    /// `Glitch.Apply` on the 320x180 level target, twice as the original does.
    pub(crate) fn apply(&self, frame: &mut Frame) {
        if self.value <= 0.0 {
            return;
        }
        let timer = self.timer * 2.0;
        let mut first = frame.pixels.clone();
        let mut temp = vec![[0; 4]; WIDTH * HEIGHT];
        distort_pass(&first, &mut temp, self.value, timer, self.seed);
        distort_pass(&temp, &mut first, self.value, timer, self.seed);
        frame.pixels = first;
    }
}

fn frac(value: f32) -> f32 {
    value - value.floor()
}

fn to_byte(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0 + 0.5).floor() as u8
}

/// `PS_Glitch` in `Effects/Glitch.xnb`, once. The preshader's `pixelSize` is
/// `1 / dimensions`, which centers each count-sized pixel cell.
fn distort_pass(src: &[[u8; 4]], dst: &mut [[u8; 4]], value: f32, timer: f32, seed: f32) {
    let width = WIDTH as f32;
    let height = HEIGHT as f32;
    let pixel_x = 1.0 / width;
    let pixel_y = 1.0 / height;
    let inv_tau = 1.0 / TAU;
    for y in 0..HEIGHT {
        let uv_y = (y as f32 + 0.5) / height;
        let mut angle = uv_y * AMPLITUDE + timer;
        angle = angle * inv_tau + 0.5;
        angle = frac(angle);
        angle = angle * TAU - PI;
        let wave = angle.sin();
        let g = wave.max(MINIMUM).abs() * value;
        let count = (g * 16.0).floor().max(1.0);
        let mut hash = seed * 12.9898 + count * 78.233;
        hash = hash * inv_tau + 0.5;
        hash = frac(hash);
        hash = hash * TAU - PI;
        let rand = frac(hash.sin() * 43758.546);
        let shift = (rand * 0.1 - 0.05) * g;
        let cell_x = (1.0 / count) * width;
        let cell_y = (1.0 / count) * height;
        let offset_x = count * pixel_x * 0.5;
        let offset_y = count * pixel_y * 0.5;
        let green = frac(rand + 0.34);
        let blue = frac(rand + 0.66);
        for x in 0..WIDTH {
            let uv_x = (x as f32 + 0.5) / width;
            let displaced = (uv_x + shift).clamp(0.0, 1.0);
            let scaled_x = displaced * cell_x;
            let scaled_y = uv_y * cell_y;
            let frac_x = frac(scaled_x);
            let frac_y = frac(scaled_y);
            let floor_x = scaled_x - frac_x;
            let floor_y = scaled_y - frac_y;
            let sample_x = floor_x * (1.0 / cell_x) + offset_x;
            let sample_y = floor_y * (1.0 / cell_y) + offset_y;
            let tex_x = ((sample_x * width).floor() as i32).clamp(0, WIDTH as i32 - 1) as usize;
            let tex_y = ((sample_y * height).floor() as i32).clamp(0, HEIGHT as i32 - 1) as usize;
            let sampled = src[tex_y * WIDTH + tex_x];
            let alpha = f32::from(sampled[3]) / 255.0;
            let rgb = [
                f32::from(sampled[0]) / 255.0 + 0.25 * g * alpha * rand,
                f32::from(sampled[1]) / 255.0 + 0.25 * g * alpha * green,
                f32::from(sampled[2]) / 255.0 + 0.25 * g * alpha * blue,
            ];
            let out_alpha = (alpha + 0.25 * g * alpha).clamp(0.0, 1.0);
            let out = [
                to_byte(rgb[0].clamp(0.0, 1.0) * out_alpha),
                to_byte(rgb[1].clamp(0.0, 1.0) * out_alpha),
                to_byte(rgb[2].clamp(0.0, 1.0) * out_alpha),
                to_byte(out_alpha),
            ];
            dst[y * WIDTH + x] = out;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::DELTA;

    #[test]
    fn a_manual_glitch_and_subsequent_contact_have_one_cue() {
        let mut glitch = Glitch::default();
        let length = GlitchLength::Medium;
        let manual = glitch.invoke_background(length, false, false, 5);
        assert!(cue(length, &manual).unwrap().ends_with("glitch_medium"));
        assert_eq!(
            cue(length, &glitch.invoke_trigger(length, false, false, 5)),
            None
        );
    }

    #[test]
    #[ignore = "requires CELESTE_GAME Farewell map"]
    fn all_nine_timed_glitches_sound_once_on_the_supplied_map() {
        use crate::save::{AreaKey, AreaMode, AreaStats, MapFacts, Session};
        use crate::triggers::{Action, Triggers};
        let game = std::env::var_os("CELESTE_GAME").unwrap();
        let map =
            crate::maps::load(&std::path::Path::new(&game).join("Content/Maps/LostLevels.bin"))
                .unwrap();
        let mut counts = [0; 3];
        let mut silent = 0;
        for (index, room) in map.rooms.iter().enumerate() {
            for trigger in room
                .triggers
                .iter()
                .filter(|t| t.name == "moonGlitchBackgroundTrigger")
            {
                let facts = MapFacts {
                    start_level: &room.name,
                    strawberries: 0,
                };
                let session = Session::new(
                    AreaKey::new(10, AreaMode::Normal),
                    None,
                    facts,
                    AreaStats::new(10),
                )
                .unwrap();
                let mut triggers = Triggers::load(room, &session).unwrap();
                let body = crate::rooms::Body {
                    x: room.bounds.x as f32 + trigger.position.x,
                    y: room.bounds.y as f32 + trigger.position.y,
                    width: 1.0,
                    height: 1.0,
                };
                let mut glitch = Glitch::default();
                let mut heard = 0;
                for _ in 0..2 {
                    for action in triggers.update(body, &session, |_| false) {
                        if let Action::Glitch { length, stays } = action {
                            let events = glitch.invoke_trigger(length, stays, false, index);
                            let sound = cue(length, &events).unwrap();
                            let duration = trigger.attributes.text("duration").unwrap();
                            assert!(sound.ends_with(duration.as_ref()));
                            counts[match length {
                                GlitchLength::Short => 0,
                                GlitchLength::Medium => 1,
                                GlitchLength::Long => 2,
                            }] += 1;
                            heard += 1;
                        }
                    }
                }
                let timed = trigger.attributes.bool("glitch").unwrap_or(true);
                assert_eq!(heard, i32::from(timed));
                silent += i32::from(!timed);
            }
        }
        assert_eq!((counts, silent), ([5, 2, 2], 1));
    }

    #[test]
    fn the_glitch_routine_matches_the_recorded_pulse_ticks() {
        let mut short = Routine::new(GlitchLength::Short, true, true);
        assert_eq!(
            short.start(),
            vec![Event::Force(true), Event::Value(PULSE_VALUE)]
        );
        for tick in 1..=12 {
            assert!(short.tick(DELTA).is_empty(), "t{tick}");
        }
        assert_eq!(short.tick(DELTA), vec![Event::Value(0.0)]);
        assert!(!short.is_running());

        let mut medium = Routine::new(GlitchLength::Medium, false, true);
        assert_eq!(
            medium.start(),
            vec![Event::Force(true), Event::Value(PULSE_VALUE)]
        );
        for tick in 1..=12 {
            assert!(medium.tick(DELTA).is_empty(), "t{tick}");
        }
        assert_eq!(medium.tick(DELTA), vec![Event::Value(0.0)]);
        for tick in 14..=19 {
            assert!(medium.tick(DELTA).is_empty(), "t{tick}");
        }
        assert_eq!(medium.tick(DELTA), vec![Event::Value(PULSE_VALUE)]);
        for tick in 21..=32 {
            assert!(medium.tick(DELTA).is_empty(), "t{tick}");
        }
        assert_eq!(
            medium.tick(DELTA),
            vec![Event::Value(0.0), Event::Force(false)]
        );
        assert!(!medium.is_running());

        let mut stays = Routine::new(GlitchLength::Medium, true, true);
        assert_eq!(
            stays.start(),
            vec![Event::Force(true), Event::Value(PULSE_VALUE)]
        );
        for tick in 1..=12 {
            assert!(stays.tick(DELTA).is_empty(), "t{tick}");
        }
        assert_eq!(stays.tick(DELTA), vec![Event::Value(0.0)]);
        for tick in 14..=32 {
            assert!(stays.tick(DELTA).is_empty(), "t{tick}");
        }
        assert_eq!(stays.tick(DELTA), vec![Event::Value(0.0)]);
        assert!(!stays.is_running());

        let mut long = Routine::new(GlitchLength::Long, false, true);
        assert_eq!(
            long.start(),
            vec![Event::Force(true), Event::Value(PULSE_VALUE)]
        );
        for tick in 1..=12 {
            assert!(long.tick(DELTA).is_empty(), "t{tick}");
        }
        assert_eq!(long.tick(DELTA), vec![Event::Value(0.0)]);
        for tick in 14..=64 {
            assert!(long.tick(DELTA).is_empty(), "t{tick}");
        }
        assert_eq!(long.tick(DELTA), vec![Event::Value(PULSE_VALUE)]);
        for tick in 66..=77 {
            assert!(long.tick(DELTA).is_empty(), "t{tick}");
        }
        assert_eq!(
            long.tick(DELTA),
            vec![Event::Value(0.0), Event::Force(false)]
        );
        assert!(!long.is_running());
    }

    #[test]
    fn the_glitch_routine_fades_when_flashes_are_off() {
        let mut routine = Routine::new(GlitchLength::Short, false, false);
        assert_eq!(
            routine.start(),
            vec![
                Event::Force(true),
                Event::Fade {
                    value: 0.0,
                    max: true
                }
            ]
        );
        let mut fade_in = Vec::new();
        for tick in 1..=5 {
            match routine.tick(DELTA).as_slice() {
                [Event::Fade { value, max: true }] => fade_in.push(*value),
                other => panic!("t{tick}: {other:?}"),
            }
        }
        assert_eq!(fade_in.len(), 5);
        assert!((fade_in[0] - DELTA / FADE).abs() < 1e-6, "{fade_in:?}");
        assert!(
            (fade_in[4] - 5.0 * (DELTA / FADE)).abs() < 1e-5,
            "{fade_in:?}"
        );
        assert_eq!(
            routine.tick(DELTA),
            vec![Event::Fade {
                value: 1.0,
                max: false
            }]
        );
        for tick in 7..=18 {
            assert!(routine.tick(DELTA).is_empty(), "t{tick}");
        }
        assert_eq!(
            routine.tick(DELTA),
            vec![Event::Fade {
                value: 1.0,
                max: false
            }]
        );
        let mut fade_out = Vec::new();
        for tick in 20..=24 {
            match routine.tick(DELTA).as_slice() {
                [Event::Fade { value, max: false }] => fade_out.push(*value),
                other => panic!("t{tick}: {other:?}"),
            }
        }
        assert!(
            (fade_out[0] - (1.0 - DELTA / FADE)).abs() < 1e-5,
            "{fade_out:?}"
        );
        assert!(
            (fade_out[4] - (1.0 - 5.0 * (DELTA / FADE))).abs() < 1e-5,
            "{fade_out:?}"
        );
        assert_eq!(
            routine.tick(DELTA),
            vec![
                Event::Fade {
                    value: 1.0,
                    max: false
                },
                Event::Force(false)
            ]
        );
        assert!(!routine.is_running());

        let mut stays = Routine::new(GlitchLength::Medium, true, false);
        assert_eq!(
            stays.start(),
            vec![
                Event::Force(true),
                Event::Fade {
                    value: 0.0,
                    max: true
                }
            ]
        );
        for _ in 0..6 {
            stays.tick(DELTA);
        }
        for _ in 0..30 {
            assert!(stays.tick(DELTA).is_empty());
        }
        assert!(stays.tick(DELTA).is_empty());
        assert!(!stays.is_running());
    }

    #[test]
    fn a_removed_trigger_releases_the_backdrops() {
        let mut routine = Routine::new(GlitchLength::Long, false, true);
        routine.start();
        routine.tick(DELTA);
        assert_eq!(
            routine.cancel(),
            vec![
                Event::Value(0.0),
                Event::Fade {
                    value: 1.0,
                    max: false
                },
                Event::Force(false)
            ]
        );
        assert!(!routine.is_running());
        let mut stays = Routine::new(GlitchLength::Long, true, true);
        stays.start();
        assert_eq!(
            stays.cancel(),
            vec![
                Event::Value(0.0),
                Event::Fade {
                    value: 1.0,
                    max: false
                }
            ]
        );
    }

    #[test]
    fn the_room_trigger_fires_once_and_advances_the_shader_clocks() {
        let mut glitch = Glitch::default();
        let events = glitch.invoke_background(GlitchLength::Short, true, true, 7);
        assert_eq!(
            events,
            vec![Event::Force(true), Event::Value(PULSE_VALUE)]
        );
        assert_eq!(glitch.value(), PULSE_VALUE);
        assert!(glitch
            .invoke_background(GlitchLength::Short, false, true, 7)
            .is_empty());
        assert!(glitch
            .invoke_trigger(GlitchLength::Long, false, true, 7)
            .is_empty());
        assert!(glitch.advance(DELTA, 0.25, 7).is_empty());
        assert_eq!(glitch.seed, 0.25);
        assert!((glitch.timer - DELTA).abs() < 1e-9);
        for _ in 0..11 {
            assert!(glitch.advance(DELTA, 0.25, 7).is_empty());
        }
        assert_eq!(
            glitch.advance(DELTA, 0.25, 7),
            vec![Event::Value(0.0)]
        );
        assert_eq!(glitch.value(), 0.0);
        let events = glitch.invoke_trigger(GlitchLength::Short, false, true, 8);
        assert_eq!(
            events,
            vec![Event::Force(true), Event::Value(PULSE_VALUE)]
        );
        for _ in 0..12 {
            assert!(glitch.advance(DELTA, 0.25, 8).is_empty());
        }
        assert_eq!(
            glitch.advance(DELTA, 0.25, 8),
            vec![Event::Value(0.0), Event::Force(false)]
        );
    }

    fn pattern_frame() -> Frame {
        let mut frame = Frame::default();
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                frame.pixels[y * WIDTH + x] = [
                    ((x * 7 + y * 3) % 256) as u8,
                    ((x * 13 + y * 5) % 256) as u8,
                    ((x * 11 + y * 17) % 256) as u8,
                    255,
                ];
            }
        }
        frame
    }

    fn reference_pass(src: &[[u8; 4]], value: f32, timer: f32, seed: f32) -> Vec<[u8; 4]> {
        let width = WIDTH as f32;
        let height = HEIGHT as f32;
        let inv_tau = 1.0 / TAU;
        let frac = |x: f32| x - x.floor();
        let mut out = vec![[0; 4]; WIDTH * HEIGHT];
        for y in 0..HEIGHT {
            let uv_y = (y as f32 + 0.5) / height;
            let angle = frac((uv_y * AMPLITUDE + timer) * inv_tau + 0.5) * TAU - PI;
            let g = angle.sin().max(MINIMUM).abs() * value;
            let count = (g * 16.0).floor().max(1.0);
            let hash = frac((seed * 12.9898 + count * 78.233) * inv_tau + 0.5);
            let rand = frac((hash * TAU - PI).sin() * 43758.546);
            let shift = (rand * 0.1 - 0.05) * g;
            let cell_x = (1.0 / count) * width;
            let cell_y = (1.0 / count) * height;
            let offset_x = count * (1.0 / width) * 0.5;
            let offset_y = count * (1.0 / height) * 0.5;
            for x in 0..WIDTH {
                let uv_x = (x as f32 + 0.5) / width;
                let displaced = (uv_x + shift).clamp(0.0, 1.0);
                let scaled_x = displaced * cell_x;
                let scaled_y = uv_y * cell_y;
                let floor_x = scaled_x - frac(scaled_x);
                let floor_y = scaled_y - frac(scaled_y);
                let sample_x = floor_x * (1.0 / cell_x) + offset_x;
                let sample_y = floor_y * (1.0 / cell_y) + offset_y;
                let tex_x = ((sample_x * width).floor() as i32).clamp(0, WIDTH as i32 - 1) as usize;
                let tex_y =
                    ((sample_y * height).floor() as i32).clamp(0, HEIGHT as i32 - 1) as usize;
                let sampled = src[tex_y * WIDTH + tex_x];
                let a = f32::from(sampled[3]) / 255.0;
                let channels = [rand, frac(rand + 0.34), frac(rand + 0.66)];
                let alpha = (a + 0.25 * g * a).clamp(0.0, 1.0);
                for channel in 0..3 {
                    let color = f32::from(sampled[channel]) / 255.0
                        + 0.25 * g * a * channels[channel];
                    out[y * WIDTH + x][channel] = to_byte(color.clamp(0.0, 1.0) * alpha);
                }
                out[y * WIDTH + x][3] = to_byte(alpha);
            }
        }
        out
    }

    #[test]
    fn the_glitch_shader_runs_the_original_two_passes() {
        let glitch = Glitch {
            value: PULSE_VALUE,
            timer: 1.0,
            seed: 0.25,
            ..Glitch::default()
        };
        let mut frame = pattern_frame();
        let original = frame.pixels.clone();
        glitch.apply(&mut frame);
        let once = reference_pass(&original, PULSE_VALUE, 2.0, 0.25);
        let twice = reference_pass(&once, PULSE_VALUE, 2.0, 0.25);
        assert_eq!(frame.pixels, twice);
        assert_ne!(frame.pixels, once);

        let mut plain = Frame::default();
        plain.pixels = original.clone();
        let zero = Glitch::default();
        zero.apply(&mut plain);
        assert_eq!(plain.pixels, original);

        let mut repeat = Frame::default();
        repeat.pixels = original;
        glitch.apply(&mut repeat);
        assert_eq!(repeat.pixels, frame.pixels);
    }
}
