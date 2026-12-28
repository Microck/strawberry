//! Player contact sounds from the original game: footsteps and handholds on
//! animation frames, landing and wall-jump surface indices, and the `raining`
//! parameter that `Player.Play` attaches to every sound the player starts.
//!
//! The original chooses a platform by `SurfaceSoundPriority`, then asks it for
//! `GetStepSoundIndex`, `GetLandSoundIndex` or `GetWallSoundIndex`. `SolidTiles`
//! answers those from the map's tile characters (`SurfaceIndex.TileToIndex`,
//! with `k` following the Core's temperature); every other platform returns its
//! `SurfaceSoundIndex`. `DreamBlock` changes its index from 11 to 12 once the
//! player has the dream dash.

use crate::maps::{Backdrop, Entity, Map};
use crate::player::{Facing, Player, State, Vec2, vec2};
use crate::player_render::SpriteMode;
use crate::save::{CoreMode, Session};
use crate::solids::{PlatformId, PlatformKind, Rect, TileMap, World};
use crate::traversal::Traversal;

/// FMOD parameter names used by the original player sounds.
pub(crate) const SURFACE_INDEX: &str = "surface_index";
pub(crate) const RAINING: &str = "raining";

/// What an animation frame asks the player to play.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FrameSound {
    Footstep,
    Handhold,
    CampfireStand,
    SummitSit,
}

impl FrameSound {
    /// The event name without the `event:/char/madeline/` prefix.
    pub(crate) fn name(self) -> &'static str {
        match self {
            FrameSound::Footstep => "footstep",
            FrameSound::Handhold => "handhold",
            FrameSound::CampfireStand => "campfire_stand",
            FrameSound::SummitSit => "summit_sit",
        }
    }

    /// The full FMOD event name.
    #[cfg(test)]
    pub(crate) fn event(self) -> &'static str {
        match self {
            FrameSound::Footstep => "event:/char/madeline/footstep",
            FrameSound::Handhold => "event:/char/madeline/handhold",
            FrameSound::CampfireStand => "event:/char/madeline/campfire_stand",
            FrameSound::SummitSit => "event:/char/madeline/summit_sit",
        }
    }
}

/// The sound for one sprite animation frame, as `Player`'s `OnFrameChange`
/// decides it. Names are matched without case, because the sprite bank and
/// `PlayerSprite.Play` spell some clips differently (`climbUp` vs `climbup`).
pub(crate) fn frame_sound(
    animation: &str,
    frame: usize,
    mode: SpriteMode,
) -> Option<FrameSound> {
    let animation = animation.to_ascii_lowercase();
    match (animation.as_str(), frame) {
        (
            "runslow_carry" | "runfast" | "runslow" | "walk" | "runwind" | "carrytheowalk",
            0 | 6,
        ) => Some(FrameSound::Footstep),
        ("runstumble", 6) => Some(FrameSound::Footstep),
        ("flip", 4) => Some(FrameSound::Footstep),
        ("idlec", 3 | 6 | 8 | 11) if mode == SpriteMode::MadelineNoBackpack => {
            Some(FrameSound::Footstep)
        }
        ("push", 8 | 15) => Some(FrameSound::Footstep),
        ("climbup" | "climbdown", 5) => Some(FrameSound::Handhold),
        ("wakeup", 19) => Some(FrameSound::CampfireStand),
        ("sitdown", 12) => Some(FrameSound::SummitSit),
        _ => None,
    }
}

/// `SurfaceIndex.TileToIndex` for the tiles of a tileset, and the Core's `k`
/// tile. Unknown or empty tiles are -1, as `SolidTiles` returns.
pub(crate) fn surface_index_for_tile(tile: char, core_mode: CoreMode) -> i32 {
    match tile {
        '1' => 3,
        '3' | 'i' => 4,
        '4' => 7,
        '5' | '6' | '7' | '8' | 'a' | 'c' | 'd' | 'e' | 'f' | 'g' | 'j' => 8,
        '9' => 13,
        'b' => 23,
        'h' => 33,
        'k' => match core_mode {
            CoreMode::Hot => 37,
            CoreMode::Cold => 36,
            CoreMode::None => 3,
        },
        'l' => 25,
        'm' => 44,
        'n' => 40,
        'o' => 43,
        _ => -1,
    }
}

