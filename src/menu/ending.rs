//! Chapter entries, results and the return to the map.
//!
//! `sides::Homecoming` owns timing and progression. This module loads and draws
//! its views and adapts the tally to the ordinary chapter panel. It never finishes
//! a level or writes a save.

use std::collections::HashMap;
use std::rc::Rc;

use super::*;
use crate::atlas::Rect;
use crate::maps::{self, Point};
use crate::player::{Controls, PlayerInput};
use crate::rooms;
use crate::save::MapFacts;
use crate::sides::{self, Homecoming, Outcome, Step, View};
use crate::runtime::Random;
use crate::terrain::{Tag, parse_tags};

/// The original `OuiChapterPanel.Reset` condition for consuming a session.
fn consumes_finished_session(save: &SaveData) -> bool {
    save.current_session.as_ref().is_some_and(|session| {
        session.old_stats.is_some() && session.area.id == save.last_area.id
    })
}

/// The picture's aim from menu directions and the left stick. The application
/// has already called `Input::for_menus`, so this must not call it again.
/// Keyboard directions take priority over the stick, as `Binding.Axis` does.
fn ending_controls(input: &Input) -> Controls {
    let direction = |button, stick: f32| {
        if input.held.has(button) {
            1.0
        } else {
            stick.max(0.0)
        }
    };
    let (x, y) = input.stick_position();
    Controls {
        left: direction(Button::Left, -x),
        right: direction(Button::Right, x),
        up: direction(Button::Up, -y),
        down: direction(Button::Down, y),
        ..Controls::default()
    }
}

pub(super) fn from_point(point: Point) -> Vec2 {
    vec2(point.x, point.y)
}

fn multiply(a: Vec2, b: Vec2) -> Vec2 {
    vec2(a.x * b.x, a.y * b.y)
}

fn floor(point: Vec2) -> Vec2 {
    vec2(point.x.floor(), point.y.floor())
}

/// The ending's controller and art. It is gone once the ordinary menu takes
/// input and draws the panel again. Its snow goes on over the map before that.
pub(super) struct EndingView {
    way: Homecoming,
    input: PlayerInput,
    /// Seeds the snow that comes in over the picture.
    random: Random,
    snow: Snowfall,
    next_snow: Option<Snowfall>,
    /// The sign for the save that every level ends with.
    sign: Option<SaveSign>,
    backdrop: Option<Backdrop>,
    card: Option<&'static str>,
    postcard: Picture,
    hires_snow: Rc<SnowArt>,
    clock_art: Rc<MenuArt>,
}

impl EndingView {
    fn open(
        menu: &Menu,
        save: &SaveData,
        outcome: Outcome,
        presentation_seed: i32,
    ) -> Result<(Self, Vec<Step>), String> {
        let area = save.session().area;
        let chapter = CHAPTERS[area.id]
            .mode(area.mode)
            .ok_or("the chapter has no such side")?;
        let path = menu.content.map(chapter.path);
        let map = maps::load(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let world = rooms::World::from_map(&map)?;
        let start = world
            .start_room()
            .ok_or("the map has no room at its origin to start in")?;
        let facts = MapFacts {
            start_level: &world.room(start).name,
            strawberries: map
                .rooms
                .iter()
                .flat_map(|room| &room.entities)
                .filter(|entity| matches!(entity.name.as_str(), "strawberry" | "snowberry"))
                .count(),
        };
        let berries =
            SideFacts::load(&menu.content, AreaKey::new(area.id, AreaMode::Normal))?.total();
        let art = menu.art.clone();
        let (way, steps) = Homecoming::new(save, outcome, facts, berries, |key| {
            art.words(key).to_owned()
        });
        let mut random = Random::new(presentation_seed);
        let snow = Snowfall::new(way.snow(), Random::new(random.next()));
        let backdrop = match outcome {
            Outcome::Completed => Some(Backdrop::open(&menu.content, area.id)?),
            Outcome::GaveUp => None,
        };
        let hires_snow = menu.art.hires_snow.clone();
        let postcard = menu.art.picture("gui:postcard").clone();
        let clock_art = menu.art.english_art(&menu.content)?;
        Ok((
            Self {
                way,
                input: PlayerInput::default(),
                random,
                snow,
                next_snow: None,
                sign: Some(SaveSign::after(1)),
                backdrop,
                card: None,
                postcard,
                hires_snow,
                clock_art,
            },
            steps,
        ))
    }

    pub(super) fn view(&self) -> View<'_> {
        self.way.view()
    }

    /// Whether the map shows by now, but not in full light yet.
    pub(super) fn opens_map(&self) -> bool {
        matches!(self.view(), View::Panel(_)) && self.way.is_opening()
    }

    fn update(&mut self) {
        SaveSign::step(&mut self.sign);
        self.snow.update(self.way.snow());
        if let Some(next) = self.way.next_snow() {
            if self.next_snow.is_none() {
                let random = Random::new(self.random.next());
                self.next_snow = Some(Snowfall::new(next, random));
            }
            if let Some(snow) = &mut self.next_snow {
                snow.update(next);
            }
        } else if let Some(next) = self.next_snow.take() {
            self.snow = next;
        }
        if matches!(self.way.view(), View::Picture(_))
            && let Some(backdrop) = &mut self.backdrop
        {
            backdrop.update();
        }
    }

    pub(super) fn trace(&self, line: &mut String) {
        line.push_str("Home\t");
        let _ = match self.way.view() {
            View::Snow => write!(line, "Snow"),
            View::Picture(picture) => write!(line, "Picture\tslide={}", picture.slide),
            View::Loading(None) => write!(line, "Black"),
            View::Loading(Some(card)) => write!(line, "{}\tbutton={}", card.text, card.button),
            View::Panel(tally) => {
                let berries = tally.berries.visible.then_some(tally.berries.amount);
                let deaths = tally.deaths.visible.then_some(tally.deaths.amount);
                write!(
                    line,
                    "Panel\tberries={berries:?}\tdeaths={deaths:?}\theart={}\ttab={}\tcounting={}",
                    tally.heart.visible,
                    tally.tab.is_some(),
                    tally.can_skip(),
                )
            }
        };
    }

    fn draw_snow(&self, canvas: &mut Canvas<'_>) {
        self.snow.draw(canvas, &self.hires_snow, 1.0);
        if let Some(next) = &self.next_snow {
            next.draw(canvas, &self.hires_snow, 1.0);
        }
    }

    pub(super) fn draw(&self, canvas: &mut Canvas<'_>, save: &SaveData) {
        match self.way.view() {
            View::Snow | View::Loading(None) | View::Panel(_) => {}
            View::Picture(picture) => self.draw_picture(canvas, picture, save),
            View::Loading(Some(card)) => {
                if self.card == Some(card.text) {
                    draw_card(canvas, card, &self.postcard);
                }
            }
        }
        // The way out of the level opens over its snow. The snow that leads to
        // the map comes in over the black instead.
        let opens = matches!(self.way.view(), View::Snow);
        if opens {
            if let Some(sign) = &self.sign {
                sign.draw(&mut canvas.image, canvas.art);
            }
            self.draw_snow(canvas);
        }
        canvas.cover(BLACK, self.way.darkness());
        // The map draws the snow over its panel itself.
        if !opens && !matches!(self.way.view(), View::Panel(_)) {
            self.draw_snow(canvas);
        }
    }

    fn draw_picture(&self, canvas: &mut Canvas<'_>, picture: &sides::Picture, save: &SaveData) {
        let Some(backdrop) = &self.backdrop else {
            return;
        };
        let slid = lerp(backdrop.start, backdrop.center, picture.slide);
        let scroll = (slid + from_point(picture.push())) * -1.0;
        let mut draw_ui = |canvas: &mut Canvas<'_>, _offset: Vec2| {
            if let Some(title) = &picture.title
                && title.band > 0.0
            {
                // The original delegate ignores its scroll argument. The title
                // entity stays at zero, so its band uses origin.Y - 40 directly.
                canvas.fill(
                    vec2(0.0, 160.0),
                    vec2(SCREEN.x * title.band, 80.0),
                    BLACK,
                    0.65 * title.alpha,
                );
            }
        };
        backdrop.draw(canvas, scroll, save.assists.mirror_mode, &mut draw_ui);
        // `RenderPostUI` draws entities, info, then the fixed-position title.
        canvas.art.draw_ending_clock(
            &mut canvas.image,
            &self.clock_art,
            save,
            &picture.chapter_time,
            &picture.file_time,
            picture.clock,
        );
        if let Some(title) = &picture.title {
            let words = title_words(title);
            let width = canvas.art.width(&words);
            draw_title(
                canvas,
                title,
                vec2(960.0, 200.0),
                (1600.0 / width).min(3.0),
            );
        }
        canvas.cover(BLACK, picture.darkness);
    }

    fn write_postcard(&mut self, art: &MenuArt, key: &'static str, name: &str) -> Result<(), String> {
        self.postcard = render_postcard(art, &self.postcard, key, name)?;
        self.card = Some(key);
        Ok(())
    }
}

/// The shared HiresSnow pictures: the trimmed flake and the scrolling overlay.
pub(crate) struct SnowArt {
    flake: Picture,
    overlay: Picture,
}

impl SnowArt {
    pub(crate) fn load(content: &Content) -> Result<Self, String> {
        let overworld = open_atlas(content, "Overworld", AtlasFormat::Loose)?;
        let snow = overworld
            .sprite("snow")
            .ok_or("the Overworld atlas has no snow")?;
        let texture = overworld
            .load_texture(snow.source)
            .map_err(|e| e.to_string())?;
        // HiresSnow uses GetSubtexture(1, 1, 254, 254). Monocle clamps that
        // request to the trimmed clip and adjusts DrawOffset; it does not
        // require a 254-square decoded file.
        let (image, offset) = subtexture(snow, &texture, 1, 1, 254, 254)?;
        let flake = Picture {
            image,
            pixel: 1.0,
            offset,
            size: vec2(254.0, 254.0),
        };
        let overlay = load_picture(&overworld, "overlay", Use::Enlarged)?;
        Ok(Self { flake, overlay })
    }
}

/// Monocle.MTexture.GetSubtexture: clamp the requested frame rectangle to the
/// sprite's clip and retain the part of DrawOffset outside that clip.
fn subtexture(
    sprite: &Sprite,
    texture: &Image,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
) -> Result<(Image, Vec2), String> {
    let draw_x = sprite.draw_offset.0;
    let draw_y = sprite.draw_offset.1;
    let at_x = sprite.clip.x as i32 - draw_x + x;
    let at_y = sprite.clip.y as i32 - draw_y + y;
    let left = at_x.clamp(sprite.clip.x as i32, (sprite.clip.x + sprite.clip.width) as i32);
    let top = at_y.clamp(sprite.clip.y as i32, (sprite.clip.y + sprite.clip.height) as i32);
    let right = (at_x + width).clamp(left, (sprite.clip.x + sprite.clip.width) as i32);
    let bottom = (at_y + height).clamp(top, (sprite.clip.y + sprite.clip.height) as i32);
    let image = texture
        .region(Rect {
            x: left as u32,
            y: top as u32,
            width: (right - left) as u32,
            height: (bottom - top) as u32,
        })
        .map_err(|error| error.to_string())?;
    let offset = vec2(
        -(x - draw_x).min(0) as f32,
        -(y - draw_y).min(0) as f32,
    );
    Ok((image, offset))
}

