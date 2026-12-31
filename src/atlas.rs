//! Reads Celeste's texture atlases from `Content/Graphics/Atlases`.
//!
//! An atlas is a `.meta` file that names sprites, plus `.data` files that hold
//! run-length encoded pixels. The caller supplies the game files; this module
//! contains none of them.
//!
//! ```ignore
//! let atlas = Atlas::load(&atlases.join("Gameplay.meta"), AtlasFormat::Packed)?;
//! let textures = atlas.load_textures()?;
//! for sprite in atlas.frames("characters/player/idle") {
//!     let pixels = textures[sprite.source].region(sprite.clip)?;
//!     // Draw `pixels` at position + sprite.draw_offset.
//! }
//! ```

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::{fmt, fs, io};

/// The game decodes into a fixed 64 MiB buffer, so no valid texture is larger.
/// Checking this first stops a corrupt header from causing a huge allocation.
const MAX_TEXTURE_BYTES: usize = 64 * 1024 * 1024;

/// Width (u32), height (u32), alpha flag (u8).
const TEXTURE_HEADER_BYTES: usize = 9;

/// How a `.meta` file maps sprites to `.data` files. Both kinds share one byte
/// layout and the file does not say which it is, so the caller must know.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AtlasFormat {
    /// Many sprites share each texture page (the game's `Packer`), as in `Gameplay`.
    Packed,
    /// Each sprite has its own `.data` file in a folder (the game's `PackerNoAtlas`).
    Loose,
}

#[derive(Debug)]
pub enum AtlasError {
    Io {
        path: PathBuf,
        source: io::Error,
    },
    /// The bytes do not follow the format. `path` is absent for in-memory input.
    Invalid {
        path: Option<PathBuf>,
        reason: String,
    },
}

pub type Result<T> = std::result::Result<T, AtlasError>;

impl AtlasError {
    fn invalid(reason: impl Into<String>) -> Self {
        Self::Invalid {
            path: None,
            reason: reason.into(),
        }
    }

    /// Names the file that a parse error came from.
    fn in_file(self, file: &Path) -> Self {
        match self {
            Self::Invalid { path: None, reason } => Self::Invalid {
                path: Some(file.to_owned()),
                reason,
            },
            other => other,
        }
    }
}

impl fmt::Display for AtlasError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, source } => write!(f, "{}: {source}", path.display()),
            Self::Invalid {
                path: Some(path),
                reason,
            } => {
                write!(f, "{}: {reason}", path.display())
            }
            Self::Invalid { path: None, reason } => f.write_str(reason),
        }
    }
}

impl std::error::Error for AtlasError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            Self::Invalid { .. } => None,
        }
    }
}

/// A pixel rectangle within a texture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sprite {
    /// Path without extension, separated by `/`.
    pub name: String,
    /// Index into [`Atlas::sources`].
    pub source: usize,
    /// Where the stored pixels sit in the source texture.
    pub clip: Rect,
    /// Where the stored pixels sit in the full frame. The packer trims
    /// transparent borders, so a sprite is often smaller than its frame.
    pub draw_offset: (i32, i32),
    /// Size of the full frame before trimming. Origins and centring use this,
    /// not the clip size.
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug)]
pub struct Atlas {
    /// Holds the `.meta` file; source paths are relative to it.
    directory: PathBuf,
    sources: Vec<String>,
    sprites: Vec<Sprite>,
    /// Lowercase name to index in `sprites`; the game ignores case in names.
    by_name: HashMap<String, usize>,
    /// Alias to sprite name. Unlike sprite names, aliases are case-sensitive.
    links: HashMap<String, String>,
    /// Whether [`Atlas::load_texture`] decodes pixels, or only reads sizes.
    has_pixels: bool,
}

impl Atlas {
    pub fn load(meta_path: &Path, format: AtlasFormat) -> Result<Self> {
        let directory = meta_path.parent().unwrap_or(Path::new(""));
        Self::parse(&read_file(meta_path)?, directory, format)
            .map_err(|error| error.in_file(meta_path))
    }

