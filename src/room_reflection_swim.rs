//! Standalone Reflection preview. Only the neutral descent and rise after
//! a running jump into the first pool are qualified. Normal movement owns
//! both approaches, the exits and the rebound. The first westbound crush
//! crossing uses the same player and the existing moving-solid carry.
use super::{
    carry_solid_rider, room_bounds, CollisionProbe, DashButtons, Direction, GripInput,
    LifecycleEvent, LocomotionTick, Map, NormalLocomotion, NormalVertical, PixelAxis, RoomInput,
    RoomRun, RoomTick, SolidRect, TerrainError, REFERENCE_DT,
};
use crate::room_water::{RoomWater, StandingWaterProbe};

const UNSUPPORTED: TerrainError = TerrainError("unsupported Reflection swim approach or input");
const REENTRY: TerrainError = TerrainError("Reflection preview ends on returning to water");

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    Bank,
    Approach,
    Swimming { corrected: bool },
    Leaving,
    Ordinary,
    Stopped,
}

// A single return is possible after settling back on the original bank.
// A walk-off, coyote jump or interrupted flight cannot arm it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BankJump {
    Waiting,
    Supported,
    Airborne,
}

const TRAVEL: TerrainError = TerrainError("unsupported Reflection crush travel or player contact");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Leg {
    Out,
    Back,
    Home,
}

// Only the first westbound attack. Continuous motion and the rounded
// collision body are distinct, including on the turn against the wall.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SwimMode {
    OpeningRoom,
    OnwardPreview,
}

#[derive(Clone, Copy, Debug)]
struct Travel {
    home: i32,
    axis: PixelAxis,
    speed: f32,
    leg: Leg,
    delay: u8,
    hitstop: u8,
    side: bool,
}

// A one-way edge or a ride on the crush block cannot qualify a bank.
fn full_terrain_support(run: &RoomRun) -> bool {
    let left = run.actor.horizontal.position() - run.bounds.left;
    let feet = run.actor.vertical.axis.position() - run.bounds.top;
    left >= 4
        && left <= run.bounds.right - run.bounds.left - 4
        && (left - 4..left + 4).all(|px| run.collision.terrain.overlaps(px, feet, px + 1, feet + 1))
}

impl Travel {
    fn start(run: &RoomRun, body: SolidRect) -> Option<Self> {
        let actor = run.actor;
        let barriers = run.collision.reflection_barriers()?;
        if body.left < 4
            || body.top < 11
            || actor.horizontal.position() - run.bounds.left != body.left - 4
            || actor.vertical.axis.position() - run.bounds.top != body.top + 5
            || actor.horizontal.remainder() != 0.0
            || actor.horizontal_speed != -120.0
            || actor.vertical.speed != -120.0
            || body.right > run.bounds.right - run.bounds.left
            || body.bottom > run.bounds.bottom - run.bounds.top
            || run.collision.reflection_wall(body)
            || !barriers.iter().all(|b| {
                b.intact
                    && b.rect.left >= 0
                    && b.rect.right < body.left
                    && b.rect.right - b.rect.left >= 8
                    && b.rect.top < body.bottom
                    && b.rect.bottom > body.top
            })
        {
            return None;
        }
        let home = run.bounds.left.checked_add(body.left)?;
        Some(Self {
            home,
            axis: PixelAxis::new(home),
            speed: 0.0,
            leg: Leg::Out,
            delay: 24,
            hitstop: 0,
            side: false,
        })
    }

    fn pause(
        &mut self,
        run: &RoomRun,
        input: RoomInput,
        grip: GripInput,
        buttons: DashButtons,
    ) -> Result<Option<RoomTick>, TerrainError> {
        // No re-attack, active side steering or jump lift off a moving
        // top. After a full drop to independent tiles the actor can jump
        // without waiting for the block to finish its return.
        if buttons != DashButtons::default()
            || grip != GripInput::default()
            || self.side && input.direction != Direction::Neutral
        {
            return Err(TRAVEL);
        }
        if self.leg == Leg::Home {
            return Ok(None);
        }
        if input.jump_held && !run.previous_jump_held {
            let (body, _) = run.collision.reflection_body().ok_or(TRAVEL)?;
            if self.side
                || self.hitstop != 0
                || run.actor.vertical.speed != 0.0
                || run.actor.vertical.axis.position() - run.bounds.top < body.bottom
                || !full_terrain_support(run)
            {
                return Err(TRAVEL);
            }
        }
        if self.hitstop == 0 {
            return Ok(None);
        }
        self.hitstop -= 1;
        let x = run.actor.horizontal.position();
        let y = run.actor.vertical.axis.position();
        Ok(Some(RoomTick {
            motion: LocomotionTick {
                before_move_grounded: blocked(run, CollisionProbe::Ground, x, y + 1),
                jumped: false,
                blocked_x: false,
                blocked_y: false,
            },
            side_exit: None,
            left_bounds: false,
        }))
    }

