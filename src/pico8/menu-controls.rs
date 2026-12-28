use super::{Console, MainEntry::*, MainMenu};
use crate::settings::{Host, Settings};

#[test]
fn pico8_locked_menu_indices_and_unlocked_insert() {
    let settings = Settings::new(Host {
        display: (1920, 1080),
        translate: &|key| key,
    });
    let console = Console::new(settings, None);
    let locked = MainMenu::new(&console);
    assert!(locked.entries == [Climb, Options, Credits, Exit]);
    assert!(console.unlock_pico8());
    let unlocked = MainMenu::new(&console);
    assert!(unlocked.entries == [Climb, Pico8, Options, Credits, Exit]);
    assert_eq!(unlocked.eases.len(), unlocked.entries.len());
}
