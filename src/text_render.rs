//! Draws dialog: the game's bitmap fonts, laid-out text and the textbox.
//!
//! - [`Font`] reads the `.fnt` files of one face and their glyph pages. Each
//!   [`FontSize`] is also the [`Metrics`] that [`crate::dialog`] lays text out by.
//! - [`draw_text`] draws the [`Node`]s of one page.
//! - [`TextboxView`] animates and draws what a [`Textbox`] plays: the box, the
//!   speaker's portrait, the continue arrow and the text.
//! - [`MiniTextboxView`] does the same for the [`MiniTextbox`] at the top of the
//!   screen, which plays while the player keeps moving.
//!
//! Positions are in the game's 1920x1080 interface space. The target can be any
//! 16:9 image; drawing scales to its width. Colours are premultiplied, so the
//! target may start transparent and be blended over the scaled gameplay later.
//!
//! ```ignore
//! let font = Rc::new(Font::load(&root.join("Dialog/Fonts"), &language.font_face, &gui, &pages)?);
//! let art = Rc::new(DialogArt::load(&root.join("Graphics"), &gui, &pages)?);
//! let metrics = font.size(language.font_size);
//! let (lines, width) = Textbox::page_size(metrics.line_height());
//! let text = Text::parse(language.get(key), Layout { metrics, .. })?;
//!
//! let mut textbox = Textbox::new(text);
//! let mut view = TextboxView::new(art, font, language.font_size, scene_time, seed);
//! // Each frame. The host forwards its portrait callbacks to `view`.
//! textbox.update(raw_delta, delta, &mut host);
//! view.update(&textbox, raw_delta, delta);
//! view.draw(&textbox, &mut target);
//! ```
//!
//! A [`MiniTextbox`] works the same way. Lay its text out with its own
//! `LINE_WIDTH` and `LINES` and a `start_fade` of one.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::BufReader;
use std::path::Path;
use std::rc::Rc;

use crate::atlas::{Atlas, AtlasFormat, Image, Rect, Sprite};
use crate::dialog::{Anchor, Metrics, MiniTextbox, Node, Portrait, Textbox};
use crate::runtime::Random;
use crate::terrain::{Tag, parse_tags};

/// Width of interface space.
const HUD_WIDTH: f32 = 1920.0;
const HUD_HEIGHT: f32 = 1080.0;

/// The box's art and the area inside it.
const BOX_WIDTH: f32 = 1688.0;
const BOX_HEIGHT: f32 = 272.0;
/// Gap between the screen's sides and the box. Above and below it is half this.
const SCREEN_PADDING: f32 = 116.0;
const PORTRAIT_SIZE: f32 = 240.0;
const PORTRAIT_PADDING: f32 = 16.0;

/// Centre of the [`MiniTextbox`]'s box, which opens and closes about it.
const MINI_CENTER: (f32, f32) = (HUD_WIDTH / 2.0, 72.0 + (HUD_WIDTH - BOX_WIDTH) / 4.0);
/// Left of its portrait, seen from the centre.
const MINI_LEFT: f32 = -828.0;
const MINI_PORTRAIT_SIZE: f32 = 112.0;
const MINI_TEXT_GAP: f32 = 32.0;

const WHITE: Tint = Tint([255; 4]);

// ---------------------------------------------------------------------------
// Pictures
// ---------------------------------------------------------------------------

/// An image that may be the trimmed part of a larger frame.
struct Picture {
    image: Image,
    /// Where the image sits in the frame.
    offset: (i32, i32),
    /// Size of the frame, which origins and centring use.
    size: (u32, u32),
}

impl Picture {
    fn whole(image: Image) -> Self {
        Self {
            offset: (0, 0),
            size: (image.width, image.height),
            image,
        }
    }

    fn from_sprite(sprite: &Sprite, texture: &Image) -> Result<Self, String> {
        Ok(Self {
            image: texture.region(sprite.clip).map_err(|e| e.to_string())?,
            offset: sprite.draw_offset,
            size: (sprite.width, sprite.height),
        })
    }

    /// Finds a sprite of a packed atlas and copies out its pixels.
    fn from_atlas(atlas: &Atlas, textures: &[Image], name: &str) -> Result<Self, String> {
        let sprite = atlas
            .sprite(name)
            .ok_or_else(|| format!("the atlas has no {name:?}"))?;
        Self::from_sprite(sprite, &textures[sprite.source])
    }

    fn clip(&self) -> Clip<'_> {
        Clip {
            image: &self.image,
            rect: Rect {
                x: 0,
                y: 0,
                width: self.image.width,
                height: self.image.height,
            },
            offset: (self.offset.0 as f32, self.offset.1 as f32),
        }
    }

    fn center(&self) -> (f32, f32) {
        (self.size.0 as f32 * 0.5, self.size.1 as f32 * 0.5)
    }
}

/// Part of an image, ready to draw.
struct Clip<'a> {
    image: &'a Image,
    rect: Rect,
    /// Where the part sits in its frame.
    offset: (f32, f32),
}

/// A premultiplied RGBA multiplier.
#[derive(Clone, Copy)]
struct Tint([u8; 4]);

impl Tint {
    /// Truncates to whole bytes, as XNA's `Color * float` does at every step.
    fn faded(self, by: f32) -> Self {
        Self(self.0.map(|channel| (f32::from(channel) * by) as u8))
    }
}

/// How to place a [`Clip`].
struct Placement {
    position: (f32, f32),
    /// The frame's point, in its own pixels, that lands on `position`.
    origin: (f32, f32),
    /// Negative values mirror.
    scale: (f32, f32),
    /// Radians, clockwise on screen.
    rotation: f32,
    tint: Tint,
}

/// Draws as XNA's `SpriteBatch` does with premultiplied blending and linear
/// sampling: a target pixel is covered when its centre is.
fn draw_clip(target: &mut Image, clip: &Clip<'_>, placement: &Placement) {
    // The café draws its titles as a slide begins, even in a run without art.
    if clip.image.rgba.is_empty() {
        return;
    }
    let Rect {
        x: left,
        y: top,
        width,
        height,
    } = clip.rect;
    let (width, height) = (width as f32, height as f32);
    let (scale_x, scale_y) = placement.scale;
    let tint = placement.tint.0;
    if width == 0.0 || height == 0.0 || scale_x == 0.0 || scale_y == 0.0 || tint == [0; 4] {
        return;
    }

    let pixels_per_unit = target.width as f32 / HUD_WIDTH;
    let origin = (
        placement.origin.0 - clip.offset.0,
        placement.origin.1 - clip.offset.1,
    );
    let (sin, cos) = placement.rotation.sin_cos();

    // Bounds of the turned rectangle, in target pixels.
    let mut low = (f32::INFINITY, f32::INFINITY);
    let mut high = (f32::NEG_INFINITY, f32::NEG_INFINITY);
    for (u, v) in [(0.0, 0.0), (width, 0.0), (0.0, height), (width, height)] {
        let (x, y) = ((u - origin.0) * scale_x, (v - origin.1) * scale_y);
        let x_on_target = (cos * x - sin * y + placement.position.0) * pixels_per_unit;
        let y_on_target = (sin * x + cos * y + placement.position.1) * pixels_per_unit;
        low = (low.0.min(x_on_target), low.1.min(y_on_target));
        high = (high.0.max(x_on_target), high.1.max(y_on_target));
    }
    // A float to integer cast saturates, so off-screen bounds become empty.
    let columns = low.0.floor() as usize..(high.0.ceil() as usize).min(target.width as usize);
    let rows = low.1.floor() as usize..(high.1.ceil() as usize).min(target.height as usize);

    // Like the game, sampling can reach a texel past the clip's edge. The font
    // pages leave a clear pixel between glyphs for that.
    let covers = |u: f32, v: f32| (0.0..width).contains(&u) && (0.0..height).contains(&v);
    let (image, left, top) = (clip.image, left as f32, top as f32);
    let stride = target.width as usize;
    let pixels = target.rgba.as_chunks_mut::<4>().0;
    let tint = tint.map(|channel| f32::from(channel) / 255.0);
    let on_axis = |pixel: usize, position: f32| (pixel as f32 + 0.5) / pixels_per_unit - position;

    if placement.rotation == 0.0 {
        // Nearly everything is upright. Rows and columns are then independent,
        // so working each out once makes a frame several times faster.
        let samples: Vec<_> = columns
            .map(|column| (column, on_axis(column, placement.position.0)))
            .map(|(column, x)| (column, x / scale_x + origin.0))
            .filter(|&(_, u)| covers(u, 0.0))
            .map(|(column, u)| (column, Between::new(left + u, image.width)))
            .collect();
        for row in rows {
            let v = on_axis(row, placement.position.1) / scale_y + origin.1;
            if !covers(0.0, v) {
                continue;
            }
            let line = &mut pixels[row * stride..][..stride];
            let down = Between::new(top + v, image.height);
            let texels = (texel_row(image, down.first), texel_row(image, down.second));
            for &(column, across) in &samples {
                blend(&mut line[column], texels, across, down.weight, tint);
            }
        }
        return;
    }
    for row in rows {
        let line = &mut pixels[row * stride..][..stride];
        let y = on_axis(row, placement.position.1);
        for column in columns.clone() {
            // Turn the pixel's centre back into the clip's own pixels.
            let x = on_axis(column, placement.position.0);
            let u = (cos * x + sin * y) / scale_x + origin.0;
            let v = (cos * y - sin * x) / scale_y + origin.1;
            if !covers(u, v) {
                continue;
            }
            let across = Between::new(left + u, image.width);
            let down = Between::new(top + v, image.height);
            let texels = (texel_row(image, down.first), texel_row(image, down.second));
            blend(&mut line[column], texels, across, down.weight, tint);
        }
    }
}