fn load_picture(atlas: &Atlas, name: &str, use_as: Use) -> Result<Picture, String> {
    let sprite = atlas
        .sprite(name)
        .ok_or_else(|| format!("the atlas has no {name:?}"))?;
    let texture = atlas.load_texture(sprite.source).map_err(|e| e.to_string())?;
    Picture::new(sprite, &texture, use_as)
}

#[derive(Clone, Copy)]
struct Flake {
    scale: f32,
    position: Vec2,
    speed: f32,
    sine: f32,
    rotation: f32,
    alpha: f32,
}

/// The snow in front of the map, which goes on over the scenes around it. It
/// has random numbers of its own, so no level ever depends on it.
#[derive(Clone)]
pub struct Snowfall {
    flakes: [Flake; 50],
    timer: f32,
    snow: sides::Snow,
    random: Random,
}

impl Snowfall {
    const MARGIN: f32 = 128.0;

    pub(crate) fn new(snow: sides::Snow, mut random: Random) -> Self {
        let mut flakes = [Flake {
            scale: 0.0,
            position: Vec2::ZERO,
            speed: 0.0,
            sine: 0.0,
            rotation: 0.0,
            alpha: 0.0,
        }; 50];
        for flake in &mut flakes {
            flake.reset(snow.direction, &mut random);
            flake.position = vec2(
                random.next_f64() as f32 * SCREEN.x,
                random.next_f64() as f32 * SCREEN.y,
            );
        }
        Self {
            flakes,
            timer: 0.0,
            snow,
            random,
        }
    }

    pub(crate) fn update(&mut self, snow: sides::Snow) {
        self.snow = snow;
        self.timer += DELTA;
        let wind = from_point(snow.direction);
        for flake in &mut self.flakes {
            flake.position += wind * (flake.speed * DELTA);
            flake.position.y += flake.sine.sin() * 100.0 * DELTA;
            flake.sine += DELTA;
            let Vec2 { x, y } = flake.position;
            if !(-Self::MARGIN..=SCREEN.x + Self::MARGIN).contains(&x)
                || !(-Self::MARGIN..=SCREEN.y + Self::MARGIN).contains(&y)
            {
                flake.reset(snow.direction, &mut self.random);
            }
        }
    }

    pub(crate) fn set_alpha(&mut self, alpha: f32) {
        self.snow.alpha = alpha;
    }

    /// Draws it over everything that is on the frame.
    pub(crate) fn draw_over(&self, frame: &mut Frame, art: &MenuArt) {
        let mut canvas = Canvas {
            art,
            image: blank(),
            time: 0.0,
        };
        canvas.cover(BLACK, 1.0);
        self.draw(&mut canvas, art.snow_art(), 1.0);
        canvas.put_light(frame);
    }

    pub(crate) fn draw(&self, canvas: &mut Canvas<'_>, art: &SnowArt, particle_alpha: f32) {
        let alpha = self.snow.alpha;
        if alpha <= 0.0 {
            return;
        }
        let particles = alpha * particle_alpha;
        let wind = from_point(self.snow.direction);
        let speed = wind.length().clamp(0.0, 20.0);
        let stretch = speed > 1.0;
        let scale = if stretch {
            vec2(speed, 0.2 + (1.0 - speed / 20.0) * 0.8)
        } else {
            vec2(1.0, 1.0)
        };
        let rotation = wind.y.atan2(wind.x);
        for particle in &self.flakes {
            canvas.stamp(Stamp {
                position: particle.position,
                scale: multiply(scale, vec2(particle.scale, particle.scale)),
                rotation: if stretch { rotation } else { particle.rotation },
                alpha: particles * particle.alpha,
                adds: true,
                ..Stamp::new(&art.flake, particle.position)
            });
        }
        let overlay = &art.overlay;
        let x = (self.timer * 32.0) % overlay.size.x;
        let y = (self.timer * 20.0) % overlay.size.y;
        let columns = (SCREEN.x / overlay.size.x).ceil() as i32 + 1;
        let rows = (SCREEN.y / overlay.size.y).ceil() as i32 + 1;
        for column in 0..columns {
            for row in 0..rows {
                let at = vec2(
                    column as f32 * overlay.size.x - x,
                    row as f32 * overlay.size.y - y,
                );
                canvas.stamp(Stamp {
                    justify: Vec2::ZERO,
                    position: at,
                    alpha: alpha * 0.45,
                    adds: true,
                    ..Stamp::new(overlay, at)
                });
            }
        }
    }
}

/// What lies between a level that is left and the map: the snow that came in over
/// the level, and the sign for the save.
pub struct SnowScene {
    snow: Snowfall,
    sign: Option<SaveSign>,
    /// Snow that has not come in before opens from black.
    opens: Option<sides::Wipe>,
}

impl SnowScene {
    /// The scene that saves. `snow` is what fell over the level at its end.
    pub fn leaving(snow: Option<Snowfall>) -> Self {
        let opens = snow.is_none().then(|| sides::Wipe::new(true, Wipe::LENGTH));
        Self {
            snow: snow.unwrap_or_else(|| Snowfall::new(sides::Snow::CALM, Random::new(2))),
            sign: Some(SaveSign::after(1)),
            opens,
        }
    }

    /// The scene between the map and the words before a chapter.
    pub fn to_words(snow: Snowfall) -> Self {
        Self {
            snow,
            sign: None,
            opens: None,
        }
    }

    pub fn update(&mut self) {
        self.snow.update(sides::Snow::CALM);
        SaveSign::step(&mut self.sign);
        if self.opens.as_mut().is_some_and(sides::Wipe::update) {
            self.opens = None;
        }
    }

    pub fn draw(&self, art: &MenuArt, frame: &mut Frame) {
        let mut canvas = Canvas {
            art,
            image: blank(),
            time: 0.0,
        };
        canvas.cover(BLACK, 1.0);
        if let Some(sign) = &self.sign {
            sign.draw(&mut canvas.image, art);
        }
        self.snow.draw(&mut canvas, art.snow_art(), 1.0);
        if let Some(wipe) = &self.opens {
            canvas.cover(BLACK, wipe.darkness());
        }
        canvas.put(frame);
    }

    pub fn into_snow(self) -> Snowfall {
        self.snow
    }
}

impl Flake {
    fn reset(&mut self, direction: Point, random: &mut Random) {
        let sample = |random: &mut Random| random.next_f64() as f32;
        let mut range = sample(random);
        range = range * range * range * range;
        self.scale = 0.05 + range * (0.8 - 0.05);
        self.speed = self.scale * (2500 + random.below(2500)) as f32;
        self.position = if direction.x < 0.0 {
            vec2(SCREEN.x + Snowfall::MARGIN, sample(random) * SCREEN.y)
        } else if direction.x > 0.0 {
            vec2(-Snowfall::MARGIN, sample(random) * SCREEN.y)
        } else if direction.y > 0.0 {
            vec2(sample(random) * SCREEN.x, -Snowfall::MARGIN)
        } else if direction.y < 0.0 {
            vec2(sample(random) * SCREEN.x, SCREEN.y + Snowfall::MARGIN)
        } else {
            self.position
        };
        self.sine = sample(random) * std::f32::consts::TAU;
        self.rotation = sample(random) * std::f32::consts::TAU;
        self.alpha = 1.0 - range * 0.8;
    }
}

enum CompleteLayer {
    Images(ImageLayer),
    Ui(Vec2),
}

struct ImageLayer {
    frames: Vec<Option<usize>>,
    position: Vec2,
    scroll: Vec2,
    frame: f32,
    fps: f32,
    alpha: f32,
    offset: Vec2,
    speed: Vec2,
    scale: f32,
}

impl ImageLayer {
    fn update(&mut self) {
        self.frame += DELTA * self.fps;
        self.offset += self.speed * DELTA;
    }

    fn scroll_position(&self, scroll: Vec2) -> Vec2 {
        self.position + multiply(scroll, self.scroll)
    }
}

struct Backdrop {
    start: Vec2,
    center: Vec2,
    layers: Vec<CompleteLayer>,
    sources: Vec<(Sprite, Image)>,
}

impl Backdrop {
    fn open(content: &Content, chapter: usize) -> Result<Self, String> {
        const SCREENS: [&str; CHAPTERS.len()] = [
            "",
            "ForsakenCity",
            "OldSite",
            "CelestialResort",
            "Cliffside",
            "MirrorTemple",
            "Fall",
            "Summit",
            "",
            "Core",
            "Core",
        ];
        let name = SCREENS[chapter];
        if name.is_empty() {
            return Err(format!("chapter {chapter} has no completion screen"));
        }
        Self::named(content, name)
    }

    fn named(content: &Content, name: &str) -> Result<Self, String> {
        let path = content.root().join("Graphics/CompleteScreens.xml");
        let fail = |error: &dyn std::fmt::Display| format!("{}: {error}", path.display());
        let xml = std::fs::read_to_string(&path).map_err(|e| fail(&e))?;
        let tags = parse_tags(&xml).map_err(|e| fail(&e))?;
        let mut tags = tags.iter().skip_while(|tag| tag.name != name);
        let first = tags
            .next()
            .ok_or_else(|| fail(&format!("no screen {name:?}")))?;
        let atlas_name = first.require("atlas").map_err(|e| fail(&e))?;
        let atlas = open_atlas(content, atlas_name, AtlasFormat::Loose)?;
        let number = |tag: &Tag, key: &str, otherwise: f32| match tag.get(key) {
            Some(text) => text
                .parse::<f32>()
                .map_err(|_| fail(&format!("{key} is {text:?}, not a number"))),
            None => Ok(otherwise),
        };
        let place = |tag: &Tag| {
            Ok::<_, String>(vec2(number(tag, "x", 0.0)?, number(tag, "y", 0.0)?))
        };
        let mut backdrop = Self {
            start: Vec2::ZERO,
            center: Vec2::ZERO,
            layers: Vec::new(),
            sources: Vec::new(),
        };
        let mut source_indices = HashMap::new();
        let mut offset = Vec2::ZERO;
        for tag in tags.take_while(|tag| tag.get("atlas").is_none()) {
            match tag.name.as_str() {
                "start" => backdrop.start = place(tag)?,
                "center" => backdrop.center = place(tag)?,
                "offset" => offset = place(tag)?,
                "ui" => {
                    let both = number(tag, "scroll", 0.0)?;
                    backdrop.layers.push(CompleteLayer::Ui(vec2(
                        number(tag, "scrollX", both)?,
                        number(tag, "scrollY", both)?,
                    )));
                }
                "layer" => {
                    let images = tag.require("img").map_err(|e| fail(&e))?;
                    let mut frames = Vec::new();
                    for name in images.split(',') {
                        let Some(sprite) = atlas.sprite(name) else {
                            frames.push(None);
                            continue;
                        };
                        let source = match source_indices.get(&sprite.source) {
                            Some(&index) => index,
                            None => {
                                let texture = atlas
                                    .load_texture(sprite.source)
                                    .map_err(|e| fail(&e))?;
                                let index = backdrop.sources.len();
                                backdrop.sources.push((sprite.clone(), texture));
                                source_indices.insert(sprite.source, index);
                                index
                            }
                        };
                        frames.push(Some(source));
                    }
                    let both = number(tag, "scroll", 0.0)?;
                    backdrop.layers.push(CompleteLayer::Images(ImageLayer {
                        frames,
                        position: place(tag)? + offset,
                        scroll: vec2(
                            number(tag, "scrollX", both)?,
                            number(tag, "scrollY", both)?,
                        ),
                        frame: 0.0,
                        fps: number(tag, "fps", 6.0)?,
                        alpha: number(tag, "alpha", 1.0)?,
                        offset: Vec2::ZERO,
                        speed: vec2(
                            number(tag, "speedx", 0.0)?,
                            number(tag, "speedy", 0.0)?,
                        ),
                        scale: number(tag, "scale", 1.0)?,
                    }));
                }
                _ => {}
            }
        }
        Ok(backdrop)
    }

