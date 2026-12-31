//! The remaining procedural map backdrops.
//!
//! Each effect follows its original class under `Celeste/`:
//! `StarsBG`, `DreamStars`, `MirrorFG`, `ReflectionFG`, `CoreStarsFG`,
//! `Petals`, `Godrays`, `NorthernLights`, `FinalBossStarfield`, `Starfield`,
//! `Planets`, `RainFG` and `HeatWave`. They keep the renderer-owned random
//! stream passed from [`super::Backdrops`], draw with the map's authored layer
//! order and use the real gameplay and Misc atlas art where the original does.
//!
//! A few effects have a `Direction.Rotate(...)` call in the original whose
//! returned vector is discarded. That call has no effect there, so it has no
//! effect here either.

use std::f32::consts::{PI, TAU};

use crate::atlas::{Image, Rect, Sprite};
use crate::maps::{Attributes, Point};
use crate::player::{Vec2, vec2};
use crate::runtime::{Frame, HEIGHT, Random, WIDTH, blend, calc, ease};
use crate::save::{CoreMode, Session};

use super::{Assets, Fader, ImageSlot, TextureRef, fader};

type Color = [u8; 4];

const WHITE: Color = [255, 255, 255, 255];
const BLACK: Color = [0, 0, 0, 255];

fn hex(name: &str) -> Color {
    let color = crate::dialog::Color::parse_hex(name);
    [color.r, color.g, color.b, 255]
}

/// `Color * float` in FNA: every channel is scaled and truncated.
fn scaled(color: Color, amount: f32) -> Color {
    color.map(|channel| ((f32::from(channel) * amount) as i32).clamp(0, 255) as u8)
}

/// `Color.Lerp` for the straight channel bytes the effects use.
fn mixed(from: Color, to: Color, amount: f32) -> Color {
    std::array::from_fn(|channel| {
        calc::lerp(f32::from(from[channel]), f32::from(to[channel]), amount) as u8
    })
}

/// C# `(x % m + m) % m`.
fn wrap_mod(value: f32, modulus: f32) -> f32 {
    (value % modulus + modulus) % modulus
}

fn clone_texture(texture: &TextureRef) -> TextureRef {
    let image = match &texture.image {
        ImageSlot::Game(index) => ImageSlot::Game(*index),
        ImageSlot::Extra(index) => ImageSlot::Extra(*index),
    };
    TextureRef {
        sprite: texture.sprite.clone(),
        image,
    }
}

fn image_of<'a>(texture: &TextureRef, game: &'a [Image], extra: &'a [Image]) -> Option<&'a Image> {
    match &texture.image {
        ImageSlot::Game(index) => game.get(*index),
        ImageSlot::Extra(index) => extra.get(*index),
    }
}

fn game_frames(assets: &Assets<'_>, prefix: &str) -> Result<Vec<TextureRef>, String> {
    let frames: Vec<TextureRef> = assets
        .game
        .frames(prefix)
        .map(|sprite| TextureRef {
            sprite: sprite.clone(),
            image: ImageSlot::Game(sprite.source),
        })
        .collect();
    if frames.is_empty() {
        Err(format!("the gameplay atlas has no subtextures {prefix}"))
    } else {
        Ok(frames)
    }
}

fn game_sprite(assets: &Assets<'_>, name: &str) -> Result<TextureRef, String> {
    let sprite = assets
        .game
        .sprite(name)
        .ok_or_else(|| format!("the gameplay atlas has no image {name}"))?;
    Ok(TextureRef {
        sprite: sprite.clone(),
        image: ImageSlot::Game(sprite.source),
    })
}

fn misc_texture(assets: &mut Assets<'_>, name: &str) -> Result<TextureRef, String> {
    assets.texture(name, "misc")
}

/// The colour attribute of a declaration, with `alpha` applied as
/// `ParseBackdrop` does to `Backdrop.Color`.
fn attribute_color(attributes: &Attributes) -> Color {
    let name = attributes
        .text("color")
        .map(|value| value.into_owned())
        .unwrap_or_else(|| "ffffff".to_owned());
    let color = crate::dialog::Color::parse_hex(&name);
    [color.r, color.g, color.b, 255]
}

fn attribute_tint(attributes: &Attributes) -> Color {
    let color = attribute_color(attributes);
    match attributes.float("alpha") {
        Some(alpha) => scaled(color, alpha),
        None => color,
    }
}

/// Draws one atlas sprite with the point sampling of the game's sprite batch.
/// `origin` is measured in the full untrimmed frame, as `MTexture.Draw` takes
/// it. `scale` is the pixel scale of the quad and `rotation` is clockwise.
fn draw_texture(
    frame: &mut Frame,
    texture: &TextureRef,
    game: &[Image],
    extra: &[Image],
    at: Vec2,
    origin: Vec2,
    tint: Color,
    scale: Vec2,
    rotation: f32,
) {
    let Some(image) = image_of(texture, game, extra) else {
        return;
    };
    let sprite = &texture.sprite;
    let clip = sprite.clip;
    if clip.width == 0 || clip.height == 0 || scale.x == 0.0 || scale.y == 0.0 {
        return;
    }
    let (sin, cos) = rotation.sin_cos();
    let left = sprite.draw_offset.0 as f32 - origin.x;
    let top = sprite.draw_offset.1 as f32 - origin.y;
    let (right, bottom) = (left + clip.width as f32, top + clip.height as f32);
    let corners = [(left, top), (right, top), (left, bottom), (right, bottom)].map(|(x, y)| {
        let (x, y) = (x * scale.x, y * scale.y);
        (at.x + x * cos - y * sin, at.y + x * sin + y * cos)
    });
    let covered = |pick: fn((f32, f32)) -> f32, size: usize| {
        let ends = corners.map(pick);
        let start = ends.iter().copied().fold(f32::INFINITY, f32::min);
        let end = ends.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        (start.floor() as i32).max(0)..(end.ceil() as i32).min(size as i32)
    };
    let columns = covered(|(x, _)| x, WIDTH);
    for y in covered(|(_, y)| y, HEIGHT) {
        for x in columns.clone() {
            let (dx, dy) = (x as f32 + 0.5 - at.x, y as f32 + 0.5 - at.y);
            let texel_x = ((dx * cos + dy * sin) / scale.x - left).floor();
            let texel_y = ((dy * cos - dx * sin) / scale.y - top).floor();
            if (0.0..clip.width as f32).contains(&texel_x)
                && (0.0..clip.height as f32).contains(&texel_y)
            {
                let source_x = clip.x + texel_x as u32;
                let source_y = clip.y + texel_y as u32;
                let index = (source_y as usize * image.width as usize + source_x as usize) * 4;
                let texel = [
                    image.rgba[index],
                    image.rgba[index + 1],
                    image.rgba[index + 2],
                    image.rgba[index + 3],
                ];
                let mut color = [0u8; 4];
                for channel in 0..4 {
                    color[channel] =
                        ((u16::from(texel[channel]) * u16::from(tint[channel]) + 127) / 255) as u8;
                }
                frame.blend(x, y, color);
            }
        }
    }
}

/// Draws a rotated and scaled 1x1 white pixel, as `Draw.Pixel.DrawCentered`
/// does for the rain streaks.
fn draw_rotated_pixel(frame: &mut Frame, at: Vec2, scale: Vec2, rotation: f32, tint: Color) {
    if scale.x == 0.0 || scale.y == 0.0 {
        return;
    }
    let (sin, cos) = rotation.sin_cos();
    let half_x = 0.5 * scale.x;
    let half_y = 0.5 * scale.y;
    let corners = [
        (-half_x, -half_y),
        (half_x, -half_y),
        (-half_x, half_y),
        (half_x, half_y),
    ]
    .map(|(x, y)| (at.x + x * cos - y * sin, at.y + x * sin + y * cos));
    let min_x = corners
        .iter()
        .map(|corner| corner.0)
        .fold(f32::INFINITY, f32::min)
        .floor() as i32;
    let max_x = corners
        .iter()
        .map(|corner| corner.0)
        .fold(f32::NEG_INFINITY, f32::max)
        .ceil() as i32;
    let min_y = corners
        .iter()
        .map(|corner| corner.1)
        .fold(f32::INFINITY, f32::min)
        .floor() as i32;
    let max_y = corners
        .iter()
        .map(|corner| corner.1)
        .fold(f32::NEG_INFINITY, f32::max)
        .ceil() as i32;
    for y in min_y.max(0)..max_y.min(HEIGHT as i32) {
        for x in min_x.max(0)..max_x.min(WIDTH as i32) {
            let dx = x as f32 + 0.5 - at.x;
            let dy = y as f32 + 0.5 - at.y;
            let local_x = (dx * cos + dy * sin) / scale.x;
            let local_y = (dy * cos - dx * sin) / scale.y;
            if (-0.5..0.5).contains(&local_x) && (-0.5..0.5).contains(&local_y) {
                frame.blend(x, y, tint);
            }
        }
    }
}

/// Fills a triangle with one colour under the game's alpha blending. The
/// coverage rule matches a triangle list with no culling, so shared edges are
/// drawn once.
fn fill_triangle(frame: &mut Frame, a: Vec2, b: Vec2, c: Vec2, color: Color) {
    let edge = |from: Vec2, to: Vec2, p: Vec2| {
        (to.x - from.x) * (p.y - from.y) - (to.y - from.y) * (p.x - from.x)
    };
    let area = edge(a, b, c);
    if area == 0.0 {
        return;
    }
    let (b, c) = if area < 0.0 { (c, b) } else { (b, c) };
    let covers = |from: Vec2, to: Vec2, value: f32| {
        value > 0.0 || value == 0.0 && (from.y > to.y || from.y == to.y && from.x < to.x)
    };
    let span = |a: f32, b: f32, c: f32, size: usize| {
        let start = a.min(b).min(c).floor().max(0.0) as usize;
        let end = (a.max(b).max(c).ceil().min(size as f32)).max(0.0) as usize;
        start..end
    };
    let columns = span(a.x, b.x, c.x, WIDTH);
    for y in span(a.y, b.y, c.y, HEIGHT) {
        for x in columns.clone() {
            let p = vec2(x as f32 + 0.5, y as f32 + 0.5);
            let wa = edge(b, c, p);
            let wb = edge(c, a, p);
            let wc = edge(a, b, p);
            if covers(b, c, wa) && covers(c, a, wb) && covers(a, b, wc) {
                frame.blend(x as i32, y as i32, color);
            }
        }
    }
}

#[derive(Clone, Copy)]
struct TexVertex {
    at: Vec2,
    uv: Vec2,
    color: Color,
}

fn sample_linear_wrap(image: &Image, clip: Rect, u: f32, v: f32) -> [f32; 4] {
    let width = clip.width as i32;
    let height = clip.height as i32;
    if width == 0 || height == 0 {
        return [0.0; 4];
    }
    let fu = u.rem_euclid(1.0) * clip.width as f32 - 0.5;
    let fv = v.rem_euclid(1.0) * clip.height as f32 - 0.5;
    let x0 = fu.floor() as i32;
    let y0 = fv.floor() as i32;
    let tx = fu - x0 as f32;
    let ty = fv - y0 as f32;
    let xa = x0.rem_euclid(width) as u32;
    let xb = (x0 + 1).rem_euclid(width) as u32;
    let ya = y0.rem_euclid(height) as u32;
    let yb = (y0 + 1).rem_euclid(height) as u32;
    let texel = |x: u32, y: u32| -> [f32; 4] {
        let source_x = clip.x + x;
        let source_y = clip.y + y;
        let index = (source_y as usize * image.width as usize + source_x as usize) * 4;
        [
            f32::from(image.rgba[index]),
            f32::from(image.rgba[index + 1]),
            f32::from(image.rgba[index + 2]),
            f32::from(image.rgba[index + 3]),
        ]
    };
    let top = texel(xa, ya);
    let top_right = texel(xb, ya);
    let bottom = texel(xa, yb);
    let bottom_right = texel(xb, yb);
    let mut out = [0.0; 4];
    for channel in 0..4 {
        let top_mix = top[channel] + (top_right[channel] - top[channel]) * tx;
        let bottom_mix = bottom[channel] + (bottom_right[channel] - bottom[channel]) * tx;
        out[channel] = top_mix + (bottom_mix - top_mix) * ty;
    }
    out
}

fn fill_textured_triangle(
    buffer: &mut [[u8; 4]],
    image: &Image,
    clip: Rect,
    a: TexVertex,
    b: TexVertex,
    c: TexVertex,
) {
    let edge = |from: Vec2, to: Vec2, p: Vec2| {
        (to.x - from.x) * (p.y - from.y) - (to.y - from.y) * (p.x - from.x)
    };
    let area = edge(a.at, b.at, c.at);
    if area == 0.0 {
        return;
    }
    let (b, c) = if area < 0.0 { (c, b) } else { (b, c) };
    let covers = |from: Vec2, to: Vec2, value: f32| {
        value > 0.0 || value == 0.0 && (from.y > to.y || from.y == to.y && from.x < to.x)
    };
    let span = |a: f32, b: f32, c: f32, size: usize| {
        let start = a.min(b).min(c).floor().max(0.0) as usize;
        let end = (a.max(b).max(c).ceil().min(size as f32)).max(0.0) as usize;
        start..end
    };
    let columns = span(a.at.x, b.at.x, c.at.x, WIDTH);
    for y in span(a.at.y, b.at.y, c.at.y, HEIGHT) {
        for x in columns.clone() {
            let p = vec2(x as f32 + 0.5, y as f32 + 0.5);
            let wa = edge(b.at, c.at, p);
            let wb = edge(c.at, a.at, p);
            let wc = edge(a.at, b.at, p);
            if !(covers(b.at, c.at, wa) && covers(c.at, a.at, wb) && covers(a.at, b.at, wc)) {
                continue;
            }
            let inv = 1.0 / (wa + wb + wc);
            let u = (a.uv.x * wa + b.uv.x * wb + c.uv.x * wc) * inv;
            let v = (a.uv.y * wa + b.uv.y * wb + c.uv.y * wc) * inv;
            let texel = sample_linear_wrap(image, clip, u, v);
            let color: Color = std::array::from_fn(|channel| {
                let channel_color = f32::from(a.color[channel]) * wa
                    + f32::from(b.color[channel]) * wb
                    + f32::from(c.color[channel]) * wc;
                (channel_color * inv * texel[channel] / 255.0).clamp(0.0, 255.0) as u8
            });
            blend(&mut buffer[y * WIDTH + x], color);
        }
    }
}

/// `GaussianBlur5` downwards, with its taps drawn together to a quarter. They
/// then lie a pixel and half a pixel away, and as the game does not smooth
/// between pixels here, each takes the whole pixel that it falls on.
fn blur_vertical(buffer: &[[u8; 4]]) -> Vec<[u8; 4]> {
    // Above, here and below. The tap half a pixel up still falls on this one.
    const WEIGHTS: [(i32, f32); 3] = [(-1, 0.15), (0, 0.2 + 0.3), (1, 0.2 + 0.15)];
    let mut out = vec![[0u8; 4]; WIDTH * HEIGHT];
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let mut sum = [0.0f32; 4];
            for (down, weight) in WEIGHTS {
                let row = (y as i32 + down).clamp(0, HEIGHT as i32 - 1) as usize;
                for channel in 0..4 {
                    sum[channel] += f32::from(buffer[row * WIDTH + x][channel]) * weight;
                }
            }
            out[y * WIDTH + x] = sum.map(|value| value.round().clamp(0.0, 255.0) as u8);
        }
    }
    out
}

