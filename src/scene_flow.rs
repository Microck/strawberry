//! The scenes the original runs between its menus and a level, and the chapter panel's
//! count-up after a level is left.
//!
//! The original changes scenes at the end of an update, and the new scene first runs on
//! the update after. Some scenes only load or save, yet they still take updates of their
//! own. The waits below are the ones in the original's routines, in seconds, so how many
//! updates they take follows from the length of one.

use crate::menu::Start;
use crate::save::{AreaMode, AreaModeStats, CHAPTERS, SaveData};

/// The scene on screen while a passage lasts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scene {
    /// The one being left, until its wipe or routine hands over.
    Leaving,
    /// Shows a B side's title page, or nothing at all.
    EnterLevel,
    LoadLevel,
    /// Saves, and stays until the sign for it has gone.
    ExitLevel,
    LoadMap,
}

/// Every scene on the way with the waits of its routine. A wait also takes the update that
/// asks for it, and the update that finds none left changes the scene. So a zero is an
/// update that only moves the routine on, as when another routine starts or ends in it.
type Way = &'static [(Scene, &'static [f32])];

/// A save slot's wipe takes one update to see that it is done and one to act.
const FROM_SAVE_SLOT: Way = &[
    (Scene::Leaving, &[0.0]),
    (Scene::EnterLevel, &[]),
    (Scene::LoadLevel, &[]),
];

/// The chapter panel's routine takes one update to start and one after each of its waits.
const FROM_PANEL: Way = &[
    (Scene::Leaving, &[0.0, 0.0]),
    (Scene::EnterLevel, &[]),
    (Scene::LoadLevel, &[]),
];

/// A B side entered at its first room shows its title page, which fades in and out.
const FROM_PANEL_TO_TITLE_PAGE: Way = &[
    (Scene::Leaving, &[0.0, 0.0]),
    (
        Scene::EnterLevel,
        &[0.0, 0.2, 0.2, 1.8, 0.0, 0.25, 0.0, 0.2, 0.2, 1.0, 0.0, 0.25],
    ),
    (Scene::LoadLevel, &[]),
];

/// A paused level moves its wipe in the update that makes it, so only the last is left.
/// The exit then asks for a save. The sign for that stays a quarter of a second and takes
/// half a second to go, and the exit looks for it before it moves.
const OUT_OF_LEVEL: Way = &[
    (Scene::Leaving, &[]),
    (Scene::ExitLevel, &[0.0, 0.25, 0.5, 0.0, 0.0]),
    (Scene::LoadMap, &[]),
];

/// The way from one scene to the next. It starts on the update after the screen is covered.
#[derive(Clone, Copy, Debug)]
pub struct Passage {
    way: Way,
    scene: usize,
    step: usize,
    wait: f32,
}

impl Passage {
    /// From the menu page that asked for a level.
    pub fn into_level(start: &Start) -> Self {
        Self::along(match start {
            Start::Resume => FROM_SAVE_SLOT,
            Start::Chapter {
                area,
                checkpoint: None,
            } if area.mode == AreaMode::BSide => FROM_PANEL_TO_TITLE_PAGE,
            Start::Chapter { .. } => FROM_PANEL,
        })
    }

    /// From the pause menu to the map or the title screen.
    pub fn out_of_level() -> Self {
        Self::along(OUT_OF_LEVEL)
    }

    fn along(way: Way) -> Self {
        Self {
            way,
            scene: 0,
            step: 0,
            wait: 0.0,
        }
    }

    /// The scene that the next update belongs to.
    pub fn scene(&self) -> Scene {
        self.way[self.scene].0
    }

    /// One update. True once the scene at the end of the way is in place.
    pub fn update(&mut self, delta: f32) -> bool {
        if holds(&mut self.wait, delta) {
            return false;
        }
        if let Some(&wait) = self.way[self.scene].1.get(self.step) {
            self.wait = wait;
            self.step += 1;
            return false;
        }
        self.scene += 1;
        self.step = 0;
        self.scene == self.way.len()
    }
}

#[derive(Clone, Copy, Debug)]
enum Step {
    Wait(f32),
    /// The light closes in on the new B side, or opens again, in half a second.
    Light,
    /// The B side's icon turns over in half a second. It moves before it looks how far it is.
    Icon,
}

/// The chapter panel's count-up after a level is left. The panel adds what the session
/// brought one by one, and takes no key until it is done.
#[derive(Clone, Debug)]
pub struct CountUp {
    steps: Vec<Step>,
    at: usize,
    /// The first step that Enter or Start skips.
    display: usize,
    wait: f32,
    ease: f32,
}

