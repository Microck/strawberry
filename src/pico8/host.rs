//! Application-side ownership of the suspended level or menu.
use super::{Application, Audio, Frame, Game, Input};
use strawberry::pico8::Emulator;
use strawberry::runtime::Button;

pub(super) enum Scene {
    Playing { game: Box<Emulator>, first: bool },
    Unlocked { ticks: u8, closing: bool },
}

impl Scene {
    pub(super) fn draw(&self, app: &Application<'_>, frame: &mut Frame) {
        match self {
            Self::Playing { game, .. } => {
                game.draw(frame);
                if let Some(row) = game.paused_row() {
                    app.art.draw_pico8_overlay(frame, Some(row), 1.0);
                }
            }
            Self::Unlocked { ticks, .. } => {
                let (_, level) = app.level.as_ref().expect("only the Resort unlocks Classic");
                level.draw(frame);
                app.art
                    .draw_pico8_overlay(frame, None, *ticks as f32 / 30.0);
            }
        }
    }

    pub(super) fn trace(&self, line: &mut String) {
        match self {
            Self::Playing { game, .. } => game.trace(line),
            Self::Unlocked { .. } => line.push_str("PICO-8\tUnlocked"),
        }
    }
}

impl Application<'_> {
    pub(super) fn start_pico8(&mut self) {
        let assists = self
            .level
            .as_ref()
            .map(|(_, level)| level.save().assists)
            .unwrap_or_default();
        let loaded = Emulator::load(
            &self.setup.content,
            &self.setup.console.settings.borrow(),
            assists,
        );
        match loaded {
            Ok(game) => {
                let first = self.level.is_some() && self.setup.console.unlock_pico8();
                self.sound(Emulator::start_audio);
                self.pico8 = Some(Scene::Playing {
                    game: Box::new(game),
                    first,
                });
            }
            Err(error) => {
                eprintln!("strawberry: cannot open PICO-8: {error}");
                self.return_from_pico8();
            }
        }
    }

    fn return_from_pico8(&mut self) {
        if let Some((_, level)) = &mut self.level {
            level.return_from_pico8();
        } else if let Some(menu) = &mut self.menu {
            menu.return_from_pico8();
        }
    }

    pub(super) fn tick_pico8(&mut self, input: &Input) {
        let mut scene = self.pico8.take().expect("Classic owns this tick");
        match &mut scene {
            Scene::Playing { game, first } => {
                let exit = game.tick(input);
                self.sound(|audio| game.update_audio(audio));
                if exit {
                    self.return_from_pico8();
                    if *first {
                        self.pico8 = Some(Scene::Unlocked {
                            ticks: 0,
                            closing: false,
                        });
                    }
                    return;
                }
            }
            Scene::Unlocked { ticks, closing } => {
                self.sound(Audio::update);
                if *closing {
                    *ticks -= 1;
                    if *ticks == 0 {
                        return;
                    }
                } else if *ticks < 30 {
                    *ticks += 1;
                } else if input.pressed.has(Button::Confirm) {
                    *closing = true;
                }
            }
        }
        self.pico8 = Some(scene);
    }
}