/// The two texels around a point on one axis.
#[derive(Clone, Copy)]
struct Between {
    first: usize,
    second: usize,
    /// Share of `second`, from 0 to 1.
    weight: f32,
}

impl Between {
    /// Points past the edge of the image use its edge.
    fn new(point: f32, length: u32) -> Self {
        let point = point - 0.5;
        let texel = |at: f32| (at as usize).min(length as usize - 1);
        Self {
            first: texel(point.floor()),
            second: texel(point.floor() + 1.0),
            weight: point - point.floor(),
        }
    }
}

fn texel_row(image: &Image, row: usize) -> &[[u8; 4]] {
    let width = image.width as usize;
    &image.rgba.as_chunks().0[row * width..][..width]
}

/// Mixes four texels and draws the result over a pixel.
fn blend(
    under: &mut [u8; 4],
    (above, below): (&[[u8; 4]], &[[u8; 4]]),
    across: Between,
    down: f32,
    tint: [f32; 4],
) {
    let Between {
        first,
        second,
        weight,
    } = across;
    let texels = [above[first], above[second], below[first], below[second]];
    // An open box at 1080p is drawn pixel for pixel, and much of a glyph's
    // rectangle is clear, so these two cases save most of the work.
    if texels == [[0; 4]; 4] {
        return;
    }
    if weight == 0.0 && down == 0.0 && texels[0][3] == 255 && tint == [1.0; 4] {
        *under = texels[0];
        return;
    }
    let [a, b, c, d] = texels.map(|texel| texel.map(f32::from));
    let color: [f32; 4] = std::array::from_fn(|i| {
        let above = a[i] + (b[i] - a[i]) * weight;
        let below = c[i] + (d[i] - c[i]) * weight;
        (above + (below - above) * down) * tint[i]
    });
    let kept = 1.0 - color[3] / 255.0;
    *under = std::array::from_fn(|i| (color[i] + f32::from(under[i]) * kept + 0.5) as u8);
}

// ---------------------------------------------------------------------------
// Fonts
// ---------------------------------------------------------------------------

/// One face, in every size the game ships.
pub struct Font {
    /// Smallest first, never empty.
    sizes: Vec<FontSize>,
}

/// One `.fnt` file with its glyph pages.
pub struct FontSize {
    size: f32,
    line_height: i32,
    glyphs: HashMap<char, FontGlyph>,
    kernings: HashMap<(char, char), i32>,
    pages: Vec<Picture>,
}

struct FontGlyph {
    page: usize,
    /// The visible part within the page's image.
    clip: Rect,
    /// Where that part sits in the glyph's rectangle. Non-zero only if the
    /// atlas packer trimmed the page through the glyph.
    clip_offset: (f32, f32),
    offset: (i32, i32),
    advance: i32,
}

impl Font {
    /// Loads a face, such as [`crate::dialog::Language::font_face`], from
    /// `Content/Dialog/Fonts`. The pages of Renogare, the Latin font, are
    /// sprites in the `Gui` atlas, so this needs that atlas and its textures.
    pub fn load(
        directory: &Path,
        face: &str,
        gui: &Atlas,
        gui_textures: &[Image],
    ) -> Result<Self, String> {
        let in_directory = |e: std::io::Error| format!("{}: {e}", directory.display());
        let mut sizes: Vec<FontSize> = Vec::new();
        for entry in fs::read_dir(directory).map_err(in_directory)? {
            let path = entry.map_err(in_directory)?.path();
            if path.extension().is_none_or(|extension| extension != "fnt") {
                continue;
            }
            let load_page = |file: &str| {
                let name = file.strip_suffix(".png").unwrap_or(file);
                if gui.sprite(name).is_some() {
                    Picture::from_atlas(gui, gui_textures, name)
                } else {
                    load_png(&directory.join(file), gui.has_pixels()).map(Picture::whole)
                }
            };
            let parsed = fs::read_to_string(&path)
                .map_err(|e| e.to_string())
                .and_then(|xml| FontSize::parse(&xml, face, load_page))
                .map_err(|e| format!("{}: {e}", path.display()))?;
            sizes.extend(parsed);
        }
        if sizes.is_empty() {
            return Err(format!("{} has no font {face:?}", directory.display()));
        }
        sizes.sort_by(|a, b| a.size.total_cmp(&b.size));
        Ok(Self { sizes })
    }

    /// The smallest size of at least `size`, or the largest there is. Use the
    /// language's `font_size` to get the metrics that text is laid out by.
    pub fn size(&self, size: f32) -> &FontSize {
        let fitting = self.sizes.iter().find(|font| font.size >= size);
        fitting.unwrap_or(&self.sizes[self.sizes.len() - 1])
    }
}

impl FontSize {
    /// Reads a BMFont XML file, or returns `None` if it holds another face.
    fn parse(
        xml: &str,
        face: &str,
        mut load_page: impl FnMut(&str) -> Result<Picture, String>,
    ) -> Result<Option<Self>, String> {
        let tags = parse_tags(xml)?;
        let only = |name: &str| {
            let tag = tags.iter().find(|tag| tag.name == name);
            tag.ok_or_else(|| format!("no <{name}>"))
        };
        let info = only("info")?;
        if info.require("face")? != face {
            return Ok(None);
        }

        let mut font = Self {
            size: number(info, "size")?,
            line_height: number(only("common")?, "lineHeight")?,
            glyphs: HashMap::new(),
            kernings: HashMap::new(),
            pages: Vec::new(),
        };
        // The format puts pages before characters, and characters before kernings.
        for tag in &tags {
            match tag.name.as_str() {
                "page" => font.pages.push(load_page(tag.require("file")?)?),
                "char" => {
                    let glyph = FontGlyph::parse(tag, &font.pages)?;
                    font.glyphs.insert(character(tag, "id")?, glyph);
                }
                "kerning" => {
                    let pair = (character(tag, "first")?, character(tag, "second")?);
                    font.kernings.insert(pair, number(tag, "amount")?);
                }
                _ => {}
            }
        }
        Ok(Some(font))
    }

    pub fn line_height(&self) -> i32 {
        self.line_height
    }
}

impl Metrics for FontSize {
    fn advance(&self, character: char) -> Option<i32> {
        Some(self.glyphs.get(&character)?.advance)
    }

    fn kerning(&self, first: char, second: char) -> i32 {
        self.kernings.get(&(first, second)).copied().unwrap_or(0)
    }
}

impl FontGlyph {
    fn parse(tag: &Tag, pages: &[Picture]) -> Result<Self, String> {
        let page: usize = number(tag, "page")?;
        let picture = pages
            .get(page)
            .ok_or_else(|| format!("a character is on page {page}, which is not listed"))?;
        // Cuts one axis of the glyph to the page's stored pixels. Returns the
        // start and length there, and how much was cut from the glyph's start.
        let cut = |start: i32, length: i32, offset: i32, stored: u32| {
            let begin = (start - offset).clamp(0, stored as i32);
            let end = (start - offset + length).clamp(begin, stored as i32);
            (begin as u32, (end - begin) as u32, (offset - start).max(0))
        };
        let (left, top) = picture.offset;
        let image = &picture.image;
        let (x, width, cut_left) = cut(number(tag, "x")?, number(tag, "width")?, left, image.width);
        let (y, height, cut_top) =
            cut(number(tag, "y")?, number(tag, "height")?, top, image.height);
        Ok(Self {
            page,
            clip: Rect {
                x,
                y,
                width,
                height,
            },
            clip_offset: (cut_left as f32, cut_top as f32),
            offset: (number(tag, "xoffset")?, number(tag, "yoffset")?),
            advance: number(tag, "xadvance")?,
        })
    }
}

