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

const SCAN_KP_ENTER: i32 = 88; // SDL_SCANCODE_KP_ENTER

const WINDOW_INPUT_FOCUS: u32 = 0x0000_0200; // SDL_WINDOW_INPUT_FOCUS

extern "C" {
    fn SDL_GetWindowID(window: *mut std::ffi::c_void) -> u32;
    fn SDL_GetWindowFlags(window: *mut std::ffi::c_void) -> u32;
}

struct PickerFocus {
    window_id: u32,
    focused: bool,
}

impl PickerFocus {
    fn owns(&self, bytes: &[u8; 56]) -> bool {
        self.window_id != 0
            && u32::from_ne_bytes(bytes[8..12].try_into().unwrap()) == self.window_id
    }

    fn observe(&mut self, kind: u32, bytes: &[u8; 56]) {
        if kind == super::EVENT_WINDOW && self.owns(bytes) {
            match bytes[12] {
                super::FOCUS_GAINED => self.focused = true,
                super::FOCUS_LOST => self.focused = false,
                _ => {}
            }
        }
    }

    fn permits(&self, action: MenuAction) -> bool {
        self.focused || !matches!(action, MenuAction::Confirm | MenuAction::Cancel)
    }
}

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

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum MenuAction {
    Up,
    Down,
    Confirm,
    Cancel,
}

fn keyboard_action(kind: u32, bytes: &[u8; 56]) -> Option<MenuAction> {
    if kind != EVENT_KEY_DOWN || bytes[13] != 0 {
        return None;
    }
    match i32::from_ne_bytes(bytes[16..20].try_into().unwrap()) {
        SCAN_UP => Some(MenuAction::Up),
        SCAN_DOWN => Some(MenuAction::Down),
        SCAN_RETURN | SCAN_KP_ENTER => Some(MenuAction::Confirm),
        SCAN_ESCAPE => Some(MenuAction::Cancel),
        _ => None,
    }
}

mod gamepad {
    use super::MenuAction;
    use std::{collections::BTreeMap, ffi::c_void, ptr::NonNull};

    const INIT_GAMECONTROLLER: u32 = 0x2000;
    const HINT_OVERRIDE: i32 = 2;
    const BACKGROUND_EVENTS: &std::ffi::CStr = c"SDL_JOYSTICK_ALLOW_BACKGROUND_EVENTS";
    const BUTTON_DOWN: u32 = 0x651;
    const BUTTON_UP: u32 = 0x652;
    const DEVICE_ADDED: u32 = 0x653;
    const DEVICE_REMOVED: u32 = 0x654;
    // SDL_GameControllerButton: A, B, D-pad Up and D-pad Down.
    const BUTTONS: [(u8, MenuAction); 4] = [
        (0, MenuAction::Confirm),
        (1, MenuAction::Cancel),
        (11, MenuAction::Up),
        (12, MenuAction::Down),
    ];

    // Linked by the parent SDL frontend. Use the same SDL2 version and lifecycle.
    extern "C" {
        fn SDL_InitSubSystem(flags: u32) -> i32;
        fn SDL_SetHintWithPriority(
            name: *const std::ffi::c_char,
            value: *const std::ffi::c_char,
            priority: i32,
        ) -> i32;
        fn SDL_NumJoysticks() -> i32;
        fn SDL_IsGameController(index: i32) -> i32;
        fn SDL_GameControllerOpen(index: i32) -> *mut c_void;
        fn SDL_GameControllerClose(controller: *mut c_void);
        fn SDL_GameControllerGetJoystick(controller: *mut c_void) -> *mut c_void;
        fn SDL_GameControllerGetButton(controller: *mut c_void, button: i32) -> u8;
        fn SDL_JoystickInstanceID(joystick: *mut c_void) -> i32;
    }

    #[derive(Default)]
    struct ButtonEdges(u8);

    impl ButtonEdges {
        fn update(&mut self, button: u8, down: bool) -> Option<MenuAction> {
            let at = BUTTONS.iter().position(|&(code, _)| code == button)?;
            let bit = 1 << at;
            let was_down = self.0 & bit != 0;
            if down {
                self.0 |= bit;
            } else {
                self.0 &= !bit;
            }
            (down && !was_down).then_some(BUTTONS[at].1)
        }
    }

    struct Pad {
        handle: NonNull<c_void>,
        edges: ButtonEdges,
    }

    impl Drop for Pad {
        fn drop(&mut self) {
            unsafe { SDL_GameControllerClose(self.handle.as_ptr()) };
        }
    }

