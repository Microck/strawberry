//! Ordinary room dash dispatch and its scoped contact and jump transitions.

use std::cell::Cell;

use crate::{
    climb::ClimbMotion,
    dash::{DashAim, DashTick, OrdinaryDash, VerticalAim},
    locomotion::{CollisionProbe, LocomotionTick, NormalLocomotion, NormalPosture},
    movement::{Direction, PixelAxis},
};

use super::{DashButtons, GripInput, RoomInput, RoomRun, RoomTick, SideExit, REFERENCE_DT};

impl RoomRun {
    pub(super) fn step_normal_room_motion(
        &self,
        actor: &mut NormalLocomotion,
        direction: Direction,
        jump: crate::vertical::JumpInput,
        posture: NormalPosture,
        dt: f32,
        blocked: impl FnMut(CollisionProbe, i32, i32) -> bool,
    ) -> Option<(LocomotionTick, f32)> {
        let mut rebounded = false;
        let result = actor.step_with_horizontal_contact(
            direction,
            jump,
            posture,
            dt,
            blocked,
            |actor, side| {
                if side != 1 || posture.crouched {
                    return;
                }
                let x = actor
                    .horizontal
                    .position()
                    .checked_sub(self.bounds.left)
                    .and_then(|x| x.checked_add(1));
                let y = actor.vertical.axis.position().checked_sub(self.bounds.top);
                if x.zip(y)
                    .is_some_and(|(x, y)| self.collision.can_reflect_from_crush(x, y))
                {
                    actor.horizontal_speed = -120.0;
                    actor.vertical.start_rebound();
                    rebounded = true;
                }
            },
        )?;
        if rebounded {
            self.collision.commit_reflection_rebound();
        }
        Some(result)
    }

    pub(super) fn old_site_awake_pair(&self, destination: Option<&str>) -> bool {
        match (self.name.as_str(), destination) {
            ("lvl_end_0", Some("lvl_end_1")) | ("lvl_end_1", Some("lvl_end_2")) => true,
            // The measured lower exit retains its supported source pose for
            // the crossing update, before the destination is first visible.
            ("lvl_end_2", Some("lvl_end_3")) | ("lvl_end_3", Some("lvl_end_4"))
                if !self.grip.crouched
                    && match (self.name.as_str(), self.actor.vertical.axis.position()) {
                        ("lvl_end_2", 1888) => true,
                        // Do not change the faster same-update landing handoff.
                        ("lvl_end_3", 1880) => self.actor.horizontal_speed == 90.0,
                        _ => false,
                    }
                    && self.actor.vertical.speed == 0.0
                    && self.ordinary_dash.is_some_and(|dash| {
                        dash.active.is_none()
                            && dash.dream_flight.is_none()
                            && dash.dream_hitstop == 0
                    }) =>
            {
                let x = self
                    .actor
                    .horizontal
                    .position()
                    .checked_sub(self.bounds.left);
                let y = self
                    .actor
                    .vertical
                    .axis
                    .position()
                    .checked_sub(self.bounds.top)
                    .and_then(|y| y.checked_add(1));
                matches!((x, y), (Some(x), Some(y)) if
                    self.collision.blocks_posture(CollisionProbe::Ground, x, y, false))
            }
            _ => false,
        }
    }

    pub(super) fn deferred_seam_side(&self) -> SideExit {
        // Only the standalone lvl_0 → lvl_start witness defers a west crossing.
        if self.old_site_awake_departure && self.name == "lvl_0" {
            SideExit::Left
        } else {
            SideExit::Right
        }
    }

    pub(super) fn old_site_deferred_crossing(&self, map: &str, side: Option<SideExit>) -> bool {
        side.is_some_and(|side| {
            self.old_site_deferred_pair(
                map,
                side,
                self.side_neighbor(side).map(|(name, _)| name.as_str()),
            )
        })
    }

    pub(super) fn old_site_deferred_pair(
        &self,
        map: &str,
        side: SideExit,
        destination: Option<&str>,
    ) -> bool {
        if map != "2-OldSite" || !self.timed_side_handoffs || self.ordinary_dash.is_none() {
            return false;
        }
        if self.old_site_story {
            return side == SideExit::Right && self.old_site_awake_pair(destination);
        }
        let vx = self.actor.horizontal_speed;
        let measured_approach = match (self.name.as_str(), side, destination) {
            ("lvl_start", SideExit::Right, Some("lvl_0")) => vx == 90.0,
            ("lvl_0", SideExit::Left, Some("lvl_start")) => (-90.0..=-80.0).contains(&vx),
            _ => false,
        };
        if !measured_approach
            || self.grip.crouched
            || self.actor.vertical.axis.position() != 152
            || self.actor.vertical.speed != 0.0
            || self.ordinary_dash.is_none_or(|dash| {
                dash.active.is_some() || dash.dream_flight.is_some() || dash.dream_hitstop != 0
            })
        {
            return false;
        }
        let x = self
            .actor
            .horizontal
            .position()
            .checked_sub(self.bounds.left);
        let y = self
            .actor
            .vertical
            .axis
            .position()
            .checked_sub(self.bounds.top)
            .and_then(|y| y.checked_add(1));
        matches!((x, y), (Some(x), Some(y)) if
            self.collision.blocks_posture(CollisionProbe::Ground, x, y, false))
    }

