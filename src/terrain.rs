//! Picks and draws the tile art for a map's terrain.
//!
//! A map stores terrain as one tileset ID per tile. `ForegroundTiles.xml` and
//! `BackgroundTiles.xml` say which image to use for each ID, given which of the
//! tile's neighbours are solid. The game does this for the whole map at once,
//! not room by room: a room's edge tiles depend on what lies past the edge, and
//! one random sequence picks among equal variants. So does this module, with
//! the same sequence, which makes every tile the one the game shows.
//!
//! ```ignore
//! let art = TileArt::load(&content.root().join("Graphics"), &atlas, &textures)?;
//! let mut terrain = Terrain::new(&map, &art)?;
//! // Each tick, then each frame. The camera is in world pixels.
//! terrain.update(&art, camera, 1.0 / 60.0);
//! terrain.draw_background(&art, camera, frame);
//! terrain.draw_foreground(&art, camera, frame);
//! terrain.draw_ice(&art, camera, frame);
//!
//! // On entering a room, then each frame wherever each block now is.
//! let blocks = terrain.room_blocks(room, &art, |entity| !is_gone(entity))?;
//! blocks[0].tiles.draw(&art, position, 1.0, camera, frame);
//! ```

use std::collections::{HashMap, HashSet};
use std::fs;
use std::ops::Range;
use std::path::Path;
use std::rc::Rc;

use crate::atlas::{Atlas, Image, Sprite};
use crate::maps::{AIR, Entity, Map, Rect, Room, TILE_SIZE, TileGrid};
use crate::runtime::{Frame, HEIGHT, Random, WIDTH};

impl Random {
    pub(crate) fn choose<'a, T>(&mut self, choices: &'a [T]) -> &'a T {
        &choices[self.below(choices.len())]
    }
}

/// One 8x8 image: a sheet from [`TileArt::sheets`] and a position in tiles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tile {
    pub sheet: u16,
    pub x: u8,
    pub y: u8,
}

/// A tileset image at its full, untrimmed size.
pub struct Sheet {
    /// Gameplay atlas key, such as `tilesets/dirt`.
    pub name: String,
    pub image: Image,
}

impl Sheet {
    fn columns(&self) -> u32 {
        self.image.width / TILE_SIZE as u32
    }

    fn rows(&self) -> u32 {
        self.image.height / TILE_SIZE as u32
    }
}

/// Tile images and the rules that choose among them. Load once for all maps.
pub struct TileArt {
    pub sheets: Vec<Sheet>,
    foreground: Rules,
    background: Rules,
    animations: Vec<Animation>,
    /// The sheet that hand-placed scenery tiles index.
    scenery: u16,
    /// Variants of the ice on top of Core's ground.
    ice: Vec<Image>,
}

/// A looping sprite that decorates a tile, such as the grass on dirt.
struct Animation {
    name: String,
    /// Seconds per frame.
    delay: f32,
    /// Top left of the frame, relative to that of the tile.
    offset: (i32, i32),
    frames: Vec<Image>,
}

const ICE: &str = "scenery/iceSurface";

type Rules = HashMap<char, Tileset>;

#[derive(Default)]
struct Tileset {
    /// IDs treated as empty when they border this one. `*` means all others.
    ignores: HashSet<char>,
    /// Most specific first.
    masks: Vec<Mask>,
    /// For a tile with solid tiles all round it and two tiles away.
    center: Choices,
    /// For a tile with solid tiles all round it but a gap two tiles away.
    padding: Choices,
}

struct Mask {
    /// The 3x3 block around the tile, in rows from the top. `None` matches both.
    solid: [Option<bool>; 9],
    choices: Choices,
}

impl Mask {
    fn parse(text: &str) -> Result<Mask, String> {
        let mut solid = Vec::with_capacity(9);
        for cell in text.chars() {
            match cell {
                '0' => solid.push(Some(false)),
                '1' => solid.push(Some(true)),
                'x' | 'X' => solid.push(None),
                _ => {} // Separators.
            }
        }
        Ok(Mask {
            solid: solid
                .try_into()
                .map_err(|_| format!("mask {text:?} does not have nine cells"))?,
            choices: Choices::default(),
        })
    }

    fn matches(&self, around: &[bool; 9]) -> bool {
        let mut cells = self.solid.iter().zip(around);
        cells.all(|(wanted, solid)| wanted.is_none_or(|wanted| wanted == *solid))
    }

    fn wildcards(&self) -> usize {
        self.solid.iter().filter(|cell| cell.is_none()).count()
    }
}

/// Equally good images for a tile, and animations to put on top.
#[derive(Default)]
struct Choices {
    tiles: Vec<Tile>,
    /// Indices into [`TileArt::animations`].
    sprites: Vec<usize>,
}

impl Choices {
    /// Picks an image, and an animation with its first frame if there are any.
    fn pick(&self, art: &TileArt, random: &mut Random) -> (Tile, Option<(usize, usize)>) {
        let tile = *random.choose(&self.tiles);
        let sprite = (!self.sprites.is_empty()).then(|| {
            let animation = *random.choose(&self.sprites);
            let frame_count = art.animations[animation].frames.len();
            (animation, random.below(frame_count))
        });
        (tile, sprite)
    }
}

impl Tileset {
    fn connects_to(&self, own_id: char, other: char) -> bool {
        !is_empty(other)
            && (other == own_id || !(self.ignores.contains(&other) || self.ignores.contains(&'*')))
    }

    /// Finds the images that suit a solid tile, if any mask describes its
    /// neighbours. `solid` is asked about those, and `solid_far` about the
    /// tiles two away.
    fn choices_for(
        &self,
        x: i32,
        y: i32,
        solid: impl Fn(i32, i32) -> bool,
        solid_far: impl Fn(i32, i32) -> bool,
    ) -> Option<&Choices> {
        let around: [bool; 9] =
            std::array::from_fn(|index| solid(x + index as i32 % 3 - 1, y + index as i32 / 3 - 1));
        if around.contains(&false) {
            let mask = self.masks.iter().find(|mask| mask.matches(&around));
            return mask.map(|mask| &mask.choices);
        }
        let deep = [(x - 2, y), (x + 2, y), (x, y - 2), (x, y + 2)]
            .into_iter()
            .all(|(x, y)| solid_far(x, y));
        Some(if deep { &self.center } else { &self.padding })
    }
}

fn is_empty(id: char) -> bool {
    id == AIR || id == '\0'
}

