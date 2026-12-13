use super::*;
use std::sync::Arc;

/// Identity of one standalone camera preview's retained player.
#[derive(Clone, Debug)]
pub struct RidgeContinuationOwner(Arc<()>);

impl RidgeContinuationOwner {
    pub fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

#[derive(Clone)]
struct Scene {
    player: RidgeContinuationOwner,
    level: Arc<()>,
    rail: Arc<()>,
}
impl Scene {
    fn same(&self, other: &Self) -> bool {
        self.player.same(&other.player)
            && Arc::ptr_eq(&self.level, &other.level)
            && Arc::ptr_eq(&self.rail, &other.rail)
    }
}

struct Registration {
    self_id: Arc<()>,
    scene: Scene,
    position: [i64; 2],
}

struct Tween {
    npc_id: Arc<()>,
    scene: Scene,
    from: [f32; 2],
    to: [f32; 2],
    elapsed: f32,
}
impl Tween {
    fn position(&self) -> [f32; 2] {
        let t = self.elapsed.min(1.0);
        let ease = if t < 0.5 {
            4.0 * t * t * t
        } else {
            let r = 2.0 - 2.0 * t;
            1.0 - r * r * r * 0.5
        };
        std::array::from_fn(|i| self.from[i] + (self.to[i] - self.from[i]) * ease)
    }
}

struct GuideWalk {
    npc_id: Arc<()>,
    scene: Scene,
    x: f32,
    target: f32,
    speed: f32,
}

impl GuideWalk {
    fn advance(&mut self, dt: f32) -> bool {
        self.speed = (self.speed + 160.0 * dt).min(48.0);
        self.x = (self.x + self.speed * dt).min(self.target);
        self.x >= self.target
    }
}

enum GuideEntry {
    Waiting,
    Walking(GuideWalk),
    Arrived(GuideWalk),
    FirstChildReturned(GuideWalk),
    Holding { walk: GuideWalk, remaining: f32 },
    SecondWalking(GuideWalk),
    SecondArrived(GuideWalk),
    Retired,
}

impl GuideEntry {
    fn visible(&self) -> Option<&GuideWalk> {
        match self {
            Self::Walking(walk)
            | Self::Arrived(walk)
            | Self::FirstChildReturned(walk)
            | Self::Holding { walk, .. }
            | Self::SecondWalking(walk)
            | Self::SecondArrived(walk) => Some(walk),
            Self::Waiting | Self::Retired => None,
        }
    }
}

/// Visible edges from the bounded first guide scene.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RidgeGuideStep {
    None,
    FirstArrival,
    HoldStarted,
    SecondWalkStarted,
    SecondArrival,
}

/// One optional visit owns the live NPC, its registration and the Level camera.
pub(super) struct RidgeCameraPreview {
    scene: Scene,
    npc_id: Arc<()>,
    npc_position: [i64; 2],
    previous_x: i64,
    registered: Option<Registration>,
    faced: bool,
    camera_level: Arc<()>,
    started: bool,
    tween: Option<Tween>,
    guide: GuideEntry,
}

impl RidgeCameraPreview {
    fn registered(&self) -> bool {
        self.registered.as_ref().is_some_and(|r| {
            Arc::ptr_eq(&r.self_id, &self.npc_id)
                && self.scene.same(&r.scene)
                && r.position == self.npc_position
        })
    }

    fn owns(&self, tween: &Tween) -> bool {
        self.registered()
            && Arc::ptr_eq(&self.camera_level, &self.scene.level)
            && Arc::ptr_eq(&tween.npc_id, &self.npc_id)
            && tween.scene.same(&self.scene)
    }

    fn camera_completed(&self) -> bool {
        self.tween
            .as_ref()
            .is_some_and(|t| t.elapsed == 1.0 && self.owns(t))
    }

    fn owns_guide(&self, guide: &GuideWalk) -> bool {
        self.camera_completed()
            && Arc::ptr_eq(&self.npc_id, &guide.npc_id)
            && self.scene.same(&guide.scene)
    }
}

