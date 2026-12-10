//! Mirror Temple arrival dialogue and staged character encounters.

use super::{RoomInput, RoomRun, RoomTick, REFERENCE_DT};
use crate::{
    locomotion::{CollisionProbe, LocomotionTick, NormalLocomotion},
    map::{Map, Node, Value},
    movement::Direction,
    room_collision::coord,
    story::{self, ScriptedWalk, WalkTarget},
    terrain::TerrainError,
};

// Timed scripted gaps, separate from the player's dialogue confirmations.
const BEFORE_DIALOGUE: u8 = 46;
const AFTER_DIALOGUE: u8 = 28;

#[derive(Clone, Copy)]
enum Phase {
    Ready,
    Approach(ScriptedWalk),
    BeforeDialogue(u8),
    Dialogue,
    AfterDialogue(u8),
    Leave(ScriptedWalk),
}

pub(super) struct TheoMirror {
    trigger: i32,
    stand: i32,
    leave: i32,
    phase: Phase,
}

impl TheoMirror {
    pub(super) fn load(
        chapter: &str,
        name: &str,
        room: &Node<'_>,
    ) -> Result<Option<Self>, TerrainError> {
        if (chapter, name) != ("5-MirrorTemple", "lvl_b-00") {
            return Ok(None);
        }
        let mut actors = room
            .children
            .iter()
            .filter(|entry| entry.name == "entities")
            .flat_map(|group| &group.children)
            .filter(|entry| {
                entry.name == "npc"
                    && entry.attributes.iter().any(|(label, value)| {
                        *label == "npc"
                            && matches!(value, Value::Text(kind) if kind == "theo_05_inmirror")
                    })
            });
        let Some(theo) = actors.next() else {
            return Ok(None);
        };
        const BAD: TerrainError = TerrainError("invalid Theo mirror position");
        if actors.next().is_some() {
            return Err(BAD);
        }
        let x = coord(room, "x")
            .zip(coord(theo, "x"))
            .and_then(|(origin, local)| origin.checked_add(local))
            .ok_or(BAD)?;
        Ok(Some(Self {
            trigger: x.checked_sub(60).ok_or(BAD)?,
            stand: x.checked_sub(19).ok_or(BAD)?,
            leave: x.checked_add(24).ok_or(BAD)?,
            phase: Phase::Ready,
        }))
    }
}

// The c-01 shadow is a distinct actor and scene from the earlier Theo mirror.
#[derive(Clone, Copy, PartialEq, Eq)]
enum BadelineCue {
    Watching,
    Queued,
    BeforeTextbox(u8),
    Textbox,
    AfterTextbox(u8),
    Seen,
}

impl BadelineCue {
    fn locked(self) -> bool {
        matches!(
            self,
            Self::BeforeTextbox(_) | Self::Textbox | Self::AfterTextbox(_)
        )
    }

    fn advance(self) -> Self {
        match self {
            Self::BeforeTextbox(1) => Self::Textbox,
            Self::BeforeTextbox(ticks) => Self::BeforeTextbox(ticks - 1),
            Self::AfterTextbox(1) => Self::Seen,
            Self::AfterTextbox(ticks) => Self::AfterTextbox(ticks - 1),
            cue => cue,
        }
    }

    fn queue(&mut self, previous: [i32; 2], anchor: [i32; 2], lock: Self) -> bool {
        if *self == Self::Queued {
            *self = lock;
            return true;
        }
        if *self == Self::Watching && shadow_reached(previous, anchor) {
            *self = Self::Queued;
        }
        false
    }
}

struct BadelineStop {
    anchor: [i32; 2],
    cue: BadelineCue,
}

impl BadelineStop {
    // The second textbox closes at +25. Ordinary control returns at +59.
    const AFTER_TEXTBOX: u8 = 34;

    fn observe(&mut self, previous: [i32; 2]) -> bool {
        self.cue.queue(
            previous,
            self.anchor,
            BadelineCue::BeforeTextbox(TempleBadelineIntro::TEXTBOX_LEAD),
        )
    }
}

fn shadow_reached(previous: [i32; 2], anchor: [i32; 2]) -> bool {
    let [dx, dy] =
        std::array::from_fn(|axis| i64::from(previous[axis]).abs_diff(i64::from(anchor[axis])));
    const RADIUS: u64 = 70;
    dx <= RADIUS && dy <= RADIUS && dx * dx + dy * dy <= RADIUS * RADIUS
}

