//! Dialog: language files, localized lookup, inline commands and text reveal.
//!
//! The pipeline has three steps, each usable alone:
//!
//! 1. [`Language`] reads `Content/Dialog/*.txt` (or the binary `.export` the
//!    game ships beside each one) into keyed text with `{+KEY}` inserts expanded.
//! 2. [`Text::parse`] turns one entry into laid-out [`Node`]s, given font metrics.
//! 3. [`Textbox`] plays those nodes over time, one [`Textbox::update`] per frame.
//!    [`MiniTextbox`] does the same for remarks that play by themselves.
//!
//! [`format_time`], [`format_file_time`] and [`format_deaths`] write the numbers
//! that menus show beside this text.
//!
//! Behaviour follows Celeste 1.4, including quirks that affect timing or layout.
//! Those are marked "Quirk" so nobody tidies them away.

use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

/// What the game shows for a key that the language lacks.
pub const MISSING: &str = "XXX";

const DEFAULT_SPLIT: &str = r"(\s|\{|\})";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(String);

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

// ---------------------------------------------------------------------------
// Languages
// ---------------------------------------------------------------------------

/// Every language found in a `Content/Dialog` directory, in menu order.
#[derive(Debug, Clone)]
pub struct Languages {
    ordered: Vec<Language>,
}

impl Languages {
    /// Loads each `*.txt` below `directory`. Like the game, it reads
    /// `NAME.txt.export` in place of `NAME.txt` when that file exists.
    pub fn load(directory: &Path) -> Result<Self> {
        let mut files = Vec::new();
        find_text_files(directory, &mut files)?;
        files.sort();

        let mut ordered: Vec<Language> = Vec::new();
        for file in files {
            let mut export = file.clone().into_os_string();
            export.push(".export");
            let export = PathBuf::from(export);
            let language = if export.exists() {
                Language::from_export(&read(&export)?).map_err(|e| in_file(&export, e))?
            } else {
                let bytes = read(&file)?;
                let text = std::str::from_utf8(&bytes).map_err(|e| in_file(&file, e))?;
                Language::from_txt(text).map_err(|e| in_file(&file, e))?
            };
            // A later file replaces an earlier one with the same id.
            ordered.retain(|other| other.id != language.id);
            ordered.push(language);
        }
        if ordered.is_empty() {
            return Err(Error::new(format!(
                "no language files in {}",
                directory.display()
            )));
        }
        ordered.sort_by(|a, b| a.order.cmp(&b.order).then_with(|| a.id.cmp(&b.id)));
        Ok(Self { ordered })
    }

    pub fn ordered(&self) -> &[Language] {
        &self.ordered
    }

    pub fn get(&self, id: &str) -> Option<&Language> {
        self.ordered.iter().find(|language| language.id == id)
    }

    /// The language to use for a saved setting: that id, else English, else the first.
    pub fn select(&self, id: &str) -> &Language {
        self.get(id)
            .or_else(|| self.get("english"))
            .unwrap_or(&self.ordered[0])
    }
}

fn find_text_files(directory: &Path, found: &mut Vec<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(directory).map_err(|e| in_file(directory, e))? {
        let path = entry.map_err(|e| in_file(directory, e))?.path();
        if path.is_dir() {
            find_text_files(&path, found)?;
        } else if path.extension().is_some_and(|extension| extension == "txt") {
            found.push(path);
        }
    }
    Ok(())
}

fn read(path: &Path) -> Result<Vec<u8>> {
    fs::read(path).map_err(|e| in_file(path, e))
}

fn in_file(path: &Path, error: impl fmt::Display) -> Error {
    Error::new(format!("{}: {error}", path.display()))
}

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub key: String,
    /// Text with inserts expanded and commands intact, for [`Text::parse`].
    pub text: String,
    /// Text with line breaks applied and every command removed, for menus.
    pub clean: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Language {
    pub id: String,
    pub label: String,
    /// Relative to `Content/Dialog`.
    pub icon: String,
    pub order: i32,
    pub font_face: String,
    pub font_size: f32,
    /// Characters followed by a short pause.
    pub commas: String,
    /// Characters followed by a long pause.
    pub periods: String,
    /// Strings that form a word of their own; empty for spaced scripts.
    lone_words: Vec<String>,
    entries: Vec<Entry>,
    /// Upper-cased key to position in `entries`; keys ignore case.
    lookup: HashMap<String, usize>,
}

impl Language {
    fn new(id: &str, label: &str) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: String::new(),
            order: 100,
            font_face: String::new(),
            font_size: 0.0,
            commas: ",".into(),
            periods: ".!?".into(),
            lone_words: Vec::new(),
            entries: Vec::new(),
            lookup: HashMap::new(),
        }
    }

    /// Parses the source `.txt` format, whose rules head `english.txt`.
    pub fn from_txt(source: &str) -> Result<Self> {
        let mut language: Option<Self> = None;
        let mut key = String::new();
        let mut value = String::new();
        // The game drops `{break}` after a line holding only commands.
        let mut previous_has_text = false;

        let source = source.strip_prefix('\u{feff}').unwrap_or(source);
        for (number, raw) in source.lines().enumerate() {
            let at = |message: String| Error::new(format!("line {}: {message}", number + 1));
            let raw = raw.trim();
            if raw.is_empty() || raw.starts_with('#') {
                continue;
            }
            let line = expand_portraits(raw).replace("\\#", "#");

            if let Some((name, rest)) = split_variable(&line) {
                if !key.is_empty() {
                    let language = language
                        .as_mut()
                        .ok_or_else(|| at("text before LANGUAGE".into()))?;
                    language.set(&key, value.clone());
                }
                // Quirk: a second `=` ends the value.
                let setting = rest.split('=').next().unwrap_or_default().trim();
                let name_lower = name.to_ascii_lowercase();
                if name_lower == "language" {
                    let mut parts = setting.split(',');
                    let id = parts.next().unwrap_or_default();
                    language = Some(Self::new(id, parts.next().unwrap_or_default()));
                } else {
                    let language = language
                        .as_mut()
                        .ok_or_else(|| at(format!("{name} before LANGUAGE")))?;
                    match name_lower.as_str() {
                        "icon" => language.icon = setting.into(),
                        "order" => {
                            language.order = setting
                                .parse()
                                .map_err(|_| at(format!("bad ORDER {setting:?}")))?;
                        }
                        "font" => {
                            let bad = || at(format!("bad FONT {setting:?}"));
                            let mut parts = setting.split(',');
                            language.font_face = parts.next().unwrap_or_default().into();
                            language.font_size = parts
                                .next()
                                .and_then(|size| size.trim().parse().ok())
                                .ok_or_else(bad)?;
                        }
                        "split_regex" => {
                            language.lone_words =
                                parse_split_regex(setting).map_err(|e| at(e.0))?;
                        }
                        "commas" => language.commas = setting.into(),
                        "periods" => language.periods = setting.into(),
                        _ => {
                            key = name.into();
                            value = setting.into();
                        }
                    }
                }
            } else {
                if !value.is_empty()
                    && !value.ends_with("{break}")
                    && !value.ends_with("{n}")
                    && previous_has_text
                {
                    value.push_str("{break}");
                }
                value.push_str(&line);
            }
            previous_has_text = !strip_commands(&line).is_empty();
        }

        let mut language = language.ok_or_else(|| Error::new("no LANGUAGE line"))?;
        if !key.is_empty() {
            language.set(&key, value);
        }
        language.expand_inserts()?;
        for entry in &mut language.entries {
            entry.clean = strip_commands(&entry.text.replace("{n}", "\n").replace("{break}", "\n"));
        }
        Ok(language)
    }

    /// Reads the `.txt.export` form: the same data already expanded, written
    /// with .NET's `BinaryWriter`. The shipped game loads these.
    pub fn from_export(bytes: &[u8]) -> Result<Self> {
        let mut reader = Reader { bytes };
        let id = reader.string()?;
        let mut language = Self::new(&id, &reader.string()?);
        language.icon = reader.string()?;
        language.order = reader.i32()?;
        language.font_face = reader.string()?;
        language.font_size = f32::from_le_bytes(reader.array()?);
        language.lone_words = parse_split_regex(&reader.string()?)?;
        language.commas = reader.string()?;
        language.periods = reader.string()?;
        // Line and word counts, which the game always leaves at zero.
        reader.i32()?;
        reader.i32()?;
        for _ in 0..reader.i32()? {
            let key = reader.string()?;
            let position = language.set(&key, reader.string()?);
            language.entries[position].clean = reader.string()?;
        }
        if !reader.bytes.is_empty() {
            return Err(Error::new(format!(
                "{} bytes left after the last entry",
                reader.bytes.len()
            )));
        }
        Ok(language)
    }

    /// Entries in file order.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn entry(&self, key: &str) -> Option<&Entry> {
        self.lookup
            .get(&key.to_uppercase())
            .map(|&position| &self.entries[position])
    }

    pub fn has(&self, key: &str) -> bool {
        self.entry(key).is_some()
    }

    /// Text with commands, or [`MISSING`].
    pub fn get(&self, key: &str) -> &str {
        self.entry(key).map_or(MISSING, |entry| &entry.text)
    }

    /// Plain text for menus, or [`MISSING`]. Placeholders such as `{x}` are
    /// commands too, so callers that fill them in must start from [`Self::get`].
    pub fn clean(&self, key: &str) -> &str {
        self.entry(key).map_or(MISSING, |entry| &entry.clean)
    }

    /// Replaces an entry in place or appends it, and returns its position.
    fn set(&mut self, key: &str, text: String) -> usize {
        let position = *self
            .lookup
            .entry(key.to_uppercase())
            .or_insert(self.entries.len());
        if position == self.entries.len() {
            self.entries.push(Entry {
                key: key.into(),
                text,
                clean: String::new(),
            });
        } else {
            self.entries[position].text = text;
        }
        position
    }

    fn expand_inserts(&mut self) -> Result<()> {
        let mut state = vec![Expansion::Pending; self.entries.len()];
        for position in 0..self.entries.len() {
            self.expand_entry(position, &mut state)?;
        }
        Ok(())
    }

    /// Expands one entry depth first. The game loops until no insert is left,
    /// so a cycle hangs it; here a cycle is an error.
    fn expand_entry(&mut self, position: usize, state: &mut [Expansion]) -> Result<()> {
        match state[position] {
            Expansion::Done => return Ok(()),
            Expansion::Active => {
                let key = &self.entries[position].key;
                return Err(Error::new(format!("{key} inserts itself")));
            }
            Expansion::Pending => state[position] = Expansion::Active,
        }
        let source = std::mem::take(&mut self.entries[position].text);
        let mut expanded = String::with_capacity(source.len());
        let mut rest = source.as_str();
        while let Some(open) = rest.find("{+") {
            let Some(length) = rest[open..].find('}') else {
                break;
            };
            expanded.push_str(&rest[..open]);
            let name = rest[open + 2..open + length].trim_start();
            match self.lookup.get(&name.to_uppercase()).copied() {
                Some(target) => {
                    self.expand_entry(target, state)?;
                    expanded.push_str(&self.entries[target].text);
                }
                None => expanded.push_str("[XXX]"),
            }
            rest = &rest[open + length + 1..];
        }
        expanded.push_str(rest);
        self.entries[position].text = expanded;
        state[position] = Expansion::Done;
        Ok(())
    }

    /// Splits text into words, whitespace and braces.
    fn tokens<'t>(&self, text: &'t str) -> Vec<&'t str> {
        let mut tokens = Vec::new();
        let mut start = 0;
        for (at, c) in text.char_indices() {
            if at < start {
                continue; // Inside a longer lone word.
            }
            let lone = self
                .lone_words
                .iter()
                .find(|word| text[at..].starts_with(*word));
            let length = match lone {
                Some(word) => word.len(),
                None if c.is_whitespace() || c == '{' || c == '}' => c.len_utf8(),
                None => continue,
            };
            if start < at {
                tokens.push(&text[start..at]);
            }
            start = at + length;
            tokens.push(&text[at..start]);
        }
        if start < text.len() {
            tokens.push(&text[start..]);
        }
        tokens
    }
}

