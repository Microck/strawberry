//! Chapter-local timing for the first Core A-side Crystal Heart gate.
//!
//! The caller owns presentation timing, verified inventory and slab collision.
//! This controller starts at the first *eligible* gate update, not room entry.

const REQUIRED: u8 = 4;
const DT: f32 = 0.016_666_7;
const RANGE: f32 = 80.0;
const TRAVEL: f32 = 24.0;
const FIRST_MOTION_AFTER_OPEN: u16 = 38;

/// Snapshot of registered collectible hearts from the active slot.
/// Validation checks the range only: the provider must establish authority.
/// In particular, chapter-clear counts are not an inventory.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VerifiedHeartCount(u8);

impl VerifiedHeartCount {
    pub fn from_active_inventory(read_registered: impl FnOnce() -> Option<i32>) -> Option<Self> {
        u8::try_from(read_registered()?).ok().map(Self)
    }
}

/// Logical opening and physical movement are distinct; a consumer may use
/// the shifts to place two chapter-owned slabs, not to infer player clearance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GateSample {
    pub charge: f32,
    pub opened: bool,
    pub open_progress: f32,
    pub upper_shift_y: i32,
    pub lower_shift_y: i32,
}

#[derive(Clone, Copy, Debug)]
enum Phase {
    Evaluate,
    PipFrame,
    CheckThreshold,
    Anticipate,
    Moving(u16),
}

#[derive(Debug)]
pub struct CoreHeartGate {
    origin_x: f32,
    center_x: f32,
    hearts: u8,
    charge: f32,
    pause: f32,
    phase: Phase,
    travel_phase: f32,
}

impl CoreHeartGate {
    /// Unknown inventory keeps the gate closed. Create a fresh controller on
    /// any active-slot change; this controller cannot reuse a stored latch
    /// across profiles or accept a new count mid-opening.
    pub fn new(origin_x: f32, center_x: f32, count: Option<VerifiedHeartCount>) -> Option<Self> {
        (origin_x.is_finite() && center_x.is_finite()).then_some(Self {
            origin_x,
            center_x,
            hearts: count.map_or(0, |n| n.0.min(REQUIRED)),
            charge: 0.0,
            pause: 0.0,
            phase: Phase::Evaluate,
            travel_phase: 0.0,
        })
    }

    /// Advance one post-presentation fixed update. Pass the caller's observed
    /// actor X; this is not a request derived from input or collision contact.
    /// Returns true only on the first *logical* opening update.
    pub fn step(&mut self, player_x: Option<f32>) -> bool {
        if self.pause > 0.0 {
            self.pause -= DT;
            return false;
        }
        match self.phase {
            Phase::Moving(ref mut ticks) => {
                if self.travel_phase < 1.0 {
                    *ticks += 1;
                    if *ticks >= FIRST_MOTION_AFTER_OPEN {
                        self.travel_phase = (self.travel_phase + DT).min(1.0);
                    }
                }
                return false;
            }
            Phase::Anticipate => {
                self.phase = Phase::Moving(0);
                return true;
            }
            Phase::PipFrame => {
                self.phase = Phase::CheckThreshold;
                return false;
            }
            Phase::CheckThreshold if self.charge >= f32::from(REQUIRED) => {
                self.phase = Phase::Anticipate;
                self.pause = 0.5;
                return false;
            }
            Phase::Evaluate | Phase::CheckThreshold => {}
        }

        self.phase = Phase::CheckThreshold;
        let nearby =
            player_x.is_some_and(|x| x < self.origin_x && (x - self.center_x).abs() < RANGE);
        if nearby {
            let previous = self.charge as u8;
            let target = f32::from(self.hearts);
            self.charge = (self.charge + DT * f32::from(REQUIRED) * 0.8).min(target);
            if previous != self.charge as u8 {
                self.phase = Phase::PipFrame;
                self.pause = 0.1;
            }
        } else {
            self.charge = (self.charge - DT * f32::from(REQUIRED) * 4.0).max(0.0);
        }
        false
    }

