//! Madeline's sprite and hair from the player's own Celeste content.
//!
//! [`PlayerArt`] reads `Graphics/Sprites.xml` and resolves its animations in a
//! supplied `Gameplay` atlas. It stores metadata, not pixels. The caller passes
//! the decoded atlas pages to [`PlayerRenderer::draw`].
//!
//! The host passes the turn's events to [`PlayerRenderer::update`] once per
//! unfrozen player tick. Events from outside the turn go straight to
//! [`PlayerRenderer::handle_event`]. The host calls
//! [`PlayerRenderer::after_update`] with the player after all entities have
//! moved. Rendering uses integer `Player::position`, as Monocle does; only a
//! dead body uses its fractional `Death::position`.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use crate::motion::Tour;
use crate::atlas::{Atlas, Image, Sprite};
use crate::player::{Event, Facing, Player, Rect, State, Vec2, World, vec2};
use crate::runtime::{Frame, HEIGHT, Random, WIDTH};

const HAIR_FLASH_TIME: f32 = 0.12;
const SCALE_APPROACH: f32 = 1.75;
const NORMAL_HAIR: [u8; 4] = [0xac, 0x32, 0x32, 255];
const TWO_DASHES_HAIR: [u8; 4] = [0xff, 0x6d, 0xef, 255];
pub(crate) const USED_HAIR: [u8; 4] = [0x44, 0xb7, 0xff, 255];
const BADELINE_HAIR: [u8; 4] = [0x9b, 0x3f, 0xb5, 255];
const FLY_HAIR: [u8; 4] = [0xff, 0xd6, 0x5c, 255];
const WHITE: [u8; 4] = [255; 4];
const BLACK: [u8; 4] = [0, 0, 0, 255];
const HAIR_TEXTURE: &str = "characters/player/hair00";
const BANGS_TEXTURE: &str = "characters/player/bangs";

/// Values the current `Player` and `PlayerInput` keep private but the original
/// sprite code reads. The integration owner fills these from the same tick.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RenderState {
    /// Stepped movement input for this tick.
    pub move_x: i32,
    pub move_y: i32,
    /// `Player.last_climb_move`, before it is cleared on the next tick.
    pub last_climb_move: i32,
    /// `Player.wall_slide_dir` for the movement just performed.
    pub wall_slide_dir: i32,
    /// Story-specific offset from the player's simulation position.
    pub render_offset: Vec2,
    /// Seconds since the level started, for two-dash hair motion.
    pub scene_time: f32,
    /// Adjusted knockback direction for the dead body's sprite.
    pub death_direction: Vec2,
    /// Eased progress of the 0.5 second death knockback, from 0 to 1.
    pub death_progress: f32,
    /// Whether `PlayerHair.AfterUpdate` approaches the remaining nodes.
    pub simulate_motion: bool,
    /// Session sprite choices.
    pub no_backpack: bool,
    pub play_as_badeline: bool,
}

impl Default for RenderState {
    fn default() -> Self {
        Self {
            move_x: 0,
            move_y: 0,
            last_climb_move: 0,
            wall_slide_dir: 0,
            render_offset: Vec2::ZERO,
            scene_time: 0.0,
            death_direction: Vec2::ZERO,
            death_progress: 0.0,
            simulate_motion: true,
            no_backpack: false,
            play_as_badeline: false,
        }
    }
}

/// Which body atlas family to use. Hair always comes from `characters/player`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SpriteMode {
    #[default]
    Madeline,
    MadelineNoBackpack,
    MadelineAsBadeline,
    Playback,
}

impl SpriteMode {
    fn normal_hair(self) -> [u8; 4] {
        match self {
            Self::MadelineAsBadeline => BADELINE_HAIR,
            _ => NORMAL_HAIR,
        }
    }
}

impl From<&RenderState> for SpriteMode {
    fn from(state: &RenderState) -> Self {
        if state.play_as_badeline {
            Self::MadelineAsBadeline
        } else if state.no_backpack {
            Self::MadelineNoBackpack
        } else {
            Self::Madeline
        }
    }
}

#[derive(Clone, Debug)]
struct Animation {
    frames: Vec<AnimationFrame>,
    delay: f32,
    next: Vec<(String, f32)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct AnimationFrame {
    name: String,
}

/// Hair data attached to an actual atlas path, not an animation-list index.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HairMetadata {
    pub offset: (i32, i32),
    pub frame: usize,
    pub present: bool,
    /// How far this frame lowers a carried object, before the sprite's Y scale.
    pub carry_y: i32,
}

#[derive(Clone, Debug)]
struct SpriteData {
    origin: (f32, f32),
    animations: HashMap<String, Animation>,
}

/// Animation definitions and one global hair-metadata table.
#[derive(Clone, Debug)]
pub struct PlayerArt {
    sprites: HashMap<SpriteMode, SpriteData>,
    hair: HashMap<String, HairMetadata>,
}

impl PlayerArt {
    /// Loads `graphics/Sprites.xml` and validates every referenced atlas frame.
    pub fn load(graphics: &Path, atlas: &Atlas) -> Result<Self, String> {
        let path = graphics.join("Sprites.xml");
        let xml = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let art = Self::parse(&xml, atlas)?;
        if !art.sprites.contains_key(&SpriteMode::Playback) {
            return Err(format!("{} has no player_playback", path.display()));
        }
        Ok(art)
    }

    pub fn parse(xml: &str, atlas: &Atlas) -> Result<Self, String> {
        let root = XmlParser::new(xml).parse()?;
        if root.name != "Sprites" {
            return Err(format!("expected <Sprites>, found <{}>", root.name));
        }
        let elements: HashMap<_, _> = root
            .children
            .iter()
            .map(|element| (element.name.as_str(), element))
            .collect();
        let mut sprites = HashMap::new();
        let mut hair = HashMap::new();

        for (mode, name) in [
            (SpriteMode::Madeline, "player"),
            (SpriteMode::MadelineNoBackpack, "player_no_backpack"),
            (SpriteMode::MadelineAsBadeline, "player_badeline"),
        ]
        .into_iter()
        .chain(
            elements
                .contains_key("player_playback")
                .then_some((SpriteMode::Playback, "player_playback")),
        )
        {
            let element = elements
                .get(name)
                .ok_or_else(|| format!("Sprites.xml has no {name:?}"))?;
            let folder = element.require("path")?;
            let mut data = SpriteData {
                origin: (0.0, 0.0),
                animations: HashMap::new(),
            };
            if let Some(copy) = element.attr("copy") {
                let source = elements
                    .get(copy)
                    .ok_or_else(|| format!("{name} copies missing {copy:?}"))?;
                // SpriteBank adds the raw source with the copy path as override.
                add_animations(&mut data, source, Some(folder), atlas)?;
                add_metadata(&mut hair, source, Some(folder), atlas)?;
            }
            // The copy's own XML then replaces complete animation IDs.
            add_animations(&mut data, element, None, atlas)?;
            add_metadata(&mut hair, element, None, atlas)?;
            sprites.insert(mode, data);
        }
        // Stories pick Badeline's own images, but her hair hangs from them as
        // the player's does.
        if let Some(badeline) = elements.get("badeline") {
            add_metadata(&mut hair, badeline, None, atlas)?;
        }
        Ok(Self { sprites, hair })
    }

    fn data(&self, mode: SpriteMode) -> &SpriteData {
        &self.sprites[&mode]
    }

    /// Actual case-preserving atlas path for an animation frame.
    pub fn frame_path(&self, mode: SpriteMode, animation: &str, frame: usize) -> Option<&str> {
        Some(
            &self
                .data(mode)
                .animations
                .get(&animation.to_ascii_lowercase())?
                .frames
                .get(frame)?
                .name,
        )
    }

    /// Looks up hair and carry data by the body texture's actual atlas path.
    pub fn hair_for_frame(&self, atlas_name: &str) -> HairMetadata {
        self.hair
            .get(&atlas_name.to_ascii_lowercase())
            .copied()
            .unwrap_or_default()
    }

    /// How far an actual atlas frame lowers a carried object, before Y scale.
    pub fn carry_y_for_frame(&self, atlas_name: &str) -> i32 {
        self.hair_for_frame(atlas_name).carry_y
    }
}

fn add_animations(
    data: &mut SpriteData,
    element: &XmlTag,
    override_path: Option<&str>,
    atlas: &Atlas,
) -> Result<(), String> {
    if let Some(origin) = element.child("Origin") {
        data.origin = (origin.number("x")?, origin.number("y")?);
    } else if let Some(justify) = element.child("Justify") {
        data.origin = (
            justify.number::<f32>("x")? * 32.0,
            justify.number::<f32>("y")? * 32.0,
        );
    }

    // GetElementsByTagName processes all Anim descendants before all Loops.
    for kind in ["Anim", "Loop"] {
        for tag in element.descendants(kind) {
            let name = tag.require("id")?;
            let id = name.to_ascii_lowercase();
            if data.animations.contains_key(&id) && override_path.is_none() {
                // A local source may not repeat an ID. Inherited replacement is
                // allowed and handled by the insert below.
                if element.attr("copy").is_none() {
                    return Err(format!("duplicate animation {id:?} in <{}>", element.name));
                }
            }
            let relative = tag.attr("path").unwrap_or_default();
            let numbers = parse_frame_numbers(tag.attr("frames").unwrap_or_default())?;
            let normal = format!("{}{relative}", element.attr("path").unwrap_or_default());
            let candidate = override_path.map(|path| format!("{path}{relative}"));
            let path = candidate
                .filter(|path| frames_exist(atlas, path, &numbers))
                .unwrap_or(normal);
            let frames = if numbers.is_empty() {
                (0..)
                    .map_while(|number| {
                        atlas.frame(&path, number).map(|sprite| AnimationFrame {
                            name: sprite.name.clone(),
                        })
                    })
                    .collect::<Vec<_>>()
            } else {
                numbers
                    .iter()
                    .map(|&number| {
                        atlas
                            .frame(&path, number)
                            .map(|sprite| AnimationFrame {
                                name: sprite.name.clone(),
                            })
                            .ok_or_else(|| format!("the atlas has no {path} frame {number}"))
                    })
                    .collect::<Result<Vec<_>, _>>()?
            };
            if frames.is_empty() {
                return Err(format!("{path} has no atlas frames"));
            }
            let next = if kind == "Loop" {
                vec![(name.to_owned(), 1.0)]
            } else {
                parse_choices(tag.attr("goto").unwrap_or_default())?
            };
            data.animations.insert(
                id,
                Animation {
                    frames,
                    delay: tag.number_or("delay", element.number_or("delay", 0.0)?)?,
                    next,
                },
            );
        }
    }
    Ok(())
}

