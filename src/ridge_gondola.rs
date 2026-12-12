//! Golden Ridge's gondola preview, with explicit cues for unported dialogue.

use crate::{
    locomotion::NormalLocomotion,
    map::{Node, Value},
    movement::PixelAxis,
    ridge_breath::{BreathTrial, BreathView},
    room_collision::{coord, SolidRect},
    terrain::TerrainError,
};

/// Which part of the preview owns player controls.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GondolaPhase {
    #[default]
    Exploring,
    Approach,
    Waiting,
    SteppingAside,
    Aside,
    Boarding,
    Departure,
    Riding,
    Center,
    Breathing,
    BreathComplete,
    RidingFar,
    Docking,
    FarDock,
    Disembarking,
    OnShore,
    SteppingBack,
    Finished,
}

#[derive(Clone, Copy)]
enum Beat {
    Idle,
    Pending,
    Walking { first: bool },
    Parked,
    SteppingAside { braking: bool },
    Aside,
    Boarding,
    Departure,
    Riding(Ride),
    Center(Ride),
    Breathing(Ride, BreathTrial),
    RidingFar(Ride, f32),
    Docking(Ride, u8),
    FarDock(Ride),
    Disembarking(Ride, DockWalk),
    OnShore(Ride),
    SteppingBack(Ride, DockWalk),
    Finished(Ride),
}

#[derive(Clone, Copy)]
pub(crate) struct GondolaScene {
    threshold: i32,
    destination: i32,
    station: i32,
    path: Option<RailPath>,
    beat: Beat,
    jump_held: bool,
    floor: SolidRect,
}

impl GondolaScene {
    pub(crate) fn load(room: &Node<'_>, left: i32) -> Result<Option<Self>, TerrainError> {
        const BAD: TerrainError = TerrainError("invalid gondola geometry");
        let mut gondolas = room
            .children
            .iter()
            .filter(|section| section.name == "entities")
            .flat_map(|section| &section.children)
            .filter(|entity| {
                entity.name == "gondola"
                    && !entity
                        .attributes
                        .iter()
                        .any(|(key, value)| *key == "active" && *value == Value::Bool(false))
            });
        let Some(gondola) = gondolas.next() else {
            return Ok(None);
        };
        if gondolas.next().is_some() {
            return Err(BAD);
        }
        let offset = coord(gondola, "x").ok_or(BAD)?;
        let top = coord(gondola, "y").ok_or(BAD)?;
        let station = left.checked_add(offset).ok_or(BAD)?;
        let floor = SolidRect {
            left: offset.checked_sub(32).ok_or(BAD)?,
            right: offset.checked_add(32).ok_or(BAD)?,
            top,
            bottom: top.checked_add(8).ok_or(BAD)?,
        };
        let mut nodes = gondola.children.iter().filter(|n| n.name == "node");
        let path = if let Some(node) = nodes.next() {
            if nodes.next().is_some() {
                return Err(BAD);
            }
            let end = [coord(node, "x").ok_or(BAD)?, coord(node, "y").ok_or(BAD)?];
            Some(RailPath::new([offset, top], end).ok_or(BAD)?)
        } else {
            None
        };
        Ok(Some(Self {
            floor,
            station,
            path,
            threshold: station.checked_sub(48).ok_or(BAD)?,
            destination: station.checked_add(16).ok_or(BAD)?,
            beat: Beat::Idle,
            jump_held: false,
        }))
    }

    pub(crate) fn floor(self) -> SolidRect {
        match self.beat {
            Beat::Riding(ride)
            | Beat::Center(ride)
            | Beat::Breathing(ride, _)
            | Beat::RidingFar(ride, _)
            | Beat::Docking(ride, _)
            | Beat::FarDock(ride)
            | Beat::Disembarking(ride, _)
            | Beat::OnShore(ride)
            | Beat::SteppingBack(ride, _)
            | Beat::Finished(ride) => ride.floor(),
            _ => self.floor,
        }
    }

