use super::*;
use crate::pico8::{self, Emulator};
use crate::runtime::{Content, Frame, Input, Replay};
use crate::settings::{Host, Settings};

fn host() -> Host<'static> {
    Host {
        display: (1920, 1080),
        translate: &|key| key,
    }
}

fn install() -> Content {
    let path = std::env::var_os("CELESTE_GAME").unwrap();
    Content::open(std::path::Path::new(&path)).unwrap()
}

fn step(game: &mut Classic, map: &Map, rng: &mut Random, pad: Pad) -> Vec<Cue> {
    let mut cues = Vec::new();
    game.update(map, pad, rng, &mut cues, ScreenShake::Off);
    cues
}

#[test]
fn pico8_title_run_berry_jump_dash_and_cross_room() {
    let mut map = Map(vec![0; 8192]);
    for x in 0..32 {
        map.0[3 * 128 + x] = 32;
    }
    map.0[2 * 128 + 1] = 1;
    map.0[2 * 128 + 3] = 26;
    map.0[2 * 128 + 17] = 1;
    let mut rng = Random::new(1);
    let mut cues = Vec::new();
    let mut game = Classic::new(&map, &mut rng, &mut cues);
    assert_eq!((game.room, cues), (31, vec![Cue::Music(40)]));
    let idle = Pad::default();
    let jump = Pad { jump: true, ..idle };
    assert_eq!(
        step(&mut game, &map, &mut rng, jump),
        [Cue::Music(-1), Cue::Effect(38)]
    );
    for _ in 0..79 {
        step(&mut game, &map, &mut rng, idle);
    }
    assert_eq!(game.room, 0);
    for _ in 0..70 {
        step(&mut game, &map, &mut rng, idle);
    }
    assert_eq!(game.player.unwrap().body.pos, vec2(8.0, 16.0));
    let right = Pad { x: 1, ..idle };
    let mut picked = false;
    for _ in 0..12 {
        picked |= step(&mut game, &map, &mut rng, right).contains(&Cue::Effect(13));
    }
    assert!(picked && game.player.unwrap().body.pos.x > 24.0);
    assert_eq!(game.fruit, 1);
    step(&mut game, &map, &mut rng, jump);
    assert_eq!(game.player.unwrap().body.speed.y, -2.0);
    let dash = Pad {
        aim: vec2(0.0, -1.0),
        dash: true,
        ..idle
    };
    step(&mut game, &map, &mut rng, dash);
    let p = game.player.unwrap();
    assert!(p.body.pos.y < 16.0);
    assert_eq!((p.dashes, p.body.speed.y, game.freeze), (0, -5.0, 2));
    for _ in 0..12 {
        step(&mut game, &map, &mut rng, idle);
    }
    assert_eq!(game.room, 1);
    assert!(game.spawn.is_some());
    game.load(0, &map, &mut rng, &mut Vec::new());
    assert!(!game.objects.iter().any(|o| matches!(o.kind, Fruit { .. })));
}

#[test]
fn pico8_spike_death_reloads_room_and_keeps_double_dash() {
    let mut map = Map(vec![0; 8192]);
    map.0[12 * 128 + 1] = 1;
    map.0[12 * 128 + 3] = 17;
    map.0[13 * 128 + 1] = 34; // Room 0 floor under the spawn.
    let mut rng = Random::new(7);
    let mut game = Classic::new(&map, &mut rng, &mut Vec::new());
    game.room = 0;
    game.max_dash = 2;
    let mut p = Player::default();
    p.body.pos = vec2(24.0, 96.0);
    p.body.speed.y = -1.0;
    assert!(!p.spikes(&map, 0));
    p.body.speed.y = 0.0;
    game.player = Some(p);
    assert_eq!(
        step(&mut game, &map, &mut rng, Pad::default()),
        [Cue::Effect(0)]
    );
    assert_eq!(game.deaths, 1);
    for _ in 0..15 {
        step(&mut game, &map, &mut rng, Pad::default());
    }
    assert!(game.spawn.is_some());
    for _ in 0..50 {
        step(&mut game, &map, &mut rng, Pad::default());
    }
    assert_eq!(game.player.unwrap().dashes, 2);
}

#[test]
fn pico8_settings_unlock_round_trips_once() {
    let mut settings = Settings::new(host());
    assert!(!settings.pico8_on_main_menu);
    assert!(settings.unlock_pico8());
    let mut decoded = Settings::decode(&settings.encode(), host()).unwrap();
    assert_eq!(settings, decoded);
    assert!(!decoded.unlock_pico8());
}

const EFFECTS: [u8; 21] = [
    0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 13, 14, 15, 16, 23, 35, 37, 38, 51, 54, 55,
];

#[test]
fn pico8_routes_keep_sfx61_on_the_music_channel() {
    let mut paths = std::collections::BTreeSet::from([pico8::MACHINE, pico8::CLOSEUP, pico8::BOOT]);
    for (index, suffix) in [
        (0, "pico8_mus_01"),
        (10, "pico8_mus_03"),
        (20, "pico8_mus_02"),
        (30, "sfx61"),
        (40, "pico8_mus_00"),
    ] {
        assert_eq!(pico8::music(index), format!("event:/classic/{suffix}"));
        paths.insert(pico8::music(index));
    }
    for id in EFFECTS {
        assert_eq!(pico8::effect(id), format!("event:/classic/sfx{id}"));
        paths.insert(pico8::effect(id));
    }
    assert_eq!(paths.len(), 29);
    assert_eq!(pico8::music(-1), "");
}