pub(super) struct TempleBadelineIntro {
    anchor: [i32; 2],
    cue: BadelineCue,
    second: Option<BadelineStop>,
    third: Option<BadelineStop>,
    fourth: Option<BadelineStop>,
    fourth_departure_dispatched: bool,
}

impl TempleBadelineIntro {
    const TEXTBOX_LEAD: u8 = 50;
    const FOURTH_TEXTBOX_LEAD: u8 = 63;
    // Original control stays locked after the textbox closes.
    const AFTER_TEXTBOX: u8 = 33;

    pub(super) fn load(
        chapter: &str,
        name: &str,
        room: &Node<'_>,
    ) -> Result<Option<Self>, TerrainError> {
        if (chapter, name) != ("5-MirrorTemple", "lvl_c-01") {
            return Ok(None);
        }
        let mut shadows = room
            .children
            .iter()
            .filter(|node| node.name == "entities")
            .flat_map(|group| &group.children)
            .filter(|node| {
                node.name == "npc"
                    && node.attributes.iter().any(|(key, value)| {
                        *key == "npc" && matches!(value, Value::Text(kind) if kind == "evil_05")
                    })
            });
        let Some(shadow) = shadows.next() else {
            return Ok(None);
        };
        const BAD: TerrainError = TerrainError("invalid Temple Badeline position");
        if shadows.next().is_some() {
            return Err(BAD);
        }
        let at = |node: &Node<'_>| -> Result<[i32; 2], TerrainError> {
            let axis = |key| {
                coord(room, key)
                    .zip(coord(node, key))
                    .and_then(|(origin, local)| origin.checked_add(local))
                    .ok_or(BAD)
            };
            Ok([axis("x")?, axis("y")?])
        };
        let mut stops = shadow.children.iter().filter(|node| node.name == "node");
        let stop = |node| -> Result<_, TerrainError> {
            Ok(BadelineStop {
                anchor: at(node)?,
                cue: BadelineCue::Watching,
            })
        };
        // Later cues use successive authored destinations.
        let second = stops.next().map(stop).transpose()?;
        let third = stops.next().map(stop).transpose()?;
        let fourth = stops.next().map(stop).transpose()?;
        Ok(Some(Self {
            anchor: at(shadow)?,
            cue: BadelineCue::Watching,
            second,
            third,
            fourth,
            fourth_departure_dispatched: false,
        }))
    }

    fn observe(&mut self, previous: [i32; 2]) -> bool {
        self.cue.queue(
            previous,
            self.anchor,
            BadelineCue::BeforeTextbox(TempleBadelineIntro::TEXTBOX_LEAD),
        )
    }

    fn observe_later(&mut self, previous: [i32; 2]) -> bool {
        let Some(second) = self.second.as_mut() else {
            return false;
        };
        if second.cue != BadelineCue::Seen {
            return second.observe(previous);
        }
        let Some(third) = self.third.as_mut() else {
            return false;
        };
        if third.cue != BadelineCue::Seen {
            return third.observe(previous);
        }
        self.fourth.as_mut().is_some_and(|stop| {
            stop.cue.queue(
                previous,
                stop.anchor,
                BadelineCue::BeforeTextbox(Self::FOURTH_TEXTBOX_LEAD),
            )
        })
    }

    fn locked(&self) -> bool {
        self.cue.locked()
    }

    fn advance(&mut self) {
        self.cue = self.cue.advance();
    }
}

impl RoomRun {
    pub const MIRROR_ENTRANCE_CUES: [u16; 4] = [0, 1, 1, 2];

    /// Only a new Mirror Temple preview starts this scene, not a room replay.
    pub fn enable_mirror_entrance(&mut self, map: &Map<'_>) -> bool {
        if map.name != "5-MirrorTemple" || self.name != "lvl_a-00b" {
            return false;
        }
        self.mirror_entrance = Some(0);
        self.mirror_theo_story = true;
        self.grip.facing = -1;
        true
    }

    pub fn mirror_entrance_facing(&self) -> Option<Direction> {
        self.mirror_entrance.map(|cue| {
            if cue == 0 {
                Direction::Left
            } else {
                Direction::Right
            }
        })
    }