#[derive(Clone, Copy)]
enum Expansion {
    Pending,
    Active,
    Done,
}

/// Splits `NAME=rest`. The name must run right up to the `=`.
fn split_variable(line: &str) -> Option<(&str, &str)> {
    let (name, rest) = line.split_once('=')?;
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    (!name.is_empty() && name.chars().all(is_word)).then_some((name, rest))
}

/// Rewrites `[MADELINE left sad]` as `{portrait MADELINE left sad}`.
///
/// Equivalent to replacing `\[([^\[\\]*(?:\\.[^\]\\]*)*)\]`: up to the first
/// backslash the content is greedy, so it runs to the last `]` before the next `[`.
fn expand_portraits(line: &str) -> String {
    let mut output = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(open) = rest.find('[') {
        output.push_str(&rest[..open]);
        let body = &rest[open + 1..];
        match portrait_end(body) {
            Some(end) => {
                output.push_str("{portrait ");
                output.push_str(&body[..end]);
                output.push('}');
                rest = &body[end + 1..];
            }
            None => {
                output.push('[');
                rest = body;
            }
        }
    }
    output.push_str(rest);
    output
}

fn portrait_end(body: &str) -> Option<usize> {
    let plain = body.find(['[', '\\']).unwrap_or(body.len());
    let mut at = plain;
    while body[at..].starts_with('\\') {
        let Some(escaped) = body[at + 1..].chars().next() else {
            break;
        };
        let after = at + 1 + escaped.len_utf8();
        let Some(stop) = body[after..].find([']', '\\']) else {
            break;
        };
        at = after + stop;
        if body[at..].starts_with(']') {
            return Some(at);
        }
    }
    body[..plain].rfind(']')
}

/// Removes `{...}` commands, matching right to left as the game does: each `}`
/// pairs with the nearest `{` before it on the same line.
fn strip_commands(text: &str) -> String {
    let mut kept: Vec<&str> = Vec::new();
    let mut end = text.len(); // End of the text not yet emitted.
    let mut cursor = end; // Where to look for the next `}`.
    while let Some(close) = text[..cursor].rfind('}') {
        match text[..close].rfind(['{', '\n']) {
            Some(open) if text[open..].starts_with('{') => {
                kept.push(&text[close + 1..end]);
                end = open;
                cursor = open;
            }
            _ => cursor = close,
        }
    }
    kept.push(&text[..end]);
    kept.into_iter().rev().collect()
}

/// Reads the lone words out of a `SPLIT_REGEX`.
///
/// Quirk: the files ask for `([^\s\{\}]+?[、|。|！|」|，])`, a word up to and
/// including its punctuation. But the game's parser takes those brackets for
/// portraits, and the pattern it then runs, also stored in the exports, is
/// `({portrait ^\s\{\}}+?{portrait 、|。|！|」|，})`. Its first branch needs a
/// text start after other text, so it never matches. The others are literal: `。`
/// is a word by itself, `、` is part of a longer one, and so is `，` unless a `}`
/// follows, which then no longer ends a command.
///
/// Any other pattern is an error, which beats wrapping text wrongly in silence.
fn parse_split_regex(pattern: &str) -> Result<Vec<String>> {
    let unsupported = || Error::new(format!("unsupported SPLIT_REGEX {pattern:?}"));
    let rest = pattern
        .strip_prefix(DEFAULT_SPLIT)
        .ok_or_else(unsupported)?;
    if rest.is_empty() {
        return Ok(Vec::new());
    }
    let branches = rest
        .strip_prefix(r"|({portrait ^\s\{\}}+?{portrait ")
        .and_then(|rest| rest.strip_suffix(')'))
        .ok_or_else(unsupported)?;
    let literals: Vec<String> = branches.split('|').skip(1).map(String::from).collect();
    let is_literal =
        |word: &String| !word.is_empty() && word.chars().all(|c| !c.is_ascii() || c == '}');
    if !literals.iter().all(is_literal) {
        return Err(unsupported());
    }
    Ok(literals)
}

/// Little-endian reader for .NET `BinaryWriter` output.
struct Reader<'a> {
    bytes: &'a [u8],
}

impl<'a> Reader<'a> {
    fn take(&mut self, length: usize) -> Result<&'a [u8]> {
        let (taken, rest) = self
            .bytes
            .split_at_checked(length)
            .ok_or_else(|| Error::new("unexpected end of file"))?;
        self.bytes = rest;
        Ok(taken)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        let mut array = [0; N];
        array.copy_from_slice(self.take(N)?);
        Ok(array)
    }

    fn i32(&mut self) -> Result<i32> {
        Ok(i32::from_le_bytes(self.array()?))
    }

    /// A string prefixed by its byte length, seven bits per byte, low bits first.
    fn string(&mut self) -> Result<String> {
        let mut length = 0usize;
        for shift in (0..35).step_by(7) {
            let [byte] = self.array()?;
            length |= usize::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                let text = std::str::from_utf8(self.take(length)?);
                return text
                    .map(String::from)
                    .map_err(|e| Error::new(e.to_string()));
            }
        }
        Err(Error::new("bad string length"))
    }
}

// ---------------------------------------------------------------------------
// Laid-out text
// ---------------------------------------------------------------------------

/// Metrics of the font at the language's `font_face` and `font_size`.
pub trait Metrics {
    /// Horizontal advance, or `None` when the font lacks the character.
    fn advance(&self, character: char) -> Option<i32>;
    /// Kerning between two characters, zero when the font lists none.
    fn kerning(&self, first: char, second: char) -> i32;
}

/// Reads a save field by its `SaveData` name. The player's name is `"Name"`.
pub type SaveField<'a> = &'a dyn Fn(&str) -> Option<String>;

/// Opaque RGB.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Color {
    pub const LIGHT_GRAY: Self = Self::rgb(211, 211, 211);

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// `red`, `green`, `blue`, or hex. Anything else falls back to white.
    pub fn parse(name: &str) -> Self {
        match name {
            "red" => return Self::rgb(255, 0, 0),
            "green" => return Self::rgb(0, 128, 0),
            "blue" => return Self::rgb(0, 0, 255),
            _ => {}
        }
        Self::parse_hex(name)
    }

    /// `Calc.HexToColor(string)`, without dialog's named-color extension.
    pub fn parse_hex(name: &str) -> Self {
        let name = name.strip_prefix('#').unwrap_or(name);
        let digits: Vec<char> = name.chars().collect();
        if digits.len() < 6 {
            // Quirk: a short value is a decimal number, not hex.
            let [_, r, g, b] = name.parse::<i32>().unwrap_or(0xff_ff_ff).to_be_bytes();
            return Self::rgb(r, g, b);
        }
        // Quirk: the game stores a digit it cannot read as 255.
        let digit = |at: usize| digits[at].to_digit(16).unwrap_or(255);
        // Only green and blue have float32 locals in the IL. Red is evaluated
        // inline for the constructor, so do not round it through a local here.
        let local = |at: usize| (digit(at) * 16 + digit(at + 1)) as f32 / 255.0;
        let green = local(2);
        let blue = local(4);
        let channel = |value: f32| (value * 255.0) as u8;
        let red = (digit(0) * 16 + digit(1)) as f32 / 255.0;
        Self::rgb(channel(red), channel(green), channel(blue))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Glyph {
    /// Position among all characters; the wave effect uses it as its phase.
    pub index: usize,
    pub character: char,
    /// Horizontal offset from the start of the line.
    pub position: f32,
    pub line: usize,
    pub page: usize,
    /// Seconds to wait after showing this character.
    pub delay: f32,
    /// Width of the whole line that holds this character.
    pub line_width: f32,
    pub color: Color,
    pub scale: f32,
    /// Radians. Non-zero only inside `{%}`.
    pub rotation: f32,
    /// Non-zero only inside `{%}`.
    pub y_offset: f32,
    /// Opacity from 0 to 1. [`Textbox`] raises it as characters appear.
    pub fade: f32,
    pub shake: bool,
    pub wave: bool,
    pub impact: bool,
    pub punctuation: bool,
}

/// A speaker change. `sprite` is `None` for `[none]`-style narration.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Portrait {
    /// -1 for left, 1 for right, 0 when the text names neither.
    pub side: i32,
    /// As written, such as `MADELINE`; the sprite bank id is `portrait_` plus this.
    pub sprite: Option<String>,
    pub animation: Option<String>,
    pub upside_down: bool,
    pub flipped: bool,
    pub pop: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Anchor {
    #[default]
    Top,
    Middle,
    Bottom,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    Glyph(Glyph),
    Portrait(Portrait),
    /// Seconds.
    Wait(f32),
    /// Runs a cutscene event. A silent one leaves the textbox open.
    Trigger {
        index: usize,
        silent: bool,
        label: String,
    },
    Anchor(Anchor),
    NewLine,
    NewPage,
}

pub struct Layout<'a> {
    pub language: &'a Language,
    pub metrics: &'a dyn Metrics,
    pub max_line_width: i32,
    /// `None` never starts a page because a page is full.
    pub lines_per_page: Option<usize>,
    /// Initial [`Glyph::fade`]: 0 for text that a [`Textbox`] reveals, else 1.
    pub start_fade: f32,
    pub color: Color,
    /// `None` when no save is loaded.
    pub save: Option<SaveField<'a>>,
    /// Returns a random number below its argument. Only `{%}` text draws from it.
    pub random: &'a mut dyn FnMut(usize) -> usize,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Text {
    pub nodes: Vec<Node>,
}

impl Text {
    pub const CHARACTER_DELAY: f32 = 0.01;
    pub const PERIOD_DELAY: f32 = 0.3;
    pub const COMMA_DELAY: f32 = 0.15;
    /// The game's value, one float step below 0.0035.
    pub const IMPACT_DELAY: f32 = 0.003_499_999_9;

    /// Lays out dialog text, normally from [`Language::get`].
    pub fn parse(text: &str, layout: Layout<'_>) -> Result<Self> {
        let color = layout.color;
        let mut parser = Parser {
            layout,
            nodes: Vec::new(),
            line: 0,
            page: 0,
            glyphs: 0,
            position: 0.0,
            color,
            colors: Vec::new(),
            scale: 1.0,
            delay: Self::CHARACTER_DELAY,
            shake: false,
            wave: false,
            impact: false,
            messed_up: false,
            sides: [None, None],
        };
        parser.run(text)?;
        Ok(Self {
            nodes: parser.nodes,
        })
    }

    pub fn glyphs(&self) -> impl Iterator<Item = &Glyph> {
        self.nodes.iter().filter_map(|node| match node {
            Node::Glyph(glyph) => Some(glyph),
            _ => None,
        })
    }

    /// Index of the node after the next page break, or the node count.
    pub fn next_page_start(&self, start: usize) -> usize {
        let page_break = self
            .nodes
            .iter()
            .skip(start)
            .position(|node| *node == Node::NewPage);
        page_break.map_or(self.nodes.len(), |offset| start + offset + 1)
    }

