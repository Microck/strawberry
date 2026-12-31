//! The map's ordered background and foreground style layers.
//!
//! Celeste's `MapData.ParseBackdrop` turns every declaration in a map's
//! `Backgrounds` and `Foregrounds` style lists into a backdrop, in authored
//! order. This module keeps that order in two lists on [`Backdrops`], updates
//! their visibility and clocks, and draws them at their map positions.
//!
//! `Parallax` supports full-frame looping, camera
//! scrolling, speed and wind movement, colour and opacity, additive blending,
//! fades, flips, and the trimmed clip offset of the atlas sprite. Ordinary
//! `snowfg` and `snowbg` layers draw falling snow. The black hole row owns a
//! [`crate::farewell::sky::Blackhole`] specialist. The remaining procedural
//! styles live in [`effects`], one renderer per original class. The existing
//! weather backdrops (`windsnow` and `stardust`) keep their own state in
//! [`Weather`] and are drawn by it when their authored layer is reached.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use crate::atlas::{Atlas, AtlasFormat, Image, Sprite};
use crate::maps::{self, Attributes, Map, Point};
use crate::player::Vec2;
use crate::runtime::{Frame, HEIGHT, Random, WIDTH, calc};
use crate::save::{CoreMode, Session};
use crate::weather::Weather;

mod effects;

/// The ordered background and foreground lists of one level.
#[derive(Clone)]
pub(crate) struct Backdrops {
    background: Vec<Layer>,
    foreground: Vec<Layer>,
    /// Decoded Gui and Misc textures that the gameplay atlas does not hold.
    extra_textures: Vec<Image>,
    /// The renderer's own stream, isolated from `Level.random`.
    random: Random,
    /// The player's exact position, for Godrays' near-player dimming.
    player: Option<Vec2>,
    /// The story-driven opacities of `bossStarField` and `northernlights`.
    starfield: f32,
    northern_lights: f32,
    northern_lights_offset: f32,
    /// A temporary Core toggle changes the room without changing the saved mode.
    core_mode: CoreMode,
    /// Rooms whose bounds are taller than wide, for `bossStarField`.
    tall_rooms: HashSet<String>,
}

/// One authored map declaration with its inherited attributes applied.
#[derive(Clone)]
struct Layer {
    tags: Vec<String>,
    force_visible: bool,
    visible: bool,
    /// `Backdrop.FadeAlphaMultiplier`, default one.
    fade: f32,
    rules: Rules,
    kind: Kind,
}

/// The visibility rules of `Backdrop.IsVisible`.
#[derive(Clone)]
struct Rules {
    only: Option<Vec<String>>,
    exclude: Option<Vec<String>>,
    flag: Option<String>,
    not_flag: Option<String>,
    always: Option<String>,
    dreaming: Option<bool>,
    instant_in: bool,
    instant_out: bool,
}

impl Rules {
    fn visible(&self, session: &Session) -> bool {
        if self
            .not_flag
            .as_deref()
            .is_some_and(|flag| session.flag(flag))
        {
            return false;
        }
        if self
            .always
            .as_deref()
            .is_some_and(|flag| session.flag(flag))
        {
            return true;
        }
        if let Some(dreaming) = self.dreaming
            && dreaming != session.dreaming
        {
            return false;
        }
        if self.flag.as_deref().is_some_and(|flag| !session.flag(flag)) {
            return false;
        }
        if self
            .exclude
            .as_ref()
            .is_some_and(|list| list.iter().any(|name| matches_room(name, &session.level)))
        {
            return false;
        }
        if self
            .only
            .as_ref()
            .is_some_and(|list| !list.iter().any(|name| matches_room(name, &session.level)))
        {
            return false;
        }
        true
    }
}

/// One backdrop's own state, or a row whose effect belongs to another owner.
#[derive(Clone)]
enum Kind {
    Parallax(Parallax),
    Snow(Snow),
    /// The LostLevels specialist, owned by `farewell::sky`.
    Blackhole(Box<crate::farewell::sky::Blackhole>),
    /// An index into [`Weather`]'s list of `windsnow` and `stardust` falls.
    Weather(usize),
    /// One of the procedural map effects in `backdrops/effects.rs`.
    Effect(effects::Effect),
}