impl TileArt {
    /// `graphics` is the game's `Content/Graphics` folder. `atlas` is its
    /// `Gameplay` atlas and `textures` are all of that atlas's textures.
    pub fn load(graphics: &Path, atlas: &Atlas, textures: &[Image]) -> Result<TileArt, String> {
        let read = |file: &str| {
            let path = graphics.join(file);
            fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))
        };
        let mut art = TileArt {
            sheets: Vec::new(),
            foreground: Rules::new(),
            background: Rules::new(),
            animations: Vec::new(),
            scenery: 0,
            ice: images(ICE, atlas, textures)?,
        };
        art.scenery = art.add_sheet("tilesets/scenery", atlas, textures)?;

        // The tilesets refer to animations by name, so those come first.
        let in_file = |file: &'static str| move |error| format!("{file}: {error}");
        let file = "AnimatedTiles.xml";
        art.animations = parse_animations(&read(file)?, atlas, textures).map_err(in_file(file))?;
        let file = "BackgroundTiles.xml";
        art.background = art
            .parse_rules(&read(file)?, atlas, textures)
            .map_err(in_file(file))?;
        let file = "ForegroundTiles.xml";
        art.foreground = art
            .parse_rules(&read(file)?, atlas, textures)
            .map_err(in_file(file))?;
        Ok(art)
    }

    fn add_sheet(&mut self, name: &str, atlas: &Atlas, textures: &[Image]) -> Result<u16, String> {
        let index = u16::try_from(self.sheets.len()).map_err(|_| "too many tilesets")?;
        let sprite = atlas
            .sprite(name)
            .ok_or_else(|| format!("the atlas has no {name:?}"))?;
        self.sheets.push(Sheet {
            name: name.to_owned(),
            image: untrimmed(sprite, textures)?,
        });
        Ok(index)
    }

    fn parse_rules(
        &mut self,
        xml: &str,
        atlas: &Atlas,
        textures: &[Image],
    ) -> Result<Rules, String> {
        let mut rules = Rules::new();
        // The `<set>` tags of each tileset so far, for `copy` to use again.
        let mut sets_by_id: HashMap<char, Vec<Tag>> = HashMap::new();
        let mut tags = parse_tags(xml)?.into_iter().peekable();
        while let Some(tag) = tags.next() {
            if tag.name != "Tileset" {
                continue;
            }
            let mut sets = Vec::new();
            while let Some(set) = tags.next_if(|tag| tag.name == "set") {
                sets.push(set);
            }

            let id = tag.id("id")?;
            let sheet = self.add_sheet(
                &format!("tilesets/{}", tag.require("path")?),
                atlas,
                textures,
            )?;
            let mut tileset = Tileset::default();
            self.add_sets(&mut tileset, sheet, &sets)?;
            // A copy takes the other tileset's rules on top of its own, so where
            // both have a `center`, the tile is picked from the two lists joined.
            if tag.get("copy").is_some() {
                let source = tag.id("copy")?;
                let copied = sets_by_id
                    .get(&source)
                    .ok_or_else(|| format!("tileset {id:?} copies {source:?} before it exists"))?;
                self.add_sets(&mut tileset, sheet, copied)?;
            }
            // Among equally specific masks the first in the file wins. The
            // game's sort only keeps that order for up to 16 masks, but in its
            // files no larger tileset has two such masks for the same tile.
            tileset.masks.sort_by_key(Mask::wildcards);
            let ignores = tag.get("ignores").unwrap_or("").split(',');
            tileset.ignores = ignores.filter_map(|id| id.chars().next()).collect();

            // A tile with no gap near it must always get an image.
            if tileset.center.tiles.is_empty() || tileset.padding.tiles.is_empty() {
                return Err(format!("tileset {id:?} needs both center and padding"));
            }

            sets_by_id.insert(id, sets);
            if rules.insert(id, tileset).is_some() {
                return Err(format!("tileset {id:?} is defined twice"));
            }
        }
        Ok(rules)
    }

    /// The tile for an index into the scenery sheet. Negative means none.
    fn scenery_tile(&self, index: i32) -> Result<Option<Tile>, String> {
        let Ok(index) = u32::try_from(index) else {
            return Ok(None);
        };
        let sheet = &self.sheets[usize::from(self.scenery)];
        match (
            u8::try_from(index % sheet.columns()),
            u8::try_from(index / sheet.columns()),
        ) {
            (Ok(x), Ok(y)) if u32::from(y) < sheet.rows() => Ok(Some(Tile {
                sheet: self.scenery,
                x,
                y,
            })),
            _ => Err(format!("{} has no tile {index}", sheet.name)),
        }
    }

    /// Adds `<set>` rules, taking the images from `sheet`.
    fn add_sets(&self, tileset: &mut Tileset, sheet: u16, sets: &[Tag]) -> Result<(), String> {
        let source = &self.sheets[usize::from(sheet)];
        for set in sets {
            let choices = match set.require("mask")? {
                "center" => &mut tileset.center,
                "padding" => &mut tileset.padding,
                text => {
                    tileset.masks.push(Mask::parse(text)?);
                    &mut tileset.masks.last_mut().unwrap().choices
                }
            };
            for position in set.require("tiles")?.split(';') {
                let (x, y) = position
                    .split_once(',')
                    .and_then(|(x, y)| Some((x.trim().parse().ok()?, y.trim().parse().ok()?)))
                    .filter(|&(x, y)| {
                        u32::from(x) < source.columns() && u32::from(y) < source.rows()
                    })
                    .ok_or_else(|| format!("{} has no tile {position:?}", source.name))?;
                choices.tiles.push(Tile { sheet, x, y });
            }
            for name in set.get("sprites").into_iter().flat_map(|s| s.split(',')) {
                let index = self.animations.iter().position(|a| a.name == name);
                choices
                    .sprites
                    .push(index.ok_or_else(|| format!("unknown animated tile {name:?}"))?);
            }
        }
        Ok(())
    }
}

fn parse_animations(
    xml: &str,
    atlas: &Atlas,
    textures: &[Image],
) -> Result<Vec<Animation>, String> {
    let mut animations = Vec::new();
    for tag in parse_tags(xml)?.iter().filter(|tag| tag.name == "sprite") {
        let number = |key| -> Result<f32, String> {
            let text = tag.require(key)?;
            text.parse()
                .map_err(|_| format!("{key} is {text:?}, not a number"))
        };
        // The game places a frame's origin at the tile's centre plus `pos`.
        let half = TILE_SIZE as f32 / 2.0;
        animations.push(Animation {
            name: tag.require("name")?.to_owned(),
            delay: number("delay")?,
            offset: (
                (half + number("posX")? - number("origX")?) as i32,
                (half + number("posY")? - number("origY")?) as i32,
            ),
            frames: images(tag.require("path")?, atlas, textures)?,
        });
    }
    Ok(animations)
}

/// All images of a numbered series, of which there must be some.
fn images(prefix: &str, atlas: &Atlas, textures: &[Image]) -> Result<Vec<Image>, String> {
    let images = atlas
        .frames(prefix)
        .map(|sprite| untrimmed(sprite, textures))
        .collect::<Result<Vec<_>, _>>()?;
    if images.is_empty() {
        return Err(format!("the atlas has no images for {prefix:?}"));
    }
    Ok(images)
}

/// Puts back the transparent border that the atlas packer cut off.
fn untrimmed(sprite: &Sprite, textures: &[Image]) -> Result<Image, String> {
    let error = |reason: &str| format!("sprite {:?}: {reason}", sprite.name);
    let stored = textures
        .get(sprite.source)
        .ok_or_else(|| error("its texture is not loaded"))?
        .region(sprite.clip)
        .map_err(|e| error(&e.to_string()))?;
    let size = sprite.width as usize * sprite.height as usize * 4;
    let mut full = Image {
        width: sprite.width,
        height: sprite.height,
        rgba: vec![0; if stored.rgba.is_empty() { 0 } else { size }],
    };
    let (Ok(left), Ok(top)) = (
        usize::try_from(sprite.draw_offset.0),
        usize::try_from(sprite.draw_offset.1),
    ) else {
        return Err(error("it starts outside its frame"));
    };
    let row_bytes = stored.width as usize * 4;
    if left + stored.width as usize > full.width as usize
        || top + stored.height as usize > full.height as usize
    {
        return Err(error("it is larger than its frame"));
    }
    if row_bytes > 0 {
        for (row, pixels) in stored.rgba.chunks_exact(row_bytes).enumerate() {
            let start = ((top + row) * full.width as usize + left) * 4;
            full.rgba[start..start + row_bytes].copy_from_slice(pixels);
        }
    }
    Ok(full)
}

