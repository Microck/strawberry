//! A path-bound dream block's oscillation after the chapter unlock.

use crate::room_run::REFERENCE_DT;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DreamPath {
    from: [f32; 2],
    to: [f32; 2],
    duration: f32,
    remaining: f32,
    returning: bool,
    position: [f32; 2],
}

impl DreamPath {
    pub(crate) fn new(from: [i32; 2], to: [i32; 2], fast: bool) -> Option<Self> {
        let from = from.map(|p| p as f32);
        let to = to.map(|p| p as f32);
        let [dx, dy] = std::array::from_fn(|i| to[i] - from[i]);
        let length = (dx * dx + dy * dy).sqrt();
        let duration = (length / 12.0) / if fast { 3.0 } else { 1.0 };
        (duration.is_finite() && duration > 0.0).then_some(Self {
            from,
            to,
            duration,
            remaining: duration,
            returning: false,
            position: from,
        })
    }

    pub(crate) fn position(self) -> [f32; 2] {
        self.position
    }

    pub(crate) fn advance(&mut self) {
        self.remaining = (self.remaining - REFERENCE_DT).max(0.0);
        let left = self.remaining / self.duration;
        let progress = if self.returning { left } else { 1.0 - left };
        let eased = 0.5 - (f64::from(progress * std::f32::consts::PI).cos() as f32) * 0.5;
        self.position = std::array::from_fn(|i| self.from[i] + (self.to[i] - self.from[i]) * eased);
        if self.remaining == 0.0 {
            self.remaining = self.duration;
            self.returning = !self.returning;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reaches_both_ends_with_the_fast_variant_taking_a_third_of_the_time() {
        for (fast, leg_ticks) in [(false, 80), (true, 27)] {
            let from = [200, -8];
            let to = [200, 8];
            let mut path = DreamPath::new(from, to, fast).unwrap();
            assert_eq!(path.position(), from.map(|p| p as f32));
            for _ in 0..leg_ticks {
                path.advance();
            }
            assert_eq!(path.position(), to.map(|p| p as f32));
            for _ in 0..leg_ticks {
                path.advance();
            }
            assert_eq!(path.position(), from.map(|p| p as f32));
        }
        assert!(DreamPath::new([2, 3], [2, 3], false).is_none());
    }
}