fn add_metadata(
    hair: &mut HashMap<String, HairMetadata>,
    element: &XmlTag,
    override_path: Option<&str>,
    atlas: &Atlas,
) -> Result<(), String> {
    // CreateFramesMetadata uses OverridePath when present, otherwise Path.
    let folder = override_path
        .or_else(|| element.attr("path"))
        .unwrap_or_default();
    for metadata in element.descendants("Metadata") {
        for frames in metadata.descendants("Frames") {
            let path = format!("{folder}{}", frames.attr("path").unwrap_or_default());
            let hair_values: Vec<_> = frames.require("hair")?.split('|').collect();
            let carry_values: Vec<_> = frames
                .attr("carry")
                .unwrap_or_default()
                .split(',')
                .collect();
            for index in 0..hair_values.len().max(carry_values.len()) {
                let mut key = format!("{path}{index:02}");
                if index == 0 && atlas.sprite(&key).is_none() {
                    key = path.clone();
                }
                let mut value = hair_values.get(index).map_or(
                    Ok(HairMetadata::default()),
                    |text| parse_hair(text),
                )?;
                if let Some(carry) = carry_values.get(index).filter(|text| !text.is_empty()) {
                    value.carry_y = number(carry)?;
                }
                hair.insert(key.to_ascii_lowercase(), value);
            }
        }
    }
    Ok(())
}

fn frames_exist(atlas: &Atlas, path: &str, numbers: &[usize]) -> bool {
    if numbers.is_empty() {
        atlas.frame(path, 0).is_some()
    } else {
        numbers.iter().all(|&number| atlas.frame(path, number).is_some())
    }
}

fn parse_hair(text: &str) -> Result<HairMetadata, String> {
    let text = text.trim();
    if text.is_empty() || text.eq_ignore_ascii_case("x") {
        return Ok(HairMetadata::default());
    }
    let (offset, frame) = text.split_once(':').unwrap_or((text, "0"));
    let (x, y) = offset
        .split_once(',')
        .ok_or_else(|| format!("bad hair offset {text:?}"))?;
    Ok(HairMetadata {
        offset: (number(x)?, number(y)?),
        frame: number(frame.trim())?,
        present: true,
        carry_y: 0,
    })
}

fn parse_frame_numbers(text: &str) -> Result<Vec<usize>, String> {
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let mut result = Vec::new();
    for part in text.split(',') {
        let part = part.trim();
        if let Some((first, last)) = part.split_once('-') {
            let first = number::<isize>(first)?;
            let last = number::<isize>(last)?;
            if first < 0 || last < 0 {
                return Err(format!("bad frames {text:?}"));
            }
            let step = if last >= first { 1 } else { -1 };
            let mut current = first;
            loop {
                result.push(current as usize);
                if current == last {
                    break;
                }
                current += step;
            }
        } else if let Some((frame, count)) = part.split_once('*') {
            result.extend(std::iter::repeat_n(
                number::<usize>(frame)?,
                number::<usize>(count)?,
            ));
        } else {
            result.push(number(part)?);
        }
    }
    Ok(result)
}

fn number<T: std::str::FromStr>(text: &str) -> Result<T, String> {
    text.trim()
        .parse()
        .map_err(|_| format!("bad number {text:?}"))
}

fn parse_choices(text: &str) -> Result<Vec<(String, f32)>, String> {
    if text.is_empty() {
        return Ok(Vec::new());
    }
    text.split(',')
        .map(|part| {
            let (id, weight) = part.split_once(':').unwrap_or((part, "1"));
            Ok((id.trim().to_owned(), number(weight.trim())?))
        })
        .collect()
}

/// One `Sprite.OnFrameChange` callback: the clip and frame that just became
/// the visible texture. The level turns these into footstep and handhold
/// sounds after the renderer returns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameChange {
    pub animation: String,
    pub frame: usize,
}

/// Calc.Chance rounds to float, but Chooser compares a double to cumulative weights.
pub(crate) fn choose_idle(random: &mut Random, backpack: bool, hot: bool) -> Option<&'static str> {
    if !random.chance(0.2) {
        return None;
    }
    let (a, ab, total) = match (backpack, hot) {
        (false, _) => (1.0, 4.0, 7.0),
        (true, true) => (5.0, 8.0, 8.0),
        (true, false) => (5.0, 8.0, 9.0),
    };
    let roll = random.next_f64() * total;
    Some(if roll < a {
        "idleA"
    } else if roll < ab {
        "idleB"
    } else {
        "idleC"
    })
}

/// Per-player animation, scale, color and hair state.
#[derive(Clone, Debug)]
pub struct PlayerRenderer {
    mode: SpriteMode,
    /// Play and XML transitions preserve case. Finite clips clear this ID
    /// while keeping the lookup key and drawable frame of the last clip.
    animation_id: String,
    last_animation: String,
    /// The retained texture remains drawable after the current ID is cleared.
    retained_frame: Option<AnimationFrame>,
    frame: usize,
    timer: f32,
    animating: bool,
    facing: Facing,
    position: Vec2,
    scale: Vec2,
    rotation: f32,
    tint: [u8; 4],
    hair_color: [u8; 4],
    hair_flash: f32,
    last_dashes: i32,
    hair_wave: f32,
    hair: Vec<Vec2>,
    hair_step: Vec2,
    hair_facing_step: f32,
    hair_approach: f32,
    hair_y_sine: f32,
    wind_hair_timer: f32,
    fast_jump: bool,
    was_ducking: bool,
    highest_air_y: f32,
    temple_fall: bool,
    death: Option<DeathView>,
    random: Random,
}

#[derive(Clone, Copy, Debug)]
struct DeathView {
    facing: Facing,
    initial_hair: [u8; 4],
}

impl PlayerRenderer {
    /// Shows what moves: see [`crate::motion`]. `id` tells bodies apart.
    pub(crate) fn moves(&mut self, tour: &mut Tour, id: usize) {
        tour.with_id("body", id, &mut self.position);
        for (index, strand) in self.hair.iter_mut().enumerate() {
            tour.with_id("hair", id * 100 + index, strand);
        }
    }

    pub fn new(player: &Player, state: &RenderState) -> Self {
        Self::with_seed(player, state, 0)
    }

    /// `seed` drives weighted animation choices reproducibly in headless runs.
    pub fn with_seed(player: &Player, state: &RenderState, seed: i32) -> Self {
        let mode = SpriteMode::from(state);
        let (x, y) = player.position();
        let position = vec2(x as f32, y as f32);
        let mut renderer = Self::at(mode, position, player.facing, seed);
        renderer.last_dashes = player.dashes;
        renderer.was_ducking = player.is_ducking();
        renderer.reset_hair();
        renderer
    }

    fn at(mode: SpriteMode, position: Vec2, facing: Facing, seed: i32) -> Self {
        Self {
            mode,
            animation_id: "idle".into(),
            last_animation: "idle".into(),
            retained_frame: None,
            frame: 0,
            timer: 0.0,
            animating: true,
            facing,
            position,
            scale: vec2(1.0, 1.0),
            rotation: 0.0,
            tint: WHITE,
            hair_color: mode.normal_hair(),
            hair_flash: 0.0,
            last_dashes: 0,
            hair_wave: 0.0,
            hair: vec![Vec2::ZERO; 4],
            hair_step: vec2(0.0, 2.0),
            hair_facing_step: 0.5,
            hair_approach: 64.0,
            hair_y_sine: 0.0,
            wind_hair_timer: 0.0,
            fast_jump: false,
            was_ducking: false,
            highest_air_y: position.y,
            temple_fall: false,
            death: None,
            random: Random::new(seed),
        }
    }

    /// Recorded actors own a sprite and hair, but no player or physics state.
    pub(crate) fn for_playback(mode: SpriteMode, position: Vec2) -> Self {
        Self::at(mode, position, Facing::Right, 0)
    }

    /// Badeline, when a story picks her images and this adds only the hair.
    pub(crate) fn for_figure(position: Vec2, facing: Facing) -> Self {
        let mut renderer = Self::at(SpriteMode::MadelineAsBadeline, position, facing, 0);
        renderer.reset_hair();
        renderer
    }

    /// Shows this image of the gameplay atlas and moves the hair after it. A
    /// negative width mirrors it.
    pub(crate) fn follow_figure(
        &mut self,
        art: &PlayerArt,
        image: &str,
        at: Vec2,
        scale: Vec2,
        hair: [u8; 4],
        delta: f32,
    ) -> Result<(), String> {
        self.animation_id.clear();
        self.retained_frame = Some(AnimationFrame { name: image.into() });
        self.scale = vec2(scale.x.abs(), scale.y);
        self.facing = if scale.x < 0.0 {
            Facing::Left
        } else {
            Facing::Right
        };
        self.hair_color = hair;
        self.hair_wave += delta * 4.0;
        self.update_hair(art, at, true, delta)
    }

    /// Returns whether Play actually changed the clip. Empty and unknown IDs
    /// leave the last frame in place, including the end of a finite animation.
    pub(crate) fn set_playback_frame(
        &mut self,
        art: &PlayerArt,
        animation: &str,
        scale: Vec2,
        hair: [u8; 4],
    ) -> bool {
        self.scale = vec2(scale.x.abs(), scale.y);
        if scale.x != 0.0 {
            self.facing = if scale.x < 0.0 {
                Facing::Left
            } else {
                Facing::Right
            };
        }
        self.hair_color = hair;
        if self.mode == SpriteMode::Playback {
            self.tint = hair;
        }
        animation != self.animation_id
            && !animation.is_empty()
            && self.play_checked(art, animation).is_ok()
    }

    pub fn mode(&self) -> SpriteMode {
        self.mode
    }

    pub(crate) fn current_animation_id(&self) -> &str {
        &self.animation_id
    }

    /// The active key in the case-insensitive sprite bank.
    pub fn animation(&self) -> Option<&str> {
        (!self.animation_id.is_empty()).then_some(self.last_animation.as_str())
    }

    pub fn last_animation(&self) -> &str {
        &self.last_animation
    }

    pub fn animation_frame(&self) -> usize {
        self.frame
    }

    /// A cutscene can turn the current sprite to a specific frame.
    pub(crate) fn set_animation_frame_recording(
        &mut self,
        art: &PlayerArt,
        frame: usize,
        changes: &mut Vec<FrameChange>,
    ) {
        let before = self.displayed_name(art).map(str::to_owned);
        let animation = &art.data(self.mode).animations[&self.last_animation];
        self.timer = 0.0;
        self.frame = frame % animation.frames.len();
        self.retained_frame = Some(animation.frames[self.frame].clone());
        let after = self.displayed_name(art).map(str::to_owned);
        if before != after {
            changes.push(FrameChange {
                animation: self.animation_id.clone(),
                frame: self.frame,
            });
        }
    }

    /// Player.Added remembers the new dash count without flashing the hair.
    /// The same sprite and hair travel between the two room origins.
    pub(crate) fn rejoin(&mut self, player: &Player, offset: Vec2) {
        self.last_dashes = player.dashes;
        for node in &mut self.hair {
            *node += offset;
        }
    }