/// A `parallax` declaration from the map.
#[derive(Clone)]
struct Parallax {
    position: Vec2,
    start: Vec2,
    scroll: Vec2,
    speed: Vec2,
    /// `Backdrop.Color` after the map's colour and alpha attributes.
    color: [u8; 4],
    loop_x: bool,
    loop_y: bool,
    flip_x: bool,
    flip_y: bool,
    fade_x: Option<Fader>,
    fade_y: Option<Fader>,
    wind: f32,
    /// `Parallax.Alpha`, default one. The sky fade changes it directly.
    alpha: f32,
    fade_in: f32,
    do_fade_in: bool,
    camera_offset: Vec2,
    additive: bool,
    texture: TextureRef,
}

#[derive(Clone)]
struct TextureRef {
    sprite: Sprite,
    image: ImageSlot,
}

#[derive(Clone)]
enum ImageSlot {
    Game(usize),
    Extra(usize),
}

/// `Backdrop.Fader`: a product of clamped linear ramps.
#[derive(Clone)]
struct Fader {
    segments: Vec<FadeSegment>,
}

#[derive(Clone)]
struct FadeSegment {
    from: f32,
    to: f32,
    value_from: f32,
    value_to: f32,
}

impl Fader {
    fn value(&self, position: f32) -> f32 {
        self.segments.iter().fold(1.0, |result, segment| {
            result
                * calc::clamped_map(
                    position,
                    segment.from,
                    segment.to,
                    segment.value_from,
                    segment.value_to,
                )
        })
    }
}

impl Parallax {
    fn update(&mut self, wind: Vec2, delta: f32, visible: bool) {
        self.position.x += self.speed.x * delta;
        self.position.y += self.speed.y * delta;
        self.position.x += (self.wind * wind.x) * delta;
        self.position.y += (self.wind * wind.y) * delta;
        if self.do_fade_in {
            self.fade_in = calc::approach(self.fade_in, if visible { 1.0 } else { 0.0 }, delta);
        } else {
            self.fade_in = if visible { 1.0 } else { 0.0 };
        }
    }

    fn reset(&mut self) {
        self.position = self.start;
        self.alpha = 1.0;
        self.fade_in = 1.0;
        self.camera_offset = Vec2::ZERO;
    }

    fn draw(
        &self,
        frame: &mut Frame,
        game_textures: &[Image],
        extra_textures: &[Image],
        camera: Point,
        fade_multiplier: f32,
    ) {
        let sprite = &self.texture.sprite;
        let image = match self.texture.image {
            ImageSlot::Game(index) => game_textures.get(index),
            ImageSlot::Extra(index) => extra_textures.get(index),
        };
        let Some(image) = image else {
            return;
        };
        let width = sprite.width as f32;
        let height = sprite.height as f32;
        let cam_x = (camera.x + self.camera_offset.x).floor();
        let cam_y = (camera.y + self.camera_offset.y).floor();
        let mut origin_x = (self.position.x - cam_x * self.scroll.x).floor();
        let mut origin_y = (self.position.y - cam_y * self.scroll.y).floor();
        let mut alpha = self.fade_in * self.alpha * fade_multiplier;
        if let Some(fade) = &self.fade_x {
            alpha *= fade.value(cam_x + 160.0);
        }
        if let Some(fade) = &self.fade_y {
            alpha *= fade.value(cam_y + 90.0);
        }
        let mut color = self.color;
        if alpha < 1.0 {
            color = scale_color(color, alpha);
        }
        if color[3] <= 1 {
            return;
        }
        if self.loop_x {
            origin_x = -(-origin_x).rem_euclid(width);
        }
        if self.loop_y {
            origin_y = -(-origin_y).rem_euclid(height);
        }
        let mut x = origin_x;
        while x < WIDTH as f32 {
            let mut y = origin_y;
            while y < HEIGHT as f32 {
                self.draw_tile(frame, image, sprite, x, y, color);
                if !self.loop_y {
                    break;
                }
                y += height;
            }
            if !self.loop_x {
                break;
            }
            x += width;
        }
    }