    pub fn mirror_entrance_cue(&mut self, id: u16) -> bool {
        let Some(next) = &mut self.mirror_entrance else {
            return false;
        };
        if Self::MIRROR_ENTRANCE_CUES.get(*next) != Some(&id) {
            return false;
        }
        *next += 1;
        self.grip.facing = 1;
        true
    }

    pub fn mirror_entrance_finish(&mut self) -> bool {
        if self.mirror_entrance != Some(Self::MIRROR_ENTRANCE_CUES.len()) {
            return false;
        }
        self.mirror_entrance = None;
        true
    }

    pub(super) fn inherit_mirror_theo(&self, next: &mut Self) {
        next.mirror_theo_story = self.mirror_theo_story;
        next.mirror_theo_done = self.mirror_theo_done;
        next.temple_badeline_intro_done = self.temple_badeline_intro_done;
    }

    pub(super) fn inherit_temple_story(&self, next: &mut Self) {
        self.inherit_mirror_theo(next);
        next.mirror_phone_done = self.mirror_phone_done;
    }

    pub fn mirror_theo_locked(&self) -> bool {
        !self.mirror_theo_done
            && self
                .mirror_theo
                .as_ref()
                .is_some_and(|scene| !matches!(scene.phase, Phase::Ready))
    }

    pub fn mirror_theo_dialogue(&self) -> bool {
        !self.mirror_theo_done
            && self
                .mirror_theo
                .as_ref()
                .is_some_and(|scene| matches!(scene.phase, Phase::Dialogue))
    }

    pub fn finish_mirror_theo_dialogue(&mut self) -> bool {
        if !self.mirror_theo_dialogue() {
            return false;
        }
        self.mirror_theo.as_mut().unwrap().phase = Phase::AfterDialogue(AFTER_DIALOGUE);
        true
    }

    pub(super) fn observe_mirror_theo(&mut self) {
        if !self.mirror_theo_story || self.mirror_theo_done {
            return;
        }
        let Some(scene) = self.mirror_theo.as_mut() else {
            return;
        };
        let x = self.actor.horizontal.position();
        if x < scene.trigger || !matches!(scene.phase, Phase::Ready) {
            return;
        }
        scene.phase = Phase::Approach(ScriptedWalk::new(WalkTarget::Exact(scene.stand), x));
        self.grip.facing = 1;
        self.grip.crouched = false;
        self.grip.current = None;
        self.jump_buffer = self.jump_buffer.map(|_| 0.0);
        if let Some(dash) = self.ordinary_dash.as_mut() {
            dash.active = None;
            dash.button_buffer = 0.0;
        }
    }

    pub(super) fn step_mirror_theo(&mut self, input: RoomInput) -> Option<RoomTick> {
        let scene = self.mirror_theo.as_mut()?;
        let mut actor = self.actor;
        let origin = [self.bounds.left, self.bounds.top];
        let collision = &self.collision;
        let blocks = |probe, x: i32, y: i32| {
            x.checked_sub(origin[0])
                .zip(y.checked_sub(origin[1]))
                .is_none_or(|(x, y)| collision.blocks_posture(probe, x, y, false))
        };
        let grounded = actor
            .vertical
            .is_grounded(|y| blocks(CollisionProbe::Ground, actor.horizontal.position(), y))?;
        let moving = match scene.phase {
            Phase::Approach(walk) | Phase::Leave(walk) => {
                let y = actor.vertical.axis.position();
                walk.drive(&mut actor, REFERENCE_DT, |x| {
                    blocks(CollisionProbe::Horizontal, x, y)
                })
            }
            _ => false,
        };
        story::settle(&mut actor, grounded, moving, REFERENCE_DT);
        let (blocked_x, blocked_y) = actor.integrate_velocity(REFERENCE_DT, blocks)?;
        scene.phase = match scene.phase {
            Phase::Approach(_) if !moving && actor.horizontal.position() == scene.stand => {
                Phase::BeforeDialogue(BEFORE_DIALOGUE)
            }
            Phase::BeforeDialogue(1) => Phase::Dialogue,
            Phase::BeforeDialogue(ticks) => Phase::BeforeDialogue(ticks - 1),
            Phase::AfterDialogue(1) => Phase::Leave(ScriptedWalk::new(
                WalkTarget::Exact(scene.leave),
                actor.horizontal.position(),
            )),
            Phase::AfterDialogue(ticks) => Phase::AfterDialogue(ticks - 1),
            Phase::Leave(_) if !moving && actor.horizontal.position() == scene.leave => {
                self.mirror_theo_done = true;
                Phase::Ready
            }
            phase => phase,
        };
        self.grip.facing = if actor.horizontal_speed < 0.0 { -1 } else { 1 };
        self.actor = actor;
        self.previous_jump_held = input.jump_held;
        Some(RoomTick {
            motion: LocomotionTick {
                before_move_grounded: grounded,
                jumped: false,
                blocked_x,
                blocked_y,
            },
            left_bounds: false,
            side_exit: None,
        })
    }

