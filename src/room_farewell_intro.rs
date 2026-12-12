//! Standalone Farewell opening. Ordinary play-route and the campaign never
//! arm this chapter's event. No destination spawn or saved state is used.
use super::{
    room_bounds, Bounds, CollisionProbe, Direction, GripInput, LocomotionTick, Map, Node,
    NormalLocomotion, NormalVertical, PixelAxis, Recovery, RoomInput, RoomRun, RoomTick,
    ScriptedWalk, SideExit, SolidRect, TerrainError, Value, WalkTarget, REFERENCE_DT,
};

const PAST: &str = "lvl_intro-00-past";
const FUTURE: &str = "lvl_intro-01-future";
const INLET: &str = "lvl_intro-02-launch";
const BAD: TerrainError = TerrainError("unsupported Farewell opening");
const BLOCKED: TerrainError = TerrainError("obstructed Farewell gravestone walk");

#[derive(Clone, Copy)]
pub(super) enum Opening {
    Past(SolidRect),
    Pending(NormalLocomotion),
    Inlet {
        top: i32,
        phase: InletPhase,
    },
    Future {
        stone: [i32; 2],
        decal: [i32; 2],
        phase: Visit,
    },
}

#[derive(Clone, Copy)]
pub(super) enum InletPhase {
    Rise,
    Coast,
    Pause(u8),
    Fall,
    Ride(u8),
}

#[derive(Clone, Copy)]
pub(super) enum Visit {
    Free,
    Wait(u8),
    Walking(ScriptedWalk),
    Dialogue(u16),
    Forward(u8),
    Done,
    Catch { from: [i32; 2], age: u8 },
    Rising,
}

fn unique<T>(mut items: impl Iterator<Item = T>) -> Result<T, TerrainError> {
    let first = items.next().ok_or(BAD)?;
    items.next().is_none().then_some(first).ok_or(BAD)
}

fn field<'n, 'a>(node: &'n Node<'a>, key: &str) -> Result<&'n Value<'a>, TerrainError> {
    unique(
        node.attributes
            .iter()
            .filter(|(k, _)| *k == key)
            .map(|(_, v)| v),
    )
}

fn number(node: &Node<'_>, key: &str) -> Result<i32, TerrainError> {
    match field(node, key)? {
        Value::Byte(n) => Ok((*n).into()),
        Value::Short(n) => Ok((*n).into()),
        Value::Int(n) => Ok(*n),
        _ => Err(BAD),
    }
}

fn position(node: &Node<'_>, bounds: Bounds) -> Result<[i32; 2], TerrainError> {
    Ok([
        bounds.left.checked_add(number(node, "x")?).ok_or(BAD)?,
        bounds.top.checked_add(number(node, "y")?).ok_or(BAD)?,
    ])
}

fn event(room: &Node<'_>, bounds: Bounds) -> Result<SolidRect, TerrainError> {
    let group = unique(room.children.iter().filter(|n| n.name == "triggers"))?;
    let node = unique(group.children.iter().filter(|n| n.name == "eventTrigger"))?;
    if field(node, "event")? != &Value::Text("ch9_goto_the_future".into())
        || field(node, "onSpawn")? != &Value::Bool(false)
    {
        return Err(BAD);
    }
    let [left, y] = position(node, bounds)?;
    let right = left.checked_add(number(node, "width")?).ok_or(BAD)?;
    // The installed event extends above and below its owning room.
    let top = y.max(bounds.top);
    let bottom = y
        .checked_add(number(node, "height")?)
        .ok_or(BAD)?
        .min(bounds.bottom);
    if left < bounds.left || left >= right || right > bounds.right || top >= bottom {
        return Err(BAD);
    }
    Ok(SolidRect {
        left,
        top,
        right,
        bottom,
    })
}

fn landmark(room: &Node<'_>, bounds: Bounds) -> Result<Opening, TerrainError> {
    let locate =
        |group, kind, key, value: &'static str| {
            let nodes = unique(room.children.iter().filter(|n| n.name == group))?;
            let node =
                unique(nodes.children.iter().filter(|n| {
                    n.name == kind && field(n, key) == Ok(&Value::Text(value.into()))
                }))?;
            let [x, y] = position(node, bounds)?;
            bounds.contains(x, y).then_some([x, y]).ok_or(BAD)
        };
    Ok(Opening::Future {
        stone: locate("entities", "npc", "npc", "gravestone_10")?,
        decal: locate("bgdecals", "decal", "texture", r"10-farewell\grave.png")?,
        phase: Visit::Free,
    })
}

fn overlaps(rect: SolidRect, actor: NormalLocomotion) -> bool {
    let (x, y) = (actor.horizontal.position(), actor.vertical.axis.position());
    rect.overlaps(
        x.saturating_sub(4),
        y.saturating_sub(11),
        x.saturating_add(4),
        y,
    )
}

fn translated(axis: PixelAxis, from: i32, to: i32) -> Result<PixelAxis, TerrainError> {
    let local = axis.position().checked_sub(from).ok_or(BAD)?;
    PixelAxis::from_snapshot(to.checked_add(local).ok_or(BAD)?, axis.remainder()).ok_or(BAD)
}

impl RoomRun {
    /// Arm the measured story event only at the first indexed chapter entry.
    pub fn enable_farewell_intro(&mut self, map: &Map<'_>) -> Result<(), TerrainError> {
        if map.name != "LostLevels"
            || self.name != PAST
            || self.farewell_intro.is_some()
            || !self.has_ordinary_dash()
        {
            return Err(BAD);
        }
        let [x, y] = Self::spawn_at(map, PAST, 0)?;
        let expected = NormalLocomotion {
            horizontal: PixelAxis::new(x),
            horizontal_speed: 0.,
            vertical: NormalVertical::new(PixelAxis::new(y), 0.),
        };
        let source = Self::find_room(map, PAST)?;
        let destination = room_bounds(Self::find_room(map, FUTURE)?)?;
        let trigger = event(source, self.bounds)?;
        if self.actor != expected
            || room_bounds(source)? != self.bounds
            || i64::from(destination.left) - i64::from(self.bounds.right) <= 8
            || overlaps(trigger, self.actor)
        {
            return Err(BAD);
        }
        self.farewell_intro = Some(Opening::Past(trigger));
        Ok(())
    }

