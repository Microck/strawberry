//! Puts a running level aside and goes back to it.
//!
//! Most of a level is plain data, and a snapshot is a copy of it that shares
//! the art. The exception is a scene whose script runs: the compiler keeps what
//! such a script has yet to do in a form that cannot be copied. But a level goes
//! by nothing except its input. So it notes that, and now and then keeps a copy
//! of itself from a tick without a script. From there, the same input leads to
//! the same place in the script.

use super::*;

/// Ticks of notes after which a level makes a new copy to go on from.
/// It takes well under a millisecond, and bounds what [`Level::restore`] has to
/// play again once a script runs.
const COPY_AFTER: u32 = 1200;
/// Ticks to wait if a script runs just then.
const COPY_RETRY: u32 = 60;

/// A level at the end of a tick: see [`Level::snapshot`].
#[derive(Clone)]
pub struct LevelSnapshot {
    history: History,
    /// Whether the level was drawn since its last tick.
    is_drawn: bool,
    /// What going back must arrive at.
    check: Check,
}

type Check = (String, Random);

/// Where a level can be played from again, and all that it was told since.
#[derive(Clone, Default)]
pub(super) struct History {
    /// Only missing in the copies that others start from.
    start: Option<Rc<Start>>,
    steps: Vec<Step>,
    /// How many ticks `steps` holds, and with how many to try for a new start.
    ticks: u32,
    copy_at: u32,
}

enum Start {
    /// The way into the level, whose first tick may have a script already.
    Opening(Box<Opening>),
    /// A copy without scripts, and the settings of then.
    Copy(Box<Level>, Settings),
}

/// Something that a level goes by.
#[derive(Clone)]
enum Step {
    /// This many ticks with the same input, and whether the level was drawn
    /// before each, which a few things go by: see [`Game::skip_draw`].
    Ticks(Input, bool, u32),
    /// What its owner did to it between two ticks.
    Change(Rc<dyn Fn(&mut Level)>),
}

/// What [`Level::open`] has loaded and [`Level::assemble`] sets up.
#[derive(Clone)]
pub(super) struct Opening {
    pub(super) is_opening: bool,
    pub(super) entry: LevelEntry,
    pub(super) settings: Settings,
    pub(super) poem: Option<String>,
    pub(super) side_notice: String,
    pub(super) art: Rc<MenuArt>,
    pub(super) content: Content,
    pub(super) store: Option<(SaveStore, Slot)>,
    pub(super) map: Rc<Map>,
    pub(super) rooms: Rc<rooms::World>,
    pub(super) atlas: Rc<Atlas>,
    pub(super) textures: Rc<Vec<Image>>,
    pub(super) tile_art: Rc<TileArt>,
    pub(super) player_art: Rc<PlayerArt>,
    pub(super) interface: Rc<Interface>,
    pub(super) lines: Rc<HashMap<String, Text>>,
    pub(super) terrain: Terrain,
    pub(super) scenery: Scenery,
    pub(super) tutorials: playback::Tutorials,
    pub(super) script: Option<Script>,
    pub(super) credits: Option<credits::Credits>,
    pub(super) start_level: String,
    pub(super) strawberries: usize,
    pub(super) save: SaveData,
    pub(super) timer: LevelTimer,
    pub(super) room: RoomId,
    pub(super) spawn: Point,
}

impl History {
    pub(super) fn begin(opening: Opening) -> History {
        History::from(Rc::new(Start::Opening(Box::new(opening))))
    }

    fn from(start: Rc<Start>) -> History {
        History {
            start: Some(start),
            steps: Vec::new(),
            ticks: 0,
            copy_at: COPY_AFTER,
        }
    }

    fn note_tick(&mut self, input: Input, is_drawn: bool) {
        self.ticks += 1;
        match self.steps.last_mut() {
            Some(Step::Ticks(last, drawn, count)) if (*last, *drawn) == (input, is_drawn) => {
                *count += 1;
            }
            _ => self.steps.push(Step::Ticks(input, is_drawn, 1)),
        }
    }