impl RoomRun {
    /// Bind one instance to the canonical standalone room's current player and rail.
    pub fn enable_ridge_first_camera(&mut self, map: &Map<'_>) -> Result<(), TerrainError> {
        const BAD: TerrainError = TerrainError("unsupported Golden Ridge first camera owner");
        if !self.has_ordinary_dash()
            || self.gondola_phase() != GondolaPhase::Exploring
            || self.ridge_camera.is_some()
        {
            return Err(BAD);
        }
        let npc_position = self.ridge_npc_source(map).ok_or(BAD)?;
        let level = Arc::new(());
        self.ridge_camera = Some(RidgeCameraPreview {
            scene: Scene {
                player: RidgeContinuationOwner(Arc::new(())),
                level: Arc::clone(&level),
                rail: Arc::new(()),
            },
            npc_id: Arc::new(()),
            npc_position,
            previous_x: i64::from(self.actor.horizontal.position()),
            registered: None,
            faced: false,
            camera_level: level,
            started: false,
            tween: None,
            guide: GuideEntry::Waiting,
        });
        Ok(())
    }

    fn ridge_npc_source(&self, map: &Map<'_>) -> Option<[i64; 2]> {
        if map.name != "4-GoldenRidge" || self.name != "lvl_d-10" || self.gondola.is_none() {
            return None;
        }
        let room = Self::find_room(map, &self.name).ok()?;
        let mut sections = room.children.iter().filter(|n| n.name == "entities");
        let entities = sections.next()?;
        if sections.next().is_some() {
            return None;
        }
        let mut candidates = entities.children.iter().filter(|node| {
            node.name == "npc"
                && node.attributes.iter().any(|(key, value)| {
                    *key == "npc" && matches!(value, Value::Text(s) if s == "theo_04_cliffside")
                })
        });
        let one = candidates.next()?;
        if candidates.next().is_some() {
            return None;
        }
        for attribute in ["npc", "x", "y"] {
            if one
                .attributes
                .iter()
                .filter(|(key, _)| *key == attribute)
                .count()
                != 1
            {
                return None;
            }
        }
        let point = [
            i64::from(self.bounds.left) + i64::from(coord(one, "x")?),
            i64::from(self.bounds.top) + i64::from(coord(one, "y")?),
        ];
        Some(point)
    }

    /// Check the strict ordinary actor crossing for this bound instance.
    pub fn update_ridge_npc(&mut self) {
        let Some([left, _, _, _]) = self.gondola_floor_marker() else {
            return;
        };
        let Some(threshold) = left.checked_sub(16) else {
            return;
        };
        let x = i64::from(self.actor.horizontal.position());
        let Some(p) = self.ridge_camera.as_mut() else {
            return;
        };
        if p.registered.is_none() && p.previous_x <= threshold && x > threshold {
            p.registered = Some(Registration {
                self_id: Arc::clone(&p.npc_id),
                scene: p.scene.clone(),
                position: p.npc_position,
            });
        }
        p.previous_x = x;
    }

    pub fn ridge_first_child_owner(&self) -> Option<&RidgeContinuationOwner> {
        self.ridge_camera.as_ref().map(|p| &p.scene.player)
    }

    pub fn ridge_npc_registration_live(&self) -> bool {
        self.ridge_camera
            .as_ref()
            .is_some_and(RidgeCameraPreview::registered)
            && self.gondola.is_some()
    }

    pub fn apply_ridge_first_facing(&mut self, owner: &RidgeContinuationOwner) -> bool {
        if self.gondola_phase() != GondolaPhase::Waiting {
            return false;
        }
        let Some(p) = self.ridge_camera.as_mut() else {
            return false;
        };
        if p.faced || !p.registered() || !p.scene.player.same(owner) {
            return false;
        }
        p.faced = true;
        true
    }

    pub(super) fn ridge_first_child_facing(&self) -> bool {
        self.gondola_phase() == GondolaPhase::Waiting
            && self
                .ridge_camera
                .as_ref()
                .is_some_and(|p| p.faced && p.registered())
    }

    pub fn begin_ridge_level_camera(&mut self, current: [i32; 2]) -> bool {
        if !self.ridge_first_child_facing() {
            return false;
        }
        let Some(p) = self.ridge_camera.as_mut() else {
            return false;
        };
        if !Arc::ptr_eq(&p.camera_level, &p.scene.level) || p.started {
            return false;
        }
        let Some(target_y) = p.npc_position[1]
            .checked_sub(i64::from(self.bounds.top) + 90)
            .and_then(|y| i32::try_from(y).ok())
        else {
            return false;
        };
        p.started = true;
        p.tween = Some(Tween {
            npc_id: Arc::clone(&p.npc_id),
            scene: p.scene.clone(),
            from: current.map(|p| p as f32),
            to: [0.0, target_y as f32],
            elapsed: 0.0,
        });
        true
    }