    // A same-room death can occur before the encounter or after completion.
    // Never copy a queued action or an in-progress scene to a new player.
    pub(super) fn inherit_farewell_intro(&mut self, prior: &Self) {
        self.farewell_intro = prior.farewell_intro.filter(|state| {
            matches!(
                state,
                Opening::Past(_)
                    | Opening::Future {
                        phase: Visit::Free | Visit::Done,
                        ..
                    }
            )
        });
    }

    fn farewell_ordinary(&self) -> bool {
        !self.ended
            && matches!(self.recovery, Recovery::Active)
            && !self.attached()
            && !self.grip.crouched
            && !self.story_locked()
            && self
                .ordinary_dash
                .is_some_and(|dash| dash.active.is_none() && dash.dream_flight.is_none())
    }

    // Called only after an active, non-frozen update with no exit or handoff.
    pub(super) fn observe_farewell_crossing(
        &mut self,
        before: NormalLocomotion,
        input: RoomInput,
        grip: GripInput,
        row: RoomTick,
    ) {
        // The player can coast into the catch after releasing Right.
        // Check actual motion in the encounter, independently of the key.
        if self.name == FUTURE
            && self.farewell_ordinary()
            && grip == GripInput::default()
            && !row.motion.blocked_x
            && !row.motion.blocked_y
            && !row.motion.before_move_grounded
        {
            self.catch_farewell_boost(before);
            return;
        }
        let Some(Opening::Past(trigger)) = self.farewell_intro else {
            return;
        };
        if self.name == PAST
            && self.farewell_ordinary()
            && input.direction == Direction::Right
            && grip == GripInput::default()
            && !row.motion.blocked_x
            && !row.motion.blocked_y
            && self.actor.vertical.speed < 0.
            && !overlaps(trigger, before)
            && overlaps(trigger, self.actor)
        {
            self.farewell_intro = Some(Opening::Pending(self.actor));
        }
    }

    /// Drain one pending story transfer after the source update returns.
    /// The first crossing preserves the live rise, carries and dash charge.
    /// The later launch consumes only a real exit to the room above.
    pub fn farewell_arrival(&mut self, map: &Map<'_>) -> Result<Option<Self>, TerrainError> {
        if self.ended && self.farewell_launching() {
            if map.name != "LostLevels"
                || self.name != FUTURE
                || self
                    .side_neighbor(SideExit::Up)
                    .is_none_or(|(name, _)| name != INLET)
            {
                return Err(BAD);
            }
            let mut next = self.enter_side_room(map, SideExit::Up)?;
            next.enable_spike_respawn(map)?;
            next.begin_farewell_inlet()?;
            self.farewell_intro = None;
            return Ok(Some(next));
        }
        let Some(Opening::Pending(mut actor)) = self.farewell_intro else {
            return Ok(None);
        };
        if self.name != PAST
            || map.name != "LostLevels"
            || self.actor != actor
            || !self.farewell_ordinary()
        {
            return Err(BAD);
        }
        let level = Self::find_room(map, FUTURE)?;
        let bounds = room_bounds(level)?;
        actor.horizontal = translated(actor.horizontal, self.bounds.left, bounds.left)?;
        actor.vertical.axis = translated(actor.vertical.axis, self.bounds.top, bounds.top)?;
        let mut next = Self::load(map, FUTURE, actor)?;
        if next.collision.blocks_standing(
            CollisionProbe::Horizontal,
            actor.horizontal.position() - bounds.left,
            actor.vertical.axis.position() - bounds.top,
        ) {
            return Err(BAD);
        }
        next.farewell_intro = Some(landmark(level, bounds)?);
        next.previous_jump_held = self.previous_jump_held;
        next.jump_buffer = self.jump_buffer;
        next.ordinary_dash = self.ordinary_dash;
        next.grip = self.grip;
        next.timed_side_handoffs = self.timed_side_handoffs;
        next.enable_spike_respawn(map)?;
        self.farewell_intro = None;
        Ok(Some(next))
    }

    // The scripted catch is absent from the future room's entity list.
    // Use the standing landmark and the aligned opening of the unique room
    // above it. Never infer a launch from a nearby spawn or an arbitrary pit.
    fn launch_site(&self) -> Option<[i32; 2]> {
        let Some(Opening::Future { stone: [x, y], .. }) = self.farewell_intro else {
            return None;
        };
        let (_, inlet) = unique(self.neighbors.iter().filter(|(name, _)| name == INLET)).ok()?;
        let center = x.checked_add(128)?;
        let site = [center.checked_sub(8)?, y.checked_sub(24)?];
        (self.name == FUTURE
            && self.bounds.contains(site[0], site[1])
            && inlet.bottom == self.bounds.top
            // Allow enough rise to center the player before the upward exit.
            && i64::from(site[1]) - i64::from(self.bounds.top) >= 80
            && i64::from(center) * 2 == i64::from(inlet.left) + i64::from(inlet.right))
        .then_some(site)
    }

    /// The standalone preview shows the catch only after the completed visit.
    pub fn farewell_boost(&self) -> Option<[i32; 2]> {
        matches!(
            self.farewell_intro,
            Some(Opening::Future {
                phase: Visit::Done,
                ..
            })
        )
        .then(|| self.launch_site())
        .flatten()
    }