fn number<T: std::str::FromStr>(tag: &Tag, key: &str) -> Result<T, String> {
    let text = tag.require(key)?;
    text.parse()
        .map_err(|_| format!("<{}> has a bad {key}: {text:?}", tag.name))
}

fn character(tag: &Tag, key: &str) -> Result<char, String> {
    let code = number(tag, key)?;
    char::from_u32(code).ok_or_else(|| format!("{code} is not a character"))
}

/// Loads a glyph page, or only its size. The game's are all 8-bit RGBA.
fn load_png(path: &Path, has_pixels: bool) -> Result<Image, String> {
    let in_file = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    let file = File::open(path).map_err(|e| in_file(&e))?;
    let mut reader = png::Decoder::new(BufReader::new(file))
        .read_info()
        .map_err(|e| in_file(&e))?;
    if reader.output_color_type() != (png::ColorType::Rgba, png::BitDepth::Eight) {
        return Err(in_file(&"glyph pages must be 8-bit RGBA"));
    }
    let (width, height) = reader.info().size();
    if !has_pixels {
        return Ok(Image {
            width,
            height,
            rgba: Vec::new(),
        });
    }
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| in_file(&"the image is too large"))?;
    let mut rgba = vec![0; size];
    reader.next_frame(&mut rgba).map_err(|e| in_file(&e))?;
    // PNG keeps colour and alpha apart. The game multiplies them on loading,
    // in single precision, and rounds down.
    for [r, g, b, a] in rgba.as_chunks_mut::<4>().0 {
        let alpha = f32::from(*a) / 255.0;
        for channel in [r, g, b] {
            *channel = (f32::from(*channel) * alpha) as u8;
        }
    }
    Ok(Image {
        width,
        height,
        rgba,
    })
}

// ---------------------------------------------------------------------------
// Text
// ---------------------------------------------------------------------------

/// Where and how [`draw_text`] draws, in interface space.
pub struct TextStyle {
    pub position: (f32, f32),
    /// The point of the text block that lands on `position`, from 0 to 1.
    pub justify: (f32, f32),
    pub scale: (f32, f32),
    pub alpha: f32,
    /// Seconds the scene has run in real time, which moves `{~}` text.
    pub time: f32,
    /// Picks the offsets of `{*}` text. Change it to make the text shake.
    pub shake_seed: i32,
}

/// Draws `nodes` up to the first page break. `base_size` is the language's
/// `font_size`. The whole page sets the block's size, so pass characters that
/// are still hidden too; their fade of zero keeps them invisible.
pub fn draw_text(
    target: &mut Image,
    font: &Font,
    base_size: f32,
    nodes: &[Node],
    style: &TextStyle,
) {
    let end = nodes.iter().position(|node| *node == Node::NewPage);
    let nodes = &nodes[..end.unwrap_or(nodes.len())];
    let line_height = font.size(base_size).line_height as f32;

    // A line is as tall as its largest character, and an empty one is normal.
    let mut line_scales = vec![0.0_f32];
    let mut widest = 0;
    for node in nodes {
        match node {
            Node::NewLine => line_scales.push(0.0),
            Node::Glyph(glyph) => {
                widest = widest.max(glyph.line_width as i32);
                let tallest = line_scales.last_mut().expect("starts with one line");
                *tallest = tallest.max(glyph.scale);
            }
            _ => {}
        }
    }
    // Quirk: an empty last line takes no height.
    let last = line_scales.len() - 1;
    for scale in &mut line_scales[..last] {
        if *scale == 0.0 {
            *scale = 1.0;
        }
    }
    let height = line_scales.iter().sum::<f32>() * line_height;

    let left = style.position.0 - style.justify.0 * widest as f32 * style.scale.0;
    let mut top = style.position.1 - style.justify.1 * height * style.scale.1;
    let mut line_scales = line_scales.into_iter();
    let mut random = Random::new(style.shake_seed);
    for node in nodes {
        let glyph = match node {
            Node::NewLine => {
                top += line_height * line_scales.next().unwrap_or(0.0) * style.scale.1;
                continue;
            }
            Node::Glyph(glyph) => glyph,
            _ => continue,
        };

        // Impact text starts at twice its size and shrinks as it fades in.
        let own_scale = if glyph.impact { 2.0 - glyph.fade } else { 1.0 } * glyph.scale;
        let scale = (style.scale.0 * own_scale, style.scale.1 * own_scale);
        let size = font.size(base_size * scale.0.max(scale.1));
        let scale = (
            scale.0 * (base_size / size.size),
            scale.1 * (base_size / size.size),
        );

        let mut offset = (0.0, 0.0);
        if glyph.shake {
            // Hidden characters draw numbers too, so revealing one does not
            // move the others.
            offset.0 += (random.below(3) as f32 - 1.0) * 2.0;
            offset.1 += (random.below(3) as f32 - 1.0) * 2.0;
        }
        if glyph.wave {
            let phase = glyph.index as f32 * 0.25 + style.time * 8.0;
            offset.1 += phase.sin() * 4.0;
        }
        let Some(shape) = size.glyphs.get(&glyph.character) else {
            continue;
        };
        offset.0 += shape.offset.0 as f32;
        // New characters drop into place from 8 pixels above.
        offset.1 += shape.offset.1 as f32 - 8.0 * (1.0 - glyph.fade) + glyph.y_offset * glyph.fade;

        let color = Tint([glyph.color.r, glyph.color.g, glyph.color.b, 255]);
        let clip = Clip {
            image: &size.pages[shape.page].image,
            rect: shape.clip,
            offset: shape.clip_offset,
        };
        let placement = Placement {
            position: (
                left + glyph.position * style.scale.0 + offset.0 * scale.0,
                top + offset.1 * scale.1,
            ),
            origin: (0.0, 0.0),
            scale,
            rotation: glyph.rotation,
            tint: color.faded(glyph.fade).faded(style.alpha),
        };
        draw_clip(target, &clip, &placement);
    }
}

// ---------------------------------------------------------------------------
// Portraits
// ---------------------------------------------------------------------------

/// The art of every textbox and speaker. Load it once and share it.
pub struct DialogArt {
    /// Lowercase name, such as `madeline`, to the box.
    boxes: HashMap<String, BoxArt>,
    /// Lowercase name without `portrait_`; the game ignores case.
    speakers: HashMap<String, Speaker>,
    /// Frames that [`Animation`]s index.
    pictures: Vec<Picture>,
    /// Static drawn over speakers on a phone or webcam.
    noise: Vec<Picture>,
    /// The continue arrow.
    button: Picture,
}

struct BoxArt {
    picture: Picture,
    /// Drawn over the portrait.
    overlay: Option<Picture>,
    /// The box of a [`MiniTextbox`]. Only some speakers have their own.
    mini: Option<Picture>,
}

#[derive(Clone)]
struct Speaker {
    /// Key in [`DialogArt::boxes`].
    box_name: String,
    /// Makes the portrait [`PORTRAIT_SIZE`] pixels wide.
    scale: f32,
    glitchy: bool,
    /// Lowercase id, such as `idle_sad`, to the animation.
    animations: HashMap<String, Animation>,
}

#[derive(Clone)]
struct Animation {
    /// Path below the speaker's folder, kept for `copy`.
    path: String,
    /// Seconds per frame.
    delay: f32,
    /// Frame numbers below `path`.
    numbers: Vec<usize>,
    /// Indices into [`DialogArt::pictures`].
    frames: Vec<usize>,
    /// What may follow, with weights. Empty stops on the last frame.
    next: Vec<(String, usize)>,
}