/// An opening XML tag.
#[derive(Debug, PartialEq)]
pub(crate) struct Tag {
    pub(crate) name: String,
    attributes: Vec<(String, String)>,
}

impl Tag {
    pub(crate) fn get(&self, key: &str) -> Option<&str> {
        let (_, value) = self.attributes.iter().find(|(name, _)| name == key)?;
        Some(value)
    }

    pub(crate) fn require(&self, key: &str) -> Result<&str, String> {
        self.get(key)
            .ok_or_else(|| format!("<{}> has no {key:?} attribute", self.name))
    }

    /// A tileset ID, which is a single character.
    fn id(&self, key: &str) -> Result<char, String> {
        let text = self.require(key)?;
        let mut characters = text.chars();
        match (characters.next(), characters.next()) {
            (Some(id), None) => Ok(id),
            _ => Err(format!("{key} is {text:?}, not one character")),
        }
    }
}

/// Lists a document's opening tags in order. The tile files need no more: their
/// nesting is fixed and they have no text. Entities such as `&amp;` are errors.
pub(crate) fn parse_tags(xml: &str) -> Result<Vec<Tag>, String> {
    let mut tags = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find('<') {
        rest = &rest[start..];
        let skip_to = |end: &str| {
            let at = rest.find(end).ok_or_else(|| format!("missing {end:?}"))?;
            Ok::<_, String>(&rest[at + end.len()..])
        };
        if rest.starts_with("<!--") {
            rest = skip_to("-->")?;
            continue;
        }
        if rest.starts_with("</") || rest.starts_with("<?") {
            rest = skip_to(">")?;
            continue;
        }

        let name_end = rest[1..]
            .find(|c: char| c.is_whitespace() || c == '/' || c == '>')
            .ok_or("the last tag is cut off")?;
        let name = &rest[1..1 + name_end];
        let mut attributes = Vec::new();
        rest = rest[1 + name_end..].trim_start();
        while !rest.starts_with(['/', '>']) {
            let bad = || format!("<{name}> has a malformed attribute");
            let (key, after) = rest.split_once('=').ok_or_else(bad)?;
            let after = after.trim_start();
            let quote = after.chars().next().filter(|c| matches!(c, '"' | '\''));
            let (value, after) = quote
                .and_then(|quote| after[1..].split_once(quote))
                .filter(|(value, _)| !value.contains(['&', '<']))
                .ok_or_else(bad)?;
            attributes.push((key.trim_end().to_owned(), value.to_owned()));
            rest = after.trim_start();
        }
        tags.push(Tag {
            name: name.to_owned(),
            attributes,
        });
    }
    Ok(tags)
}

/// Side of a [`Grid`] block, in tiles. The game stores maps in blocks of this
/// size and picks tiles block by block, so it affects which variants come up.
const BLOCK: usize = 50;

/// Cells over an area of the world, addressed by world tile. Only blocks with
/// something in them take memory, since maps are mostly empty space: Farewell
/// spans 45 million tiles.
#[derive(Clone)]
struct Grid<T> {
    area: Rect,
    /// Row by row, as are the cells of each block.
    blocks: Vec<Option<Box<[T]>>>,
    /// What `get` gives for missing blocks and outside the area.
    empty: T,
}

impl<T: Copy + PartialEq> Grid<T> {
    fn new(area: Rect, empty: T) -> Self {
        let mut grid = Grid {
            area,
            blocks: Vec::new(),
            empty,
        };
        let count = grid.block_columns() * (area.height as usize).div_ceil(BLOCK);
        grid.blocks.resize_with(count, || None);
        grid
    }

    fn block_columns(&self) -> usize {
        (self.area.width as usize).div_ceil(BLOCK)
    }

    /// The block that holds a cell, and the cell's place in the block.
    fn locate(&self, x: i32, y: i32) -> Option<(usize, usize)> {
        contains(&self.area, x, y).then(|| {
            let (x, y) = ((x - self.area.x) as usize, (y - self.area.y) as usize);
            (
                y / BLOCK * self.block_columns() + x / BLOCK,
                y % BLOCK * BLOCK + x % BLOCK,
            )
        })
    }

    fn get(&self, x: i32, y: i32) -> T {
        self.locate(x, y)
            .and_then(|(block, cell)| Some(self.blocks[block].as_ref()?[cell]))
            .unwrap_or(self.empty)
    }

    /// Like `get`, but the outermost cells go on for ever.
    fn nearest(&self, x: i32, y: i32) -> T {
        let area = self.area;
        self.get(
            x.clamp(area.x, area.x + area.width - 1),
            y.clamp(area.y, area.y + area.height - 1),
        )
    }

    /// Does nothing outside the area.
    fn set(&mut self, x: i32, y: i32, value: T) {
        let empty = self.empty;
        if let Some((block, cell)) = self.locate(x, y) {
            let block = &mut self.blocks[block];
            if block.is_some() || value != empty {
                block.get_or_insert_with(|| vec![empty; BLOCK * BLOCK].into())[cell] = value;
            }
        }
    }

    /// The areas of blocks that hold something, by column and then row.
    fn used_blocks(&self) -> impl Iterator<Item = Rect> {
        let columns = self.block_columns();
        let rows = self.blocks.len().checked_div(columns).unwrap_or(0);
        (0..columns)
            .flat_map(move |column| (0..rows).map(move |row| (column, row)))
            .filter(move |(column, row)| self.blocks[row * columns + column].is_some())
            .map(|(column, row)| {
                let (x, y) = ((column * BLOCK) as i32, (row * BLOCK) as i32);
                Rect {
                    x: self.area.x + x,
                    y: self.area.y + y,
                    width: (self.area.width - x).min(BLOCK as i32),
                    height: (self.area.height - y).min(BLOCK as i32),
                }
            })
    }
}

impl Grid<Option<Tile>> {
    /// `camera` is the view's top left, in pixels of the grid's own space.
    fn draw(&self, art: &TileArt, camera: (i32, i32), alpha: f32, frame: &mut Frame) {
        let view = visible_tiles(camera, 0);
        for y in rows(&view) {
            for x in columns(&view) {
                if let Some(tile) = self.get(x, y) {
                    let size = TILE_SIZE as u32;
                    draw_part(
                        &art.sheets[usize::from(tile.sheet)].image,
                        (u32::from(tile.x) * size, u32::from(tile.y) * size),
                        (size, size),
                        (x * TILE_SIZE - camera.0, y * TILE_SIZE - camera.1),
                        alpha,
                        frame,
                    );
                }
            }
        }
    }
}

fn contains(rect: &Rect, x: i32, y: i32) -> bool {
    columns(rect).contains(&x) && rows(rect).contains(&y)
}

fn columns(rect: &Rect) -> Range<i32> {
    rect.x..rect.x + rect.width
}

fn rows(rect: &Rect) -> Range<i32> {
    rect.y..rect.y + rect.height
}

/// One depth of terrain over the whole map. Positions are world tiles: world
/// pixels divided by [`TILE_SIZE`], rounded down.
#[derive(Clone)]
pub struct Layer {
    ids: Grid<char>,
    tiles: Grid<Option<Tile>>,
}

impl Layer {
    /// The part of the world this covers, in world tiles.
    pub fn area(&self) -> Rect {
        self.ids.area
    }

    /// The tileset ID, or [`AIR`]. Unlike a room's own grid, this includes the
    /// filler between rooms and a few tiles past each room's outer edges.
    pub fn id(&self, x: i32, y: i32) -> char {
        self.ids.get(x, y)
    }

