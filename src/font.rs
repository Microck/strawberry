//! Metrics for line-oriented XML BMFont files from a local game installation.

use std::{collections::BTreeMap, fmt};

const MAX_FONT_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FontError(pub &'static str);

impl fmt::Display for FontError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(self.0)
    }
}

impl std::error::Error for FontError {}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GlyphMetrics {
    pub rect: [u16; 4],
    pub offset: [i16; 2],
    pub advance: u16,
    pub page: u8,
}

#[derive(Debug)]
pub struct BitmapFont {
    pub size: u16,
    pub line_height: u16,
    pub page_size: [u16; 2],
    pages: Vec<String>,
    glyphs: BTreeMap<char, GlyphMetrics>,
    kernings: BTreeMap<(char, char), i16>,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Section {
    Before,
    Root,
    Pages,
    Chars,
    Kernings,
    Done,
}

type Attributes<'a> = BTreeMap<&'a str, &'a str>;

fn tag(mut raw: &str) -> Result<(&str, Attributes<'_>, bool), FontError> {
    let bad = FontError("invalid font XML tag");
    raw = raw
        .strip_prefix('<')
        .and_then(|s| s.strip_suffix('>'))
        .ok_or(bad)?;
    let closed = raw.ends_with('/');
    if closed {
        raw = raw[..raw.len() - 1].trim_end();
    }
    let split = raw.find(char::is_whitespace).unwrap_or(raw.len());
    let name = &raw[..split];
    let mut rest = raw[split..].trim_start();
    let mut attrs = BTreeMap::new();
    while !rest.is_empty() {
        let (key, value) = rest.split_once('=').ok_or(bad)?;
        let key = key.trim_end();
        if key.is_empty() || !key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') {
            return Err(bad);
        }
        let (value, tail) = value
            .trim_start()
            .strip_prefix('"')
            .and_then(|s| s.split_once('"'))
            .ok_or(bad)?;
        if attrs.insert(key, value).is_some()
            || (!tail.is_empty() && !tail.starts_with(char::is_whitespace))
        {
            return Err(bad);
        }
        rest = tail.trim_start();
    }
    Ok((name, attrs, closed))
}

fn number<T: std::str::FromStr>(attrs: &Attributes<'_>, name: &str) -> Result<T, FontError> {
    attrs
        .get(name)
        .and_then(|s| s.parse().ok())
        .ok_or(FontError("invalid font metric"))
}

fn codepoint(attrs: &Attributes<'_>, name: &str) -> Result<char, FontError> {
    char::from_u32(number(attrs, name)?).ok_or(FontError("invalid font code point"))
}

