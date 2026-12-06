//! Interactive preview of the first English prologue conversation.

use std::path::Path;

use strawberry_parity::{
    atlas::Sprite,
    dialogue::{
        compile_reveal_page, plan_portrait_dialogue, tokenize_section, DialogueToken, PortraitStep,
        RevealClock, RevealPart,
    },
    font::{BitmapFont, GlyphMetrics},
    room_run::{RoomRun, REFERENCE_DT},
};

use super::{FrameTexture, GameplayAssets, Rect, Renderer, WIDTH};

const TEXT_X: i32 = 18;
const TEXT_Y: i32 = 14;
const TEXT_SCALE: i32 = 5;
const LINE_LIMIT: i32 = (WIDTH - 2 * TEXT_X) * TEXT_SCALE;
const BOX_HEIGHT: i32 = 78;
const EASE_STEP: f32 = REFERENCE_DT / 0.4;

struct Glyph {
    part: usize,
    source: Rect,
    dest: Rect,
    color: [u8; 3],
}

struct Page {
    parts: Vec<RevealPart>,
    glyphs: Vec<Glyph>,
}

enum Step {
    Page(Page),
    Cue { id: u16, silent: bool },
}

pub(super) struct DialogueAssets<'a> {
    texture: FrameTexture<'a>,
    steps: Vec<Step>,
}

impl<'a> DialogueAssets<'a> {
    pub(super) fn load(renderer: &'a Renderer, content: &Path) -> Result<Self, String> {
        let dialog = content.join("Dialog");
        let text = crate::read_limit(
            &dialog.join("english.txt"),
            2 * 1024 * 1024,
            "English dialogue",
        )?;
        if !matches!(
            tokenize_section(&text, "FONT")
                .map_err(|e| e.to_string())?
                .as_slice(),
            [DialogueToken::Text("Renogare,64"), ..]
        ) {
            return Err("unsupported English dialogue font".into());
        }
        let font = crate::read_limit(
            &dialog.join("Fonts/renogare64.fnt"),
            2 * 1024 * 1024,
            "dialogue font",
        )?;
        let font = BitmapFont::from_xml(&font).map_err(|e| e.to_string())?;
        if font.size != 64 || font.line_height != 64 || font.pages().len() != 1 {
            return Err("unsupported English dialogue font layout".into());
        }
        let page_name = font.pages().next().unwrap();
        let key = page_name
            .strip_suffix(".png")
            .filter(|p| *p == "renogare64_0")
            .ok_or("unsupported English dialogue font page")?;
        let dir = content.join("Graphics/Atlases");
        let texture = GameplayAssets::open_named(&dir, "Gui")?.upload(renderer, key, |sprite| {
            sprite.untrimmed_size == font.page_size
                && sprite
                    .draw_offset
                    .into_iter()
                    .zip([sprite.rect.width, sprite.rect.height])
                    .zip(font.page_size)
                    .all(|((start, len), size)| {
                        start >= 0 && start + i32::from(len) <= i32::from(size)
                    })
        })?;
        let plan = plan_portrait_dialogue(&text, "CH0_GRANNY").map_err(|e| e.to_string())?;
        if plan.opening_markup != ["anchor top"] {
            return Err("unsupported prologue dialogue anchor".into());
        }
        let mut moves = 0;
        let mut steps = Vec::new();
        for step in plan.steps {
            steps.push(match step {
                PortraitStep::Page { tokens, .. } => {
                    let parts = compile_reveal_page(&text, &tokens).map_err(|e| e.to_string())?;
                    RevealClock::new(&parts).map_err(|e| e.to_string())?;
                    let glyphs = layout(&font, texture.sprite, &parts)?;
                    Step::Page(Page { parts, glyphs })
                }
                PortraitStep::Cue { id, silent } => {
                    if id < 2 {
                        if id != moves || silent {
                            return Err("unsupported prologue movement cue order".into());
                        }
                        moves += 1;
                    } else if id > 6 {
                        return Err("unknown prologue dialogue cue".into());
                    }
                    Step::Cue { id, silent }
                }
            });
        }
        if moves != 2 {
            return Err("missing prologue movement cues".into());
        }
        Ok(Self { texture, steps })
    }

