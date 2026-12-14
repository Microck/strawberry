//! Mapped SDL2 gamepad edges for the ordinary viewport input. The room still owns
//! the gameplay rules; this adapter supplies the existing bound actions.

use std::{collections::BTreeMap, ffi::c_void, ptr::NonNull};

use super::{
    Event, SDL_PollEvent, EVENT_KEY_DOWN, EVENT_KEY_UP, EVENT_WINDOW, FOCUS_GAINED, FOCUS_LOST,
    SCAN_DOWN, SCAN_LEFT, SCAN_RIGHT, SCAN_RIGHT_SHIFT, SCAN_SPACE, SCAN_UP, SCAN_X,
};

const INIT_GAMECONTROLLER: u32 = 0x2000;
const AXIS_MOTION: u32 = 0x650;
const BUTTON_DOWN: u32 = 0x651;
const BUTTON_UP: u32 = 0x652;
const DEVICE_ADDED: u32 = 0x653;
const DEVICE_REMOVED: u32 = 0x654;
const DEVICE_REMAPPED: u32 = 0x655;

// SDL_GameControllerButton: D-pad, A, X, right shoulder. Keep extra binds
// and menu/dialogue buttons out of this gameplay adapter.
const BINDS: [(u8, i32); 7] = [
    (11, SCAN_UP),
    (12, SCAN_DOWN),
    (13, SCAN_LEFT),
    (14, SCAN_RIGHT),
    (0, SCAN_SPACE),
    (2, SCAN_X),
    (10, SCAN_RIGHT_SHIFT),
];

extern "C" {
    fn SDL_InitSubSystem(flags: u32) -> i32;
    fn SDL_NumJoysticks() -> i32;
    fn SDL_IsGameController(index: i32) -> i32;
    fn SDL_GameControllerOpen(index: i32) -> *mut c_void;
    fn SDL_GameControllerClose(controller: *mut c_void);
    fn SDL_GameControllerGetJoystick(controller: *mut c_void) -> *mut c_void;
    fn SDL_GameControllerGetButton(controller: *mut c_void, button: i32) -> u8;
    fn SDL_GameControllerGetAxis(controller: *mut c_void, axis: i32) -> i16;
    fn SDL_JoystickInstanceID(joystick: *mut c_void) -> i32;
}

#[derive(Default)]
struct ButtonState {
    held: u8,
    blocked: u8,
}

impl ButtonState {
    fn event(&mut self, bit: u8, down: bool, focused: bool) {
        if !down {
            self.held &= !bit;
            self.blocked &= !bit;
        } else if !focused {
            self.blocked |= bit;
        } else if self.blocked & bit == 0 {
            self.held |= bit;
        }
    }

    fn discard(&mut self) {
        // No held pad button may cause a fresh edge after a reset or focus return.
        // Its next actual release re-arms that one button.
        self.blocked |= self.held;
        self.held = 0;
    }
}

// A deliberate half-range input presses a direction. A separate neutral band
// prevents stick noise around the press threshold from repeating the edge.
const STICK_PRESS: i16 = 16_384;
const STICK_RELEASE: i16 = 10_922;

#[derive(Default)]
struct StickAxis {
    value: i16,
    direction: i8,
    blocked: bool,
}

impl StickAxis {
    fn event(&mut self, value: i16, accepting: bool) {
        self.value = value;
        if (-STICK_RELEASE..=STICK_RELEASE).contains(&value) {
            self.direction = 0;
            self.blocked = false;
        } else if !accepting {
            self.discard();
        } else if !self.blocked {
            self.direction = if value >= STICK_PRESS {
                1
            } else if value <= -STICK_PRESS {
                -1
            } else if value.signum() != i16::from(self.direction) {
                0
            } else {
                self.direction
            };
        }
    }

    fn discard(&mut self) {
        self.blocked = !(-STICK_RELEASE..=STICK_RELEASE).contains(&self.value);
        self.direction = 0;
    }
}

struct Pad {
    handle: NonNull<c_void>,
    buttons: ButtonState,
    // SDL mapped LEFTX and LEFTY. Positive Y is down.
    stick: [StickAxis; 2],
}

impl Pad {
    fn block_mapped_state(&mut self) {
        let handle = self.handle.as_ptr();
        (self.buttons, self.stick) = blocked_snapshot(
            |button| (unsafe { SDL_GameControllerGetButton(handle, i32::from(button)) }) != 0,
            |axis| unsafe { SDL_GameControllerGetAxis(handle, axis as i32) },
        );
    }