    pub(crate) fn phase(self) -> GondolaPhase {
        match self.beat {
            Beat::Idle | Beat::Pending => GondolaPhase::Exploring,
            Beat::Walking { .. } => GondolaPhase::Approach,
            Beat::Parked => GondolaPhase::Waiting,
            Beat::SteppingAside { .. } => GondolaPhase::SteppingAside,
            Beat::Aside => GondolaPhase::Aside,
            Beat::Boarding => GondolaPhase::Boarding,
            Beat::Departure => GondolaPhase::Departure,
            Beat::Riding(_) => GondolaPhase::Riding,
            Beat::Center(_) => GondolaPhase::Center,
            Beat::Breathing(_, trial) if trial.complete() => GondolaPhase::BreathComplete,
            Beat::Breathing(_, _) => GondolaPhase::Breathing,
            Beat::RidingFar(_, _) => GondolaPhase::RidingFar,
            Beat::Docking(_, _) => GondolaPhase::Docking,
            Beat::FarDock(_) => GondolaPhase::FarDock,
            Beat::Disembarking(_, _) => GondolaPhase::Disembarking,
            Beat::OnShore(_) => GondolaPhase::OnShore,
            Beat::SteppingBack(_, _) => GondolaPhase::SteppingBack,
            Beat::Finished(_) => GondolaPhase::Finished,
        }
    }

    /// The threshold is sampled before normal movement. The entry update still
    /// allows that movement before controls are taken on the following update.
    pub(crate) fn sample(&mut self, actor: NormalLocomotion) -> bool {
        match self.beat {
            Beat::Pending => true,
            Beat::Idle if Self::offset(actor, self.threshold) > 0.0 => {
                self.beat = Beat::Pending;
                false
            }
            _ => false,
        }
    }

    pub(crate) fn start(&mut self) {
        self.beat = Beat::Walking { first: true };
    }

    /// Advancing missing dialogue is explicit. Cues never skip active motion.
    pub(crate) fn cue(&mut self, actor: NormalLocomotion, origin: [i32; 2], dt: f32) -> bool {
        let Some(path) = self.path else {
            return false;
        };
        self.beat = match self.beat {
            Beat::Parked => Beat::SteppingAside { braking: false },
            Beat::Aside => Beat::Boarding,
            Beat::Departure => Beat::Riding(Ride::new(path, actor, origin, dt)),
            Beat::Center(ride) => Beat::Breathing(ride, BreathTrial::new()),
            Beat::Breathing(mut ride, trial) if trial.complete() => {
                // The resumed seated pose sits three pixels left of the
                // boarding pose. Retain the passenger's subpixel carry.
                ride.rider_offset -= 3.0;
                ride.swing = Swing::UPRIGHT;
                Beat::RidingFar(ride, 0.5)
            }
            Beat::FarDock(ride) => {
                let Some(walk) = DockWalk::new(ride, origin[0], 78, 1) else {
                    return false;
                };
                Beat::Disembarking(ride, walk)
            }
            Beat::OnShore(ride) => {
                let Some(walk) = DockWalk::new(ride, origin[0], 71, -1) else {
                    return false;
                };
                Beat::SteppingBack(ride, walk)
            }
            _ => return false,
        };
        true
    }

    pub(crate) fn ride_locked(self) -> bool {
        matches!(
            self.beat,
            Beat::Riding(_)
                | Beat::Center(_)
                | Beat::Breathing(_, _)
                | Beat::RidingFar(_, _)
                | Beat::Docking(_, _)
                | Beat::FarDock(_)
                | Beat::OnShore(_)
                | Beat::Finished(_)
        )
    }

    pub(crate) fn breath_view(self) -> Option<BreathView> {
        match self.beat {
            Beat::Breathing(_, trial) => Some(trial.view()),
            _ => None,
        }
    }