    pub(super) fn draw(&self, scene: &DialogueScene<'_>) -> Result<(), String> {
        let Some((index, shown)) = scene.visible else {
            return Ok(());
        };
        let Step::Page(page) = &self.steps[index] else {
            return Ok(());
        };
        let slide = -((1.0 - scene.ease) * (BOX_HEIGHT as f32 + 8.0)).round() as i32;
        let renderer = self.texture.renderer;
        renderer.color((65, 53, 87))?;
        renderer.fill(8, 6 + slide, WIDTH - 16, BOX_HEIGHT)?;
        renderer.color((28, 22, 39))?;
        renderer.fill(10, 8 + slide, WIDTH - 20, BOX_HEIGHT - 4)?;
        for glyph in page.glyphs.iter().take_while(|glyph| glyph.part < shown) {
            let [r, g, b] = glyph.color;
            let dest = Rect {
                y: glyph.dest.y + slide,
                ..glyph.dest
            };
            self.texture.draw_region(&glyph.source, &dest, (r, g, b))?;
        }
        if matches!(scene.phase, Phase::Ready { gate } if gate <= 0.0) {
            renderer.color((247, 226, 149))?;
            renderer.fill(WIDTH - 25, BOX_HEIGHT - 6, 6, 3)?;
            renderer.fill(WIDTH - 23, BOX_HEIGHT - 3, 2, 2)?;
        }
        Ok(())
    }
}

/// Map an untrimmed font cell into the uploaded trimmed surface. Spaces and
/// other transparent margins still advance the text cursor.
fn glyph_rect(sprite: Sprite, metric: GlyphMetrics, pen: [i32; 2]) -> Option<(Rect, Rect)> {
    let [x, y, w, h] = metric.rect.map(i32::from);
    let [trim_x, trim_y] = sprite.draw_offset;
    let left = x.max(trim_x);
    let top = y.max(trim_y);
    let right = (x + w).min(trim_x + i32::from(sprite.rect.width));
    let bottom = (y + h).min(trim_y + i32::from(sprite.rect.height));
    if right <= left || bottom <= top {
        return None;
    }
    let source = Rect {
        x: left - trim_x,
        y: top - trim_y,
        w: right - left,
        h: bottom - top,
    };
    let dest = Rect {
        x: TEXT_X + (pen[0] + i32::from(metric.offset[0]) + left - x).div_euclid(TEXT_SCALE),
        y: TEXT_Y + (pen[1] + i32::from(metric.offset[1]) + top - y).div_euclid(TEXT_SCALE),
        w: (source.w + TEXT_SCALE - 1) / TEXT_SCALE,
        h: (source.h + TEXT_SCALE - 1) / TEXT_SCALE,
    };
    Some((source, dest))
}

fn layout(font: &BitmapFont, sprite: Sprite, parts: &[RevealPart]) -> Result<Vec<Glyph>, String> {
    let mut glyphs = Vec::new();
    let mut pen = [0, 0];
    let mut previous = None;
    // Process one whole word before revealing any of its glyphs so already
    // displayed text never jumps when the next character arrives.
    let mut start = 0;
    while start < parts.len() {
        let line = i32::from(font.line_height);
        let (end, word) = match parts[start] {
            RevealPart::LineBreak => {
                pen = [0, pen[1] + line];
                previous = None;
                start += 1;
                continue;
            }
            RevealPart::Glyph { character, .. } if character.is_whitespace() => (start + 1, false),
            _ => (parts[start..].iter().position(|p| {
                matches!(p, RevealPart::LineBreak) ||
                    matches!(p, RevealPart::Glyph { character, .. } if character.is_whitespace())
            }).map_or(parts.len(), |i| start + i), true),
        };
        let text: String = parts[start..end]
            .iter()
            .filter_map(|p| match *p {
                RevealPart::Glyph { character, .. } => Some(character),
                _ => None,
            })
            .collect();
        if word
            && pen[0] != 0
            && i64::from(pen[0]) + i64::from(font.measure(&text)[0]) > i64::from(LINE_LIMIT)
        {
            pen = [0, pen[1] + line];
            previous = None;
        }
        for (i, part) in parts[start..end].iter().enumerate() {
            let RevealPart::Glyph {
                character, color, ..
            } = *part
            else {
                continue;
            };
            let metric = font
                .glyph(character)
                .ok_or("missing English dialogue glyph")?;
            let advance = i32::from(metric.advance);
            if advance > LINE_LIMIT || metric.page != 0 {
                return Err("unsupported English dialogue glyph metrics".into());
            }
            if character.is_whitespace() && pen[0] == 0 {
                continue;
            }
            let kern = previous.map_or(0, |p| i32::from(font.kerning(p, character)));
            if pen[0] + kern + advance > LINE_LIMIT {
                pen = [0, pen[1] + line];
                if character.is_whitespace() {
                    previous = None;
                    continue;
                }
            } else {
                pen[0] = (pen[0] + kern).max(0);
            }
            if let Some((source, dest)) = glyph_rect(sprite, metric, pen) {
                if dest.x < 10
                    || dest.y < 8
                    || dest.x + dest.w > WIDTH - 10
                    || dest.y + dest.h > BOX_HEIGHT - 9
                {
                    return Err("English dialogue does not fit preview textbox".into());
                }
                glyphs.push(Glyph {
                    part: start + i,
                    source,
                    dest,
                    color: color.unwrap_or([249, 246, 255]),
                });
            }
            pen[0] += advance;
            previous = Some(character);
        }
        start = end;
    }
    Ok(glyphs)
}

