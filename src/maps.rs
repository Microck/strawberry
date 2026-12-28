//! Reads Celeste 1.4 map files (`Content/Maps/*.bin`).
//!
//! A map file is a binary XML tree: a header, a package name, a string table,
//! then one root element whose names and attribute keys index that table.
//! [`load`] decodes the tree and turns it into rooms, entities and tile grids.
//!
//! Units differ by field, as they do in the game's own data:
//! - `Room::bounds` and `Room::spawns` are world pixels.
//! - Entity, trigger, node and decal positions are pixels relative to the room.
//! - `Map::fillers` are world tiles (8 px each).
//!
//! Fields that the map omits take defaults. A field with an unusable type is an
//! error, since that means a corrupt file or a mistake in this decoder.

use std::borrow::Cow;
use std::fmt;
use std::fs;
use std::io;
use std::path::Path;

/// Side of one tile, in pixels.
pub const TILE_SIZE: i32 = 8;
/// The solid/background tile ID that means "nothing here".
pub const AIR: char = '0';
/// The scenery tile index that means "nothing here".
pub const NO_TILE: i32 = -1;

const HEADER: &str = "CELESTE MAP";

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    /// The bytes do not form a valid element tree. `offset` is where reading stopped.
    Format {
        offset: usize,
        message: String,
    },
    /// The tree is valid but does not describe a map.
    Data(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(error) => write!(f, "cannot read map: {error}"),
            Error::Format { offset, message } => {
                write!(f, "invalid map file at byte {offset}: {message}")
            }
            Error::Data(message) => write!(f, "invalid map data: {message}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Error::Io(error)
    }
}

/// An attribute value. The file's three integer widths all become `Int`, and
/// its three string encodings all become `Text`.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Bool(bool),
    Int(i32),
    Float(f32),
    Text(String),
}

/// Attributes in file order.
///
/// The game's map packer guessed each value's type from its text, so a string
/// such as `"01"` may be stored as the integer 1, and a whole float as an
/// integer. The getters convert between types for that reason. They return
/// `None` when the attribute is missing or cannot be converted.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Attributes(pub Vec<(String, Value)>);

impl Attributes {
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.0
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
    }

    pub fn bool(&self, key: &str) -> Option<bool> {
        match self.get(key)? {
            Value::Bool(value) => Some(*value),
            Value::Text(text) if text.eq_ignore_ascii_case("true") => Some(true),
            Value::Text(text) if text.eq_ignore_ascii_case("false") => Some(false),
            _ => None,
        }
    }

    /// Floats convert only when they hold a whole number that fits.
    pub fn int(&self, key: &str) -> Option<i32> {
        match self.get(key)? {
            Value::Int(value) => Some(*value),
            Value::Float(value) => {
                let whole = *value as i32;
                (whole as f32 == *value).then_some(whole)
            }
            Value::Text(text) => text.trim().parse().ok(),
            Value::Bool(_) => None,
        }
    }

    pub fn float(&self, key: &str) -> Option<f32> {
        match self.get(key)? {
            Value::Int(value) => Some(*value as f32),
            Value::Float(value) => Some(*value),
            Value::Text(text) => text.trim().parse().ok(),
            Value::Bool(_) => None,
        }
    }

    /// Any value as text, with booleans spelled the way C# prints them.
    pub fn text(&self, key: &str) -> Option<Cow<'_, str>> {
        Some(match self.get(key)? {
            Value::Text(text) => Cow::Borrowed(text),
            Value::Int(value) => Cow::Owned(value.to_string()),
            Value::Float(value) => Cow::Owned(value.to_string()),
            Value::Bool(true) => Cow::Borrowed("True"),
            Value::Bool(false) => Cow::Borrowed("False"),
        })
    }
}

/// One raw node of the file's tree.
#[derive(Clone, Debug, PartialEq)]
pub struct Element {
    pub name: String,
    pub attributes: Attributes,
    pub children: Vec<Element>,
}

impl Element {
    pub fn child(&self, name: &str) -> Option<&Element> {
        self.children.iter().find(|child| child.name == name)
    }

    /// Children of the named child, or nothing when it is absent.
    fn grandchildren(&self, name: &str) -> &[Element] {
        self.child(name).map_or(&[], |child| &child.children)
    }

    /// Applies one of the `Attributes` getters. A missing attribute gives
    /// `None`; one that is present but will not convert is an error.
    fn read<'a, T>(
        &'a self,
        key: &str,
        getter: impl Fn(&'a Attributes, &str) -> Option<T>,
    ) -> Result<Option<T>> {
        let converted = getter(&self.attributes, key);
        match self.attributes.get(key) {
            Some(value) if converted.is_none() => Err(Error::Data(format!(
                "<{}> attribute {key:?} has unusable value {value:?}",
                self.name
            ))),
            _ => Ok(converted),
        }
    }