    fn held(&self) -> u8 {
        self.buttons.held
            | match self.stick[0].direction {
                -1 => 1 << 2,
                1 => 1 << 3,
                _ => 0,
            }
            | match self.stick[1].direction {
                -1 => 1,
                1 => 1 << 1,
                _ => 0,
            }
    }
}

fn blocked_snapshot(
    button_down: impl Fn(u8) -> bool,
    axis_value: impl Fn(usize) -> i16,
) -> (ButtonState, [StickAxis; 2]) {
    let mut buttons = ButtonState::default();
    for (i, (button, _)) in BINDS.into_iter().enumerate() {
        if button_down(button) {
            buttons.event(1 << i, true, false);
        }
    }
    let stick = std::array::from_fn(|i| {
        let mut axis = StickAxis::default();
        axis.event(axis_value(i), false);
        axis
    });
    (buttons, stick)
}

impl Drop for Pad {
    fn drop(&mut self) {
        unsafe { SDL_GameControllerClose(self.handle.as_ptr()) };
    }
}

#[derive(Default)]
struct Holds {
    keyboard: u8,
}

impl Holds {
    fn keyboard(&mut self, bit: u8, down: bool, repeat: bool, pads: u8) -> bool {
        // An SDL repeat can arrive after focus or pause discarded the real
        // down event. It cannot retake ownership or mask a fresh pad edge.
        if down && repeat && self.keyboard & bit == 0 {
            return false;
        }
        if down {
            self.keyboard |= bit;
        } else {
            self.keyboard &= !bit;
        }
        // While a pad owns the same action, neither a second keyboard
        // press nor a keyboard release changes the currently effective input.
        pads & bit == 0
    }

    fn pad_edges(&self, before: u8, after: u8) -> (u8, u8) {
        (
            (!before & after) & !self.keyboard,
            (before & !after) & !self.keyboard,
        )
    }
}

/// A gameplay binding must not press buttons on the keyboard-only overlays.
#[derive(Clone, Copy)]
pub(super) enum PadContext {
    Room,
    RidgeFirstPage,
    Pause,
}

impl PadContext {
    fn accepts(self, scan: i32) -> bool {
        match self {
            Self::Room => true,
            Self::RidgeFirstPage => scan != SCAN_SPACE,
            Self::Pause => false,
        }
    }
}

pub(super) struct InputSource {
    enabled: bool,
    focused: bool,
    holds: Holds,
    pads: BTreeMap<i32, Pad>,
    released: u8,
    pressed: u8,
}

