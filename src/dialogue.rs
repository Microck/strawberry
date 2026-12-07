//! Bounded tokenizer for dialogue read from a local game installation.

use std::fmt;

const DOC_LIMIT: usize = 2 * 1024 * 1024;
const SECTION_LIMIT: usize = 64 * 1024;
const KEY_LIMIT: usize = 128;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DialogueError(pub &'static str);

impl fmt::Display for DialogueError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(self.0)
    }
}

impl std::error::Error for DialogueError {}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DialogueToken<'a> {
    Text(&'a str),
    Portrait(&'a str),
    Cue { id: u16, silent: bool },
    Markup(&'a str),
    LineEnd,
}

#[derive(Debug, Eq, PartialEq)]
pub struct PortraitDialogue<'a> {
    pub opening_markup: Vec<&'a str>,
    pub steps: Vec<PortraitStep<'a>>,
}

#[derive(Debug, Eq, PartialEq)]
pub enum PortraitStep<'a> {
    Page {
        portrait: &'a str,
        tokens: Vec<DialogueToken<'a>>,
    },
    Cue {
        id: u16,
        silent: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RevealPart {
    Glyph {
        character: char,
        delay: f32,
        wave: bool,
        color: Option<[u8; 3]>,
    },
    Spacing(i16),
    LineBreak,
    Pause(f32),
}

const REVEAL_LIMIT: usize = 32_768;
const DEFAULT_REVEAL_DELAY: f32 = 0.01;
const MINIMUM_REVEAL_YIELD: f32 = 0.016;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RevealFrame {
    pub parts_processed: usize,
    pub glyphs_visible: usize,
    pub complete: bool,
}

/// Advances one open page at a time. Opening, confirm input, closing and
/// scene cues belong to the controller, not the glyph clock.
#[derive(Debug)]
pub struct RevealClock<'a> {
    parts: &'a [RevealPart],
    frame: RevealFrame,
    remaining: f32,
    buildup: f32,
}

impl<'a> RevealClock<'a> {
    pub fn new(parts: &'a [RevealPart]) -> Result<Self, DialogueError> {
        if parts.len() > REVEAL_LIMIT
            || parts.iter().any(|part| match *part {
                RevealPart::Glyph { delay, .. } | RevealPart::Pause(delay) => {
                    !(0.0..=30.0).contains(&delay)
                }
                RevealPart::LineBreak | RevealPart::Spacing(_) => false,
            })
        {
            return Err(DialogueError("invalid reveal clock instructions"));
        }
        Ok(Self {
            parts,
            frame: RevealFrame::default(),
            remaining: 0.0,
            buildup: 0.0,
        })
    }

    /// Advance the current page by one update. Once a yield begins, neither
    /// the first update nor the update that spends its final fraction can
    /// process another glyph.
    pub fn advance(&mut self, dt: f32) -> RevealFrame {
        if self.frame.complete || !dt.is_finite() || dt <= 0.0 {
            return self.frame;
        }
        if self.remaining > 0.0 {
            self.remaining -= dt;
            return self.frame;
        }
        while let Some(part) = self.parts.get(self.frame.parts_processed) {
            self.frame.parts_processed += 1;
            match *part {
                RevealPart::LineBreak | RevealPart::Spacing(_) => {}
                RevealPart::Pause(seconds) => {
                    self.remaining = seconds;
                    return self.frame;
                }
                RevealPart::Glyph { delay, .. } => {
                    self.frame.glyphs_visible += 1;
                    let effective = delay + self.buildup;
                    if effective < MINIMUM_REVEAL_YIELD {
                        self.buildup += effective;
                    } else {
                        self.buildup = 0.0;
                        self.remaining = effective;
                        return self.frame;
                    }
                }
            }
        }
        self.frame.complete = true;
        self.frame
    }
}

/// Compile the English portrait page's supported reveal instructions. This
/// doesn't run the timer, wrap words, or advance through a dialogue cue.
pub fn compile_reveal_page(
    document: &[u8],
    page: &[DialogueToken<'_>],
) -> Result<Vec<RevealPart>, DialogueError> {
    let mut parts = Vec::new();
    let mut delay = DEFAULT_REVEAL_DELAY;
    let mut wave = false;
    let mut color = None;
    let mut references = 0;
    let mut ended_content_line = false;
    for token in page {
        if ended_content_line && !matches!(token, DialogueToken::LineEnd) {
            return Err(DialogueError(
                "multiple physical dialogue lines not supported",
            ));
        }
        match *token {
            DialogueToken::Text(text) => push_reveal_text(&mut parts, text, delay, wave, color)?,
            DialogueToken::LineEnd => ended_content_line |= !parts.is_empty(),
            DialogueToken::Markup("n") => parts.push(RevealPart::LineBreak),
            DialogueToken::Markup("~") => wave = true,
            DialogueToken::Markup("/~") => wave = false,
            DialogueToken::Markup("*" | "/*" | "!" | "/!" | "big" | "/big") => {}
            DialogueToken::Markup(tag) if tag.starts_with("s ") => {
                let units = tag[2..]
                    .trim()
                    .parse::<i16>()
                    .ok()
                    .filter(|s| (-32..=32).contains(s))
                    .ok_or(DialogueError("invalid dialogue spacing"))?;
                parts.push(RevealPart::Spacing(units * 5));
            }
            DialogueToken::Markup(tag) if tag.starts_with('#') => color = reveal_color(tag)?,
            DialogueToken::Markup(">>") => delay = DEFAULT_REVEAL_DELAY,
            DialogueToken::Markup(tag) if tag.starts_with(">> ") => {
                let speed = tag[3..]
                    .trim()
                    .parse::<f32>()
                    .ok()
                    .filter(|s| (0.01..=100.0).contains(s))
                    .ok_or(DialogueError("invalid dialogue reveal speed"))?;
                delay = DEFAULT_REVEAL_DELAY / speed;
            }
            DialogueToken::Markup(tag) if tag.starts_with('+') => {
                references += 1;
                if references > 32 {
                    return Err(DialogueError("too many dialogue substitutions"));
                }
                let reference = tag[1..].trim();
                let words = tokenize_section(document, reference)?;
                let before = parts.len();
                let mut ended = false;
                let mut substitution_wave = wave;
                for word in words {
                    if ended && !matches!(word, DialogueToken::LineEnd) {
                        return Err(DialogueError("multiline dialogue substitution"));
                    }
                    match word {
                        DialogueToken::Text(phrase) => {
                            push_reveal_text(&mut parts, phrase, delay, substitution_wave, color)?
                        }
                        DialogueToken::Markup("~") => substitution_wave = true,
                        DialogueToken::Markup("/~") => substitution_wave = false,
                        DialogueToken::Markup("savedata Name") => push_reveal_text(
                            &mut parts,
                            "Madeline",
                            delay,
                            substitution_wave,
                            color,
                        )?,
                        DialogueToken::Markup(tag) if tag.starts_with('#') => {
                            color = reveal_color(tag)?
                        }
                        DialogueToken::LineEnd => ended |= parts.len() != before,
                        _ => return Err(DialogueError("unsupported dialogue substitution")),
                    }
                }
                if parts.len() == before {
                    if reference.eq_ignore_ascii_case("thought")
                        || reference.eq_ignore_ascii_case("endthought")
                    {
                        wave = substitution_wave;
                    } else {
                        return Err(DialogueError("empty dialogue substitution"));
                    }
                }
            }
            DialogueToken::Markup(tag) => {
                let seconds = tag
                    .parse::<f32>()
                    .ok()
                    .filter(|s| (0.0..=30.0).contains(s))
                    .ok_or(DialogueError("unsupported dialogue reveal markup"))?;
                parts.push(RevealPart::Pause(seconds));
            }
            DialogueToken::Portrait(_) | DialogueToken::Cue { .. } => {
                return Err(DialogueError("expected portrait page contents"))
            }
        }
        if parts.len() > REVEAL_LIMIT {
            return Err(DialogueError("too many dialogue reveal parts"));
        }
    }
    Ok(parts)
}

fn reveal_color(tag: &str) -> Result<Option<[u8; 3]>, DialogueError> {
    if tag == "#" {
        return Ok(None);
    }
    let bad = DialogueError("invalid dialogue color");
    let hex = tag.strip_prefix("# ").ok_or(bad)?.trim();
    if hex.len() != 6 || !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(bad);
    }
    Ok(Some([
        u8::from_str_radix(&hex[0..2], 16).map_err(|_| bad)?,
        u8::from_str_radix(&hex[2..4], 16).map_err(|_| bad)?,
        u8::from_str_radix(&hex[4..6], 16).map_err(|_| bad)?,
    ]))
}

fn push_reveal_text(
    parts: &mut Vec<RevealPart>,
    text: &str,
    delay: f32,
    wave: bool,
    color: Option<[u8; 3]>,
) -> Result<(), DialogueError> {
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let (character, escaped) = if c == '\\' {
            (
                chars
                    .next()
                    .ok_or(DialogueError("trailing dialogue escape"))?,
                true,
            )
        } else {
            (c, false)
        };
        let pause = if !escaped && chars.peek().is_none_or(|next| next.is_whitespace()) {
            match character {
                ',' => 0.15,
                '.' | '!' | '?' => 0.3,
                _ => 0.0,
            }
        } else {
            0.0
        };
        if parts.len() >= REVEAL_LIMIT {
            return Err(DialogueError("too many dialogue reveal parts"));
        }
        parts.push(RevealPart::Glyph {
            character,
            delay: delay + pause,
            wave,
            color,
        });
    }
    Ok(())
}