    pub fn farewell_launching(&self) -> bool {
        matches!(
            self.farewell_intro,
            Some(Opening::Future {
                phase: Visit::Catch { .. } | Visit::Rising,
                ..
            })
        )
    }

    fn catch_farewell_boost(&mut self, before: NormalLocomotion) {
        let Some([cx, cy]) = self.farewell_boost() else {
            return;
        };
        let x = self.actor.horizontal.position();
        let y = self.actor.vertical.axis.position();
        // Restrict the preview to the observed eastbound, descending
        // approach. Use the whole-pixel contact band, not a dash timer.
        let touches = |a: NormalLocomotion| {
            let feet = a.vertical.axis.position();
            let within_height = (2..=11).contains(&feet.saturating_sub(cy));
            a.horizontal.position().abs_diff(cx) < 12 && within_height
        };
        if before.horizontal.position() >= x
            || x >= cx
            || self.actor.horizontal_speed <= 0.
            || self.actor.vertical.speed <= 0.
            || touches(before)
            || !touches(self.actor)
            || self.farewell_supported(self.actor)
        {
            return;
        }
        if let Some(Opening::Future { phase, .. }) = &mut self.farewell_intro {
            *phase = Visit::Catch {
                from: [x, y],
                age: 0,
            };
            self.actor.horizontal = PixelAxis::new(x);
            self.actor.horizontal_speed = 0.;
            self.actor.vertical = NormalVertical::new(PixelAxis::new(y), 0.);
            self.jump_buffer = self.jump_buffer.map(|_| 0.);
            self.grip.facing = 1;
        }
    }

    fn step_farewell_launch(&mut self, input: RoomInput) -> Result<RoomTick, TerrainError> {
        let Some(Opening::Future {
            stone,
            decal,
            phase,
        }) = self.farewell_intro
        else {
            return Err(BAD);
        };
        let [cx, cy] = self.launch_site().ok_or(BAD)?;
        let mut actor = self.actor;
        let (dx, dy, next) = match phase {
            Visit::Catch { from: [x, y], age } => {
                // Pull toward the catch for eleven twelfths of the approach,
                // pause, dip, then launch. No player input drives this motion.
                let (dx, dy) = match age {
                    0..=10 => (((cx - x) + 4) as f32 / 12., ((cy - y) + 5) as f32 / 12.),
                    24 => (0., 5.),
                    _ => (0., 0.),
                };
                let next = if age == 44 {
                    actor.vertical.speed = -240.;
                    Visit::Rising
                } else {
                    Visit::Catch {
                        from: [x, y],
                        age: age + 1,
                    }
                };
                (dx, dy, next)
            }
            Visit::Rising => {
                let gap =
                    (cx + 8 - actor.horizontal.position()) as f32 - actor.horizontal.remainder();
                let drift = 20. * REFERENCE_DT;
                (
                    gap.clamp(-drift, drift),
                    actor.vertical.speed * REFERENCE_DT,
                    phase,
                )
            }
            _ => return Err(BAD),
        };
        let blocked = |probe, x: i32, y: i32| {
            x.checked_sub(self.bounds.left)
                .zip(y.checked_sub(self.bounds.top))
                .is_none_or(|(x, y)| self.collision.blocks_standing(probe, x, y))
        };
        let y = actor.vertical.axis.position();
        let hor = actor
            .horizontal
            .advance_until_blocked(dx, |x| blocked(CollisionProbe::Horizontal, x, y))
            .ok_or(BAD)?;
        let x = actor.horizontal.position();
        let probe = if dy < 0. {
            CollisionProbe::Up
        } else {
            CollisionProbe::Down
        };
        let ver = actor
            .vertical
            .axis
            .advance_until_blocked(dy, |y| blocked(probe, x, y))
            .ok_or(BAD)?;
        if hor.blocked || ver.blocked {
            return Err(TerrainError("obstructed Farewell launch"));
        }
        self.actor = actor;
        self.previous_jump_held = input.jump_held;
        self.farewell_intro = Some(Opening::Future {
            stone,
            decal,
            phase: next,
        });
        let side_exit = self.side_exit();
        if let Some(side) = side_exit {
            if side != SideExit::Up
                || self
                    .side_neighbor(side)
                    .is_none_or(|(name, _)| name != INLET)
            {
                return Err(BAD);
            }
            self.ended = true;
        } else if !self.in_bounds() {
            return Err(BAD);
        }
        Ok(RoomTick {
            motion: LocomotionTick {
                before_move_grounded: false,
                jumped: false,
                blocked_x: false,
                blocked_y: false,
            },
            left_bounds: false,
            side_exit,
        })
    }

    // The ordinary up handoff delivers the player below a one-way cloud.
    // Take control only after that handoff, and only with the matching face.
    fn begin_farewell_inlet(&mut self) -> Result<(), TerrainError> {
        if !self.farewell_inlet_clouds() || self.up_handoff.is_none() {
            return Err(BAD);
        }
        let x = self
            .actor
            .horizontal
            .position()
            .checked_sub(self.bounds.left)
            .ok_or(BAD)?;
        let top = self.bounds.bottom.checked_sub(24).ok_or(BAD)?;
        unique(self.collision.one_way_spans().filter(|&(l, r, y)| {
            l.checked_add(16) == Some(x)
                && r.checked_sub(16) == Some(x)
                && self.bounds.top.checked_add(y) == Some(top)
        }))?;
        self.farewell_intro = Some(Opening::Inlet {
            top,
            phase: InletPhase::Rise,
        });
        Ok(())
    }

    pub(super) fn farewell_scripted(&self) -> bool {
        self.farewell_visit_facing().is_some()
            || self.farewell_launching()
            || (matches!(self.farewell_intro, Some(Opening::Inlet { .. }))
                && self.up_handoff.is_none())
    }