    fn advance(&mut self, run: &mut RoomRun, direction: Direction) -> Option<()> {
        if self.leg == Leg::Home {
            return Some(());
        }
        if self.delay != 0 {
            self.delay -= 1;
            return Some(());
        }
        let (from, true) = run.collision.reflection_body()? else {
            return None;
        };
        if self.axis.position().checked_sub(run.bounds.left)? != from.left {
            return None;
        }
        let returning = self.leg == Leg::Back;
        let (accel, max) = if returning {
            (160.0, 60.0)
        } else {
            (500.0, 240.0)
        };
        self.speed = (self.speed + accel * REFERENCE_DT).min(max);
        // Accumulate the outbound subpixels just like the actor. The
        // absolute f32 return target fits the measured return checkpoints.
        let distance = self.speed * REFERENCE_DT;
        let delta = if returning {
            let x = self.axis.position() as f32;
            let target = (x + self.axis.remainder() + distance).min(self.home as f32);
            (target - x) - self.axis.remainder()
        } else {
            -distance
        };
        let mut axis = self.axis;
        let step = axis.advance(delta)?.signum();
        let end = axis.position().checked_sub(run.bounds.left)?;
        let mut body = from;
        let mut stopped = false;
        for _ in 0..end.abs_diff(from.left) {
            let next = SolidRect {
                left: body.left + step,
                right: body.right + step,
                ..body
            };
            if next.left < 0 || next.right > run.bounds.right - run.bounds.left {
                return None;
            }
            if run.collision.reflection_wall(next) {
                if returning
                    || run
                        .collision
                        .reflection_barriers()?
                        .iter()
                        .any(|b| b.intact)
                {
                    return None;
                }
                stopped = true;
                break;
            }
            body = next;
        }

        let mut touched = false;
        let mut broken = None;
        for (i, barrier) in run.collision.reflection_barriers()?.iter().enumerate() {
            let r = barrier.rect;
            if !barrier.intact || !r.overlaps(body.left, body.top, body.right, body.bottom) {
                continue;
            }
            if returning || touched {
                return None;
            }
            touched = true;
            // Both observed faces go from four pixels of overlap to
            // eight. Depths five through seven cannot resolve a break.
            match r.right - body.left {
                1..=4 => {}
                8 if r.right - from.left == 4 => broken = Some(i),
                _ => return None,
            }
        }

        // The rejected whole pixels do not erase the attempted fraction.
        if stopped {
            axis = PixelAxis::from_snapshot(
                run.bounds.left.checked_add(body.left)?,
                axis.remainder(),
            )?;
        }
        let actor = self.displace(run, direction, from, body)?;
        run.collision.commit_reflection_travel(body, broken)?;
        run.actor.horizontal = actor;
        self.axis = axis;
        if stopped {
            self.leg = Leg::Back;
            self.speed = 0.0;
            self.delay = 25;
        } else if broken.is_some() {
            self.hitstop = 3;
        } else if returning && axis == PixelAxis::new(self.home) {
            self.leg = Leg::Home;
            self.speed = 0.0;
        }
        Some(())
    }

    fn displace(
        &mut self,
        run: &RoomRun,
        direction: Direction,
        from: SolidRect,
        body: SolidRect,
    ) -> Option<PixelAxis> {
        let mut axis = run.actor.horizontal;
        let x = axis.position() - run.bounds.left;
        let y = run.actor.vertical.axis.position() - run.bounds.top;
        let right = x + 4;
        // Test the post-movement standing hull, including the release
        // below the leading face. Reject blocked pushes and compression.
        let shift = if from.supports(x, y) && run.actor.vertical.speed >= 0.0 {
            body.left - from.left
        } else if body.overlaps(x - 4, y - 11, right, y) {
            if self.leg != Leg::Out
                || right > from.left
                || direction != Direction::Neutral
                || run.actor.horizontal_speed != 0.0
            {
                return None;
            }
            self.side = true;
            body.left - right
        } else {
            return Some(axis);
        };
        let carried = carry_solid_rider(&mut axis, x, shift, |next| {
            run.collision
                .blocks_standing(CollisionProbe::Horizontal, next, y)
        })?;
        (carried == x + shift).then_some(axis)
    }
}

pub(super) struct Swim {
    mode: SwimMode,
    travel: Option<Travel>,
    bank: [i32; 2],
    first_entry: Option<(i32, PixelAxis)>,
    west_route: bool,
    bank_jump: BankJump,
    water: RoomWater,
    surface: i32,
    phase: Phase,
}

impl RoomRun {
    /// The actual standing obstacle for the standalone Reflection preview.
    pub fn reflection_crush_rectangle(&self) -> Option<[i64; 4]> {
        self.reflection_swim.as_ref()?;
        let (r, _) = self.collision.reflection_body()?;
        let x = i64::from(self.bounds.left);
        let y = i64::from(self.bounds.top);
        Some([
            x + i64::from(r.left),
            y + i64::from(r.top),
            x + i64::from(r.right),
            y + i64::from(r.bottom),
        ])
    }

    /// Opt in on a new standalone room before its first dash-button lifecycle update.
    /// Unsupported water contacts stop the preview. There is no save or transfer.
    pub fn enable_reflection_swim(&mut self, map: &Map<'_>) -> Result<(), TerrainError> {
        self.enable_reflection_mode(map, SwimMode::OpeningRoom)
    }

    /// Opt in to the bounded dry-bank climb and first ordinary upper exit.
    pub fn enable_reflection_onward_preview(&mut self, map: &Map<'_>) -> Result<(), TerrainError> {
        self.enable_reflection_mode(map, SwimMode::OnwardPreview)
    }

