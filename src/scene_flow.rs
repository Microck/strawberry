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

/// The chapter panel's routine ends in the update after its wipe has covered the screen.
const FROM_PANEL: Way = &[
    (Scene::Leaving, &[]),
    (Scene::EnterLevel, &[]),
    (Scene::LoadLevel, &[]),
];

/// The words before a chapter are a scene of their own, which the map goes to directly.
const TO_WORDS: Way = &[(Scene::Leaving, &[0.0])];

/// A B side entered at its first room shows its title page, which fades in and out.
const FROM_PANEL_TO_TITLE_PAGE: Way = &[
    (Scene::Leaving, &[]),
    (
        Scene::EnterLevel,
        &[0.0, 0.2, 0.2, 1.8, 0.0, 0.25, 0.0, 0.2, 0.2, 1.0, 0.0, 0.25],
    ),
    (Scene::LoadLevel, &[]),
];

/// After the wipe the exit asks for a save. The sign for that stays a quarter of a second and takes
/// half a second to go, and the exit looks for it before it moves.
const OUT_OF_LEVEL: Way = &[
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
            start if start.has_words() => TO_WORDS,
            Start::Chapter {
                area,
                checkpoint: None,
            } if area.mode == AreaMode::BSide => FROM_PANEL_TO_TITLE_PAGE,
            Start::Chapter { .. } => FROM_PANEL,
        })
    }

    /// The Summit picture goes straight to the loader. The Epilogue first
    /// spends one update in the entry scene.
    pub fn credits() -> Self {
        Self::along(&[(Scene::LoadLevel, &[])])
    }

    pub fn epilogue() -> Self {
        Self::along(&[(Scene::EnterLevel, &[]), (Scene::LoadLevel, &[])])
    }

    /// From the words before a chapter, which have nothing to save.
    pub fn out_of_words() -> Self {
        Self::along(&[(Scene::LoadMap, &[])])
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
            3
        );
        assert_eq!(
            passage(Passage::into_level(&chapter(AreaMode::BSide, None))),
            261
        );
        assert_eq!(
            passage(Passage::into_level(&chapter(
                AreaMode::BSide,
                Some("a-00".into())
            ))),
            3
        );
        let prologue = Start::Chapter {
            area: AreaKey::new(0, AreaMode::Normal),
            checkpoint: None,
        };
        assert_eq!(passage(Passage::into_level(&prologue)), 2);
        assert_eq!(passage(Passage::out_of_level()), 52);
        assert_eq!(passage(Passage::out_of_words()), 1);
        assert_eq!(passage(Passage::credits()), 1);
        assert_eq!(passage(Passage::epilogue()), 2);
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
