//! Celeste's room lookup, boundary transitions, spawn points and camera clamp.
//!
//! Rooms stay in map-file order. A transition probes a point just beyond the
//! player and selects the first room containing that point, not the room that
//! shares the most edge with the player. Rooms without player entities are
//! dummy rooms: they occupy space but cannot be transition targets.
//!
//! Positions are world pixels, with y pointing down. Room bounds are
//! half-open. [`Body`] is the player's hitbox; its bottom centre is the
//! player's position at the middle of their feet.

use crate::maps::{Map, Point, Rect, Room};

#[derive(Clone, Debug, PartialEq)]
pub struct RoomPlan {
    pub name: String,
    pub bounds: Rect,
    /// Player entities converted to world-space spawn points. Dummy rooms
    /// have none. Spawn points are kept even when a map places one outside
    /// its room, as the original loader does.
    pub spawns: Vec<Point>,
    /// Whether this room has a checkpoint entity. Entering a room does not
    /// unlock checkpoints; the entity and save-data paths handle those.
    pub checkpoint: bool,
}

/// Index of a room in map-file order.
pub type RoomId = usize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

/// A player hitbox, positioned by its top left corner.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Body {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// What happens to the player at a room edge.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    /// No transition, clamp or death is needed.
    Stay,
    /// The probe found a real destination room. `body` is the hitbox target
    /// inside that room, not a body pushed fully past the old edge.
    Enter {
        room: RoomId,
        side: Side,
        body: Body,
    },
    /// No real destination was found. The reported edge was clamped.
    Blocked { side: Side, body: Body },
    /// The player's top passed four pixels below the room and no downward
    /// transition applied.
    Fell,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spawn {
    pub room: RoomId,
    pub position: Point,
}

#[derive(Clone, Debug, Default)]
struct RoomRules {
    disable_down_transition: bool,
    /// The map stores camera offsets in intervals of 48 by 32 pixels.
    camera_offset: Point,
    checkpoint_start: Option<Point>,
}

impl RoomRules {
    fn from_room(room: &Room) -> RoomRules {
        let world = |local: Point| Point {
            x: room.bounds.x as f32 + local.x,
            y: room.bounds.y as f32 + local.y,
        };
        // LoadLevel keeps the last checkpoint's position and optional node.
        let checkpoint_start = room
            .entities
            .iter()
            .filter(|entity| entity.name == "checkpoint")
            .last()
            .map(|entity| {
                entity
                    .nodes
                    .first()
                    .copied()
                    .map_or_else(|| world(entity.position), world)
            });

        RoomRules {
            disable_down_transition: room.disable_down_transition,
            camera_offset: Point {
                x: room.camera_offset.x * 48.0,
                y: room.camera_offset.y * 32.0,
            },
            checkpoint_start,
        }
    }
}

/// Rooms in map-file order and the rules decoded from their entities.
#[derive(Clone, Debug)]
pub struct World {
    rooms: Vec<RoomPlan>,
    rules: Vec<RoomRules>,
}

impl World {
    /// Builds a world from synthetic plans. Real maps should use
    /// [`World::from_map`] so trigger and camera metadata is retained.
    ///
    /// Overlaps and out-of-bounds spawns are accepted: the original resolves
    /// overlaps in file order and does not discard those spawns.
    pub fn new(rooms: Vec<RoomPlan>) -> Result<World, String> {
        validate_rooms(&rooms)?;
        let rules = vec![RoomRules::default(); rooms.len()];
        Ok(World { rooms, rules })
    }

    /// Builds a world from every decoded room, preserving map-file order and
    /// every spawn exactly as the original `MapData`/`LevelData` loader does.
    pub fn from_map(map: &Map) -> Result<World, String> {
        let rules: Vec<_> = map.rooms.iter().map(RoomRules::from_room).collect();
        let rooms: Vec<_> = map
            .rooms
            .iter()
            .zip(&rules)
            .map(|(room, rules)| RoomPlan {
                name: room.name.clone(),
                bounds: room.bounds,
                spawns: room.spawns.clone(),
                checkpoint: rules.checkpoint_start.is_some(),
            })
            .collect();
        validate_rooms(&rooms)?;
        Ok(World { rooms, rules })
    }

