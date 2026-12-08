//! Playable active phase of the Golden Ridge breathing trial.

const GOAL: f32 = 30.0;
const LIMIT: f32 = 450.0;
const DWELL: f32 = 0.2;

/// Drawing coordinates are relative to the center of the playfield, positive down.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BreathView {
    pub feather: f32,
    pub target_center: f32,
    pub target_half_height: f32,
    /// Fraction of the stabilization goal in [0, 1].
    pub progress: f32,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct BreathTrial {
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
    /// The preview starts directly in the active phase, without the tutorial.
    pub(crate) fn new() -> Self {
        Self {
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

    pub(crate) fn view(self) -> BreathView {
        BreathView {
            feather: self.feather,
            target_center: self.center,
            target_half_height: self.band,
            progress: (self.score / GOAL).clamp(0.0, 1.0),
        }
    }

    pub(crate) fn complete(self) -> bool {
        self.score >= GOAL
    }

    pub(crate) fn step(&mut self, held: bool, dt: f32) {
        if self.complete() {
            return;
        }

        let thrust: f32 = if held { -1.0 } else { 1.0 };
        let beyond = self.feather.abs() > LIMIT;
        if self.effort == 0.0 {
            self.speed = 0.0;
        }
        if !beyond || self.feather * thrust < 0.0 {
            self.speed = (self.speed + thrust * 280.0 * dt).clamp(-200.0, 200.0);
        }
        let outward = beyond && self.feather * self.speed > 0.0;
        self.effort = approach(self.effort, if outward { 0.0 } else { 1.0 }, 4.0 * dt);
        self.feather += self.speed * self.effort * dt;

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