    fn draw_tile(
        &self,
        frame: &mut Frame,
        image: &Image,
        sprite: &Sprite,
        x: f32,
        y: f32,
        color: [u8; 4],
    ) {
        let clip = sprite.clip;
        if clip.width == 0 || clip.height == 0 {
            return;
        }
        let left = (x as i32).saturating_add(sprite.draw_offset.0);
        let top = (y as i32).saturating_add(sprite.draw_offset.1);
        let clip_width = clip.width as i32;
        let clip_height = clip.height as i32;
        // What of the clip is on the screen, cut once and not for each pixel.
        let shown = |start: i32, length: i32, limit: usize| {
            0.max(0_i32.saturating_sub(start))..length.min((limit as i32).saturating_sub(start))
        };
        let columns = shown(left, clip_width, WIDTH);
        if columns.is_empty() {
            return;
        }
        let texels = image.rgba.as_chunks::<4>().0;
        let tint = |texel: [u8; 4]| -> [u8; 4] {
            std::array::from_fn(|i| {
                ((u16::from(texel[i]) * u16::from(color[i]) + 127) / 255) as u8
            })
        };
        for dy in shown(top, clip_height, HEIGHT) {
            let texel_y = if self.flip_y {
                clip_height - 1 - dy
            } else {
                dy
            };
            let row = (clip.y as i32 + texel_y) as usize * image.width as usize;
            let row = &texels[row + clip.x as usize..][..clip_width as usize];
            let (first, last) = (columns.start as usize, columns.end as usize);
            if self.additive {
                for dx in columns.clone() {
                    let texel_x = if self.flip_x { clip_width - 1 - dx } else { dx };
                    add_pixel(frame, left + dx, top + dy, tint(row[texel_x as usize]));
                }
                continue;
            }
            let under = (top + dy) as usize * WIDTH + (left + columns.start) as usize;
            let under = &mut frame.pixels[under..][..last - first];
            let paint = |(under, texel): (&mut [u8; 4], &[u8; 4])| match tint(*texel) {
                [0, 0, 0, 0] => {}
                over @ [_, _, _, 255] => *under = over,
                over => crate::runtime::blend(under, over),
            };
            if self.flip_x {
                under.iter_mut().zip(row.iter().rev().skip(first)).for_each(paint);
            } else {
                under.iter_mut().zip(&row[first..last]).for_each(paint);
            }
        }
    }
}

/// Foreground snow colours.
const SNOW_FOREGROUND: [[u8; 4]; 2] = [[255, 255, 255, 255], [100, 149, 237, 255]];
/// Background snow colours from FNA's `Color(float, ...)`.
const SNOW_BACKGROUND: [[u8; 4]; 2] = [[51, 51, 51, 255], [25, 51, 127, 255]];

/// An ordinary `snowfg` or `snowbg` layer.
#[derive(Clone)]
struct Snow {
    foreground: bool,
    colors: [[u8; 4]; 2],
    alpha: f32,
    visible_fade: f32,
    linear_fade: f32,
    fade_x: Option<Fader>,
    particles: Vec<SnowParticle>,
}

#[derive(Clone)]
struct SnowParticle {
    position: Vec2,
    color: usize,
    speed: f32,
    sin: f32,
}

impl Snow {
    fn new(foreground: bool, random: &mut Random) -> Snow {
        let colors = if foreground {
            SNOW_FOREGROUND
        } else {
            SNOW_BACKGROUND
        };
        let (speed_min, speed_max) = if foreground {
            (120.0, 300.0)
        } else {
            (40.0, 100.0)
        };
        let mut particles = Vec::with_capacity(60);
        for _ in 0..60 {
            let x = (sample(random) as f32) * 320.0;
            let y = (sample(random) as f32) * 180.0;
            let color = random.below(colors.len());
            let speed = random.range_f32(speed_min, speed_max);
            let sin = random.next_f32() * (std::f32::consts::PI * 2.0);
            particles.push(SnowParticle {
                position: Vec2 { x, y },
                color,
                speed,
                sin,
            });
        }
        Snow {
            foreground,
            colors,
            alpha: 1.0,
            visible_fade: 1.0,
            linear_fade: 1.0,
            fade_x: None,
            particles,
        }
    }

    fn reset(&mut self, random: &mut Random) {
        let fade_x = self.fade_x.take();
        let foreground = self.foreground;
        *self = Snow::new(foreground, random);
        self.fade_x = fade_x;
    }

    fn update(&mut self, delta: f32, camera_x: f32, wanted: bool) {
        self.visible_fade = calc::approach(
            self.visible_fade,
            if wanted { 1.0 } else { 0.0 },
            delta * 2.0,
        );
        if let Some(fade) = &self.fade_x {
            self.linear_fade = fade.value(camera_x + 160.0);
        }
        for particle in &mut self.particles {
            particle.position.x -= particle.speed * delta;
            let sin = f64::from(particle.sin).sin() as f32;
            particle.position.y += ((sin * particle.speed) * 0.2) * delta;
            particle.sin += delta;
        }
    }

