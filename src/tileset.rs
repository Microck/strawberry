//! Reader for the bounded tile-rule subset of the reference XML files.

use std::{collections::BTreeMap, fmt};

pub const MAX_TILESET_BYTES: usize = 256 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TilesetError(pub &'static str);

impl fmt::Display for TilesetError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(self.0)
    }
}

impl std::error::Error for TilesetError {}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mask {
    Neighbors([Option<bool>; 9]),
    Center,
    Padding,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Rule<'a> {
    pub mask: Mask,
    pub tiles: Vec<[u8; 2]>,
    pub overlays: Vec<&'a str>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Tileset<'a> {
    pub path: &'a str,
    pub copy: Option<u8>,
    pub ignores: &'a str,
    pub rules: Vec<Rule<'a>>,
}

#[derive(Debug, Eq, PartialEq)]
pub struct Tilesets<'a> {
    pub sets: BTreeMap<u8, Tileset<'a>>,
}

struct Tag<'a> {
    name: &'a str,
    attrs: BTreeMap<&'a str, &'a str>,
    closing: bool,
    leaf: bool,
}

struct Reader<'a>(&'a str);

impl<'a> Reader<'a> {
    fn next_tag(&mut self) -> Result<Option<Tag<'a>>, TilesetError> {
        loop {
            self.0 = self.0.trim_start_matches(|c: char| c.is_ascii_whitespace());
            if let Some(comment) = self.0.strip_prefix("<!--") {
                self.0 = comment
                    .split_once("-->")
                    .ok_or(TilesetError("unterminated XML comment"))?
                    .1;
            } else {
                break;
            }
        }
        if self.0.is_empty() {
            return Ok(None);
        }
        let (raw, rest) = self
            .0
            .strip_prefix('<')
            .and_then(|s| s.split_once('>'))
            .ok_or(TilesetError("expected XML tag"))?;
        self.0 = rest;
        let (closing, raw) = raw.strip_prefix('/').map_or((false, raw), |s| (true, s));
        let raw = raw.trim_end_matches(|c: char| c.is_ascii_whitespace());
        let (leaf, raw) = raw.strip_suffix('/').map_or((false, raw), |s| (true, s));
        let end = raw
            .find(|c: char| c.is_ascii_whitespace())
            .unwrap_or(raw.len());
        let mut attrs = &raw[end..];
        let name = &raw[..end];
        if !label(name) || (closing && (leaf || !attrs.trim().is_empty())) {
            return Err(TilesetError("invalid XML tag"));
        }
        let mut fields = BTreeMap::new();
        loop {
            attrs = attrs.trim_start_matches(|c: char| c.is_ascii_whitespace());
            if attrs.is_empty() {
                break;
            }
            let (key, tail) = attrs
                .split_once('=')
                .ok_or(TilesetError("expected XML attribute"))?;
            let key = key.trim_end_matches(|c: char| c.is_ascii_whitespace());
            let tail = tail.trim_start_matches(|c: char| c.is_ascii_whitespace());
            let quote = match tail.as_bytes().first().copied() {
                Some(quote @ (b'"' | b'\'')) => char::from(quote),
                _ => return Err(TilesetError("expected quoted XML value")),
            };
            let (value, tail) = tail[1..]
                .split_once(quote)
                .ok_or(TilesetError("unterminated XML value"))?;
            if !label(key)
                || value.bytes().any(|b| matches!(b, b'<' | b'&'))
                || (!tail.is_empty() && !tail.as_bytes()[0].is_ascii_whitespace())
                || fields.insert(key, value).is_some()
            {
                return Err(TilesetError("invalid or duplicate XML attribute"));
            }
            attrs = tail;
        }
        Ok(Some(Tag {
            name,
            attrs: fields,
            closing,
            leaf,
        }))
    }
}