    /// The image shown at a position.
    pub fn tile(&self, x: i32, y: i32) -> Option<Tile> {
        self.tiles.get(x, y)
    }

    /// Replaces tiles with a room's hand-placed ones, but only inside the room.
    fn place_scenery(
        &mut self,
        room: &Rect,
        scenery: &TileGrid<i32>,
        art: &TileArt,
    ) -> Result<(), String> {
        for y in 0..room.height {
            for x in 0..room.width {
                if let Some(tile) = art.scenery_tile(scenery.get(x, y))? {
                    self.tiles.set(room.x + x, room.y + y, Some(tile));
                }
            }
        }
        Ok(())
    }
}

/// An animation on one tile.
#[derive(Clone)]
struct Overlay {
    x: i32,
    y: i32,
    animation: usize,
    /// Grows without limit; the whole part modulo the frame count is shown.
    frame: f32,
}

/// The finished terrain of one map.
#[derive(Clone)]
pub struct Terrain {
    /// Solid ground. Its IDs are also the map's collision.
    pub foreground: Rc<Layer>,
    pub background: Rc<Layer>,
    /// Foreground only, by column and then row, which is the game's draw order.
    overlays: Vec<Overlay>,
    /// Bounds in world tiles.
    rooms: Vec<Rect>,
    /// Only the Core chapter has ice.
    has_ice: bool,
    /// How visible the ice is, from 0 to 1.
    ice: f32,
}

impl Terrain {
    /// Builds the terrain for every room. The result depends only on the
    /// arguments. Fails if the map names a tileset that `art` does not have.
    pub fn new(map: &Map, art: &TileArt) -> Result<Terrain, String> {
        let mut random = Random::new(seed(&map.package)?);
        let rooms: Vec<Rect> = map
            .rooms
            .iter()
            .map(|room| tile_bounds(&room.bounds))
            .collect();
        let area = map_area(map);
        let (foreground, background) = map_ids(map, &rooms, area);

        // The background comes first because both draw on one random sequence.
        // The game drops the background's overlays, if it ever has any.
        let (background_tiles, _) = autotile(&background, &art.background, None, art, &mut random)
            .map_err(|e| format!("background: {e}"))?;
        let (foreground_tiles, mut overlays) =
            autotile(&foreground, &art.foreground, Some(&rooms), art, &mut random)
                .map_err(|e| format!("foreground: {e}"))?;
        overlays.sort_by_key(|overlay| (overlay.x, overlay.y));

        let mut foreground = Layer {
            ids: foreground,
            tiles: foreground_tiles,
        };
        let mut background = Layer {
            ids: background,
            tiles: background_tiles,
        };
        for (room, bounds) in map.rooms.iter().zip(&rooms) {
            let in_room = |error| format!("room {:?}: {error}", room.name);
            background
                .place_scenery(bounds, &room.background_tiles, art)
                .map_err(in_room)?;
            foreground
                .place_scenery(bounds, &room.foreground_tiles, art)
                .map_err(in_room)?;
        }
        Ok(Terrain {
            foreground: Rc::new(foreground),
            background: Rc::new(background),
            overlays,
            rooms,
            has_ice: area_number(&map.package)? == "9",
            ice: 0.0,
        })
    }

    /// Advances the animated tiles. Like the game, this leaves those out of
    /// view alone. `camera` is the view's top left, in world pixels.
    pub fn update(&mut self, art: &TileArt, camera: (i32, i32), seconds: f32) {
        let view = visible_tiles(camera, 1);
        for overlay in &mut self.overlays {
            if contains(&view, overlay.x, overlay.y) {
                overlay.frame += seconds / art.animations[overlay.animation].delay;
            }
        }
    }

    /// Draws behind everything but the backdrops. `camera` is the view's top
    /// left, in world pixels.
    pub fn draw_background(&self, art: &TileArt, camera: (i32, i32), frame: &mut Frame) {
        self.background.tiles.draw(art, camera, 1.0, frame);
    }

    /// Draws solid ground and its animated tiles, which go in front of most
    /// entities. `camera` is the view's top left, in world pixels.
    pub fn draw_foreground(&self, art: &TileArt, camera: (i32, i32), frame: &mut Frame) {
        self.foreground.tiles.draw(art, camera, 1.0, frame);
        // Grass sticks out above its tile, so look one tile past the view.
        let view = visible_tiles(camera, 1);
        for overlay in &self.overlays {
            if contains(&view, overlay.x, overlay.y) {
                let animation = &art.animations[overlay.animation];
                let image = &animation.frames[overlay.frame as usize % animation.frames.len()];
                let at = (
                    overlay.x * TILE_SIZE + animation.offset.0 - camera.0,
                    overlay.y * TILE_SIZE + animation.offset.1 - camera.1,
                );
                draw_part(image, (0, 0), (image.width, image.height), at, 1.0, frame);
            }
        }
    }

    /// Fades Core's ice in or out. `cold` is whether the core mode is cold.
    /// Other chapters never show ice.
    pub fn update_ice(&mut self, cold: bool, seconds: f32) {
        if self.has_ice {
            let step = seconds * 4.0;
            self.ice = if cold {
                (self.ice + step).min(1.0)
            } else {
                (self.ice - step).max(0.0)
            };
        }
    }

    /// Draws ice on ground that has air above it. This goes straight after
    /// [`Terrain::draw_foreground`], at depth -10010.
    pub fn draw_ice(&self, art: &TileArt, camera: (i32, i32), frame: &mut Frame) {
        if self.ice <= 0.0 {
            return;
        }
        let view = visible_tiles(camera, 1);
        for x in columns(&view) {
            for y in rows(&view) {
                if let Some(variant) = self.ice_variant(x, y) {
                    let image = &art.ice[variant % art.ice.len()];
                    let size = (image.width, image.height);
                    let at = (x * TILE_SIZE - camera.0, y * TILE_SIZE - camera.1);
                    draw_part(image, (0, 0), size, at, self.ice, frame);
                }
            }
        }
    }

    /// Which ice a tile has on top, modulo the number of images. `None` unless
    /// it is ground with air above it.
    fn ice_variant(&self, x: i32, y: i32) -> Option<usize> {
        let ids = &self.foreground.ids;
        (ids.get(x, y) != AIR && ids.get(x, y - 1) == AIR).then(|| {
            // The pattern counts from the corner of the map's area.
            (x - ids.area.x) as usize * 5 + (y - ids.area.y) as usize * 17
        })
    }