impl InputSource {
    pub(super) fn open() -> Self {
        let enabled = unsafe { SDL_InitSubSystem(INIT_GAMECONTROLLER) } == 0;
        let mut source = Self {
            enabled,
            focused: true,
            holds: Holds::default(),
            pads: BTreeMap::new(),
            released: 0,
            pressed: 0,
        };
        if enabled {
            for index in 0..unsafe { SDL_NumJoysticks() } {
                source.add(index);
            }
        }
        source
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
            buttons: ButtonState::default(),
            stick: Default::default(),
        };
        let joystick = unsafe { SDL_GameControllerGetJoystick(pad.handle.as_ptr()) };
        if joystick.is_null() {
            return;
        }
        let id = unsafe { SDL_JoystickInstanceID(joystick) };
        if id < 0 || self.pads.contains_key(&id) {
            return;
        }
        pad.block_mapped_state();
        self.pads.insert(id, pad);
    }

    pub(super) fn discard_held(&mut self) {
        self.holds = Holds::default();
        for pad in self.pads.values_mut() {
            pad.buttons.discard();
            for axis in &mut pad.stick {
                axis.discard();
            }
        }
        self.released = 0;
        self.pressed = 0;
    }

    fn pad_mask(&self) -> u8 {
        self.pads.values().fold(0, |mask, pad| mask | pad.held())
    }

    fn queue_edges(&mut self, before: u8) {
        (self.pressed, self.released) = self.holds.pad_edges(before, self.pad_mask());
    }

    pub(super) fn poll(&mut self, event: &mut Event, context: PadContext) -> i32 {
        if !self.enabled {
            return unsafe { SDL_PollEvent(event) };
        }
        loop {
            if self.released != 0 {
                let i = self.released.trailing_zeros() as usize;
                self.released &= !(1 << i);
                *event = key_event(i, false);
                return 1;
            }
            // One motion event can reverse an axis. Deliver the old release
            // before the new press, with the same union as buttons and keys.
            if self.pressed != 0 {
                let i = self.pressed.trailing_zeros() as usize;
                self.pressed &= !(1 << i);
                *event = key_event(i, true);
                return 1;
            }
            let rc = unsafe { SDL_PollEvent(event) };
            if rc != 1 {
                return rc;
            }
            let kind = unsafe { event.kind };
            let bytes = unsafe { &event.bytes };
            match kind {
                EVENT_WINDOW => {
                    match bytes[12] {
                        FOCUS_LOST => {
                            self.focused = false;
                            self.discard_held();
                        }
                        FOCUS_GAINED => self.focused = true,
                        _ => {}
                    }
                    return rc;
                }
                EVENT_KEY_DOWN | EVENT_KEY_UP => {
                    let scancode = i32::from_ne_bytes(bytes[16..20].try_into().unwrap());
                    let Some(i) = BINDS.iter().position(|&(_, scan)| scan == scancode) else {
                        return rc;
                    };
                    let mask = self.pad_mask();
                    if self
                        .holds
                        .keyboard(1 << i, kind == EVENT_KEY_DOWN, bytes[13] != 0, mask)
                    {
                        return rc;
                    }
                }
                DEVICE_ADDED => {
                    self.add(i32::from_ne_bytes(bytes[8..12].try_into().unwrap()));
                }
                DEVICE_REMOVED => {
                    let before = self.pad_mask();
                    self.pads
                        .remove(&i32::from_ne_bytes(bytes[8..12].try_into().unwrap()));
                    self.queue_edges(before);
                }
                DEVICE_REMAPPED => {
                    let before = self.pad_mask();
                    let id = i32::from_ne_bytes(bytes[8..12].try_into().unwrap());
                    if let Some(pad) = self.pads.get_mut(&id) {
                        // SDL can change the logical binding without sending a
                        // release for its old action. Retire only this device's
                        // holds and require a fresh edge in the new mapping.
                        pad.block_mapped_state();
                        self.queue_edges(before);
                    }
                }
                AXIS_MOTION => {
                    let i = usize::from(bytes[12]);
                    if i >= 2 {
                        continue;
                    }
                    let id = i32::from_ne_bytes(bytes[8..12].try_into().unwrap());
                    let value = i16::from_ne_bytes(bytes[16..18].try_into().unwrap());
                    let before = self.pad_mask();
                    let Some(pad) = self.pads.get_mut(&id) else {
                        continue;
                    };
                    let scan = if i == 0 { SCAN_LEFT } else { SCAN_UP };
                    pad.stick[i].event(value, self.focused && context.accepts(scan));
                    self.queue_edges(before);
                }
                BUTTON_DOWN | BUTTON_UP => {
                    let Some(i) = BINDS.iter().position(|&(button, _)| button == bytes[12]) else {
                        continue;
                    };
                    let id = i32::from_ne_bytes(bytes[8..12].try_into().unwrap());
                    let before = self.pad_mask();
                    let Some(pad) = self.pads.get_mut(&id) else {
                        continue;
                    };
                    pad.buttons.event(
                        1 << i,
                        kind == BUTTON_DOWN,
                        self.focused && context.accepts(BINDS[i].1),
                    );
                    self.queue_edges(before);
                }
                _ => return rc,
            }
        }
    }
}

