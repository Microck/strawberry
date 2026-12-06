//! Bounded readers for the reference game's version-five atlas metadata and RLE pages.

use std::{collections::BTreeMap, fmt};

const MAX_META_BYTES: usize = 4 * 1024 * 1024;
const MAX_PAGE_PIXELS: usize = 4096 * 4096;
const MAX_NAME_BYTES: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AtlasError {
    pub offset: usize,
    pub message: &'static str,
}

impl fmt::Display for AtlasError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} at byte {}", self.message, self.offset)
    }
}

impl std::error::Error for AtlasError {}

struct Reader<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> Reader<'a> {
    fn error(&self, message: &'static str) -> AtlasError {
        AtlasError {
            offset: self.offset,
            message,
        }
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], AtlasError> {
        let start = self.offset;
        let end = start
            .checked_add(n)
            .ok_or_else(|| self.error("offset overflow"))?;
        let data = self
            .bytes
            .get(start..end)
            .ok_or_else(|| self.error("truncated atlas"))?;
        self.offset = end;
        Ok(data)
    }

    fn byte(&mut self) -> Result<u8, AtlasError> {
        Ok(self.take(1)?[0])
    }

    fn short(&mut self) -> Result<i16, AtlasError> {
        Ok(i16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }

    fn word(&mut self) -> Result<u32, AtlasError> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }

    fn count(&mut self) -> Result<usize, AtlasError> {
        usize::try_from(self.short()?).map_err(|_| self.error("negative record count"))
    }

    fn string(&mut self) -> Result<&'a str, AtlasError> {
        let mut length = 0;
        for shift in (0..21).step_by(7) {
            let b = self.byte()?;
            length |= usize::from(b & 0x7f) << shift;
            if b & 0x80 == 0 {
                if length > MAX_NAME_BYTES {
                    return Err(self.error("atlas string too long"));
                }
                return std::str::from_utf8(self.take(length)?)
                    .map_err(|_| self.error("invalid atlas UTF-8"));
            }
        }
        Err(self.error("invalid atlas string length"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpriteRect {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sprite {
    pub page: usize,
    pub rect: SpriteRect,
    pub draw_offset: [i32; 2],
    pub untrimmed_size: [u16; 2],
}

#[derive(Debug, PartialEq, Eq)]
pub struct Atlas {
    pub page_stems: Vec<String>,
    pub sprites: BTreeMap<String, Sprite>,
    pub links: BTreeMap<String, String>,
}

impl Atlas {
    pub fn decode(bytes: &[u8]) -> Result<Self, AtlasError> {
        let mut r = Reader { bytes, offset: 0 };
        if bytes.len() > MAX_META_BYTES {
            return Err(r.error("atlas metadata too large"));
        }
        if r.word()? != 5 {
            return Err(r.error("unsupported atlas metadata version"));
        }
        let _source_label = r.string()?;
        let _source_tag = r.word()?;
        let mut atlas = Self {
            page_stems: Vec::new(),
            sprites: BTreeMap::new(),
            links: BTreeMap::new(),
        };
        for page in 0..r.count()? {
            let name = r.string()?;
            // A page is a filename stem, never a path from the archive.
            if name.is_empty()
                || !name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
            {
                return Err(r.error("invalid atlas page stem"));
            }
            atlas.page_stems.push(name.to_owned());
            for _ in 0..r.count()? {
                let key = r.string()?.replace('\\', "/");
                let x = r.short()?;
                let y = r.short()?;
                let w = r.short()?;
                let h = r.short()?;
                let dx = i32::from(r.short()?);
                let dy = i32::from(r.short()?);
                let uw = r.short()?;
                let uh = r.short()?;
                if key.is_empty() || x < 0 || y < 0 || w <= 0 || h <= 0 || uw <= 0 || uh <= 0 {
                    return Err(r.error("invalid sprite geometry"));
                }
                let sprite = Sprite {
                    page,
                    rect: SpriteRect {
                        x: x as u16,
                        y: y as u16,
                        width: w as u16,
                        height: h as u16,
                    },
                    draw_offset: [-dx, -dy],
                    untrimmed_size: [uw as u16, uh as u16],
                };
                if atlas.sprites.insert(key, sprite).is_some() {
                    return Err(r.error("duplicate sprite key"));
                }
            }
        }
        if r.offset < bytes.len() {
            if r.string()? != "LINKS" {
                return Err(r.error("unknown atlas extension"));
            }
            for _ in 0..r.count()? {
                let alias = r.string()?.to_owned();
                let target = r.string()?.to_owned();
                if alias.is_empty()
                    || target.is_empty()
                    || atlas.links.insert(alias, target).is_some()
                {
                    return Err(r.error("invalid atlas link"));
                }
            }
        }
        if r.offset != bytes.len() {
            return Err(r.error("trailing atlas metadata"));
        }
        Ok(atlas)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Texture {
    pub width: u32,
    pub height: u32,
    /// Row-major RGBA bytes as stored by the game renderer after decoding.
    pub pixels: Vec<[u8; 4]>,
}

impl Texture {
    pub fn decode(bytes: &[u8]) -> Result<Self, AtlasError> {
        let mut r = Reader { bytes, offset: 0 };
        let width = r.word()?;
        let height = r.word()?;
        let total = (width as usize)
            .checked_mul(height as usize)
            .filter(|&n| n != 0 && n <= MAX_PAGE_PIXELS)
            .ok_or_else(|| r.error("invalid texture dimensions"))?;
        let alpha = match r.byte()? {
            0 => false,
            1 => true,
            _ => return Err(r.error("invalid texture alpha flag")),
        };
        // At least two bytes are needed per run, and one run covers at most 255 pixels.
        if (bytes.len() - r.offset) / 2 < total.div_ceil(255) {
            return Err(r.error("truncated texture run data"));
        }
        let mut pixels = Vec::new();
        pixels
            .try_reserve_exact(total)
            .map_err(|_| r.error("could not reserve texture"))?;
        while pixels.len() < total {
            let count = usize::from(r.byte()?);
            if count == 0 || count > total - pixels.len() {
                return Err(r.error("invalid texture run length"));
            }
            let a = if alpha { r.byte()? } else { 255 };
            let rgba = if a == 0 {
                [0, 0, 0, 0]
            } else {
                let bgr = r.take(3)?;
                [bgr[2], bgr[1], bgr[0], a]
            };
            pixels.resize(pixels.len() + count, rgba);
        }
        if r.offset != bytes.len() {
            return Err(r.error("trailing texture data"));
        }
        Ok(Self {
            width,
            height,
            pixels,
        })
    }

    /// Borrow each row of a bounded sprite crop without copying the page.
    pub fn region(&self, rect: SpriteRect) -> Option<impl ExactSizeIterator<Item = &[[u8; 4]]>> {
        let (x, y, w, h) = (
            usize::from(rect.x),
            usize::from(rect.y),
            usize::from(rect.width),
            usize::from(rect.height),
        );
        let stride = self.width as usize;
        if x + w > stride
            || y + h > self.height as usize
            || w == 0
            || h == 0
            || stride.checked_mul(self.height as usize)? != self.pixels.len()
        {
            return None;
        }
        Some((y..y + h).map(move |row| &self.pixels[row * stride + x..row * stride + x + w]))
    }
}