    pub fn temple_badeline_intro_locked(&self) -> bool {
        self.temple_badeline_intro
            .as_ref()
            .is_some_and(TempleBadelineIntro::locked)
    }

    pub fn temple_badeline_intro_dialogue(&self) -> bool {
        self.temple_badeline_intro
            .as_ref()
            .is_some_and(|scene| scene.cue == BadelineCue::Textbox)
    }

    pub fn finish_temple_badeline_intro_dialogue(&mut self) -> bool {
        let Some(scene) = self
            .temple_badeline_intro
            .as_mut()
            .filter(|scene| scene.cue == BadelineCue::Textbox)
        else {
            return false;
        };
        scene.cue = BadelineCue::AfterTextbox(TempleBadelineIntro::AFTER_TEXTBOX);
        true
    }

    pub fn temple_badeline_second_locked(&self) -> bool {
        self.temple_badeline_intro
            .as_ref()
            .and_then(|scene| scene.second.as_ref())
            .is_some_and(|second| second.cue.locked())
    }

    pub fn temple_badeline_third_locked(&self) -> bool {
        self.temple_badeline_intro
            .as_ref()
            .and_then(|scene| scene.third.as_ref())
            .is_some_and(|third| third.cue.locked())
    }

    pub fn temple_badeline_third_dialogue(&self) -> bool {
        self.temple_badeline_intro
            .as_ref()
            .and_then(|scene| scene.third.as_ref())
            .is_some_and(|third| third.cue == BadelineCue::Textbox)
    }

    pub fn finish_temple_badeline_third_dialogue(&mut self) -> bool {
        let Some(third) = self
            .temple_badeline_intro
            .as_mut()
            .and_then(|scene| scene.third.as_mut())
            .filter(|third| third.cue == BadelineCue::Textbox)
        else {
            return false;
        };
        third.cue = BadelineCue::AfterTextbox(BadelineStop::AFTER_TEXTBOX);
        true
    }

    pub fn temple_badeline_fourth_locked(&self) -> bool {
        self.temple_badeline_intro
            .as_ref()
            .and_then(|scene| scene.fourth.as_ref())
            .is_some_and(|fourth| fourth.cue.locked())
    }

    pub fn temple_badeline_fourth_dialogue(&self) -> bool {
        self.temple_badeline_intro
            .as_ref()
            .and_then(|scene| scene.fourth.as_ref())
            .is_some_and(|fourth| fourth.cue == BadelineCue::Textbox)
    }

    /// Register the authored late departure once, while the player remains locked.
    pub fn dispatch_temple_badeline_fourth_departure(&mut self) -> bool {
        let Some(scene) = self.temple_badeline_intro.as_mut().filter(|scene| {
            !scene.fourth_departure_dispatched
                && scene
                    .fourth
                    .as_ref()
                    .is_some_and(|fourth| fourth.cue == BadelineCue::Textbox)
        }) else {
            return false;
        };
        scene.fourth_departure_dispatched = true;
        true
    }

    pub fn finish_temple_badeline_fourth_dialogue(&mut self) -> bool {
        let Some(fourth) = self
            .temple_badeline_intro
            .as_mut()
            .filter(|scene| scene.fourth_departure_dispatched)
            .and_then(|scene| scene.fourth.as_mut())
            .filter(|fourth| fourth.cue == BadelineCue::Textbox)
        else {
            return false;
        };
        fourth.cue = BadelineCue::AfterTextbox(BadelineStop::AFTER_TEXTBOX);
        true
    }