/// Group a portrait-driven dialogue section into ordered speaker pages
/// and standalone cues. This grammar is intentionally narrower than the
/// tokenizer: inline commands and layouts without portraits need a different
/// planner. No text is wrapped or paced here.
pub fn plan_portrait_dialogue<'a>(
    document: &'a [u8],
    key: &str,
) -> Result<PortraitDialogue<'a>, DialogueError> {
    plan_portrait_dialogue_inner(document, key, false)
}

/// Plan a scene that places silent cues at the end of spoken lines.
pub fn plan_portrait_dialogue_with_silent_cues<'a>(
    document: &'a [u8],
    key: &str,
) -> Result<PortraitDialogue<'a>, DialogueError> {
    plan_portrait_dialogue_inner(document, key, true)
}

fn plan_portrait_dialogue_inner<'a>(
    document: &'a [u8],
    key: &str,
    allow_silent_tail: bool,
) -> Result<PortraitDialogue<'a>, DialogueError> {
    let tokens = tokenize_section(document, key)?;
    let mut result = PortraitDialogue {
        opening_markup: Vec::new(),
        steps: Vec::new(),
    };
    let mut page: Option<(&str, Vec<DialogueToken<'a>>)> = None;
    let mut cue_on_line = false;
    let mut tokens_on_line = false;
    for token in tokens {
        match token {
            DialogueToken::LineEnd => {
                if let Some((_, current)) = page.as_mut() {
                    current.push(token);
                }
                cue_on_line = false;
                tokens_on_line = false;
            }
            _ if cue_on_line => {
                return Err(DialogueError("portrait dialogue cue must be standalone"))
            }
            DialogueToken::Portrait(portrait) => {
                finish_portrait_page(page.take(), &mut result.steps)?;
                page = Some((portrait, Vec::new()));
                tokens_on_line = true;
            }
            DialogueToken::Cue { id, silent } => {
                if tokens_on_line && !(allow_silent_tail && silent && page.is_some()) {
                    return Err(DialogueError("portrait dialogue cue must be standalone"));
                }
                finish_portrait_page(page.take(), &mut result.steps)?;
                result.steps.push(PortraitStep::Cue { id, silent });
                cue_on_line = true;
            }
            DialogueToken::Markup(tag) if page.is_none() && result.steps.is_empty() => {
                result.opening_markup.push(tag);
                tokens_on_line = true;
            }
            next => {
                // A new physical line after authored text starts a new page,
                // even if its first token is a formatting tag or a macro.
                // Explicit {n} remains a line break within the current page.
                if let Some((portrait, current)) = &page {
                    if current
                        .iter()
                        .any(|token| matches!(token, DialogueToken::Text(_)))
                        && current.last() == Some(&DialogueToken::LineEnd)
                    {
                        let portrait = *portrait;
                        finish_portrait_page(page.take(), &mut result.steps)?;
                        page = Some((portrait, Vec::new()));
                    }
                }
                let Some((_, current)) = page.as_mut() else {
                    return Err(DialogueError("portrait page not started"));
                };
                current.push(next);
                tokens_on_line = true;
            }
        }
    }
    finish_portrait_page(page, &mut result.steps)?;
    if !result
        .steps
        .iter()
        .any(|step| matches!(step, PortraitStep::Page { .. }))
    {
        return Err(DialogueError("no portrait dialogue pages"));
    }
    Ok(result)
}