    /// Whole pixels, as the game centres text by a truncated width.
    pub fn widest_line(&self) -> i32 {
        self.glyphs()
            .map(|glyph| glyph.line_width as i32)
            .max()
            .unwrap_or(0)
    }
}

struct Parser<'a> {
    layout: Layout<'a>,
    nodes: Vec<Node>,
    line: usize,
    page: usize,
    glyphs: usize,
    position: f32,
    color: Color,
    colors: Vec<Color>,
    scale: f32,
    delay: f32,
    shake: bool,
    wave: bool,
    impact: bool,
    messed_up: bool,
    /// Last portrait on the left and on the right, for `{left}` and `{right}`.
    sides: [Option<Portrait>; 2],
}

impl Parser<'_> {
    fn run(&mut self, text: &str) -> Result<()> {
        let tokens = self.layout.language.tokens(text);
        let mut tokens = tokens.into_iter();
        while let Some(token) = tokens.next() {
            if token == "{" {
                // The name is whatever follows, even `}` for an empty command.
                let name = tokens
                    .next()
                    .ok_or_else(|| Error::new("text ends inside a command"))?;
                let arguments: Vec<&str> = tokens
                    .by_ref()
                    .take_while(|&token| token != "}")
                    .filter(|token| !token.trim().is_empty())
                    .collect();
                self.command(name, &arguments)?;
            } else {
                self.add_word(token);
            }
        }
        self.finish_line();
        Ok(())
    }

    fn command(&mut self, name: &str, arguments: &[&str]) -> Result<()> {
        if let Some(seconds) = parse_float(name) {
            self.nodes.push(Node::Wait(seconds));
            return Ok(());
        }
        if let Some(inline) = name.strip_prefix('#') {
            // Both `{#ff0000}` and `{# ff0000}` set a color; a bare `{#}` restores.
            let color = if inline.is_empty() {
                arguments.first().copied()
            } else {
                Some(inline)
            };
            match color {
                Some(color) => {
                    self.colors.push(self.color);
                    self.color = Color::parse(color);
                }
                None => self.color = self.colors.pop().unwrap_or(self.layout.color),
            }
            return Ok(());
        }
        let first = || {
            arguments
                .first()
                .copied()
                .ok_or_else(|| Error::new(format!("{{{name}}} needs an argument")))
        };
        match name {
            "break" => {
                self.finish_line();
                self.new_page();
            }
            "n" => self.new_line(),
            ">>" => {
                let speed = arguments
                    .first()
                    .and_then(|speed| parse_float(speed))
                    .unwrap_or(1.0);
                self.delay = Text::CHARACTER_DELAY / speed;
            }
            "/>>" => self.delay = Text::CHARACTER_DELAY,
            "anchor" => {
                let anchor = match first()?.to_ascii_lowercase().as_str() {
                    "top" => Some(Anchor::Top),
                    "middle" => Some(Anchor::Middle),
                    "bottom" => Some(Anchor::Bottom),
                    _ => None,
                };
                self.nodes.extend(anchor.map(Node::Anchor));
            }
            "portrait" if arguments.first() == Some(&"none") => {
                self.nodes.push(Node::Portrait(Portrait::default()));
            }
            "portrait" => self.add_portrait(parse_portrait(arguments)),
            "left" | "right" => {
                let last = self.sides[usize::from(name == "right")].clone();
                let last = last
                    .ok_or_else(|| Error::new(format!("{{{name}}} before any portrait there")))?;
                self.add_portrait(last);
            }
            "trigger" | "silent_trigger" => {
                if let Ok(index) = first()?.parse() {
                    let label = arguments[1..].join(" ");
                    self.nodes.push(Node::Trigger {
                        index,
                        silent: name == "silent_trigger",
                        label,
                    });
                }
            }
            "*" => self.shake = true,
            "/*" => self.shake = false,
            "~" => self.wave = true,
            "/~" => self.wave = false,
            "!" => self.impact = true,
            "/!" => self.impact = false,
            "%" => self.messed_up = true,
            "/%" => self.messed_up = false,
            "big" => self.scale = 1.5,
            "/big" => self.scale = 1.0,
            "s" => {
                let spaces: i32 = arguments
                    .first()
                    .map_or(1, |count| count.parse().unwrap_or(0));
                self.position += (5 * spaces) as f32;
            }
            "savedata" => {
                let value = self.save_value(first()?)?;
                self.add_word(&value);
            }
            // The game ignores unknown commands, and shipped text contains some.
            _ => {}
        }
        Ok(())
    }

    fn save_value(&self, field: &str) -> Result<String> {
        let is_name = field.eq_ignore_ascii_case("name");
        let Some(save) = self.layout.save else {
            return Ok(if is_name {
                "Madeline".into()
            } else {
                format!("[SD:{field}]")
            });
        };
        let value = save(if is_name { "Name" } else { field })
            .ok_or_else(|| Error::new(format!("save has no field {field:?}")))?;
        let drawable = |c| c == ' ' || self.layout.metrics.advance(c).is_some();
        if is_name && !value.chars().all(drawable) {
            return Ok(self.layout.language.clean("FILE_DEFAULT").into());
        }
        Ok(value)
    }

    fn add_portrait(&mut self, portrait: Portrait) {
        self.sides[usize::from(portrait.side > 0)] = Some(portrait.clone());
        self.nodes.push(Node::Portrait(portrait));
    }

    fn new_page(&mut self) {
        self.page += 1;
        self.line = 0;
        self.position = 0.0;
        self.nodes.push(Node::NewPage);
    }

    fn new_line(&mut self) {
        self.finish_line();
        self.line += 1;
        self.position = 0.0;
        // Quirk: `>` lets a page hold one line more than its limit.
        if self
            .layout
            .lines_per_page
            .is_some_and(|limit| self.line > limit)
        {
            self.new_page();
        } else {
            self.nodes.push(Node::NewLine);
        }
    }

    /// Writes the finished width into every glyph on the current line.
    fn finish_line(&mut self) {
        let is_break = |node: &Node| matches!(node, Node::NewLine | Node::NewPage);
        let start = self.nodes.iter().rposition(is_break).map_or(0, |at| at + 1);
        let metrics = self.layout.metrics;
        let mut width = None;
        for node in self.nodes[start..].iter_mut().rev() {
            if let Node::Glyph(glyph) = node {
                let advance = metrics.advance(glyph.character).unwrap_or(0) as f32;
                glyph.line_width = *width.get_or_insert(glyph.position + advance * glyph.scale);
            }
        }
    }

    /// Unscaled width of a word. Words never contain a newline.
    fn measure(&self, word: &str) -> f32 {
        let metrics = self.layout.metrics;
        let mut width = 0;
        let mut characters = word.chars().peekable();
        while let Some(character) = characters.next() {
            if let Some(advance) = metrics.advance(character) {
                width += advance;
                width += characters
                    .peek()
                    .map_or(0, |&next| metrics.kerning(character, next));
            }
        }
        width as f32
    }

    fn add_word(&mut self, word: &str) {
        if self.position + self.measure(word) * self.scale > self.layout.max_line_width as f32 {
            self.new_line();
        }
        let language = self.layout.language;
        let mut previous = None;
        let mut characters = word.chars().peekable();
        while let Some(character) = characters.next() {
            let escaped = previous.replace(character) == Some('\\');
            let is_last = characters.peek().is_none();
            if (self.position == 0.0 && character == ' ') || character == '\\' {
                continue;
            }
            let Some(advance) = self.layout.metrics.advance(character) else {
                continue;
            };

            let is_comma = language.commas.contains(character);
            let is_period = language.periods.contains(character);
            let pause = match () {
                // Only a word's last character pauses, so "..." pauses once.
                _ if !is_last || escaped => 0.0,
                _ if is_comma => Text::COMMA_DELAY,
                _ if is_period => Text::PERIOD_DELAY,
                _ => 0.0,
            };
            let (rotation, y_offset) = if self.messed_up {
                self.mess_up()
            } else {
                (0.0, 0.0)
            };
            self.nodes.push(Node::Glyph(Glyph {
                index: self.glyphs,
                character,
                position: self.position,
                line: self.line,
                page: self.page,
                delay: if self.impact {
                    Text::IMPACT_DELAY
                } else {
                    self.delay + pause
                },
                line_width: 0.0,
                color: self.color,
                scale: self.scale,
                rotation,
                y_offset,
                fade: self.layout.start_fade,
                shake: self.shake,
                wave: self.wave,
                impact: self.impact,
                punctuation: is_comma || is_period,
            }));
            self.glyphs += 1;
            self.position += advance as f32 * self.scale;
            if !is_last {
                // Quirk: the game looks up kerning of the character with itself
                // here, not with the next one, although `measure` is correct.
                self.position +=
                    self.layout.metrics.kerning(character, character) as f32 * self.scale;
            }
        }
    }

    /// Random tilt and lift, drawn in the game's order.
    fn mess_up(&mut self) -> (f32, f32) {
        let sign = [-1.0, 1.0][(self.layout.random)(2)];
        let angle = [10f32, 20.0][(self.layout.random)(2)].to_radians();
        let y_offset = [-3.0, -6.0, 3.0, 6.0][(self.layout.random)(4)];
        (sign * angle, y_offset)
    }
}

/// Parses a decimal number, without the names Rust accepts such as `inf`.
fn parse_float(text: &str) -> Option<f32> {
    let numeric = text
        .bytes()
        .all(|b| matches!(b, b'0'..=b'9' | b'.' | b'+' | b'-' | b'e' | b'E'));
    if numeric { text.parse().ok() } else { None }
}

fn parse_portrait(arguments: &[&str]) -> Portrait {
    let mut portrait = Portrait::default();
    for &argument in arguments {
        match argument {
            "upsidedown" => portrait.upside_down = true,
            "flip" => portrait.flipped = true,
            "left" => portrait.side = -1,
            "right" => portrait.side = 1,
            "pop" => portrait.pop = true,
            _ if portrait.sprite.is_none() => portrait.sprite = Some(argument.into()),
            _ => portrait.animation = Some(argument.into()),
        }
    }
    portrait
}

// ---------------------------------------------------------------------------
// Timed reveal
// ---------------------------------------------------------------------------

/// What a [`Textbox`] needs from the scene around it.
pub trait Host {
    /// True on the frame that confirm or cancel goes down.
    fn continue_pressed(&self) -> bool;

    /// How many events the cutscene supplied. Triggers past the end do nothing.
    fn trigger_count(&self) -> usize {
        0
    }

    /// Runs one frame of an event and returns true once it has finished. The
    /// textbox calls this every frame until then.
    fn step_trigger(&mut self, _index: usize) -> bool {
        true
    }

    /// Whether the sprite bank holds this portrait. Without one the text plays
    /// in a plain box.
    fn has_portrait(&self, _portrait: &Portrait) -> bool {
        true
    }

    /// A portrait takes the box. When `restart` is set its sprite or animation
    /// changed: play the begin animation, if any, and return whether one started.
    fn show_portrait(&mut self, _portrait: &Portrait, _restart: bool) -> bool {
        false
    }

    /// Whether the begin animation from [`Host::show_portrait`] still plays.
    fn begin_animation_playing(&self) -> bool {
        false
    }

    /// Advances the portrait's animation. [`Textbox`] calls this in each update
    /// that ends with the box fully open, [`MiniTextbox`] in every update. A host
    /// may advance it between updates instead, but not with
    /// [`Textbox::skip_to_page`], which waits for begin animations to end.
    fn animate_portrait(&mut self, _delta: f32) {}