/// One of the authored procedural backdrop styles.
#[derive(Clone)]
pub(super) struct Effect {
    kind: EffectKind,
}

#[derive(Clone)]
enum EffectKind {
    Stars(Stars),
    DreamStars(DreamStars),
    Sparkles(Sparkles),
    CoreStars(CoreStars),
    Petals(Petals),
    Godrays(Godrays),
    NorthernLights(NorthernLights),
    BossStarField(BossStarField),
    Starfield(Starfield),
    Planets(Planets),
    Rain(Rain),
    HeatWave(HeatWave),
}

impl Effect {
    pub(super) fn new(
        name: &str,
        attributes: &Attributes,
        assets: &mut Assets<'_>,
        random: &mut Random,
    ) -> Result<Effect, String> {
        let kind = match name {
            "stars" => EffectKind::Stars(Stars::new(assets, random)?),
            "dreamstars" => EffectKind::DreamStars(DreamStars::new(random)),
            "mirrorfg" => EffectKind::Sparkles(Sparkles::new([255, 0, 0, 255], random)),
            "reflectionfg" => EffectKind::Sparkles(Sparkles::new(hex("f52b63"), random)),
            "corestarsfg" => EffectKind::CoreStars(CoreStars::new(random)),
            "petals" => EffectKind::Petals(Petals::new(assets, random)?),
            "godrays" => EffectKind::Godrays(Godrays::new(random)),
            "northernlights" => EffectKind::NorthernLights(NorthernLights::new(assets, random)?),
            "bossstarfield" => EffectKind::BossStarField(BossStarField::new(random)),
            "starfield" => {
                let color = attribute_color(attributes);
                let speed = attributes.float("speed").unwrap_or(1.0);
                let scroll = vec2(
                    attributes.float("scrollx").unwrap_or(1.0),
                    attributes.float("scrolly").unwrap_or(1.0),
                );
                EffectKind::Starfield(Starfield::new(assets, color, speed, scroll, random)?)
            }
            "planets" => {
                let count = attributes.float("count").unwrap_or(32.0) as i32;
                let size = attributes
                    .text("size")
                    .map(|value| value.into_owned())
                    .unwrap_or_else(|| "small".to_owned());
                let color = attribute_tint(attributes);
                let scroll = vec2(
                    attributes.float("scrollx").unwrap_or(1.0),
                    attributes.float("scrolly").unwrap_or(1.0),
                );
                EffectKind::Planets(Planets::new(assets, count, &size, color, scroll, random)?)
            }
            "rain" => {
                let fade_x = fader(attributes, "fadex")?;
                EffectKind::Rain(Rain::new(fade_x, random))
            }
            "heatwave" => {
                let mist = misc_texture(assets, "mist")?;
                EffectKind::HeatWave(HeatWave::new(mist, random))
            }
            _ => return Err(format!("background type {name} does not exist")),
        };
        Ok(Effect { kind })
    }

    pub(super) fn reset_expired_flecks(&mut self, random: &mut Random) {
        let (flecks, style) = match &mut self.kind {
            EffectKind::Sparkles(s) => (&mut s.flecks, FleckStyle::Sparkle),
            EffectKind::CoreStars(s) => (&mut s.flecks, FleckStyle::CoreStar),
            EffectKind::HeatWave(w) => (&mut w.flecks, FleckStyle::Heat),
            _ => return,
        };
        for fleck in flecks {
            if fleck.percent >= 1.0 {
                reset_fleck(fleck, 0.0, style, random);
            }
        }
    }

    pub(super) fn update(
        &mut self,
        session: &Session,
        core_mode: CoreMode,
        visible: bool,
        wanted: bool,
        camera: Point,
        delta: f32,
        room_tall: bool,
        player: Option<Vec2>,
        starfield: f32,
        northern_lights: f32,
        northern_lights_offset: f32,
        random: &mut Random,
    ) {
        match &mut self.kind {
            EffectKind::Stars(stars) => stars.update(session, visible, delta),
            EffectKind::DreamStars(dream) => dream.update(camera, delta),
            EffectKind::Sparkles(sparkles) => sparkles.update(visible, delta),
            EffectKind::CoreStars(stars) => stars.update(visible, delta),
            EffectKind::Petals(petals) => petals.update(visible, delta),
            EffectKind::Godrays(rays) => rays.update(wanted, delta, camera, player, random),
            EffectKind::NorthernLights(lights) => {
                lights.update(
                    visible,
                    delta,
                    northern_lights,
                    northern_lights_offset,
                    random,
                );
            }
            EffectKind::BossStarField(field) => field.update(visible, delta, room_tall, starfield),
            EffectKind::Starfield(field) => field.update(delta),
            EffectKind::Planets(_) => {}
            EffectKind::Rain(rain) => rain.update(wanted, delta, camera),
            EffectKind::HeatWave(wave) => wave.update(core_mode, wanted, delta),
        }
    }

    pub(super) fn draw(
        &self,
        frame: &mut Frame,
        game_textures: &[Image],
        extra_textures: &[Image],
        camera: Point,
        fade_multiplier: f32,
        visible: bool,
    ) {
        match &self.kind {
            EffectKind::Stars(stars) => {
                if visible {
                    stars.draw(frame, game_textures, camera);
                }
            }
            EffectKind::DreamStars(dream) => {
                if visible {
                    dream.draw(frame);
                }
            }
            EffectKind::Sparkles(sparkles) => {
                if visible {
                    sparkles.draw(frame, camera);
                }
            }
            EffectKind::CoreStars(stars) => {
                if visible {
                    stars.draw(frame, camera);
                }
            }
            EffectKind::Petals(petals) => {
                if visible {
                    petals.draw(frame, game_textures, camera);
                }
            }
            EffectKind::Godrays(rays) => rays.draw(frame),
            EffectKind::NorthernLights(lights) => {
                if visible {
                    lights.draw(frame, extra_textures, camera);
                }
            }
            EffectKind::BossStarField(field) => {
                if visible {
                    field.draw(frame, camera);
                }
            }
            EffectKind::Starfield(field) => {
                if visible {
                    field.draw(frame, game_textures, camera, fade_multiplier);
                }
            }
            EffectKind::Planets(planets) => {
                if visible {
                    planets.draw(frame, game_textures, camera, fade_multiplier);
                }
            }
            EffectKind::Rain(rain) => {
                if visible {
                    rain.draw(frame, camera);
                }
            }
            EffectKind::HeatWave(wave) => wave.draw(frame, extra_textures, camera),
        }
    }

    pub(super) fn reset(&mut self, random: &mut Random) {
        match &mut self.kind {
            EffectKind::Stars(stars) => stars.reset(random),
            EffectKind::DreamStars(dream) => dream.reset(random),
            EffectKind::Sparkles(sparkles) => sparkles.reset(random),
            EffectKind::CoreStars(stars) => stars.reset(random),
            EffectKind::Petals(petals) => petals.reset(random),
            EffectKind::Godrays(rays) => rays.reset(random),
            EffectKind::NorthernLights(lights) => lights.reset(random),
            EffectKind::BossStarField(field) => field.reset(random),
            EffectKind::Starfield(field) => field.reset(random),
            EffectKind::Planets(planets) => planets.reset(random),
            EffectKind::Rain(rain) => rain.reset(random),
            EffectKind::HeatWave(wave) => wave.reset(random),
        }
    }
}

// StarsBG

#[derive(Clone)]
struct Star {
    position: Vec2,
    timer: f32,
    rate: f32,
    texture_set: usize,
}

#[derive(Clone)]
struct Stars {
    sets: Vec<Vec<TextureRef>>,
    center: Vec2,
    stars: Vec<Star>,
    colors: [Color; 8],
    falling: f32,
    dreaming: bool,
}

impl Stars {
    fn new(assets: &Assets<'_>, random: &mut Random) -> Result<Stars, String> {
        let mut sets = Vec::with_capacity(3);
        for prefix in ["bgs/02/stars/a", "bgs/02/stars/b", "bgs/02/stars/c"] {
            sets.push(game_frames(assets, prefix)?);
        }
        let first = &sets[0][0].sprite;
        let center = vec2(first.width as f32, first.height as f32) * 0.5;
        let teal = scaled([0, 128, 128, 255], 0.7);
        let colors: [Color; 8] =
            std::array::from_fn(|index| scaled(teal, 1.0 - index as f32 / 8.0));
        let mut stars = Stars {
            sets,
            center,
            stars: Vec::with_capacity(100),
            colors,
            falling: 0.0,
            dreaming: false,
        };
        stars.init(random);
        Ok(stars)
    }

    fn init(&mut self, random: &mut Random) {
        self.stars.clear();
        let set_count = self.sets.len();
        for _ in 0..100 {
            let position = vec2(random.next_f32() * 320.0, random.next_f32() * 180.0);
            let timer = random.next_f32() * (PI * 2.0);
            let rate = 2.0 + random.next_f32() * 2.0;
            let texture_set = random.below(set_count);
            self.stars.push(Star {
                position,
                timer,
                rate,
                texture_set,
            });
        }
        self.falling = 0.0;
        self.dreaming = false;
    }

    fn reset(&mut self, random: &mut Random) {
        self.init(random);
    }

    fn update(&mut self, session: &Session, visible: bool, delta: f32) {
        self.dreaming = session.dreaming;
        if visible {
            for star in &mut self.stars {
                star.timer += delta * star.rate;
            }
            if session.dreaming {
                self.falling += delta * 12.0;
            }
        }
    }

    fn draw(&self, frame: &mut Frame, game_textures: &[Image], camera: Point) {
        frame.pixels.fill(BLACK);
        let mut color = WHITE;
        let mut amount = 100usize;
        if self.dreaming {
            color = scaled([0, 128, 128, 255], 0.7);
        } else {
            amount /= 2;
        }
        for index in 0..amount {
            let star = &self.stars[index];
            let set = &self.sets[star.texture_set];
            let frame_index = (((f64::from(star.timer).sin() + 1.0) / 2.0) * set.len() as f64)
                as usize
                % set.len();
            let texture = &set[frame_index];
            let mut position = star.position;
            if self.dreaming {
                position.y -= camera.y;
                position.y += self.falling * star.rate;
                position.y %= 180.0;
                if position.y < 0.0 {
                    position.y += 180.0;
                }
                for (j, trail_color) in self.colors.iter().enumerate() {
                    let trail = vec2(position.x, position.y - j as f32);
                    draw_texture(
                        frame,
                        texture,
                        game_textures,
                        &[],
                        trail,
                        self.center,
                        *trail_color,
                        vec2(1.0, 1.0),
                        0.0,
                    );
                }
            }
            draw_texture(
                frame,
                texture,
                game_textures,
                &[],
                position,
                self.center,
                color,
                vec2(1.0, 1.0),
                0.0,
            );
        }
    }
}

// DreamStars

#[derive(Clone)]
struct DreamStar {
    position: Vec2,
    speed: f32,
    size: f32,
}

#[derive(Clone)]
struct DreamStars {
    stars: Vec<DreamStar>,
    angle: Vec2,
    last_camera: Vec2,
}

impl DreamStars {
    fn new(random: &mut Random) -> DreamStars {
        let mut dream = DreamStars {
            stars: Vec::with_capacity(50),
            angle: calc::normalize(vec2(-2.0, -7.0)),
            last_camera: Vec2::ZERO,
        };
        dream.init(random);
        dream
    }

    fn init(&mut self, random: &mut Random) {
        self.stars.clear();
        for _ in 0..50 {
            let position = vec2(random.next_f32() * 320.0, random.next_f32() * 180.0);
            let speed = 24.0 + random.next_f32() * 24.0;
            let size = 2.0 + random.next_f32() * 6.0;
            self.stars.push(DreamStar {
                position,
                speed,
                size,
            });
        }
        self.last_camera = Vec2::ZERO;
    }

    fn reset(&mut self, random: &mut Random) {
        self.init(random);
    }

    fn update(&mut self, camera: Point, delta: f32) {
        let next_camera = vec2(camera.x, camera.y);
        let delta_camera = next_camera - self.last_camera;
        let angle = self.angle;
        for star in &mut self.stars {
            star.position += (angle * star.speed) * delta - delta_camera * 0.5;
        }
        self.last_camera = next_camera;
    }

    fn draw(&self, frame: &mut Frame) {
        let color = [0, 128, 128, 255];
        for star in &self.stars {
            let at = vec2(
                wrap_mod(star.position.x, 320.0),
                wrap_mod(star.position.y, 180.0),
            );
            let x = at.x as i32;
            let y = at.y as i32;
            let width = star.size as i32;
            let height = star.size as i32;
            for dx in 0..width {
                frame.blend(x + dx, y, color);
                frame.blend(x + dx, y + height - 1, color);
            }
            for dy in 0..height {
                frame.blend(x, y + dy, color);
                frame.blend(x + width - 1, y + dy, color);
            }
        }
    }
}

// MirrorFG, ReflectionFG and CoreStarsFG

#[derive(Clone, Copy, Default)]
struct Fleck {
    position: Vec2,
    percent: f32,
    duration: f32,
    direction: Vec2,
    speed: f32,
    color: usize,
}

#[derive(Clone, Copy)]
enum FleckStyle {
    Sparkle,
    CoreStar,
    Heat,
}

fn reset_fleck(fleck: &mut Fleck, percent: f32, style: FleckStyle, random: &mut Random) {
    fleck.percent = percent;
    fleck.position = vec2(random.below(320) as f32, random.below(180) as f32);
    fleck.speed = match style {
        FleckStyle::CoreStar => random.range_f32(2.0, 5.0),
        FleckStyle::Sparkle | FleckStyle::Heat => 4.0 + random.below(10) as f32,
    };
    // The original stores a spin value, but the rotation result is discarded.
    let _spin = random.range_f32(0.25, PI * 6.0);
    fleck.duration = random.range_f32(1.0, 4.0);
    fleck.direction = calc::angle_to_vector(random.next_f32() * (PI * 2.0), 1.0);
    fleck.color = random.below(if matches!(style, FleckStyle::Sparkle) {
        1
    } else {
        2
    });
}

fn advance_flecks(flecks: &mut [Fleck], delta: f32, speed_scale: f32, y_drift: f32) {
    for fleck in flecks {
        fleck.percent += delta / fleck.duration;
        fleck.position += (fleck.direction * fleck.speed) * speed_scale * delta;
        // The original calls `Direction.Rotate(...)` but discards the result.
        fleck.position.y += y_drift * delta;
    }
}

fn fleck_alpha(percent: f32) -> f32 {
    if percent < 0.7 {
        calc::clamped_map(percent, 0.0, 0.3, 0.0, 1.0)
    } else {
        calc::clamped_map(percent, 0.7, 1.0, 1.0, 0.0)
    }
}

fn draw_fleck(frame: &mut Frame, fleck: &Fleck, color: Color, fade: f32, camera: Point) {
    let position = vec2(
        wrap_mod(fleck.position.x - camera.x, 320.0),
        wrap_mod(fleck.position.y - camera.y, 180.0),
    );
    let alpha = fleck_alpha(fleck.percent);
    let color = scaled(color, fade * alpha);
    frame.blend(position.x as i32, position.y as i32, color);
}

