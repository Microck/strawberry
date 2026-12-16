//! Directional spike strips, separate from solid collision.

use crate::{
    locomotion::NormalLocomotion,
    map::Node,
    room_collision::{coord, SolidRect},
    terrain::TerrainError,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Points {
    Up,
    Down,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Anchor {
    Falling(usize),
    SwitchGate,
    Zip {
        index: usize,
        block_home: [i32; 2],
        strip_home: [i64; 2],
    },
    Arrow {
        index: usize,
        block_home: [i32; 2],
        strip_home: [i64; 2],
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Strip {
    x: i64,
    y: i64,
    width: i64,
    height: i64,
    points: Points,
    anchor: Option<Anchor>,
    present: bool,
}

/// Ordinary map-authored spikes, including strips attached to moving solids.
#[derive(Debug, Default)]
pub struct SpikeField(Vec<Strip>);

impl SpikeField {
    /// Import strips in world space. Missing size denotes the single-tile default.
    pub fn from_room(room: &Node<'_>) -> Result<Self, TerrainError> {
        const BAD: TerrainError = TerrainError("invalid static spike geometry");
        let mut strips = Vec::new();
        for entity in room
            .children
            .iter()
            .filter(|n| n.name == "entities")
            .flat_map(|n| &n.children)
        {
            let points = match entity.name {
                "spikesUp" => Points::Up,
                "spikesDown" => Points::Down,
                "spikesLeft" => Points::Left,
                "spikesRight" => Points::Right,
                _ => continue,
            };
            let vertical = matches!(points, Points::Up | Points::Down);
            let dimension = if vertical { "width" } else { "height" };
            let length = if entity.attributes.iter().any(|(key, _)| *key == dimension) {
                i64::from(
                    coord(entity, dimension)
                        .filter(|n| (1..=16_384).contains(n))
                        .ok_or(BAD)?,
                )
            } else {
                8
            };
            let x = i64::from(coord(room, "x").ok_or(BAD)?)
                + i64::from(coord(entity, "x").ok_or(BAD)?)
                - if points == Points::Left { 3 } else { 0 };
            let y = i64::from(coord(room, "y").ok_or(BAD)?)
                + i64::from(coord(entity, "y").ok_or(BAD)?)
                - if points == Points::Up { 3 } else { 0 };
            let (width, height) = if vertical { (length, 3) } else { (3, length) };
            strips.push(Strip {
                x,
                y,
                width,
                height,
                points,
                anchor: None,
                present: true,
            });
        }
        Ok(Self(strips))
    }

    pub(crate) fn attach_to_falling(&mut self, solids: &[Option<SolidRect>], origin: [i32; 2]) {
        self.attach(
            solids
                .iter()
                .enumerate()
                .filter_map(|(i, r)| r.map(|r| (i, r))),
            origin,
            |i, _, _| Anchor::Falling(i),
        );
    }

    pub(crate) fn attach_to_arrows(
        &mut self,
        solids: impl Iterator<Item = (usize, SolidRect)> + Clone,
        origin: [i32; 2],
    ) {
        self.attach(solids, origin, |index, rect, strip| Anchor::Arrow {
            index,
            block_home: [rect.left, rect.top],
            strip_home: [strip.x, strip.y],
        });
    }

    pub(crate) fn attach_to_switch_gate(&mut self, home: SolidRect, origin: [i32; 2]) {
        self.attach(std::iter::once((0, home)), origin, |_, _, _| {
            Anchor::SwitchGate
        });
    }

    pub(crate) fn move_switch_gate(&mut self, dx: i32, dy: i32) {
        for strip in &mut self.0 {
            if strip.anchor == Some(Anchor::SwitchGate) {
                strip.x += i64::from(dx);
                strip.y += i64::from(dy);
            }
        }
    }

    fn attach(
        &mut self,
        solids: impl Iterator<Item = (usize, SolidRect)> + Clone,
        origin: [i32; 2],
        mount: impl Fn(usize, SolidRect, Strip) -> Anchor,
    ) {
        let [ox, oy] = origin.map(i64::from);
        for strip in &mut self.0 {
            if strip.anchor.is_some() {
                continue;
            }
            let mut candidates = solids.clone().filter(|(_, rect)| {
                let (l, t, r, b) = (
                    ox + i64::from(rect.left),
                    oy + i64::from(rect.top),
                    ox + i64::from(rect.right),
                    oy + i64::from(rect.bottom),
                );
                let x = strip.x;
                let y = strip.y;
                let right = x + strip.width;
                let bottom = y + strip.height;
                match strip.points {
                    Points::Up => bottom == t && x >= l && right <= r,
                    Points::Down => y == b && x >= l && right <= r,
                    Points::Left => right == l && y >= t && bottom <= b,
                    Points::Right => x == r && y >= t && bottom <= b,
                }
            });
            if let Some((index, rect)) = candidates.next() {
                if candidates.next().is_none() {
                    strip.anchor = Some(mount(index, rect, *strip));
                }
            }
        }
    }

    pub(crate) fn move_falling(&mut self, index: usize, delta: i32, present: bool) {
        for s in &mut self.0 {
            if s.anchor == Some(Anchor::Falling(index)) {
                s.y += i64::from(delta);
                s.present = present;
            }
        }
    }

    pub(crate) fn attach_zip_top(
        &mut self,
        index: usize,
        rect: SolidRect,
        origin: [i32; 2],
    ) -> bool {
        let home = [rect.left, rect.top];
        let [ox, oy] = origin.map(i64::from);
        let x = ox + i64::from(rect.left);
        let top = oy + i64::from(rect.top);
        let width = i64::from(rect.right) - i64::from(rect.left);
        let matches = |s: &Strip| {
            let at = match s.anchor {
                Some(Anchor::Zip {
                    index: i,
                    block_home,
                    strip_home,
                }) if i == index && block_home == home => strip_home,
                _ => [s.x, s.y],
            };
            s.points == Points::Up && at[0] == x && at[1] + s.height == top && s.width == width
        };
        let mut candidates = self.0.iter_mut().filter(|s| matches(s));
        let Some(strip) = candidates.next() else {
            return false;
        };
        let anchor = Anchor::Zip {
            index,
            block_home: home,
            strip_home: [x, top - strip.height],
        };
        if candidates.next().is_some() || strip.anchor.is_some_and(|prior| prior != anchor) {
            return false;
        }
        strip.anchor = Some(anchor);
        strip.x = x;
        strip.y = top - strip.height;
        strip.present = true;
        true
    }

    pub(crate) fn position_zip(&mut self, current: &[Option<SolidRect>]) {
        for s in &mut self.0 {
            let Some(Anchor::Zip {
                index,
                block_home,
                strip_home,
            }) = s.anchor
            else {
                continue;
            };
            if let Some(r) = current.get(index).copied().flatten() {
                s.x = strip_home[0] + i64::from(r.left) - i64::from(block_home[0]);
                s.y = strip_home[1] + i64::from(r.top) - i64::from(block_home[1]);
                s.present = true;
            } else {
                s.present = false;
            }
        }
    }

    pub(crate) fn position_arrow(&mut self, block: usize, current: Option<SolidRect>) {
        for s in &mut self.0 {
            let Some(Anchor::Arrow {
                index,
                block_home,
                strip_home,
            }) = s.anchor
            else {
                continue;
            };
            if index != block {
                continue;
            }
            s.present = current.is_some();
            if let Some(r) = current {
                s.x = strip_home[0] + i64::from(r.left) - i64::from(block_home[0]);
                s.y = strip_home[1] + i64::from(r.top) - i64::from(block_home[1]);
            }
        }
    }

    pub fn rectangles(&self) -> impl Iterator<Item = [i64; 4]> + '_ {
        self.0.iter().filter(|strip| strip.present).map(|strip| {
            [
                strip.x,
                strip.y,
                strip.x + strip.width,
                strip.y + strip.height,
            ]
        })
    }

    /// A projected standing body can shorten an upward-dash wall probe.
    /// This is a geometry check, not the velocity-dependent damage test.
    pub(crate) fn faces_wall_probe(&self, x: i32, y: i32, side: i32) -> bool {
        let x = i64::from(x);
        let y = i64::from(y);
        let facing = if side > 0 {
            Points::Left
        } else {
            Points::Right
        };
        self.0.iter().any(|strip| {
            strip.present
                && strip.points == facing
                && x + 4 > strip.x
                && x - 4 < strip.x + strip.width
                && y > strip.y
                && y - 11 < strip.y + strip.height
        })
    }

    /// Check the ordinary hurtbox at the final integer actor position.
    /// The hurtbox ends two pixels above the standing or crouching feet.
    pub fn touches(&self, actor: NormalLocomotion, crouched: bool) -> bool {
        let x = i64::from(actor.horizontal.position());
        let y = i64::from(actor.vertical.axis.position());
        let left = x - 4;
        let right = x + 4;
        let top = y - if crouched { 6 } else { 11 };
        let bottom = y - 2;
        self.0.iter().filter(|strip| strip.present).any(|strip| {
            let base = strip.y + strip.height;
            if right <= strip.x || left >= strip.x + strip.width || bottom <= strip.y || top >= base
            {
                return false;
            }
            match strip.points {
                Points::Up => actor.vertical.speed >= 0.0 && bottom <= base,
                Points::Down => actor.vertical.speed <= 0.0,
                Points::Left => actor.horizontal_speed >= 0.0,
                Points::Right => actor.horizontal_speed <= 0.0,
            }
        })
    }
}

#[derive(Clone, Copy, Debug)]
enum Tendril {
    Dormant,
    Waiting(f32),
    Rising(f32),
    Extended,
}

/// Resort trigger spikes arm in four-pixel segments. A player still
/// overlapping a segment or its neighbor postpones its extension.
#[derive(Clone, Debug)]
pub(crate) struct TriggerStrip {
    rect: [i64; 4],
    points: Points,
    tendrils: Vec<Tendril>,
}

impl TriggerStrip {
    pub fn from_room(room: &Node<'_>) -> Result<Vec<Self>, TerrainError> {
        const BAD: TerrainError = TerrainError("invalid trigger spike geometry");
        let mut strips = Vec::new();
        let mut count = 0;
        for node in room
            .children
            .iter()
            .filter(|n| n.name == "entities")
            .flat_map(|group| &group.children)
        {
            let points = match node.name {
                "triggerSpikesUp" => Points::Up,
                "triggerSpikesDown" => Points::Down,
                "triggerSpikesLeft" => Points::Left,
                "triggerSpikesRight" => Points::Right,
                _ => continue,
            };
            let vertical = matches!(points, Points::Up | Points::Down);
            let length = coord(node, if vertical { "width" } else { "height" })
                .filter(|&n| (4..=16_384).contains(&n) && n % 4 == 0)
                .ok_or(BAD)?;
            let x =
                i64::from(coord(room, "x").ok_or(BAD)?) + i64::from(coord(node, "x").ok_or(BAD)?);
            let y =
                i64::from(coord(room, "y").ok_or(BAD)?) + i64::from(coord(node, "y").ok_or(BAD)?);
            let len = i64::from(length);
            let rect = match points {
                Points::Up => [x, y - 4, x + len, y],
                Points::Down => [x, y, x + len, y + 4],
                Points::Left => [x - 4, y, x, y + len],
                Points::Right => [x, y, x + 4, y + len],
            };
            count += length / 4;
            if count > 16_384 {
                return Err(BAD);
            }
            strips.push(Self {
                rect,
                points,
                tendrils: vec![Tendril::Dormant; (length / 4) as usize],
            });
        }
        Ok(strips)
    }

    fn contact(&self, actor: NormalLocomotion, height: i32, hurtbox: bool) -> Option<(i64, i64)> {
        let x = i64::from(actor.horizontal.position());
        let y = i64::from(actor.vertical.axis.position());
        let (left, top, right, bottom) = (
            x - 4,
            y - i64::from(height),
            x + 4,
            y - if hurtbox { 2 } else { 0 },
        );
        let [l, t, r, b] = self.rect;
        if left >= r || top >= b || right <= l || bottom <= t {
            return None;
        }
        match self.points {
            Points::Up if actor.vertical.speed >= 0.0 => Some(((left - l) / 4, (right - l) / 4)),
            Points::Down if actor.vertical.speed <= 0.0 => Some(((left - l) / 4, (right - l) / 4)),
            Points::Left if actor.horizontal_speed >= 0.0 => {
                Some(((top - t) / 4, (bottom - t) / 4))
            }
            Points::Right if actor.horizontal_speed <= 0.0 => {
                Some(((top - t) / 4, (bottom - t) / 4))
            }
            _ => None,
        }
    }

    pub fn advance(&mut self, actor: NormalLocomotion, height: i32, dt: f32) {
        let overlap = self.contact(actor, height, false);
        for (i, segment) in self.tendrils.iter_mut().enumerate() {
            let index = i as i64;
            *segment = match *segment {
                Tendril::Waiting(left) if left > dt => Tendril::Waiting(left - dt),
                Tendril::Waiting(_)
                    if overlap.is_some_and(|(lo, hi)| lo <= index + 1 && hi >= index - 1) =>
                {
                    Tendril::Waiting(0.05)
                }
                Tendril::Waiting(_) => Tendril::Rising(0.0),
                Tendril::Rising(extent) if extent + 8.0 * dt < 1.0 => {
                    Tendril::Rising(extent + 8.0 * dt)
                }
                Tendril::Rising(_) => Tendril::Extended,
                _ => *segment,
            };
        }
    }

    pub fn touch(&mut self, actor: NormalLocomotion, height: i32) -> bool {
        let Some((lo, hi)) = self.contact(actor, height, true) else {
            return false;
        };
        let lo = lo.max(0);
        let hi = hi.min(self.tendrils.len() as i64 - 1);
        for index in lo..=hi {
            let segment = &mut self.tendrils[index as usize];
            match segment {
                Tendril::Dormant => *segment = Tendril::Waiting(0.4),
                Tendril::Extended => return true,
                _ => {}
            }
        }
        false
    }

    pub fn markers(&self) -> impl Iterator<Item = ([i64; 4], u8)> + '_ {
        self.tendrils.iter().enumerate().map(|(i, segment)| {
            let [l, t, r, b] = self.rect;
            let offset = i as i64 * 4;
            let stage = match segment {
                Tendril::Dormant => 0,
                Tendril::Waiting(_) => 1,
                Tendril::Rising(_) => 2,
                Tendril::Extended => 3,
            };
            let rect = match self.points {
                Points::Up | Points::Down => [l + offset, t, l + offset + 4, b],
                Points::Left | Points::Right => [l, t + offset, r, t + offset + 4],
            };
            (rect, stage)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{movement::PixelAxis, vertical::NormalVertical};

    #[test]
    fn zip_top_is_unique_absolute_and_shared_by_damage_and_render() {
        let home = SolidRect {
            left: 20,
            top: 20,
            right: 36,
            bottom: 32,
        };
        let moved = SolidRect {
            left: 60,
            right: 76,
            ..home
        };
        let strip = Strip {
            x: 20,
            y: 17,
            width: 16,
            height: 3,
            points: Points::Up,
            anchor: None,
            present: true,
        };
        let sibling = Strip { x: 80, ..strip };
        let mut field = SpikeField(vec![strip, sibling]);
        assert!(field.attach_zip_top(1, home, [0, 0]));
        let drop = |x| {
            let mut a = actor(x, 0.0);
            a.vertical.speed = 60.0;
            a.vertical.axis = PixelAxis::new(21);
            a
        };
        assert!(field.touches(drop(25), false));
        for _ in 0..2 {
            field.position_zip(&[None, Some(moved)]);
            assert_eq!(
                field.rectangles().collect::<Vec<_>>(),
                [[60, 17, 76, 20], [80, 17, 96, 20]]
            );
            assert!(!field.touches(drop(25), false));
            assert!(field.touches(drop(65), false));
            assert!(field.touches(drop(85), false));
        }
        field.position_zip(&[]);
        assert_eq!(field.rectangles().collect::<Vec<_>>(), [[80, 17, 96, 20]]);
        assert!(field.attach_zip_top(1, home, [0, 0]));
        assert!(field.touches(drop(25), false));
        let mut duplicate = SpikeField(vec![strip, strip]);
        assert!(!duplicate.attach_zip_top(1, home, [0, 0]));
        assert!(duplicate.0.iter().all(|s| s.anchor.is_none()));
        let mut contested = SpikeField(vec![Strip {
            anchor: Some(Anchor::SwitchGate),
            ..strip
        }]);
        assert!(!contested.attach_zip_top(1, home, [0, 0]));
        assert_eq!(contested.0[0].anchor, Some(Anchor::SwitchGate));
    }

    #[test]
    fn switch_gate_moves_only_spikes_mounted_flush_on_its_four_faces() {
        let home = SolidRect {
            left: 20,
            top: 30,
            right: 36,
            bottom: 46,
        };
        let face = |x, y, width, height, points| Strip {
            x,
            y,
            width,
            height,
            points,
            anchor: None,
            present: true,
        };
        let mut field = SpikeField(vec![
            face(120, 227, 16, 3, Points::Up),
            face(120, 246, 16, 3, Points::Down),
            face(117, 230, 3, 16, Points::Left),
            face(136, 230, 3, 16, Points::Right),
            face(136, 249, 3, 16, Points::Right),
        ]);
        field.attach_to_switch_gate(home, [100, 200]);
        field.move_switch_gate(14, -5);
        field.move_switch_gate(3, 6);
        assert_eq!(
            field.rectangles().collect::<Vec<_>>(),
            vec![
                [137, 228, 153, 231],
                [137, 247, 153, 250],
                [134, 231, 137, 247],
                [153, 231, 156, 247],
                [136, 249, 139, 265],
            ]
        );
    }

    fn actor(x: i32, speed: f32) -> NormalLocomotion {
        NormalLocomotion {
            horizontal: PixelAxis::new(x),
            horizontal_speed: speed,
            vertical: NormalVertical::new(PixelAxis::new(19), 0.0),
        }
    }

    #[test]
    fn trigger_spikes_wait_for_clearance_and_only_full_extension_kills() {
        let dt = crate::room_run::REFERENCE_DT;
        let mut strip = TriggerStrip {
            rect: [16, 0, 20, 32],
            points: Points::Left,
            tendrils: vec![Tendril::Dormant; 8],
        };
        assert!(!strip.touch(actor(16, -25.0), 11));
        assert!(strip.markers().all(|(_, state)| state == 0));
        assert!(!strip.touch(actor(16, 0.0), 11));
        assert_eq!(strip.markers().filter(|(_, s)| *s == 1).count(), 3);
        for _ in 0..52 {
            strip.advance(actor(16, 0.0), 11, dt);
            assert!(!strip.touch(actor(16, 0.0), 11));
        }
        for _ in 0..12 {
            strip.advance(actor(8, 0.0), 11, dt);
        }
        assert_eq!(strip.markers().filter(|(_, s)| *s == 3).count(), 3);
        assert!(strip.touch(actor(16, 0.0), 11));
        assert!(!strip.touch(actor(16, -25.0), 11));
    }
}