    fn step_farewell_inlet(
        &mut self,
        input: RoomInput,
        top: i32,
        phase: InletPhase,
    ) -> Result<RoomTick, TerrainError> {
        if self.name != INLET || self.up_handoff.is_some() {
            return Err(BAD);
        }
        let before = self.actor;
        let mut actor = before;
        let vy = &mut actor.vertical;
        let local_x = actor
            .horizontal
            .position()
            .checked_sub(self.bounds.left)
            .ok_or(BAD)?;
        let mut next = phase;
        let mut landed = false;
        let mut riding = false;
        match phase {
            InletPhase::Rise | InletPhase::Coast | InletPhase::Fall => {
                let rising = matches!(phase, InletPhase::Rise);
                let speed = if rising {
                    -240.
                } else {
                    vy.speed + 800. * REFERENCE_DT
                };
                *vy = NormalVertical::new(vy.axis, speed);
                let probe = if speed < 0. {
                    CollisionProbe::Up
                } else {
                    CollisionProbe::Down
                };
                let blocked = vy
                    .move_axis(REFERENCE_DT, |y| {
                        y.checked_sub(self.bounds.top)
                            .is_none_or(|y| self.collision.blocks_standing(probe, local_x, y))
                    })
                    .ok_or(BAD)?;
                let y = vy.axis.position();
                if blocked {
                    if !matches!(phase, InletPhase::Fall)
                        || y != top
                        || !self.farewell_supported(actor)
                    {
                        return Err(BAD);
                    }
                    landed = true;
                    next = InletPhase::Ride(22);
                } else if rising && y <= top.checked_sub(8).ok_or(BAD)? {
                    vy.speed = -100.;
                    next = InletPhase::Coast;
                } else if matches!(phase, InletPhase::Coast) && speed >= 0. {
                    vy.speed = 0.;
                    next = InletPhase::Pause(20);
                } else if matches!(phase, InletPhase::Fall) && y > top {
                    return Err(BAD);
                }
            }
            InletPhase::Pause(n) => {
                next = if n == 1 {
                    InletPhase::Fall
                } else {
                    InletPhase::Pause(n - 1)
                }
            }
            InletPhase::Ride(n) => {
                if !self.farewell_supported(before) {
                    return Err(BAD);
                }
                riding = true;
                super::cloud::advance_room_clouds(
                    &mut self.collision,
                    &mut self.clouds,
                    before,
                    &mut actor,
                    [self.bounds.left, self.bounds.top],
                    false,
                    false,
                )?;
                if !self.farewell_supported(actor) {
                    return Err(BAD);
                }
                actor.vertical.advance_ground_grace(true, REFERENCE_DT);
                next = InletPhase::Ride(n - 1);
            }
        }
        self.actor = actor;
        self.previous_jump_held = input.jump_held;
        self.automatic_jump = false;
        self.farewell_intro =
            (!matches!(next, InletPhase::Ride(0))).then_some(Opening::Inlet { top, phase: next });
        Ok(RoomTick {
            motion: LocomotionTick {
                before_move_grounded: riding,
                jumped: false,
                blocked_x: false,
                blocked_y: landed,
            },
            left_bounds: false,
            side_exit: None,
        })
    }

    /// Only the inlet's exclusively cloud-supported one-way spans use cloud art.
    pub fn farewell_inlet_clouds(&self) -> bool {
        self.farewell_inlet_pit && self.clouds.len() == self.collision.one_way_count()
    }

    /// World-space center of the authored background decal, distinct from the NPC.
    pub fn farewell_grave(&self) -> Option<[i32; 2]> {
        match self.farewell_intro {
            Some(Opening::Future { decal, .. }) => Some(decal),
            _ => None,
        }
    }

    // A deliberately narrow supported stop at the NPC, not the full game's
    // general talk radius. The art's center is not the interaction point.
    pub fn farewell_talk_ready(&self) -> bool {
        let Some(Opening::Future {
            stone: [x, y],
            phase: Visit::Free,
            ..
        }) = self.farewell_intro
        else {
            return false;
        };
        self.name == FUTURE
            && self.farewell_ordinary()
            && self.actor.horizontal_speed == 0.
            && self.actor.vertical.speed == 0.
            && self.actor.horizontal.position().abs_diff(x) <= 2
            && self.actor.vertical.axis.position() == y
            && self.farewell_supported(self.actor)
    }

    fn farewell_supported(&self, actor: NormalLocomotion) -> bool {
        let Some(x) = actor.horizontal.position().checked_sub(self.bounds.left) else {
            return false;
        };
        actor.vertical.is_grounded(|y| {
            y.checked_sub(self.bounds.top)
                .is_some_and(|y| self.collision.blocks_standing(CollisionProbe::Ground, x, y))
        }) == Some(true)
    }

    /// Accept a fresh interaction after its ordinary movement update.
    pub fn begin_farewell_visit(&mut self) -> bool {
        if !self.farewell_talk_ready() {
            return false;
        }
        let Some(Opening::Future { phase, .. }) = &mut self.farewell_intro else {
            return false;
        };
        *phase = Visit::Wait(8);
        self.jump_buffer = self.jump_buffer.map(|_| 0.);
        if let Some(dash) = &mut self.ordinary_dash {
            dash.button_buffer = 0.;
        }
        true
    }

    /// Override facing during the walk and dialogue.
    pub fn farewell_visit_facing(&self) -> Option<Direction> {
        match self.farewell_intro {
            Some(Opening::Future {
                phase: Visit::Wait(_) | Visit::Walking(_),
                ..
            }) => Some(Direction::Left),
            Some(Opening::Future {
                phase: Visit::Dialogue(_) | Visit::Forward(_),
                ..
            }) => Some(Direction::Right),
            _ => None,
        }
    }

