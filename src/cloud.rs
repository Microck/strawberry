//! Collision clocks for rideable bouncy clouds.

use crate::{
    locomotion::{CollisionProbe, NormalLocomotion},
    movement::PixelAxis,
    room_collision::RoomCollision,
    room_run::{carry_solid_rider, REFERENCE_DT},
    terrain::TerrainError,
};

#[derive(Clone, Copy, Debug)]
enum Phase {
    Waiting,
    Spring,
    Returning,
    Hidden(f32),
}

pub(crate) struct Cloud {
    pub slot: usize,
    axis: PixelAxis,
    start: i32,
    speed: f32,
    phase: Phase,
    fragile: bool,
    manual_lift: Option<u8>,
}

pub(crate) struct CloudFrame {
    pub top: i32,
    pub solid: bool,
    pub launch: bool,
}

impl Cloud {
    pub fn new(slot: usize, top: i32, fragile: bool) -> Self {
        Self {
            slot,
            axis: PixelAxis::new(top),
            start: top,
            speed: 0.0,
            phase: Phase::Waiting,
            fragile,
            manual_lift: None,
        }
    }

    pub(crate) fn enable_manual_lift(&mut self) {
        if !self.fragile {
            self.manual_lift = Some(0);
        }
    }

    pub(crate) fn record_manual_lift(&mut self, delta: i32, carried_full_distance: bool) {
        if let Some(age) = &mut self.manual_lift {
            if delta < 0 && carried_full_distance {
                // A whole-pixel native carry supplies nominal upward lift,
                // clamped for the actor separately from the carried distance.
                *age = 10;
            }
        }
    }

    pub(crate) fn age_manual_lift(&mut self) {
        if let Some(age) = &mut self.manual_lift {
            *age = age.saturating_sub(1);
        }
    }

    pub(crate) fn manual_lift_active(&self) -> bool {
        self.manual_lift.is_some_and(|remaining| remaining > 0)
    }

    pub fn step(&mut self, riding: bool, dt: f32) -> Option<CloudFrame> {
        let mut launch = false;
        if matches!(self.phase, Phase::Waiting) && riding {
            self.speed = 180.0;
            self.phase = Phase::Spring;
        }
        let by = match self.phase {
            Phase::Waiting => 0.0,
            Phase::Spring => {
                if self.axis.position() >= self.start {
                    self.speed -= 1200.0 * dt;
                } else {
                    self.speed += 1200.0 * dt;
                    if self.speed >= -100.0 {
                        launch = riding;
                        self.phase = if self.fragile {
                            Phase::Hidden(2.5)
                        } else {
                            Phase::Returning
                        };
                    }
                }
                self.speed.max(-220.0) * dt
            }
            Phase::Returning => {
                let limit = 600.0 * dt;
                self.speed += (180.0 - self.speed).clamp(-limit, limit);
                let remaining =
                    self.start.checked_sub(self.axis.position())? as f32 - self.axis.remainder();
                let move_y = self.speed * dt;
                if move_y >= remaining {
                    self.phase = Phase::Waiting;
                    self.speed = 0.0;
                    remaining
                } else {
                    move_y
                }
            }
            Phase::Hidden(remaining) => {
                if remaining > dt {
                    self.phase = Phase::Hidden(remaining - dt);
                } else {
                    self.axis = PixelAxis::new(self.start);
                    self.speed = 0.0;
                    self.phase = Phase::Waiting;
                }
                0.0
            }
        };
        self.axis.advance(by)?;
        Some(CloudFrame {
            top: self.axis.position(),
            solid: !matches!(self.phase, Phase::Hidden(_)),
            launch,
        })
    }
}

pub(crate) fn farewell_lift_origin(map: &str, room: &str, origin: [i32; 2]) -> Option<[i32; 2]> {
    if (map, room) != ("LostLevels", "lvl_intro-02-launch") {
        return None;
    }
    Some([
        2056_i32.checked_sub(origin[0])?,
        (-680_i32).checked_sub(origin[1])?,
    ])
}

pub(crate) fn supported_jump_lift(
    existing: [f32; 2],
    local: Option<(i32, i32)>,
    grounded: bool,
    clouds: &[Cloud],
    collision: &RoomCollision,
) -> [f32; 2] {
    if !grounded || existing != [0.0; 2] {
        return existing;
    }
    let Some((x, y)) = local else {
        return existing;
    };
    if clouds
        .iter()
        .any(|cloud| cloud.manual_lift_active() && collision.one_way_supports(cloud.slot, x, y))
    {
        [0.0, -130.0]
    } else {
        existing
    }
}