    fn draw(&self, frame: &mut Frame, camera: Point, dim: f32) {
        if self.alpha <= 0.0 || self.visible_fade <= 0.0 || self.linear_fade <= 0.0 || dim <= 0.0 {
            return;
        }
        let factor = self.alpha * self.visible_fade * self.linear_fade;
        let factor = if dim != 1.0 { factor * dim } else { factor };
        let blended = self.colors.map(|color| scale_color(color, factor));
        for particle in &self.particles {
            let x = wrap(particle.position.x - camera.x, WIDTH as f32);
            let y = wrap(particle.position.y - camera.y, HEIGHT as f32);
            let color = blended[particle.color];
            if color[3] != 0 {
                frame.blend(x.floor() as i32, y.floor() as i32, color);
            }
        }
    }
}

fn sample(random: &mut Random) -> f64 {
    f64::from(random.next()) / f64::from(i32::MAX)
}

fn wrap(x: f32, m: f32) -> f32 {
    (x % m + m) % m
}

/// Adds a premultiplied colour to a pixel as `BlendState.Additive` does: the
/// source alpha weights the colour a second time.
fn add_pixel(frame: &mut Frame, x: i32, y: i32, color: [u8; 4]) {
    if !(0..WIDTH as i32).contains(&x) || !(0..HEIGHT as i32).contains(&y) {
        return;
    }
    let alpha = u16::from(color[3]);
    let pixel = &mut frame.pixels[y as usize * WIDTH + x as usize];
    for channel in 0..4 {
        let add = ((u16::from(color[channel]) * alpha + 127) / 255) as u8;
        pixel[channel] = pixel[channel].saturating_add(add);
    }
}

impl Backdrops {
    /// Builds both ordered lists from a map and loads every parallax texture
    /// that the gameplay atlas does not hold.
    pub(crate) fn new(
        map: &Map,
        game: &Atlas,
        game_textures: &[Image],
        atlases: &Path,
    ) -> Result<Backdrops, String> {
        let open = |name: &str, format| {
            let atlas =
                Atlas::load(&atlases.join(name), format).map_err(|error| error.to_string())?;
            Ok::<_, String>(atlas.with_pixels(game.has_pixels()))
        };
        let gui = open("Gui.meta", AtlasFormat::Packed)?;
        let misc = open("Misc.meta", AtlasFormat::Loose)?;
        let mut assets = Assets {
            game,
            gui,
            misc,
            extra_textures: Vec::new(),
            extra_sources: HashMap::new(),
        };
        let mut weather_index = 0usize;
        let mut random = Random::new(1);
        let mut background = Vec::with_capacity(map.backgrounds.len());
        for backdrop in &map.backgrounds {
            background.push(assets.layer(
                backdrop,
                &mut weather_index,
                game_textures,
                &mut random,
            )?);
        }
        let mut foreground = Vec::with_capacity(map.foregrounds.len());
        for backdrop in &map.foregrounds {
            foreground.push(assets.layer(
                backdrop,
                &mut weather_index,
                game_textures,
                &mut random,
            )?);
        }
        let tall_rooms: HashSet<String> = map
            .rooms
            .iter()
            .filter(|room| room.bounds.height > room.bounds.width)
            .map(|room| room.name.clone())
            .collect();
        Ok(Backdrops {
            background,
            foreground,
            extra_textures: assets.extra_textures,
            random,
            player: None,
            starfield: 1.0,
            northern_lights: 1.0,
            northern_lights_offset: 0.0,
            core_mode: CoreMode::None,
            tall_rooms,
        })
    }

    /// Records the level state that some effects read without changing the
    /// backdrop update signature used by the renderer and tests.
    pub(crate) fn set_context(
        &mut self,
        player: Vec2,
        starfield: f32,
        northern_lights: f32,
        core_mode: CoreMode,
    ) {
        self.core_mode = core_mode;
        self.player = Some(player);
        self.starfield = starfield;
        self.northern_lights = northern_lights;
    }

    /// Expired particles sample their next lifetime from the live level
    /// stream, including on hidden layers. Initial phases belong to loading.
    pub(crate) fn reset_expired_flecks(&mut self, random: &mut Random) {
        for layer in self.background.iter_mut().chain(&mut self.foreground) {
            if let Kind::Effect(effect) = &mut layer.kind {
                effect.reset_expired_flecks(random);
            }
        }
    }

