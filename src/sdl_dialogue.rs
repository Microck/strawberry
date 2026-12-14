//! Interactive preview of the first English prologue conversation.

use std::{
    collections::{btree_map::Entry, BTreeMap},
    path::Path,
};

use strawberry_parity::{
    atlas::{Atlas, Sprite, Texture},
    dialogue::{
        compile_reveal_page, plan_portrait_dialogue, plan_portrait_dialogue_with_silent_cues,
        tokenize_section, DialogueToken, PortraitStep, RevealClock, RevealPart,
    },
    font::{BitmapFont, GlyphMetrics},
    movement::Direction,
    room_run::{RoomRun, REFERENCE_DT},
};

use super::{FrameTexture, GameplayAssets, Rect, Renderer, HEIGHT, WIDTH};

// The local GUI uses a 1920 × 1080 layout; the debug viewport is 320 × 180.
const HUD_SCALE: f32 = 6.0;
const BOX_MARGIN: f32 = 116.0;
const BOX_WIDTH: f32 = 1688.0;
const BOX_HEIGHT: f32 = 272.0;
const BOX_TOP: f32 = BOX_MARGIN / 2.0;
const PORTRAIT_SIZE: f32 = 240.0;
const PORTRAIT_PAD: f32 = 16.0;
const TEXT_LINE_HEIGHT: i32 = 63;
const TEXT_LINES: i32 = 3;
const TEXT_PAD: f32 = (BOX_HEIGHT - (TEXT_LINE_HEIGHT * TEXT_LINES) as f32) / 2.0;
const LINE_LIMIT: i32 = (BOX_WIDTH - TEXT_PAD * 2.0 - PORTRAIT_SIZE - 2.0 * PORTRAIT_PAD) as i32;
const EASE_STEP: f32 = REFERENCE_DT / 0.4;

// Natural waits measured with each page left to reveal before the next
// confirm. An early confirm completes the current reveal, never that page.
const TEMPLE_BADELINE_READY: [u8; 5] = [88, 31, 106, 49, 108];
// This conversation's first speaker change opens the next text after its
// portrait handoff. Confirms during that lead do not carry into the page.
const TEMPLE_BADELINE_SPEAKER_CHANGE: usize = 2;
const TEMPLE_BADELINE_SPEAKER_LEAD: u8 = 51;

fn temple_badeline_reveal_done(page: usize, remaining: u8, confirm: bool) -> bool {
    remaining == 1
        || (confirm
            && (page != TEMPLE_BADELINE_SPEAKER_CHANGE
                || TEMPLE_BADELINE_READY[TEMPLE_BADELINE_SPEAKER_CHANGE] - remaining + 1
                    >= TEMPLE_BADELINE_SPEAKER_LEAD))
}
const TEMPLE_BADELINE_CLOSE: u8 = 26;
const SECOND_BADELINE_READY: [u8; 11] = [91, 103, 67, 128, 56, 44, 80, 98, 94, 92, 76];
const SECOND_BADELINE_CLOSE: u8 = 25;
// These are input updates, one after each observed post-update canSkip cue.
const SECOND_BADELINE_SKIP: [u8; 11] = [26, 51, 3, 3, 3, 3, 51, 51, 3, 3, 3];

const THIRD_BADELINE_READY: [u8; 8] = [73, 103, 120, 101, 73, 206, 112, 72];
// Pages 2, 5 and 6 inherit a transient canSkip value from the prior
// speaker. They do not accept reveal input until the new portrait opens.
const THIRD_BADELINE_SKIP: [u8; 8] = [26, 3, 51, 3, 3, 51, 51, 1];
const THIRD_BADELINE_CLOSE: u8 = 25;

fn third_badeline_can_skip(page: usize, remaining: u8) -> bool {
    THIRD_BADELINE_READY[page] - remaining + 1 >= THIRD_BADELINE_SKIP[page]
}

const FOURTH_BADELINE_READY: [u8; 13] = [108, 110, 103, 67, 42, 133, 93, 58, 73, 128, 80, 211, 60];
const FOURTH_BADELINE_SKIP: [u8; 13] = [26, 51, 51, 1, 1, 51, 1, 3, 51, 51, 51, 159, 1];
const FOURTH_BADELINE_CLOSE: u8 = 25;
const FOURTH_DEPARTURE_PAGE: usize = 11;
const FOURTH_DEPARTURE_AGE: u8 = 25;

fn fourth_badeline_age(page: usize, remaining: u8) -> u8 {
    FOURTH_BADELINE_READY[page] - remaining + 1
}

fn temple_badeline_waits(kind: DialogueKind) -> Option<&'static [u8]> {
    match kind {
        DialogueKind::TempleBadeline => Some(&TEMPLE_BADELINE_READY),
        DialogueKind::TempleBadelineSecond => Some(&SECOND_BADELINE_READY),
        DialogueKind::TempleBadelineThird => Some(&THIRD_BADELINE_READY),
        DialogueKind::TempleBadelineFourth => Some(&FOURTH_BADELINE_READY),
        _ => None,
    }
}

fn second_badeline_can_skip(page: usize, remaining: u8) -> bool {
    SECOND_BADELINE_READY[page] - remaining + 1 >= SECOND_BADELINE_SKIP[page]
}

fn second_badeline_reveal_tick(page: usize, remaining: u8, confirm: bool) -> u8 {
    // At the closing edge of a speaker change a confirm advances the
    // opening sequence by one extra update, but does not finish the reveal.
    let age = SECOND_BADELINE_READY[page] - remaining + 1;
    if confirm && age == 25 && matches!(page, 1 | 6 | 7) {
        2
    } else {
        1
    }
}

fn finish_temple_badeline(room: &mut RoomRun, kind: DialogueKind) -> bool {
    match kind {
        DialogueKind::TempleBadeline => room.finish_temple_badeline_intro_dialogue(),
        DialogueKind::TempleBadelineSecond => room.finish_temple_badeline_second_dialogue(),
        DialogueKind::TempleBadelineThird => room.finish_temple_badeline_third_dialogue(),
        DialogueKind::TempleBadelineFourth => room.finish_temple_badeline_fourth_dialogue(),
        _ => false,
    }
}

struct Glyph {
    part: usize,
    source: Rect,
    dest: Rect,
    color: [u8; 3],
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Speaker {
    Madeline,
    Granny,
    Oshiro,
    Theo,
    TheoMirror,
    Badeline,
    MadelinePhone,
    ExPhone,
    MomPhone,
}

impl Speaker {
    fn directory(self) -> &'static str {
        match self {
            Self::Madeline | Self::MadelinePhone => "madeline",
            Self::Granny => "granny",
            Self::Oshiro => "oshiro",
            Self::Theo | Self::TheoMirror => "theo",
            Self::Badeline => "badeline",
            Self::ExPhone | Self::MomPhone => "default",
        }
    }

    fn portraits(self) -> &'static str {
        match self {
            Self::Badeline => "ghost",
            Self::TheoMirror => "theomirror",
            Self::MadelinePhone => "madelineph",
            Self::ExPhone => "exph",
            Self::MomPhone => "momph",
            _ => self.directory(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Left,
    Right,
}

fn portrait_tag(tag: &str) -> Result<(Speaker, Side, &str, bool), String> {
    let bad = "unsupported dialogue portrait tag";
    let mut fields = tag.split_ascii_whitespace();
    let speaker = match fields.next() {
        Some("MADELINE") => Speaker::Madeline,
        Some("GRANNY") => Speaker::Granny,
        Some("OSHIRO") => Speaker::Oshiro,
        Some("THEO") => Speaker::Theo,
        Some("THEO_MIRROR") => Speaker::TheoMirror,
        Some("BADELINE") => Speaker::Badeline,
        Some("MADELINE_PHONE") => Speaker::MadelinePhone,
        Some("EX_PHONE") => Speaker::ExPhone,
        Some("MOM_PHONE") => Speaker::MomPhone,
        _ => return Err(bad.into()),
    };
    let side = match fields.next() {
        Some("left") => Side::Left,
        Some("right") => Side::Right,
        _ => return Err(bad.into()),
    };
    let expression = fields
        .next()
        .filter(|v| !v.is_empty() && v.len() <= 24 && v.bytes().all(|c| c.is_ascii_alphanumeric()))
        .ok_or(bad)?;
    let flip = match fields.next() {
        None => false,
        Some("flip") if fields.next().is_none() => true,
        _ => return Err(bad.into()),
    };
    Ok((speaker, side, expression, flip))
}

struct Page {
    speaker: Speaker,
    side: Side,
    flip: bool,
    portrait: String,
    parts: Vec<RevealPart>,
    glyphs: Vec<Glyph>,
}

enum Step {
    Page(Page),
    Cue { id: u16, silent: bool },
}

pub(super) struct DialogueAssets<'a> {
    texture: FrameTexture<'a>,
    button: FrameTexture<'a>,
    skins: BTreeMap<Speaker, FrameTexture<'a>>,
    portraits: BTreeMap<String, FrameTexture<'a>>,
    end_card: Vec<Glyph>,
    steps: Vec<Step>,
    align_bottom: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum DialogueKind {
    Prologue,
    Campfire,
    Badeline,
    DreamPhone,
    AwakePhone,
    Lobby,
    ResortHallway(u8),
    HugeMess(u8),
    ResortSuite,
    ResortRooftop,
    ResortEnding,
    ResortFarewell,
    MirrorEntrance,
    MirrorPhone,
    MirrorTheo,
    TempleBadeline,
    TempleBadelineSecond,
    TempleBadelineThird,
    TempleBadelineFourth,
    EpilogueCabin,
    Gravestone,
}

fn cabin_local_key(binding: &[u8]) -> Option<&str> {
    let value = std::str::from_utf8(binding).ok()?;
    let key = value
        .strip_prefix("strawberry-epilogue-continuation-v1\nenglish\n")?
        .strip_suffix('\n')?;
    (!key.is_empty()
        && key.len() <= 128
        && key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
        && !key.eq_ignore_ascii_case("EP_CABIN"))
    .then_some(key)
}

type CabinPortraitPage<'a> = (&'a str, Vec<DialogueToken<'a>>);

fn cabin_local_pages<'a>(text: &'a [u8], binding: &[u8]) -> Option<[CabinPortraitPage<'a>; 2]> {
    let plan = plan_portrait_dialogue(text, cabin_local_key(binding)?).ok()?;
    if !matches!(plan.opening_markup.as_slice(), [] | ["anchor top"]) {
        return None;
    }
    let pages: [PortraitStep<'_>; 2] = plan.steps.try_into().ok()?;
    let [PortraitStep::Page {
        portrait: first,
        tokens: first_tokens,
    }, PortraitStep::Page {
        portrait: second,
        tokens: second_tokens,
    }] = pages
    else {
        return None;
    };
    Some([(first, first_tokens), (second, second_tokens)])
}

fn english_dialogue(content: &Path) -> Result<Vec<u8>, String> {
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
    Ok(text)
}

#[path = "ridge_first_page.rs"]
pub(super) mod ridge_first_page;

fn dialogue_font(bytes: &[u8]) -> Result<BitmapFont, String> {
    let font = BitmapFont::from_xml(bytes).map_err(|e| e.to_string())?;
    if font.size != 64 || font.line_height != 64 || font.pages().len() != 1 {
        return Err("unsupported English dialogue font layout".into());
    }
    if font.pages().next() != Some("renogare64_0.png") {
        return Err("unsupported English dialogue font page".into());
    }
    Ok(font)
}

fn font_sprite_matches(font: &BitmapFont, sprite: Sprite) -> bool {
    sprite.untrimmed_size == font.page_size
        && sprite
            .draw_offset
            .into_iter()
            .zip([sprite.rect.width, sprite.rect.height])
            .zip(font.page_size)
            .all(|((start, len), size)| start >= 0 && start + i32::from(len) <= i32::from(size))
}

fn load_font<'a>(
    renderer: &'a Renderer,
    content: &Path,
    gui: &mut GameplayAssets<'_>,
) -> Result<(BitmapFont, FrameTexture<'a>), String> {
    let dialog = content.join("Dialog");
    let bytes = crate::read_limit(
        &dialog.join("Fonts/renogare64.fnt"),
        2 * 1024 * 1024,
        "dialogue font",
    )?;
    let font = dialogue_font(&bytes)?;
    let texture = gui.upload(renderer, "renogare64_0", |sprite| {
        font_sprite_matches(&font, sprite)
    })?;
    Ok((font, texture))
}

pub(super) struct LocalResultsHeading<'a> {
    texture: FrameTexture<'a>,
    glyphs: Vec<Glyph>,
}