impl DialogArt {
    /// Reads `Portraits.xml` and the `Portraits` atlas from `Content/Graphics`.
    /// The arrow comes from the `Gui` atlas.
    pub fn load(graphics: &Path, gui: &Atlas, gui_textures: &[Image]) -> Result<Self, String> {
        let path = graphics.join("Portraits.xml");
        let xml = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let atlas = Atlas::load(&graphics.join("Atlases/Portraits.meta"), AtlasFormat::Loose)
            .map_err(|e| e.to_string())?
            .with_pixels(gui.has_pixels());
        let mut pictures = PictureLoader {
            atlas: &atlas,
            by_source: HashMap::new(),
            pictures: Vec::new(),
        };
        let speakers =
            parse_speakers(&xml, &mut pictures).map_err(|e| format!("{}: {e}", path.display()))?;

        let picture = |sprite: &Sprite| {
            let texture = atlas
                .load_texture(sprite.source)
                .map_err(|e| e.to_string())?;
            Picture::from_sprite(sprite, &texture)
        };
        let mut boxes = HashMap::new();
        let used = speakers.values().map(|speaker| speaker.box_name.as_str());
        for name in used.chain(["default"]) {
            if boxes.contains_key(name) {
                continue;
            }
            let sprite = atlas
                .sprite(&format!("textbox/{name}"))
                .ok_or_else(|| format!("the portraits have no textbox {name:?}"))?;
            let extra = |suffix: &str| {
                let sprite = atlas.sprite(&format!("textbox/{name}_{suffix}"));
                sprite.map(picture).transpose()
            };
            let art = BoxArt {
                picture: picture(sprite)?,
                overlay: extra("overlay")?,
                mini: extra("mini")?,
            };
            if name == "default" && art.mini.is_none() {
                return Err("the portraits have no textbox \"default_mini\"".into());
            }
            boxes.insert(name.to_owned(), art);
        }
        let noise = atlas
            .frames("noise/")
            .map(picture)
            .collect::<Result<Vec<_>, _>>()?;
        if noise.is_empty() {
            return Err("the portraits have no noise".into());
        }
        Ok(Self {
            boxes,
            speakers,
            pictures: pictures.pictures,
            noise,
            button: Picture::from_atlas(gui, gui_textures, "textboxbutton")?,
        })
    }

    fn speaker(&self, portrait: &Portrait) -> Option<&Speaker> {
        let name = portrait.sprite.as_ref()?;
        self.speakers.get(&name.to_ascii_lowercase())
    }

    /// The box for a [`MiniTextbox`] with these nodes: that of the last speaker
    /// who has one. Quirk: that need not be the speaker whose portrait shows.
    fn mini_box(&self, nodes: &[Node]) -> &Picture {
        let own = nodes.iter().rev().find_map(|node| {
            let Node::Portrait(portrait) = node else {
                return None;
            };
            let speaker = self.speaker(portrait)?;
            self.boxes[&speaker.box_name].mini.as_ref()
        });
        own.or(self.boxes["default"].mini.as_ref())
            .expect("DialogArt::load requires the default one")
    }
}

/// Loads the frames that animations use, each once. The atlas also holds large
/// cutscene pictures, which this leaves on disk.
struct PictureLoader<'a> {
    atlas: &'a Atlas,
    /// [`Sprite::source`] to index in `pictures`.
    by_source: HashMap<usize, usize>,
    pictures: Vec<Picture>,
}

impl PictureLoader<'_> {
    fn frames(&mut self, path: &str, numbers: &[usize]) -> Result<Vec<usize>, String> {
        let load = |&number: &usize| {
            let sprite = self
                .atlas
                .frame(path, number)
                .ok_or_else(|| format!("the portraits have no {path:?} frame {number}"))?;
            if let Some(&index) = self.by_source.get(&sprite.source) {
                return Ok(index);
            }
            let texture = self
                .atlas
                .load_texture(sprite.source)
                .map_err(|e| e.to_string())?;
            self.pictures.push(Picture::from_sprite(sprite, &texture)?);
            let index = self.pictures.len() - 1;
            self.by_source.insert(sprite.source, index);
            Ok(index)
        };
        numbers.iter().map(load).collect()
    }
}

fn parse_speakers(
    xml: &str,
    pictures: &mut PictureLoader<'_>,
) -> Result<HashMap<String, Speaker>, String> {
    let mut speakers: HashMap<String, Speaker> = HashMap::new();
    let tags = parse_tags(xml)?;
    let mut tags = tags.iter().peekable();
    while let Some(tag) = tags.next() {
        let Some(name) = tag.name.strip_prefix("portrait_") else {
            continue;
        };
        let folder = tag.require("path")?;
        let mut speaker = match tag.get("copy") {
            Some(source) => {
                let source = source.strip_prefix("portrait_").unwrap_or(source);
                let mut speaker = speakers
                    .get(&source.to_ascii_lowercase())
                    .ok_or_else(|| format!("{name} copies {source:?}, which is not above it"))?
                    .clone();
                for animation in speaker.animations.values_mut() {
                    let path = format!("{folder}{}", animation.path);
                    animation.frames = pictures.frames(&path, &animation.numbers)?;
                }
                speaker
            }
            // Quirk: a copy keeps the box and size of its source, so only an
            // original reads them.
            None => Speaker {
                box_name: tag.get("textbox").unwrap_or("default").to_ascii_lowercase(),
                scale: match tag.get("size") {
                    Some(_) => PORTRAIT_SIZE / number::<f32>(tag, "size")?,
                    None => PORTRAIT_SIZE / 160.0,
                },
                glitchy: false,
                animations: HashMap::new(),
            },
        };
        speaker.glitchy |= tag.get("glitchy") == Some("true");

        while let Some(tag) = tags.next_if(|tag| !tag.name.starts_with("portrait_")) {
            if !matches!(tag.name.as_str(), "Anim" | "Loop") {
                continue;
            }
            let id = tag.require("id")?.to_ascii_lowercase();
            let path = tag.get("path").unwrap_or("");
            let numbers = parse_frames(tag.require("frames")?)?;
            let next = match tag.get("goto") {
                _ if tag.name == "Loop" => vec![(id.clone(), 1)],
                Some(choices) => parse_choices(choices)?,
                None => Vec::new(),
            };
            let animation = Animation {
                path: path.to_owned(),
                delay: number(tag, "delay")?,
                frames: pictures.frames(&format!("{folder}{path}"), &numbers)?,
                numbers,
                next,
            };
            speaker.animations.insert(id, animation);
        }
        for (id, animation) in &speaker.animations {
            for (next, _) in &animation.next {
                if !speaker.animations.contains_key(next) {
                    return Err(format!("{name}'s {id} goes to {next:?}, which is missing"));
                }
            }
        }
        speakers.insert(name.to_ascii_lowercase(), speaker);
    }
    Ok(speakers)
}

/// Reads frame numbers: `3`, a range `0-4` or `4-0`, or a repeat `0*20`.
fn parse_frames(text: &str) -> Result<Vec<usize>, String> {
    let bad = || format!("bad frames {text:?}");
    let number = |text: &str| text.trim().parse::<usize>().map_err(|_| bad());
    let mut frames = Vec::new();
    for part in text.split(',') {
        if let Some((first, last)) = part.split_once('-') {
            let (first, last) = (number(first)?, number(last)?);
            if first <= last {
                frames.extend(first..=last);
            } else {
                frames.extend((last..=first).rev());
            }
        } else if let Some((frame, count)) = part.split_once('*') {
            frames.extend(std::iter::repeat_n(number(frame)?, number(count)?));
        } else {
            frames.push(number(part)?);
        }
    }
    if frames.is_empty() {
        return Err(bad());
    }
    Ok(frames)
}

/// Reads weighted ids such as `idle_sad:5,idle_sad_blink`. No weight means 1.
fn parse_choices(text: &str) -> Result<Vec<(String, usize)>, String> {
    let choice = |part: &str| {
        let (id, weight) = part.split_once(':').unwrap_or((part, "1"));
        let weight = weight.trim().parse().ok().filter(|&weight| weight > 0);
        let weight = weight.ok_or_else(|| format!("bad goto {text:?}"))?;
        Ok((id.trim().to_ascii_lowercase(), weight))
    };
    text.split(',').map(choice).collect()
}

// ---------------------------------------------------------------------------
// Textbox
// ---------------------------------------------------------------------------

/// The parts of a [`Textbox`] that only matter on screen. Make one per textbox.
///
/// The scene's [`crate::dialog::Host`] must forward `has_portrait`,
/// `show_portrait`, `begin_animation_playing` and `animate_portrait` to the
/// methods of those names.
#[derive(Clone)]
pub struct TextboxView {
    art: Rc<DialogArt>,
    font: Rc<Font>,
    base_size: f32,
    /// Mirror mode swaps the sides that portraits stand on.
    pub mirrored: bool,
    /// Added to the top position when [`Textbox::fixed_position`] is set.
    pub offset: (f32, f32),

