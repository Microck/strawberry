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

/// First movement beat in the authored chapter ending. The later
/// dialogue, collapse and result transition are not part of this preview.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RooftopEndingRun {
    target: i32,
    braking: bool,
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
        }))
    }

    /// Set the scripted speed after normal grounded physics is sampled.
    /// Once within four pixels, let the dummy idle friction stop the actor.
    pub fn drive(&mut self, actor: &mut NormalLocomotion, dt: f32) -> bool {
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