impl<'a> LocalResultsHeading<'a> {
    pub(super) fn load(renderer: &'a Renderer, content: &Path) -> Result<Self, String> {
        let text = english_dialogue(content)?;
        let dir = content.join("Graphics/Atlases");
        let mut gui = GameplayAssets::open_named(&dir, "Gui")?;
        let (font, texture) = load_font(renderer, content, &mut gui)?;
        let glyphs = layout_end_card(&font, texture.sprite, &text, "AREACOMPLETE_NORMAL")?;
        Ok(Self { texture, glyphs })
    }

    pub(super) fn draw(&self, x: f32, y: f32, ticks: u16) -> Result<(), String> {
        draw_results_heading(&self.texture, &self.glyphs, x, y, ticks)
    }
}

fn draw_results_heading(
    texture: &FrameTexture<'_>,
    glyphs: &[Glyph],
    x: f32,
    y: f32,
    ticks: u16,
) -> Result<(), String> {
    let scale = 1.65;
    for (i, glyph) in glyphs.iter().enumerate() {
        if usize::from(ticks) < i * 2 {
            continue;
        }
        let age = usize::from(ticks) - i * 2;
        let rise = (12_usize.saturating_sub(age) as f32) * 3.0;
        let at = [
            x + glyph.dest.x as f32 * scale,
            y + glyph.dest.y as f32 * scale + rise,
        ];
        let size = [glyph.dest.w as f32 * scale, glyph.dest.h as f32 * scale];
        let shadow = hud_rect([at[0] + 4.0, at[1] + 7.0], size);
        texture.draw_region(&glyph.source, &shadow, (26, 19, 34))?;
        texture.draw_region(&glyph.source, &hud_rect(at, size), (255, 247, 234))?;
    }
    Ok(())
}

impl<'a> DialogueAssets<'a> {
    pub(super) fn load(
        renderer: &'a Renderer,
        content: &Path,
        kind: DialogueKind,
    ) -> Result<Self, String> {
        let text = english_dialogue(content)?;
        let dir = content.join("Graphics/Atlases");
        let mut gui = GameplayAssets::open_named(&dir, "Gui")?;
        let (font, texture) = load_font(renderer, content, &mut gui)?;
        let key = match kind {
            DialogueKind::Prologue => "CH0_GRANNY",
            DialogueKind::Campfire => "CH1_END",
            DialogueKind::Badeline => "CH2_BADELINE_INTRO",
            DialogueKind::DreamPhone => "CH2_DREAM_PHONECALL",
            DialogueKind::AwakePhone => "CH2_END_PHONECALL",
            DialogueKind::Lobby => "CH3_OSHIRO_FRONT_DESK",
            DialogueKind::ResortHallway(0) => "CH3_OSHIRO_HALLWAY_A",
            DialogueKind::ResortHallway(1) => "CH3_OSHIRO_HALLWAY_B",
            DialogueKind::ResortHallway(_) => return Err("unsupported hallway scene".into()),
            DialogueKind::HugeMess(0) => "CH3_OSHIRO_CLUTTER0",
            DialogueKind::HugeMess(1) => "CH3_OSHIRO_CLUTTER1",
            DialogueKind::HugeMess(2) => "CH3_OSHIRO_CLUTTER2",
            DialogueKind::HugeMess(3) => "CH3_OSHIRO_CLUTTER_ENDING",
            DialogueKind::HugeMess(_) => return Err("unsupported Huge Mess chapter state".into()),
            DialogueKind::ResortSuite => "CH3_OSHIRO_SUITE",
            DialogueKind::ResortRooftop => "CH3_OSHIRO_START_CHASE",
            DialogueKind::ResortEnding => "CH3_OSHIRO_CHASE_END",
            DialogueKind::ResortFarewell => "CH3_ENDING",
            DialogueKind::MirrorEntrance => "CH5_ENTRANCE",
            DialogueKind::MirrorPhone => "CH5_PHONE",
            DialogueKind::MirrorTheo => "CH5_THEO_MIRROR",
            DialogueKind::TempleBadeline => "CH5_SHADOW_MADDY_0",
            DialogueKind::TempleBadelineSecond => "CH5_SHADOW_MADDY_1",
            DialogueKind::TempleBadelineThird => "CH5_SHADOW_MADDY_2",
            DialogueKind::TempleBadelineFourth => "CH5_SHADOW_MADDY_3",
            DialogueKind::EpilogueCabin => "EP_CABIN",
            DialogueKind::Gravestone => "CH9_GRAVESTONE",
        };
        let plan = if kind == DialogueKind::ResortSuite {
            plan_portrait_dialogue_with_silent_cues(&text, key)
        } else {
            plan_portrait_dialogue(&text, key)
        }
        .map_err(|e| e.to_string())?;
        let expected_anchor: &[&str] = if matches!(
            kind,
            DialogueKind::Prologue | DialogueKind::Badeline | DialogueKind::ResortEnding
        ) {
            &["anchor top"]
        } else if matches!(kind, DialogueKind::HugeMess(3) | DialogueKind::ResortSuite) {
            &["anchor bottom"]
        } else {
            &[]
        };
        if plan.opening_markup != expected_anchor {
            return Err("unsupported dialogue anchor".into());
        }
        let button = gui.upload(renderer, "textboxbutton", |sprite| {
            sprite.untrimmed_size == [40, 40]
        })?;
        let portrait_atlas = Atlas::decode(&crate::read_limit(
            &dir.join("Portraits.meta"),
            4 * 1024 * 1024,
            "portrait atlas metadata",
        )?)
        .map_err(|e| e.to_string())?;
        if portrait_atlas.page_stems != ["Portraits"] {
            return Err("unsupported portrait atlas layout".into());
        }
        let portrait_dir = dir.join("Portraits");
        let mut moves = 0;
        let mut steps = Vec::new();
        let mut portraits = BTreeMap::new();
        let mut skins = BTreeMap::new();
        let mut compile_page =
            |portrait: &str, tokens: &[DialogueToken<'_>]| -> Result<Page, String> {
                let (speaker, side, expression, flip) = portrait_tag(portrait)?;
                let parts = compile_reveal_page(&text, tokens).map_err(|e| e.to_string())?;
                RevealClock::new(&parts).map_err(|e| e.to_string())?;
                let glyphs = layout(&font, texture.sprite, &parts)?;
                let directory = speaker.directory();
                let wide = speaker == Speaker::Badeline && expression == "serious";
                let (expression, frame) = match (speaker, expression) {
                    (Speaker::Madeline, "determinedclosed") => ("determined", "07"),
                    (_, expression) if wide => (expression, "13"),
                    (_, expression) => (expression, "00"),
                };
                let portrait = format!("{}/{expression}{frame}", speaker.portraits());
                if let Entry::Vacant(slot) = portraits.entry(portrait.clone()) {
                    slot.insert(upload_portrait(
                        renderer,
                        &portrait_atlas,
                        &portrait_dir,
                        &portrait,
                        if wide { [640, 640] } else { [160, 160] },
                    )?);
                }
                if let Entry::Vacant(slot) = skins.entry(speaker) {
                    slot.insert(upload_portrait(
                        renderer,
                        &portrait_atlas,
                        &portrait_dir,
                        &format!("textbox/{directory}"),
                        if directory == "default" {
                            [1688, 272]
                        } else {
                            [1800, 400]
                        },
                    )?);
                }
                Ok(Page {
                    speaker,
                    side,
                    flip,
                    portrait,
                    parts,
                    glyphs,
                })
            };
        for step in plan
            .steps
            .into_iter()
            .take(if kind == DialogueKind::EpilogueCabin {
                CABIN_LAST_PAGE + 1 + CABIN_MARKERS.len()
            } else {
                usize::MAX
            })
        {
            if let (DialogueKind::EpilogueCabin, PortraitStep::Cue { id, silent }) = (kind, &step) {
                if !cabin_marker_matches(moves, steps.len(), *id, *silent) {
                    return Err("unsupported Epilogue cabin cue order".into());
                }
                moves += 1;
                continue;
            }
            // The authored command follows page index 10. The measured
            // dispatch happens after page index 11 begins.
            if let (DialogueKind::TempleBadelineFourth, PortraitStep::Cue { id, silent }) =
                (kind, &step)
            {
                if *id != 0 || *silent || moves != 0 || steps.len() != FOURTH_DEPARTURE_PAGE {
                    return Err("unsupported fourth Temple Badeline departure cue".into());
                }
                moves += 1;
                continue;
            }
            steps.push(match step {
                PortraitStep::Page { portrait, tokens } => {
                    Step::Page(compile_page(portrait, &tokens)?)
                }
                PortraitStep::Cue { id, silent } => {
                    match kind {
                        DialogueKind::Campfire => {
                            if id != 0 || moves != 0 || silent {
                                return Err("unsupported campfire dialogue cue".into());
                            }
                            moves += 1;
                        }
                        DialogueKind::Prologue if id < 2 => {
                            if id != moves || silent {
                                return Err("unsupported prologue movement cue order".into());
                            }
                            moves += 1;
                        }
                        DialogueKind::Prologue if id > 6 => {
                            return Err("unknown prologue dialogue cue".into())
                        }
                        DialogueKind::DreamPhone
                        | DialogueKind::Lobby
                        | DialogueKind::ResortEnding
                        | DialogueKind::ResortFarewell => {
                            if id != 0 || moves != 0 || silent {
                                return Err("unsupported single-scene cue".into());
                            }
                            moves += 1;
                        }
                        DialogueKind::HugeMess(index) => {
                            if index != 0
                                || [1, 2, 0].get(usize::from(moves)) != Some(&id)
                                || silent
                            {
                                return Err("unsupported Huge Mess dialogue cue".into());
                            }
                            moves += 1;
                        }
                        DialogueKind::AwakePhone
                        | DialogueKind::ResortHallway(_)
                        | DialogueKind::MirrorTheo
                        | DialogueKind::TempleBadeline
                        | DialogueKind::TempleBadelineSecond
                        | DialogueKind::TempleBadelineThird
                        | DialogueKind::EpilogueCabin => {
                            return Err("unexpected dialogue cue".into())
                        }
                        DialogueKind::Gravestone => {
                            if [(4, 0, true), (7, 1, false), (11, 2, false)].get(usize::from(moves))
                                != Some(&(steps.len(), id, silent))
                            {
                                return Err("unsupported Farewell gravestone cue".into());
                            }
                            moves += 1;
                        }
                        DialogueKind::ResortSuite => {
                            if [
                                (3, false),
                                (0, false),
                                (1, false),
                                (6, true),
                                (4, false),
                                (5, true),
                                (2, false),
                            ]
                            .get(usize::from(moves))
                                != Some(&(id, silent))
                            {
                                return Err("unsupported Resort suite cue".into());
                            }
                            moves += 1;
                        }
                        DialogueKind::ResortRooftop => {
                            if id > 3 || id != moves || silent {
                                return Err("unsupported rooftop dialogue cue".into());
                            }
                            moves += 1;
                        }
                        DialogueKind::MirrorPhone => {
                            if id != moves || id > 1 || silent {
                                return Err("unsupported Mirror Temple phone cue".into());
                            }
                            moves += 1;
                        }
                        DialogueKind::MirrorEntrance => {
                            if RoomRun::MIRROR_ENTRANCE_CUES.get(usize::from(moves)) != Some(&id)
                                || silent
                            {
                                return Err("unsupported Mirror Temple entrance cue".into());
                            }
                            moves += 1;
                        }
                        DialogueKind::Badeline => {
                            if id > 3 || id != moves || silent {
                                return Err("unsupported Old Site dialogue cue".into());
                            }
                            moves += 1;
                        }
                        _ => {}
                    }
                    Step::Cue { id, silent }
                }
            });
        }
        let (expected_cues, end_key) = match kind {
            DialogueKind::Prologue => (2, Some("CH0_END")),
            DialogueKind::Campfire => (1, Some("AREACOMPLETE_NORMAL")),
            DialogueKind::Badeline | DialogueKind::ResortRooftop => (4, None),
            DialogueKind::MirrorEntrance => (RoomRun::MIRROR_ENTRANCE_CUES.len() as u16, None),
            DialogueKind::MirrorPhone => (2, None),
            DialogueKind::DreamPhone | DialogueKind::Lobby | DialogueKind::ResortEnding => {
                (1, None)
            }
            DialogueKind::ResortFarewell => (1, Some("AREACOMPLETE_NORMAL")),
            DialogueKind::AwakePhone
            | DialogueKind::ResortHallway(_)
            | DialogueKind::MirrorTheo
            | DialogueKind::TempleBadeline
            | DialogueKind::TempleBadelineSecond
            | DialogueKind::TempleBadelineThird => (0, None),
            DialogueKind::EpilogueCabin => (CABIN_MARKERS.len() as u16, None),
            DialogueKind::HugeMess(0) => (3, None),
            DialogueKind::ResortSuite => (7, None),
            DialogueKind::Gravestone => (3, None),
            DialogueKind::TempleBadelineFourth => (1, None),
            DialogueKind::HugeMess(_) => (0, None),
        };
        if temple_badeline_waits(kind).is_some_and(|waits| steps.len() != waits.len()) {
            return Err("unsupported Temple Badeline dialogue page count".into());
        }
        if kind == DialogueKind::EpilogueCabin
            && !matches!(
                steps.get(..=12),
                Some([
                    Step::Page(Page {
                        speaker: Speaker::Granny,
                        side: Side::Right,
                        ..
                    }),
                    Step::Page(Page {
                        speaker: Speaker::Theo,
                        side: Side::Right,
                        ..
                    }),
                    ..,
                    Step::Page(Page {
                        speaker: Speaker::Oshiro,
                        side: Side::Left,
                        ..
                    })
                ])
            )
        {
            return Err("unsupported Epilogue cabin opening pages".into());
        }
        if kind == DialogueKind::EpilogueCabin && steps.len() != CABIN_LAST_PAGE + 1 {
            return Err("unsupported Epilogue cabin preview length".into());
        }
        if kind == DialogueKind::Gravestone && steps.len() != 18 {
            return Err("unsupported Farewell gravestone page count".into());
        }
        if moves != expected_cues {
            return Err("missing authored dialogue cues".into());
        }
        if kind == DialogueKind::EpilogueCabin {
            // Optional install-local data must never change or fail the first scene.
            if let Some([(first, first_tokens), (second, second_tokens)]) =
                std::env::var_os("STRAWBERRY_EPILOGUE_LOCAL_BINDING")
                    .and_then(|path| {
                        let path = Path::new(&path);
                        std::fs::symlink_metadata(path)
                            .ok()?
                            .is_file()
                            .then_some(())?;
                        crate::read_limit(path, 180, "local binding").ok()
                    })
                    .as_deref()
                    .and_then(|binding| cabin_local_pages(&text, binding))
            {
                if let Ok(page) = compile_page(first, &first_tokens) {
                    steps.push(Step::Page(page));
                    // Unsupported second-page artwork or layout cannot remove a valid first page.
                    if let Ok(page) = compile_page(second, &second_tokens) {
                        steps.push(Step::Page(page));
                    }
                }
            }
        }
        let end_card = end_key
            .map(|key| layout_end_card(&font, texture.sprite, &text, key))
            .transpose()?
            .unwrap_or_default();
        Ok(Self {
            texture,
            button,
            skins,
            portraits,
            end_card,
            steps,
            align_bottom: matches!(kind, DialogueKind::HugeMess(3) | DialogueKind::ResortSuite),
        })
    }

