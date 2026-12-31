//! Live counters use the save's clocks and total. Only their animation runs here.
use super::*;
use crate::save::format_chapter_time;

const INCREMENT: &str = "event:/ui/game/increment_strawberry";

#[derive(Clone, Default)]
struct Berries {
    amount: i32,
    slide: f32,
    delay: f32,
    hold: f32,
    y: f32,
}

impl Berries {
    fn new(amount: i32) -> Self {
        Self {
            amount,
            y: 96.0,
            ..Self::default()
        }
    }

    fn update(&mut self, total: i32, paused: bool, below: f32) -> Option<&'static str> {
        if total > self.amount && self.delay <= 0.0 {
            self.delay = 0.4;
        }
        let visible = paused || self.delay > 0.0 || self.hold > 0.0;
        approach(
            &mut self.slide,
            flag(visible),
            DELTA * if visible { 1.2 } else { 2.0 },
        );
        if self.slide > 0.0 {
            approach(&mut self.y, 96.0 + below, DELTA * 800.0);
        }
        self.hold = (self.hold - DELTA).max(0.0);
        if self.slide == 1.0 && self.delay > 0.0 {
            self.delay -= DELTA;
            if self.delay <= 0.0 {
                self.amount += 1;
                self.hold = 2.0;
                if self.amount < total {
                    self.delay = 0.3;
                }
                return Some(INCREMENT);
            }
        }
        None
    }

    fn draw(&self, image: &mut Image, art: &MenuArt, bg: &Picture) {
        let x = (32.0 - (32.0 + bg.size.x) * (1.0 - self.slide).powi(3)).round();
        let at = vec2(x, self.y.round());
        stamp(
            image,
            &Stamp {
                justify: vec2(0.0, 0.5),
                ..Stamp::new(bg, at + vec2(-96.0, 12.0))
            },
        );
        stamp(
            image,
            &Stamp::new(
                art.picture("gui:collectables/strawberry"),
                at + vec2(30.0, 0.0),
            ),
        );
        let cross = art.picture("gui:x");
        let age = 2.0 - self.hold;
        let color =
            if age < 0.5 && (age % 0.1) < 0.05 && !art.console.settings.borrow().disable_flashes {
                hex(0xff5e76)
            } else {
                WHITE
            };
        stamp(
            image,
            &Stamp {
                color,
                ..Stamp::new(cross, at + vec2(62.0 + cross.size.x * 0.5, 2.0))
            },
        );
        let bounce = (age * std::f32::consts::TAU * 3.0).sin() * (1.0 - 2.0 * age).max(0.0);
        art.draw_text(
            image,
            &self.amount.to_string(),
            at + vec2(64.0 + cross.size.x, bounce * 18.0),
            Ink::outlined(color).justify(0.0, 0.5),
        );
    }
}

fn clock_height(mode: SpeedrunClock, hidden: bool, finished: f32) -> f32 {
    if hidden {
        return 0.0;
    }
    match mode {
        SpeedrunClock::Chapter if finished < 3.0 => 58.0,
        SpeedrunClock::File => 78.0,
        _ => 0.0,
    }
}

fn file_times(file: i64, chapter: i64) -> (String, String) {
    let mut total = format_file_time(file);
    if total.matches(':').count() == 1 {
        total.insert_str(0, "0:");
    }
    let mut part = format_file_time(chapter);
    part.truncate(part.len() - 4);
    (total, part)
}

#[derive(Clone)]
pub(crate) struct LiveHud {
    digits: Rc<MenuArt>,
    berries: Berries,
    slide: f32,
    finished: f32,
    pub(crate) timer_hidden: bool,
}

impl LiveHud {
    pub(crate) fn new(
        art: &Rc<MenuArt>,
        content: &Content,
        save: &SaveData,
    ) -> Result<Self, String> {
        Ok(Self {
            digits: art.english_art(content)?,
            berries: Berries::new(save.total_strawberries),
            slide: 0.0,
            finished: 0.0,
            timer_hidden: false,
        })
    }