impl CountUp {
    /// For the session just left. None for an interlude, whose panel has no totals.
    pub fn after(save: &SaveData) -> Option<Self> {
        let session = save.current_session.as_ref()?;
        let area = session.area;
        if CHAPTERS[area.id].interlude {
            return None;
        }
        let before = session.old_stats.as_ref()?;
        let now = save.areas.iter().find(|stats| stats.id == area.id)?;
        let mode = area.mode as usize;
        let new_b_side = area.mode == AreaMode::Normal && now.cassette && !before.cassette;
        Some(Self::new(
            &before.modes[mode],
            &now.modes[mode],
            area.mode == AreaMode::Normal,
            new_b_side,
        ))
    }

    fn new(before: &AreaModeStats, now: &AreaModeStats, a_side: bool, new_b_side: bool) -> Self {
        let mut display = Vec::new();
        if now.heart_gem && !before.heart_gem {
            display.push(Step::Wait(1.8));
        }
        let mut strawberries = now.total_strawberries - before.total_strawberries;
        if strawberries > 0 {
            while strawberries > 0 {
                let (wait, add) = match strawberries {
                    ..3 => (0.3, 1),
                    3..8 => (0.2, 1),
                    _ => (0.1, 2),
                };
                display.push(Step::Wait(wait));
                strawberries -= add;
            }
            display.push(Step::Wait(0.5));
            // The stamp for a finished chapter only comes with new strawberries.
            if a_side && now.completed && !before.completed {
                display.extend([Step::Wait(0.25), Step::Wait(0.6)]);
            }
        }
        // An A side only counts deaths once it has been finished.
        let mut deaths = if a_side && !now.completed {
            0
        } else {
            now.deaths - before.deaths
        };
        if deaths > 0 {
            while deaths > 0 {
                let (wait, add) = match deaths {
                    ..3 => (0.3, 1),
                    3..8 => (0.2, 2),
                    8..30 => (0.1, 5),
                    30..100 => (0.1, 10),
                    100..1000 => (0.1, 25),
                    _ => (0.1, 100),
                };
                display.push(Step::Wait(wait));
                deaths -= add;
            }
            display.push(Step::Wait(0.8));
        }
        if new_b_side {
            display.extend([
                Step::Wait(0.5),
                Step::Light,
                Step::Wait(0.3),
                Step::Icon,
                Step::Wait(1.5),
                Step::Light,
            ]);
        }

        // The display is a routine of its own. One update starts it, one ends it, and one more
        // passes before the panel sees that. The panel waits first if there is anything new.
        let mut steps = if display.is_empty() {
            vec![]
        } else {
            vec![Step::Wait(0.8)]
        };
        steps.push(Step::Wait(0.0));
        let first = steps.len();
        steps.append(&mut display);
        steps.extend([Step::Wait(0.0); 2]);
        Self {
            steps,
            at: 0,
            display: first,
            wait: 0.0,
            ease: 0.0,
        }
    }

    /// One update of the panel. `skip`: Enter or Start was pressed in it. True in the
    /// update that hands the keys back, which already reads them.
    pub fn update(&mut self, delta: f32, skip: bool) -> bool {
        if skip && (self.display..self.steps.len()).contains(&self.at) {
            self.at = self.steps.len();
            self.wait = 0.0;
            return false;
        }
        if holds(&mut self.wait, delta) {
            return false;
        }
        while let Some(&step) = self.steps.get(self.at) {
            let over = match step {
                Step::Wait(wait) => {
                    self.wait = wait;
                    self.at += 1;
                    return false;
                }
                Step::Light => {
                    let over = self.ease >= 1.0;
                    self.ease += delta * 2.0;
                    over
                }
                Step::Icon => {
                    self.ease += delta * 2.0;
                    self.ease >= 1.0
                }
            };
            if !over {
                return false;
            }
            self.at += 1;
            self.ease = 0.0;
        }
        true
    }

    /// Whether every logical step is consumed, before the focus-handoff update.
    #[cfg(test)]
    pub(crate) fn is_at_end(&self) -> bool {
        self.at == self.steps.len()
    }
}

/// Whether a wait still holds its routine back in this update.
fn holds(wait: &mut f32, delta: f32) -> bool {
    let holds = *wait > 0.0;
    if holds {
        *wait -= delta;
    }
    holds
}