    pub fn len(&self) -> usize {
        self.rooms.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rooms.is_empty()
    }

    pub fn room(&self, id: RoomId) -> &RoomPlan {
        &self.rooms[id]
    }

    pub fn find(&self, name: &str) -> Option<RoomId> {
        self.rooms.iter().position(|room| room.name == name)
    }

    /// The first room containing `at`, including a dummy room. This is
    /// `MapData.GetAt`.
    pub fn room_at(&self, at: Point) -> Option<RoomId> {
        self.rooms.iter().position(|room| contains(room.bounds, at))
    }

    /// The room at `at` when it can be a transition target. The original first
    /// selects the first containing room, then rejects it if it is dummy; it
    /// does not skip that room in favour of a later overlap.
    pub fn transition_target(&self, at: Point) -> Option<RoomId> {
        self.room_at(at).filter(|&id| !self.is_dummy(id))
    }

    /// The room containing the world origin, used for a new session.
    pub fn start_room(&self) -> Option<RoomId> {
        self.room_at(Point::default())
    }

    pub fn is_dummy(&self, id: RoomId) -> bool {
        self.rooms[id].spawns.is_empty()
    }

    /// Applies ordinary player bounds. This compatibility method has no
    /// collision world, so its downward solid check always passes. Gameplay
    /// with solids should call [`World::step_with`].
    pub fn step(&self, id: RoomId, body: Body) -> Step {
        self.step_with(id, body, |_| false)
    }

    /// Applies the ordinary branches of Celeste's `Level.EnforceBounds`.
    ///
    /// `solid_below` receives the hitbox four pixels lower and returns true
    /// when an ordinary solid blocks a downward transition. Camera locks,
    /// Theo carrying, assists and cutscene-specific branches belong to their
    /// callers. As in the original, a downward target with a solid below it
    /// suppresses both the transition and the bottom-death branch for that
    /// tick.
    pub fn step_with(
        &self,
        id: RoomId,
        mut body: Body,
        solid_below: impl FnOnce(Body) -> bool,
    ) -> Step {
        let bounds = self.rooms[id].bounds;
        let (left, right) = columns(bounds);
        let (top, bottom) = rows(bounds);
        let mut blocked = None;

        if body.x < left {
            if body.y >= top && body.y + body.height < bottom {
                let probe = offset(center(body), -8.0, 0.0);
                if let Some(room) = self.transition_target(probe) {
                    return Step::Enter {
                        room,
                        side: Side::Left,
                        body: self.entry_body(room, Side::Left, body),
                    };
                }
            }
            body.x = left;
            blocked = Some((Side::Left, body));
        }

        if body.x + body.width > right {
            if body.y >= top && body.y + body.height < bottom {
                let probe = offset(center(body), 8.0, 0.0);
                if let Some(room) = self.transition_target(probe) {
                    return Step::Enter {
                        room,
                        side: Side::Right,
                        body: self.entry_body(room, Side::Right, body),
                    };
                }
            }
            body.x = right - body.width;
            blocked = Some((Side::Right, body));
        }

        let middle = center(body);
        if middle.y < top {
            let probe = offset(middle, 0.0, -12.0);
            if let Some(room) = self.transition_target(probe) {
                return Step::Enter {
                    room,
                    side: Side::Top,
                    body: self.entry_body(room, Side::Top, body),
                };
            }
            if body.y < top - 24.0 {
                body.y = top - 24.0;
                blocked = Some((Side::Top, body));
            }
        }

        if body.y + body.height > bottom && !self.rules[id].disable_down_transition {
            let probe = offset(center(body), 0.0, 12.0);
            if let Some(room) = self.transition_target(probe) {
                let below = Body {
                    y: body.y + 4.0,
                    ..body
                };
                if !solid_below(below) {
                    return Step::Enter {
                        room,
                        side: Side::Bottom,
                        body: self.entry_body(room, Side::Bottom, body),
                    };
                }
                // The original's outer downward branch has now handled this
                // tick, so its later death branch is not evaluated.
                return blocked.map_or(Step::Stay, |(side, body)| Step::Blocked { side, body });
            }
        }

        if body.y > bottom + 4.0 {
            return Step::Fell;
        }
        blocked.map_or(Step::Stay, |(side, body)| Step::Blocked { side, body })
    }