#[test]
#[ignore = "needs CELESTE_GAME and the installed FMOD banks"]
fn pico8_all_routes_open_in_the_installed_banks() {
    use crate::audio::{Audio, Output, Stop};
    let root = std::env::var_os("CELESTE_GAME").unwrap();
    let mut audio = Audio::open(std::path::Path::new(&root), Output::Silent).unwrap();
    let machine = audio
        .play_loop(pico8::MACHINE, Some((0.0, 0.0)), &[])
        .unwrap();
    audio.stop(machine, Stop::Cut);
    Emulator::start_audio(&mut audio).unwrap();
    audio.play(pico8::BOOT, None, &[]).unwrap();
    for index in [40, 0, 30, 20, 10] {
        audio.set_music(pico8::music(index), &[]).unwrap();
        assert_eq!(audio.music(), pico8::music(index));
    }
    for id in EFFECTS {
        audio.play(pico8::effect(id), None, &[]).unwrap();
    }
    audio.update().unwrap();
}

#[test]
#[ignore = "needs CELESTE_GAME with the original executable and Gameplay atlas"]
fn pico8_installed_map_art_boot_and_reset() {
    let mut emulator =
        Emulator::load(&install(), &Settings::new(host()), Default::default()).unwrap();
    let mut frame = Frame::default();
    emulator.draw(&mut frame);
    for _ in 0..40 {
        assert!(!emulator.tick(&Input::default()));
    }
    emulator.draw(&mut frame);
    let before = frame.hash();
    for _ in 40..220 {
        assert!(!emulator.tick(&Input::default()));
    }
    assert_eq!(emulator.game.as_ref().unwrap().room, 31);
    emulator.tick(&Input::default());
    emulator.draw(&mut frame);
    assert_ne!(before, frame.hash());
    for input in Replay::parse("2 jump\n280\n").unwrap().0 {
        emulator.tick(&input);
    }
    let game = emulator.game.as_ref().unwrap();
    assert_eq!(game.room, 0);
    assert_eq!(game.player.unwrap().body.pos, vec2(8.0, 96.0));
    for input in Replay::parse("1 pause\n1 menu-down\n1 confirm\n")
        .unwrap()
        .0
    {
        assert!(!emulator.tick(&input));
    }
    for _ in 0..40 {
        if emulator.game.is_none() {
            break;
        }
        assert!(!emulator.tick(&Input::default()));
    }
    assert!(emulator.game.is_none());
    assert_eq!(emulator.boot_frame, 0);
    let mut rng = Random::new(9);
    let mut game = Classic::new(&emulator.map, &mut rng, &mut Vec::new());
    for room in 0..=30 {
        game.load(room, &emulator.map, &mut rng, &mut Vec::new());
        assert!(game.spawn.is_some(), "missing spawn in room {room}");
        game.draw(
            &emulator.map,
            &mut emulator.screen,
            Pad::default(),
            &mut rng,
            &mut Vec::new(),
            false,
        );
        if room == 21 {
            assert!(game.objects.iter().any(|o| matches!(o.kind, BigChest(_))));
        }
    }
    assert!(game.objects.iter().any(|o| matches!(o.kind, Flag(false))));
}

#[test]
#[ignore = "needs CELESTE_GAME with the original executable and Gameplay atlas"]
fn pico8_installed_big_chest_orb_and_summit_flag() {
    let mut emulator =
        Emulator::load(&install(), &Settings::new(host()), Default::default()).unwrap();
    let mut rng = Random::new(8);
    let mut cues = Vec::new();
    let map = &emulator.map;
    let mut game = Classic::new(map, &mut rng, &mut cues);
    game.load(21, map, &mut rng, &mut cues);
    game.spawn = None;
    let mut p = Player {
        dashes: 1,
        sprite: 1,
        ..Player::default()
    };
    p.body.pos = vec2(68.0, 80.0);
    game.player = Some(p);
    for _ in 0..72 {
        game.update(map, Pad::default(), &mut rng, &mut cues, ScreenShake::Off);
        game.draw(
            map,
            &mut emulator.screen,
            Pad::default(),
            &mut rng,
            &mut cues,
            false,
        );
    }
    assert!(cues.contains(&Cue::Effect(37)));
    let orb = game
        .objects
        .iter()
        .find(|o| matches!(o.kind, Orb { speed, .. } if speed == 0.0))
        .unwrap()
        .at;
    game.player.as_mut().unwrap().body.pos = orb;
    game.draw(
        map,
        &mut emulator.screen,
        Pad::default(),
        &mut rng,
        &mut cues,
        false,
    );
    assert_eq!(game.max_dash, 2);
    assert_eq!(game.player.unwrap().dashes, 2);
    assert!(cues.contains(&Cue::Effect(51)));
    for _ in 0..45 {
        game.update(map, Pad::default(), &mut rng, &mut cues, ScreenShake::Off);
    }
    assert!(cues.contains(&Cue::Music(10)));
    game.load(30, map, &mut rng, &mut cues);
    game.spawn = None;
    p.body.pos = vec2(61.0, 48.0);
    game.player = Some(p);
    game.draw(
        map,
        &mut emulator.screen,
        Pad::default(),
        &mut rng,
        &mut cues,
        false,
    );
    assert!(cues.contains(&Cue::Effect(55)));
    assert!(game.objects.iter().any(|o| matches!(o.kind, Flag(true))));
    let seconds = game.seconds;
    for _ in 0..60 {
        game.update(map, Pad::default(), &mut rng, &mut cues, ScreenShake::Off);
    }
    assert_eq!(game.seconds, seconds);
}