    /// Tiles the loose blocks of a room: falling, dash, exit and crumbling
    /// blocks, fake and cover-up walls, the final boss's blocks and the
    /// prologue's crusher. Call it when the room loads.
    ///
    /// `present` says whether a block is there at all. Leave out those already
    /// broken or revealed for good, and `conditionBlock`s with an unmet
    /// condition. The room's object tiles are put on the blocks that cover
    /// them, and are lost if none does, as in the game.
    ///
    /// Which of several equal variants a tile shows can differ from the game,
    /// where the room's other entities draw on the same random sequence.
    pub fn room_blocks(
        &self,
        room: &Room,
        art: &TileArt,
        present: impl Fn(&Entity) -> bool,
    ) -> Result<Vec<Block>, String> {
        let mut plans: Vec<(usize, Plan)> = (room.entities.iter().enumerate())
            .filter(|(_, entity)| present(entity))
            .filter_map(|(index, entity)| Some((index, Plan::of(entity)?)))
            .collect();
        // The game makes every entity, then adds each to the room, then wakes
        // each, and picks a block's tiles during one of the three.
        plans.sort_by_key(|(_, plan)| plan.stage);

        let in_room = |error| format!("room {:?}: {error}", room.name);
        let room_tiles = tile_bounds(&room.bounds);
        let mut random = Random::new(text_seed(&room.name));
        let mut blocks = Vec::with_capacity(plans.len());
        for (index, plan) in plans {
            let block = self.tile_block(room, index, &plan, art, &mut random);
            blocks.push((plan, block.map_err(in_room)?));
        }
        blocks.sort_by_key(|(_, block)| block.entity);

        for y in 0..room.bounds.height / TILE_SIZE {
            for x in 0..room.bounds.width / TILE_SIZE {
                let index = room.object_tiles.get(x, y);
                let Some(tile) = art.scenery_tile(index).map_err(in_room)? else {
                    continue;
                };
                // Blocks that wake late come first, then the last in the file,
                // which `max_by_key` gives among equals.
                let covering = blocks
                    .iter_mut()
                    .filter(|(plan, block)| {
                        plan.takes_objects
                            && contains(&block.area, room_tiles.x + x, room_tiles.y + y)
                    })
                    .max_by_key(|(plan, _)| plan.stage == Stage::Woken);
                if let Some((_, block)) = covering {
                    let (x, y) = (
                        room_tiles.x + x - block.area.x,
                        room_tiles.y + y - block.area.y,
                    );
                    block.tiles.0.set(x, y, Some(tile));
                }
            }
        }
        Ok(blocks.into_iter().map(|(_, block)| block).collect())
    }

    fn tile_block(
        &self,
        room: &Room,
        index: usize,
        plan: &Plan,
        art: &TileArt,
        random: &mut Random,
    ) -> Result<Block, String> {
        let entity = &room.entities[index];
        let area = Rect {
            x: (room.bounds.x + entity.position.x as i32) / TILE_SIZE,
            y: (room.bounds.y + entity.position.y as i32) / TILE_SIZE,
            width: entity.width / TILE_SIZE,
            height: entity.height / TILE_SIZE,
        };
        let mut highlight = None;
        let tiles = match plan.tiling {
            Tiling::Box => tile_box(art, plan.id, area, random)?,
            Tiling::SeededBox => tile_box(art, plan.id, area, &mut Random::new(random.next()))?,
            Tiling::BossBox => {
                // One seed for both, so that the glow has the same shapes.
                let seed = random.next();
                highlight = Some(tile_box(art, 'G', area, &mut Random::new(seed))?);
                tile_box(art, plan.id, area, &mut Random::new(seed))?
            }
            Tiling::Overlay => self.tile_overlay(art, plan.id, area, random)?,
        };
        Ok(Block {
            entity: index,
            depth: plan.depth,
            area,
            tiles,
            highlight,
        })
    }

    /// Tiles a block as if it were part of the ground, so that it blends in.
    fn tile_overlay(
        &self,
        art: &TileArt,
        id: char,
        area: Rect,
        random: &mut Random,
    ) -> Result<BlockTiles, String> {
        tile_area(art, id, area, random, |tileset, x, y| {
            // Unlike for ground, what lies outside the room is always solid.
            let solid = |other_x, other_y| {
                contains(&area, other_x, other_y)
                    || tileset.connects_to(id, self.foreground.ids.nearest(other_x, other_y))
                    || !share_room(&self.rooms, (x, y), (other_x, other_y))
            };
            tileset.choices_for(x, y, solid, solid)
        })
    }
}

/// Tiles a block that stands on its own, with a border all round.
fn tile_box(
    art: &TileArt,
    id: char,
    area: Rect,
    random: &mut Random,
) -> Result<BlockTiles, String> {
    tile_area(art, id, area, random, |tileset, x, y| {
        let solid = |x, y| contains(&area, x, y);
        tileset.choices_for(x, y, solid, solid)
    })
}

/// Picks an image for every tile of a block. `choices_for` takes a tile of the
/// world.
fn tile_area(
    art: &TileArt,
    id: char,
    area: Rect,
    random: &mut Random,
    choices_for: impl Fn(&Tileset, i32, i32) -> Option<&Choices>,
) -> Result<BlockTiles, String> {
    let tileset = find_tileset(&art.foreground, id)?;
    let mut tiles = Grid::new(Rect { x: 0, y: 0, ..area }, None);
    // The game splits blocks over 50 tiles high into parts, which would change
    // the order here, but its maps have none.
    for x in 0..area.width {
        for y in 0..area.height {
            if let Some(choices) = choices_for(tileset, area.x + x, area.y + y) {
                // The game drops a block's animated tiles after picking them.
                let (tile, _) = choices.pick(art, random);
                tiles.set(x, y, Some(tile));
            }
        }
    }
    Ok(BlockTiles(tiles))
}

/// The art of one loose block, laid out as in the map. Moving, shaking, fading
/// and breaking it are up to the entity.
pub struct Block {
    /// Index into [`Room::entities`].
    pub entity: usize,
    /// The game's drawing depth. Higher is further back; ground is at -10000.
    pub depth: i32,
    /// Where the block starts out, in world tiles.
    pub area: Rect,
    pub tiles: BlockTiles,
    /// For the final boss's blocks: the glowing version, to fade in on top.
    pub highlight: Option<BlockTiles>,
}

/// A rectangle of tiles that is free to move.
#[derive(Clone)]
pub struct BlockTiles(Grid<Option<Tile>>);

impl BlockTiles {
    /// The image at a position, in tiles from the block's top left.
    pub fn tile(&self, x: i32, y: i32) -> Option<Tile> {
        self.0.get(x, y)
    }

    /// Draws with the block's top left at `position`. That and `camera`, the
    /// view's top left, are in world pixels. `alpha` goes from 0 to 1.
    pub fn draw(
        &self,
        art: &TileArt,
        position: (i32, i32),
        alpha: f32,
        camera: (i32, i32),
        frame: &mut Frame,
    ) {
        let camera = (camera.0 - position.0, camera.1 - position.1);
        self.0.draw(art, camera, alpha, frame);
    }
}

/// How the game makes a block's art.
struct Plan {
    id: char,
    depth: i32,
    stage: Stage,
    tiling: Tiling,
    /// Whether object tiles can stick to it.
    takes_objects: bool,
}

/// When in a room's loading the game picks a block's tiles.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Stage {
    Made,
    Added,
    Woken,
}

#[derive(Clone, Copy)]
enum Tiling {
    Box,
    /// A box with a random sequence of its own.
    SeededBox,
    /// A [`Tiling::SeededBox`] with a second one that glows.
    BossBox,
    Overlay,
}

impl Plan {
    /// `None` for entities that this module does not tile.
    fn of(entity: &Entity) -> Option<Plan> {
        // Like the game, ignore anything that is not a single character.
        let id = |key: &str, default: char| {
            let text = entity.attributes.text(key).unwrap_or_default();
            let mut characters = text.chars();
            match (characters.next(), characters.next()) {
                (Some(id), None) => id,
                _ => default,
            }
        };
        let flag = |key: &str| entity.attributes.bool(key).unwrap_or(false);
        let breakable = |id| match flag("blendin") {
            true => (id, -10501, Stage::Woken, Tiling::Overlay),
            false => (id, -12999, Stage::Woken, Tiling::Box),
        };
        let cover = |id| (id, -13000, Stage::Added, Tiling::Overlay);

        let (id, depth, stage, tiling) = match entity.name.as_str() {
            "fallingBlock" => {
                let depth = if flag("behind") { 5000 } else { -9000 };
                (id("tiletype", '3'), depth, Stage::Made, Tiling::SeededBox)
            }
            "finalBossFallingBlock" | "finalBossMovingBlock" => {
                ('g', -9000, Stage::Made, Tiling::BossBox)
            }
            "introCrusher" => ('3', -10501, Stage::Made, Tiling::Box),
            "dashBlock" => breakable(id("tiletype", '3')),
            "crumbleWallOnRumble" => breakable(id("tiletype", 'm')),
            "fakeWall" | "coverupWall" => cover(id("tiletype", '3')),
            "exitBlock" | "conditionBlock" => cover(id("tileType", '3')),
            _ => return None,
        };
        Some(Plan {
            id,
            depth,
            stage,
            tiling,
            takes_objects: entity.name != "introCrusher",
        })
    }
}