    /// Advances visibility, parallax movement, fades and any other layer clocks.
    pub(crate) fn update(
        &mut self,
        session: &mut Session,
        transitioning: bool,
        camera: Point,
        wind: Vec2,
        now: f32,
        delta: f32,
    ) {
        let Backdrops {
            background,
            foreground,
            random,
            player,
            starfield,
            northern_lights,
            northern_lights_offset,
            core_mode,
            tall_rooms,
            ..
        } = self;
        let player = *player;
        let starfield = *starfield;
        let northern_lights = *northern_lights;
        let northern_lights_offset = *northern_lights_offset;
        let room_tall = tall_rooms.contains(&session.level);
        for layer in background.iter_mut().chain(foreground.iter_mut()) {
            layer.update(
                &mut *session,
                *core_mode,
                transitioning,
                camera,
                wind,
                now,
                delta,
                room_tall,
                player,
                starfield,
                northern_lights,
                northern_lights_offset,
                &mut *random,
            );
        }
    }

    /// Draws the background or foreground list in authored order.
    pub(crate) fn draw(
        &self,
        foreground: bool,
        frame: &mut Frame,
        game_textures: &[Image],
        weather: &Weather,
        camera: Point,
        weather_dim: f32,
    ) {
        let layers = if foreground {
            &self.foreground
        } else {
            &self.background
        };
        for layer in layers {
            if let Kind::Effect(effect) = &layer.kind {
                effect.draw(
                    frame,
                    game_textures,
                    &self.extra_textures,
                    camera,
                    layer.fade,
                    layer.visible,
                );
                continue;
            }
            if !layer.visible {
                continue;
            }
            match &layer.kind {
                Kind::Parallax(parallax) => parallax.draw(
                    frame,
                    game_textures,
                    &self.extra_textures,
                    camera,
                    layer.fade,
                ),
                Kind::Snow(snow) => snow.draw(frame, camera, weather_dim),
                Kind::Blackhole(hole) => hole.draw(frame, layer.fade),
                Kind::Weather(index) => weather.draw_fall(
                    *index,
                    frame,
                    game_textures,
                    camera,
                    weather_dim,
                    layer.fade,
                ),
                Kind::Effect(_) => {}
            }
        }
    }

    /// `MoonGlitchBackgroundTrigger.Toggle` over both ordered lists.
    pub(crate) fn force(&mut self, tag: &str, visible: bool) {
        for layer in self.background.iter_mut().chain(self.foreground.iter_mut()) {
            if layer.tags.iter().any(|it| it == tag) {
                layer.force_visible = visible;
            }
        }
    }

    /// `MoonGlitchBackgroundTrigger.Fade` over both ordered lists.
    pub(crate) fn fade(&mut self, tag: &str, value: f32, max: bool) {
        for layer in self.background.iter_mut().chain(self.foreground.iter_mut()) {
            if layer.tags.iter().any(|it| it == tag) {
                layer.fade = if max {
                    calc::math_max(layer.fade, value)
                } else {
                    value
                };
            }
        }
    }

    /// Forces one tag in the background list, as `ShowBright` does.
    pub(crate) fn force_background(&mut self, tag: &str, visible: bool) {
        for layer in &mut self.background {
            if layer.tags.iter().any(|it| it == tag) {
                layer.force_visible = visible;
            }
        }
    }

    /// Sets one tag's fade in the background list, as `ShowBright` does.
    pub(crate) fn fade_background(&mut self, tag: &str, value: f32, max: bool) {
        for layer in &mut self.background {
            if layer.tags.iter().any(|it| it == tag) {
                layer.fade = if max {
                    calc::math_max(layer.fade, value)
                } else {
                    value
                };
            }
        }
    }

    /// `CS10_FinalLaunch` fades only foreground Parallax layers tagged
    /// `blackhole`.
    pub(crate) fn fade_foreground_parallax(&mut self, tag: &str, value: f32) {
        for layer in &mut self.foreground {
            if layer.tags.iter().any(|it| it == tag) && matches!(layer.kind, Kind::Parallax(_)) {
                layer.fade = value;
            }
        }
    }

    /// The background's black hole specialist, if the map has one.
    pub(crate) fn blackhole_mut(&mut self) -> Option<&mut crate::farewell::sky::Blackhole> {
        self.background
            .iter_mut()
            .find_map(|layer| match &mut layer.kind {
                Kind::Blackhole(hole) => Some(hole.as_mut()),
                _ => None,
            })
    }

    /// A level restart resets every layer and restarts the specialist with
    /// the renderer's continuing random stream.
    pub(crate) fn restart(&mut self) {
        let Backdrops {
            background,
            foreground,
            random,
            ..
        } = self;
        for layer in background.iter_mut().chain(foreground.iter_mut()) {
            layer.force_visible = false;
            layer.visible = true;
            layer.fade = 1.0;
            match &mut layer.kind {
                Kind::Parallax(parallax) => parallax.reset(),
                Kind::Snow(snow) => snow.reset(&mut *random),
                Kind::Blackhole(hole) => hole.restart(&mut *random),
                Kind::Effect(effect) => effect.reset(&mut *random),
                Kind::Weather(_) => {}
            }
        }
    }