    pub(super) fn draw_results_heading(&self, x: f32, y: f32, ticks: u16) -> Result<(), String> {
        draw_results_heading(&self.texture, &self.end_card, x, y, ticks)
    }

    /// Draw the local two-line end card. The world snow, title fanfare and
    /// scene transition are separate from this preview overlay.
    pub(super) fn draw_end_card(&self, rise: f32, fade: f32) -> Result<(), String> {
        let renderer = self.texture.renderer;
        let remaining = 1.0 - fade;
        let [r, g, b] = [17.0, 20.0, 32.0].map(|c| (c * remaining).round() as u8);
        renderer.color((r, g, b))?;
        renderer.fill(0, 0, WIDTH, super::HEIGHT)?;
        let center_y = 1080.0 - 540.0 * cube_in_out(rise);
        let shade = (255.0 * remaining).round() as u8;
        for glyph in &self.end_card {
            let rect = hud_rect(
                [960.0 + glyph.dest.x as f32, center_y + glyph.dest.y as f32],
                [glyph.dest.w as f32, glyph.dest.h as f32],
            );
            self.texture
                .draw_region(&glyph.source, &rect, (shade, shade, shade))?;
        }
        Ok(())
    }

    pub(super) fn draw(&self, scene: &DialogueScene<'_>) -> Result<(), String> {
        let Some((index, shown)) = scene.visible else {
            return Ok(());
        };
        let Step::Page(page) = &self.steps[index] else {
            return Ok(());
        };
        let ease = cube_in_out(scene.ease);
        if ease < 0.05 {
            return Ok(());
        }
        let right = page.side == Side::Right;
        let anchor = if self.align_bottom {
            HEIGHT as f32 * HUD_SCALE - BOX_HEIGHT - BOX_TOP
        } else {
            BOX_TOP
        };
        let top = anchor + (BOX_HEIGHT * 0.5 * (1.0 - ease)).floor();
        let center = [
            WIDTH as f32 * HUD_SCALE / 2.0,
            top + BOX_HEIGHT * ease * 0.5,
        ];
        let skin = &self.skins[&page.speaker];
        let skin_rect = trimmed_rect(skin.sprite, center, [1.0, ease], false);
        skin.draw_scaled(&skin_rect, false)?;
        let portrait = &self.portraits[&page.portrait];
        let offset = PORTRAIT_PAD + PORTRAIT_SIZE * 0.5;
        let x = BOX_MARGIN + if right { BOX_WIDTH - offset } else { offset };
        let portrait_scale = [
            PORTRAIT_SIZE / 160.0 * 0.9,
            ((BOX_HEIGHT * ease - 2.0 * PORTRAIT_PAD) / 160.0 * 0.9).max(0.0),
        ];
        if portrait_scale[1] > 0.05 {
            let flip = right ^ page.flip;
            let rect = trimmed_rect(portrait.sprite, [x, center[1]], portrait_scale, flip);
            portrait.draw_scaled(&rect, flip)?;
        }
        let text_x = BOX_MARGIN
            + if right {
                0.0
            } else {
                PORTRAIT_SIZE + PORTRAIT_PAD
            };
        let text_x = text_x + TEXT_PAD;
        let text_y = center[1] - (TEXT_LINE_HEIGHT * TEXT_LINES) as f32 * ease * 0.5;
        let marker_ready = matches!(scene.phase, Phase::Ready { gate } if gate <= 0.0)
            || matches!(scene.phase, Phase::CabinContinuationReady(_));
        let marker_right = BOX_MARGIN + BOX_WIDTH
            - if right {
                PORTRAIT_SIZE + PORTRAIT_PAD
            } else {
                0.0
            };
        let marker_rect = |pad| {
            trimmed_rect(
                self.button.sprite,
                [marker_right - pad, top + BOX_HEIGHT - 40.0],
                [1.0, 1.0],
                false,
            )
        };
        let mut marker = marker_ready.then(|| marker_rect(48.0));
        for glyph in page.glyphs.iter().take_while(|glyph| glyph.part < shown) {
            let [r, g, b] = glyph.color;
            let rect = hud_rect(
                [
                    text_x + glyph.dest.x as f32,
                    text_y + glyph.dest.y as f32 * ease,
                ],
                [glyph.dest.w as f32, glyph.dest.h as f32 * ease],
            );
            // Full-width third lines can intersect the normal confirm marker.
            // Keep the ordinary spot unless a visible glyph needs those pixels.
            // The adjacent gutter starts beyond the maximum layout ink bounds
            // on either portrait side, including the allowed glyph overhang.
            if marker.is_some_and(|m| {
                m.x < rect.x + rect.w
                    && rect.x < m.x + m.w
                    && m.y < rect.y + rect.h
                    && rect.y < m.y + m.h
            }) {
                marker = Some(marker_rect(
                    f32::from(self.button.sprite.untrimmed_size[0]) * 0.5,
                ));
            }
            self.texture.draw_region(&glyph.source, &rect, (r, g, b))?;
        }
        if let Some(rect) = marker {
            self.button.draw_scaled(&rect, false)?;
        }
        Ok(())
    }
}

fn upload_portrait<'a>(
    renderer: &'a Renderer,
    atlas: &Atlas,
    dir: &Path,
    key: &str,
    size: [u16; 2],
) -> Result<FrameTexture<'a>, String> {
    // All keys consist of an authored category and a checked alphanumeric
    // expression. The metadata never chooses the filesystem path.
    let sprite = *atlas
        .sprites
        .get(key)
        .ok_or_else(|| format!("missing portrait asset: {key}"))?;
    let [x, y] = sprite.draw_offset;
    if sprite.page != 0
        || sprite.rect.x != 0
        || sprite.rect.y != 0
        || sprite.untrimmed_size != size
        || x < 0
        || y < 0
        || x + i32::from(sprite.rect.width) > i32::from(size[0])
        || y + i32::from(sprite.rect.height) > i32::from(size[1])
    {
        return Err(format!("invalid portrait asset bounds: {key}"));
    }
    let bytes = crate::read_limit(
        &dir.join(format!("{key}.data")),
        4 * 1024 * 1024,
        "portrait asset",
    )?;
    let texture = Texture::decode(&bytes).map_err(|e| e.to_string())?;
    if texture.width != u32::from(sprite.rect.width)
        || texture.height != u32::from(sprite.rect.height)
    {
        return Err(format!(
            "portrait asset size does not match metadata: {key}"
        ));
    }
    renderer.upload(sprite, &texture.pixels)
}

fn cube_in_out(value: f32) -> f32 {
    if value < 0.5 {
        4.0 * value * value * value
    } else {
        let t = 1.0 - value;
        1.0 - 4.0 * t * t * t
    }
}