fn label(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn id(s: &str) -> Result<u8, TilesetError> {
    match s.as_bytes() {
        [b] if b.is_ascii_alphanumeric() && *b != b'0' => Ok(*b),
        _ => Err(TilesetError("invalid tile identifier")),
    }
}

fn mask(s: &str) -> Result<Mask, TilesetError> {
    match s {
        "center" => Ok(Mask::Center),
        "padding" => Ok(Mask::Padding),
        _ => {
            let b = s.as_bytes();
            if b.len() != 11 || b[3] != b'-' || b[7] != b'-' {
                return Err(TilesetError("invalid tile mask shape"));
            }
            let mut cells = [None; 9];
            for (dst, src) in cells
                .iter_mut()
                .zip(b[..3].iter().chain(&b[4..7]).chain(&b[8..]))
            {
                *dst = match src {
                    b'x' | b'X' => None,
                    b'0' => Some(false),
                    b'1' => Some(true),
                    _ => return Err(TilesetError("invalid tile mask cell")),
                };
            }
            Ok(Mask::Neighbors(cells))
        }
    }
}

fn rule(tag: Tag<'_>) -> Result<Rule<'_>, TilesetError> {
    let bad = TilesetError("invalid tile rule");
    let fields = tag.attrs;
    if fields
        .keys()
        .any(|k| !matches!(*k, "mask" | "tiles" | "sprites"))
    {
        return Err(bad);
    }
    let mask = mask(fields.get("mask").ok_or(bad)?)?;
    let tiles = fields
        .get("tiles")
        .ok_or(bad)?
        .split(';')
        .map(|s| {
            let (x, y) = s.split_once(',').ok_or(bad)?;
            if ![x, y]
                .iter()
                .all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            {
                return Err(bad);
            }
            Ok([x.parse().map_err(|_| bad)?, y.parse().map_err(|_| bad)?])
        })
        .collect::<Result<_, _>>()?;
    let overlays = fields
        .get("sprites")
        .map(|s| {
            s.split(',')
                .map(|name| label(name).then_some(name).ok_or(bad))
                .collect()
        })
        .transpose()?
        .unwrap_or_default();
    Ok(Rule {
        mask,
        tiles,
        overlays,
    })
}

impl<'a> Tilesets<'a> {
    /// Decode the fixed UTF-8 data grammar, not general XML. It does not expand entities,
    /// process external references, or load any file mentioned in a document.
    pub fn decode(data: &'a [u8]) -> Result<Self, TilesetError> {
        if data.len() > MAX_TILESET_BYTES {
            return Err(TilesetError("tileset document too large"));
        }
        let doc = std::str::from_utf8(data).map_err(|_| TilesetError("invalid tileset UTF-8"))?;
        let mut read = Reader(doc.strip_prefix('\u{feff}').unwrap_or(doc));
        let root = read
            .next_tag()?
            .ok_or(TilesetError("missing tileset root"))?;
        if root.name != "Data" || root.closing || root.leaf || !root.attrs.is_empty() {
            return Err(TilesetError("invalid tileset root"));
        }
        let mut sets = BTreeMap::new();
        loop {
            let tag = read
                .next_tag()?
                .ok_or(TilesetError("unclosed tileset root"))?;
            if tag.name == "Data" && tag.closing {
                break;
            }
            let bad = TilesetError("invalid tileset entry");
            if tag.name != "Tileset"
                || tag.closing
                || tag
                    .attrs
                    .keys()
                    .any(|k| !matches!(*k, "id" | "path" | "copy" | "ignores"))
            {
                return Err(bad);
            }
            let key = id(tag.attrs.get("id").ok_or(bad)?)?;
            let path = *tag.attrs.get("path").ok_or(bad)?;
            let copy = tag.attrs.get("copy").map(|s| id(s)).transpose()?;
            let ignores = tag.attrs.get("ignores").copied().unwrap_or("");
            if !path.split('/').all(label)
                || (!ignores.is_empty()
                    && !ignores
                        .split(',')
                        .all(|part| part == "*" || id(part).is_ok()))
            {
                return Err(bad);
            }
            let mut rules = Vec::new();
            if !tag.leaf {
                loop {
                    let child = read.next_tag()?.ok_or(bad)?;
                    match (child.name, child.closing, child.leaf) {
                        ("Tileset", true, false) => break,
                        ("set", false, true) => rules.push(rule(child)?),
                        _ => return Err(bad),
                    }
                }
            }
            if (rules.is_empty() && copy.is_none())
                || copy.is_some_and(|source| !sets.contains_key(&source))
                || sets
                    .insert(
                        key,
                        Tileset {
                            path,
                            copy,
                            ignores,
                            rules,
                        },
                    )
                    .is_some()
            {
                return Err(bad);
            }
        }
        if read.next_tag()?.is_some() || sets.is_empty() {
            return Err(TilesetError("trailing or empty tileset data"));
        }
        Ok(Self { sets })
    }

    /// The material's rows followed by the direct source's authored rows, if any.
    /// This preserves weighted duplicate variants and does not recurse into the
    /// source's copy field. Mask priority and runtime tile selection are separate.
    pub fn rules(&self, id: u8) -> Option<impl Iterator<Item = &Rule<'a>> + Clone> {
        let set = self.sets.get(&id)?;
        let copied = set.copy.and_then(|id| self.sets.get(&id));
        Some(
            set.rules
                .iter()
                .chain(copied.into_iter().flat_map(|source| &source.rules)),
        )
    }
    /// Pick one static preview tile from a room-local neighborhood. This uses
    /// stable coordinate-based variation, not the native chapter RNG stream.
    pub fn preview_tile(
        &self,
        id: u8,
        x: i32,
        y: i32,
        mut occupied: impl FnMut(i32, i32) -> Option<u8>,
    ) -> Option<[u8; 2]> {
        let set = self.sets.get(&id)?;
        let same_fill = |other: u8| {
            other == id
                || !set
                    .ignores
                    .split(',')
                    .any(|token| token == "*" || token.as_bytes() == [other])
        };
        let mut sample = |dx: i32, dy: i32| {
            occupied(x.saturating_add(dx), y.saturating_add(dy)).is_some_and(same_fill)
        };
        let adjacent: [bool; 9] =
            std::array::from_fn(|i| sample(i as i32 % 3 - 1, i as i32 / 3 - 1));
        let rules = self.rules(id)?;
        let seed = (x as u32).wrapping_mul(0x9e37_79b9)
            ^ (y as u32).wrapping_mul(0x85eb_ca6b)
            ^ u32::from(id).wrapping_mul(0xc2b2_ae35);
        let seed = (seed ^ (seed >> 16)) as usize;
        if adjacent.into_iter().all(|filled| filled) {
            let category = if [(-2, 0), (2, 0), (0, -2), (0, 2)]
                .into_iter()
                .all(|(dx, dy)| sample(dx, dy))
            {
                Mask::Center
            } else {
                Mask::Padding
            };
            let mut variants = rules
                .filter(|rule| rule.mask == category)
                .flat_map(|rule| &rule.tiles);
            let count = variants.clone().count();
            return if count == 0 {
                None
            } else {
                variants.nth(seed % count).copied()
            };
        }
        let best = rules
            .filter_map(|rule| {
                let Mask::Neighbors(mask) = rule.mask else {
                    return None;
                };
                mask.into_iter()
                    .zip(adjacent)
                    .all(|(want, actual)| want.is_none_or(|value| value == actual))
                    .then_some((mask.iter().filter(|v| v.is_none()).count(), rule))
            })
            .min_by_key(|(wildcards, _)| *wildcards)?
            .1;
        best.tiles.get(seed % best.tiles.len()).copied()
    }
}