    random: Random,
    /// Real seconds since the scene began.
    scene_time: f32,
    /// Game seconds since the box appeared.
    timer: f32,
    shake_seed: i32,
    sprite: PortraitSprite,
    /// Whose animation `sprite` plays. Stays when narration takes the box.
    portrait: Option<Portrait>,
    /// Whether the idle animation was the last one asked for. The first
    /// portrait sets it, so nothing plays before that.
    idling: bool,
    /// The begin animation that plays before the idle one, if any.
    beginning: Option<String>,
    noise_timer: f32,
    noise_frame: usize,
    wiggle: Wiggle,
}

/// Plays one speaker's animations.
#[derive(Clone, Default)]
struct PortraitSprite {
    /// Lowercase id, or `None` once an animation has run out.
    animation: Option<String>,
    frame: usize,
    timer: f32,
    /// Index into [`DialogArt::pictures`]. Stays when an animation runs out.
    picture: Option<usize>,
}

impl PortraitSprite {
    fn play(&mut self, speaker: &Speaker, id: String) {
        self.frame = 0;
        self.timer = 0.0;
        self.picture = Some(speaker.animations[&id].frames[0]);
        self.animation = Some(id);
    }

    fn update(&mut self, speaker: &Speaker, delta: f32, random: &mut Random) {
        let Some(id) = &self.animation else { return };
        let mut animation = &speaker.animations[id];
        if animation.delay <= 0.0 {
            return;
        }
        self.timer += delta;
        if self.timer < animation.delay {
            return;
        }
        // At most one frame per update, however long the update.
        self.timer -= animation.delay;
        self.frame += 1;
        if self.frame == animation.frames.len() {
            let Some(next) = choose(&animation.next, random) else {
                self.animation = None;
                return;
            };
            animation = &speaker.animations[next];
            self.animation = Some(next.to_owned());
            self.frame = 0;
        }
        self.picture = Some(animation.frames[self.frame]);
    }
}

/// Picks an id by weight. One choice uses no random number, as in the game.
fn choose<'a>(choices: &'a [(String, usize)], random: &mut Random) -> Option<&'a str> {
    if let [(only, _)] = choices {
        return Some(only);
    }
    let total: usize = choices.iter().map(|(_, weight)| weight).sum();
    let mut roll = if total == 0 { 0 } else { random.below(total) };
    let chosen = choices.iter().find(|(_, weight)| {
        let found = roll < *weight;
        roll = roll.saturating_sub(*weight);
        found
    });
    chosen.map(|(id, _)| id.as_str())
}

/// The bounce of a portrait that pops in.
#[derive(Clone, Default)]
struct Wiggle {
    /// Falls from 1 to 0.
    strength: f32,
    angle: f32,
}

impl Wiggle {
    const SECONDS: f32 = 0.4;
    const TURNS_PER_SECOND: f32 = 4.0;

    fn start(&mut self) {
        (self.strength, self.angle) = (1.0, 0.0);
    }

    fn update(&mut self, delta: f32) {
        self.angle += std::f32::consts::TAU * Self::TURNS_PER_SECOND * delta;
        self.strength = (self.strength - delta / Self::SECONDS).max(0.0);
    }

    fn value(&self) -> f32 {
        self.angle.cos() * self.strength
    }
}

impl TextboxView {
    const SHAKE_INTERVAL: f32 = 0.05;
    const NOISE_DELAY: f32 = 0.1;

    /// `base_size` is the language's `font_size`. `scene_time` is how many real
    /// seconds the scene has run, which `{~}` text moves by. `seed` picks the
    /// blinks and the shaking.
    pub fn new(
        art: Rc<DialogArt>,
        font: Rc<Font>,
        base_size: f32,
        scene_time: f32,
        seed: i32,
    ) -> Self {
        Self {
            art,
            font,
            base_size,
            mirrored: false,
            offset: (0.0, 0.0),
            random: Random::new(seed),
            scene_time,
            timer: 0.0,
            shake_seed: 0,
            sprite: PortraitSprite::default(),
            portrait: None,
            idling: false,
            beginning: None,
            noise_timer: 0.0,
            noise_frame: 0,
            wiggle: Wiggle::default(),
        }
    }

    /// For [`crate::dialog::Host::has_portrait`].
    pub fn has_portrait(&self, portrait: &Portrait) -> bool {
        self.art.speaker(portrait).is_some()
    }

    /// For [`crate::dialog::Host::show_portrait`].
    pub fn show_portrait(&mut self, portrait: &Portrait, restart: bool) -> bool {
        if portrait.pop {
            self.wiggle.start();
        }
        let previous = self.portrait.replace(portrait.clone());
        let art = Rc::clone(&self.art);
        let Some(speaker) = art.speaker(portrait).filter(|_| restart) else {
            return false;
        };
        if previous.is_none_or(|previous| previous.sprite != portrait.sprite) {
            // The old animation means nothing to a new speaker.
            self.sprite = PortraitSprite::default();
        }
        self.beginning = None;
        let begin = animation_id("begin", portrait);
        if speaker.animations.contains_key(&begin) {
            self.sprite.play(speaker, begin.clone());
            self.beginning = Some(begin);
            return true;
        }
        self.play_idle(speaker, portrait);
        false
    }

    /// For [`crate::dialog::Host::begin_animation_playing`].
    pub fn begin_animation_playing(&self) -> bool {
        self.beginning.is_some() && self.sprite.animation == self.beginning
    }

    /// For [`crate::dialog::Host::animate_portrait`].
    pub fn animate_portrait(&mut self, raw_delta: f32) {
        let art = Rc::clone(&self.art);
        let portrait = self.portrait.clone();
        let Some((portrait, speaker)) = portrait
            .as_ref()
            .and_then(|portrait| Some((portrait, art.speaker(portrait)?)))
        else {
            return;
        };
        // The textbox saw the begin animation end earlier in this same update.
        if self.beginning.is_some() && !self.begin_animation_playing() {
            self.beginning = None;
            self.play_idle(speaker, portrait);
        }
        self.sprite.update(speaker, raw_delta, &mut self.random);
    }

    /// Advances the rest by one frame. Call it right after [`Textbox::update`],
    /// with the same times, and once after [`Textbox::skip_to_page`].
    pub fn update(&mut self, textbox: &Textbox, raw_delta: f32, delta: f32) {
        let art = Rc::clone(&self.art);
        let is_open = textbox.openness() >= 1.0;
        if let Some(portrait) = textbox.portrait()
            && let Some(speaker) = art.speaker(portrait)
            && self.choose_animation(textbox, portrait, speaker)
            && is_open
        {
            // The textbox has already spent this frame on the old animation.
            self.sprite.update(speaker, raw_delta, &mut self.random);
        }

        // The box's effects hold still while it moves, as the portrait does.
        if is_open {
            self.noise_timer += delta;
            if self.noise_timer >= Self::NOISE_DELAY {
                self.noise_timer -= Self::NOISE_DELAY;
                self.noise_frame = (self.noise_frame + 1) % art.noise.len();
            }
        }

        self.timer += delta;
        if crate::runtime::calc::scene_interval(self.timer, delta, Self::SHAKE_INTERVAL) {
            self.shake_seed = self.random.next();
        }
        self.scene_time += raw_delta;
        self.wiggle.update(delta);
    }

    /// Switches between the idle and talk animations. Returns whether it did.
    fn choose_animation(
        &mut self,
        textbox: &Textbox,
        portrait: &Portrait,
        speaker: &Speaker,
    ) -> bool {
        if self.beginning.is_some() {
            return false;
        }
        if !textbox.talking() {
            return !self.idling && self.play_idle(speaker, portrait);
        }
        // A speaker who changes face in mid-line still counts as talking, but
        // the game shows the idle face until the next character.
        let at = textbox.start() + textbox.visible().len();
        let arriving = matches!(textbox.text().nodes.get(at), Some(Node::Portrait(_)));
        let talk = animation_id("talk", portrait);
        if !self.idling || arriving || !speaker.animations.contains_key(&talk) {
            return false;
        }
        self.sprite.play(speaker, talk);
        self.idling = false;
        true
    }

    /// Returns whether the speaker has an idle animation for this face.
    fn play_idle(&mut self, speaker: &Speaker, portrait: &Portrait) -> bool {
        let idle = animation_id("idle", portrait);
        let exists = speaker.animations.contains_key(&idle);
        if exists {
            self.sprite.play(speaker, idle);
            self.idling = true;
        }
        exists
    }

