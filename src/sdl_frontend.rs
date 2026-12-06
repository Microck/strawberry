//! Linux-only SDL2 debug viewport; game mechanics remain in the Rust library.

use std::{
    ffi::{c_char, c_int, c_void, CStr, CString},
    ptr::NonNull,
    thread,
    time::{Duration, Instant},
};

use strawberry_parity::{
    movement::Direction,
    room_run::{RoomInput, RoomRun, SideExit},
};

const WIDTH: i32 = 320;
const HEIGHT: i32 = 180;
const INIT_VIDEO: u32 = 0x20;
const WINDOW_CENTERED: i32 = 0x2fff0000;
const WINDOW_RESIZABLE: u32 = 0x20;
const RENDER_SOFTWARE: u32 = 1;
const EVENT_QUIT: u32 = 0x100;
const EVENT_WINDOW: u32 = 0x200;
const EVENT_KEY_DOWN: u32 = 0x300;
const EVENT_KEY_UP: u32 = 0x301;
const FOCUS_LOST: u8 = 13;
const SCAN_R: i32 = 21;
const SCAN_ESCAPE: i32 = 41;
const SCAN_SPACE: i32 = 44;
const SCAN_RIGHT: i32 = 79;
const SCAN_LEFT: i32 = 80;
const FRAME: Duration = Duration::from_nanos(16_666_667);

#[repr(C)]
struct Rect {
    x: c_int,
    y: c_int,
    w: c_int,
    h: c_int,
}

// SDL2's event union occupies 56 bytes on Linux with 32/64-bit pointers.
// Only type, the window subtype, and the keyboard scancode are consumed.
#[repr(C)]
union Event {
    kind: u32,
    pad: [u64; 7],
    bytes: [u8; 56],
}

#[link(name = "libSDL2-2.0.so.0", kind = "dylib", modifiers = "+verbatim")]
extern "C" {
    fn SDL_Init(flags: u32) -> c_int;
    fn SDL_Quit();
    fn SDL_GetError() -> *const c_char;
    fn SDL_CreateWindow(
        title: *const c_char,
        x: c_int,
        y: c_int,
        w: c_int,
        h: c_int,
        flags: u32,
    ) -> *mut c_void;
    fn SDL_DestroyWindow(window: *mut c_void);
    fn SDL_SetWindowTitle(window: *mut c_void, title: *const c_char);
    fn SDL_CreateRenderer(window: *mut c_void, index: c_int, flags: u32) -> *mut c_void;
    fn SDL_DestroyRenderer(renderer: *mut c_void);
    fn SDL_RenderSetLogicalSize(renderer: *mut c_void, w: c_int, h: c_int) -> c_int;
    fn SDL_SetRenderDrawColor(renderer: *mut c_void, r: u8, g: u8, b: u8, a: u8) -> c_int;
    fn SDL_RenderClear(renderer: *mut c_void) -> c_int;
    fn SDL_RenderFillRect(renderer: *mut c_void, rect: *const Rect) -> c_int;
    fn SDL_RenderPresent(renderer: *mut c_void);
    fn SDL_PollEvent(event: *mut Event) -> c_int;
}

fn sdl_error() -> String {
    // SDL returns an owned-by-SDL null-terminated string valid until the next error call.
    let p = unsafe { SDL_GetError() };
    if p.is_null() {
        "SDL error".into()
    } else {
        unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
    }
}

fn check(status: c_int) -> Result<(), String> {
    if status == 0 {
        Ok(())
    } else {
        Err(sdl_error())
    }
}

struct Sdl;
impl Drop for Sdl {
    fn drop(&mut self) {
        unsafe { SDL_Quit() };
    }
}

struct Window(NonNull<c_void>);
impl Drop for Window {
    fn drop(&mut self) {
        unsafe { SDL_DestroyWindow(self.0.as_ptr()) };
    }
}

struct Renderer(NonNull<c_void>);
impl Drop for Renderer {
    fn drop(&mut self) {
        unsafe { SDL_DestroyRenderer(self.0.as_ptr()) };
    }
}

impl Renderer {
    fn color(&self, (r, g, b): (u8, u8, u8)) -> Result<(), String> {
        check(unsafe { SDL_SetRenderDrawColor(self.0.as_ptr(), r, g, b, 255) })
    }

    fn fill(&self, x: i32, y: i32, w: i32, h: i32) -> Result<(), String> {
        let rect = Rect { x, y, w, h };
        check(unsafe { SDL_RenderFillRect(self.0.as_ptr(), &rect) })
    }