    pub fn tick_ridge_level_camera(&mut self, dt: f32) {
        let waiting = self.gondola_phase() == GondolaPhase::Waiting;
        let Some(p) = self.ridge_camera.as_mut() else {
            return;
        };
        if let Some(mut tween) = p.tween.take() {
            if waiting && dt.is_finite() && dt >= 0.0 && p.owns(&tween) {
                tween.elapsed = (tween.elapsed + dt).min(1.0);
                p.tween = Some(tween);
            }
        }
    }

    /// Advance the first visible guide walk, returning a single owned arrival edge.
    /// The caller ticks this before advancing the camera so the yield is distinct.
    pub fn advance_ridge_first_guide(&mut self, dt: f32) -> bool {
        self.advance_ridge_first_guide_scene(dt, false) == RidgeGuideStep::FirstArrival
    }

    /// Keep the same child through its first held pause and one further walk.
    /// This does not start another page, load a profile, or finish the scene.
    pub fn advance_ridge_first_guide_scene(
        &mut self,
        dt: f32,
        continue_guide: bool,
    ) -> RidgeGuideStep {
        let waiting = self.gondola_phase() == GondolaPhase::Waiting;
        let Some(p) = self.ridge_camera.as_mut() else {
            return RidgeGuideStep::None;
        };
        if !waiting || !p.camera_completed() || !dt.is_finite() || dt < 0.0 {
            if p.guide.visible().is_some() {
                p.guide = GuideEntry::Retired;
            }
            return RidgeGuideStep::None;
        }
        if dt == 0.0 {
            return RidgeGuideStep::None;
        }
        match std::mem::replace(&mut p.guide, GuideEntry::Retired) {
            GuideEntry::Waiting => {
                let x = p.npc_position[0] as f32;
                let target = x + 35.0;
                if target > x {
                    // Visibility changes before the separately yielded first movement.
                    p.guide = GuideEntry::Walking(GuideWalk {
                        npc_id: Arc::clone(&p.npc_id),
                        scene: p.scene.clone(),
                        x,
                        target,
                        speed: 0.0,
                    });
                }
                RidgeGuideStep::None
            }
            GuideEntry::Walking(mut walk) if p.owns_guide(&walk) => {
                if walk.advance(dt) {
                    p.guide = GuideEntry::Arrived(walk);
                    RidgeGuideStep::FirstArrival
                } else {
                    p.guide = GuideEntry::Walking(walk);
                    RidgeGuideStep::None
                }
            }
            GuideEntry::Arrived(walk) if p.owns_guide(&walk) => {
                // Reaching the point still yielded a frame. Finish the child on
                // this update, before allowing its parent to install the timer.
                p.guide = if continue_guide {
                    GuideEntry::FirstChildReturned(walk)
                } else {
                    GuideEntry::Arrived(walk)
                };
                RidgeGuideStep::None
            }
            GuideEntry::FirstChildReturned(walk) if continue_guide && p.owns_guide(&walk) => {
                p.guide = GuideEntry::Holding {
                    walk,
                    remaining: 0.6,
                };
                RidgeGuideStep::HoldStarted
            }
            GuideEntry::Holding {
                mut walk,
                remaining,
            } if continue_guide && p.owns_guide(&walk) => {
                if remaining > 0.0 {
                    // The timer owns this entire update, even if it runs out.
                    p.guide = GuideEntry::Holding {
                        walk,
                        remaining: remaining - dt,
                    };
                    RidgeGuideStep::None
                } else {
                    // This destination is relative to the retained start, not
                    // the first stopping point. A new child starts at rest.
                    walk.target = p.npc_position[0] as f32 + 60.0;
                    if walk.target > walk.x {
                        walk.speed = 0.0;
                        p.guide = GuideEntry::SecondWalking(walk);
                        RidgeGuideStep::SecondWalkStarted
                    } else {
                        RidgeGuideStep::None
                    }
                }
            }
            GuideEntry::SecondWalking(mut walk) if continue_guide && p.owns_guide(&walk) => {
                if walk.advance(dt) {
                    p.guide = GuideEntry::SecondArrived(walk);
                    RidgeGuideStep::SecondArrival
                } else {
                    p.guide = GuideEntry::SecondWalking(walk);
                    RidgeGuideStep::None
                }
            }
            GuideEntry::SecondArrived(walk) if continue_guide && p.owns_guide(&walk) => {
                p.guide = GuideEntry::SecondArrived(walk);
                RidgeGuideStep::None
            }
            _ => RidgeGuideStep::None,
        }
    }

