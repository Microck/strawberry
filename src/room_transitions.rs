//! Runtime room exits, their handoffs, and destination boundaries.

use super::{
    authored_spawns, coord, nearest_spawn, room_name, Bounds, DashControl, DownHandoff,
    FallCheckpoint, FallLimit, HorizontalHandoff, PendingLateralRetry, RoomRun, RoomTick, SideExit,
    SolidRect, SpawnRedirect, SpikeCheckpoint, SpikeField, UpHandoff, REFERENCE_DT,
};
use crate::{
    locomotion::{CollisionProbe, LocomotionTick, NormalLocomotion},
    map::{Map, Node},
    movement::PixelAxis,
    terrain::TerrainError,
    vertical::NormalVertical,
};

impl RoomRun {
    /// Choose the initial authored spike checkpoint and load supported redirects.
    /// A redirect without a node uses the trigger's center. A passive
    /// arrival target needs a separately qualified lateral transition.
    pub fn enable_spike_respawn(&mut self, map: &Map<'_>) -> Result<(), TerrainError> {
        self.pending_lateral_retry = None;
        self.spike_checkpoint = None;
        self.spike_checkpoint = self.build_spike_checkpoint(map, None)?;
        Ok(())
    }

    pub(super) fn build_spike_checkpoint(
        &self,
        map: &Map<'_>,
        selected: Option<[i32; 2]>,
    ) -> Result<Option<SpikeCheckpoint>, TerrainError> {
        const BAD: TerrainError = TerrainError("invalid checkpoint redirect rectangle or target");
        let level = map
            .root
            .children
            .iter()
            .filter(|n| n.name == "levels")
            .flat_map(|n| &n.children)
            .find(|n| room_name(n) == Ok(self.name.as_str()))
            .ok_or(TerrainError("missing spike room"))?;
        let Some(spawn) = nearest_spawn(level, self.bounds, self.entry) else {
            return Ok(None);
        };
        let mut redirects = Vec::new();
        for n in level
            .children
            .iter()
            .filter(|n| n.name == "triggers")
            .flat_map(|n| &n.children)
        {
            if n.name == "respawnTargetTrigger" && selected.is_none() {
                return Ok(None);
            }
            if n.name != "changeRespawnTrigger" {
                continue;
            }
            let mut targets = n.children.iter().filter(|n| n.name == "node");
            let target = targets.next();
            let world = |element, name, origin| {
                coord(element, name)
                    .and_then(|offset| i32::checked_add(origin, offset))
                    .ok_or(BAD)
            };
            let left = world(n, "x", self.bounds.left)?;
            let top = world(n, "y", self.bounds.top)?;
            let extent = |key, start| {
                coord(n, key)
                    .filter(|&size| size > 0)
                    .and_then(|size| i32::checked_add(start, size))
                    .ok_or(BAD)
            };
            let right = extent("width", left)?;
            let bottom = extent("height", top)?;
            let target = if let Some(node) = target {
                [
                    world(node, "x", self.bounds.left)? as f32,
                    world(node, "y", self.bounds.top)? as f32,
                ]
            } else {
                [
                    left as f32 + (right - left) as f32 * 0.5,
                    top as f32 + (bottom - top) as f32 * 0.5,
                ]
            };
            redirects.push(SpawnRedirect {
                rect: SolidRect {
                    left,
                    top,
                    right,
                    bottom,
                },
                spawn: nearest_spawn(level, self.bounds, target).ok_or(BAD)?,
                inside: false,
            });
        }
        let mut field = SpikeField::from_room(level)?;
        field.attach_to_falling(
            &self.collision.falling_solids,
            [self.bounds.left, self.bounds.top],
        );
        field.attach_to_arrows(
            self.ridge_movers
                .iter()
                .enumerate()
                .map(|(i, m)| (i, m.home())),
            [self.bounds.left, self.bounds.top],
        );
        for (i, solid) in self
            .collision
            .ridge_mover_solids
            .iter()
            .copied()
            .enumerate()
        {
            field.position_arrow(i, solid);
        }
        if self.name == "lvl_c-09" {
            if let Some(gate) = &self.switch_gate {
                field.attach_to_switch_gate(gate.origin(), [self.bounds.left, self.bounds.top]);
                let now = gate.solid();
                let home = gate.origin();
                field.move_switch_gate(now.left - home.left, now.top - home.top);
            }
        }
        Ok(Some(SpikeCheckpoint {
            lateral_spawn: selected,
            spawn,
            field,
            redirects,
        }))
    }

