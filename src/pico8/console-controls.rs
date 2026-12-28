#[test]
#[ignore = "needs CELESTE_GAME with the Resort map"]
fn pico8_resort_talk_suspends_at_machine_and_returns_control() {
    let mut level = start_at("3-CelestialResort", "11-a", (5880, 0));
    play(&mut level, "20\n", |_| {});
    assert!(level.by_talker());
    play(&mut level, "1 talk dash\n", |_| {});
    for _ in 0..180 {
        if level.take_pico8() {
            assert_eq!(level.player.position(), (5874, 0));
            assert_eq!(level.player.state(), State::Dummy);
            assert_eq!(level.player.facing, crate::player::Facing::Right);
            assert!(!level.take_pico8());
            level.return_from_pico8();
            play(&mut level, "30\n", |_| {});
            assert_eq!(level.player.state(), State::Normal);
            assert_eq!(level.save.session().level, "11-a");
            return;
        }
        assert_eq!(level.tick(&Input::default()), Flow::Continue);
    }
    panic!("the console did not open Classic");
}