    /// The box starts to open or close, for its sound. `portrait` is the speaker.
    fn box_moving(&mut self, _opening: bool, _portrait: Option<&Portrait>) {}
}

/// Plays a [`Text`] page by page.
///
/// It mirrors the game's coroutines frame for frame: a wait uses up whole
/// frames, and entering or leaving a nested step costs one frame each.
#[derive(Debug, Clone)]
pub struct Textbox {
    text: Text,
    start: usize,
    index: usize,
    page: usize,
    anchor: Anchor,
    portrait: Option<Portrait>,
    ease: f32,
    gradient: f32,
    opened: bool,
    waiting_for_input: bool,
    talking: bool,
    /// Speakers other than the current one whose voice was never stopped.
    running_voices: Vec<String>,
    /// Set when the scene places the box itself, which makes `{anchor}` inert.
    pub fixed_position: bool,

    // Coroutine state.
    /// The node that `step` works on. `set_start` can move `index` meanwhile.
    current: usize,
    step: Step,
    nested: Option<Nested>,
    wait: f32,
    after_page_break: bool,
    /// Delays too short to spend a frame on, carried to the next character.
    delay_buildup: f32,

    // Skip state.
    can_skip: bool,
    easing: bool,
    in_trigger: bool,
    input_disabled: bool,
    /// Turns every page at once, for [`Textbox::skip_to_page`].
    auto_continue: bool,
}

/// Where the main routine resumes.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Step {
    Node,
    SetAnchor(Anchor),
    SwapPortrait,
    BeginPortrait,
    PortraitShown,
    PageInput,
    RunTrigger(usize),
    TriggerDone,
    ShowGlyph,
    GlyphAfterPause,
    FinalInput,
    Closed,
}

/// A step the main routine waits for.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Nested {
    Open { started: bool },
    Close { started: bool, last: bool },
    Trigger(usize),
}

/// How a routine gives up the frame.
enum Yield {
    Frame,
    Seconds(f32),
    Run(Nested),
}

/// What a step leads to.
enum Flow {
    /// The node is done and asks for this delay.
    Done(f32),
    /// Run the new `step` in the same frame.
    Continue,
    Yield(Yield),
}

const OPEN: Flow = Flow::Yield(Yield::Run(Nested::Open { started: false }));
const CLOSE: Flow = Flow::Yield(Yield::Run(Nested::Close {
    started: false,
    last: false,
}));

impl Textbox {
    /// Seconds the box takes to open or close.
    pub const EASE_TIME: f32 = 0.4;
    /// Opacity a revealed character gains per second.
    pub const FADE_RATE: f32 = 8.0;

    /// Page size for a font: lines per page and maximum line width.
    pub fn page_size(line_height: i32) -> (usize, i32) {
        let line_height = (line_height - 1) as f32;
        let lines = (240.0 / line_height) as usize;
        let padding = (272.0 - line_height * lines as f32) / 2.0;
        (lines, (1688.0 - padding * 2.0 - 240.0 - 32.0) as i32)
    }

    /// Takes text laid out with a `start_fade` of zero.
    pub fn new(text: Text) -> Self {
        Self {
            text,
            start: 0,
            index: 0,
            page: 0,
            anchor: Anchor::Top,
            portrait: None,
            ease: 0.0,
            gradient: 0.0,
            opened: true,
            waiting_for_input: false,
            talking: false,
            running_voices: Vec::new(),
            fixed_position: false,
            current: 0,
            step: Step::Node,
            nested: None,
            wait: 0.0,
            after_page_break: false,
            delay_buildup: 0.0,
            can_skip: true,
            easing: false,
            in_trigger: false,
            input_disabled: false,
            auto_continue: false,
        }
    }

    /// Starts from a later node, such as one from [`Text::next_page_start`].
    /// Styles are already baked into the text, but portraits, anchors and
    /// triggers before `node` do not run.
    pub fn set_start(&mut self, node: usize) {
        self.start = node;
        self.index = node;
    }

    pub fn text(&self) -> &Text {
        &self.text
    }

    /// Nodes of the current page revealed so far; draw these.
    pub fn visible(&self) -> &[Node] {
        let end = self.index.min(self.text.nodes.len());
        self.text.nodes.get(self.start..end).unwrap_or_default()
    }

    /// Index of the current page's first node.
    pub fn start(&self) -> usize {
        self.start
    }

    /// Pages the player has passed.
    pub fn page(&self) -> usize {
        self.page
    }

    pub fn anchor(&self) -> Anchor {
        self.anchor
    }

    pub fn portrait(&self) -> Option<&Portrait> {
        self.portrait.as_ref()
    }

    /// How far open the box is, from 0 to 1, before any easing curve.
    pub fn openness(&self) -> f32 {
        self.ease
    }

    /// Strength of the backdrop. It stays up while the box reopens between speakers.
    pub fn gradient(&self) -> f32 {
        self.gradient
    }

    /// False once the last page is dismissed and the box has closed.
    pub fn is_open(&self) -> bool {
        self.opened
    }

    /// Whether to show the continue arrow.
    pub fn waiting_for_input(&self) -> bool {
        self.waiting_for_input
    }

    /// Whether the portrait should play its talk animation and voice.
    pub fn talking(&self) -> bool {
        self.talking
    }

    /// Advances one frame. Do not call it while the level is paused. `raw_delta`
    /// is real frame time and drives the reveal; `delta` is game time, slowed
    /// with the game, and drives the fade. A frame of no real time does nothing.
    pub fn update(&mut self, raw_delta: f32, delta: f32, host: &mut impl Host) {
        if !self.opened || raw_delta <= 0.0 {
            return;
        }
        // A press during the reveal runs it to the next stop within this frame.
        // Input then stays off, so the same press cannot also turn the page.
        if !self.auto_continue {
            self.input_disabled = false;
            if self.can_fast_forward() && host.continue_pressed() {
                self.input_disabled = true;
                self.talking = false;
                while self.opened && self.can_fast_forward() && !self.in_trigger {
                    self.advance(raw_delta, host);
                }
            }
        }
        self.advance(raw_delta, host);
        if self.ease >= 1.0 {
            host.animate_portrait(raw_delta);
        }

        let end = self.index.min(self.text.nodes.len());
        let shown = self.start.min(end)..end;
        for node in &mut self.text.nodes[shown] {
            if let Node::Glyph(glyph) = node {
                glyph.fade = (glyph.fade + Self::FADE_RATE * delta).clamp(0.0, 1.0);
            }
        }
    }

    /// Runs updates until `page` is reached and the box is fully open, turning
    /// pages without input. Triggers on the way run to their end. Returns false
    /// if the text finishes first.
    ///
    /// # Panics
    ///
    /// If `raw_delta` is not positive, since no number of updates would do.
    pub fn skip_to_page(
        &mut self,
        page: usize,
        raw_delta: f32,
        delta: f32,
        host: &mut impl Host,
    ) -> bool {
        assert!(raw_delta > 0.0, "skipping needs time to pass");
        self.auto_continue = true;
        while self.page != page && self.opened {
            self.update(raw_delta, delta, host);
        }
        self.auto_continue = false;
        self.update(raw_delta, delta, host);
        while self.opened && self.ease < 1.0 {
            self.update(raw_delta, delta, host);
        }
        self.opened && self.page == page
    }

    fn can_fast_forward(&self) -> bool {
        !self.waiting_for_input && self.can_skip && !self.easing
    }

    /// One coroutine tick: spend a wait, step a nested routine, or run the main one.
    fn advance(&mut self, delta: f32, host: &mut impl Host) {
        if self.wait > 0.0 {
            self.wait -= delta;
        } else if let Some(nested) = self.nested {
            self.nested = self.step_nested(nested, delta, host);
        } else if self.opened {
            match self.run(host) {
                Yield::Frame => {}
                Yield::Seconds(seconds) => self.wait = seconds,
                Yield::Run(nested) => self.nested = Some(nested),
            }
        }
    }

    /// Steps a nested routine, returning what to run next frame.
    fn step_nested(&mut self, nested: Nested, delta: f32, host: &mut impl Host) -> Option<Nested> {
        match nested {
            Nested::Open { started } => {
                if !started {
                    if self.ease >= 1.0 {
                        return None;
                    }
                    self.easing = true;
                    host.box_moving(true, self.portrait.as_ref());
                }
                self.ease += delta / Self::EASE_TIME;
                if self.ease < 1.0 {
                    self.gradient = self.gradient.max(self.ease);
                    return Some(Nested::Open { started: true });
                }
                self.ease = 1.0;
                self.gradient = 1.0;
            }
            Nested::Close { started, last } => {
                if !started {
                    self.easing = true;
                    host.box_moving(false, self.portrait.as_ref());
                }
                self.ease -= delta / Self::EASE_TIME;
                if self.ease > 0.0 {
                    if last {
                        self.gradient = self.ease;
                    }
                    return Some(Nested::Close {
                        started: true,
                        last,
                    });
                }
                self.ease = 0.0;
            }
            Nested::Trigger(index) => return (!host.step_trigger(index)).then_some(nested),
        }
        self.easing = false;
        None
    }

    /// Runs the main routine until it gives up the frame.
    fn run(&mut self, host: &mut impl Host) -> Yield {
        loop {
            let delay = match self.run_step(host) {
                Flow::Done(delay) => delay,
                Flow::Continue => continue,
                Flow::Yield(given_up) => return given_up,
            };
            self.after_page_break = self.text.nodes[self.current] == Node::NewPage;
            self.index += 1;
            self.step = Step::Node;
            if delay < 0.016 {
                self.delay_buildup += delay;
                continue;
            }
            self.delay_buildup = 0.0;
            if delay > 0.5 {
                self.talking = false;
            }
            return Yield::Seconds(delay);
        }
    }

    fn run_step(&mut self, host: &mut impl Host) -> Flow {
        match self.step {
            Step::Node => self.start_node(),
            Step::SetAnchor(anchor) => {
                self.anchor = anchor;
                Flow::Done(0.0)
            }
            Step::SwapPortrait => self.swap_portrait(host),
            Step::BeginPortrait => {
                if host.begin_animation_playing() {
                    return Flow::Yield(Yield::Frame);
                }
                self.step = Step::PortraitShown;
                OPEN
            }
            Step::PortraitShown => {
                self.can_skip = true;
                Flow::Done(0.0)
            }
            Step::PageInput => {
                if !self.accepts_continue(host) {
                    return Flow::Yield(Yield::Frame);
                }
                self.waiting_for_input = false;
                self.turn_page();
                Flow::Done(0.0)
            }
            Step::RunTrigger(index) => {
                self.step = Step::TriggerDone;
                if index < host.trigger_count() {
                    Flow::Yield(Yield::Run(Nested::Trigger(index)))
                } else {
                    Flow::Continue
                }
            }
            Step::TriggerDone => {
                self.in_trigger = false;
                Flow::Done(0.0)
            }
            Step::ShowGlyph => {
                if self.page_ends_soon() {
                    self.talking = false;
                } else if !self.glyph().punctuation {
                    self.talking = true;
                }
                if self.after_page_break {
                    // Quirk: the game steps back during this pause.
                    self.index = self.index.saturating_sub(1);
                    self.step = Step::GlyphAfterPause;
                    return Flow::Yield(Yield::Seconds(0.2));
                }
                Flow::Done(self.glyph().delay + self.delay_buildup)
            }
            Step::GlyphAfterPause => {
                self.index += 1;
                Flow::Done(self.glyph().delay + self.delay_buildup)
            }
            Step::FinalInput => {
                if !self.accepts_continue(host) {
                    return Flow::Yield(Yield::Frame);
                }
                self.waiting_for_input = false;
                self.start = self.text.nodes.len();
                self.step = Step::Closed;
                Flow::Yield(Yield::Run(Nested::Close {
                    started: false,
                    last: true,
                }))
            }
            Step::Closed => {
                self.opened = false;
                Flow::Yield(Yield::Frame)
            }
        }
    }