    pub(super) struct Gamepads(BTreeMap<i32, Pad>);

    impl Gamepads {
        pub(super) fn open() -> Option<Self> {
            // SDL otherwise suppresses background button-down before storing the
            // state, and can report a held button as newly pressed on refocus.
            // This picker owns a standalone SDL init/quit lifetime. SDL_Quit
            // clears its temporary hint before the gameplay lifetime starts;
            // it does not modify the caller's environment setting.
            if unsafe {
                SDL_SetHintWithPriority(BACKGROUND_EVENTS.as_ptr(), c"1".as_ptr(), HINT_OVERRIDE)
            } == 0
            {
                return None;
            }
            if unsafe { SDL_InitSubSystem(INIT_GAMECONTROLLER) } != 0 {
                // A failed optional controller backend must not hide a working keyboard.
                return None;
            }
            let mut pads = Self(BTreeMap::new());
            for index in 0..unsafe { SDL_NumJoysticks() } {
                pads.add(index);
            }
            Some(pads)
        }

        fn add(&mut self, index: i32) {
            if index < 0 || unsafe { SDL_IsGameController(index) } == 0 {
                return;
            }
            let Some(handle) = NonNull::new(unsafe { SDL_GameControllerOpen(index) }) else {
                return;
            };
            let mut pad = Pad {
                handle,
                edges: ButtonEdges::default(),
            };
            let joystick = unsafe { SDL_GameControllerGetJoystick(pad.handle.as_ptr()) };
            if joystick.is_null() {
                return;
            }
            let id = unsafe { SDL_JoystickInstanceID(joystick) };
            if id < 0 || self.0.contains_key(&id) {
                return;
            }
            // A button already held when the menu acquires this device is not a new press.
            for (button, _) in BUTTONS {
                if unsafe { SDL_GameControllerGetButton(pad.handle.as_ptr(), i32::from(button)) }
                    != 0
                {
                    pad.edges.update(button, true);
                }
            }
            self.0.insert(id, pad);
        }

        pub(super) fn connected(&self) -> bool {
            !self.0.is_empty()
        }

        pub(super) fn action(&mut self, kind: u32, bytes: &[u8; 56]) -> Option<MenuAction> {
            // Controller events put the index or instance ID at byte eight and
            // button at byte twelve. Only device-added uses the current device index.
            let which = i32::from_ne_bytes(bytes[8..12].try_into().unwrap());
            match kind {
                DEVICE_ADDED => self.add(which),
                DEVICE_REMOVED => {
                    self.0.remove(&which);
                }
                BUTTON_DOWN | BUTTON_UP => {
                    return self
                        .0
                        .get_mut(&which)?
                        .edges
                        .update(bytes[12], kind == BUTTON_DOWN);
                }
                _ => {}
            }
            None
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn cycles_all_actions_only_on_fresh_presses() {
            let mut edges = ButtonEdges::default();
            for (button, expected) in BUTTONS {
                assert_eq!(edges.update(button, true), Some(expected));
                assert_eq!(edges.update(button, true), None);
                assert_eq!(edges.update(button, false), None);
                assert_eq!(edges.update(button, true), Some(expected));
            }
            assert_eq!(edges.update(3, true), None);
            assert_eq!(edges.update(12, true), None);
            assert_eq!(edges.update(1, false), None);
            assert_eq!(edges.update(1, true), Some(MenuAction::Cancel));
        }

        #[test]
        fn unowned_instance_events_cannot_drive_the_menu() {
            let mut pads = Gamepads(BTreeMap::new());
            let mut bytes = [0; 56];
            bytes[8..12].copy_from_slice(&12_i32.to_ne_bytes());
            assert_eq!(pads.action(BUTTON_DOWN, &bytes), None);
            assert_eq!(pads.action(BUTTON_UP, &bytes), None);
            assert_eq!(pads.action(DEVICE_REMOVED, &bytes), None);
            assert!(!pads.connected());
        }
    }
}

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
    controller: bool,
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
    let help = if controller {
        "D-Pad    A    B"
    } else {
        "Up / Down    Enter    Esc"
    };
    text.draw(help, 35, 170, 0.18, (172, 173, 209))?;
    unsafe { SDL_RenderPresent(renderer.0.as_ptr()) };
    Ok(())
}