fn finish_portrait_page<'a>(
    page: Option<(&'a str, Vec<DialogueToken<'a>>)>,
    steps: &mut Vec<PortraitStep<'a>>,
) -> Result<(), DialogueError> {
    if let Some((portrait, mut tokens)) = page {
        while tokens.last() == Some(&DialogueToken::LineEnd) {
            tokens.pop();
        }
        if tokens.is_empty() {
            return Err(DialogueError("empty portrait dialogue page"));
        }
        steps.push(PortraitStep::Page { portrait, tokens });
    }
    Ok(())
}

fn identifier(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= KEY_LIMIT
        && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

fn header(line: &str) -> Option<(&str, &str)> {
    let (key, value) = line.split_once('=')?;
    let key = key.trim();
    identifier(key).then_some((key, value.trim()))
}

/// Find an authored dialogue section by its case-insensitive ASCII key.
/// Text is only borrowed; no substitutions, macros or callbacks are executed.
pub fn tokenize_section<'a>(
    document: &'a [u8],
    key: &str,
) -> Result<Vec<DialogueToken<'a>>, DialogueError> {
    if document.len() > DOC_LIMIT || !identifier(key) {
        return Err(DialogueError("invalid dialogue document or key"));
    }
    let text =
        std::str::from_utf8(document).map_err(|_| DialogueError("invalid dialogue UTF-8"))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut found = false;
    let mut active = false;
    let mut size = 0;
    let mut tokens = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') {
            continue;
        }
        let line = if let Some((id, first)) = header(line) {
            active = id.eq_ignore_ascii_case(key);
            if active {
                if found {
                    return Err(DialogueError("duplicate dialogue section"));
                }
                found = true;
            }
            if first.is_empty() {
                continue;
            }
            first
        } else {
            line
        };
        if !active {
            continue;
        }
        size += line.len() + 1;
        if size > SECTION_LIMIT {
            return Err(DialogueError("dialogue section too large"));
        }
        tokenize_line(line, &mut tokens)?;
        tokens.push(DialogueToken::LineEnd);
    }
    if !found {
        return Err(DialogueError("dialogue section not found"));
    }
    Ok(tokens)
}