    pub fn ridge_visible_guide_position(&self) -> Option<[i64; 2]> {
        if self.gondola_phase() != GondolaPhase::Waiting {
            return None;
        }
        let p = self.ridge_camera.as_ref()?;
        let walk = p.guide.visible()?;
        p.owns_guide(walk)
            .then(|| [walk.x.round() as i64, p.npc_position[1]])
    }

    pub fn ridge_viewport_camera(&self) -> Option<[i32; 2]> {
        let p = self.ridge_camera.as_ref()?;
        let tween = p.tween.as_ref()?;
        (self.gondola_phase() == GondolaPhase::Waiting && p.owns(tween))
            .then(|| tween.position().map(|x| x.round() as i32))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{movement::Direction, vertical::NormalVertical};

    fn station(npcs: usize) -> Map<'static> {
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
        let car = node(
            "gondola",
            vec![("x", Value::Byte(96)), ("y", Value::Byte(120))],
            vec![node(
                "node",
                vec![("x", Value::Short(448)), ("y", Value::Byte(120))],
                vec![],
            )],
        );
        let mut entities = vec![car];
        for _ in 0..npcs {
            entities.push(node(
                "npc",
                vec![
                    ("npc", Value::Text("theo_04_cliffside".into())),
                    ("x", Value::Short(-8)),
                    ("y", Value::Byte(114)),
                ],
                vec![],
            ));
        }
        let terrain = format!("{}{}", "\n".repeat(15), "1".repeat(80));
        Map {
            name: "4-GoldenRidge",
            root: node(
                "Map",
                vec![],
                vec![node(
                    "levels",
                    vec![],
                    vec![node(
                        "level",
                        vec![
                            ("name", Value::Text("lvl_d-10".into())),
                            ("x", Value::Byte(0)),
                            ("y", Value::Byte(0)),
                            ("width", Value::Short(640)),
                            ("height", Value::Byte(240)),
                        ],
                        vec![
                            node("entities", vec![], entities),
                            node(
                                "solids",
                                vec![("innerText", Value::Text(terrain.into()))],
                                vec![],
                            ),
                        ],
                    )],
                )],
            ),
        }
    }

    fn room(map: &Map<'_>) -> RoomRun {
        let mut run = RoomRun::load(
            map,
            "lvl_d-10",
            NormalLocomotion {
                horizontal: PixelAxis::new(20),
                horizontal_speed: 0.0,
                vertical: NormalVertical::new(PixelAxis::new(120), 0.0),
            },
        )
        .unwrap();
        run.enable_ordinary_dash();
        run
    }

    #[test]
    fn only_a_unique_cliffside_npc_can_own_the_first_camera() {
        for npcs in [0, 2] {
            let map = station(npcs);
            let mut run = room(&map);
            assert!(run.enable_ridge_first_camera(&map).is_err());
            assert!(run.ridge_first_child_owner().is_none());
            assert!(run.ridge_viewport_camera().is_none());
        }
        let map = station(1);
        let mut run = room(&map);
        run.enable_ridge_first_camera(&map).unwrap();
        let owner = run.ridge_first_child_owner().unwrap().clone();
        assert!(run.enable_ridge_first_camera(&map).is_err());
        assert!(run.ridge_first_child_owner().unwrap().same(&owner));
        assert!(!run.ridge_npc_registration_live());
        assert!(!run.begin_ridge_level_camera([32, 80]));
    }

