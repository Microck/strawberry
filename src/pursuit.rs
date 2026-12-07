//! Fixed-step position history for the Old Site pursuers.

use std::collections::VecDeque;

use crate::room_run::REFERENCE_DT;

const FOLLOW_TIME: f32 = 1.55;
const INTRO_TRAVEL: f32 = FOLLOW_TIME - 0.1;
const FOLLOW_STEP: f32 = 500.0 * REFERENCE_DT;
const INDEX_DELAY: f32 = 0.4;
const HISTORY_ROWS: usize = 360;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TrailPose {
    pub feet: [i32; 2],
    pub left: bool,
}

#[derive(Clone, Copy, Debug)]
enum Beat {
    Waiting {
        remaining: f32,
    },
    Arriving {
        from: [f32; 2],
        target: [f32; 2],
        remaining: f32,
    },
    Following,
}

#[derive(Clone, Copy, Debug)]
struct Ghost {
    xy: [f32; 2],
    left: bool,
    target: [f32; 2],
    offset: f32,
    beat: Beat,
}

#[derive(Clone, Debug)]
pub(crate) struct Pursuit {
    ghosts: Vec<Ghost>,
    history: VecDeque<(f32, TrailPose)>,
    clock: f32,
}

impl Pursuit {
    pub(crate) fn new(anchors: impl Iterator<Item = [i32; 2]>, target: TrailPose) -> Self {
        let target_xy = target.feet.map(|p| p as f32);
        let ghosts = anchors
            .enumerate()
            .map(|(i, anchor)| {
                let offset = INDEX_DELAY * i as f32;
                Ghost {
                    xy: anchor.map(|p| p as f32),
                    left: target.left,
                    target: target_xy,
                    offset,
                    beat: Beat::Waiting { remaining: offset },
                }
            })
            .collect();
        Self {
            ghosts,
            history: VecDeque::new(),
            clock: 0.0,
        }
    }

    /// The latest eligible sample after the requested delay, if there was
    /// enough history for a legitimate target. Times use the gameplay clock.
    fn delayed(history: &VecDeque<(f32, TrailPose)>, clock: f32, delay: f32) -> Option<TrailPose> {
        let mut had_older = false;
        for &(time, pose) in history {
            let age = clock - time;
            if age <= delay {
                return (had_older || delay - age < 0.02).then_some(pose);
            }
            had_older = true;
        }
        None
    }

    pub(crate) fn step(&mut self, player: TrailPose) {
        self.clock += REFERENCE_DT;
        self.history.push_back((self.clock, player));
        if self.history.len() > HISTORY_ROWS {
            self.history.pop_front();
        }
        for ghost in &mut self.ghosts {
            ghost.beat = match ghost.beat {
                Beat::Waiting { remaining } if remaining > 0.0 => Beat::Waiting {
                    remaining: (remaining - REFERENCE_DT).max(0.0),
                },
                Beat::Waiting { .. } => Beat::Arriving {
                    from: ghost.xy,
                    target: ghost.target,
                    remaining: INTRO_TRAVEL,
                },
                Beat::Arriving {
                    from,
                    target,
                    remaining,
                } => {
                    let remaining = (remaining - REFERENCE_DT).max(0.0);
                    let t = 1.0 - remaining / INTRO_TRAVEL;
                    let ease = t * t * t;
                    ghost.xy = std::array::from_fn(|i| from[i] + (target[i] - from[i]) * ease);
                    if remaining == 0.0 {
                        Beat::Following
                    } else {
                        Beat::Arriving {
                            from,
                            target,
                            remaining,
                        }
                    }
                }
                Beat::Following => {
                    if let Some(pose) =
                        Self::delayed(&self.history, self.clock, FOLLOW_TIME + ghost.offset)
                    {
                        let target = pose.feet.map(|p| p as f32);
                        let [x, y] = std::array::from_fn(|i| target[i] - ghost.xy[i]);
                        let distance = (x * x + y * y).sqrt();
                        ghost.xy = if distance > FOLLOW_STEP {
                            [
                                ghost.xy[0] + x / distance * FOLLOW_STEP,
                                ghost.xy[1] + y / distance * FOLLOW_STEP,
                            ]
                        } else {
                            target
                        };
                        ghost.left = pose.left;
                    }
                    Beat::Following
                }
            };
        }
    }

    pub(crate) fn touched(&self, player: TrailPose, height: i32) -> bool {
        let [x, y] = player.feet.map(|p| p as f32);
        self.ghosts.iter().any(|g| {
            matches!(g.beat, Beat::Following)
                && x - 4.0 < g.xy[0] + 3.0
                && x + 4.0 > g.xy[0] - 3.0
                && y - (height as f32) < g.xy[1] - 1.0
                && y > g.xy[1] - 7.0
        })
    }

    pub(crate) fn visual(&self) -> impl Iterator<Item = ([f32; 2], bool)> + '_ {
        self.ghosts
            .iter()
            .filter(|g| !matches!(g.beat, Beat::Waiting { remaining } if remaining > 0.0))
            .map(|g| (g.xy, g.left))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrival_is_not_lethal_and_following_uses_the_delayed_path() {
        let start = TrailPose {
            feet: [0, 0],
            left: false,
        };
        let mut p = Pursuit::new([[0, 0]].into_iter(), start);
        assert!(!p.touched(start, 11));
        for x in 0..210 {
            p.step(TrailPose {
                feet: [x, 0],
                left: x > 100,
            });
        }
        let ([x, _], left) = p.visual().next().unwrap();
        assert!((113.0..=118.0).contains(&x), "{x}");
        assert!(left);
        assert!(p.touched(
            TrailPose {
                feet: [x as i32, 0],
                left: false
            },
            11
        ));
        assert!(!p.touched(
            TrailPose {
                feet: [209, 0],
                left: false
            },
            11
        ));
    }
}