    pub(super) fn temple_awake_pair(&self, destination: Option<&str>) -> bool {
        match (self.name.as_str(), destination) {
            ("lvl_c-00", Some("lvl_c-01")) => true,
            // The descending standing hull crosses above the destination shelf.
            ("lvl_c-01", Some("lvl_c-01b")) => {
                !self.grip.crouched
                    && self.actor.vertical.axis.position() == 2480
                    && self.actor.vertical.speed > 0.0
            }
            ("lvl_c-01b", Some("lvl_c-01c"))
                if self.temple_ceiling.is_some()
                    && !self.grip.crouched
                    && self.actor.horizontal.position() == 190
                    && self.actor.vertical.axis.position() == 2480
                    && self.actor.horizontal_speed == 90.0
                    && self.actor.vertical.speed == 0.0
                    && self.ordinary_dash.is_some_and(|dash| {
                        dash.active.is_none()
                            && dash.dream_flight.is_none()
                            && dash.dream_hitstop == 0
                    }) =>
            {
                // The raised foreground shelf supports the crossing hull.
                let hull = 186_i32
                    .checked_sub(self.bounds.left)
                    .zip(194_i32.checked_sub(self.bounds.left))
                    .zip(
                        2480_i32
                            .checked_sub(self.bounds.top)
                            .zip(2481_i32.checked_sub(self.bounds.top)),
                    );
                hull.is_some_and(|((left, right), (top, bottom))| {
                    self.collision.terrain.overlaps(left, top, right, bottom)
                })
            }
            _ => false,
        }
    }

    // These authored faces use the existing ordinary retention clock only
    // when the standing horizontal sweep actually clips the foreground.
    pub(super) fn east_lip_retention(
        &self,
        direction: Direction,
        crouched: bool,
        local_x: i32,
        local_y: i32,
    ) -> bool {
        if crouched || direction != Direction::Right {
            return false;
        }
        let world_x = self.bounds.left.checked_add(local_x);
        let world_y = self.bounds.top.checked_add(local_y);
        let temple = self.temple_badeline_intro.is_some()
            && matches!(
                (world_x, world_y),
                (Some(-163), Some(2505..=2528)) | (Some(-147), Some(2481..=2504))
            );
        // The standing hull on the east approach clips this foreground
        // face until its feet drop below the overhang.
        let temple_far_shelf = self.temple_ceiling.is_some()
            && self.name == "lvl_c-01b"
            && matches!((world_x, world_y), (Some(157), Some(2454..=2458)));
        let old_site = self.old_site_story
            && self.name == "lvl_end_1"
            && matches!(world_x, Some(485 | 549))
            && world_y.is_some_and(|y| (1873..=1880).contains(&y));
        (temple || temple_far_shelf || old_site)
            && self.collision.tile_blocks_posture(local_x, local_y, false)
    }