    fn update(&mut self) {
        for layer in &mut self.layers {
            if let CompleteLayer::Images(images) = layer {
                images.update();
            }
        }
    }

    fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        scroll: Vec2,
        mirrored: bool,
        ui: &mut impl FnMut(&mut Canvas<'_>, Vec2),
    ) {
        for layer in &self.layers {
            let images = match layer {
                CompleteLayer::Ui(factor) => {
                    ui(canvas, multiply(scroll, *factor));
                    continue;
                }
                CompleteLayer::Images(images) => images,
            };
            if images.frames.is_empty() || images.alpha <= 0.0 {
                continue;
            }
            let frame = (images.frame % images.frames.len() as f32) as usize;
            let Some(source) = images.frames[frame] else {
                continue;
            };
            let (sprite, texture) = &self.sources[source];
            let at = floor(images.scroll_position(scroll));
            draw_completion_layer(
                canvas,
                texture,
                sprite,
                at,
                images.scale,
                mirrored,
                images.offset,
                images.alpha,
            );
        }
    }
}

/// Draws one `CompleteRenderer.ImageLayer`. Wrapped source coordinates repeat
/// over the whole texture; unwrapped coordinates stay inside the sprite clip.
fn draw_completion_layer(
    canvas: &mut Canvas<'_>,
    texture: &Image,
    sprite: &Sprite,
    at: Vec2,
    scale: f32,
    mirrored: bool,
    offset: Vec2,
    alpha: f32,
) {
    if alpha <= 0.0 || scale == 0.0 {
        return;
    }
    let draw_offset = vec2(sprite.draw_offset.0 as f32, sprite.draw_offset.1 as f32);
    let at = if mirrored {
        vec2(
            SCREEN.x - at.x - draw_offset.x * scale - texture.width as f32 * scale,
            at.y + draw_offset.y * scale,
        )
    } else {
        at + multiply(draw_offset, vec2(scale, scale))
    };
    let wrapping = offset != Vec2::ZERO;
    let (source_x, source_y, source_width, source_height) = if wrapping {
        (
            (-offset.x / scale) as i32 + 1,
            (-offset.y / scale) as i32 + 1,
            sprite.clip.width as i32 - 2,
            sprite.clip.height as i32 - 2,
        )
    } else {
        (0, 0, sprite.clip.width as i32, sprite.clip.height as i32)
    };
    if source_width <= 0 || source_height <= 0 {
        return;
    }
    let target_width = canvas.image.width as usize;
    let target_height = canvas.image.height as usize;
    let unit = target_width as f32 / SCREEN.x;
    let texture_width = texture.width as i32;
    let texture_height = texture.height as i32;
    let (pixels, _) = texture.rgba.as_chunks::<4>();
    let (target, _) = canvas.image.rgba.as_chunks_mut::<4>();
    for y in 0..target_height {
        for x in 0..target_width {
            let dx = (x as f32 + 0.5) / unit - at.x;
            let dy = (y as f32 + 0.5) / unit - at.y;
            let local_x = (if mirrored { -dx } else { dx }) / scale;
            let local_y = dy / scale;
            if local_x < 0.0
                || local_y < 0.0
                || local_x >= source_width as f32
                || local_y >= source_height as f32
            {
                continue;
            }
            let sx = source_x + local_x.floor() as i32;
            let sy = source_y + local_y.floor() as i32;
            let (px, py) = if wrapping {
                (sx.rem_euclid(texture_width), sy.rem_euclid(texture_height))
            } else {
                (sprite.clip.x as i32 + sx, sprite.clip.y as i32 + sy)
            };
            if px < 0 || py < 0 || px >= texture_width || py >= texture_height {
                continue;
            }
            if !wrapping
                && (px < sprite.clip.x as i32
                    || py < sprite.clip.y as i32
                    || px >= sprite.clip.x as i32 + sprite.clip.width as i32
                    || py >= sprite.clip.y as i32 + sprite.clip.height as i32)
            {
                continue;
            }
            let index = py as usize * texture_width as usize + px as usize;
            let color = Tint::new(WHITE, alpha).apply(spread(pixels[index]));
            lay_over(&mut target[y * target_width + x], color);
        }
    }
}

fn title_words(title: &sides::Title) -> String {
    let mut words = String::new();
    let mut count = 0;
    for letter in &title.letters {
        words.extend((count..letter.index).map(|_| ' '));
        words.push(letter.letter);
        count = letter.index + 1;
    }
    words
}

fn draw_letter(
    canvas: &mut Canvas<'_>,
    letter: char,
    at: Vec2,
    scale: Vec2,
    color: Color,
    alpha: f32,
) {
    let art = canvas.art;
    let style = TextStyle {
        position: (at.x, at.y - art.line_height() * scale.y),
        justify: (0.5, 0.0),
        scale: (scale.x, scale.y),
        alpha,
        time: 0.0,
        shake_seed: 0,
    };
    let (nodes, _) = art.lay_out(letter.encode_utf8(&mut [0; 4]), color);
    draw_text(
        &mut canvas.image,
        &art.font,
        art.language.font_size,
        &nodes,
        &style,
    );
}

fn outlined_letter(
    canvas: &mut Canvas<'_>,
    letter: char,
    at: Vec2,
    scale: Vec2,
    color: Color,
    alpha: f32,
) {
    for (x, y) in AROUND {
        draw_letter(canvas, letter, at + vec2(x, y) * 2.0, scale, BLACK, alpha);
    }
    draw_letter(canvas, letter, at, scale, color, alpha);
}

pub(super) fn draw_title(canvas: &mut Canvas<'_>, title: &sides::Title, center: Vec2, scale: f32) {
    let art = canvas.art;
    let words = title_words(title);
    let width = |letter: char| art.width(letter.encode_utf8(&mut [0; 4])) * scale;
    let mut left = center.x - art.width(&words) * scale * 0.5;
    let bottom = center.y + art.line_height() * scale * 0.5;
    let mut letters = title.letters.iter();
    for character in words.chars() {
        let middle = left + width(character) * 0.5;
        left += width(character);
        if character == ' ' {
            continue;
        }
        let letter = letters.next().expect("the words are made of these");
        if letter.ease <= 0.0 {
            continue;
        }
        let at = vec2(middle, bottom) + from_point(letter.offset());
        let size = multiply(from_point(letter.scale), vec2(scale, scale));
        let alpha = (letter.ease * 3.0).min(1.0) * title.alpha;
        if alpha < 1.0 {
            draw_letter(canvas, character, at, size, WHITE, alpha);
        } else {
            let below = at + vec2(0.0, 3.5 * scale);
            draw_letter(canvas, character, below, size, BLACK, 1.0);
            outlined_letter(canvas, character, at, size, WHITE, 1.0);
        }
    }
}

fn draw_clock_time(image: &mut Image, art: &MenuArt, position: Vec2, time: &str, scale: f32) {
    clock_digits(
        image,
        art,
        position,
        time,
        scale,
        [WHITE, Color::LIGHT_GRAY],
        1.0,
    );
}

pub(super) fn clock_digits(
    image: &mut Image,
    art: &MenuArt,
    position: Vec2,
    time: &str,
    scale: f32,
    colors: [Color; 2],
    alpha: f32,
) {
    let digit = (b'0'..=b'9')
        .map(|digit| art.width(char::from(digit).encode_utf8(&mut [0; 4])))
        .fold(0.0, f32::max);
    let point = art.width(".");
    let (mut at, mut size) = (position, scale);
    for character in time.chars() {
        if character == '.' {
            size = scale * 0.7;
            at.y -= 5.0 * scale;
        }
        let is_mark = matches!(character, ':' | '.');
        let color = colors[usize::from(is_mark || size < scale)];
        let advance = (if is_mark { point } else { digit } + 4.0) * size;
        let middle = at + vec2(advance * 0.5, 0.0);
        let ink = Ink::outlined(color)
            .justify(0.5, 1.0)
            .scale(size)
            .faded(alpha);
        art.draw_text(image, character.encode_utf8(&mut [0; 4]), middle, ink);
        at.x += advance;
    }
}

fn draw_card(canvas: &mut Canvas<'_>, card: &sides::Postcard, picture: &Picture) {
                if card.visible {
                    canvas.stamp(Stamp {
                        rotation: card.rotation,
                        alpha: card.alpha,
                        ..Stamp::new(picture, from_point(card.position))
                    });
                }
                let shown = cube_out(card.button);
                if shown > 0.0 {
                    canvas.stamp(Stamp {
                        alpha: shown * card.alpha,
                        ..Stamp::new(
                            canvas.prompt(settings::Action::Confirm),
                            vec2(1800.0, 980.0 - 20.0 * shown),
                        )
                    });
                }
}

fn render_postcard(art: &MenuArt, card: &Picture, key: &str, name: &str) -> Result<Picture, String> {
    const SCALE: f32 = 0.7;
    // Both `Stamp` and `draw_text` assume the menu canvas's interface scale.
    // Draw on that canvas, then crop the card instead of changing their units.
    let mut canvas = Canvas {
        art,
        image: blank(),
        time: 0.0,
    };
    canvas.stamp(Stamp {
        justify: Vec2::ZERO,
        ..Stamp::new(card, Vec2::ZERO)
    });
    let ink = Ink::plain(BLACK, 0.7).justify(0.0, 0.0).scale(0.9);
    canvas.text(name, vec2(115.0, 30.0), ink);
    let mut lines = colored_lines(art, key, ((card.size.x - 120.0) / SCALE) as i32);
    for node in lines.iter_mut().flatten() {
        if let Node::Glyph(glyph) = node
            && glyph.color == WHITE
        {
            (glyph.color, glyph.fade) = (BLACK, 0.6);
        }
    }
    // `DrawJustifyPerLine` subtracts half the total text height from every
    // line, then advances down the page. It does not centre each line alone.
    let center = card.size * 0.5 + vec2(0.0, 40.0);
    let line_height = art.line_height() * SCALE;
    let total_height = lines.len() as f32 * line_height;
    for (index, line) in lines.into_iter().enumerate() {
        let style = TextStyle {
            position: (
                center.x,
                center.y - total_height * 0.5 + index as f32 * line_height,
            ),
            justify: (0.5, 0.0),
            scale: (SCALE, SCALE),
            alpha: 1.0,
            time: 0.0,
            shake_seed: 0,
        };
        draw_text(
            &mut canvas.image,
            &art.font,
            art.language.font_size,
            &line,
            &style,
        );
    }
    let detail = CANVAS.0 as f32 / SCREEN.x;
    let width = (card.size.x * detail) as u32;
    let height = (card.size.y * detail) as u32;
    let image = canvas
        .image
        .region(Rect {
            x: 0,
            y: 0,
            width,
            height,
        })
        .map_err(|error| error.to_string())?;
    Ok(Picture {
        // `pixel` is interface units per stored pixel, the reciprocal of the
        // canvas scale used to crop the image.
        pixel: 1.0 / detail,
        image,
        offset: Vec2::ZERO,
        size: card.size,
    })
}