    /// Computes the persistent player's target in a destination room. The
    /// target starts at the current feet position, moves above a destination
    /// bottom on horizontal transitions, then advances one pixel at a time
    /// until it is inside the directional padding used by the game.
    pub fn entry_body(&self, room: RoomId, side: Side, body: Body) -> Body {
        let bounds = self.rooms[room].bounds;
        let (left, right) = columns(bounds);
        let (top, bottom) = rows(bounds);
        let direction = match side {
            Side::Left => (-1.0, 0.0),
            Side::Right => (1.0, 0.0),
            Side::Top => (0.0, -1.0),
            Side::Bottom => (0.0, 1.0),
        };
        let mut position = feet(body);

        if matches!(side, Side::Left | Side::Right) {
            while position.y >= bottom {
                position.y -= 1.0;
            }
        }

        let padding = if side == Side::Bottom { 12.0 } else { 4.0 };
        let (pad_left, pad_right, pad_top, pad_bottom) = match side {
            Side::Left => (0.0, padding, 0.0, 0.0),
            Side::Right => (padding, 0.0, 0.0, 0.0),
            Side::Top => (0.0, 0.0, 0.0, padding),
            Side::Bottom => (0.0, 0.0, padding, 0.0),
        };
        let inside = |at: Point| {
            at.x >= left + pad_left
                && at.x < right - pad_right
                && at.y >= top + pad_top
                && at.y < bottom - pad_bottom
        };
        while !inside(position) {
            position.x += direction.0;
            position.y += direction.1;
        }
        at_feet(position, body.width, body.height)
    }

    /// The spawn closest to `near`. Exact ties keep the earliest map entity.
    pub fn nearest_spawn(&self, id: RoomId, near: Point) -> Option<Spawn> {
        closest(&self.rooms[id].spawns, near).map(|position| Spawn { room: id, position })
    }

    /// The initial spawn nearest the room's bottom-left corner.
    pub fn default_spawn(&self, id: RoomId) -> Option<Spawn> {
        let bounds = self.rooms[id].bounds;
        self.nearest_spawn(
            id,
            Point {
                x: bounds.x as f32,
                y: (bounds.y + bounds.height) as f32,
            },
        )
    }

    /// Where a run started at this room's checkpoint entity begins. The
    /// caller still chooses the nearest spawn to this position.
    pub fn checkpoint_start(&self, id: RoomId) -> Option<Point> {
        self.rules[id].checkpoint_start
    }

    /// Chooses the respawn at the end of a transition. `from` is the arrived
    /// player's position, or the target of a colliding respawn-target trigger
    /// supplied by the trigger system.
    pub fn transition_respawn(&self, id: RoomId, from: Point) -> Option<Spawn> {
        self.nearest_spawn(id, from)
    }

    /// The base player camera target, including the room's scaled camera
    /// offset and FNA's clamp order. Camera locks and trigger offsets are
    /// separate systems. A room smaller than the view clamps to its minimum
    /// edge; it is not centred.
    pub fn camera(&self, id: RoomId, target: Point, view: (i32, i32)) -> Point {
        let bounds = self.rooms[id].bounds;
        let offset = self.rules[id].camera_offset;
        let axis = |target: f32, offset: f32, start: i32, size: i32, view: i32| {
            let min = start as f32;
            let max = (start + size - view) as f32;
            let value = target - view as f32 / 2.0 + offset;
            // MathHelper.Clamp applies the maximum first, then the minimum.
            let value = if value > max { max } else { value };
            if value < min { min } else { value }
        };
        Point {
            x: axis(target.x, offset.x, bounds.x, bounds.width, view.0),
            y: axis(target.y, offset.y, bounds.y, bounds.height, view.1),
        }
    }
}

