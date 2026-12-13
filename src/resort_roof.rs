//! Rooftop introduction clock. The pursuit's physics are independent of this scene.

use crate::{
    locomotion::NormalLocomotion,
    map::{Node, Value},
    room_collision::coord,
    story::{ScriptedWalk, WalkTarget},
    terrain::TerrainError,
};

#[derive(Clone, Copy, Debug)]
pub(crate) struct RooftopIntro {
    oshiro: [i32; 2],
    wait: u16,
    ending: bool,
    cues: u16,
    walk: Option<ScriptedWalk>,
}

impl RooftopIntro {
    pub fn from_room(room: &Node<'_>, origin: [i32; 2]) -> Result<Option<Self>, TerrainError> {
        const BAD: TerrainError = TerrainError("invalid rooftop scene position");
        let Some(npc) = room
            .children
            .iter()
            .filter(|n| n.name == "entities")
            .flat_map(|group| &group.children)
            .find(|n| {
                n.name == "npc"
                    && n.attributes.iter().any(|(k, v)| {
                        *k == "npc" && matches!(v, Value::Text(tag) if tag == "oshiro_03_rooftop")
                    })
            })
        else {
            return Ok(None);
        };
        let x = coord(npc, "x")
            .and_then(|x| x.checked_add(origin[0]))
            .ok_or(BAD)?;
        let y = coord(npc, "y")
            .and_then(|y| y.checked_add(origin[1]))
            .ok_or(BAD)?;
        Ok(Some(Self {
            oshiro: [x, y.checked_sub(48).ok_or(BAD)?],
            wait: 43,
            ending: false,
            cues: 0,
            walk: None,
        }))
    }

    pub fn dialogue(self) -> bool {
        !self.ending && self.wait == 0
    }

    pub fn walk(self) -> Option<ScriptedWalk> {
        self.walk
    }

    pub fn stop_walking(&mut self) {
        self.walk = None;
    }

    pub fn cue(&mut self, id: u16, origin_x: i32, player_x: i32) -> Option<()> {
        if id != self.cues || !self.dialogue() || id >= 4 {
            return None;
        }
        if id == 0 {
            self.walk = Some(ScriptedWalk::new(
                WalkTarget::Near(origin_x.checked_add(170)?),
                player_x,
            ));
        }
        self.cues += 1;
        Some(())
    }

    pub fn finish(&mut self) -> bool {
        if !self.dialogue() || self.cues != 4 || self.walk.is_some() {
            return false;
        }
        self.ending = true;
        self.wait = 46;
        true
    }

    pub fn advance(&mut self) -> bool {
        self.wait = self.wait.saturating_sub(1);
        self.ending && self.wait == 0
    }

    pub fn pursuit_origin(self) -> [i32; 2] {
        [self.oshiro[0], self.oshiro[1].saturating_sub(20)]
    }

    pub fn oshiro(self) -> Option<[i32; 2]> {
        (self.cues >= 3).then_some(self.oshiro)
    }
}

/// Control and dialogue state for the rooftop ending preview.
/// Landing is not a chapter clear.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RooftopEndingRun {
    target: i32,
    braking: bool,
    phase: EndingPhase,
    exit_wipe_age: Option<u16>,
}

impl RooftopEndingRun {
    pub fn from_room(room: &Node<'_>, left: i32) -> Result<Option<Self>, TerrainError> {
        const BAD: TerrainError = TerrainError("invalid Resort ending run target");
        let Some(roof) = room
            .children
            .iter()
            .filter(|n| n.name == "entities")
            .flat_map(|group| &group.children)
            .find(|n| n.name == "resortRoofEnding")
        else {
            return Ok(None);
        };
        let target = coord(roof, "width")
            .filter(|&width| width >= 32)
            .and_then(|width| left.checked_add(coord(roof, "x")?)?.checked_add(width - 32))
            .ok_or(BAD)?;
        Ok(Some(Self {
            target,
            braking: false,
            phase: EndingPhase::Approach,
            exit_wipe_age: None,
        }))
    }