/// Tile-to-index for the platform classes whose original constructors index
/// `SurfaceIndex.TileToIndex[tileType]`. Core `k` tiles do not occur there, so
/// the neutral Core mode is enough.
pub(crate) fn tile_sound_index(tile: char) -> i32 {
    surface_index_for_tile(tile, CoreMode::None)
}

/// `JumpthruPlatform.Awake`'s surface index: an explicit `surfaceIndex` wins,
/// then an explicit texture, then the chapter's default jump-through texture.
pub(crate) fn jump_through_surface_index(area_id: usize, entity: &Entity) -> i32 {
    if let Some(index) = entity.attributes.int("surfaceIndex").filter(|index| *index > 0) {
        return index;
    }
    let chapter = match area_id {
        5 | 7 => "temple",
        9 => "core",
        _ => "wood",
    };
    let texture = entity
        .attributes
        .text("texture")
        .map(|texture| texture.to_ascii_lowercase());
    let style = texture
        .as_deref()
        .filter(|texture| !texture.is_empty() && *texture != "default")
        .unwrap_or(chapter);
    match style {
        "dream" => 32,
        "temple" | "templeb" => 8,
        "core" => 3,
        _ => 5,
    }
}

/// Parameters for one `Player.Play`: `surface_index` first when present, then
/// `raining` (0 or 1), as `Audio.Play(sound, position, param, value, "raining",
/// raining)` sets them.
pub(crate) fn player_parameters(
    surface: Option<i32>,
    raining: f32,
) -> Vec<(&'static str, f32)> {
    let mut parameters = Vec::with_capacity(2);
    if let Some(index) = surface {
        parameters.push((SURFACE_INDEX, index as f32));
    }
    parameters.push((RAINING, raining));
    parameters
}

/// `Level.Raining`, as `RainFG.Update` sets it from the visible `rain` backdrop.
pub(crate) fn raining(map: &Map, room: &str, session: &Session) -> bool {
    let mut raining = false;
    for backdrop in map.backgrounds.iter().chain(&map.foregrounds) {
        if backdrop.name.eq_ignore_ascii_case("rain") {
            raining = backdrop_visible(backdrop, room, session);
        }
    }
    raining
}

pub(crate) fn raining_value(map: &Map, room: &str, session: &Session) -> f32 {
    if raining(map, room, session) { 1.0 } else { 0.0 }
}

/// `Backdrop.IsVisible`. `ForceVisible` is only changed by scene triggers,
/// which the supplied maps never do to a rain backdrop, so it stays false.
fn backdrop_visible(backdrop: &Backdrop, room: &str, session: &Session) -> bool {
    let attribute = |key: &str| {
        backdrop
            .attributes
            .text(key)
            .filter(|value| !value.is_empty())
    };
    if let Some(flag) = attribute("notflag")
        && session.flag(&flag)
    {
        return false;
    }
    if let Some(flag) = attribute("always")
        && session.flag(&flag)
    {
        return true;
    }
    if let Some(dreaming) = backdrop.attributes.bool("dreaming")
        && dreaming != session.dreaming
    {
        return false;
    }
    if let Some(flag) = attribute("flag")
        && !session.flag(&flag)
    {
        return false;
    }
    if let Some(exclude) = attribute("exclude")
        && levels_list_contains(&exclude, room)
    {
        return false;
    }
    if let Some(only) = attribute("only")
        && !levels_list_contains(&only, room)
    {
        return false;
    }
    true
}

/// `MapData.ParseLevelsList`'s names, with `*` matching any run of characters.
fn levels_list_contains(list: &str, room: &str) -> bool {
    list.split(',').any(|name| wildcard_match(name, room))
}