    fn enable_reflection_mode(
        &mut self,
        map: &Map<'_>,
        mode: SwimMode,
    ) -> Result<(), TerrainError> {
        if (map.name, self.name.as_str()) != ("6-Reflection", "lvl_00")
            || self.reflection_swim.is_some()
            || self.ordinary_dash.is_none_or(|dash| {
                !dash.charged || dash.active.is_some() || dash.button_buffer != 0.0
            })
            || self.ended
            || self
                .collision
                .reflection_body()
                .is_none_or(|(_, struck)| struck)
            || self
                .collision
                .reflection_barriers()
                .is_none_or(|blocks| blocks.iter().any(|block| !block.intact))
        {
            return Err(UNSUPPORTED);
        }
        let room = Self::find_room(map, &self.name)?;
        let [x, y] = Self::spawn_at(map, &self.name, 0)?;
        let initial = NormalLocomotion {
            horizontal: PixelAxis::new(x),
            horizontal_speed: 0.0,
            vertical: NormalVertical::new(PixelAxis::new(y), 0.0),
        };
        let water = RoomWater::from_room(room)?;
        let [pool] = water.regions() else {
            return Err(UNSUPPORTED);
        };
        let [left, surface, right, bottom] = pool.bounds();
        if self.actor != initial
            || room_bounds(room)? != self.bounds
            || self.previous_jump_held
            || self.attached()
            || self.collider_height() != 11
            || left < self.bounds.left
            || right > self.bounds.right
            || bottom != self.bounds.bottom
            || y.checked_add(8) != Some(surface)
            || blocked(self, CollisionProbe::Horizontal, x, y)
            || !blocked(self, CollisionProbe::Ground, x, y + 1)
        {
            return Err(UNSUPPORTED);
        }
        self.reflection_swim = Some(Swim {
            mode,
            travel: None,
            water,
            surface,
            phase: Phase::Bank,
            bank: [x, y],
            first_entry: None,
            west_route: false,
            bank_jump: BankJump::Waiting,
        });
        Ok(())
    }

    pub(super) fn step_reflection_swim(
        &mut self,
        map: &Map<'_>,
        input: RoomInput,
        grip: GripInput,
        buttons: DashButtons,
    ) -> Result<(RoomTick, LifecycleEvent), TerrainError> {
        if (map.name, self.name.as_str()) != ("6-Reflection", "lvl_00")
            || self
                .reflection_swim
                .as_ref()
                .is_none_or(|swim| swim.phase == Phase::Stopped)
        {
            return Err(UNSUPPORTED);
        }
        let mut swim = self.reflection_swim.take().ok_or(UNSUPPORTED)?;
        let mut error = None;
        // Use the same lifecycle callback slot as ordinary dash. A swim tick
        // replaces only that callback and never advances the world twice.
        let result = self.advance_lifecycle(
            map,
            input,
            grip,
            buttons.ordinary.pressed,
            |run, input, grip| match swim.step(run, input, grip, buttons) {
                Ok(row) => Some(row),
                Err(reason) => {
                    error = Some(reason);
                    None
                }
            },
        );
        let result = match (error, result) {
            (Some(reason), _) | (_, Err(reason)) => Err(reason),
            (None, Ok((row, LifecycleEvent::Active)))
                if !row.left_bounds
                    && (row.side_exit.is_none() || swim.qualified_up(self, row)) =>
            {
                Ok((row, LifecycleEvent::Active))
            }
            _ => Err(UNSUPPORTED),
        };
        if result.is_err() {
            swim.phase = Phase::Stopped;
        }
        self.reflection_swim = Some(swim);
        result
    }
}

fn blocked(run: &RoomRun, probe: CollisionProbe, x: i32, y: i32) -> bool {
    !run.bounds.contains(x, y)
        || run
            .collision
            .blocks_standing(probe, x - run.bounds.left, y - run.bounds.top)
}

impl Swim {
    fn qualified_up(&self, run: &RoomRun, row: RoomTick) -> bool {
        self.mode == SwimMode::OnwardPreview
            && self.west_route
            && self.phase == Phase::Ordinary
            && self.travel.as_ref().is_some_and(|t| t.leg == Leg::Home)
            && !row.left_bounds
            && row.side_exit == Some(super::SideExit::Up)
            && run.actor.horizontal.position().checked_sub(run.bounds.left) == Some(164)
            && run
                .side_neighbor(super::SideExit::Up)
                .is_some_and(|(name, _)| name == "lvl_01")
            && self.probe(run.actor) == Ok(StandingWaterProbe::ShiftedMiss)
    }

    fn probe(&self, actor: NormalLocomotion) -> Result<StandingWaterProbe, TerrainError> {
        self.water
            .probe_standing(actor.horizontal.position(), actor.vertical.axis.position())
    }

