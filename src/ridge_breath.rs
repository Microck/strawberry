//! Late tutorial, free steering and scoring for the Golden Ridge preview.

const GOAL: f32 = 30.0;
const LIMIT: f32 = 450.0;
const DWELL: f32 = 0.2;
const ENTRY_BAND: f32 = 300.0;

// Relative to the first moving update. The following update installs the
// wait, 300 updates decrement it, then a distinct update tests the feather.
const FIRST_ELIGIBLE: u16 = 1 + 300 + 1;
const READY: u8 = 44;
const FIRST_MOTION: u8 = 18;

#[derive(Clone, Copy, Debug)]
enum Stage {
    // The preview supplies the preceding confirmation at age zero.
    Prompt(u8),
    Confirmed(u8),
    Steering(u16),
    Scoring,
}

impl Stage {
    // Use the existing geometric guide for the two prompt fades. The
    // heights distinguish a cue, a free-steering guide and the true target.
    fn guide(self, band: f32) -> f32 {
        let closing = |age: u8| f32::from(16u8.saturating_sub(age)) / 14.0;
        match self {
            Self::Prompt(0..=2) => 80.0,
            Self::Prompt(age @ 3..=30) => 80.0 * closing(age),
            Self::Prompt(age) => band * f32::from(age - 30) / 14.0,
            Self::Confirmed(0..=2) => band,
            Self::Confirmed(age) => band * closing(age),
            Self::Steering(_) => ENTRY_BAND,
            Self::Scoring => band,
        }
    }
}

/// Drawing coordinates are relative to the center of the playfield, positive down.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BreathView {
    pub feather: f32,
    pub target_center: f32,
    /// During the lesson this is the cue or practice band.
    pub target_half_height: f32,
    /// A new Jump on the next update can accept the final prompt.
    pub ready_for_jump: bool,
    /// Only the moving target can award progress.
    pub scoring_enabled: bool,
    /// Fraction of the stabilization goal in [0, 1].
    pub progress: f32,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct BreathTrial {
    stage: Stage,
    feather: f32,
    speed: f32,
    effort: f32,
    band: f32,
    center: f32,
    phase: f32,
    inside: f32,
    score: f32,
}

fn approach(value: f32, target: f32, step: f32) -> f32 {
    if target > value {
        (value + step).min(target)
    } else {
        (value - step).max(target)
    }
}

impl BreathTrial {
    /// The existing Enter cue starts directly in the scored phase.
    pub(crate) fn new() -> Self {
        Self {
            stage: Stage::Scoring,
            feather: 0.0,
            speed: 0.0,
            effort: 1.0,
            band: 160.0,
            center: 0.0,
            phase: 0.0,
            inside: 0.0,
            score: 0.0,
        }
    }

    pub(crate) fn lesson() -> Self {
        Self {
            stage: Stage::Prompt(0),
            ..Self::new()
        }
    }

    pub(crate) fn view(self) -> BreathView {
        BreathView {
            feather: self.feather,
            target_center: self.center,
            target_half_height: self.stage.guide(self.band),
            ready_for_jump: matches!(self.stage, Stage::Prompt(READY)),
            scoring_enabled: matches!(self.stage, Stage::Scoring),
            progress: (self.score / GOAL).clamp(0.0, 1.0),
        }
    }

    pub(crate) fn complete(self) -> bool {
        self.score >= GOAL
    }

    /// Called on a fresh Jump before advancing the clock. A press on the
    /// first full update cannot dismiss the prompt.
    pub(crate) fn confirm(&mut self) -> bool {
        if matches!(self.stage, Stage::Prompt(READY)) {
            self.stage = Stage::Confirmed(0);
            true
        } else {
            false
        }
    }

    pub(crate) fn step(&mut self, held: bool, dt: f32) {
        if self.complete() {
            return;
        }

        match self.stage {
            Stage::Prompt(age) => {
                self.stage = Stage::Prompt((age + 1).min(READY));
                return;
            }
            Stage::Confirmed(age) if age + 1 < FIRST_MOTION => {
                self.stage = Stage::Confirmed(age + 1);
                return;
            }
            Stage::Confirmed(_) => self.stage = Stage::Steering(0),
            Stage::Steering(age) => self.stage = Stage::Steering((age + 1).min(FIRST_ELIGIBLE)),
            Stage::Scoring => {}
        }

        self.steer(held, dt);
        if let Stage::Steering(age) = self.stage {
            // Preserve continuous centering for the first scored update
            // (#808) without advancing the oscillator or earning points.
            // This is a preview model of the observed carry, not a claim
            // about the original's internal timer.
            self.inside = if self.feather.abs() <= self.band {
                (self.inside + dt).min(DWELL)
            } else {
                0.0
            };
            if age == FIRST_ELIGIBLE && self.feather.abs() <= ENTRY_BAND {
                self.stage = Stage::Scoring;
            }
            return;
        }
        self.score_step(dt);
    }