    /// Synchronizes a spawn or scene facing without resetting the current clip.
    pub fn set_facing(&mut self, facing: Facing) {
        self.facing = facing;
    }

    /// The current frame's carry offset, scaled like `PlayerSprite.CarryYOffset`.
    /// Pass this to `World::hands_offset` after updating the renderer.
    pub fn carry_y_offset(&self, art: &PlayerArt) -> f32 {
        self.body_frame(art).map_or(0.0, |frame| {
            art.carry_y_for_frame(&frame.name) as f32 * self.scale.y
        })
    }

    pub fn hair_color(&self) -> [u8; 4] {
        self.hair_color
    }

    pub fn hair_nodes(&self) -> &[Vec2] {
        &self.hair
    }

    fn body_frame<'a>(&'a self, art: &'a PlayerArt) -> Option<&'a AnimationFrame> {
        if let Some(id) = self.animation() {
            return art
                .data(self.mode)
                .animations
                .get(id)?
                .frames
                .get(self.frame);
        }
        self.retained_frame.as_ref()
    }

    /// The atlas frame currently shown. `Sprite.SetFrame` calls `OnFrameChange`
    /// only when this changes.
    fn displayed_name<'a>(&'a self, art: &'a PlayerArt) -> Option<&'a str> {
        self.body_frame(art).map(|frame| frame.name.as_str())
    }

    /// Advances one visual tick. The old animation advances before a new motion
    /// is selected, matching `base.Update()` followed by `Player.UpdateSprite`.
    pub fn update<W: World>(
        &mut self,
        art: &PlayerArt,
        player: &Player,
        world: &W,
        state: &RenderState,
        events: &[Event],
    ) -> Result<(), String> {
        self.update_recording(art, player, world, state, events, &mut Vec::new(), None)
    }

    /// Like [`PlayerRenderer::update`], also reporting every frame change that
    /// the original's `Sprite.OnFrameChange` would see.
    pub(crate) fn update_recording<W: World>(
        &mut self,
        art: &PlayerArt,
        player: &Player,
        world: &W,
        state: &RenderState,
        events: &[Event],
        changes: &mut Vec<FrameChange>,
        idle: Option<(&mut Random, bool)>,
    ) -> Result<(), String> {
        self.set_mode(SpriteMode::from(state));
        self.hair_wave += player.step * 4.0;
        self.update_hair_parameters(player, state);

        if player.state() == State::Dead {
            self.position = player.death().map_or(self.position, |death| death.position);
            self.update_death(art, player, state, changes)?;
            return Ok(());
        }
        self.death = None;
        self.rotation = 0.0;
        self.tint = WHITE;
        // The sprite updates before the state machine can start a throw.
        self.advance_animation_recording(
            art,
            if world.space() { player.step * 0.5 } else { player.step },
            changes,
            idle.filter(|_| player.idle_timer > 3.0),
        )?;
        for event in events {
            self.handle_event_recording(art, player, event, changes)?;
        }
        let (x, y) = player.position();
        self.position = vec2(x as f32, y as f32) + state.render_offset;
        self.update_motion_scale(player, world, state);
        self.approach_scale(player.step);

        if player.state() == State::Respawn {
            self.update_hair_color(player);
            return Ok(());
        }
        if player.state() == State::TempleFall {
            // TempleFallCoroutine owns this clip; UpdateSprite explicitly skips
            // state 20 rather than replacing it with ordinary motion selection.
            if !self.temple_fall {
                self.temple_fall = true;
                self.play_checked_recording(art, "fallFast", changes)?;
            }
            self.update_hair_color(player);
            self.was_ducking = player.is_ducking();
            return Ok(());
        }
        self.temple_fall = false;
        if player.on_ground() {
            self.highest_air_y = self.position.y;
        } else {
            self.highest_air_y = self.highest_air_y.min(self.position.y);
        }
        self.choose_animation_recording(art, player, world, state, changes)?;
        self.update_hair_color(player);
        self.was_ducking = player.is_ducking();
        Ok(())
    }

    /// Synchronizes the sprite position without advancing hair nodes.
    pub fn sync_position(&mut self, player: &Player, render_offset: Vec2) {
        if player.state() == State::Dead {
            self.position = player.death().map_or(self.position, |death| death.position);
        } else {
            let (x, y) = player.position();
            self.position = vec2(x as f32, y as f32) + render_offset;
        }
    }

    /// Matches `PlayerHair.AfterUpdate`, after all entity movement.
    pub fn after_update(
        &mut self,
        art: &PlayerArt,
        player: &Player,
        state: &RenderState,
    ) -> Result<(), String> {
        // Movers and scenes later in the level tick may have moved the player
        // since `update` sampled its position.
        self.sync_position(player, state.render_offset);
        self.update_hair(art, self.position, state.simulate_motion, player.step)
    }

    pub(crate) fn update_hair(
        &mut self,
        art: &PlayerArt,
        position: Vec2,
        simulate_motion: bool,
        delta: f32,
    ) -> Result<(), String> {
        self.position = position;
        let frame = self.body_frame(art).ok_or("player has no drawable frame")?;
        let metadata = art.hair_for_frame(&frame.name);
        if self.hair.is_empty() {
            return Ok(());
        }
        let facing = self.facing.sign() as f32;
        let offset = vec2(
            metadata.offset.0 as f32 * facing,
            metadata.offset.1 as f32,
        );
        self.hair[0] = self.position + vec2(0.0, -9.0 * self.scale.y) + offset;
        let count = self.hair.len();
        let mut target = self.hair[0]
            + vec2(
                -facing * self.hair_facing_step * 2.0,
                self.hair_wave.sin() * self.hair_y_sine,
            )
            + self.hair_step;
        let mut previous = self.hair[0];
        for index in 1..count {
            if self.hair.len() <= index {
                self.hair.push(self.hair[index - 1]);
            }
            if simulate_motion {
                let approach = (1.0 - index as f32 / count as f32 * 0.5) * self.hair_approach;
                self.hair[index] = approach_vec(self.hair[index], target, approach * delta);
            }
            let difference = self.hair[index] + previous * -1.0;
            if difference.length() > 3.0 {
                self.hair[index] = previous + difference * (3.0 / difference.length());
            }
            target = self.hair[index]
                + vec2(
                    -facing * self.hair_facing_step,
                    (self.hair_wave + index as f32 * 0.8).sin() * self.hair_y_sine,
                )
                + self.hair_step;
            previous = self.hair[index];
        }
        Ok(())
    }

    /// Draws hair behind the body, then the body. Death burst effects and the
    /// respawn effect belong to the level, not this sprite renderer.
    pub fn draw(
        &self,
        art: &PlayerArt,
        atlas: &Atlas,
        textures: &[Image],
        player: &Player,
        frame: &mut Frame,
        view: (i32, i32),
    ) -> Result<(), String> {
        if player.death().is_some_and(|death| death.burst.is_some())
            || player.state() == State::Respawn
        {
            return Ok(());
        }
        self.draw_pose(art, atlas, textures, view, &mut |x, y, color| {
            frame.blend(x, y, color)
        })
    }

    /// The same pose can be painted into the room, a trail mask or a slide.
    pub(crate) fn draw_pose(
        &self,
        art: &PlayerArt,
        atlas: &Atlas,
        textures: &[Image],
        view: (i32, i32),
        frame: &mut impl FnMut(i32, i32, [u8; 4]),
    ) -> Result<(), String> {
        self.draw_hair_behind(art, atlas, textures, view, frame)?;
        let body = self.body_frame(art).ok_or("player has no drawable frame")?;
        let sprite = atlas
            .sprite(&body.name)
            .ok_or_else(|| format!("atlas lost {}", body.name))?;
        draw_sprite(
            frame,
            textures,
            sprite,
            self.render_position(),
            view,
            art.data(self.mode).origin,
            vec2(self.scale.x * self.facing.sign() as f32, self.scale.y),
            self.rotation,
            self.tint,
        )?;
        if self.animation() == Some("startstarfly") {
            let total = art.data(self.mode).animations["startstarfly"].frames.len();
            let progress = self.frame as f32 / total as f32;
            let white = atlas
                .frame("characters/player/startStarFlyWhite", self.frame)
                .ok_or("atlas has no startStarFlyWhite frame")?;
            draw_sprite(
                frame,
                textures,
                white,
                self.render_position(),
                view,
                art.data(self.mode).origin,
                vec2(self.scale.x * self.facing.sign() as f32, self.scale.y),
                self.rotation,
                scale_color(FLY_HAIR, progress),
            )?;
        }
        Ok(())
    }

    /// The hair of the pose, without the body that goes over it.
    pub(crate) fn draw_hair_behind(
        &self,
        art: &PlayerArt,
        atlas: &Atlas,
        textures: &[Image],
        view: (i32, i32),
        frame: &mut impl FnMut(i32, i32, [u8; 4]),
    ) -> Result<(), String> {
        let body = self.body_frame(art).ok_or("player has no drawable frame")?;
        let metadata = art.hair_for_frame(&body.name);
        if !metadata.present {
            return Ok(());
        }
        let hair_root = vec2(self.hair[0].x.floor(), self.hair[0].y.floor());
        self.draw_hair(atlas, textures, frame, view, metadata, hair_root)
    }

    fn set_mode(&mut self, mode: SpriteMode) {
        if self.mode != mode {
            self.mode = mode;
            self.hair_color = mode.normal_hair();
            self.retained_frame = None;
            self.animation_id = "idle".into();
            self.last_animation = "idle".into();
            self.frame = 0;
            self.timer = 0.0;
        }
    }

    /// Applies the visual reaction to one gameplay event when the level drains it.
    pub fn handle_event(
        &mut self,
        art: &PlayerArt,
        player: &Player,
        event: &Event,
    ) -> Result<(), String> {
        self.handle_event_recording(art, player, event, &mut Vec::new())
    }

    pub(crate) fn handle_event_recording(
        &mut self,
        art: &PlayerArt,
        player: &Player,
        event: &Event,
        changes: &mut Vec<FrameChange>,
    ) -> Result<(), String> {
        match *event {
            Event::Jumped(_) => self.scale = vec2(0.6, 1.4),
            Event::Landed(speed) => {
                let squish = (speed / 240.0).min(1.0);
                self.scale = vec2(1.0 + 0.6 * squish, 1.0 - 0.6 * squish);
                // The ground check resets the fall height before movement.
                // A leftover fraction can still cause a landing on that turn.
                if !player.on_ground()
                    && self.highest_air_y < player.position().1 as f32 - 50.0
                    && speed >= 160.0
                    && player.speed.x.abs() >= 90.0
                {
                    self.play_checked_recording(art, "runStumble", changes)?;
                }
            }
            Event::TempleLanded { dashes } => {
                self.play_checked_recording(
                    art,
                    if dashes <= 1 { "fallPose" } else { "idle" },
                    changes,
                )?;
                self.scale.y = 0.7;
            }
            Event::ThrewHeld => self.play_checked_recording(art, "throw", changes)?,
            Event::ClimbedLedge => self.fast_jump = false,
            _ => {}
        }
        Ok(())
    }

