use std::sync::Arc;
use strawberry_parity::{
    map::{Map, Node, Value},
    room_run::RoomRun,
};

const OPENING: &str = "lvl_intro-00-past";

#[derive(Clone, Copy)]
struct Target {
    rectangle: [i32; 4],
    node_y: i32,
}

fn unique<T>(mut values: impl Iterator<Item = T>) -> Option<T> {
    let v = values.next()?;
    values.next().is_none().then_some(v)
}

fn attribute<'a>(node: &'a Node<'a>, name: &str) -> Option<&'a Value<'a>> {
    unique(node.attributes.iter().filter(|(k, _)| *k == name)).map(|(_, v)| v)
}

fn child<'a>(node: &'a Node<'a>, name: &str) -> Option<&'a Node<'a>> {
    unique(node.children.iter().filter(|n| n.name == name))
}

fn integer(node: &Node<'_>, name: &str) -> Option<i32> {
    match attribute(node, name)? {
        Value::Byte(n) => Some(i32::from(*n)),
        Value::Short(n) => Some(i32::from(*n)),
        Value::Int(n) => Some(*n),
        _ => None,
    }
}

fn bounds(room: &RoomRun) -> [i32; 4] {
    let b = room.bounds;
    [b.left, b.top, b.right, b.bottom]
}

fn feet(room: &RoomRun) -> [i32; 2] {
    [
        room.actor.horizontal.position(),
        room.actor.vertical.axis.position(),
    ]
}

fn target(map: &Map<'_>, [x0, y0, _, _]: [i32; 4]) -> Option<Target> {
    let level = unique(child(&map.root, "levels")?.children.iter().filter(|n| {
        n.name == "level" && matches!(attribute(n, "name"), Some(Value::Text(s)) if s == OPENING)
    }))?;
    let t = child(child(level, "triggers")?, "cameraTargetTrigger")?;
    if integer(t, "lerpStrength") != Some(1)
        || attribute(t, "yOnly") != Some(&Value::Bool(true))
        || attribute(t, "xOnly") != Some(&Value::Bool(false))
        || !matches!(attribute(t, "positionMode"), Some(Value::Text(s)) if s == "NoEffect")
        || !matches!(attribute(t, "deleteFlag"), Some(Value::Text(s)) if s.is_empty())
    {
        return None;
    }
    let x = x0.checked_add(integer(t, "x")?)?;
    let y = y0.checked_add(integer(t, "y")?)?;
    let w = integer(t, "width")?;
    let h = integer(t, "height")?;
    if w <= 0 || h <= 0 {
        return None;
    }
    let node = child(t, "node")?;
    Some(Target {
        rectangle: [x, y, x.checked_add(w)?, y.checked_add(h)?],
        node_y: y0.checked_add(integer(node, "y")?)?,
    })
}

fn overlaps([x, y]: [i32; 2], height: i32, [l, t, r, b]: [i32; 4]) -> bool {
    height > 0
        && x.saturating_sub(4).max(l) < x.saturating_add(4).min(r)
        && y.saturating_sub(height).max(t) < y.min(b)
}

// Minted only by the opening load or a fresh reset, never by the draw call.
pub(super) struct Visit(Arc<()>);

struct Active {
    visit: Arc<()>,
    bounds: [i32; 4],
    target: Target,
}

#[derive(Default)]
pub(super) struct OpeningCamera {
    active: Option<Active>,
}

impl OpeningCamera {
    fn mount(&mut self, bounds: [i32; 4], target: Target) -> Visit {
        let visit = Arc::new(());
        self.active = Some(Active {
            visit: Arc::clone(&visit),
            bounds,
            target,
        });
        Visit(visit)
    }

    pub(super) fn begin(&mut self, map: &Map<'_>, room: &RoomRun) -> Option<Visit> {
        self.active = None;
        let actor = &room.actor;
        if map.name != "LostLevels"
            || room.name != OPENING
            || feet(room) != RoomRun::spawn_at(map, OPENING, 0).ok()?
            || actor.horizontal.remainder() != 0.0
            || actor.vertical.axis.remainder() != 0.0
            || actor.horizontal_speed != 0.0
            || actor.vertical.speed != 0.0
        {
            return None;
        }
        let bounds = bounds(room);
        let target = target(map, bounds)?;
        overlaps(feet(room), room.collider_height(), target.rectangle)
            .then(|| self.mount(bounds, target))
    }

    pub(super) fn retire(&mut self, visit: &mut Option<Visit>) {
        self.active = None;
        *visit = None;
    }

    fn project(
        &self,
        visit: &Visit,
        current: [i32; 4],
        feet: [i32; 2],
        collider_height: i32,
        height: i32,
    ) -> Option<i32> {
        let active = self.active.as_ref()?;
        if height <= 0
            || active.bounds != current
            || !Arc::ptr_eq(&active.visit, &visit.0)
            || !overlaps(feet, collider_height, active.target.rectangle)
        {
            return None;
        }
        let [_, top, _, bottom] = current;
        let limit = bottom.checked_sub(height)?;
        if limit < top {
            return None;
        }
        active
            .target
            .node_y
            .checked_sub(height / 2)?
            .clamp(top, limit)
            .checked_sub(top)
    }

    pub(super) fn local_y(
        &self,
        room: &RoomRun,
        visit: Option<&Visit>,
        height: i32,
    ) -> Option<i32> {
        if room.name != OPENING {
            return None;
        }
        self.project(
            visit?,
            bounds(room),
            feet(room),
            room.collider_height(),
            height,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_owner_strict_overlap_clamp_and_rebind() {
        let bounds = [0, -20, 400, 290];
        let hit = Target {
            rectangle: [0, 0, 100, 160],
            node_y: 120,
        };
        let mut state = OpeningCamera::default();
        let other = OpeningCamera::default().mount(bounds, hit);
        let v = state.mount(bounds, hit);
        assert_eq!(state.project(&v, bounds, [20, 50], 11, 180), Some(50));
        assert_eq!(state.project(&other, bounds, [20, 50], 11, 180), None);
        assert_eq!(state.project(&v, bounds, [104, 50], 11, 180), None);
        assert_eq!(state.project(&v, bounds, [103, 50], 11, 180), Some(50));
        assert_eq!(state.project(&v, bounds, [20, 0], 11, 180), None);
        assert_eq!(state.project(&v, bounds, [20, 50], 11, 400), None);
        assert_eq!(
            state.project(&v, [1, -20, 400, 290], [20, 50], 11, 180),
            None
        );
        let mut c = Some(state.mount(
            bounds,
            Target {
                node_y: -100,
                ..hit
            },
        ));
        assert_eq!(state.project(&v, bounds, [20, 50], 11, 180), None);
        assert_eq!(
            state.project(c.as_ref().unwrap(), bounds, [20, 50], 11, 180),
            Some(0)
        );
        state.retire(&mut c);
        assert!(c.is_none());
        assert_eq!(state.project(&v, bounds, [20, 50], 11, 180), None);
    }
}