    /// `AscendManager.FadeSnapTo`'s parallax work. The background's parallax
    /// camera offset moves by `25 * fade` on each call; the foreground's
    /// parallax fades to `1 - fade`.
    pub(crate) fn fade_sky(&mut self, fade: f32) {
        for layer in &mut self.background {
            if let Kind::Parallax(parallax) = &mut layer.kind {
                parallax.camera_offset.y -= 25.0 * fade;
            }
        }
        let mut snow_set = false;
        for layer in &mut self.foreground {
            match &mut layer.kind {
                Kind::Parallax(parallax) => parallax.alpha = 1.0 - fade,
                Kind::Snow(snow) if !snow_set => {
                    snow.alpha = 1.0 - fade;
                    snow_set = true;
                }
                _ => {}
            }
        }
    }

    /// Live ordered tag state, for tests only.
    #[cfg(test)]
    pub(crate) fn tagged(&self, tag: &str, foreground: bool) -> Vec<(bool, bool, f32)> {
        let layers = if foreground {
            &self.foreground
        } else {
            &self.background
        };
        layers
            .iter()
            .filter(|layer| layer.tags.iter().any(|it| it == tag))
            .map(|layer| (layer.force_visible, layer.visible, layer.fade))
            .collect()
    }
}

impl Layer {
    fn update(
        &mut self,
        session: &mut Session,
        core_mode: CoreMode,
        transitioning: bool,
        camera: Point,
        wind: Vec2,
        now: f32,
        delta: f32,
        room_tall: bool,
        player: Option<Vec2>,
        starfield: f32,
        northern_lights: f32,
        northern_lights_offset: f32,
        random: &mut Random,
    ) {
        let wanted = self.force_visible || self.rules.visible(session);
        if transitioning {
            if self.rules.instant_in && wanted {
                self.visible = true;
            }
            if self.rules.instant_out && !wanted {
                self.visible = false;
            }
        } else {
            self.visible = wanted;
        }
        let visible = self.visible;
        let fade = self.fade;
        match &mut self.kind {
            Kind::Parallax(parallax) => parallax.update(wind, delta, visible),
            Kind::Snow(snow) => snow.update(delta, camera.x, wanted),
            Kind::Blackhole(hole) => {
                hole.update(session, visible, fade, wind, now, delta, random);
            }
            Kind::Effect(effect) => {
                effect.update(
                    &*session,
                    core_mode,
                    visible,
                    wanted,
                    camera,
                    delta,
                    room_tall,
                    player,
                    starfield,
                    northern_lights,
                    northern_lights_offset,
                    random,
                );
            }
            Kind::Weather(_) => {}
        }
    }
}

struct Assets<'a> {
    game: &'a Atlas,
    gui: Atlas,
    misc: Atlas,
    extra_textures: Vec<Image>,
    extra_sources: HashMap<(u8, usize), usize>,
}