/// The world tiles that a view touches, plus `margin` more on each side.
fn visible_tiles(camera: (i32, i32), margin: i32) -> Rect {
    let span = |start: i32, length: usize| {
        let first = start.div_euclid(TILE_SIZE) - margin;
        let last = (start + length as i32 - 1).div_euclid(TILE_SIZE) + margin;
        (first, last - first + 1)
    };
    let (x, width) = span(camera.0, WIDTH);
    let (y, height) = span(camera.1, HEIGHT);
    Rect {
        x,
        y,
        width,
        height,
    }
}

/// Draws a rectangle of an image, which must lie inside it.
fn draw_part(
    image: &Image,
    from: (u32, u32),
    size: (u32, u32),
    to: (i32, i32),
    alpha: f32,
    frame: &mut Frame,
) {
    let pixels = image.rgba.as_chunks::<4>().0;
    // Colours are premultiplied, so fading scales every channel.
    let alpha = (alpha.clamp(0.0, 1.0) * 255.0) as u16;
    let fade = |channel: u8| ((u16::from(channel) * alpha + 127) / 255) as u8;
    for y in 0..size.1 {
        for x in 0..size.0 {
            let index = (from.1 + y) as usize * image.width as usize + (from.0 + x) as usize;
            frame.blend(to.0 + x as i32, to.1 + y as i32, pixels[index].map(fade));
        }
    }
}

/// A room's bounds in world tiles. A partial tile counts as a whole one.
fn tile_bounds(pixels: &Rect) -> Rect {
    // Plain division rounds towards zero, as the game's does.
    let round_up = |length: i32| (length + TILE_SIZE - 1) / TILE_SIZE;
    Rect {
        x: pixels.x / TILE_SIZE,
        y: pixels.y / TILE_SIZE,
        width: round_up(pixels.width),
        height: round_up(pixels.height),
    }
}

/// The world tiles that a map covers, with a margin of eight.
fn map_area(map: &Map) -> Rect {
    // The game mixes units here: rooms are in pixels and fillers in tiles. The
    // area's edge decides how terrain continues past it, so this does the same.
    let bounds = map.rooms.iter().map(|room| &room.bounds);
    let (mut left, mut top, mut right, mut bottom) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    for rect in bounds.chain(&map.fillers) {
        left = left.min(rect.x);
        top = top.min(rect.y);
        right = right.max(rect.x + rect.width);
        bottom = bottom.max(rect.y + rect.height);
    }
    if left > right {
        return Rect::default(); // No rooms and no fillers.
    }
    let margin = 8 * TILE_SIZE;
    tile_bounds(&Rect {
        x: left - margin,
        y: top - margin,
        width: right - left + 2 * margin,
        height: bottom - top + 2 * margin,
    })
}

/// Joins the rooms' tileset IDs into a foreground and a background grid, and
/// fills in the space around the rooms.
fn map_ids(map: &Map, rooms: &[Rect], area: Rect) -> (Grid<char>, Grid<char>) {
    let mut foreground = Grid::new(area, AIR);
    let mut background = Grid::new(area, AIR);
    // Tiles that belong to a room or filler, which edges must not spread into.
    let mut taken = Grid::new(area, false);

    for (room, bounds) in map.rooms.iter().zip(rooms) {
        for (ids, stored) in [
            (&mut background, &room.background),
            (&mut foreground, &room.solids),
        ] {
            for (index, id) in stored.cells.iter().enumerate() {
                let (x, y) = (index % stored.width, index / stored.width);
                ids.set(bounds.x + x as i32, bounds.y + y as i32, *id);
            }
        }
        for y in rows(bounds) {
            for x in columns(bounds) {
                taken.set(x, y, true);
            }
        }
    }

    for filler in &map.fillers {
        for x in columns(filler) {
            for y in rows(filler) {
                // Continue the first terrain found straight above, left, right
                // or below the filler. Tileset 1 is dirt.
                let id = [
                    (x, filler.y - 1),
                    (filler.x - 1, y),
                    (filler.x + filler.width, y),
                    (x, filler.y + filler.height),
                ]
                .into_iter()
                .map(|(x, y)| foreground.get(x, y))
                .find(|&id| id != AIR)
                .unwrap_or('1');
                foreground.set(x, y, id);
                taken.set(x, y, true);
            }
        }
    }

    spread_edges(&mut background, &taken, rooms);
    // Keep solid ground out of the space above and below a room's openings, so
    // that ground next to an opening gets an edge that faces it.
    for room in rooms {
        for x in columns(room) {
            let (top, bottom) = (room.y, room.y + room.height - 1);
            if foreground.get(x, top) == AIR {
                (1..8).for_each(|step| taken.set(x, top - step, true));
            }
            if foreground.get(x, bottom) == AIR {
                (1..8).for_each(|step| taken.set(x, bottom + step, true));
            }
        }
    }
    spread_edges(&mut foreground, &taken, rooms);
    (foreground, background)
}

/// Repeats each room's outermost tiles up to three tiles outwards, stopping at
/// anything taken. Without this, walls would show a border at the room's edge.
fn spread_edges(ids: &mut Grid<char>, taken: &Grid<bool>, rooms: &[Rect]) {
    let mut spread = |x: i32, y: i32, step_x: i32, step_y: i32| {
        let id = ids.get(x, y);
        for step in 1..4 {
            let (x, y) = (x + step * step_x, y + step * step_y);
            if taken.get(x, y) {
                break;
            }
            ids.set(x, y, id);
        }
    };
    for room in rooms {
        let (right, bottom) = (room.x + room.width - 1, room.y + room.height - 1);
        for x in columns(room) {
            spread(x, room.y, 0, -1);
            spread(x, bottom, 0, 1);
        }
        // Going past the top and bottom fills the corners from the rows above.
        for y in room.y - 4..room.y + room.height + 4 {
            spread(room.x, y, -1, 0);
            spread(right, y, 1, 0);
        }
    }
}

/// Picks an image for every tile. With `rooms`, a gap two tiles away only
/// counts if it is in the same room, which hides what other rooms look like.
fn autotile(
    ids: &Grid<char>,
    rules: &Rules,
    rooms: Option<&[Rect]>,
    art: &TileArt,
    random: &mut Random,
) -> Result<(Grid<Option<Tile>>, Vec<Overlay>), String> {
    let mut tiles = Grid::new(ids.area, None);
    let mut overlays = Vec::new();
    for block in ids.used_blocks() {
        for x in columns(&block) {
            for y in rows(&block) {
                let Some(choices) = choose(ids, rules, rooms, x, y)? else {
                    continue;
                };
                let (tile, sprite) = choices.pick(art, random);
                tiles.set(x, y, Some(tile));
                if let Some((animation, frame)) = sprite {
                    overlays.push(Overlay {
                        x,
                        y,
                        animation,
                        frame: frame as f32,
                    });
                }
            }
        }
    }
    Ok((tiles, overlays))
}