    /// Stage an optional future checkpoint without changing the carried actor.
    /// Only the normal timed lateral completion can install the result.
    pub fn stage_lateral_retry_target(&mut self, map: &Map<'_>) {
        self.pending_lateral_retry = None;
        let Some(handoff) = self.horizontal_handoff else {
            return;
        };
        let Ok(level) = Self::find_room(map, &self.name) else {
            return;
        };
        let mut targets = level
            .children
            .iter()
            .filter(|n| n.name == "triggers")
            .flat_map(|n| &n.children)
            .filter(|n| n.name == "respawnTargetTrigger");
        let Some(first) = targets.next() else {
            return;
        };
        let feet = [handoff.target_x, handoff.target_y];
        let height = self.collider_height();
        let mut receipts = Vec::new();
        for trigger in std::iter::once(first).chain(targets) {
            let unique = |node: &Node<'_>, key: &str| {
                (node.attributes.iter().filter(|(k, _)| *k == key).count() == 1)
                    .then(|| coord(node, key))
                    .flatten()
            };
            let world = |n, axis, origin| i32::checked_add(unique(n, axis)?, origin);
            let parse = || {
                let l = world(trigger, "x", self.bounds.left)?;
                let t = world(trigger, "y", self.bounds.top)?;
                let width = unique(trigger, "width").filter(|&v| v > 0)?;
                let height = unique(trigger, "height").filter(|&v| v > 0)?;
                let mut nodes = trigger.children.iter().filter(|n| n.name == "node");
                let node = nodes.next()?;
                if nodes.next().is_some() {
                    return None;
                }
                let rect = SolidRect {
                    left: l,
                    top: t,
                    right: l.checked_add(width)?,
                    bottom: t.checked_add(height)?,
                };
                Some((
                    rect,
                    [
                        world(node, "x", self.bounds.left)?,
                        world(node, "y", self.bounds.top)?,
                    ],
                ))
            };
            let Some((rect, selected)) = parse() else {
                return;
            };
            receipts.push((rect, selected));
        }
        let Some(slots) = authored_spawns(level, self.bounds) else {
            return;
        };
        let starts: Vec<_> = slots.into_iter().flatten().collect();
        let Some(&placeholder) = starts.first() else {
            return;
        };
        // Unsupported optional geometry must not stop installation of a valid room.
        if let Ok(Some(point)) = self.build_spike_checkpoint(map, Some(placeholder)) {
            self.pending_lateral_retry = Some(PendingLateralRetry {
                feet,
                height,
                starts,
                targets: receipts,
                point,
            });
        }
    }

    fn finish_lateral_retry_target(&mut self) {
        let Some(mut pending) = self.pending_lateral_retry.take() else {
            return;
        };
        let [x, y] = [
            self.actor.horizontal.position(),
            self.actor.vertical.axis.position(),
        ];
        let height = self.collider_height();
        if pending.feet != [x, y] || pending.height != height {
            return;
        }
        let (Some(left), Some(top), Some(right)) =
            (x.checked_sub(4), y.checked_sub(height), x.checked_add(4))
        else {
            return;
        };
        let mut matches = pending
            .targets
            .into_iter()
            .filter(|(rect, _)| rect.overlaps(left, top, right, y));
        let [ox, oy] = matches.next().map_or([x, y], |(_, p)| p);
        if matches.next().is_some() {
            return;
        } // Do not infer which overlapping target wins.
        let square = |[x, y]: [i32; 2]| {
            let dx = i128::from(x) - i128::from(ox);
            let dy = i128::from(y) - i128::from(oy);
            dx * dx + dy * dy
        };
        let Some([sx, sy]) = pending.starts.into_iter().min_by_key(|&p| square(p)) else {
            return;
        };
        let neutral_actor = NormalLocomotion {
            horizontal: PixelAxis::new(sx),
            horizontal_speed: 0.0,
            vertical: NormalVertical::new(PixelAxis::new(sy), 0.0),
        };
        let clear = sx
            .checked_sub(self.bounds.left)
            .zip(sy.checked_sub(self.bounds.top))
            .is_some_and(|(x, y)| {
                !self
                    .collision
                    .blocks_standing(CollisionProbe::Horizontal, x, y)
            });
        if clear && !pending.point.field.touches(neutral_actor, false) {
            pending.point.lateral_spawn = Some([sx, sy]);
            self.spike_checkpoint = Some(pending.point);
        }
    }

    pub(super) fn side_exit(&self) -> Option<SideExit> {
        let x = self.actor.horizontal.position();
        let y = self.actor.vertical.axis.position();
        if self.ordinary_dash.is_some()
            && !self.grip.crouched
            && self.actor.vertical.speed < 0.0
            && f64::from(y) + f64::from(self.actor.vertical.axis.remainder()) - 5.5
                < f64::from(self.bounds.top)
            && self.side_neighbor(SideExit::Up).is_some()
        {
            return Some(SideExit::Up);
        }
        if self.ordinary_dash.is_some()
            && !self.down_transition_disabled
            && y > self.bounds.runtime_bottom()?
            && self.side_neighbor(SideExit::Down).is_some()
            && !self.collision.blocks_posture(
                CollisionProbe::Horizontal,
                x.checked_sub(self.bounds.left)?,
                y.checked_sub(self.bounds.top)?.checked_add(4)?,
                self.grip.crouched,
            )
        {
            return Some(SideExit::Down);
        }
        if y >= self.bounds.bottom || y.checked_sub(self.collider_height())? < self.bounds.top {
            return None;
        }
        let dir = if x.checked_sub(4)? < self.bounds.left {
            SideExit::Left
        } else if x.checked_add(4)? > self.bounds.right {
            SideExit::Right
        } else {
            return None;
        };
        self.side_neighbor(dir).map(|_| dir)
    }

    pub(super) fn side_neighbor(&self, side: SideExit) -> Option<&(String, Bounds)> {
        if side == SideExit::Up {
            let x = self.actor.horizontal.position();
            let candidates = self.neighbors.iter().filter(|(_, b)| {
                let left = i64::from(x) - 4;
                let right = i64::from(x) + 4;
                b.bottom == self.bounds.top
                    && left >= i64::from(b.left)
                    && right <= i64::from(b.right)
            });
            let mut candidates = candidates;
            let target = candidates.next()?;
            return candidates.next().is_none().then_some(target);
        }
        if side == SideExit::Down {
            let x = self.actor.horizontal.position();
            let y = self
                .actor
                .vertical
                .axis
                .position()
                .checked_sub((self.collider_height() + 1) / 2)?
                .checked_add(12)?;
            let mut candidates = self.neighbors.iter().filter(|(_, b)| {
                b.top >= self.bounds.runtime_bottom().unwrap_or(self.bounds.bottom)
                    && b.contains(x, y)
            });
            let target = candidates.next()?;
            return candidates.next().is_none().then_some(target);
        }
        let offset = if side == SideExit::Left { -8 } else { 8 };
        let target_x = self.actor.horizontal.position().checked_add(offset)?;
        let target_y = self
            .actor
            .vertical
            .axis
            .position()
            .checked_sub((self.collider_height() + 1) / 2)?;
        self.neighbors
            .iter()
            .find(|(_, b)| b.contains(target_x, target_y))
    }

    /// Build the next room at the end of an unobstructed side handoff.
    /// Immediate for compatibility unless the preview enables the timed lateral
    /// handoff. Camera and presentation effects are separate.
    pub fn enter_side_room(&self, map: &Map<'_>, side: SideExit) -> Result<Self, TerrainError> {
        if !self.ended || self.side_exit() != Some(side) {
            return Err(TerrainError("no matching pending side exit"));
        }
        let (name, bounds) = self
            .side_neighbor(side)
            .ok_or(TerrainError("side room not found"))?;
        if side == SideExit::Up {
            return self.enter_up_room(map, name, *bounds);
        }
        if side == SideExit::Down {
            return self.enter_down_room(map, name, *bounds);
        }
        let source_x = self.actor.horizontal.position();
        let target_x = match side {
            SideExit::Left => source_x.min(
                bounds
                    .right
                    .checked_sub(5)
                    .ok_or(TerrainError("invalid destination right margin"))?,
            ),
            SideExit::Right => source_x.max(
                bounds
                    .left
                    .checked_add(4)
                    .ok_or(TerrainError("invalid destination left margin"))?,
            ),
            SideExit::Up | SideExit::Down => unreachable!(),
        };
        let y = self.actor.vertical.axis.position().min(bounds.bottom - 1);
        let mut actor = self.actor;
        actor.horizontal = PixelAxis::new(target_x);
        actor.horizontal_speed = actor.horizontal_speed.round_ties_even();
        actor.vertical.finish_side_transition(y);
        let mut next = Self::load(map, name, actor)?;
        next.wind.inherit(&self.wind);
        self.inherit_temple_story(&mut next);
        next.inherit_temple_gate(self);
        self.inherit_old_site_story(&mut next, map)?;
        self.inherit_resort_locks(&mut next, map)?;
        next.restore_dash_blocks_from(self, map)?;
        if self.falling_blocks.is_some() {
            next.enable_falling_blocks(map)?;
        }
        if self.collision.dormant_dreams.is_some() {
            next.enable_dormant_dream_blocks(map)?;
            next.dream_paths_started = self.dream_dash_unlocked();
        }
        if self.dash_refills.is_some() {
            next.enable_dash_refills(map)?;
        }
        let local_y = y
            .checked_sub(bounds.top)
            .ok_or(TerrainError("invalid transition Y"))?;
        let source_y = y
            .checked_sub(self.bounds.top)
            .ok_or(TerrainError("invalid source transition Y"))?;
        let (start, end) = (source_x.min(target_x), source_x.max(target_x));
        if i64::from(end) - i64::from(start) > 16 {
            return Err(TerrainError("side exit spans a gap"));
        }
        for x in start..=end {
            let from_x = x
                .checked_sub(self.bounds.left)
                .ok_or(TerrainError("invalid source transition X"))?;
            let to_x = x
                .checked_sub(bounds.left)
                .ok_or(TerrainError("invalid transition X"))?;
            if self.collision.blocks_posture(
                CollisionProbe::Horizontal,
                from_x,
                source_y,
                self.grip.crouched,
            ) || next.collision.blocks_posture(
                CollisionProbe::Horizontal,
                to_x,
                local_y,
                self.grip.crouched,
            ) {
                return Err(TerrainError("side exit landing is obstructed"));
            }
        }
        next.previous_jump_held = self.previous_jump_held;
        next.jump_buffer = self.jump_buffer.map(|_| 0.0);
        if self.bridge_simulation.is_some() {
            next.enable_bridge_collapse()?;
        }
        if self.lifecycle_enabled {
            next.enable_fall_lifecycle(map);
        }
        next.grip.stamina = self.grip.stamina;
        next.grip.facing = self.grip.facing;
        next.grip.crouched = self.grip.crouched;
        next.story_completed = self.story_completed;
        next.timed_side_handoffs = self.timed_side_handoffs;
        let temple_c01_entry = self.temple_c01_departure
            && map.name == "5-MirrorTemple"
            && side == SideExit::Right
            && self.temple_awake_pair(Some(name));
        let old_site_awake_entry = self.old_site_awake_departure
            && self.old_site_deferred_pair(map.name, side, Some(name));
        if (self.timed_side_handoffs || temple_c01_entry)
            && self.ordinary_dash.is_some()
            && self.actor.vertical.axis.position() == y
        {
            next.horizontal_handoff = Some(HorizontalHandoff {
                target_x,
                target_y: y,
                remaining: 40,
            });
            next.actor = self.actor;
            if old_site_awake_entry && name == "lvl_end_2"
                || temple_c01_entry && name == "lvl_c-01b"
            {
                next.actor.vertical.axis = PixelAxis::new(y);
            }
            next.ordinary_dash = self.ordinary_dash.map(|control| DashControl {
                dream_flight: None,
                dream_hitstop: 0,
                button_buffer: 0.0,
                ..control
            });
            next.automatic_jump = self.automatic_jump;
            if map.name == "5-MirrorTemple" && side == SideExit::Right {
                self.carry_temple_east_flight(&mut next);
            }
            if temple_c01_entry || old_site_awake_entry {
                // The destination is first visible after one locked step;
                // that first update must not consume ordinary input.
                next.step_horizontal_handoff(
                    next.horizontal_handoff
                        .ok_or(TerrainError("missing pending horizontal entry lock"))?,
                    self.previous_jump_held,
                )
                .ok_or(TerrainError("invalid pending horizontal entry step"))?;
            }
        } else {
            next.ordinary_dash = self.ordinary_dash.map(|control| DashControl {
                active: None,
                dream_flight: None,
                dream_hitstop: 0,
                button_buffer: 0.0,
                ..control
            });
        }
        super::core_runtime_session::stage_handoff(self, &mut next, side);
        Ok(next)
    }

    fn enter_down_room(
        &self,
        map: &Map<'_>,
        name: &str,
        bounds: Bounds,
    ) -> Result<Self, TerrainError> {
        const INVALID: TerrainError = TerrainError("unsupported downward room handoff");
        let mut actor = self.actor;
        let x = actor.horizontal.position();
        let launch_y = actor.vertical.axis.position();
        let desired_y = launch_y.max(bounds.top.checked_add(12).ok_or(INVALID)?);
        let mut target_y = desired_y;
        if target_y >= bounds.bottom || i64::from(target_y) - i64::from(launch_y) > 24 {
            return Err(INVALID);
        }
        actor.vertical.axis = PixelAxis::new(target_y);
        let mut next = Self::load(map, name, actor)?;
        next.wind.inherit(&self.wind);
        self.inherit_temple_story(&mut next);
        next.inherit_temple_gate(self);
        self.inherit_old_site_story(&mut next, map)?;
        self.inherit_resort_locks(&mut next, map)?;
        next.restore_dash_blocks_from(self, map)?;
        if self.falling_blocks.is_some() {
            next.enable_falling_blocks(map)?;
        }
        if self.collision.dormant_dreams.is_some() {
            next.enable_dormant_dream_blocks(map)?;
            next.dream_paths_started = self.dream_dash_unlocked();
        }
        if self.dash_refills.is_some() {
            next.enable_dash_refills(map)?;
        }
        'descent: for y in launch_y..=desired_y {
            for room in [self, &next] {
                let local_x = x.checked_sub(room.bounds.left).ok_or(INVALID)?;
                let local_y = y.checked_sub(room.bounds.top).ok_or(INVALID)?;
                if room.collision.blocks_posture(
                    CollisionProbe::Horizontal,
                    local_x,
                    local_y,
                    self.grip.crouched,
                ) {
                    if y == launch_y {
                        return Err(INVALID);
                    }
                    // A shallow floor stops the handoff within the destination,
                    // rather than forcing the normal 12-pixel transition depth.
                    target_y = y.checked_sub(1).ok_or(INVALID)?;
                    if target_y <= bounds.top {
                        return Err(INVALID);
                    }
                    break 'descent;
                }
            }
        }
        next.actor = self.actor;
        next.actor.vertical =
            NormalVertical::new(self.actor.vertical.axis, self.actor.vertical.speed.max(0.0));
        next.grip.stamina = self.grip.stamina;
        next.grip.crouched = self.grip.crouched;
        next.grip.facing = self.grip.facing;
        next.previous_jump_held = self.previous_jump_held;
        next.jump_buffer = self.jump_buffer.map(|_| 0.0);
        next.timed_side_handoffs = self.timed_side_handoffs;
        next.ordinary_dash = self.ordinary_dash.map(|control| DashControl {
            active: None,
            dream_flight: None,
            dream_hitstop: 0,
            button_buffer: 0.0,
            floor_snap_updates: 0,
            ..control
        });
        next.down_handoff = Some(DownHandoff {
            target_y,
            remaining: 40,
        });
        Ok(next)
    }

    fn enter_up_room(
        &self,
        map: &Map<'_>,
        name: &str,
        bounds: Bounds,
    ) -> Result<Self, TerrainError> {
        const INVALID: TerrainError = TerrainError("unsupported upward room handoff");
        let actor = self.actor;
        let x = actor.horizontal.position();
        let y = actor.vertical.axis.position();
        // An authored 184-pixel room has a 180-pixel traversable height.
        let trim = if i64::from(bounds.bottom) - i64::from(bounds.top) == 184 {
            4
        } else {
            0
        };
        let target_y = bounds.bottom.checked_sub(trim + 5).ok_or(INVALID)?;
        let gap = i64::from(y) - i64::from(target_y);
        if !(0..=24).contains(&gap) {
            return Err(INVALID);
        }
        let mut landing = actor;
        landing.vertical.axis = PixelAxis::new(target_y);
        let mut next = Self::load(map, name, landing)?;
        next.wind.inherit(&self.wind);
        self.inherit_temple_story(&mut next);
        next.inherit_temple_gate(self);
        self.inherit_old_site_story(&mut next, map)?;
        self.inherit_resort_locks(&mut next, map)?;
        next.restore_dash_blocks_from(self, map)?;
        if self.falling_blocks.is_some() {
            next.enable_falling_blocks(map)?;
        }
        if self.collision.dormant_dreams.is_some() {
            next.enable_dormant_dream_blocks(map)?;
            next.dream_paths_started = self.dream_dash_unlocked();
        }
        if self.dash_refills.is_some() {
            next.enable_dash_refills(map)?;
        }
        let to_x = x.checked_sub(bounds.left).ok_or(INVALID)?;
        let from_x = x.checked_sub(self.bounds.left).ok_or(INVALID)?;
        for step in target_y..=y {
            let from_y = step.checked_sub(self.bounds.top).ok_or(INVALID)?;
            let to_y = step.checked_sub(bounds.top).ok_or(INVALID)?;
            if self
                .collision
                .blocks_standing(CollisionProbe::Up, from_x, from_y)
                || next
                    .collision
                    .blocks_standing(CollisionProbe::Up, to_x, to_y)
            {
                return Err(INVALID);
            }
        }
        next.actor = actor;
        next.actor.horizontal_speed = 0.0;
        next.actor.vertical.start_wall_jump();
        next.ordinary_dash = self.ordinary_dash.map(|control| DashControl {
            active: None,
            cooldown: 0.2,
            dream_flight: None,
            dream_hitstop: 0,
            button_buffer: 0.0,
            ..control
        });
        next.timed_side_handoffs = self.timed_side_handoffs;
        next.up_handoff = Some(UpHandoff {
            target_y,
            remaining: 40,
        });
        if map.name == "5-MirrorTemple" {
            self.carry_temple_north_flight(&mut next);
        }
        next.previous_jump_held = self.previous_jump_held;
        next.jump_buffer = self.jump_buffer.map(|_| 0.0);
        next.grip.facing = self.grip.facing;
        Ok(next)
    }

    pub(super) fn step_horizontal_handoff(
        &mut self,
        mut handoff: HorizontalHandoff,
        jump_held: bool,
    ) -> Option<RoomTick> {
        let x = self.actor.horizontal.position();
        let delta = handoff.target_x.checked_sub(x)?.signum();
        let x = x.checked_add(delta)?;
        let previous = self.actor.horizontal;
        if x == handoff.target_x {
            self.actor.horizontal = PixelAxis::new(x);
            self.actor.horizontal_speed = self.actor.horizontal_speed.round_ties_even();
            self.actor.vertical.finish_side_transition(handoff.target_y);
        } else {
            // The transition tween uses a float world position before it
            // snaps to the final pixel. Preserve that carry during the walk.
            let carry = if handoff.remaining == 40 {
                let base = previous.position() as f32;
                (base + previous.remainder()) - base
            } else {
                previous.remainder()
            };
            self.actor.horizontal = PixelAxis::from_snapshot(x, carry)?;
        }

        handoff.remaining = handoff.remaining.checked_sub(1)?;
        if handoff.remaining == 0 {
            self.horizontal_handoff = None;
            self.finish_lateral_retry_target();
            self.grip.stamina = 110.0;
            self.grip.slide_remaining = 1.2;
            if let Some(control) = &mut self.ordinary_dash {
                control.charged = true;
                control.refill_delay = 0.0;
            }
        } else {
            self.horizontal_handoff = Some(handoff);
        }
        self.previous_jump_held = jump_held;
        Some(RoomTick {
            motion: LocomotionTick {
                before_move_grounded: false,
                jumped: false,
                blocked_x: false,
                blocked_y: false,
            },
            left_bounds: false,
            side_exit: None,
        })
    }

    pub(super) fn step_down_handoff(
        &mut self,
        mut handoff: DownHandoff,
        jump_held: bool,
    ) -> Option<RoomTick> {
        let axis = &mut self.actor.vertical.axis;
        if handoff.remaining == 40 {
            self.actor.horizontal = PixelAxis::new(self.actor.horizontal.position());
            let base = axis.position() as f32;
            *axis = PixelAxis::from_snapshot(axis.position(), (base + axis.remainder()) - base)?;
        }
        let y = axis.position().saturating_add(1).min(handoff.target_y);
        if y == handoff.target_y {
            self.actor.horizontal_speed = self.actor.horizontal_speed.round_ties_even();
            self.actor.vertical.finish_side_transition(handoff.target_y);
        } else {
            *axis = PixelAxis::from_snapshot(y, axis.remainder())?;
        }
        self.previous_jump_held = jump_held;
        handoff.remaining -= 1;
        if handoff.remaining == 0 {
            self.down_handoff = None;
            self.grip.stamina = 110.0;
            self.grip.slide_remaining = 1.2;
            if let Some(control) = &mut self.ordinary_dash {
                control.charged = true;
                control.refill_delay = 0.0;
            }
        } else {
            self.down_handoff = Some(handoff);
        }
        Some(RoomTick {
            motion: LocomotionTick {
                before_move_grounded: false,
                jumped: false,
                blocked_x: false,
                blocked_y: false,
            },
            left_bounds: false,
            side_exit: None,
        })
    }

    pub(super) fn step_up_handoff(
        &mut self,
        mut handoff: UpHandoff,
        jump_held: bool,
    ) -> Option<RoomTick> {
        if handoff.remaining == 40 {
            self.actor.horizontal = PixelAxis::new(self.actor.horizontal.position());
        }
        let axis = &mut self.actor.vertical.axis;
        if axis.position() > handoff.target_y {
            axis.advance(-60.0 * REFERENCE_DT)?;
            if axis.position() <= handoff.target_y {
                *axis = PixelAxis::new(handoff.target_y);
            }
        } else {
            *axis = PixelAxis::new(handoff.target_y);
        }
        self.previous_jump_held = jump_held;
        handoff.remaining -= 1;
        if handoff.remaining == 0 {
            self.up_handoff = None;
            self.automatic_jump = true;
            self.grip.stamina = 110.0;
            self.grip.slide_remaining = 1.2;
            if let Some(control) = &mut self.ordinary_dash {
                control.charged = true;
                control.refill_delay = 0.0;
            }
        } else {
            self.up_handoff = Some(handoff);
        }
        Some(RoomTick {
            motion: LocomotionTick {
                before_move_grounded: false,
                jumped: false,
                blocked_x: false,
                blocked_y: false,
            },
            left_bounds: false,
            side_exit: None,
        })
    }

    pub(super) fn fall_checkpoint_at(&self, x: i32) -> Option<FallCheckpoint> {
        if !(self.bounds.left..self.bounds.right).contains(&x) {
            return None;
        }
        if self.fall_checkpoint.is_some() {
            return self.fall_checkpoint;
        }
        let dash = self.ordinary_dash?;
        // The lateral opt-in owns spike contact only, not a new pit lifecycle.
        let spawn = self
            .spike_checkpoint
            .as_ref()
            .filter(|checkpoint| checkpoint.lateral_spawn.is_none())?
            .spawn;
        let bottom = self.bounds.runtime_bottom()?;
        // A lower neighbor may own the downward transition. Do not treat
        // unsupported downward handoffs as a pit.
        if !self.down_transition_disabled
            && self.neighbors.iter().any(|(_, b)| {
                (b.left..b.right).contains(&x)
                    && b.top >= bottom
                    && i64::from(b.top) - i64::from(bottom) <= 16
            })
        {
            return None;
        }
        let edge = bottom.checked_add(4)?;
        // Verified standing inlet falls use the rounded feet position.
        let limit = if self.farewell_inlet_pit
            && !self.grip.crouched
            && self.actor.vertical.speed > 0.0
            && dash.active.is_none()
            && dash.dream_flight.is_none()
            && !dash.freezes_world_next()
        {
            FallLimit::Feet(edge)
        } else {
            FallLimit::ActorTop(edge)
        };
        Some(FallCheckpoint { spawn, limit })
    }

    pub(super) fn in_bounds(&self) -> bool {
        let x = self.actor.horizontal.position();
        let y = self.actor.vertical.axis.position();
        self.bounds.contains(x, y)
            || (self.ordinary_dash.is_some()
                && !self.down_transition_disabled
                && y == self.bounds.bottom
                && (self.bounds.left..self.bounds.right).contains(&x)
                && self.side_neighbor(SideExit::Down).is_some())
            || self
                .fall_checkpoint_at(x)
                .is_some_and(|p| y >= self.bounds.bottom && !p.passed(y, self.collider_height()))
    }
}