    /// Pause the normal portrait clock during either scripted walk.
    pub fn farewell_dialogue(&self) -> bool {
        matches!(
            self.farewell_intro,
            Some(Opening::Future {
                phase: Visit::Dialogue(_),
                ..
            })
        )
    }

    /// The first silent cue moves the player. The two subsequent cues
    /// are ordering barriers only, with no inferred camera or NPC motion.
    pub fn farewell_cue(&mut self, id: u16) -> bool {
        let Some(Opening::Future { phase, .. }) = &mut self.farewell_intro else {
            return false;
        };
        *phase = match (*phase, id) {
            (Visit::Dialogue(0), 0) => Visit::Forward(0),
            (Visit::Dialogue(1), 1) | (Visit::Dialogue(2), 2) => Visit::Dialogue(id + 1),
            _ => return false,
        };
        true
    }

    /// Return control once, after the last dialogue panel closes.
    pub fn finish_farewell_visit(&mut self) -> bool {
        let Some(Opening::Future { phase, .. }) = &mut self.farewell_intro else {
            return false;
        };
        if !matches!(phase, Visit::Dialogue(3)) {
            return false;
        }
        *phase = Visit::Done;
        self.grip.facing = 1;
        true
    }

    pub(super) fn step_farewell_visit(
        &mut self,
        input: RoomInput,
    ) -> Result<RoomTick, TerrainError> {
        if let Some(Opening::Inlet { top, phase }) = self.farewell_intro {
            return self.step_farewell_inlet(input, top, phase);
        }
        if self.farewell_launching() {
            return self.step_farewell_launch(input);
        }
        let Some(Opening::Future {
            stone: [x, y],
            decal,
            phase,
        }) = self.farewell_intro
        else {
            return Err(BAD);
        };
        if self.name != FUTURE
            || self.actor.vertical.axis.position() != y
            || !self.farewell_supported(self.actor)
        {
            return Err(BLOCKED);
        }
        let target = x.checked_sub(30).ok_or(BAD)?;
        let mut actor = self.actor;
        let local_y = y.checked_sub(self.bounds.top).ok_or(BAD)?;
        let blocked = |x: i32| {
            x.checked_sub(self.bounds.left).is_none_or(|x| {
                self.collision
                    .blocks_standing(CollisionProbe::Horizontal, x, local_y)
            })
        };
        // Integrate the preceding velocity before setting this update's
        // walk speed. After six forward updates, braking applies first.
        if matches!(phase, Visit::Walking(_) | Visit::Forward(_)) {
            if matches!(phase, Visit::Forward(6..)) {
                super::story::settle(&mut actor, true, false, REFERENCE_DT);
            }
            let moved = actor
                .horizontal
                .advance_until_blocked(actor.horizontal_speed * REFERENCE_DT, blocked)
                .ok_or(BAD)?;
            if moved.blocked || !self.farewell_supported(actor) {
                return Err(BLOCKED);
            }
        }
        let next = match phase {
            Visit::Free | Visit::Done | Visit::Catch { .. } | Visit::Rising => return Err(BAD),
            Visit::Wait(1) => Visit::Walking(ScriptedWalk::new(
                WalkTarget::Exact(target),
                actor.horizontal.position(),
            )),
            Visit::Wait(n) => Visit::Wait(n - 1),
            Visit::Walking(walk) => {
                if walk.drive(&mut actor, REFERENCE_DT, blocked) {
                    phase
                } else if actor.horizontal.position() == target && self.farewell_supported(actor) {
                    Visit::Dialogue(0)
                } else {
                    return Err(BLOCKED);
                }
            }
            Visit::Forward(age) => {
                if age < 6
                    && !ScriptedWalk::new(WalkTarget::Near(x), actor.horizontal.position()).drive(
                        &mut actor,
                        REFERENCE_DT,
                        blocked,
                    )
                {
                    return Err(BLOCKED);
                }
                if actor.horizontal_speed == 0. {
                    Visit::Dialogue(1)
                } else {
                    Visit::Forward(age.checked_add(1).ok_or(BAD)?)
                }
            }
            Visit::Dialogue(_) => phase,
        };
        self.actor = actor;
        self.previous_jump_held = input.jump_held;
        self.farewell_intro = Some(Opening::Future {
            stone: [x, y],
            decal,
            phase: next,
        });
        Ok(RoomTick {
            motion: LocomotionTick {
                before_move_grounded: true,
                jumped: false,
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
    use crate::room_run::{DashButtons, LifecycleEvent};

    fn node(
        name: &'static str,
        attributes: Vec<(&'static str, Value<'static>)>,
        children: Vec<Node<'static>>,
    ) -> Node<'static> {
        Node {
            name,
            attributes,
            children,
        }
    }

    // Two synthetic rooms with different origins and a deliberately unrelated
    // destination spawn. No installed content or recorded route required.
    fn fixture() -> Map<'static> {
        let room = |name: &'static str, left, top, extra| {
            let mut children = vec![node(
                "solids",
                vec![(
                    "innerText",
                    Value::Text("\n\n\n\n\n\n\n\n1111111111111111".into()),
                )],
                vec![],
            )];
            children.extend(extra);
            node(
                "level",
                vec![
                    ("name", Value::Text(name.into())),
                    ("width", Value::Byte(128)),
                    ("height", Value::Byte(96)),
                    ("x", Value::Int(left)),
                    ("y", Value::Int(top)),
                ],
                children,
            )
        };
        let spawn = |x| {
            node(
                "player",
                vec![("x", Value::Byte(x)), ("y", Value::Byte(64))],
                vec![],
            )
        };
        let past = room(
            PAST,
            -64,
            -80,
            vec![
                node("entities", vec![], vec![spawn(16), spawn(104)]),
                node(
                    "triggers",
                    vec![],
                    vec![node(
                        "eventTrigger",
                        vec![
                            ("event", Value::Text("ch9_goto_the_future".into())),
                            ("onSpawn", Value::Bool(false)),
                            ("x", Value::Byte(32)),
                            ("y", Value::Int(-8)),
                            ("width", Value::Byte(8)),
                            ("height", Value::Byte(112)),
                        ],
                        vec![],
                    )],
                ),
            ],
        );
        let future = room(
            FUTURE,
            144,
            128,
            vec![
                node(
                    "entities",
                    vec![],
                    vec![
                        spawn(112),
                        node(
                            "npc",
                            vec![
                                ("npc", Value::Text("gravestone_10".into())),
                                ("x", Value::Byte(72)),
                                ("y", Value::Byte(64)),
                            ],
                            vec![],
                        ),
                    ],
                ),
                node(
                    "bgdecals",
                    vec![],
                    vec![node(
                        "decal",
                        vec![
                            ("texture", Value::Text(r"10-farewell\grave.png".into())),
                            ("x", Value::Byte(65)),
                            ("y", Value::Byte(48)),
                        ],
                        vec![],
                    )],
                ),
            ],
        );
        Map {
            name: "LostLevels",
            root: node(
                "Map",
                vec![],
                vec![node("levels", vec![], vec![past, future])],
            ),
        }
    }

    fn start(map: &Map<'_>, index: usize) -> RoomRun {
        let [x, y] = RoomRun::spawn_at(map, PAST, index).unwrap();
        let mut run = RoomRun::load(
            map,
            PAST,
            NormalLocomotion {
                horizontal: PixelAxis::new(x),
                horizontal_speed: 0.,
                vertical: NormalVertical::new(PixelAxis::new(y), 0.),
            },
        )
        .unwrap();
        run.enable_buffered_jump();
        run.enable_ordinary_dash();
        run
    }

    fn tick(run: &mut RoomRun, map: &Map<'_>, code: u8) -> RoomTick {
        let (row, state) = run
            .step_with_dash_buttons_lifecycle(
                map,
                RoomInput::from_code(code).unwrap(),
                GripInput::default(),
                DashButtons::default(),
            )
            .unwrap();
        assert_eq!(state, LifecycleEvent::Active);
        assert!(!row.left_bounds && row.side_exit.is_none());
        row
    }

    fn pending(map: &Map<'_>) -> RoomRun {
        let mut run = start(map, 0);
        run.enable_farewell_intro(map).unwrap();
        assert!(!run.begin_farewell_visit());
        for _ in 0..16 {
            tick(&mut run, map, b'3');
            assert_eq!(run.name, PAST);
            if matches!(run.farewell_intro, Some(Opening::Pending(_))) {
                return run;
            }
        }
        panic!("expected a rising crossing");
    }

    #[test]
    fn crossing_is_opt_in_deferred_and_preserves_the_live_rise() {
        let map = fixture();
        let mut plain = start(&map, 0);
        for _ in 0..16 {
            tick(&mut plain, &map, b'3');
            assert!(plain.farewell_arrival(&map).unwrap().is_none());
        }
        let mut run = pending(&map);
        let before = run.actor;
        let mut next = run.farewell_arrival(&map).unwrap().unwrap();
        assert!(run.farewell_arrival(&map).unwrap().is_none());
        assert_eq!(next.name, FUTURE);
        assert_eq!(next.farewell_grave(), Some([209, 176]));
        assert!(next.previous_jump_held);
        assert_eq!(next.jump_buffer, run.jump_buffer);
        let mut after = next.actor;
        for (axis, old, new) in [
            (&mut after.horizontal, run.bounds.left, next.bounds.left),
            (&mut after.vertical.axis, run.bounds.top, next.bounds.top),
        ] {
            *axis =
                PixelAxis::from_snapshot(axis.position() - new + old, axis.remainder()).unwrap();
        }
        assert_eq!(after, before);
        assert!(after.vertical.speed < 0.);
        let y = next.actor.vertical.axis.position();
        assert!(!tick(&mut next, &map, b'3').motion.jumped);
        assert!(next.actor.vertical.axis.position() < y);
        assert!(next.farewell_arrival(&map).unwrap().is_none());
    }

    #[test]
    fn wrong_entry_stale_actor_and_ambiguous_events_fail_closed() {
        let mut map = fixture();
        assert!(start(&map, 1).enable_farewell_intro(&map).is_err());
        let mut stale = pending(&map);
        stale.actor.horizontal_speed = 0.;
        assert!(stale.farewell_arrival(&map).is_err());
        let mut ordinary = start(&map, 0);
        ordinary.enable_farewell_intro(&map).unwrap();
        for _ in 0..18 {
            tick(&mut ordinary, &map, b'2');
            assert!(ordinary.farewell_arrival(&map).unwrap().is_none());
        }
        for (key, value) in [
            ("onSpawn", Value::Bool(true)),
            ("event", Value::Text("other".into())),
            ("x", Value::Int(i32::MAX)),
            ("width", Value::Byte(0)),
        ] {
            let mut bad = fixture();
            let event = &mut bad.root.children[0].children[0].children[2].children[0];
            event.attributes.iter_mut().find(|a| a.0 == key).unwrap().1 = value;
            assert!(start(&bad, 0).enable_farewell_intro(&bad).is_err());
        }
        let second = fixture().root.children[0].children[0].children[2]
            .children
            .remove(0);
        map.root.children[0].children[0].children[2]
            .children
            .push(second);
        assert!(start(&map, 0).enable_farewell_intro(&map).is_err());
    }

    fn visit(map: &Map<'_>) -> RoomRun {
        let mut run = pending(map).farewell_arrival(map).unwrap().unwrap();
        assert!(!run.begin_farewell_visit());
        for _ in 0..36 {
            if run.actor.horizontal.position() >= run.bounds.left + 68 {
                break;
            }
            tick(&mut run, map, b'2');
        }
        for _ in 0..50 {
            tick(&mut run, map, b'0');
        }
        assert!(run.farewell_talk_ready(), "{:?}", run.actor);
        run
    }

    #[test]
    fn centered_quiet_stays_free_and_only_grounded_talk_starts_a_visit() {
        let map = fixture();
        let mut run = visit(&map);
        let rest = run.actor;
        for _ in 0..70 {
            tick(&mut run, &map, b'0');
            assert_eq!(run.actor, rest);
            assert!(run.farewell_talk_ready());
            assert_eq!(run.farewell_visit_facing(), None);
        }
        assert!(tick(&mut run, &map, b'1').motion.jumped);
        assert!(!run.begin_farewell_visit());
    }

    #[test]
    fn visit_keeps_input_locked_until_all_ordered_cues_then_returns_control() {
        let map = fixture();
        let mut run = visit(&map);
        assert!(run.begin_farewell_visit());
        assert!(!run.begin_farewell_visit() && !run.farewell_cue(0));
        let rest = run.actor;
        for _ in 0..8 {
            assert!(!tick(&mut run, &map, b'3').motion.jumped);
            assert_eq!(run.actor, rest);
        }
        tick(&mut run, &map, b'3');
        assert!(run.actor.horizontal_speed < 0.);
        assert_eq!(run.actor.horizontal, rest.horizontal);
        for _ in 0..45 {
            tick(&mut run, &map, b'3');
        }
        assert!(run.farewell_dialogue());
        assert_eq!(run.actor.horizontal.position(), run.bounds.left + 42);
        assert!(!run.farewell_cue(1) && !run.finish_farewell_visit());
        assert!(run.farewell_cue(0));
        assert!(!run.farewell_cue(0) && !run.farewell_cue(1));
        let origin = run.actor.horizontal;
        for _ in 0..10 {
            tick(&mut run, &map, b'5');
        }
        assert!(run.farewell_dialogue());
        assert!((5..=6).contains(&(run.actor.horizontal.position() - origin.position())));
        assert_eq!(run.actor.horizontal_speed, 0.);
        assert!(!run.farewell_cue(2) && run.farewell_cue(1) && !run.finish_farewell_visit());
        assert!(run.farewell_cue(2) && run.finish_farewell_visit());
        assert!(!run.finish_farewell_visit() && !run.begin_farewell_visit());
        assert!(!tick(&mut run, &map, b'1').motion.jumped);
        tick(&mut run, &map, b'0');
        assert!(tick(&mut run, &map, b'1').motion.jumped);
    }

    #[test]
    fn missing_landmark_or_unsupported_walk_cannot_finish_the_visit() {
        let mut map = fixture();
        let mut past = pending(&map);
        map.root.children[0].children[1].children[1].children.pop();
        assert!(past.farewell_arrival(&map).is_err());

        let mut map = fixture();
        // Remove the support stripe between the entry and the scripted target.
        map.root.children[0].children[1].children[0].attributes[0].1 =
            Value::Text("\n\n\n\n\n\n\n\n1111110011111111".into());
        let mut room = pending(&map).farewell_arrival(&map).unwrap().unwrap();
        room.actor = NormalLocomotion {
            horizontal: PixelAxis::new(room.bounds.left + 72),
            horizontal_speed: 0.,
            vertical: NormalVertical::new(PixelAxis::new(room.bounds.top + 64), 0.),
        };
        assert!(room.begin_farewell_visit());
        let idle = RoomInput::from_code(b'0').unwrap();
        assert!((0..60).any(|_| room.step_farewell_visit(idle) == Err(BLOCKED)));
        assert!(!room.farewell_dialogue());
        assert!(!room.finish_farewell_visit());
    }

    #[test]
    fn retry_keeps_the_room_landmark_without_copying_pending_actions() {
        let map = fixture();
        let mut through = pending(&map);
        let mut fresh = start(&map, 0);
        fresh.inherit_farewell_intro(&through);
        assert!(fresh.farewell_intro.is_none());
        let mut room = through.farewell_arrival(&map).unwrap().unwrap();
        let grave = room.farewell_grave();
        room.recovery = Recovery::Absent {
            ticks: 1,
            spawn: RoomRun::spawn_at(&map, FUTURE, 0).unwrap(),
            fell: true,
        };
        let idle = RoomInput::from_code(b'0').unwrap();
        let (_, state) = room
            .step_with_dash_buttons_lifecycle(
                &map,
                idle,
                GripInput::default(),
                DashButtons::default(),
            )
            .unwrap();
        assert_eq!(state, LifecycleEvent::Spawned);
        assert_eq!(room.farewell_grave(), grave);
        assert!(room.farewell_visit_facing().is_none());
        assert!(!room.begin_farewell_visit());
    }

    fn with_inlet() -> Map<'static> {
        let mut map = fixture();
        let rooms = &mut map.root.children[0].children;
        // Widen only the future room. The floor ends two tiles past
        // the gravestone. A much smaller room above contains one cloud.
        rooms[1].attributes[1].1 = Value::Short(256);
        for (room, floor) in rooms.iter_mut().zip(["1111111111111111", "11111111111"]) {
            room.attributes[2].1 = Value::Byte(192);
            room.children[0].attributes[0].1 =
                Value::Text(format!("{}{floor}", "\n".repeat(20)).into());
            for entity in &mut room.children[1].children {
                entity.attributes.iter_mut().find(|a| a.0 == "y").unwrap().1 = Value::Byte(160);
            }
        }
        rooms[0].children[2].children[0].attributes[5].1 = Value::Byte(208);
        rooms.push(node(
            "level",
            vec![
                ("name", Value::Text(INLET.into())),
                ("width", Value::Byte(96)),
                ("height", Value::Byte(96)),
                ("x", Value::Short(296)),
                ("y", Value::Byte(32)),
            ],
            vec![
                node(
                    "solids",
                    vec![("innerText", Value::Text("0".into()))],
                    vec![],
                ),
                node(
                    "entities",
                    vec![],
                    vec![
                        node(
                            "cloud",
                            vec![("x", Value::Byte(48)), ("y", Value::Byte(72))],
                            vec![],
                        ),
                        node(
                            "player",
                            vec![("x", Value::Byte(16)), ("y", Value::Byte(16))],
                            vec![],
                        ),
                    ],
                ),
            ],
        ));
        map
    }