/// The expected lengths come from running the original's own text at the same step.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::save::AreaKey;

    const DELTA: f32 = 0.0166667;

    fn passage(mut passage: Passage) -> usize {
        (1..).find(|_| passage.update(DELTA)).unwrap()
    }

    fn count_up(mut count_up: CountUp, skip: usize) -> usize {
        (1..)
            .find(|&update| count_up.update(DELTA, update == skip))
            .unwrap()
    }

    #[test]
    fn passages_last_as_long_as_the_originals() {
        let chapter = |mode, checkpoint| Start::Chapter {
            area: AreaKey { id: 7, mode },
            checkpoint,
        };
        assert_eq!(passage(Passage::into_level(&Start::Resume)), 4);
        assert_eq!(
            passage(Passage::into_level(&chapter(AreaMode::Normal, None))),
            5
        );
        assert_eq!(
            passage(Passage::into_level(&chapter(AreaMode::BSide, None))),
            263
        );
        assert_eq!(
            passage(Passage::into_level(&chapter(
                AreaMode::BSide,
                Some("a-00".into())
            ))),
            5
        );
        assert_eq!(passage(Passage::out_of_level()), 53);
    }

    #[test]
    fn count_ups_last_as_long_as_the_originals() {
        let stats = |total_strawberries, deaths, completed| AreaModeStats {
            total_strawberries,
            deaths,
            completed,
            ..Default::default()
        };
        let nothing = stats(0, 0, false);
        assert_eq!(
            count_up(CountUp::new(&nothing, &nothing, true, false), 0),
            4
        );
        assert_eq!(
            count_up(CountUp::new(&nothing, &stats(2, 0, false), true, false), 0),
            122
        );
        assert_eq!(
            count_up(CountUp::new(&nothing, &stats(0, 4, false), true, false), 0),
            4
        );
        assert_eq!(
            count_up(CountUp::new(&nothing, &stats(0, 4, false), false, false), 0),
            153
        );
        assert_eq!(
            count_up(
                CountUp::new(&stats(0, 4, true), &stats(0, 44, true), true, true),
                0
            ),
            412
        );
        assert_eq!(
            count_up(
                CountUp::new(&stats(0, 0, true), &stats(0, 100, true), true, false),
                135
            ),
            136
        );
    }
}

/// Scene openings are visual only. In particular, cancelling one never clears
/// the death/reload countdown, which also owns the replacement player.
#[derive(Default)]
pub(crate) struct OpeningWipe {
    elapsed: f32,
    effect: Option<OpeningEffect>,
}

enum OpeningEffect {
    Temple(crate::maps::Point),
    Farewell(Box<[Star; 64]>),
}

struct Star {
    x: f32,
    y: f32,
    scale: f32,
    phase: f32,
    rotation: f32,
}

impl OpeningWipe {
    pub(crate) fn focus(&mut self, at: crate::maps::Point) {
        self.elapsed = 0.0;
        self.effect = Some(OpeningEffect::Temple(at));
    }

    pub(crate) fn cancel(&mut self) {
        self.effect = None;
    }

    pub(crate) fn farewell(&mut self) {
        // Drawing and skipping this effect must consume no gameplay samples.
        let mut random = crate::runtime::Random::new(10);
        let stars = std::array::from_fn(|i| {
            let scale = (i as f32 / 64.0).powi(5);
            let x = random.below(2920) as f32;
            let sign = if random.below(2) == 0 { -1.0 } else { 1.0 };
            Star {
                x,
                y: 1080.0 * (0.5 + sign * (1.0 - scale) * random.range_f32(0.25, 0.5)),
                scale,
                phase: random.next_angle(),
                rotation: random.next_angle(),
            }
        });
        self.elapsed = 0.0;
        self.effect = Some(OpeningEffect::Farewell(Box::new(stars)));
    }

    pub(crate) fn update(&mut self) {
        let duration = match &self.effect {
            None => return,
            Some(OpeningEffect::Temple(_)) => 1.8,
            Some(OpeningEffect::Farewell(_)) => 0.5,
        };
        self.elapsed += crate::runtime::DELTA;
        if self.elapsed >= duration {
            self.cancel();
        }
    }