#[cfg(test)]
mod lateral_retry_tests {
    use super::*;
    use crate::{
        locomotion::NormalLocomotion,
        map::{Node, Value},
        room_run::{DashButtons, GripInput, LifecycleEvent, RoomInput},
    };

    fn group(name: &'static str, children: Vec<Node<'static>>) -> Node<'static> {
        Node {
            name,
            attributes: vec![],
            children,
        }
    }

    fn location(name: &'static str, x: i32, y: i32) -> Node<'static> {
        Node {
            name,
            attributes: vec![("x", Value::Int(x)), ("y", Value::Int(y))],
            children: vec![],
        }
    }

    fn level(
        name: &'static str,
        x: i32,
        w: i32,
        mut children: Vec<Node<'static>>,
    ) -> Node<'static> {
        let mut room = location("level", x, 0);
        room.attributes.extend([
            ("name", Value::Text(name.into())),
            ("width", Value::Int(w)),
            ("height", Value::Int(64)),
        ]);
        let mut floor = group("solids", vec![]);
        floor.attributes.push((
            "innerText",
            Value::Text(format!("\n\n\n\n\n\n{}", "1".repeat((w / 8) as usize)).into()),
        ));
        children.push(floor);
        room.children = children;
        room
    }

    fn target(x: i32, with_node: bool) -> Node<'static> {
        let mut t = location("respawnTargetTrigger", x, 24);
        t.attributes
            .extend([("width", Value::Int(16)), ("height", Value::Int(24))]);
        if with_node {
            t.children.push(location("node", 112, 48));
        }
        t
    }

    fn world(triggers: Vec<Node<'static>>) -> Map<'static> {
        let a = level(
            "lvl_west",
            0,
            128,
            vec![group("entities", vec![location("player", 104, 48)])],
        );
        let mut spikes = location("spikesUp", 32, 48);
        spikes.attributes.push(("width", Value::Int(24)));
        let b = level(
            "lvl_east",
            128,
            160,
            vec![
                group(
                    "entities",
                    vec![
                        location("player", 16, 48),
                        location("player", 112, 48),
                        spikes,
                    ],
                ),
                group("triggers", triggers),
            ],
        );
        Map {
            name: "invented",
            root: group("Map", vec![group("levels", vec![a, b])]),
        }
    }

    fn arrival(m: &Map<'_>) -> RoomRun {
        let [x, y] = RoomRun::spawn_at(m, "lvl_west", 0).unwrap();
        let mut before = RoomRun::load(
            m,
            "lvl_west",
            NormalLocomotion {
                horizontal: PixelAxis::new(x),
                horizontal_speed: 0.0,
                vertical: NormalVertical::new(PixelAxis::new(y), 0.0),
            },
        )
        .unwrap();
        before.enable_ordinary_dash();
        before.timed_side_handoffs = true;
        before.enable_spike_respawn(m).unwrap();
        for _ in 0..60 {
            let (tick, _) = before
                .step_with_dash_buttons_lifecycle(
                    m,
                    RoomInput::from_code(b'2').unwrap(),
                    GripInput::default(),
                    DashButtons::default(),
                )
                .unwrap();
            if tick.side_exit == Some(SideExit::Right) {
                let mut next = before.enter_side_room(m, SideExit::Right).unwrap();
                next.enable_spike_respawn(m).unwrap();
                assert!(next.horizontal_handoff.is_some());
                next.stage_lateral_retry_target(m);
                return next;
            }
        }
        panic!("no physical lateral arrival");
    }

    fn settle(m: &Map<'_>, r: &mut RoomRun) {
        let neutral = RoomInput::from_code(b'0').unwrap();
        assert_eq!(r.horizontal_handoff.unwrap().remaining, 40);
        for _ in 0..40 {
            assert!(
                r.spike_checkpoint.is_none(),
                "must not mount a speculative retry"
            );
            r.step_with_dash_buttons_lifecycle(
                m,
                neutral,
                GripInput::default(),
                DashButtons::default(),
            )
            .unwrap();
        }
        assert!(r.horizontal_handoff.is_none());
        assert_eq!(r.actor.horizontal.position(), 132);
        assert_eq!(r.actor.vertical.axis.position(), r.bounds.top + 48);
    }

    #[test]
    fn only_a_settled_unique_target_controls_future_retry() {
        for (triggers, expected) in [
            (vec![target(0, true)], Some([240, 48])),
            (vec![target(8, true)], Some([144, 48])),
            (vec![target(0, false)], None),
            (vec![target(0, true), target(1, true)], None),
        ] {
            let m = world(triggers);
            let mut r = arrival(&m);
            settle(&m, &mut r);
            assert_eq!(
                r.spike_checkpoint.as_ref().and_then(|p| p.lateral_spawn),
                expected
            );
            assert!(r.pending_lateral_retry.is_none());
        }
    }

    #[test]
    fn malformed_optional_geometry_does_not_invalidate_the_arrival() {
        let mut bad_redirect = location("changeRespawnTrigger", 12, 24);
        bad_redirect
            .attributes
            .extend([("width", Value::Int(0)), ("height", Value::Int(24))]);
        let mut cases = vec![vec![target(0, true), bad_redirect]];
        for (in_node, key) in [
            (true, "x"),
            (true, "y"),
            (false, "x"),
            (false, "y"),
            (false, "width"),
            (false, "height"),
        ] {
            let mut t = target(0, true);
            let attrs = if in_node {
                &mut t.children[0].attributes
            } else {
                &mut t.attributes
            };
            attrs.push((key, Value::Int(113)));
            cases.push(vec![t]);
        }
        for triggers in cases {
            let m = world(triggers);
            let mut r = arrival(&m);
            settle(&m, &mut r);
            assert!(r.spike_checkpoint.is_none());
        }
    }

    #[test]
    fn optional_retry_requires_standing_solid_and_spike_clearance() {
        for head_solid in [true, false] {
            let mut m = world(vec![target(0, true)]);
            let receiver = &mut m.root.children[0].children[1];
            if head_solid {
                let tile_text = &mut receiver.children[2].attributes[0].1;
                *tile_text = Value::Text(
                    format!("\n\n\n\n{}1\n\n{}", "0".repeat(14), "1".repeat(20)).into(),
                );
            } else {
                receiver.children[0]
                    .children
                    .push(location("spikesUp", 112, 48));
            }
            let mut r = arrival(&m);
            assert!(!r.collision.point_solid(112, 44));
            settle(&m, &mut r);
            assert!(
                r.spike_checkpoint.is_none(),
                "unsafe retry admitted; solid={head_solid}"
            );
        }
    }

    #[test]
    fn retry_ranking_uses_exact_distance_and_keeps_true_ties_in_order() {
        for (first, second, winner) in [(113, 112, 112), (113, 111, 113)] {
            let origin = 16_777_216;
            let m = world(vec![target(0, true)]);
            let mut r = arrival(&m);
            // Isolate ranking above binary32 integer precision; a normal live
            // handoff is already exercised by settle() in the other tests.
            let pending = r.pending_lateral_retry.as_mut().unwrap();
            pending.feet = [origin + 4, 48];
            pending.starts = vec![[origin + first, 48], [origin + second, 48]];
            pending.targets[0].0.left = origin;
            pending.targets[0].0.right = origin + 16;
            pending.targets[0].1 = [origin + 112, 48];
            r.bounds.left = origin;
            r.actor.horizontal = PixelAxis::new(origin + 4);
            r.actor.vertical.axis = PixelAxis::new(48);
            r.finish_lateral_retry_target();
            assert_eq!(
                r.spike_checkpoint.unwrap().lateral_spawn,
                Some([origin + winner, 48])
            );
        }
    }

    #[test]
    fn real_summit_crystal_contact_does_not_use_the_spike_only_retry() {
        let mut m = world(vec![target(0, true)]);
        m.name = "7-Summit";
        let rooms = &mut m.root.children[0].children;
        for room in rooms.iter_mut() {
            room.attributes[1].1 = Value::Int(-232);
        }
        let receiver = &mut rooms[1];
        receiver.attributes[2].1 = Value::Text("lvl_a-00".into());
        receiver.children[0].children[2] = location("spinner", 48, 48);
        let mut r = arrival(&m);
        settle(&m, &mut r);
        assert_eq!(
            r.spike_checkpoint.as_ref().unwrap().lateral_spawn,
            Some([240, -184])
        );
        assert_eq!(r.spike_respawn_point(), Some([144, -184]));
        let neutral = RoomInput::from_code(b'0').unwrap();
        let right = RoomInput::from_code(b'2').unwrap();
        let mut died = false;
        for _ in 0..180 {
            let (_, event) = r
                .step_with_dash_buttons_lifecycle(
                    &m,
                    if died { neutral } else { right },
                    GripInput::default(),
                    DashButtons::default(),
                )
                .unwrap();
            if event == LifecycleEvent::Died {
                assert!(!died && r.is_temple_crystal_respawn());
                died = true;
            }
            if event == LifecycleEvent::Spawned {
                assert!(died);
                assert_eq!(r.actor.horizontal.position(), 144);
                assert_eq!(r.spike_respawn_point(), Some([144, -184]));
                assert_eq!(
                    r.spike_checkpoint.as_ref().unwrap().lateral_spawn,
                    Some([240, -184])
                );
                return;
            }
        }
        panic!("no real Summit crystal death and reload");
    }

    #[test]
    fn lateral_spikes_do_not_replace_the_fall_checkpoint() {
        let m = world(vec![target(0, true)]);
        let mut r = arrival(&m);
        settle(&m, &mut r);
        assert_eq!(
            r.spike_checkpoint.as_ref().unwrap().lateral_spawn,
            Some([240, 48])
        );
        let x = r.actor.horizontal.position();
        assert!(r.fall_checkpoint_at(x).is_none());

        // An existing author-owned pit still uses its own retry point.
        r.fall_checkpoint = Some(FallCheckpoint {
            spawn: [144, 48],
            limit: FallLimit::Feet(68),
        });
        assert_eq!(r.fall_checkpoint_at(x).unwrap().spawn, [144, 48]);
    }

    #[test]
    fn a_real_spike_reload_preserves_the_qualified_retry() {
        let m = world(vec![target(0, true)]);
        let mut r = arrival(&m);
        settle(&m, &mut r);
        let right = RoomInput::from_code(b'2').unwrap();
        let neutral = RoomInput::from_code(b'0').unwrap();
        let mut died = false;
        for _ in 0..180 {
            let (_, event) = r
                .step_with_dash_buttons_lifecycle(
                    &m,
                    if died { neutral } else { right },
                    GripInput::default(),
                    DashButtons::default(),
                )
                .unwrap();
            if event == LifecycleEvent::Died {
                assert!(!died);
                died = true;
            }
            if event == LifecycleEvent::Spawned {
                assert!(died);
                assert_eq!(r.actor.horizontal.position(), 240);
                assert_eq!(r.spike_respawn_point(), Some([144, 48]));
                assert_eq!(
                    r.spike_checkpoint.as_ref().unwrap().lateral_spawn,
                    Some([240, 48])
                );
                return;
            }
        }
        panic!("no actual spike retry");
    }
}