    /// Parses `.meta` bytes. `directory` is where the `.data` files live.
    pub fn parse(meta: &[u8], directory: &Path, format: AtlasFormat) -> Result<Self> {
        let mut reader = Reader {
            bytes: meta,
            position: 0,
        };
        // Version, packer arguments and content hash: the game ignores all three.
        reader.i32()?;
        reader.string()?;
        reader.i32()?;

        let mut atlas = Self {
            directory: directory.to_owned(),
            sources: Vec::new(),
            sprites: Vec::new(),
            by_name: HashMap::new(),
            links: HashMap::new(),
            has_pixels: true,
        };

        // A group is a texture page when packed and a folder when loose.
        for _ in 0..reader.count()? {
            let group = reader.string()?.replace('\\', "/");
            if format == AtlasFormat::Packed {
                atlas.sources.push(format!("{group}.data"));
            }
            for _ in 0..reader.count()? {
                let name = reader.string()?.replace('\\', "/");
                let mut clip = Rect {
                    x: reader.unsigned()?,
                    y: reader.unsigned()?,
                    width: reader.unsigned()?,
                    height: reader.unsigned()?,
                };
                // Stored as the frame's position relative to the clip, so the
                // sign flips to get the clip's position within the frame.
                let draw_offset = (-i32::from(reader.i16()?), -i32::from(reader.i16()?));
                let (width, height) = (reader.unsigned()?, reader.unsigned()?);

                if format == AtlasFormat::Loose {
                    // The game draws the whole file and ignores the stored position.
                    (clip.x, clip.y) = (0, 0);
                    atlas.sources.push(format!("{group}/{name}.data"));
                }
                // A repeated name replaces the earlier sprite, as in the game.
                atlas
                    .by_name
                    .insert(name.to_ascii_lowercase(), atlas.sprites.len());
                atlas.sprites.push(Sprite {
                    name,
                    source: atlas.sources.len() - 1,
                    clip,
                    draw_offset,
                    width,
                    height,
                });
            }
        }

        if reader.position < meta.len() && reader.string()? == "LINKS" {
            for _ in 0..reader.count()? {
                let alias = reader.string()?;
                atlas.links.insert(alias, reader.string()?);
            }
        }
        Ok(atlas)
    }

    /// The same sprites, whose textures load whole or with their sizes only. A
    /// run that never draws needs no more: play goes by names, frames and sizes.
    pub fn with_pixels(self, has_pixels: bool) -> Self {
        Self { has_pixels, ..self }
    }

    pub fn has_pixels(&self) -> bool {
        self.has_pixels
    }

    /// Texture paths relative to the `.meta` file, indexed by [`Sprite::source`].
    pub fn sources(&self) -> &[String] {
        &self.sources
    }

    /// All sprites in file order.
    pub fn sprites(&self) -> &[Sprite] {
        &self.sprites
    }

    /// Finds a sprite by its exact name, ignoring ASCII case.
    pub fn sprite(&self, name: &str) -> Option<&Sprite> {
        let index = *self.by_name.get(&name.to_ascii_lowercase())?;
        Some(&self.sprites[index])
    }

    /// Finds the sprite an alias points to. Only the `LINKS` section is searched.
    pub fn linked_sprite(&self, alias: &str) -> Option<&Sprite> {
        self.sprite(self.links.get(alias)?)
    }

    /// Finds one animation frame, such as `idle` + 3 for `idle03`. The number of
    /// padding zeros varies between animations, so this tries zero to five, as
    /// the game does. Frame 0 may also be the bare name.
    pub fn frame(&self, prefix: &str, index: usize) -> Option<&Sprite> {
        if index == 0
            && let Some(sprite) = self.sprite(prefix)
        {
            return Some(sprite);
        }
        (0..6).find_map(|zeros| self.sprite(&format!("{prefix}{:0<zeros$}{index}", "")))
    }

    /// All frames of an animation in order, stopping at the first gap.
    pub fn frames<'a>(&'a self, prefix: &'a str) -> impl Iterator<Item = &'a Sprite> + 'a {
        (0..).map_while(move |index| self.frame(prefix, index))
    }

    /// Decodes one texture. `source` is a [`Sprite::source`] from this atlas.
    pub fn load_texture(&self, source: usize) -> Result<Image> {
        let path = self.directory.join(&self.sources[source]);
        if self.has_pixels {
            Image::load(&path)
        } else {
            Image::load_size(&path)
        }
    }

    /// Decodes every texture, indexed by [`Sprite::source`]. A page can take
    /// 64 MiB, so prefer [`Atlas::load_texture`] for large loose atlases.
    pub fn load_textures(&self) -> Result<Vec<Image>> {
        (0..self.sources.len())
            .map(|source| self.load_texture(source))
            .collect()
    }
}