    fn step(
        &mut self,
        run: &mut RoomRun,
        input: RoomInput,
        grip: GripInput,
        buttons: DashButtons,
    ) -> Result<RoomTick, TerrainError> {
        // The separate onward preview uses ordinary movement only on the
        // dry western approach after the crusher has returned Home.
        let x = run.actor.horizontal.position();
        let y = run.actor.vertical.axis.position();
        let shaft_departure = self.west_route
            && buttons.crouch == Default::default()
            && y <= run.bounds.top + 112
            && x - run.bounds.left <= 181;
        if self.mode == SwimMode::OnwardPreview
            && self.phase == Phase::Ordinary
            && self.travel.as_ref().is_some_and(|t| t.leg == Leg::Home)
            && (buttons == DashButtons::default() || shaft_departure)
        {
            if !self.west_route
                && grip.held
                && grip.motion == super::ClimbMotion::Up
                && input.direction == Direction::Left
                && !input.jump_held
                && x - run.bounds.left <= 132
                && full_terrain_support(run)
                && blocked(run, CollisionProbe::Horizontal, x - 1, y)
            {
                self.west_route = true;
            }

            if self.west_route {
                if x - run.bounds.left > 200
                    || run.collider_height() != 11
                    || !run.in_bounds()
                    || run.ended
                {
                    return Err(TRAVEL);
                }
                let row = run
                    .step_dash_button(input, grip, false, Some(buttons))
                    .ok_or(TRAVEL)?;
                if row.left_bounds
                    || (row.side_exit.is_some() && !self.qualified_up(run, row))
                    || self.probe(run.actor)? != StandingWaterProbe::ShiftedMiss
                {
                    return Err(TRAVEL);
                }
                return Ok(row);
            }
        }
        if self.phase == Phase::Stopped
            || run.attached()
            || run.collider_height() != 11
            || run.ended
            || !run.in_bounds()
            || run.horizontal_handoff.is_some()
            || run.up_handoff.is_some()
            || run.down_handoff.is_some()
        {
            return Err(UNSUPPORTED);
        }
        let unassisted = grip == GripInput::default()
            && buttons == DashButtons::default()
            && run
                .ordinary_dash
                .is_some_and(|d| d.charged && d.active.is_none() && d.button_buffer == 0.0);
        if self.phase != Phase::Ordinary && !unassisted {
            return Err(UNSUPPORTED);
        }
        let fresh = input.jump_held && !run.previous_jump_held;
        let quiet = input.direction == Direction::Neutral && !input.jump_held;
        match self.phase {
            Phase::Bank if !(quiet || fresh && input.direction == Direction::Right) => {
                return Err(UNSUPPORTED)
            }
            Phase::Approach if fresh || input.direction != Direction::Right => {
                return Err(UNSUPPORTED)
            }
            Phase::Swimming { corrected } => {
                if input.direction != Direction::Neutral || input.jump_held != fresh {
                    return Err(UNSUPPORTED);
                }
                return self.swim(run, fresh, corrected);
            }
            Phase::Leaving if !quiet => return Err(UNSUPPORTED),
            _ => {}
        }

        if let Some(travel) = &mut self.travel {
            if let Some(paused) = travel.pause(run, input, grip, buttons)? {
                return Ok(paused);
            }
        }
        let row = run
            .step_dash_button(input, grip, false, Some(buttons))
            .ok_or(UNSUPPORTED)?;
        if run.collider_height() != 11
            || run.attached()
            || row.left_bounds
            || row.side_exit.is_some()
        {
            return Err(UNSUPPORTED);
        }
        if let Some(travel) = &mut self.travel {
            travel.advance(run, input.direction).ok_or(TRAVEL)?;
        } else if let Some((body, true)) = run.collision.reflection_body() {
            self.travel = Some(Travel::start(run, body).ok_or(TRAVEL)?);
        }
        if self.phase == Phase::Ordinary && self.first_entry.is_some() {
            self.track_bank_jump(run, row.motion, input, fresh, unassisted);
        }
        // The first wet sample belongs to the completed ordinary movement.
        // In particular, keep both axes and defer acceleration until next time.
        match self.probe(run.actor)? {
            StandingWaterProbe::ShiftedMiss => match self.phase {
                Phase::Bank if fresh && row.motion.before_move_grounded && row.motion.jumped => {
                    self.phase = Phase::Approach
                }
                Phase::Bank if fresh || !row.motion.before_move_grounded => {
                    return Err(UNSUPPORTED)
                }
                Phase::Approach
                    if row.motion.blocked_x || row.motion.blocked_y || row.motion.jumped =>
                {
                    return Err(UNSUPPORTED)
                }
                Phase::Leaving => self.phase = Phase::Ordinary,
                _ => {}
            },
            StandingWaterProbe::BothOverlap
                if !row.motion.jumped
                    && !row.motion.blocked_x
                    && !row.motion.blocked_y
                    && !input.jump_held
                    && run.actor.horizontal_speed == 90.0
                    && run.actor.vertical.speed == 160.0
                    && self.surface.checked_add(9) == Some(run.actor.vertical.axis.position()) =>
            {
                // Both flights must hit the same water column at the same
                // depth, including signed vertical carry. The horizontal
                // fraction belongs to this launch and must not be restored.
                let contact = (run.actor.horizontal.position(), run.actor.vertical.axis);
                match self.phase {
                    Phase::Approach => self.first_entry = Some(contact),
                    Phase::Ordinary
                        if self.bank_jump == BankJump::Airborne
                            && self.first_entry == Some(contact) =>
                    {
                        self.first_entry = None
                    }
                    Phase::Ordinary => return Err(REENTRY),
                    _ => return Err(UNSUPPORTED),
                }
                run.actor.vertical.speed *= 0.5;
                self.phase = Phase::Swimming { corrected: false };
            }
            StandingWaterProbe::BothOverlap if self.phase == Phase::Ordinary => {
                return Err(REENTRY)
            }
            _ => return Err(UNSUPPORTED),
        }
        Ok(row)
    }

    fn track_bank_jump(
        &mut self,
        run: &RoomRun,
        motion: LocomotionTick,
        input: RoomInput,
        fresh: bool,
        unassisted: bool,
    ) {
        let previous = self.bank_jump;
        self.bank_jump = BankJump::Waiting;
        if !unassisted || motion.blocked_x || motion.blocked_y {
            return;
        }
        if input.direction == Direction::Right {
            let launched = previous == BankJump::Supported
                && fresh
                && motion.before_move_grounded
                && motion.jumped;
            let flying = previous == BankJump::Airborne
                && !fresh
                && !motion.before_move_grounded
                && !motion.jumped;
            if launched || flying {
                self.bank_jump = BankJump::Airborne;
            }
            return;
        }

        let [x, y] = self.bank;
        if input.direction == Direction::Neutral
            && !input.jump_held
            && motion.before_move_grounded
            && !motion.jumped
            && run.actor.horizontal.position() == x
            && run.actor.horizontal_speed == 0.0
            && run.actor.vertical.axis == PixelAxis::new(y)
            && run.actor.vertical.speed == 0.0
            && full_terrain_support(run)
        {
            self.bank_jump = BankJump::Supported;
        }
    }