    /// Draws the box over `target`, which must be 16:9. The game draws none
    /// while it is paused or a cutscene is being skipped.
    pub fn draw(&self, textbox: &Textbox, target: &mut Image) {
        let open = ease_in_out(textbox.openness());
        if open < 0.05 {
            return;
        }
        let portrait = textbox.portrait();
        let speaker = portrait.and_then(|portrait| self.art.speaker(portrait));
        let side = portrait.map_or(0, |portrait| {
            portrait.side * if self.mirrored { -1 } else { 1 }
        });
        let on_right = side > 0;
        let (left, top) = self.corner(textbox, open);
        let height = BOX_HEIGHT * open;
        let center = (left + BOX_WIDTH / 2.0, top + height / 2.0);

        let box_name = speaker.map_or("default", |speaker| &speaker.box_name);
        let box_art = &self.art.boxes[box_name];
        draw_centered(target, &box_art.picture, center, (1.0, open));

        if textbox.waiting_for_input() {
            // Clear of a portrait on the right. Quirk: one with no side stands
            // on the left, but still moves the arrow.
            let right = if portrait.is_none() || side < 0 {
                BOX_WIDTH
            } else {
                BOX_WIDTH - PORTRAIT_SIZE - PORTRAIT_PADDING
            };
            let bob = if self.timer % 1.0 < 0.25 { 6.0 } else { 0.0 };
            let at = (left + right - 48.0, top + BOX_HEIGHT - 40.0 + bob);
            draw_centered(target, &self.art.button, at, (1.0, 1.0));
        }

        if let (Some(portrait), Some(speaker)) = (portrait, speaker) {
            let x = if on_right {
                BOX_WIDTH - PORTRAIT_SIZE - PORTRAIT_PADDING
            } else {
                PORTRAIT_PADDING
            };
            let position = (left + x + PORTRAIT_SIZE / 2.0, top + height * 0.5);
            self.draw_portrait(target, portrait, speaker, position, on_right, open);
        }
        if let Some(overlay) = &box_art.overlay {
            let mirror = if on_right { -1.0 } else { 1.0 };
            draw_centered(target, overlay, center, (mirror, open));
        }
        self.draw_page(textbox, target, (left, top), side, open);
    }

    /// Top left of the box, which slides up into place as it opens.
    fn corner(&self, textbox: &Textbox, open: f32) -> (f32, f32) {
        let margin = SCREEN_PADDING / 2.0;
        if textbox.fixed_position {
            return (SCREEN_PADDING + self.offset.0, margin + self.offset.1);
        }
        let top = match textbox.anchor() {
            Anchor::Top => margin,
            Anchor::Middle => (HUD_HEIGHT - BOX_HEIGHT) / 2.0,
            Anchor::Bottom => HUD_HEIGHT - margin - BOX_HEIGHT,
        };
        (
            SCREEN_PADDING,
            top + (BOX_HEIGHT / 2.0 * (1.0 - open)).trunc(),
        )
    }

    fn draw_portrait(
        &self,
        target: &mut Image,
        portrait: &Portrait,
        speaker: &Speaker,
        position: (f32, f32),
        on_right: bool,
        open: f32,
    ) {
        let Some(picture) = self.sprite.picture else {
            return;
        };
        let picture = &self.art.pictures[picture];
        let sign = |negative: bool| if negative { -1.0 } else { 1.0 };
        let bounce = 0.9 + self.wiggle.value() * 0.1;
        // The art faces right, so a portrait on the right is mirrored.
        let across = speaker.scale * sign(on_right != portrait.flipped);
        let squash = (BOX_HEIGHT * open - PORTRAIT_PADDING * 2.0) / PORTRAIT_SIZE;
        let down = speaker.scale * squash * sign(portrait.upside_down);
        let scale = (across * bounce, down * bounce);
        if scale.1.abs() <= 0.05 {
            return;
        }
        let mut place = |picture: &Picture, origin, tint| {
            let placement = Placement {
                position,
                origin,
                scale,
                rotation: 0.0,
                tint,
            };
            draw_clip(target, &picture.clip(), &placement);
        };
        place(picture, picture.center(), WHITE.faded(open));
        if speaker.glitchy {
            let noise = &self.art.noise[self.noise_frame];
            place(noise, picture.center(), WHITE.faded(0.2).faded(open));
        }
    }

    fn draw_page(
        &self,
        textbox: &Textbox,
        target: &mut Image,
        (left, top): (f32, f32),
        side: i32,
        open: f32,
    ) {
        // The box counts lines one pixel shorter than the font does.
        let metrics = self.font.size(self.base_size);
        let (lines, narrow) = Textbox::page_size(metrics.line_height);
        let height = lines as f32 * (metrics.line_height - 1) as f32;
        let padding = (BOX_HEIGHT - height) / 2.0;
        let beside_portrait = PORTRAIT_SIZE + PORTRAIT_PADDING;
        // Quirk: a portrait with no side narrows the text without moving it.
        let indent = if side < 0 { beside_portrait } else { 0.0 };
        let width = if textbox.portrait().is_some() {
            narrow as f32
        } else {
            BOX_WIDTH - padding * 2.0
        };

        let nodes = &textbox.text().nodes[textbox.start()..];
        let on_page = nodes.iter().take_while(|node| **node != Node::NewPage);
        let line_count = 1 + on_page.filter(|node| **node == Node::NewLine).count();
        let shrink = if line_count >= 4 { 0.75 } else { 1.0 };
        let style = TextStyle {
            position: (
                left + padding + indent + width / 2.0,
                top + padding + height * open / 2.0,
            ),
            justify: (0.5, 0.5),
            scale: (shrink, open * shrink),
            alpha: open,
            time: self.scene_time,
            shake_seed: self.shake_seed,
        };
        draw_text(target, &self.font, self.base_size, nodes, &style);
    }
}

// ---------------------------------------------------------------------------
// MiniTextbox
// ---------------------------------------------------------------------------

/// The parts of a [`MiniTextbox`] that only matter on screen. Make one per box.
///
/// The scene's [`crate::dialog::Host`] must forward `show_portrait`,
/// `begin_animation_playing` and `animate_portrait` to the methods of those
/// names. Nothing else is asked of it.
#[derive(Clone)]
pub struct MiniTextboxView {
    art: Rc<DialogArt>,
    font: Rc<Font>,
    base_size: f32,

    random: Random,
    /// Real seconds since the scene began.
    scene_time: f32,
    shake_seed: i32,
    sprite: PortraitSprite,
    /// Set once the box is fully open. The game shows no face before that.
    portrait: Option<Portrait>,
    /// The begin animation, if there is one.
    beginning: Option<String>,
    /// Whether the last animation asked for was the talk one.
    speaking: bool,
}

impl MiniTextboxView {
    /// Takes the same as [`TextboxView::new`].
    pub fn new(
        art: Rc<DialogArt>,
        font: Rc<Font>,
        base_size: f32,
        scene_time: f32,
        seed: i32,
    ) -> Self {
        Self {
            art,
            font,
            base_size,
            random: Random::new(seed),
            scene_time,
            shake_seed: 0,
            sprite: PortraitSprite::default(),
            portrait: None,
            beginning: None,
            speaking: false,
        }
    }

    /// For [`crate::dialog::Host::show_portrait`]. Without a begin animation,
    /// [`MiniTextboxView::update`] starts the talk one in the same frame.
    pub fn show_portrait(&mut self, portrait: &Portrait) -> bool {
        self.portrait = Some(portrait.clone());
        let begins = self.play("begin");
        if begins {
            self.beginning.clone_from(&self.sprite.animation);
        }
        begins
    }

    /// For [`crate::dialog::Host::begin_animation_playing`].
    pub fn begin_animation_playing(&self) -> bool {
        self.beginning.is_some() && self.sprite.animation == self.beginning
    }

    /// For [`crate::dialog::Host::animate_portrait`].
    pub fn animate_portrait(&mut self, delta: f32) {
        let portrait = self.portrait.as_ref();
        if let Some(speaker) = portrait.and_then(|portrait| self.art.speaker(portrait)) {
            self.sprite.update(speaker, delta, &mut self.random);
        }
    }