/// Tightly packed RGBA pixels, four bytes each, rows from top to bottom. The
/// game files store colour premultiplied by alpha, so blend with source factor
/// one, not source alpha. An image without pixels has its size and no `rgba`:
/// see [`Atlas::with_pixels`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Image {
    pub fn load(path: &Path) -> Result<Self> {
        Self::decode(&read_file(path)?).map_err(|error| error.in_file(path))
    }

    /// Reads only the size from the header of a `.data` file.
    fn load_size(path: &Path) -> Result<Self> {
        let io_error = |source| AtlasError::Io {
            path: path.to_owned(),
            source,
        };
        let mut size = [0; 8];
        fs::File::open(path)
            .and_then(|mut file| file.read_exact(&mut size))
            .map_err(io_error)?;
        let [a, b, c, d, e, f, g, h] = size;
        Ok(Self {
            width: u32::from_le_bytes([a, b, c, d]),
            height: u32::from_le_bytes([e, f, g, h]),
            rgba: Vec::new(),
        })
    }

    /// Decodes a `.data` file. After the header come runs that may cross rows:
    /// a pixel count, then the colour as `A B G R`, or `B G R` for opaque files.
    /// A fully transparent run stops after its zero alpha byte.
    pub fn decode(data: &[u8]) -> Result<Self> {
        let truncated = || AtlasError::invalid("texture data ends early");
        let (header, mut runs) = data
            .split_at_checked(TEXTURE_HEADER_BYTES)
            .ok_or_else(truncated)?;
        let width = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
        let height = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
        let has_alpha = header[8] == 1;

        let size = u64::from(width)
            .checked_mul(u64::from(height))
            .and_then(|pixels| pixels.checked_mul(4))
            .filter(|&size| size <= MAX_TEXTURE_BYTES as u64)
            .ok_or_else(|| {
                AtlasError::invalid(format!("texture size {width}x{height} is too large"))
            })? as usize;

        // Starts transparent, so runs with zero alpha only need to move ahead.
        let mut rgba = vec![0; size];
        let mut position = 0;
        while position < size {
            let (pixel, used) = match (has_alpha, runs) {
                (true, [_, 0, ..]) => ([0; 4], 2),
                (true, [_, a, b, g, r, ..]) => ([*r, *g, *b, *a], 5),
                (false, [_, b, g, r, ..]) => ([*r, *g, *b, 255], 4),
                _ => return Err(truncated()),
            };
            let end = position + usize::from(runs[0]) * 4;
            // An empty run would make no progress in the game's decoder either.
            if end == position || end > size {
                return Err(AtlasError::invalid(format!(
                    "run of {} pixels at pixel {} does not fit a {width}x{height} texture",
                    runs[0],
                    position / 4,
                )));
            }
            if pixel[3] != 0 {
                rgba[position..end].as_chunks_mut::<4>().0.fill(pixel);
            }
            position = end;
            runs = &runs[used..];
        }
        Ok(Self {
            width,
            height,
            rgba,
        })
    }

    /// Copies out a rectangle, such as [`Sprite::clip`].
    pub fn region(&self, rect: Rect) -> Result<Self> {
        let Rect {
            x,
            y,
            width,
            height,
        } = rect;
        let fits = |start: u32, length: u32, limit: u32| {
            start.checked_add(length).is_some_and(|end| end <= limit)
        };
        if !fits(x, width, self.width) || !fits(y, height, self.height) {
            return Err(AtlasError::invalid(format!(
                "region {width}x{height} at ({x}, {y}) is outside a {}x{} texture",
                self.width, self.height,
            )));
        }

        if self.rgba.is_empty() {
            return Ok(Self {
                width,
                height,
                rgba: Vec::new(),
            });
        }
        let stride = self.width as usize * 4;
        let row_bytes = width as usize * 4;
        let mut rgba = Vec::with_capacity(row_bytes * height as usize);
        for row in y as usize..(y + height) as usize {
            let start = row * stride + x as usize * 4;
            rgba.extend_from_slice(&self.rgba[start..start + row_bytes]);
        }
        Ok(Self {
            width,
            height,
            rgba,
        })
    }
}

fn read_file(path: &Path) -> Result<Vec<u8>> {
    fs::read(path).map_err(|source| AtlasError::Io {
        path: path.to_owned(),
        source,
    })
}

