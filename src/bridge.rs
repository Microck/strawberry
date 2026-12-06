//! Bridge plank scheduling on the world clock, independent of collision and rendering.

use std::collections::VecDeque;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BridgeEvent {
    Queued(usize),
    Released(usize),
}

/// Tracks the collapse of one bridge. Tile IDs are indices into the supplied
/// left-to-right plank list. Collision remains active while a tile shakes.
pub struct PlankClock {
    origin: f32,
    end: f32,
    x: Vec<f32>,
    pending: VecDeque<usize>,
    shaking: Vec<(usize, f32)>,
    started: bool,
    near_end: bool,
    far_end: bool,
    interval: f32,
}

impl PlankClock {
    /// Build a schedule from authored bridge and plank coordinates in the same space.
    pub fn new(origin: f32, width: f32, x: Vec<f32>) -> Option<Self> {
        let end = origin + width;
        if !origin.is_finite()
            || !end.is_finite()
            || end <= origin
            || x.is_empty()
            || x.iter().any(|&v| !v.is_finite() || v < origin || v >= end)
            || x.windows(2).any(|p| p[0] >= p[1])
        {
            return None;
        }
        Some(Self {
            origin,
            end,
            pending: (0..x.len()).collect(),
            x,
            shaking: vec![],
            started: false,
            near_end: false,
            far_end: false,
            interval: 0.0,
        })
    }

    fn queue(&mut self, index: usize, delay: f32, events: &mut Vec<BridgeEvent>) {
        self.shaking.push((index, delay));
        events.push(BridgeEvent::Queued(index));
    }

    /// Advance one world update. Passing no actor position still ages shaking
    /// tiles, but does not schedule more planks. The caller supplies the random
    /// duration inside each requested interval; fixed delays do not consume a draw.
    /// Invalid or paused time steps produce no events and leave state unchanged.
    pub fn step(
        &mut self,
        x: Option<f32>,
        dt: f32,
        mut shake_delay: impl FnMut(f32, f32) -> f32,
    ) -> Vec<BridgeEvent> {
        let mut events = vec![];
        if !dt.is_finite() || dt <= 0.0 {
            return events;
        }
        if let Some(x) = x.filter(|x| x.is_finite()) {
            if !self.started {
                if x >= self.origin + 112.0 {
                    self.started = true;
                    for _ in 0..11 {
                        let Some(i) = self.pending.pop_front() else {
                            break;
                        };
                        self.queue(i, shake_delay(0.1, 0.5), &mut events);
                    }
                }
            } else if !self.near_end && x > self.end - 216.0 {
                self.near_end = true;
                for _ in 0..5 {
                    let Some(k) = self.pending.len().checked_sub(8) else {
                        break;
                    };
                    let i = self.pending.remove(k).unwrap();
                    self.queue(i, shake_delay(0.1, 0.5), &mut events);
                }
            } else if !self.far_end && x > self.end - 104.0 {
                self.far_end = true;
                for _ in 0..7 {
                    let Some(i) = self.pending.pop_back() else {
                        break;
                    };
                    self.queue(i, shake_delay(0.1, 0.3), &mut events);
                }
            } else if self.interval <= 0.0 {
                if let Some(i) = self.pending.pop_front() {
                    self.interval = 0.2;
                    self.queue(i, 0.2, &mut events);
                }
            } else {
                self.interval -= dt;
                if self.pending.get(4).is_some_and(|&i| x >= self.x[i]) {
                    let i = self.pending.pop_front().unwrap();
                    self.queue(i, 0.2, &mut events);
                }
            }
        }
        // Tile entities are updated by stable map order, not scheduling order.
        self.shaking.sort_unstable_by_key(|&(i, _)| i);
        self.shaking.retain_mut(|(i, time)| {
            *time -= dt;
            if *time <= 0.0 {
                events.push(BridgeEvent::Released(*i));
                false
            } else {
                true
            }
        });
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_invalid_geometry_and_does_not_consume_draws_while_paused() {
        assert!(PlankClock::new(0.0, 0.0, vec![0.0]).is_none());
        assert!(PlankClock::new(0.0, 16.0, vec![0.0, 0.0]).is_none());
        assert!(PlankClock::new(0.0, 16.0, vec![16.0]).is_none());
        let mut schedule = PlankClock::new(0.0, 192.0, vec![0.0]).unwrap();
        assert!(schedule
            .step(Some(120.0), 0.0, |_, _| unreachable!())
            .is_empty());
        assert_eq!(
            schedule.step(Some(120.0), 0.0166667, |_, _| 0.2),
            [BridgeEvent::Queued(0)]
        );
    }

    #[test]
    fn continues_shaking_after_actor_stops_updating() {
        let mut s = PlankClock::new(0.0, 800.0, (0..80).map(|i| (8 * i) as f32).collect()).unwrap();
        let rng = |_: f32, _: f32| 0.14;
        assert!(s.step(Some(111.0), 0.0166667, rng).is_empty());
        assert_eq!(s.step(Some(112.0), 0.0166667, rng).len(), 11);
        assert_eq!(
            s.step(Some(113.0), 0.0166667, rng),
            [BridgeEvent::Queued(11)]
        );
        for _ in 0..6 {
            assert!(s.step(None, 0.0166667, rng).is_empty());
        }
        let released = s.step(None, 0.0166667, rng);
        assert_eq!(
            released,
            (0..11).map(BridgeEvent::Released).collect::<Vec<_>>()
        );
        for _ in 0..3 {
            assert!(s.step(None, 0.0166667, rng).is_empty());
        }
        assert_eq!(s.step(None, 0.0166667, rng), [BridgeEvent::Released(11)]);
    }

    #[test]
    fn getting_ahead_of_the_planks_advances_the_front_without_resetting_its_timer() {
        let mut schedule =
            PlankClock::new(0.0, 800.0, (0..80).map(|i| (8 * i) as f32).collect()).unwrap();
        let dt = 0.0166667;
        schedule.step(Some(112.0), dt, |_, _| 0.14);
        let mut queued = |x| {
            schedule
                .step(Some(x), dt, |_, _| unreachable!())
                .into_iter()
                .filter(|event| matches!(event, BridgeEvent::Queued(_)))
                .collect::<Vec<_>>()
        };
        assert_eq!(queued(112.0), [BridgeEvent::Queued(11)]);
        assert_eq!(queued(200.0), [BridgeEvent::Queued(12)]);
        for _ in 0..11 {
            assert!(queued(112.0).is_empty());
        }
        assert_eq!(queued(112.0), [BridgeEvent::Queued(13)]);
    }

    #[test]
    fn far_triggers_have_strict_boundaries_and_separate_batches() {
        let mut s = PlankClock::new(0.0, 800.0, (0..80).map(|i| (8 * i) as f32).collect()).unwrap();
        let dt = 0.0166667;
        let rng = |_: f32, _: f32| 0.14;
        s.step(Some(112.0), dt, rng);
        assert_eq!(s.step(Some(584.0), dt, rng), [BridgeEvent::Queued(11)]);
        assert_eq!(
            s.step(Some(584.5), dt, rng),
            (68..73).rev().map(BridgeEvent::Queued).collect::<Vec<_>>()
        );
        assert_eq!(s.step(Some(696.0), dt, rng), [BridgeEvent::Queued(12)]);
        assert_eq!(
            s.step(Some(696.5), dt, rng),
            (73..80).rev().map(BridgeEvent::Queued).collect::<Vec<_>>()
        );
    }
}