    fn update_death(
        &mut self,
        art: &PlayerArt,
        player: &Player,
        state: &RenderState,
        changes: &mut Vec<FrameChange>,
    ) -> Result<(), String> {
        let Some(death) = player.death() else {
            return Ok(());
        };
        if death.burst.is_some() {
            return Ok(());
        }
        let direction = state.death_direction;
        // `PlayerDeadBody` skips Awake's clip selection and DeathRoutine's
        // knockback tween when bounce is zero. The existing sprite still updates.
        if self.death.is_none() {
            let sideways = direction != Vec2::ZERO && direction.x.abs() > direction.y.abs();
            let facing = if sideways {
                if direction.x > 0.0 { Facing::Left } else { Facing::Right }
            } else {
                self.facing
            };
            self.death = Some(DeathView {
                facing,
                initial_hair: self.hair_color,
            });
            self.facing = facing;
            if direction != Vec2::ZERO {
                let animation = if sideways {
                    "deadside"
                } else if direction.y < 0.0 {
                    "deadup"
                } else {
                    "deaddown"
                };
                self.play_checked_recording(art, animation, changes)?;
                self.scale = vec2(1.5, 1.5);
            }
        }
        self.advance_animation_recording(art, player.step, changes, None)?;
        if direction != Vec2::ZERO {
            let eased = state.death_progress.clamp(0.0, 1.0);
            let scale = 1.5 - eased * 0.5;
            self.scale = vec2(scale, scale);
            self.rotation = (eased * 4.0).floor() * std::f32::consts::TAU;
        }
        let view = self.death.unwrap();
        self.facing = view.facing;
        self.hair_color = if self.frame == 0 {
            WHITE
        } else {
            view.initial_hair
        };
        Ok(())
    }

    fn update_motion_scale<W: World>(&mut self, player: &Player, world: &W, state: &RenderState) {
        let ducking = player.is_ducking();
        if ducking != self.was_ducking {
            self.scale = if ducking {
                vec2(1.4, 0.6)
            } else {
                vec2(0.8, 1.2)
            };
        }
        if player.move_x != 0 && self.facing.sign() != player.move_x && ducking {
            self.scale = vec2(0.8, 1.2);
        }
        self.facing = player.facing;

        if state.move_y == 1 {
            let space = if world.space() { 0.6 } else { 1.0 };
            let slow = 160.0 * space;
            let fast = 240.0 * space;
            let half = slow + (fast - slow) * 0.5;
            if player.speed.y >= slow && player.speed.y >= half {
                let amount = ((player.speed.y - half) / (fast - half)).min(1.0);
                self.scale = vec2(1.0 - 0.5 * amount, 1.0 + 0.5 * amount);
            }
        }
    }

    fn approach_scale(&mut self, step: f32) {
        self.scale.x = approach(self.scale.x, 1.0, SCALE_APPROACH * step);
        self.scale.y = approach(self.scale.y, 1.0, SCALE_APPROACH * step);
    }

    fn update_hair_color(&mut self, player: &Player) {
        if player.state() == State::Fly && player.flight_time().is_some() {
            self.tint = FLY_HAIR;
            self.hair_color = FLY_HAIR;
        } else if player.dashes == 0 && player.dashes < player.inventory.dashes {
            self.hair_color = lerp_color(self.hair_color, USED_HAIR, 6.0 * player.step);
        } else if player.dashes != self.last_dashes {
            self.hair_color = WHITE;
            self.hair_flash = HAIR_FLASH_TIME;
        } else if self.hair_flash <= 0.0 {
            self.hair_color = if player.dashes == 2 {
                TWO_DASHES_HAIR
            } else {
                self.mode.normal_hair()
            };
        } else {
            self.hair_color = WHITE;
            self.hair_flash -= player.step;
        }
        self.last_dashes = player.dashes;
    }

    fn update_hair_parameters(&mut self, player: &Player, state: &RenderState) {
        let count = match player.state() {
            State::RedDash => 1,
            State::Fly if player.flight_time().is_some() => 7,
            State::Fly => 4,
            _ if player.dashes > 1 => 5,
            _ => 4,
        };
        self.hair.resize(count, self.position);
        if player.wind_timeout > 0.0 && player.wind_direction.x != 0.0 {
            self.wind_hair_timer += player.step * 8.0;
            self.hair_step = vec2(player.wind_direction.x * 5.0, self.wind_hair_timer.sin());
            self.hair_facing_step = 0.0;
            self.hair_approach = 128.0;
            self.hair_y_sine = 0.0;
        } else if player.dashes > 1 {
            self.hair_step = vec2(
                (state.scene_time * 2.0).sin() * 0.7 - player.facing.sign() as f32 * 3.0,
                (state.scene_time).sin() + player.wind_direction.y * 2.0,
            );
            self.hair_facing_step = 0.0;
            self.hair_approach = 90.0;
            self.hair_y_sine = 1.0;
        } else {
            self.hair_step = vec2(0.0, 2.0 + player.wind_direction.y * 0.5);
            self.hair_facing_step = 0.5;
            self.hair_approach = 64.0;
            self.hair_y_sine = 0.0;
        }
    }

    fn choose_animation_recording<W: World>(
        &mut self,
        art: &PlayerArt,
        player: &Player,
        world: &W,
        state: &RenderState,
        changes: &mut Vec<FrameChange>,
    ) -> Result<(), String> {
        if let Some(clip) = player.scripted_animation() {
            // The finite recovery keeps its final image until control returns.
            if self.last_animation.eq_ignore_ascii_case(clip) {
                return Ok(());
            }
            return self.play_checked_recording(art, clip, changes);
        }
        let speed = player.speed;
        let hitbox = player.hitbox();
        let solid = |rect| world.solid_in(rect).is_some();
        let current = self.animation();
        let last = self.last_animation.as_str();
        let carrying = player.holding().is_some();
        let next = match player.state() {
            // Each intro starts its animation once. Let the walk speed up
            // via its XML transition and the wake-up hold its final image.
            State::WalkIn if !player.is_walking_in() => "idle",
            State::WalkIn if last == "runfast" => return Ok(()),
            State::WalkIn => "runSlow",
            State::WakeUp if player.is_asleep() => "asleep",
            State::WakeUp if last == "wakeup" => return Ok(()),
            State::WakeUp => "wakeUp",
            // The sprite reaches its loop while the flight is still waiting
            // for the player to stop, before the launch.
            State::Fly if current != Some("starfly") && player.flight_time().is_none() => {
                "startStarFly"
            }
            State::Fly => "starFly",
            State::CassetteFlight => "bubble",
            State::SummitLaunch => "launch",
            // UpdateSprite leaves an active throw to the sprite bank's transition.
            _ if current == Some("throw") && player.in_control() => return Ok(()),
            State::Attract => "fallFast",
            State::Pickup => "pickup",
            // The scene starts its own clip. Let it advance or hold its final frame.
            State::Frozen => return Ok(()),
            State::Dummy if player.dummy_animation.is_some() => return Ok(()),
            State::Dummy if player.on_ground() && player.dummy_animation_speed.x == 0.0 => "idle",
            State::Dummy if player.on_ground() => "walk",
            State::Dummy if player.dummy_animation_speed.y < 0.0 => "jumpSlow",
            State::Dummy => "fallSlow",
            State::DreamDash => {
                if matches!(current, Some("dreamdashin" | "dreamdashloop")) {
                    return Ok(());
                }
                "dreamDashIn"
            }
            State::Swim if state.move_y > 0 => "swimDown",
            State::Swim if state.move_y < 0 => "swimUp",
            State::Swim => "swimIdle",
            _ if is_dream_dashing(last) && last != "dreamdashout" => "dreamDashOut",
            _ if current == Some("dreamdashout") => "dreamDashOut",
            _ if player.is_dash_attacking() => {
                if player.on_ground()
                    && player.dash_direction().y == 0.0
                    && !player.is_ducking()
                    && speed.x != 0.0
                    && player.move_x == -sign(speed.x)
                {
                    "skid"
                } else if player.is_ducking() {
                    "duck"
                } else {
                    "dash"
                }
            }
            State::Climb if state.last_climb_move < 0 => "climbUp",
            State::Climb if state.last_climb_move > 0 => "wallslide",
            State::Climb if !solid(hitbox.offset(player.facing.sign(), 6)) => "dangling",
            // Looking back uses the held input even during forced movement.
            State::Climb if state.move_x == -player.facing.sign() => {
                if current == Some("climblookback") {
                    "climbLookBack"
                } else {
                    "climbLookBackStart"
                }
            }
            State::Climb => "wallslide",
            _ if player.is_ducking() && player.state() == State::Normal => "duck",
            _ if player.on_ground() => {
                self.fast_jump = false;
                let current = self.animation();
                if !carrying
                    && player.move_x != 0
                    && solid(hitbox.offset(player.move_x, 0))
                    && !world.unclimbable_in(hitbox.offset(player.move_x, 0), true)
                {
                    "push"
                } else if speed.x.abs() <= 25.0 && player.move_x == 0 {
                    // UpdateSprite checks two points against solids. Only the
                    // jump-through check moves the whole player collider.
                    let (x, y) = player.position();
                    let edge = |side| {
                        !solid(Rect::new(x + side, y + 2, 1, 1))
                            && !solid(Rect::new(x + side * 4, y + 2, 1, 1))
                            && world.jump_throughs_in(hitbox.offset(side * 4, 2)).is_empty()
                    };
                    let facing = player.facing.sign();
                    if carrying {
                        "idle_carry"
                    } else if edge(facing) {
                        "edge"
                    } else if edge(-facing) {
                        "edgeBack"
                    } else if state.move_y == -1 {
                        if last == "lookup" {
                            return Ok(());
                        }
                        "lookUp"
                    } else if current.is_some_and(|id| id.contains("idle") && id != "idle_carry") {
                        return Ok(());
                    } else {
                        "idle"
                    }
                } else if carrying {
                    "runSlow_carry"
                } else if sign(speed.x) == -player.move_x && player.move_x != 0 {
                    if speed.x.abs() > 90.0 {
                        "skid"
                    } else if current == Some("skid") {
                        "skid"
                    } else {
                        "flip"
                    }
                } else if player.wind_timeout > 0.0
                    && player.wind_direction.x != 0.0
                    && player.facing.sign() == -sign(player.wind_direction.x)
                {
                    "runWind"
                } else if !is_running(last)
                    || last == "runwind"
                    || last == "runslow_carry" && !carrying
                {
                    if speed.x.abs() < 45.0 {
                        "runSlow"
                    } else {
                        "runFast"
                    }
                } else {
                    return Ok(());
                }
            }
            _ if state.wall_slide_dir != 0 && !carrying => "wallslide",
            _ if speed.y < 0.0 => {
                if carrying {
                    "jumpSlow_carry"
                } else if self.fast_jump || speed.x.abs() > 90.0 {
                    self.fast_jump = true;
                    "jumpFast"
                } else {
                    "jumpSlow"
                }
            }
            _ if carrying => "fallSlow_carry",
            _ if self.fast_jump || speed.y >= 160.0 || world.space() => {
                self.fast_jump = true;
                if last == "fallfast" {
                    return Ok(());
                } else {
                    "fallFast"
                }
            }
            _ => "fallSlow",
        };
        self.play_checked_recording(art, next, changes)
    }