/// The current room and the persistent respawn position. A death reloads the
/// current room; it does not switch to whichever room supplied the spawn.
#[derive(Clone, Debug, PartialEq)]
pub struct Progress {
    room: RoomId,
    respawn: Point,
}

impl Progress {
    /// Starts with the default spawn nearest the room's bottom-left.
    pub fn start(world: &World, room: RoomId) -> Option<Progress> {
        let spawn = world.default_spawn(room)?;
        Some(Progress {
            room,
            respawn: spawn.position,
        })
    }

    /// Starts with the spawn nearest an explicit checkpoint or start position.
    pub fn start_near(world: &World, room: RoomId, near: Point) -> Option<Progress> {
        let spawn = world.nearest_spawn(room, near)?;
        Some(Progress {
            room,
            respawn: spawn.position,
        })
    }

    /// Changes the current room at the start of a transition. The respawn is
    /// deliberately unchanged until [`Progress::finish_transition`].
    pub fn enter(&mut self, room: RoomId) {
        self.room = room;
    }

    /// Completes a transition and selects its persistent respawn point.
    pub fn finish_transition(&mut self, world: &World, from: Point) -> Option<Spawn> {
        let spawn = world.transition_respawn(self.room, from)?;
        self.respawn = spawn.position;
        Some(self.respawn())
    }

    /// Moves the respawn without changing the current room, as respawn
    /// triggers and other special checkpoints do.
    pub fn set_respawn(&mut self, position: Point) {
        self.respawn = position;
    }

    /// Returns the death reload position in the current room.
    pub fn respawn(&self) -> Spawn {
        Spawn {
            room: self.room,
            position: self.respawn,
        }
    }

    pub fn respawn_position(&self) -> Point {
        self.respawn
    }

    pub fn room(&self) -> RoomId {
        self.room
    }
}

fn validate_rooms(rooms: &[RoomPlan]) -> Result<(), String> {
    for room in rooms {
        if room.bounds.width <= 0 || room.bounds.height <= 0 {
            return Err(format!("room {:?} has no area", room.name));
        }
    }
    Ok(())
}

fn columns(rect: Rect) -> (f32, f32) {
    (rect.x as f32, (rect.x + rect.width) as f32)
}

fn rows(rect: Rect) -> (f32, f32) {
    (rect.y as f32, (rect.y + rect.height) as f32)
}

fn contains(rect: Rect, point: Point) -> bool {
    let (left, right) = columns(rect);
    let (top, bottom) = rows(rect);
    point.x >= left && point.x < right && point.y >= top && point.y < bottom
}

fn center(body: Body) -> Point {
    Point {
        x: body.x + body.width / 2.0,
        y: body.y + body.height / 2.0,
    }
}

fn feet(body: Body) -> Point {
    Point {
        x: body.x + body.width / 2.0,
        y: body.y + body.height,
    }
}

fn at_feet(position: Point, width: f32, height: f32) -> Body {
    Body {
        x: position.x - width / 2.0,
        y: position.y - height,
        width,
        height,
    }
}

fn offset(point: Point, x: f32, y: f32) -> Point {
    Point {
        x: point.x + x,
        y: point.y + y,
    }
}