fn key_event(index: usize, down: bool) -> Event {
    // Normalize only in-process; no synthetic event is pushed into SDL's queue.
    let mut bytes = [0; 56];
    let kind = if down { EVENT_KEY_DOWN } else { EVENT_KEY_UP };
    bytes[..4].copy_from_slice(&kind.to_ne_bytes());
    bytes[12] = u8::from(down);
    bytes[16..20].copy_from_slice(&BINDS[index].1.to_ne_bytes());
    Event { bytes }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mapping_snapshot_keeps_held_controls_disarmed_until_neutral() {
        let (mut buttons, [mut x, mut y]) = blocked_snapshot(
            |button| button == 0,
            |axis| if axis == 0 { 28_000 } else { 0 },
        );
        let jump = 1 << 4;
        buttons.event(jump, true, true);
        x.event(30_000, true);
        y.event(-30_000, true);
        assert_eq!((buttons.held, x.direction, y.direction), (0, 0, -1));
        buttons.event(jump, false, true);
        x.event(0, true);
        buttons.event(jump, true, true);
        x.event(30_000, true);
        assert_eq!((buttons.held, x.direction), (jump, 1));
    }

    #[test]
    fn left_stick_requires_deliberate_motion_and_releases_at_neutral() {
        let mut axis = StickAxis::default();
        for (value, wanted) in [
            (STICK_PRESS - 1, 0),
            (STICK_PRESS, 1),
            (STICK_PRESS - 1, 1),
            (STICK_RELEASE + 1, 1),
            (STICK_RELEASE, 0),
            (-STICK_PRESS + 1, 0),
            (-STICK_PRESS, -1),
            (i16::MIN, -1),
            (i16::MAX, 1),
            (-STICK_RELEASE - 1, 0),
            (0, 0),
        ] {
            axis.event(value, true);
            assert_eq!(axis.direction, wanted, "sample {value}");
        }
    }

    #[test]
    fn deflected_axes_wait_for_neutral_after_attach_focus_pause_and_reset() {
        let mut axis = StickAxis::default();
        axis.event(STICK_RELEASE + 1, false);
        axis.event(i16::MAX, true);
        axis.event(i16::MIN, true);
        assert_eq!(axis.direction, 0);
        axis.event(-STICK_RELEASE, false);
        axis.event(i16::MIN, true);
        assert_eq!(axis.direction, -1);
        axis.discard();
        axis.event(-STICK_PRESS, true);
        assert_eq!(axis.direction, 0);
        axis.event(0, true);
        axis.event(STICK_PRESS, true);
        assert_eq!(axis.direction, 1);
        axis.event(STICK_PRESS, false);
        axis.event(i16::MAX, true);
        assert_eq!(axis.direction, 0);
        axis.event(0, false);
        axis.event(STICK_PRESS, true);
        assert_eq!(axis.direction, 1);
    }

    #[test]
    fn button_blocks_until_actual_release_after_focus_and_reset() {
        let mut state = ButtonState::default();
        state.event(1, true, true);
        state.discard();
        state.event(1, true, true);
        state.event(2, true, false);
        assert_eq!(state.held, 0);
        state.event(1, false, false);
        state.event(1, true, true);
        state.event(2, true, true);
        assert_eq!(state.held, 1);
    }

    #[test]
    fn mixed_keyboard_and_pad_edges_do_not_release_the_other_source() {
        let mut state = Holds::default();
        assert!(state.keyboard(1, true, false, 0));
        assert_eq!(state.pad_edges(0, 3), (2, 0));
        assert!(!state.keyboard(1, false, false, 3));
        assert_eq!(state.pad_edges(3, 0), (0, 3));
        assert!(!state.keyboard(2, true, false, 2));
        assert_eq!(state.pad_edges(3, 0), (0, 1));
        assert!(state.keyboard(2, false, false, 0));
    }
    #[test]
    fn keyboard_repeat_cannot_reclaim_discarded_ownership() {
        let mut state = Holds::default();
        for bit in [1, 2, 1 << 4] {
            assert!(!state.keyboard(bit, true, true, 0));
            assert_eq!(state.pad_edges(0, bit), (bit, 0));
            assert!(!state.keyboard(bit, true, true, bit));
            assert_eq!(state.pad_edges(bit, 0), (0, bit));
            assert!(state.keyboard(bit, true, false, 0));
            assert!(state.keyboard(bit, true, true, 0));
            assert_eq!(state.pad_edges(0, bit), (0, 0));
            assert!(state.keyboard(bit, false, false, 0));
            assert!(!state.keyboard(bit, true, true, 0));
            assert_eq!(state.pad_edges(0, bit), (bit, 0));
        }
    }

    #[test]
    fn overlay_button_cannot_steal_keyboard_or_rearm_across_resume() {
        let i = BINDS
            .iter()
            .position(|&(_, scan)| scan == SCAN_SPACE)
            .unwrap();
        let bit = 1 << i;
        let mut state = ButtonState::default();
        for context in [PadContext::RidgeFirstPage, PadContext::Pause] {
            state.event(bit, true, context.accepts(SCAN_SPACE));
            assert_eq!(state.held, 0);
            let mut keys = Holds::default();
            assert!(keys.keyboard(bit, true, false, state.held));
            assert!(keys.keyboard(bit, false, false, state.held));
            state.event(bit, true, PadContext::Room.accepts(SCAN_SPACE));
            assert_eq!(state.held, 0);
            state.event(bit, false, context.accepts(SCAN_SPACE));
            assert_eq!(state.blocked, 0);
        }
        assert!(!PadContext::Pause.accepts(SCAN_DOWN));
        assert!(PadContext::RidgeFirstPage.accepts(SCAN_RIGHT));
        state.event(bit, true, PadContext::Room.accepts(SCAN_SPACE));
        assert_eq!(state.held, bit);
    }
}
