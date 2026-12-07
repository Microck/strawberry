//! Oscillating wooden one-way platforms.

use crate::movement::PixelAxis;

pub(crate) struct TravelPlatform {
    pub slot: usize,
    start: [i32; 2],
    distance: [f32; 2],
    axis: [PixelAxis; 2],
    remaining: f32,
    reverse: bool,
    sink: f32,
    sink_timer: f32,
}

impl TravelPlatform {
    pub fn new(slot: usize, start: [i32; 2], end: [i32; 2]) -> Option<Self> {
        let distance = [end[0].checked_sub(start[0])?, end[1].checked_sub(start[1])?];
        if distance.iter().any(|d| d.unsigned_abs() > 16_384) {
            return None;
        }
        Some(Self {
            slot,
            start,
            distance: distance.map(|d| d as f32),
            axis: start.map(PixelAxis::new),
            remaining: 2.0,
            reverse: false,
            sink: 0.0,
            sink_timer: 0.0,
        })
    }

    pub fn step(&mut self, riding: bool, dt: f32) -> Option<[i32; 2]> {
        self.remaining = (self.remaining - dt).max(0.0);
        let progress = self.remaining * 0.5;
        let progress = if self.reverse {
            progress
        } else {
            1.0 - progress
        };
        let eased = (1.0 - (progress * std::f32::consts::PI).cos()) * 0.5;
        let shift = [
            self.distance[0] * eased,
            self.distance[1] * eased + self.sink,
        ];
        for (i, axis) in self.axis.iter_mut().enumerate() {
            let current = axis.position().checked_sub(self.start[i])? as f32 + axis.remainder();
            axis.advance(shift[i] - current)?;
        }
        if self.remaining == 0.0 {
            self.remaining = 2.0;
            self.reverse = !self.reverse;
        }
        if riding {
            self.sink_timer = 0.2;
        }
        if self.sink_timer > 0.0 {
            self.sink_timer -= dt;
            self.sink = (self.sink + 50.0 * dt).min(3.0);
        } else {
            self.sink = (self.sink - 20.0 * dt).max(0.0);
        }
        Some(self.axis.map(PixelAxis::position))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const DT: f32 = crate::room_run::REFERENCE_DT;

    #[test]
    fn travels_there_and_back_and_sinks_while_ridden() {
        let mut platform = TravelPlatform::new(0, [8, 24], [32, 24]).unwrap();
        let course: Vec<_> = (0..247)
            .map(|t| platform.step(t < 10, DT).unwrap())
            .collect();
        assert_eq!(course[0], [8, 24]);
        assert_eq!(course[6][1], 27);
        assert_eq!(course[59][1], 24);
        assert_eq!(course[119][0], 32);
        assert_eq!(course[242][0], 8);
    }
}