    fn swim(
        &mut self,
        run: &mut RoomRun,
        jump: bool,
        corrected: bool,
    ) -> Result<RoomTick, TerrainError> {
        let mut actor = run.actor;
        if self.probe(actor)? != StandingWaterProbe::BothOverlap {
            return Err(UNSUPPORTED);
        }
        let change = 600.0 * REFERENCE_DT;
        actor.horizontal_speed = (actor.horizontal_speed - change).max(0.0);
        actor.vertical.speed = (actor.vertical.speed - change).max(-60.0);

        if jump {
            // Only the two measured surface corrections may be replaced by
            // a fresh Jump. Quantize a copy without consuming signed carry.
            let mut coast = actor.vertical.axis;
            if actor.horizontal_speed != 0.0
                || coast.advance(actor.vertical.speed * REFERENCE_DT) != Some(-1)
                || self.surface.checked_add(8) != Some(coast.position())
            {
                return Err(UNSUPPORTED);
            }
            actor.vertical.start_held_rise(-105.0);
        }
        if actor.integrate_velocity(REFERENCE_DT, |probe, x, y| blocked(run, probe, x, y))
            != Some((false, false))
        {
            return Err(UNSUPPORTED);
        }
        match (jump, self.probe(actor)?) {
            (true, StandingWaterProbe::ShiftedMiss) => self.phase = Phase::Leaving,
            (false, StandingWaterProbe::BothOverlap) => {}
            (false, StandingWaterProbe::ShiftedMiss) if !corrected => {
                // The single reverse pixel is a separate exact correction.
                let axis = actor.vertical.axis;
                let y = axis.position().checked_add(1).ok_or(UNSUPPORTED)?;
                if blocked(run, CollisionProbe::Down, actor.horizontal.position(), y) {
                    return Err(UNSUPPORTED);
                }
                actor.vertical.axis =
                    PixelAxis::from_snapshot(y, axis.remainder()).ok_or(UNSUPPORTED)?;
                actor.vertical.speed = 0.0;
                if self.probe(actor)? != StandingWaterProbe::BothOverlap {
                    return Err(UNSUPPORTED);
                }
                self.phase = Phase::Swimming { corrected: true };
            }
            _ => return Err(UNSUPPORTED),
        }
        run.actor = actor;
        run.previous_jump_held = jump;
        Ok(RoomTick {
            motion: LocomotionTick {
                before_move_grounded: false,
                jumped: jump,
                blocked_x: false,
                blocked_y: false,
            },
            left_bounds: false,
            side_exit: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        climb::ClimbMotion,
        map::{Node, Value},
        room_run::DashInput,
    };

    fn node(
        name: &'static str,
        fields: &[(&'static str, i32)],
        children: Vec<Node<'static>>,
    ) -> Node<'static> {
        Node {
            name,
            attributes: fields.iter().map(|&(k, v)| (k, Value::Int(v))).collect(),
            children,
        }
    }

    // A synthetic pool with one flat bank and no other entities.
    fn pool() -> Map<'static> {
        let mut floor = node("solids", &[], vec![]);
        floor.attributes.push((
            "innerText",
            Value::Text(("\n".repeat(10) + "1111111111").into()),
        ));
        let player = node("player", &[("x", 64), ("y", 80)], vec![]);
        let water = node(
            "water",
            &[("x", 0), ("y", 88), ("width", 224), ("height", 96)],
            vec![],
        );
        let mut entities = vec![player, water];
        // Keep the required body and barriers off the short water-only test
        // course. The separate track fixture substitutes its moving route.
        add_crush_entities(&mut entities, 208, 120, [168, 188], 120, 32);
        let mut room = node(
            "level",
            &[("x", -96), ("y", 40), ("width", 240), ("height", 184)],
            vec![floor, node("entities", &[], entities)],
        );
        room.attributes.push(("name", Value::Text("lvl_00".into())));
        Map {
            name: "6-Reflection",
            root: node("Map", &[], vec![node("levels", &[], vec![room])]),
        }
    }

    fn add_crush_entities(
        entities: &mut Vec<Node<'static>>,
        left: i32,
        top: i32,
        barriers: [i32; 2],
        barrier_top: i32,
        barrier_height: i32,
    ) {
        let mut body = node(
            "crushBlock",
            &[
                ("id", 32),
                ("x", left),
                ("y", top),
                ("width", 32),
                ("height", 32),
            ],
            vec![],
        );
        body.attributes.push(("axes", Value::Text("Both".into())));
        entities.push(body);
        for x in barriers {
            let mut barrier = node(
                "dashBlock",
                &[
                    ("x", x),
                    ("y", barrier_top),
                    ("width", 16),
                    ("height", barrier_height),
                ],
                vec![],
            );
            barrier.attributes.push(("canDash", Value::Bool(false)));
            entities.push(barrier);
        }
    }

    fn start(map: &Map<'_>) -> RoomRun {
        let [x, y] = RoomRun::spawn_at(map, "lvl_00", 0).unwrap();
        let actor = NormalLocomotion {
            horizontal: PixelAxis::new(x),
            horizontal_speed: 0.0,
            vertical: NormalVertical::new(PixelAxis::new(y), 0.0),
        };
        let mut run = RoomRun::load(map, "lvl_00", actor).unwrap();
        run.enable_ordinary_dash();
        run.enable_buffered_jump();
        run.enable_spike_respawn(map).unwrap();
        run.enable_dash_blocks(map).unwrap();
        run
    }

    fn step(
        run: &mut RoomRun,
        map: &Map<'_>,
        direction: Direction,
        jump_held: bool,
    ) -> Result<RoomTick, TerrainError> {
        let (row, event) = run.step_with_dash_buttons_lifecycle(
            map,
            RoomInput {
                direction,
                jump_held,
            },
            GripInput::default(),
            DashButtons::default(),
        )?;
        assert_eq!(event, LifecycleEvent::Active);
        Ok(row)
    }

    fn enter(map: &Map<'_>) -> RoomRun {
        let mut run = start(map);
        run.enable_reflection_swim(map).unwrap();
        let mut control = start(map);
        for i in 0..60 {
            let hold = i == 0 || run.actor.vertical.speed == -105.0;
            let row = step(&mut run, map, Direction::Right, hold).unwrap();
            assert_eq!(
                row,
                step(&mut control, map, Direction::Right, hold).unwrap()
            );
            if run.actor != control.actor {
                assert_eq!(control.actor.vertical.speed, 160.0);
                assert_eq!(run.actor.vertical.speed, 80.0);
                let mut expected = control.actor;
                expected.vertical.speed *= 0.5;
                assert_eq!(run.actor, expected);
                return run;
            }
        }
        panic!("no ingress");
    }

    fn surface(map: &Map<'_>) -> RoomRun {
        let mut run = enter(map);
        for _ in 0..24 {
            step(&mut run, map, Direction::Neutral, false).unwrap();
            let water = run.reflection_swim.as_ref().unwrap();
            if run.actor.vertical.speed < 0.0
                && run.actor.vertical.axis.position() == water.surface + 9
            {
                return run;
            }
        }
        panic!("no surface");
    }

    #[test]
    fn only_a_fresh_indexed_start_is_eligible() {
        let mut map = pool();
        let mut run = start(&map);
        map.name = "6H-Reflection";
        assert_eq!(run.enable_reflection_swim(&map), Err(UNSUPPORTED));
        map.name = "6-Reflection";
        run.actor.horizontal.advance(0.125).unwrap();
        assert_eq!(run.enable_reflection_swim(&map), Err(UNSUPPORTED));
        let mut run = start(&map);
        run.enable_reflection_swim(&map).unwrap();
        assert_eq!(run.enable_reflection_swim(&map), Err(UNSUPPORTED));
    }

    #[test]
    fn setup_rejects_missing_or_spent_crush_components() {
        let mut missing_body = pool();
        missing_body.root.children[0].children[0].children[1]
            .children
            .retain(|node| node.name != "crushBlock");
        let mut run = start(&missing_body);
        assert_eq!(run.dash_block_rectangles().count(), 2);
        assert_eq!(run.enable_reflection_swim(&missing_body), Err(UNSUPPORTED));
        assert!(run.reflection_crush_rectangle().is_none());
        assert!(step(&mut run, &missing_body, Direction::Neutral, false).is_ok());

        let mut missing_barrier = pool();
        missing_barrier.root.children[0].children[0].children[1]
            .children
            .pop();
        let mut run = start(&missing_barrier);
        assert_eq!(run.dash_block_rectangles().count(), 1);
        assert_eq!(
            run.enable_reflection_swim(&missing_barrier),
            Err(UNSUPPORTED)
        );
        assert!(run.reflection_crush_rectangle().is_none());

        let map = pool();
        let mut run = start(&map);
        run.ordinary_dash.as_mut().unwrap().charged = false;
        assert_eq!(run.enable_reflection_swim(&map), Err(UNSUPPORTED));
    }

    #[test]
    fn unqualified_input_stops_before_wet_motion() {
        let map = pool();
        for (direction, jump) in [(Direction::Right, false), (Direction::Neutral, true)] {
            let mut run = enter(&map);
            let before = run.actor;
            assert_eq!(step(&mut run, &map, direction, jump), Err(UNSUPPORTED));
            assert_eq!(
                step(&mut run, &map, Direction::Neutral, false),
                Err(UNSUPPORTED)
            );
            assert_eq!(run.actor, before);
        }
    }

    #[test]
    fn correction_preserves_carry_and_each_jump_hands_off_once() {
        let map = pool();
        for delayed in [false, true] {
            let mut run = surface(&map);
            if delayed {
                let mut coast = run.actor.vertical.axis;
                assert_eq!(coast.advance(-60.0 * REFERENCE_DT), Some(-1));
                step(&mut run, &map, Direction::Neutral, false).unwrap();
                assert_eq!(run.actor.vertical.axis.position(), coast.position() + 1);
                assert_eq!(
                    run.actor.vertical.axis.remainder().to_bits(),
                    coast.remainder().to_bits()
                );
                assert_eq!(run.actor.vertical.speed, 0.0);
                for _ in 0..2 {
                    step(&mut run, &map, Direction::Neutral, false).unwrap();
                }
            }
            let mut axis = run.actor.vertical.axis;
            axis.advance(-105.0 * REFERENCE_DT).unwrap();
            assert!(
                step(&mut run, &map, Direction::Neutral, true)
                    .unwrap()
                    .motion
                    .jumped
            );
            assert_eq!(run.actor.vertical.axis, axis);
            assert!(
                !step(&mut run, &map, Direction::Neutral, false)
                    .unwrap()
                    .motion
                    .jumped
            );
            axis.advance((-105.0 + 900.0 * REFERENCE_DT) * REFERENCE_DT)
                .unwrap();
            assert_eq!(run.actor.vertical.axis, axis);
            let rejection =
                (0..30).find_map(|_| step(&mut run, &map, Direction::Neutral, false).err());
            assert_eq!(rejection, Some(REENTRY));
        }
    }

    fn return_to_support(mut run: RoomRun, map: &Map<'_>) -> RoomRun {
        step(&mut run, map, Direction::Neutral, true).unwrap();
        step(&mut run, map, Direction::Neutral, false).unwrap();
        for _ in 0..10 {
            if run.actor.vertical.speed >= 0.0 {
                break;
            }
            step(&mut run, map, Direction::Left, false).unwrap();
        }
        let mut support = 0;
        for i in 0..80 {
            let dash = DashInput {
                pressed: i == 0,
                held: i == 0,
            };
            let (row, event) = run
                .step_with_dash_buttons_lifecycle(
                    map,
                    RoomInput {
                        direction: Direction::Left,
                        jump_held: false,
                    },
                    GripInput {
                        held: false,
                        motion: ClimbMotion::Up,
                    },
                    DashButtons {
                        ordinary: dash,
                        ..DashButtons::default()
                    },
                )
                .unwrap();
            assert_eq!(event, LifecycleEvent::Active);
            if row.motion.before_move_grounded {
                support += 1;
                if support == 3 {
                    break;
                }
            } else {
                support = 0;
            }
        }
        assert_eq!(support, 3);
        assert_eq!(run.actor.vertical.speed, 0.0);
        assert!(run.ordinary_dash.unwrap().charged);
        run
    }

    #[test]
    fn ordinary_dash_returns_to_support_and_ground_jump_works() {
        let map = pool();
        let mut run = return_to_support(surface(&map), &map);
        let motion = step(&mut run, &map, Direction::Neutral, true)
            .unwrap()
            .motion;
        assert!(motion.before_move_grounded && motion.jumped);
    }

    // Extend the synthetic bank with a back wall. The actor can settle at
    // the original takeoff column by moving left until real contact.
    fn pool_with_wall() -> Map<'static> {
        let mut map = pool();
        let room = &mut map.root.children[0].children[0];
        room.children[0].attributes[0].1 =
            Value::Text(("1111111\n".repeat(10) + "1111111111").into());
        room.children[1].children[0].attributes[0].1 = Value::Int(60);
        map
    }

    fn settle(mut run: RoomRun, map: &Map<'_>) -> RoomRun {
        for _ in 0..20 {
            if step(&mut run, map, Direction::Left, false)
                .unwrap()
                .motion
                .blocked_x
            {
                break;
            }
        }
        step(&mut run, map, Direction::Left, false).unwrap();
        step(&mut run, map, Direction::Neutral, false).unwrap();
        let original = start(map);
        assert_eq!(
            run.actor.horizontal.position(),
            original.actor.horizontal.position()
        );
        assert_ne!(run.actor.horizontal.remainder(), 0.0);
        assert_eq!(run.actor.vertical.axis, original.actor.vertical.axis);
        run
    }

    #[test]
    fn earned_second_jump_keeps_its_own_horizontal_carry_and_allows_one_more_exit() {
        let map = pool_with_wall();
        let mut run = settle(return_to_support(surface(&map), &map), &map);
        let mut horizontal = run.actor.horizontal;
        let mut first = enter(&map);
        for i in 0..60 {
            let jump = i == 0 || run.actor.vertical.speed == -105.0;
            step(&mut run, &map, Direction::Right, jump).unwrap();
            horizontal
                .advance(run.actor.horizontal_speed * REFERENCE_DT)
                .unwrap();
            assert_eq!(run.actor.horizontal, horizontal);
            if run.actor.vertical.speed == 80.0 {
                break;
            }
        }
        assert_eq!(run.actor.vertical, first.actor.vertical);
        assert_eq!(
            run.actor.horizontal.position(),
            first.actor.horizontal.position()
        );
        assert_ne!(
            run.actor.horizontal.remainder(),
            first.actor.horizontal.remainder()
        );
        for _ in 0..24 {
            step(&mut run, &map, Direction::Neutral, false).unwrap();
            step(&mut first, &map, Direction::Neutral, false).unwrap();
            assert_eq!(run.actor.vertical, first.actor.vertical);
            horizontal
                .advance(run.actor.horizontal_speed * REFERENCE_DT)
                .unwrap();
            assert_eq!(run.actor.horizontal, horizontal);
            if run.actor.vertical.speed < 0.0
                && run.actor.vertical.axis.position()
                    == run.reflection_swim.as_ref().unwrap().surface + 9
            {
                break;
            }
        }
        let mut run = settle(return_to_support(run, &map), &map);
        let third = (0..60).find_map(|i| {
            let jump = i == 0 || run.actor.vertical.speed == -105.0;
            step(&mut run, &map, Direction::Right, jump).err()
        });
        assert_eq!(third, Some(REENTRY));
    }

    #[test]
    fn walking_off_or_changing_course_does_not_enable_reentry() {
        let map = pool_with_wall();
        for jump in [false, true] {
            let mut run = settle(return_to_support(surface(&map), &map), &map);
            let rejected = (0..60).find_map(|i| {
                let held = jump && (i == 0 || run.actor.vertical.speed == -105.0);
                let dir = if jump && i == 10 {
                    Direction::Neutral
                } else {
                    Direction::Right
                };
                step(&mut run, &map, dir, held).err()
            });
            assert_eq!(rejected, Some(REENTRY));
        }
    }
    // A synthetic short track above the bank, with a wall and two
    // non-dashable barriers. The ordinary return meets the nearer barrier.
    fn track(offset: i32) -> Map<'static> {
        let mut map = pool();
        let room = &mut map.root.children[0].children[0];
        room.children[0].attributes[0].1 = Value::Text(
            ("1
"
            .repeat(10)
                + "111111111111111")
                .into(),
        );
        let entities = &mut room.children[1].children;
        entities[0].attributes[0].1 = Value::Int(100);
        entities.truncate(2);
        add_crush_entities(entities, 184, 48, [80, 40 + offset], 16, 64);
        map
    }