pub(super) fn draw_spotlight(canvas: &mut Canvas<'_>, light: &sides::Spotlight) {
    if light.alpha <= 0.0 || light.radius <= 0.0 {
        return;
    }
    let width = canvas.image.width as usize;
    let height = canvas.image.height as usize;
    let unit = SCREEN.x / width as f32;
    let (pixels, _) = canvas.image.rgba.as_chunks_mut::<4>();
    for y in 0..height {
        let away = (y as f32 + 0.5) * unit - light.centre.y;
        for x in 0..width {
            let along = (x as f32 + 0.5) * unit - light.centre.x;
            let share = (along.hypot(away) - light.radius) * 0.5 + 1.0;
            if share > 0.0 {
                let paint = Tint::new(BLACK, light.alpha * share.min(1.0));
                lay_over(&mut pixels[y * width + x], paint.apply(CHANNELS));
            }
        }
    }
}

impl Panel {
    fn hold_back_ending(&mut self, mode: AreaMode) {
        let index = self.sides.iter().position(|(side, _)| *side == mode);
        self.held_back = index.map(|index| {
            let (mode, mut tab) = self.sides.remove(index);
            tab.appear = 0.0;
            tab.icon_in = 0.0;
            tab.pop = 0.0;
            (mode, tab)
        });
        let count = self.sides.len() + usize::from(self.held_back.is_some());
        for (index, (_, tab)) in self.sides.iter_mut().enumerate() {
            tab.place = row_place(index, count);
        }
        let visible = self.sides.len();
        if visible > 0 {
            self.side = self.side.min(visible - 1);
        } else {
            self.side = 0;
        }
    }

    fn follow_ending(&mut self, tally: &sides::Tally) {
        let (height, _) = tally.layout();
        self.height = height;
        if let Some(new) = &tally.tab {
            if let Some((mode, mut held)) = self.held_back.take() {
                held.appear = new.appear;
                held.icon_in = new.icon;
                held.swell = new.wiggle;
                held.place = new.place;
                self.sides.insert(1, (mode, held));
            }
            if let Some((_, tab)) = self
                .sides
                .iter_mut()
                .find(|(mode, _)| *mode == AreaMode::BSide)
            {
                tab.appear = new.appear;
                tab.icon_in = new.icon;
                tab.swell = new.wiggle;
                tab.place = new.place;
                if new.is_special {
                    tab.faded = 0.0;
                }
            }
        }
    }

    fn update_ending(&mut self, file: &Option<(Slot, SaveData)>, tally: &sides::Tally) {
        self.drawer.update(0.25);
        self.wiggler.update();
        self.age += DELTA;
        if self.sides.is_empty() || file.is_none() {
            return;
        }
        let chosen = self.side;
        let count = self.sides.len() + usize::from(self.held_back.is_some());
        for (index, (_, tab)) in self.sides.iter_mut().enumerate() {
            approach(&mut tab.pop, flag(index == chosen), DELTA * 4.0);
            approach(&mut tab.faded, flag(index != chosen), DELTA * 4.0);
            if tab.appear >= 1.0 && tab.icon_in >= 1.0 {
                approach(&mut tab.place, row_place(index, count), DELTA * 4.0);
            }
        }
        let targets = ending_stat_places(self.area, tally);
        let follow = 1.0 - 0.001_f32.powf(DELTA);
        for (at, target) in self.stats.iter_mut().zip(targets) {
            if let Some(target) = target {
                *at = lerp(*at, target, follow);
            }
        }
    }
}

fn ending_stat_places(area: AreaKey, tally: &sides::Tally) -> [Option<Vec2>; 3] {
    if CHAPTERS[area.id].interlude {
        return [None; 3];
    }
    let has_heart = tally.heart.visible;
    let has_berries = tally.berries.visible;
    let has_deaths = tally.deaths.visible;
    let x = if has_heart { 120.0 } else { 0.0 };
    let y = if has_berries && has_deaths { 40.0 } else { 0.0 };
    let heart_x = if has_berries || has_deaths {
        -120.0
    } else {
        0.0
    };
    [
        has_heart.then_some(vec2(heart_x, 0.0)),
        has_berries.then_some(vec2(x, -y)),
        has_deaths.then_some(vec2(x, y)),
    ]
}

pub(super) fn draw_tally_stats(
    panel: &Panel,
    canvas: &mut Canvas<'_>,
    tally: &sides::Tally,
    center: Vec2,
) {
    let art = canvas.art;
    let area = tally.area;
    if tally.heart.visible {
        let heart = &tally.heart;
        let at = center + panel.stats[0];
        canvas.stamp(Stamp {
            color: BLACK,
            ..Stamp::new(art.picture("gui:collectables/heartgem/0/spin00"), at)
        });
        let (prefix, frame) = heart.image();
        let name = format!("gui:{prefix}{frame:02}");
        let position = at + from_point(heart.offset);
        canvas.stamp(Stamp {
            position,
            rotation: (heart.turn * 30.0).to_radians(),
            scale: from_point(heart.scale),
            alpha: heart.alpha,
            ..Stamp::new(art.picture(&name), position)
        });
    }
    let berry = match area.mode {
        AreaMode::Normal => "gui:collectables/strawberry",
        _ => "gui:collectables/goldberry",
    };
    let skull = match area.mode {
        _ if area.id == MAX_AREA => "gui:collectables/skullgold",
        AreaMode::Normal => "gui:collectables/skullblue",
        AreaMode::BSide => "gui:collectables/skullred",
        AreaMode::CSide => "gui:collectables/skullgold",
    };
    for (counter, icon, place, way, swell) in [
        (&tally.berries, berry, panel.stats[1], 1.0, 0.0),
        (&tally.deaths, skull, panel.stats[2], -1.0, tally.skull),
    ] {
        if !counter.visible {
            continue;
        }
        let amount = counter.amount.to_string();
        let out_of = counter
            .out_of
            .map_or(String::new(), |total| format!("/{total}"));
        let width = canvas.counter_width(&amount, &out_of);
        let at = center + place + vec2(-width / 2.0, 0.0);
        draw_lively_counter(canvas, icon, at, &amount, &out_of, counter, way, swell);
    }
}

fn draw_lively_counter(
    canvas: &mut Canvas<'_>,
    icon: &str,
    position: Vec2,
    amount: &str,
    out_of: &str,
    counter: &sides::Counter,
    way: f32,
    swell: f32,
) {
    let cross = canvas.art.picture("gui:x");
    let numbers = position + vec2(64.0 + cross.size.x, 0.0);
    let color = if counter.flashes && canvas.time % 0.1 > 0.05 {
        hex(0xFF5E76)
    } else {
        WHITE
    };
    let scale = 1.0 + swell * 0.2;
    canvas.stamp(Stamp {
        scale: vec2(scale, scale),
        ..Stamp::new(canvas.art.picture(icon), position + vec2(30.0, 0.0))
    });
    canvas.stamp(Stamp {
        color,
        ..Stamp::new(
            cross,
            position + vec2(62.0 + cross.size.x * 0.5, 2.0),
        )
    });
    let ink = Ink::outlined(color).justify(0.0, 0.5);
    canvas.text(
        amount,
        numbers + vec2(0.0, counter.jump * way * 18.0),
        ink,
    );
    if !out_of.is_empty() {
        let after = numbers + vec2(canvas.art.width(amount), 0.0);
        let ink = Ink::outlined(Color::LIGHT_GRAY).justify(0.0, 0.5);
        canvas.text(out_of, after, ink);
    }
}

impl Menu {
    /// The level has already written the save. Keep its session for the tally.
    pub fn show_ending(
        &mut self,
        slot: Slot,
        save: SaveData,
        outcome: Outcome,
        presentation_seed: i32,
    ) -> Result<(), (String, SaveData)> {
        let (ending, steps) = match EndingView::open(self, &save, outcome, presentation_seed) {
            Ok(opened) => opened,
            Err(error) => return Err((error, save)),
        };
        self.reopen(Screen::Panel);
        self.actions.clear();
        self.counting = None;
        self.wipe = None;
        self.file = Some((slot, save));
        self.ending = Some(ending);
        self.apply_ending_steps(steps);
        Ok(())
    }

    /// Returns whether the panel is the menu's again from now on.
    pub(super) fn tick_ending(&mut self, press: &Press, input: &Input) -> bool {
        let mut ending = self.ending.take().expect("the ending is running");
        let console = self.art.console.clone();
        ending.input.update(&ending_controls(input));
        let aim = ending.input.aim();
        let press = sides::Press {
            confirm: press.confirm,
            skip: press.pause,
            aim: (aim.x, aim.y),
        };
        let was_panel = matches!(ending.way.view(), View::Panel(_));
        let steps = {
            let save = self.save();
            ending
                .way
                .tick(press, save, &mut console.settings.borrow_mut())
        };
        ending.update();

        let opens_panel = !was_panel && matches!(ending.way.view(), View::Panel(_));
        if opens_panel {
            match self.build_ending_panel() {
                Ok(panel) => {
                    self.panel = panel;
                    self.panel.drawer = Drawer {
                        open: true,
                        wait: 0,
                        progress: 1.0,
                    };
                    let area = self.save().last_area.id;
                    self.mountain.select(&self.art.mountain, area, true);
                    // The map takes this snow over. Only its flakes fade out
                    // there, while the haze over all of it stays.
                    self.mountain.follow_snow(ending.snow.clone());
                }
                Err(error) => {
                    // Abandon the whole presentation, including work queued by
                    // this tick and earlier ticks. The host retires its sounds.
                    drop(ending);
                    self.ending = None;
                    self.ending_steps.clear();
                    self.counting = None;
                    if consumes_finished_session(self.save()) {
                        self.save_mut().current_session = None;
                    }
                    self.actions.push(Action::EndingError(error));
                    self.screen = Screen::Chapters;
                    self.busy = self.enter_chapters(Screen::Main);
                    return false;
                }
            }
        }

        match ending.way.view() {
            View::Panel(tally) => {
                self.panel.follow_ending(tally);
                self.panel.update_ending(&self.file, tally);
                let _ = self.chapters.update(&self.file, self.clock, false);
            }
            View::Loading(Some(card)) if ending.card != Some(card.text) => {
                let key = card.text;
                let name = self.art.file_name(&self.save().name).to_owned();
                if let Err(error) = ending.write_postcard(&self.art, key, &name) {
                    self.actions.push(Action::Error(error));
                }
            }
            _ => {}
        }
        if opens_panel && consumes_finished_session(self.save()) {
            self.save_mut().current_session = None;
        }
        self.ending = Some(ending);
        self.apply_ending_steps(steps);
        self.ending.is_none()
    }

    pub fn take_ending_steps(&mut self) -> Vec<Step> {
        std::mem::take(&mut self.ending_steps)
    }

    fn apply_ending_steps(&mut self, steps: Vec<Step>) {
        for step in steps {
            match step {
                Step::SaveFile => {
                    // The exit owner already wrote the file. This step still
                    // drives Homecoming's save-icon timing.
                }
                Step::SaveSettings => self.art.console.save(),
                Step::Arrive { advance } => self.arrive_from_ending(advance),
                Step::CollectFollowers | Step::Leave => {
                    unreachable!("the level handles these before the results")
                }
                step => self.ending_steps.push(step),
            }
        }
    }