#[derive(Clone)]
struct Sparkles {
    flecks: Vec<Fleck>,
    color: Color,
    fade: f32,
}

impl Sparkles {
    fn new(color: Color, random: &mut Random) -> Sparkles {
        let mut sparkles = Sparkles {
            flecks: vec![Fleck::default(); 50],
            color,
            fade: 0.0,
        };
        sparkles.init(random);
        sparkles
    }

    fn init(&mut self, random: &mut Random) {
        for fleck in &mut self.flecks {
            let percent = random.next_f32();
            reset_fleck(fleck, percent, FleckStyle::Sparkle, random);
        }
        self.fade = 0.0;
    }

    fn reset(&mut self, random: &mut Random) {
        self.init(random);
    }

    fn update(&mut self, visible: bool, delta: f32) {
        advance_flecks(&mut self.flecks, delta, 1.0, 0.0);
        self.fade = calc::approach(self.fade, if visible { 1.0 } else { 0.0 }, delta);
    }

    fn draw(&self, frame: &mut Frame, camera: Point) {
        if self.fade <= 0.0 {
            return;
        }
        for fleck in &self.flecks {
            draw_fleck(frame, fleck, self.color, self.fade, camera);
        }
    }
}

#[derive(Clone)]
struct CoreStars {
    flecks: Vec<Fleck>,
    colors: [Color; 2],
    fade: f32,
}

impl CoreStars {
    fn new(random: &mut Random) -> CoreStars {
        let mut stars = CoreStars {
            flecks: vec![Fleck::default(); 50],
            colors: [WHITE, hex("d8baf8")],
            fade: 0.0,
        };
        stars.init(random);
        stars
    }

    fn init(&mut self, random: &mut Random) {
        for fleck in &mut self.flecks {
            let percent = random.next_f32();
            reset_fleck(fleck, percent, FleckStyle::CoreStar, random);
        }
        self.fade = 0.0;
    }

    fn reset(&mut self, random: &mut Random) {
        self.init(random);
    }

    fn update(&mut self, visible: bool, delta: f32) {
        advance_flecks(&mut self.flecks, delta, 1.0, 0.0);
        self.fade = calc::approach(self.fade, if visible { 1.0 } else { 0.0 }, delta);
    }

    fn draw(&self, frame: &mut Frame, camera: Point) {
        if self.fade <= 0.0 {
            return;
        }
        for fleck in &self.flecks {
            draw_fleck(frame, fleck, self.colors[fleck.color], self.fade, camera);
        }
    }
}

// Petals

const PETAL_COLOR: Color = [255, 58, 163, 255];

#[derive(Clone)]
struct Petal {
    position: Vec2,
    speed: f32,
    spin: f32,
    max_rotate: f32,
    color: usize,
    rotation_counter: f32,
}

#[derive(Clone)]
struct Petals {
    texture: TextureRef,
    particles: Vec<Petal>,
    colors: [Color; 1],
    fade: f32,
}

impl Petals {
    fn new(assets: &Assets<'_>, random: &mut Random) -> Result<Petals, String> {
        let texture = game_sprite(assets, "particles/petal")?;
        let mut petals = Petals {
            texture,
            particles: Vec::with_capacity(40),
            colors: [PETAL_COLOR],
            fade: 0.0,
        };
        petals.init(random);
        Ok(petals)
    }

    fn init(&mut self, random: &mut Random) {
        self.particles.clear();
        for _ in 0..40 {
            let position = vec2(random.below(352) as f32, random.below(212) as f32);
            let speed = random.range_f32(6.0, 16.0);
            let spin = random.range_f32(8.0, 12.0) * 0.2;
            let color = random.below(1);
            let rotation_counter = random.next_f32() * (PI * 2.0);
            let max_rotate = random.range_f32(0.3, 0.6) * (PI / 2.0);
            self.particles.push(Petal {
                position,
                speed,
                spin,
                max_rotate,
                color,
                rotation_counter,
            });
        }
        self.fade = 0.0;
    }

    fn reset(&mut self, random: &mut Random) {
        self.init(random);
    }

    fn update(&mut self, visible: bool, delta: f32) {
        for petal in &mut self.particles {
            petal.position.y += petal.speed * delta;
            petal.rotation_counter += petal.spin * delta;
        }
        self.fade = calc::approach(self.fade, if visible { 1.0 } else { 0.0 }, delta);
    }

    fn draw(&self, frame: &mut Frame, game_textures: &[Image], camera: Point) {
        if self.fade <= 0.0 {
            return;
        }
        let origin = vec2(
            self.texture.sprite.width as f32 * 0.5,
            self.texture.sprite.height as f32 * 0.5,
        );
        for petal in &self.particles {
            let mut at = vec2(
                -16.0 + wrap_mod(petal.position.x - camera.x, 352.0),
                -16.0 + wrap_mod(petal.position.y - camera.y, 212.0),
            );
            let rot = (1.570_796_370_506_286_6_f64
                + f64::from(petal.rotation_counter * petal.max_rotate).sin())
                as f32;
            at += calc::angle_to_vector(rot, 4.0);
            let tint = scaled(self.colors[petal.color], self.fade);
            draw_texture(
                frame,
                &self.texture,
                game_textures,
                &[],
                at,
                origin,
                tint,
                vec2(1.0, 1.0),
                rot - 0.8,
            );
        }
    }
}

// Godrays

#[derive(Clone, Copy, Default)]
struct Ray {
    x: f32,
    y: f32,
    percent: f32,
    duration: f32,
    width: f32,
    length: f32,
}

impl Ray {
    fn reset(&mut self, random: &mut Random) {
        self.percent = 0.0;
        self.x = random.next_f32() * 384.0;
        self.y = random.next_f32() * 244.0;
        self.duration = 4.0 + random.next_f32() * 8.0;
        self.width = 8.0 + random.below(8) as f32;
        self.length = 20.0 + random.below(20) as f32;
    }
}

#[derive(Clone)]
struct Godrays {
    rays: [Ray; 6],
    color: Color,
    fade: f32,
    triangles: Vec<([Vec2; 3], Color)>,
}

impl Godrays {
    fn new(random: &mut Random) -> Godrays {
        let mut rays = Godrays {
            rays: [Ray::default(); 6],
            color: scaled(hex("f52b63"), 0.5),
            fade: 0.0,
            triangles: Vec::with_capacity(12),
        };
        rays.init(random);
        rays
    }

    fn init(&mut self, random: &mut Random) {
        for ray in &mut self.rays {
            ray.reset(random);
            ray.percent = random.next_f32();
        }
        self.fade = 0.0;
        self.triangles.clear();
    }

    fn reset(&mut self, random: &mut Random) {
        self.init(random);
    }

    fn update(
        &mut self,
        show: bool,
        delta: f32,
        camera: Point,
        player: Option<Vec2>,
        random: &mut Random,
    ) {
        self.fade = calc::approach(self.fade, if show { 1.0 } else { 0.0 }, delta);
        if self.fade <= 0.0 {
            self.triangles.clear();
            return;
        }
        let angle = calc::angle_to_vector(-1.6707964, 1.0);
        let perp = vec2(-angle.y, angle.x);
        self.triangles.clear();
        for index in 0..self.rays.len() {
            if self.rays[index].percent >= 1.0 {
                self.rays[index].reset(random);
            }
            self.rays[index].percent += delta / self.rays[index].duration;
            self.rays[index].y += 8.0 * delta;
            let p = self.rays[index].percent;
            let rx = -32.0 + wrap_mod(self.rays[index].x - camera.x * 0.9, 384.0);
            let ry = -32.0 + wrap_mod(self.rays[index].y - camera.y * 0.9, 244.0);
            let rw = self.rays[index].width;
            let rh = self.rays[index].length;
            let pos = vec2(rx as i32 as f32, ry as i32 as f32);
            let phase = if p < 0.5 { p } else { 1.0 - p };
            let eased = ease::cube_in_out(calc::clamp(phase * 2.0, 0.0, 1.0));
            let mut color = scaled(scaled(self.color, eased), self.fade);
            if let Some(player) = player {
                let length = (pos + vec2(camera.x, camera.y) - player).length();
                if length < 64.0 {
                    color = scaled(color, 0.25 + 0.75 * (length / 64.0));
                }
            }
            let a = pos + perp * rw + angle * rh;
            let b = pos - perp * rw;
            let c = pos + perp * rw;
            let d = pos - perp * rw - angle * rh;
            self.triangles.push(([a, b, c], color));
            self.triangles.push(([b, c, d], color));
        }
    }

    fn draw(&self, frame: &mut Frame) {
        if self.fade <= 0.0 || self.triangles.is_empty() {
            return;
        }
        for (triangle, color) in &self.triangles {
            fill_triangle(frame, triangle[0], triangle[1], triangle[2], *color);
        }
    }
}

// NorthernLights

#[derive(Clone)]
struct StrandNode {
    position: Vec2,
    texture_offset: f32,
    height: f32,
    top_alpha: f32,
    bottom_alpha: f32,
    sine_offset: f32,
    color: Color,
}

#[derive(Clone)]
struct Strand {
    /// Moves its colours on in the list of four. The original's stream differs in
    /// every run, but this one always starts the same, and would give all three
    /// strands one colour. The stream itself has to stay as it is, because the
    /// level's own numbers go by how long the flecks that share it last.
    shift: usize,
    nodes: Vec<StrandNode>,
    duration: f32,
    percent: f32,
    alpha: f32,
}

fn reset_strand(strand: &mut Strand, start_percent: f32, colors: &[Color; 4], random: &mut Random) {
    strand.percent = start_percent;
    strand.duration = random.range_f32(12.0, 32.0);
    strand.alpha = 0.0;
    strand.nodes.clear();
    let mut current = vec2(
        -40.0 + random.below(100) as f32,
        40.0 + random.below(50) as f32,
    );
    let mut texture_offset = random.next_f32();
    let shift = strand.shift;
    let pick = |random: &mut Random| colors[(random.below(4) + shift) % 4];
    let base_color = pick(random);
    for _ in 0..40 {
        let height = 10.0 + random.below(70) as f32;
        let top_alpha = random.range_f32(0.3, 0.8);
        let bottom_alpha = random.range_f32(0.5, 1.0);
        let sine_offset = random.next_f32() * (PI * 2.0);
        let blend_color = pick(random);
        let blend_amount = random.range_f32(0.0, 0.3);
        let color = mixed(base_color, blend_color, blend_amount);
        strand.nodes.push(StrandNode {
            position: current,
            texture_offset,
            height,
            top_alpha,
            bottom_alpha,
            sine_offset,
            color,
        });
        texture_offset += random.range_f32(0.02, 0.2);
        current += vec2(
            4.0 + random.below(16) as f32,
            -15.0 + random.below(30) as f32,
        );
    }
}

#[derive(Clone)]
struct LightParticle {
    position: Vec2,
    speed: f32,
    color: Color,
}

#[derive(Clone)]
struct NorthernLights {
    texture: TextureRef,
    strands: Vec<Strand>,
    particles: Vec<LightParticle>,
    colors: [Color; 4],
    alpha: f32,
    offset_y: f32,
}

impl NorthernLights {
    fn new(assets: &mut Assets<'_>, random: &mut Random) -> Result<NorthernLights, String> {
        let texture = misc_texture(assets, "northernlights")?;
        let mut lights = NorthernLights {
            texture,
            strands: Vec::with_capacity(3),
            particles: Vec::with_capacity(50),
            colors: [hex("2de079"), hex("62f4f6"), hex("45bc2e"), hex("3856f0")],
            alpha: 1.0,
            offset_y: 0.0,
        };
        lights.init(random);
        Ok(lights)
    }

    fn init(&mut self, random: &mut Random) {
        let colors = self.colors;
        self.strands.clear();
        for shift in 0..3 {
            let start = random.next_f32();
            let mut strand = Strand {
                shift,
                nodes: Vec::with_capacity(40),
                duration: 0.0,
                percent: 0.0,
                alpha: 0.0,
            };
            reset_strand(&mut strand, start, &colors, random);
            self.strands.push(strand);
        }
        self.particles.clear();
        for _ in 0..50 {
            let position = vec2(random.below(320) as f32, random.below(180) as f32);
            let speed = 4.0 + random.below(10) as f32;
            let color = colors[random.below(4)];
            self.particles.push(LightParticle {
                position,
                speed,
                color,
            });
        }
    }

    fn reset(&mut self, random: &mut Random) {
        self.init(random);
        self.alpha = 1.0;
        self.offset_y = 0.0;
    }

    fn update(
        &mut self,
        visible: bool,
        delta: f32,
        alpha: f32,
        offset_y: f32,
        random: &mut Random,
    ) {
        self.alpha = alpha;
        self.offset_y = offset_y;
        if visible {
            let colors = self.colors;
            for strand in &mut self.strands {
                strand.percent += delta / strand.duration;
                strand.alpha = calc::approach(
                    strand.alpha,
                    if strand.percent < 1.0 { 1.0 } else { 0.0 },
                    delta,
                );
                if strand.alpha <= 0.0 && strand.percent >= 1.0 {
                    reset_strand(strand, 0.0, &colors, random);
                }
                for node in &mut strand.nodes {
                    node.sine_offset += delta;
                }
            }
            for particle in &mut self.particles {
                particle.position.y += particle.speed * delta;
            }
        }
    }

    fn draw(&self, frame: &mut Frame, extra_textures: &[Image], camera: Point) {
        let Some(image) = image_of(&self.texture, &[], extra_textures) else {
            return;
        };
        let top = hex("020825");
        let bottom = hex("170c2f");
        let mut buffer = vec![[0u8; 4]; WIDTH * HEIGHT];
        for y in 0..HEIGHT {
            let amount = (y as f32 + 0.5) / HEIGHT as f32;
            let color = mixed(top, bottom, amount);
            for x in 0..WIDTH {
                buffer[y * WIDTH + x] = color;
            }
        }
        let clip = self.texture.sprite.clip;
        let mut triangles = Vec::new();
        for strand in &self.strands {
            let count = strand.nodes.len();
            if count < 2 {
                continue;
            }
            let mut last = &strand.nodes[0];
            for i in 1..count {
                let next = &strand.nodes[i];
                let last_alpha = (i as f32 / 4.0).min(1.0) * self.alpha;
                let next_alpha = ((count - i) as f32 / 4.0).min(1.0) * self.alpha;
                let last_sin_y = self.offset_y + (f64::from(last.sine_offset).sin() as f32) * 3.0;
                let next_sin_y = self.offset_y + (f64::from(next.sine_offset).sin() as f32) * 3.0;
                let last_bottom = scaled(last.color, last.bottom_alpha * strand.alpha * last_alpha);
                let last_top = scaled(last.color, last.top_alpha * strand.alpha * last_alpha);
                let next_top = scaled(next.color, next.top_alpha * strand.alpha * next_alpha);
                let next_bottom = scaled(next.color, next.bottom_alpha * strand.alpha * next_alpha);
                let bottom_left = TexVertex {
                    at: vec2(last.position.x, last.position.y + last_sin_y),
                    uv: vec2(last.texture_offset, 1.0),
                    color: last_bottom,
                };
                let top_left = TexVertex {
                    at: vec2(last.position.x, last.position.y - last.height + last_sin_y),
                    uv: vec2(last.texture_offset, 0.05),
                    color: last_top,
                };
                let top_right = TexVertex {
                    at: vec2(next.position.x, next.position.y - next.height + next_sin_y),
                    uv: vec2(next.texture_offset, 0.05),
                    color: next_top,
                };
                let bottom_right = TexVertex {
                    at: vec2(next.position.x, next.position.y + next_sin_y),
                    uv: vec2(next.texture_offset, 1.0),
                    color: next_bottom,
                };
                triangles.push((bottom_left, top_left, top_right));
                triangles.push((bottom_left, top_right, bottom_right));
                last = next;
            }
        }
        for (a, b, c) in triangles {
            fill_textured_triangle(&mut buffer, image, clip, a, b, c);
        }
        let mut buffer = blur_vertical(&buffer);
        for particle in &self.particles {
            let at = vec2(
                wrap_mod(particle.position.x - camera.x * 0.2, 320.0),
                wrap_mod(particle.position.y - camera.y * 0.2, 180.0),
            );
            let x = at.x as i32;
            let y = at.y as i32;
            if (0..WIDTH as i32).contains(&x) && (0..HEIGHT as i32).contains(&y) {
                blend(&mut buffer[y as usize * WIDTH + x as usize], particle.color);
            }
        }
        for (destination, source) in frame.pixels.iter_mut().zip(&buffer) {
            blend(destination, *source);
        }
    }
}