    #[test]
    fn earned_pan_uses_this_room_and_does_not_transfer_or_restart() {
        let map = station(1);
        let mut run = room(&map);
        run.enable_ridge_first_camera(&map).unwrap();
        let mut replacement = room(&map);
        replacement.enable_ridge_first_camera(&map).unwrap();
        let foreign = replacement.ridge_first_child_owner().unwrap();
        let current = run.ridge_first_child_owner().unwrap().clone();
        assert!(!current.same(foreign));
        for _ in 0..180 {
            let (_, event) = run
                .step_with_dash_buttons_lifecycle(
                    &map,
                    RoomInput {
                        direction: Direction::Right,
                        jump_held: false,
                    },
                    GripInput::default(),
                    DashButtons::default(),
                )
                .unwrap();
            assert_eq!(event, LifecycleEvent::Active);
            run.update_ridge_npc();
            if run.gondola_phase() == GondolaPhase::Waiting {
                break;
            }
        }
        assert_eq!(run.gondola_phase(), GondolaPhase::Waiting);
        assert!(run.ridge_npc_registration_live());
        assert!(!run.apply_ridge_first_facing(foreign));
        assert!(!run.begin_ridge_level_camera([32, 80]));
        assert!(run.apply_ridge_first_facing(&current));
        assert!(run.begin_ridge_level_camera([32, 80]));
        assert!(!run.begin_ridge_level_camera([32, 80]));
        assert_eq!(run.ridge_viewport_camera(), Some([32, 80]));
        run.tick_ridge_level_camera(0.5);
        assert_eq!(run.ridge_viewport_camera(), Some([16, 52]));
        assert!(!run.advance_ridge_first_guide(0.5));
        assert_eq!(run.ridge_visible_guide_position(), None);
        run.tick_ridge_level_camera(0.5);
        assert_eq!(run.ridge_viewport_camera(), Some([0, 24]));
        assert!(!run.advance_ridge_first_guide(0.0));
        assert_eq!(run.ridge_visible_guide_position(), None);
        assert!(!run.advance_ridge_first_guide(0.5));
        assert_eq!(run.ridge_visible_guide_position(), Some([-8, 114]));
        assert!(!run.advance_ridge_first_guide(0.5));
        assert_eq!(run.ridge_visible_guide_position(), Some([16, 114]));
        assert!(run.advance_ridge_first_guide(0.5));
        assert_eq!(run.ridge_visible_guide_position(), Some([27, 114]));
        assert!(!run.advance_ridge_first_guide(0.5));
        assert_eq!(run.ridge_visible_guide_position(), Some([27, 114]));
        // The child's return, the parent's timer installation, and the next
        // child's first movement own distinct simulation updates.
        assert_eq!(
            run.advance_ridge_first_guide_scene(0.25, true),
            RidgeGuideStep::None
        );
        assert_eq!(
            run.advance_ridge_first_guide_scene(0.25, true),
            RidgeGuideStep::HoldStarted
        );
        assert_eq!(
            run.advance_ridge_first_guide_scene(0.0, true),
            RidgeGuideStep::None
        );
        for _ in 0..3 {
            assert_eq!(
                run.advance_ridge_first_guide_scene(0.25, true),
                RidgeGuideStep::None
            );
            assert_eq!(run.ridge_visible_guide_position(), Some([27, 114]));
        }
        assert_eq!(
            run.advance_ridge_first_guide_scene(0.25, true),
            RidgeGuideStep::SecondWalkStarted
        );
        assert_eq!(run.ridge_visible_guide_position(), Some([27, 114]));
        assert_eq!(
            run.advance_ridge_first_guide_scene(0.25, true),
            RidgeGuideStep::None
        );
        assert_eq!(run.ridge_visible_guide_position(), Some([37, 114]));
        assert_eq!(
            run.advance_ridge_first_guide_scene(0.25, true),
            RidgeGuideStep::None
        );
        assert_eq!(run.ridge_visible_guide_position(), Some([49, 114]));
        assert_eq!(
            run.advance_ridge_first_guide_scene(0.25, true),
            RidgeGuideStep::SecondArrival
        );
        assert_eq!(run.ridge_visible_guide_position(), Some([52, 114]));
        assert_eq!(
            run.advance_ridge_first_guide_scene(0.25, true),
            RidgeGuideStep::None
        );
        assert_eq!(run.ridge_visible_guide_position(), Some([52, 114]));
        let level = Arc::clone(&run.ridge_camera.as_ref().unwrap().camera_level);
        run.ridge_camera.as_mut().unwrap().camera_level = Arc::new(());
        assert_eq!(run.ridge_viewport_camera(), None);
        assert_eq!(run.ridge_visible_guide_position(), None);
        assert!(!run.advance_ridge_first_guide(0.25));
        run.ridge_camera.as_mut().unwrap().camera_level = Arc::clone(&level);
        assert_eq!(run.ridge_viewport_camera(), Some([0, 24]));
        assert!(!run.advance_ridge_first_guide(0.25));
        assert_eq!(run.ridge_visible_guide_position(), None);
        run.ridge_camera.as_mut().unwrap().camera_level = Arc::new(());
        run.tick_ridge_level_camera(0.25);
        run.ridge_camera.as_mut().unwrap().camera_level = level;
        assert_eq!(run.ridge_viewport_camera(), None);
        assert!(!run.begin_ridge_level_camera([32, 80]));
        assert_eq!(replacement.ridge_viewport_camera(), None);
    }
}