    pub(crate) fn advance_ride(
        &mut self,
        actor: &mut NormalLocomotion,
        origin: [i32; 2],
        jump_held: bool,
        dt: f32,
    ) -> Option<()> {
        let pressed = jump_held && !self.jump_held;
        self.jump_held = jump_held;
        self.beat = match self.beat {
            Beat::Riding(mut ride) => {
                if ride.advance(actor, origin, dt)? {
                    Beat::Center(ride)
                } else {
                    Beat::Riding(ride)
                }
            }
            Beat::Center(ride) if pressed => {
                // Explicit preview handoff in place of earlier dialogue.
                Beat::Breathing(ride, BreathTrial::lesson())
            }
            Beat::Breathing(ride, mut trial) => {
                if !(pressed && trial.confirm()) {
                    trial.step(jump_held, dt);
                }
                Beat::Breathing(ride, trial)
            }
            Beat::RidingFar(mut ride, mut amount) => {
                ride.advance_far(actor, origin, &mut amount, dt)?;
                if amount == 1.0 {
                    ride.swing.velocity = 0.5;
                    ride.swing.advance(dt);
                    Beat::Docking(ride, 0)
                } else {
                    Beat::RidingFar(ride, amount)
                }
            }
            Beat::Docking(mut ride, age) => {
                // Disembarking starts from an upright gondola.
                if age == 33 {
                    ride.swing = Swing::UPRIGHT;
                    ride.place_rider(actor, origin)?;
                    Beat::FarDock(ride)
                } else {
                    ride.place_rider(actor, origin)?;
                    ride.swing.advance(dt);
                    Beat::Docking(ride, age + 1)
                }
            }
            unchanged => unchanged,
        };
        Some(())
    }

    pub(crate) fn reset(&mut self) {
        self.beat = Beat::Idle;
        self.jump_held = false;
    }

    fn offset(actor: NormalLocomotion, at: i32) -> f32 {
        (i64::from(actor.horizontal.position()) - i64::from(at)) as f32
            + actor.horizontal.remainder()
    }

    fn accelerate(actor: &mut NormalLocomotion, to: f32, dt: f32) {
        actor.horizontal_speed += (to - actor.horizontal_speed).clamp(-1000.0 * dt, 1000.0 * dt);
    }

    pub(crate) fn facing(self) -> Option<i32> {
        match self.beat {
            Beat::Disembarking(_, walk) | Beat::SteppingBack(_, walk) => Some(walk.direction),
            Beat::OnShore(_) => Some(1),
            Beat::Finished(_) => Some(-1),
            _ => None,
        }
    }

    pub(crate) fn prepare(&mut self, actor: &mut NormalLocomotion, dt: f32) {
        if let Beat::Disembarking(_, walk) | Beat::SteppingBack(_, walk) = &mut self.beat {
            walk.prepare(actor, dt);
        }
        if let Beat::Walking { first: true } = self.beat {
            if actor.horizontal_speed != 0.0 {
                let direction = -Self::offset(*actor, self.destination).signum();
                Self::accelerate(actor, direction * 64.0, dt);
            }
            self.beat = Beat::Walking { first: false };
        }
        if let Beat::SteppingAside { braking } = &mut self.beat {
            let at = self.station - 16;
            *braking |= Self::offset(*actor, at) <= 2.0;
            if *braking {
                Self::accelerate(actor, 0.0, dt);
            }
        }
    }

    pub(crate) fn after_move(
        &mut self,
        actor: &mut NormalLocomotion,
        from: NormalLocomotion,
        grounded: bool,
        dt: f32,
    ) {
        match self.beat {
            Beat::Walking { .. } => {
                if Self::walk_to(actor, from, self.destination, dt) {
                    self.beat = Beat::Parked;
                }
            }
            Beat::SteppingAside { braking: false } => Self::accelerate(actor, -64.0, dt),
            Beat::SteppingAside { braking: true } if actor.horizontal_speed == 0.0 => {
                self.beat = Beat::Aside;
            }
            Beat::Boarding => {
                if Self::walk_to(actor, from, self.station - 7, dt) {
                    self.beat = Beat::Departure;
                }
            }
            Beat::Disembarking(ride, walk) => {
                if walk.after_move(actor, grounded, dt) {
                    self.beat = Beat::OnShore(ride);
                }
            }
            Beat::SteppingBack(ride, walk) => {
                if walk.after_move(actor, grounded, dt) {
                    self.beat = Beat::Finished(ride);
                }
            }
            _ => {}
        }
    }