    /// Plays everything again.
    fn play(&self) -> Level {
        let start = self.start.as_ref().expect("a level in play has a start");
        let (mut level, settings) = match &**start {
            Start::Opening(opening) => {
                let mut level = Level::assemble(opening).expect("the level opened before");
                level.raise_curtain();
                (level, &opening.settings)
            }
            Start::Copy(level, settings) => {
                (level.copy().expect("it was copied before"), settings)
            }
        };
        level.history = History::from(start.clone());
        let store = level.store.take();
        level.store = store.as_ref().map(|(store, slot)| (store.rehearsal(), *slot));
        let art = level.art.clone();
        art.console().rehearse(settings.clone(), || {
            for step in &self.steps {
                match step {
                    Step::Ticks(input, is_drawn, count) => {
                        for _ in 0..*count {
                            if *is_drawn {
                                level.skip_draw();
                            }
                            level.tick(input);
                        }
                    }
                    Step::Change(change) => level.change(change.clone()),
                }
            }
        });
        level.store = store;
        level
    }
}

impl Level {
    /// Remembers all of the level's state: the player, the room and everything in
    /// it, the chapter's scenes, the session, the timers and the random numbers.
    ///
    /// ```ignore
    /// let before = level.snapshot();
    /// try_something(&mut level);
    /// level.restore(&before);
    /// ```
    pub fn snapshot(&self) -> LevelSnapshot {
        LevelSnapshot {
            history: self.from_here().unwrap_or_else(|| self.history.clone()),
            is_drawn: self.is_drawn.get(),
            check: self.check(),
        }
    }

    /// Goes back to `snapshot`, which can be of another level and be used again.
    /// The same input then gives the same ticks and the same pictures.
    ///
    /// It is a copy, unless the snapshot was taken while a scene's script ran.
    /// Then the ticks since the last copy run again, about 1200 at most for all
    /// but the longest scenes.
    ///
    /// What is outside of the level stays: files, the player's settings, and
    /// sound, where loops stop and the music becomes that of the session.
    ///
    /// # Panics
    ///
    /// If those ticks lead elsewhere, which would be a bug.
    pub fn restore(&mut self, snapshot: &LevelSnapshot) {
        let mut level = snapshot.history.play();
        if snapshot.is_drawn {
            level.skip_draw();
        }
        assert!(
            level.check() == snapshot.check,
            "the level did not come back to its snapshot: {:?} is not {:?}",
            level.check().0,
            snapshot.check.0,
        );
        if let Some((audio, music)) = self.sound.take() {
            for (sound, _) in self.lasting.values() {
                audio.stop(*sound, Stop::Cut);
            }
            level.sound = Some((audio, music));
        }
        *self = level;
        self.with_music(|music, audio, session| music.apply(audio, session));
    }

    /// Notes the coming tick, and starts the notes anew if there are many.
    pub(super) fn note_tick(&mut self, input: &Input) {
        if self.history.ticks >= self.history.copy_at {
            match self.from_here() {
                Some(start) => self.history = start,
                None => self.history.copy_at += COPY_RETRY,
            }
        }
        if self.pause.is_some() {
            // The options for keys take those as they are.
            let presses = self.art.console().presses();
            if presses != (None, None) {
                let press = move |level: &mut Level| level.art.console().press_again(presses);
                self.history.steps.push(Step::Change(Rc::new(press)));
            }
        }
        self.history.note_tick(*input, self.is_drawn.replace(false));
    }

    /// Makes a change from outside of a tick, and notes it.
    pub(super) fn change(&mut self, change: Rc<dyn Fn(&mut Level)>) {
        change(self);
        self.history.steps.push(Step::Change(change));
    }

    /// This tick to start from, unless a script runs.
    fn from_here(&self) -> Option<History> {
        // Stories are where scripts run, and quick to copy.
        let place = &self.place;
        runtime::copy_whole(|| {
            let _ = (place.story.clone(), place.leaving.clone(), self.intro.clone());
        })?;
        let settings = self.art.console().settings.borrow().clone();
        let copy = Start::Copy(Box::new(self.copy()?), settings);
        Some(History::from(Rc::new(copy)))
    }