/// Finds the images that suit a tile. An empty tile has none, nor does one with
/// neighbours that no mask describes.
fn choose<'a>(
    ids: &Grid<char>,
    rules: &'a Rules,
    rooms: Option<&[Rect]>,
    x: i32,
    y: i32,
) -> Result<Option<&'a Choices>, String> {
    let id = ids.get(x, y);
    if is_empty(id) {
        return Ok(None);
    }
    let tileset =
        find_tileset(rules, id).map_err(|error| format!("{error} used at tile ({x}, {y})"))?;
    let solid = |x, y| tileset.connects_to(id, ids.nearest(x, y));
    Ok(tileset.choices_for(x, y, solid, |far_x, far_y| {
        solid(far_x, far_y) || rooms.is_some_and(|rooms| !share_room(rooms, (x, y), (far_x, far_y)))
    }))
}

fn find_tileset(rules: &Rules, id: char) -> Result<&Tileset, String> {
    rules
        .get(&id)
        .ok_or_else(|| format!("no tileset has the ID {id:?}"))
}

/// Whether some room contains both positions.
fn share_room(rooms: &[Rect], a: (i32, i32), b: (i32, i32)) -> bool {
    rooms
        .iter()
        .any(|room| contains(room, a.0, a.1) && contains(room, b.0, b.1))
}

/// The game's number for a map's chapter, which its A, B and C sides share.
fn area_number(package: &str) -> Result<&str, String> {
    let digits = package.len()
        - package
            .trim_start_matches(|c: char| c.is_ascii_digit())
            .len();
    match package {
        "LostLevels" => Ok("10"),
        _ if digits > 0 => Ok(&package[..digits]),
        _ => Err(format!("map {package:?} is not from the game")),
    }
}

/// The random seed for a map, which comes from its area's internal name.
fn seed(package: &str) -> Result<i32, String> {
    Ok(text_seed("area_") + text_seed(area_number(package)?))
}