impl Assets<'_> {
    fn layer(
        &mut self,
        backdrop: &maps::Backdrop,
        weather_index: &mut usize,
        game_textures: &[Image],
        random: &mut Random,
    ) -> Result<Layer, String> {
        let name = backdrop.name.to_ascii_lowercase();
        let kind = match name.as_str() {
            "parallax" => Kind::Parallax(self.parallax(&backdrop.attributes, &backdrop.name)?),
            "snowfg" | "snowbg" => {
                let mut snow = Snow::new(name == "snowfg", random);
                snow.fade_x = fader(&backdrop.attributes, "fadex")?;
                Kind::Snow(snow)
            }
            "blackhole" => Kind::Blackhole(crate::farewell::sky::Blackhole::new(
                self.game,
                game_textures,
                random,
            )?),
            "windsnow" | "stardust" => {
                let index = *weather_index;
                *weather_index += 1;
                Kind::Weather(index)
            }
            "stars" | "dreamstars" | "mirrorfg" | "reflectionfg" | "godrays"
            | "northernlights" | "bossstarfield" | "petals" | "heatwave" | "corestarsfg"
            | "starfield" | "planets" | "rain" => Kind::Effect(effects::Effect::new(
                &name,
                &backdrop.attributes,
                self,
                random,
            )?),
            _ => {
                return Err(format!("background type {} does not exist", backdrop.name));
            }
        };
        let attributes = &backdrop.attributes;
        let rules = Rules {
            only: list(attributes, "only"),
            exclude: list(attributes, "exclude"),
            flag: text(attributes, "flag"),
            not_flag: text(attributes, "notflag"),
            always: text(attributes, "always"),
            dreaming: attributes.bool("dreaming"),
            instant_in: attributes.bool("instantIn").unwrap_or(true),
            instant_out: attributes.bool("instantOut").unwrap_or(false),
        };
        Ok(Layer {
            tags: backdrop.tags.clone(),
            force_visible: false,
            visible: true,
            fade: 1.0,
            rules,
            kind,
        })
    }

    fn parallax(&mut self, attributes: &Attributes, name: &str) -> Result<Parallax, String> {
        let texture_name = text(attributes, "texture")
            .ok_or_else(|| format!("{name}: parallax has no texture"))?;
        let atlas_name = text(attributes, "atlas").unwrap_or_else(|| "game".to_owned());
        let texture = self.texture(&texture_name, &atlas_name)?;
        if texture.sprite.width == 0 || texture.sprite.height == 0 {
            return Err(format!("{name}: parallax texture {texture_name} has an empty frame"));
        }
        let color = parse_color(attributes);
        let x = attributes.float("x").unwrap_or(0.0);
        let y = attributes.float("y").unwrap_or(0.0);
        Ok(Parallax {
            position: Vec2 { x, y },
            start: Vec2 { x, y },
            scroll: Vec2 {
                x: attributes.float("scrollx").unwrap_or(1.0),
                y: attributes.float("scrolly").unwrap_or(1.0),
            },
            speed: Vec2 {
                x: attributes.float("speedx").unwrap_or(0.0),
                y: attributes.float("speedy").unwrap_or(0.0),
            },
            color,
            loop_x: attributes.bool("loopx").unwrap_or(true),
            loop_y: attributes.bool("loopy").unwrap_or(true),
            flip_x: attributes.bool("flipx").unwrap_or(false),
            flip_y: attributes.bool("flipy").unwrap_or(false),
            fade_x: fader(attributes, "fadex")?,
            fade_y: fader(attributes, "fadey")?,
            wind: attributes.float("wind").unwrap_or(0.0),
            alpha: 1.0,
            fade_in: 1.0,
            do_fade_in: attributes.bool("fadeIn").unwrap_or(false),
            camera_offset: Vec2::ZERO,
            additive: attributes
                .text("blendmode")
                .is_some_and(|mode| mode.eq_ignore_ascii_case("additive")),
            texture,
        })
    }

    fn texture(&mut self, name: &str, atlas: &str) -> Result<TextureRef, String> {
        if atlas == "game"
            && let Some(sprite) = self.game.sprite(name)
        {
            let source = sprite.source;
            return Ok(TextureRef {
                sprite: sprite.clone(),
                image: ImageSlot::Game(source),
            });
        }
        if atlas == "gui"
            && let Some(sprite) = self.gui.sprite(name).cloned()
        {
            let key = (0u8, sprite.source);
            let index = self.extra_index(key, sprite.source)?;
            return Ok(TextureRef {
                sprite,
                image: ImageSlot::Extra(index),
            });
        }
        let sprite = self
            .misc
            .sprite(name)
            .cloned()
            .ok_or_else(|| format!("no backdrop texture {name:?} in {atlas:?} or Misc"))?;
        let key = (1u8, sprite.source);
        let index = self.extra_index(key, sprite.source)?;
        Ok(TextureRef {
            sprite,
            image: ImageSlot::Extra(index),
        })
    }

    fn extra_index(&mut self, key: (u8, usize), source: usize) -> Result<usize, String> {
        if let Some(index) = self.extra_sources.get(&key) {
            return Ok(*index);
        }
        let image = match key.0 {
            0 => self.gui.load_texture(source),
            _ => self.misc.load_texture(source),
        }
        .map_err(|error| error.to_string())?;
        let index = self.extra_textures.len();
        self.extra_textures.push(image);
        self.extra_sources.insert(key, index);
        Ok(index)
    }
}

fn text(attributes: &Attributes, key: &str) -> Option<String> {
    attributes.text(key).map(|value| value.into_owned())
}

fn list(attributes: &Attributes, key: &str) -> Option<Vec<String>> {
    text(attributes, key).map(|value| value.split(',').map(str::to_owned).collect())
}