    fn draw(&self, room: &RoomRun) -> Result<(), String> {
        let x = room
            .actor
            .horizontal
            .position()
            .saturating_sub(room.bounds.left);
        let y = room
            .actor
            .vertical
            .axis
            .position()
            .saturating_sub(room.bounds.top);
        let room_w = room.bounds.right - room.bounds.left;
        let room_h = room.bounds.bottom - room.bounds.top;
        let camera_x = x
            .saturating_sub(WIDTH / 2)
            .clamp(0, (room_w - WIDTH).max(0));
        let camera_y = y
            .saturating_sub(HEIGHT / 2)
            .clamp(0, (room_h - HEIGHT).max(0));
        self.color((21, 25, 38))?;
        check(unsafe { SDL_RenderClear(self.0.as_ptr()) })?;
        self.color((91, 111, 148))?;
        for ty in camera_y / 8..=(camera_y + HEIGHT) / 8 {
            for tx in camera_x / 8..=(camera_x + WIDTH) / 8 {
                if room.collision.terrain.tile_is_solid(tx, ty) {
                    self.fill(tx * 8 - camera_x, ty * 8 - camera_y, 8, 8)?;
                }
            }
        }
        self.color((235, 202, 105))?;
        for (left, right, top) in room.collision.one_way_spans() {
            if left < camera_x + WIDTH
                && right > camera_x
                && top >= camera_y - 5
                && top < camera_y + HEIGHT
            {
                let left = left.max(camera_x);
                let right = right.min(camera_x + WIDTH);
                self.fill(left - camera_x, top - camera_y, right - left, 5)?;
            }
        }
        self.color((241, 107, 137))?;
        self.fill(
            x.saturating_sub(camera_x).saturating_sub(4),
            y.saturating_sub(camera_y).saturating_sub(11),
            8,
            11,
        )?;
        unsafe { SDL_RenderPresent(self.0.as_ptr()) };
        Ok(())
    }
}

#[derive(Default)]
struct Keys {
    left: bool,
    right: bool,
    jump: bool,
}

impl Keys {
    fn input(&self) -> RoomInput {
        let direction = match (self.left, self.right) {
            (true, false) => Direction::Left,
            (false, true) => Direction::Right,
            _ => Direction::Neutral,
        };
        RoomInput {
            direction,
            jump_held: self.jump,
        }
    }
}

pub fn play(
    mut load: impl FnMut() -> Result<RoomRun, String>,
    mut follow: impl FnMut(&RoomRun, SideExit) -> Result<Option<RoomRun>, String>,
) -> Result<(), String> {
    check(unsafe { SDL_Init(INIT_VIDEO) })?;
    let _sdl = Sdl;
    let title = c"Strawberry debug | Arrows, Space, R reset, Esc quit";
    let window = Window(
        NonNull::new(unsafe {
            SDL_CreateWindow(
                title.as_ptr(),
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
    let mut room = load()?;
    let mut keys = Keys::default();
    let mut ended = false;
    let mut next = Instant::now();
    renderer.draw(&room)?;
    loop {
        let mut event = Event { pad: [0; 7] };
        while unsafe { SDL_PollEvent(&mut event) } == 1 {
            // SDL always writes the event type at offset zero. SDL_KeyboardEvent stores
            // SDL_Keysym starting at byte 16, and its scancode is its first 32-bit field.
            match unsafe { event.kind } {
                EVENT_QUIT => return Ok(()),
                EVENT_WINDOW if unsafe { event.bytes[12] } == FOCUS_LOST => keys = Keys::default(),
                kind @ (EVENT_KEY_DOWN | EVENT_KEY_UP) => {
                    let bytes = unsafe { event.bytes };
                    let scancode = i32::from_ne_bytes(bytes[16..20].try_into().unwrap());
                    let held = kind == EVENT_KEY_DOWN;
                    match scancode {
                        SCAN_ESCAPE if held => return Ok(()),
                        SCAN_LEFT => keys.left = held,
                        SCAN_RIGHT => keys.right = held,
                        SCAN_SPACE => keys.jump = held,
                        SCAN_R if held && bytes[13] == 0 => {
                            room = load()?;
                            ended = false;
                            next = Instant::now();
                            unsafe { SDL_SetWindowTitle(window.0.as_ptr(), title.as_ptr()) };
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        let now = Instant::now();
        if now >= next {
            if !ended {
                let row = room.step(keys.input()).ok_or("invalid room motion")?;
                ended = row.left_bounds || row.side_exit.is_some();
                if let Some(side) = row.side_exit {
                    if let Some(next_room) = follow(&room, side)? {
                        room = next_room;
                        ended = false;
                        let status = CString::new(format!(
                            "Strawberry debug | {}",
                            room.name.escape_default()
                        ))
                        .map_err(|_| "invalid viewport title")?;
                        unsafe { SDL_SetWindowTitle(window.0.as_ptr(), status.as_ptr()) };
                    }
                }
                if ended {
                    unsafe {
                        SDL_SetWindowTitle(
                            window.0.as_ptr(),
                            c"Strawberry debug | Room exit reached, R to reset".as_ptr(),
                        )
                    };
                }
            }
            renderer.draw(&room)?;
            next = next.checked_add(FRAME).unwrap_or(now);
            if now.saturating_duration_since(next) > FRAME * 4 {
                next = now + FRAME;
            }
        } else {
            thread::sleep(Duration::from_millis(1));
        }
    }
}