    fn recoil(map: &Map<'_>) -> RoomRun {
        let mut run = settle(return_to_support(surface(map), map), map);
        assert_eq!(run.dash_block_rectangles().count(), 2);
        for i in 0..15 {
            step(
                &mut run,
                map,
                if i < 4 {
                    Direction::Right
                } else {
                    Direction::Neutral
                },
                false,
            )
            .unwrap();
        }
        for i in 0..45 {
            let pressed = i == 17;
            let (row, event) = run
                .step_with_dash_buttons_lifecycle(
                    map,
                    RoomInput {
                        direction: Direction::Right,
                        jump_held: i < 14,
                    },
                    GripInput::default(),
                    DashButtons {
                        ordinary: DashInput {
                            pressed,
                            held: pressed,
                        },
                        ..DashButtons::default()
                    },
                )
                .unwrap();
            assert_eq!(event, LifecycleEvent::Active);
            if row.motion.blocked_x {
                assert_eq!(run.actor.horizontal_speed, -120.0);
                assert_eq!(run.actor.vertical.speed, -120.0);
                return run;
            }
        }
        panic!("missed the face");
    }

    fn land_on_top(map: &Map<'_>) -> RoomRun {
        let mut run = recoil(map);
        let home = run.reflection_crush_rectangle().unwrap();
        for i in 1..=42 {
            let steer = i <= 8 || (20..=35).contains(&i);
            step(
                &mut run,
                map,
                if steer {
                    Direction::Right
                } else {
                    Direction::Neutral
                },
                false,
            )
            .unwrap();
            let body = run.reflection_crush_rectangle().unwrap();
            if i <= 26 {
                assert_eq!(home, body);
            }
            if i == 27 {
                assert_eq!(home[0] - 1, body[0]);
            }
        }
        let body = run.reflection_crush_rectangle().unwrap();
        assert_eq!(i64::from(run.actor.vertical.axis.position()), body[1]);
        assert_eq!(run.actor.horizontal_speed, 0.0);
        assert!(run.ordinary_dash.unwrap().charged);
        run
    }