fn parse_color(attributes: &Attributes) -> [u8; 4] {
    let name = text(attributes, "color").unwrap_or_else(|| "ffffff".to_owned());
    let color = crate::dialog::Color::parse_hex(&name);
    let mut bytes = [color.r, color.g, color.b, 255];
    if let Some(alpha) = attributes.float("alpha") {
        bytes = scale_color(bytes, alpha);
    }
    bytes
}

/// `Color * float` in FNA: each channel is truncated and clamped.
fn scale_color(color: [u8; 4], scale: f32) -> [u8; 4] {
    color.map(|channel| ((f32::from(channel) * scale) as i32).clamp(0, 255) as u8)
}

fn fader(attributes: &Attributes, key: &str) -> Result<Option<Fader>, String> {
    let Some(value) = text(attributes, key) else {
        return Ok(None);
    };
    let mut segments = Vec::new();
    for part in value.split(':') {
        let (position, fade) = part
            .split_once(',')
            .ok_or_else(|| format!("{key} segment {part:?} has no comma"))?;
        let (from, to) = position
            .split_once('-')
            .ok_or_else(|| format!("{key} positions {position:?} have no dash"))?;
        let (value_from, value_to) = fade
            .split_once('-')
            .ok_or_else(|| format!("{key} values {fade:?} have no dash"))?;
        segments.push(FadeSegment {
            from: parse_fade_position(from)?,
            to: parse_fade_position(to)?,
            value_from: value_from
                .trim()
                .parse()
                .map_err(|_| format!("{key} value {value_from:?} is not a number"))?,
            value_to: value_to
                .trim()
                .parse()
                .map_err(|_| format!("{key} value {value_to:?} is not a number"))?,
        });
    }
    Ok(Some(Fader { segments }))
}

fn parse_fade_position(text: &str) -> Result<f32, String> {
    let (negative, digits) = match text.strip_prefix('n') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let value: i32 = digits
        .trim()
        .parse()
        .map_err(|_| format!("fade position {text:?} is not an integer"))?;
    Ok(if negative {
        -value as f32
    } else {
        value as f32
    })
}

/// The original `ParseLevelsList` wildcard: `*` matches any run of characters,
/// anchored to the whole room name and case-sensitive.
fn matches_room(pattern: &str, room: &str) -> bool {
    if !pattern.contains('*') {
        return pattern == room;
    }
    let pattern: Vec<char> = pattern.chars().collect();
    let room: Vec<char> = room.chars().collect();
    let (mut p, mut r) = (0usize, 0usize);
    let mut star = None;
    let mut retry = 0usize;
    while r < room.len() {
        if p < pattern.len() && pattern[p] == room[r] {
            p += 1;
            r += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star = Some(p);
            p += 1;
            retry = r;
        } else if let Some(at) = star {
            p = at + 1;
            retry += 1;
            r = retry;
        } else {
            return false;
        }
    }
    while p < pattern.len() && pattern[p] == '*' {
        p += 1;
    }
    p == pattern.len()
}

#[cfg(test)]
impl Backdrops {
    /// The live layer kinds in authored order, background first.
    pub(crate) fn kinds(&self) -> Vec<(bool, &'static str)> {
        self.background
            .iter()
            .map(|layer| (false, layer.kind.name()))
            .chain(
                self.foreground
                    .iter()
                    .map(|layer| (true, layer.kind.name())),
            )
            .collect()
    }

    /// The live layer states in authored order, background first.
    pub(crate) fn layer_states(&self) -> Vec<(bool, &'static str, bool, bool, f32)> {
        self.background
            .iter()
            .map(|layer| {
                (
                    false,
                    layer.kind.name(),
                    layer.force_visible,
                    layer.visible,
                    layer.fade,
                )
            })
            .chain(self.foreground.iter().map(|layer| {
                (
                    true,
                    layer.kind.name(),
                    layer.force_visible,
                    layer.visible,
                    layer.fade,
                )
            }))
            .collect()
    }

    pub(crate) fn room_is_tall(&self, room: &str) -> bool {
        self.tall_rooms.contains(room)
    }
}

#[cfg(test)]
impl Kind {
    fn name(&self) -> &'static str {
        match self {
            Kind::Parallax(_) => "parallax",
            Kind::Snow(snow) => {
                if snow.foreground {
                    "snowfg"
                } else {
                    "snowbg"
                }
            }
            Kind::Blackhole(_) => "blackhole",
            Kind::Weather(_) => "weather",
            Kind::Effect(effect) => effect.name(),
        }
    }
}
