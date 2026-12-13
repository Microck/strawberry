//! Old Site A opt-in pause; the selected row must have been presented.

use super::*;

pub(super) struct Pause<'a> {
    text: chapter_menu::LabelFont<'a>,
    input: PauseInput,
}

#[derive(Default)]
struct PauseInput {
    shown: bool,
    choice: bool,
    confirm_held: bool,
    focused: bool,
}

impl PauseInput {
    fn focus(&mut self, focused: bool) {
        self.focused = focused;
        self.shown = false;
        self.confirm_held = false;
    }

    fn event(&mut self, scan: i32, held: bool, repeat: bool, earned: bool) -> Option<Decision> {
        if !self.focused {
            return None;
        }
        // Cancel is safe before any row has been presented. Only confirmation
        // and navigation require a rendered selection.
        if scan == SCAN_ESCAPE {
            return (held && !repeat).then_some(Decision::Resume);
        }
        if scan == SCAN_RETURN {
            let previous = std::mem::replace(&mut self.confirm_held, held);
            return (self.shown && held && !previous && !repeat && (!self.choice || earned))
                .then_some(if self.choice {
                    Decision::SaveQuit
                } else {
                    Decision::Resume
                });
        }
        if !self.shown || !held || repeat {
            return None;
        }
        match scan {
            SCAN_UP if self.choice => {
                self.choice = false;
                self.shown = false;
            }
            SCAN_DOWN if !self.choice => {
                self.choice = true;
                self.shown = false;
            }
            _ => {}
        }
        None
    }
}

impl<'a> Pause<'a> {
    pub(super) fn open(
        renderer: &'a Renderer,
        content: &Path,
        confirm_held: bool,
    ) -> Result<Self, String> {
        Ok(Self {
            text: chapter_menu::LabelFont::load(renderer, content)?,
            input: PauseInput {
                confirm_held,
                focused: true,
                ..PauseInput::default()
            },
        })
    }

    pub(super) fn focus(&mut self, focused: bool) {
        self.input.focus(focused);
    }

    pub(super) fn event(
        &mut self,
        scan: i32,
        held: bool,
        repeat: bool,
        earned: bool,
    ) -> Option<Decision> {
        self.input.event(scan, held, repeat, earned)
    }

    pub(super) fn draw(
        &mut self,
        renderer: &Renderer,
        window: &Window,
        earned: bool,
    ) -> Result<(), String> {
        renderer.color((20, 19, 38))?;
        check(unsafe { SDL_RenderClear(renderer.0.as_ptr()) })?;
        self.text.draw("Paused", 34, 24, 0.41, (252, 227, 240))?;
        for (i, label) in ["Continue", "Save & Quit"].into_iter().enumerate() {
            let y = 66 + 26 * i as i32;
            if self.input.choice == (i == 1) {
                renderer.color((146, 64, 139))?;
                renderer.fill(28, y, WIDTH - 56, 22)?;
            }
            let color = if i == 1 && !earned {
                (140, 136, 158)
            } else {
                (244, 238, 250)
            };
            self.text.draw(label, 39, y + 3, 0.32, color)?;
        }
        self.text
            .draw("Up / Down    Enter    Esc", 35, 155, 0.18, (172, 173, 209))?;
        unsafe {
            SDL_SetWindowTitle(
                window.0.as_ptr(),
                if self.input.choice {
                    c"Strawberry preview | Pause | Save & Quit".as_ptr()
                } else {
                    c"Strawberry preview | Pause | Continue".as_ptr()
                },
            )
        };
        unsafe { SDL_RenderPresent(renderer.0.as_ptr()) };
        self.input.shown = true;
        Ok(())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Decision {
    Resume,
    SaveQuit,
}

/// Consume the Escape press that cancelled pause, even after pause is gone.
#[derive(Default)]
pub(super) struct ResumeEscape {
    needs_release: bool,
}

impl ResumeEscape {
    pub(super) fn resumed_with(&mut self, scan: i32) {
        self.needs_release |= scan == SCAN_ESCAPE;
    }

    pub(super) fn focus_lost(&mut self) {
        self.needs_release = false;
    }

    pub(super) fn consumes(&mut self, scan: i32, held: bool, repeat: bool, focused: bool) -> bool {
        if scan != SCAN_ESCAPE {
            return false;
        }
        if !held {
            self.needs_release = false;
            return false;
        }
        !focused || repeat || self.needs_release
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancel_does_not_wait_for_presentation_but_confirm_and_navigation_do() {
        let start = || PauseInput {
            shown: true,
            focused: true,
            ..PauseInput::default()
        };
        let mut pause = start();
        assert_eq!(pause.event(SCAN_DOWN, true, false, true), None);
        assert!(pause.choice);
        assert!(!pause.shown);
        assert_eq!(pause.event(SCAN_UP, true, false, true), None);
        assert!(pause.choice);
        assert_eq!(pause.event(SCAN_ESCAPE, true, true, true), None);
        assert_eq!(
            pause.event(SCAN_ESCAPE, true, false, true),
            Some(Decision::Resume)
        );
        let mut pause = start();
        assert_eq!(pause.event(SCAN_DOWN, true, false, true), None);
        assert_eq!(pause.event(SCAN_RETURN, true, false, true), None);
        pause.shown = true;
        assert_eq!(pause.event(SCAN_RETURN, true, true, true), None);
        assert_eq!(pause.event(SCAN_RETURN, false, false, true), None);
        assert_eq!(
            pause.event(SCAN_RETURN, true, false, true),
            Some(Decision::SaveQuit)
        );
    }

    #[test]
    fn resume_escape_consumes_the_old_press_and_rearms_after_release_or_focus() {
        let mut esc = ResumeEscape::default();
        assert!(!esc.consumes(SCAN_ESCAPE, true, false, true));
        esc.resumed_with(SCAN_ESCAPE);
        assert!(esc.consumes(SCAN_ESCAPE, true, true, true));
        assert!(esc.consumes(SCAN_ESCAPE, true, false, true));
        assert!(!esc.consumes(SCAN_P, true, false, true));
        assert!(!esc.consumes(SCAN_ESCAPE, false, false, true));
        assert!(!esc.consumes(SCAN_ESCAPE, true, false, true));
        esc.resumed_with(SCAN_ESCAPE);
        esc.focus_lost();
        assert!(esc.consumes(SCAN_ESCAPE, true, false, false));
        assert!(esc.consumes(SCAN_ESCAPE, true, true, true));
        assert!(!esc.consumes(SCAN_ESCAPE, true, false, true));
        esc.resumed_with(SCAN_RETURN);
        assert!(!esc.consumes(SCAN_ESCAPE, true, false, true));
    }

    #[test]
    fn an_unfocused_pause_cannot_be_cancelled_or_confirmed() {
        let mut pause = PauseInput {
            shown: true,
            choice: true,
            focused: true,
            ..PauseInput::default()
        };
        pause.focus(false);
        assert_eq!(pause.event(SCAN_ESCAPE, true, false, true), None);
        assert_eq!(pause.event(SCAN_RETURN, true, false, true), None);
        pause.focus(true);
        assert_eq!(pause.event(SCAN_RETURN, true, false, true), None);
        assert_eq!(
            pause.event(SCAN_ESCAPE, true, false, true),
            Some(Decision::Resume)
        );
    }
}