pub(crate) fn select(content: &Path, mut cursor: ChapterCursor) -> Result<Option<u8>, String> {
    check(unsafe { SDL_Init(INIT_VIDEO) })?;
    let _sdl = Sdl;
    let mut pads = gamepad::Gamepads::open();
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
    let mut focus = PickerFocus {
        window_id: unsafe { SDL_GetWindowID(window.0.as_ptr()) },
        focused: unsafe { SDL_GetWindowFlags(window.0.as_ptr()) } & WINDOW_INPUT_FOCUS != 0,
    };
    let renderer = Renderer(
        NonNull::new(unsafe { SDL_CreateRenderer(window.0.as_ptr(), -1, RENDER_SOFTWARE) })
            .ok_or_else(sdl_error)?,
    );
    check(unsafe { SDL_RenderSetLogicalSize(renderer.0.as_ptr(), WIDTH, HEIGHT) })?;
    let text = LabelFont::load(&renderer, content)?;
    draw_menu(
        &renderer,
        &text,
        cursor,
        pads.as_ref().is_some_and(gamepad::Gamepads::connected),
    )?;
    let mut event = Event { bytes: [0; 56] };
    loop {
        while unsafe { SDL_PollEvent(&mut event) } != 0 {
            let bytes = unsafe { event.bytes };
            let kind = u32::from_ne_bytes(bytes[..4].try_into().unwrap());
            if kind == EVENT_QUIT {
                return Ok(None);
            }
            focus.observe(kind, &bytes);
            let key = if focus.owns(&bytes) {
                keyboard_action(kind, &bytes)
            } else {
                None
            };
            // Always consume controller edges and hotplug updates, even when
            // this window cannot accept a selection or cancellation.
            let pad = pads.as_mut().and_then(|pads| pads.action(kind, &bytes));
            // The picker requests background events for edge bookkeeping only;
            // background D-pad events must not move its selection either.
            let action = key
                .or(pad.filter(|_| focus.focused))
                .filter(|&action| focus.permits(action));
            match action {
                Some(MenuAction::Cancel) => return Ok(None),
                Some(MenuAction::Confirm) => return Ok(Some(cursor.selected())),
                Some(action @ (MenuAction::Up | MenuAction::Down)) => {
                    cursor.nudge(if action == MenuAction::Up { -1 } else { 1 });
                    unsafe {
                        SDL_SetWindowTitle(
                            window.0.as_ptr(),
                            WINDOW_LABELS[cursor.selected() as usize].as_ptr(),
                        )
                    };
                    draw_menu(
                        &renderer,
                        &text,
                        cursor,
                        pads.as_ref().is_some_and(gamepad::Gamepads::connected),
                    )?;
                }
                _ => {}
            }
        }
        // Present at the normal cadence so offscreen and visible drivers behave alike.
        thread::sleep(Duration::from_millis(16));
        draw_menu(
            &renderer,
            &text,
            cursor,
            pads.as_ref().is_some_and(gamepad::Gamepads::connected),
        )?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_owned_window_events_change_terminal_admission() {
        let mut focus = PickerFocus {
            window_id: 7,
            focused: false,
        };
        let mut bytes = [0; 56];
        let terminal = [MenuAction::Confirm, MenuAction::Cancel];
        for (window, event, focused) in [
            (0_u32, super::super::FOCUS_GAINED, false),
            (8, super::super::FOCUS_GAINED, false),
            (7, super::super::FOCUS_GAINED, true),
            (8, super::super::FOCUS_LOST, true),
            (7, super::super::FOCUS_LOST, false),
        ] {
            bytes[8..12].copy_from_slice(&window.to_ne_bytes());
            bytes[12] = event;
            assert_eq!(focus.owns(&bytes), window == 7);
            focus.observe(super::super::EVENT_WINDOW, &bytes);
            assert!(terminal
                .into_iter()
                .all(|action| focus.permits(action) == focused));
            assert!(focus.permits(MenuAction::Up));
        }
    }

    #[test]
    fn both_enter_keys_confirm_only_on_fresh_keydown() {
        for scan in [SCAN_RETURN, SCAN_KP_ENTER] {
            let mut bytes = [0; 56];
            bytes[16..20].copy_from_slice(&scan.to_ne_bytes());
            assert_eq!(
                keyboard_action(EVENT_KEY_DOWN, &bytes),
                Some(MenuAction::Confirm)
            );
            assert_eq!(keyboard_action(super::super::EVENT_KEY_UP, &bytes), None);
            bytes[13] = 1;
            assert_eq!(keyboard_action(EVENT_KEY_DOWN, &bytes), None);
        }
    }
}