    /// Advances the rest by one frame. Call it right after
    /// [`MiniTextbox::update`], with the same `raw_delta`.
    pub fn update(&mut self, textbox: &MiniTextbox, raw_delta: f32) {
        // The game picks animations after it has advanced them, so a new one
        // keeps its first frame until the next update.
        if self.portrait.is_some() && !self.begin_animation_playing() {
            if textbox.talking() {
                if !self.speaking {
                    self.play("talk");
                    self.speaking = true;
                }
            } else if self.speaking {
                self.play("idle");
                self.speaking = false;
            }
        }
        // The game shakes this text anew each frame, unlike a textbox's.
        self.shake_seed = self.random.next();
        self.scene_time += raw_delta;
    }

    /// Returns whether the speaker has this animation.
    fn play(&mut self, kind: &str) -> bool {
        let Some(portrait) = &self.portrait else {
            return false;
        };
        let id = animation_id(kind, portrait);
        let speaker = self.art.speaker(portrait);
        let speaker = speaker.filter(|speaker| speaker.animations.contains_key(&id));
        if let Some(speaker) = speaker {
            self.sprite.play(speaker, id);
        }
        speaker.is_some()
    }

    /// Draws the box over `target`, which must be 16:9. The game draws none
    /// while it is paused, a retry kills the player or a cutscene is skipped.
    pub fn draw(&self, textbox: &MiniTextbox, target: &mut Image) {
        let open = textbox.openness();
        if open <= 0.0 {
            return;
        }
        let art = self.art.mini_box(&textbox.text().nodes);
        draw_centered(target, art, MINI_CENTER, (1.0, open));

        // The side, flips and static of the big textbox do not apply here.
        let left = MINI_CENTER.0 + MINI_LEFT;
        let speaker = textbox.portrait().and_then(|p| self.art.speaker(p));
        if let (Some(speaker), Some(picture)) = (speaker, self.sprite.picture) {
            let position = (left + MINI_PORTRAIT_SIZE / 2.0, MINI_CENTER.1);
            let scale = speaker.scale * (MINI_PORTRAIT_SIZE / PORTRAIT_SIZE);
            let picture = &self.art.pictures[picture];
            draw_centered(target, picture, position, (scale, scale * open));
        }

        // Only revealed text counts towards the height, so a first line moves up
        // when the second one starts.
        let style = TextStyle {
            position: (left + MINI_PORTRAIT_SIZE + MINI_TEXT_GAP, MINI_CENTER.1),
            justify: (0.0, 0.5),
            scale: (MiniTextbox::TEXT_SCALE, MiniTextbox::TEXT_SCALE * open),
            alpha: 1.0,
            time: self.scene_time,
            shake_seed: self.shake_seed,
        };
        draw_text(
            target,
            &self.font,
            self.base_size,
            textbox.visible(),
            &style,
        );
    }
}

fn animation_id(kind: &str, portrait: &Portrait) -> String {
    let face = portrait.animation.as_deref().unwrap_or("");
    format!("{kind}_{}", face.to_ascii_lowercase())
}

fn draw_centered(target: &mut Image, picture: &Picture, at: (f32, f32), scale: (f32, f32)) {
    let placement = Placement {
        position: at,
        origin: picture.center(),
        scale,
        rotation: 0.0,
        tint: WHITE,
    };
    draw_clip(target, &picture.clip(), &placement);
}