    /// Starts the node at `index`, or the ending when none is left.
    fn start_node(&mut self) -> Flow {
        let fully_open = self.ease >= 1.0;
        self.current = self.index;
        let Some(node) = self.text.nodes.get(self.index) else {
            self.talking = false;
            self.waiting_for_input = self.ease > 0.0;
            self.step = if self.waiting_for_input {
                Step::FinalInput
            } else {
                Step::Closed
            };
            return Flow::Continue;
        };
        match node {
            &Node::Anchor(anchor) if !self.fixed_position => {
                if fully_open && anchor != self.anchor {
                    self.step = Step::SetAnchor(anchor);
                    return CLOSE;
                }
                self.anchor = anchor;
                Flow::Done(0.0)
            }
            Node::Anchor(_) | Node::NewLine => Flow::Done(0.0),
            Node::Portrait(next) => {
                let same_speaker = self.portrait.as_ref().is_some_and(|current| {
                    current.sprite == next.sprite && current.side == next.side
                });
                self.step = Step::SwapPortrait;
                if fully_open && !same_speaker {
                    CLOSE
                } else {
                    Flow::Continue
                }
            }
            Node::NewPage => {
                self.talking = false;
                if fully_open {
                    self.waiting_for_input = true;
                    self.step = Step::PageInput;
                    return Flow::Yield(Yield::Seconds(0.1));
                }
                self.turn_page();
                Flow::Done(0.0)
            }
            &Node::Wait(seconds) => {
                self.talking = false;
                Flow::Done(seconds)
            }
            &Node::Trigger { index, silent, .. } => {
                self.in_trigger = true;
                self.talking = false;
                self.step = Step::RunTrigger(index);
                if silent { Flow::Continue } else { CLOSE }
            }
            Node::Glyph(_) => {
                self.step = Step::ShowGlyph;
                if fully_open { Flow::Continue } else { OPEN }
            }
        }
    }

    fn swap_portrait(&mut self, host: &mut impl Host) -> Flow {
        let Node::Portrait(next) = &self.text.nodes[self.current] else {
            unreachable!("only a portrait node leads to this step");
        };
        let next = next.clone();
        self.step = Step::PortraitShown;
        let shown = next.sprite.is_some() && host.has_portrait(&next);
        let same_speaker = shown
            && self
                .portrait
                .as_ref()
                .is_some_and(|current| current.sprite == next.sprite);
        if !same_speaker {
            // Quirk: nothing stops the voice of a speaker cut off in mid-line, so
            // it still runs when that speaker returns.
            let cut_off = self.portrait.take().filter(|_| self.talking);
            self.running_voices
                .extend(cut_off.and_then(|speaker| speaker.sprite));
            let running = self
                .running_voices
                .iter()
                .position(|voice| Some(voice) == next.sprite.as_ref());
            self.talking = shown && running.is_some();
            if shown && let Some(at) = running {
                self.running_voices.remove(at);
            }
        }
        if !shown {
            return OPEN;
        }
        self.can_skip = false;
        // Without a current portrait here, the speaker is new.
        let restart = self
            .portrait
            .as_ref()
            .is_none_or(|current| current.animation != next.animation);
        if host.show_portrait(&next, restart) && restart {
            self.step = Step::BeginPortrait;
        }
        self.portrait = Some(next);
        OPEN
    }

    fn turn_page(&mut self) {
        self.start = self.index + 1;
        self.page += 1;
    }

    fn accepts_continue(&self, host: &impl Host) -> bool {
        self.auto_continue || (!self.input_disabled && host.continue_pressed())
    }

    fn glyph(&self) -> &Glyph {
        match &self.text.nodes[self.current] {
            Node::Glyph(glyph) => glyph,
            node => unreachable!("glyph step on {node:?}"),
        }
    }

    /// The portrait stops talking a few nodes before a page break.
    fn page_ends_soon(&self) -> bool {
        self.index > self.start + 5
            && self
                .text
                .nodes
                .iter()
                .skip(self.index)
                .take(4)
                .any(|node| *node == Node::NewPage)
    }
}

/// Plays a [`Text`] by itself in the small box at the top of the screen.
///
/// It opens, reveals everything without pausing for pages or `{0.5}` waits,
/// stays for three seconds and closes. Triggers and anchors do nothing.
#[derive(Debug, Clone)]
pub struct MiniTextbox {
    text: Text,
    portrait: Option<Portrait>,
    index: usize,
    ease: f32,
    opened: bool,
    closing: bool,
    talking: bool,
    step: MiniStep,
    wait: f32,
    /// A second closing routine, which runs beside `step`.
    displaced: Displaced,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum MiniStep {
    Start,
    Opening,
    BeginPortrait,
    Reveal,
    Linger,
    Close { started: bool },
    Done,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Displaced {
    No,
    Pending,
    Closing,
}

impl MiniTextbox {
    /// For [`Layout::max_line_width`].
    pub const LINE_WIDTH: i32 = 1544;
    /// For [`Layout::lines_per_page`].
    pub const LINES: usize = 2;
    /// Scale at which to draw the text.
    pub const TEXT_SCALE: f32 = 0.75;
    /// Seconds before the box starts to open.
    pub const OPEN_DELAY: f32 = 0.3;
    /// Seconds the full text stays.
    pub const LINGER: f32 = 3.0;
    /// Share of the box that opens or closes per second.
    pub const EASE_RATE: f32 = 4.0;

    /// Takes text laid out with a `start_fade` of one.
    pub fn new(text: Text) -> Self {
        // The game shows only the last portrait, from the start.
        let portrait = text.nodes.iter().rev().find_map(|node| match node {
            Node::Portrait(portrait) => Some(portrait.clone()),
            _ => None,
        });
        Self {
            text,
            portrait,
            index: 0,
            ease: 0.0,
            opened: true,
            closing: false,
            talking: false,
            step: MiniStep::Start,
            wait: 0.0,
            displaced: Displaced::No,
        }
    }

    pub fn text(&self) -> &Text {
        &self.text
    }

    /// Nodes revealed so far; draw these. Text past a page break never shows.
    pub fn visible(&self) -> &[Node] {
        let end = self
            .text
            .nodes
            .iter()
            .position(|node| *node == Node::NewPage);
        &self.text.nodes[..end.unwrap_or(self.text.nodes.len()).min(self.index)]
    }

    pub fn portrait(&self) -> Option<&Portrait> {
        self.portrait.as_ref()
    }

    /// How far open the box is, from 0 to 1. Drawing uses it without a curve.
    pub fn openness(&self) -> f32 {
        self.ease
    }

    /// Whether the portrait should play its talk animation and voice.
    pub fn talking(&self) -> bool {
        self.talking
    }

    /// False once the box has closed; remove it then.
    pub fn is_open(&self) -> bool {
        self.opened
    }

    /// Whether the box takes up its screen space, so that other HUD parts move.
    pub fn is_displayed(&self) -> bool {
        !self.closing && self.ease > 0.25
    }

    /// Closes the box at once: the player died or left the room.
    pub fn dismiss(&mut self) {
        if !self.closing {
            self.step = MiniStep::Close { started: false };
            self.wait = 0.0;
        }
    }

    /// Closes the box because a new one appeared. Call it on every other box
    /// right after the new box's first [`MiniTextbox::update`].
    ///
    /// Quirk: unlike [`MiniTextbox::dismiss`], this leaves the reveal running. A
    /// box still opening then gains and loses the same amount each frame, so it
    /// stays part open, even if dismissed, until the room is unloaded.
    pub fn displace(&mut self) {
        if self.displaced == Displaced::No {
            self.displaced = Displaced::Pending;
        }
    }

    /// Advances one frame. `raw_delta` is real frame time and drives the reveal;
    /// `delta` is game time and drives opening and closing. Of `host`, only the
    /// portrait methods are used.
    pub fn update(&mut self, raw_delta: f32, delta: f32, host: &mut impl Host) {
        if !self.opened {
            return;
        }
        host.animate_portrait(delta);
        if self.wait > 0.0 {
            self.wait -= raw_delta;
        } else {
            self.advance(delta, host);
        }

        match self.displaced {
            Displaced::Pending if self.closing => self.displaced = Displaced::No,
            Displaced::Pending | Displaced::Closing => {
                self.displaced = Displaced::Closing;
                self.ease_closed(delta);
            }
            Displaced::No => {}
        }
    }

    fn advance(&mut self, delta: f32, host: &mut impl Host) {
        if self.step == MiniStep::Start {
            self.wait = Self::OPEN_DELAY;
            self.step = MiniStep::Opening;
            return;
        }
        if self.step == MiniStep::Opening {
            self.ease += delta * Self::EASE_RATE;
            if self.ease < 1.0 {
                return;
            }
            self.ease = 1.0;
            let begins = self
                .portrait
                .as_ref()
                .is_some_and(|p| host.show_portrait(p, true));
            self.step = if begins {
                MiniStep::BeginPortrait
            } else {
                MiniStep::Reveal
            };
            self.talking = !begins && self.portrait.is_some();
        }
        if self.step == MiniStep::BeginPortrait {
            if host.begin_animation_playing() {
                return;
            }
            self.talking = true;
            self.step = MiniStep::Reveal;
        }
        match self.step {
            MiniStep::Reveal => self.reveal(),
            MiniStep::Linger => self.step = MiniStep::Close { started: false },
            MiniStep::Close { started: false } if self.closing => self.step = MiniStep::Done,
            MiniStep::Close { .. } => {
                self.step = MiniStep::Close { started: true };
                self.ease_closed(delta);
            }
            _ => {}
        }
    }

    /// Reveals characters until they add up to a frame, then waits that long.
    fn reveal(&mut self) {
        let mut delay = 0.0;
        while let Some(node) = self.text.nodes.get(self.index) {
            self.index += 1;
            if let Node::Glyph(glyph) = node {
                delay += glyph.delay;
            }
            if delay > 0.016 {
                self.wait = delay;
                return;
            }
        }
        self.talking = false;
        self.wait = Self::LINGER;
        self.step = MiniStep::Linger;
    }

    fn ease_closed(&mut self, delta: f32) {
        self.closing = true;
        self.ease -= delta * Self::EASE_RATE;
        if self.ease <= 0.0 {
            self.ease = 0.0;
            self.opened = false;
        }
    }
}

// FancyText searches the portrait's sources in reverse. Webcam Theo overrides
// the voice but inherits Theo's expressions. Unknown expressions use index 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Talker {
    pub event: &'static str,
    pub phone: Option<&'static str>,
    pub expression: u8,
}

impl Portrait {
    fn talker(&self, talking: bool) -> Option<Talker> {
        let sprite = self.sprite.as_deref()?;
        let animation = self.animation.as_deref().unwrap_or_default();
        let &(_, event, phone, expressions) = VOICES
            .iter()
            .find(|(name, ..)| sprite.eq_ignore_ascii_case(name))?;
        let expression = if talking {
            expressions
                .iter()
                .find(|(name, _)| animation.eq_ignore_ascii_case(name))
                .map_or(1, |&(_, index)| index)
        } else {
            0
        };
        Some(Talker {
            event,
            phone,
            expression,
        })
    }
}

type Expressions = &'static [(&'static str, u8)];
const MADELINE_VOICE: Expressions = &[
    ("distracted", 2),
    ("sad", 3),
    ("deadpan", 4),
    ("determined", 5),
    ("determinedclosed", 5),
    ("surprised", 6),
    ("upset", 7),
    ("angry", 8),
    ("panic", 9),
    ("sadder", 10),
    ("peaceful", 11),
];
const GRANNY_VOICE: Expressions = &[("laugh", 2), ("mock", 3)];
const THEO_VOICE: Expressions = &[
    ("nailedit", 2),
    ("normal", 3),
    ("serious", 4),
    ("thinking", 5),
    ("worried", 6),
    ("wtf", 7),
    ("yolo", 8),
];
const BADELINE_VOICE: Expressions = &[
    ("freakA", 2),
    ("freakB", 2),
    ("freakC", 2),
    ("freakC_cont", 2),
    ("freakBAlt", 2),
    ("freakCAlt", 2),
    ("normal", 3),
    ("sad", 4),
    ("scoff", 5),
    ("serious", 6),
    ("serious_alt", 6),
    ("upset", 7),
    ("worried", 8),
    ("worriedAlt", 8),
    ("yell", 9),
    ("concerned", 10),
    ("angryAlt", 11),
];
const MOM_VOICE: Expressions = &[("concerned", 2)];
const OSHIRO_VOICE: Expressions = &[
    ("lostcontrol", 2),
    ("nervous", 3),
    ("normal", 4),
    ("serious", 5),
    ("sidehappy", 6),
    ("sidesuspicious", 7),
    ("sideworried", 8),
    ("worried", 9),
];
const VOICES: &[(&str, &str, Option<&str>, Expressions)] = &[
    (
        "madeline",
        "event:/char/dialogue/madeline",
        None,
        MADELINE_VOICE,
    ),
    (
        "madeline_phone",
        "event:/char/dialogue/madeline",
        None,
        MADELINE_VOICE,
    ),
    (
        "madeline_mirror",
        "event:/char/dialogue/madeline_mirror",
        None,
        MADELINE_VOICE,
    ),
    ("granny", "event:/char/dialogue/granny", None, GRANNY_VOICE),
    ("theo", "event:/char/dialogue/theo", None, THEO_VOICE),
    (
        "webcam_theo",
        "event:/char/dialogue/theo_webcam",
        None,
        THEO_VOICE,
    ),
    (
        "theo_mirror",
        "event:/char/dialogue/theo_mirror",
        None,
        THEO_VOICE,
    ),
    (
        "badeline",
        "event:/char/dialogue/badeline",
        None,
        BADELINE_VOICE,
    ),
    (
        "ex_phone",
        "event:/char/dialogue/ex",
        Some("event:/char/dialogue/sfx_support/phone_static_ex"),
        &[],
    ),
    (
        "mom_phone",
        "event:/char/dialogue/mom",
        Some("event:/char/dialogue/sfx_support/phone_static_mom"),
        MOM_VOICE,
    ),
    ("oshiro", "event:/char/dialogue/oshiro", None, OSHIRO_VOICE),
];