    fn walk_to(actor: &mut NormalLocomotion, from: NormalLocomotion, x: i32, dt: f32) -> bool {
        let old = Self::offset(from, x);
        let new = Self::offset(*actor, x);
        if old * new <= 0.0 {
            actor.horizontal_speed = 0.0;
            true
        } else {
            Self::accelerate(actor, -new.signum() * 64.0, dt);
            false
        }
    }
}

#[derive(Clone, Copy)]
struct DockWalk {
    target: i32,
    direction: i32,
    braking: bool,
}

impl DockWalk {
    fn new(ride: Ride, room_x: i32, offset: i32, direction: i32) -> Option<Self> {
        Some(Self {
            target: room_x.checked_add(ride.car[0])?.checked_add(offset)?,
            direction,
            braking: false,
        })
    }

    fn prepare(&mut self, actor: &mut NormalLocomotion, dt: f32) {
        let remain = -GondolaScene::offset(*actor, self.target) * self.direction as f32;
        self.braking |= remain <= 2.0;
        // Outside the braking band, integrate the previous speed first.
        if self.braking {
            GondolaScene::accelerate(actor, 0.0, dt);
        }
    }

    fn after_move(self, actor: &mut NormalLocomotion, grounded: bool, dt: f32) -> bool {
        if self.braking {
            grounded && actor.horizontal_speed == 0.0
        } else {
            GondolaScene::accelerate(actor, self.direction as f32 * 64.0, dt);
            false
        }
    }
}

#[derive(Clone, Copy)]
struct RailPath {
    start: [i32; 2],
    half_span: [f32; 2],
    half_length: f32,
}

impl RailPath {
    fn new(start: [i32; 2], end: [i32; 2]) -> Option<Self> {
        for [x, y] in [start, end] {
            x.checked_sub(32)?;
            x.checked_add(32)?;
            y.checked_add(8)?;
        }
        let half_span = [
            end[0].checked_sub(start[0])? as f32 * 0.5,
            end[1].checked_sub(start[1])? as f32 * 0.5,
        ];
        let half_length = half_span[0].hypot(half_span[1]);
        (half_length > 0.0).then_some(Self {
            start,
            half_span,
            half_length,
        })
    }
}

#[derive(Clone, Copy)]
struct Swing {
    angle: f32,
    velocity: f32,
}

impl Swing {
    const UPRIGHT: Self = Self {
        angle: 0.0,
        velocity: 0.0,
    };

    fn advance(&mut self, dt: f32) {
        let outward = self.angle * self.velocity > 0.0;
        let outside = self.angle.abs() > 0.25;
        let accel = match (outward, outside) {
            (true, true) => 4.0,
            (true, false) => 2.0,
            (false, true) => 3.0,
            (false, false) => 1.5,
        };
        // Restore toward upright more strongly when swinging farther away.
        if self.angle != 0.0 {
            self.velocity -= self.angle.signum() * accel * dt;
        }
        self.angle += self.velocity * dt;
        if self.angle.abs() < 0.02 && self.velocity.abs() < 0.2 {
            self.angle = 0.0;
            self.velocity = 0.0;
        }
    }
}

#[derive(Clone, Copy)]
struct Ride {
    path: RailPath,
    car: [i32; 2],
    distance: f32,
    speed: f32,
    swing: Swing,
    rider_offset: f32,
    carried_remainder: [f32; 2],
}

