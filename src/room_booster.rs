//! Room integration for the green preview bubbles and Mirror Temple red booster.
use super::{CollisionProbe, DashButtons, GripInput, RoomInput, RoomRun, RoomTick, REFERENCE_DT};
use crate::{
    climb::ClimbMotion,
    locomotion::LocomotionTick,
    map::{Node, Value},
    movement::{Direction, PixelAxis},
    room_collision::coord,
    terrain::TerrainError,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RedPhase {
    Ready,
    Holding(u8),
    Startup(u8),
    Flight {
        aim: [i8; 2],
        updates: u8,
        cancel_buffer: u8,
    },
    Impact(u8),
    Returning(u8),
}

/// Read-only state of the sole, non-carried actor in Temple B's opening preview.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TempleBFirstRedPhase {
    Ready,
    InitialHold,
    Held,
    Startup,
    Flight,
    Impact,
    Returning,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TempleBFirstRedDash {
    Inactive,
    Windup,
    Right,
    Other,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TempleBFirstRedStatus {
    pub phase: TempleBFirstRedPhase,
    pub dash_charged: bool,
    pub dash: TempleBFirstRedDash,
}

pub(super) struct RedBooster {
    anchor: [i32; 2],
    phase: RedPhase,
}

impl RedBooster {
    pub(super) fn load_first_temple_b(
        room: &Node<'_>,
        spawn: [i32; 2],
    ) -> Result<Self, TerrainError> {
        const BAD: TerrainError = TerrainError("unsupported Mirror Temple B first red actor");
        let integer = |n: &Node<'_>, k| {
            Self::unique_attribute(n, k).and_then(|v| match v {
                Value::Byte(n) => Some(i32::from(*n)),
                Value::Short(n) => Some(i32::from(*n)),
                Value::Int(n) => Some(*n),
                _ => None,
            })
        };
        let single_group = |name| {
            let mut groups = room.children.iter().filter(|node| node.name == name);
            let one = groups.next().ok_or(BAD)?;
            if groups.next().is_some() {
                return Err(BAD);
            }
            Ok(one)
        };
        let ox = integer(room, "x").ok_or(BAD)?;
        let oy = integer(room, "y").ok_or(BAD)?;
        let width = integer(room, "width").ok_or(BAD)?;
        let height = integer(room, "height").ok_or(BAD)?;
        if !single_group("triggers")?.children.is_empty() {
            return Err(BAD);
        }
        let world_x = |x: i32| ox.checked_add(x).ok_or(BAD);
        let world_y = |y: i32| oy.checked_add(y).ok_or(BAD);
        let entities = &single_group("entities")?.children;
        let mut ids = Vec::new();
        let mut reds = Vec::new();
        let mut hazards = Vec::new();
        let mut other = Vec::new();
        for entity in entities {
            let id = integer(entity, "id").ok_or(BAD)?;
            let x = integer(entity, "x").ok_or(BAD)?;
            let y = integer(entity, "y").ok_or(BAD)?;
            if ids.contains(&id)
                || !entity.children.is_empty()
                || !(0..width).contains(&x)
                || !(0..height).contains(&y)
            {
                return Err(BAD);
            }
            ids.push(id);
            match entity.name {
                "player" => (),
                "booster" => {
                    if !matches!(
                        Self::unique_attribute(entity, "red"),
                        Some(Value::Bool(true))
                    ) {
                        return Err(BAD);
                    }
                    reds.push([world_x(x)?, world_y(y)?]);
                }
                "spikesUp" | "spikesDown"
                    if integer(entity, "width").is_some_and(|n| n > 0 && n <= width - x) =>
                {
                    hazards.push(world_x(x)?)
                }
                "spikesLeft" | "spikesRight"
                    if integer(entity, "height").is_some_and(|n| n > 0 && n <= height - y) =>
                {
                    hazards.push(world_x(x)?)
                }
                "dashSwitchV"
                    if matches!(
                        Self::unique_attribute(entity, "ceiling"),
                        Some(Value::Bool(true))
                    ) =>
                {
                    other.push(world_x(x)?)
                }
                "templeGate" if matches!(Self::unique_attribute(entity, "type"), Some(Value::Text(t)) if t == "NearestSwitch") => {
                    other.push(world_x(x)?)
                }
                _ => return Err(BAD),
            }
        }
        reds.sort_unstable_by_key(|r| r[0]);
        let (&first, remaining) = reds.split_first().ok_or(BAD)?;
        // The private proven sweep starts at the real west spawn. Ensure
        // there is room for its entire fail-closed envelope, bolstered by
        // explicit clearance from every remaining gameplay actor.
        let dx = first[0].checked_sub(spawn[0]).ok_or(BAD)?;
        let dy = first[1].checked_sub(spawn[1]).ok_or(BAD)?;
        let limit = first[0].checked_add(12).ok_or(BAD)?;
        if !(40..=55).contains(&dx)
            || !(-25..=-5).contains(&dy)
            || hazards.is_empty()
            || i64::from(spawn[0]) - 47 < i64::from(ox)
            || i64::from(limit) + 5 >= i64::from(world_x(width)?)
            || i64::from(spawn[1]) - 118 < i64::from(oy)
            || i64::from(spawn[1]) + 49 >= i64::from(world_y(height)?)
            || hazards
                .into_iter()
                .any(|x| i64::from(x) - i64::from(limit) < 16)
            || other
                .into_iter()
                .any(|x| i64::from(x) - i64::from(limit) < 24)
            || remaining
                .iter()
                .any(|r| i64::from(r[0]) - i64::from(limit) < 17)
        {
            return Err(BAD);
        }
        Ok(Self {
            anchor: first,
            phase: RedPhase::Ready,
        })
    }

    fn unique_attribute<'a, 'n>(node: &'n Node<'a>, key: &str) -> Option<&'n Value<'a>> {
        let mut fields = node.attributes.iter().filter(|(k, _)| *k == key);
        let value = &fields.next()?.1;
        fields.next().is_none().then_some(value)
    }

    pub(super) fn load(room: &Node<'_>, name: &str) -> Result<Vec<Self>, TerrainError> {
        const BAD: TerrainError = TerrainError("invalid red booster");
        room.children
            .iter()
            .filter(|n| n.name == "entities")
            .flat_map(|n| &n.children)
            .filter(|n| {
                n.name == "booster"
                    && n.attributes
                        .iter()
                        .any(|(k, v)| *k == "red" && *v == Value::Bool(true))
            })
            .filter(|entity| {
                let position = (coord(entity, "x"), coord(entity, "y"));
                match name {
                    // Only the two boosters on the verified a-12 key loop.
                    "lvl_a-12" => matches!(position, (Some(64), Some(80)) | (Some(272), Some(168))),
                    // Include only the three measured catches in the shaft.
                    "lvl_b-02" => matches!(
                        position,
                        (Some(72), Some(448) | Some(136)) | (Some(248), Some(136))
                    ),
                    // Only the three measured boosters on the west key approach.
                    "lvl_b-03" => matches!(
                        position,
                        (Some(144), Some(144)) | (Some(32), Some(112)) | (Some(184), Some(32))
                    ),
                    // Only the west anchor used by the measured transport.
                    "lvl_b-06" => matches!(position, (Some(304), Some(88))),
                    // Only the two measured catches on the b-09 route.
                    "lvl_b-09" => matches!(position, (Some(48), Some(40)) | (Some(288), Some(128))),
                    // Only the first measured red catch above the north doorway.
                    "lvl_b-16" => matches!(position, (Some(160), Some(944))),
                    // The five measured catches along this linked shaft.
                    "lvl_b-19" => matches!(
                        position,
                        (
                            Some(136) | Some(488) | Some(936) | Some(1208) | Some(1368),
                            Some(96)
                        )
                    ),
                    // Only the first observed red capture in the east shaft.
                    "lvl_c-01c" => position == (Some(56), Some(120)),
                    _ => true,
                }
            })
            .map(|entity| {
                let axis = |key| {
                    coord(room, key)
                        .zip(coord(entity, key))
                        .and_then(|(origin, offset)| origin.checked_add(offset))
                        .ok_or(BAD)
                };
                Ok(Self {
                    anchor: [axis("x")?, axis("y")?],
                    phase: RedPhase::Ready,
                })
            })
            .collect()
    }
}

impl RoomRun {
    pub fn green_booster_markers(&self) -> impl Iterator<Item = [i64; 4]> + '_ {
        self.boosters.iter().filter_map(|bubble| bubble.marker())
    }

    pub(super) fn observe_boosters(&mut self) {
        if self.observe_red_booster() || self.boosters.is_empty() {
            return;
        }
        let Some(mut control) = self.ordinary_dash else {
            return;
        };
        let height = self.collider_height();
        for bubble in &mut self.boosters {
            bubble.advance(control.active.is_some());
        }
        if self.boost_hold.is_some() {
            return;
        }
        for (index, bubble) in self.boosters.iter_mut().enumerate() {
            if bubble.observe(self.actor, height) {
                self.boost_hold = Some(index);
                self.actor.horizontal_speed = 0.0;
                self.actor.vertical.speed = 0.0;
                self.grip.current = None;
                self.grip.stamina = 110.0;
                self.grip.crouched = false;
                control.active = None;
                control.charged = true;
                control.cooldown = 0.0;
                control.refill_delay = 0.0;
                control.button_buffer = 0.0;
                self.ordinary_dash = Some(control);
                return;
            }
        }
    }

    fn move_booster_pose(
        &mut self,
        anchor: [i32; 2],
        stick: [f32; 2],
        release: bool,
    ) -> Option<()> {
        let [x, y] = [self.actor.horizontal, self.actor.vertical.axis];
        let current = [
            x.position() as f32 + x.remainder(),
            y.position() as f32 + y.remainder(),
        ];
        // A standing player hangs from its collider center. Release floors
        // the centered destination before starting the ordinary dash.
        let feet = anchor[1] as f32 + if release { 7.0 } else { 7.5 };
        let target = [anchor[0] as f32 + stick[0], feet + stick[1]];
        let [dx, dy] = [target[0] - current[0], target[1] - current[1]];
        let length = dx.hypot(dy);
        let factor = if release || length <= 80.0 * REFERENCE_DT {
            1.0
        } else {
            80.0 * REFERENCE_DT / length
        };
        let bounds = self.bounds;
        let blocks = |probe, x: i32, y: i32| {
            x.checked_sub(bounds.left)
                .zip(y.checked_sub(bounds.top))
                .is_none_or(|(x, y)| self.collision.blocks_posture(probe, x, y, false))
        };
        self.actor
            .horizontal
            .advance_until_blocked(dx * factor, |x| {
                blocks(CollisionProbe::Horizontal, x, y.position())
            })?;
        let x = self.actor.horizontal.position();
        self.actor
            .vertical
            .axis
            .advance_until_blocked(dy * factor, |y| {
                blocks(
                    if dy <= 0.0 {
                        CollisionProbe::Up
                    } else {
                        CollisionProbe::Down
                    },
                    x,
                    y,
                )
            })?;
        Some(())
    }

    pub(super) fn step_green_booster(
        &mut self,
        index: usize,
        input: RoomInput,
        grip: GripInput,
        pressed: bool,
        buttons: Option<DashButtons>,
    ) -> Option<RoomTick> {
        let dash_edge = pressed || buttons.is_some_and(|b| b.crouch.pressed || b.ordinary.pressed);
        let bubble = self.boosters.get_mut(index)?;
        let release = bubble.step_hold(dash_edge);
        let anchor = bubble.anchor;
        let x: f32 = match input.direction {
            Direction::Left => -1.0,
            Direction::Neutral => 0.0,
            Direction::Right => 1.0,
        };
        let y: f32 = match grip.motion {
            ClimbMotion::Up => -1.0,
            ClimbMotion::Hold => 0.0,
            ClimbMotion::Down => 1.0,
        };
        let scale = 3.0 / x.hypot(y).max(1.0);
        let aim = if release {
            [0.0, 0.0]
        } else {
            [x * scale, y * scale]
        };
        self.move_booster_pose(anchor, aim, release)?;
        if release {
            self.boost_hold = None;
            let row = self.step_dash_button(input, grip, true, buttons)?;
            self.ordinary_dash.as_mut()?.charged = true;
            // The timed release is scheduled after the normal player update.
            self.boost_auto_pause = !dash_edge;
            return Some(row);
        }
        self.previous_jump_held = input.jump_held;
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

    /// The first available red bubble bounds in world space.
    pub fn red_booster_marker(&self) -> Option<[i64; 4]> {
        self.red_booster_markers().next()
    }

    /// The available red bubbles' bounds in world space.
    pub fn red_booster_markers(&self) -> impl Iterator<Item = [i64; 4]> + '_ {
        self.red_boosters
            .iter()
            .filter(|b| b.phase == RedPhase::Ready)
            .map(|b| {
                let [x, y] = b.anchor.map(i64::from);
                [x - 8, y - 8, x + 8, y + 8]
            })
    }

    fn observe_red_booster(&mut self) -> bool {
        if self.ordinary_dash.is_none() {
            return false;
        }
        for bubble in &mut self.red_boosters {
            bubble.phase = match bubble.phase {
                RedPhase::Returning(1) => RedPhase::Ready,
                RedPhase::Returning(ticks) => RedPhase::Returning(ticks - 1),
                phase => phase,
            };
        }
        let current = self.active_red_booster;
        if current
            .map(|i| self.red_boosters[i].phase)
            .or(self.carried_red_booster)
            .is_some_and(|phase| !matches!(phase, RedPhase::Flight { .. }))
        {
            return true;
        }
        let x = i64::from(self.actor.horizontal.position());
        let y = i64::from(self.actor.vertical.axis.position());
        let height = i64::from(self.collider_height());
        let next = self.red_boosters.iter().position(|bubble| {
            if bubble.phase != RedPhase::Ready {
                return false;
            }
            let [cx, cy] = [i64::from(bubble.anchor[0]), i64::from(bubble.anchor[1]) + 2];
            let dx = cx.abs_diff(cx.clamp(x - 4, x + 4));
            let dy = cy.abs_diff(cy.clamp(y - height, y - 2));
            dx < 10 && dy < 10 && dx * dx + dy * dy < 100
        });
        let Some(next) = next else {
            return self.red_booster_driving();
        };
        if let Some(old) = current {
            self.red_boosters[old].phase = RedPhase::Returning(60);
        }
        self.red_boosters[next].phase = RedPhase::Holding(0);
        self.active_red_booster = Some(next);
        self.carried_red_booster = None;
        self.actor.horizontal_speed = 0.0;
        self.actor.vertical.speed = 0.0;
        self.grip.current = None;
        self.grip.stamina = 110.0;
        self.grip.crouched = false;
        if let Some(control) = &mut self.ordinary_dash {
            control.active = None;
            control.charged = true;
            control.cooldown = 0.0;
            control.refill_delay = 0.0;
            control.button_buffer = 0.0;
        }
        true
    }

    fn single_red_actor(&self) -> Option<&RedBooster> {
        match self.red_boosters.as_slice() {
            [actor] => Some(actor),
            _ => None,
        }
    }

    /// The one actor of the opted-in, independently qualified preview.
    pub fn temple_b_first_red_anchor(&self) -> Option<[i32; 2]> {
        self.single_red_actor().map(|actor| actor.anchor)
    }

    /// First true hold, without advancing this actor to launch.
    pub fn temple_b_first_red_held(&self) -> bool {
        self.active_red_booster == Some(0)
            && self
                .single_red_actor()
                .is_some_and(|actor| actor.phase == RedPhase::Holding(0))
    }

    /// Reject a missing, duplicated, foreign, or carried actor instead of
    /// inferring release or recapture from a draw marker or player position.
    pub fn temple_b_first_red_status(&self) -> Option<TempleBFirstRedStatus> {
        use TempleBFirstRedPhase as Phase;
        if self.name != "lvl_a-00" || self.carried_red_booster.is_some() {
            return None;
        }
        let phase = match (self.active_red_booster, self.single_red_actor()?.phase) {
            (None, RedPhase::Ready) => Phase::Ready,
            (Some(0), RedPhase::Holding(0)) => Phase::InitialHold,
            (Some(0), RedPhase::Holding(_)) => Phase::Held,
            (Some(0), RedPhase::Startup(_)) => Phase::Startup,
            (Some(0), RedPhase::Flight { .. }) => Phase::Flight,
            (Some(0), RedPhase::Impact(_)) => Phase::Impact,
            (None, RedPhase::Returning(_)) => Phase::Returning,
            _ => return None,
        };
        let ordinary = self.ordinary_dash.as_ref()?;
        let dash = match ordinary.active.as_ref().map(|attack| attack.resolved_aim()) {
            None => TempleBFirstRedDash::Inactive,
            Some([0.0, 0.0]) => TempleBFirstRedDash::Windup,
            Some([1.0, 0.0]) => TempleBFirstRedDash::Right,
            Some(_) => TempleBFirstRedDash::Other,
        };
        Some(TempleBFirstRedStatus {
            phase,
            dash_charged: ordinary.charged,
            dash,
        })
    }

    pub(super) fn red_booster_driving(&self) -> bool {
        self.active_red_booster.is_some() || self.carried_red_booster.is_some()
    }

    pub(super) fn red_booster_freezing(&self) -> bool {
        self.active_red_booster
            .map(|i| self.red_boosters[i].phase)
            .or(self.carried_red_booster)
            .is_some_and(|phase| matches!(phase, RedPhase::Startup(1..=4)))
    }

    pub(super) fn carry_temple_north_flight(&self, next: &mut Self) {
        if self.name != "lvl_a-01" || next.name != "lvl_a-08" {
            return;
        }
        let Some(bubble) = self
            .active_red_booster
            .and_then(|i| self.red_boosters.get(i))
        else {
            return;
        };
        if bubble.anchor == [1760, -8]
            && matches!(bubble.phase, RedPhase::Flight { aim: [0, -1], .. })
        {
            // The camera handoff completes first. The same red flight then
            // has four stationary updates before its first resumed step.
            next.carried_red_booster = Some(RedPhase::Startup(4));
            next.actor.vertical.speed = self.actor.vertical.speed;
            // The first destination update is already inside the native
            // transition. There are 38 more no-control updates before restart.
            if let Some(handoff) = &mut next.up_handoff {
                handoff.remaining = 38;
            }
        }
    }

    pub(super) fn carry_temple_east_flight(&self, next: &mut Self) {
        if self.name != "lvl_b-19" || next.name != "lvl_b-14" {
            return;
        }
        let Some(bubble) = self
            .active_red_booster
            .and_then(|i| self.red_boosters.get(i))
        else {
            return;
        };
        if bubble.anchor == [6616, -280]
            && matches!(bubble.phase, RedPhase::Flight { aim: [1, 0], .. })
        {
            // The lateral handoff holds movement, then the same red flight
            // resumes instead of restarting in normal movement.
            next.carried_red_booster = Some(bubble.phase);
        }
    }

    fn try_carried_temple_wall_jump(&mut self, input: RoomInput) -> Option<RoomTick> {
        if self.name != "lvl_a-08"
            || self.actor.horizontal.position() != 1760
            || !input.jump_held
            || self.previous_jump_held
            || !matches!(
                self.carried_red_booster,
                Some(RedPhase::Flight { aim: [0, -1], .. })
            )
        {
            return None;
        }
        let bounds = self.bounds;
        let x = self.actor.horizontal.position();
        let y = self.actor.vertical.axis.position();
        let near = x.checked_add(5)?;
        if !self.collision.tile_blocks_posture(
            near.checked_sub(bounds.left)?,
            y.checked_sub(bounds.top)?,
            false,
        ) {
            return None;
        }
        // The carried flight can use the same upward wall-rise motion
        // as an ordinary upward dash, but only beside this wall.
        self.carried_red_booster = None;
        self.actor.horizontal_speed = -170.0;
        self.actor.vertical.start_super_wall_rise();
        self.grip.facing = -1;
        self.grip.crouched = false;
        self.grip.slide_remaining = 1.2;
        self.grip.wall_boost = None;
        self.automatic_jump = false;
        self.jump_buffer = self.jump_buffer.map(|_| 0.0);
        let collision = &self.collision;
        let (blocked_x, blocked_y) =
            self.actor
                .integrate_with_upward_corner(REFERENCE_DT, true, |probe, x, y| {
                    x.checked_sub(bounds.left)
                        .zip(y.checked_sub(bounds.top))
                        .is_none_or(|(x, y)| collision.blocks_posture(probe, x, y, false))
                })?;
        self.previous_jump_held = input.jump_held;
        let left_bounds = !self.in_bounds();
        let side_exit = self.side_exit();
        self.ended = left_bounds || side_exit.is_some();
        Some(RoomTick {
            motion: LocomotionTick {
                before_move_grounded: false,
                jumped: true,
                blocked_x,
                blocked_y,
            },
            left_bounds,
            side_exit,
        })
    }

    pub(super) fn step_red_booster(
        &mut self,
        input: RoomInput,
        grip: GripInput,
        pressed: bool,
        buttons: Option<DashButtons>,
    ) -> Option<RoomTick> {
        if !grip.held {
            if let Some(row) = self.try_carried_temple_wall_jump(input) {
                return Some(row);
            }
        }
        let index = self.active_red_booster;
        let (phase, anchor) = if let Some(i) = index {
            let b = self.red_boosters.get(i)?;
            (b.phase, b.anchor)
        } else {
            (self.carried_red_booster?, [0; 2])
        };
        let mut cancel_buffer = 0;
        if let RedPhase::Flight {
            aim,
            updates,
            cancel_buffer: previous,
        } = phase
        {
            let from_a01 =
                aim == [1, 0]
                    && self.name == "lvl_a-01"
                    && input.direction == Direction::Neutral
                    && self.red_boosters.iter().enumerate().all(|(other, bubble)| {
                        Some(other) == index || anchor[1] < bubble.anchor[1]
                    });
            let from_a12 = self.name == "lvl_a-12"
                && matches!(
                    (
                        anchor[0].checked_sub(self.bounds.left),
                        anchor[1].checked_sub(self.bounds.top),
                        aim,
                        input.direction,
                    ),
                    (Some(64), Some(80), [1, 0], Direction::Right)
                        | (Some(272), Some(168), [-1, 0], Direction::Left)
                );
            // The measured central-shaft press leaves the rightward flight
            // from the western upper Depths booster, not the other anchors.
            let from_b02 = self.name == "lvl_b-02"
                && anchor[0].checked_sub(self.bounds.left) == Some(72)
                && anchor[1].checked_sub(self.bounds.top) == Some(136)
                && aim == [1, 0]
                && input.direction == Direction::Neutral
                && matches!(
                    self.actor
                        .horizontal
                        .position()
                        .checked_sub(self.bounds.left),
                    Some(152..=160)
                );
            // Only downward presses past the upper floor and above the
            // measured lower b-09 pillar use this cancellation.
            let from_b09 = self.name == "lvl_b-09"
                && anchor[0].checked_sub(self.bounds.left) == Some(48)
                && anchor[1].checked_sub(self.bounds.top) == Some(40)
                && aim == [1, 0]
                && input.direction == Direction::Neutral
                && matches!(
                    self.actor
                        .horizontal
                        .position()
                        .checked_sub(self.bounds.left),
                    Some(176..=192)
                );
            // The lower red's measured return is already level with the
            // west lip when this upward cancel clears the short wall.
            let from_b09_west = self.temple_depths_b09
                && anchor == [4448, -696]
                && aim == [-1, 0]
                && input.direction == Direction::Neutral
                && matches!(self.actor.horizontal.position(), 4196..=4204)
                && self.actor.vertical.axis.position() == -689;
            if (grip.motion == ClimbMotion::Up
                && (from_a01 || from_a12 || from_b02 || from_b09_west))
                || (grip.motion == ClimbMotion::Down && from_b09)
            {
                let fresh = buttons.is_some_and(|b| b.ordinary.pressed && !b.crouch.pressed);
                // The ordinary 0.08 s input window covers the press and
                // four later updates at 60 Hz. Release cancels the buffer.
                cancel_buffer = if fresh {
                    5
                } else if buttons.is_some_and(|b| b.ordinary.held && !b.crouch.pressed) {
                    previous.saturating_sub(1)
                } else {
                    0
                };
                let ready = if from_a12 { 11 } else { 10 };
                if updates >= ready && (from_a01 && pressed || cancel_buffer > 0) {
                    self.red_boosters.get_mut(index?)?.phase = RedPhase::Returning(60);
                    self.active_red_booster = None;
                    return self.step_dash_button(input, grip, true, buttons);
                }
            }
        }
        let mut motion = LocomotionTick {
            before_move_grounded: false,
            jumped: false,
            blocked_x: false,
            blocked_y: false,
        };
        let phase =
            match phase {
                RedPhase::Holding(age) => {
                    let edge =
                        pressed || buttons.is_some_and(|b| b.crouch.pressed || b.ordinary.pressed);
                    if age >= 16 || edge {
                        self.move_booster_pose(anchor, [0.0; 2], true)?;
                        // Handoff parks at the centered whole-pixel destination.
                        for (axis, coordinate) in [
                            (&mut self.actor.horizontal, anchor[0]),
                            (&mut self.actor.vertical.axis, anchor[1].checked_add(7)?),
                        ] {
                            if axis.position() == coordinate {
                                *axis = PixelAxis::new(coordinate);
                            }
                        }
                        RedPhase::Startup(if edge { 3 } else { 4 })
                    } else {
                        let x: f32 = match input.direction {
                            Direction::Left => -1.0,
                            Direction::Neutral => 0.0,
                            Direction::Right => 1.0,
                        };
                        let y: f32 = match grip.motion {
                            ClimbMotion::Up => -1.0,
                            ClimbMotion::Hold => 0.0,
                            ClimbMotion::Down => 1.0,
                        };
                        self.move_booster_pose(anchor, [x * 3.0, y * 3.0], false)?;
                        RedPhase::Holding(age + 1)
                    }
                }
                RedPhase::Startup(ticks) if ticks > 0 => RedPhase::Startup(ticks - 1),
                RedPhase::Startup(_) | RedPhase::Flight { .. } => {
                    let (aim, updates) = match phase {
                        RedPhase::Flight { aim, updates, .. } => (aim, updates),
                        _ if index.is_none() => ([0, -1], 0),
                        _ => {
                            let x = match input.direction {
                                Direction::Left => -1,
                                Direction::Neutral => 0,
                                Direction::Right => 1,
                            };
                            let y = match grip.motion {
                                ClimbMotion::Up => -1,
                                ClimbMotion::Hold => 0,
                                ClimbMotion::Down => 1,
                            };
                            let aim = if [x, y] == [0, 0] {
                                [if self.grip.facing < 0 { -1 } else { 1 }, 0]
                            } else {
                                [x, y]
                            };
                            (aim, 0)
                        }
                    };
                    let flying = RedPhase::Flight {
                        aim,
                        updates: updates.saturating_add(1),
                        cancel_buffer,
                    };
                    let [sx, sy] = aim;
                    let scalar = if sx != 0 && sy != 0 {
                        240.0 * std::f32::consts::FRAC_1_SQRT_2
                    } else {
                        240.0
                    };
                    self.actor.horizontal_speed = f32::from(sx) * scalar;
                    self.actor.vertical.speed = f32::from(sy) * scalar;
                    if sx != 0 {
                        self.grip.facing = i32::from(sx);
                    }
                    let bounds = self.bounds;
                    let collision = &self.collision;
                    // The verified a-01 vertical launch can slide four pixels
                    // around a ceiling corner without leaving red flight.
                    let corner = self.name == "lvl_a-01" && aim == [0, -1];
                    let before_y = self.actor.vertical.axis.position();
                    (motion.blocked_x, motion.blocked_y) = self
                        .actor
                        .integrate_with_upward_corner(REFERENCE_DT, corner, |probe, x, y| {
                            x.checked_sub(bounds.left)
                                .zip(y.checked_sub(bounds.top))
                                .is_none_or(|(x, y)| collision.blocks_posture(probe, x, y, false))
                        })?;
                    if self.temple_depths_b09 && anchor == [4448, -696] && aim == [0, -1] {
                        self.press_b09_ceiling_switch(before_y);
                    }
                    let hit_switch = sx == 1 && motion.blocked_x && self.press_temple_gate_switch();
                    if hit_switch {
                        self.actor.horizontal_speed = f32::from(sx) * scalar;
                        flying
                    } else if motion.blocked_x || motion.blocked_y {
                        if motion.blocked_x {
                            self.actor.horizontal_speed = 0.0;
                        }
                        if motion.blocked_y {
                            self.actor.vertical.speed = 0.0;
                        }
                        RedPhase::Impact(7)
                    } else {
                        flying
                    }
                }
                RedPhase::Impact(ticks) => {
                    let bounds = self.bounds;
                    let collision = &self.collision;
                    (motion.blocked_x, motion.blocked_y) =
                        self.actor.integrate_velocity(REFERENCE_DT, |probe, x, y| {
                            x.checked_sub(bounds.left)
                                .zip(y.checked_sub(bounds.top))
                                .is_none_or(|(x, y)| collision.blocks_posture(probe, x, y, false))
                        })?;
                    if ticks == 1 {
                        RedPhase::Returning(60)
                    } else {
                        RedPhase::Impact(ticks - 1)
                    }
                }
                _ => return None,
            };
        if let Some(i) = index {
            self.red_boosters.get_mut(i)?.phase = phase;
            if matches!(phase, RedPhase::Returning(_)) {
                self.active_red_booster = None;
            }
        } else {
            self.carried_red_booster = if matches!(phase, RedPhase::Returning(_)) {
                None
            } else {
                Some(phase)
            };
        }
        self.previous_jump_held = input.jump_held;
        let left_bounds = !self.in_bounds();
        let side_exit = self.side_exit();
        self.ended = left_bounds || side_exit.is_some();
        Some(RoomTick {
            motion,
            left_bounds,
            side_exit,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        locomotion::NormalLocomotion, map::Map, room_run::LifecycleEvent, vertical::NormalVertical,
    };

    #[test]
    fn temple_b09_lower_red_can_cancel_up_at_the_measured_west_lip() {
        use crate::room_run::DashInput;
        let level = Node {
            name: "level",
            attributes: vec![
                ("name", Value::Text("lvl_b-09".into())),
                ("x", Value::Int(4160)),
                ("y", Value::Int(-824)),
                ("width", Value::Int(320)),
                ("height", Value::Int(184)),
            ],
            children: vec![Node {
                name: "solids",
                attributes: vec![("innerText", Value::Text("0".repeat(40).into()))],
                children: vec![],
            }],
        };
        let map = Map {
            name: "5-MirrorTemple",
            root: Node {
                name: "Map",
                attributes: vec![],
                children: vec![Node {
                    name: "levels",
                    attributes: vec![],
                    children: vec![level],
                }],
            },
        };
        for (x, y, anchor, direction, motion, pressed, cancels) in [
            (
                4204,
                -689,
                [4448, -696],
                [-1, 0],
                ClimbMotion::Up,
                true,
                true,
            ),
            (
                4200,
                -689,
                [4448, -696],
                [-1, 0],
                ClimbMotion::Up,
                true,
                true,
            ),
            (
                4196,
                -689,
                [4448, -696],
                [-1, 0],
                ClimbMotion::Up,
                true,
                true,
            ),
            (
                4208,
                -689,
                [4448, -696],
                [-1, 0],
                ClimbMotion::Up,
                true,
                false,
            ),
            (
                4204,
                -688,
                [4448, -696],
                [-1, 0],
                ClimbMotion::Up,
                true,
                false,
            ),
            (
                4204,
                -689,
                [4208, -784],
                [-1, 0],
                ClimbMotion::Up,
                true,
                false,
            ),
            (
                4204,
                -689,
                [4448, -696],
                [1, 0],
                ClimbMotion::Up,
                true,
                false,
            ),
            (
                4204,
                -689,
                [4448, -696],
                [-1, 0],
                ClimbMotion::Down,
                true,
                false,
            ),
            (
                4204,
                -689,
                [4448, -696],
                [-1, 0],
                ClimbMotion::Up,
                false,
                false,
            ),
        ] {
            let actor = NormalLocomotion {
                horizontal: PixelAxis::new(x),
                horizontal_speed: (direction[0] as f32) * 240.0,
                vertical: NormalVertical::new(PixelAxis::new(y), 0.0),
            };
            let mut r = RoomRun::load(&map, "lvl_b-09", actor).unwrap();
            r.enable_ordinary_dash();
            r.red_boosters.push(RedBooster {
                anchor,
                phase: RedPhase::Flight {
                    aim: direction,
                    updates: 60,
                    cancel_buffer: 0,
                },
            });
            r.active_red_booster = Some(0);
            let input = RoomInput {
                direction: Direction::Neutral,
                jump_held: false,
            };
            let grip = GripInput {
                held: false,
                motion,
            };
            let buttons = DashButtons {
                ordinary: DashInput {
                    pressed,
                    held: pressed,
                },
                crouch: DashInput::default(),
            };
            let (_, life) = r
                .step_with_dash_buttons_lifecycle(&map, input, grip, buttons)
                .unwrap();
            assert_eq!(life, LifecycleEvent::Active);
            assert_eq!(r.active_red_booster.is_none(), cancels);
            if cancels {
                for _ in 0..4 {
                    let (_, life) = r
                        .step_with_dash_buttons_lifecycle(&map, input, grip, DashButtons::default())
                        .unwrap();
                    assert_eq!(life, LifecycleEvent::Active);
                }
                assert_eq!(r.actor.horizontal.position(), x);
                assert_eq!(r.actor.vertical.axis.position(), y - 4);
                assert_eq!(r.actor.vertical.speed, -240.0);
            }
        }
    }

    #[test]
    fn only_the_last_eastward_temple_booster_survives_the_timed_side_handoff() {
        use crate::room_run::SideExit;

        let level = |name: &'static str, x, width| Node {
            name: "level",
            attributes: vec![
                ("name", Value::Text(name.into())),
                ("x", Value::Int(x)),
                ("y", Value::Int(-376)),
                ("width", Value::Int(width)),
                ("height", Value::Int(184)),
            ],
            children: vec![],
        };
        for (map_name, anchor, aim, carries) in [
            ("5-MirrorTemple", [6616, -280], [1, 0], true),
            ("5-MirrorTemple", [6456, -280], [1, 0], false),
            ("5-MirrorTemple", [6616, -280], [0, 1], false),
            ("other", [6616, -280], [1, 0], false),
        ] {
            let map = Map {
                name: map_name,
                root: Node {
                    name: "Map",
                    attributes: vec![],
                    children: vec![Node {
                        name: "levels",
                        attributes: vec![],
                        children: vec![level("lvl_b-19", 5248, 1960), level("lvl_b-14", 7208, 320)],
                    }],
                },
            };
            let actor = NormalLocomotion {
                horizontal: PixelAxis::new(7205),
                horizontal_speed: 240.0,
                vertical: NormalVertical::new(PixelAxis::new(-273), 0.0),
            };
            let mut from = RoomRun::load(&map, "lvl_b-19", actor).unwrap();
            from.enable_ordinary_dash();
            from.enable_timed_side_handoffs();
            from.red_boosters = vec![RedBooster {
                anchor,
                phase: RedPhase::Flight {
                    aim,
                    updates: 180,
                    cancel_buffer: 0,
                },
            }];
            from.active_red_booster = Some(0);
            from.ended = true;
            let mut next = from.enter_side_room(&map, SideExit::Right).unwrap();
            let input = RoomInput {
                direction: Direction::Neutral,
                jump_held: false,
            };
            for _ in 0..40 {
                let row = next
                    .step_with_dash(input, GripInput::default(), false)
                    .unwrap();
                assert!(!row.left_bounds);
                assert_eq!(next.carried_red_booster.is_some(), carries);
            }
            assert_eq!(next.actor.horizontal.position(), 7212);
            next.step_with_dash(input, GripInput::default(), false)
                .unwrap();
            assert_eq!(next.red_booster_driving(), carries);
            if carries {
                assert_eq!(next.actor.horizontal.position(), 7216);
                assert_eq!(next.actor.horizontal_speed, 240.0);
                assert_eq!(next.actor.vertical.axis.position(), -273);
                assert_eq!(next.actor.vertical.speed, 0.0);
            }
        }
    }

    #[test]
    fn temple_b16_loads_and_catches_only_the_measured_first_red() {
        let marker = |x, y| Node {
            name: "booster",
            attributes: vec![
                ("x", Value::Int(x)),
                ("y", Value::Int(y)),
                ("red", Value::Bool(true)),
            ],
            children: vec![],
        };
        let level = Node {
            name: "level",
            attributes: vec![
                ("name", Value::Text("lvl_b-16".into())),
                ("x", Value::Int(7208)),
                ("y", Value::Int(-1408)),
                ("width", Value::Int(320)),
                ("height", Value::Int(1032)),
            ],
            children: vec![Node {
                name: "entities",
                attributes: vec![],
                children: vec![marker(160, 944), marker(160, 952), marker(168, 944)],
            }],
        };
        let map = Map {
            name: "5-MirrorTemple",
            root: Node {
                name: "Map",
                attributes: vec![],
                children: vec![Node {
                    name: "levels",
                    attributes: vec![],
                    children: vec![level],
                }],
            },
        };
        for (y, catches) in [(-439, false), (-443, true)] {
            let actor = NormalLocomotion {
                horizontal: PixelAxis::new(7364),
                horizontal_speed: 0.0,
                vertical: NormalVertical::new(PixelAxis::new(y), -240.0),
            };
            let mut r = RoomRun::load(&map, "lvl_b-16", actor).unwrap();
            r.enable_ordinary_dash();
            assert_eq!(
                r.red_booster_markers().collect::<Vec<_>>(),
                vec![[7360, -472, 7376, -456]]
            );
            assert_eq!(r.observe_red_booster(), catches);
            assert_eq!(r.active_red_booster, catches.then_some(0));
            assert_eq!(r.actor.vertical.speed, if catches { 0.0 } else { -240.0 });
        }
    }

    #[test]
    fn carried_red_wall_jump_needs_a_fresh_jump_and_the_nearby_wall() {
        let room = Node {
            name: "level",
            attributes: vec![
                ("name", Value::Text("lvl_a-08".into())),
                ("x", Value::Int(1744)),
                ("y", Value::Int(-544)),
                ("width", Value::Int(48)),
                ("height", Value::Int(80)),
            ],
            children: vec![Node {
                name: "solids",
                attributes: vec![(
                    "innerText",
                    Value::Text("000000\n000100\n000100\n000100\n000100".into()),
                )],
                children: vec![],
            }],
        };
        let map = Map {
            name: "5-MirrorTemple",
            root: Node {
                name: "Map",
                attributes: vec![],
                children: vec![Node {
                    name: "levels",
                    attributes: vec![],
                    children: vec![room],
                }],
            },
        };
        for (y, jump, same_held, kicks) in [
            (-520, true, false, true),
            (-520, false, false, false),
            (-520, true, true, false),
            (-537, true, false, false),
        ] {
            let actor = NormalLocomotion {
                horizontal: PixelAxis::new(1760),
                horizontal_speed: 0.0,
                vertical: NormalVertical::new(PixelAxis::new(y), -240.0),
            };
            let mut r = RoomRun::load(&map, "lvl_a-08", actor).unwrap();
            r.enable_ordinary_dash();
            r.carried_red_booster = Some(RedPhase::Flight {
                aim: [0, -1],
                updates: 25,
                cancel_buffer: 0,
            });
            r.previous_jump_held = same_held;
            let (row, life) = r
                .step_with_dash_buttons_lifecycle(
                    &map,
                    RoomInput {
                        direction: Direction::Neutral,
                        jump_held: jump,
                    },
                    GripInput::default(),
                    DashButtons::default(),
                )
                .unwrap();
            assert_eq!(life, LifecycleEvent::Active);
            assert_eq!(row.motion.jumped, kicks);
            assert_eq!(
                r.actor.horizontal.position(),
                if kicks { 1757 } else { 1760 }
            );
            assert_eq!(
                (r.actor.horizontal_speed, r.actor.vertical.speed),
                if kicks {
                    (-170.0, -160.0)
                } else {
                    (0.0, -240.0)
                },
            );
            assert_eq!(r.carried_red_booster.is_none(), kicks);
        }
    }
    #[test]
    fn temple_a12_ordinary_diagonal_exit_respects_the_measured_buffer() {
        use crate::room_run::DashInput;
        let level = Node {
            name: "level",
            attributes: vec![
                ("name", Value::Text("lvl_a-12".into())),
                ("x", Value::Int(0)),
                ("y", Value::Int(0)),
                ("width", Value::Int(400)),
                ("height", Value::Int(272)),
            ],
            children: vec![Node {
                name: "solids",
                attributes: vec![("innerText", Value::Text("0".repeat(50).into()))],
                children: vec![],
            }],
        };
        let map = Map {
            name: "5-MirrorTemple",
            root: Node {
                name: "Map",
                attributes: vec![],
                children: vec![Node {
                    name: "levels",
                    attributes: vec![],
                    children: vec![level],
                }],
            },
        };
        for (anchor, aim, direction) in [
            ([64, 80], [1, 0], Direction::Right),
            ([272, 168], [-1, 0], Direction::Left),
        ] {
            for (age, hold, crouch, stick, switch_at) in [
                (10, 1, false, direction, None),
                (11, 1, false, direction, Some(0)),
                (7, 5, false, direction, Some(4)),
                (6, 5, false, direction, None),
                (11, 5, true, direction, None),
                (11, 5, false, Direction::Neutral, None),
            ] {
                let actor = NormalLocomotion {
                    horizontal: PixelAxis::new(anchor[0]),
                    horizontal_speed: 240.0 * f32::from(aim[0]),
                    vertical: NormalVertical::new(PixelAxis::new(anchor[1] + 7), 0.0),
                };
                let mut r = RoomRun::load(&map, "lvl_a-12", actor).unwrap();
                r.enable_ordinary_dash();
                r.red_boosters = vec![RedBooster {
                    anchor,
                    phase: RedPhase::Flight {
                        aim,
                        updates: age,
                        cancel_buffer: 0,
                    },
                }];
                r.active_red_booster = Some(0);
                let mut exited = None;
                for i in 0..7 {
                    let dash = DashInput {
                        pressed: i == 0,
                        held: i < hold,
                    };
                    let buttons = if crouch {
                        DashButtons {
                            ordinary: DashInput::default(),
                            crouch: dash,
                        }
                    } else {
                        DashButtons {
                            ordinary: dash,
                            crouch: DashInput::default(),
                        }
                    };
                    let (_, life) = r
                        .step_with_dash_buttons_lifecycle(
                            &map,
                            RoomInput {
                                direction: stick,
                                jump_held: false,
                            },
                            GripInput {
                                held: false,
                                motion: ClimbMotion::Up,
                            },
                            buttons,
                        )
                        .unwrap();
                    assert_eq!(life, LifecycleEvent::Active);
                    if !r.red_booster_driving() {
                        exited = Some(i);
                        break;
                    }
                }
                assert_eq!(exited, switch_at);
            }
        }
    }
}

#[cfg(test)]
mod temple_b_first_red_tests {
    use super::*;
    use std::borrow::Cow;

    const SPAWN: [i32; 2] = [1060, -88];
    fn node(
        name: &'static str,
        attrs: Vec<(&'static str, Value<'static>)>,
        children: Vec<Node<'static>>,
    ) -> Node<'static> {
        Node {
            name,
            attributes: attrs,
            children,
        }
    }
    fn entity(
        name: &'static str,
        id: i32,
        x: i32,
        y: i32,
        mut attrs: Vec<(&'static str, Value<'static>)>,
    ) -> Node<'static> {
        attrs.extend([
            ("id", Value::Int(id)),
            ("x", Value::Int(x)),
            ("y", Value::Int(y)),
        ]);
        node(name, attrs, vec![])
    }
    fn room() -> Node<'static> {
        node(
            "level",
            vec![
                ("x", Value::Int(1000)),
                ("y", Value::Int(-220)),
                ("width", Value::Int(400)),
                ("height", Value::Int(240)),
            ],
            vec![
                node(
                    "entities",
                    vec![],
                    vec![
                        entity("booster", 7, 188, 144, vec![("red", Value::Bool(true))]),
                        entity("spikesLeft", 5, 210, 120, vec![("height", Value::Int(8))]),
                        entity("booster", 3, 108, 116, vec![("red", Value::Bool(true))]),
                        entity(
                            "dashSwitchV",
                            6,
                            220,
                            16,
                            vec![("ceiling", Value::Bool(true))],
                        ),
                        entity(
                            "templeGate",
                            9,
                            260,
                            16,
                            vec![("type", Value::Text(Cow::Borrowed("NearestSwitch")))],
                        ),
                    ],
                ),
                node("triggers", vec![], vec![]),
            ],
        )
    }
    fn set(node: &mut Node<'static>, key: &str, value: Value<'static>) {
        node.attributes
            .iter_mut()
            .find(|(k, _)| *k == key)
            .unwrap()
            .1 = value;
    }
    #[test]
    fn westmost_typed_red_becomes_one_ready_actor_independent_of_order() {
        let mut r = room();
        for _ in 0..2 {
            let actor = RedBooster::load_first_temple_b(&r, SPAWN).unwrap();
            assert_eq!(actor.anchor, [1108, -104]);
            assert!(actor.phase == RedPhase::Ready);
            r.children[0].children.reverse();
        }
    }
    #[test]
    fn rejects_ties_malformed_roles_duplicate_fields_and_unsafe_overlaps() {
        for case in 0..13 {
            let mut r = room();
            let nodes = &mut r.children[0].children;
            match case {
                0 => set(&mut nodes[0], "x", Value::Int(108)),
                1 => set(&mut nodes[0], "x", Value::Int(135)),
                2 => nodes[1].name = "unknown_actor",
                3 => set(&mut nodes[2], "red", Value::Bool(false)),
                4 => nodes[2].attributes.push(("red", Value::Bool(true))),
                5 => nodes[3].attributes.push(("ceiling", Value::Bool(true))),
                6 => nodes[4]
                    .attributes
                    .push(("type", Value::Text(Cow::Borrowed("NearestSwitch")))),
                7 => set(&mut nodes[1], "height", Value::Int(-1)),
                8 => set(&mut nodes[1], "x", Value::Int(130)),
                9 => set(&mut nodes[3], "x", Value::Int(140)),
                10 => set(&mut nodes[1], "id", Value::Int(7)),
                11 => nodes[2].attributes.push(("x", Value::Int(108))),
                12 => r.children[1]
                    .children
                    .push(node("unknown_trigger", vec![], vec![])),
                _ => unreachable!(),
            }
            assert!(
                RedBooster::load_first_temple_b(&r, SPAWN).is_err(),
                "accepted {case}"
            );
        }
    }
}