    fn check(&self) -> Check {
        let mut line = String::new();
        self.trace(&mut line);
        (line, self.random.clone())
    }

    /// All of the level but its sound. `None` if a script runs. This lists every
    /// field, so that a new one cannot be forgotten.
    fn copy(&self) -> Option<Level> {
        runtime::copy_whole(|| Level {
            map: self.map.clone(),
            rooms: self.rooms.clone(),
            atlas: self.atlas.clone(),
            textures: self.textures.clone(),
            tile_art: self.tile_art.clone(),
            terrain: self.terrain.clone(),
            start_level: self.start_level.clone(),
            strawberries: self.strawberries.clone(),
            save: self.save.clone(),
            store: self.store.clone(),
            auto_save: self.auto_save.clone(),
            timer: self.timer.clone(),
            live_hud: self.live_hud.clone(),
            unlock: self.unlock.clone(),
            screen_wipe: self.screen_wipe.clone(),
            vibration: self.vibration.clone(),
            sound: None,
            lasting: HashMap::new(),
            #[cfg(test)]
            played_sounds: self.played_sounds.clone(),
            interface: self.interface.clone(),
            script: self.script.clone(),
            intro: self.intro.clone(),
            speech: self.speech.clone(),
            lines: self.lines.clone(),
            remarks: self.remarks.clone(),
            is_retrying: self.is_retrying.clone(),
            art: self.art.clone(),
            pause: self.pause.clone(),
            resuming: self.resuming.clone(),
            exit: self.exit.clone(),
            credits: self.credits.clone(),
            room: self.room.clone(),
            place: self.place.clone(),
            triggers: self.triggers.clone(),
            weather: self.weather.clone(),
            backdrops: self.backdrops.clone(),
            seed_held: self.seed_held.clone(),
            weather_entry: self.weather_entry.clone(),
            player: self.player.clone(),
            pending_player: self.pending_player.clone(),
            input: self.input.clone(),
            player_art: self.player_art.clone(),
            tutorials: self.tutorials.clone(),
            player_visual: self.player_visual.clone(),
            player_render_state: self.player_render_state.clone(),
            scenery: self.scenery.clone(),
            pause_press: self.pause_press.clone(),
            talk_press: self.talk_press.clone(),
            dash_press: self.dash_press.clone(),
            talks_first: self.talks_first.clone(),
            coming: self.coming.clone(),
            doorstep: self.doorstep.clone(),
            is_scripted: self.is_scripted.clone(),
            freeze: self.freeze.clone(),
            pace: self.pace.clone(),
            story_pace: self.story_pace.clone(),
            story_turns: self.story_turns.clone(),
            now: self.now.clone(),
            tick: self.tick.clone(),
            lighting: self.lighting.clone(),
            light_fg: self.light_fg.clone(),
            brightening: self.brightening.clone(),
            color_grade: self.color_grade.clone(),
            bloom: self.bloom.clone(),
            bloom_override: self.bloom_override.clone(),
            heatwave: self.heatwave.clone(),
            transition: self.transition.clone(),
            wipe: self.wipe.clone(),
            camera: self.camera.clone(),
            camera_offset: self.camera_offset.clone(),
            shake: self.shake.clone(),
            grab_mode: self.grab_mode.clone(),
            crouch_dash_mode: self.crouch_dash_mode.clone(),
            is_crouch_dash: self.is_crouch_dash.clone(),
            grab_toggle: self.grab_toggle.clone(),
            assists: self.assists.clone(),
            ghosts: self.ghosts.clone(),
            debris: self.debris.clone(),
            debris_pool: self.debris_pool.clone(),
            random: self.random.clone(),
            effects: self.effects.clone(),
            ending_snow: self.ending_snow.clone(),
            save_sign: self.save_sign.clone(),
            hub_exit: self.hub_exit.clone(),
            is_leaving: self.is_leaving.clone(),
            just_respawned: self.just_respawned.clone(),
            events: self.events.clone(),
            scenes: self.scenes.clone(),
            echoes: self.echoes.clone(),
            figures: self.figures.clone(),
            badelines: self.badelines.clone(),
            climb: self.climb.clone(),
            content: self.content.clone(),
            end_art: self.end_art.clone(),
            poem: self.poem.clone(),
            side_notice: self.side_notice.clone(),
            fade_out: self.fade_out.clone(),
            flash: self.flash.clone(),
            flash_opacity: self.flash_opacity.clone(),
            flash_spares_player: self.flash_spares_player.clone(),
            fade_in: self.fade_in.clone(),
            reflection_fall: self.reflection_fall.clone(),
            closing: self.closing.clone(),
            starfield: self.starfield.clone(),
            northern_lights: self.northern_lights.clone(),
            disable_flashes: self.disable_flashes.clone(),
            gathering: self.gathering.clone(),
            left_hub: self.left_hub.clone(),
            golden_restart: self.golden_restart.clone(),
            clock: self.clock.clone(),
            steering: self.steering.clone(),
            animation: self.animation.clone(),
            posed: self.posed.clone(),
            posed_image: self.posed_image.clone(),
            block_art: self.block_art.clone(),
            floating_art: self.floating_art.clone(),
            star_art: self.star_art.clone(),
            star_sky: self.star_sky.clone(),
            history: History::default(),
            is_drawn: self.is_drawn.clone(),
            motion: None,
        })
    }
}