impl Ride {
    fn new(path: RailPath, actor: NormalLocomotion, origin: [i32; 2], dt: f32) -> Self {
        let mut swing = Swing {
            angle: 0.0,
            velocity: 1.0,
        };
        swing.advance(dt);
        Self {
            path,
            car: path.start,
            distance: 0.0,
            speed: 32.0,
            swing,
            rider_offset: (i64::from(actor.horizontal.position())
                - i64::from(origin[0])
                - i64::from(path.start[0])) as f32,
            carried_remainder: [
                actor.horizontal.remainder(),
                actor.vertical.axis.remainder(),
            ],
        }
    }

    fn floor(self) -> SolidRect {
        let [x, y] = self.car;
        SolidRect {
            left: x - 32,
            right: x + 32,
            top: y,
            bottom: y + 8,
        }
    }

    fn advance(&mut self, actor: &mut NormalLocomotion, origin: [i32; 2], dt: f32) -> Option<bool> {
        self.speed = (self.speed + 120.0 * dt).min(64.0);
        self.distance = (self.distance + self.speed * dt).min(self.path.half_length);
        let along = self.distance / self.path.half_length;
        for i in 0..2 {
            self.car[i] =
                self.path.start[i].checked_add((self.path.half_span[i] * along).floor() as i32)?;
        }
        self.place_rider(actor, origin)?;
        // The carried pose uses the angle from the previous swing update.
        self.swing.advance(dt);
        Some(self.distance == self.path.half_length)
    }

    fn advance_far(
        &mut self,
        actor: &mut NormalLocomotion,
        origin: [i32; 2],
        amount: &mut f32,
        dt: f32,
    ) -> Option<()> {
        // Keep the f32 accumulator in the second half of the full rail.
        // Resetting distance at the midpoint changes some pixel boundaries.
        *amount = (*amount + (64.0 / (2.0 * self.path.half_length)) * dt).min(1.0);
        for (i, room_origin) in origin.into_iter().enumerate() {
            let from = room_origin.checked_add(self.path.start[i])? as f32;
            let position = (from + 2.0 * self.path.half_span[i] * *amount).floor();
            if !(-2_147_483_648.0..2_147_483_648.0).contains(&position) {
                return None;
            }
            let local = (position as i32).checked_sub(room_origin)?;
            if i == 0 {
                local.checked_sub(32)?;
                local.checked_add(32)?;
            } else {
                local.checked_add(8)?;
            }
            self.car[i] = local;
        }
        self.place_rider(actor, origin)
    }

    fn place_rider(&self, actor: &mut NormalLocomotion, origin: [i32; 2]) -> Option<()> {
        let (sin, cos) = self.swing.angle.sin_cos();
        // The rider rotates around the hanger, 52 px above the parked floor.
        let [x, y] = [
            origin[0].checked_add(self.car[0])? as f32 + (self.rider_offset * cos - 52.0 * sin),
            origin[1].checked_add(self.car[1])? as f32
                + (self.rider_offset * sin + 52.0 * (cos - 1.0)),
        ];
        let axis = |position: f32, carry| {
            let whole = position.round_ties_even();
            if !(-2_147_483_648.0..2_147_483_648.0).contains(&whole) {
                return None;
            }
            let mut axis = PixelAxis::new(whole as i32);
            axis.advance((position - whole) + carry)?;
            Some(axis)
        };
        actor.horizontal = axis(x, self.carried_remainder[0])?;
        actor.vertical.axis = axis(y, self.carried_remainder[1])?;
        actor.horizontal_speed = 0.0;
        actor.vertical.speed = 0.0;
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        map::Map,
        room_run::{DashButtons, GripInput, LifecycleEvent, RoomInput, RoomRun},
        vertical::NormalVertical,
    };