    /// Set the scripted speed after normal grounded physics is sampled.
    /// Once within four pixels, let the dummy idle friction stop the actor.
    pub fn drive(&mut self, actor: &mut NormalLocomotion, dt: f32) -> bool {
        if !self.approaching() {
            return false;
        }
        let x = actor.horizontal.position() as f32 + actor.horizontal.remainder();
        let delta = self.target as f32 - x;
        self.braking |= delta.abs() <= 4.0;
        if self.braking {
            return false;
        }
        let desired = 90.0 * delta.signum();
        let max_change = 1000.0 * dt;
        actor.horizontal_speed += (desired - actor.horizontal_speed).clamp(-max_change, max_change);
        true
    }

    pub fn approaching(self) -> bool {
        self.phase == EndingPhase::Approach
    }

    pub fn at_preview_boundary(self) -> bool {
        self.phase == EndingPhase::PreviewBoundary
    }

    pub fn dialogue(self) -> bool {
        matches!(
            self.phase,
            EndingPhase::Dialogue | EndingPhase::Impact(_) | EndingPhase::AfterImpact
        )
    }

    pub fn impact_active(self) -> bool {
        matches!(self.phase, EndingPhase::Impact(_))
    }

    pub fn begin_impact(&mut self, cue: u16) -> Option<u16> {
        if cue != 0 || self.phase != EndingPhase::Dialogue {
            return None;
        }
        self.phase = EndingPhase::Impact(18);
        Some(18)
    }

    pub fn finish_dialogue(&mut self) -> bool {
        if self.phase != EndingPhase::AfterImpact {
            return false;
        }
        self.phase = EndingPhase::CollapseLeadIn(15);
        true
    }

    pub fn collapsing(self) -> bool {
        matches!(self.phase, EndingPhase::Falling(_))
    }

    /// Drive the scripted launch and gradually return to full-speed physics.
    /// No frame positions or reference captures are baked into the preview.
    pub fn fall_step(&mut self, actor: &mut NormalLocomotion, dt: f32) -> Option<f32> {
        let EndingPhase::Falling(age) = &mut self.phase else {
            return None;
        };
        let scaled = if *age == 0 {
            actor.horizontal_speed = 300.0;
            actor.vertical.speed = -200.0;
            0.0
        } else {
            let time_scale = f32::from((*age).saturating_add(1).min(100)) / 100.0;
            let tick = dt * time_scale;
            if actor.horizontal_speed > 90.0 {
                actor.horizontal_speed = (actor.horizontal_speed - 3500.0 * tick).max(90.0);
            }
            if actor.horizontal_speed <= 90.0 {
                actor.horizontal_speed = (actor.horizontal_speed - 1000.0 * tick).max(0.0);
            }
            let gravity_step = 900.0 * tick;
            let at_apex = actor.vertical.speed < 0.0 && actor.vertical.speed + gravity_step > 0.0;
            let scale = if at_apex { 0.5 } else { 1.0 };
            actor.vertical.speed = (actor.vertical.speed + gravity_step * scale).min(160.0);
            tick
        };
        *age = age.saturating_add(1);
        Some(scaled)
    }

    pub fn on_lower_floor(self) -> bool {
        matches!(
            self.phase,
            EndingPhase::Landing(_)
                | EndingPhase::Farewell
                | EndingPhase::FarewellWalk(_)
                | EndingPhase::FarewellTurn(_)
                | EndingPhase::FarewellAfterTurn
                | EndingPhase::ExitLeadIn(_, _)
        )
    }

    pub fn farewell_dialogue(self) -> bool {
        matches!(
            self.phase,
            EndingPhase::Farewell
                | EndingPhase::FarewellWalk(_)
                | EndingPhase::FarewellTurn(_)
                | EndingPhase::FarewellAfterTurn
        )
    }

    pub fn begin_farewell_turn(&mut self, cue: u16, x: i32) -> bool {
        if cue != 0 || self.phase != EndingPhase::Farewell {
            return false;
        }
        let Some(target) = x.checked_sub(16) else {
            return false;
        };
        self.phase = EndingPhase::FarewellWalk(target);
        true
    }

    pub fn farewell_turn_active(self) -> bool {
        matches!(
            self.phase,
            EndingPhase::FarewellWalk(_) | EndingPhase::FarewellTurn(_)
        )
    }