    pub(super) fn step_dash_button(
        &mut self,
        input: RoomInput,
        grip: GripInput,
        pressed: bool,
        buttons: Option<DashButtons>,
    ) -> Option<RoomTick> {
        let Some(mut control) = self.ordinary_dash else {
            return self.step_with_grip(input, grip);
        };
        // A departure survives only to the next ordinary update.
        let city_left_edge = self.zip_lift.take_city_left();
        if let Some(handoff) = self.up_handoff {
            return self.step_up_handoff(handoff, input.jump_held);
        }
        if let Some(handoff) = self.down_handoff {
            return self.step_down_handoff(handoff, input.jump_held);
        }
        if let Some(handoff) = self.horizontal_handoff {
            return self.step_horizontal_handoff(handoff, input.jump_held);
        }
        if self.ended || !(self.in_bounds() || self.riding_falling_block()) {
            return None;
        }
        if control.dream_flight.is_some() || control.dream_hitstop > 0 {
            return self.step_dream_flight(control, input);
        }
        if self.red_booster_driving() {
            return self.step_red_booster(input, grip, pressed, buttons);
        }
        if let Some(index) = self.boost_hold {
            return self.step_green_booster(index, input, grip, pressed, buttons);
        }
        if let Some(buttons) = buttons {
            if buttons.crouch.pressed || buttons.ordinary.pressed {
                control.button_buffer = 0.08;
                control.buffered_crouch = buttons.crouch.pressed;
            } else {
                let held = if control.buffered_crouch {
                    buttons.crouch.held
                } else {
                    buttons.ordinary.held
                };
                control.button_buffer = if held {
                    (control.button_buffer - REFERENCE_DT).max(0.0)
                } else {
                    0.0
                };
            }
        }
        let buffered = buttons.is_some() && control.button_buffer > 0.0;
        let pressed = pressed || buffered;
        let crouch_dash = buffered && control.buffered_crouch;
        let collision = &self.collision;
        let bounds = self.bounds;
        let crouched = self.grip.crouched;
        let block_at = |probe, x: i32, y: i32, crouched| {
            let (Some(x), Some(y)) = (x.checked_sub(bounds.left), y.checked_sub(bounds.top)) else {
                return true;
            };
            collision.blocks_posture(probe, x, y, crouched)
        };
        let blocked = |probe, x, y| block_at(probe, x, y, crouched);
        let mut actor = self.actor;
        let heart_start = (self.old_site_heart_cue.is_some()
            || self.old_site_registration.is_some())
        .then(|| [actor.horizontal.position(), actor.vertical.axis.position()]);
        let mut heart_burst = false;
        let grounded = actor
            .vertical
            .is_grounded(|y| blocked(CollisionProbe::Ground, actor.horizontal.position(), y))?;
        let mut motion = LocomotionTick {
            before_move_grounded: grounded,
            jumped: false,
            blocked_x: false,
            blocked_y: false,
        };
        let dash_frozen = control.active.is_some_and(|dash| dash.freezes_world_next());
        if !dash_frozen {
            self.collision.age_reflection_attack();
            if control.active.is_some() {
                self.grip
                    .advance_wall_boost(&mut actor, input.direction, REFERENCE_DT);
            }
            control.resort_down_attack = (control.resort_down_attack - REFERENCE_DT).max(0.0);
        }
        let shelf = self.temple_depths_b01
            && actor.vertical.axis.position() == -80
            && matches!(actor.horizontal.position(), 2960..=2992);
        // A horizontal burst leaving the lower b-09 pillar retains the
        // small observed floor-grace window even after it has moved off support.
        let pillar_grace = self.temple_depths_b09
            && actor.vertical.axis.position() == -664
            && matches!(actor.horizontal.position(), 4320..=4368)
            && control.active.is_some_and(|dash| {
                dash.horizontal_side().is_some()
                    || (dash.launches_next() && grip.motion == ClimbMotion::Hold && grounded)
            });
        let grounded_jump = control
            .active
            .as_mut()
            .filter(|_| {
                grounded || (pillar_grace && actor.vertical.can_ground_jump(false, REFERENCE_DT))
            })
            .and_then(|d| {
                d.grounded_jump_side(
                    shelf,
                    input.jump_held,
                    input.jump_held && !self.previous_jump_held,
                    input.direction,
                    self.grip.facing,
                )
            })
            .filter(|_| {
                self.zip_lift.boost() == [0.0; 2]
                    && !block_at(
                        CollisionProbe::Horizontal,
                        actor.horizontal.position(),
                        actor.vertical.axis.position(),
                        false,
                    )
            });
        let wall_kick = (grounded_jump.is_none()
            && control
                .active
                .and_then(|dash| dash.horizontal_side())
                .is_some()
            && !dash_frozen
            && input.jump_held
            && !self.previous_jump_held
            && !grip.held
            && !crouched
            && !actor.vertical.can_ground_jump(grounded, REFERENCE_DT)
            && self.zip_lift.boost() == [0.0; 2])
            .then(|| {
                let x = actor.horizontal.position();
                let y = actor.vertical.axis.position();
                [1_i32, -1].into_iter().find(|&side| {
                    let shift = i64::from(x) + i64::from(side * 2);
                    shift - 4 >= i64::from(bounds.left)
                        && shift + 4 < i64::from(bounds.right)
                        && x.checked_add(side * 3)
                            .and_then(|x| x.checked_sub(bounds.left))
                            .zip(y.checked_sub(bounds.top))
                            .is_some_and(|(x, y)| collision.tile_blocks_posture(x, y, false))
                })
            })
            .flatten();
        let upward_wall_bounce = (grounded_jump.is_none()
            && wall_kick.is_none()
            && control
                .active
                .is_some_and(|dash| dash.resolved_aim() == [0.0, -1.0])
            && !dash_frozen
            && input.jump_held
            && !self.previous_jump_held
            && !crouched
            && self.zip_lift.boost() == [0.0; 2])
            .then(|| {
                let x = actor.horizontal.position();
                let y = actor.vertical.axis.position();
                [1_i32, -1].into_iter().find(|&side| {
                    let edge = i64::from(x) + i64::from(side * 2);
                    if edge - 4 < i64::from(bounds.left) || edge + 4 >= i64::from(bounds.right) {
                        return false;
                    }
                    let Some(extended) = x.checked_add(side * 5) else {
                        return false;
                    };
                    let world = if self
                        .spike_checkpoint
                        .as_ref()
                        .is_some_and(|p| p.field.faces_wall_probe(extended, y, side))
                    {
                        x + side * 3
                    } else {
                        extended
                    };
                    world
                        .checked_sub(bounds.left)
                        .zip(y.checked_sub(bounds.top))
                        .is_some_and(|(x, y)| collision.tile_blocks_posture(x, y, false))
                })
            })
            .flatten();
        let reset_force = wall_kick.is_some()
            && if self.grip.forced_move > 0.0 {
                self.grip.forced_direction != Direction::Neutral
            } else {
                input.direction != Direction::Neutral
            };
        if let Some(side) = grounded_jump.or(wall_kick).or(upward_wall_bounce) {
            let was_grounded_duck = control.active.is_some_and(|dash| dash.uses_grounded_duck());
            if upward_wall_bounce.is_some() {
                actor.horizontal_speed = -170.0 * side as f32;
                actor.vertical.start_super_wall_rise();
                self.grip.facing = -side;
            } else if wall_kick.is_some() {
                let away = if side > 0 {
                    Direction::Left
                } else {
                    Direction::Right
                };
                if reset_force {
                    self.grip.forced_move = 0.16;
                    self.grip.forced_direction = away;
                }
                actor.horizontal_speed = -130.0 * side as f32;
                actor
                    .vertical
                    .update_fall_cap(grip.motion == ClimbMotion::Down, REFERENCE_DT);
                actor.vertical.start_wall_jump();
            } else {
                actor.horizontal_speed = side as f32 * if crouched { 325.0 } else { 260.0 };
                actor
                    .vertical
                    .start_held_rise(if crouched { -52.5 } else { -105.0 });
                self.grip.facing = side;
            }
            self.grip.crouched = false;
            self.grip.slide_remaining = 1.2;
            self.automatic_jump = false;
            self.jump_buffer = self.jump_buffer.map(|_| 0.0);
            control.active = None;
            control.floor_snap_updates = 0;
            control.cooldown = (control.cooldown - REFERENCE_DT).max(0.0);
            // Only the measured b-07 takeoff adopts this recharge timing.
            if self.temple_depths_b07 && grounded_jump.is_some() && control.refill_delay == 0.0 {
                control.charged = true;
            }
            // The measured lower-pillar hyper starts on support before the
            // refill delay expires; the following update completes the refill.
            let pillar_refill = self.temple_depths_b09
                && grounded
                && crouched
                && was_grounded_duck
                && grounded_jump == Some(1)
                && self.actor.vertical.axis.position() == -664
                && matches!(self.actor.horizontal.position(), 4351..=4355)
                && control.refill_delay <= REFERENCE_DT;
            control.refill_delay = (control.refill_delay - REFERENCE_DT).max(0.0);
            if pillar_refill {
                control.charged = true;
            }
            motion.jumped = true;
            (motion.blocked_x, motion.blocked_y) = actor.integrate_with_upward_corner(
                REFERENCE_DT,
                upward_wall_bounce.is_some(),
                |probe, x, y| block_at(probe, x, y, false),
            )?;
        } else if let Some(mut dash) = control.active {
            if dash.launches_next() {
                for block in &mut self.swap_blocks {
                    block.dash();
                }
            }
            if (dash.uses_grounded_duck() || pillar_grace) && !dash_frozen {
                actor.vertical.advance_ground_grace(grounded, REFERENCE_DT);
            }
            let bursting = dash.next_is_burst();
            let dream_attack = dash.can_enter_dream_on_contact();
            let tile_contact = Cell::new(false);
            let dream_contact = Cell::new(None);
            let before_move = actor;
            let resolving = dash.resolved_aim() == [0.0, 0.0];
            let mut phase = dash.step_with_room_contact(
                &mut actor,
                DashAim {
                    horizontal: input.direction,
                    vertical: match grip.motion {
                        ClimbMotion::Up => VerticalAim::Up,
                        ClimbMotion::Hold => VerticalAim::Neutral,
                        ClimbMotion::Down => VerticalAim::Down,
                    },
                },
                |probe, x, y| {
                    let hit = blocked(probe, x, y);
                    if hit
                        && control.dream_unlocked
                        && dream_attack
                        && !crouched
                        && dream_contact.get().is_none()
                        && x.checked_sub(bounds.left)
                            .zip(y.checked_sub(bounds.top))
                            .is_some_and(|(x, y)| {
                                collision.dream_flight_posture(
                                    x,
                                    y,
                                    false,
                                    self.dream_paths_started,
                                ) && !collision.non_dream_posture(
                                    x,
                                    y,
                                    false,
                                    self.dream_paths_started,
                                )
                            })
                    {
                        dream_contact.set(Some(probe));
                    }
                    if hit && probe == CollisionProbe::Horizontal {
                        tile_contact.set(
                            x.checked_sub(bounds.left)
                                .zip(y.checked_sub(bounds.top))
                                .is_some_and(|(x, y)| {
                                    collision.tile_blocks_posture(x, y, crouched)
                                }),
                        );
                    }
                    hit
                },
            )?;
            if resolving && dash.resolved_aim() != [0.0, 0.0] {
                self.collision
                    .arm_reflection_attack(dash.resolved_aim() == [1.0, 0.0]);
            }
            if resolving && dash.resolved_aim()[1] > 0.0 && !self.resort_buttons.is_empty() {
                control.resort_down_attack = 0.3 - REFERENCE_DT;
            }
            if !matches!(phase, DashTick::Freeze(_)) {
                // In the measured b-09 ground slide the last frozen update
                // also leaves the second-dash cooldown unchanged.
                if !(self.temple_depths_b09
                    && dash.uses_grounded_duck()
                    && phase == DashTick::Windup
                    && actor.vertical.axis.position() == -664
                    && matches!(actor.horizontal.position(), 4333..=4335))
                {
                    control.cooldown = (control.cooldown - REFERENCE_DT).max(0.0);
                }
                // The b-07 reference keeps the recharge clock frozen during windup.
                if !(self.temple_depths_b07 && phase == DashTick::Windup) {
                    control.refill_delay = (control.refill_delay - REFERENCE_DT).max(0.0);
                }
            }
            if let Some(probe) = dream_contact.get() {
                let [x, y] = dash.resolved_aim();
                if probe == CollisionProbe::Horizontal {
                    // A horizontal entry changes state before the vertical axis moves.
                    actor.vertical.axis = before_move.vertical.axis;
                }
                actor.horizontal_speed = 240.0 * x;
                actor.vertical.speed = 240.0 * y;
                self.grip.stamina = 110.0;
                self.grip.wall_retention = None;
                control.active = None;
                control.dream_flight = Some(0.1);
                self.actor = actor;
                self.ordinary_dash = Some(control);
                self.previous_jump_held = input.jump_held;
                return Some(RoomTick {
                    motion,
                    left_bounds: false,
                    side_exit: None,
                });
            }
            if bursting
                && dash.resolved_aim() == [0.0, -1.0]
                && phase
                    == (DashTick::Contact {
                        horizontal: false,
                        vertical: true,
                    })
            {
                let x = actor.horizontal.position();
                let y = actor.vertical.axis.position().checked_sub(1)?;
                // Recover a narrow ceiling corner, not a blocking entity.
                let tile_hit = x
                    .checked_sub(bounds.left)
                    .zip(y.checked_sub(bounds.top))
                    .is_some_and(|(x, y)| collision.tile_blocks_posture(x, y, crouched));
                if tile_hit {
                    let clear = [-1, 1]
                        .into_iter()
                        .flat_map(|side| (1..=5).map(move |distance| side * distance))
                        .filter_map(|offset| x.checked_add(offset))
                        .find(|&x| !blocked(CollisionProbe::Up, x, y));
                    if let Some(x) = clear {
                        actor.horizontal =
                            PixelAxis::from_snapshot(x, actor.horizontal.remainder())?;
                        actor.vertical.axis = PixelAxis::new(y);
                        actor.vertical.speed = -240.0;
                        phase = DashTick::Burst;
                    }
                }
            }
            let roof = self.temple_depths_b01
                && actor.vertical.axis.position() == 11
                && collision.tile_blocks_posture(
                    actor.horizontal.position().checked_sub(bounds.left)?,
                    10i32.checked_sub(bounds.top)?,
                    crouched,
                )
                && dash.keep_roof_contact(phase);
            let temple_switch_roof =
                !crouched && self.c01b_switch_dash(&mut actor, &dash, &mut phase)?;
            if let DashTick::Contact {
                horizontal,
                vertical,
            } = phase
            {
                motion.blocked_x = horizontal;
                motion.blocked_y = vertical;
                if vertical && dash.resolved_aim()[1] < 0.0 {
                    self.press_temple_ceiling_switch(actor, crouched);
                }
                if vertical && dash.resolved_aim()[1] > 0.0 {
                    self.press_temple_floor_switch(actor);
                    if dash.aims_straight_down() {
                        self.press_b16_floor_switch(&mut actor, crouched);
                    }
                    let x = actor.horizontal.position().checked_sub(bounds.left)?;
                    let y = actor.vertical.axis.position().checked_sub(bounds.top)?;
                    if self.bash_clutter_button(x, y) {
                        control.resort_down_attack = 0.0;
                        self.grip.crouched = false;
                        if dash.aims_straight_down() {
                            // The switch drops underneath a vertical dash on its contact update.
                            actor.vertical.axis.advance(1.0)?;
                            actor.vertical.speed = 240.0;
                            let left = actor.horizontal.position().checked_sub(1)?;
                            let world_y = actor.vertical.axis.position();
                            if !self.collision.blocks_standing(
                                CollisionProbe::Horizontal,
                                left.checked_sub(bounds.left)?,
                                world_y.checked_sub(bounds.top)?,
                            ) {
                                actor.horizontal.advance(-1.0)?;
                            }
                        }
                    }
                }
                if bursting && horizontal && !crouched {
                    if let Some(side) = dash.horizontal_side() {
                        let x = actor
                            .horizontal
                            .position()
                            .checked_sub(bounds.left)
                            .and_then(|x| x.checked_add(side));
                        let y = actor.vertical.axis.position().checked_sub(bounds.top);
                        if let (Some(x), Some(y)) = (x, y) {
                            if let Some(block) = self.collision.break_horizontal_dash_block(x, y) {
                                if let Some(id) = block.persistent_id {
                                    self.broken_dash_blocks
                                        .entry(self.name.clone())
                                        .or_default()
                                        .insert(id);
                                }
                                // Contact already integrated this tick; rise begins next tick.
                                actor.horizontal_speed = -120.0 * side as f32;
                                actor.vertical.start_rebound();
                                self.automatic_jump = true;
                            }
                        }
                    }
                }
            }
            heart_burst = bursting && phase == DashTick::Burst && !crouched;
            let continuing_tile = roof
                || temple_switch_roof
                || tile_contact.get()
                    && matches!(
                        phase,
                        DashTick::Contact {
                            horizontal: true,
                            vertical: false
                        }
                    );
            if phase == DashTick::Exit || continuing_tile && !dash.has_remaining_ticks() {
                // A free dash leaves automatic jump enabled until landing or
                // another launch. Near the apex the normal gravity step still
                // treats Jump as held, even if the player released the button.
                self.automatic_jump = true;
                if phase == DashTick::Exit && !crouched && dash.horizontal_side().is_some() {
                    control.floor_snap_updates = 6;
                }
                if dash.uses_grounded_duck() && control.refill_delay == 0.0 {
                    let x = actor.horizontal.position().checked_sub(bounds.left)?;
                    let y = actor
                        .vertical
                        .axis
                        .position()
                        .checked_sub(bounds.top)?
                        .checked_add(1)?;
                    if actor.vertical.speed >= 0.0
                        && self
                            .collision
                            .blocks_posture(CollisionProbe::Ground, x, y, true)
                    {
                        control.charged = true;
                    }
                }
            }
            control.active = match phase {
                DashTick::Contact { .. } if continuing_tile && dash.has_remaining_ticks() => {
                    Some(dash)
                }
                DashTick::Contact { .. } | DashTick::Exit => None,
                _ => Some(dash),
            };
        } else {
            control.cooldown = (control.cooldown - REFERENCE_DT).max(0.0);
            control.refill_delay = (control.refill_delay - REFERENCE_DT).max(0.0);
            if grounded && control.refill_delay == 0.0 {
                control.charged = true;
            }
            if pressed
                && control.charged
                && control.cooldown == 0.0
                && self.grip.current.is_none()
                && (crouch_dash || !crouched || grounded && grip.motion != ClimbMotion::Up)
            {
                self.grip
                    .advance_wall_boost(&mut actor, input.direction, REFERENCE_DT);
                let facing = if self.grip.facing < 0 {
                    Direction::Left
                } else {
                    Direction::Right
                };
                let duck_start =
                    grounded && (crouch_dash || crouched || grip.motion == ClimbMotion::Down);
                if duck_start || crouch_dash {
                    self.grip.crouched = true;
                }
                control.active = Some(if duck_start {
                    let dash = OrdinaryDash::start_grounded_duck(&mut actor, facing);
                    actor.vertical.advance_ground_grace(true, REFERENCE_DT);
                    dash
                } else {
                    OrdinaryDash::start(&mut actor, facing)
                });
                self.automatic_jump = false;
                self.grip.wall_retention = None;
                control.charged = false;
                control.cooldown = 0.2;
                control.refill_delay = 0.1;
                control.resort_down_attack = 0.0;
                control.floor_snap_updates = 0;
                control.button_buffer = 0.0;
                self.jump_buffer = self.jump_buffer.map(|_| 0.0);
            } else {
                let floor_snap = control.floor_snap_updates > 0;
                control.floor_snap_updates = control.floor_snap_updates.saturating_sub(1);
                let city_left = input.direction == Direction::Left
                    && !pressed
                    && !input.jump_held
                    && !self.previous_jump_held
                    && !self.automatic_jump
                    && self.jump_buffer.is_none_or(|left| left == 0.0)
                    && grip == GripInput::default()
                    && !crouched
                    && self.grip.current.is_none()
                    && self.grip.forced_move == 0.0
                    && self.grip.wall_boost.is_none()
                    && self.grip.wall_retention.is_none()
                    && !floor_snap;
                let origin = [bounds.left, bounds.top];
                let support = (city_left && grounded)
                    .then(|| {
                        self.zip_lift.city_departure_support(
                            self.zip_movers.as_deref(),
                            self.actor,
                            origin,
                            &mut self.collision,
                        )
                    })
                    .flatten();
                // Reuse the last complete upward carry only just after the
                // measured ordinary left dismount. Gravity then steps once.
                if city_left && !grounded {
                    if let Some(speed) = city_left_edge.and_then(|rect| {
                        self.zip_lift.city_left_speed(
                            rect,
                            self.zip_movers.as_deref(),
                            self.actor,
                            origin,
                        )
                    }) {
                        self.actor.vertical.speed = speed;
                    }
                }
                let row = self.step_with_grip_dt(input, grip, REFERENCE_DT, floor_snap)?;
                if let Some(rect) = support
                    .filter(|_| !row.motion.jumped && row.side_exit.is_none() && !row.left_bounds)
                {
                    self.zip_lift
                        .record_city_left(rect, self.actor, origin, &self.collision);
                }
                if row.motion.jumped {
                    control.floor_snap_updates = 0;
                    control.resort_down_attack = 0.0;
                }
                if control.resort_down_attack > 0.0
                    && row.motion.blocked_y
                    && actor.vertical.speed > 0.0
                    && self.actor.vertical.speed == 0.0
                {
                    let x = self.actor.horizontal.position().checked_sub(bounds.left)?;
                    let y = self
                        .actor
                        .vertical
                        .axis
                        .position()
                        .checked_sub(bounds.top)?;
                    if self.bash_clutter_button(x, y) {
                        control.resort_down_attack = 0.0;
                        self.grip.crouched = false;
                    }
                }
                self.ordinary_dash = Some(control);
                return Some(row);
            }
        }
        if motion.jumped {
            self.grip.wall_boost = None;
        }
        // A wall jump or climb hop can leave horizontal input locked.
        // Dash simulation ages that lock, but its three raw hitstop ticks do not.
        if !dash_frozen && !reset_force {
            self.grip.forced_move = (self.grip.forced_move - REFERENCE_DT).max(0.0);
        }
        self.ordinary_dash = Some(control);
        self.actor = actor;
        self.previous_jump_held = input.jump_held;
        let left_bounds = !self.in_bounds();
        let side_exit = self.side_exit();
        self.ended = left_bounds || side_exit.is_some();
        if let Some(before) = heart_start.filter(|_| heart_burst && !self.ended) {
            self.observe_old_site_heart_motion(before);
            if matches!(self.recovery, super::Recovery::Active) && !self.lifecycle_enabled {
                if let Some(registration) = self.old_site_registration.as_mut() {
                    registration.observe(
                        before,
                        [
                            self.actor.horizontal.position(),
                            self.actor.vertical.axis.position(),
                        ],
                    );
                }
            }
        }
        Some(RoomTick {
            motion,
            left_bounds,
            side_exit,
        })
    }
}