/// The game's `Ease.CubeInOut`.
fn ease_in_out(t: f32) -> f32 {
    let cube = |t: f32| t * t * t;
    if t <= 0.5 {
        cube(t * 2.0) / 2.0
    } else {
        (1.0 - cube(1.0 - (t * 2.0 - 1.0))) / 2.0 + 0.5
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dialog::{Color, Glyph, Text};

    const FONT: &str = r#"<font>
        <info face="Test" size="4"/>
        <common lineHeight="5"/>
        <pages><page id="0" file="test_0.png"/></pages>
        <chars>
          <char id="65" x="0" y="0" width="2" height="2" xoffset="1" yoffset="2" xadvance="4" page="0"/>
          <char id="12354" x="2" y="1" width="3" height="3" xoffset="0" yoffset="0" xadvance="6" page="0"/>
        </chars>
        <kernings><kerning first="65" second="12354" amount="-1"/></kernings>
        </font>"#;

    fn solid(width: u32, height: u32, color: [u8; 4]) -> Image {
        Image {
            width,
            height,
            rgba: color.repeat((width * height) as usize),
        }
    }

    /// A page of 8x8 pixels from which an atlas trimmed one pixel all round.
    fn trimmed_page(_: &str) -> Result<Picture, String> {
        Ok(Picture {
            image: solid(6, 6, [255; 4]),
            offset: (1, 1),
            size: (8, 8),
        })
    }

    fn font() -> Font {
        let size = FontSize::parse(FONT, "Test", trimmed_page).unwrap();
        Font {
            sizes: vec![size.unwrap()],
        }
    }

    fn glyph(character: char, position: f32) -> Node {
        Node::Glyph(Glyph {
            index: 0,
            character,
            position,
            line: 0,
            page: 0,
            delay: 0.0,
            line_width: 9.0,
            color: Color::rgb(200, 100, 0),
            scale: 1.0,
            rotation: 0.0,
            y_offset: 0.0,
            fade: 1.0,
            shake: false,
            wave: false,
            impact: false,
            punctuation: false,
        })
    }

    /// Corners of the drawn pixels: left, top, and one past right and bottom.
    fn bounds(image: &Image) -> Option<[usize; 4]> {
        let width = image.width as usize;
        let drawn = image.rgba.as_chunks::<4>().0.iter().enumerate();
        drawn
            .filter(|(_, pixel)| pixel[3] > 0)
            .map(|(index, _)| (index % width, index / width))
            .fold(None, |bounds: Option<[usize; 4]>, (x, y)| {
                let [left, top, right, bottom] = bounds.unwrap_or([x, y, x, y]);
                Some([left.min(x), top.min(y), right.max(x + 1), bottom.max(y + 1)])
            })
    }

    #[test]
    fn reads_metrics_and_cuts_glyphs_to_a_trimmed_page() {
        let font = font();
        let size = font.size(4.0);
        assert_eq!(size.line_height(), 5);
        assert_eq!(size.advance('A'), Some(4));
        assert_eq!(size.advance('B'), None);
        assert_eq!(size.kerning('A', 'あ'), -1);
        assert_eq!(size.kerning('あ', 'A'), 0);

        // 'A' starts in the trimmed border, so it lost a row and a column.
        let glyph = &size.glyphs[&'A'];
        let (x, y, width, height) = (0, 0, 1, 1);
        assert_eq!(
            glyph.clip,
            Rect {
                x,
                y,
                width,
                height
            }
        );
        assert_eq!(glyph.clip_offset, (1.0, 1.0));

        assert!(
            FontSize::parse(FONT, "Other", trimmed_page)
                .unwrap()
                .is_none()
        );
        let broken = FONT.replace("page=\"0\"", "page=\"3\"");
        assert!(FontSize::parse(&broken, "Test", trimmed_page).is_err());
    }

    #[test]
    fn places_text_by_its_justified_block() {
        let font = font();
        let nodes = [
            glyph('あ', 0.0),
            Node::NewLine,
            glyph('あ', 6.0),
            Node::NewPage,
            glyph('あ', 500.0),
        ];
        let mut style = TextStyle {
            position: (100.0, 50.0),
            justify: (0.0, 0.0),
            scale: (1.0, 1.0),
            alpha: 1.0,
            time: 0.0,
            shake_seed: 0,
        };
        let mut target = solid(1920, 80, [0; 4]);
        draw_text(&mut target, &font, 4.0, &nodes, &style);
        assert_eq!(bounds(&target), Some([100, 50, 109, 58]));
        assert_eq!(
            target.rgba[(50 * 1920 + 100) * 4..][..4],
            [200, 100, 0, 255]
        );

        // The block is 9 wide and two 5 pixel lines high.
        style.justify = (1.0, 1.0);
        let mut target = solid(1920, 80, [0; 4]);
        draw_text(&mut target, &font, 4.0, &nodes, &style);
        assert_eq!(bounds(&target), Some([91, 40, 100, 48]));
    }

    #[test]
    fn mirrors_blends_and_scales_to_the_target() {
        // Left texel opaque red, right texel half-transparent green.
        let picture = Picture::whole(Image {
            width: 2,
            height: 1,
            rgba: vec![255, 0, 0, 255, 0, 128, 0, 128],
        });
        let mut placement = Placement {
            position: (10.0, 0.0),
            origin: (0.0, 0.0),
            scale: (1.0, 1.0),
            rotation: 0.0,
            tint: WHITE,
        };
        let mut target = solid(1920, 1, [0, 0, 200, 255]);
        draw_clip(&mut target, &picture.clip(), &placement);
        assert_eq!(target.rgba[40..48], [255, 0, 0, 255, 0, 128, 100, 255]);

        placement.scale.0 = -1.0;
        let mut target = solid(1920, 1, [0, 0, 200, 255]);
        draw_clip(&mut target, &picture.clip(), &placement);
        assert_eq!(target.rgba[32..40], [0, 128, 100, 255, 255, 0, 0, 255]);

        // At half size, 4 units of interface space cover 2 pixels.
        placement.scale = (2.0, 4.0);
        let mut target = solid(960, 4, [0; 4]);
        draw_clip(&mut target, &picture.clip(), &placement);
        assert_eq!(bounds(&target), Some([5, 0, 7, 2]));
    }

    #[test]
    fn reads_frame_lists_and_choices() {
        assert_eq!(
            parse_frames("0-2,5*2,3-1").unwrap(),
            [0, 1, 2, 5, 5, 3, 2, 1]
        );
        assert!(parse_frames("").is_err());
        assert!(parse_frames("1-x").is_err());
        let choices = parse_choices("Idle:4, blink").unwrap();
        assert_eq!(choices, [("idle".to_owned(), 4), ("blink".to_owned(), 1)]);
        assert!(parse_choices("idle:0").is_err());
    }

    /// One speaker, Theo, whose sad face is picture 0 when it begins, 1 when
    /// idle and 2 when talking.
    fn art() -> DialogArt {
        let animation = |frame, delay, next: &[&str]| Animation {
            path: String::new(),
            delay,
            numbers: Vec::new(),
            frames: vec![frame],
            next: next.iter().map(|id| ((*id).to_owned(), 1)).collect(),
        };
        let speaker = Speaker {
            box_name: "theo".into(),
            scale: 1.5,
            glitchy: false,
            animations: HashMap::from([
                ("begin_sad".into(), animation(0, 0.1, &[])),
                ("idle_sad".into(), animation(1, 0.1, &["idle_sad"])),
                ("talk_sad".into(), animation(2, 0.1, &["talk_sad"])),
            ]),
        };
        let plain = Speaker {
            box_name: "plain".into(),
            ..speaker.clone()
        };
        let picture = |width, height| Picture::whole(solid(width, height, [255; 4]));
        let art = |mini| BoxArt {
            picture: picture(1, 1),
            overlay: None,
            mini,
        };
        DialogArt {
            boxes: HashMap::from([
                ("default".into(), art(Some(picture(100, 40)))),
                ("theo".into(), art(Some(picture(200, 40)))),
                ("plain".into(), art(None)),
            ]),
            speakers: HashMap::from([("theo".into(), speaker), ("granny".into(), plain)]),
            pictures: (0..3).map(|_| picture(160, 160)).collect(),
            noise: vec![picture(1, 1)],
            button: picture(1, 1),
        }
    }

    fn sad(sprite: &str) -> Portrait {
        Portrait {
            sprite: Some(sprite.into()),
            animation: Some("Sad".into()),
            ..Portrait::default()
        }
    }

    fn spoken(delay: f32) -> Node {
        let mut node = glyph('A', 0.0);
        if let Node::Glyph(glyph) = &mut node {
            glyph.delay = delay;
        }
        node
    }

    #[test]
    fn plays_begin_then_idle_then_talk() {
        struct Scene(TextboxView);
        impl crate::dialog::Host for Scene {
            fn continue_pressed(&self) -> bool {
                false
            }
            fn has_portrait(&self, portrait: &Portrait) -> bool {
                self.0.has_portrait(portrait)
            }
            fn show_portrait(&mut self, portrait: &Portrait, restart: bool) -> bool {
                self.0.show_portrait(portrait, restart)
            }
            fn begin_animation_playing(&self) -> bool {
                self.0.begin_animation_playing()
            }
            fn animate_portrait(&mut self, delta: f32) {
                self.0.animate_portrait(delta);
            }
        }
        let mut scene = Scene(TextboxView::new(
            Rc::new(art()),
            Rc::new(font()),
            4.0,
            0.0,
            1,
        ));
        let text = Text {
            nodes: vec![
                Node::Portrait(sad("THEO")),
                spoken(0.1),
                Node::Wait(1.0),
                Node::NewPage,
                glyph('A', 0.0),
            ],
        };
        let mut textbox = Textbox::new(text.clone());

        let mut shown = Vec::new();
        for _ in 0..60 {
            textbox.update(1.0 / 60.0, 1.0 / 60.0, &mut scene);
            scene.0.update(&textbox, 1.0 / 60.0, 1.0 / 60.0);
            shown.push(scene.0.sprite.picture.unwrap());
        }
        shown.dedup();
        // Begin, idle until the text starts, one spoken letter, then silence.
        assert_eq!(shown, [0, 1, 2, 1]);
        assert!(scene.0.idling);

        // A skip runs through the begin animation without `view.update`.
        let mut textbox = Textbox::new(text);
        assert!(textbox.skip_to_page(1, 1.0 / 60.0, 1.0 / 60.0, &mut scene));
        scene.0.update(&textbox, 1.0 / 60.0, 1.0 / 60.0);
        // The new page's first letter is already being spoken.
        assert_eq!(scene.0.sprite.animation.as_deref(), Some("talk_sad"));
    }

    #[test]
    fn mini_textbox_opens_blank_then_begins_talks_and_idles() {
        struct Scene(MiniTextboxView);
        impl crate::dialog::Host for Scene {
            fn continue_pressed(&self) -> bool {
                false
            }
            fn has_portrait(&self, _: &Portrait) -> bool {
                true
            }
            fn show_portrait(&mut self, portrait: &Portrait, _: bool) -> bool {
                self.0.show_portrait(portrait)
            }
            fn begin_animation_playing(&self) -> bool {
                self.0.begin_animation_playing()
            }
            fn animate_portrait(&mut self, delta: f32) {
                self.0.animate_portrait(delta);
            }
        }
        let start = |sprites: &[&str]| {
            let mut nodes: Vec<_> = sprites.iter().map(|s| Node::Portrait(sad(s))).collect();
            nodes.extend([spoken(0.1), spoken(0.1)]);
            let view = MiniTextboxView::new(Rc::new(art()), Rc::new(font()), 4.0, 0.0, 1);
            (MiniTextbox::new(Text { nodes }), Scene(view))
        };
        let drawn = |textbox: &MiniTextbox, scene: &Scene| {
            let mut target = solid(1920, 270, [0; 4]);
            scene.0.draw(textbox, &mut target);
            bounds(&target)
        };

        let (mut textbox, mut scene) = start(&["THEO"]);
        let mut shown = Vec::new();
        while textbox.is_open() {
            textbox.update(1.0 / 60.0, 1.0 / 60.0, &mut scene);
            scene.0.update(&textbox, 1.0 / 60.0);
            if textbox.openness() > 0.0 && scene.0.portrait.is_none() {
                // Only the box, squashed about its centre.
                let [left, top, right, bottom] = drawn(&textbox, &scene).unwrap();
                assert_eq!((left, right), (860, 1060));
                assert!(top + bottom == 260 && bottom - top < 40);
            }
            shown.push(scene.0.sprite.picture);
        }
        shown.dedup();
        assert_eq!(shown, [None, Some(0), Some(2), Some(1)]);
        assert_eq!(drawn(&textbox, &scene), None);

        // The portrait is the last one's, but Granny has no small box, so the
        // box stays Theo's. The portrait is 112 pixels wide.
        let (mut textbox, mut scene) = start(&["theo", "granny"]);
        while scene.0.portrait.is_none() {
            textbox.update(1.0 / 60.0, 1.0 / 60.0, &mut scene);
            scene.0.update(&textbox, 1.0 / 60.0);
        }
        assert_eq!(textbox.portrait(), Some(&sad("granny")));
        assert_eq!(drawn(&textbox, &scene), Some([132, 74, 1060, 186]));

        // Dismissed before it spoke, it keeps the face it had.
        textbox.dismiss();
        for _ in 0..10 {
            textbox.update(1.0 / 60.0, 1.0 / 60.0, &mut scene);
            scene.0.update(&textbox, 1.0 / 60.0);
        }
        assert_eq!(scene.0.sprite.picture, Some(0));
    }
}
