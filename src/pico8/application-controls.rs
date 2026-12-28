#[test]
#[ignore = "needs CELESTE_GAME with the installed cartridge"]
fn pico8_unlock_persists_and_menu_exit_restores_selection() {
    let folder = TestFolder::new("pico8");
    let content = std::env::var_os("CELESTE_GAME").unwrap();
    let args = [
        content,
        "--save".into(),
        folder.path().as_os_str().to_owned(),
    ];
    let options = Options::parse(args.into_iter()).unwrap();
    let first = Setup::new(&options, NO_LIMIT).unwrap();
    assert!(first.console.unlock_pico8());
    let setup = Setup::new(&options, NO_LIMIT).unwrap();
    assert!(setup.console.settings.borrow().pico8_on_main_menu);
    assert!(!setup.console.unlock_pico8());
    let mut game = Application::new(&setup, None).unwrap();
    choose(&mut game, "Title", "confirm");
    choose(&mut game, "Main\t0", "menu-down");
    choose(&mut game, "Main\t1", "confirm");
    play(&mut game, "260\n");
    assert_eq!(state(&game), "PICO-8\tTitle");
    play(&mut game, "1 pause\n1 menu-down\n1\n1 menu-down\n");
    assert_eq!(state(&game), "PICO-8\tPause\t2");
    game.draw(&mut Frame::default());
    play(&mut game, "1 confirm\n60\n");
    assert_eq!(state(&game), "Menu\tMain\t1");
    assert!(game.level.is_none());
    assert!(!setup.store.as_ref().unwrap().path(Slot::First).exists());
}

#[test]
#[ignore = "needs CELESTE_GAME with the Resort map and installed cartridge"]
fn pico8_first_resort_launch_saves_only_settings_and_shows_unlock_once() {
    let folder = TestFolder::new("pico8-level");
    let args = [
        std::env::var_os("CELESTE_GAME").unwrap(),
        "--save".into(),
        folder.path().as_os_str().to_owned(),
        "--map".into(),
        "3-CelestialResort".into(),
        "--room".into(),
        "11-a".into(),
    ];
    let options = Options::parse(args.into_iter()).unwrap();
    let setup = Setup::new(&options, NO_LIMIT).unwrap();
    let mut game = Application::new(&setup, None).unwrap();
    let before = state(&game);
    let path = setup.store.as_ref().unwrap().path(Slot::First);
    let save = fs::read(&path).ok();
    assert!(!setup.console.settings.borrow().pico8_on_main_menu);
    let quit = "40\n1 pause\n1 menu-up\n1 confirm\n34\n";
    game.start_pico8();
    assert!(
        Setup::new(&options, NO_LIMIT)
            .unwrap()
            .console
            .settings
            .borrow()
            .pico8_on_main_menu
    );
    play(&mut game, quit);
    assert_eq!(state(&game), "PICO-8\tUnlocked");
    play(&mut game, "30\n1 confirm\n30\n");
    assert_eq!(state(&game), before);
    assert_eq!(fs::read(&path).ok(), save);
    game.start_pico8();
    play(&mut game, "40\n1 pause\n1 menu-up\n1 confirm\n33\n");
    assert_eq!(state(&game), before);
}