/// Reads the little-endian layout that .NET's `BinaryWriter` produces.
struct Reader<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, length: usize) -> Result<&'a [u8]> {
        let taken = self.bytes[self.position..].get(..length).ok_or_else(|| {
            AtlasError::invalid(format!(
                "atlas metadata ends early at byte {}",
                self.position
            ))
        })?;
        self.position += length;
        Ok(taken)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        let mut array = [0; N];
        array.copy_from_slice(self.take(N)?);
        Ok(array)
    }

    fn i32(&mut self) -> Result<i32> {
        self.array().map(i32::from_le_bytes)
    }

    fn i16(&mut self) -> Result<i16> {
        self.array().map(i16::from_le_bytes)
    }

    /// Reads a signed 16-bit value that must not be negative.
    fn unsigned(&mut self) -> Result<u32> {
        let value = self.i16()?;
        u32::try_from(value).map_err(|_| {
            AtlasError::invalid(format!(
                "unexpected negative value {value} at byte {}",
                self.position - 2,
            ))
        })
    }

    fn count(&mut self) -> Result<u32> {
        self.unsigned()
    }

    /// Reads UTF-8 text prefixed by its byte length, stored seven bits per byte
    /// with the high bit set on every byte but the last.
    fn string(&mut self) -> Result<String> {
        let start = self.position;
        let mut length = 0;
        for shift in (0..).step_by(7) {
            // Four bytes hold 28 bits, far more than any name needs.
            if shift > 21 {
                return Err(AtlasError::invalid(format!(
                    "bad string length at byte {start}"
                )));
            }
            let [byte] = self.array()?;
            length |= usize::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                break;
            }
        }
        String::from_utf8(self.take(length)?.to_vec())
            .map_err(|_| AtlasError::invalid(format!("string at byte {start} is not UTF-8")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        values
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect()
    }

    /// One group of sprites, each with clip (1, 0, 2, 2) in an 8x6 frame.
    fn meta(group: &str, names: &[&str]) -> Vec<u8> {
        // Long packer arguments force a two-byte string length.
        let mut bytes = [&[0; 4], &string(&"a".repeat(200))[..], &[0; 4]].concat();
        bytes.extend(shorts(&[1]));
        bytes.extend(string(group));
        bytes.extend(shorts(&[names.len() as i16]));
        for name in names {
            bytes.extend(string(name));
            bytes.extend(shorts(&[1, 0, 2, 2, -3, -4, 8, 6]));
        }
        bytes
    }

    fn parse(meta: &[u8], format: AtlasFormat) -> Result<Atlas> {
        Atlas::parse(meta, Path::new("atlases"), format)
    }

    fn texture(width: u32, height: u32, alpha: u8, runs: &[u8]) -> Vec<u8> {
        [
            &width.to_le_bytes()[..],
            &height.to_le_bytes(),
            &[alpha],
            runs,
        ]
        .concat()
    }

    #[test]
    fn parses_packed_sprites() {
        let atlas = parse(&meta("Page0", &["dir\\Idle00"]), AtlasFormat::Packed).unwrap();
        assert_eq!(atlas.sources(), ["Page0.data"]);
        assert_eq!(
            atlas.sprite("DIR/idle00"),
            Some(&Sprite {
                name: "dir/Idle00".into(),
                source: 0,
                clip: Rect {
                    x: 1,
                    y: 0,
                    width: 2,
                    height: 2
                },
                draw_offset: (3, 4),
                width: 8,
                height: 6,
            })
        );
    }

    #[test]
    fn gives_each_loose_sprite_its_own_source() {
        let atlas = parse(&meta("Folder", &["a", "sub\\b"]), AtlasFormat::Loose).unwrap();
        assert_eq!(atlas.sources(), ["Folder/a.data", "Folder/sub/b.data"]);
        let sprite = atlas.sprite("sub/b").unwrap();
        assert_eq!((sprite.source, sprite.clip.x), (1, 0));
    }

    #[test]
    fn finds_frames_and_links() {
        let names = ["run00", "run01", "run03", "bare", "bare1", "deep000002"];
        let mut bytes = meta("Page0", &names);
        bytes.extend(
            [
                string("LINKS"),
                shorts(&[1]),
                string("alias"),
                string("run01"),
            ]
            .concat(),
        );
        let atlas = parse(&bytes, AtlasFormat::Packed).unwrap();

        let frames = |prefix| {
            atlas
                .frames(prefix)
                .map(|s| s.name.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(frames("run"), ["run00", "run01"]);
        assert_eq!(frames("bare"), ["bare", "bare1"]);
        assert_eq!(atlas.frame("deep", 2).unwrap().name, "deep000002");
        assert_eq!(atlas.linked_sprite("alias").unwrap().name, "run01");
        assert!(atlas.sprite("alias").is_none());
    }

    #[test]
    fn rejects_truncated_metadata() {
        let bytes = meta("Page0", &["a"]);
        for length in 0..bytes.len() {
            assert!(
                parse(&bytes[..length], AtlasFormat::Packed).is_err(),
                "length {length}"
            );
        }
    }

    #[test]
    fn decodes_runs_and_extracts_a_region() {
        // The middle run crosses from the first row into the second.
        let runs = [1, 255, 3, 2, 1, 3, 0, 2, 128, 6, 5, 4];
        let image = Image::decode(&texture(3, 2, 1, &runs)).unwrap();
        let (red, clear, half) = ([1, 2, 3, 255], [0; 4], [4, 5, 6, 128]);
        assert_eq!(image.rgba, [red, clear, clear, clear, half, half].concat());

        let region = image
            .region(Rect {
                x: 1,
                y: 0,
                width: 2,
                height: 2,
            })
            .unwrap();
        assert_eq!(region.rgba, [clear, clear, half, half].concat());
        assert!(
            image
                .region(Rect {
                    x: 2,
                    y: 0,
                    width: 2,
                    height: 1
                })
                .is_err()
        );
        assert!(
            image
                .region(Rect {
                    x: u32::MAX,
                    y: 0,
                    width: 2,
                    height: 1
                })
                .is_err()
        );
    }

    #[test]
    fn decodes_opaque_textures() {
        let image = Image::decode(&texture(2, 1, 0, &[2, 3, 2, 1])).unwrap();
        assert_eq!(image.rgba, [1, 2, 3, 255, 1, 2, 3, 255]);
    }

    #[test]
    fn rejects_corrupt_textures() {
        for (case, data) in [
            ("short header", vec![0; 8]),
            ("missing runs", texture(1, 1, 1, &[])),
            ("cut run", texture(1, 1, 1, &[1, 255, 0, 0])),
            ("empty run", texture(1, 1, 1, &[0, 0])),
            ("run past the end", texture(1, 1, 1, &[2, 0])),
            ("oversized", texture(u32::MAX, u32::MAX, 1, &[])),
        ] {
            assert!(Image::decode(&data).is_err(), "{case}");
        }
    }

    /// Checks every atlas in a real install. Needs the game's files:
    /// `CELESTE_ATLASES=.../Content/Graphics/Atlases <test binary> --ignored`
    #[test]
    #[ignore = "needs CELESTE_ATLASES to point at a Celeste install"]
    fn reads_every_supplied_atlas() {
        let directory = std::env::var_os("CELESTE_ATLASES").expect("CELESTE_ATLASES is not set");
        let mut metas: Vec<_> = fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "meta")
            })
            .collect();
        metas.sort();
        assert!(!metas.is_empty());

        for meta_path in metas {
            // A packed atlas has its first page beside the `.meta` file.
            let packed = Atlas::load(&meta_path, AtlasFormat::Packed).unwrap();
            let format = if packed.directory.join(&packed.sources[0]).is_file() {
                AtlasFormat::Packed
            } else {
                AtlasFormat::Loose
            };
            let atlas = Atlas::load(&meta_path, format).unwrap();

            for alias in atlas.links.keys() {
                assert!(atlas.linked_sprite(alias).is_some(), "broken link {alias}");
            }

            // File order groups sprites by source, so one texture at a time is enough.
            let mut loaded: Option<(usize, Image)> = None;
            for sprite in atlas.sprites() {
                if loaded
                    .as_ref()
                    .is_none_or(|(source, _)| *source != sprite.source)
                {
                    loaded = Some((sprite.source, atlas.load_texture(sprite.source).unwrap()));
                }
                let (_, texture) = loaded.as_ref().unwrap();
                texture
                    .region(sprite.clip)
                    .unwrap_or_else(|e| panic!("{}: {e}", sprite.name));
                if format == AtlasFormat::Loose {
                    let clip = (sprite.clip.width, sprite.clip.height);
                    assert_eq!(clip, (texture.width, texture.height), "{}", sprite.name);
                }
            }
            println!(
                "{}: {format:?}, {} textures, {} sprites, {} links",
                meta_path.file_name().unwrap().display(),
                atlas.sources.len(),
                atlas.sprites.len(),
                atlas.links.len(),
            );
        }
    }
}