fn hud_rect(origin: [f32; 2], size: [f32; 2]) -> Rect {
    let [x, y] = origin.map(|p| (p / HUD_SCALE).round() as i32);
    let [r, b] =
        std::array::from_fn::<_, 2, _>(|i| ((origin[i] + size[i]) / HUD_SCALE).round() as i32);
    Rect {
        x,
        y,
        w: (r - x).max(1),
        h: (b - y).max(1),
    }
}

fn trimmed_rect(sprite: Sprite, center: [f32; 2], scale: [f32; 2], flip: bool) -> Rect {
    let [width, height] = sprite.untrimmed_size.map(f32::from);
    let [x, y] = sprite.draw_offset.map(|v| v as f32);
    let w = f32::from(sprite.rect.width);
    let h = f32::from(sprite.rect.height);
    let x = if flip { width - x - w } else { x };
    hud_rect(
        [
            center[0] + (x - width * 0.5) * scale[0],
            center[1] + (y - height * 0.5) * scale[1],
        ],
        [w * scale[0], h * scale[1]],
    )
}

/// Map an untrimmed font cell into the uploaded trimmed surface. Spaces and
/// other transparent margins still advance the text cursor.
pub(super) fn glyph_rect(
    sprite: Sprite,
    metric: GlyphMetrics,
    pen: [i32; 2],
) -> Option<(Rect, Rect)> {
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
        x: pen[0] + i32::from(metric.offset[0]) + left - x,
        y: pen[1] + i32::from(metric.offset[1]) + top - y,
        w: source.w,
        h: source.h,
    };
    Some((source, dest))
}

fn layout_end_card(
    font: &BitmapFont,
    sprite: Sprite,
    document: &[u8],
    key: &str,
) -> Result<Vec<Glyph>, String> {
    let tokens = tokenize_section(document, key).map_err(|e| e.to_string())?;
    let mut lines = Vec::new();
    let mut line = String::new();
    for token in tokens {
        match token {
            DialogueToken::Text(text) => line.push_str(text),
            DialogueToken::LineEnd if !line.is_empty() => lines.push(std::mem::take(&mut line)),
            DialogueToken::LineEnd => {}
            _ => return Err("unsupported English prologue end card markup".into()),
        }
    }
    if lines.is_empty() || lines.len() > 4 {
        return Err("unsupported English prologue end card layout".into());
    }
    let line_height = i32::from(font.line_height);
    let mut y = -(lines.len() as i32 * line_height / 2);
    let mut glyphs = Vec::new();
    for line in lines {
        let [width, _] = font.measure(&line);
        if width == 0 || width > 960 {
            return Err("English prologue end card does not fit the preview".into());
        }
        let mut x = -(width as i32 / 2);
        let mut letters = line.chars().peekable();
        while let Some(c) = letters.next() {
            let metric = font.glyph(c).ok_or("missing English end card glyph")?;
            if let Some((source, dest)) = glyph_rect(sprite, metric, [x, y]) {
                glyphs.push(Glyph {
                    part: 0,
                    source,
                    dest,
                    color: [255; 3],
                });
            }
            x += i32::from(metric.advance)
                + letters
                    .peek()
                    .map_or(0, |&next| i32::from(font.kerning(c, next)));
        }
        y += line_height;
    }
    Ok(glyphs)
}