    pub fn facing_back(self) -> bool {
        self.phase == EndingPhase::FarewellAfterTurn
    }

    pub fn drive_farewell(
        &mut self,
        actor: &mut NormalLocomotion,
        dt: f32,
        solid: impl FnMut(i32) -> bool,
    ) -> bool {
        let EndingPhase::FarewellWalk(target) = self.phase else {
            return false;
        };
        let x = actor.horizontal.position();
        if x.abs_diff(target) <= 4 {
            self.phase = EndingPhase::FarewellTurn(24);
            return false;
        }
        // An obstruction can also stop the walk driver. Keep waiting for
        // actual arrival instead of treating collision as the scene cue.
        ScriptedWalk::new(WalkTarget::Near(target), x).drive(actor, dt, solid)
    }

    pub fn finish_farewell(&mut self, x: i32, right: i32) -> bool {
        if self.phase != EndingPhase::FarewellAfterTurn {
            return false;
        }
        let target = x.saturating_add(128).min(right.saturating_sub(5));
        self.phase = EndingPhase::ExitLeadIn(45, target);
        self.exit_wipe_age = Some(0);
        true
    }

    pub fn exit_running(self) -> bool {
        matches!(self.phase, EndingPhase::ExitRun(_) | EndingPhase::ExitBrake)
    }

    pub fn drive_exit(&mut self, actor: &mut NormalLocomotion, dt: f32) -> bool {
        let EndingPhase::ExitRun(target) = self.phase else {
            return false;
        };
        let x = actor.horizontal.position() as f32 + actor.horizontal.remainder();
        if target as f32 - x <= 4.0 {
            self.phase = EndingPhase::ExitBrake;
            return false;
        }
        actor.horizontal_speed = (actor.horizontal_speed + 1000.0 * dt).min(90.0);
        true
    }

    pub const EXIT_WIPE_TICKS: u16 = 108;

    pub fn exit_wipe_age(self) -> Option<u16> {
        self.exit_wipe_age
    }

    pub fn landed(&mut self) {
        if self.collapsing() {
            self.phase = EndingPhase::Landing(45);
        }
    }