// FinalBossStarfield

#[derive(Clone)]
struct BossParticle {
    position: Vec2,
    direction: Vec2,
    speed: f32,
    color: Color,
    direction_approach: f32,
}

#[derive(Clone)]
struct BossStarField {
    particles: Vec<BossParticle>,
    colors: [Color; 4],
    alpha: f32,
}

impl BossStarField {
    fn new(random: &mut Random) -> BossStarField {
        let mut field = BossStarField {
            particles: Vec::with_capacity(200),
            colors: [hex("030c1b"), hex("0b031b"), hex("1b0319"), hex("0f0301")],
            alpha: 1.0,
        };
        field.init(random);
        field
    }

    fn init(&mut self, random: &mut Random) {
        let colors = self.colors;
        self.particles.clear();
        for _ in 0..200 {
            let speed = random.range_f32(500.0, 1200.0);
            let direction = vec2(-1.0, 0.0);
            let direction_approach = random.range_f32(0.25, 4.0);
            let position = vec2(random.below(384) as f32, random.below(244) as f32);
            let color = colors[random.below(4)];
            self.particles.push(BossParticle {
                position,
                direction,
                speed,
                color,
                direction_approach,
            });
        }
        self.alpha = 1.0;
    }

    fn reset(&mut self, random: &mut Random) {
        self.init(random);
    }

    fn update(&mut self, visible: bool, delta: f32, room_tall: bool, alpha: f32) {
        self.alpha = alpha;
        if visible && self.alpha > 0.0 {
            let target = if room_tall {
                vec2(0.0, -1.0)
            } else {
                vec2(-1.0, 0.0)
            };
            let target_angle = calc::angle(target);
            for particle in &mut self.particles {
                particle.position += (particle.direction * particle.speed) * delta;
                let mut angle = calc::angle(particle.direction);
                angle =
                    calc::angle_approach(angle, target_angle, particle.direction_approach * delta);
                particle.direction = calc::angle_to_vector(angle, 1.0);
            }
        }
    }

    fn draw(&self, frame: &mut Frame, camera: Point) {
        let background = scaled(BLACK, self.alpha);
        for pixel in &mut frame.pixels {
            blend(pixel, background);
        }
        let cam = vec2(camera.x, camera.y);
        for particle in &self.particles {
            let length = calc::clamped_map(particle.speed, 0.0, 1200.0, 1.0, 64.0);
            let width = calc::clamped_map(particle.speed, 0.0, 1200.0, 3.0, 0.6);
            let normal = particle.direction;
            let perp = vec2(-normal.y, normal.x);
            let mut pos = particle.position;
            pos.x = -32.0 + wrap_mod(pos.x - cam.x * 0.9, 384.0);
            pos.y = -32.0 + wrap_mod(pos.y - cam.y * 0.9, 244.0);
            let a = pos - normal * length * 0.5 - perp * width;
            let b = pos + normal * length * 1.0 - perp * width;
            let c = pos + normal * length * 0.5 + perp * width;
            let d = pos - normal * length * 1.0 + perp * width;
            let color = scaled(particle.color, self.alpha);
            fill_triangle(frame, a, b, c, color);
            fill_triangle(frame, a, c, d, color);
        }
    }
}

// Starfield

#[derive(Clone)]
struct FieldStar {
    texture: usize,
    position: Vec2,
    color: Color,
    node_index: usize,
    node_percent: f32,
    distance: f32,
    sine: f32,
}

#[derive(Clone)]
struct Starfield {
    textures: Vec<TextureRef>,
    y_nodes: Vec<f32>,
    stars: Vec<FieldStar>,
    color: Color,
    flow_speed: f32,
    scroll: Vec2,
}

fn target_of_star(y_nodes: &[f32], star: &FieldStar) -> Vec2 {
    let last = vec2(star.node_index as f32 * 32.0, y_nodes[star.node_index]);
    let next = vec2(
        (star.node_index + 1) as f32 * 32.0,
        y_nodes[star.node_index + 1],
    );
    let vector = last + (next - last) * star.node_percent;
    let normal = calc::safe_normalize(next - last);
    let perp = vec2(-normal.y, normal.x);
    vector + perp * star.distance * (f64::from(star.sine).sin() as f32)
}

impl Starfield {
    fn new(
        assets: &Assets<'_>,
        color: Color,
        flow_speed: f32,
        scroll: Vec2,
        random: &mut Random,
    ) -> Result<Starfield, String> {
        let textures = game_frames(assets, "particles/starfield/")?;
        let mut field = Starfield {
            textures,
            y_nodes: Vec::with_capacity(15),
            stars: Vec::with_capacity(128),
            color,
            flow_speed,
            scroll,
        };
        field.init(random);
        Ok(field)
    }

    fn init(&mut self, random: &mut Random) {
        self.y_nodes.clear();
        let mut y = random.next_f32() * 180.0;
        for _ in 0..15 {
            self.y_nodes.push(y);
            let sign = if random.below(2) == 0 { -1.0 } else { 1.0 };
            let step = 16.0 + random.next_f32() * 24.0;
            y += sign * step;
        }
        let last = self.y_nodes.len();
        for i in 0..4 {
            let index = last - 1 - i;
            let value =
                calc::lerp_clamp(self.y_nodes[index], self.y_nodes[0], 1.0 - i as f32 / 4.0);
            self.y_nodes[index] = value;
        }
        self.stars.clear();
        for _ in 0..128 {
            let p = random.next_f32();
            let node_index = random.below(self.y_nodes.len() - 1);
            let node_percent = random.next_f32();
            let distance = 4.0 + p * 20.0;
            let sine = random.next_f32() * TAU;
            let mut star = FieldStar {
                texture: 0,
                position: Vec2::ZERO,
                color: [0; 4],
                node_index,
                node_percent,
                distance,
                sine,
            };
            star.position = target_of_star(&self.y_nodes, &star);
            star.color = mixed(self.color, [0, 0, 0, 0], p * 0.5);
            let count = self.textures.len();
            star.texture = calc::clamp(
                ease::cube_in(1.0 - p) * count as f32,
                0.0,
                (count - 1) as f32,
            ) as usize;
            self.stars.push(star);
        }
    }

    fn reset(&mut self, random: &mut Random) {
        self.init(random);
    }

    fn update(&mut self, delta: f32) {
        let y_nodes = &self.y_nodes;
        let last = y_nodes.len() - 1;
        let flow_speed = self.flow_speed;
        for star in &mut self.stars {
            star.sine += delta * flow_speed;
            star.node_percent += delta * 0.25 * flow_speed;
            if star.node_percent >= 1.0 {
                star.node_percent -= 1.0;
                star.node_index += 1;
                if star.node_index >= last {
                    star.node_index = 0;
                    star.position.x -= 448.0;
                }
            }
            let target = target_of_star(y_nodes, star);
            let delta = target - star.position;
            star.position = vec2(
                star.position.x + delta.x / 50.0,
                star.position.y + delta.y / 50.0,
            );
        }
    }

    fn draw(
        &self,
        frame: &mut Frame,
        game_textures: &[Image],
        camera: Point,
        fade_multiplier: f32,
    ) {
        for star in &self.stars {
            let texture = &self.textures[star.texture];
            let at = vec2(
                -64.0 + wrap_mod(star.position.x - camera.x * self.scroll.x, 448.0),
                -16.0 + wrap_mod(star.position.y - camera.y * self.scroll.y, 212.0),
            );
            let origin = vec2(
                texture.sprite.width as f32 * 0.5,
                texture.sprite.height as f32 * 0.5,
            );
            let tint = scaled(star.color, fade_multiplier);
            draw_texture(
                frame,
                texture,
                game_textures,
                &[],
                at,
                origin,
                tint,
                vec2(1.0, 1.0),
                0.0,
            );
        }
    }
}

// Planets

#[derive(Clone)]
struct Planet {
    texture: TextureRef,
    position: Vec2,
}

#[derive(Clone)]
struct Planets {
    textures: Vec<TextureRef>,
    planets: Vec<Planet>,
    color: Color,
    scroll: Vec2,
}

impl Planets {
    fn new(
        assets: &Assets<'_>,
        count: i32,
        size: &str,
        color: Color,
        scroll: Vec2,
        random: &mut Random,
    ) -> Result<Planets, String> {
        let textures = game_frames(assets, &format!("bgs/10/{size}"))?;
        let mut planets = Planets {
            textures,
            planets: Vec::with_capacity(count.max(0) as usize),
            color,
            scroll,
        };
        planets.init(count, random);
        Ok(planets)
    }

    fn init(&mut self, count: i32, random: &mut Random) {
        self.planets.clear();
        for _ in 0..count {
            let index = random.below(self.textures.len());
            let texture = clone_texture(&self.textures[index]);
            let position = vec2(random.next_f32() * 640.0, random.next_f32() * 360.0);
            self.planets.push(Planet { texture, position });
        }
    }

    fn reset(&mut self, random: &mut Random) {
        let count = self.planets.len() as i32;
        self.init(count, random);
    }

    fn draw(
        &self,
        frame: &mut Frame,
        game_textures: &[Image],
        camera: Point,
        fade_multiplier: f32,
    ) {
        let color = scaled(self.color, fade_multiplier);
        for planet in &self.planets {
            let at = vec2(
                -32.0 + wrap_mod(planet.position.x - camera.x * self.scroll.x, 640.0),
                -32.0 + wrap_mod(planet.position.y - camera.y * self.scroll.y, 360.0),
            );
            let origin = vec2(
                planet.texture.sprite.width as f32 * 0.5,
                planet.texture.sprite.height as f32 * 0.5,
            );
            draw_texture(
                frame,
                &planet.texture,
                game_textures,
                &[],
                at,
                origin,
                color,
                vec2(1.0, 1.0),
                0.0,
            );
        }
    }
}

// RainFG

#[derive(Clone)]
struct RainParticle {
    position: Vec2,
    speed: Vec2,
    rotation: f32,
    scale: Vec2,
}

#[derive(Clone)]
struct Rain {
    particles: Vec<RainParticle>,
    alpha: f32,
    visible_fade: f32,
    linear_fade: f32,
    fade_x: Option<Fader>,
}

impl Rain {
    fn new(fade_x: Option<Fader>, random: &mut Random) -> Rain {
        let mut rain = Rain {
            particles: Vec::with_capacity(240),
            alpha: 1.0,
            visible_fade: 1.0,
            linear_fade: 1.0,
            fade_x,
        };
        rain.init(random);
        rain
    }

    fn init(&mut self, random: &mut Random) {
        self.particles.clear();
        for _ in 0..240 {
            let position = vec2(
                -32.0 + random.next_f32() * 384.0,
                -32.0 + random.next_f32() * 244.0,
            );
            let rotation = PI / 2.0 + random.range_f32(-0.05, 0.05);
            let speed_length = random.range_f32(200.0, 600.0);
            let speed = calc::angle_to_vector(rotation, speed_length);
            let length = speed.length();
            let scale = vec2(4.0 + (length - 200.0) / 400.0 * 12.0, 1.0);
            self.particles.push(RainParticle {
                position,
                speed,
                rotation,
                scale,
            });
        }
    }

    fn reset(&mut self, random: &mut Random) {
        self.init(random);
        self.alpha = 1.0;
        self.visible_fade = 1.0;
        self.linear_fade = 1.0;
    }

    fn update(&mut self, wanted: bool, delta: f32, camera: Point) {
        let step = delta * (if wanted { 10.0 } else { 0.25 });
        self.visible_fade = calc::approach(self.visible_fade, if wanted { 1.0 } else { 0.0 }, step);
        let linear = self
            .fade_x
            .as_ref()
            .map(|fade| fade.value(camera.x + 160.0));
        if let Some(value) = linear {
            self.linear_fade = value;
        }
        for particle in &mut self.particles {
            particle.position += particle.speed * delta;
        }
    }

    fn draw(&self, frame: &mut Frame, camera: Point) {
        if self.alpha <= 0.0 || self.visible_fade <= 0.0 || self.linear_fade <= 0.0 {
            return;
        }
        let mut color = scaled(hex("161933"), 0.5);
        color = scaled(color, self.alpha);
        color = scaled(color, self.linear_fade);
        color = scaled(color, self.visible_fade);
        for particle in &self.particles {
            let pos = vec2(
                wrap_mod(particle.position.x - camera.x - 32.0, 384.0),
                wrap_mod(particle.position.y - camera.y - 32.0, 244.0),
            );
            draw_rotated_pixel(frame, pos, particle.scale, particle.rotation, color);
        }
    }
}

// HeatWave

#[derive(Clone)]
struct Mist {
    texture: TextureRef,
    position: Vec2,
    speed: Vec2,
    color: Color,
}

impl Mist {
    fn new(texture: TextureRef) -> Mist {
        Mist {
            texture,
            position: Vec2::ZERO,
            speed: Vec2::ZERO,
            color: WHITE,
        }
    }

    fn reset(&mut self) {
        self.position = Vec2::ZERO;
        self.speed = Vec2::ZERO;
        self.color = WHITE;
    }

    fn update(&mut self, delta: f32) {
        self.position += self.speed * delta;
    }

    fn draw(&self, frame: &mut Frame, extra_textures: &[Image], camera: Point) {
        let Some(image) = image_of(&self.texture, &[], extra_textures) else {
            return;
        };
        if self.color[3] <= 1 {
            return;
        }
        let cam_x = camera.x.floor();
        let cam_y = camera.y.floor();
        let mut origin_x = (self.position.x - cam_x).floor();
        let mut origin_y = (self.position.y - cam_y).floor();
        let sprite = &self.texture.sprite;
        let width = sprite.width as f32;
        let height = sprite.height as f32;
        if width <= 0.0 || height <= 0.0 {
            return;
        }
        while origin_x < 0.0 {
            origin_x += width;
        }
        while origin_x > 0.0 {
            origin_x -= width;
        }
        while origin_y < 0.0 {
            origin_y += height;
        }
        while origin_y > 0.0 {
            origin_y -= height;
        }
        let mut x = origin_x;
        while x < WIDTH as f32 {
            let mut y = origin_y;
            while y < HEIGHT as f32 {
                draw_mist_tile(frame, image, sprite, x, y, self.color);
                y += height;
            }
            x += width;
        }
    }
}