    pub(crate) fn play_checked(&mut self, art: &PlayerArt, id: &str) -> Result<(), String> {
        self.play_checked_recording(art, id, &mut Vec::new())
    }

    pub(crate) fn play_checked_recording(
        &mut self,
        art: &PlayerArt,
        id: &str,
        changes: &mut Vec<FrameChange>,
    ) -> Result<(), String> {
        if self.animation_id == id {
            return Ok(());
        }
        let before = self.displayed_name(art).map(str::to_owned);
        let key = id.to_ascii_lowercase();
        let animation = art
            .data(self.mode)
            .animations
            .get(&key)
            .ok_or_else(|| format!("player sprite has no animation {key:?}"))?;
        self.animation_id = id.to_owned();
        self.last_animation = key;
        self.frame = 0;
        self.timer = 0.0;
        self.retained_frame = Some(animation.frames[0].clone());
        self.animating = animation.delay > 0.0;
        self.record_frame_change(art, before, changes);
        Ok(())
    }

    pub(crate) fn advance_animation(&mut self, art: &PlayerArt, seconds: f32) -> Result<(), String> {
        self.advance_animation_recording(art, seconds, &mut Vec::new(), None)
    }

    pub(crate) fn advance_animation_recording(
        &mut self,
        art: &PlayerArt,
        seconds: f32,
        changes: &mut Vec<FrameChange>,
        idle: Option<(&mut Random, bool)>,
    ) -> Result<(), String> {
        if !self.animating {
            return Ok(());
        }
        let before = self.displayed_name(art).map(str::to_owned);
        let id = &self.last_animation;
        self.timer += seconds;
        let data = art.data(self.mode);
        let animation = data
            .animations
            .get(id)
            .ok_or_else(|| format!("player sprite has no animation {id:?}"))?;
        if self.timer.abs() < animation.delay {
            return Ok(());
        }
        // Monocle advances at most one frame per component update.
        self.frame += 1;
        self.timer -= animation.delay;
        if self.frame < animation.frames.len() {
            self.retained_frame = Some(animation.frames[self.frame].clone());
            self.record_frame_change(art, before, changes);
            return Ok(());
        }
        // OnLastFrame can replace the clip before its XML goto. Play clears
        // the fractional timer, while a normal goto keeps the remainder.
        if self.animation_id == "idle"
            && let Some((random, hot)) = idle
            && let Some(clip) = choose_idle(random, self.mode == SpriteMode::Madeline, hot)
            && data.animations.contains_key(&clip.to_ascii_lowercase())
        {
            return self.play_checked_recording(art, clip, changes);
        }
        if animation.next.is_empty() {
            self.frame = animation.frames.len() - 1;
            self.retained_frame = Some(animation.frames[self.frame].clone());
            self.animation_id.clear();
            self.animating = false;
            self.timer = 0.0;
            self.record_frame_change(art, before, changes);
            return Ok(());
        }
        let total: f32 = animation.next.iter().map(|(_, weight)| *weight).sum();
        let next = if animation.next.len() == 1 || total <= 0.0 {
            animation.next[0].0.clone()
        } else {
            let mut roll = self.random.next_f64() * f64::from(total);
            let mut chosen = animation.next.last().unwrap().0.clone();
            for (id, weight) in &animation.next {
                roll -= f64::from(*weight);
                if roll < 0.0 {
                    chosen = id.clone();
                    break;
                }
            }
            chosen
        };
        let key = next.to_ascii_lowercase();
        let next_animation = data
            .animations
            .get(&key)
            .ok_or_else(|| format!("animation {id:?} goes to missing {next:?}"))?;
        self.animation_id = next;
        self.last_animation = key;
        self.frame = 0;
        self.retained_frame = Some(next_animation.frames[0].clone());
        self.animating = next_animation.delay > 0.0;
        self.record_frame_change(art, before, changes);
        Ok(())
    }

    fn record_frame_change(
        &mut self,
        art: &PlayerArt,
        before: Option<String>,
        changes: &mut Vec<FrameChange>,
    ) {
        let after = self.displayed_name(art).map(str::to_owned);
        if before != after {
            changes.push(FrameChange {
                animation: self.animation_id.clone(),
                frame: self.frame,
            });
        }
    }

    fn render_position(&self) -> Vec2 {
        vec2(self.position.x.floor(), self.position.y.floor())
    }

    fn reset_hair(&mut self) {
        let at = self.position + vec2(-self.facing.sign() as f32 * 200.0, 200.0);
        self.hair.fill(at);
    }

    fn draw_hair(
        &self,
        atlas: &Atlas,
        textures: &[Image],
        frame: &mut impl FnMut(i32, i32, [u8; 4]),
        view: (i32, i32),
        metadata: HairMetadata,
        hair_root: Vec2,
    ) -> Result<(), String> {
        let count = self.hair.len();
        for index in 0..count {
            let sprite = if index == 0 {
                atlas.frame(BANGS_TEXTURE, metadata.frame)
            } else {
                atlas.sprite(HAIR_TEXTURE)
            }
            .ok_or_else(|| format!("atlas has no player hair frame for node {index}"))?;
            let amount = 0.25 + (1.0 - index as f32 / count as f32) * 0.75;
            let scale = vec2(
                if index == 0 {
                    self.facing.sign() as f32
                } else {
                    amount
                } * self.scale.x.abs(),
                amount,
            );
            for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
                draw_sprite(
                    frame,
                    textures,
                    sprite,
                    if index == 0 { hair_root } else { self.hair[index] } + vec2(dx as f32, dy as f32),
                    view,
                    (5.0, 5.0),
                    scale,
                    0.0,
                    BLACK,
                )?;
            }
        }
        for index in (0..count).rev() {
            let sprite = if index == 0 {
                atlas.frame(BANGS_TEXTURE, metadata.frame)
            } else {
                atlas.sprite(HAIR_TEXTURE)
            }
            .ok_or_else(|| format!("atlas has no player hair frame for node {index}"))?;
            let amount = 0.25 + (1.0 - index as f32 / count as f32) * 0.75;
            let scale = vec2(
                if index == 0 {
                    self.facing.sign() as f32
                } else {
                    amount
                } * self.scale.x.abs(),
                amount,
            );
            draw_sprite(
                frame,
                textures,
                sprite,
                if index == 0 { hair_root } else { self.hair[index] },
                view,
                (5.0, 5.0),
                scale,
                0.0,
                self.hair_color,
            )?;
        }
        Ok(())
    }
}

fn is_running(animation: &str) -> bool {
    animation == "flip" || animation.starts_with("run")
}

fn is_dream_dashing(animation: &str) -> bool {
    animation.starts_with("dreamdash")
}

fn sign(value: f32) -> i32 {
    i32::from(value > 0.0) - i32::from(value < 0.0)
}

fn approach(value: f32, target: f32, amount: f32) -> f32 {
    if value > target {
        (value - amount).max(target)
    } else {
        (value + amount).min(target)
    }
}

fn approach_vec(value: Vec2, target: Vec2, amount: f32) -> Vec2 {
    if amount == 0.0 || value == target {
        return value;
    }
    let difference = target + value * -1.0;
    if difference.length() < amount {
        return target;
    }
    value + difference * (amount / difference.length())
}

fn lerp_color(from: [u8; 4], to: [u8; 4], amount: f32) -> [u8; 4] {
    let amount = amount.clamp(0.0, 1.0);
    let mut result = [0; 4];
    for (out, (&a, &b)) in result.iter_mut().zip(from.iter().zip(&to)) {
        *out = (a as f32 + (b as f32 - a as f32) * amount) as u8;
    }
    result
}

fn scale_color(color: [u8; 4], amount: f32) -> [u8; 4] {
    color.map(|channel| (f32::from(channel) * amount) as u8)
}

/// Draws a trimmed atlas sprite around an untrimmed-frame origin.
fn draw_sprite(
    frame: &mut impl FnMut(i32, i32, [u8; 4]),
    textures: &[Image],
    sprite: &Sprite,
    at: Vec2,
    view: (i32, i32),
    origin: (f32, f32),
    scale: Vec2,
    rotation: f32,
    tint: [u8; 4],
) -> Result<(), String> {
    if scale.x == 0.0 || scale.y == 0.0 {
        return Ok(());
    }
    let texture = textures
        .get(sprite.source)
        .ok_or_else(|| format!("atlas source {} is not loaded", sprite.source))?;
    // An afterimage takes its shape during a tick, even in a run without art.
    if texture.rgba.is_empty() {
        return Ok(());
    }
    let exact = |value: f32| if value.abs() < 1e-6 { 0.0 } else { value };
    let (sin, cos) = (exact(rotation.sin()), exact(rotation.cos()));
    let transform = |x: f32, y: f32| {
        let (x, y) = ((x - origin.0) * scale.x, (y - origin.1) * scale.y);
        (
            at.x + x * cos - y * sin - view.0 as f32,
            at.y + x * sin + y * cos - view.1 as f32,
        )
    };
    let a = transform(0.0, 0.0);
    let b = transform(sprite.width as f32, 0.0);
    let c = transform(0.0, sprite.height as f32);
    let d = transform(sprite.width as f32, sprite.height as f32);
    let min_x = a.0.min(b.0).min(c.0).min(d.0).floor() as i32;
    let max_x = a.0.max(b.0).max(c.0).max(d.0).ceil() as i32;
    let min_y = a.1.min(b.1).min(c.1).min(d.1).floor() as i32;
    let max_y = a.1.max(b.1).max(c.1).max(d.1).ceil() as i32;
    for y in min_y.max(0)..max_y.min(HEIGHT as i32) {
        for x in min_x.max(0)..max_x.min(WIDTH as i32) {
            let dx = x as f32 + 0.5 - at.x + view.0 as f32;
            let dy = y as f32 + 0.5 - at.y + view.1 as f32;
            let (rx, ry) = (dx * cos + dy * sin, dy * cos - dx * sin);
            let local_x = (rx / scale.x + origin.0).floor() as i32 - sprite.draw_offset.0;
            let local_y = (ry / scale.y + origin.1).floor() as i32 - sprite.draw_offset.1;
            if !(0..sprite.clip.width as i32).contains(&local_x)
                || !(0..sprite.clip.height as i32).contains(&local_y)
            {
                continue;
            }
            let index = ((sprite.clip.y as i32 + local_y) as usize * texture.width as usize
                + (sprite.clip.x as i32 + local_x) as usize)
                * 4;
            let source = &texture.rgba[index..index + 4];
            let color = [
                (u16::from(source[0]) * u16::from(tint[0]) / 255) as u8,
                (u16::from(source[1]) * u16::from(tint[1]) / 255) as u8,
                (u16::from(source[2]) * u16::from(tint[2]) / 255) as u8,
                (u16::from(source[3]) * u16::from(tint[3]) / 255) as u8,
            ];
            frame(x, y, color);
        }
    }
    Ok(())
}