// The copies of stories have their scripts missing, so they are not `Clone`
// themselves. These are for `Level::copy`, which finds out.

impl Clone for Story {
    fn clone(&self) -> Story {
        match self {
            Story::Prologue(story) => Story::Prologue(story.copy()),
            Story::City(story) => Story::City(story.copy()),
            Story::Site(story) => Story::Site(story.copy()),
            Story::Resort(story) => Story::Resort(story.copy()),
            Story::Temple(story) => Story::Temple(story.copy()),
            Story::Core(story) => Story::Core(story.copy()),
            Story::Summit(story) => Story::Summit(story.copy()),
            Story::Reflection(story) => Story::Reflection(story.copy()),
            Story::Ridge(story) => Story::Ridge(story.copy()),
            Story::Epilogue(story) => Story::Epilogue(story.copy()),
            Story::Farewell(story) => Story::Farewell(story.copy()),
        }
    }
}

impl Clone for Leaving {
    fn clone(&self) -> Leaving {
        Leaving {
            hazards: self.hazards.clone(),
            entities: self.entities.clone(),
            platforms: self.platforms.clone(),
            resort: self.resort.as_ref().map(Resort::copy),
        }
    }
}

impl Clone for Place {
    fn clone(&self) -> Place {
        Place {
            actors: self.actors.clone(),
            white_block: self.white_block.clone(),
            path_bird: self.path_bird.clone(),
            final_flag: self.final_flag.clone(),
            solids: self.solids.clone(),
            cafe: self.cafe.clone(),
            lookouts: self.lookouts.clone(),
            platforms: self.platforms.clone(),
            traversal: self.traversal.clone(),
            walls: self.walls.clone(),
            machines: self.machines.clone(),
            movers: self.movers.clone(),
            story: self.story.clone(),
            shared_core: self.shared_core.as_ref().map(Core::copy),
            stars: self.stars.clone(),
            seekers: self.seekers.clone(),
            entities: self.entities.clone(),
            keys: self.keys.clone(),
            collectibles: self.collectibles.clone(),
            gems: self.gems.clone(),
            lightning: self.lightning.clone(),
            hazards: self.hazards.clone(),
            hazard_effects: self.hazard_effects.clone(),
            view: self.view.clone(),
            boundaries: self.boundaries.clone(),
            holdables: self.holdables.clone(),
            puffers: self.puffers.clone(),
            floating: self.floating.clone(),
            birds: self.birds.clone(),
            leaving_birds: self.leaving_birds.clone(),
            flock: self.flock.clone(),
            leaving_story: self.leaving_story.as_ref().map(Farewell::copy),
            leaving: self.leaving.clone(),
            hands_offset: self.hands_offset.clone(),
            wind: self.wind.clone(),
            bounds: self.bounds.clone(),
            is_space: self.is_space.clone(),
            torches: self.torches.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    // Not `start`, which changes the level in ways that its notes do not have.
    use super::super::tests::open;
    use super::*;

    /// Presses that look random and are the same in every run.
    struct Presses(Random);

    impl Presses {
        fn next(&mut self) -> Input {
            let mut input = Input::default();
            let way = [Button::Left, Button::Right, Button::Right][self.0.below(3)];
            input.held.insert(way);
            for button in [Button::Up, Button::Down, Button::Jump, Button::Dash, Button::Grab] {
                if self.0.chance(0.3) {
                    input.held.insert(button);
                    if self.0.chance(0.4) {
                        input.pressed.insert(button);
                    }
                }
            }
            input
        }
    }

    /// Runs some ticks, and tells of each what the trace says and, as pictures
    /// take most of the time, of some what they show.
    fn play(level: &mut Level, seed: i32, ticks: usize) -> Vec<(String, u64)> {
        let mut presses = Presses(Random::new(seed));
        let mut frame = Frame::default();
        let mut run = |tick: usize| {
            level.tick(&presses.next());
            if tick % 6 != 5 {
                return (level.check().0, 0);
            }
            level.draw(&mut frame);
            (level.check().0, frame.hash())
        };
        (0..ticks).map(&mut run).collect()
    }

    /// Goes on from a snapshot twice, with other presses each time in between.
    #[track_caller]
    fn comes_back(level: &mut Level) {
        let snapshot = level.snapshot();
        let expected = play(level, 1, 90);
        for seed in [2, 3] {
            level.restore(&snapshot);
            // Long enough to come back from a death first.
            assert_ne!(play(level, seed, 200).last(), expected.last());
            level.restore(&snapshot);
            assert_eq!(play(level, 1, 90), expected);
        }
        level.restore(&snapshot);
    }

    #[test]
    #[ignore = "needs a Celeste install"]
    fn a_restored_level_goes_on_as_it_did() {
        // Zip movers, falling blocks, berries, bubbles, moving blocks, seekers,
        // fireballs, dust, gems, wind, and the fight, whose scripts never rest.
        for (map, room) in [
            ("0-Intro", Some("1")),
            ("1-ForsakenCity", None),
            ("1-ForsakenCity", Some("6")),
            ("2-OldSite", Some("3")),
            ("3-CelestialResort", Some("s1")),
            ("4-GoldenRidge", Some("b-05")),
            ("5-MirrorTemple", Some("e-06")),
            ("6-Reflection", Some("boss-07")),
            ("7-Summit", Some("e-03")),
            ("9-Core", Some("c-00")),
            ("LostLevels", Some("j-16")),
        ] {
            let mut level = open(map, room, None);
            for seed in 10..12 {
                play(&mut level, seed, 150);
                comes_back(&mut level);
            }
            // Another level can go there too.
            let snapshot = level.snapshot();
            let expected = play(&mut level, 4, 60);
            let mut other = open("1-ForsakenCity", None, None);
            other.restore(&snapshot);
            assert_eq!(play(&mut other, 4, 60), expected, "{map} {room:?}");
        }
    }

    #[test]
    #[ignore = "needs a Celeste install"]
    fn a_restored_level_goes_on_with_a_dash_and_a_death() {
        let mut level = open("1-ForsakenCity", None, None);
        let mut presses = Presses(Random::new(5));
        let mut met = [false; 2];
        for _ in 0..6000 {
            level.tick(&presses.next());
            let now = [State::Dash, State::Dead].map(|state| level.player.state() == state);
            for (met, now) in met.iter_mut().zip(now) {
                if now && !std::mem::replace(met, true) {
                    comes_back(&mut level);
                }
            }
            if met == [true; 2] {
                return;
            }
        }
        panic!("no dash or no death: {met:?}");
    }

    #[test]
    #[ignore = "needs a Celeste install"]
    fn the_cafe_goes_on_with_and_without_pictures() {
        let run = |level: &mut Level, draws: bool| {
            level.change(Rc::new(|level| level.player.set_position((20120, -6256))));
            let mut lines = Vec::new();
            let mut frame = Frame::default();
            let mut middle = None;
            for tick in 0..1500 {
                let mut input = Input::default();
                let press = match tick {
                    40 => Some(Button::Talk),
                    _ if tick % 90 == 0 => Some(Button::Confirm),
                    _ => None,
                };
                if let Some(button) = press {
                    input.held.insert(button);
                    input.pressed.insert(button);
                }
                level.tick(&input);
                match draws {
                    true => level.draw(&mut frame),
                    false => level.skip_draw(),
                }
                lines.push(level.check().0);
                if tick == 900 {
                    middle = Some(level.snapshot());
                }
            }
            (lines, middle.unwrap())
        };
        let mut drawn = open("LostLevels", Some("f-00"), None);
        let (expected, middle) = run(&mut drawn, true);
        assert!(drawn.using_cafe());
        drawn.restore(&middle);
        assert_eq!(drawn.check().0, expected[900]);
        let mut undrawn = open("LostLevels", Some("f-00"), None);
        assert_eq!(run(&mut undrawn, false).0, expected);
    }

    /// Every place that a picture shows, in the order of the tour.
    fn places(level: &mut Level) -> Vec<Vec2> {
        motion::Motion::default().go_between(1.0, |tour| level.moves(tour))
    }

    #[test]
    #[ignore = "needs a Celeste install"]
    fn pictures_between_ticks_change_nothing_and_never_cross_a_cut() {
        let mut plain = open("1-ForsakenCity", None, None);
        let mut level = open("1-ForsakenCity", None, None);
        let mut presses = Presses(Random::new(5));
        let (mut frame, mut other) = (Frame::default(), Frame::default());
        let (mut moved, mut cuts) = (0, 0);
        for _ in 0..3000 {
            let input = presses.next();
            plain.tick(&input);
            let (setting, camera) = (level.setting(), level.camera);
            let feet = level.player.position();
            level.mark_motion();
            level.tick(&input);
            let now = places(&mut level);

            let (motion, _) = level.motion.take().unwrap();
            let is_cut = level.setting() != setting;
            for alpha in [0.0, 0.5] {
                motion.go_between(alpha, |tour| level.moves(tour));
                let between = |from: f32, to: f32| from + (to - from) * alpha;
                let to = (now[0], now[1]);
                let far = |a: f32, b: f32| (a - b).abs() > 40.0;
                if !far(camera.x, to.0.x) && !far(camera.y, to.0.y) {
                    assert_eq!(level.camera.x, between(camera.x, to.0.x));
                    assert_eq!(level.camera.y, between(camera.y, to.0.y));
                }
                if !far(feet.0 as f32, to.1.x) && !far(feet.1 as f32, to.1.y) {
                    let x = between(feet.0 as f32, to.1.x).round() as i32;
                    let y = between(feet.1 as f32, to.1.y).round() as i32;
                    assert_eq!(level.player.position(), (x, y));
                }
                motion::put_back(now.clone(), |tour| level.moves(tour));
            }
            level.motion = Some((motion, setting));

            level.draw(&mut frame);
            level.draw_interpolated(1.0, &mut other);
            assert_eq!(frame.hash(), other.hash());
            level.draw_interpolated(0.5, &mut other);
            if is_cut {
                cuts += 1;
                assert_eq!(frame.hash(), other.hash(), "a cut must not blend");
            } else {
                moved += usize::from(frame.hash() != other.hash());
            }
            assert_eq!(places(&mut level), now);
            assert!(level.check() == plain.check());
        }
        assert!(moved > 1000 && cuts > 2, "{moved} moved, {cuts} cuts");
    }
}