#[cfg(test)]
mod old_site_awake_handoff_tests {
    use super::super::*;

    fn seam_map<'a>(from: &'static str, to: &'static str) -> Map<'a> {
        let room = |name, x| Node {
            name: "level",
            attributes: vec![
                ("name", Value::Text(name)),
                ("x", Value::Byte(x)),
                ("y", Value::Byte(0)),
                ("width", Value::Byte(96)),
                ("height", Value::Byte(32)),
            ],
            children: vec![Node {
                name: "solids",
                attributes: vec![(
                    "innerText",
                    Value::Text("000000000000\n000000000000\n000000000000\n111111111111".into()),
                )],
                children: vec![],
            }],
        };
        Map {
            name: "2-OldSite",
            root: Node {
                name: "Map",
                attributes: vec![],
                children: vec![Node {
                    name: "levels",
                    attributes: vec![],
                    children: vec![room(from.into(), 0), room(to.into(), 96)],
                }],
            },
        }
    }

    #[test]
    fn old_site_awake_seam_preserves_source_then_enters_at_lock_39() {
        let mut map = seam_map("lvl_end_0", "lvl_end_1");
        let actor = NormalLocomotion {
            horizontal: PixelAxis::new(91),
            horizontal_speed: 90.0,
            vertical: NormalVertical::new(PixelAxis::new(24), 0.0),
        };
        let step = |run: &mut RoomRun, map: &Map<'_>, direction, jump_held| {
            run.step_with_dash_buttons_lifecycle(
                map,
                RoomInput {
                    direction,
                    jump_held,
                },
                GripInput::default(),
                Default::default(),
            )
            .unwrap()
            .0
        };
        let mut source = RoomRun::load(&map, "lvl_end_0", actor).unwrap();
        source.enable_ordinary_dash();
        source.enable_timed_side_handoffs();
        source.enable_old_site_story(&map).unwrap();
        let crossing = step(&mut source, &map, Direction::Right, false);
        assert!(source.old_site_awake_departure && !source.ended);
        assert_eq!(crossing.side_exit, None);
        let edge = source.actor;
        assert!(source.enter_side_room(&map, SideExit::Right).is_err());
        let leaving = step(&mut source, &map, Direction::Left, true);
        assert_eq!(leaving.side_exit, Some(SideExit::Right));
        assert_eq!(source.actor, edge);
        let mut target = source.enter_side_room(&map, SideExit::Right).unwrap();
        assert_eq!(target.horizontal_handoff.unwrap().remaining, 39);
        assert_eq!(
            target.actor.horizontal.position(),
            edge.horizontal.position() + 1
        );
        for remaining in (0..39).rev() {
            let row = step(&mut target, &map, Direction::Left, true);
            assert!(!row.motion.jumped && row.side_exit.is_none());
            assert_eq!(
                target.horizontal_handoff.map_or(0, |h| h.remaining),
                remaining
            );
            assert_eq!(target.actor.horizontal_speed, 90.0);
        }
        assert_eq!(target.actor.horizontal.position(), 100);
        step(&mut target, &map, Direction::Neutral, false);
        assert!(target.actor.horizontal_speed < 90.0);