fn draw_mist_tile(frame: &mut Frame, image: &Image, sprite: &Sprite, x: f32, y: f32, color: Color) {
    let clip = sprite.clip;
    if clip.width == 0 || clip.height == 0 {
        return;
    }
    let left = x as i32 + sprite.draw_offset.0;
    let top = y as i32 + sprite.draw_offset.1;
    let start_dx = (-left).max(0);
    let end_dx = (WIDTH as i32 - left).min(clip.width as i32);
    let start_dy = (-top).max(0);
    let end_dy = (HEIGHT as i32 - top).min(clip.height as i32);
    for dy in start_dy..end_dy {
        let screen_y = top + dy;
        let source_y = clip.y as i32 + dy;
        for dx in start_dx..end_dx {
            let screen_x = left + dx;
            let source_x = clip.x as i32 + dx;
            let index = (source_y as usize * image.width as usize + source_x as usize) * 4;
            let texel = [
                image.rgba[index],
                image.rgba[index + 1],
                image.rgba[index + 2],
                image.rgba[index + 3],
            ];
            let mut tinted = [0u8; 4];
            for channel in 0..4 {
                tinted[channel] =
                    ((u16::from(texel[channel]) * u16::from(color[channel]) + 127) / 255) as u8;
            }
            frame.blend(screen_x, screen_y, tinted);
        }
    }
}

#[derive(Clone)]
struct HeatWave {
    hot_colors: [Color; 2],
    cold_colors: [Color; 2],
    current_colors: [Color; 2],
    color_lerp: f32,
    flecks: Vec<Fleck>,
    fade: f32,
    heat: f32,
    mist1: Mist,
    mist2: Mist,
    was_show: bool,
}

impl HeatWave {
    fn new(mist: TextureRef, random: &mut Random) -> HeatWave {
        let mist2_texture = clone_texture(&mist);
        let mut wave = HeatWave {
            hot_colors: [[255, 0, 0, 255], [255, 165, 0, 255]],
            cold_colors: [[135, 206, 250, 255], [0, 128, 128, 255]],
            current_colors: [[0, 0, 0, 0]; 2],
            color_lerp: 1.0,
            flecks: vec![Fleck::default(); 50],
            fade: 0.0,
            heat: 0.0,
            mist1: Mist::new(mist),
            mist2: Mist::new(mist2_texture),
            was_show: false,
        };
        wave.init(random);
        wave
    }

    fn init(&mut self, random: &mut Random) {
        for fleck in &mut self.flecks {
            let percent = random.next_f32();
            reset_fleck(fleck, percent, FleckStyle::Heat, random);
        }
        self.color_lerp = 1.0;
        self.current_colors = [[0, 0, 0, 0]; 2];
        self.fade = 0.0;
        self.heat = 0.0;
        self.mist1.reset();
        self.mist2.reset();
        self.was_show = false;
    }

    fn reset(&mut self, random: &mut Random) {
        self.init(random);
    }

    fn update(&mut self, core_mode: CoreMode, wanted: bool, delta: f32) {
        let show = wanted && core_mode != CoreMode::None;
        let hot = core_mode == CoreMode::Hot;
        if show {
            if !self.was_show {
                self.color_lerp = if hot { 1.0 } else { 0.0 };
            }
            self.color_lerp =
                calc::approach(self.color_lerp, if hot { 1.0 } else { 0.0 }, delta * 100.0);
            for index in 0..2 {
                self.current_colors[index] = mixed(
                    self.cold_colors[index],
                    self.hot_colors[index],
                    self.color_lerp,
                );
            }
        }
        let mult = if core_mode == CoreMode::Cold {
            0.25
        } else {
            1.0
        };
        let drift = if hot { -10.0 } else { 0.0 };
        advance_flecks(&mut self.flecks, delta, mult, drift);
        self.fade = calc::approach(self.fade, if show { 1.0 } else { 0.0 }, delta);
        self.heat = calc::approach(
            self.heat,
            if show && hot { 1.0 } else { 0.0 },
            delta * 100.0,
        );
        self.mist1.color = scaled(
            scaled(mixed(hex("639bff"), hex("f1b22b"), self.heat), self.fade),
            0.7,
        );
        self.mist2.color = scaled(
            scaled(mixed(hex("5fcde4"), hex("f12b3a"), self.heat), self.fade),
            0.7,
        );
        self.mist1.speed = vec2(4.0, -20.0) * self.heat;
        self.mist2.speed = vec2(4.0, -40.0) * self.heat;
        self.mist1.update(delta);
        self.mist2.update(delta);
        self.was_show = show;
    }

    fn draw(&self, frame: &mut Frame, extra_textures: &[Image], camera: Point) {
        if self.fade <= 0.0 {
            return;
        }
        for fleck in &self.flecks {
            draw_fleck(
                frame,
                fleck,
                self.current_colors[fleck.color],
                self.fade,
                camera,
            );
        }
        self.mist1.draw(frame, extra_textures, camera);
        self.mist2.draw(frame, extra_textures, camera);
    }
}