/// FNA's `Vector2.DistanceSquared` and `Calc.ClosestTo`, including first-win
/// ties and the order of floating-point operations.
fn closest(spawns: &[Point], near: Point) -> Option<Point> {
    let (&first, rest) = spawns.split_first()?;
    let distance = |point: Point| {
        let x = point.x - near.x;
        let y = point.y - near.y;
        x * x + y * y
    };
    let mut best = first;
    let mut best_distance = distance(first);
    for &spawn in rest {
        let candidate = distance(spawn);
        if candidate < best_distance {
            best = spawn;
            best_distance = candidate;
        }
    }
    Some(best)
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEW: (i32, i32) = (320, 180);

    fn plan(name: &str, bounds: [i32; 4], spawns: &[(f32, f32)]) -> RoomPlan {
        let [x, y, width, height] = bounds;
        RoomPlan {
            name: name.to_owned(),
            bounds: Rect {
                x,
                y,
                width,
                height,
            },
            spawns: spawns.iter().map(|&(x, y)| Point { x, y }).collect(),
            checkpoint: false,
        }
    }

    fn player(x: f32, y: f32) -> Body {
        Body {
            x: x - 4.0,
            y: y - 11.0,
            width: 8.0,
            height: 11.0,
        }
    }

    fn entered(step: Step) -> (RoomId, Side, Point) {
        let Step::Enter { room, side, body } = step else {
            panic!("expected a transition, got {step:?}")
        };
        (room, side, feet(body))
    }

    #[test]
    fn lookup_uses_file_order_and_rejects_dummy_targets() {
        let world = World::new(vec![
            plan("first", [0, 0, 100, 100], &[(10.0, 10.0)]),
            plan("overlap", [50, 0, 100, 100], &[]),
            plan("dummy", [200, 0, 100, 100], &[]),
        ])
        .unwrap();
        assert_eq!(world.room_at(Point { x: 75.0, y: 50.0 }), Some(0));
        assert_eq!(world.transition_target(Point { x: 75.0, y: 50.0 }), Some(0));
        assert_eq!(world.room_at(Point { x: 125.0, y: 50.0 }), Some(1));
        assert_eq!(world.transition_target(Point { x: 125.0, y: 50.0 }), None);
        assert_eq!(world.room_at(Point { x: 225.0, y: 50.0 }), Some(2));
        assert_eq!(world.transition_target(Point { x: 225.0, y: 50.0 }), None);
    }

    #[test]
    fn real_map_data_is_not_filtered_or_rejected_for_overlap() {
        let world = World::new(vec![
            plan("a", [0, 0, 100, 100], &[(150.0, 150.0)]),
            plan("b", [50, 50, 100, 100], &[]),
        ])
        .unwrap();
        assert_eq!(world.room(0).spawns, [Point { x: 150.0, y: 150.0 }]);
        assert_eq!(world.room_at(Point { x: 75.0, y: 75.0 }), Some(0));
    }

    #[test]
    fn side_transitions_probe_outward_and_target_inside() {
        let world = World::new(vec![
            plan("left", [0, 0, 320, 180], &[(20.0, 150.0)]),
            plan("right", [320, 0, 320, 180], &[(340.0, 150.0)]),
        ])
        .unwrap();
        assert_eq!(
            entered(world.step(0, player(321.0, 150.0))),
            (1, Side::Right, Point { x: 324.0, y: 150.0 })
        );
        assert_eq!(
            entered(world.step(1, player(319.0, 150.0))),
            (0, Side::Left, Point { x: 315.0, y: 150.0 })
        );
        // The hitbox must fit vertically for a side transition.
        assert_eq!(
            world.step(0, player(321.0, 180.0)),
            Step::Blocked {
                side: Side::Right,
                body: Body {
                    x: 312.0,
                    ..player(321.0, 180.0)
                }
            }
        );
    }

    #[test]
    fn vertical_transitions_use_twelve_pixel_probes_and_direction_padding() {
        let world = World::new(vec![
            plan("below", [0, 0, 320, 180], &[(20.0, 150.0)]),
            plan("above", [0, -184, 320, 180], &[(20.0, -20.0)]),
        ])
        .unwrap();
        assert_eq!(
            entered(world.step(0, player(100.0, 5.0))),
            (1, Side::Top, Point { x: 100.0, y: -9.0 })
        );
        assert_eq!(
            entered(world.step_with(1, player(100.0, 0.0), |_| false)),
            (0, Side::Bottom, Point { x: 100.0, y: 12.0 })
        );
    }

    #[test]
    fn top_clamp_waits_for_the_twenty_four_pixel_threshold() {
        let world = World::new(vec![plan("room", [0, 0, 320, 180], &[(20.0, 150.0)])]).unwrap();
        assert_eq!(world.step(0, player(100.0, 5.0)), Step::Stay);
        assert_eq!(
            world.step(0, player(100.0, -20.0)),
            Step::Blocked {
                side: Side::Top,
                body: Body {
                    y: -24.0,
                    ..player(100.0, -20.0)
                }
            }
        );
    }

    #[test]
    fn bottom_death_and_solid_check_follow_the_original_branch_order() {
        let open = World::new(vec![plan("above", [0, 0, 320, 180], &[(20.0, 150.0)])]).unwrap();
        assert_eq!(open.step(0, player(100.0, 185.0)), Step::Stay);
        assert_eq!(open.step(0, player(100.0, 197.0)), Step::Fell);

        let world = World::new(vec![
            plan("above", [0, 0, 320, 180], &[(20.0, 150.0)]),
            plan("below", [0, 180, 320, 180], &[(20.0, 330.0)]),
        ])
        .unwrap();
        // A real target with a solid below suppresses death for this tick.
        assert_eq!(
            world.step_with(0, player(100.0, 197.0), |_| true),
            Step::Stay
        );
        let below = Body {
            y: player(100.0, 197.0).y + 4.0,
            ..player(100.0, 197.0)
        };
        assert_eq!(
            world.step_with(0, player(100.0, 197.0), |body| {
                assert_eq!(body, below);
                false
            }),
            Step::Enter {
                room: 1,
                side: Side::Bottom,
                body: at_feet(Point { x: 100.0, y: 197.0 }, 8.0, 11.0)
            }
        );
    }

    #[test]
    fn default_spawn_uses_bottom_left_and_first_win_ties() {
        let world = World::new(vec![plan(
            "room",
            [0, 0, 320, 180],
            &[(300.0, 20.0), (20.0, 160.0), (20.0, 160.0)],
        )])
        .unwrap();
        assert_eq!(
            world.default_spawn(0).unwrap().position,
            Point { x: 20.0, y: 160.0 }
        );
        assert_eq!(
            world
                .nearest_spawn(0, Point { x: 20.0, y: 160.0 })
                .unwrap()
                .position,
            Point { x: 20.0, y: 160.0 }
        );
    }

    #[test]
    fn respawn_changes_at_transition_completion_not_on_entry() {
        let world = World::new(vec![
            plan("a", [0, 0, 320, 180], &[(20.0, 160.0)]),
            plan("b", [320, 0, 320, 180], &[(340.0, 160.0), (600.0, 20.0)]),
        ])
        .unwrap();
        let mut progress = Progress::start(&world, 0).unwrap();
        let old = progress.respawn_position();
        progress.enter(1);
        assert_eq!(progress.respawn_position(), old);
        let spawn = progress
            .finish_transition(&world, Point { x: 324.0, y: 160.0 })
            .unwrap();
        assert_eq!(spawn.position, Point { x: 340.0, y: 160.0 });
        assert_eq!(
            progress.respawn(),
            Spawn {
                room: 1,
                position: spawn.position
            }
        );
        progress.set_respawn(Point { x: 600.0, y: 20.0 });
        assert_eq!(
            progress.respawn(),
            Spawn {
                room: 1,
                position: Point { x: 600.0, y: 20.0 }
            }
        );
    }

    #[test]
    fn camera_uses_fna_clamp_order_for_small_rooms() {
        let world = World::new(vec![plan("small", [40, 60, 160, 90], &[(50.0, 140.0)])]).unwrap();
        assert_eq!(
            world.camera(0, Point { x: 100.0, y: 100.0 }, VIEW),
            Point { x: 40.0, y: 60.0 }
        );
        let large = World::new(vec![plan("large", [0, 0, 640, 360], &[(20.0, 350.0)])]).unwrap();
        assert_eq!(
            large.camera(0, Point { x: 320.0, y: 180.0 }, VIEW),
            Point { x: 160.0, y: 90.0 }
        );
        assert_eq!(
            large.camera(
                0,
                Point {
                    x: 1_000.0,
                    y: 1_000.0
                },
                VIEW
            ),
            Point { x: 320.0, y: 180.0 }
        );
    }

    #[test]
    fn invalid_empty_rooms_are_still_rejected() {
        assert!(
            World::new(vec![plan("bad", [0, 0, 0, 100], &[])])
                .unwrap_err()
                .contains("no area")
        );
    }
}