pub(crate) fn advance_room_clouds(
    collision: &mut RoomCollision,
    clouds: &mut [Cloud],
    before: NormalLocomotion,
    actor: &mut NormalLocomotion,
    origin: [i32; 2],
    jumped: bool,
    crouched: bool,
) -> Result<(), TerrainError> {
    const BAD: TerrainError = TerrainError("cloud coordinate overflow");
    if clouds.is_empty() {
        return Ok(());
    }
    let [ox, oy] = origin;
    let x_before = before.horizontal.position().checked_sub(ox).ok_or(BAD)?;
    let y_before = before.vertical.axis.position().checked_sub(oy).ok_or(BAD)?;
    let x = actor.horizontal.position().checked_sub(ox).ok_or(BAD)?;
    let vertical = &mut actor.vertical;
    for cloud in clouds {
        let y = vertical.axis.position().checked_sub(oy).ok_or(BAD)?;
        let riding = !jumped
            && y == y_before
            && before.vertical.speed >= 0.0
            && vertical.speed >= 0.0
            && collision.one_way_supports(cloud.slot, x_before, y_before)
            && collision.one_way_supports(cloud.slot, x, y);
        let frame = cloud.step(riding, REFERENCE_DT).ok_or(BAD)?;
        let delta = collision.move_one_way(cloud.slot, frame.top, frame.solid);
        if riding && frame.solid && delta != 0 {
            let probe = if delta < 0 {
                CollisionProbe::Up
            } else {
                CollisionProbe::Down
            };
            let carried = carry_solid_rider(&mut vertical.axis, y, delta, |next| {
                collision.blocks_posture(probe, x, next, crouched)
            })
            .ok_or(BAD)?;
            cloud.record_manual_lift(delta, y.checked_add(delta) == Some(carried));
        }
        if frame.launch {
            vertical.speed = -200.0;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_measured_farewell_room_selects_the_c3_origin() {
        let bounds = [1728, -1024];
        assert_eq!(
            farewell_lift_origin("LostLevels", "lvl_intro-02-launch", bounds),
            Some([328, 344])
        );
        assert_eq!(
            farewell_lift_origin("4-GoldenRidge", "lvl_intro-02-launch", bounds),
            None
        );
        assert_eq!(
            farewell_lift_origin("LostLevels", "lvl_intro-03-space", bounds),
            None
        );
        assert_eq!(
            farewell_lift_origin("LostLevels", "lvl_intro-02-launch", [i32::MIN, 0]),
            None
        );
    }
    const DT: f32 = crate::room_run::REFERENCE_DT;

    #[test]
    fn only_a_scoped_complete_upward_pixel_carry_renews_manual_lift() {
        let mut cloud = Cloud::new(0, 120, false);
        cloud.record_manual_lift(-3, true);
        assert!(!cloud.manual_lift_active());

        cloud.enable_manual_lift();
        for (dy, full) in [(0, true), (3, true), (-3, false)] {
            cloud.record_manual_lift(dy, full);
            assert!(!cloud.manual_lift_active());
        }
        cloud.record_manual_lift(-1, true);
        for _ in 0..9 {
            cloud.age_manual_lift();
            assert!(cloud.manual_lift_active());
        }
        cloud.record_manual_lift(-1, true);
        for _ in 0..9 {
            cloud.age_manual_lift();
            assert!(cloud.manual_lift_active());
        }
        cloud.record_manual_lift(-2, false);
        cloud.age_manual_lift();
        assert!(!cloud.manual_lift_active());

        let mut fragile = Cloud::new(0, 120, true);
        fragile.enable_manual_lift();
        fragile.record_manual_lift(-3, true);
        assert!(!fragile.manual_lift_active());
    }

    #[test]
    fn normal_cloud_dips_twelve_pixels_then_launches_the_rider() {
        let mut cloud = Cloud::new(0, 120, false);
        let rows: Vec<_> = (0..60).map(|t| cloud.step(t < 23, DT).unwrap()).collect();
        assert_eq!(rows.iter().map(|r| r.top).max(), Some(132));
        assert_eq!(rows.iter().position(|r| r.launch), Some(22));
        assert!(rows.iter().all(|r| r.solid));
        assert_eq!(rows.last().unwrap().top, 120);
    }

    #[test]
    fn fragile_cloud_stays_absent_then_reforms_at_its_authored_height() {
        let mut cloud = Cloud::new(0, 120, true);
        for _ in 0..22 {
            assert!(cloud.step(true, DT).unwrap().solid);
        }
        let launched = cloud.step(true, DT).unwrap();
        assert!(launched.launch && !launched.solid);
        for _ in 0..135 {
            assert!(!cloud.step(false, DT).unwrap().solid);
        }
        let mut last = cloud.step(false, DT).unwrap();
        for _ in 0..29 {
            last = cloud.step(false, DT).unwrap();
        }
        assert!(last.solid);
        assert_eq!(last.top, 120);
    }
}