enum Phase<'a> {
    Next,
    Reveal(RevealClock<'a>),
    Ready { gate: f32 },
    Closing,
    Walking,
    Finished,
}

pub(super) struct DialogueScene<'a> {
    steps: &'a [Step],
    index: usize,
    phase: Phase<'a>,
    visible: Option<(usize, usize)>,
    ease: f32,
}

impl<'a> DialogueScene<'a> {
    pub(super) fn new(assets: &'a DialogueAssets<'_>) -> Self {
        Self {
            steps: &assets.steps,
            index: 0,
            phase: Phase::Next,
            visible: None,
            ease: 0.0,
        }
    }

    pub(super) fn advance(&mut self, room: &mut RoomRun, confirm: bool) -> Result<(), String> {
        if !room.story_locked() {
            return Ok(());
        }
        self.phase = match std::mem::replace(&mut self.phase, Phase::Next) {
            Phase::Next => self.next_step(room)?,
            Phase::Reveal(mut clock) => {
                if self.ease < 1.0 {
                    self.ease = (self.ease + EASE_STEP).min(1.0);
                    Phase::Reveal(clock)
                } else {
                    let frame = clock.advance(REFERENCE_DT);
                    self.visible = Some((self.index, frame.parts_processed));
                    if frame.complete {
                        Phase::Ready { gate: 0.1 }
                    } else {
                        Phase::Reveal(clock)
                    }
                }
            }
            Phase::Ready { gate } if gate > 0.0 => Phase::Ready {
                gate: gate - REFERENCE_DT,
            },
            Phase::Ready { .. } if confirm => {
                self.index += 1;
                self.next_step(room)?
            }
            Phase::Closing => {
                self.ease = (self.ease - EASE_STEP).max(0.0);
                if self.ease == 0.0 {
                    self.visible = None;
                    self.next_step(room)?
                } else {
                    Phase::Closing
                }
            }
            Phase::Walking if !room.story_walking() => self.next_step(room)?,
            other => other,
        };
        Ok(())
    }

    fn next_step(&mut self, room: &mut RoomRun) -> Result<Phase<'a>, String> {
        loop {
            match self.steps.get(self.index) {
                Some(Step::Page(page)) => {
                    self.visible = Some((self.index, 0));
                    return RevealClock::new(&page.parts)
                        .map(Phase::Reveal)
                        .map_err(|e| e.to_string());
                }
                Some(Step::Cue { silent: false, .. }) | None if self.ease > 0.0 => {
                    return Ok(Phase::Closing);
                }
                Some(Step::Cue {
                    id: id @ (0 | 1), ..
                }) => {
                    if !room.story_walk_cue(*id as u8) {
                        return Err("prologue dialogue could not start movement cue".into());
                    }
                    self.index += 1;
                    return Ok(Phase::Walking);
                }
                // Effects and zoom/pan cues are not reproduced in this viewport.
                Some(Step::Cue { .. }) => self.index += 1,
                None => {
                    if !room.story_finish() {
                        return Err("prologue dialogue could not restore movement".into());
                    }
                    return Ok(Phase::Finished);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use strawberry_parity::atlas::SpriteRect;

    #[test]
    fn glyph_crops_to_trim_and_offsets_destination() {
        let sprite = Sprite {
            page: 0,
            rect: SpriteRect {
                x: 90,
                y: 80,
                width: 40,
                height: 40,
            },
            draw_offset: [10, 20],
            untrimmed_size: [100, 100],
        };
        let metric = GlyphMetrics {
            rect: [5, 15, 20, 20],
            offset: [0, 0],
            advance: 20,
            page: 0,
        };
        let (src, dst) = glyph_rect(sprite, metric, [0, 0]).unwrap();
        assert_eq!((src.x, src.y, src.w, src.h), (0, 0, 15, 15));
        assert_eq!((dst.x, dst.y, dst.w, dst.h), (TEXT_X + 1, TEXT_Y + 1, 3, 3));
        assert!(glyph_rect(
            sprite,
            GlyphMetrics {
                rect: [1, 1, 1, 1],
                ..metric
            },
            [0, 0]
        )
        .is_none());
    }
}