    // Synthetic flat platforms and a short horizontal rail. Exercise the
    // real room input path without needing installed content or a save.
    fn test_map() -> Map<'static> {
        let node = |name, attributes, children| Node {
            name,
            attributes,
            children,
        };
        let position = |x| vec![("x", Value::Short(x)), ("y", Value::Byte(120))];
        let destination = node("node", position(448), vec![]);
        let car = node("gondola", position(96), vec![destination]);
        let mut rows = vec![String::new(); 16];
        rows[15] = format!("{}{}{}", "1".repeat(8), "0".repeat(52), "1".repeat(20));
        let ground = node(
            "solids",
            vec![("innerText", Value::Text(rows.join("\n").into()))],
            vec![],
        );
        let level = node(
            "level",
            vec![
                ("name", Value::Text("lvl_d-10".into())),
                ("x", Value::Byte(0)),
                ("y", Value::Byte(0)),
                ("width", Value::Short(640)),
                ("height", Value::Byte(160)),
            ],
            vec![node("entities", vec![], vec![car]), ground],
        );
        Map {
            name: "4-GoldenRidge",
            root: node("Map", vec![], vec![node("levels", vec![], vec![level])]),
        }
    }

    #[test]
    fn guided_ride_requires_fresh_presses_and_earned_progress_before_both_walks() {
        use GondolaPhase::*;
        let map = test_map();
        let actor = NormalLocomotion {
            horizontal: PixelAxis::new(50),
            horizontal_speed: 0.0,
            vertical: NormalVertical::new(PixelAxis::new(120), 0.0),
        };
        let mut run = RoomRun::load(&map, "lvl_d-10", actor).unwrap();
        run.enable_ordinary_dash();
        let step = |r: &mut RoomRun, jump_held| {
            let (row, event) = r
                .step_with_dash_buttons_lifecycle(
                    &map,
                    RoomInput {
                        direction: crate::movement::Direction::Neutral,
                        jump_held,
                    },
                    GripInput::default(),
                    DashButtons::default(),
                )
                .unwrap();
            assert_eq!(event, LifecycleEvent::Active);
            assert!(!row.left_bounds && row.side_exit.is_none());
        };
        let until = |r: &mut RoomRun, phase| {
            for _ in 0..500 {
                if r.gondola_phase() == phase {
                    return;
                }
                step(r, r.gondola_phase() == Riding);
            }
            panic!("expected {phase:?}, got {:?}", r.gondola_phase());
        };
        for phase in [Waiting, Aside, Departure] {
            until(&mut run, phase);
            assert!(run.gondola_cue());
        }
        until(&mut run, Center);
        step(&mut run, true);
        assert_eq!(run.gondola_phase(), Center, "carried rail hold");
        let parked = run.actor;
        let floor = run.gondola_floor_marker();
        step(&mut run, false);
        step(&mut run, true);
        assert_eq!(run.gondola_phase(), Breathing);
        assert!(!run.gondola_cue());
        for age in 1..=90 {
            // Press on the update that first shows the full guide, then hold.
            step(&mut run, age >= 44);
            let v = run.gondola_breath_view().unwrap();
            assert_eq!(v.ready_for_jump, age >= 44);
            assert_eq!(v.feather, 0.0);
        }
        step(&mut run, false);
        step(&mut run, true);
        for _ in 0..17 {
            step(&mut run, false);
            assert_eq!(run.gondola_breath_view().unwrap().feather, 0.0);
        }
        step(&mut run, true);
        assert!(run.gondola_breath_view().unwrap().feather < 0.0);
        let mut last = 0.0;
        for _ in 0..6000 {
            let view = run.gondola_breath_view().unwrap();
            if run.gondola_phase() == BreathComplete {
                break;
            }
            assert!(!run.gondola_cue());
            let rise = view.feather + (view.feather - last) * 13.0 > view.target_center;
            last = view.feather;
            step(&mut run, rise);
            assert_eq!(run.actor, parked);
            assert_eq!(run.gondola_floor_marker(), floor);
        }
        assert_eq!(run.gondola_breath_view().unwrap().progress, 1.0);
        for phase in [BreathComplete, FarDock, OnShore] {
            until(&mut run, phase);
            for _ in 0..15 {
                step(&mut run, false);
                assert_eq!(run.gondola_phase(), phase);
            }
            assert!(run.gondola_cue());
            assert!(!run.gondola_cue());
        }
        until(&mut run, Finished);
        assert!(run.gondola_breath_view().is_none());
        assert!(!run.gondola_cue());
    }
}
