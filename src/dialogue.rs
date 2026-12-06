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

/// Group a portrait-driven dialogue section into ordered speaker pages
/// and standalone cues. This grammar is intentionally narrower than the
/// tokenizer: inline commands and layouts without portraits need a different
/// planner. No text is wrapped or paced here.
pub fn plan_portrait_dialogue<'a>(
    document: &'a [u8],
    key: &str,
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
                if tokens_on_line {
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
