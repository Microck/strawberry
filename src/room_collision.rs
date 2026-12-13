//! Room-local authored solids and stationary one-way platforms.

use std::cell::Cell;

use crate::{
    bridge::{BridgeEvent, PlankClock},
    cloud::Cloud,
    crumble::CrumbleBlock,
    locomotion::CollisionProbe,
    map::{Node, Value},
    resort_clutter::SinkingShelf,
    terrain::{RoomTerrain, TerrainError},
    travel_platform::TravelPlatform,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SolidRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl SolidRect {
    pub fn overlaps(self, left: i32, top: i32, right: i32, bottom: i32) -> bool {
        left < self.right && self.left < right && top < self.bottom && self.top < bottom
    }

    pub fn supports(self, x: i32, feet: i32) -> bool {
        feet == self.top
            && i64::from(x) - 4 < i64::from(self.right)
            && i64::from(x) + 4 > i64::from(self.left)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Platform {
    left: i32,
    right: i32,
    top: i32,
    collidable: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DashBlock {
    pub rect: SolidRect,
    can_dash: bool,
    pub persistent_id: Option<i32>,
    pub intact: bool,
}

impl DashBlock {
    pub(crate) fn read_room_blocks(room: &Node<'_>) -> Result<Vec<Self>, TerrainError> {
        const BAD: TerrainError = TerrainError("invalid dash block geometry or flags");
        let mut ids = std::collections::BTreeSet::new();
        room.children
            .iter()
            .filter(|n| n.name == "entities")
            .flat_map(|n| &n.children)
            .filter(|n| n.name == "dashBlock")
            .map(|n| {
                let left = coord(n, "x").ok_or(BAD)?;
                let top = coord(n, "y").ok_or(BAD)?;
                let right = coord(n, "width")
                    .filter(|w| (1..=16_384).contains(w))
                    .and_then(|w| left.checked_add(w))
                    .ok_or(BAD)?;
                let bottom = coord(n, "height")
                    .filter(|h| (1..=16_384).contains(h))
                    .and_then(|h| top.checked_add(h))
                    .ok_or(BAD)?;
                let can_dash = match n.attributes.iter().find(|(k, _)| *k == "canDash") {
                    None => true,
                    Some((_, Value::Bool(v))) => *v,
                    _ => return Err(BAD),
                };
                let persistent_id = match n.attributes.iter().find(|(k, _)| *k == "permanent") {
                    None | Some((_, Value::Bool(false))) => None,
                    Some((_, Value::Bool(true))) => Some(
                        coord(n, "id")
                            .filter(|&id| id >= 0 && ids.insert(id))
                            .ok_or(TerrainError("missing or duplicate permanent dash block id"))?,
                    ),
                    _ => return Err(BAD),
                };
                Ok(Self {
                    persistent_id,
                    rect: SolidRect {
                        left,
                        top,
                        right,
                        bottom,
                    },
                    can_dash,
                    intact: true,
                })
            })
            .collect()
    }
}

#[derive(Debug, PartialEq, Eq)]
struct BridgeLayout {
    origin: i32,
    width: i32,
    start: usize,
    end: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DreamRect {
    pub body: SolidRect,
    pub has_path: bool,
    pub collidable: bool,
}

#[derive(Debug, PartialEq, Eq)]
struct ReflectionCrushContact {
    rect: SolidRect,
    right_attack: Cell<u8>,
    struck: Cell<bool>,
    rebound: Cell<bool>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct RoomCollision {
    pub terrain: RoomTerrain,
    platforms: Vec<Platform>,
    bridges: Vec<BridgeLayout>,
    ending_roofs: Vec<SolidRect>,
    fixed_bridge_solids: Vec<SolidRect>,
    pub(crate) core_closed_slabs: Option<[SolidRect; 2]>,
    pub(crate) zip_solids: Vec<Option<SolidRect>>,
    pub(crate) switch_solid: Option<SolidRect>,
    pub(crate) lock_solids: Vec<Option<SolidRect>>,
    pub(crate) ridge_mover_solids: Vec<Option<SolidRect>>,
    pub(crate) temple_passage_solids: [Option<SolidRect>; 4],
    pub(crate) swap_solids: Vec<Option<SolidRect>>,
    pub(crate) ridge_solids: Vec<Option<SolidRect>>,
    pub(crate) lobby_solid: Option<SolidRect>,
    pub(crate) gondola_solid: Option<SolidRect>,
    pub(crate) clutter_solids: Vec<SolidRect>,
    pub(crate) falling_solids: Vec<Option<SolidRect>>,
    pub(crate) crumbles: Option<Vec<CrumbleBlock>>,
    pub(crate) dash_blocks: Option<Vec<DashBlock>>,
    reflection_crush: Option<ReflectionCrushContact>,
    pub(crate) dormant_dreams: Option<Vec<DreamRect>>,
}

pub(crate) struct BridgeSimulation(Vec<PlankClock>);

impl BridgeSimulation {
    pub(crate) fn advance(
        &mut self,
        collision: &mut RoomCollision,
        x: Option<f32>,
        dt: f32,
        mut sample: impl FnMut(f32, f32) -> f32,
    ) -> Vec<(usize, BridgeEvent)> {
        let mut events = Vec::new();
        for (bridge, (clock, layout)) in self.0.iter_mut().zip(&collision.bridges).enumerate() {
            for event in clock.step(x, dt, &mut sample) {
                if let BridgeEvent::Released(tile) = event {
                    if let Some(plank) = collision.platforms[layout.start..layout.end].get_mut(tile)
                    {
                        plank.collidable = false;
                    }
                }
                events.push((bridge, event));
            }
        }
        events
    }
}

pub(crate) fn coord(node: &Node<'_>, name: &str) -> Option<i32> {
    match &node.attributes.iter().find(|(k, _)| *k == name)?.1 {
        Value::Byte(n) => Some((*n).into()),
        Value::Short(n) => Some((*n).into()),
        Value::Int(n) => Some(*n),
        _ => None,
    }
}

/// Reconstruct only the bridge's intact one-way spans. Artwork variants
/// have identical spans; the two wider posts repeat on a fixed cadence.
fn append_intact_bridge(
    entity: &Node<'_>,
    platforms: &mut Vec<Platform>,
) -> Result<BridgeLayout, TerrainError> {
    const BAD: TerrainError = TerrainError("invalid intact bridge geometry");
    let origin = coord(entity, "x").ok_or(BAD)?;
    let mut left = origin;
    let top = coord(entity, "y").ok_or(BAD)?;
    let width = coord(entity, "width")
        .filter(|w| (1..=16_384).contains(w))
        .ok_or(BAD)?;
    let end = left.checked_add(width).ok_or(BAD)?;
    let mut nodes = entity.children.iter().filter(|n| n.name == "node");
    let gap_start = nodes.next().and_then(|n| coord(n, "x")).ok_or(BAD)?;
    let gap_end = nodes.next().and_then(|n| coord(n, "x")).ok_or(BAD)?;
    if nodes.next().is_some() || gap_end < gap_start {
        return Err(BAD);
    }

    let mut plank = 0;
    let start = platforms.len();
    while left < end {
        let span = if matches!(plank % 11, 0 | 9) { 16 } else { 8 };
        let right = left.checked_add(span).ok_or(BAD)?;
        if left < gap_start || left >= gap_end {
            if platforms.len() >= 16_384 {
                return Err(TerrainError("too many one-way spans"));
            }
            platforms.push(Platform {
                left,
                right,
                top,
                collidable: true,
            });
        }
        left = right;
        plank += 1;
    }
    Ok(BridgeLayout {
        origin,
        width,
        start,
        end: platforms.len(),
    })
}

impl RoomCollision {
    /// Read authored terrain, selected solid entities, and intact one-way platforms.
    /// Bridge collapse and neighboring rooms are not loaded here.
    pub fn from_room(room: &Node<'_>) -> Result<Self, TerrainError> {
        let terrain = RoomTerrain::from_room(room)?;
        let mut platforms = Vec::new();
        let mut bridges = Vec::new();
        let mut ending_roofs = Vec::new();
        let mut fixed_bridge_solids = Vec::new();
        for entity in room
            .children
            .iter()
            .filter(|n| n.name == "entities")
            .flat_map(|n| n.children.iter())
        {
            if entity.name == "bridge" {
                let bridge = append_intact_bridge(entity, &mut platforms)?;
                if bridge.start != bridge.end {
                    bridges.push(bridge);
                }
                continue;
            }
            if entity.name == "bridgeFixed" {
                const BAD: TerrainError = TerrainError("invalid fixed bridge geometry");
                let left = coord(entity, "x").ok_or(BAD)?;
                let top = coord(entity, "y").ok_or(BAD)?;
                let right = coord(entity, "width")
                    .filter(|&w| w > 0)
                    .and_then(|w| left.checked_add(w))
                    .ok_or(BAD)?;
                // Distinct from the moving one-way planks: the fixed span
                // is solid on all faces and never enters a collapse clock.
                fixed_bridge_solids.push(SolidRect {
                    left,
                    top,
                    right,
                    bottom: top.checked_add(8).ok_or(BAD)?,
                });
                continue;
            }
            if entity.name == "resortRoofEnding" {
                const BAD: TerrainError = TerrainError("invalid Resort ending roof geometry");
                let left = coord(entity, "x").ok_or(BAD)?;
                let top = coord(entity, "y").ok_or(BAD)?;
                let right = coord(entity, "width")
                    .filter(|&w| w > 0)
                    .and_then(|w| left.checked_add(w))
                    .ok_or(BAD)?;
                ending_roofs.push(SolidRect {
                    left,
                    top,
                    right,
                    bottom: top.checked_add(2).ok_or(BAD)?,
                });
                continue;
            }
            if entity.name != "jumpThru" {
                continue;
            }
            let left = coord(entity, "x").ok_or(TerrainError("invalid one-way X"))?;
            let top = coord(entity, "y").ok_or(TerrainError("invalid one-way Y"))?;
            let right = coord(entity, "width")
                .filter(|&w| w > 0)
                .and_then(|w| left.checked_add(w))
                .ok_or(TerrainError("invalid one-way width"))?;
            platforms.push(Platform {
                left,
                right,
                top,
                collidable: true,
            });
        }
        Ok(Self {
            terrain,
            platforms,
            bridges,
            ending_roofs,
            fixed_bridge_solids,
            core_closed_slabs: None,
            zip_solids: Vec::new(),
            falling_solids: Vec::new(),
            switch_solid: None,
            lock_solids: Vec::new(),
            ridge_solids: Vec::new(),
            ridge_mover_solids: Vec::new(),
            temple_passage_solids: [None; 4],
            swap_solids: Vec::new(),
            lobby_solid: None,
            gondola_solid: None,
            clutter_solids: Vec::new(),
            crumbles: None,
            dash_blocks: None,
            reflection_crush: None,
            dormant_dreams: None,
        })
    }

    pub(crate) fn register_reflection_crush(
        &mut self,
        map: &str,
        name: &str,
        room: &Node<'_>,
    ) -> Result<(), TerrainError> {
        if (map, name) != ("6-Reflection", "lvl_00") {
            return Ok(());
        }
        const BAD: TerrainError = TerrainError("invalid staged Reflection crush face");
        let mut blocks = room
            .children
            .iter()
            .filter(|section| section.name == "entities")
            .flat_map(|section| &section.children)
            .filter(|entity| entity.name == "crushBlock" && coord(entity, "id") == Some(32));
        let Some(block) = blocks.next() else {
            return Ok(());
        };
        if blocks.next().is_some()
            || !block.attributes.iter().any(|(key, value)| {
                *key == "axes" && matches!(value, Value::Text(axes) if axes == "Both")
            })
            || block
                .attributes
                .iter()
                .any(|(key, value)| *key == "chillout" && !matches!(value, Value::Bool(false)))
        {
            return Err(BAD);
        }
        let left = coord(block, "x").ok_or(BAD)?;
        let top = coord(block, "y").ok_or(BAD)?;
        if coord(block, "width") != Some(32) || coord(block, "height") != Some(32) {
            return Err(BAD);
        }
        self.reflection_crush = Some(ReflectionCrushContact {
            rect: SolidRect {
                left,
                top,
                right: left.checked_add(32).ok_or(BAD)?,
                bottom: top.checked_add(32).ok_or(BAD)?,
            },
            right_attack: Cell::new(0),
            struck: Cell::new(false),
            rebound: Cell::new(false),
        });
        Ok(())
    }

    // The standalone Reflection preview moves the very same body that
    // accepted the attack. All other uses keep the staged face stationary.
    pub(crate) fn reflection_body(&self) -> Option<(SolidRect, bool)> {
        let block = self.reflection_crush.as_ref()?;
        Some((block.rect, block.struck.get()))
    }

    pub(crate) fn reflection_barriers(&self) -> Option<&[DashBlock; 2]> {
        let blocks: &[DashBlock; 2] = self.dash_blocks.as_deref()?.try_into().ok()?;
        blocks
            .iter()
            .all(|b| !b.can_dash && b.persistent_id.is_none())
            .then_some(blocks)
    }

    pub(crate) fn reflection_wall(&self, body: SolidRect) -> bool {
        self.other_solid_at(body.left, body.top, body.right, body.bottom)
    }

    pub(crate) fn commit_reflection_travel(
        &mut self,
        body: SolidRect,
        broken: Option<usize>,
    ) -> Option<()> {
        let block = self.reflection_crush.as_mut()?;
        if !block.struck.get() {
            return None;
        }
        if let Some(index) = broken {
            let barrier = self.dash_blocks.as_mut()?.get_mut(index)?;
            if !barrier.intact
                || barrier.can_dash
                || barrier.persistent_id.is_some()
                || !barrier
                    .rect
                    .overlaps(body.left, body.top, body.right, body.bottom)
            {
                return None;
            }
            barrier.intact = false;
        }
        block.rect = body;
        Some(())
    }

    pub(crate) fn arm_reflection_attack(&self, right: bool) {
        if let Some(block) = &self.reflection_crush {
            // Fixed-step staging: the distinct 0.3s attack survives
            // ordinary dash motion. Count only live, non-frozen updates.
            block.right_attack.set(if right { 18 } else { 0 });
        }
    }

    pub(crate) fn age_reflection_attack(&self) {
        if let Some(block) = &self.reflection_crush {
            block
                .right_attack
                .set(block.right_attack.get().saturating_sub(1));
        }
    }

    pub(crate) fn can_reflect_from_crush(&self, x: i32, y: i32) -> bool {
        let Some(block) = &self.reflection_crush else {
            return false;
        };
        let (Some(left), Some(top), Some(right)) =
            (x.checked_sub(4), y.checked_sub(11), x.checked_add(4))
        else {
            return false;
        };
        block.right_attack.get() > 0
            && !block.struck.get()
            && right.checked_sub(1) == Some(block.rect.left)
            && block.rect.overlaps(left, top, right, y)
            && !self.other_solid_at(left, top, right, y)
            && self.dash_block_at(left, top, right, y).is_none()
    }

    pub(crate) fn commit_reflection_rebound(&self) {
        if let Some(block) = &self.reflection_crush {
            block.right_attack.set(0);
            block.struck.set(true);
            block.rebound.set(true);
        }
    }

    pub(crate) fn take_reflection_rebound(&self) -> bool {
        self.reflection_crush
            .as_ref()
            .is_some_and(|block| block.rebound.replace(false))
    }

    pub(crate) fn bridge_simulation(&self) -> Result<BridgeSimulation, TerrainError> {
        self.bridges
            .iter()
            .map(|layout| {
                PlankClock::new(
                    layout.origin as f32,
                    layout.width as f32,
                    self.platforms[layout.start..layout.end]
                        .iter()
                        .map(|p| p.left as f32)
                        .collect(),
                )
                .ok_or(TerrainError("invalid bridge simulation coordinates"))
            })
            .collect::<Result<Vec<_>, _>>()
            .map(BridgeSimulation)
    }

    pub fn one_way_spans(&self) -> impl Iterator<Item = (i32, i32, i32)> + '_ {
        self.platforms
            .iter()
            .filter(|p| p.collidable)
            .map(|p| (p.left, p.right, p.top))
    }

    pub fn one_way_count(&self) -> usize {
        self.one_way_spans().count()
    }

    pub(crate) fn load_clouds(
        &mut self,
        room: &Node<'_>,
        manual_lift_origin: Option<[i32; 2]>,
    ) -> Result<Vec<Cloud>, TerrainError> {
        const BAD: TerrainError = TerrainError("invalid cloud geometry");
        let mut clouds = Vec::new();
        let mut lift_slot = None;
        let mut ambiguous_lift_origin = false;
        for node in room
            .children
            .iter()
            .filter(|n| n.name == "entities")
            .flat_map(|group| &group.children)
            .filter(|n| n.name == "cloud")
        {
            let center = coord(node, "x").ok_or(BAD)?;
            let top = coord(node, "y").ok_or(BAD)?;
            if clouds.len() >= 256 {
                return Err(BAD);
            }
            let fragile = node
                .attributes
                .iter()
                .any(|(key, value)| *key == "fragile" && matches!(value, Value::Bool(true)));
            if manual_lift_origin == Some([center, top]) {
                ambiguous_lift_origin |= lift_slot.replace(clouds.len()).is_some();
            }
            clouds.push(Cloud::new(self.platforms.len(), top, fragile));
            self.platforms.push(Platform {
                left: center.checked_sub(16).ok_or(BAD)?,
                right: center.checked_add(16).ok_or(BAD)?,
                top,
                collidable: true,
            });
        }
        if let Some(slot) = lift_slot.filter(|_| !ambiguous_lift_origin) {
            clouds[slot].enable_manual_lift();
        }
        Ok(clouds)
    }

    pub(crate) fn load_travel_platforms(
        &mut self,
        room: &Node<'_>,
    ) -> Result<Vec<TravelPlatform>, TerrainError> {
        const BAD: TerrainError = TerrainError("invalid moving platform geometry");
        let mut motors = Vec::new();
        for node in room
            .children
            .iter()
            .filter(|n| n.name == "entities")
            .flat_map(|group| &group.children)
            .filter(|n| n.name == "movingPlatform")
        {
            let left = coord(node, "x").ok_or(BAD)?;
            let top = coord(node, "y").ok_or(BAD)?;
            let width = coord(node, "width")
                .filter(|v| (1..=16_384).contains(v))
                .ok_or(BAD)?;
            let mut end = node.children.iter().filter(|n| n.name == "node");
            let target = end.next().ok_or(BAD)?;
            let to = [
                coord(target, "x").ok_or(BAD)?,
                coord(target, "y").ok_or(BAD)?,
            ];
            if motors.len() >= 256 || end.next().is_some() || to[0].checked_add(width).is_none() {
                return Err(BAD);
            }
            motors.push(TravelPlatform::new(self.platforms.len(), [left, top], to).ok_or(BAD)?);
            self.platforms.push(Platform {
                left,
                top,
                right: left.checked_add(width).ok_or(BAD)?,
                collidable: true,
            });
        }
        Ok(motors)
    }

    pub(crate) fn move_span(&mut self, slot: usize, x: i32, y: i32) -> Option<[i32; 2]> {
        let p = &mut self.platforms[slot];
        let dx = x.checked_sub(p.left)?;
        let dy = y.checked_sub(p.top)?;
        p.right = p.right.checked_add(dx)?;
        p.left = x;
        p.top = y;
        Some([dx, dy])
    }

    pub(crate) fn mount_resort_c_first_shelf(
        &mut self,
        [left, top, width]: [i32; 3],
    ) -> Result<SinkingShelf, TerrainError> {
        const BAD: TerrainError = TerrainError("unqualified Resort C sinking shelf span");
        let right = left.checked_add(width).ok_or(BAD)?;
        if width <= 0
            || self
                .terrain
                .overlaps(left, top, right, top.checked_add(1).ok_or(BAD)?)
            || self
                .platforms
                .iter()
                .any(|p| p.left < right && left < p.right && p.top == top)
        {
            return Err(BAD);
        }
        let slot = self.platforms.len();
        self.platforms.push(Platform {
            left,
            right,
            top,
            collidable: true,
        });
        Ok(SinkingShelf::new(slot, top))
    }

    pub(crate) fn load_sinking_shelves(
        &mut self,
        room: &Node<'_>,
        replace_from: Option<usize>,
    ) -> Result<Vec<SinkingShelf>, TerrainError> {
        const BAD: TerrainError = TerrainError("invalid sinking shelf geometry");
        let first = replace_from.unwrap_or(self.platforms.len());
        let mut spans = Vec::new();
        for node in room
            .children
            .iter()
            .filter(|n| n.name == "entities")
            .flat_map(|group| &group.children)
            .filter(|n| n.name == "sinkingPlatform")
        {
            let left = coord(node, "x").ok_or(BAD)?;
            let top = coord(node, "y").ok_or(BAD)?;
            let right = coord(node, "width")
                .filter(|w| (1..=16_384).contains(w))
                .and_then(|w| left.checked_add(w))
                .ok_or(BAD)?;
            if spans.len() >= 256 {
                return Err(BAD);
            }
            spans.push(Platform {
                left,
                right,
                top,
                collidable: true,
            });
        }
        let shelves = spans
            .iter()
            .enumerate()
            .map(|(i, span)| SinkingShelf::new(first + i, span.top))
            .collect();
        self.platforms.truncate(first);
        self.platforms.extend(spans);
        Ok(shelves)
    }

    pub(crate) fn one_way_supports(&self, slot: usize, x: i32, feet: i32) -> bool {
        let p = self.platforms[slot];
        p.collidable
            && p.top == feet
            && i64::from(x) - 4 < i64::from(p.right)
            && i64::from(x) + 4 > i64::from(p.left)
    }

    pub(crate) fn move_one_way(&mut self, slot: usize, top: i32, solid: bool) -> i32 {
        let p = &mut self.platforms[slot];
        p.collidable = solid;
        top - std::mem::replace(&mut p.top, top)
    }

    pub(crate) fn has_bridge(&self) -> bool {
        !self.bridges.is_empty()
    }

    pub(crate) fn advance_crumbles(&mut self, actor: SolidRect) {
        let Some(blocks) = &mut self.crumbles else {
            return;
        };
        for i in 0..blocks.len() {
            let b = blocks[i];
            let rect = b.rect;
            let top =
                rect.top == actor.bottom && actor.left < rect.right && rect.left < actor.right;
            let occupied = !b.solid()
                && (rect.overlaps(actor.left, actor.top, actor.right, actor.bottom)
                    || self
                        .terrain
                        .overlaps(rect.left, rect.top, rect.right, rect.bottom)
                    || self
                        .zip_solids
                        .iter()
                        .flatten()
                        .any(|r| r.overlaps(rect.left, rect.top, rect.right, rect.bottom))
                    || blocks.iter().enumerate().any(|(j, other)| {
                        i != j
                            && other.solid()
                            && other
                                .rect
                                .overlaps(rect.left, rect.top, rect.right, rect.bottom)
                    }));
            blocks[i].step(top, occupied);
        }
    }

    /// Test the candidate position of the normal standing collider.
    /// Coordinates are room-local. For Ground/Down, the previous Y must be
    /// exactly one pixel above the candidate. A one-way platform stops the
    /// move only when the feet cross its top and overlap its span.
    pub fn blocks_standing(&self, probe: CollisionProbe, x: i32, y: i32) -> bool {
        self.blocks_posture(probe, x, y, false)
    }

    pub(crate) fn blocks_posture(
        &self,
        probe: CollisionProbe,
        x: i32,
        y: i32,
        crouched: bool,
    ) -> bool {
        let height = if crouched { 6 } else { 11 };
        let (Some(left), Some(top), Some(right)) =
            (x.checked_sub(4), y.checked_sub(height), x.checked_add(4))
        else {
            // Out-of-range positions are outside the supported coordinate space.
            return probe != CollisionProbe::OverlappingOneWay;
        };
        if probe == CollisionProbe::OverlappingOneWay {
            return self.platforms.iter().any(|p| {
                p.collidable
                    && left < p.right
                    && p.left < right
                    && i64::from(top) < i64::from(p.top) + 5
                    && p.top < y
            });
        }
        self.other_solid_at(left, top, right, y)
            || self
                .reflection_crush
                .as_ref()
                .is_some_and(|block| block.rect.overlaps(left, top, right, y))
            || self.dash_block_at(left, top, right, y).is_some()
            || (matches!(probe, CollisionProbe::Ground | CollisionProbe::Down)
                && self.platforms.iter().any(|p| {
                    p.collidable
                        && p.top.checked_add(1) == Some(y)
                        && left < p.right
                        && p.left < right
                }))
    }
    pub(crate) fn tile_blocks_posture(&self, x: i32, y: i32, crouched: bool) -> bool {
        let height = if crouched { 6 } else { 11 };
        let (Some(left), Some(top), Some(right)) =
            (x.checked_sub(4), y.checked_sub(height), x.checked_add(4))
        else {
            return false;
        };
        self.terrain.overlaps(left, top, right, y)
            || self.dormant_dream_blocks_posture(x, y, crouched)
    }

    pub(crate) fn dormant_dream_blocks_posture(&self, x: i32, y: i32, crouched: bool) -> bool {
        self.dream_posture(x, y, crouched, |_| true)
    }

    pub(crate) fn dream_flight_posture(
        &self,
        x: i32,
        y: i32,
        crouched: bool,
        active_paths: bool,
    ) -> bool {
        self.dream_posture(x, y, crouched, |d| active_paths || !d.has_path)
    }

    fn dream_posture(
        &self,
        x: i32,
        y: i32,
        crouched: bool,
        eligible: impl Fn(&DreamRect) -> bool,
    ) -> bool {
        let height = if crouched { 6 } else { 11 };
        let (Some(left), Some(top), Some(right)) =
            (x.checked_sub(4), y.checked_sub(height), x.checked_add(4))
        else {
            return false;
        };
        self.dormant_dreams
            .iter()
            .flatten()
            .any(|d| d.collidable && eligible(d) && d.body.overlaps(left, top, right, y))
    }

    pub(crate) fn non_dream_posture(
        &self,
        x: i32,
        y: i32,
        crouched: bool,
        active_paths: bool,
    ) -> bool {
        let height = if crouched { 6 } else { 11 };
        let (Some(left), Some(top), Some(right)) =
            (x.checked_sub(4), y.checked_sub(height), x.checked_add(4))
        else {
            return true;
        };
        self.non_dream_solid_at(left, top, right, y)
            || self.dash_block_at(left, top, right, y).is_some()
            || (!active_paths && self.dream_posture(x, y, crouched, |d| d.has_path))
    }

    // Both rectangles are decoded in world coordinates. Translate once to
    // this collision owner's room-local coordinates before any sweep.
    pub(crate) fn bind_core_closed_slabs(
        &mut self,
        slabs: crate::core_heart_gate::CoreGateSlabs,
        [x, y]: [i32; 2],
    ) -> Result<(), TerrainError> {
        fn translate([left, top, right, bottom]: [i32; 4], x: i32, y: i32) -> Option<SolidRect> {
            Some(SolidRect {
                left: left.checked_sub(x)?,
                top: top.checked_sub(y)?,
                right: right.checked_sub(x)?,
                bottom: bottom.checked_sub(y)?,
            })
        }
        let err = || TerrainError("closed Core slab coordinates out of range");
        self.core_closed_slabs = Some([
            translate(slabs.upper, x, y).ok_or_else(err)?,
            translate(slabs.lower, x, y).ok_or_else(err)?,
        ]);
        Ok(())
    }

    pub(crate) fn release_ending_roof(&mut self) {
        self.ending_roofs.clear();
    }

    fn other_solid_at(&self, left: i32, top: i32, right: i32, bottom: i32) -> bool {
        self.non_dream_solid_at(left, top, right, bottom)
            || self
                .dormant_dreams
                .iter()
                .flatten()
                .any(|r| r.collidable && r.body.overlaps(left, top, right, bottom))
    }

    fn non_dream_solid_at(&self, left: i32, top: i32, right: i32, bottom: i32) -> bool {
        self.terrain.overlaps(left, top, right, bottom)
            || self
                .clutter_solids
                .iter()
                .chain(&self.ending_roofs)
                .chain(&self.fixed_bridge_solids)
                .chain(self.core_closed_slabs.iter().flatten())
                .any(|solid| solid.overlaps(left, top, right, bottom))
            || self
                .zip_solids
                .iter()
                .chain(&self.falling_solids)
                .chain([&self.switch_solid, &self.lobby_solid, &self.gondola_solid])
                .chain(&self.lock_solids)
                .chain(&self.ridge_solids)
                .chain(&self.ridge_mover_solids)
                .chain(&self.swap_solids)
                .chain(&self.temple_passage_solids)
                .flatten()
                .any(|solid| solid.overlaps(left, top, right, bottom))
            || self
                .crumbles
                .iter()
                .flatten()
                .any(|b| b.solid() && b.rect.overlaps(left, top, right, bottom))
    }

    pub(crate) fn solid_overlaps(&self, r: SolidRect) -> bool {
        self.other_solid_at(r.left, r.top, r.right, r.bottom)
            || self
                .dash_block_at(r.left, r.top, r.right, r.bottom)
                .is_some()
    }

    pub(crate) fn point_solid(&self, x: i32, y: i32) -> bool {
        self.other_solid_at(x, y, x.saturating_add(1), y.saturating_add(1))
            || self
                .dash_block_at(x, y, x.saturating_add(1), y.saturating_add(1))
                .is_some()
    }

    fn dash_block_at(&self, left: i32, top: i32, right: i32, bottom: i32) -> Option<usize> {
        self.dash_blocks
            .as_ref()?
            .iter()
            .position(|b| b.intact && b.rect.overlaps(left, top, right, bottom))
    }

    /// Only break the first blocking object, never a block behind a wall.
    pub(crate) fn break_horizontal_dash_block(&mut self, x: i32, y: i32) -> Option<DashBlock> {
        let (Some(left), Some(top), Some(right)) =
            (x.checked_sub(4), y.checked_sub(11), x.checked_add(4))
        else {
            return None;
        };
        if self.other_solid_at(left, top, right, y) {
            return None;
        }
        let index = self.dash_block_at(left, top, right, y)?;
        let block = self.dash_blocks.as_mut()?.get_mut(index)?;
        if !block.can_dash {
            return None;
        }
        block.intact = false;
        Some(*block)
    }
}

#[cfg(test)]
mod reflection_contact_tests {
    use super::*;

    fn stage(left: u8, blocker: bool) -> Node<'static> {
        let tiles = if blocker {
            "0000000000\n0010000000\n0010000000\n0010000000\n0000000000\n0000000000\n0000000000\n0000000000"
        } else {
            "0000000000\n0000000000\n0000000000\n0000000000\n0000000000\n0000000000\n0000000000\n0000000000"
        };
        Node {
            name: "level",
            attributes: vec![("width", Value::Byte(80)), ("height", Value::Byte(64))],
            children: vec![
                Node {
                    name: "solids",
                    attributes: vec![("innerText", Value::Text(tiles.into()))],
                    children: vec![],
                },
                Node {
                    name: "entities",
                    attributes: vec![],
                    children: vec![Node {
                        name: "crushBlock",
                        attributes: vec![
                            ("id", Value::Byte(32)),
                            ("x", Value::Byte(left)),
                            ("y", Value::Byte(8)),
                            ("width", Value::Byte(32)),
                            ("height", Value::Byte(32)),
                            ("axes", Value::Text("Both".into())),
                            ("chillout", Value::Bool(false)),
                        ],
                        children: vec![],
                    }],
                },
            ],
        }
    }

    fn register(map: &str, name: &str, blocker: bool) -> RoomCollision {
        let room = stage(20, blocker);
        let mut scene = RoomCollision::from_room(&room).unwrap();
        scene.register_reflection_crush(map, name, &room).unwrap();
        scene
    }

    #[test]
    fn reflection_requires_the_first_pixel_of_a_unique_nonexpired_dash_hit() {
        let c = register("6-Reflection", "lvl_00", false);
        assert!(!c.blocks_standing(CollisionProbe::Horizontal, 16, 20));
        assert!(c.blocks_standing(CollisionProbe::Horizontal, 17, 20));
        assert!(!c.can_reflect_from_crush(17, 20));
        c.arm_reflection_attack(false);
        assert!(!c.can_reflect_from_crush(17, 20));
        c.arm_reflection_attack(true);
        assert!(!c.can_reflect_from_crush(16, 20)); // horizontal tangent
        assert!(!c.can_reflect_from_crush(17, 8)); // vertical tangent
        assert!(!c.can_reflect_from_crush(18, 20)); // not first rejected pixel
        for _ in 0..17 {
            c.age_reflection_attack();
        }
        assert!(c.can_reflect_from_crush(17, 20));
        c.age_reflection_attack();
        assert!(!c.can_reflect_from_crush(17, 20));

        c.arm_reflection_attack(true);
        assert!(c.can_reflect_from_crush(17, 20));
        c.commit_reflection_rebound();
        assert!(c.take_reflection_rebound());
        assert!(!c.take_reflection_rebound());
        c.arm_reflection_attack(true);
        assert!(!c.can_reflect_from_crush(17, 20));

        let coincident = register("6-Reflection", "lvl_00", true);
        coincident.arm_reflection_attack(true);
        assert!(coincident.blocks_standing(CollisionProbe::Horizontal, 17, 20));
        assert!(!coincident.can_reflect_from_crush(17, 20));
        for (map, room) in [("6H-Reflection", "lvl_00"), ("6-Reflection", "lvl_01")] {
            let outside = register(map, room, false);
            outside.arm_reflection_attack(true);
            assert!(!outside.blocks_standing(CollisionProbe::Horizontal, 17, 20));
            assert!(!outside.can_reflect_from_crush(17, 20));
        }
    }
}

#[cfg(test)]
mod core_closed_tests {
    use super::*;
    use crate::core_heart_gate::CoreGateSlabs;

    #[test]
    fn closed_slabs_use_the_room_origin_and_only_affect_the_explicit_collider() {
        let room = Node {
            name: "level",
            attributes: vec![("width", Value::Byte(80)), ("height", Value::Byte(64))],
            children: Vec::new(),
        };
        let mut collider = RoomCollision::from_room(&room).unwrap();
        let other = RoomCollision::from_room(&room).unwrap();
        let slabs = CoreGateSlabs {
            upper: [740, -202, 748, -186],
            lower: [740, -186, 748, -154],
        };
        assert_eq!(collider.core_closed_slabs, None);
        collider.bind_core_closed_slabs(slabs, [700, -210]).unwrap();
        let rectangles = collider.core_closed_slabs.unwrap();
        assert_eq!(
            rectangles.map(|r| [r.left, r.top, r.right, r.bottom]),
            [[40, 8, 48, 24], [40, 24, 48, 56]],
        );
        assert!(collider
            .bind_core_closed_slabs(slabs, [i32::MIN, 0])
            .is_err());
        assert_eq!(collider.core_closed_slabs, Some(rectangles));
        for feet in [20, 42] {
            assert!(!other.blocks_standing(CollisionProbe::Horizontal, 37, feet));
            assert!(!collider.blocks_standing(CollisionProbe::Horizontal, 36, feet));
            assert!(collider.blocks_standing(CollisionProbe::Horizontal, 37, feet));
            assert!(!collider.blocks_standing(CollisionProbe::Horizontal, 52, feet));
        }
    }
}