    fn require_int(&self, key: &str) -> Result<i32> {
        self.read(key, Attributes::int)?
            .ok_or_else(|| Error::Data(format!("<{}> has no {key:?} attribute", self.name)))
    }

    fn int_or_zero(&self, key: &str) -> Result<i32> {
        Ok(self.read(key, Attributes::int)?.unwrap_or(0))
    }

    fn float_or(&self, key: &str, default: f32) -> Result<f32> {
        Ok(self.read(key, Attributes::float)?.unwrap_or(default))
    }

    fn flag(&self, key: &str) -> Result<bool> {
        Ok(self.read(key, Attributes::bool)?.unwrap_or(false))
    }

    fn text_or_empty(&self, key: &str) -> String {
        self.attributes.text(key).unwrap_or_default().into_owned()
    }

    fn position(&self) -> Result<Point> {
        Ok(Point {
            x: self.float_or("x", 0.0)?,
            y: self.float_or("y", 0.0)?,
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Map {
    /// Name stored in the file, such as `1-ForsakenCity`.
    pub package: String,
    pub rooms: Vec<Room>,
    /// Solid areas between rooms, in world tiles.
    pub fillers: Vec<Rect>,
    /// Backdrops drawn in front of the room, back to front.
    pub foregrounds: Vec<Backdrop>,
    /// Backdrops drawn behind the room, back to front.
    pub backgrounds: Vec<Backdrop>,
    /// Hex colour behind every backdrop, if the map sets one.
    pub background_color: Option<String>,
}

impl Map {
    pub fn room(&self, name: &str) -> Option<&Room> {
        self.rooms.iter().find(|room| room.name == name)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Room {
    /// Name without the file's `lvl_` prefix.
    pub name: String,
    pub bounds: Rect,
    /// Player spawn points, in world pixels. These come from `player`
    /// entities, which are left out of `entities`.
    pub spawns: Vec<Point>,
    pub entities: Vec<Entity>,
    pub triggers: Vec<Entity>,
    pub foreground_decals: Vec<Decal>,
    pub background_decals: Vec<Decal>,
    /// Foreground terrain. Each ID names a tileset in `ForegroundTiles.xml`.
    pub solids: TileGrid<char>,
    /// Background terrain. Each ID names a tileset in `BackgroundTiles.xml`.
    pub background: TileGrid<char>,
    /// Hand-placed scenery tile indices, drawn over the terrain.
    pub foreground_tiles: TileGrid<i32>,
    pub background_tiles: TileGrid<i32>,
    pub object_tiles: TileGrid<i32>,
    pub dark: bool,
    pub space: bool,
    pub underwater: bool,
    pub whisper: bool,
    pub disable_down_transition: bool,
    /// Wind pattern name, `None` in the file's own spelling when still.
    pub wind_pattern: String,
    /// Raw offsets as stored, not yet scaled to pixels.
    pub camera_offset: Point,
    pub audio: RoomAudio,
    /// Every attribute, including those with no field here.
    pub attributes: Attributes,
}

/// Audio settings. An empty event name means the room does not set one.
#[derive(Clone, Debug, PartialEq)]
pub struct RoomAudio {
    pub music: String,
    pub alt_music: String,
    pub ambience: String,
    pub music_progress: Option<i32>,
    pub ambience_progress: Option<i32>,
    /// `None` where the map does not mention the layer.
    pub music_layers: [Option<bool>; 4],
    pub delay_alt_music_fade: bool,
}

/// An entity or a trigger. `attributes` holds every stored attribute, so
/// `entity.attributes.bool("winged")` reads an entity-specific one.
#[derive(Clone, Debug, PartialEq)]
pub struct Entity {
    pub name: String,
    pub id: i32,
    pub position: Point,
    /// Zero for entities that cannot be resized.
    pub width: i32,
    pub height: i32,
    pub origin: Point,
    pub nodes: Vec<Point>,
    pub attributes: Attributes,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Decal {
    /// Gameplay atlas key: `decals/` prefix, forward slashes, no extension.
    pub texture: String,
    pub position: Point,
    /// Negative values mirror the image.
    pub scale: Point,
}

/// A `parallax` image or a named effect such as `snowfg`.
#[derive(Clone, Debug, PartialEq)]
pub struct Backdrop {
    pub name: String,
    /// Includes attributes inherited from an enclosing `<apply>`.
    pub attributes: Attributes,
    /// Both the child's and the enclosing `<apply>`'s tags, as `ParseBackdrop`
    /// adds them to one set rather than choosing between them.
    pub tags: Vec<String>,
}

/// A rectangle of tiles whose origin is the room's top left corner.
///
/// Its size is that of the stored text, which leaves out empty tiles at the
/// right and bottom, so it is often smaller than the room.
#[derive(Clone, Debug, PartialEq)]
pub struct TileGrid<T> {
    pub width: usize,
    pub height: usize,
    /// Row by row, `width * height` long.
    pub cells: Vec<T>,
    empty: T,
}

impl<T: Copy> TileGrid<T> {
    #[cfg(test)]
    pub(crate) fn empty_for_tests(empty: T) -> Self {
        TileGrid {
            width: 0,
            height: 0,
            cells: Vec::new(),
            empty,
        }
    }

    fn from_rows(rows: Vec<Vec<T>>, empty: T) -> Self {
        let width = rows.iter().map(Vec::len).max().unwrap_or(0);
        let height = rows.len();
        let mut cells = Vec::with_capacity(width * height);
        for row in rows {
            cells.extend_from_slice(&row);
            cells.resize(cells.len() + width - row.len(), empty);
        }
        TileGrid {
            width,
            height,
            cells,
            empty,
        }
    }

    /// The tile at a position, or the empty tile outside the stored area.
    pub fn get(&self, x: i32, y: i32) -> T {
        match (usize::try_from(x), usize::try_from(y)) {
            (Ok(x), Ok(y)) if x < self.width && y < self.height => self.cells[y * self.width + x],
            _ => self.empty,
        }
    }
}

/// Reads and decodes one map file.
pub fn load(path: &Path) -> Result<Map> {
    let (package, root) = decode(&fs::read(path)?)?;
    build_map(package, &root)
}

/// Decodes a file's bytes into its package name and raw element tree.
///
/// Bytes after the root element are ignored.
pub fn decode(bytes: &[u8]) -> Result<(String, Element)> {
    let mut reader = Reader { bytes, offset: 0 };
    reader.read_file()
}

/// Reads the primitives of .NET's `BinaryReader`, all little-endian.
struct Reader<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> Reader<'a> {
    fn error<T>(&self, message: impl Into<String>) -> Result<T> {
        Err(Error::Format {
            offset: self.offset,
            message: message.into(),
        })
    }

    fn take(&mut self, count: usize) -> Result<&'a [u8]> {
        let rest = &self.bytes[self.offset..];
        if count > rest.len() {
            return self.error(format!("needed {count} bytes, found {}", rest.len()));
        }
        self.offset += count;
        Ok(&rest[..count])
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        let mut array = [0; N];
        array.copy_from_slice(self.take(N)?);
        Ok(array)
    }

    fn byte(&mut self) -> Result<u8> {
        Ok(self.array::<1>()?[0])
    }

    fn short(&mut self) -> Result<i16> {
        Ok(i16::from_le_bytes(self.array()?))
    }

    /// Counts and table indices are signed shorts in the file.
    fn count(&mut self) -> Result<usize> {
        let value = self.short()?;
        match usize::try_from(value) {
            Ok(count) => Ok(count),
            Err(_) => self.error(format!("negative count or index {value}")),
        }
    }

    /// UTF-8 text after its byte length, which is stored seven bits to a byte
    /// with the low bits first. The high bit marks that another byte follows.
    fn string(&mut self) -> Result<String> {
        let mut length = 0u64;
        for shift in (0..35).step_by(7) {
            let byte = self.byte()?;
            length |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                let bytes = self.take(length as usize)?;
                return match std::str::from_utf8(bytes) {
                    Ok(text) => Ok(text.to_owned()),
                    Err(error) => self.error(format!("string is not UTF-8: {error}")),
                };
            }
        }
        self.error("string length is longer than five bytes")
    }

    /// Pairs of (repeat count, character), after their total length in bytes.
    fn run_length_string(&mut self) -> Result<String> {
        let length = self.count()?;
        if length % 2 != 0 {
            return self.error(format!("run-length data has odd length {length}"));
        }
        let mut text = String::new();
        for run in self.take(length)?.chunks_exact(2) {
            text.extend(std::iter::repeat_n(char::from(run[1]), usize::from(run[0])));
        }
        Ok(text)
    }

    fn lookup(&mut self, table: &[String]) -> Result<String> {
        let index = self.count()?;
        match table.get(index) {
            Some(text) => Ok(text.clone()),
            None => self.error(format!(
                "string {index} is outside a table of {}",
                table.len()
            )),
        }
    }

    fn value(&mut self, table: &[String]) -> Result<Value> {
        Ok(match self.byte()? {
            0 => Value::Bool(self.byte()? != 0),
            1 => Value::Int(self.byte()?.into()),
            2 => Value::Int(self.short()?.into()),
            3 => Value::Int(i32::from_le_bytes(self.array()?)),
            4 => Value::Float(f32::from_le_bytes(self.array()?)),
            5 => Value::Text(self.lookup(table)?),
            6 => Value::Text(self.string()?),
            7 => Value::Text(self.run_length_string()?),
            tag => return self.error(format!("unknown value type {tag}")),
        })
    }

    fn element(&mut self, table: &[String]) -> Result<Element> {
        let name = self.lookup(table)?;
        let attributes = (0..self.byte()?)
            .map(|_| Ok((self.lookup(table)?, self.value(table)?)))
            .collect::<Result<_>>()?;
        let children = (0..self.count()?)
            .map(|_| self.element(table))
            .collect::<Result<_>>()?;
        Ok(Element {
            name,
            attributes: Attributes(attributes),
            children,
        })
    }

    fn read_file(&mut self) -> Result<(String, Element)> {
        let header = self.string()?;
        if header != HEADER {
            return self.error(format!("header is {header:?}, expected {HEADER:?}"));
        }
        let package = self.string()?;
        let table = (0..self.count()?)
            .map(|_| self.string())
            .collect::<Result<Vec<_>>>()?;
        Ok((package, self.element(&table)?))
    }
}

fn build_map(package: String, root: &Element) -> Result<Map> {
    let levels = root
        .child("levels")
        .ok_or_else(|| Error::Data(format!("<{}> has no <levels>", root.name)))?;
    let style = root.child("Style");
    let backdrops = |layer| {
        style.map_or(Vec::new(), |style| {
            build_backdrops(style.grandchildren(layer))
        })
    };

    Ok(Map {
        package,
        rooms: levels
            .children
            .iter()
            .map(|level| {
                // Entity errors alone do not say which of many rooms is at fault.
                build_room(level).map_err(|error| match error {
                    Error::Data(message) => {
                        Error::Data(format!("room {:?}: {message}", level.text_or_empty("name")))
                    }
                    other => other,
                })
            })
            .collect::<Result<_>>()?,
        fillers: root
            .grandchildren("Filler")
            .iter()
            .map(|filler| build_rect(filler, "w", "h"))
            .collect::<Result<_>>()?,
        foregrounds: backdrops("Foregrounds"),
        backgrounds: backdrops("Backgrounds"),
        background_color: style
            .and_then(|style| style.attributes.text("color"))
            .map(Cow::into_owned),
    })
}

fn build_rect(element: &Element, width: &str, height: &str) -> Result<Rect> {
    Ok(Rect {
        x: element.require_int("x")?,
        y: element.require_int("y")?,
        width: element.require_int(width)?,
        height: element.require_int(height)?,
    })
}

/// Flattens `<apply>` groups: each child takes the group's attributes, except
/// those it sets itself. Tags from both are kept.
fn build_backdrops(elements: &[Element]) -> Vec<Backdrop> {
    let mut backdrops = Vec::new();
    for element in elements {
        if !element.name.eq_ignore_ascii_case("apply") {
            backdrops.push(Backdrop {
                name: element.name.clone(),
                attributes: element.attributes.clone(),
                tags: backdrop_tags(&element.attributes, None),
            });
            continue;
        }
        for child in &element.children {
            let mut attributes = child.attributes.clone();
            for (key, value) in &element.attributes.0 {
                if attributes.get(key).is_none() {
                    attributes.0.push((key.clone(), value.clone()));
                }
            }
            backdrops.push(Backdrop {
                name: child.name.clone(),
                attributes,
                tags: backdrop_tags(&child.attributes, Some(&element.attributes)),
            });
        }
    }
    backdrops
}

fn backdrop_tags(own: &Attributes, above: Option<&Attributes>) -> Vec<String> {
    let mut tags = Vec::new();
    for attributes in std::iter::once(own).chain(above) {
        if let Some(tag) = attributes.text("tag") {
            let tag = tag.into_owned();
            if !tags.contains(&tag) {
                tags.push(tag);
            }
        }
    }
    tags
}

fn build_room(level: &Element) -> Result<Room> {
    let mut bounds = build_rect(level, "width", "height")?;
    // The editor stores a one-screen room as 23 whole tiles (184 px), but the
    // screen is 180 px high. The game makes the same correction on load.
    if bounds.height == 184 {
        bounds.height = 180;
    }

    let mut spawns = Vec::new();
    let mut entities = Vec::new();
    for element in level.grandchildren("entities") {
        if element.name == "player" {
            let local = element.position()?;
            spawns.push(Point {
                x: bounds.x as f32 + local.x,
                y: bounds.y as f32 + local.y,
            });
        } else {
            entities.push(build_entity(element)?);
        }
    }

    let decals = |layer| {
        level
            .grandchildren(layer)
            .iter()
            .map(build_decal)
            .collect::<Result<_>>()
    };
    let layer = |key| level.read(key, Attributes::bool);
    let stored_name = level.text_or_empty("name");

    Ok(Room {
        name: stored_name
            .strip_prefix("lvl_")
            .unwrap_or(&stored_name)
            .to_owned(),
        bounds,
        spawns,
        entities,
        triggers: level
            .grandchildren("triggers")
            .iter()
            .map(build_entity)
            .collect::<Result<_>>()?,
        foreground_decals: decals("fgdecals")?,
        background_decals: decals("bgdecals")?,
        solids: terrain_grid(level, "solids"),
        background: terrain_grid(level, "bg"),
        foreground_tiles: scenery_grid(level, "fgtiles")?,
        background_tiles: scenery_grid(level, "bgtiles")?,
        object_tiles: scenery_grid(level, "objtiles")?,
        dark: level.flag("dark")?,
        space: level.flag("space")?,
        underwater: level.flag("underwater")?,
        whisper: level.flag("whisper")?,
        disable_down_transition: level.flag("disableDownTransition")?,
        wind_pattern: level
            .attributes
            .text("windPattern")
            .map_or_else(|| "None".to_owned(), Cow::into_owned),
        camera_offset: Point {
            x: level.float_or("cameraOffsetX", 0.0)?,
            y: level.float_or("cameraOffsetY", 0.0)?,
        },
        audio: RoomAudio {
            music: level.text_or_empty("music"),
            alt_music: level.text_or_empty("alt_music"),
            ambience: level.text_or_empty("ambience"),
            music_progress: progress(level, "musicProgress")?,
            ambience_progress: progress(level, "ambienceProgress")?,
            music_layers: [
                layer("musicLayer1")?,
                layer("musicLayer2")?,
                layer("musicLayer3")?,
                layer("musicLayer4")?,
            ],
            delay_alt_music_fade: level.flag("delayAltMusicFade")?,
        },
        attributes: level.attributes.clone(),
    })
}

/// Music progress is a number, or an empty string when the room leaves it alone.
fn progress(level: &Element, key: &str) -> Result<Option<i32>> {
    match level.attributes.get(key) {
        Some(Value::Text(text)) if text.is_empty() => Ok(None),
        _ => level.read(key, Attributes::int),
    }
}

fn build_entity(element: &Element) -> Result<Entity> {
    Ok(Entity {
        name: element.name.clone(),
        id: element.int_or_zero("id")?,
        position: element.position()?,
        width: element.int_or_zero("width")?,
        height: element.int_or_zero("height")?,
        origin: Point {
            x: element.float_or("originX", 0.0)?,
            y: element.float_or("originY", 0.0)?,
        },
        nodes: element
            .children
            .iter()
            .map(Element::position)
            .collect::<Result<_>>()?,
        attributes: element.attributes.clone(),
    })
}

fn build_decal(element: &Element) -> Result<Decal> {
    let path = element.text_or_empty("texture").replace('\\', "/");
    let key = path.strip_suffix(".png").unwrap_or(&path);
    Ok(Decal {
        texture: format!("decals/{key}"),
        position: element.position()?,
        scale: Point {
            x: element.float_or("scaleX", 1.0)?,
            y: element.float_or("scaleY", 1.0)?,
        },
    })
}

fn tile_text<'a>(level: &'a Element, layer: &str) -> Cow<'a, str> {
    level
        .child(layer)
        .and_then(|tiles| tiles.attributes.text("innerText"))
        .unwrap_or_default()
}

/// Terrain is one character per tile and one line per row.
fn terrain_grid(level: &Element, layer: &str) -> TileGrid<char> {
    let rows = tile_text(level, layer)
        .lines()
        .map(|line| line.chars().collect())
        .collect();
    TileGrid::from_rows(rows, AIR)
}

/// Scenery is comma-separated tile indices. A blank cell is empty.
fn scenery_grid(level: &Element, layer: &str) -> Result<TileGrid<i32>> {
    let parse_cell = |cell: &str| match cell.trim() {
        "" => Ok(NO_TILE),
        text => text
            .parse()
            .map_err(|_| Error::Data(format!("<{layer}> has invalid tile index {text:?}"))),
    };
    let rows = tile_text(level, layer)
        .lines()
        .map(|line| line.split(',').map(parse_cell).collect())
        .collect::<Result<_>>()?;
    Ok(TileGrid::from_rows(rows, NO_TILE))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A value with the exact encoding a test wants, unlike `Value`.
    enum Raw {
        Bool(bool),
        Byte(u8),
        Short(i16),
        Long(i32),
        Float(f32),
        Lookup(&'static str),
        Inline(&'static str),
        Runs(&'static [(u8, u8)]),
    }

    struct Node(&'static str, Vec<(&'static str, Raw)>, Vec<Node>);

    fn node(name: &'static str, attributes: Vec<(&'static str, Raw)>, children: Vec<Node>) -> Node {
        Node(name, attributes, children)
    }

    fn put_string(out: &mut Vec<u8>, text: &str) {
        let mut length = text.len();
        while length >= 0x80 {
            out.push(length as u8 | 0x80);
            length >>= 7;
        }
        out.push(length as u8);
        out.extend(text.as_bytes());
    }

    fn put_lookup(out: &mut Vec<u8>, table: &mut Vec<String>, text: &str) {
        let index = table
            .iter()
            .position(|entry| entry == text)
            .unwrap_or_else(|| {
                table.push(text.to_owned());
                table.len() - 1
            });
        out.extend((index as i16).to_le_bytes());
    }

    fn put_node(
        out: &mut Vec<u8>,
        table: &mut Vec<String>,
        Node(name, attributes, children): &Node,
    ) {
        put_lookup(out, table, name);
        out.push(attributes.len() as u8);
        for (key, value) in attributes {
            put_lookup(out, table, key);
            match value {
                Raw::Bool(value) => out.extend([0, u8::from(*value)]),
                Raw::Byte(value) => out.extend([1, *value]),
                Raw::Short(value) => {
                    out.push(2);
                    out.extend(value.to_le_bytes());
                }
                Raw::Long(value) => {
                    out.push(3);
                    out.extend(value.to_le_bytes());
                }
                Raw::Float(value) => {
                    out.push(4);
                    out.extend(value.to_le_bytes());
                }
                Raw::Lookup(text) => {
                    out.push(5);
                    put_lookup(out, table, text);
                }
                Raw::Inline(text) => {
                    out.push(6);
                    put_string(out, text);
                }
                Raw::Runs(runs) => {
                    out.push(7);
                    out.extend((runs.len() as i16 * 2).to_le_bytes());
                    out.extend(runs.iter().flat_map(|(count, tile)| [*count, *tile]));
                }
            }
        }
        out.extend((children.len() as i16).to_le_bytes());
        for child in children {
            put_node(out, table, child);
        }
    }

    fn encode(root: Node) -> Vec<u8> {
        let (mut body, mut table) = (Vec::new(), Vec::new());
        put_node(&mut body, &mut table, &root);
        let mut out = Vec::new();
        put_string(&mut out, HEADER);
        put_string(&mut out, "test-map");
        out.extend((table.len() as i16).to_le_bytes());
        for text in &table {
            put_string(&mut out, text);
        }
        out.extend(body);
        out
    }

    fn build(root: Node) -> Result<Map> {
        let (package, root) = decode(&encode(root))?;
        build_map(package, &root)
    }

    fn level(extra: Vec<(&'static str, Raw)>, children: Vec<Node>) -> Node {
        let mut attributes = vec![
            ("name", Raw::Lookup("lvl_a-01")),
            ("x", Raw::Short(-320)),
            ("y", Raw::Long(70_000)),
            ("width", Raw::Short(320)),
            ("height", Raw::Byte(184)),
        ];
        attributes.extend(extra);
        node(
            "Map",
            vec![],
            vec![node(
                "levels",
                vec![],
                vec![node("level", attributes, children)],
            )],
        )
    }

    #[test]
    fn extracts_a_room() {
        let map = build(level(
            vec![
                ("dark", Raw::Bool(true)),
                ("musicLayer2", Raw::Bool(false)),
                ("musicProgress", Raw::Inline("")),
                ("ambienceProgress", Raw::Byte(3)),
            ],
            vec![
                node(
                    "solids",
                    vec![(
                        "innerText",
                        Raw::Runs(&[(3, b'1'), (1, b'\n'), (1, b'0'), (1, b'g')]),
                    )],
                    vec![],
                ),
                node(
                    "fgtiles",
                    vec![("innerText", Raw::Inline("-1,12\r\n7"))],
                    vec![],
                ),
                node(
                    "entities",
                    vec![],
                    vec![
                        node(
                            "player",
                            vec![("x", Raw::Byte(16)), ("y", Raw::Byte(8))],
                            vec![],
                        ),
                        node(
                            "zipMover",
                            vec![
                                ("id", Raw::Byte(9)),
                                ("x", Raw::Float(4.5)),
                                ("width", Raw::Byte(24)),
                                ("label", Raw::Byte(1)),
                            ],
                            vec![node(
                                "node",
                                vec![("x", Raw::Short(-8)), ("y", Raw::Byte(200))],
                                vec![],
                            )],
                        ),
                    ],
                ),
                node(
                    "triggers",
                    vec![],
                    vec![node("cameraTargetTrigger", vec![], vec![])],
                ),
                node(
                    "bgdecals",
                    vec![],
                    vec![node(
                        "decal",
                        vec![
                            ("texture", Raw::Lookup("1-forsakencity\\flag00.png")),
                            ("scaleX", Raw::Short(-1)),
                        ],
                        vec![],
                    )],
                ),
            ],
        ))
        .unwrap();

        assert_eq!(map.package, "test-map");
        let room = map.room("a-01").unwrap();
        assert_eq!(
            room.bounds,
            Rect {
                x: -320,
                y: 70_000,
                width: 320,
                height: 180
            }
        );
        assert_eq!(
            room.spawns,
            [Point {
                x: -304.0,
                y: 70_008.0
            }]
        );
        assert!(room.dark && !room.space);
        assert_eq!(room.audio.music_layers, [None, Some(false), None, None]);
        assert_eq!(
            (room.audio.music_progress, room.audio.ambience_progress),
            (None, Some(3))
        );

        assert_eq!((room.solids.width, room.solids.height), (3, 2));
        assert_eq!(room.solids.cells, ['1', '1', '1', '0', 'g', '0']);
        assert_eq!(
            (
                room.solids.get(-1, 0),
                room.solids.get(1, 1),
                room.solids.get(0, 2)
            ),
            ('0', 'g', '0')
        );
        assert_eq!(room.foreground_tiles.cells, [-1, 12, 7, -1]);
        assert_eq!(room.object_tiles.get(0, 0), NO_TILE);

        let [mover] = &room.entities[..] else {
            panic!("player must not be an entity")
        };
        assert_eq!(
            (mover.name.as_str(), mover.id, mover.width),
            ("zipMover", 9, 24)
        );
        assert_eq!(mover.position, Point { x: 4.5, y: 0.0 });
        assert_eq!(mover.nodes, [Point { x: -8.0, y: 200.0 }]);
        assert_eq!(mover.attributes.text("label").as_deref(), Some("1"));
        assert_eq!(room.triggers[0].name, "cameraTargetTrigger");
        assert_eq!(
            room.background_decals[0].texture,
            "decals/1-forsakencity/flag00"
        );
        assert_eq!(room.background_decals[0].scale, Point { x: -1.0, y: 1.0 });
    }

    #[test]
    fn flattens_backdrops_and_reads_fillers() {
        let map = build(node(
            "Map",
            vec![],
            vec![
                node("levels", vec![], vec![]),
                node(
                    "Filler",
                    vec![],
                    vec![node(
                        "rect",
                        vec![
                            ("x", Raw::Short(-5)),
                            ("y", Raw::Byte(2)),
                            ("w", Raw::Byte(3)),
                            ("h", Raw::Byte(4)),
                        ],
                        vec![],
                    )],
                ),
                node(
                    "Style",
                    vec![("color", Raw::Lookup("0a0b0c"))],
                    vec![node(
                        "Backgrounds",
                        vec![],
                        vec![
                            node(
                                "apply",
                                vec![("scrollx", Raw::Float(0.5)), ("only", Raw::Lookup("a-*"))],
                                vec![node("parallax", vec![("scrollx", Raw::Byte(1))], vec![])],
                            ),
                            node("snowbg", vec![], vec![]),
                        ],
                    )],
                ),
            ],
        ))
        .unwrap();

        assert_eq!(
            map.fillers,
            [Rect {
                x: -5,
                y: 2,
                width: 3,
                height: 4
            }]
        );
        assert_eq!(map.background_color.as_deref(), Some("0a0b0c"));
        assert!(map.foregrounds.is_empty());
        assert_eq!(map.backgrounds[0].name, "parallax");
        assert_eq!(map.backgrounds[0].attributes.float("scrollx"), Some(1.0));
        assert_eq!(
            map.backgrounds[0].attributes.text("only").as_deref(),
            Some("a-*")
        );
        assert_eq!(map.backgrounds[1].name, "snowbg");
    }

    #[test]
    fn rejects_damaged_files() {
        let bytes = encode(level(vec![], vec![]));
        for length in 0..bytes.len() {
            assert!(
                matches!(decode(&bytes[..length]), Err(Error::Format { .. })),
                "cut at {length}"
            );
        }
        let mut wrong_header = bytes;
        wrong_header[1] = b'X';
        assert!(
            decode(&wrong_header)
                .unwrap_err()
                .to_string()
                .contains("header")
        );
    }

    #[test]
    fn data_errors_name_the_room_and_attribute() {
        let error = build(level(vec![("dark", Raw::Lookup("maybe"))], vec![]))
            .unwrap_err()
            .to_string();
        assert!(error.contains("a-01") && error.contains("dark"), "{error}");
    }

    #[test]
    fn long_strings_use_a_multi_byte_length() {
        let text = "é".repeat(10_000);
        let mut bytes = Vec::new();
        put_string(&mut bytes, &text);
        assert_eq!(
            Reader {
                bytes: &bytes,
                offset: 0
            }
            .string()
            .unwrap(),
            text
        );
    }

    /// Run with `CELESTE_MAPS=<game>/Content/Maps` and `--ignored --nocapture`.
    #[test]
    #[ignore = "needs the maps of a Celeste install"]
    fn decodes_the_supplied_game() {
        let directory = std::env::var_os("CELESTE_MAPS").expect("CELESTE_MAPS is not set");
        let mut paths: Vec<_> = fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|extension| extension == "bin"))
            .collect();
        paths.sort();
        assert!(!paths.is_empty(), "no maps found");

        for path in paths {
            let name = path.display();
            let map = load(&path).unwrap_or_else(|error| panic!("{name}: {error}"));

            // A decoder that drifted out of step would not end on the last byte.
            let bytes = fs::read(&path).unwrap();
            let mut reader = Reader {
                bytes: &bytes,
                offset: 0,
            };
            reader.read_file().unwrap();
            assert_eq!(reader.offset, bytes.len(), "{name}: trailing bytes");

            assert!(!map.rooms.is_empty(), "{name}: no rooms");
            for room in &map.rooms {
                assert!(
                    room.bounds.width > 0 && room.bounds.height > 0,
                    "{name}: {}",
                    room.name
                );
            }
            let total = |count: fn(&Room) -> usize| map.rooms.iter().map(count).sum::<usize>();
            println!(
                "{}: {} rooms, {} spawns, {} entities, {} triggers, {} decals, {} solid tiles, {} fillers, {} backdrops",
                map.package,
                map.rooms.len(),
                total(|room| room.spawns.len()),
                total(|room| room.entities.len()),
                total(|room| room.triggers.len()),
                total(|room| room.foreground_decals.len() + room.background_decals.len()),
                total(|room| room
                    .solids
                    .cells
                    .iter()
                    .filter(|tile| **tile != AIR)
                    .count()),
                map.fillers.len(),
                map.foregrounds.len() + map.backgrounds.len(),
            );
        }
    }

    #[test]
    fn keeps_both_inherited_and_own_backdrop_tags() {
        let map = build(node(
            "Map",
            vec![],
            vec![
                node("levels", vec![], vec![]),
                node(
                    "Style",
                    vec![],
                    vec![node(
                        "Backgrounds",
                        vec![],
                        vec![node(
                            "apply",
                            vec![
                                ("tag", Raw::Lookup("outer")),
                                ("only", Raw::Lookup("a-*")),
                            ],
                            vec![
                                node(
                                    "parallax",
                                    vec![
                                        ("texture", Raw::Lookup("mist")),
                                        ("tag", Raw::Lookup("inner")),
                                    ],
                                    vec![],
                                ),
                                node("parallax", vec![("texture", Raw::Lookup("mist"))], vec![]),
                            ],
                        )],
                    )],
                ),
            ],
        ))
        .unwrap();
        assert_eq!(map.backgrounds.len(), 2);
        assert_eq!(map.backgrounds[0].tags, ["inner", "outer"]);
        assert_eq!(map.backgrounds[1].tags, ["outer"]);
        assert_eq!(
            map.backgrounds[0].attributes.text("only").as_deref(),
            Some("a-*")
        );
        assert_eq!(
            map.backgrounds[0].attributes.text("tag").as_deref(),
            Some("inner")
        );
        assert_eq!(
            map.backgrounds[1].attributes.text("tag").as_deref(),
            Some("outer")
        );
    }
}