    #[test]
    fn crossing_uses_live_support_and_removes_both_barriers_only_on_contact() {
        let map = track(0);
        let mut run = land_on_top(&map);
        let before = run.actor.horizontal;
        let offset = i64::from(before.position()) - run.reflection_crush_rectangle().unwrap()[0];
        let mut contacts = Vec::new();
        let mut west = i64::MAX;
        for _ in 0..400 {
            let barriers = run.dash_block_rectangles().collect::<Vec<_>>();
            let row = step(&mut run, &map, Direction::Neutral, false).unwrap();
            assert!(row.motion.before_move_grounded);
            let body = run.reflection_crush_rectangle().unwrap();
            west = west.min(body[0]);
            for r in barriers {
                if !run.dash_block_rectangles().any(|b| b == r) {
                    assert_eq!(r[2] - body[0], 8);
                    contacts.push(r[0]);
                }
            }
            assert_eq!(i64::from(run.actor.horizontal.position()), body[0] + offset);
            assert_eq!(run.actor.horizontal.remainder(), before.remainder());
        }
        assert_eq!(
            contacts,
            [
                i64::from(run.bounds.left) + 80,
                i64::from(run.bounds.left) + 40
            ]
        );
        assert_eq!(west, i64::from(run.bounds.left) + 8);
        assert_eq!(
            run.reflection_crush_rectangle().unwrap()[0],
            i64::from(run.bounds.left) + 184
        );
        assert_eq!(
            run.reflection_swim.as_ref().unwrap().travel.unwrap().leg,
            Leg::Home
        );
        assert_eq!(run.dash_block_rectangles().count(), 0);
    }