    pub(super) fn temple_badeline_controls_locked(&self) -> bool {
        self.temple_badeline_intro_locked()
            || self.temple_badeline_second_locked()
            || self.temple_badeline_third_locked()
            || self.temple_badeline_fourth_locked()
    }

    pub fn temple_badeline_second_dialogue(&self) -> bool {
        self.temple_badeline_intro
            .as_ref()
            .and_then(|scene| scene.second.as_ref())
            .is_some_and(|second| second.cue == BadelineCue::Textbox)
    }

    pub fn finish_temple_badeline_second_dialogue(&mut self) -> bool {
        let Some(second) = self
            .temple_badeline_intro
            .as_mut()
            .and_then(|scene| scene.second.as_mut())
            .filter(|second| second.cue == BadelineCue::Textbox)
        else {
            return false;
        };
        second.cue = BadelineCue::AfterTextbox(BadelineStop::AFTER_TEXTBOX);
        true
    }

    pub(super) fn observe_temple_badeline_intro(&mut self, previous: NormalLocomotion) {
        if !self.mirror_theo_story {
            return;
        }
        let previous = [
            previous.horizontal.position(),
            previous.vertical.axis.position(),
        ];
        let Some(scene) = self.temple_badeline_intro.as_mut() else {
            return;
        };
        let locked = if self.temple_badeline_intro_done {
            scene.observe_later(previous)
        } else {
            scene.observe(previous)
        };
        if locked {
            self.grip.current = None;
            self.grip.crouched = false;
            self.jump_buffer = self.jump_buffer.map(|_| 0.0);
            if let Some(dash) = self.ordinary_dash.as_mut() {
                dash.active = None;
                dash.button_buffer = 0.0;
            }
        }
    }

    pub(super) fn step_temple_badeline_intro(&mut self, input: RoomInput) -> Option<RoomTick> {
        let mut actor = self.actor;
        let origin = [self.bounds.left, self.bounds.top];
        let collision = &self.collision;
        let blocks = |probe, x: i32, y: i32| {
            x.checked_sub(origin[0])
                .zip(y.checked_sub(origin[1]))
                .is_none_or(|(x, y)| collision.blocks_posture(probe, x, y, false))
        };
        let grounded = actor
            .vertical
            .is_grounded(|y| blocks(CollisionProbe::Ground, actor.horizontal.position(), y))?;
        story::settle(&mut actor, grounded, false, REFERENCE_DT);
        let (blocked_x, blocked_y) = actor.integrate_velocity(REFERENCE_DT, blocks)?;
        let scene = self.temple_badeline_intro.as_mut()?;
        if scene.locked() {
            scene.advance();
            self.temple_badeline_intro_done = scene.cue == BadelineCue::Seen;
        } else if let Some(stop) = scene
            .second
            .iter_mut()
            .chain(scene.third.iter_mut())
            .chain(scene.fourth.iter_mut())
            .find(|stop| stop.cue.locked())
        {
            stop.cue = stop.cue.advance();
        }
        self.actor = actor;
        self.previous_jump_held = input.jump_held;
        Some(RoomTick {
            motion: LocomotionTick {
                before_move_grounded: grounded,
                jumped: false,
                blocked_x,
                blocked_y,
            },
            left_bounds: false,
            side_exit: None,
        })
    }