    /// Builds the ordinary panel from pre-session records. The tally captured
    /// those records before this reset, so consumption happens only on success.
    fn build_ending_panel(&self) -> Result<Panel, String> {
        let art = self.art.clone();
        let save = self.save();
        let session = save.session();
        let area = session.area;
        let id = area.id;
        let old = if session.area.id == save.last_area.id {
            session.old_stats.as_ref().unwrap_or(&save.areas[id])
        } else {
            &save.areas[id]
        };
        let is_interlude = CHAPTERS[id].interlude;
        let earns_tab = area.mode == AreaMode::Normal
            && CHAPTERS[id].mode(AreaMode::BSide).is_some()
            && save.areas[id].cassette
            && !old.cassette;
        let mut panel = Panel::default();
        panel.area = area;
        for mode in AreaMode::ALL {
            let chapter = &CHAPTERS[id];
            if chapter.mode(mode).is_none() {
                continue;
            }
            panel.facts[mode as usize] =
                SideFacts::load(&self.content, AreaKey::new(id, mode))?;
            let shown = match mode {
                AreaMode::Normal => true,
                AreaMode::BSide => {
                    !is_interlude
                        && (old.cassette
                            || (save.debug_mode || save.cheat_mode)
                                && old.cassette == save.areas[id].cassette
                            || earns_tab)
                }
                AreaMode::CSide => {
                    !is_interlude && save.unlocked_modes() >= 3
                }
            };
            if !shown {
                continue;
            }
            let (key, icon) = match mode {
                AreaMode::Normal if is_interlude => ("file_begin", "gui:menu/play"),
                AreaMode::Normal => ("overworld_normal", "gui:menu/play"),
                AreaMode::BSide => ("overworld_remix", "gui:menu/remix"),
                AreaMode::CSide => ("overworld_remix2", "gui:menu/rmx2"),
            };
            let label = match mode {
                AreaMode::Normal => art.words(key).to_uppercase(),
                _ => art.words(key).to_owned(),
            };
            panel.sides.push((mode, Tab::new(label, icon)));
        }
        let selected = panel
            .sides
            .iter()
            .position(|(mode, _)| *mode == area.mode)
            .unwrap_or(0);
        panel.side = selected;
        let count = panel.sides.len();
        for (index, (_, tab)) in panel.sides.iter_mut().enumerate() {
            tab.place = row_place(index, count);
            tab.pop = flag(index == selected);
        }
        if earns_tab {
            panel.hold_back_ending(AreaMode::BSide);
        }
        let old_mode = &old.modes[area.mode as usize];
        panel.height = if old_mode.completed
            || old_mode.heart_gem
            || old_mode.deaths > 0 && area.mode != AreaMode::Normal
            || !old_mode.strawberries.is_empty()
        {
            540.0
        } else {
            300.0
        };
        panel.stats = arrange_stats_for(old_mode, area, panel.facts[0].total())
            .map(|at| at.unwrap_or(Vec2::ZERO));
        Ok(panel)
    }

    fn arrive_from_ending(&mut self, advance: bool) {
        let Some(ending) = self.ending.take() else {
            return;
        };
        let darkness = ending.way.darkness();
        self.wipe = (darkness > 0.0).then(|| Wipe::fade_in((1.0 - darkness).cbrt()));
        self.panel.held_back = None;
        for (_, tab) in &mut self.panel.sides {
            tab.appear = 1.0;
            tab.icon_in = 1.0;
            tab.swell = 0.0;
        }
        let area = self.save().last_area;
        self.chapters.icons[area.id].snap_to_panel();
        if advance {
            // The tally already waited before handing the panel back.
            self.chapters.advance = Some(pause(1.0));
        }
    }

}

impl MenuArt {
    fn file_name<'a>(&'a self, name: &'a str) -> &'a str {
        if self.can_write(name) {
            name
        } else {
            self.words("FILE_DEFAULT")
        }
    }

    /// SpeedrunTimerDisplay uses the English digits even on a translated screen.
    pub(crate) fn english_art(self: &Rc<Self>, content: &Content) -> Result<Rc<Self>, String> {
        let english = self.languages.select("english");
        if english.font_face == self.language.font_face && english.font_size == self.language.font_size
        {
            Ok(self.clone())
        } else {
            self.translate(content, "english").map(Rc::new)
        }
    }

    /// AreaComplete.Info also appears over Farewell's last photo. The slide
    /// moves the text and badge. The ending itself supplies any fade.
    pub(crate) fn draw_ending_clock(
        &self,
        image: &mut Image,
        digits: &MenuArt,
        save: &SaveData,
        chapter_time: &str,
        file_time: &str,
        ease: f32,
    ) {
        let clock = self.console.settings.borrow().speedrun_clock;
        if ease <= 0.0 || clock == SpeedrunClock::Off {
            return;
        }
        self.draw_version(image, save, ease);
        let away = 300.0 * (1.0 - cube_out(ease));
        let mut at = vec2(80.0 - away, 1000.0);
        match clock {
            SpeedrunClock::Chapter => draw_clock_time(image, digits, at, chapter_time, 1.0),
            SpeedrunClock::File => {
                at.y -= 16.0;
                draw_clock_time(image, digits, at, file_time, 1.0);
                let label = format!("{}:", self.words("OPTIONS_SPEEDRUN_CHAPTER"));
                let below = at + vec2(0.0, 40.0);
                let ink = Ink::outlined(WHITE).justify(0.0, 1.0).scale(0.6);
                self.draw_text(image, &label, below, ink);
                let after = below + vec2(self.width(&label) * 0.6 + 8.0, 0.0);
                draw_clock_time(image, digits, after, chapter_time, 0.6);
            }
            SpeedrunClock::Off => unreachable!(),
        }
    }