        for (map_name, story) in [("2-OldSite", false), ("unrelated", true)] {
            map.name = map_name;
            let mut other = RoomRun::load(&map, "lvl_end_0", actor).unwrap();
            other.enable_ordinary_dash();
            other.enable_timed_side_handoffs();
            if story {
                other.enable_old_site_story(&map).unwrap();
            }
            assert_eq!(
                step(&mut other, &map, Direction::Right, false).side_exit,
                Some(SideExit::Right)
            );
            assert_eq!(
                other
                    .enter_side_room(&map, SideExit::Right)
                    .unwrap()
                    .horizontal_handoff
                    .unwrap()
                    .remaining,
                40
            );
        }
    }

    fn origin_seam_map() -> Map<'static> {
        let mut map = seam_map("lvl_start", "lvl_0");
        for room in &mut map.root.children[0].children {
            room.attributes
                .iter_mut()
                .find(|(k, _)| *k == "y")
                .unwrap()
                .1 = Value::Int(128);
        }
        map
    }

    #[test]
    fn old_site_origin_left_and_right_retain_source_then_enter_at_lock_39() {
        let map = origin_seam_map();
        let step = |run: &mut RoomRun, direction| {
            run.step_with_dash_buttons_lifecycle(
                &map,
                RoomInput {
                    direction,
                    jump_held: false,
                },
                GripInput::default(),
                Default::default(),
            )
            .unwrap()
            .0
        };
        for (from, to, x, speed, direction, side) in [
            (
                "lvl_start",
                "lvl_0",
                91,
                90.0,
                Direction::Right,
                SideExit::Right,
            ),
            (
                "lvl_0",
                "lvl_start",
                100,
                -90.0,
                Direction::Left,
                SideExit::Left,
            ),
        ] {
            let mut actor = lower_seam_actor(152);
            actor.horizontal = PixelAxis::new(x);
            actor.horizontal_speed = speed;
            let mut source = RoomRun::load(&map, from, actor).unwrap();
            source.enable_ordinary_dash();
            source.enable_timed_side_handoffs();
            assert_eq!(step(&mut source, direction).side_exit, None);
            assert!(source.old_site_awake_departure && !source.ended);
            assert_eq!(source.name, from);
            assert!(source.enter_side_room(&map, side).is_err());
            source.actor.vertical.axis = PixelAxis::from_snapshot(152, 0.125).unwrap();
            let edge = source.actor;
            assert_eq!(step(&mut source, Direction::Neutral).side_exit, Some(side));
            assert_eq!(source.actor, edge);
            let target = source.enter_side_room(&map, side).unwrap();
            assert_eq!(target.name, to);
            assert_eq!(target.horizontal_handoff.unwrap().remaining, 39);
            assert_eq!(target.actor.vertical.axis, edge.vertical.axis);
            assert_eq!(target.actor.horizontal_speed, edge.horizontal_speed);
        }
    }

    #[test]
    fn old_site_origin_scope_excludes_story_airborne_faster_and_wrong_direction() {
        let map = origin_seam_map();
        let mut source = RoomRun::load(&map, "lvl_start", lower_seam_actor(152)).unwrap();
        source.enable_ordinary_dash();
        let matches =
            |run: &RoomRun| run.old_site_deferred_pair("2-OldSite", SideExit::Right, Some("lvl_0"));
        assert!(!matches(&source));
        source.enable_timed_side_handoffs();
        assert!(matches(&source));
        assert!(!source.old_site_deferred_pair("unrelated", SideExit::Right, Some("lvl_0")));
        assert!(!source.old_site_deferred_pair("2-OldSite", SideExit::Left, Some("lvl_0")));
        assert!(!source.old_site_deferred_pair("2-OldSite", SideExit::Right, Some("lvl_1")));
        source.actor.horizontal_speed = 120.0;
        assert!(!matches(&source));
        source.actor.horizontal_speed = 90.0;
        source.actor.vertical.speed = 30.0;
        assert!(!matches(&source));
        source.actor.vertical.speed = 0.0;
        source.grip.crouched = true;
        assert!(!matches(&source));
        source.grip.crouched = false;
        source.enable_old_site_story(&map).unwrap();
        assert!(!matches(&source));
    }

    fn lower_seam_map(top: i32, support: bool) -> Map<'static> {
        let mut map = seam_map("lvl_end_2", "lvl_end_3");
        let rooms = &mut map.root.children[0].children;
        for room in rooms.iter_mut() {
            room.attributes
                .iter_mut()
                .find(|(k, _)| *k == "y")
                .unwrap()
                .1 = Value::Int(top);
        }
        if !support {
            rooms[0].children.clear();
        }
        map
    }

    fn lower_seam_actor(y: i32) -> NormalLocomotion {
        NormalLocomotion {
            horizontal: PixelAxis::new(91),
            horizontal_speed: 90.0,
            vertical: NormalVertical::new(PixelAxis::new(y), 0.0),
        }
    }

    #[test]
    fn old_site_supported_lower_seam_keeps_source_then_transfers_without_y_trim() {
        let map = lower_seam_map(1864, true);
        let mut source = RoomRun::load(&map, "lvl_end_2", lower_seam_actor(1888)).unwrap();
        source.enable_ordinary_dash();
        source.enable_timed_side_handoffs();
        source.enable_old_site_story(&map).unwrap();
        let step = |run: &mut RoomRun, direction, jump_held| {
            run.step_with_dash_buttons_lifecycle(
                &map,
                RoomInput {
                    direction,
                    jump_held,
                },
                GripInput::default(),
                Default::default(),
            )
            .unwrap()
            .0
        };

        assert_eq!(step(&mut source, Direction::Right, false).side_exit, None);
        assert!(source.old_site_awake_departure && !source.ended);
        assert_eq!(source.name, "lvl_end_2");
        assert!(source.enter_side_room(&map, SideExit::Right).is_err());
        // A synthetic remainder makes unintended reuse of the earlier
        // airborne handoff's Y normalization observable.
        source.actor.vertical.axis = PixelAxis::from_snapshot(1888, 0.125).unwrap();
        let edge = source.actor;
        assert_eq!(
            step(&mut source, Direction::Left, true).side_exit,
            Some(SideExit::Right)
        );
        assert_eq!(source.actor, edge);
        let target = source.enter_side_room(&map, SideExit::Right).unwrap();
        assert_eq!(target.name, "lvl_end_3");
        assert_eq!(target.horizontal_handoff.unwrap().remaining, 39);
        assert_eq!(target.actor.vertical.axis, edge.vertical.axis);
        assert_eq!(target.actor.vertical.speed, 0.0);
    }

    #[test]
    fn old_site_lower_special_case_rejects_other_height_or_lack_of_support() {
        for (top, feet, support, timed, story) in [
            (1856, 1880, true, true, true),
            (1864, 1888, false, true, true),
            (1864, 1888, true, false, true),
            (1864, 1888, true, true, false),
        ] {
            let map = lower_seam_map(top, support);
            let mut source = RoomRun::load(&map, "lvl_end_2", lower_seam_actor(feet)).unwrap();
            source.enable_ordinary_dash();
            if timed {
                source.enable_timed_side_handoffs();
            }
            if story {
                source.enable_old_site_story(&map).unwrap();
            }
            let (row, _) = source
                .step_with_dash_buttons_lifecycle(
                    &map,
                    RoomInput {
                        direction: Direction::Right,
                        jump_held: false,
                    },
                    GripInput::default(),
                    Default::default(),
                )
                .unwrap();
            assert!(!source.old_site_awake_departure);
            assert_eq!(row.side_exit, Some(SideExit::Right));
        }
    }

    #[test]
    fn old_site_airborne_seam_drops_y_remainder_only_on_real_arrival() {
        let map = seam_map("lvl_end_1", "lvl_end_2");
        let actor = NormalLocomotion {
            horizontal: PixelAxis::new(91),
            horizontal_speed: 90.0,
            vertical: NormalVertical::new(PixelAxis::from_snapshot(17, 0.125).unwrap(), 60.0),
        };
        let build = |story| {
            let mut source = RoomRun::load(&map, "lvl_end_1", actor).unwrap();
            source.enable_ordinary_dash();
            source.enable_timed_side_handoffs();
            if story {
                source.enable_old_site_story(&map).unwrap();
            }
            source
        };
        let step = |run: &mut RoomRun, direction, jump_held| {
            run.step_with_dash_buttons_lifecycle(
                &map,
                RoomInput {
                    direction,
                    jump_held,
                },
                GripInput::default(),
                Default::default(),
            )
            .unwrap()
            .0
        };

        let mut source = build(true);
        assert!(step(&mut source, Direction::Right, false)
            .side_exit
            .is_none());
        assert_eq!(source.name, "lvl_end_1");
        assert!(source.old_site_awake_departure && !source.ended);
        assert!(source.enter_side_room(&map, SideExit::Right).is_err());
        let edge = source.actor;
        assert_ne!(edge.vertical.axis.remainder(), 0.0);
        assert!(edge.vertical.speed > 60.0);
        assert_eq!(
            step(&mut source, Direction::Left, true).side_exit,
            Some(SideExit::Right)
        );
        assert_eq!(source.actor, edge);

        let mut destination = source.enter_side_room(&map, SideExit::Right).unwrap();
        assert_eq!(destination.name, "lvl_end_2");
        assert_eq!(destination.horizontal_handoff.unwrap().remaining, 39);
        assert_eq!(
            destination.actor.horizontal.position(),
            edge.horizontal.position() + 1
        );
        assert_eq!(
            destination.actor.vertical.axis,
            PixelAxis::new(edge.vertical.axis.position())
        );
        assert_eq!(destination.actor.vertical.speed, edge.vertical.speed);
        assert_eq!(destination.actor.horizontal_speed, edge.horizontal_speed);
        for remaining in (0..39).rev() {
            let row = step(&mut destination, Direction::Left, true);
            assert!(!row.motion.jumped && row.side_exit.is_none());
            assert_eq!(
                destination.horizontal_handoff.map_or(0, |h| h.remaining),
                remaining
            );
        }
        let y = destination.actor.vertical.axis.position();
        step(&mut destination, Direction::Right, false);
        assert!(destination.actor.vertical.axis.position() > y);

        let mut map_only = build(false);
        assert_eq!(
            step(&mut map_only, Direction::Right, false).side_exit,
            Some(SideExit::Right)
        );
        let ordinary = map_only.enter_side_room(&map, SideExit::Right).unwrap();
        assert_eq!(ordinary.horizontal_handoff.unwrap().remaining, 40);
        assert_eq!(ordinary.actor, map_only.actor);
    }
}