    pub fn mirror_theo_facing(&self) -> Option<Direction> {
        self.mirror_theo_locked()
            .then_some(if self.grip.facing < 0 {
                Direction::Left
            } else {
                Direction::Right
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        locomotion::NormalLocomotion,
        movement::PixelAxis,
        room_run::{DashButtons, DashInput, GripInput, LifecycleEvent},
        vertical::NormalVertical,
    };

    #[test]
    fn theo_dialogue_freezes_controls_and_does_not_repeat_on_return() {
        let map = Map {
            name: "5-MirrorTemple",
            root: Node {
                name: "Map",
                attributes: vec![],
                children: vec![Node {
                    name: "levels",
                    attributes: vec![],
                    children: vec![Node {
                        name: "level",
                        attributes: vec![
                            ("name", Value::Text("lvl_b-00".into())),
                            ("x", Value::Int(200)),
                            ("y", Value::Int(-40)),
                            ("width", Value::Int(320)),
                            ("height", Value::Int(128)),
                        ],
                        children: vec![
                            Node {
                                name: "solids",
                                attributes: vec![(
                                    "innerText",
                                    Value::Text(
                                        (("0".repeat(40) + "\n").repeat(10) + &"1".repeat(40))
                                            .into(),
                                    ),
                                )],
                                children: vec![],
                            },
                            Node {
                                name: "entities",
                                attributes: vec![],
                                children: vec![Node {
                                    name: "npc",
                                    attributes: vec![
                                        ("npc", Value::Text("theo_05_inmirror".into())),
                                        ("x", Value::Int(144)),
                                        ("y", Value::Int(80)),
                                    ],
                                    children: vec![],
                                }],
                            },
                        ],
                    }],
                }],
            },
        };
        let actor = NormalLocomotion {
            horizontal: PixelAxis::new(283),
            horizontal_speed: 0.0,
            vertical: NormalVertical::new(PixelAxis::new(40), 0.0),
        };
        let load = || {
            let mut r = RoomRun::load(&map, "lvl_b-00", actor).unwrap();
            r.enable_ordinary_dash();
            r
        };
        let tick = |r: &mut RoomRun, direction, push| {
            let (_, event) = r
                .step_with_dash_buttons_lifecycle(
                    &map,
                    RoomInput {
                        direction,
                        jump_held: push,
                    },
                    GripInput::default(),
                    DashButtons {
                        ordinary: DashInput {
                            pressed: push,
                            held: push,
                        },
                        crouch: DashInput::default(),
                    },
                )
                .unwrap();
            assert_eq!(event, LifecycleEvent::Active);
        };
        let mut assetless = load();
        for _ in 0..15 {
            tick(&mut assetless, Direction::Right, false);
        }
        assert!(assetless.actor.horizontal.position() > 284);
        assert!(!assetless.mirror_theo_locked());

        let mut room = load();
        room.mirror_theo_story = true;
        tick(&mut room, Direction::Neutral, false);
        assert!(!room.mirror_theo_locked());
        assert!(!room.finish_mirror_theo_dialogue());
        assert!((0..10).any(|_| {
            tick(&mut room, Direction::Right, false);
            room.mirror_theo_locked()
        }));
        assert_eq!(room.actor.horizontal.position(), 284);
        assert!((0..120).any(|_| {
            tick(&mut room, Direction::Left, true);
            room.mirror_theo_dialogue()
        }));
        assert_eq!(room.actor.horizontal.position(), 325);
        for _ in 0..66 {
            tick(&mut room, Direction::Left, true);
            assert!(room.mirror_theo_dialogue());
            assert_eq!(
                (
                    room.actor.horizontal.position(),
                    room.actor.vertical.axis.position()
                ),
                (325, 40)
            );
        }
        assert!(room.finish_mirror_theo_dialogue());
        assert!(room.mirror_theo_locked());
        assert!(!room.finish_mirror_theo_dialogue());
        for _ in 0..18 {
            tick(&mut room, Direction::Left, true);
            assert_eq!(room.actor.horizontal.position(), 325);
        }
        assert!((0..140).any(|_| {
            tick(&mut room, Direction::Left, true);
            !room.mirror_theo_locked()
        }));
        assert_eq!(room.actor.horizontal.position(), 368);
        assert!(room.mirror_theo_done);

        assert!((0..100).any(|_| {
            tick(&mut room, Direction::Left, false);
            room.actor.horizontal.position() < 282
        }));
        assert!((0..40).any(|_| {
            tick(&mut room, Direction::Right, false);
            room.actor.horizontal.position() > 285
        }));
        assert!(!room.mirror_theo_locked());

        let mut reloaded = load();
        room.inherit_temple_story(&mut reloaded);
        for _ in 0..15 {
            tick(&mut reloaded, Direction::Right, false);
        }
        assert!(reloaded.mirror_theo_done);
        assert!(!reloaded.mirror_theo_locked());
    }
}

#[cfg(test)]
mod temple_badeline_tests {
    use super::*;

    #[test]
    fn badeline_uses_a_circle_and_takes_control_after_the_queued_update() {
        let mut scene = TempleBadelineIntro {
            anchor: [700, -20],
            cue: BadelineCue::Watching,
            second: None,
            third: None,
            fourth: None,
            fourth_departure_dispatched: false,
        };
        for prior in [[629, -20], [630, -21], [750, 30], [i32::MIN, i32::MAX]] {
            assert!(!scene.observe(prior));
            assert!(scene.cue == BadelineCue::Watching);
        }
        assert!(!scene.observe([658, 36])); // 42² + 56² = 70².
        assert!(scene.cue == BadelineCue::Queued);
        assert!(scene.observe([656, 36]));
        assert!(scene.locked());
        assert!(scene.cue == BadelineCue::BeforeTextbox(TempleBadelineIntro::TEXTBOX_LEAD));
        assert!(!scene.observe([700, -20]));
    }

    #[test]
    fn second_stop_uses_the_first_destination_and_the_queued_update() {
        let marker = |x, y| Node {
            name: "node",
            attributes: vec![("x", Value::Byte(x)), ("y", Value::Byte(y))],
            children: vec![],
        };
        let room = Node {
            name: "level",
            attributes: vec![("x", Value::Short(-300)), ("y", Value::Short(800))],
            children: vec![Node {
                name: "entities",
                attributes: vec![],
                children: vec![Node {
                    name: "npc",
                    attributes: vec![
                        ("npc", Value::Text("evil_05".into())),
                        ("x", Value::Byte(96)),
                        ("y", Value::Byte(32)),
                    ],
                    children: vec![
                        marker(184, 48),
                        marker(232, 48),
                        marker(248, 52),
                        marker(250, 55),
                    ],
                }],
            }],
        };
        let first = TempleBadelineIntro::load("5-MirrorTemple", "lvl_c-01", &room)
            .unwrap()
            .unwrap();
        assert_eq!(first.anchor, [-204, 832]);
        assert_eq!(first.third.as_ref().unwrap().anchor, [-68, 848]);
        assert_eq!(first.fourth.as_ref().unwrap().anchor, [-52, 852]);
        let mut second = first.second.unwrap();
        assert_eq!(second.anchor, [-116, 848]);
        assert!(!second.observe([-184, 866]));
        assert!(second.cue == BadelineCue::Watching);
        assert!(!second.observe([-184, 864]));
        assert!(second.cue == BadelineCue::Queued);
        assert!(second.observe([-183, 864]));
        assert!(second.cue == BadelineCue::BeforeTextbox(TempleBadelineIntro::TEXTBOX_LEAD));
        assert!(!second.observe([-116, 848]));
        for _ in 1..TempleBadelineIntro::TEXTBOX_LEAD {
            second.cue = second.cue.advance();
            assert!(second.cue.locked() && second.cue != BadelineCue::Textbox);
        }
        second.cue = second.cue.advance();
        for _ in 0..400 {
            assert!(second.cue == BadelineCue::Textbox && second.cue.locked());
            second.cue = second.cue.advance();
        }
        second.cue = BadelineCue::AfterTextbox(BadelineStop::AFTER_TEXTBOX);
        for _ in 1..BadelineStop::AFTER_TEXTBOX {
            second.cue = second.cue.advance();
            assert!(second.cue.locked());
        }
        second.cue = second.cue.advance();
        assert!(second.cue == BadelineCue::Seen && !second.cue.locked());
        assert!(!second.observe([-116, 848]));
    }

    #[test]
    fn third_stop_uses_second_destination_only_after_second_control_release() {
        let mut scene = TempleBadelineIntro {
            anchor: [0, 0],
            cue: BadelineCue::Seen,
            second: Some(BadelineStop {
                anchor: [100, 0],
                cue: BadelineCue::AfterTextbox(1),
            }),
            third: Some(BadelineStop {
                anchor: [300, 0],
                cue: BadelineCue::Watching,
            }),
            fourth: None,
            fourth_departure_dispatched: false,
        };
        // Being already within reach before release must not queue the third cue.
        assert!(!scene.observe_later([300, 0]));
        assert!(scene.third.as_ref().unwrap().cue == BadelineCue::Watching);
        scene.second.as_mut().unwrap().cue = BadelineCue::Seen;
        for _ in 0..12 {
            assert!(!scene.observe_later([229, 0]));
        }
        assert!(!scene.observe_later([230, 0]));
        assert!(scene.third.as_ref().unwrap().cue == BadelineCue::Queued);
        assert!(scene.observe_later([231, 0]));
        let third = scene.third.as_mut().unwrap();
        assert!(third.cue == BadelineCue::BeforeTextbox(TempleBadelineIntro::TEXTBOX_LEAD));
        for _ in 0..TempleBadelineIntro::TEXTBOX_LEAD {
            third.cue = third.cue.advance();
        }
        assert!(third.cue == BadelineCue::Textbox && third.cue.advance() == BadelineCue::Textbox);
        third.cue = BadelineCue::AfterTextbox(BadelineStop::AFTER_TEXTBOX);
        for _ in 1..BadelineStop::AFTER_TEXTBOX {
            third.cue = third.cue.advance();
            assert!(third.cue.locked());
        }
        third.cue = third.cue.advance();
        assert!(third.cue == BadelineCue::Seen && !third.cue.locked());
        assert!(!scene.observe_later([300, 0]));
        scene.third = None;
        assert!(!scene.observe_later([300, 0]));
    }

    #[test]
    fn fourth_stop_waits_for_the_third_release_and_uses_its_own_destination() {
        let mut scene = TempleBadelineIntro {
            anchor: [0, 0],
            cue: BadelineCue::Seen,
            second: Some(BadelineStop {
                anchor: [100, 0],
                cue: BadelineCue::Seen,
            }),
            third: Some(BadelineStop {
                anchor: [300, 0],
                cue: BadelineCue::AfterTextbox(1),
            }),
            fourth: Some(BadelineStop {
                anchor: [500, 0],
                cue: BadelineCue::Watching,
            }),
            fourth_departure_dispatched: false,
        };
        assert!(!scene.observe_later([500, 0]));
        assert!(scene.fourth.as_ref().unwrap().cue == BadelineCue::Watching);
        scene.third.as_mut().unwrap().cue = BadelineCue::Seen;
        for previous in [[300, 0], [429, 0], [430, 1]] {
            assert!(!scene.observe_later(previous));
            assert!(scene.fourth.as_ref().unwrap().cue == BadelineCue::Watching);
        }
        assert!(!scene.observe_later([430, 0]));
        assert!(scene.fourth.as_ref().unwrap().cue == BadelineCue::Queued);
        assert!(scene.observe_later([431, 0]));
        let fourth = scene.fourth.as_mut().unwrap();
        assert!(fourth.cue == BadelineCue::BeforeTextbox(TempleBadelineIntro::FOURTH_TEXTBOX_LEAD));
        for _ in 1..TempleBadelineIntro::FOURTH_TEXTBOX_LEAD {
            fourth.cue = fourth.cue.advance();
            assert!(fourth.cue.locked() && fourth.cue != BadelineCue::Textbox);
        }
        fourth.cue = fourth.cue.advance();
        assert!(fourth.cue == BadelineCue::Textbox && fourth.cue.advance() == fourth.cue);
        assert!(!scene.observe_later([500, 0]));
    }

    #[test]
    fn temple_badeline_waits_for_dialogue_and_clears_the_lock_once() {
        let mut scene = TempleBadelineIntro {
            anchor: [0, 0],
            cue: BadelineCue::BeforeTextbox(TempleBadelineIntro::TEXTBOX_LEAD),
            second: None,
            third: None,
            fourth: None,
            fourth_departure_dispatched: false,
        };
        for _ in 1..TempleBadelineIntro::TEXTBOX_LEAD {
            scene.advance();
            assert!(scene.locked() && scene.cue != BadelineCue::Textbox);
        }
        scene.advance();
        for _ in 0..400 {
            assert!(scene.locked() && scene.cue == BadelineCue::Textbox);
            scene.advance();
        }
        scene.cue = BadelineCue::AfterTextbox(TempleBadelineIntro::AFTER_TEXTBOX);
        for _ in 1..TempleBadelineIntro::AFTER_TEXTBOX {
            scene.advance();
            assert!(scene.locked());
        }
        scene.advance();
        assert!(!scene.locked());
        assert!(!scene.observe([0, 0]));
        assert!(scene.cue == BadelineCue::Seen);
    }
}