fn layout(font: &BitmapFont, sprite: Sprite, parts: &[RevealPart]) -> Result<Vec<Glyph>, String> {
    let mut glyphs = Vec::new();
    let mut pen = [0, 0];
    let mut previous = None;
    // Process one whole word before revealing any of its glyphs so already
    // displayed text never jumps when the next character arrives.
    let mut start = 0;
    while start < parts.len() {
        let line = TEXT_LINE_HEIGHT;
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
        let spacing: i32 = parts[start..end]
            .iter()
            .map(|p| match *p {
                RevealPart::Spacing(units) => i32::from(units),
                _ => 0,
            })
            .sum();
        if word
            && pen[0] != 0
            && i64::from(pen[0]) + i64::from(font.measure(&text)[0]) + i64::from(spacing)
                > i64::from(LINE_LIMIT)
        {
            pen = [0, pen[1] + line];
            previous = None;
        }
        for (i, part) in parts[start..end].iter().enumerate() {
            if let RevealPart::Spacing(units) = *part {
                pen[0] = (pen[0] + i32::from(units)).max(0);
                continue;
            }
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
                if dest.x < -(PORTRAIT_PAD as i32)
                    || dest.y < -(PORTRAIT_PAD as i32)
                    || dest.x + dest.w > LINE_LIMIT + PORTRAIT_PAD as i32
                    || dest.y + dest.h > TEXT_LINE_HEIGHT * TEXT_LINES + PORTRAIT_PAD as i32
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

const CABIN_OSHIRO_PAGE: usize = 9;
const CABIN_PAGE16: usize = 16;
const CABIN_PAGE23: usize = 23;
const CABIN_PAGE24: usize = 24;
const CABIN_PAGE25: usize = 25;
const CABIN_PAGE26: usize = 26;
const CABIN_LAST_PAGE: usize = CABIN_PAGE26;
// Exact (page after which the marker occurs, authored ID) pairs. The repeated
// ID is valid only at its measured position; this preview does not dispatch it.
const CABIN_MARKERS: [(usize, u16); 5] = [(2, 0), (8, 1), (15, 2), (22, 3), (24, 3)];
const CABIN_PAGE16_WAIT_AGE: u16 = 270;

fn cabin_marker_matches(expected: u16, pages: usize, id: u16, silent: bool) -> bool {
    !silent
        && CABIN_MARKERS
            .get(usize::from(expected))
            .is_some_and(|&(page, marker)| pages == page + 1 && id == marker)
}

// Ages count updates after the accepted P22 confirm, not replay frames.
const CABIN_PANEL_CLOSE: u16 = 24;
const CABIN_DISMISS_REMOVE: u16 = CABIN_PANEL_CLOSE + 2;
const CABIN_CONTINUATION_OPEN: u16 = 121;
#[derive(Clone, Copy, PartialEq, Eq)]
enum CabinContinuationPage {
    First,
    Second,
}

impl CabinContinuationPage {
    fn index(self) -> usize {
        CABIN_LAST_PAGE
            + match self {
                Self::First => 1,
                Self::Second => 2,
            }
    }

    fn wait_age(self) -> u16 {
        match self {
            Self::First => 48,
            Self::Second => 54,
        }
    }
}
const CABIN_PANEL_TURN: u16 = 33;
const CABIN_PAGE23_OPEN: u16 = 41;
const CABIN_PAGE24_OPEN: u16 = 25;
const CABIN_PAGE25_OPEN: u16 = 41;
const CABIN_PANEL_EASE_STEP: f32 = 0.041_666_746;

fn cabin_panel_open_age(page: usize) -> Option<u16> {
    match page {
        CABIN_PAGE23 => Some(CABIN_PAGE23_OPEN),
        CABIN_PAGE24 => Some(CABIN_PAGE24_OPEN),
        CABIN_PAGE25 => Some(CABIN_PAGE25_OPEN),
        _ => None,
    }
}

fn cabin_panel_close_ease(age: u16) -> f32 {
    (1.0 - f32::from(age) * CABIN_PANEL_EASE_STEP).max(0.0)
}

fn cabin_panel_ease(age: u16, open_age: u16) -> f32 {
    if age <= CABIN_PANEL_CLOSE {
        cabin_panel_close_ease(age)
    } else if age <= open_age {
        0.0
    } else {
        (f32::from(age - open_age) * CABIN_PANEL_EASE_STEP).min(1.0)
    }
}

#[derive(Debug, PartialEq, Eq)]
enum CabinPage16Display {
    HoldPrevious,
    Blank,
    Reveal,
}

fn cabin_page16_display(age: u16) -> CabinPage16Display {
    // Measured native timing only. This preview does not dispatch the
    // second scene cue or animate its NPCs.
    match age {
        0..=87 => CabinPage16Display::HoldPrevious,
        88..=112 => CabinPage16Display::Blank,
        _ => CabinPage16Display::Reveal,
    }
}
const CABIN_OSHIRO_AGE: u16 = 134;
// First eligible reveal-skip sample in the measured cabin prefix. Some
// boundaries include a waiting portrait/cue hold; do not make a generic rule.
const CABIN_SKIP_AT: [u16; CABIN_OSHIRO_PAGE] = [26, 51, 1, 94, 1, 51, 51, 3, 51];

#[derive(Debug, PartialEq, Eq)]
enum CabinRevealGate {
    Revealing,
    Blocked,
    Arming,
    Ready,
}

// At age 25 the original sets canSkip after reading input. A skip
// opens the wait in a blocked state for one update, unlike natural reveal.
fn cabin_reveal_gate(page: usize, age: u16, confirm: bool) -> CabinRevealGate {
    // The verified no-confirm page-10 branch naturally waits without
    // entering the skip-induced blocked state.
    if page == 10 && age >= 104 {
        return CabinRevealGate::Ready;
    }
    let skip = CABIN_SKIP_AT.get(page).copied().or_else(|| {
        // The measured page-10 confirm skips after the portrait hold.
        (page == 10).then_some(51)
    });
    if confirm && skip.is_some_and(|first| age >= first) {
        return CabinRevealGate::Blocked;
    }
    match (page, age) {
        (0, 63..) | (9, 119..) | (12, 62..) | (13, 99..) | (14, 113..) | (15, 52..) => {
            CabinRevealGate::Ready
        }
        (CABIN_PAGE16, CABIN_PAGE16_WAIT_AGE..) => CabinRevealGate::Ready,
        (17, 63..) => CabinRevealGate::Ready,
        (18, 148..) => CabinRevealGate::Ready,
        (19, 132..) => CabinRevealGate::Ready,
        (20, 139..) => CabinRevealGate::Ready,
        (21, 58..) => CabinRevealGate::Ready,
        (22, 154..) => CabinRevealGate::Ready,
        (CABIN_PAGE23, 147..) => CabinRevealGate::Ready,
        (CABIN_PAGE24, 76..) => CabinRevealGate::Ready,
        (CABIN_PAGE25, 165..) => CabinRevealGate::Ready,
        (CABIN_PAGE26, 50..) => CabinRevealGate::Ready,
        // The first update after the reported natural wait still ignored confirm.
        (11, 137..) => CabinRevealGate::Arming,
        _ => CabinRevealGate::Revealing,
    }
}

enum Phase<'a> {
    Next,
    Reveal(RevealClock<'a>),
    TempleReveal {
        clock: RevealClock<'a>,
        until_ready: u8,
    },
    TempleClose(u8),
    CabinReveal {
        clock: RevealClock<'a>,
        age: u16,
    },
    ConfirmBlocked,
    CabinCue(u16),
    CabinRepositioned,
    CabinWaitArming,
    CabinDismiss(u16),
    CabinGap,
    CabinContinuationDelay(u16),
    CabinContinuationReveal {
        page: CabinContinuationPage,
        clock: RevealClock<'a>,
        age: u16,
    },
    CabinContinuationReady(CabinContinuationPage),
    CabinContinuationDismiss(u16),

    Ready {
        gate: f32,
    },
    Closing,
    Walking,
    CueWait(u16),
    Finished,
}

pub(super) struct DialogueScene<'a> {
    kind: DialogueKind,
    steps: &'a [Step],
    index: usize,
    phase: Phase<'a>,
    visible: Option<(usize, usize)>,
    ease: f32,
}

impl<'a> DialogueScene<'a> {
    pub(super) fn new(assets: &'a DialogueAssets<'_>, kind: DialogueKind) -> Self {
        Self {
            kind,
            steps: &assets.steps,
            index: 0,
            phase: Phase::Next,
            visible: None,
            ease: 0.0,
        }
    }

    pub(super) fn advance(&mut self, room: &mut RoomRun, confirm: bool) -> Result<(), String> {
        use strawberry_parity::room_run::{CityCampfirePhase, LobbyPhase, PhoneKind};
        let active = match self.kind {
            DialogueKind::Prologue => room.story_locked(),
            DialogueKind::Campfire => room.city_campfire_phase() == CityCampfirePhase::Dialogue,
            DialogueKind::Badeline => room.badeline_dialogue_ready(),
            DialogueKind::DreamPhone => room.old_site_phone_dialogue(PhoneKind::Dream),
            DialogueKind::AwakePhone => room.old_site_phone_dialogue(PhoneKind::Awake),
            DialogueKind::Lobby => room.resort_lobby_phase() == Some(LobbyPhase::Dialogue),
            DialogueKind::ResortHallway(index) => room.resort_hallway_dialogue() == Some(index),
            DialogueKind::HugeMess(index) => room.resort_clutter_dialogue() == Some(index),
            DialogueKind::ResortSuite => room.resort_suite_dialogue(),
            DialogueKind::ResortRooftop => room.resort_rooftop_dialogue(),
            DialogueKind::ResortEnding => room.resort_ending_dialogue(),
            DialogueKind::ResortFarewell => room.resort_farewell_dialogue(),
            DialogueKind::MirrorEntrance => room.mirror_entrance_facing().is_some(),
            DialogueKind::MirrorPhone => room.mirror_phone_facing().is_some(),
            DialogueKind::MirrorTheo => room.mirror_theo_dialogue(),
            DialogueKind::TempleBadeline => room.temple_badeline_intro_dialogue(),
            DialogueKind::TempleBadelineSecond => room.temple_badeline_second_dialogue(),
            DialogueKind::TempleBadelineThird => room.temple_badeline_third_dialogue(),
            DialogueKind::TempleBadelineFourth => room.temple_badeline_fourth_dialogue(),
            DialogueKind::EpilogueCabin => room.epilogue_cabin_textbox_ready(),
            DialogueKind::Gravestone => room.farewell_dialogue(),
        };
        if !active {
            return Ok(());
        }
        self.phase = match std::mem::replace(&mut self.phase, Phase::Next) {
            Phase::Next | Phase::CueWait(0) => self.next_step(room)?,
            Phase::CueWait(remaining) => Phase::CueWait(remaining - 1),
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
            Phase::TempleReveal {
                mut clock,
                until_ready,
            } => {
                self.ease = (self.ease + EASE_STEP).min(1.0);
                let second = self.kind == DialogueKind::TempleBadelineSecond;
                let third = self.kind == DialogueKind::TempleBadelineThird;
                let fourth = self.kind == DialogueKind::TempleBadelineFourth;
                if fourth
                    && self.index == FOURTH_DEPARTURE_PAGE
                    && fourth_badeline_age(self.index, until_ready) == FOURTH_DEPARTURE_AGE
                    && !room.dispatch_temple_badeline_fourth_departure()
                {
                    return Err("could not dispatch the fourth Temple Badeline departure".into());
                }
                let skipped = confirm
                    && match self.kind {
                        DialogueKind::TempleBadelineSecond => {
                            second_badeline_can_skip(self.index, until_ready)
                        }
                        DialogueKind::TempleBadelineThird => {
                            third_badeline_can_skip(self.index, until_ready)
                        }
                        DialogueKind::TempleBadelineFourth => {
                            fourth_badeline_age(self.index, until_ready)
                                >= FOURTH_BADELINE_SKIP[self.index]
                        }
                        _ => false,
                    };
                let revealed = if second || third || fourth {
                    skipped || until_ready == 1
                } else {
                    temple_badeline_reveal_done(self.index, until_ready, confirm)
                };
                if revealed {
                    let Some(Step::Page(page)) = self.steps.get(self.index) else {
                        return Err("missing Temple Badeline dialogue page".into());
                    };
                    self.visible = Some((self.index, page.parts.len()));
                    if skipped {
                        Phase::ConfirmBlocked
                    } else {
                        Phase::Ready { gate: 0.0 }
                    }
                } else {
                    let frame = clock.advance(REFERENCE_DT);
                    self.visible = Some((self.index, frame.parts_processed));
                    Phase::TempleReveal {
                        clock,
                        until_ready: until_ready
                            - if second {
                                second_badeline_reveal_tick(self.index, until_ready, confirm)
                            } else {
                                1
                            },
                    }
                }
            }
            Phase::CabinReveal { mut clock, age } => {
                let panel_open_age = cabin_panel_open_age(self.index);
                self.ease = if let Some(open_age) = panel_open_age {
                    cabin_panel_ease(age, open_age)
                } else {
                    (self.ease + EASE_STEP).min(1.0)
                };
                let gate = cabin_reveal_gate(self.index, age, confirm);
                if gate != CabinRevealGate::Revealing {
                    let Some(Step::Page(page)) = self.steps.get(self.index) else {
                        return Err("missing Epilogue cabin page".into());
                    };
                    self.visible = Some((self.index, page.parts.len()));
                    match gate {
                        CabinRevealGate::Blocked => Phase::ConfirmBlocked,
                        CabinRevealGate::Arming => Phase::CabinWaitArming,
                        _ => Phase::Ready { gate: 0.0 },
                    }
                } else {
                    let display = if self.index == CABIN_PAGE16 {
                        cabin_page16_display(age)
                    } else {
                        CabinPage16Display::Reveal
                    };
                    match display {
                        CabinPage16Display::Blank => self.visible = Some((self.index, 0)),
                        CabinPage16Display::Reveal
                            if self.ease >= 1.0
                                && panel_open_age
                                    .is_none_or(|open_age| age > open_age + CABIN_PANEL_CLOSE) =>
                        {
                            self.visible =
                                Some((self.index, clock.advance(REFERENCE_DT).parts_processed));
                        }
                        _ => {}
                    }
                    Phase::CabinReveal {
                        clock,
                        age: age.saturating_add(1),
                    }
                }
            }
            Phase::CabinCue(CABIN_OSHIRO_AGE) => Phase::CabinRepositioned,
            Phase::CabinCue(age) => Phase::CabinCue(age + 1),
            Phase::CabinRepositioned => {
                let Some(Step::Page(page)) = self.steps.get(self.index) else {
                    return Err("missing Epilogue cabin page after reposition".into());
                };
                let mut clock = RevealClock::new(&page.parts).map_err(|e| e.to_string())?;
                self.visible = Some((self.index, clock.advance(REFERENCE_DT).parts_processed));
                Phase::CabinReveal { clock, age: 2 }
            }
            Phase::CabinWaitArming => Phase::Ready { gate: 0.0 },
            Phase::ConfirmBlocked => Phase::Ready { gate: 0.0 },
            Phase::TempleClose(1) => {
                self.ease = 0.0;
                self.visible = None;
                if !finish_temple_badeline(room, self.kind) {
                    return Err("could not finish the Temple Badeline dialogue".into());
                }
                Phase::Finished
            }
            Phase::TempleClose(ticks) => {
                self.ease = (self.ease - EASE_STEP).max(0.0);
                Phase::TempleClose(ticks - 1)
            }
            Phase::Ready { gate } if gate > 0.0 => Phase::Ready {
                gate: gate - REFERENCE_DT,
            },
            Phase::Ready { .. }
                if confirm
                    && self.kind == DialogueKind::EpilogueCabin
                    && self.index == CABIN_PAGE26 =>
            {
                // Leave the full panel on the accepted input update.
                Phase::CabinDismiss(0)
            }
            Phase::CabinDismiss(age) => {
                let age = age + 1;
                self.ease = cabin_panel_close_ease(age);
                if age == CABIN_DISMISS_REMOVE {
                    self.visible = None;
                    if self
                        .steps
                        .get(CabinContinuationPage::First.index())
                        .is_some()
                    {
                        Phase::CabinContinuationDelay(age)
                    } else {
                        Phase::CabinGap
                    }
                } else {
                    Phase::CabinDismiss(age)
                }
            }
            Phase::CabinContinuationDelay(age) if age + 1 == CABIN_CONTINUATION_OPEN => {
                self.ease = 0.0;
                self.start_cabin_continuation(CabinContinuationPage::First)?
            }
            Phase::CabinContinuationDelay(age) => Phase::CabinContinuationDelay(age + 1),
            Phase::CabinContinuationReveal { page, clock, age } => {
                self.reveal_cabin_continuation(page, clock, age + 1)?
            }
            Phase::CabinContinuationReady(page) => {
                self.confirm_cabin_continuation(page, confirm)?
            }
            Phase::CabinContinuationDismiss(age) => self.dismiss_cabin_continuation(age + 1),
            Phase::Ready { .. }
                if confirm
                    && !(self.kind == DialogueKind::EpilogueCabin
                        && self.index == CABIN_LAST_PAGE) =>
            {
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
            Phase::Walking if self.kind == DialogueKind::MirrorPhone => {
                if room.mirror_phone_picking_up() {
                    Phase::Walking
                } else {
                    self.next_step(room)?
                }
            }
            Phase::Walking if self.kind == DialogueKind::ResortFarewell => {
                if room.resort_farewell_turn_active() {
                    Phase::Walking
                } else {
                    self.next_step(room)?
                }
            }
            Phase::Walking if self.kind == DialogueKind::ResortRooftop => {
                if room.resort_rooftop_walking() {
                    Phase::Walking
                } else {
                    Phase::CueWait(12)
                }
            }
            Phase::Walking if self.kind == DialogueKind::Campfire || !room.story_walking() => {
                self.next_step(room)?
            }
            other => other,
        };
        Ok(())
    }

    fn start_cabin_continuation(
        &mut self,
        page: CabinContinuationPage,
    ) -> Result<Phase<'a>, String> {
        let Some(Step::Page(asset)) = self.steps.get(page.index()) else {
            return Err("unavailable cabin continuation".into());
        };
        let clock = RevealClock::new(&asset.parts).map_err(|e| e.to_string())?;
        self.visible = Some((page.index(), 0));
        Ok(Phase::CabinContinuationReveal {
            page,
            clock,
            age: 0,
        })
    }

    fn reveal_cabin_continuation(
        &mut self,
        page: CabinContinuationPage,
        mut clock: RevealClock<'a>,
        age: u16,
    ) -> Result<Phase<'a>, String> {
        // Only opening the optional box needs a panel ease-in. Its second
        // page replaces the first in-place without interrupting the box.
        if page == CabinContinuationPage::First {
            self.ease = (f32::from(age) * CABIN_PANEL_EASE_STEP).min(1.0);
        }
        if age == page.wait_age() {
            let Some(Step::Page(asset)) = self.steps.get(page.index()) else {
                return Err("unavailable cabin continuation".into());
            };
            self.visible = Some((page.index(), asset.parts.len()));
            Ok(Phase::CabinContinuationReady(page))
        } else {
            if self.ease >= 1.0 {
                self.visible = Some((page.index(), clock.advance(REFERENCE_DT).parts_processed));
            }
            Ok(Phase::CabinContinuationReveal { page, clock, age })
        }
    }

    fn confirm_cabin_continuation(
        &mut self,
        page: CabinContinuationPage,
        confirm: bool,
    ) -> Result<Phase<'a>, String> {
        let next = CabinContinuationPage::Second;
        if page == CabinContinuationPage::First
            && confirm
            && matches!(self.steps.get(next.index()), Some(Step::Page(_)))
        {
            self.start_cabin_continuation(next)
        } else if page == next && confirm {
            // The input update keeps the full panel, then the normal close curve runs.
            Ok(Phase::CabinContinuationDismiss(0))
        } else {
            Ok(Phase::CabinContinuationReady(page))
        }
    }

    fn dismiss_cabin_continuation(&mut self, age: u16) -> Phase<'a> {
        self.ease = cabin_panel_close_ease(age);
        if age == CABIN_DISMISS_REMOVE {
            self.visible = None;
            // Keep the cabin actor locked. The subsequent textbox is not modeled yet.
            Phase::CabinGap
        } else {
            Phase::CabinContinuationDismiss(age)
        }
    }

    pub(super) fn cabin_boundary(&self) -> Option<u8> {
        match self.phase {
            Phase::Ready { .. } if self.kind == DialogueKind::EpilogueCabin && self.index == 0 => {
                Some(0)
            }
            Phase::CabinReveal { .. } | Phase::ConfirmBlocked | Phase::Ready { .. }
                if self.kind == DialogueKind::EpilogueCabin && self.index == 1 =>
            {
                Some(1)
            }
            Phase::CabinRepositioned => Some(9),
            Phase::CabinReveal { .. }
            | Phase::ConfirmBlocked
            | Phase::CabinWaitArming
            | Phase::CabinDismiss(_)
            | Phase::CabinGap
            | Phase::CabinContinuationDelay(_)
            | Phase::CabinContinuationReveal { .. }
            | Phase::CabinContinuationReady(_)
            | Phase::CabinContinuationDismiss(_)
            | Phase::Ready { .. }
                if self.kind == DialogueKind::EpilogueCabin
                    && (CABIN_OSHIRO_PAGE..=CABIN_LAST_PAGE).contains(&self.index) =>
            {
                Some(self.index as u8)
            }
            _ => None,
        }
    }

    pub(super) fn cabin_facing(&self) -> Option<Direction> {
        let page = usize::from(self.cabin_boundary()?);
        if page < CABIN_OSHIRO_PAGE {
            return None;
        }
        let turned = match self.phase {
            // The stored age is for the next update; draw after the completed turn.
            Phase::CabinReveal { age, .. } => age > CABIN_PANEL_TURN,
            Phase::Ready { .. } => true,
            _ => false,
        };
        Some(match page {
            CABIN_PAGE23 if turned => Direction::Right,
            CABIN_PAGE24 => Direction::Right,
            CABIN_PAGE25 if !turned => Direction::Right,
            _ => Direction::Left,
        })
    }

    fn next_step(&mut self, room: &mut RoomRun) -> Result<Phase<'a>, String> {
        loop {
            match self.steps.get(self.index) {
                Some(Step::Page(page)) if self.kind == DialogueKind::EpilogueCabin => {
                    if self.index == CABIN_OSHIRO_PAGE {
                        // Keep the last displayed page during the measured scripted pause.
                        return Ok(Phase::CabinCue(1));
                    }
                    let clock = RevealClock::new(&page.parts).map_err(|e| e.to_string())?;
                    if self.index != CABIN_PAGE16 {
                        self.visible = Some((self.index, 0));
                    }
                    if let Some(open_age) = cabin_panel_open_age(self.index) {
                        self.ease = cabin_panel_ease(0, open_age);
                    }
                    return Ok(Phase::CabinReveal { clock, age: 1 });
                }
                Some(Step::Page(page)) if temple_badeline_waits(self.kind).is_some() => {
                    let until_ready = *temple_badeline_waits(self.kind)
                        .and_then(|waits| waits.get(self.index))
                        .ok_or("missing Temple Badeline input gate")?;
                    let clock = RevealClock::new(&page.parts).map_err(|e| e.to_string())?;
                    self.visible = Some((self.index, 0));
                    return Ok(Phase::TempleReveal { clock, until_ready });
                }
                Some(Step::Page(page)) => {
                    if self.ease > 0.0
                        && self.visible.is_some_and(|(previous, _)| {
                            matches!(&self.steps[previous], Step::Page(old) if
                            old.speaker != page.speaker || old.side != page.side)
                        })
                    {
                        return Ok(Phase::Closing);
                    }
                    self.visible = Some((self.index, 0));
                    return RevealClock::new(&page.parts)
                        .map(Phase::Reveal)
                        .map_err(|e| e.to_string());
                }
                None if self.kind == DialogueKind::TempleBadeline => {
                    return Ok(Phase::TempleClose(TEMPLE_BADELINE_CLOSE));
                }
                None if self.kind == DialogueKind::TempleBadelineFourth => {
                    return Ok(Phase::TempleClose(FOURTH_BADELINE_CLOSE));
                }
                None if self.kind == DialogueKind::TempleBadelineThird => {
                    return Ok(Phase::TempleClose(THIRD_BADELINE_CLOSE));
                }
                None if self.kind == DialogueKind::TempleBadelineSecond => {
                    return Ok(Phase::TempleClose(SECOND_BADELINE_CLOSE));
                }
                Some(Step::Cue { silent: false, .. }) | None if self.ease > 0.0 => {
                    return Ok(Phase::Closing);
                }
                Some(Step::Cue { id: 0, .. }) if self.kind == DialogueKind::Campfire => {
                    if !room.city_campfire_rest_cue() {
                        return Err("campfire dialogue could not start the rest cue".into());
                    }
                    self.index += 1;
                    return Ok(Phase::Walking);
                }
                Some(Step::Cue { id, .. }) if self.kind == DialogueKind::Lobby => {
                    let wait = room
                        .resort_lobby_cue(*id)
                        .ok_or("lobby dialogue cue out of order")?;
                    self.index += 1;
                    return Ok(Phase::CueWait(wait));
                }
                Some(Step::Cue { id, .. }) if self.kind == DialogueKind::DreamPhone => {
                    let wait = room
                        .old_site_phone_cue(*id)
                        .ok_or("dream phonecall cue out of order")?;
                    self.index += 1;
                    return Ok(Phase::CueWait(wait));
                }
                Some(Step::Cue { id, .. }) if self.kind == DialogueKind::ResortEnding => {
                    let wait = room
                        .resort_ending_cue(*id)
                        .ok_or("ending dialogue cue out of order")?;
                    self.index += 1;
                    return Ok(Phase::CueWait(wait));
                }
                Some(Step::Cue { id, .. }) if self.kind == DialogueKind::ResortFarewell => {
                    if !room.resort_farewell_cue(*id) {
                        return Err("Resort farewell cue out of order".into());
                    }
                    self.index += 1;
                    return Ok(Phase::Walking);
                }
                Some(Step::Cue { id, .. }) if self.kind == DialogueKind::ResortSuite => {
                    if !room.resort_suite_cue(*id) {
                        return Err("Resort suite cue out of order".into());
                    }
                    self.index += 1;
                    return Ok(Phase::Next);
                }
                Some(Step::Cue { id, .. }) if self.kind == DialogueKind::ResortRooftop => {
                    if !room.resort_rooftop_cue(*id) {
                        return Err("rooftop dialogue cue out of order".into());
                    }
                    self.index += 1;
                    return Ok(match id {
                        0 => Phase::Walking,
                        1 => Phase::CueWait(22),
                        2 => Phase::CueWait(36),
                        _ => Phase::CueWait(54),
                    });
                }
                Some(Step::Cue { id, .. }) if self.kind == DialogueKind::Gravestone => {
                    if !room.farewell_cue(*id) {
                        return Err("Farewell gravestone cue out of order".into());
                    }
                    self.index += 1;
                    return Ok(Phase::Next);
                }
                Some(Step::Cue { id, .. }) if self.kind == DialogueKind::MirrorPhone => {
                    if !room.mirror_phone_cue(*id) {
                        return Err("Mirror Temple phone cue out of order".into());
                    }
                    self.index += 1;
                    if *id == 0 {
                        return Ok(Phase::Walking);
                    }
                }
                Some(Step::Cue { id, .. }) if self.kind == DialogueKind::MirrorEntrance => {
                    if !room.mirror_entrance_cue(*id) {
                        return Err("Mirror Temple entrance cue out of order".into());
                    }
                    self.index += 1;
                }
                Some(Step::Cue { id, .. }) if self.kind == DialogueKind::Badeline => {
                    let wait = room
                        .badeline_intro_cue(*id)
                        .ok_or("Old Site dialogue cue out of order")?;
                    self.index += 1;
                    return Ok(Phase::CueWait(wait));
                }
                Some(Step::Cue {
                    id: id @ (0 | 1), ..
                }) if self.kind == DialogueKind::Prologue => {
                    if !room.story_walk_cue(*id as u8) {
                        return Err("prologue dialogue could not start movement cue".into());
                    }
                    self.index += 1;
                    return Ok(Phase::Walking);
                }
                // Effects and zoom/pan cues are not reproduced in this viewport.
                Some(Step::Cue { .. }) => self.index += 1,
                None => {
                    let finished = match self.kind {
                        DialogueKind::Campfire => room.city_campfire_finish(),
                        DialogueKind::Prologue => room.story_finish(),
                        DialogueKind::Badeline => room.badeline_intro_finish(),
                        DialogueKind::Lobby => room.resort_lobby_finish(),
                        DialogueKind::ResortHallway(_) => room.resort_hallway_finish(),
                        DialogueKind::HugeMess(_) => room.resort_clutter_finish(),
                        DialogueKind::ResortSuite => room.resort_suite_finish(),
                        DialogueKind::ResortRooftop => room.resort_rooftop_finish(),
                        DialogueKind::ResortEnding => room.resort_ending_dialogue_finish(),
                        DialogueKind::ResortFarewell => room.resort_farewell_finish(),
                        DialogueKind::MirrorEntrance => room.mirror_entrance_finish(),
                        DialogueKind::MirrorPhone => room.mirror_phone_finish(),
                        DialogueKind::MirrorTheo => room.finish_mirror_theo_dialogue(),
                        DialogueKind::TempleBadeline
                        | DialogueKind::TempleBadelineSecond
                        | DialogueKind::TempleBadelineThird
                        | DialogueKind::TempleBadelineFourth => {
                            finish_temple_badeline(room, self.kind)
                        }
                        DialogueKind::EpilogueCabin => false,
                        DialogueKind::Gravestone => room.finish_farewell_visit(),
                        DialogueKind::DreamPhone | DialogueKind::AwakePhone => {
                            room.finish_old_site_phone()
                        }
                    };
                    if !finished {
                        return Err("could not finish the dialogue scene".into());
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
    fn epilogue_local_binding_requires_exact_lf_header_and_safe_selector() {
        let header = "strawberry-epilogue-continuation-v1\nenglish\n";
        let valid = format!("{header}synthetic_test_42\n");
        assert_eq!(cabin_local_key(valid.as_bytes()), Some("synthetic_test_42"));
        for malformed in [
            header.to_owned(),
            format!("{header}A"),
            format!("{header}A\n\n"),
            format!("{header}A\nB\n"),
            format!("{header}A\r\n"),
            format!("{header}A/B\n"),
            format!("{header}A.B\n"),
            format!("{header}é\n"),
            format!("{header}ep_cabin\n"),
            format!("{header}{}\n", "A".repeat(129)),
            valid.replace("english", "other"),
            valid.replace("-v1", "-v2"),
        ] {
            assert_eq!(cabin_local_key(malformed.as_bytes()), None);
        }
        assert_eq!(cabin_local_key(b"\xff"), None);
    }

    #[test]
    fn epilogue_local_pages_reject_missing_duplicate_or_wrong_shape() {
        let binding = b"strawberry-epilogue-continuation-v1\nenglish\nSYNTHETIC_TEST\n";
        let good = "SYNTHETIC_TEST=\n[GRANNY right normal] First\n[GRANNY right normal] Second\n";
        let [first, second] = cabin_local_pages(good.as_bytes(), binding).unwrap();
        // Keep this test independent of the installed language asset.
        assert!(!first.1.is_empty() && !second.1.is_empty());
        assert_ne!(first.1, second.1);
        for malformed in [
            good.replace("SYNTHETIC_TEST", "OTHER_TEST"),
            good.replace("[GRANNY right normal] Second\n", ""),
            good.replace(
                "[GRANNY right normal] First",
                "{anchor bottom}\n[GRANNY right normal] First",
            ),
            format!("{good}{good}"),
        ] {
            assert!(cabin_local_pages(malformed.as_bytes(), binding).is_none());
        }
    }

    #[test]
    fn epilogue_optional_confirm_turns_once_without_closing() {
        use CabinContinuationPage::{First, Second};
        let portrait_page = |character| {
            Step::Page(Page {
                speaker: Speaker::Granny,
                side: Side::Right,
                flip: false,
                portrait: String::new(),
                parts: vec![RevealPart::Glyph {
                    character,
                    delay: 0.01,
                    wave: false,
                    color: None,
                }],
                glyphs: Vec::new(),
            })
        };
        let mut steps = (0..First.index())
            .map(|_| Step::Cue {
                id: 0,
                silent: false,
            })
            .collect::<Vec<_>>();
        steps.push(portrait_page('A'));
        steps.push(portrait_page('B'));
        let scene = |steps| DialogueScene {
            kind: DialogueKind::EpilogueCabin,
            steps,
            index: CABIN_LAST_PAGE,
            phase: Phase::CabinContinuationReady(First),
            visible: Some((First.index(), 1)),
            ease: 1.0,
        };

        let mut first_only = scene(&steps[..Second.index()]);
        assert!(matches!(
            first_only.confirm_cabin_continuation(First, true).unwrap(),
            Phase::CabinContinuationReady(First)
        ));
        assert_eq!(first_only.visible, Some((First.index(), 1)));
        assert_eq!(first_only.ease, 1.0);

        let mut both = scene(&steps);
        for _ in 0..8 {
            assert!(matches!(
                both.confirm_cabin_continuation(First, false).unwrap(),
                Phase::CabinContinuationReady(First)
            ));
        }
        assert_eq!(both.visible, Some((First.index(), 1)));
        let Phase::CabinContinuationReveal {
            page: Second,
            clock,
            age: 0,
        } = both.confirm_cabin_continuation(First, true).unwrap()
        else {
            panic!("confirm must open exactly the second page");
        };
        assert_eq!(both.visible, Some((Second.index(), 0)));
        assert_eq!(both.ease, 1.0);
        let mut phase = Phase::CabinContinuationReveal {
            page: Second,
            clock,
            age: 0,
        };
        for expected in 1..=54 {
            let Phase::CabinContinuationReveal {
                page: Second,
                clock,
                age,
            } = phase
            else {
                panic!("unexpected early wait");
            };
            assert_eq!(age + 1, expected);
            phase = both
                .reveal_cabin_continuation(Second, clock, expected)
                .unwrap();
            assert_eq!(both.visible.map(|v| v.0), Some(Second.index()));
            assert_eq!(both.ease, 1.0);
        }
        assert!(matches!(phase, Phase::CabinContinuationReady(Second)));
        assert!(matches!(
            both.confirm_cabin_continuation(Second, false).unwrap(),
            Phase::CabinContinuationReady(Second)
        ));
        assert_eq!(both.visible, Some((Second.index(), 1)));
    }

    #[test]
    fn epilogue_second_ready_confirm_closes_into_locked_gap() {
        let second = CabinContinuationPage::Second;
        let mut scene = DialogueScene {
            kind: DialogueKind::EpilogueCabin,
            steps: &[],
            index: CABIN_LAST_PAGE,
            phase: Phase::CabinContinuationReady(second),
            visible: Some((second.index(), 1)),
            ease: 1.0,
        };

        scene.phase = scene.confirm_cabin_continuation(second, true).unwrap();
        assert!(matches!(scene.phase, Phase::CabinContinuationDismiss(0)));
        assert_eq!(scene.ease, 1.0);
        assert_eq!(scene.visible, Some((second.index(), 1)));

        for age in 1..CABIN_DISMISS_REMOVE {
            scene.phase = scene.dismiss_cabin_continuation(age);
            assert!(matches!(scene.phase, Phase::CabinContinuationDismiss(value) if value == age));
            assert_eq!(scene.visible, Some((second.index(), 1)));
            assert_eq!(scene.cabin_boundary(), Some(CABIN_LAST_PAGE as u8));
        }
        assert_eq!(scene.ease, 0.0);

        scene.phase = scene.dismiss_cabin_continuation(CABIN_DISMISS_REMOVE);
        assert!(matches!(scene.phase, Phase::CabinGap));
        assert_eq!(scene.visible, None);
        assert_eq!(scene.ease, 0.0);
        assert_eq!(scene.cabin_boundary(), Some(CABIN_LAST_PAGE as u8));
        assert_eq!(scene.cabin_facing(), Some(Direction::Left));
    }

    #[test]
    fn epilogue_cabin_page16_hold_and_natural_wait_are_distinct() {
        use CabinPage16Display::*;
        assert_eq!(cabin_page16_display(0), HoldPrevious);
        assert_eq!(cabin_page16_display(87), HoldPrevious);
        assert_eq!(cabin_page16_display(88), Blank);
        assert_eq!(cabin_page16_display(112), Blank);
        assert_eq!(cabin_page16_display(113), Reveal);
        assert!((0..270)
            .all(|age| cabin_reveal_gate(CABIN_PAGE16, age, true) == CabinRevealGate::Revealing));
        assert_eq!(
            cabin_reveal_gate(CABIN_PAGE16, 270, false),
            CabinRevealGate::Ready
        );
    }

    #[test]
    fn epilogue_late_cabin_pages_use_their_measured_draw_cutoffs() {
        for (page, zero_end, hidden_end, ready) in [
            (CABIN_PAGE23, 41, 46, 147),
            (CABIN_PAGE24, 25, 30, 76),
            (CABIN_PAGE25, 41, 46, 165),
        ] {
            let open = cabin_panel_open_age(page).unwrap();
            assert_eq!(open, zero_end);
            assert_eq!(cabin_panel_ease(0, open), 1.0);
            assert_eq!(cabin_panel_ease(1, open), 0.95833325);
            assert_eq!(cabin_panel_ease(open + 1, open), 0.041666746);
            assert_eq!(cabin_panel_ease(open + CABIN_PANEL_CLOSE, open), 1.0);
            for age in 0..=ready {
                let raw = cabin_panel_ease(age, open);
                assert_eq!(raw == 0.0, (24..=zero_end).contains(&age), "{page}/{age}");
                assert_eq!(
                    cube_in_out(raw) < 0.05,
                    (19..=hidden_end).contains(&age),
                    "{page}/{age}"
                );
            }
            assert_eq!(
                cabin_reveal_gate(page, ready - 1, false),
                CabinRevealGate::Revealing
            );
            assert_eq!(
                cabin_reveal_gate(page, ready, false),
                CabinRevealGate::Ready
            );
        }
    }

    #[test]
    fn epilogue_cabin_dismissal_times_panel_cutoff_before_removal() {
        assert_eq!(cabin_panel_close_ease(0), 1.0);
        assert!(cube_in_out(cabin_panel_close_ease(18)) >= 0.05);
        assert!(cube_in_out(cabin_panel_close_ease(19)) < 0.05);
        assert_eq!(cabin_panel_close_ease(CABIN_PANEL_CLOSE), 0.0);
        assert_eq!(CABIN_DISMISS_REMOVE, 26);
    }

    #[test]
    fn epilogue_page26_reaches_the_observed_natural_wait() {
        assert_eq!(
            cabin_reveal_gate(CABIN_PAGE26, 49, false),
            CabinRevealGate::Revealing
        );
        assert_eq!(
            cabin_reveal_gate(CABIN_PAGE26, 50, false),
            CabinRevealGate::Ready
        );
    }

    #[test]
    fn epilogue_cabin_accepts_the_repeated_marker_only_at_its_ordered_position() {
        for (ordinal, pages, id) in [(0, 3, 0), (1, 9, 1), (2, 16, 2), (3, 23, 3), (4, 25, 3)] {
            assert!(cabin_marker_matches(ordinal, pages, id, false));
            assert!(!cabin_marker_matches(ordinal, pages + 1, id, false));
            assert!(!cabin_marker_matches(ordinal, pages, id + 1, false));
            assert!(!cabin_marker_matches(ordinal, pages, id, true));
        }
        assert!(!cabin_marker_matches(3, 25, 3, false));
        assert!(!cabin_marker_matches(4, 23, 3, false));
        assert!(!cabin_marker_matches(5, 26, 3, false));
    }

    #[test]
    fn epilogue_cabin_skip_uses_the_preupdate_gate() {
        use CabinRevealGate::*;
        assert_eq!(cabin_reveal_gate(0, 25, true), Revealing);
        assert_eq!(cabin_reveal_gate(0, 26, true), Blocked);
        assert_eq!(cabin_reveal_gate(0, 43, true), Blocked);
        assert_eq!(cabin_reveal_gate(0, 62, false), Revealing);
        assert_eq!(cabin_reveal_gate(0, 63, false), Ready);
    }

    #[test]
    fn epilogue_cabin_continuation_keeps_distinct_measured_gates() {
        use CabinRevealGate::*;
        assert_eq!(cabin_reveal_gate(9, 118, false), Revealing);
        assert_eq!(cabin_reveal_gate(9, 119, false), Ready);
        assert_eq!(cabin_reveal_gate(10, 20, true), Revealing);
        assert_eq!(cabin_reveal_gate(10, 40, true), Revealing);
        assert_eq!(cabin_reveal_gate(10, 60, true), Blocked);
        assert_eq!(cabin_reveal_gate(11, 20, true), Revealing);
        assert_eq!(cabin_reveal_gate(11, 136, false), Revealing);
        assert_eq!(cabin_reveal_gate(11, 137, false), Arming);
        assert_eq!(cabin_reveal_gate(12, 61, false), Revealing);
        assert_eq!(cabin_reveal_gate(12, 62, false), Ready);
    }

    #[test]
    fn fourth_badeline_keeps_departure_separate_from_input_readiness() {
        let first = FOURTH_BADELINE_READY[0];
        assert!(fourth_badeline_age(0, first - 24) < FOURTH_BADELINE_SKIP[0]);
        assert_eq!(fourth_badeline_age(0, first - 25), FOURTH_BADELINE_SKIP[0]);
        let p = FOURTH_DEPARTURE_PAGE;
        let wait = FOURTH_BADELINE_READY[p];
        assert_eq!(fourth_badeline_age(p, wait - 24), FOURTH_DEPARTURE_AGE);
        assert!(fourth_badeline_age(p, wait - 157) < FOURTH_BADELINE_SKIP[p]);
        assert_eq!(fourth_badeline_age(p, wait - 158), FOURTH_BADELINE_SKIP[p]);
    }

    #[test]
    fn third_badeline_skip_observes_previous_input_gate_on_each_page() {
        for (page, (&wait, &skip)) in THIRD_BADELINE_READY
            .iter()
            .zip(&THIRD_BADELINE_SKIP)
            .enumerate()
        {
            if skip > 1 {
                assert!(!third_badeline_can_skip(page, wait - skip + 2));
            }
            assert!(third_badeline_can_skip(page, wait - skip + 1));
        }
    }

    #[test]
    fn second_badeline_skip_uses_the_visible_page_input_gate() {
        for (page, (&wait, &skip)) in SECOND_BADELINE_READY
            .iter()
            .zip(SECOND_BADELINE_SKIP.iter())
            .enumerate()
        {
            assert!(!second_badeline_can_skip(page, wait - skip + 2));
            assert!(second_badeline_can_skip(page, wait - skip + 1));
            assert!(second_badeline_can_skip(page, 1));
        }
        for page in [1, 6, 7] {
            let at_close = SECOND_BADELINE_READY[page] - 24;
            assert_eq!(second_badeline_reveal_tick(page, at_close + 1, true), 1);
            assert_eq!(second_badeline_reveal_tick(page, at_close, false), 1);
            assert_eq!(second_badeline_reveal_tick(page, at_close, true), 2);
            assert_eq!(second_badeline_reveal_tick(page, at_close - 2, true), 1);
            assert!(!second_badeline_can_skip(page, at_close));
        }
        assert_eq!(
            second_badeline_reveal_tick(0, SECOND_BADELINE_READY[0] - 24, true),
            1
        );
    }

    #[test]
    fn temple_badeline_does_not_buffer_confirm_during_the_speaker_change() {
        let natural = TEMPLE_BADELINE_READY[2];
        assert!(!temple_badeline_reveal_done(2, natural - 49, true));
        assert!(temple_badeline_reveal_done(2, natural - 50, true));
        assert!(!temple_badeline_reveal_done(2, natural - 50, false));
        assert!(temple_badeline_reveal_done(2, 1, false));
        assert!(temple_badeline_reveal_done(
            1,
            TEMPLE_BADELINE_READY[1] - 19,
            true
        ));
    }

    #[test]
    fn portrait_tags_reject_paths_and_unknown_layouts() {
        assert!(matches!(
            portrait_tag("GRANNY right calm"),
            Ok((Speaker::Granny, Side::Right, "calm", false))
        ));
        assert!(matches!(
            portrait_tag("OSHIRO left worried flip"),
            Ok((Speaker::Oshiro, Side::Left, "worried", true))
        ));
        for tag in [
            "GRANNY right ../face",
            "GRANNY middle calm",
            "OTHER left calm",
            "GRANNY left calm extra",
        ] {
            assert!(portrait_tag(tag).is_err());
        }
    }

    #[test]
    fn portrait_trim_mirrors_around_the_untrimmed_center() {
        let sprite = Sprite {
            page: 0,
            rect: SpriteRect {
                x: 0,
                y: 0,
                width: 48,
                height: 48,
            },
            draw_offset: [6, 12],
            untrimmed_size: [96, 96],
        };
        let left = trimmed_rect(sprite, [600.0, 300.0], [1.0, 1.0], false);
        let right = trimmed_rect(sprite, [600.0, 300.0], [1.0, 1.0], true);
        assert_eq!((left.x, right.x, left.w, right.w), (93, 99, 8, 8));
        assert_eq!((left.y, right.y, left.h, right.h), (44, 44, 8, 8));
    }

    #[test]
    fn confirm_marker_preserves_the_revealed_last_line_in_sdl() {
        use std::{ffi::c_void, ptr::NonNull};
        use strawberry_parity::{
            locomotion::NormalLocomotion,
            map::{Map, Node, Value},
            movement::PixelAxis,
            room_run::{GripInput, RoomInput},
            vertical::NormalVertical,
        };

        // A software surface exercises the live SDL draw path without a
        // display server, installed GUI atlas or licensed dialogue.
        extern "C" {
            fn SDL_CreateRGBSurfaceWithFormat(
                flags: u32,
                w: i32,
                h: i32,
                depth: i32,
                format: u32,
            ) -> *mut c_void;
            fn SDL_FreeSurface(surface: *mut c_void);
            fn SDL_CreateSoftwareRenderer(surface: *mut c_void) -> *mut c_void;
            fn SDL_RenderReadPixels(
                renderer: *mut c_void,
                rect: *const Rect,
                format: u32,
                pixels: *mut c_void,
                pitch: i32,
            ) -> i32;
        }

        struct Surface(NonNull<c_void>);
        impl Drop for Surface {
            fn drop(&mut self) {
                unsafe { SDL_FreeSurface(self.0.as_ptr()) };
            }
        }

        let node = |name, attributes, children| Node {
            name,
            attributes,
            children,
        };
        let level = node(
            "level",
            vec![
                ("name", Value::Text("lvl_fixture".into())),
                ("x", Value::Int(0)),
                ("y", Value::Int(0)),
                ("width", Value::Int(232)),
                ("height", Value::Int(64)),
            ],
            vec![
                node(
                    "solids",
                    vec![(
                        "innerText",
                        Value::Text(format!("\n\n\n{}", "1".repeat(29)).into()),
                    )],
                    vec![],
                ),
                node(
                    "entities",
                    vec![],
                    vec![node(
                        "npc",
                        vec![
                            ("npc", Value::Text("granny_00_house".into())),
                            ("x", Value::Int(144)),
                            ("y", Value::Int(24)),
                        ],
                        vec![],
                    )],
                ),
            ],
        );
        let map = Map {
            name: "Synthetic",
            root: node("Map", vec![], vec![node("levels", vec![], vec![level])]),
        };

        const FONT: &[u8] = br#"<font>
<info size="64"/>
<common pages="1" scaleW="64" lineHeight="63" scaleH="64"/>
<pages>
<page id="0" file="fixture.png"/>
</pages>
<chars count="1">
<char id="65" x="0" y="0" width="60" height="60" xoffset="12" yoffset="18" xadvance="60" page="0"/>
</chars>
</font>"#;
        let font = BitmapFont::from_xml(FONT).unwrap();
        fn texture(
            renderer: &Renderer,
            [width, height]: [u16; 2],
            pixel: [u8; 4],
        ) -> (Sprite, FrameTexture<'_>) {
            let sprite = Sprite {
                page: 0,
                rect: SpriteRect {
                    x: 0,
                    y: 0,
                    width,
                    height,
                },
                draw_offset: [0; 2],
                untrimmed_size: [width, height],
            };
            let pixels = vec![pixel; usize::from(width) * usize::from(height)];
            (sprite, renderer.upload(sprite, &pixels).unwrap())
        }
        let mut damaged = Vec::new();
        for [w, h] in [[WIDTH, HEIGHT], [WIDTH * 2, HEIGHT * 2]] {
            let surface = Surface(
                NonNull::new(unsafe {
                    SDL_CreateRGBSurfaceWithFormat(0, w, h, 32, super::super::RGBA32)
                })
                .unwrap(),
            );
            let renderer = Renderer(
                NonNull::new(unsafe { SDL_CreateSoftwareRenderer(surface.0.as_ptr()) }).unwrap(),
            );
            super::super::check(unsafe {
                super::super::SDL_RenderSetLogicalSize(renderer.0.as_ptr(), WIDTH, HEIGHT)
            })
            .unwrap();
            let pixels = |assets: &DialogueAssets<'_>, scene: &DialogueScene<'_>| {
                renderer.color((0, 0, 0)).unwrap();
                super::super::check(unsafe { super::super::SDL_RenderClear(renderer.0.as_ptr()) })
                    .unwrap();
                assets.draw(scene).unwrap();
                let mut pixels = vec![[0u8; 4]; (w * h) as usize];
                super::super::check(unsafe {
                    SDL_RenderReadPixels(
                        renderer.0.as_ptr(),
                        std::ptr::null(),
                        super::super::RGBA32,
                        pixels.as_mut_ptr().cast(),
                        4 * w,
                    )
                })
                .unwrap();
                pixels
            };

            for side in [Side::Left, Side::Right] {
                for align_bottom in [false, true] {
                    let mut room = RoomRun::load(
                        &map,
                        "lvl_fixture",
                        NormalLocomotion {
                            horizontal: PixelAxis::new(100),
                            horizontal_speed: 0.0,
                            vertical: NormalVertical::new(PixelAxis::new(24), 0.0),
                        },
                    )
                    .unwrap();
                    for _ in 0..6 {
                        room.step_with_story(
                            RoomInput::from_code(b'0').unwrap(),
                            GripInput::default(),
                        )
                        .unwrap();
                    }
                    assert!(room.story_locked());
                    let glyph = RevealPart::Glyph {
                        character: 'A',
                        delay: 0.0,
                        wave: false,
                        color: Some([0, 255, 0]),
                    };
                    let (font_sprite, font_texture) = texture(&renderer, [64, 64], [255; 4]);
                    let page = |parts: Vec<RevealPart>| {
                        Step::Page(Page {
                            speaker: Speaker::Granny,
                            side,
                            flip: false,
                            portrait: "synthetic".into(),
                            glyphs: layout(&font, font_sprite, &parts).unwrap(),
                            parts,
                        })
                    };
                    let mut text = vec![glyph, RevealPart::LineBreak, glyph, RevealPart::LineBreak];
                    text.extend([glyph; 22]);
                    let assets = DialogueAssets {
                        texture: font_texture,
                        button: texture(&renderer, [40, 40], [255, 0, 0, 255]).1,
                        skins: BTreeMap::from([(
                            Speaker::Granny,
                            texture(&renderer, [1688, 272], [0, 0, 40, 255]).1,
                        )]),
                        portraits: BTreeMap::from([(
                            "synthetic".into(),
                            texture(&renderer, [160, 160], [0, 0, 80, 255]).1,
                        )]),
                        end_card: vec![],
                        steps: vec![page(text), page(vec![glyph])],
                        align_bottom,
                    };
                    let mut scene = DialogueScene::new(&assets, DialogueKind::Prologue);
                    for (page_index, long) in [(0, true), (1, false)] {
                        for _ in 0..100 {
                            scene.advance(&mut room, false).unwrap();
                            if matches!(scene.phase, Phase::Ready { gate } if gate > 0.0) {
                                break;
                            }
                        }
                        assert!(matches!(scene.phase, Phase::Ready { gate } if gate > 0.0));
                        assert_eq!(scene.index, page_index);
                        let before = pixels(&assets, &scene);
                        for _ in 0..12 {
                            scene.advance(&mut room, false).unwrap();
                        }
                        assert!(matches!(scene.phase, Phase::Ready { gate } if gate <= 0.0));
                        let ready = pixels(&assets, &scene);
                        let green = [0, 255, 0, 255];
                        let red = [255, 0, 0, 255];
                        assert!(before.contains(&green) && !before.contains(&red));
                        assert!(ready.contains(&red));
                        let overwritten = before
                            .iter()
                            .zip(&ready)
                            .filter(|(a, b)| **a == green && **b != green)
                            .count();
                        if long {
                            damaged.push((w, align_bottom, side == Side::Right, overwritten));
                            scene.advance(&mut room, true).unwrap();
                        } else {
                            assert_eq!(overwritten, 0);
                            let min_x = ready
                                .iter()
                                .enumerate()
                                .filter(|(_, p)| **p == red)
                                .map(|(i, _)| i % w as usize)
                                .min()
                                .unwrap();
                            let expected = if side == Side::Right { 247 } else { 289 };
                            assert_eq!(min_x, expected * w as usize / WIDTH as usize);
                        }
                    }
                }
            }
        }
        assert!(
            damaged.iter().all(|(_, _, _, count)| *count == 0),
            "glyph pixels overwritten (width, bottom, right, count): {damaged:?}"
        );
    }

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
        assert_eq!((dst.x, dst.y, dst.w, dst.h), (5, 5, 15, 15));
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
