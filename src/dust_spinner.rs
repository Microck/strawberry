//! Native-clock resort dust hazards: static contacts and authored rail paths.

use crate::{
    map::{Node, Value},
    room_collision::{coord, SolidRect},
    room_run::REFERENCE_DT,
    terrain::TerrainError,
};

#[derive(Clone, Copy, Debug)]
pub(crate) struct DustSpinner {
    pub center: [f32; 2],
    rail: Option<Rail>,
    orbit: Option<Orbit>,
    attached: bool,
}

#[derive(Clone, Copy, Debug)]
struct Rail {
    from: [f32; 2],
    to: [f32; 2],
    percent: f32,
    forward: bool,
    pausing: f32,
    duration: f32,
    pause_time: f32,
}

impl Rail {
    fn center(self) -> [f32; 2] {
        let v = 0.5 - (f64::from(self.percent * std::f32::consts::PI).cos() as f32) * 0.5;
        std::array::from_fn(|i| self.from[i] + (self.to[i] - self.from[i]) * v)
    }

    fn step(&mut self) {
        if self.pausing > 0.0 {
            self.pausing -= REFERENCE_DT;
            return;
        }
        let movement = REFERENCE_DT / self.duration;
        self.percent = if self.forward {
            (self.percent + movement).min(1.0)
        } else {
            (self.percent - movement).max(0.0)
        };
        if (self.forward && self.percent == 1.0) || (!self.forward && self.percent == 0.0) {
            self.forward = !self.forward;
            self.pausing = self.pause_time;
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Orbit {
    center: [f32; 2],
    radius: f32,
    turn: f32,
    clockwise: bool,
}
impl Orbit {
    fn new(start: [f32; 2], center: [f32; 2], clockwise: bool) -> Self {
        let [dx, dy] = std::array::from_fn(|i| start[i] - center[i]);
        let turn =
            ((dy.atan2(dx) + std::f32::consts::FRAC_PI_2) / std::f32::consts::TAU).rem_euclid(1.0);
        Self {
            center,
            radius: (dx * dx + dy * dy).sqrt(),
            turn,
            clockwise,
        }
    }
    fn position(self) -> [f32; 2] {
        let angle = (std::f32::consts::PI + std::f32::consts::FRAC_PI_2)
            - std::f32::consts::TAU * self.turn;
        [
            self.center[0] + (f64::from(angle).cos() as f32) * self.radius,
            self.center[1] + (f64::from(angle).sin() as f32) * self.radius,
        ]
    }
    fn step(&mut self) {
        let dir = if self.clockwise { -1.0 } else { 1.0 };
        self.turn = (self.turn + dir * REFERENCE_DT / 1.8).rem_euclid(1.0);
    }
}

impl DustSpinner {
    pub fn from_room(room: &Node<'_>, offset: [i32; 2]) -> Result<Vec<Self>, TerrainError> {
        const BAD: TerrainError = TerrainError("invalid resort dust hazard geometry");
        let point = |n: &Node<'_>| {
            Some([
                offset[0].checked_add(coord(n, "x")?)? as f32,
                offset[1].checked_add(coord(n, "y")?)? as f32,
            ])
        };
        let items = room
            .children
            .iter()
            .filter(|n| n.name == "entities")
            .flat_map(|group| &group.children);
        let mut hazards = Vec::new();
        for n in items.filter(|n| matches!(n.name, "spinner" | "trackSpinner" | "rotateSpinner")) {
            let from = point(n).ok_or(BAD)?;
            let rail = if n.name == "trackSpinner" {
                let mut nodes = n.children.iter().filter(|n| n.name == "node");
                let to = point(nodes.next().ok_or(BAD)?).ok_or(BAD)?;
                if nodes.next().is_some() {
                    return Err(BAD);
                }
                let tag = n
                    .attributes
                    .iter()
                    .find(|(k, _)| *k == "speed")
                    .map(|(_, v)| v);
                let (duration, pause_time) = match tag {
                    None => (0.4, 0.2),
                    Some(Value::Text(s)) if s == "Slow" => (0.9, 0.3),
                    Some(Value::Text(s)) if s == "Normal" => (0.4, 0.2),
                    Some(Value::Text(s)) if s == "Fast" => (0.3, 0.6),
                    _ => return Err(BAD),
                };
                let centered = n
                    .attributes
                    .iter()
                    .any(|(k, v)| *k == "startCenter" && matches!(v, Value::Bool(true)));
                Some(Rail {
                    from,
                    to,
                    percent: if centered { 0.5 } else { 0.0 },
                    forward: true,
                    pausing: 0.0,
                    duration,
                    pause_time,
                })
            } else {
                None
            };
            let orbit = if n.name == "rotateSpinner" {
                let mut nodes = n.children.iter().filter(|n| n.name == "node");
                let center = point(nodes.next().ok_or(BAD)?).ok_or(BAD)?;
                if nodes.next().is_some() {
                    return Err(BAD);
                }
                let clockwise = n
                    .attributes
                    .iter()
                    .any(|(k, v)| *k == "clockwise" && matches!(v, Value::Bool(true)));
                Some(Orbit::new(from, center, clockwise))
            } else {
                None
            };
            hazards.push(Self {
                center: rail.map_or_else(|| orbit.map_or(from, Orbit::position), Rail::center),
                rail,
                orbit,
                attached: n.name == "spinner"
                    && n.attributes
                        .iter()
                        .any(|(k, v)| *k == "attachToSolid" && matches!(v, Value::Bool(true))),
            });
            if hazards.len() > 1024 {
                return Err(BAD);
            }
        }
        Ok(hazards)
    }

    pub fn step(&mut self) {
        if let Some(rail) = &mut self.rail {
            rail.step();
            self.center = rail.center();
        } else if let Some(orbit) = &mut self.orbit {
            orbit.step();
            self.center = orbit.position();
        }
    }

    pub fn follow_solid(&mut self, from: SolidRect, to: SolidRect, origin: [i32; 2]) {
        if !self.attached {
            return;
        }
        let x = self.center[0] - origin[0] as f32;
        let y = self.center[1] - origin[1] as f32;
        if x >= from.left as f32
            && x < from.right as f32
            && y >= from.top as f32 - 1.0
            && y < from.bottom as f32
        {
            self.center[0] += (to.left - from.left) as f32;
            self.center[1] += (to.top - from.top) as f32;
        }
    }

    pub fn touches(self, player: SolidRect) -> bool {
        let [x, y] = self.center;
        let [left, top, right, bottom] =
            [player.left, player.top, player.right, player.bottom].map(|p| p as f32);
        if self.orbit.is_none()
            && left < x + 8.0
            && right > x - 8.0
            && top < y + 1.0
            && bottom > y - 3.0
        {
            return true;
        }
        let dx = x - left.max(x.min(right));
        let dy = y - top.max(y.min(bottom));
        dx * dx + dy * dy < 36.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn slow_rail_reaches_both_endpoints_and_waits_in_place() {
        let mut rail = Rail {
            from: [0.0, 12.0],
            to: [0.0, 68.0],
            percent: 0.0,
            forward: true,
            pausing: 0.0,
            duration: 0.9,
            pause_time: 0.3,
        };
        for _ in 0..54 {
            rail.step();
        }
        assert_eq!(rail.center(), [0.0, 68.0]);
        for _ in 0..18 {
            rail.step();
            assert_eq!(rail.center(), [0.0, 68.0]);
        }
        rail.step();
        assert!(rail.center()[1] < 68.0);
    }
    #[test]
    fn only_a_mounted_spinner_inside_the_gate_footprint_follows() {
        let start = SolidRect {
            left: 16,
            top: 40,
            right: 48,
            bottom: 56,
        };
        let end = SolidRect {
            left: 24,
            right: 56,
            ..start
        };
        let mut mounted = DustSpinner {
            center: [128.0, 40.0],
            rail: None,
            orbit: None,
            attached: true,
        };
        let mut loose = DustSpinner {
            attached: false,
            ..mounted
        };
        let mut distant = DustSpinner {
            center: [88.0, 40.0],
            ..mounted
        };
        let offset = [100, 0];
        mounted.follow_solid(start, end, offset);
        loose.follow_solid(start, end, offset);
        distant.follow_solid(start, end, offset);
        assert_eq!(mounted.center, [136.0, 40.0]);
        assert_eq!(loose.center, [128.0, 40.0]);
        assert_eq!(distant.center, [88.0, 40.0]);
    }

    #[test]
    fn contact_uses_a_circle_and_a_flat_center_strip() {
        let d = DustSpinner {
            center: [0.0, 0.0],
            rail: None,
            orbit: None,
            attached: false,
        };
        assert!(d.touches(SolidRect {
            left: 7,
            top: -2,
            right: 15,
            bottom: 9
        }));
        assert!(d.touches(SolidRect {
            left: -4,
            top: 5,
            right: 4,
            bottom: 9
        }));
        assert!(!d.touches(SolidRect {
            left: 7,
            top: 2,
            right: 15,
            bottom: 12
        }));
    }
}

#[cfg(test)]
mod orbit_tests {
    use super::*;
    #[test]
    fn orbit_preserves_radius_and_moves_left_from_the_top_on_the_resort_path() {
        let mut orbit = Orbit::new([0.0, -40.0], [0.0, 0.0], false);
        for _ in 0..68 {
            orbit.step();
            let [x, y] = orbit.position();
            assert!((x * x + y * y - 1600.0).abs() < 0.01);
        }
        let mut orbit = Orbit::new([0.0, -40.0], [0.0, 0.0], false);
        orbit.step();
        assert!(orbit.position()[0] < 0.0);
    }
}