    pub(crate) fn update(
        &mut self,
        save: &SaveData,
        completed: bool,
        pause: Option<&PauseMenu>,
    ) -> Option<&'static str> {
        self.finished = if completed {
            self.finished + DELTA
        } else {
            0.0
        };
        let mode = self.digits.console.settings.borrow().speedrun_clock;
        let hidden = self.timer_hidden || save.session().area.id == 8;
        let height = clock_height(mode, hidden, self.finished);
        approach(&mut self.slide, flag(height > 0.0), 4.0 * DELTA);
        // Interludes without any collected berries have no tally to show.
        let has_counter =
            !CHAPTERS[save.session().area.id].interlude || save.total_strawberries > 0;
        let paused = has_counter
            && pause.is_some_and(|menu| matches!(menu.page, Page::Main) && menu.leaving.is_none());
        self.berries.update(save.total_strawberries, paused, height)
    }

    pub(crate) fn draw(&self, frame: &mut Frame, art: &MenuArt, save: &SaveData) {
        let mode = art.console.settings.borrow().speedrun_clock;
        let show_time = self.slide > 0.0 && mode != SpeedrunClock::Off;
        if !show_time && self.berries.slide == 0.0 {
            return;
        }
        let image = frame.hud();
        let bg = art.picture("gui:strawberrycountbg");
        if show_time {
            self.draw_clock(image, bg, mode, save);
        }
        if self.berries.slide > 0.0 {
            self.berries.draw(image, art, bg);
        }
    }

    fn draw_clock(&self, image: &mut Image, bg: &Picture, mode: SpeedrunClock, save: &SaveData) {
        let session = save.session();
        let white = [WHITE, Color::LIGHT_GRAY];
        let colors = if !session.started_from_beginning {
            [hex(0x918988), hex(0x7a6f6d)]
        } else if session.beat_best_time {
            [hex(0xfad768), hex(0xcfa727)]
        } else if self.finished > 0.0 {
            [hex(0x6ded87), hex(0x43d14c)]
        } else {
            white
        };
        let x = -300.0 * (1.0 - self.slide).powi(3);
        let wiggle = (self.finished * std::f32::consts::TAU * 4.0).sin()
            * (1.0 - 2.0 * self.finished).max(0.0);
        let scale = 1.0 + 0.15 * wiggle;
        let backing = |at, scale| Stamp {
            justify: Vec2::ZERO,
            scale: vec2(scale, scale),
            ..Stamp::new(bg, at)
        };
        let at = vec2(x + 32.0, 104.0);
        match mode {
            SpeedrunClock::Off => {}
            SpeedrunClock::Chapter => {
                stamp(image, &backing(vec2(x, 60.0), 1.0));
                ending::clock_digits(
                    image,
                    &self.digits,
                    at,
                    &format_chapter_time(session.time),
                    scale,
                    colors,
                    1.0,
                );
            }
            SpeedrunClock::File => {
                let (total, part) = file_times(save.time, session.time);
                let width = match total.find(':') {
                    Some(1) => 64.0,
                    Some(2) => 96.0,
                    _ => 128.0,
                };
                let edge = (x + width + 2.0) as usize;
                for row in image
                    .rgba
                    .chunks_exact_mut(image.width as usize * 4)
                    .skip(60)
                    .take(38)
                {
                    for pixel in row[..edge * 4].chunks_exact_mut(4) {
                        pixel.copy_from_slice(&[0, 0, 0, 255]);
                    }
                }
                stamp(image, &backing(vec2(x + width, 60.0), 1.0));
                ending::clock_digits(image, &self.digits, at, &total, 1.0, white, 1.0);
                stamp(image, &backing(vec2(x, 98.0), 0.6));
                ending::clock_digits(
                    image,
                    &self.digits,
                    vec2(x + 32.0, 126.4),
                    &part,
                    0.6 * scale,
                    colors,
                    0.6,
                );
            }
        }
    }
}

/// The sign that shows while the game writes a save: a mountain that draws
/// itself, stays for a moment and falls apart. It keeps to real time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SaveSign {
    /// Ticks since it first showed, and below zero those until then.
    age: i32,
}