    pub fn sample(&self) -> GateSample {
        let open_progress = f64::from(self.travel_phase).powi(3) as f32;
        let shift = (TRAVEL * open_progress).round_ties_even() as i32;
        GateSample {
            charge: self.charge,
            opened: matches!(self.phase, Phase::Moving(_)),
            open_progress,
            upper_shift_y: -shift,
            lower_shift_y: shift,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn gate(count: Option<i32>) -> CoreHeartGate {
        CoreHeartGate::new(
            40.0,
            60.0,
            VerifiedHeartCount::from_active_inventory(|| count),
        )
        .unwrap()
    }

    #[test]
    fn provider_called_once_and_bad_or_missing_totals_fail_closed() {
        for input in [None, Some(-1), Some(256), Some(3)] {
            let calls = Cell::new(0);
            let count = VerifiedHeartCount::from_active_inventory(|| {
                calls.set(calls.get() + 1);
                input
            });
            let mut gate = CoreHeartGate::new(40.0, 60.0, count).unwrap();
            for _ in 0..400 {
                assert!(!gate.step(Some(0.0)));
            }
            assert_eq!(calls.get(), 1);
            let s = gate.sample();
            assert_eq!(s.charge, if input == Some(3) { 3.0 } else { 0.0 });
            assert!(!s.opened);
            assert_eq!((s.upper_shift_y, s.lower_shift_y), (0, 0));
        }
    }

    #[test]
    fn stationary_four_opens_once_then_moves_slabs_at_separate_boundaries() {
        let mut gate = gate(Some(4));
        assert!((1..=200).any(|_| gate.step(Some(0.0))));
        assert!(gate.sample().opened);
        assert_eq!(gate.sample().open_progress, 0.0);

        for age in 1..=97 {
            assert!(!gate.step(None));
            let s = gate.sample();
            assert_eq!(s.upper_shift_y, -s.lower_shift_y);
            match age {
                37 => assert_eq!((s.open_progress, s.lower_shift_y), (0.0, 0)),
                38 => assert!(s.open_progress > 0.0 && s.lower_shift_y == 0),
                53 => assert_eq!(s.lower_shift_y, 0),
                54 => assert_eq!(s.lower_shift_y, 1),
                96 => assert!(s.lower_shift_y < 24),
                97 => assert_eq!((s.open_progress, s.lower_shift_y), (1.0, 24)),
                _ => {}
            }
        }
        for _ in 0..100 {
            assert!(!gate.step(Some(0.0)));
            assert_eq!(gate.sample().lower_shift_y, 24);
        }
    }

    #[test]
    fn proximity_edges_are_strict_and_invalid_geometry_cannot_charge() {
        assert!(CoreHeartGate::new(f32::NAN, 60.0, None).is_none());
        assert!(CoreHeartGate::new(40.0, f32::INFINITY, None).is_none());
        let mut gate = gate(Some(4));
        for x in [None, Some(-20.0), Some(40.0), Some(65.0), Some(f32::NAN)] {
            for _ in 0..200 {
                assert!(!gate.step(x));
                assert_eq!(gate.sample().charge, 0.0);
            }
        }
        assert!(!gate.step(Some(-19.99)));
        assert!(gate.sample().charge > 0.0);
    }

    #[test]
    fn withdrawal_decays_charge_and_a_fresh_slot_has_no_latch() {
        let mut original = gate(Some(4));
        for _ in 0..24 {
            assert!(!original.step(Some(0.0)));
        }
        assert!(original.sample().charge >= 1.0);
        for _ in 0..20 {
            assert!(!original.step(None));
        }
        assert_eq!(original.sample().charge, 0.0);
        assert!((1..=200).any(|_| original.step(Some(0.0))));
        let mut other_slot = gate(Some(3));
        for _ in 0..400 {
            assert!(!other_slot.step(Some(0.0)));
        }
        assert_eq!(other_slot.sample().charge, 3.0);
        assert!(!other_slot.sample().opened);
    }
}