/// The game seeds its random sequences with the sum of a name's characters.
fn text_seed(text: &str) -> i32 {
    text.encode_utf16().map(i32::from).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect {
        x: -2,
        y: -2,
        width: 9,
        height: 9,
    };

    fn grid(rows: &[&str]) -> Grid<char> {
        let mut grid = Grid::new(AREA, AIR);
        for (y, row) in rows.iter().enumerate() {
            for (x, id) in row.chars().enumerate() {
                grid.set(x as i32 + AREA.x, y as i32 + AREA.y, id);
            }
        }
        grid
    }

    /// Choices that a test can recognise by their only tile's `x`.
    fn choices(x: u8) -> Choices {
        Choices {
            tiles: vec![Tile { sheet: 0, x, y: 0 }],
            sprites: Vec::new(),
        }
    }

    const CENTER: u8 = 100;
    const PADDING: u8 = 101;

    fn tileset(ignores: &str, masks: &[&str]) -> Tileset {
        let masks = masks.iter().enumerate().map(|(index, text)| Mask {
            choices: choices(index as u8),
            ..Mask::parse(text).unwrap()
        });
        Tileset {
            ignores: ignores.chars().collect(),
            masks: masks.collect(),
            center: choices(CENTER),
            padding: choices(PADDING),
        }
    }

    fn chosen(
        ids: &Grid<char>,
        rules: &Rules,
        rooms: Option<&[Rect]>,
        x: i32,
        y: i32,
    ) -> Option<u8> {
        let choices = choose(ids, rules, rooms, x, y).unwrap()?;
        Some(choices.tiles[0].x)
    }

    #[test]
    fn random_matches_dotnet() {
        let mut random = Random::new(0);
        let values = [random.next(), random.next(), random.next()];
        assert_eq!(values, [1_559_595_546, 1_755_192_844, 1_649_316_166]);
        assert_eq!(Random::new(42).next(), 1_434_747_710);
    }

    #[test]
    fn seeds_from_the_chapter_number() {
        assert_eq!(seed("1H-ForsakenCity"), seed("1-ForsakenCity"));
        assert_eq!(seed("1-ForsakenCity"), Ok(504 + 49));
        assert_eq!(seed("LostLevels"), Ok(504 + 49 + 48));
        assert!(seed("Custom").is_err());
    }

    #[test]
    fn parses_tags_and_rejects_broken_ones() {
        let xml = "\u{feff}<?xml version='1.0'?><Data><!-- <no a='1'> -->\n\
                   <set mask = \"a>b\"\n tiles='0,0;1,0'/></Data>";
        let tags = parse_tags(xml).unwrap();
        assert_eq!(tags.len(), 2);
        assert_eq!(tags[1].get("mask"), Some("a>b"));
        assert_eq!(tags[1].get("tiles"), Some("0,0;1,0"));
        for broken in [
            "<!-- ",
            "<set",
            "<set a",
            "<set a=1>",
            "<set a='1>",
            "<a b='&lt;'>",
        ] {
            assert!(parse_tags(broken).is_err(), "{broken}");
        }
        assert!(Mask::parse("111-111-11").is_err());
    }

    #[test]
    fn picks_masks_by_neighbours() {
        let ids = grid(&["000000000", "0aaab0000", "000000000"]);
        // Tile (0, -1) has solid tiles to its left and right only.
        let masks = ["x1x-x1x-xxx", "x0x-111-x0x", "x0x-110-x0x", "x0x-011-x0x"];
        let rules = Rules::from([('a', tileset("", &masks)), ('b', tileset("a", &masks))]);
        assert_eq!(chosen(&ids, &rules, None, 0, -1), Some(1));
        assert_eq!(chosen(&ids, &rules, None, -1, -1), Some(3));
        // `a` joins onto `b`, but `b` ignores `a` and no mask fits it alone.
        assert_eq!(chosen(&ids, &rules, None, 1, -1), Some(1));
        assert_eq!(chosen(&ids, &rules, None, 2, -1), None);
        assert_eq!(chosen(&ids, &rules, None, 0, 0), None);
        assert!(choose(&grid(&["c"]), &rules, None, -2, -2).is_err());
    }

    #[test]
    fn pads_near_gaps_in_the_same_room() {
        // A gap at (4, 1). Solid ground runs off every edge of the map.
        let mut ids = grid(&["aaaaaaaaa"; 9]);
        ids.set(4, 1, AIR);
        let rules = Rules::from([('a', tileset("", &[]))]);
        assert_eq!(chosen(&ids, &rules, None, 2, 1), Some(PADDING));
        assert_eq!(chosen(&ids, &rules, None, 1, 1), Some(CENTER));
        assert_eq!(chosen(&ids, &rules, None, -2, -2), Some(CENTER));

        let room = |width| Rect {
            x: 0,
            y: 0,
            width,
            height: 5,
        };
        assert_eq!(chosen(&ids, &rules, Some(&[room(5)]), 2, 1), Some(PADDING));
        assert_eq!(chosen(&ids, &rules, Some(&[room(4)]), 2, 1), Some(CENTER));
    }

    #[test]
    fn spreads_room_edges_until_taken() {
        let mut ids = grid(&[]);
        ids.set(2, 2, 'a');
        let mut taken = Grid::new(AREA, false);
        taken.set(2, 2, true);
        taken.set(4, 2, true);
        let room = Rect {
            x: 2,
            y: 2,
            width: 1,
            height: 1,
        };
        spread_edges(&mut ids, &taken, &[room]);
        // Three tiles up and left, but one to the right.
        assert_eq!((ids.get(2, -1), ids.get(2, -2)), ('a', AIR));
        assert_eq!((ids.get(-1, 2), ids.get(-2, 2)), ('a', AIR));
        assert_eq!((ids.get(3, 2), ids.get(4, 2)), ('a', AIR));
        assert_eq!(ids.get(5, 5), 'a');
    }

    #[test]
    fn finds_the_tiles_in_view() {
        let view = visible_tiles((-1, 8), 1);
        assert_eq!((view.x, view.y), (-2, 0));
        // 320 pixels from -1 touch 41 columns; 180 from 8 touch 23 rows.
        assert_eq!((view.width, view.height), (43, 25));
    }

    /// One sheet whose tiles are plain colours, with `a` as the only tileset.
    fn art(masks: &[&str]) -> TileArt {
        let image = Image {
            width: 256 * 8,
            height: 8,
            rgba: [200, 100, 0, 255].repeat(256 * 8 * 8),
        };
        TileArt {
            sheets: vec![Sheet {
                name: String::new(),
                image: image.clone(),
            }],
            foreground: Rules::from([('a', tileset("", masks))]),
            background: Rules::new(),
            animations: Vec::new(),
            scenery: 0,
            ice: vec![image],
        }
    }

    fn terrain(ids: Grid<char>, rooms: Vec<Rect>) -> Terrain {
        let layer = |ids| Layer {
            ids,
            tiles: Grid::new(AREA, None),
        };
        Terrain {
            foreground: Rc::new(layer(ids)),
            background: Rc::new(layer(grid(&[]))),
            overlays: Vec::new(),
            rooms,
            has_ice: true,
            ice: 0.0,
        }
    }

    #[test]
    fn boxes_stand_alone_and_overlays_blend_in() {
        // Mask 0 has a gap on its left, mask 1 one on its right.
        let art = art(&["xxx-011-xxx", "xxx-110-xxx", "xxx-xxx-xxx"]);
        let area = |x| Rect {
            x,
            y: 0,
            width: 3,
            height: 1,
        };
        let shown = |tiles: BlockTiles| [0, 1, 2].map(|x| tiles.tile(x, 0).unwrap().x);
        let random = &mut Random::new(0);
        assert_eq!(
            shown(tile_box(&art, 'a', area(0), random).unwrap()),
            [0, 2, 1]
        );

        // Ground above, below and to the left; air to the right.
        let ground = grid(&["aaaaaaaaa", "aaaaaaaaa", "aa"]);
        let room = Rect { width: 8, ..AREA };
        let mut ground = terrain(ground, vec![room]);
        let foreground = Rc::get_mut(&mut ground.foreground).unwrap();
        for x in columns(&AREA) {
            foreground.ids.set(x, 1, 'a');
            foreground.ids.set(x, 2, 'a');
        }
        let overlay = |x| {
            shown(
                ground
                    .tile_overlay(&art, 'a', area(x), &mut Random::new(0))
                    .unwrap(),
            )
        };
        assert_eq!(overlay(0), [CENTER, PADDING, 1]);
        // The room ends after tile 5, so the air past that does not count.
        assert_eq!(overlay(3), [0, PADDING, CENTER]);
        assert!(tile_box(&art, 'b', area(0), &mut Random::new(0)).is_err());
    }

    #[test]
    fn blocks_draw_where_they_are_moved_to() {
        let art = art(&["xxx-xxx-xxx"]);
        let area = Rect {
            width: 1,
            height: 1,
            ..AREA
        };
        let tiles = tile_box(&art, 'a', area, &mut Random::new(0)).unwrap();
        let mut frame = Frame::default();
        frame.clear([0, 0, 0, 255]);
        tiles.draw(&art, (-103, 50), 0.5, (-110, 40), &mut frame);
        let pixel = |x: usize, y: usize| &frame.bytes()[(y * WIDTH + x) * 4..][..3];
        assert_eq!(pixel(7, 10), [100, 50, 0]);
        assert_eq!(pixel(14, 17), [100, 50, 0]);
        assert_eq!((pixel(6, 10), pixel(15, 17)), (&[0; 3][..], &[0; 3][..]));
    }

    #[test]
    fn ice_covers_ground_below_air_when_cold() {
        let mut ground = terrain(grid(&["000", "0a0", "0a0"]), Vec::new());
        // Tile (1, 1) from the area's corner.
        assert_eq!(ground.ice_variant(-1, -1), Some(5 + 17));
        assert_eq!(ground.ice_variant(-1, 0), None);
        assert_eq!(ground.ice_variant(0, -1), None);
        ground.update_ice(true, 0.125);
        assert_eq!(ground.ice, 0.5);
        ground.update_ice(false, 1.0);
        assert_eq!(ground.ice, 0.0);
        ground.has_ice = false;
        ground.update_ice(true, 1.0);
        assert_eq!(ground.ice, 0.0);
    }

    /// Checks every map in a real install against tiles picked by the
    /// game's own code. Needs the game's files:
    /// `CELESTE_CONTENT=.../Content <test binary> --ignored`
    #[test]
    #[ignore = "needs CELESTE_CONTENT to point at a Celeste install"]
    fn matches_the_game_on_every_supplied_map() {
        let content = std::env::var_os("CELESTE_CONTENT").expect("CELESTE_CONTENT is not set");
        let content = Path::new(&content);
        let graphics = content.join("Graphics");
        let atlas = Atlas::load(
            &graphics.join("Atlases/Gameplay.meta"),
            crate::atlas::AtlasFormat::Packed,
        )
        .unwrap();
        let art = TileArt::load(&graphics, &atlas, &atlas.load_textures().unwrap()).unwrap();

        let mut paths: Vec<_> = fs::read_dir(content.join("Maps"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        paths.sort();
        let mut hash = 0xcbf2_9ce4_8422_2325_u64;
        let mut add = |value: u32| {
            for byte in value.to_le_bytes() {
                hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
            }
        };
        let (mut count, mut block_count) = (0, 0);
        for path in &paths {
            let map = crate::maps::load(path).unwrap();
            let terrain = Terrain::new(&map, &art).unwrap();
            for room in &map.rooms {
                for block in terrain.room_blocks(room, &art, |_| true).unwrap() {
                    block_count += 1;
                    add(block.entity as u32);
                    add(block.depth as u32);
                    for tiles in std::iter::once(&block.tiles).chain(&block.highlight) {
                        for y in 0..block.area.height {
                            for x in 0..block.area.width {
                                let tile = tiles.tile(x, y).unwrap();
                                add(tile.sheet.into());
                                add(tile.x.into());
                                add(tile.y.into());
                            }
                        }
                    }
                }
            }
            for layer in [&terrain.background, &terrain.foreground] {
                for block in layer.tiles.used_blocks() {
                    for (x, y) in columns(&block).flat_map(|x| rows(&block).map(move |y| (x, y))) {
                        if let Some(tile) = layer.tile(x, y) {
                            count += 1;
                            add(x as u32);
                            add(y as u32);
                            add(layer.id(x, y).into());
                            add(tile.sheet.into());
                            add(tile.x.into());
                            add(tile.y.into());
                        }
                    }
                }
            }
            for overlay in &terrain.overlays {
                add(overlay.x as u32);
                add(overlay.y as u32);
                add(overlay.animation as u32);
                add(overlay.frame as u32);
            }
        }
        assert_eq!(
            (paths.len(), count, block_count, hash),
            (27, 1_978_925, 707, 13_192_227_345_052_376_272)
        );
    }
}