impl SaveSign {
    /// The files are written long before a quarter of a second is over.
    const GOES: i32 = pause(0.25) as i32;
    const GONE: i32 = Self::GOES + pause(0.5) as i32;
    /// The last picture of the whole mountain.
    const WHOLE: usize = 11;

    /// Shows with the update after `wait` others.
    pub(crate) fn after(wait: u32) -> Self {
        Self {
            age: -1 - wait as i32,
        }
    }

    /// Moves a sign on by a tick, and takes it away at its end.
    pub(crate) fn step(sign: &mut Option<Self>) {
        if let Some(shown) = sign {
            shown.age += 1;
            if shown.age >= Self::GONE {
                *sign = None;
            }
        }
    }

    /// Which of its pictures shows, if one does yet.
    fn picture(&self) -> Option<usize> {
        let after = |ticks: i32, delay: f32| (ticks as f32 * DELTA / delay) as usize;
        match self.age {
            ..0 => None,
            age if age < Self::GOES => Some(after(age, 0.04).min(Self::WHOLE)),
            age => Some((Self::WHOLE + after(age - Self::GOES, 0.08)).min(20)),
        }
    }

    pub(crate) fn draw(&self, image: &mut Image, art: &MenuArt) {
        if let Some(index) = self.picture() {
            let picture = art.picture(&format!("gui:save/saveicon{index:05}"));
            stamp(image, &Stamp::new(picture, vec2(1760.0, 920.0)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The ticks on which the original's sign changes its picture.
    #[test]
    fn the_save_sign_draws_itself_and_falls_apart() {
        let mut sign = Some(SaveSign::after(1));
        let mut changes = Vec::new();
        let mut last = None;
        for tick in 0..100 {
            SaveSign::step(&mut sign);
            let picture = sign.and_then(|sign| sign.picture());
            if picture != last {
                changes.push((tick, picture));
                last = picture;
            }
        }
        let expected = [
            (1, 0), (4, 1), (6, 2), (9, 3), (11, 4), (13, 5), (16, 6),
            (17, 11), (22, 12), (27, 13), (32, 14), (37, 15), (41, 16), (46, 17),
        ];
        let mut expected: Vec<_> = expected.map(|(tick, at)| (tick, Some(at))).to_vec();
        expected.push((48, None));
        assert_eq!(changes, expected);
        assert_eq!(sign, None);
    }

    #[test]
    fn live_clock_visibility_and_file_precision() {
        use SpeedrunClock::*;
        assert_eq!(clock_height(Off, false, 0.0), 0.0);
        assert_eq!(clock_height(Chapter, false, 0.0), 58.0);
        assert_eq!(clock_height(Chapter, false, 3.0), 0.0);
        assert_eq!(clock_height(File, false, 4.0), 78.0);
        assert_eq!(clock_height(File, true, 0.0), 0.0);
        assert_eq!(
            file_times(612_340_000, 610_000_000),
            ("0:01:01.234".into(), "01:01".into())
        );
        assert_eq!(
            file_times(36_000_000_000, 36_000_000_000),
            ("1:00:00.000".into(), "1:00:00".into())
        );
    }

    #[test]
    fn berry_counter_counts_only_new_berries_and_holds_after_a_combo() {
        let mut berries = Berries::new(7);
        assert_eq!(berries.update(7, false, 0.0), None);
        assert_eq!(berries.slide, 0.0);
        let mut cues = Vec::new();
        for tick in 0..100 {
            if let Some(event) = berries.update(9, false, 58.0) {
                assert_eq!(event, INCREMENT);
                assert_eq!(berries.slide, 1.0);
                cues.push(tick);
            }
        }
        assert_eq!(cues.len(), 2);
        assert_eq!(cues[1] - cues[0], 18);
        assert_eq!((berries.amount, berries.y), (9, 154.0));
        for _ in 0..160 {
            berries.update(9, false, 0.0);
        }
        assert_eq!(berries.slide, 0.0);
        for _ in 0..60 {
            berries.update(9, true, 78.0);
        }
        assert_eq!((berries.slide, berries.y), (1.0, 174.0));
    }
}