#[derive(Clone, Debug)]
struct XmlTag {
    name: String,
    attributes: Vec<(String, String)>,
    children: Vec<XmlTag>,
}

impl XmlTag {
    fn attr(&self, key: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.as_str())
    }

    fn require(&self, key: &str) -> Result<&str, String> {
        self.attr(key)
            .ok_or_else(|| format!("<{}> has no {key:?}", self.name))
    }

    fn number_or<T: std::str::FromStr>(&self, key: &str, default: T) -> Result<T, String> {
        self.attr(key).map_or(Ok(default), number)
    }

    fn number<T: std::str::FromStr>(&self, key: &str) -> Result<T, String> {
        number(self.require(key)?)
    }

    fn child(&self, name: &str) -> Option<&XmlTag> {
        self.children.iter().find(|tag| tag.name == name)
    }

    fn descendants<'a>(&'a self, name: &str) -> Vec<&'a XmlTag> {
        fn visit<'a>(tag: &'a XmlTag, name: &str, found: &mut Vec<&'a XmlTag>) {
            for child in &tag.children {
                if child.name == name {
                    found.push(child);
                }
                visit(child, name, found);
            }
        }
        let mut found = Vec::new();
        visit(self, name, &mut found);
        found
    }
}

struct XmlParser<'a> {
    rest: &'a str,
}

impl<'a> XmlParser<'a> {
    fn new(xml: &'a str) -> Self {
        Self { rest: xml }
    }

    fn parse(mut self) -> Result<XmlTag, String> {
        let mut stack: Vec<XmlTag> = Vec::new();
        let mut root = None;
        while let Some(start) = self.rest.find('<') {
            self.rest = &self.rest[start..];
            if self.rest.starts_with("<!--") {
                self.take("-->")?;
                continue;
            }
            if self.rest.starts_with("<?") || self.rest.starts_with("<!") {
                self.take(">")?;
                continue;
            }
            if self.rest.starts_with("</") {
                let end = self.take(">")?;
                let name = end[2..end.len() - 1].trim();
                let tag = stack
                    .pop()
                    .ok_or_else(|| format!("unexpected closing {name:?}"))?;
                if tag.name != name {
                    return Err(format!("closing {name:?} does not match {:?}", tag.name));
                }
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(tag);
                } else if root.replace(tag).is_some() {
                    return Err("multiple XML document elements".into());
                }
                continue;
            }
            let end = self.rest.find('>').ok_or("cut-off XML tag")?;
            let mut text = &self.rest[1..end];
            self.rest = &self.rest[end + 1..];
            let self_closing = text.trim_end().ends_with('/');
            if self_closing {
                text = text.trim_end().trim_end_matches('/');
            }
            let (name, attributes) = parse_xml_opening(text)?;
            let tag = XmlTag {
                name,
                attributes,
                children: Vec::new(),
            };
            if self_closing {
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(tag);
                } else if root.replace(tag).is_some() {
                    return Err("multiple XML document elements".into());
                }
            } else {
                stack.push(tag);
            }
        }
        if let Some(tag) = stack.last() {
            return Err(format!("unclosed <{}>", tag.name));
        }
        root.ok_or_else(|| "XML has no document element".into())
    }

    fn take(&mut self, end: &str) -> Result<&'a str, String> {
        let at = self
            .rest
            .find(end)
            .ok_or_else(|| format!("missing {end:?}"))?;
        let taken = &self.rest[..at + end.len()];
        self.rest = &self.rest[at + end.len()..];
        Ok(taken)
    }
}

fn parse_xml_opening(text: &str) -> Result<(String, Vec<(String, String)>), String> {
    let name_end = text.find(char::is_whitespace).unwrap_or(text.len());
    let name = text[..name_end].to_owned();
    let mut rest = text[name_end..].trim_start();
    let mut attributes = Vec::new();
    while !rest.is_empty() {
        let (key, after) = rest
            .split_once('=')
            .ok_or_else(|| format!("<{name}> has a malformed attribute"))?;
        let after = after.trim_start();
        let quote = after
            .chars()
            .next()
            .filter(|c| matches!(c, '\'' | '"'))
            .ok_or_else(|| format!("<{name}> has an unquoted attribute"))?;
        let (value, after) = after[1..]
            .split_once(quote)
            .ok_or_else(|| format!("<{name}> has an unterminated attribute"))?;
        attributes.push((key.trim_end().to_owned(), decode_xml(value)?));
        rest = after.trim_start();
    }
    Ok((name, attributes))
}