fn tokenize_line<'a>(
    mut line: &'a str,
    tokens: &mut Vec<DialogueToken<'a>>,
) -> Result<(), DialogueError> {
    if let Some(rest) = line.strip_prefix('[') {
        let (portrait, tail) = rest
            .split_once(']')
            .ok_or(DialogueError("unclosed dialogue portrait"))?;
        if portrait.trim().is_empty() {
            return Err(DialogueError("empty dialogue portrait"));
        }
        tokens.push(DialogueToken::Portrait(portrait.trim()));
        line = tail.trim_start();
    }
    while let Some((text, after)) = line.split_once('{') {
        if !text.is_empty() {
            tokens.push(DialogueToken::Text(text));
        }
        let (tag, tail) = after
            .split_once('}')
            .ok_or(DialogueError("unclosed dialogue markup"))?;
        if tag.contains('{') {
            return Err(DialogueError("nested dialogue markup"));
        }
        let mut words = tag.split_ascii_whitespace();
        match words.next() {
            Some(kind @ ("trigger" | "silent_trigger")) => {
                let id = words
                    .next()
                    .filter(|s| s.bytes().all(|c| c.is_ascii_digit()))
                    .and_then(|s| s.parse().ok())
                    .ok_or(DialogueError("invalid dialogue cue"))?;
                tokens.push(DialogueToken::Cue {
                    id,
                    silent: kind == "silent_trigger",
                });
            }
            _ => tokens.push(DialogueToken::Markup(tag)),
        }
        line = tail;
    }
    if !line.is_empty() {
        tokens.push(DialogueToken::Text(line));
    }
    Ok(())
}