    pub fn advance(&mut self, stopped: bool) {
        use EndingPhase::*;
        if let Some(age) = &mut self.exit_wipe_age {
            *age = age.saturating_add(1).min(Self::EXIT_WIPE_TICKS);
            if *age == Self::EXIT_WIPE_TICKS {
                self.phase = PreviewBoundary;
                return;
            }
        }
        self.phase = match self.phase {
            Approach if self.braking && stopped => LeadIn(150),
            LeadIn(1) => Dialogue,
            LeadIn(ticks) => LeadIn(ticks - 1),
            Impact(1) => AfterImpact,
            Impact(ticks) => Impact(ticks - 1),
            CollapseLeadIn(1) => Falling(0),
            CollapseLeadIn(ticks) => CollapseLeadIn(ticks - 1),
            Landing(1) => Farewell,
            Landing(ticks) => Landing(ticks - 1),
            FarewellTurn(1) if stopped => FarewellAfterTurn,
            FarewellTurn(ticks) if stopped => FarewellTurn(ticks - 1),
            ExitLeadIn(1, target) => ExitRun(target),
            ExitLeadIn(ticks, target) => ExitLeadIn(ticks - 1, target),
            unchanged => unchanged,
        };
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum EndingPhase {
    Approach,
    LeadIn(u16),
    Dialogue,
    Impact(u16),
    AfterImpact,
    CollapseLeadIn(u16),
    Falling(u16),
    Landing(u16),
    Farewell,
    FarewellWalk(i32),
    FarewellTurn(u16),
    FarewellAfterTurn,
    ExitLeadIn(u16, i32),
    ExitRun(i32),
    ExitBrake,
    PreviewBoundary,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rooftop_ending_approach_brakes_after_reaching_the_authored_target() {
        use crate::{movement::PixelAxis, room_run::REFERENCE_DT, vertical::NormalVertical};

        let mut scene = RooftopEndingRun {
            target: 176,
            braking: false,
            phase: EndingPhase::Approach,
            exit_wipe_age: None,
        };
        let mut actor = NormalLocomotion {
            horizontal: PixelAxis::new(24),
            horizontal_speed: 0.0,
            vertical: NormalVertical::new(PixelAxis::new(80), 0.0),
        };
        let mut hit_cruise_speed = false;
        for _ in 0..120 {
            let moving = scene.drive(&mut actor, REFERENCE_DT);
            crate::story::settle(&mut actor, true, moving, REFERENCE_DT);
            actor
                .integrate_velocity(REFERENCE_DT, |_, _, _| false)
                .unwrap();
            hit_cruise_speed |= actor.horizontal_speed == 90.0;
        }
        assert!(hit_cruise_speed && scene.braking);
        assert!(actor.horizontal.position().abs_diff(scene.target) <= 2);
        assert_eq!(actor.horizontal_speed, 0.0);
    }

    #[test]
    fn ending_dialogue_requires_approach_and_impact_before_its_preview_boundary() {
        let mut scene = RooftopEndingRun {
            target: 176,
            braking: false,
            phase: EndingPhase::Approach,
            exit_wipe_age: None,
        };
        scene.advance(true);
        assert!(scene.approaching());
        assert_eq!(scene.begin_impact(0), None);
        scene.braking = true;
        scene.advance(true);
        for _ in 0..149 {
            scene.advance(true);
            assert!(!scene.dialogue());
        }
        scene.advance(true);
        assert!(scene.dialogue());
        assert!(!scene.finish_dialogue());
        assert_eq!(scene.begin_impact(1), None);
        assert_eq!(scene.begin_impact(0), Some(18));
        assert_eq!(scene.begin_impact(0), None);
        for _ in 0..17 {
            scene.advance(true);
            assert!(scene.impact_active());
            assert!(!scene.finish_dialogue());
        }
        scene.advance(true);
        assert!(!scene.impact_active());
        assert!(scene.finish_dialogue());
        assert!(!scene.at_preview_boundary());
        assert!(!scene.dialogue());
        for _ in 0..14 {
            scene.advance(true);
            assert!(!scene.collapsing());
        }
        scene.advance(true);
        assert!(scene.collapsing());
        scene.landed();
        assert!(scene.on_lower_floor());
        assert!(!scene.at_preview_boundary());
        assert!(!scene.finish_farewell(175, 300));
    }

    #[test]
    fn blocked_farewell_walk_cannot_start_the_exit_wipe() {
        use crate::{movement::PixelAxis, room_run::REFERENCE_DT, vertical::NormalVertical};

        let mut scene = RooftopEndingRun {
            target: 176,
            braking: true,
            phase: EndingPhase::Falling(0),
            exit_wipe_age: None,
        };
        scene.landed();
        for _ in 0..45 {
            scene.advance(true);
        }
        let mut actor = NormalLocomotion {
            horizontal: PixelAxis::new(175),
            horizontal_speed: 0.0,
            vertical: NormalVertical::new(PixelAxis::new(80), 0.0),
        };
        assert!(scene.begin_farewell_turn(0, actor.horizontal.position()));
        for _ in 0..140 {
            assert!(!scene.drive_farewell(&mut actor, REFERENCE_DT, |x| x < 175));
            scene.advance(true);
        }
        assert_eq!(actor.horizontal.position(), 175);
        assert!(scene.farewell_turn_active());
        assert!(!scene.facing_back());
        assert!(!scene.finish_farewell(actor.horizontal.position(), 300));
        assert_eq!(scene.exit_wipe_age(), None);
        assert!(!scene.at_preview_boundary());

        // The same script can complete once the obstruction actually clears.
        for _ in 0..60 {
            let moving = scene.drive_farewell(&mut actor, REFERENCE_DT, |_| false);
            crate::story::settle(&mut actor, true, moving, REFERENCE_DT);
            actor
                .integrate_velocity(REFERENCE_DT, |_, _, _| false)
                .unwrap();
            scene.advance(actor.horizontal_speed == 0.0);
            if scene.facing_back() {
                break;
            }
        }
        assert!(scene.facing_back());
        assert!(actor.horizontal.position().abs_diff(159) <= 4);
        assert!(scene.finish_farewell(actor.horizontal.position(), 300));
        assert_eq!(scene.exit_wipe_age(), Some(0));
        assert!(!scene.finish_farewell(actor.horizontal.position(), 300));
    }

    #[test]
    fn exit_wipe_continues_through_movement_and_not_until_the_actor_stops() {
        use crate::{movement::PixelAxis, room_run::REFERENCE_DT, vertical::NormalVertical};
        let mut scene = RooftopEndingRun {
            target: 176,
            braking: true,
            phase: EndingPhase::FarewellAfterTurn,
            exit_wipe_age: None,
        };
        let mut actor = NormalLocomotion {
            horizontal: PixelAxis::new(175),
            horizontal_speed: 0.0,
            vertical: NormalVertical::new(PixelAxis::new(80), 0.0),
        };
        assert!(scene.finish_farewell(175, 500));
        assert_eq!(scene.exit_wipe_age(), Some(0));
        for age in 1..=RooftopEndingRun::EXIT_WIPE_TICKS {
            if age > 45 {
                assert!(scene.drive_exit(&mut actor, REFERENCE_DT));
                actor
                    .integrate_velocity(REFERENCE_DT, |_, _, _| false)
                    .unwrap();
            }
            scene.advance(false);
            assert_eq!(scene.exit_wipe_age(), Some(age));
            assert_eq!(
                scene.at_preview_boundary(),
                age == RooftopEndingRun::EXIT_WIPE_TICKS
            );
        }
        assert_eq!(actor.horizontal_speed, 90.0);
        assert!(actor.horizontal.position().abs_diff(175) < 128);
        assert!(!scene.exit_running());
    }

    #[test]
    fn collapsing_roof_launch_returns_to_full_speed_and_does_not_finish_in_midair() {
        use crate::{movement::PixelAxis, room_run::REFERENCE_DT, vertical::NormalVertical};

        let mut scene = RooftopEndingRun {
            target: 176,
            braking: true,
            phase: EndingPhase::Falling(0),
            exit_wipe_age: None,
        };
        let mut actor = NormalLocomotion {
            horizontal: PixelAxis::new(175),
            horizontal_speed: 0.0,
            vertical: NormalVertical::new(PixelAxis::new(80), 0.0),
        };
        assert_eq!(scene.fall_step(&mut actor, REFERENCE_DT), Some(0.0));
        assert_eq!(actor.horizontal_speed, 300.0);
        assert_eq!(actor.vertical.speed, -200.0);
        let mut reached_apex = false;
        for i in 1..=104 {
            let dt = scene.fall_step(&mut actor, REFERENCE_DT).unwrap();
            assert!(dt > 0.0 && dt <= REFERENCE_DT);
            if i >= 99 {
                assert_eq!(dt, REFERENCE_DT);
            }
            reached_apex |= actor.vertical.speed > 0.0;
            actor.integrate_velocity(dt, |_, _, _| false).unwrap();
            assert!(!scene.at_preview_boundary());
        }
        assert!(reached_apex);
        assert_eq!(actor.horizontal_speed, 0.0);
        assert_eq!(actor.vertical.speed, 160.0);
    }

    #[test]
    fn rooftop_intro_requires_each_authored_cue_before_releasing_control() {
        let mut scene = RooftopIntro {
            oshiro: [44, 80],
            wait: 2,
            ending: false,
            cues: 0,
            walk: None,
        };
        assert!(!scene.dialogue());
        assert!(scene.cue(0, 0, 0).is_none());
        assert!(!scene.advance());
        assert!(!scene.advance());
        assert!(scene.dialogue());
        assert!(scene.cue(2, 0, 0).is_none());
        assert!(scene.cue(0, 0, 0).is_some());
        assert!(scene.walk().is_some());
        assert!(!scene.finish());
        scene.stop_walking();
        for cue in 1..4 {
            assert!(scene.cue(cue, 0, 170).is_some());
        }
        assert_eq!(scene.oshiro(), Some([44, 80]));
        assert!(scene.finish());
        assert!(!scene.dialogue());
        for _ in 0..45 {
            assert!(!scene.advance());
        }
        assert!(scene.advance());
    }
}