    /// The game's version at the bottom right, under the badge of assist or
    /// variant mode. Like the clock, it is for those who time their runs.
    /// `ease` is how far it has slid in.
    pub(crate) fn draw_version(&self, image: &mut Image, save: &SaveData, ease: f32) {
        let clock = self.console.settings.borrow().speedrun_clock;
        if ease <= 0.0 || clock == SpeedrunClock::Off {
            return;
        }
        let away = 300.0 * (1.0 - cube_out(ease));
        let mut at = vec2(1820.0 + away, 1020.0);
        let mut ink = Ink::outlined(WHITE).scale(0.5);
        if save.assist_mode || save.variant_mode {
            let badge = if save.assist_mode {
                "gui:cs_assistmode"
            } else {
                "gui:cs_variantmode"
            };
            at.y -= 32.0;
            stamp(
                image,
                &Stamp {
                    justify: vec2(0.5, 1.0),
                    scale: vec2(0.6, 0.6),
                    ..Stamp::new(self.picture(badge), at + vec2(0.0, -8.0))
                },
            );
            ink = ink.justify(0.5, 0.0);
        }
        self.draw_text(image, crate::save::GAME_VERSION, at, ink);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opening {
    Card(usize),
    Remix(usize),
    Summit,
}

fn opening(start: &Start, save: &SaveData) -> Option<Opening> {
    let Start::Chapter {
        area,
        checkpoint: None,
    } = start
    else {
        return None;
    };
    match (area.mode, area.id) {
        (AreaMode::Normal, id @ 1..=6) if save.debug_mode || !save.mode_stats(*area).completed => {
            Some(Opening::Card(id))
        }
        (AreaMode::BSide, id @ (1..=7 | 9)) => Some(Opening::Remix(id)),
        (AreaMode::Normal, 7) => Some(Opening::Summit),
        _ => None,
    }
}

fn chapter_card(id: usize) -> sides::Postcard {
    const CARDS: [(&str, &str, &str); 6] = [
        (
            "postcard_area_1",
            "event:/ui/main/postcard_ch1_in",
            "event:/ui/main/postcard_ch1_out",
        ),
        (
            "postcard_area_2",
            "event:/ui/main/postcard_ch2_in",
            "event:/ui/main/postcard_ch2_out",
        ),
        (
            "postcard_area_3",
            "event:/ui/main/postcard_ch3_in",
            "event:/ui/main/postcard_ch3_out",
        ),
        (
            "postcard_area_4",
            "event:/ui/main/postcard_ch4_in",
            "event:/ui/main/postcard_ch4_out",
        ),
        (
            "postcard_area_5",
            "event:/ui/main/postcard_ch5_in",
            "event:/ui/main/postcard_ch5_out",
        ),
        (
            "postcard_area_6",
            "event:/ui/main/postcard_ch6_in",
            "event:/ui/main/postcard_ch6_out",
        ),
    ];
    let (key, enter, leave) = CARDS[id - 1];
    sides::Postcard::new(key, enter, leave)
}

/// Runs only in the EnterLevel scene. Prologue and Core own their vignettes in Level.
pub struct ChapterEntry {
    elapsed: f32,
    screen: EntryScreen,
}

enum EntryScreen {
    Card(sides::Postcard, Picture),
    CardFinished,
    Remix {
        title: String,
        by: String,
        artist: &'static str,
    },
    Summit {
        backdrop: Backdrop,
        mirrored: bool,
        wipe: Option<sides::Wipe>,
    },
}

impl ChapterEntry {
    pub fn open(
        content: &Content,
        art: &MenuArt,
        launch: &Launch,
    ) -> Result<Option<Self>, String> {
        let screen = match opening(&launch.start, &launch.save) {
            None => return Ok(None),
            Some(Opening::Card(id)) => {
                let card = chapter_card(id);
                let name = art.file_name(&launch.save.name);
                let picture = render_postcard(art, art.picture("gui:postcard"), card.text, name)?;
                EntryScreen::Card(card, picture)
            }
            Some(Opening::Remix(id)) => {
                let key = area_name(id);
                EntryScreen::Remix {
                    title: format!("{} {}", art.words(key), art.words(&format!("{key}_remix"))),
                    by: format!("{} ", art.words("remix_by")),
                    artist: REMIXERS[if id == 9 { 7 } else { id - 1 }],
                }
            }
            Some(Opening::Summit) => EntryScreen::Summit {
                backdrop: Backdrop::named(content, "SummitIntro")?,
                mirrored: launch.save.assists.mirror_mode,
                wipe: None,
            },
        };
        Ok(Some(Self {
            elapsed: 0.0,
            screen,
        }))
    }

    /// True holds the passage. B-side titles run during the passage's existing wait.
    pub fn update(&mut self, input: &Input, steps: &mut Vec<Step>) -> bool {
        let first = self.elapsed == 0.0;
        self.elapsed += DELTA;
        let confirm = input.pressed.has(Button::Confirm);
        match &mut self.screen {
            EntryScreen::Card(card, _) => {
                // LevelEnter asks for its second of black in the first tick,
                // waits from the second on, and adds the card a tick before
                // the card's own routine begins, in the 63rd.
                if self.elapsed > 1.0 + 2.5 * DELTA && card.update(confirm, steps) {
                    self.screen = EntryScreen::CardFinished;
                }
                true
            }
            EntryScreen::CardFinished => false,
            EntryScreen::Remix { .. } => {
                if first {
                    steps.push(Step::Sound("event:/ui/main/bside_intro_text"));
                }
                false
            }
            EntryScreen::Summit { backdrop, wipe, .. } => {
                if first {
                    let audio = CHAPTERS[7].mode(AreaMode::Normal).unwrap().audio;
                    steps.push(Step::Music(audio.music.event));
                    steps.push(Step::Ambience(audio.ambience.map(|track| track.event)));
                }
                backdrop.update();
                if let Some(wipe) = wipe {
                    return !wipe.update();
                }
                if confirm || self.elapsed >= 7.5 + 0.2 {
                    *wipe = Some(sides::Wipe::new(false, 0.5));
                }
                true
            }
        }
    }

    pub fn draw(&self, art: &MenuArt, frame: &mut Frame) {
        if matches!(&self.screen, EntryScreen::Card(card, _) if !card.visible) {
            return;
        }
        let mut canvas = Canvas {
            art,
            image: blank(),
            time: self.elapsed,
        };
        match &self.screen {
            EntryScreen::CardFinished => return,
            EntryScreen::Card(card, picture) => draw_card(&mut canvas, card, picture),
            EntryScreen::Remix { title, by, artist } => {
                for (i, line) in [title.as_str(), by.as_str(), art.words("remix_album")]
                    .into_iter()
                    .enumerate()
                {
                    let time = self.elapsed - 0.2 * i as f32;
                    let outgoing = time > 2.45;
                    let alpha = if outgoing { 3.45 - time } else { time }.clamp(0.0, 1.0);
                    let offset = (1.0 - alpha).powi(3) * if outgoing { 32.0 } else { -32.0 };
                    let at = vec2(60.0 + self.elapsed * 32.0 + offset, 800.0 + i as f32 * 60.0);
                    let ink = Ink::plain(WHITE, alpha).justify(0.0, 0.0);
                    canvas.text(line, at, ink);
                    if i == 1 {
                        let after = at + vec2(art.width(by), 0.0);
                        if *artist == SEIJI {
                            canvas.stamp(Stamp {
                                justify: Vec2::ZERO,
                                alpha,
                                ..Stamp::new(art.picture(SEIJI), after + vec2(0.0, 8.0))
                            });
                        } else {
                            canvas.text(artist, after, ink);
                        }
                    }
                }
            }
            EntryScreen::Summit {
                backdrop,
                mirrored,
                wipe,
            } => {
                let p = (self.elapsed / 7.5).min(1.0);
                let scroll = lerp(
                    backdrop.start,
                    backdrop.center,
                    crate::runtime::ease::sine_out(p),
                ) * -1.0;
                backdrop.draw(&mut canvas, scroll, *mirrored, &mut |_, _| {});
                canvas.cover(BLACK, 1.0 - 2.0 * p);
                if let Some(wipe) = wipe {
                    let percent = wipe.progress;
                    for (y, row) in canvas.image.rgba.chunks_exact_mut(CANVAS.0 * 4).enumerate() {
                        // MountainWipe raises a triangle with its base ten HUD pixels past each edge.
                        let middle = CANVAS.0 / 2;
                        let base = middle as f32 + 10.0 * CANVAS.0 as f32 / SCREEN.x;
                        let half = (((y as f32 / CANVAS.1 as f32 + 2.0 * percent - 1.0) * base)
                            as usize)
                            .min(middle);
                        for pixel in
                            row[(middle - half) * 4..(middle + half) * 4].chunks_exact_mut(4)
                        {
                            pixel.copy_from_slice(&[0, 0, 0, 255]);
                        }
                    }
                }
            }
        }
        canvas.put(frame);
    }
}

#[cfg(test)]
mod ending_tests {
    use super::*;
    use crate::dialog::Languages;
    use crate::save::{LevelTimer, SaveStore, TheoSisterNames};
    use std::fs;
    use std::path::{Path, PathBuf};

    const FACTS: MapFacts<'_> = MapFacts {
        start_level: "1",
        strawberries: 0,
    };

    fn save(area: AreaKey) -> SaveData {
        let mut save = SaveData::new(
            "Madeline",
            TheoSisterNames {
                usual: "Alex",
                alternate: "Maddy",
            },
        );
        save.begin_session(area, None, FACTS).unwrap();
        save
    }

    fn press(held: &[Button], stick: (i16, i16)) -> Input {
        let mut input = Input {
            stick,
            ..Input::default()
        };
        for button in held {
            input.held.insert(*button);
            input.pressed.insert(*button);
        }
        input
    }

    #[test]
    fn chapter_entry_selection_respects_history_and_launch_source() {
        let mut file = save(AreaKey::new(1, AreaMode::Normal));
        assert_eq!(opening(&Start::Resume, &file), None);
        for id in 0..=10 {
            for mode in AreaMode::ALL {
                let area = AreaKey::new(id, mode);
                if CHAPTERS[id].mode(mode).is_none() {
                    continue;
                }
                let fresh = Start::Chapter {
                    area,
                    checkpoint: None,
                };
                let expected = match (id, mode) {
                    (1..=6, AreaMode::Normal) => Some(Opening::Card(id)),
                    (7, AreaMode::Normal) => Some(Opening::Summit),
                    (_, AreaMode::BSide) => Some(Opening::Remix(id)),
                    _ => None,
                };
                assert_eq!(opening(&fresh, &file), expected);
                let checkpoint = Start::Chapter {
                    area,
                    checkpoint: Some("middle".into()),
                };
                assert_eq!(opening(&checkpoint, &file), None);
            }
        }
        let fresh = Start::Chapter {
            area: AreaKey::new(1, AreaMode::Normal),
            checkpoint: None,
        };
        file.areas[1].modes[0].completed = true;
        assert_eq!(opening(&fresh, &file), None);
        file.debug_mode = true;
        assert_eq!(opening(&fresh, &file), Some(Opening::Card(1)));
    }

    #[test]
    fn postcard_waits_for_confirm_and_emits_the_chapter_pair_once() {
        for id in 1..=6 {
            let mut card = chapter_card(id);
            let mut steps = Vec::new();
            for tick in 0..180 {
                assert!(!card.update(tick == 20, &mut steps));
            }
            assert!(card.visible && card.button >= 1.0);
            assert!(!card.update(true, &mut steps));
            assert!((0..150).any(|_| card.update(false, &mut steps)));
            let [
                Step::Sound(enter),
                Step::Sound("event:/ui/main/button_lowkey"),
                Step::Sound(leave),
            ] = steps.as_slice()
            else {
                panic!("{steps:?}")
            };
            assert_eq!(*enter, format!("event:/ui/main/postcard_ch{id}_in"));
            assert_eq!(*leave, format!("event:/ui/main/postcard_ch{id}_out"));
        }
    }

    #[test]
    fn chapter_roll_routes_sound_by_area_in_both_directions() {
        for (from, ms) in [400, 600, 700, 700, 700, 700, 700, 1000, 600, 1000]
            .into_iter()
            .enumerate()
        {
            for (a, b, way) in [(from, from + 1, "forward"), (from + 1, from, "back")] {
                assert_eq!(
                    whoosh(a, b).unwrap(),
                    format!("event:/ui/world_map/whoosh/{ms}ms_{way}")
                );
            }
            assert!(whoosh(from, from).is_none());
        }
    }

    #[test]
    #[ignore = "needs a Celeste install in CELESTE_GAME"]
    fn real_chapter_entries_draw_and_the_summit_accepts_an_early_wipe() {
        let content = content();
        let languages = Languages::load(&content.root().join("Dialog")).unwrap();
        let art = MenuArt::load(&content, languages.select("english")).unwrap();
        for (mode, ids) in [
            (AreaMode::Normal, &[1, 2, 3, 4, 5, 6, 7][..]),
            (AreaMode::BSide, &[1, 2, 3, 4, 5, 6, 7, 9][..]),
        ] {
            for &id in ids {
                let area = AreaKey::new(id, mode);
                let mut launch = Launch {
                    slot: Slot::First,
                    save: save(area),
                    start: Start::Resume,
                };
                assert!(
                    ChapterEntry::open(&content, &art, &launch)
                        .unwrap()
                        .is_none()
                );
                launch.start = Start::Chapter {
                    area,
                    checkpoint: Some("middle".into()),
                };
                assert!(
                    ChapterEntry::open(&content, &art, &launch)
                        .unwrap()
                        .is_none()
                );
                launch.start = Start::Chapter {
                    area,
                    checkpoint: None,
                };
                let mut entry = ChapterEntry::open(&content, &art, &launch)
                    .unwrap()
                    .unwrap();
                let mut steps = Vec::new();
                for _ in 0..120 {
                    entry.update(&Input::default(), &mut steps);
                }
                let mut frame = Frame::default();
                entry.draw(&art, &mut frame);
                assert!(
                    frame
                        .hud()
                        .rgba
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .any(|[r, g, b, a]| *a > 0 && (*r > 0 || *g > 0 || *b > 0)),
                    "{area:?}"
                );
                if mode == AreaMode::BSide {
                    assert_eq!(steps, [Step::Sound("event:/ui/main/bside_intro_text")]);
                } else if id == 7 {
                    assert!(entry.update(&press(&[Button::Confirm], (0, 0)), &mut steps));
                    assert!((0..32).any(|_| !entry.update(&Input::default(), &mut steps)));
                }
            }
        }
    }

    #[test]
    #[ignore = "needs a Celeste install in CELESTE_GAME"]
    fn the_version_shows_at_the_bottom_right_to_those_with_a_clock() {
        let content = content();
        let languages = Languages::load(&content.root().join("Dialog")).unwrap();
        let art = MenuArt::load(&content, languages.select("english")).unwrap();
        let file = save(AreaKey::new(8, AreaMode::Normal));
        let lit = |ease: f32| -> Vec<(usize, usize)> {
            let mut image = blank();
            art.draw_version(&mut image, &file, ease);
            let pixels = image.rgba.as_chunks::<4>().0.iter().enumerate();
            let lit = pixels.filter(|(_, pixel)| pixel[3] > 0);
            lit.map(|(index, _)| (index % CANVAS.0, index / CANVAS.0)).collect()
        };
        art.console.settings.borrow_mut().speedrun_clock = SpeedrunClock::Off;
        assert!(lit(1.0).is_empty());
        art.console.settings.borrow_mut().speedrun_clock = SpeedrunClock::File;
        assert!(lit(0.0).is_empty());
        let places = lit(1.0);
        let (x, y) = (1820 * CANVAS.0 / 1920, 1020 * CANVAS.1 / 1080);
        assert!(places.len() > 200, "{}", places.len());
        assert!(places.iter().all(|at| at.0.abs_diff(x) < 100 && at.1.abs_diff(y) < 40));
    }

    #[test]
    #[ignore = "needs a Celeste install in CELESTE_GAME"]
    fn real_hud_leaves_off_empty_and_draws_each_clock_and_berry() {
        let content = content();
        let languages = Languages::load(&content.root().join("Dialog")).unwrap();
        let art = Rc::new(MenuArt::load(&content, languages.select("english")).unwrap());
        let mut file = save(AreaKey::new(1, AreaMode::Normal));
        let mut hud = LiveHud::new(&art, &content, &file).unwrap();
        let mut frame = Frame::default();
        for mode in [
            SpeedrunClock::Off,
            SpeedrunClock::Chapter,
            SpeedrunClock::File,
        ] {
            art.console.settings.borrow_mut().speedrun_clock = mode;
            for _ in 0..16 {
                hud.update(&file, false, None);
            }
            frame.clear([0, 0, 0, 255]);
            hud.draw(&mut frame, &art, &file);
            if mode == SpeedrunClock::Off {
                assert!(frame.with_hud().is_none());
            } else {
                let pixels = frame.hud().rgba.as_chunks::<4>().0;
                let lit = |row: usize| {
                    pixels[row * 1920..(row + 32) * 1920]
                        .iter()
                        .any(|p| p[0] > 100 && p[3] > 0)
                };
                assert!(lit(68));
                assert_eq!(lit(111), mode == SpeedrunClock::File);
            }
        }
        art.console.settings.borrow_mut().speedrun_clock = SpeedrunClock::Off;
        file.total_strawberries += 1;
        assert_eq!(
            (0..90)
                .filter_map(|_| hud.update(&file, false, None))
                .collect::<Vec<_>>(),
            ["event:/ui/game/increment_strawberry"]
        );
        frame.clear([0, 0, 0, 255]);
        hud.draw(&mut frame, &art, &file);
        assert!(
            frame
                .hud()
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .any(|p| p[0] > p[1] && p[3] > 0)
        );
    }

    #[test]
    #[ignore = "needs a Celeste install in CELESTE_GAME"]
    fn only_core_and_farewell_reveals_play_the_delayed_icon_cue() {
        let folder = TestFolder::new("unlock-icon");
        let mut menu = menu(content(), SaveStore::new(&folder.0));
        for next in [1, 9, 10] {
            let mut file = save(AreaKey::new(next - 1, AreaMode::Normal));
            file.unlocked_areas = next as i32;
            menu.reopen(Screen::Chapters);
            menu.file = Some((Slot::First, file));
            menu.advance_chapter(0);
            let mut icons = Vec::new();
            for tick in 1..=60 {
                for action in menu.tick(&Input::default()) {
                    if matches!(
                        action,
                        Action::Sound("event:/ui/postgame/unlock_newchapter_icon")
                    ) {
                        icons.push(tick);
                    }
                }
            }
            assert_eq!(
                icons,
                match next {
                    9 => vec![30],
                    10 => vec![45],
                    _ => Vec::new(),
                }
            );
        }
    }

    struct TestFolder(PathBuf);

    impl TestFolder {
        fn new(name: &str) -> Self {
            use std::sync::atomic::{AtomicU64, Ordering};
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let unique = NEXT.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!(
                "strawberry-ending-recovery-{name}-{}-{unique}",
                std::process::id()
            ));
            assert!(!root.exists(), "test folder already exists: {root:?}");
            fs::create_dir(&root).unwrap();
            Self(root)
        }
    }