// An open box without a portrait still holds the dialogue snapshot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Dialogue(pub Option<Talker>);

impl Dialogue {
    pub fn from_box(textbox: &Textbox) -> Option<Self> {
        textbox.is_open().then(|| {
            let mut voice = textbox.portrait().and_then(|p| p.talker(textbox.talking()));
            if textbox.step == Step::SwapPortrait
                && let Some(speaker) = &mut voice
            {
                speaker.phone = None;
            }
            Self(voice)
        })
    }

    pub fn from_remark(words: &MiniTextbox) -> Option<Self> {
        if words.closing
            || words.displaced != Displaced::No
            || matches!(
                words.step,
                MiniStep::Linger | MiniStep::Close { .. } | MiniStep::Done
            )
        {
            return None;
        }
        let mut voice = words
            .portrait()
            .filter(|_| words.talking())
            .and_then(|p| p.talker(true));
        if let Some(talker) = &mut voice {
            talker.phone = None;
        }
        Some(Self(voice))
    }
}

#[cfg(test)]
mod voice_tests {
    use super::*;

    #[test]
    fn speech_tracks_reveal_silence_and_close() {
        let mut words = Textbox::new(Text { nodes: vec![] });
        assert_eq!(Dialogue::from_box(&words), Some(Dialogue(None)));
        words.portrait = Some(parse_portrait(&["WEBCAM_THEO", "left", "WtF"]));
        let current = |words: &Textbox| Dialogue::from_box(words).unwrap().0.unwrap();
        assert_eq!(current(&words).expression, 0);
        words.talking = true;
        assert_eq!(current(&words).event, "event:/char/dialogue/theo_webcam");
        assert_eq!(current(&words).expression, 7);
        words.portrait = Some(parse_portrait(&["mom_phone", "concerned"]));
        assert_eq!(current(&words).expression, 2);
        assert!(current(&words).phone.unwrap().ends_with("phone_static_mom"));
        words.opened = false;
        assert_eq!(Dialogue::from_box(&words), None);
    }

    #[test]
    fn a_displaced_remark_releases_the_mix_before_the_visual_fade() {
        let portrait = parse_portrait(&["EX_PHONE", "normal"]);
        let mut words = MiniTextbox::new(Text {
            nodes: vec![Node::Portrait(portrait)],
        });
        assert_eq!(Dialogue::from_remark(&words), Some(Dialogue(None)));
        words.talking = true;
        let voice = Dialogue::from_remark(&words).unwrap().0.unwrap();
        assert_eq!(
            (voice.event, voice.phone),
            ("event:/char/dialogue/ex", None)
        );
        words.displace();
        assert_eq!(Dialogue::from_remark(&words), None);
    }

    #[test]
    #[ignore = "requires CELESTE_GAME portrait XML"]
    fn supplied_portrait_voice_and_expression_indices_match() {
        let game = std::env::var_os("CELESTE_GAME").unwrap();
        let xml =
            fs::read_to_string(Path::new(&game).join("Content/Graphics/Portraits.xml")).unwrap();
        let mut portrait = Portrait::default();
        let mut count = 0;
        for tag in crate::terrain::parse_tags(&xml).unwrap() {
            if let Some(name) = tag.name.strip_prefix("portrait_") {
                count += 1;
                portrait = parse_portrait(&[name]);
                let voice = portrait.talker(true).unwrap();
                assert_eq!(
                    voice.event,
                    format!("event:/char/dialogue/{}", tag.require("sfx").unwrap())
                );
                assert_eq!(
                    voice.phone.map(str::to_owned),
                    tag.get("phonestatic")
                        .map(|id| format!("event:/char/dialogue/sfx_support/phone_static_{id}"))
                );
            } else if let Some(index) = tag.get("index") {
                portrait.animation = Some(tag.name.clone());
                assert_eq!(
                    portrait.talker(true).unwrap().expression,
                    index.parse::<u8>().unwrap()
                );
            }
        }
        assert_eq!(count, VOICES.len());
    }
}

// ---------------------------------------------------------------------------
// Numbers
// ---------------------------------------------------------------------------

/// Formats 100 ns ticks for the journal: `m:ss.fff`, or `h:mm:ss.fff`.
pub fn format_time(ticks: i64) -> String {
    let (hours, minutes, rest) = split_time(ticks);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{rest}")
    } else {
        format!("{minutes}:{rest}")
    }
}

/// Formats 100 ns ticks for a save file: `mm:ss.fff`, or `h:mm:ss.fff`.
pub fn format_file_time(ticks: i64) -> String {
    let (hours, minutes, rest) = split_time(ticks);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{rest}")
    } else {
        format!("{minutes:02}:{rest}")
    }
}

/// Splits ticks into hours, minutes and `ss.fff`. Times are never negative.
fn split_time(ticks: i64) -> (i64, i64, String) {
    let milliseconds = ticks / 10_000;
    let seconds = milliseconds / 1000;
    let rest = format!("{:02}.{:03}", seconds % 60, milliseconds % 1000);
    (seconds / 3600, seconds / 60 % 60, rest)
}

/// Formats a death count: in full up to 9999, then as `10.0k` or `1.00m`.
pub fn format_deaths(deaths: i32) -> String {
    match deaths {
        1_000_000.. => format!("{}m", round_like_mono(deaths as f32 / 1_000_000.0, 2)),
        10_000.. => format!("{}k", round_like_mono(deaths as f32 / 1000.0, 1)),
        _ => deaths.to_string(),
    }
}