    fn steer(&mut self, held: bool, dt: f32) {
        let thrust: f32 = if held { -1.0 } else { 1.0 };
        let beyond = self.feather.abs() > LIMIT;
        // At the end of an outward coast, stopping takes priority over
        // a simultaneous reversal. A held reversal can act next update.
        if self.effort == 0.0 {
            self.speed = 0.0;
        } else if !beyond || self.feather * thrust < 0.0 {
            self.speed = (self.speed + thrust * 280.0 * dt).clamp(-200.0, 200.0);
        }
        let outward = beyond && self.feather * self.speed > 0.0;
        self.effort = approach(self.effort, if outward { 0.0 } else { 1.0 }, 4.0 * dt);
        self.feather += self.speed * self.effort * dt;
    }

    fn score_step(&mut self, dt: f32) {
        let fraction = self.score / GOAL;
        self.center = -300.0 * (1.0 - fraction * fraction * fraction) * self.phase.sin();
        self.phase += (std::f32::consts::TAU * 0.12) * dt;
        // The active oscillator repeats after four revolutions.
        let wrap = 4.0 * std::f32::consts::TAU;
        if self.phase >= wrap {
            self.phase -= wrap;
        }
        self.band = approach(self.band, 160.0 - 60.0 * fraction, 16.0 * dt);
        if (self.feather - self.center).abs() <= self.band {
            self.inside += dt;
            if self.inside >= DWELL {
                self.score += dt;
            }
        } else {
            if self.inside >= DWELL {
                self.score = (self.score - 0.5).max(0.0);
            }
            self.inside = 0.0;
            // Decay tests the previous score; the last tick can undershoot zero.
            if self.score > 0.0 {
                self.score -= 0.5 * dt;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::room_run::REFERENCE_DT as DT;

    fn ready() -> BreathTrial {
        let mut trial = BreathTrial::lesson();
        for age in 1..=44 {
            assert!(!trial.confirm(), "early press accepted at +{age}");
            trial.step(false, DT);
            let view = trial.view();
            assert_eq!(view.ready_for_jump, age == 44);
            assert!(!view.scoring_enabled);
            assert_eq!(view.feather, 0.0);
            match age {
                2 => assert_eq!(view.target_half_height, 80.0),
                3 => assert!(view.target_half_height < 80.0),
                16..=30 => assert_eq!(view.target_half_height, 0.0),
                31..=43 => assert!((0.0..160.0).contains(&view.target_half_height)),
                44 => assert_eq!(view.target_half_height, 160.0),
                _ => {}
            }
        }
        trial
    }

    fn start_motion(delay: usize, up: bool) -> BreathTrial {
        let mut trial = ready();
        for _ in 0..delay {
            trial.step(false, DT);
            assert!(trial.view().ready_for_jump);
        }
        assert!(trial.confirm());
        for age in 1..=17 {
            assert!(!trial.confirm());
            trial.step(!up, DT);
            let view = trial.view();
            assert_eq!(view.feather, 0.0);
            assert!(!view.ready_for_jump);
            match age {
                2 => assert_eq!(view.target_half_height, 160.0),
                3 => assert!(view.target_half_height < 160.0),
                16..=17 => assert_eq!(view.target_half_height, 0.0),
                _ => {}
            }
        }
        trial.step(up, DT);
        assert_eq!(trial.view().target_half_height, 300.0);
        assert!(!trial.view().scoring_enabled);
        trial
    }

    #[test]
    fn only_the_first_motion_sample_selects_the_initial_direction() {
        for delay in [0, 6, 18, 500] {
            let up = start_motion(delay, true);
            let down = start_motion(delay, false);
            assert!((up.feather + 0.07777808).abs() < 0.000001);
            assert_eq!(up.feather, -down.feather);
            assert_eq!(up.speed, -down.speed);
        }
    }

    #[test]
    fn centered_steering_opens_on_dispatch_then_scores_on_the_next_update() {
        let mut trial = start_motion(6, true);
        for age in 1..=302 {
            trial.step(age % 2 == 0, DT);
            let view = trial.view();
            assert_eq!(view.scoring_enabled, age == 302);
            assert_eq!(view.progress, 0.0);
            assert_eq!(trial.phase, 0.0);
            assert!(!trial.confirm());
        }
        assert!((trial.feather + 11.8222475).abs() < 0.0001);
        trial.step(false, DT);
        assert_eq!(trial.score, DT);
        assert!(trial.phase > 0.0);
    }

    #[test]
    fn an_outside_miss_waits_for_post_motion_reentry_then_stays_open() {
        for up in [true, false] {
            let mut trial = start_motion(0, up);
            for _ in 0..2500 {
                trial.step(up, DT);
                assert!(!trial.view().scoring_enabled);
                assert_eq!(trial.score, 0.0);
            }
            assert!(trial.feather.abs() > LIMIT);
            for _ in 0..150 {
                let before = trial.feather.abs();
                trial.step(!up, DT);
                if trial.view().scoring_enabled {
                    assert!(before > 300.0);
                    assert!(trial.feather.abs() <= 300.0);
                    break;
                }
            }
            assert!(trial.view().scoring_enabled);
            assert_eq!(trial.score, 0.0);
            for _ in 0..350 {
                trial.step(!up, DT);
                assert!(trial.view().scoring_enabled);
            }
            assert!(trial.feather.abs() > LIMIT);
            assert!(!trial.complete());
        }
    }

    #[test]
    fn a_single_reversal_on_the_stop_update_does_not_move_the_feather() {
        let mut trial = start_motion(0, false);
        for _ in 0..250 {
            if trial.effort == 0.0 {
                break;
            }
            trial.step(false, DT);
        }
        assert_eq!(trial.effort, 0.0);
        assert!(trial.speed > 0.0);
        let stopped = trial.feather;
        trial.step(true, DT);
        assert_eq!(trial.feather, stopped);
        assert_eq!(trial.speed, 0.0);
        assert!(trial.effort > 0.0);
        trial.step(true, DT);
        assert!(trial.feather < stopped);
    }

    #[test]
    fn the_preview_includes_both_entry_edges_but_rejects_the_next_float() {
        for sign in [-1.0, 1.0] {
            for offset in [300.0_f32, f32::from_bits(300.0_f32.to_bits() + 1)] {
                let mut trial = BreathTrial::lesson();
                trial.stage = Stage::Steering(301);
                trial.feather = offset * sign;
                trial.speed = -280.0 * DT;
                trial.step(false, DT);
                assert_eq!(trial.view().scoring_enabled, offset == 300.0);
                assert_eq!(trial.score, 0.0);
            }
        }
    }

    #[test]
    fn held_and_released_jump_move_in_opposite_directions_and_recover_at_the_edge() {
        let mut up = BreathTrial::new();
        let mut down = up;
        let mut coasted_to_a_stop = false;
        for _ in 0..250 {
            up.step(true, DT);
            down.step(false, DT);
            coasted_to_a_stop |= up.effort == 0.0 && down.effort == 0.0;
        }
        assert!(up.feather < -LIMIT && down.feather > LIMIT);
        assert_eq!(up.speed, 0.0);
        assert_eq!(down.speed, 0.0);
        assert!(coasted_to_a_stop);

        for _ in 0..60 {
            up.step(false, DT);
            down.step(true, DT);
        }
        assert!(up.feather > -LIMIT && down.feather < LIMIT);
        assert_eq!(up.effort, 1.0);
        assert_eq!(down.effort, 1.0);
    }

    #[test]
    fn dwelling_earns_progress_and_leaving_applies_the_penalty_and_decay() {
        let mut trial = BreathTrial::new();
        for update in 0..11 {
            trial.step(update % 2 == 0, DT);
            assert_eq!(trial.score, 0.0);
        }
        trial.step(false, DT);
        assert_eq!(trial.score, DT);
        trial.score = 1.0;
        trial.feather = 490.0;
        trial.step(false, DT);
        assert_eq!(trial.inside, 0.0);
        assert_eq!(trial.score, 0.5 - 0.5 * DT);
        trial.score = 0.001;
        trial.step(false, DT);
        assert!(trial.score < 0.0);
        assert_eq!(trial.view().progress, 0.0);
    }

    #[test]
    fn visible_feedback_is_enough_to_finish_without_a_skip() {
        let mut trial = BreathTrial::new();
        for _ in 0..6_000 {
            let view = trial.view();
            trial.step(view.feather + trial.speed * 0.22 > view.target_center, DT);
            if trial.complete() {
                let won = trial.view();
                assert_eq!(won.progress, 1.0);
                assert!(won.target_half_height < 102.0);
                trial.step(false, DT);
                assert_eq!(trial.view(), won);
                return;
            }
        }
        panic!("no completion after 100 seconds");
    }
}