    impl Drop for TestFolder {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    fn content() -> Content {
        let game = std::env::var_os("CELESTE_GAME").expect("CELESTE_GAME is not set");
        Content::open(Path::new(&game)).unwrap()
    }

    fn menu(content: Content, store: SaveStore) -> Menu {
        let languages = Languages::load(&content.root().join("Dialog")).unwrap();
        let art = MenuArt::load(&content, languages.select("english")).unwrap();
        let settings = Settings::new(settings::Host {
            display: (1920, 1080),
            translate: &|key| key,
        });
        let art = art.with_console(Rc::new(Console::new(settings, None)));
        Menu::new(Rc::new(art), content, store)
    }

    #[test]
    #[cfg(unix)]
    #[ignore = "needs a Celeste install in CELESTE_GAME"]
    fn failed_ending_panel_clears_presentation_steps_and_finished_session() {
        let folder = TestFolder::new("panel-failure");
        let original = content();
        let content_root = folder.0.join("content");
        let maps = content_root.join("Maps");
        fs::create_dir(&content_root).unwrap();
        fs::create_dir(&maps).unwrap();
        for name in ["Graphics", "Dialog"] {
            std::os::unix::fs::symlink(original.root().join(name), content_root.join(name))
                .unwrap();
        }

        // Opening this completed C-side reads its map and the Normal map. The
        // later panel reads Normal, B-side and C-side in order. Omit only the
        // B-side map, leaving every other supplied asset untouched and linked.
        let area = AreaKey::new(1, AreaMode::CSide);
        let missing = format!(
            "{}.bin",
            CHAPTERS[area.id].mode(AreaMode::BSide).unwrap().path
        );
        for entry in fs::read_dir(original.root().join("Maps")).unwrap() {
            let path = entry.unwrap().path();
            if path.file_name().unwrap() == missing.as_str() {
                continue;
            }
            std::os::unix::fs::symlink(&path, maps.join(path.file_name().unwrap())).unwrap();
        }
        assert!(!maps.join(&missing).exists());
        let content = Content::open(&content_root).unwrap();
        let store = SaveStore::new(&folder.0);
        let mut menu = menu(content, store.clone());
        // Sixteen hearts make the C-side visible to the panel. Mark variants
        // already unlocked so this control does not detour through a postcard.
        menu.art.console.settings.borrow_mut().variants_unlocked = true;
        let mut save = save(area);
        for (id, mode) in (1..=7)
            .flat_map(|id| (0..3).map(move |mode| (id, mode)))
            .filter(|other| *other != (area.id, area.mode as usize))
            .take(16)
        {
            save.areas[id].modes[mode].heart_gem = true;
        }
        assert_eq!(save.unlocked_modes(), 3);
        save.complete_area(&mut LevelTimer::default(), [], FACTS);
        assert!(save.current_session.is_some());
        assert_eq!(save.last_area, area);
        assert_eq!(save.unlocked_areas, 2);
        assert!(consumes_finished_session(&save));
        menu.show_ending(Slot::First, save, Outcome::Completed, 7).unwrap();
        assert!(menu.ending.is_some());
        assert!(menu.save().current_session.is_some());
        #[cfg(feature = "save-proof")]
        assert_eq!(store.save_call_count(), 0);
        assert!(!folder.0.join("Saves").exists());
        assert!(!folder.0.join("Backups").exists());

        // The opening completion steps are real presentation work. The host
        // drains them after every menu tick, just as Application::tick_menu does.
        let opening = menu.take_ending_steps();
        assert!(opening.contains(&Step::Music("event:/music/menu/complete_bside")));
        assert!(opening.contains(&Step::Ambience(None)));

        // Use the established real-route input cadence: periodic fresh Confirm
        // presses are ignored until the picture is ready, then leave it. Drain
        // every tick exactly as Application::tick_menu does.
        let mut actions = Vec::new();
        let mut recovered = false;
        let mut saw_picture = false;
        let mut saw_loading = false;
        for tick in 0..1200 {
            saw_picture |= matches!(
                menu.ending.as_ref().map(EndingView::view),
                Some(View::Picture(_))
            );
            saw_loading |= matches!(
                menu.ending.as_ref().map(EndingView::view),
                Some(View::Loading(_))
            );
            let mut input = Input::default();
            if tick % 50 == 49 {
                input.held.insert(Button::Confirm);
                input.pressed.insert(Button::Confirm);
            }
            actions = menu.tick(&input);
            let drained = menu.take_ending_steps();
            if actions
                .iter()
                .any(|action| matches!(action, Action::EndingError(_)))
            {
                assert!(
                    drained.is_empty(),
                    "the host received abandoned presentation steps: {drained:?}"
                );
                recovered = true;
                break;
            }
        }
        assert!(saw_picture, "the real ending did not show its completion picture");
        assert!(saw_loading, "the real ending did not reach loading");
        assert!(recovered, "the missing B-side map did not fail panel construction");
        let error = actions
            .iter()
            .find_map(|action| match action {
                Action::EndingError(error) => Some(error),
                _ => None,
            })
            .unwrap();
        assert!(
            error.contains("cannot read") && error.contains(&missing),
            "panel construction failed for an unexpected reason: {error}"
        );
        assert_eq!(menu.screen, Screen::Chapters);
        assert!(menu.ending.is_none());
        assert!(menu.ending_steps.is_empty());
        assert!(menu.take_ending_steps().is_empty());
        assert!(menu.save().current_session.is_none());
        assert!(menu.counting.is_none());
        assert!(menu.chapters.advance.is_none());
        #[cfg(feature = "save-proof")]
        assert_eq!(store.save_call_count(), 0);
        assert!(!folder.0.join("Saves").exists());
        assert!(!folder.0.join("Backups").exists());

        // The next ordinary chapter-select tick must not replay abandoned work.
        menu.actions.clear();
        menu.busy = 0;
        menu.wipe = None;
        menu.chapters.wait = 0.0;
        let before = menu.save().last_area.id;
        let actions = menu.tick(&press(&[Button::Right], (0, 0)));
        assert_eq!(menu.save().last_area.id, before + 1);
        assert!(actions.iter().any(|action| matches!(
            action,
            Action::Sound("event:/ui/world_map/icon/roll_right")
        )));
        assert!(menu.take_ending_steps().is_empty());
        #[cfg(feature = "save-proof")]
        assert_eq!(store.save_call_count(), 0);
        assert!(!folder.0.join("Saves").exists());
        assert!(!folder.0.join("Backups").exists());
    }

    #[test]
    fn snow_subtexture_clamps_to_the_trimmed_clip_and_keeps_its_offset() {
        let sprite = Sprite {
            name: "snow".into(),
            source: 0,
            clip: Rect {
                x: 0,
                y: 0,
                width: 134,
                height: 126,
            },
            draw_offset: (59, 68),
            width: 256,
            height: 256,
        };
        let texture = Image {
            width: 134,
            height: 126,
            rgba: vec![0; 134 * 126 * 4],
        };
        let (image, offset) = subtexture(&sprite, &texture, 1, 1, 254, 254).unwrap();
        assert_eq!((image.width, image.height), (134, 126));
        assert_eq!(offset, vec2(58.0, 67.0));
    }

    fn aim(input: &Input, state: &mut PlayerInput) -> (f32, f32) {
        state.update(&ending_controls(input));
        let aim = state.aim();
        (aim.x, aim.y)
    }

    fn push(input: &Input, state: &mut PlayerInput) -> Point {
        sides::aim_target(aim(input, state))
    }

    #[test]
    fn ending_aim_uses_menu_directions_and_clamps_the_stick() {
        let mut state = PlayerInput::default();
        assert_eq!(aim(&press(&[Button::Right], (0, 0)), &mut state), (1.0, 0.0));
        assert_eq!(aim(&press(&[Button::Up], (0, 0)), &mut state), (0.0, -1.0));

        // CompleteRenderer normalizes the combined vector, not each axis.
        let diagonal = push(&press(&[Button::Right, Button::Down], (0, 0)), &mut state);
        let component = 200.0 * std::f32::consts::FRAC_1_SQRT_2;
        assert!((diagonal.x - component).abs() < 1e-4);
        assert!((diagonal.y - component).abs() < 1e-4);

        // Binding.Axis returns a held keyboard direction before reading the
        // controller, so digital input is not added to a full stick.
        assert_eq!(
            aim(&press(&[Button::Right], (i16::MAX, i16::MIN)), &mut state),
            (1.0, -1.0)
        );
        assert_eq!(aim(&press(&[], (0, 0)), &mut state), (0.0, 0.0));

        // The application converts once before Menu::tick. A second conversion
        // strips the gameplay direction and is not a valid input path.
        let converted = press(&[Button::MenuRight], (0, 0)).for_menus();
        assert_eq!(aim(&converted, &mut state), (1.0, 0.0));
    }

