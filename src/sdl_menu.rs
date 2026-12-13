//! A small chapter picker for the linked preview, not the original world map.

use std::{path::Path, ptr::NonNull, thread, time::Duration};

use crate::campaign::{ChapterCursor, PLAYABLE_CHAPTERS};
use strawberry_parity::font::BitmapFont;

use super::{
    check, dialogue_preview::glyph_rect, sdl_error, Event, FrameTexture, GameplayAssets, Rect,
    Renderer, SDL_CreateRenderer, SDL_CreateWindow, SDL_Init, SDL_PollEvent, SDL_RenderClear,
    SDL_RenderPresent, SDL_RenderSetLogicalSize, SDL_SetWindowTitle, Sdl, Window, EVENT_KEY_DOWN,
    EVENT_QUIT, HEIGHT, INIT_VIDEO, RENDER_SOFTWARE, SCAN_DOWN, SCAN_ESCAPE, SCAN_RETURN, SCAN_UP,
    WIDTH, WINDOW_CENTERED, WINDOW_RESIZABLE,
};

const LABELS: [&str; PLAYABLE_CHAPTERS] = [
    "Prologue",
    "Forsaken City",
    "Old Site",
    "Celestial Resort",
    "Golden Ridge",
    "Mirror Temple",
];
const WINDOW_LABELS: [&std::ffi::CStr; PLAYABLE_CHAPTERS] = [
    c"Strawberry preview | Prologue",
    c"Strawberry preview | Forsaken City",
    c"Strawberry preview | Old Site",
    c"Strawberry preview | Celestial Resort",
    c"Strawberry preview | Golden Ridge",
    c"Strawberry preview | Mirror Temple",
];

pub(super) struct LabelFont<'a> {
    font: BitmapFont,
    texture: FrameTexture<'a>,
}

impl<'a> LabelFont<'a> {
    pub(super) fn load(renderer: &'a Renderer, content: &Path) -> Result<Self, String> {
        let bytes = crate::read_limit(
            &content.join("Dialog/Fonts/renogare64.fnt"),
            2 * 1024 * 1024,
            "chapter picker font",
        )?;
        let font = BitmapFont::from_xml(&bytes).map_err(|e| e.to_string())?;
        if font.pages().collect::<Vec<_>>().as_slice() != ["renogare64_0.png"] {
            return Err("unsupported chapter picker font page".to_owned());
        }
        let dir = content.join("Graphics/Atlases");
        let mut assets = GameplayAssets::open_named(&dir, "Gui")?;
        let texture = assets.upload(renderer, "renogare64_0", |s| {
            s.untrimmed_size == font.page_size
        })?;
        Ok(Self { font, texture })
    }

    pub(super) fn draw(
        &self,
        label: &str,
        x: i32,
        y: i32,
        scale: f32,
        color: (u8, u8, u8),
    ) -> Result<(), String> {
        let mut pen = 0;
        let mut chars = label.chars().peekable();
        while let Some(ch) = chars.next() {
            let metric = self.font.glyph(ch).ok_or("missing chapter picker glyph")?;
            if let Some((source, dest)) = glyph_rect(self.texture.sprite, metric, [pen, 0]) {
                let left = x + (dest.x as f32 * scale).round() as i32;
                let top = y + (dest.y as f32 * scale).round() as i32;
                let right = x + ((dest.x + dest.w) as f32 * scale).round() as i32;
                let bottom = y + ((dest.y + dest.h) as f32 * scale).round() as i32;
                let dest = Rect {
                    x: left,
                    y: top,
                    w: (right - left).max(1),
                    h: (bottom - top).max(1),
                };
                self.texture.draw_region(&source, &dest, color)?;
            }
            pen += i32::from(metric.advance)
                + chars
                    .peek()
                    .map_or(0, |&next| i32::from(self.font.kerning(ch, next)));
        }
        Ok(())
    }
}

fn draw_menu(
    renderer: &Renderer,
    text: &LabelFont<'_>,
    cursor: ChapterCursor,
) -> Result<(), String> {
    renderer.color((20, 19, 38))?;
    check(unsafe { SDL_RenderClear(renderer.0.as_ptr()) })?;
    text.draw("Strawberry", 34, 12, 0.41, (252, 227, 240))?;
    text.draw("Chapter preview", 35, 44, 0.23, (172, 173, 209))?;
    for (i, label) in LABELS.into_iter().enumerate() {
        let line = 59 + i as i32 * 17;
        let selected = cursor.selected() as usize == i;
        if selected {
            renderer.color((68, 42, 75))?;
            renderer.fill(28, line, WIDTH - 56, 16)?;
            renderer.color((230, 102, 150))?;
            renderer.fill(28, line, 2, 16)?;
        }
        let unlocked = cursor.unlocked(i as u8);
        let color = if unlocked {
            (244, 238, 250)
        } else {
            (126, 124, 149)
        };
        text.draw(label, 39, line + 2, 0.29, color)?;
        if !unlocked {
            text.draw("Locked", 238, line + 3, 0.23, color)?;
        }
    }
    text.draw("Up / Down    Enter    Esc", 35, 170, 0.18, (172, 173, 209))?;
    unsafe { SDL_RenderPresent(renderer.0.as_ptr()) };
    Ok(())
}

pub(crate) fn select(content: &Path, mut cursor: ChapterCursor) -> Result<Option<u8>, String> {
    check(unsafe { SDL_Init(INIT_VIDEO) })?;
    let _sdl = Sdl;
    let window = Window(
        NonNull::new(unsafe {
            SDL_CreateWindow(
                WINDOW_LABELS[cursor.selected() as usize].as_ptr(),
                WINDOW_CENTERED,
                WINDOW_CENTERED,
                WIDTH * 2,
                HEIGHT * 2,
                WINDOW_RESIZABLE,
            )
        })
        .ok_or_else(sdl_error)?,
    );
    let renderer = Renderer(
        NonNull::new(unsafe { SDL_CreateRenderer(window.0.as_ptr(), -1, RENDER_SOFTWARE) })
            .ok_or_else(sdl_error)?,
    );
    check(unsafe { SDL_RenderSetLogicalSize(renderer.0.as_ptr(), WIDTH, HEIGHT) })?;
    let text = LabelFont::load(&renderer, content)?;
    draw_menu(&renderer, &text, cursor)?;
    let mut event = Event { bytes: [0; 56] };
    loop {
        while unsafe { SDL_PollEvent(&mut event) } != 0 {
            let bytes = unsafe { event.bytes };
            let kind = u32::from_ne_bytes(bytes[..4].try_into().unwrap());
            if kind == EVENT_QUIT {
                return Ok(None);
            }
            if kind != EVENT_KEY_DOWN || bytes[13] != 0 {
                continue;
            }
            let scancode = i32::from_ne_bytes(bytes[16..20].try_into().unwrap());
            match scancode {
                SCAN_ESCAPE => return Ok(None),
                SCAN_RETURN => return Ok(Some(cursor.selected())),
                SCAN_UP | SCAN_DOWN => {
                    cursor.nudge(if scancode == SCAN_UP { -1 } else { 1 });
                    unsafe {
                        SDL_SetWindowTitle(
                            window.0.as_ptr(),
                            WINDOW_LABELS[cursor.selected() as usize].as_ptr(),
                        )
                    };
                    draw_menu(&renderer, &text, cursor)?;
                }
                _ => {}
            }
        }
        // Present at the normal cadence so offscreen and visible drivers behave alike.
        thread::sleep(Duration::from_millis(16));
        draw_menu(&renderer, &text, cursor)?;
    }
}