impl BitmapFont {
    /// Read generated, line-oriented BMFont XML. No page image is opened.
    pub fn from_xml(data: &[u8]) -> Result<Self, FontError> {
        if data.len() > MAX_FONT_BYTES {
            return Err(FontError("font metric file is too large"));
        }
        let raw = std::str::from_utf8(data).map_err(|_| FontError("invalid font UTF-8"))?;
        let mut section = Section::Before;
        let mut size = None;
        let mut common = None;
        let mut chars_seen = false;
        let mut kernings_seen = false;
        let mut pages = BTreeMap::new();
        let mut glyphs = BTreeMap::new();
        let mut kernings = BTreeMap::new();
        for row in raw
            .trim_start_matches('\u{feff}')
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if section == Section::Before && row.starts_with("<?xml ") && row.ends_with("?>") {
                continue;
            }
            let (name, attrs, closed) = tag(row)?;
            match (section, name, closed) {
                (Section::Before, "font", false) if attrs.is_empty() => section = Section::Root,
                (Section::Root, "/font", false) if attrs.is_empty() => section = Section::Done,
                (Section::Root, "info", true) if size.is_none() => {
                    let v: u16 = number(&attrs, "size")?;
                    if v == 0 {
                        return Err(FontError("invalid font size"));
                    }
                    size = Some(v);
                }
                (Section::Root, "common", true) if common.is_none() => {
                    let line_height: u16 = number(&attrs, "lineHeight")?;
                    let width: u16 = number(&attrs, "scaleW")?;
                    let height: u16 = number(&attrs, "scaleH")?;
                    let count: u16 = number(&attrs, "pages")?;
                    if line_height == 0 || width == 0 || height == 0 || !(1..=256).contains(&count)
                    {
                        return Err(FontError("invalid font page or line dimensions"));
                    }
                    common = Some((line_height, [width, height], count));
                }
                (Section::Root, "pages", false) if attrs.is_empty() && pages.is_empty() => {
                    section = Section::Pages
                }
                (Section::Pages, "/pages", false) if attrs.is_empty() => section = Section::Root,
                (Section::Pages, "page", true) => {
                    let id: u8 = number(&attrs, "id")?;
                    let file = attrs
                        .get("file")
                        .copied()
                        .ok_or(FontError("missing font page name"))?;
                    if file.len() > 128
                        || !file.ends_with(".png")
                        || file.starts_with('.')
                        || !file
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
                    {
                        return Err(FontError("invalid font page name"));
                    }
                    if pages.insert(id, file.to_owned()).is_some() {
                        return Err(FontError("duplicate font page"));
                    }
                }
                (Section::Root, "chars", false) if !chars_seen => {
                    // Counts in some installed fonts predate an added glyph.
                    // Validate the records themselves, not the advisory count.
                    let _: usize = number(&attrs, "count")?;
                    chars_seen = true;
                    section = Section::Chars;
                }
                (Section::Chars, "/chars", false) if attrs.is_empty() => section = Section::Root,
                (Section::Chars, "char", true) => {
                    let id = codepoint(&attrs, "id")?;
                    let glyph = GlyphMetrics {
                        rect: [
                            number(&attrs, "x")?,
                            number(&attrs, "y")?,
                            number(&attrs, "width")?,
                            number(&attrs, "height")?,
                        ],
                        offset: [number(&attrs, "xoffset")?, number(&attrs, "yoffset")?],
                        advance: number(&attrs, "xadvance")?,
                        page: number(&attrs, "page")?,
                    };
                    if glyphs.insert(id, glyph).is_some() {
                        return Err(FontError("duplicate font glyph"));
                    }
                }
                (Section::Root, "kernings", false) if !kernings_seen => {
                    let _: usize = number(&attrs, "count")?;
                    kernings_seen = true;
                    section = Section::Kernings;
                }
                (Section::Kernings, "/kernings", false) if attrs.is_empty() => {
                    section = Section::Root
                }
                (Section::Kernings, "kerning", true) => {
                    let pair = (codepoint(&attrs, "first")?, codepoint(&attrs, "second")?);
                    if kernings.insert(pair, number(&attrs, "amount")?).is_some() {
                        return Err(FontError("duplicate font kerning"));
                    }
                }
                _ => return Err(FontError("unsupported font XML layout")),
            }
        }
        let (line_height, page_size, count) = common.ok_or(FontError("missing font metrics"))?;
        if section != Section::Done
            || pages.len() != usize::from(count)
            || pages.keys().copied().map(u16::from).ne(0..count)
            || glyphs.is_empty()
        {
            return Err(FontError("inconsistent font metric counts"));
        }
        if glyphs.values().any(|g| {
            let [x, y, w, h] = g.rect;
            u16::from(g.page) >= count
                || u32::from(x) + u32::from(w) > u32::from(page_size[0])
                || u32::from(y) + u32::from(h) > u32::from(page_size[1])
        }) || kernings
            .keys()
            .any(|(a, b)| !glyphs.contains_key(a) || !glyphs.contains_key(b))
        {
            return Err(FontError(
                "font metric points outside its page or glyph set",
            ));
        }
        Ok(Self {
            size: size.ok_or(FontError("missing font size"))?,
            line_height,
            page_size,
            pages: pages.into_values().collect(),
            glyphs,
            kernings,
        })
    }

    pub fn pages(&self) -> impl ExactSizeIterator<Item = &str> {
        self.pages.iter().map(String::as_str)
    }

    pub fn glyph(&self, ch: char) -> Option<GlyphMetrics> {
        self.glyphs.get(&ch).copied()
    }

    pub fn kerning(&self, a: char, b: char) -> i16 {
        self.kernings.get(&(a, b)).copied().unwrap_or(0)
    }

    /// Longest line advance and total line height in unscaled font pixels.
    /// Missing glyphs don't advance; this does not wrap or shape the text.
    pub fn measure(&self, text: &str) -> [u32; 2] {
        if text.is_empty() {
            return [0, 0];
        }
        let mut chars = text.chars().peekable();
        let mut line = 0i64;
        let mut width = 0i64;
        let mut height = u32::from(self.line_height);
        while let Some(ch) = chars.next() {
            if ch == '\n' {
                width = width.max(line);
                line = 0;
                height = height.saturating_add(u32::from(self.line_height));
            } else if let Some(glyph) = self.glyph(ch) {
                let kern = chars.peek().map_or(0, |&next| self.kerning(ch, next));
                line = line.saturating_add(i64::from(glyph.advance) + i64::from(kern));
            }
        }
        [u32::try_from(width.max(line)).unwrap_or(u32::MAX), height]
    }
}