    #[test]
    fn ending_aim_preserves_opposing_direction_history_and_the_radial_dead_zone() {
        let mut state = PlayerInput::default();
        assert_eq!(aim(&press(&[Button::Right], (0, 0)), &mut state), (1.0, 0.0));

        // TakeNewer reverses a previously positive axis on the first overlap.
        assert_eq!(
            aim(&press(&[Button::Left, Button::Right], (0, 0)), &mut state),
            (-1.0, 0.0)
        );
        // Holding the same overlap keeps the newer negative direction; it does
        // not alternate merely because another tick elapsed.
        assert_eq!(
            aim(&press(&[Button::Left, Button::Right], (0, 0)), &mut state),
            (-1.0, 0.0)
        );
        assert_eq!(aim(&press(&[], (0, 0)), &mut state), (0.0, 0.0));

        // The controller's own dead zone stretches what is left, and the original
        // joystick then clears the whole vector below length 0.25.
        let below = i16::MAX / 7 * 3 - 600;
        assert_eq!(aim(&press(&[], (below, 0)), &mut state), (0.0, 0.0));
        let above = i16::MAX / 7 * 3 + 600;
        let aim = aim(&press(&[], (above, 0)), &mut state);
        assert!(aim.0 > 0.25 && aim.1 == 0.0);
    }

    #[test]
    fn side_classification_is_limited_to_covered_areas() {
        use crate::gameplay::Exit;

        for (id, chapter) in CHAPTERS.iter().enumerate() {
            for mode in [AreaMode::Normal, AreaMode::BSide, AreaMode::CSide] {
                if chapter.mode(mode).is_none() {
                    continue;
                }
                let area = AreaKey::new(id, mode);
                let mut save = save(area);
                let side_or_core = mode != AreaMode::Normal || id == 9;
                assert_eq!(
                    Exit::GiveUp.presentation(save.session()),
                    side_or_core.then_some(Outcome::GaveUp),
                    "{area:?}"
                );
                assert_eq!(Exit::SaveAndQuit.presentation(save.session()), None, "{area:?}");
                save.complete_area(&mut LevelTimer::default(), [], FACTS);
                let ordinary = mode != AreaMode::Normal || !matches!(id, 0 | 7 | 8 | 10);
                assert_eq!(
                    Exit::Completed.presentation(save.session()),
                    ordinary.then_some(Outcome::Completed),
                    "{area:?}"
                );
            }
        }
    }

    fn assert_results_drawn(menu: &Menu) {
        let mut frame = Frame::default();
        menu.draw(&mut frame);
        let picture = frame.with_hud().unwrap();
        let pixels = picture.rgba.as_chunks::<4>().0;
        let colored = pixels.iter().filter(|[r, g, b, _]| r != g || g != b).count();
        assert!(colored > pixels.len() / 100, "blank results for {:?}", menu.save().last_area);
    }

    #[test]
    #[ignore = "needs a Celeste install in CELESTE_GAME"]
    fn ordinary_chapters_draw_their_complete_screen_layers() {
        let folder = TestFolder::new("pictures");
        let mut menu = menu(content(), SaveStore::new(&folder.0));
        // CompleteScreens.xml in chapter order. Reflection reuses frames.
        let layers = [(14, 14), (11, 11), (10, 10), (9, 9), (17, 17), (11, 127)];
        for (index, (images, frames)) in layers.into_iter().enumerate() {
            let area = AreaKey::new(index + 1, AreaMode::Normal);
            let mut save = save(area);
            save.complete_area(&mut LevelTimer::default(), [], FACTS);
            menu.show_ending(Slot::First, save, Outcome::Completed, 7).unwrap();
            let steps = menu.take_ending_steps();
            assert!(steps.contains(&Step::Music("event:/music/menu/complete_area")));
            assert!(steps.contains(&Step::Ambience(None)));
            for _ in 0..400 {
                assert!(menu.tick(&Input::default()).is_empty());
                drop(menu.take_ending_steps());
            }
            let ending = menu.ending.as_ref().unwrap();
            assert!(matches!(ending.view(), View::Picture(p) if p.slide == 1.0));
            assert_eq!(menu.save().session().area, area);
            let backdrop = ending.backdrop.as_ref().unwrap();
            let mut counts = (0, 0, 0);
            for layer in &backdrop.layers {
                match layer {
                    CompleteLayer::Ui(_) => counts.0 += 1,
                    CompleteLayer::Images(layer) => {
                        counts.1 += 1;
                        counts.2 += layer.frames.len();
                        assert!(layer.frames.iter().all(Option::is_some), "{area:?}");
                    }
                }
            }
            assert_eq!(counts, (1, images, frames), "{area:?}");
            assert_results_drawn(&menu);
        }
    }

    #[test]
    #[ignore = "needs a Celeste install in CELESTE_GAME"]
    fn replaying_city_keeps_the_panel_and_the_new_side_after_count_or_skip() {
        let folder = TestFolder::new("tally");
        let mut menu = menu(content(), SaveStore::new(&folder.0));
        let area = AreaKey::new(1, AreaMode::Normal);
        let facts = SideFacts::load(&menu.content, area).unwrap();
        let berry = facts.berries.iter().flatten().next().unwrap();
        let map = MapFacts { start_level: "1", strawberries: facts.total() };
        let mut save = save(area);
        save.complete_area(&mut LevelTimer::default(), [], map);
        save.begin_session(area, None, map).unwrap();
        save.collect_strawberry(berry.clone(), false);
        save.collect_cassette((0.0, 0.0));
        save.collect_heart_gem();
        save.record_death();
        save.complete_area(&mut LevelTimer::default(), [], map);
        assert!(!save.should_advance());

        for skip in [false, true] {
            menu.show_ending(Slot::First, save.clone(), Outcome::Completed, 7).unwrap();
            let mut steps = menu.take_ending_steps();
            let mut tally = None;
            for tick in 0..1500 {
                let Some(ending) = &menu.ending else { break };
                if let View::Panel(it) = ending.view() {
                    // The map goes on with the snow that fell over the picture.
                    let snow = menu.mountain.snow();
                    assert_eq!(snow.timer, ending.snow.timer, "tick {tick}");
                    assert_eq!(snow.snow.alpha, 1.0, "tick {tick}");
                    tally = Some((it.berries, it.deaths, it.heart.visible, it.tab.is_some()));
                }
                let input = match ending.view() {
                    View::Picture(_) if tick % 30 == 0 => press(&[Button::Confirm], (0, 0)),
                    View::Panel(tally) if skip && tally.can_skip() => press(&[Button::Pause], (0, 0)),
                    _ => Input::default(),
                };
                assert!(menu.tick(&input).is_empty());
                steps.extend(menu.take_ending_steps());
            }
            assert!(menu.ending.is_none());
            // The haze over the map does not go as the panel is the menu's again.
            assert_eq!(menu.mountain.snow().snow.alpha, 1.0);
            let (berries, deaths, has_heart, has_tab) = tally.expect("no chapter panel");
            assert_eq!(berries.amount, 1);
            assert_eq!(berries.out_of, Some(facts.total() as i32));
            assert_eq!(deaths.amount, 1);
            assert!(has_heart && has_tab);
            assert_eq!(steps.contains(&Step::Sound("event:/new_content/ui/skip_all")), skip);
            assert_eq!(steps.contains(&Step::Sound("event:/ui/postgame/unlock_bside")), !skip);
            assert!(menu.save().current_session.is_none());
            assert!(menu.chapters.advance.is_none());
            assert_eq!(menu.panel.sides[1].0, AreaMode::BSide);
            assert!(menu.panel.held_back.is_none());
            assert_results_drawn(&menu);
        }
    }

    #[test]
    fn session_consumption_matches_panel_reset() {
        let mut matching = save(AreaKey::new(1, AreaMode::BSide));
        assert!(consumes_finished_session(&matching));
        matching.last_area.id = 2;
        assert!(!consumes_finished_session(&matching));

        let mut no_old_stats = save(AreaKey::new(1, AreaMode::BSide));
        no_old_stats.session_mut().old_stats = None;
        assert!(!consumes_finished_session(&no_old_stats));

        let mut none = save(AreaKey::new(1, AreaMode::BSide));
        none.current_session = None;
        assert!(!consumes_finished_session(&none));
    }

    #[test]
    #[ignore = "needs a Celeste install in CELESTE_GAME"]
    fn completion_clock_slides_opaque_and_uses_the_games_version() {
        let content = content();
        let languages = Languages::load(&content.root().join("Dialog")).unwrap();
        let art = Rc::new(MenuArt::load(&content, languages.select("japanese")).unwrap());
        let digits = art.english_art(&content).unwrap();
        assert_ne!(art.language.font_face, digits.language.font_face);
        assert_eq!(digits.language.font_face, languages.select("english").font_face);
        let save = save(AreaKey::new(1, AreaMode::BSide));
        let draw = |clock, ease| {
            art.console.settings.borrow_mut().speedrun_clock = clock;
            let mut image = blank();
            art.draw_ending_clock(&mut image, &digits, &save, "1:23.456", "5:06:07.890", ease);
            image
        };
        let empty = |image: &Image| image.rgba.iter().all(|&part| part == 0);
        assert!(empty(&draw(SpeedrunClock::Off, 1.0)));
        assert!(empty(&draw(SpeedrunClock::Chapter, 0.0)));

        let sliding = draw(SpeedrunClock::Chapter, 0.5);
        let chapter = draw(SpeedrunClock::Chapter, 1.0);
        let file = draw(SpeedrunClock::File, 1.0);
        let first = |image: &Image| {
            image.rgba.as_chunks::<4>().0.iter().enumerate()
                .filter(|(_, pixel)| pixel[0] == 255)
                .map(|(index, _)| index % CANVAS.0)
                .min().unwrap()
        };
        let shift = first(&chapter) - first(&sliding);
        // 300 * (1 - CubeOut(0.5)) is 37.5 HUD pixels, or 18.75 on this canvas.
        assert!((18..=20).contains(&shift), "moved {shift} pixels");
        let mut version = blank();
        art.draw_text(
            &mut version,
            "1.4.0.0",
            vec2(1820.0, 1020.0),
            Ink::outlined(WHITE).scale(0.5),
        );
        assert!(!empty(&version));
        let mut file_label = false;
        for row in 0..CANVAS.1 {
            let right = (row * CANVAS.0 + CANVAS.0 / 2) * 4..(row + 1) * CANVAS.0 * 4;
            assert_eq!(chapter.rgba[right.clone()], version.rgba[right.clone()]);
            assert_eq!(file.rgba[right.clone()], version.rgba[right]);
            if row > 500 {
                let left = row * CANVAS.0 * 4..(row * CANVAS.0 + CANVAS.0 / 2) * 4;
                file_label |= file.rgba[left.clone()].iter().any(|&part| part != 0);
                assert!(chapter.rgba[left].iter().all(|&part| part == 0));
            }
        }
        assert!(file_label);
        println!("Japanese label, English digits, shift {shift}, opaque, version 1.4.0.0");
    }

    #[test]
    fn completing_a_side_keeps_old_stats_for_the_tally() {
        let mut save = save(AreaKey::new(1, AreaMode::BSide));
        let old = save.session().old_stats.clone().unwrap();
        save.collect_heart_gem();
        save.complete_area(&mut LevelTimer::default(), [], FACTS);
        assert!(consumes_finished_session(&save));
        assert_eq!(save.session().old_stats.as_ref(), Some(&old));
        assert!(save.areas[1].modes[1].heart_gem);
        assert!(save.areas[1].modes[1].completed);
    }
}
