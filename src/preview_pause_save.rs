//! Old Site A opt-in pause; the selected row must have been presented.

use super::*;

pub(super) struct Pause<'a> {
    text: chapter_menu::LabelFont<'a>,
    shown: bool,
    choice: bool,
    confirm_held: bool,
    focused: bool,
}

impl<'a> Pause<'a> {
    pub(super) fn open(
        renderer: &'a Renderer,
        content: &Path,
        confirm_held: bool,
    ) -> Result<Self, String> {
        Ok(Self {
            text: chapter_menu::LabelFont::load(renderer, content)?,
            shown: false,
            choice: false,
            confirm_held,
            focused: true,
        })
    }

    pub(super) fn focus(&mut self, focused: bool) {
        self.focused = focused;
        self.shown = false;
        self.confirm_held = false;
    }

    pub(super) fn event(
        &mut self,
        scan: i32,
        held: bool,
        repeat: bool,
        earned: bool,
    ) -> Option<Decision> {
        if !self.focused {
            return None;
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
            SCAN_ESCAPE => Some(Decision::Resume),
            SCAN_UP if self.choice => {
                self.choice = false;
                self.shown = false;
                None
            }
            SCAN_DOWN if !self.choice => {
                self.choice = true;
                self.shown = false;
                None
            }
            _ => None,
        }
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
            if self.choice == (i == 1) {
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
                if self.choice {
                    c"Strawberry preview | Pause | Save & Quit".as_ptr()
                } else {
                    c"Strawberry preview | Pause | Continue".as_ptr()
                },
            )
        };
        unsafe { SDL_RenderPresent(renderer.0.as_ptr()) };
        self.shown = true;
        Ok(())
    }
}

pub(super) enum Decision {
    Resume,
    SaveQuit,
}
