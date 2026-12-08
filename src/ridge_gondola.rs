//! The approach to the Golden Ridge gondola. The ride is a separate scene.

use crate::{
    locomotion::NormalLocomotion,
    map::{Node, Value},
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
}

#[derive(Clone, Copy)]
enum Beat {
    Idle,
    Pending,
    Walking { first: bool },
    Parked,
}

#[derive(Clone, Copy)]
pub(crate) struct GondolaApproach {
    threshold: i32,
    destination: i32,
    beat: Beat,
    floor: SolidRect,
}

impl GondolaApproach {
    pub(crate) fn load(room: &Node<'_>, left: i32) -> Result<Option<Self>, TerrainError> {
        const BAD: TerrainError = TerrainError("invalid gondola approach");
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
        Ok(Some(Self {
            floor,
            threshold: station.checked_sub(48).ok_or(BAD)?,
            destination: station.checked_add(16).ok_or(BAD)?,
            beat: Beat::Idle,
        }))
    }

    pub(crate) fn floor(self) -> SolidRect {
        self.floor
    }

    pub(crate) fn phase(self) -> GondolaPhase {
        match self.beat {
            Beat::Idle | Beat::Pending => GondolaPhase::Exploring,
            Beat::Walking { .. } => GondolaPhase::Approach,
            Beat::Parked => GondolaPhase::Waiting,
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

    pub(crate) fn reset(&mut self) {
        self.beat = Beat::Idle;
    }

    fn offset(actor: NormalLocomotion, at: i32) -> f32 {
        (i64::from(actor.horizontal.position()) - i64::from(at)) as f32
            + actor.horizontal.remainder()
    }

    fn accelerate(actor: &mut NormalLocomotion, to: f32, dt: f32) {
        actor.horizontal_speed += (to - actor.horizontal_speed).clamp(-1000.0 * dt, 1000.0 * dt);
    }

    pub(crate) fn prepare(&mut self, actor: &mut NormalLocomotion, dt: f32) {
        if let Beat::Walking { first: true } = self.beat {
            if actor.horizontal_speed != 0.0 {
                let direction = -Self::offset(*actor, self.destination).signum();
                Self::accelerate(actor, direction * 64.0, dt);
            }
            self.beat = Beat::Walking { first: false };
        }
    }

    pub(crate) fn after_move(
        &mut self,
        actor: &mut NormalLocomotion,
        from: NormalLocomotion,
        dt: f32,
    ) {
        if !matches!(self.beat, Beat::Walking { .. }) {
            return;
        }
        let old = Self::offset(from, self.destination);
        let new = Self::offset(*actor, self.destination);
        if old * new <= 0.0 {
            self.beat = Beat::Parked;
            actor.horizontal_speed = 0.0;
        } else {
            Self::accelerate(actor, -new.signum() * 64.0, dt);
        }
    }
}