#[cfg(test)]
mod ordinary_retry_redirect_tests {
    use crate::{
        locomotion::NormalLocomotion,
        map::{Map, Node, Value},
        movement::PixelAxis,
        room_run::{GripInput, LifecycleEvent, RoomInput, RoomRun, SideExit},
        vertical::NormalVertical,
    };

    fn node(
        name: &'static str,
        attrs: &[(&'static str, i32)],
        children: Vec<Node<'static>>,
    ) -> Node<'static> {
        Node {
            name,
            attributes: attrs
                .iter()
                .map(|(key, value)| (*key, Value::Int(*value)))
                .collect(),
            children,
        }
    }
    fn pos(name: &'static str, x: i32, y: i32) -> Node<'static> {
        node(name, &[("x", x), ("y", y)], vec![])
    }
    fn named_room(
        name: &'static str,
        x: i32,
        y: i32,
        children: Vec<Node<'static>>,
    ) -> Node<'static> {
        let mut room = node(
            "level",
            &[("x", x), ("y", y), ("width", 128), ("height", 64)],
            children,
        );
        room.attributes.push(("name", Value::Text(name.into())));
        room
    }
    fn tiles(head_wall: bool) -> Node<'static> {
        Node {
            name: "solids",
            attributes: vec![(
                "innerText",
                Value::Text(
                    format!(
                        "\n\n\n\n\n{}\n{}",
                        if head_wall { "000000000000001" } else { "" },
                        "1".repeat(16)
                    )
                    .into(),
                ),
            )],
            children: vec![],
        }
    }
    fn spike(x: i32) -> Node<'static> {
        node("spikesUp", &[("x", x), ("y", 48), ("width", 8)], vec![])
    }
    #[derive(Clone, Copy, Debug)]
    enum Target {
        Clear,
        HeadWall,
        Spike,
    }

    fn fixture(
        side: SideExit,
        target: Target,
        overlap: bool,
    ) -> (Map<'static>, NormalLocomotion, [i32; 2]) {
        let (source, x, y, actor) = match side {
            SideExit::Right => (
                named_room("lvl_origin", 0, 0, vec![tiles(false)]),
                128,
                0,
                actor(104, 48, 0.),
            ),
            SideExit::Down => (
                named_room("lvl_origin", 0, 0, vec![]),
                0,
                64,
                actor(16, 63, 160.),
            ),
            _ => unreachable!(),
        };
        let mut entities = vec![pos("player", 16, 48), pos("player", 109, 48), spike(56)];
        if matches!(target, Target::Spike) {
            entities.push(spike(105));
        }
        let triggers = vec![node(
            "changeRespawnTrigger",
            &[
                ("x", if overlap { 24 } else { 96 }),
                ("y", 24),
                ("width", 8),
                ("height", 24),
            ],
            vec![pos("node", 109, 48)],
        )];
        let receiver = named_room(
            "lvl_receiver",
            x,
            y,
            vec![
                tiles(matches!(target, Target::HeadWall)),
                node("entities", &[], entities),
                node("triggers", &[], triggers),
            ],
        );
        (
            Map {
                name: "synthetic-ordinary-retry",
                root: node(
                    "Map",
                    &[],
                    vec![node("levels", &[], vec![source, receiver])],
                ),
            },
            actor,
            [x, y],
        )
    }

    fn actor(x: i32, y: i32, vy: f32) -> NormalLocomotion {
        NormalLocomotion {
            horizontal: PixelAxis::new(x),
            horizontal_speed: 0.0,
            vertical: NormalVertical::new(PixelAxis::new(y), vy),
        }
    }
    fn step(room: &mut RoomRun, map: &Map<'_>, code: u8) -> (Option<SideExit>, LifecycleEvent) {
        let (tick, phase) = room
            .step_with_dash_lifecycle(
                map,
                RoomInput::from_code(code).unwrap(),
                GripInput::default(),
                false,
            )
            .unwrap();
        (tick.side_exit, phase)
    }

    fn check(side: SideExit, target: Target, overlap: bool, expect_local_x: i32) {
        let (map, actor, [x, y]) = fixture(side, target, overlap);
        let mut source = RoomRun::load(&map, "lvl_origin", actor).unwrap();
        source.enable_ordinary_dash();
        source.enable_timed_side_handoffs();
        let mut arrival = None;
        for _ in 0..60 {
            let (exit, phase) = step(
                &mut source,
                &map,
                if side == SideExit::Right { b'2' } else { b'0' },
            );
            assert_eq!(phase, LifecycleEvent::Active);
            if let Some(exit) = exit {
                assert_eq!(exit, side);
                arrival = Some(source.enter_side_room(&map, exit).unwrap());
                break;
            }
        }
        let mut room = arrival.expect("ordinary physical handoff");
        assert_eq!(room.name, "lvl_receiver");
        room.enable_spike_respawn(&map).unwrap();
        assert_eq!(room.spike_respawn_point(), Some([x + 16, y + 48]));
        for _ in 0..40 {
            assert_eq!(step(&mut room, &map, b'2'), (None, LifecycleEvent::Active));
            assert_eq!(
                room.spike_respawn_point(),
                Some([x + 16, y + 48]),
                "redirect during locked handoff"
            );
        }
        let mut died = false;
        for _ in 0..200 {
            let (exit, phase) = step(&mut room, &map, if died { b'0' } else { b'2' });
            assert_eq!(exit, None);
            match phase {
                LifecycleEvent::Died => {
                    assert!(!died);
                    assert!(!room.is_fall_respawn());
                    died = true;
                }
                LifecycleEvent::Spawned => {
                    assert!(died, "must have physically hit the independent route spike");
                    assert_eq!(
                        [
                            room.actor.horizontal.position(),
                            room.actor.vertical.axis.position()
                        ],
                        [x + expect_local_x, y + 48],
                        "{side:?} {target:?} overlap={overlap}"
                    );
                    return;
                }
                _ => {}
            }
        }
        panic!("no spike death and respawn for {side:?} {target:?} overlap={overlap}");
    }

    #[test]
    fn horizontal_clear_redirect_and_miss_keep_behaving() {
        check(SideExit::Right, Target::Clear, true, 109);
        check(SideExit::Right, Target::Clear, false, 16);
    }
    #[test]
    fn downward_clear_redirect_and_miss_keep_behaving() {
        check(SideExit::Down, Target::Clear, true, 109);
        check(SideExit::Down, Target::Clear, false, 16);
    }
    #[test]
    fn horizontal_rejects_partially_obstructed_retry() {
        check(SideExit::Right, Target::HeadWall, true, 16);
    }
    #[test]
    fn downward_rejects_partially_obstructed_retry() {
        check(SideExit::Down, Target::HeadWall, true, 16);
    }
    #[test]
    fn horizontal_rejects_retry_on_spike() {
        check(SideExit::Right, Target::Spike, true, 16);
    }
    #[test]
    fn downward_rejects_retry_on_spike() {
        check(SideExit::Down, Target::Spike, true, 16);
    }
}