#[cfg(test)]
impl Effect {
    pub(super) fn name(&self) -> &'static str {
        match &self.kind {
            EffectKind::Stars(_) => "stars",
            EffectKind::DreamStars(_) => "dreamstars",
            EffectKind::Sparkles(sparkles) => {
                if sparkles.color == [255, 0, 0, 255] {
                    "mirrorfg"
                } else {
                    "reflectionfg"
                }
            }
            EffectKind::CoreStars(_) => "corestarsfg",
            EffectKind::Petals(_) => "petals",
            EffectKind::Godrays(_) => "godrays",
            EffectKind::NorthernLights(_) => "northernlights",
            EffectKind::BossStarField(_) => "bossstarfield",
            EffectKind::Starfield(_) => "starfield",
            EffectKind::Planets(_) => "planets",
            EffectKind::Rain(_) => "rain",
            EffectKind::HeatWave(_) => "heatwave",
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::Path;

    use super::super::{Assets, Backdrops};
    use super::*;
    use crate::atlas::{Atlas, AtlasFormat};
    use crate::maps;
    use crate::runtime::{Content, DELTA};
    use crate::save::{CoreMode, Session};
    use crate::weather::Weather;

    fn content() -> Content {
        let game = std::env::var_os("CELESTE_GAME").expect("CELESTE_GAME is not set");
        Content::open(Path::new(&game)).unwrap()
    }

    fn attrs(pairs: Vec<(&str, maps::Value)>) -> maps::Attributes {
        maps::Attributes(
            pairs
                .into_iter()
                .map(|(key, value)| (key.to_owned(), value))
                .collect(),
        )
    }

    fn load_game(content: &Content) -> (Atlas, Vec<Image>) {
        let game = Atlas::load(
            &content.atlases().join("Gameplay.meta"),
            AtlasFormat::Packed,
        )
        .unwrap();
        let textures = game.load_textures().unwrap();
        (game, textures)
    }

    fn assets_for<'a>(content: &Content, game: &'a Atlas) -> Assets<'a> {
        let gui = Atlas::load(&content.atlases().join("Gui.meta"), AtlasFormat::Packed).unwrap();
        let misc = Atlas::load(&content.atlases().join("Misc.meta"), AtlasFormat::Loose).unwrap();
        Assets {
            game,
            gui,
            misc,
            extra_textures: Vec::new(),
            extra_sources: HashMap::new(),
        }
    }

    fn sample(random: &mut Random) -> impl FnMut() -> f64 + '_ {
        || f64::from(random.next()) / f64::from(i32::MAX)
    }

    fn weather_for(map: &maps::Map, game: &Atlas) -> Weather {
        let mut random = Random::new(1);
        Weather::new(map, game, &mut sample(&mut random)).unwrap()
    }

    fn backdrop_for(
        content: &Content,
        game: &Atlas,
        textures: &[Image],
        map_name: &str,
    ) -> (Backdrops, Weather) {
        let map = maps::load(&content.map(map_name)).unwrap();
        let backdrops = Backdrops::new(&map, game, textures, &content.atlases()).unwrap();
        let weather = weather_for(&map, game);
        (backdrops, weather)
    }

    fn clear_frame(color: Color) -> Frame {
        let mut frame = Frame::default();
        frame.clear(color);
        frame
    }

    fn non_black(frame: &Frame) -> usize {
        frame.pixels.iter().filter(|pixel| **pixel != BLACK).count()
    }

    fn session_in(room: &str) -> Session {
        let mut session = Session::default();
        session.level = room.to_owned();
        session
    }

    fn tick(
        effect: &mut Effect,
        session: &Session,
        camera: Point,
        player: Option<Vec2>,
        starfield: f32,
        northern_lights: f32,
        northern_lights_offset: f32,
        random: &mut Random,
    ) {
        effect.reset_expired_flecks(random);
        effect.update(
            session,
            session.core_mode,
            true,
            true,
            camera,
            DELTA,
            false,
            player,
            starfield,
            northern_lights,
            northern_lights_offset,
            random,
        );
    }

    fn draw_effect(
        effect: &Effect,
        assets: &Assets<'_>,
        textures: &[Image],
        frame: &mut Frame,
        camera: Point,
        fade: f32,
        visible: bool,
    ) {
        effect.draw(
            frame,
            textures,
            &assets.extra_textures,
            camera,
            fade,
            visible,
        );
    }

    fn tick_backdrops(
        backdrops: &mut Backdrops,
        session: &mut Session,
        camera: Point,
        starfield: f32,
        northern_lights: f32,
        ticks: usize,
    ) {
        let mut random = Random::new(1);
        for _ in 0..ticks {
            backdrops.reset_expired_flecks(&mut random);
            backdrops.set_context(
                vec2(10_000.0, 10_000.0),
                starfield,
                northern_lights,
                session.core_mode,
            );
            backdrops.update(session, false, camera, Vec2::ZERO, 0.0, DELTA);
        }
    }

    fn draw_backdrops(
        backdrops: &Backdrops,
        foreground: bool,
        frame: &mut Frame,
        textures: &[Image],
        weather: &Weather,
        camera: Point,
    ) {
        backdrops.draw(foreground, frame, textures, weather, camera, 1.0);
    }

    #[test]
    fn hidden_core_stars_take_the_next_lifetime_from_the_level() {
        let mut stars = CoreStars::new(&mut Random::new(31));
        stars.flecks.truncate(2);
        stars.flecks[0].percent = 1.0;
        stars.flecks[1].percent = 0.99;
        let mut effect = Effect {
            kind: EffectKind::CoreStars(stars),
        };
        let mut level = Random::new(1);
        let mut expected = level.clone();
        effect.reset_expired_flecks(&mut level);
        effect.reset_expired_flecks(&mut level);
        let EffectKind::CoreStars(stars) = effect.kind else {
            unreachable!()
        };
        for _ in 0..4 {
            expected.next();
        }
        assert_eq!(stars.flecks[0].duration, expected.range_f32(1.0, 4.0));
        assert_eq!(stars.flecks[0].percent, 0.0);
        assert_eq!(stars.flecks[1].percent, 0.99);
        expected.next();
        expected.next();
        assert_eq!(level.next(), expected.next());
    }

    #[test]
    fn fleck_fades_wraps_and_colors_follow_the_original_formulas() {
        assert_eq!(fleck_alpha(0.0), 0.0);
        assert!((fleck_alpha(0.15) - 0.5).abs() < 1.0e-5);
        assert_eq!(fleck_alpha(0.3), 1.0);
        assert_eq!(fleck_alpha(0.7), 1.0);
        assert!((fleck_alpha(0.85) - 0.5).abs() < 1.0e-5);
        assert_eq!(fleck_alpha(1.0), 0.0);
        assert_eq!(wrap_mod(-1.0, 320.0), 319.0);
        assert_eq!(wrap_mod(321.0, 320.0), 1.0);
        assert_eq!(scaled([255, 128, 0, 255], 0.5), [127, 64, 0, 127]);
        assert_eq!(
            mixed([0, 0, 0, 0], [255, 255, 255, 255], 0.5),
            [127, 127, 127, 127]
        );
        let color = attribute_color(&attrs(vec![(
            "color",
            maps::Value::Text("ff0000".to_owned()),
        )]));
        assert_eq!(color, [255, 0, 0, 255]);
        let tint = attribute_tint(&attrs(vec![
            ("color", maps::Value::Text("ff0000".to_owned())),
            ("alpha", maps::Value::Float(0.5)),
        ]));
        assert_eq!(tint, [127, 0, 0, 127]);
    }

    #[test]
    fn triangle_and_rotated_pixel_helpers_blend_pixels() {
        let mut frame = clear_frame(BLACK);
        fill_triangle(
            &mut frame,
            vec2(2.0, 2.0),
            vec2(10.0, 2.0),
            vec2(2.0, 10.0),
            [255, 0, 0, 255],
        );
        assert_eq!(frame.pixels[3 * WIDTH + 3], [255, 0, 0, 255]);
        assert_eq!(frame.pixels[0], BLACK);

        frame = clear_frame(BLACK);
        draw_rotated_pixel(
            &mut frame,
            vec2(10.0, 10.0),
            vec2(6.0, 2.0),
            PI / 2.0,
            [0, 255, 0, 255],
        );
        assert_eq!(frame.pixels[10 * WIDTH + 10], [0, 255, 0, 255]);
        assert_eq!(frame.pixels[10 * WIDTH + 13], BLACK);
    }

    #[test]
    #[ignore = "needs a Celeste install"]
    fn every_authored_backdrop_style_resolves_to_a_real_effect() {
        let content = content();
        let (game, textures) = load_game(&content);
        let mut paths: Vec<_> = std::fs::read_dir(content.root().join("Maps"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "bin"))
            .collect();
        paths.sort();
        assert_eq!(paths.len(), 27);
        let mut totals: HashMap<&'static str, usize> = HashMap::new();
        let mut effect_rows = 0usize;
        for path in &paths {
            let map = maps::load(path).unwrap();
            let backdrops = Backdrops::new(&map, &game, &textures, &content.atlases())
                .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
            let kinds = backdrops.kinds();
            assert_eq!(kinds.len(), map.backgrounds.len() + map.foregrounds.len());
            for (foreground, kind) in &kinds {
                assert!(
                    matches!(
                        *kind,
                        "parallax"
                            | "snowfg"
                            | "snowbg"
                            | "blackhole"
                            | "weather"
                            | "stars"
                            | "dreamstars"
                            | "mirrorfg"
                            | "reflectionfg"
                            | "godrays"
                            | "northernlights"
                            | "bossstarfield"
                            | "petals"
                            | "heatwave"
                            | "corestarsfg"
                            | "starfield"
                            | "planets"
                            | "rain"
                    ),
                    "unexpected kind {kind} in {} (foreground={foreground})",
                    path.display()
                );
                *totals.entry(*kind).or_default() += 1;
                if !matches!(
                    *kind,
                    "parallax" | "snowfg" | "snowbg" | "blackhole" | "weather"
                ) {
                    effect_rows += 1;
                }
            }
            let file = path.file_stem().unwrap().to_str().unwrap();
            let background = |index: usize| kinds[index].1;
            let foreground = |index: usize| kinds[map.backgrounds.len() + index].1;
            match file {
                "2-OldSite" => assert_eq!(background(0), "stars"),
                "4-GoldenRidge" => {
                    assert_eq!(background(12), "weather");
                    assert_eq!(foreground(0), "weather");
                }
                "5-MirrorTemple" => assert_eq!(foreground(4), "mirrorfg"),
                "6-Reflection" => {
                    assert_eq!(background(5), "northernlights");
                    assert_eq!(background(6), "stars");
                    assert_eq!(background(12), "bossstarfield");
                    assert_eq!(foreground(0), "reflectionfg");
                    assert_eq!(foreground(1), "petals");
                    assert_eq!(foreground(2), "godrays");
                }
                "7-Summit" => {
                    assert_eq!(background(14), "snowbg");
                    assert_eq!(background(40), "snowbg");
                    assert_eq!(foreground(0), "snowfg");
                    assert_eq!(foreground(1), "weather");
                }
                "8-Epilogue" => {
                    assert_eq!(background(4), "snowbg");
                    assert_eq!(foreground(1), "snowfg");
                }
                "9-Core" => {
                    assert_eq!(foreground(5), "heatwave");
                    assert_eq!(foreground(6), "corestarsfg");
                }
                "9X-Core" => {
                    assert_eq!(foreground(2), "heatwave");
                    assert_eq!(foreground(3), "corestarsfg");
                }
                "LostLevels" => {
                    assert_eq!(background(11), "planets");
                    assert_eq!(background(14), "starfield");
                    assert_eq!(background(15), "planets");
                    assert_eq!(background(16), "starfield");
                    assert_eq!(background(17), "planets");
                    assert_eq!(background(20), "planets");
                    assert_eq!(background(23), "starfield");
                    assert_eq!(background(24), "starfield");
                    assert_eq!(background(25), "planets");
                    assert_eq!(background(26), "starfield");
                    assert_eq!(background(27), "starfield");
                    assert_eq!(background(28), "planets");
                    assert_eq!(background(30), "blackhole");
                    assert_eq!(foreground(3), "rain");
                    assert_eq!(foreground(19), "weather");
                }
                _ => {}
            }
        }
        let expected = [
            ("parallax", 370usize),
            ("snowbg", 12),
            ("snowfg", 13),
            ("blackhole", 1),
            ("weather", 8),
            ("stars", 4),
            ("mirrorfg", 2),
            ("reflectionfg", 3),
            ("godrays", 3),
            ("northernlights", 1),
            ("bossstarfield", 2),
            ("petals", 2),
            ("heatwave", 3),
            ("corestarsfg", 3),
            ("starfield", 6),
            ("planets", 6),
            ("rain", 1),
        ];
        for (kind, count) in expected {
            assert_eq!(
                totals.get(kind).copied().unwrap_or(0),
                count,
                "authored count for {kind}"
            );
        }
        assert_eq!(effect_rows, 36);
        assert_eq!(totals.values().sum::<usize>(), 440);

        let bogus = maps::Map {
            package: "test".to_owned(),
            rooms: Vec::new(),
            fillers: Vec::new(),
            foregrounds: Vec::new(),
            backgrounds: vec![maps::Backdrop {
                name: "notastyle".to_owned(),
                attributes: attrs(Vec::new()),
                tags: Vec::new(),
            }],
            background_color: None,
        };
        let error = Backdrops::new(&bogus, &game, &textures, &content.atlases())
            .err()
            .expect("an unknown style must fail");
        assert!(error.contains("does not exist"), "{error}");
    }

    #[test]
    #[ignore = "needs a Celeste install"]
    fn flecks_petals_and_core_stars_draw_the_original_colors() {
        let content = content();
        let (game, textures) = load_game(&content);
        let empty = attrs(Vec::new());
        let session = Session::default();
        let camera = Point { x: 0.0, y: 0.0 };
        let mut assets = assets_for(&content, &game);
        let mut random = Random::new(1);

        let mut mirror = Effect::new("mirrorfg", &empty, &mut assets, &mut random).unwrap();
        let mut frame = clear_frame(BLACK);
        draw_effect(&mirror, &assets, &textures, &mut frame, camera, 1.0, true);
        assert_eq!(non_black(&frame), 0, "mirrorfg drew before its fade began");
        for _ in 0..180 {
            tick(
                &mut mirror,
                &session,
                camera,
                None,
                1.0,
                1.0,
                0.0,
                &mut random,
            );
        }
        frame = clear_frame(BLACK);
        draw_effect(&mirror, &assets, &textures, &mut frame, camera, 1.0, true);
        assert!(non_black(&frame) > 0, "mirrorfg drew nothing");
        assert!(
            frame
                .pixels
                .iter()
                .filter(|pixel| **pixel != BLACK)
                .all(|pixel| pixel[0] > 0 && pixel[1] == 0 && pixel[2] == 0),
            "mirrorfg is not pure red"
        );
        let mut hidden = clear_frame(BLACK);
        draw_effect(&mirror, &assets, &textures, &mut hidden, camera, 1.0, false);
        assert_eq!(non_black(&hidden), 0, "a hidden mirrorfg layer drew");

        let mut reflection = Effect::new("reflectionfg", &empty, &mut assets, &mut random).unwrap();
        for _ in 0..180 {
            tick(
                &mut reflection,
                &session,
                camera,
                None,
                1.0,
                1.0,
                0.0,
                &mut random,
            );
        }
        frame = clear_frame(BLACK);
        draw_effect(
            &reflection,
            &assets,
            &textures,
            &mut frame,
            camera,
            1.0,
            true,
        );
        assert!(non_black(&frame) > 0, "reflectionfg drew nothing");
        assert!(
            frame
                .pixels
                .iter()
                .filter(|pixel| **pixel != BLACK)
                .all(|pixel| pixel[0] >= pixel[2] && pixel[2] >= pixel[1] && pixel[0] > 0),
            "reflectionfg is not the authored pink"
        );
        assert!(
            frame
                .pixels
                .iter()
                .any(|pixel| *pixel != BLACK && pixel[1] > 0 && pixel[2] > pixel[1])
        );

        let mut core = Effect::new("corestarsfg", &empty, &mut assets, &mut random).unwrap();
        for _ in 0..180 {
            tick(
                &mut core,
                &session,
                camera,
                None,
                1.0,
                1.0,
                0.0,
                &mut random,
            );
        }
        frame = clear_frame(BLACK);
        draw_effect(&core, &assets, &textures, &mut frame, camera, 1.0, true);
        assert!(non_black(&frame) > 0, "corestarsfg drew nothing");
        assert!(
            frame
                .pixels
                .iter()
                .filter(|pixel| **pixel != BLACK)
                .all(|pixel| pixel[2] >= pixel[0] && pixel[0] >= pixel[1] && pixel[2] > 0),
            "corestarsfg is not white or lilac"
        );
        assert!(
            frame
                .pixels
                .iter()
                .any(|pixel| *pixel != BLACK && pixel[2] > pixel[1])
        );

        let mut petals = Effect::new("petals", &empty, &mut assets, &mut random).unwrap();
        frame = clear_frame(BLACK);
        draw_effect(&petals, &assets, &textures, &mut frame, camera, 1.0, true);
        assert_eq!(non_black(&frame), 0, "petals drew before its fade began");
        for _ in 0..180 {
            tick(
                &mut petals,
                &session,
                camera,
                None,
                1.0,
                1.0,
                0.0,
                &mut random,
            );
        }
        frame = clear_frame(BLACK);
        draw_effect(&petals, &assets, &textures, &mut frame, camera, 1.0, true);
        assert!(non_black(&frame) > 0, "petals drew nothing");
        assert!(
            frame
                .pixels
                .iter()
                .filter(|pixel| **pixel != BLACK)
                .all(|pixel| pixel[0] >= pixel[2] && pixel[2] >= pixel[1] && pixel[0] > 0),
            "petals are not the authored pink"
        );
        assert!(
            frame
                .pixels
                .iter()
                .any(|pixel| *pixel != BLACK && pixel[2] > pixel[1] && pixel[1] > 0)
        );
    }

    #[test]
    #[ignore = "needs a Celeste install"]
    fn stars_starfield_planets_and_rain_use_real_art_and_controls() {
        let content = content();
        let (game, textures) = load_game(&content);
        let empty = attrs(Vec::new());
        let session = Session::default();
        let camera = Point { x: 0.0, y: 0.0 };
        let mut assets = assets_for(&content, &game);
        let mut random = Random::new(1);

        let mut stars = Effect::new("stars", &empty, &mut assets, &mut random).unwrap();
        tick(
            &mut stars,
            &session,
            camera,
            None,
            1.0,
            1.0,
            0.0,
            &mut random,
        );
        let mut frame = clear_frame([1, 2, 3, 255]);
        draw_effect(&stars, &assets, &textures, &mut frame, camera, 1.0, true);
        let black_pixels = frame.pixels.iter().filter(|pixel| **pixel == BLACK).count();
        assert!(black_pixels > 40_000, "stars did not paint the black sky");
        let bright = non_black(&frame);
        assert!(bright > 0, "stars drew nothing");
        assert!(frame.pixels.iter().all(|pixel| pixel[3] == 255));

        let mut dream_session = Session::default();
        dream_session.dreaming = true;
        let mut dream_assets = assets_for(&content, &game);
        let mut dream_random = Random::new(1);
        let mut dream_stars =
            Effect::new("stars", &empty, &mut dream_assets, &mut dream_random).unwrap();
        let dream_camera = Point { x: 0.0, y: 20.0 };
        for _ in 0..30 {
            tick(
                &mut dream_stars,
                &dream_session,
                dream_camera,
                None,
                1.0,
                1.0,
                0.0,
                &mut dream_random,
            );
        }
        let mut dream_frame = clear_frame(BLACK);
        draw_effect(
            &dream_stars,
            &dream_assets,
            &textures,
            &mut dream_frame,
            dream_camera,
            1.0,
            true,
        );
        let dream_bright = non_black(&dream_frame);
        assert!(
            dream_bright > bright,
            "dreaming stars and trails did not add pixels: {dream_bright} <= {bright}"
        );
        assert!(
            dream_frame
                .pixels
                .iter()
                .filter(|pixel| **pixel != BLACK)
                .all(|pixel| pixel[0] == 0 && (pixel[1] > 0 || pixel[2] > 0)),
            "dreaming stars are not teal"
        );

        let starfield_attrs = attrs(vec![
            ("color", maps::Value::Text("ab6ffa".to_owned())),
            ("scrollx", maps::Value::Float(0.3)),
            ("scrolly", maps::Value::Float(0.3)),
            ("speed", maps::Value::Float(1.0)),
        ]);
        let mut sf_assets = assets_for(&content, &game);
        let mut sf_random = Random::new(1);
        let mut starfield = Effect::new(
            "starfield",
            &starfield_attrs,
            &mut sf_assets,
            &mut sf_random,
        )
        .unwrap();
        tick(
            &mut starfield,
            &session,
            camera,
            None,
            1.0,
            1.0,
            0.0,
            &mut sf_random,
        );
        let mut sf_frame = clear_frame(BLACK);
        draw_effect(
            &starfield,
            &sf_assets,
            &textures,
            &mut sf_frame,
            camera,
            1.0,
            true,
        );
        assert!(non_black(&sf_frame) > 0, "starfield drew nothing");
        assert!(
            sf_frame
                .pixels
                .iter()
                .filter(|pixel| **pixel != BLACK)
                .all(|pixel| pixel[2] >= pixel[0] && pixel[0] >= pixel[1] && pixel[2] > 0),
            "starfield is not the authored purple"
        );
        let mut faded = clear_frame(BLACK);
        draw_effect(
            &starfield, &sf_assets, &textures, &mut faded, camera, 0.0, true,
        );
        assert_eq!(
            non_black(&faded),
            0,
            "starfield ignored FadeAlphaMultiplier zero"
        );
        let mut shifted = clear_frame(BLACK);
        draw_effect(
            &starfield,
            &sf_assets,
            &textures,
            &mut shifted,
            Point { x: 80.0, y: 40.0 },
            1.0,
            true,
        );
        assert_ne!(
            sf_frame.pixels, shifted.pixels,
            "camera scroll did not move starfield"
        );

        let planet_attrs = attrs(vec![
            ("count", maps::Value::Float(3.0)),
            ("size", maps::Value::Text("big".to_owned())),
            ("color", maps::Value::Text("ffffff".to_owned())),
            ("scrollx", maps::Value::Float(0.5)),
            ("scrolly", maps::Value::Float(0.5)),
        ]);
        let mut planet_assets = assets_for(&content, &game);
        let mut planet_random = Random::new(1);
        let planets = Effect::new(
            "planets",
            &planet_attrs,
            &mut planet_assets,
            &mut planet_random,
        )
        .unwrap();
        let mut planet_frame = clear_frame(BLACK);
        draw_effect(
            &planets,
            &planet_assets,
            &textures,
            &mut planet_frame,
            camera,
            1.0,
            true,
        );
        assert!(non_black(&planet_frame) > 0, "planets drew nothing");
        let mut planet_faded = clear_frame(BLACK);
        draw_effect(
            &planets,
            &planet_assets,
            &textures,
            &mut planet_faded,
            camera,
            0.0,
            true,
        );
        assert_eq!(
            non_black(&planet_faded),
            0,
            "planets ignored FadeAlphaMultiplier zero"
        );
        let mut planet_shifted = clear_frame(BLACK);
        draw_effect(
            &planets,
            &planet_assets,
            &textures,
            &mut planet_shifted,
            Point { x: 120.0, y: 60.0 },
            1.0,
            true,
        );
        assert_ne!(
            planet_frame.pixels, planet_shifted.pixels,
            "camera scroll did not move planets"
        );
        let small_attrs = attrs(vec![
            ("count", maps::Value::Float(2.0)),
            ("color", maps::Value::Text("ffffff".to_owned())),
        ]);
        let mut small_random = Random::new(1);
        let small = Effect::new(
            "planets",
            &small_attrs,
            &mut planet_assets,
            &mut small_random,
        )
        .unwrap();
        let mut small_frame = clear_frame(BLACK);
        draw_effect(
            &small,
            &planet_assets,
            &textures,
            &mut small_frame,
            camera,
            1.0,
            true,
        );
        assert!(non_black(&small_frame) > 0, "small planets drew nothing");
        let huge_attrs = attrs(vec![("size", maps::Value::Text("huge".to_owned()))]);
        assert!(
            Effect::new(
                "planets",
                &huge_attrs,
                &mut planet_assets,
                &mut planet_random
            )
            .is_err(),
            "an unknown planet size was accepted"
        );

        let rain_attrs = attrs(vec![("fadex", maps::Value::Text("0-320,0-1".to_owned()))]);
        let mut rain_assets = assets_for(&content, &game);
        let mut rain_random = Random::new(1);
        let mut rain =
            Effect::new("rain", &rain_attrs, &mut rain_assets, &mut rain_random).unwrap();
        tick(
            &mut rain,
            &session,
            camera,
            None,
            1.0,
            1.0,
            0.0,
            &mut rain_random,
        );
        let mut rain_frame = clear_frame(BLACK);
        draw_effect(
            &rain,
            &rain_assets,
            &textures,
            &mut rain_frame,
            camera,
            1.0,
            true,
        );
        assert!(non_black(&rain_frame) > 0, "rain drew nothing");
        assert!(
            rain_frame
                .pixels
                .iter()
                .filter(|pixel| **pixel != BLACK)
                .all(|pixel| pixel[2] >= pixel[1] && pixel[1] >= pixel[0] && pixel[2] > 0),
            "rain is not the authored dark blue"
        );
        let cutoff_camera = Point { x: -160.0, y: 0.0 };
        tick(
            &mut rain,
            &session,
            cutoff_camera,
            None,
            1.0,
            1.0,
            0.0,
            &mut rain_random,
        );
        let mut cutoff = clear_frame(BLACK);
        draw_effect(
            &rain,
            &rain_assets,
            &textures,
            &mut cutoff,
            cutoff_camera,
            1.0,
            true,
        );
        assert_eq!(non_black(&cutoff), 0, "rain ignored FadeX zero");
    }

    #[test]
    #[ignore = "needs a Celeste install"]
    fn godrays_boss_starfield_and_northern_lights_follow_their_controls() {
        let content = content();
        let (game, textures) = load_game(&content);
        let empty = attrs(Vec::new());
        let session = Session::default();
        let camera = Point { x: 0.0, y: 0.0 };
        let mut assets = assets_for(&content, &game);
        let mut random = Random::new(1);
        let mut rays = Effect::new("godrays", &empty, &mut assets, &mut random).unwrap();
        for _ in 0..60 {
            tick(
                &mut rays,
                &session,
                camera,
                None,
                1.0,
                1.0,
                0.0,
                &mut random,
            );
        }
        let mut frame = clear_frame(BLACK);
        draw_effect(&rays, &assets, &textures, &mut frame, camera, 1.0, true);
        assert!(non_black(&frame) > 0, "godrays drew nothing");
        assert!(
            frame
                .pixels
                .iter()
                .filter(|pixel| **pixel != BLACK)
                .all(|pixel| pixel[0] >= pixel[2] && pixel[2] >= pixel[1] && pixel[0] > 0),
            "godrays are not the authored rose"
        );

        let mut plain_assets = assets_for(&content, &game);
        let mut plain_random = Random::new(7);
        let mut plain =
            Effect::new("godrays", &empty, &mut plain_assets, &mut plain_random).unwrap();
        for _ in 0..60 {
            tick(
                &mut plain,
                &session,
                camera,
                None,
                1.0,
                1.0,
                0.0,
                &mut plain_random,
            );
        }
        let near = match &plain.kind {
            EffectKind::Godrays(godrays) => {
                let mut best = 0usize;
                let mut best_ease = -1.0f32;
                for (index, ray) in godrays.rays.iter().enumerate() {
                    let phase = if ray.percent < 0.5 {
                        ray.percent
                    } else {
                        1.0 - ray.percent
                    };
                    let eased = ease::cube_in_out(calc::clamp(phase * 2.0, 0.0, 1.0));
                    if eased > best_ease {
                        best_ease = eased;
                        best = index;
                    }
                }
                let ray = &godrays.rays[best];
                let rx = -32.0 + wrap_mod(ray.x - camera.x * 0.9, 384.0);
                let ry = -32.0 + wrap_mod(ray.y - camera.y * 0.9, 244.0);
                vec2(rx as i32 as f32, ry as i32 as f32) + vec2(camera.x, camera.y)
            }
            _ => panic!("not godrays"),
        };
        let mut near_assets = assets_for(&content, &game);
        let mut near_random = Random::new(7);
        let mut near_rays =
            Effect::new("godrays", &empty, &mut near_assets, &mut near_random).unwrap();
        for update in 0..60 {
            let player = if update == 59 { Some(near) } else { None };
            tick(
                &mut near_rays,
                &session,
                camera,
                player,
                1.0,
                1.0,
                0.0,
                &mut near_random,
            );
        }
        let mut far_assets = assets_for(&content, &game);
        let mut far_random = Random::new(7);
        let mut far_rays =
            Effect::new("godrays", &empty, &mut far_assets, &mut far_random).unwrap();
        for update in 0..60 {
            let player = if update == 59 {
                Some(vec2(10_000.0, 10_000.0))
            } else {
                None
            };
            tick(
                &mut far_rays,
                &session,
                camera,
                player,
                1.0,
                1.0,
                0.0,
                &mut far_random,
            );
        }
        let mut plain_frame = clear_frame(BLACK);
        draw_effect(
            &plain,
            &plain_assets,
            &textures,
            &mut plain_frame,
            camera,
            1.0,
            true,
        );
        let mut near_frame = clear_frame(BLACK);
        draw_effect(
            &near_rays,
            &near_assets,
            &textures,
            &mut near_frame,
            camera,
            1.0,
            true,
        );
        let mut far_frame = clear_frame(BLACK);
        draw_effect(
            &far_rays,
            &far_assets,
            &textures,
            &mut far_frame,
            camera,
            1.0,
            true,
        );
        assert_ne!(
            plain_frame.pixels, near_frame.pixels,
            "a nearby player did not dim godrays"
        );
        assert_eq!(
            plain_frame.pixels, far_frame.pixels,
            "a distant player changed godrays"
        );

        let mut boss_assets = assets_for(&content, &game);
        let mut boss_random = Random::new(3);
        let mut boss =
            Effect::new("bossstarfield", &empty, &mut boss_assets, &mut boss_random).unwrap();
        tick(
            &mut boss,
            &session,
            camera,
            None,
            1.0,
            1.0,
            0.0,
            &mut boss_random,
        );
        let mut boss_frame = clear_frame([10, 20, 30, 255]);
        draw_effect(
            &boss,
            &boss_assets,
            &textures,
            &mut boss_frame,
            camera,
            1.0,
            true,
        );
        assert!(boss_frame.pixels.iter().any(|pixel| *pixel != BLACK));
        assert!(
            boss_frame
                .pixels
                .iter()
                .all(|pixel| pixel[0] <= 27 && pixel[1] <= 12 && pixel[2] <= 27),
            "boss starfield painted outside its palette"
        );
        tick(
            &mut boss,
            &session,
            camera,
            None,
            0.0,
            1.0,
            0.0,
            &mut boss_random,
        );
        let mut zero_frame = clear_frame([10, 20, 30, 255]);
        draw_effect(
            &boss,
            &boss_assets,
            &textures,
            &mut zero_frame,
            camera,
            1.0,
            true,
        );
        assert!(
            zero_frame
                .pixels
                .iter()
                .all(|pixel| *pixel == [10, 20, 30, 255]),
            "boss starfield drew with Alpha zero"
        );
        tick(
            &mut boss,
            &session,
            camera,
            None,
            0.5,
            1.0,
            0.0,
            &mut boss_random,
        );
        let mut half_frame = clear_frame([10, 20, 30, 255]);
        draw_effect(
            &boss,
            &boss_assets,
            &textures,
            &mut half_frame,
            camera,
            1.0,
            true,
        );
        assert_ne!(half_frame.pixels, zero_frame.pixels);

        let mut flat_assets = assets_for(&content, &game);
        let mut flat_random = Random::new(11);
        let mut flat =
            Effect::new("bossstarfield", &empty, &mut flat_assets, &mut flat_random).unwrap();
        let mut tall_assets = assets_for(&content, &game);
        let mut tall_random = Random::new(11);
        let mut tall =
            Effect::new("bossstarfield", &empty, &mut tall_assets, &mut tall_random).unwrap();
        for _ in 0..30 {
            flat.update(
                &session,
                session.core_mode,
                true,
                true,
                camera,
                DELTA,
                false,
                None,
                1.0,
                1.0,
                0.0,
                &mut flat_random,
            );
            tall.update(
                &session,
                session.core_mode,
                true,
                true,
                camera,
                DELTA,
                true,
                None,
                1.0,
                1.0,
                0.0,
                &mut tall_random,
            );
        }
        let mut flat_frame = clear_frame(BLACK);
        draw_effect(
            &flat,
            &flat_assets,
            &textures,
            &mut flat_frame,
            camera,
            1.0,
            true,
        );
        let mut tall_frame = clear_frame(BLACK);
        draw_effect(
            &tall,
            &tall_assets,
            &textures,
            &mut tall_frame,
            camera,
            1.0,
            true,
        );
        assert_ne!(
            flat_frame.pixels, tall_frame.pixels,
            "tall rooms did not turn the boss starfield upward"
        );

        let mut nl_assets = assets_for(&content, &game);
        let mut nl_random = Random::new(5);
        let lights =
            Effect::new("northernlights", &empty, &mut nl_assets, &mut nl_random).unwrap();
        let mut frame = clear_frame(BLACK);
        draw_effect(
            &lights, &nl_assets, &textures, &mut frame, camera, 1.0, true,
        );
        assert_eq!(
            frame.pixels.iter().filter(|pixel| pixel[3] == 255).count(),
            WIDTH * HEIGHT
        );
        assert!(frame.pixels[0][2] > frame.pixels[0][0]);
        let bottom = frame.pixels[(HEIGHT - 1) * WIDTH];
        assert!(bottom[2] > bottom[0]);
        assert!(
            frame.pixels.iter().any(|pixel| {
                *pixel == [45, 224, 121, 255]
                    || *pixel == [98, 244, 246, 255]
                    || *pixel == [69, 188, 46, 255]
                    || *pixel == [56, 86, 240, 255]
            }),
            "northernlights particles were not drawn at their authored colours"
        );
        let with_strands = {
            let mut strand_assets = assets_for(&content, &game);
            let mut strand_random = Random::new(5);
            let mut effect = Effect::new(
                "northernlights",
                &empty,
                &mut strand_assets,
                &mut strand_random,
            )
            .unwrap();
            for _ in 0..60 {
                tick(
                    &mut effect,
                    &session,
                    camera,
                    None,
                    1.0,
                    1.0,
                    0.0,
                    &mut strand_random,
                );
            }
            let mut frame = clear_frame(BLACK);
            draw_effect(
                &effect,
                &strand_assets,
                &textures,
                &mut frame,
                camera,
                1.0,
                true,
            );
            frame
        };
        let no_alpha = {
            let mut strand_assets = assets_for(&content, &game);
            let mut strand_random = Random::new(5);
            let mut effect = Effect::new(
                "northernlights",
                &empty,
                &mut strand_assets,
                &mut strand_random,
            )
            .unwrap();
            for _ in 0..60 {
                tick(
                    &mut effect,
                    &session,
                    camera,
                    None,
                    1.0,
                    0.0,
                    0.0,
                    &mut strand_random,
                );
            }
            let mut frame = clear_frame(BLACK);
            draw_effect(
                &effect,
                &strand_assets,
                &textures,
                &mut frame,
                camera,
                1.0,
                true,
            );
            frame
        };
        assert_ne!(
            with_strands.pixels, no_alpha.pixels,
            "NorthernLightsAlpha zero did not remove the strands"
        );
        let shifted = {
            let mut strand_assets = assets_for(&content, &game);
            let mut strand_random = Random::new(5);
            let mut effect = Effect::new(
                "northernlights",
                &empty,
                &mut strand_assets,
                &mut strand_random,
            )
            .unwrap();
            for _ in 0..60 {
                tick(
                    &mut effect,
                    &session,
                    camera,
                    None,
                    1.0,
                    1.0,
                    32.0,
                    &mut strand_random,
                );
            }
            let mut frame = clear_frame(BLACK);
            draw_effect(
                &effect,
                &strand_assets,
                &textures,
                &mut frame,
                camera,
                1.0,
                true,
            );
            frame
        };
        assert_ne!(
            with_strands.pixels, shifted.pixels,
            "OffsetY did not move the strands"
        );
    }

    #[test]
    #[ignore = "needs a Celeste install"]
    fn heatwave_switches_hot_and_cold_colors_and_draws_mist() {
        let content = content();
        let (game, textures) = load_game(&content);
        let empty = attrs(Vec::new());
        let camera = Point { x: 0.0, y: 0.0 };
        let mut assets = assets_for(&content, &game);
        let mut random = Random::new(1);
        let mut none = Effect::new("heatwave", &empty, &mut assets, &mut random).unwrap();
        let none_session = Session::default();
        for _ in 0..120 {
            tick(
                &mut none,
                &none_session,
                camera,
                None,
                1.0,
                1.0,
                0.0,
                &mut random,
            );
        }
        let mut frame = clear_frame(BLACK);
        draw_effect(&none, &assets, &textures, &mut frame, camera, 1.0, true);
        assert_eq!(non_black(&frame), 0, "heatwave drew with CoreMode::None");

        let mut hot_session = Session::default();
        hot_session.core_mode = CoreMode::Hot;
        let mut hot_assets = assets_for(&content, &game);
        let mut hot_random = Random::new(1);
        let mut hot = Effect::new("heatwave", &empty, &mut hot_assets, &mut hot_random).unwrap();
        for _ in 0..120 {
            tick(
                &mut hot,
                &hot_session,
                camera,
                None,
                1.0,
                1.0,
                0.0,
                &mut hot_random,
            );
        }
        frame = clear_frame(BLACK);
        draw_effect(&hot, &hot_assets, &textures, &mut frame, camera, 1.0, true);
        assert!(non_black(&frame) > 0, "hot heatwave drew nothing");
        assert!(
            frame
                .pixels
                .iter()
                .filter(|pixel| **pixel != BLACK)
                .all(|pixel| pixel[0] >= pixel[2] && pixel[0] > 0),
            "hot heatwave is not warm"
        );
        assert!(
            frame
                .pixels
                .iter()
                .any(|pixel| *pixel != BLACK && pixel[0] > pixel[2])
        );

        let mut cold_session = Session::default();
        cold_session.core_mode = CoreMode::Cold;
        let mut cold_assets = assets_for(&content, &game);
        let mut cold_random = Random::new(1);
        let mut cold = Effect::new("heatwave", &empty, &mut cold_assets, &mut cold_random).unwrap();
        for _ in 0..120 {
            tick(
                &mut cold,
                &cold_session,
                camera,
                None,
                1.0,
                1.0,
                0.0,
                &mut cold_random,
            );
        }
        frame = clear_frame(BLACK);
        draw_effect(
            &cold,
            &cold_assets,
            &textures,
            &mut frame,
            camera,
            1.0,
            true,
        );
        assert!(non_black(&frame) > 0, "cold heatwave drew nothing");
        assert!(
            frame
                .pixels
                .iter()
                .filter(|pixel| **pixel != BLACK)
                .all(|pixel| pixel[2] >= pixel[0]),
            "cold heatwave is not cool"
        );
        assert!(
            frame
                .pixels
                .iter()
                .any(|pixel| *pixel != BLACK && pixel[2] > pixel[0])
        );

        let mut hot_probe_assets = assets_for(&content, &game);
        let mut hot_probe_random = Random::new(1);
        let mut hot_probe = Effect::new(
            "heatwave",
            &empty,
            &mut hot_probe_assets,
            &mut hot_probe_random,
        )
        .unwrap();
        tick(
            &mut hot_probe,
            &hot_session,
            camera,
            None,
            1.0,
            1.0,
            0.0,
            &mut hot_probe_random,
        );
        let mut cold_probe_assets = assets_for(&content, &game);
        let mut cold_probe_random = Random::new(1);
        let mut cold_probe = Effect::new(
            "heatwave",
            &empty,
            &mut cold_probe_assets,
            &mut cold_probe_random,
        )
        .unwrap();
        tick(
            &mut cold_probe,
            &cold_session,
            camera,
            None,
            1.0,
            1.0,
            0.0,
            &mut cold_probe_random,
        );
        let hot_position = match &hot_probe.kind {
            EffectKind::HeatWave(wave) => wave.flecks[0].position,
            _ => panic!("not heatwave"),
        };
        let cold_position = match &cold_probe.kind {
            EffectKind::HeatWave(wave) => wave.flecks[0].position,
            _ => panic!("not heatwave"),
        };
        assert_ne!(
            hot_position, cold_position,
            "hot and cold core particles moved alike"
        );
    }

    #[test]
    #[ignore = "needs a Celeste install"]
    fn old_site_mirror_temple_reflection_and_core_draw_effect_layers() {
        let content = content();
        let (game, textures) = load_game(&content);
        let camera = Point { x: 0.0, y: 0.0 };

        let (mut backdrops, weather) = backdrop_for(&content, &game, &textures, "2-OldSite");
        assert_eq!(backdrops.kinds()[0], (false, "stars"));
        let mut session = session_in("a-01");
        tick_backdrops(&mut backdrops, &mut session, camera, 1.0, 1.0, 1);
        assert!(
            backdrops.layer_states()[0].3,
            "Old Site stars were hidden in a-01"
        );
        let mut frame = clear_frame(BLACK);
        draw_backdrops(&backdrops, false, &mut frame, &textures, &weather, camera);
        assert!(non_black(&frame) > 0, "Old Site background drew nothing");

        let (mut backdrops, weather) = backdrop_for(&content, &game, &textures, "5-MirrorTemple");
        let mut session = session_in("void");
        tick_backdrops(&mut backdrops, &mut session, camera, 1.0, 1.0, 120);
        let mirror_state = backdrops
            .layer_states()
            .into_iter()
            .find(|(foreground, kind, ..)| *foreground && *kind == "mirrorfg")
            .unwrap();
        assert!(mirror_state.3, "mirrorfg hidden in void");
        let mut frame = clear_frame(BLACK);
        draw_backdrops(&backdrops, true, &mut frame, &textures, &weather, camera);
        assert!(
            non_black(&frame) > 0,
            "Mirror Temple foreground drew nothing"
        );
        session.level = "a-01".to_owned();
        tick_backdrops(&mut backdrops, &mut session, camera, 1.0, 1.0, 1);
        let mirror_state = backdrops
            .layer_states()
            .into_iter()
            .find(|(foreground, kind, ..)| *foreground && *kind == "mirrorfg")
            .unwrap();
        assert!(!mirror_state.3, "mirrorfg visible outside its room mask");

        let (mut backdrops, weather) = backdrop_for(&content, &game, &textures, "6-Reflection");
        assert!(backdrops.room_is_tall("start"));
        assert!(backdrops.room_is_tall("boss-08"));
        assert!(!backdrops.room_is_tall("boss-00"));
        let kinds = backdrops.kinds();
        assert_eq!(kinds[5], (false, "northernlights"));
        assert_eq!(kinds[6], (false, "stars"));
        assert_eq!(kinds[12], (false, "bossstarfield"));
        assert_eq!(kinds[13], (true, "reflectionfg"));
        assert_eq!(kinds[14], (true, "petals"));
        assert_eq!(kinds[15], (true, "godrays"));
        let mut session = session_in("start");
        session.set_flag("starsbg", true);
        tick_backdrops(&mut backdrops, &mut session, camera, 1.0, 1.0, 1);
        let states = backdrops.layer_states();
        assert!(states[5].3, "northernlights hidden in start");
        assert!(states[6].3, "stars hidden in start with starsbg");
        let mut frame = clear_frame(BLACK);
        draw_backdrops(&backdrops, false, &mut frame, &textures, &weather, camera);
        assert!(
            non_black(&frame) > 0,
            "Reflection start background drew nothing"
        );

        session.set_flag("badeline_connection", true);
        tick_backdrops(&mut backdrops, &mut session, camera, 1.0, 1.0, 120);
        let states = backdrops.layer_states();
        assert!(states[14].3, "petals hidden with badeline_connection");
        assert!(!states[13].3, "reflectionfg visible in start");
        assert!(!states[15].3, "godrays visible in start");
        let mut frame = clear_frame(BLACK);
        draw_backdrops(&backdrops, true, &mut frame, &textures, &weather, camera);
        assert!(
            non_black(&frame) > 0,
            "Reflection start petals foreground drew nothing"
        );
        assert!(
            frame
                .pixels
                .iter()
                .any(|pixel| *pixel != BLACK && pixel[0] > pixel[2] && pixel[2] > pixel[1]),
            "petals pink pixels missing from Reflection start"
        );

        session.level = "a-01".to_owned();
        session.set_flag("badeline_connection", false);
        tick_backdrops(&mut backdrops, &mut session, camera, 1.0, 1.0, 120);
        let states = backdrops.layer_states();
        assert!(states[13].3, "reflectionfg hidden in a-01");
        assert!(states[15].3, "godrays hidden in a-01");
        assert!(!states[14].3, "petals visible without its flag");
        let mut frame = clear_frame(BLACK);
        draw_backdrops(&backdrops, true, &mut frame, &textures, &weather, camera);
        assert!(
            non_black(&frame) > 0,
            "Reflection foreground drew nothing in a-01"
        );

        session.level = "boss-00".to_owned();
        tick_backdrops(&mut backdrops, &mut session, camera, 1.0, 1.0, 1);
        let states = backdrops.layer_states();
        assert!(states[12].3, "bossStarField hidden in boss-00");
        assert!(!states[5].3, "northernlights visible in boss-00");
        let mut frame = clear_frame(BLACK);
        draw_backdrops(&backdrops, false, &mut frame, &textures, &weather, camera);
        assert!(
            non_black(&frame) > 0,
            "Reflection boss background drew nothing"
        );

        let (mut backdrops, weather) = backdrop_for(&content, &game, &textures, "9-Core");
        let kinds = backdrops.kinds();
        assert_eq!(kinds[18], (true, "heatwave"));
        assert_eq!(kinds[19], (true, "corestarsfg"));
        let mut hot_session = session_in("a-01");
        hot_session.core_mode = CoreMode::Hot;
        tick_backdrops(&mut backdrops, &mut hot_session, camera, 1.0, 1.0, 120);
        let states = backdrops.layer_states();
        assert!(states[18].3, "heatwave hidden in a-01");
        assert!(!states[19].3, "corestarsfg visible outside space");
        let mut hot_frame = clear_frame(BLACK);
        draw_backdrops(
            &backdrops,
            true,
            &mut hot_frame,
            &textures,
            &weather,
            camera,
        );
        assert!(non_black(&hot_frame) > 0, "Core hot heatwave drew nothing");
        assert!(
            hot_frame
                .pixels
                .iter()
                .filter(|pixel| **pixel != BLACK)
                .all(|pixel| pixel[0] >= pixel[2] && pixel[0] > 0),
            "Core hot foreground is not warm"
        );
        assert!(
            hot_frame
                .pixels
                .iter()
                .any(|pixel| *pixel != BLACK && pixel[0] > pixel[2])
        );

        let (mut backdrops, weather) = backdrop_for(&content, &game, &textures, "9-Core");
        let mut cold_session = session_in("a-01");
        cold_session.core_mode = CoreMode::Cold;
        tick_backdrops(&mut backdrops, &mut cold_session, camera, 1.0, 1.0, 120);
        let mut cold_frame = clear_frame(BLACK);
        draw_backdrops(
            &backdrops,
            true,
            &mut cold_frame,
            &textures,
            &weather,
            camera,
        );
        assert!(
            non_black(&cold_frame) > 0,
            "Core cold heatwave drew nothing"
        );
        assert!(
            cold_frame
                .pixels
                .iter()
                .filter(|pixel| **pixel != BLACK)
                .all(|pixel| pixel[2] >= pixel[0]),
            "Core cold foreground is not cool"
        );
        assert!(
            cold_frame
                .pixels
                .iter()
                .any(|pixel| *pixel != BLACK && pixel[2] > pixel[0])
        );
        let mut space_session = session_in("space");
        tick_backdrops(&mut backdrops, &mut space_session, camera, 1.0, 1.0, 120);
        let states = backdrops.layer_states();
        assert!(states[19].3, "corestarsfg hidden in space");
        assert!(!states[18].3, "heatwave visible in space");
        let mut space_frame = clear_frame(BLACK);
        draw_backdrops(
            &backdrops,
            true,
            &mut space_frame,
            &textures,
            &weather,
            camera,
        );
        assert!(
            non_black(&space_frame) > 0,
            "Core space corestarsfg drew nothing"
        );

        let (mut backdrops, weather) = backdrop_for(&content, &game, &textures, "9X-Core");
        let kinds = backdrops.kinds();
        assert_eq!(kinds[4], (true, "heatwave"));
        assert_eq!(kinds[5], (true, "corestarsfg"));
        let mut session = session_in("00");
        session.core_mode = CoreMode::Hot;
        tick_backdrops(&mut backdrops, &mut session, camera, 1.0, 1.0, 120);
        let states = backdrops.layer_states();
        assert!(states[4].3 && states[5].3);
        let mut frame = clear_frame(BLACK);
        draw_backdrops(&backdrops, true, &mut frame, &textures, &weather, camera);
        assert!(non_black(&frame) > 0, "Core X-Side foreground drew nothing");
    }

    #[test]
    #[ignore = "needs a Celeste install"]
    fn golden_ridge_summit_and_epilogue_draw_their_snow_layers() {
        let content = content();
        let (game, textures) = load_game(&content);
        let camera = Point { x: 0.0, y: 0.0 };

        let (mut backdrops, weather) = backdrop_for(&content, &game, &textures, "4-GoldenRidge");
        let mut session = session_in("a-01");
        tick_backdrops(&mut backdrops, &mut session, camera, 1.0, 1.0, 1);
        let states = backdrops.layer_states();
        let weather_rows: Vec<_> = states
            .iter()
            .filter(|(foreground, kind, ..)| *foreground && *kind == "weather")
            .collect();
        assert_eq!(weather_rows.len(), 1);
        assert!(weather_rows[0].3, "Golden Ridge foreground windsnow hidden");
        let mut frame = clear_frame(BLACK);
        draw_backdrops(&backdrops, true, &mut frame, &textures, &weather, camera);
        assert!(
            non_black(&frame) > 0,
            "Golden Ridge foreground drew nothing"
        );
        let mut background = clear_frame(BLACK);
        draw_backdrops(
            &backdrops,
            false,
            &mut background,
            &textures,
            &weather,
            camera,
        );
        assert!(
            non_black(&background) > 0,
            "Golden Ridge background drew nothing"
        );

        let (mut backdrops, weather) = backdrop_for(&content, &game, &textures, "7-Summit");
        let kinds = backdrops.kinds();
        assert_eq!(kinds[14], (false, "snowbg"));
        assert_eq!(kinds[40], (false, "snowbg"));
        assert_eq!(kinds[41], (true, "snowfg"));
        assert_eq!(kinds[42], (true, "weather"));
        let mut session = session_in("b-01");
        tick_backdrops(&mut backdrops, &mut session, camera, 1.0, 1.0, 1);
        let states = backdrops.layer_states();
        assert!(states[41].3, "Summit snowfg hidden in b-01");
        assert!(!states[14].3, "Summit snowbg visible in b-01");
        let mut frame = clear_frame(BLACK);
        draw_backdrops(&backdrops, true, &mut frame, &textures, &weather, camera);
        assert!(non_black(&frame) > 0, "Summit foreground drew nothing");
        let mut background = clear_frame(BLACK);
        draw_backdrops(
            &backdrops,
            false,
            &mut background,
            &textures,
            &weather,
            camera,
        );
        assert!(non_black(&background) > 0, "Summit background drew nothing");
        session.level = "d-01".to_owned();
        tick_backdrops(&mut backdrops, &mut session, camera, 1.0, 1.0, 1);
        assert!(
            backdrops.layer_states()[14].3,
            "Summit snowbg hidden in d-01"
        );

        let (mut backdrops, weather) = backdrop_for(&content, &game, &textures, "8-Epilogue");
        let kinds = backdrops.kinds();
        assert_eq!(kinds[4], (false, "snowbg"));
        assert_eq!(kinds[6], (true, "snowfg"));
        let mut session = session_in("outside");
        tick_backdrops(&mut backdrops, &mut session, camera, 1.0, 1.0, 1);
        let states = backdrops.layer_states();
        assert!(states[4].3, "Epilogue snowbg hidden in outside");
        assert!(states[6].3, "Epilogue snowfg hidden in outside");
        let mut frame = clear_frame(BLACK);
        draw_backdrops(&backdrops, true, &mut frame, &textures, &weather, camera);
        assert!(non_black(&frame) > 0, "Epilogue foreground drew nothing");
        let mut background = clear_frame(BLACK);
        draw_backdrops(
            &backdrops,
            false,
            &mut background,
            &textures,
            &weather,
            camera,
        );
        assert!(
            non_black(&background) > 0,
            "Epilogue background drew nothing"
        );
    }

    #[test]
    #[ignore = "needs a Celeste install"]
    fn farewell_draws_planets_starfield_rain_and_blackhole() {
        let content = content();
        let (game, textures) = load_game(&content);
        let camera = Point { x: 0.0, y: 0.0 };
        let (mut backdrops, weather) = backdrop_for(&content, &game, &textures, "LostLevels");
        let kinds = backdrops.kinds();
        assert_eq!(kinds[11], (false, "planets"));
        assert_eq!(kinds[14], (false, "starfield"));
        assert_eq!(kinds[15], (false, "planets"));
        assert_eq!(kinds[16], (false, "starfield"));
        assert_eq!(kinds[17], (false, "planets"));
        assert_eq!(kinds[30], (false, "blackhole"));
        assert_eq!(kinds[43], (true, "rain"));
        assert_eq!(kinds[59], (true, "weather"));

        let mut session = session_in("intro-03-space");
        tick_backdrops(&mut backdrops, &mut session, camera, 1.0, 1.0, 1);
        let states = backdrops.layer_states();
        assert!(states[11].3, "planets hidden in intro-03-space");
        assert!(states[14].3, "starfield hidden in intro-03-space");
        let mut frame = clear_frame(BLACK);
        draw_backdrops(&backdrops, false, &mut frame, &textures, &weather, camera);
        assert!(
            non_black(&frame) > 0,
            "LostLevels space background drew nothing"
        );

        session.level = "intro-02-launch".to_owned();
        tick_backdrops(&mut backdrops, &mut session, camera, 1.0, 1.0, 1);
        let states = backdrops.layer_states();
        assert!(states[43].3, "rain hidden in intro-02-launch");
        assert!(!states[11].3, "planets visible in intro-02-launch");
        let mut frame = clear_frame(BLACK);
        draw_backdrops(&backdrops, true, &mut frame, &textures, &weather, camera);
        assert!(
            non_black(&frame) > 0,
            "LostLevels rain foreground drew nothing"
        );

        session.level = "g-01".to_owned();
        tick_backdrops(&mut backdrops, &mut session, camera, 1.0, 1.0, 1);
        let states = backdrops.layer_states();
        assert!(states[30].3, "blackhole hidden in g-01");
        assert!(!states[43].3, "rain visible in g-01");
        let mut frame = clear_frame(BLACK);
        draw_backdrops(&backdrops, false, &mut frame, &textures, &weather, camera);
        assert!(
            non_black(&frame) > 0,
            "LostLevels black hole background drew nothing"
        );
    }
}