fn decode_xml(text: &str) -> Result<String, String> {
    let mut output = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('&') {
        output.push_str(&rest[..start]);
        rest = &rest[start..];
        let end = rest.find(';').ok_or("unterminated XML entity")?;
        let entity = &rest[1..end];
        output.push(match entity {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            _ if entity.starts_with("#x") => {
                let value = u32::from_str_radix(&entity[2..], 16).map_err(|_| "bad XML entity")?;
                char::from_u32(value).ok_or("bad XML character")?
            }
            _ if entity.starts_with('#') => {
                let value = entity[1..]
                    .parse::<u32>()
                    .map_err(|_| "bad XML entity")?;
                char::from_u32(value).ok_or("bad XML character")?
            }
            _ => return Err(format!("unknown XML entity &{entity};")),
        });
        rest = &rest[end + 1..];
    }
    output.push_str(rest);
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::atlas::AtlasFormat;
    use crate::player::{
        BoosterId, Controls, Holdable, HoldableId, Inventory, PlayerInput, Solid, SolidId,
    };

    #[derive(Default)]
    struct TestWorld {
        floor: bool,
        holdable: Option<Holdable>,
    }

    impl World for TestWorld {
        fn bounds(&self) -> Rect {
            Rect::new(-40, -40, 400, 240)
        }

        fn solid_in(&self, area: Rect) -> Option<SolidId> {
            let floor = Rect::new(-40, 160, 400, 24);
            (self.floor && floor.overlaps(area)).then_some(SolidId(1))
        }

        fn solid(&self, id: SolidId) -> Option<Solid> {
            (id == SolidId(1)).then_some(Solid {
                position: (-40, 160),
                lift_speed: Vec2::ZERO,
            })
        }

        fn jump_throughs_in(&self, _area: Rect) -> Vec<Rect> {
            Vec::new()
        }

        fn pick_up(&mut self, area: Rect) -> Option<Holdable> {
            let found = self.holdable?;
            let at = Rect::new(
                found.position.x as i32 - 8,
                found.position.y as i32 - 16,
                16,
                22,
            );
            at.overlaps(area).then_some(found)
        }

        fn carry(&mut self, _id: HoldableId, position: Vec2) {
            if let Some(found) = &mut self.holdable {
                found.position = position;
            }
        }
    }

    fn controls(grab: bool, right: bool) -> Controls {
        Controls {
            grab,
            right: if right { 1.0 } else { 0.0 },
            ..Controls::default()
        }
    }

    fn update(
        renderer: &mut PlayerRenderer,
        art: &PlayerArt,
        player: &Player,
        world: &TestWorld,
        input: &PlayerInput,
    ) {
        let (move_x, move_y) = input.render_state();
        let state = RenderState {
            move_x,
            move_y,
            ..RenderState::default()
        };
        renderer.update(art, player, world, &state, &[]).unwrap();
    }

    fn test_art() -> PlayerArt {
        let animations = [
            "idle", "walk", "runSlow", "runFast", "jumpSlow", "jumpFast", "fallSlow",
            "fallFast", "fallPose", "launch", "pickup", "bubble", "idle_carry", "runSlow_carry",
            "jumpSlow_carry", "fallSlow_carry", "startStarFly", "starFly", "throw",
            "deadside", "deadup", "deaddown", "edge", "edgeBack",
        ];
        let xml = format!(
            r#"<Sprites><player path="characters/player/"><Origin x="4" y="8" />{}</player>
             <player_no_backpack path="characters/player_no_backpack/" copy="player" />
             <player_badeline path="characters/player_badeline/" copy="player" /></Sprites>"#,
            animations
                .iter()
                .map(|id| format!(r#"<Loop id="{id}" path="{id}" delay="0.1" />"#))
                .collect::<String>()
        );
        let names: Vec<String> = ["characters/player", "characters/player_no_backpack", "characters/player_badeline"]
            .iter()
            .flat_map(|folder| {
                animations
                    .iter()
                    .map(move |id| format!("{folder}/{id}00"))
            })
            .collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        art(&xml, &names)
    }

    fn string(text: &str) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut length = text.len();
        while length >= 0x80 {
            bytes.push(length as u8 | 0x80);
            length >>= 7;
        }
        bytes.push(length as u8);
        bytes.extend(text.as_bytes());
        bytes
    }

    fn shorts(values: &[i16]) -> Vec<u8> {
        values.iter().flat_map(|value| value.to_le_bytes()).collect()
    }

    fn atlas(names: &[&str]) -> Atlas {
        let mut bytes = [&[0; 4], &string("test")[..], &[0; 4]].concat();
        bytes.extend(shorts(&[1]));
        bytes.extend(string("Page0"));
        bytes.extend(shorts(&[names.len() as i16]));
        for name in names {
            bytes.extend(string(name));
            bytes.extend(shorts(&[0, 0, 8, 8, 0, 0, 8, 8]));
        }
        Atlas::parse(&bytes, Path::new("atlases"), AtlasFormat::Packed).unwrap()
    }

    fn art(xml: &str, names: &[&str]) -> PlayerArt {
        PlayerArt::parse(xml, &atlas(names)).unwrap()
    }

    #[test]
    fn idle_rolls_once_for_chance_and_only_again_on_success() {
        for (seed, backpack, hot, expected) in [
            (1, true, false, None),
            (14, true, false, Some("idleC")),
            (14, true, true, Some("idleB")),
            (64, true, true, Some("idleA")),
            (64, true, false, Some("idleB")),
            (64, false, true, Some("idleC")),
            (16, false, false, Some("idleB")),
            (18, false, false, Some("idleA")),
        ] {
            let mut random = Random::new(seed);
            assert_eq!(choose_idle(&mut random, backpack, hot), expected);
            let mut reference = Random::new(seed);
            reference.next();
            if expected.is_some() {
                reference.next();
            }
            assert_eq!(random.next(), reference.next());
        }
    }

    #[test]
    fn idle_waits_for_expiry_past_three_seconds_and_resets_on_incoming_speed() {
        let art = art(
            r#"<Sprites>
                <player path="p/">
                    <Anim id="idle" path="idle" delay="0.125" goto="idle"/>
                    <Anim id="idleC" path="idleC" delay="0.125" goto="idle"/>
                </player>
                <player_no_backpack path="n/" copy="player"/>
                <player_badeline path="b/" copy="player"/>
            </Sprites>"#,
            &["p/idle00", "p/idleC00"],
        );
        let mut world = TestWorld { floor: true, holdable: None };
        let mut player = Player::new((100, 160), Inventory::default());
        let mut input = PlayerInput::default();
        // Binary fractions put a loop boundary at exactly three seconds.
        player.set_step(0.0625);
        let state = RenderState::default();
        let mut visual = PlayerRenderer::new(&player, &state);
        let mut random = Random::new(14);
        let mut changes = Vec::new();
        for tick in 1..=52 {
            player.update(&mut world, &mut input);
            visual
                .update_recording(
                    &art, &player, &world, &state, &[], &mut changes, Some((&mut random, false)),
                )
                .unwrap();
            let clip = if (50..52).contains(&tick) { "idleC" } else { "idle" };
            assert_eq!(visual.current_animation_id(), clip, "tick {tick}");
            if tick < 50 {
                assert_eq!(random.clone().next(), Random::new(14).next());
            }
        }
        assert_eq!(changes.len(), 2);
        assert_eq!(changes[0].animation, "idleC");
        assert_eq!(changes[1].animation, "idle");
        assert_eq!(player.idle_timer, 3.25);
        for speed in [vec2(1.0, 0.0), vec2(0.0, -1.0)] {
            player.idle_timer = 4.0;
            player.speed = speed;
            player.update(&mut world, &mut input);
            assert_eq!(player.idle_timer, 0.0);
        }
    }

    #[test]
    fn frame_lists_expand_ranges_and_repeats() {
        assert_eq!(
            parse_frame_numbers("10-11,0-2,4*3").unwrap(),
            [10, 11, 0, 1, 2, 4, 4, 4]
        );
        assert_eq!(parse_frame_numbers("2-0").unwrap(), [2, 1, 0]);
        assert!(parse_frame_numbers("").unwrap().is_empty());
    }

    #[test]
    fn hair_metadata_distinguishes_missing_frames() {
        assert_eq!(parse_hair("x").unwrap(), HairMetadata::default());
        assert_eq!(parse_hair("").unwrap(), HairMetadata::default());
        assert_eq!(
            parse_hair("-1,-2:2").unwrap(),
            HairMetadata {
                offset: (-1, -2),
                frame: 2,
                present: true,
                carry_y: 0,
            }
        );
    }

    #[test]
    fn vector_approach_moves_by_distance() {
        assert_eq!(approach_vec(vec2(0.0, 0.0), vec2(3.0, 4.0), 1.0), vec2(0.6, 0.8));
        assert_eq!(approach_vec(vec2(0.0, 0.0), vec2(3.0, 4.0), 6.0), vec2(3.0, 4.0));
    }

    #[test]
    fn xml_reads_nested_sprite_metadata() {
        let root = XmlParser::new(
            "<?xml version=\"1.0\"?><Sprites><!-- c --><player path=\"characters/player/\"><Origin x=\"16\" y=\"32\" /><Loop id=\"idle\" path=\"idle\" delay=\"0.1\" /><Metadata><Frames path=\"idle\" hair=\"0,-2|1,-1:2\" /></Metadata></player></Sprites>",
        )
        .parse()
        .unwrap();
        let player = root.child("player").unwrap();
        assert_eq!(player.attr("path"), Some("characters/player/"));
        assert_eq!(player.child("Origin").unwrap().number::<i32>("x").unwrap(), 16);
        let metadata = player.child("Metadata").unwrap().child("Frames").unwrap();
        assert_eq!(metadata.attr("hair"), Some("0,-2|1,-1:2"));
    }

    #[test]
    fn metadata_reads_carry_offsets_by_actual_frame_name() {
        let art = art(
            r#"<Sprites>
                <player path="characters/player/">
                    <Origin x="4" y="8" />
                    <Loop id="idle" path="idle" delay="0.1" />
                    <Metadata><Frames path="idle" hair="0,-2" carry="-3" /></Metadata>
                </player>
                <player_no_backpack path="characters/player_no_backpack/" copy="player" />
                <player_badeline path="characters/player_badeline/" copy="player" />
            </Sprites>"#,
            &["characters/player/idle00"],
        );
        let metadata = art.hair_for_frame("characters/player/idle00");
        assert_eq!(metadata.offset, (0, -2));
        assert_eq!(metadata.carry_y, -3);
        assert!(metadata.present);
    }

    #[test]
    fn carry_metadata_uses_the_requested_frame_index() {
        let art = art(
            r#"<Sprites>
                <player path="characters/player/">
                    <Origin x="4" y="8" />
                    <Loop id="idle_carry" path="idle_carry" delay="0.1" />
                    <Metadata><Frames path="idle_carry" hair="0,-2|0,-2" carry="-1,-3" /></Metadata>
                </player>
                <player_no_backpack path="characters/player_no_backpack/" copy="player" />
                <player_badeline path="characters/player_badeline/" copy="player" />
            </Sprites>"#,
            &["characters/player/idle_carry00", "characters/player/idle_carry01"],
        );
        assert_eq!(art.carry_y_for_frame("characters/player/idle_carry00"), -1);
        assert_eq!(art.carry_y_for_frame("characters/player/idle_carry01"), -3);
    }

    #[test]
    fn a_finite_player_clip_takes_twice_as_many_updates_at_half_speed() {
        let art = art(
            r#"<Sprites>
                <player path="characters/player/">
                    <Anim id="fallFast" path="fall" delay="0.05" />
                </player>
                <player_no_backpack path="characters/player_no_backpack/" copy="player" />
                <player_badeline path="characters/player_badeline/" copy="player" />
            </Sprites>"#,
            &["characters/player/fall00"],
        );
        let world = TestWorld::default();
        let input = PlayerInput::default();
        for (rate, ticks) in [(1.0, 3), (0.5, 6)] {
            let mut player = Player::new((100, 120), Inventory::default());
            player.set_step(crate::player::DELTA * rate);
            player.speed.y = 160.0;
            let mut renderer = PlayerRenderer::new(&player, &RenderState::default());
            renderer.play_checked(&art, "fallFast").unwrap();
            for _ in 1..ticks {
                update(&mut renderer, &art, &player, &world, &input);
                assert_eq!(renderer.current_animation_id(), "fallFast");
            }
            update(&mut renderer, &art, &player, &world, &input);
            assert_eq!(renderer.current_animation_id(), "");
            assert_eq!(renderer.last_animation(), "fallfast");
        }
    }

    #[test]
    fn sprite_play_and_goto_preserve_case_and_a_finished_clip_keeps_its_frame() {
        let art = art(
            r#"<Sprites>
                <player path="characters/player/">
                    <Anim id="runSlow" path="run" delay="0.01" goto="runFast" />
                    <Loop id="runFast" path="fast" delay="0.01" />
                    <Anim id="fallFast" path="fall" delay="0.01" />
                </player>
                <player_no_backpack path="characters/player_no_backpack/" copy="player" />
                <player_badeline path="characters/player_badeline/" copy="player" />
            </Sprites>"#,
            &["characters/player/run00", "characters/player/fast00", "characters/player/fall00"],
        );
        let mut player = Player::new((100, 120), Inventory::default());
        let mut renderer = PlayerRenderer::new(&player, &RenderState::default());
        renderer.play_checked(&art, "RunSlow").unwrap();
        assert_eq!(renderer.current_animation_id(), "RunSlow");
        assert_eq!(renderer.animation(), Some("runslow"));
        renderer.advance_animation(&art, 1.0).unwrap();
        assert_eq!(renderer.current_animation_id(), "runFast");
        assert_eq!(renderer.body_frame(&art).unwrap().name, "characters/player/fast00");
        player.speed.y = 160.0;
        let world = TestWorld::default();
        let input = PlayerInput::default();
        update(&mut renderer, &art, &player, &world, &input);
        assert_eq!(renderer.current_animation_id(), "fallFast");
        update(&mut renderer, &art, &player, &world, &input);
        assert_eq!(renderer.current_animation_id(), "");
        assert_eq!(renderer.last_animation(), "fallfast");
        assert_eq!(renderer.body_frame(&art).unwrap().name, "characters/player/fall00");
    }

    #[test]
    fn animation_ids_are_case_insensitive_like_the_sprite_bank() {
        let art = art(
            r#"<Sprites>
                <player path="characters/player/">
                    <Origin x="4" y="8" />
                    <Loop id="dreamDashIn" path="dream" delay="0.1" />
                    <Loop id="dreamDashLoop" path="dream" delay="0.1" />
                    <Loop id="dreamDashOut" path="out" delay="0.1" />
                    <Metadata><Frames path="dream" hair="x" /></Metadata>
                </player>
                <player_no_backpack path="characters/player_no_backpack/" copy="player" />
                <player_badeline path="characters/player_badeline/" copy="player" />
            </Sprites>"#,
            &["characters/player/dream00", "characters/player/out00"],
        );
        assert!(art.frame_path(SpriteMode::Madeline, "DREAMDASHIN", 0).is_some());
        assert!(is_dream_dashing("dreamdashloop"));
        assert!(!is_dream_dashing("dreamDashLoop"));
    }

    #[test]
    fn hair_uses_the_players_position_after_later_entity_movement() {
        let art = art(
            r#"<Sprites>
                <player path="characters/player/">
                    <Origin x="4" y="8" />
                    <Loop id="idle" path="idle" delay="0.1" />
                    <Metadata><Frames path="idle" hair="0,-2" /></Metadata>
                </player>
                <player_no_backpack path="characters/player_no_backpack/" copy="player" />
                <player_badeline path="characters/player_badeline/" copy="player" />
            </Sprites>"#,
            &[
                "characters/player/idle00",
                "characters/player/bangs00",
                "characters/player/hair00",
            ],
        );
        let mut player = Player::new((10, 20), Inventory::default());
        let state = RenderState {
            render_offset: vec2(2.0, 3.0),
            ..RenderState::default()
        };
        let mut renderer = PlayerRenderer::new(&player, &state);
        player.set_position((30, 40));
        renderer.after_update(&art, &player, &state).unwrap();
        assert_eq!(renderer.hair_nodes()[0], vec2(32.0, 32.0));
    }

    #[test]
    fn hair_without_motion_keeps_nodes_but_still_clamps_distance() {
        let art = art(
            r#"<Sprites>
                <player path="characters/player/">
                    <Origin x="4" y="8" />
                    <Loop id="idle" path="idle" delay="0.1" />
                    <Metadata><Frames path="idle" hair="0,-2" /></Metadata>
                </player>
                <player_no_backpack path="characters/player_no_backpack/" copy="player" />
                <player_badeline path="characters/player_badeline/" copy="player" />
            </Sprites>"#,
            &[
                "characters/player/idle00",
                "characters/player/bangs00",
                "characters/player/hair00",
            ],
        );
        let mut player = Player::new((10, 20), Inventory::default());
        let state = RenderState {
            simulate_motion: false,
            ..RenderState::default()
        };
        let mut renderer = PlayerRenderer::new(&player, &state);
        let before = renderer.hair_nodes()[1];
        player.set_position((30, 40));
        renderer.after_update(&art, &player, &state).unwrap();
        let nodes = renderer.hair_nodes();
        assert_eq!(nodes[0], vec2(30.0, 29.0));
        let difference = before - nodes[0];
        let expected = nodes[0] + difference * (3.0 / difference.length());
        assert!((nodes[1] - expected).length() < 0.0001);
        for pair in nodes.windows(2) {
            assert!((pair[1] - pair[0]).length() <= 3.0);
        }
    }

    #[test]
    fn zero_direction_death_does_not_start_knockback_visuals() {
        let art = test_art();
        let mut world = TestWorld::default();
        let mut input = PlayerInput::default();
        let mut player = Player::new((100, 160), Inventory::default());
        player.update(&mut world, &mut input);
        let mut renderer = PlayerRenderer::new(&player, &RenderState::default());
        update(&mut renderer, &art, &player, &world, &input);
        let animation = renderer.animation().map(str::to_owned);
        let scale = renderer.scale;
        let rotation = renderer.rotation;
        let facing = renderer.facing;
        assert!(player.kill(Vec2::ZERO));
        let (direction, progress) = player.death().unwrap().render_state();
        let state = RenderState {
            death_direction: direction,
            death_progress: progress,
            ..RenderState::default()
        };
        renderer
            .update(&art, &player, &world, &state, &[])
            .unwrap();
        assert_eq!(renderer.animation().map(str::to_owned), animation);
        assert!(!matches!(renderer.animation(), Some("deadside" | "deadup" | "deaddown")));
        assert_eq!(renderer.scale, scale);
        assert_eq!(renderer.rotation, rotation);
        assert_eq!(renderer.facing, facing);
    }

    #[test]
    fn event_clip_errors_keep_the_current_drawable_frame() {
        let art = test_art();
        let mut player = Player::new((100, 160), Inventory::default());
        player.speed.x = 100.0;
        let mut renderer = PlayerRenderer::new(&player, &RenderState::default());
        // A new renderer starts at its spawn height. Move the player up before
        // the event so the landing-stumble precondition is the only variable.
        renderer.highest_air_y = 0.0;
        renderer.position.y = 100.0;
        let before = renderer.animation().map(str::to_owned);
        let error = renderer
            .handle_event(&art, &player, &Event::Landed(240.0))
            .unwrap_err();
        assert!(error.contains("runstumble"), "{error}");
        assert_eq!(renderer.animation().map(str::to_owned), before);
        assert!(renderer.body_frame(&art).is_some());
    }

    #[test]
    fn temple_fall_owns_its_fall_and_landing_clips() {
        let art = test_art();
        let mut world = TestWorld::default();
        let input = PlayerInput::default();
        let mut player = Player::new((100, 100), Inventory::default());
        let mut renderer = PlayerRenderer::new(&player, &RenderState::default());
        player.start_temple_fall(&mut world, 160.0);
        update(&mut renderer, &art, &player, &world, &input);
        assert_eq!(renderer.animation(), Some("fallfast"));

        // Ordinary motion selection must not replace the coroutine's clip.
        player.speed = vec2(0.0, 200.0);
        update(&mut renderer, &art, &player, &world, &input);
        assert_eq!(renderer.animation(), Some("fallfast"));

        renderer
            .handle_event(&art, &player, &Event::TempleLanded { dashes: 1 })
            .unwrap();
        assert_eq!(renderer.animation(), Some("fallpose"));
        assert_eq!(renderer.scale.y, 0.7);

        let player = Player::new((100, 100), Inventory::default());
        let mut renderer = PlayerRenderer::new(&player, &RenderState::default());
        renderer
            .handle_event(&art, &player, &Event::TempleLanded { dashes: 2 })
            .unwrap();
        assert_eq!(renderer.animation(), Some("idle"));
        assert_eq!(renderer.scale.y, 0.7);
    }

    #[test]
    fn idle_samples_the_floor_at_the_feet_on_takeoff_and_at_a_ledge() {
        let art = test_art();
        let mut world = TestWorld { floor: true, holdable: None };
        let mut input = PlayerInput::default();
        let mut player = Player::new((100, 160), Inventory::default());
        let mut renderer = PlayerRenderer::new(&player, &RenderState::default());
        player.update(&mut world, &mut input);
        input.update(&Controls { jump: true, ..Controls::default() });
        player.update(&mut world, &mut input);
        assert!(player.on_ground());
        assert_eq!(player.position().1, 158);
        update(&mut renderer, &art, &player, &world, &input);
        assert_eq!(renderer.current_animation_id(), "idle");

        // One pixel of floor remains under the center, with air to the right.
        let mut player = Player::new((359, 160), Inventory::default());
        let mut input = PlayerInput::default();
        player.update(&mut world, &mut input);
        for (facing, clip) in [(Facing::Right, "edge"), (Facing::Left, "edgeBack")] {
            player.facing = facing;
            update(&mut renderer, &art, &player, &world, &input);
            assert_eq!(renderer.current_animation_id(), clip);
        }
    }

    #[test]
    fn explicit_states_keep_their_reference_animations() {
        let art = test_art();
        let mut world = TestWorld {
            floor: true,
            holdable: None,
        };
        let mut input = PlayerInput::default();
        let mut player = Player::new((100, 160), Inventory::default());
        player.update(&mut world, &mut input);
        let mut renderer = PlayerRenderer::new(&player, &RenderState::default());

        player.summit_launch(&mut world, 100.0);
        update(&mut renderer, &art, &player, &world, &input);
        assert_eq!(renderer.animation(), Some("launch"));

        let mut player = Player::new((100, 160), Inventory::default());
        player.update(&mut world, &mut input);
        let mut renderer = PlayerRenderer::new(&player, &RenderState::default());
        player.start_cassette_flight(&mut world, vec2(200.0, 160.0), Vec2::ZERO);
        update(&mut renderer, &art, &player, &world, &input);
        assert_eq!(renderer.animation(), Some("bubble"));

        let mut player = Player::new((100, 160), Inventory::default());
        player.update(&mut world, &mut input);
        let mut renderer = PlayerRenderer::new(&player, &RenderState::default());
        player.start_dummy(&mut world);
        update(&mut renderer, &art, &player, &world, &input);
        assert_eq!(renderer.animation(), Some("idle"));

        let mut world = TestWorld {
            floor: true,
            holdable: Some(Holdable {
                id: HoldableId(3),
                position: vec2(104.0, 160.0),
                heavy: true,
            }),
        };
        let mut player = Player::new((100, 160), Inventory::default());
        let mut renderer = PlayerRenderer::new(&player, &RenderState::default());
        input.update(&controls(true, false));
        player.update(&mut world, &mut input);
        assert_eq!(player.state(), State::Pickup);
        update(&mut renderer, &art, &player, &world, &input);
        assert_eq!(renderer.animation(), Some("pickup"));
        for _ in 0..32 {
            if player.state() != State::Pickup {
                break;
            }
            player.update(&mut world, &mut input);
        }
        assert_eq!(player.state(), State::Normal);
        update(&mut renderer, &art, &player, &world, &input);
        assert_eq!(renderer.animation(), Some("idle_carry"));

        input.update(&controls(true, true));
        player.update(&mut world, &mut input);
        update(&mut renderer, &art, &player, &world, &input);
        assert_eq!(renderer.animation(), Some("runslow_carry"));
    }

    #[test]
    fn booster_preserves_the_current_animation() {
        let art = test_art();
        let mut world = TestWorld {
            floor: true,
            holdable: None,
        };
        let mut input = PlayerInput::default();
        let mut player = Player::new((100, 160), Inventory::default());
        player.update(&mut world, &mut input);
        let mut renderer = PlayerRenderer::new(&player, &RenderState::default());
        update(&mut renderer, &art, &player, &world, &input);
        assert_eq!(renderer.animation(), Some("idle"));
        player.boost(&mut world, BoosterId(1), vec2(100.0, 150.0), false);
        assert_eq!(player.state(), State::Boost);
        update(&mut renderer, &art, &player, &world, &input);
        assert_eq!(renderer.animation(), Some("idle"));
    }

    #[test]
    fn ordinary_launch_uses_the_normal_motion_animation() {
        let art = test_art();
        let mut world = TestWorld {
            floor: true,
            holdable: None,
        };
        let mut input = PlayerInput::default();
        let mut player = Player::new((100, 160), Inventory::default());
        player.update(&mut world, &mut input);
        let mut renderer = PlayerRenderer::new(&player, &RenderState::default());
        update(&mut renderer, &art, &player, &world, &input);
        assert_eq!(renderer.animation(), Some("idle"));
        player.explode_launch(&mut world, &input, vec2(110.0, 115.0), true, false);
        assert_eq!(player.state(), State::Launch);
        update(&mut renderer, &art, &player, &world, &input);
        assert_ne!(renderer.animation(), Some("launch"));
    }

    #[test]
    fn flight_color_starts_after_the_opening_transformation() {
        let art = test_art();
        let mut world = TestWorld::default();
        let mut player = Player::new((100, 120), Inventory::default());
        let mut renderer = PlayerRenderer::new(&player, &RenderState::default());
        player.start_flight(&mut world);
        let mut input = PlayerInput::default();
        update(&mut renderer, &art, &player, &world, &input);
        assert_eq!(renderer.animation(), Some("startstarfly"));
        assert_eq!(renderer.hair_color(), NORMAL_HAIR);
        for _ in 0..64 {
            if player.flight_time().is_some() {
                break;
            }
            player.update(&mut world, &mut input);
            update(&mut renderer, &art, &player, &world, &input);
        }
        assert!(player.flight_time().is_some());
        update(&mut renderer, &art, &player, &world, &input);
        assert_eq!(renderer.animation(), Some("starfly"));
        assert_eq!(renderer.hair_color(), FLY_HAIR);
    }
}