fn wildcard_match(pattern: &str, text: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    if parts.len() == 1 {
        return pattern == text;
    }
    let mut rest = text;
    if !parts[0].is_empty() {
        if !rest.starts_with(parts[0]) {
            return false;
        }
        rest = &rest[parts[0].len()..];
    }
    for part in &parts[1..parts.len() - 1] {
        if part.is_empty() {
            continue;
        }
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }
    let last = parts[parts.len() - 1];
    last.is_empty() || (rest.len() >= last.len() && rest.ends_with(last))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Candidate {
    Terrain,
    Platform(PlatformId),
}

/// `SurfaceIndex.GetPlatformByPriority(CollideAll<...>)`: terrain comes first
/// (it is the original's first `Platform`), then the room's platforms in add
/// order; a strictly higher `SurfaceSoundPriority` replaces the current pick.
fn select_candidate(world: &World, area: Rect, solids_only: bool) -> Option<Candidate> {
    let mut best: Option<(Candidate, i32)> = None;
    if world.terrain().overlaps(area) {
        best = Some((Candidate::Terrain, 0));
    }
    for platform in world.platforms() {
        if !platform.collidable {
            continue;
        }
        if solids_only && platform.kind != PlatformKind::Solid {
            continue;
        }
        if !platform.overlaps(area) {
            continue;
        }
        let priority = platform.surface_sound_priority;
        if best.is_none_or(|(_, best_priority)| priority > best_priority) {
            best = Some((Candidate::Platform(platform.id), priority));
        }
    }
    best.map(|(candidate, _)| candidate)
}

fn platform_sound_index(world: &World, traversal: &Traversal, id: PlatformId) -> i32 {
    if let Some(index) = traversal.surface_sound_index(id) {
        return index;
    }
    world
        .platform(id)
        .map_or(-1, |platform| platform.surface_sound_index)
}

fn tile_index_at(terrain: &TileMap, point: (f32, f32), core_mode: CoreMode) -> i32 {
    let tx = (point.0 / 8.0).floor() as i32;
    let ty = (point.1 / 8.0).floor() as i32;
    surface_index_for_tile(terrain.tile(tx, ty), core_mode)
}

/// `SolidTiles.GetStepSoundIndex` and `GetLandSoundIndex`: bottom centre, then
/// bottom left, then bottom right, four pixels below the feet.
fn ground_terrain_index(terrain: &TileMap, feet: Vec2, core_mode: CoreMode) -> i32 {
    for x in [feet.x, feet.x - 4.0, feet.x + 4.0] {
        let index = tile_index_at(terrain, (x, feet.y + 4.0), core_mode);
        if index != -1 {
            return index;
        }
    }
    -1
}

/// `SolidTiles.GetWallSoundIndex`: the player's centre at the wall, then six
/// pixels up, then six pixels down.
fn wall_terrain_index(
    terrain: &TileMap,
    center: Vec2,
    side: i32,
    core_mode: CoreMode,
) -> i32 {
    let x = center.x + (side * 8) as f32;
    for y in [center.y, center.y - 6.0, center.y + 6.0] {
        let index = tile_index_at(terrain, (x, y), core_mode);
        if index != -1 {
            return index;
        }
    }
    -1
}

/// The player's collider moved to `Center + UnitX * Facing`, as the original
/// handhold, wall-slide and grab queries do. The collider has whole pixel
/// bounds; the half-pixel vertical shift is rounded out to the smallest whole
/// rectangle with the same overlaps against whole-pixel platforms.
fn wall_contact_rect(player: &Player) -> Rect {
    let hitbox = player.hitbox();
    let facing = player.facing.sign();
    let feet = player.place();
    let center = player.center();
    let top = hitbox.y as f32 + (center.y - feet.y);
    let bottom = top + hitbox.height as f32;
    let y = top.floor() as i32;
    let height = bottom.ceil() as i32 - y;
    Rect::new(hitbox.x + facing, y, hitbox.width, height.max(0))
}

fn wall_sound_at(
    world: &World,
    traversal: &Traversal,
    core_mode: CoreMode,
    center: Vec2,
    contact: Rect,
    side: i32,
    solids_only: bool,
) -> Option<i32> {
    let candidate = select_candidate(world, contact, solids_only)?;
    Some(match candidate {
        Candidate::Terrain => wall_terrain_index(world.terrain(), center, side, core_mode),
        Candidate::Platform(id) => platform_sound_index(world, traversal, id),
    })
}

/// `GetStepSoundIndex` / `GetLandSoundIndex` for the platform under the feet
/// one pixel down. `None` means no platform overlapped, so no sound is played;
/// `Some(-1)` is a platform whose tiles have no sound index.
pub(crate) fn ground_surface_index(
    world: &World,
    traversal: &Traversal,
    core_mode: CoreMode,
    player: &Player,
) -> Option<i32> {
    let contact = super::to_solids(player.hitbox().offset(0, 1));
    let candidate = select_candidate(world, contact, false)?;
    Some(match candidate {
        Candidate::Terrain => ground_terrain_index(world.terrain(), player.place(), core_mode),
        Candidate::Platform(id) => platform_sound_index(world, traversal, id),
    })
}

/// `OnFrameChange`'s footstep query: `CollideAll<Platform>(Position + UnitY)`.
pub(crate) fn step_surface_index(
    world: &World,
    traversal: &Traversal,
    core_mode: CoreMode,
    player: &Player,
) -> Option<i32> {
    ground_surface_index(world, traversal, core_mode, player)
}

/// `OnCollideV`'s landing query: the same platform and `GetLandSoundIndex`.
pub(crate) fn land_surface_index(
    world: &World,
    traversal: &Traversal,
    core_mode: CoreMode,
    player: &Player,
) -> Option<i32> {
    ground_surface_index(world, traversal, core_mode, player)
}

/// `ClimbBegin`'s grab query: `CollideAll<Solid>(Position + UnitX * Facing)`.
pub(crate) fn grab_surface_index(
    world: &World,
    traversal: &Traversal,
    core_mode: CoreMode,
    player: &Player,
) -> Option<i32> {
    let facing = player.facing.sign();
    let contact = super::to_solids(player.hitbox().offset(facing, 0));
    wall_sound_at(
        world,
        traversal,
        core_mode,
        player.center(),
        contact,
        facing,
        true,
    )
}

/// `OnFrameChange`'s handhold and the wall-slide loop's platform query:
/// `CollideAll<Solid>(Center + UnitX * Facing)`.
pub(crate) fn wall_contact_surface_index(
    world: &World,
    traversal: &Traversal,
    core_mode: CoreMode,
    player: &Player,
) -> Option<i32> {
    let facing = player.facing.sign();
    wall_sound_at(
        world,
        traversal,
        core_mode,
        player.center(),
        wall_contact_rect(player),
        facing,
        true,
    )
}

pub(crate) fn handhold_surface_index(
    world: &World,
    traversal: &Traversal,
    core_mode: CoreMode,
    player: &Player,
) -> Option<i32> {
    wall_contact_surface_index(world, traversal, core_mode, player)
}

pub(crate) fn wall_slide_surface_index(
    world: &World,
    traversal: &Traversal,
    core_mode: CoreMode,
    player: &Player,
) -> Option<i32> {
    wall_contact_surface_index(world, traversal, core_mode, player)
}

/// `WallJump`'s push-off platform: `CollideAll<Platform>(Position - UnitX *
/// dir * 4)` at the position before the jump moved the player, then
/// `GetWallSoundIndex(this, -dir)`.
pub(crate) fn wall_jump_surface_index(
    world: &World,
    traversal: &Traversal,
    core_mode: CoreMode,
    before: Vec2,
    direction: Facing,
) -> Option<i32> {
    let dir = direction.sign();
    let left = before.x - 4.0 - (dir * 4) as f32;
    let top = before.y - 11.0;
    let x = left.floor() as i32;
    let y = top.floor() as i32;
    let contact = Rect::new(
        x,
        y,
        (left + 8.0).ceil() as i32 - x,
        (top + 11.0).ceil() as i32 - y,
    );
    let center = vec2(before.x, before.y - 5.5);
    wall_sound_at(world, traversal, core_mode, center, contact, -dir, false)
}

/// The original skips frame sounds while the player is dead or their sprite is
/// hidden. The level's player is not hidden outside the Farewell puppet scene,
/// so only the death check is represented here.
pub(crate) fn frame_sounds_enabled(player: &Player) -> bool {
    player.state() != State::Dead
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::maps::{Attributes, Point, Value};
    use crate::player::Inventory;
    use crate::solids::RoomTiles;

    fn text(value: &str) -> Value {
        Value::Text(value.to_owned())
    }

    fn backdrop(name: &str, attributes: Vec<(&str, Value)>) -> Backdrop {
        Backdrop {
            name: name.to_owned(),
            tags: Vec::new(),
            attributes: Attributes(
                attributes
                    .into_iter()
                    .map(|(key, value)| (key.to_owned(), value))
                    .collect(),
            ),
        }
    }

    fn map_with(backgrounds: Vec<Backdrop>, foregrounds: Vec<Backdrop>) -> Map {
        Map {
            package: "test".into(),
            rooms: Vec::new(),
            fillers: Vec::new(),
            foregrounds,
            backgrounds,
            background_color: None,
        }
    }

    fn entity(attributes: Vec<(&str, Value)>) -> Entity {
        Entity {
            name: "jumpThru".into(),
            id: 0,
            position: Point { x: 0.0, y: 0.0 },
            width: 16,
            height: 0,
            origin: Point { x: 0.0, y: 0.0 },
            nodes: Vec::new(),
            attributes: Attributes(
                attributes
                    .into_iter()
                    .map(|(key, value)| (key.to_owned(), value))
                    .collect(),
            ),
        }
    }

    fn terrain_world(cells: &[char]) -> World {
        let room = RoomTiles {
            bounds: Rect::new(0, 0, 64, 64),
            columns: 8,
            cells,
        };
        World::new(TileMap::new(&[room], &[]))
    }

    #[test]
    fn surface_indices_follow_the_original_tile_table() {
        let expected = [
            ('1', 3),
            ('3', 4),
            ('4', 7),
            ('5', 8),
            ('6', 8),
            ('7', 8),
            ('8', 8),
            ('9', 13),
            ('a', 8),
            ('b', 23),
            ('c', 8),
            ('d', 8),
            ('e', 8),
            ('f', 8),
            ('g', 8),
            ('h', 33),
            ('i', 4),
            ('j', 8),
            ('l', 25),
            ('m', 44),
            ('n', 40),
            ('o', 43),
            ('0', -1),
            ('x', -1),
        ];
        for (tile, index) in expected {
            assert_eq!(tile_sound_index(tile), index, "{tile}");
        }
        assert_eq!(surface_index_for_tile('k', CoreMode::None), 3);
        assert_eq!(surface_index_for_tile('k', CoreMode::Hot), 37);
        assert_eq!(surface_index_for_tile('k', CoreMode::Cold), 36);
    }

    #[test]
    fn frame_sound_fires_on_the_original_animation_frames() {
        let madeline = SpriteMode::Madeline;
        for animation in [
            "runSlow_carry",
            "runFast",
            "runSlow",
            "walk",
            "runWind",
            "carryTheoWalk",
        ] {
            assert_eq!(
                frame_sound(animation, 0, madeline),
                Some(FrameSound::Footstep),
                "{animation} 0"
            );
            assert_eq!(
                frame_sound(animation, 6, madeline),
                Some(FrameSound::Footstep),
                "{animation} 6"
            );
            assert_eq!(frame_sound(animation, 1, madeline), None, "{animation} 1");
        }
        assert_eq!(frame_sound("runStumble", 6, madeline), Some(FrameSound::Footstep));
        assert_eq!(frame_sound("runStumble", 0, madeline), None);
        assert_eq!(frame_sound("flip", 4, madeline), Some(FrameSound::Footstep));
        assert_eq!(frame_sound("flip", 3, madeline), None);
        for frame in [3, 6, 8, 11] {
            assert_eq!(
                frame_sound("idleC", frame, SpriteMode::MadelineNoBackpack),
                Some(FrameSound::Footstep),
                "idleC {frame}"
            );
            assert_eq!(frame_sound("idleC", frame, madeline), None);
        }
        for frame in [8, 15] {
            assert_eq!(frame_sound("push", frame, madeline), Some(FrameSound::Footstep));
        }
        assert_eq!(frame_sound("climbUp", 5, madeline), Some(FrameSound::Handhold));
        assert_eq!(frame_sound("climbDown", 5, madeline), Some(FrameSound::Handhold));
        assert_eq!(frame_sound("climbUp", 4, madeline), None);
        assert_eq!(frame_sound("wakeUp", 19, madeline), Some(FrameSound::CampfireStand));
        assert_eq!(frame_sound("sitDown", 12, madeline), Some(FrameSound::SummitSit));
        assert_eq!(frame_sound("idle", 0, madeline), None);
        assert_eq!(FrameSound::Footstep.event(), "event:/char/madeline/footstep");
        assert_eq!(FrameSound::Handhold.name(), "handhold");
    }

    #[test]
    fn jump_through_surface_follows_texture_area_and_override() {
        assert_eq!(jump_through_surface_index(1, &entity(vec![])), 5);
        assert_eq!(jump_through_surface_index(5, &entity(vec![])), 8);
        assert_eq!(jump_through_surface_index(7, &entity(vec![])), 8);
        assert_eq!(jump_through_surface_index(9, &entity(vec![])), 3);
        assert_eq!(
            jump_through_surface_index(1, &entity(vec![("texture", text("dream"))])),
            32
        );
        assert_eq!(
            jump_through_surface_index(1, &entity(vec![("texture", text("templeB"))])),
            8
        );
        assert_eq!(
            jump_through_surface_index(1, &entity(vec![("texture", text("core"))])),
            3
        );
        assert_eq!(
            jump_through_surface_index(1, &entity(vec![("surfaceIndex", Value::Int(14))])),
            14
        );
    }

    #[test]
    fn raining_follows_the_rain_backdrop_visibility() {
        let only = || {
            map_with(
                Vec::new(),
                vec![backdrop(
                    "rain",
                    vec![("only", text("intro-01-future,intro-02-launch"))],
                )],
            )
        };
        let session = Session::default();
        let map = only();
        assert!(raining(&map, "intro-01-future", &session));
        assert!(raining(&map, "intro-02-launch", &session));
        assert!(!raining(&map, "intro-00-past", &session));
        assert!(!raining(&map, "j-16", &session));
        assert_eq!(raining_value(&map, "intro-01-future", &session), 1.0_f32);
        assert_eq!(raining_value(&map, "j-16", &session), 0.0_f32);

        let wildcard = map_with(
            Vec::new(),
            vec![backdrop("rain", vec![("only", text("intro-0*-*"))])],
        );
        assert!(raining(&wildcard, "intro-01-future", &session));
        assert!(!raining(&wildcard, "j-01", &session));

        let flagged = map_with(
            Vec::new(),
            vec![backdrop("rain", vec![("flag", text("raining_now"))])],
        );
        assert!(!raining(&flagged, "any", &session));
        let mut wet = Session::default();
        wet.set_flag("raining_now", true);
        assert!(raining(&flagged, "any", &wet));

        let not_flagged = map_with(
            Vec::new(),
            vec![backdrop("rain", vec![("notflag", text("clear"))])],
        );
        assert!(raining(&not_flagged, "any", &session));
        let mut clear = Session::default();
        clear.set_flag("clear", true);
        assert!(!raining(&not_flagged, "any", &clear));

        let always = map_with(
            Vec::new(),
            vec![backdrop(
                "rain",
                vec![("always", text("on")), ("only", text("elsewhere"))],
            )],
        );
        let mut on = Session::default();
        on.set_flag("on", true);
        assert!(raining(&always, "any", &on));

        let dreaming = map_with(
            Vec::new(),
            vec![backdrop("rain", vec![("dreaming", Value::Bool(true))])],
        );
        assert!(!raining(&dreaming, "any", &session));
        let mut dream = Session::default();
        dream.dreaming = true;
        assert!(raining(&dreaming, "any", &dream));

        let excluded = map_with(
            Vec::new(),
            vec![backdrop("rain", vec![("exclude", text("intro-01-future"))])],
        );
        assert!(!raining(&excluded, "intro-01-future", &session));
        assert!(raining(&excluded, "j-16", &session));

        let not_rain = map_with(Vec::new(), vec![backdrop("snowfg", Vec::new())]);
        assert!(!raining(&not_rain, "any", &session));

        let background = map_with(
            vec![backdrop("rain", Vec::new())],
            Vec::new(),
        );
        assert!(raining(&background, "any", &session));
    }

    #[test]
    fn player_parameters_put_surface_before_rain() {
        assert_eq!(
            player_parameters(Some(4), 1.0_f32),
            vec![("surface_index", 4.0_f32), ("raining", 1.0_f32)]
        );
        assert_eq!(
            player_parameters(None, 0.0_f32),
            vec![("raining", 0.0_f32)]
        );
    }

    #[test]
    fn surface_queries_follow_priority_sampling_and_solid_filtering() {
        // Rows are 8 pixels; the player's feet are at (16, 16).
        let mut cells = vec!['0'; 64];
        cells[2 * 8 + 2] = '3'; // snow under the feet
        cells[2 * 8 + 1] = '1'; // dirt to the left
        cells[2 * 8 + 3] = '9'; // wood to the right
        cells[1 * 8 + 3] = 'b'; // cliffside snow on the right wall sample
        cells[1 * 8 + 1] = 'h'; // grass on the left wall sample
        let world = terrain_world(&cells);
        let traversal = Traversal::default();
        let mut player = Player::new((16, 16), Inventory::default());
        assert_eq!(
            ground_surface_index(&world, &traversal, CoreMode::None, &player),
            Some(4)
        );
        assert_eq!(
            step_surface_index(&world, &traversal, CoreMode::None, &player),
            Some(4)
        );
        assert_eq!(
            land_surface_index(&world, &traversal, CoreMode::None, &player),
            Some(4)
        );

        player.facing = Facing::Right;
        assert_eq!(
            handhold_surface_index(&world, &traversal, CoreMode::None, &player),
            Some(23)
        );
        player.facing = Facing::Left;
        assert_eq!(
            handhold_surface_index(&world, &traversal, CoreMode::None, &player),
            Some(33)
        );

        // A platform tied with terrain loses because terrain comes first; a
        // higher SurfaceSoundPriority wins.
        let mut world = terrain_world(&cells);
        let platform = world.add_one_way(12, 16, 8);
        world.set_surface_sound(platform, 5);
        player.facing = Facing::Right;
        assert_eq!(
            ground_surface_index(&world, &traversal, CoreMode::None, &player),
            Some(4)
        );
        world.set_surface_sound_priority(platform, 10);
        assert_eq!(
            ground_surface_index(&world, &traversal, CoreMode::None, &player),
            Some(5)
        );

        // Wall sounds only see solids, not one-way platforms.
        let empty = vec!['0'; 64];
        let mut world = terrain_world(&empty);
        let one_way = world.add_one_way(12, 0, 8);
        world.set_surface_sound(one_way, 7);
        assert_eq!(
            handhold_surface_index(&world, &traversal, CoreMode::None, &player),
            None
        );
        let solid = world.add_solid(Rect::new(12, 0, 8, 8));
        world.set_surface_sound(solid, 7);
        assert_eq!(
            handhold_surface_index(&world, &traversal, CoreMode::None, &player),
            Some(7)
        );
        assert_eq!(
            wall_jump_surface_index(
                &world,
                &traversal,
                CoreMode::None,
                vec2(16.0, 16.0),
                Facing::Left
            ),
            Some(7)
        );
    }

    #[test]
    fn ground_falls_back_to_the_left_and_right_foot_tiles() {
        let mut cells = vec!['0'; 64];
        cells[2 * 8 + 1] = '1';
        cells[2 * 8 + 3] = '9';
        let world = terrain_world(&cells);
        let traversal = Traversal::default();
        let player = Player::new((16, 16), Inventory::default());
        assert_eq!(
            ground_surface_index(&world, &traversal, CoreMode::None, &player),
            Some(3)
        );

        let mut cells = vec!['0'; 64];
        cells[2 * 8 + 3] = '9';
        let world = terrain_world(&cells);
        let right_foot = Player::new((21, 16), Inventory::default());
        assert_eq!(
            ground_surface_index(&world, &traversal, CoreMode::None, &right_foot),
            Some(13)
        );

        let mut cells = vec!['0'; 64];
        cells[2 * 8 + 2] = 'k';
        let world = terrain_world(&cells);
        assert_eq!(
            ground_surface_index(&world, &traversal, CoreMode::Hot, &player),
            Some(37)
        );
        assert_eq!(
            ground_surface_index(&world, &traversal, CoreMode::Cold, &player),
            Some(36)
        );
    }
}