    fn spotlight(&self, mirror: bool) -> Option<crate::old_site::Spotlight> {
        let OpeningEffect::Temple(at) = self.effect.as_ref()? else {
            return None;
        };
        let open = self.elapsed / 1.8;
        let radius = if open < 0.2 {
            288.0 * crate::runtime::ease::cube_in_out(open / 0.2)
        } else {
            288.0 + 1632.0 * ((open - 0.8) / 0.2).max(0.0)
        };
        let x = if mirror { 320.0 - at.x } else { at.x };
        Some(crate::old_site::Spotlight {
            focus: crate::maps::Point {
                x: x * 6.0,
                y: at.y * 6.0,
            },
            radius,
        })
    }

    pub(crate) fn draw(
        &self,
        frame: &mut crate::runtime::Frame,
        mirror: bool,
        spotlight: fn(&mut crate::runtime::Frame, crate::old_site::Spotlight),
    ) {
        if let Some(light) = self.spotlight(mirror) {
            spotlight(frame, light);
        } else if let Some(OpeningEffect::Farewell(stars)) = &self.effect {
            let progress = self.elapsed / 0.5;
            let band = ((progress - 0.8) * 5.0 * 541.0).max(0.0);
            let image = frame.hud();
            let width = image.width as usize;
            let mut visible = vec![false; width * image.height as usize];
            if progress > 0.01 {
                for star in stars.iter() {
                    star.reveal(&mut visible, width, self.elapsed, progress);
                }
            }
            for (y, row) in image.rgba.chunks_exact_mut(width * 4).enumerate() {
                if (y as f32 + 0.5 - 540.0).abs() <= band {
                    continue;
                }
                for (pixel, &open) in row.chunks_exact_mut(4).zip(&visible[y * width..]) {
                    if !open {
                        pixel.copy_from_slice(&[0, 0, 0, 255]);
                    }
                }
            }
        }
    }
}

impl Star {
    /// Fill the five points and their centre by intersecting the ten edges
    /// with each scanline. A union mask preserves any HUD inside the stars.
    fn reveal(&self, mask: &mut [bool], width: usize, seconds: f32, progress: f32) {
        let drift = (1.0 - self.scale) * seconds;
        let x = -500.0 + (self.x + (seconds + drift) * 48.0) % 2920.0;
        let y = self.y + (self.phase + drift * 8.0).sin() * self.scale * 54.0;
        let size = (0.1 + 0.9 * self.scale) * 864.0 * progress.powi(3);
        let vertices: [(f32, f32); 10] = std::array::from_fn(|i| {
            let angle = self.rotation + drift + i as f32 * std::f32::consts::PI / 5.0;
            let radius = size * if i % 2 == 0 { 1.0 } else { 1.809017 };
            (x + radius * angle.cos(), y + radius * angle.sin())
        });
        let bottom = ((y + size * 1.81).ceil() as usize).min(mask.len() / width);
        for row in (y - size * 1.81) as usize..bottom {
            let scan = row as f32 + 0.5;
            let mut crossings = [0usize; 10];
            let mut count = 0;
            let mut prev = vertices[9];
            for v in vertices {
                if (prev.1 > scan) != (v.1 > scan) {
                    let u = (scan - prev.1) / (v.1 - prev.1);
                    crossings[count] = ((prev.0 + (v.0 - prev.0) * u).round() as usize).min(width);
                    count += 1;
                }
                prev = v;
            }
            crossings[..count].sort_unstable();
            for pair in crossings[..count].chunks_exact(2) {
                mask[row * width + pair[0]..row * width + pair[1]].fill(true);
            }
        }
    }
}

#[cfg(test)]
mod opening_tests {
    use super::*;
    #[test]
    fn temple_focus_tracks_mirror_and_farewell_replaces_or_cancels_the_wipe() {
        let mut wipe = OpeningWipe::default();
        wipe.focus(crate::maps::Point { x: 120.0, y: 64.0 });
        for _ in 0..45 {
            wipe.update();
        }
        let light = wipe.spotlight(false).unwrap();
        assert_eq!(
            (light.focus.x, light.focus.y, light.radius),
            (720.0, 384.0, 288.0)
        );
        assert_eq!(wipe.spotlight(true).unwrap().focus.x, 1200.0);
        wipe.farewell();
        assert!(wipe.spotlight(false).is_none());
        let mut frame = crate::runtime::Frame::default();
        wipe.draw(&mut frame, false, |_, _| unreachable!());
        assert_eq!(&frame.hud().rgba[..4], &[0, 0, 0, 255]);
        wipe.cancel();
        assert!(wipe.effect.is_none());
        wipe.farewell();
        for _ in 0..30 {
            wipe.update();
        }
        assert!(wipe.effect.is_none());
    }
}