    #[test]
    fn the_lower_bank_allows_a_jump_before_return_home() {
        let map = track(0);
        let mut run = land_on_top(&map);
        for _ in 0..160 {
            let travel = run.reflection_swim.as_ref().unwrap().travel.unwrap();
            if travel.leg == Leg::Back
                && travel.delay == 0
                && travel.axis.position() > run.bounds.left + 44
            {
                break;
            }
            step(&mut run, &map, Direction::Neutral, false).unwrap();
        }
        for i in 0..50 {
            step(
                &mut run,
                &map,
                if i < 18 {
                    Direction::Left
                } else {
                    Direction::Neutral
                },
                false,
            )
            .unwrap();
        }
        assert_eq!(
            run.reflection_swim.as_ref().unwrap().travel.unwrap().leg,
            Leg::Back
        );
        assert!(full_terrain_support(&run));
        let jump = step(&mut run, &map, Direction::Neutral, true).unwrap();
        assert!(jump.motion.before_move_grounded && jump.motion.jumped);
    }

    #[test]
    fn uncertain_break_depth_and_unmeasured_lift_stop_the_preview() {
        let map = track(-1);
        let mut run = land_on_top(&map);
        let rejected = (0..60).find_map(|_| step(&mut run, &map, Direction::Neutral, false).err());
        assert_eq!(rejected, Some(TRAVEL));
        assert_eq!(run.dash_block_rectangles().count(), 1);
        let mut run = land_on_top(&map);
        let before = run.actor;
        assert_eq!(step(&mut run, &map, Direction::Neutral, true), Err(TRAVEL));
        assert_eq!(run.actor, before);
        assert_eq!(
            step(&mut run, &map, Direction::Neutral, false),
            Err(UNSUPPORTED)
        );
    }
}