    fn after_visit(map: &Map<'_>) -> RoomRun {
        let mut room = visit(map);
        assert!(room.farewell_boost().is_none());
        assert!(room.begin_farewell_visit());
        for cue in 0..3 {
            for _ in 0..60 {
                if room.farewell_dialogue() {
                    break;
                }
                tick(&mut room, map, b'0');
            }
            assert!(room.farewell_cue(cue));
        }
        assert!(room.finish_farewell_visit());
        room
    }

    fn approach(room: &mut RoomRun, map: &Map<'_>, dash: bool) {
        let [x, _] = room.farewell_boost().unwrap();
        for _ in 0..60 {
            if room.actor.horizontal.position() >= x - 108 {
                break;
            }
            tick(room, map, b'2');
        }
        assert!(tick(room, map, b'3').motion.jumped);
        for _ in 0..24 {
            if room.actor.vertical.speed >= 0. {
                break;
            }
            tick(room, map, b'3');
        }
        if dash {
            let mut buttons = DashButtons::default();
            buttons.ordinary.pressed = true;
            buttons.ordinary.held = true;
            room.step_with_dash_buttons_lifecycle(
                map,
                RoomInput::from_code(b'2').unwrap(),
                GripInput::default(),
                buttons,
            )
            .unwrap();
        }
        for _ in 0..48 {
            // Release before first contact, while still travelling east.
            let key = if room.actor.horizontal.position() >= x - 14 {
                b'0'
            } else {
                b'2'
            };
            let (row, state) = room
                .step_with_dash_buttons_lifecycle(
                    map,
                    RoomInput::from_code(key).unwrap(),
                    GripInput::default(),
                    DashButtons::default(),
                )
                .unwrap();
            if room.farewell_launching() {
                assert_eq!(key, b'0');
                return;
            }
            if row.left_bounds || state == LifecycleEvent::Died {
                return;
            }
        }
    }

