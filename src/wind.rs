//! Constant horizontal wind and authored pattern-change zones.

use crate::{
    map::{Node, Value},
    room_collision::{coord, SolidRect},
    terrain::TerrainError,
};

struct Zone {
    rect: SolidRect,
    speed: f32,
    inside: bool,
}

pub(crate) struct Wind {
    target: f32,
    speed: f32,
    start_delay: u8,
    zones: Vec<Zone>,
}

fn horizontal(pattern: &str) -> Option<f32> {
    match pattern {
        "None" => Some(0.0),
        "Left" => Some(-400.0),
        "Right" => Some(400.0),
        "LeftStrong" => Some(-800.0),
        "RightStrong" => Some(800.0),
        _ => None,
    }
}

impl Wind {
    pub fn from_room(room: &Node<'_>) -> Result<Self, TerrainError> {
        const BAD: TerrainError = TerrainError("invalid wind trigger geometry");
        let speed = |n: &Node<'_>, key: &str| {
            n.attributes.iter().find_map(|(k, v)| match v {
                Value::Text(value) if *k == key => horizontal(value),
                _ => None,
            })
        };
        let target = speed(room, "windPattern").unwrap_or(0.0);
        let mut zones = Vec::new();
        for n in room
            .children
            .iter()
            .filter(|n| n.name == "triggers")
            .flat_map(|g| &g.children)
            .filter(|n| n.name == "windTrigger")
        {
            let Some(speed) = speed(n, "pattern") else {
                continue;
            };
            let left = coord(n, "x").ok_or(BAD)?;
            let top = coord(n, "y").ok_or(BAD)?;
            let far = |pos: i32, key| {
                coord(n, key)
                    .filter(|n| (1..=16_384).contains(n))
                    .and_then(|n| pos.checked_add(n))
                    .ok_or(BAD)
            };
            if zones.len() >= 512 {
                return Err(BAD);
            }
            zones.push(Zone {
                rect: SolidRect {
                    left,
                    top,
                    right: far(left, "width")?,
                    bottom: far(top, "height")?,
                },
                speed,
                inside: false,
            });
        }
        Ok(Self {
            target,
            speed: target,
            start_delay: 2,
            zones,
        })
    }

    pub fn inherit(&mut self, previous: &Self) {
        self.speed = previous.speed;
        self.start_delay = 0;
    }

    pub fn active(&self) -> bool {
        self.speed != 0.0 || self.target != 0.0 || !self.zones.is_empty()
    }

    pub fn step(&mut self, dt: f32) -> f32 {
        let limit = 1000.0 * dt;
        self.speed += (self.target - self.speed).clamp(-limit, limit);
        if self.start_delay > 0 {
            self.start_delay -= 1;
            return 0.0;
        }
        self.speed * 0.1 * dt
    }

    pub fn observe(&mut self, x: i32, feet: i32, height: i32) {
        let body = [
            x.saturating_sub(4),
            feet.saturating_sub(height),
            x.saturating_add(4),
            feet,
        ];
        for zone in &mut self.zones {
            let inside = zone.rect.overlaps(body[0], body[1], body[2], body[3]);
            if inside && !zone.inside {
                self.target = zone.speed;
            }
            zone.inside = inside;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const DT: f32 = crate::room_run::REFERENCE_DT;

    #[test]
    fn a_zone_changes_the_target_and_leaving_does_not_restore_it() {
        let mut wind = Wind {
            target: -400.0,
            speed: -400.0,
            start_delay: 0,
            zones: vec![Zone {
                rect: SolidRect {
                    left: 16,
                    right: 32,
                    top: 0,
                    bottom: 20,
                },
                speed: 400.0,
                inside: false,
            }],
        };
        assert!(wind.step(DT) < 0.0);
        wind.observe(20, 10, 11);
        assert!(wind.step(DT) < 0.0);
        wind.observe(40, 10, 11);
        for _ in 0..50 {
            wind.step(DT);
        }
        assert_eq!(wind.speed, 400.0);
    }
}