/// Rounds a number from 1 to 9999 to one or two places as the game's runtime
/// does: to seven significant digits, then again with halves going up. So
/// 1.005, which a float stores as a little less, becomes `1.01`.
fn round_like_mono(value: f32, places: u32) -> String {
    let scientific = format!("{value:.6e}");
    let (digits, exponent) = scientific.split_once('e').expect("exponent format");
    let digits: u64 = digits.replace('.', "").parse().expect("seven digits");
    let exponent: u32 = exponent.parse().expect("a value of at least one");
    let unit = 10u64.pow(6 - exponent - places);
    let rounded = (digits + unit / 2) / unit;
    let one = 10u64.pow(places);
    format!(
        "{}.{:0width$}",
        rounded / one,
        rounded % one,
        width = places as usize
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every character is 10 wide, except `~`, which the font lacks. `AV` and
    /// `oo` kern by -2.
    struct Fixed;

    impl Metrics for Fixed {
        fn advance(&self, character: char) -> Option<i32> {
            (character != '~').then_some(10)
        }

        fn kerning(&self, first: char, second: char) -> i32 {
            if matches!((first, second), ('A', 'V') | ('o', 'o')) {
                -2
            } else {
                0
            }
        }
    }

    fn language(body: &str) -> Language {
        Language::from_txt(&format!(
            "LANGUAGE=english,English\nFONT=Renogare,64\n{body}"
        ))
        .unwrap()
    }

    fn try_parse(
        language: &Language,
        text: &str,
        width: i32,
        save: Option<SaveField>,
    ) -> Result<Text> {
        let layout = Layout {
            language,
            metrics: &Fixed,
            max_line_width: width,
            lines_per_page: Some(2),
            start_fade: 0.0,
            color: Color::LIGHT_GRAY,
            save,
            random: &mut |_| 0,
        };
        Text::parse(text, layout)
    }

    fn parse(text: &str) -> Text {
        try_parse(&language(""), text, 1000, None).unwrap()
    }

    /// One line per node, for readable assertions.
    fn outline(text: &Text) -> String {
        let mut outline = String::new();
        for node in &text.nodes {
            match node {
                Node::Glyph(glyph) => outline.push(glyph.character),
                Node::NewLine => outline.push('/'),
                Node::NewPage => outline.push('|'),
                node => outline.push_str(&format!("<{node:?}>")),
            }
        }
        outline
    }

    #[test]
    fn reads_metadata_and_keys_without_case() {
        let language = Language::from_txt(
            "\u{feff}# note\r\n\tLANGUAGE=japanese,日本語\r\n\tICON=Icons/j.png\r\n\tORDER=15\r\n\
             \tSPLIT_REGEX=(\\s|\\{|\\})|([^\\s\\{\\}]+?[、|。|，])\r\n\tCOMMAS=,、\r\n\
             \tFONT=Noto Sans,64\r\n\tMENU_BEGIN=\t\tCLIMB\r\n",
        )
        .unwrap();
        assert_eq!(
            (language.id.as_str(), language.label.as_str()),
            ("japanese", "日本語")
        );
        assert_eq!(
            (language.icon.as_str(), language.order),
            ("Icons/j.png", 15)
        );
        assert_eq!(
            (language.font_face.as_str(), language.font_size),
            ("Noto Sans", 64.0)
        );
        assert_eq!(
            (language.commas.as_str(), language.periods.as_str()),
            (",、", ".!?")
        );
        assert_eq!(language.get("menu_begin"), "CLIMB");
        assert_eq!(language.get("NOPE"), MISSING);
        assert_eq!(language.clean("NOPE"), MISSING);
        assert_eq!(
            language.tokens("あ、い。{n}う，"),
            ["あ、い", "。", "{", "n", "}", "う，"]
        );
    }

    #[test]
    fn joins_lines_with_page_breaks() {
        let language = language(
            "A=\n[MADELINE left sad]\nOne\\#{n}\ntwo\n{trigger 0}\nthree\n# comment\n\nfour\nB= x=y",
        );
        assert_eq!(
            language.get("A"),
            "{portrait MADELINE left sad}One#{n}two{break}{trigger 0}three{break}four"
        );
        assert_eq!(language.clean("A"), "One#\ntwo\nthree\nfour");
        // `=` splits the value too.
        assert_eq!(language.get("B"), "x");
    }

    #[test]
    fn expands_nested_inserts() {
        let language = language("A={+ b} and {+GONE}\nB=<{+C}>\nC=see");
        assert_eq!(language.get("A"), "<see> and [XXX]");

        let cycle = Language::from_txt("LANGUAGE=x\nA={+B}\nB={+A}").unwrap_err();
        assert_eq!(cycle.to_string(), "A inserts itself");
    }

    #[test]
    fn reports_bad_files() {
        let error = |text| Language::from_txt(text).unwrap_err().to_string();
        assert_eq!(error(""), "no LANGUAGE line");
        assert_eq!(error("\nICON=a"), "line 2: ICON before LANGUAGE");
        assert_eq!(error("LANGUAGE=a\nORDER=x"), "line 2: bad ORDER \"x\"");
        assert_eq!(
            error("LANGUAGE=a\nSPLIT_REGEX=."),
            "line 2: unsupported SPLIT_REGEX \".\""
        );
        assert!(Language::from_export(&[5, b'a']).is_err());
    }

    #[test]
    fn matches_brackets_and_commands_like_the_game() {
        assert_eq!(expand_portraits("[a] b] [c"), "{portrait a] b} [c");
        assert_eq!(expand_portraits(r"[a\]b]"), r"{portrait a\]b}");
        assert_eq!(expand_portraits(r"[a] \x"), r"{portrait a} \x");
        assert_eq!(strip_commands("a{b{c}d}e"), "a{be");
        assert_eq!(strip_commands("a{b}c}d"), "ad");
        assert_eq!(strip_commands("{a\nb}{c}!"), "{a\nb}!");
    }

    #[test]
    fn lays_out_commands() {
        let text = parse(
            "{portrait THEO right wtf pop}{anchor bottom}Hi{.5}{silent_trigger 2 go on}{X}{n}yo{break}!",
        );
        let portrait = Portrait {
            side: 1,
            sprite: Some("THEO".into()),
            animation: Some("wtf".into()),
            pop: true,
            ..Portrait::default()
        };
        let glyph = |at: usize| text.nodes[at].clone();
        assert_eq!(
            text.nodes,
            [
                Node::Portrait(portrait),
                Node::Anchor(Anchor::Bottom),
                glyph(2),
                glyph(3),
                Node::Wait(0.5),
                Node::Trigger {
                    index: 2,
                    silent: true,
                    label: "go on".into()
                },
                Node::NewLine,
                glyph(7),
                glyph(8),
                Node::NewPage,
                glyph(10),
            ]
        );
        let last = text.glyphs().last().unwrap();
        assert_eq!(
            (last.index, last.line, last.page, last.position),
            (4, 0, 1, 0.0)
        );
        assert_eq!(text.next_page_start(0), 10);
        assert_eq!(text.widest_line(), 20);
    }

    #[test]
    fn styles_nest_and_restore() {
        let text = parse(
            "{# ff0080}a{#green}b{#}c{#}d{big}{~}{*}e{/*}{/~}{/big}{!}f{/!}{>> 2}g{>>}h{%}i{/%}",
        );
        let glyphs: Vec<&Glyph> = text.glyphs().collect();
        let colors: Vec<Color> = glyphs[..4].iter().map(|glyph| glyph.color).collect();
        let pink = Color::rgb(255, 0, 128);
        assert_eq!(
            colors,
            [pink, Color::rgb(0, 128, 0), pink, Color::LIGHT_GRAY]
        );
        assert_eq!(
            (glyphs[4].scale, glyphs[4].wave, glyphs[4].shake),
            (1.5, true, true)
        );
        assert_eq!(
            (glyphs[5].scale, glyphs[5].impact, glyphs[5].delay),
            (1.0, true, Text::IMPACT_DELAY)
        );
        assert_eq!((glyphs[6].delay, glyphs[7].delay), (0.005, 0.01));
        assert_eq!(
            (glyphs[8].rotation, glyphs[8].y_offset),
            (-10f32.to_radians(), -3.0)
        );
    }

    #[test]
    fn punctuation_pauses_at_word_ends_only() {
        let pauses = |text| -> Vec<f32> {
            let pause = |glyph: &Glyph| ((glyph.delay - 0.01) * 100.0).round() / 100.0;
            parse(text).glyphs().map(pause).collect()
        };
        assert_eq!(pauses("a, b."), [0.0, 0.15, 0.0, 0.0, 0.3]);
        assert_eq!(pauses("..."), [0.0, 0.0, 0.3]);
        assert_eq!(pauses(r"Mr\. O"), [0.0; 5]);
    }

    #[test]
    fn wraps_words_and_fills_pages() {
        let wrap = |text| outline(&try_parse(&language(""), text, 50, None).unwrap());
        // The space that overflows starts the next line and is dropped.
        assert_eq!(wrap("aaaaa bb cc"), "aaaaa/bb cc");
        assert_eq!(wrap("aaaa bbbb cccc dddd"), "aaaa /bbbb /cccc |dddd");

        let text = parse("AVA oo ~x{s 2}y");
        let positions: Vec<f32> = text.glyphs().map(|glyph| glyph.position).collect();
        // `AV` kerning is not applied; the first `o` kerns against itself.
        assert_eq!(
            positions,
            [0.0, 10.0, 20.0, 30.0, 40.0, 48.0, 58.0, 68.0, 88.0]
        );
        assert!(text.glyphs().all(|glyph| glyph.line_width == 98.0));
    }

    #[test]
    fn interpolates_save_data() {
        let language = language("FILE_DEFAULT=Madeline");
        let text = "{savedata Name}-{savedata TheoSisterName}";
        let show = |save| try_parse(&language, text, 1000, save).map(|text| outline(&text));
        assert_eq!(show(None).unwrap(), "Madeline-[SD:TheoSisterName]");

        let save = |name: &'static str| {
            move |field: &str| match field {
                "Name" => Some(name.to_string()),
                "TheoSisterName" => Some("Alex".to_string()),
                _ => None,
            }
        };
        let (ana, unknown) = (save("Ana"), save("~~"));
        assert_eq!(show(Some(&ana)).unwrap(), "Ana-Alex");
        // A name the font cannot draw falls back to the default.
        assert_eq!(show(Some(&unknown)).unwrap(), "Madeline-Alex");
        assert!(show(Some(&|_| None)).is_err());
    }

    /// A scene that records what the textbox asks of it.
    #[derive(Default)]
    struct Scene {
        pressed: bool,
        triggers: usize,
        trigger_frames: usize,
        begin_frames: std::cell::Cell<usize>,
        log: Vec<String>,
    }

    impl Host for Scene {
        fn continue_pressed(&self) -> bool {
            self.pressed
        }

        fn trigger_count(&self) -> usize {
            self.triggers
        }

        fn step_trigger(&mut self, index: usize) -> bool {
            self.log.push(format!("trigger {index}"));
            self.trigger_frames -= 1;
            self.trigger_frames == 0
        }

        fn show_portrait(&mut self, portrait: &Portrait, restart: bool) -> bool {
            self.log.push(format!(
                "show {} {restart}",
                portrait.sprite.as_deref().unwrap()
            ));
            self.begin_frames.get() > 0
        }

        fn begin_animation_playing(&self) -> bool {
            let left = self.begin_frames.get();
            self.begin_frames.set(left.saturating_sub(1));
            left > 0
        }

        fn box_moving(&mut self, opening: bool, _: Option<&Portrait>) {
            self.log.push(if opening { "open" } else { "close" }.into());
        }
    }

    const FRAME: f32 = 1.0 / 60.0;

    /// Runs frames until `done`, returning how many it took.
    fn run_until(
        textbox: &mut Textbox,
        scene: &mut Scene,
        done: impl Fn(&Textbox) -> bool,
    ) -> usize {
        for frame in 0..2000 {
            if done(textbox) {
                return frame;
            }
            textbox.update(FRAME, FRAME, scene);
        }
        panic!("textbox stuck at node {}", textbox.index);
    }

    fn press(textbox: &mut Textbox, scene: &mut Scene) {
        scene.pressed = true;
        textbox.update(FRAME, FRAME, scene);
        scene.pressed = false;
    }

    #[test]
    fn reveals_pages_and_waits_for_input() {
        let mut textbox = Textbox::new(parse("Hey.{break}You"));
        let mut scene = Scene::default();
        run_until(&mut textbox, &mut scene, |textbox| {
            !textbox.visible().is_empty()
        });
        assert_eq!(textbox.openness(), 1.0);
        run_until(&mut textbox, &mut scene, Textbox::waiting_for_input);
        assert_eq!(
            (textbox.visible().len(), textbox.page(), textbox.talking()),
            (4, 0, false)
        );
        run_until(&mut textbox, &mut scene, |textbox| textbox.wait <= 0.0);
        textbox.update(FRAME, FRAME, &mut scene);
        assert_eq!(textbox.page(), 0, "the page must not turn by itself");
        assert!(
            textbox
                .text()
                .glyphs()
                .take(4)
                .all(|glyph| glyph.fade == 1.0)
        );

        press(&mut textbox, &mut scene);
        assert_eq!(
            (textbox.page(), textbox.start(), textbox.visible().len()),
            (1, 5, 0)
        );
        run_until(&mut textbox, &mut scene, Textbox::waiting_for_input);
        press(&mut textbox, &mut scene);
        run_until(&mut textbox, &mut scene, |textbox| !textbox.is_open());
        assert_eq!(
            (textbox.openness(), scene.log.join(" ")),
            (0.0, "open close".into())
        );
    }

    #[test]
    fn a_press_reveals_the_page_without_turning_it() {
        let mut textbox = Textbox::new(parse("A long line of text. More.{break}Next"));
        let mut scene = Scene::default();
        run_until(&mut textbox, &mut scene, |textbox| {
            textbox.visible().len() == 2
        });
        press(&mut textbox, &mut scene);
        assert!(textbox.waiting_for_input());
        assert_eq!((textbox.visible().len(), textbox.page()), (26, 0));
    }

    #[test]
    fn triggers_close_the_box_unless_silent() {
        let mut scene = Scene {
            triggers: 1,
            trigger_frames: 3,
            ..Scene::default()
        };
        let mut textbox = Textbox::new(parse("a{trigger 0}b{silent_trigger 9}c"));
        run_until(&mut textbox, &mut scene, Textbox::waiting_for_input);
        assert_eq!(
            scene.log.join(", "),
            "open, close, trigger 0, trigger 0, trigger 0, open"
        );
    }

    #[test]
    fn speakers_reopen_the_box_and_block_skipping() {
        let text = "{portrait THEO left wtf}a{portrait THEO left sad}b{portrait none}c";
        let mut scene = Scene {
            begin_frames: 5.into(),
            ..Scene::default()
        };
        let mut textbox = Textbox::new(parse(text));
        textbox.update(FRAME, FRAME, &mut scene);
        press(&mut textbox, &mut scene);
        assert!(textbox.visible().is_empty() && !textbox.can_skip);
        run_until(&mut textbox, &mut scene, |textbox| {
            textbox.visible().len() == 4
        });
        assert_eq!(
            textbox.portrait().unwrap().animation.as_deref(),
            Some("sad")
        );
        run_until(&mut textbox, &mut scene, Textbox::waiting_for_input);
        assert_eq!(textbox.portrait(), None);
        // Same speaker, new face: the box stays open.
        assert_eq!(
            scene.log.join(", "),
            "show THEO true, open, show THEO true, close, open"
        );
    }

    #[test]
    fn a_returning_speaker_resumes_an_unfinished_voice() {
        let text = "{portrait A}ab{portrait B}c{.6}{portrait A}{.6}d";
        let mut textbox = Textbox::new(parse(text));
        let mut scene = Scene::default();
        let speaker = |textbox: &Textbox| textbox.portrait().and_then(|p| p.sprite.clone());
        run_until(&mut textbox, &mut scene, |textbox| {
            speaker(textbox).as_deref() == Some("B")
        });
        assert!(!textbox.talking());
        run_until(&mut textbox, &mut scene, |textbox| {
            speaker(textbox).as_deref() == Some("A")
        });
        assert!(textbox.talking());
    }

    #[test]
    fn starts_and_skips_to_later_pages() {
        let text = parse("{portrait A}One.{break}{trigger 0}Two.{break}Three.");
        let mut textbox = Textbox::new(text.clone());
        let mut scene = Scene::default();
        textbox.set_start(text.next_page_start(0));
        run_until(&mut textbox, &mut scene, Textbox::waiting_for_input);
        assert_eq!(
            (textbox.visible().len(), textbox.page(), textbox.portrait()),
            (5, 0, None)
        );

        let mut scene = Scene {
            triggers: 1,
            trigger_frames: 3,
            begin_frames: 5.into(),
            ..Scene::default()
        };
        let mut textbox = Textbox::new(text.clone());
        assert!(textbox.skip_to_page(1, FRAME, FRAME, &mut scene));
        assert_eq!((textbox.page(), textbox.openness()), (1, 1.0));
        run_until(&mut textbox, &mut scene, Textbox::waiting_for_input);
        assert_eq!(textbox.page(), 1, "pages wait for input again after a skip");

        let mut scene = Scene {
            triggers: 1,
            trigger_frames: 3,
            ..Scene::default()
        };
        assert!(!Textbox::new(text).skip_to_page(9, FRAME, FRAME, &mut scene));
    }

    fn mini_frames(textbox: &mut MiniTextbox, scene: &mut Scene, frames: usize) {
        for _ in 0..frames {
            textbox.update(FRAME, FRAME, scene);
        }
    }

    #[test]
    fn a_mini_textbox_plays_and_closes_by_itself() {
        let mut textbox = MiniTextbox::new(parse("{portrait A left sad}Hi.{break}{5}lost"));
        let mut scene = Scene::default();
        mini_frames(&mut textbox, &mut scene, 18);
        assert_eq!(textbox.openness(), 0.0, "it waits before it opens");
        mini_frames(&mut textbox, &mut scene, 20);
        assert_eq!(
            (
                textbox.openness(),
                textbox.talking(),
                textbox.is_displayed()
            ),
            (1.0, true, true)
        );
        mini_frames(&mut textbox, &mut scene, 60);
        assert!(!textbox.talking());
        assert_eq!(
            textbox.visible().len(),
            4,
            "text after a page break never shows"
        );
        mini_frames(&mut textbox, &mut scene, 120);
        assert!(textbox.is_displayed());
        mini_frames(&mut textbox, &mut scene, 90);
        assert!(!textbox.is_open());
        assert_eq!(scene.log.join(", "), "show A true");
    }

    #[test]
    fn a_mini_textbox_yields_to_the_scene() {
        let mut scene = Scene::default();
        let mut open = MiniTextbox::new(parse("Some words"));
        mini_frames(&mut open, &mut scene, 60);
        let mut displaced = open.clone();
        open.dismiss();
        displaced.displace();
        mini_frames(&mut open, &mut scene, 20);
        mini_frames(&mut displaced, &mut scene, 20);
        assert!(!open.is_open() && !displaced.is_open());

        // Displaced while it opens, a box gets stuck. Dismissing it does nothing,
        // because it counts as closing already.
        let mut stuck = MiniTextbox::new(parse("Some words"));
        mini_frames(&mut stuck, &mut scene, 28);
        stuck.displace();
        mini_frames(&mut stuck, &mut scene, 600);
        assert!(stuck.is_open() && stuck.openness() > 0.0 && !stuck.is_displayed());
        stuck.dismiss();
        mini_frames(&mut stuck, &mut scene, 600);
        assert!(stuck.is_open());
    }

    /// The parity harness compares 1.7 million more with the game's own class.
    #[test]
    fn formats_numbers_like_the_game() {
        const SECOND: i64 = 10_000_000;
        let times = [
            0,
            9_999,
            75 * SECOND + 170_000,
            3600 * SECOND - 1,
            3600 * SECOND,
            360_061 * SECOND,
        ];
        assert_eq!(
            times.map(format_time),
            [
                "0:00.000",
                "0:00.000",
                "1:15.017",
                "59:59.999",
                "1:00:00.000",
                "100:01:01.000"
            ]
        );
        assert_eq!(
            times.map(format_file_time),
            [
                "00:00.000",
                "00:00.000",
                "01:15.017",
                "59:59.999",
                "1:00:00.000",
                "100:01:01.000"
            ]
        );
        assert_eq!(
            [0, 9_999, 10_000, 10_050, 999_950, 1_005_000, i32::MAX].map(format_deaths),
            [
                "0", "9999", "10.0k", "10.1k", "1000.0k", "1.01m", "2147.48m"
            ]
        );
    }

    /// Reads the attributes that layout needs from a BMFont XML file.
    struct Font {
        advances: HashMap<char, i32>,
        kernings: HashMap<(char, char), i32>,
        line_height: i32,
    }

    impl Font {
        fn load(path: &Path) -> Self {
            let xml = fs::read_to_string(path).unwrap();
            let number = |line: &str, name: &str| -> i32 {
                let (_, value) = line.split_once(&format!(" {name}=\"")).unwrap();
                value.split('"').next().unwrap().parse().unwrap()
            };
            let character = |line, name| char::from_u32(number(line, name) as u32).unwrap();
            let mut font = Self {
                advances: HashMap::new(),
                kernings: HashMap::new(),
                line_height: 0,
            };
            for line in xml.lines().map(str::trim) {
                if line.starts_with("<common ") {
                    font.line_height = number(line, "lineHeight");
                } else if line.starts_with("<char ") {
                    font.advances
                        .insert(character(line, "id"), number(line, "xadvance"));
                } else if line.starts_with("<kerning ") {
                    let pair = (character(line, "first"), character(line, "second"));
                    font.kernings.insert(pair, number(line, "amount"));
                }
            }
            font
        }
    }

    impl Metrics for Font {
        fn advance(&self, character: char) -> Option<i32> {
            self.advances.get(&character).copied()
        }

        fn kerning(&self, first: char, second: char) -> i32 {
            self.kernings.get(&(first, second)).copied().unwrap_or(0)
        }
    }

    /// Checks the parser against the exports the game's own parser wrote, then
    /// lays out and plays every entry with the real fonts.
    #[test]
    #[ignore = "needs CELESTE_DIALOG to point at the Content/Dialog of a Celeste install"]
    fn matches_the_supplied_languages() {
        let directory = std::env::var_os("CELESTE_DIALOG").expect("CELESTE_DIALOG is not set");
        let directory = Path::new(&directory);
        let languages = Languages::load(directory).unwrap();
        let ids: Vec<&str> = languages
            .ordered()
            .iter()
            .map(|language| language.id.as_str())
            .collect();
        assert_eq!(
            ids,
            [
                "english",
                "brazilian",
                "japanese",
                "french",
                "italian",
                "german",
                "spanish",
                "russian",
                "schinese",
                "korean"
            ]
        );
        assert_eq!(languages.select("missing").id, "english");

        let mut files = Vec::new();
        find_text_files(directory, &mut files).unwrap();
        for file in files {
            let parsed =
                Language::from_txt(std::str::from_utf8(&read(&file).unwrap()).unwrap()).unwrap();
            let exported = languages.get(&parsed.id).unwrap();
            let differing: Vec<_> = parsed
                .entries
                .iter()
                .zip(&exported.entries)
                .filter(|(a, b)| a != b)
                .take(3)
                .collect();
            assert!(differing.is_empty(), "{}: {differing:#?}", parsed.id);
            assert!(parsed == *exported, "{}: metadata differs", parsed.id);

            let font = Font::load(&directory.join("Fonts").join(match parsed.id.as_str() {
                "japanese" => "japanese.fnt",
                "korean" => "korean.fnt",
                "russian" => "russian.fnt",
                "schinese" => "chinese.fnt",
                _ => "renogare64.fnt",
            }));
            let (lines, width) = Textbox::page_size(font.line_height);
            let (mut glyphs, mut pages) = (0, 0);
            for entry in parsed.entries() {
                let layout = Layout {
                    language: &parsed,
                    metrics: &font,
                    max_line_width: width,
                    lines_per_page: Some(lines),
                    start_fade: 0.0,
                    color: Color::LIGHT_GRAY,
                    save: None,
                    random: &mut |_| 0,
                };
                let text = Text::parse(&entry.text, layout)
                    .unwrap_or_else(|error| panic!("{} {}: {error}", parsed.id, entry.key));
                glyphs += text.glyphs().count();
                let breaks = text
                    .nodes
                    .iter()
                    .filter(|node| **node == Node::NewPage)
                    .count();
                let shown = text.glyphs().count();

                // Hold confirm on alternate frames: every entry must end.
                let mut textbox = Textbox::new(text);
                let mut scene = Scene::default();
                for frame in 0..200_000 {
                    scene.pressed = frame % 2 == 0;
                    textbox.update(FRAME, FRAME, &mut scene);
                    if !textbox.is_open() {
                        break;
                    }
                }
                assert!(!textbox.is_open(), "{} {} never ends", parsed.id, entry.key);
                assert_eq!(textbox.page(), breaks, "{} {}", parsed.id, entry.key);
                pages += usize::from(shown > 0) + breaks;
            }
            println!(
                "{:<10} {} entries equal to export, {glyphs} glyphs, {pages} pages played, {lines}x{width}",
                parsed.id,
                parsed.entries().len()
            );
        }
    }
}