    #[test]
    fn earned_launch_uses_live_up_exit_and_rebounds_from_the_inlet_cloud() {
        let map = with_inlet();
        let mut room = after_visit(&map);
        approach(&mut room, &map, true);
        assert!(room.farewell_launching(), "{:?}", room.actor);
        assert!(room.farewell_boost().is_none());
        assert!(room.farewell_arrival(&map).unwrap().is_none());
        let mut rising = false;
        for _ in 0..100 {
            let (row, state) = room
                .step_with_dash_buttons_lifecycle(
                    &map,
                    RoomInput::from_code(b'5').unwrap(),
                    GripInput::default(),
                    DashButtons::default(),
                )
                .unwrap();
            assert_eq!(state, LifecycleEvent::Active);
            assert!(!row.motion.jumped);
            rising |= room.actor.vertical.speed == -240.;
            if row.side_exit == Some(SideExit::Up) {
                break;
            }
        }
        assert!(rising && room.ended);
        // A missing or duplicate support cannot consume the pending exit.
        let mut edited = with_inlet();
        let cloud = edited.root.children[0].children[2].children[1]
            .children
            .remove(0);
        assert!(room.farewell_arrival(&edited).is_err());
        let duplicate = with_inlet().root.children[0].children[2].children[1]
            .children
            .remove(0);
        edited.root.children[0].children[2].children[1]
            .children
            .extend([cloud, duplicate]);
        assert!(room.farewell_arrival(&edited).is_err());
        let mut inlet = room.farewell_arrival(&map).unwrap().unwrap();
        assert!(room.farewell_arrival(&map).unwrap().is_none());
        assert_eq!(inlet.name, INLET);
        assert_eq!(inlet.actor.horizontal, room.actor.horizontal);
        assert_eq!(inlet.actor.vertical.axis, room.actor.vertical.axis);
        assert!(inlet.farewell_inlet_clouds());
        let mut landed = false;
        for _ in 0..140 {
            if inlet.farewell_intro.is_none() {
                break;
            }
            let row = tick(&mut inlet, &map, b'5');
            assert_eq!(inlet.actor.horizontal.position(), inlet.bounds.left + 48);
            landed |= row.motion.blocked_y
                && inlet.actor.vertical.axis.position() == inlet.bounds.bottom - 24;
        }
        assert!(landed && inlet.farewell_intro.is_none());
        assert!(inlet.farewell_supported(inlet.actor));
        tick(&mut inlet, &map, b'0');
        assert_eq!(inlet.actor.vertical.speed, -200.);
        tick(&mut inlet, &map, b'4');
        assert!(inlet.actor.horizontal_speed < 0.);
    }

    #[test]
    fn jumping_short_or_missing_the_authored_alignment_cannot_launch() {
        let mut map = with_inlet();
        let mut short = after_visit(&map);
        approach(&mut short, &map, false);
        assert!(!short.farewell_launching());
        assert!(short.farewell_arrival(&map).unwrap().is_none());
        map.root.children[0].children[2].attributes[3].1 = Value::Short(280);
        assert!(after_visit(&map).farewell_boost().is_none());
    }
}
