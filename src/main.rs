//! Command line entry point: finds what to play and plays it in a window or from
//! a replay. Goes between the menus and the chapters.

#[path = "pico8/host.rs"]
mod pico8_host;

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;

use strawberry::audio::{self, Audio, Playback, Sound, Stop};
use strawberry::dialog::{Language, Languages};
use strawberry::gameplay::{Ending, Exit, Host, Level, area_for_map};
use strawberry::menu::{
    self, Change, Console, Launch, Menu, MenuArt, SnowScene, Snowfall, Start,
};
use strawberry::mountain::FallScene;
use strawberry::sides::{Outcome, Step};
use strawberry::runtime::{Content, DELTA, Flow, Frame, Game, Input, Presentation, Rate, Replay, run_headless, run_undrawn};
use strawberry::save::{AreaKey, AreaMode, SaveData, SaveStore, Slot, TheoSisterNames};
use strawberry::scene_flow::{Passage, Scene};
use strawberry::settings::{self, Action, Key, Settings, SettingsStore};

const USAGE: &str = "\
Usage: strawberry <content> [options]

<content> is your Celeste folder, Celeste.app on macOS, or the Content folder
inside either.

  --map <name>         skip the menus and play this map, named without .bin,
                       with the first save file. Ends with the chapter
  --room <name>        with --map: room to start in
  --save <folder>      keep save files and settings in this folder. The menus
                       need it. With --map, nothing is saved without it. Do not
                       use the original game's folder
  --language <id>      dialog language, such as french. Kept in the settings
  --bind <action=key>  add a key to an action, such as Jump=Space. Kept in the
                       settings, with the names their file uses. Can be repeated
  --record <file>      save the window's input as a replay
  --interpolate        draw as often as the display shows a picture, with those
                       between two ticks. The game itself stays at 60 a second
  --fps <n|uncapped>   as --interpolate, but this often. More than 60
  --gpu                put the interface over the picture on the graphics card
  --headless <replay>  run a replay without a window or sound, then exit
  --trace <file>       with --headless: write one line per tick here
                       (default: standard output)
  --screenshot <file>  with --headless: save the last frame as a PPM image
  --no-draw            with --headless: do not draw or load art. The trace has
                       zeros for the frame hash and is otherwise the same

Keyboard: arrows move, C jumps and confirms, X dashes and talks, Z grabs.
Controller: A jumps and confirms, X dashes, B talks, triggers grab.
Enter, Esc or Start pauses.";

/// The display's size when there is none, so that a replay leaves the window's
/// size in the settings as it is.
const NO_LIMIT: (i32, i32) = (i32::MAX, i32::MAX);

struct Options {
    content: PathBuf,
    map: Option<String>,
    room: Option<String>,
    save: Option<PathBuf>,
    /// Instead of the one in the settings.
    language: Option<String>,
    binds: Vec<(Action, Key)>,
    /// Only a window can record.
    #[cfg_attr(not(feature = "display"), allow(dead_code))]
    record: Option<PathBuf>,
    headless: Option<PathBuf>,
    trace: Option<PathBuf>,
    screenshot: Option<PathBuf>,
    no_draw: bool,
    /// Only a window presents.
    #[cfg_attr(not(feature = "display"), allow(dead_code))]
    presentation: Presentation,
}

impl Options {
    fn parse(mut args: impl Iterator<Item = std::ffi::OsString>) -> Result<Options, String> {
        let mut content = None;
        let mut language = None;
        let mut binds = Vec::new();
        let (mut map, mut room, mut save) = (None, None, None);
        let (mut record, mut headless) = (None, None);
        let (mut trace, mut screenshot) = (None, None);
        let mut no_draw = false;
        let mut presentation = Presentation::default();
        while let Some(arg) = args.next() {
            let flag = arg.to_string_lossy().into_owned();
            let mut value = || args.next().ok_or(format!("{flag} needs a value"));
            let name = |value: std::ffi::OsString| {
                value
                    .into_string()
                    .map_err(|_| "names must be UTF-8".to_owned())
            };
            match flag.as_str() {
                "--map" => map = Some(name(value()?)?),
                "--room" => room = Some(name(value()?)?),
                "--save" => save = Some(value()?.into()),
                "--language" => language = Some(name(value()?)?),
                "--bind" => binds.push(parse_bind(&name(value()?)?)?),
                "--record" => record = Some(value()?.into()),
                "--headless" => headless = Some(value()?.into()),
                "--trace" => trace = Some(value()?.into()),
                "--screenshot" => screenshot = Some(value()?.into()),
                "--no-draw" => no_draw = true,
                "--gpu" => presentation.gpu = true,
                // A rate says more than that there is to be one.
                "--interpolate" if presentation.rate != Rate::Tick => {}
                "--interpolate" => presentation.rate = Rate::Display,
                "--fps" => presentation.rate = parse_rate(&name(value()?)?)?,
                _ if flag.starts_with('-') => return Err(format!("unknown option {flag}")),
                _ if content.is_some() => return Err(format!("unexpected argument {flag}")),
                _ => content = Some(arg.into()),
            }
        }
        if room.is_some() && map.is_none() {
            return Err("--room needs --map".into());
        }
        if map.is_none() && save.is_none() {
            return Err("the menus need --save <folder>. Or choose a chapter with --map".into());
        }
        if headless.is_none() && (trace.is_some() || screenshot.is_some()) {
            return Err("--trace and --screenshot need --headless".into());
        }
        if headless.is_some() && presentation != Presentation::default() {
            return Err("--gpu, --fps and --interpolate need a window, so they cannot go with --headless".into());
        }
        if no_draw && headless.is_none() {
            return Err("--no-draw needs --headless".into());
        }
        if no_draw && screenshot.is_some() {
            return Err("--screenshot needs a drawn frame, so it cannot go with --no-draw".into());
        }
        if headless.is_some() && record.is_some() {
            return Err("--record needs a window, so it cannot go with --headless".into());
        }
        let content = content.ok_or("missing the path to your Celeste folder")?;
        Ok(Options {
            content,
            map,
            room,
            save,
            language,
            binds,
            record,
            headless,
            trace,
            screenshot,
            no_draw,
            presentation,
        })
    }
}

fn parse_rate(text: &str) -> Result<Rate, String> {
    if text == "uncapped" {
        return Ok(Rate::Unlimited);
    }
    match text.parse() {
        Ok(rate) if (61..=1000).contains(&rate) => Ok(Rate::Limit(rate)),
        _ => Err(format!("--fps takes a number from 61 to 1000, or uncapped, not {text:?}")),
    }
}

fn parse_bind(text: &str) -> Result<(Action, Key), String> {
    let (action, key) = text
        .split_once('=')
        .ok_or_else(|| format!("--bind needs action=key, not {text:?}"))?;
    Ok((
        Action::from_name(action).ok_or_else(|| format!("no action {action:?}"))?,
        Key::from_name(key).ok_or_else(|| format!("no key {key:?}"))?,
    ))
}

/// Everything loaded before play.
struct Setup<'a> {
    options: &'a Options,
    content: Content,
    languages: Languages,
    /// The settings, which the menus change.
    console: Rc<Console>,
    store: Option<SaveStore>,
}

impl Setup<'_> {
    /// `display` is the size of the screen.
    fn new(options: &Options, display: (i32, i32)) -> Result<Setup<'_>, String> {
        let mut content = Content::open(&options.content)?;
        if options.no_draw {
            content = content.without_pixels();
        }
        let languages =
            Languages::load(&content.root().join("Dialog")).map_err(|e| e.to_string())?;
        let console = Rc::new(load_settings(options, &languages, display)?);
        let store = options.save.as_ref().map(SaveStore::new);
        Ok(Setup {
            options,
            content,
            languages,
            console,
            store,
        })
    }

    fn language(&self) -> &Language {
        self.languages
            .select(&self.console.settings.borrow().language)
    }

    /// The first save file, or a new one, for a chapter started without the
    /// menus.
    fn load_save(&self) -> Result<SaveData, String> {
        let names = TheoSisterNames {
            usual: self.language().get("THEO_SISTER_NAME"),
            alternate: self.language().get("THEO_SISTER_ALT_NAME"),
        };
        let stored = match &self.store {
            Some(store) => store
                .load(Slot::First, names)
                .map_err(|e| format!("cannot read {}: {e}", store.path(Slot::First).display()))?,
            None => None,
        };
        Ok(stored.unwrap_or_else(|| SaveData::new("Madeline", names)))
    }
}

/// A change of scene under way, and the level it leads to, if it leads to one.
struct Between {
    passage: Passage,
    entry: Option<menu::ChapterEntry>,
    /// What shows between a level and the map, whose snow goes on in the next
    /// scene. Without it the screen stays black.
    snow: Option<SnowScene>,
    next: Destination,
}

enum Destination {
    Chapter(Launch),
    Credits,
    Results(Slot, Ending),
}

/// The whole game: the menus, and the chapter that they or the command line
/// chose.
struct Application<'a> {
    setup: &'a Setup<'a>,
    art: Rc<MenuArt>,
    /// `None` if the command line chose the chapter. The game then ends with it.
    menu: Option<Menu>,
    /// The chapter that runs, and the file that it is saved in.
    level: Option<(Slot, Level)>,
    move_block_pool: u32,
    /// The running level has this instead.
    audio: Option<Audio>,
    /// Changed settings that the window is to apply.
    changes: Vec<Change>,
    /// Long-lived ending sounds, by event, until stopped or the menu changes.
    ending_sounds: HashMap<&'static str, Sound>,
    /// The change of scene under way. Neither the menu nor the level runs meanwhile.
    between: Option<Between>,
    pico8: Option<pico8_host::Scene>,
    /// `OverworldReflectionsFall`, while the level waits for its fall room.
    reflection_fall: Option<FallScene>,
}

impl<'a> Application<'a> {
    fn new(setup: &'a Setup<'a>, audio: Option<Audio>) -> Result<Self, String> {
        let mut game = Application {
            setup,
            art: Rc::new(
                MenuArt::load(&setup.content, setup.language())?
                    .with_console(setup.console.clone()),
            ),
            menu: None,
            level: None,
            move_block_pool: 0,
            audio,
            changes: Vec::new(),
            ending_sounds: HashMap::new(),
            between: None,
            pico8: None,
            reflection_fall: None,
        };
        if let Some(map) = &setup.options.map {
            let area =
                area_for_map(map).ok_or_else(|| format!("no chapter uses the map {map:?}"))?;
            let save = setup.load_save()?;
            let slot = Slot::First;
            let settings = setup.console.settings.borrow().clone();
            let host = game.host(slot, &settings);
            let level = Level::start(host, save, area, setup.options.room.as_deref())?;
            game.level = Some((slot, level));
        } else {
            let store = setup.store.clone();
            let store = store.expect("the options have a save folder if they have no map");
            game.menu = Some(Menu::new(game.art.clone(), setup.content.clone(), store));
        }
        Ok(game)
    }

    fn host<'b>(&'b mut self, slot: Slot, settings: &'b Settings) -> Host<'b> {
        Host {
            content: &self.setup.content,
            language: self.setup.language(),
            settings,
            art: self.art.clone(),
            store: self.setup.store.clone().map(|store| (store, slot)),
            audio: &mut self.audio,
        }
    }

    /// `snow` fell in front of the map, and goes on behind the chapter's words.
    fn launch(&mut self, launch: Launch, snow: Option<Snowfall>) {
        let Launch { slot, save, start } = launch;
        // Kept for the menu, in case the chapter does not open.
        let old_save = save.clone();
        let settings = self.setup.console.settings.borrow().clone();
        let host = self.host(slot, &settings);
        let level = match start {
            Start::Resume => Level::resume(host, save),
            Start::Chapter { area, checkpoint } => {
                Level::start_chapter(host, save, area, checkpoint.as_deref())
            }
        };
        match level {
            Ok(mut level) => {
                level.swap_move_block_pool(&mut self.move_block_pool);
                if let Some(snow) = snow {
                    level.follow_snow(snow);
                }
                self.level = Some((slot, level));
            }
            Err(error) => {
                eprintln!("strawberry: {error}");
                let menu = self.menu.as_mut().expect("the menu asked for the chapter");
                menu.return_to_map(slot, old_save, false);
            }
        }
    }

    /// Starts on the way to the level a page asked for.
    fn set_out(&mut self, launch: Launch) {
        let entry = match menu::ChapterEntry::open(
            &self.setup.content,
            &self.art,
            &launch,
        ) {
            Ok(entry) => entry,
            Err(error) => {
                eprintln!("strawberry: chapter entry: {error}");
                self.menu
                    .as_mut()
                    .expect("the chapter panel requested entry")
                    .return_to_map(launch.slot, launch.save, false);
                return;
            }
        };
        let snow = match &self.menu {
            Some(menu) if launch.start.has_words() => Some(SnowScene::to_words(menu.snow())),
            _ => None,
        };
        self.between = Some(Between {
            passage: Passage::into_level(&launch.start),
            entry,
            snow,
            next: Destination::Chapter(launch),
        });
    }

    fn tick_menu(&mut self, input: &Input) -> Flow {
        self.reap_ending_sounds();
        let menu = self.menu.as_mut().expect("the menu shows between chapters");
        let actions = menu.tick(&input.for_menus());
        let music = menu.music();
        for action in actions {
            match action {
                menu::Action::Sound(event) => {
                    self.sound(|audio| audio.play(event, None, &[]).map(drop));
                }
                menu::Action::StartMusic => self.sound(|audio| {
                    audio.set_music(music, &[])?;
                    audio.set_ambience(menu::AMBIENCE, &[])
                }),
                menu::Action::StopMusic => self.sound(|audio| {
                    audio.stop_music(Stop::Fade);
                    audio.set_ambience("", &[])
                }),
                menu::Action::Play(launch) => {
                    self.stop_ending_sounds();
                    self.set_out(*launch);
                }
                menu::Action::Pico8 => self.start_pico8(),
                menu::Action::Quit => {
                    self.stop_ending_sounds();
                    self.sound(Audio::update);
                    return Flow::Quit;
                }
                menu::Action::Error(error) => eprintln!("strawberry: {error}"),
                menu::Action::EndingError(error) => {
                    eprintln!("strawberry: {error}");
                    self.stop_ending_sounds();
                }
            }
        }
        let steps = self
            .menu
            .as_mut()
            .expect("the menu shows between chapters")
            .take_ending_steps();
        self.apply_ending_steps(steps);
        self.sound(Audio::update);
        Flow::Continue
    }

    fn stop_ending_sounds(&mut self) {
        let sounds: Vec<Sound> = self.ending_sounds.drain().map(|(_, sound)| sound).collect();
        for sound in sounds {
            self.sound(|audio| {
                audio.stop(sound, Stop::Cut);
                Ok(())
            });
        }
    }

    /// Releases handles whose long-lived ending events have ended. FMOD also
    /// accepts these handles later, but retaining them would grow without bound.
    fn reap_ending_sounds(&mut self) {
        let mut ended = Vec::new();
        for (&event, &sound) in &self.ending_sounds {
            let stopped = self.audio.as_ref().is_some_and(|audio| {
                audio.playback(sound) == Playback::Stopped
            });
            if stopped {
                ended.push(event);
            }
        }
        for event in ended {
            if let Some(sound) = self.ending_sounds.remove(event) {
                self.sound(|audio| {
                    audio.stop(sound, Stop::Cut);
                    Ok(())
                });
            }
        }
    }

    /// Applies the results' audio work in order. Save and arrival steps never
    /// reach this path; the menu handles those itself.
    fn apply_ending_steps(&mut self, steps: Vec<Step>) {
        for step in steps {
            match step {
                Step::Sound(event) => {
                    if event == "event:/ui/postgame/unlock_bside" {
                        if let Some(old) = self.ending_sounds.remove(event) {
                            self.sound(|audio| {
                                audio.stop(old, Stop::Cut);
                                Ok(())
                            });
                        }
                        let mut started = None;
                        self.sound(|audio| {
                            started = Some(audio.play_loop(event, None, &[])?);
                            Ok(())
                        });
                        if let Some(sound) = started {
                            self.ending_sounds.insert(event, sound);
                        }
                    } else {
                        self.sound(|audio| audio.play(event, None, &[]).map(drop));
                    }
                }
                Step::StopSound(event) => {
                    if let Some(sound) = self.ending_sounds.remove(event) {
                        self.sound(|audio| {
                            audio.stop(sound, Stop::Cut);
                            Ok(())
                        });
                    }
                }
                Step::Music(event) => {
                    self.sound(|audio| audio.set_music(event, &[]));
                }
                Step::Ambience(event) => {
                    self.sound(|audio| audio.set_ambience(event.unwrap_or(""), &[]));
                }
                Step::EndMusic => {
                    self.sound(|audio| {
                        if let Some(sound) = audio.music_sound() {
                            audio.set_parameter(sound, "end", 1.0);
                        }
                        Ok(())
                    });
                }
                Step::StopGameplaySounds => {
                    self.sound(|audio| audio.stop_bus("bus:/gameplay_sfx", Stop::Cut));
                }
                Step::Credits => {
                    self.between = Some(Between {
                        passage: Passage::credits(),
                        entry: None,
                        snow: None,
                        next: Destination::Credits,
                    });
                }
                Step::SaveFile | Step::SaveSettings | Step::Arrive { .. } => {
                    unreachable!("the menu handles these ending steps")
                }
                Step::CollectFollowers | Step::Leave => {
                    unreachable!("the level handles these before the results")
                }
            }
        }
    }

    /// Leaves the Summit's completion picture for the credits. The same
    /// completed session names `credits-summit`, has no respawn point, is past
    /// its first room and applies `lvl8/main`; the credits level loads it
    /// directly, without a new session or a menu wait.
    fn start_credits(&mut self) {
        let Some(menu) = self.menu.as_mut() else {
            return;
        };
        let Some((slot, mut save)) = menu.credits_handoff() else {
            return;
        };
        let old_save = save.clone();
        {
            let session = save.session_mut();
            session.respawn_point = None;
            session.first_level = false;
            session.level = "credits-summit".to_owned();
            session
                .audio
                .music
                .set_event(Some("event:/music/lvl8/main"));
            session.audio.ambience.set_event(None);
        }
        let settings = self.setup.console.settings.borrow().clone();
        let host = self.host(slot, &settings);
        match Level::start_credits(host, save) {
            Ok(mut level) => {
                level.swap_move_block_pool(&mut self.move_block_pool);
                self.level = Some((slot, level));
            }
            Err(error) => {
                eprintln!("strawberry: {error}");
                if let Some(menu) = self.menu.as_mut() {
                    menu.return_to_map(slot, old_save, true);
                }
            }
        }
    }

    /// Does what the player changed in the options, in a menu or a paused level.
    fn apply_changes(&mut self) {
        let console = &self.setup.console;
        for change in console.take_changes() {
            let settings = console.settings.borrow();
            match change {
                Change::Volume => self.sound(|audio| {
                    audio.set_music_volume(settings.music_gain())?;
                    audio.set_sound_volume(settings.sfx_gain())
                }),
                // The next level takes its words from the settings' language.
                Change::Language => {
                    let menu = self.menu.as_ref().expect("only the main menu offers it");
                    self.art = menu.art();
                }
                Change::Play => {
                    if let Some((_, level)) = &mut self.level {
                        level.apply_settings(&settings);
                    }
                }
                Change::Assists(assists) => {
                    if let Some((_, level)) = &mut self.level {
                        level.set_assists(assists);
                    }
                }
                Change::Unsaved(error) => eprintln!("strawberry: {error}"),
                Change::Bindings
                | Change::Rumble
                | Change::Screen
                | Change::Vsync
                | Change::Padding => self.changes.push(change),
            }
        }
    }

    /// The game goes on without sound after an error.
    fn sound(&mut self, change: impl FnOnce(&mut Audio) -> audio::Result<()>) {
        if let Some((_, level)) = &mut self.level {
            level.change_sound(change);
        } else if let Some(audio) = &mut self.audio
            && let Err(error) = change(audio)
        {
            eprintln!("strawberry: {error}. Going on without sound");
            self.audio = None;
        }
    }

    /// Finishes the current level, preserving the save result for the menu.
    fn finish_level(&mut self) -> (Slot, Ending) {
        let (slot, mut level) = self.level.take().expect("a level has ended");
        level.swap_move_block_pool(&mut self.move_block_pool);
        let mut ending = level.finish();
        self.audio = ending.audio.take();
        // The menu still has the progress, so a later save may work.
        if let Err(error) = &ending.saved {
            eprintln!("strawberry: {error}");
        }
        (slot, ending)
    }

    /// Hands an already finished level to the menu.
    fn show_ending(&mut self, slot: Slot, ending: Ending) {
        let exit = ending.exit;
        // Summit A's ordinary exit goes to its own picture, which leads into
        // the credits. Its `Exit::presentation` classification is unchanged.
        let summit_a = exit == Exit::Completed
            && ending
                .save
                .current_session
                .as_ref()
                .is_some_and(|session| session.area == AreaKey::new(7, AreaMode::Normal));
        let outcome = ending.presentation.or(summit_a.then_some(Outcome::Completed));
        if let Some(outcome) = outcome {
            let menu = self.menu.as_mut().expect("only called with a menu");
            let result = menu.show_ending(slot, ending.save, outcome, ending.presentation_seed);
            if let Err((error, save)) = result {
                eprintln!("strawberry: {error}");
                self.show_ordinary_ending(slot, exit, save);
                return;
            }
            let steps = menu.take_ending_steps();
            // The caller's tick has already advanced the mixer. What these
            // steps start is heard from the next update.
            self.apply_ending_steps(steps);
            return;
        }
        self.show_ordinary_ending(slot, exit, ending.save);
    }

    /// Return directly for exits without results or if the art failed to load.
    fn show_ordinary_ending(&mut self, slot: Slot, exit: Exit, save: SaveData) {
        self.stop_ending_sounds();
        let menu = self.menu.as_mut().expect("only called with a menu");
        // As in the original, a file without the Prologue has no map yet.
        let has_map = save.areas[0].modes[0].completed;
        match exit {
            Exit::Completed => menu.return_to_map(slot, save, true),
            Exit::GiveUp if has_map => menu.return_to_map(slot, save, false),
            Exit::GiveUp | Exit::SaveAndQuit => menu.return_to_main(),
        }
    }

    /// Plays `OverworldReflectionsFall` while the level waits. The level has
    /// already loaded Reflection's fall room and its fade; it resumes when the
    /// wipe finishes.
    fn begin_reflection_fall(&mut self) {
        match FallScene::new(self.art.clone(), &self.setup.content) {
            Ok(fall) => self.reflection_fall = Some(fall),
            Err(error) => eprintln!("strawberry: reflection fall: {error}"),
        }
    }

    /// Whether something shows instead of the level or the menu.
    fn is_covered(&self) -> bool {
        self.pico8.is_some() || self.between.is_some() || self.reflection_fall.is_some()
    }

    /// Ends play. A chapter that still runs is saved.
    fn close(self) -> Result<(), String> {
        self.level.map_or(Ok(()), |(_, level)| level.finish().saved)
    }
}

impl Game for Application<'_> {
    /// Every path through a tick updates the audio exactly once. One update mixes
    /// one tick of sound, so a missing or extra one moves all later sound.
    fn tick(&mut self, input: &Input) -> Flow {
        if self.pico8.is_some() {
            self.tick_pico8(input);
            self.apply_changes();
            return Flow::Continue;
        }
        if self.reflection_fall.is_some() {
            let done = self
                .reflection_fall
                .as_mut()
                .is_some_and(|fall| fall.tick());
            if let Some((_, level)) = &mut self.level {
                level.change_sound(|audio| audio.update());
            }
            if done {
                self.reflection_fall = None;
            }
            self.apply_changes();
            return Flow::Continue;
        }
        if let Some(between) = &mut self.between {
            let mut steps = Vec::new();
            let hold = between.passage.scene() == Scene::EnterLevel
                && between
                    .entry
                    .as_mut()
                    .is_some_and(|entry| entry.update(input, &mut steps));
            let finished = !hold && between.passage.update(DELTA);
            if let Some(snow) = &mut between.snow {
                snow.update();
            }
            if between.entry.is_some() {
                self.apply_ending_steps(steps);
            }
            // The mixer's clock runs on behind black screens too. Before the
            // next scene starts, whose own updates begin with its first tick.
            self.sound(Audio::update);
            if finished {
                let between = self.between.take().expect("the passage is running");
                let snow = between.snow.map(SnowScene::into_snow);
                match between.next {
                    Destination::Chapter(launch) => self.launch(launch, snow),
                    Destination::Credits => self.start_credits(),
                    Destination::Results(slot, ending) => {
                        self.show_ending(slot, ending);
                        if let (Some(menu), Some(snow)) = (&mut self.menu, snow) {
                            menu.follow_snow(snow);
                        }
                    }
                }
            }
            self.apply_changes();
            return Flow::Continue;
        }

        let Some((_, level)) = &mut self.level else {
            let flow = self.tick_menu(input);
            self.apply_changes();
            return flow;
        };
        let flow = level.tick(input);
        if flow == Flow::Continue && level.take_pico8() {
            self.start_pico8();
            self.apply_changes();
            return Flow::Continue;
        }
        let credits_done = level.credits_epilogue();
        let completed = level.completed();
        self.apply_changes();
        if credits_done {
            // Both the normal end of the roll and its skip end here: the
            // Epilogue begins in a fresh area 8 session.
            let (slot, ending) = self.finish_level();
            self.between = Some(Between {
                passage: Passage::epilogue(),
                entry: None,
                snow: None,
                next: Destination::Chapter(Launch {
                    slot,
                    save: ending.save,
                    start: Start::Chapter {
                        area: AreaKey::new(8, AreaMode::Normal),
                        checkpoint: None,
                    },
                }),
            });
            return Flow::Continue;
        }
        // Only a windowed game shows the mountain fall. Headless play keeps
        // the level's direct transition and its traces unchanged.
        let fall_requested = self.setup.options.headless.is_none()
            && self
                .level
                .as_mut()
                .is_some_and(|(_, level)| level.take_reflection_fall());
        if fall_requested {
            self.begin_reflection_fall();
            return Flow::Continue;
        }
        if flow == Flow::Continue {
            return Flow::Continue;
        }
        if self.menu.is_none() {
            return Flow::Quit;
        }
        let (slot, mut ending) = self.finish_level();
        if ending.presentation.is_some() || completed && ending.save.last_area.id != 0 {
            self.show_ending(slot, ending);
            return Flow::Continue;
        }
        let fell = ending.snow.take();
        let (passage, snow) = match fell {
            Some(snow) if ending.from_words => (Passage::out_of_words(), SnowScene::to_words(snow)),
            fell => (Passage::out_of_level(), SnowScene::leaving(fell)),
        };
        self.between = Some(Between {
            passage,
            entry: None,
            snow: Some(snow),
            next: Destination::Results(slot, ending),
        });
        Flow::Continue
    }

    fn take_vibration(&mut self) -> strawberry::runtime::Vibration {
        self.level
            .as_mut()
            .map(|(_, level)| level.take_vibration())
            .unwrap_or_default()
    }

    fn take_changes(&mut self) -> Vec<Change> {
        std::mem::take(&mut self.changes)
    }

    fn draw(&self, frame: &mut Frame) {
        if let Some(scene) = &self.pico8 {
            scene.draw(self, frame);
            return;
        }
        if let Some(between) = &self.between {
            // The screen was covered before the way to the next scene began.
            frame.clear([0, 0, 0, 255]);
            if let Some(snow) = &between.snow {
                snow.draw(&self.art, frame);
            }
            if let Some(entry) = &between.entry
                && between.passage.scene() == Scene::EnterLevel
            {
                entry.draw(&self.art, frame);
            }
            return;
        }
        if let Some(fall) = &self.reflection_fall {
            fall.draw(frame);
            return;
        }

        match (&self.level, &self.menu) {
            (Some((_, level)), _) => level.draw(frame),
            (None, Some(menu)) => menu.draw(frame),
            (None, None) => {}
        }
    }

    fn mark_motion(&mut self) {
        // Both, so that neither has an old mark when its turn comes.
        if let Some((_, level)) = &mut self.level {
            level.mark_motion();
        }
        if let Some(menu) = &mut self.menu {
            menu.mark_motion();
        }
    }

    fn draw_interpolated(&mut self, alpha: f32, frame: &mut Frame) {
        if self.is_covered() {
            self.draw(frame);
            return;
        }
        match (&mut self.level, &mut self.menu) {
            (Some((_, level)), _) => level.draw_interpolated(alpha, frame),
            (None, Some(menu)) => menu.draw_interpolated(alpha, frame),
            (None, None) => {}
        }
    }

    fn skip_draw(&self) {
        if let Some((_, level)) = self.level.as_ref().filter(|_| !self.is_covered()) {
            level.skip_draw();
        }
    }

    /// The level's columns, or the menu's after the word `Menu`.
    fn trace(&self, line: &mut String) {
        if let Some(scene) = &self.pico8 {
            scene.trace(line);
            return;
        }
        if let Some(between) = &self.between
            && between.passage.scene() != Scene::Leaving
        {
            line.push_str(&format!("Menu\t{:?}", between.passage.scene()));
            return;
        }

        match (&self.level, &self.menu) {
            (Some((_, level)), _) => level.trace(line),
            (None, Some(menu)) => {
                line.push_str("Menu\t");
                menu.trace(line);
            }
            (None, None) => {}
        }
    }
}

/// Reads the settings in the save folder, makes the changes that the command
/// line asks for, and writes them back if anything is new.
fn load_settings(
    options: &Options,
    languages: &Languages,
    display: (i32, i32),
) -> Result<Console, String> {
    let host = settings::Host {
        display,
        translate: &|key| key,
    };
    let store = options.save.as_ref().map(SettingsStore::new);
    let stored = match &store {
        Some(store) => store
            .load(host)
            .map_err(|e| format!("cannot read {}: {e}", store.path().display()))?,
        None => None,
    };
    let mut settings = stored.clone().unwrap_or_else(|| Settings::new(host));
    settings.check_language(|id| languages.get(id).is_some());
    if let Some(language) = &options.language {
        if languages.get(language).is_none() {
            let known: Vec<&str> = languages.ordered().iter().map(|l| l.id.as_str()).collect();
            return Err(format!(
                "no language {language:?}. The game has: {}",
                known.join(", ")
            ));
        }
        settings.language.clone_from(language);
    }
    for &(action, key) in &options.binds {
        let is_bound = settings.binding(action).keys().contains(&key);
        if !is_bound && !settings.remap(action, key) {
            let (action, key) = (action.name(), key.name());
            return Err(format!(
                "cannot bind {action} to {key}: a menu action would lose its only key"
            ));
        }
    }
    if let Some(store) = &store
        && stored.as_ref() != Some(&settings)
    {
        store
            .save(&settings)
            .map_err(|e| format!("cannot write {}: {e}", store.path().display()))?;
    }
    Ok(Console::new(settings, store))
}

fn run_replay(setup: &Setup, replay: &Path) -> Result<(), String> {
    let fail = |path: &Path, e: io::Error| format!("{}: {e}", path.display());
    let text = fs::read_to_string(replay).map_err(|e| fail(replay, e))?;
    let replay = Replay::parse(&text).map_err(|e| format!("{}: {e}", replay.display()))?;
    let mut trace: Box<dyn Write> = match &setup.options.trace {
        Some(path) => Box::new(File::create(path).map_err(|e| fail(path, e))?),
        None => Box::new(io::stdout().lock()),
    };
    let mut game = Application::new(setup, None)?;
    let trace = &mut BufWriter::new(&mut trace);
    let failed = |e| format!("cannot write the trace: {e}");
    if setup.options.no_draw {
        run_undrawn(&mut game, &replay, trace).map_err(failed)?;
        return game.close();
    }
    let last = run_headless(&mut game, &replay, trace).map_err(failed)?;
    if let Some(path) = &setup.options.screenshot {
        File::create(path)
            .and_then(|mut file| last.write_ppm(&mut file))
            .map_err(|e| fail(path, e))?;
    }
    game.close()
}

#[cfg(feature = "display")]
fn play(options: &Options) -> Result<(), String> {
    // Before the game, whose sound must be dropped while SDL is still up.
    let window = strawberry::runtime::Window::new()?;
    let setup = &Setup::new(options, window.display_size()?)?;
    let mut game = Application::new(setup, open_audio(setup))?;
    let replay = window.run(&mut game, "Strawberry", &setup.console, options.presentation)?;
    if let Some(path) = &setup.options.record {
        fs::write(path, replay.to_string()).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    game.close()
}

#[cfg(not(feature = "display"))]
fn play(_: &Options) -> Result<(), String> {
    Err("this build has no window. Use --headless, or build with the display feature".into())
}

/// The game is playable without sound, so a failure here is only a warning.
#[cfg(feature = "display")]
fn open_audio(setup: &Setup) -> Option<Audio> {
    Audio::open(&setup.options.content, strawberry::audio::Output::Speakers)
        .and_then(|audio| {
            let settings = setup.console.settings.borrow();
            audio.set_music_volume(settings.music_gain())?;
            audio.set_sound_volume(settings.sfx_gain())?;
            Ok(audio)
        })
        .inspect_err(|error| eprintln!("strawberry: {error}. Going on without sound"))
        .ok()
}

fn run(options: &Options) -> Result<(), String> {
    match &options.headless {
        Some(replay) => run_replay(&Setup::new(options, NO_LIMIT)?, replay),
        None => play(options),
    }
}

fn main() -> ExitCode {
    if std::env::args_os()
        .skip(1)
        .any(|arg| arg == "--help" || arg == "-h")
    {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let options = match Options::parse(std::env::args_os().skip(1)) {
        Ok(options) => options,
        Err(message) => {
            eprintln!("strawberry: {message}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match run(&options) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("strawberry: {message}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use strawberry::save::{AreaMode, Resume};

    #[test]
    fn new_ways_to_show_the_game_are_asked_for() {
        let parse = |line: &str| {
            let args = format!("game --map 1-ForsakenCity {line}");
            Options::parse(args.split_whitespace().map(Into::into))
        };
        let shows = |line: &str| parse(line).unwrap().presentation;
        let original = Presentation::default();
        assert_eq!(original, Presentation { gpu: false, rate: Rate::Tick });
        assert_eq!(shows(""), original);
        assert_eq!(shows("--gpu"), Presentation { gpu: true, ..original });
        assert_eq!(shows("--interpolate").rate, Rate::Display);
        for line in ["--fps 144", "--fps 144 --interpolate", "--interpolate --fps 144"] {
            assert_eq!(shows(line).rate, Rate::Limit(144));
        }
        assert_eq!(shows("--fps uncapped").rate, Rate::Unlimited);
        assert!(!parse("--headless run.txt").unwrap().no_draw);
        assert!(parse("--headless run.txt --no-draw").unwrap().no_draw);
        for line in [
            "--fps 60",
            "--fps fast",
            "--fps",
            "--no-draw",
            "--headless run.txt --no-draw --screenshot last.ppm",
            "--headless run.txt --gpu",
            "--headless run.txt --fps 144",
            "--headless run.txt --interpolate",
        ] {
            assert!(parse(line).is_err(), "{line}");
        }
    }

    #[test]
    #[ignore = "needs a Celeste install in CELESTE_GAME"]
    fn minus_one_unlock_exits_and_sets_file_and_host_rewards() {
        let game = std::env::var_os("CELESTE_GAME").unwrap();
        let args = [
            game,
            "--map".into(),
            "0-Intro".into(),
            "--room".into(),
            "-1".into(),
        ];
        let options = Options::parse(args.into_iter()).unwrap();
        let setup = Setup::new(&options, NO_LIMIT).unwrap();
        let mut application = Application::new(&setup, None).unwrap();
        let (_, mut level) = application.level.take().unwrap();
        let code = Replay::parse("1 menu-left\n1 menu-right\n1 journal grab\n1\n1 grab\n1 menu-up\n1\n1 menu-up\n1 menu-down\n1 menu-left\n1 grab\n1 confirm\n").unwrap();
        for input in code.0 {
            assert_eq!(level.tick(&input), Flow::Continue);
        }
        let before = level.save().session().time;
        assert!((0..125).any(|_| level.tick(&Input::default()) == Flow::Quit));
        assert_eq!(level.save().session().time, before);
        let ending = level.finish();
        assert_eq!(ending.exit, Exit::GiveUp);
        assert!(ending.save.cheat_mode && ending.save.revealed_chapter_9);
        assert!(!ending.save.session().in_area);
        assert_eq!(
            ending.save.unlocked_areas,
            strawberry::save::MAX_AREA as i32
        );
        let settings = setup.console.settings.borrow();
        assert!(settings.variants_unlocked && settings.pico8_on_main_menu);
    }

    include!("pico8/application-controls.rs");

    /// Presses the buttons of a replay, one line at a time.
    fn play(game: &mut Application, replay: &str) {
        for input in &Replay::parse(replay).unwrap().0 {
            assert_eq!(game.tick(input), Flow::Continue);
        }
    }

    fn state(game: &Application) -> String {
        let mut line = String::new();
        game.trace(&mut line);
        line
    }

    /// Waits until the menu is `at` a place, then presses a button until the
    /// menu takes it. It ignores presses while it moves.
    #[track_caller]
    fn choose(game: &mut Application, at: &str, button: &str) {
        let at = format!("Menu\t{at}");
        for _ in 0..600 {
            if state(game) == at {
                break;
            }
            play(game, "1\n");
        }
        assert_eq!(state(game), at);
        for _ in 0..30 {
            play(game, &format!("1 {button}\n"));
            // Not a tick longer than it takes, because a level may have begun
            // that a replay is to play from its first tick.
            for _ in 0..9 {
                if state(game) != at {
                    return;
                }
                play(game, "1\n");
            }
        }
        panic!("{button} does nothing at {at}");
    }

    /// Leaves during the City opening through the row the original navigation
    /// actually reaches. Retry is disabled there, so two downs select Save and
    /// Quit; the stale third down selected Restart Area. Ten idle updates in
    /// place of the third down and its gap keep Confirm on tick 101.
    #[track_caller]
    fn confirm_save_and_quit_during_city_entry(game: &mut Application) {
        let area = game
            .level
            .as_ref()
            .expect("the City session is running")
            .1
            .area();
        assert_eq!(area.id, 1);
        assert_eq!(area.mode, AreaMode::Normal);
        play(
            game,
            "60\n1 pause\n9\n1 menu-down\n9\n1 menu-down\n9\n10\n",
        );
        let action = game
            .level
            .as_ref()
            .and_then(|(_, level)| level.selected_pause_action());
        assert_eq!(action, Some(menu::PauseAction::SaveAndQuit));
        play(game, "1 confirm\n");
    }

    /// From the title into the second file.
    #[track_caller]
    fn open_second_file(game: &mut Application) {
        choose(game, "Title", "confirm");
        choose(game, "Main\t0", "confirm");
        choose(game, "Files\tslot=0\topen=false\tbutton=0", "menu-down");
        choose(game, "Files\tslot=1\topen=false\tbutton=0", "confirm");
        choose(game, "Files\tslot=1\topen=true\tbutton=0", "confirm");
        for _ in 0..600 {
            if game.level.is_some() {
                return;
            }
            play(game, "1\n");
        }
        panic!("no level, at {}", state(game));
    }

    /// Its rows are laid out in a tick, around pictures that are not loaded.
    #[test]
    #[ignore = "needs a Celeste install in CELESTE_GAME"]
    fn the_options_open_in_a_run_without_drawing() {
        let folder = TestFolder::new("undrawn-options");
        let content = std::env::var_os("CELESTE_GAME").unwrap();
        let args = [content, "--save".into(), folder.root.clone().into()];
        let undrawn = ["--headless", "run.txt", "--no-draw"].map(Into::into);
        let options = Options::parse(args.into_iter().chain(undrawn)).unwrap();
        let setup = Setup::new(&options, NO_LIMIT).unwrap();
        let mut game = Application::new(&setup, None).unwrap();
        choose(&mut game, "Title", "confirm");
        choose(&mut game, "Main\t0", "menu-down");
        choose(&mut game, "Main\t1", "confirm");
        play(&mut game, "60\n1 menu-down\n30\n");
        assert!(state(&game).starts_with("Menu\tOptions"), "{}", state(&game));
    }

    #[test]
    #[ignore = "needs a Celeste install and its sound banks in CELESTE_GAME"]
    fn the_main_menu_credits_change_music_and_return_to_the_menu() {
        let folder = TestFolder::new("credits-music");
        let content = std::env::var_os("CELESTE_GAME").unwrap();
        let args = [content, "--save".into(), folder.root.clone().into()];
        let options = Options::parse(args.into_iter()).unwrap();
        let setup = Setup::new(&options, NO_LIMIT).unwrap();
        let audio = Audio::open(&options.content, audio::Output::Silent).unwrap();
        let mut game = Application::new(&setup, Some(audio)).unwrap();
        choose(&mut game, "Title", "confirm");
        choose(&mut game, "Main\t0", "menu-down");
        choose(&mut game, "Main\t1", "menu-down");
        assert_eq!(game.audio.as_ref().unwrap().music(), menu::MUSIC);
        choose(&mut game, "Main\t2", "confirm");
        play(&mut game, "60\n");
        assert!(state(&game).starts_with("Menu\tCredits\tscroll="));
        assert_eq!(game.audio.as_ref().unwrap().music(), menu::CREDITS_MUSIC);
        let before = state(&game);
        play(&mut game, "30 menu-down\n");
        assert_ne!(state(&game), before);
        play(&mut game, "1 cancel\n60\n");
        assert_eq!(state(&game), "Menu\tMain\t2");
        assert_eq!(game.audio.as_ref().unwrap().music(), menu::MUSIC);
        assert!(game.level.is_none());
    }

    #[test]
    #[ignore = "needs a Celeste install in CELESTE_GAME"]
    fn core_map_and_chapter_select_have_distinct_openings() {
        let content = std::env::var_os("CELESTE_GAME").unwrap();
        let args = [content, "--map".into(), "9-Core".into()];
        let options = Options::parse(args.into_iter()).unwrap();
        let setup = Setup::new(&options, NO_LIMIT).unwrap();
        let mut game = Application::new(&setup, None).unwrap();
        play(&mut game, "1");
        assert!(state(&game).contains("\tPlay\t"));
        drop(game.level.take());

        let area = area_for_map("9-Core").unwrap();
        game.launch(Launch {
            slot: Slot::First,
            save: setup.load_save().unwrap(),
            start: Start::Chapter { area, checkpoint: None },
        }, None);
        play(&mut game, "1");
        assert!(state(&game).contains("\tVignette\t"));
    }

    /// Starts the second file, finishes the Prologue, leaves in the middle of
    /// chapter 1 and goes on there after a restart. The first file must not
    /// change at any point.
    #[test]
    #[ignore = "needs a Celeste install in CELESTE_GAME"]
    fn the_second_file_keeps_its_own_progress() {
        let folder = std::env::temp_dir().join(format!("strawberry-slots-{}", std::process::id()));
        let game = std::env::var_os("CELESTE_GAME").expect("CELESTE_GAME is not set");
        let arguments = [game, "--save".into(), folder.clone().into()];
        let options = Options::parse(arguments.into_iter()).unwrap();
        let store = SaveStore::new(&folder);
        let names = TheoSisterNames {
            usual: "Alex",
            alternate: "Maddy",
        };
        store
            .save(Slot::First, &mut SaveData::new("First", names))
            .unwrap();
        let first = fs::read(store.path(Slot::First)).unwrap();
        let second = || store.load(Slot::Second, names).unwrap().unwrap();

        let setup = Setup::new(&options, NO_LIMIT).unwrap();
        let mut game = Application::new(&setup, None).unwrap();
        open_second_file(&mut game);
        assert!(state(&game).contains("Vignette"));
        play(&mut game, include_str!("../tests/replays/prologue.txt"));
        assert!(game.level.is_none(), "still in {}", state(&game));
        let mut save = second();
        assert!(save.areas[0].modes[0].completed);
        assert_eq!(save.unlocked_areas, 1);
        assert_eq!(save.resume(), Resume::ChapterSelect);

        // The map moves on to chapter 1 by itself.
        play(&mut game, "400\n1 confirm\n120\n1 confirm\n");
        for _ in 0..120 {
            if game.level.is_none() {
                play(&mut game, "1\n");
            }
        }
        assert!(game.level.is_some(), "still in {}", state(&game));
        confirm_save_and_quit_during_city_entry(&mut game);
        // The wipe starts on confirmation and holds the paused level through
        // the first fully black frame. Its last update switches to LevelExit.
        let mut tick = 101;
        for _ in 0..30 {
            play(&mut game, "1\n");
            tick += 1;
            assert!(game.between.is_none(), "passage started early at tick {tick}");
            assert!(state(&game).contains("\tPaused\t"));
        }
        play(&mut game, "1\n");
        tick += 1;
        assert_eq!(tick, 132);
        assert!(game.level.is_none());
        assert_eq!(state(&game), "Menu\tExitLevel");

        // Main is set synchronently by show_ending on the completing tick; the
        // menu's busy/reopen wipe affects input and drawing, not this trace.
        for expected in 1..=52 {
            play(&mut game, "1\n");
            tick += 1;
            if expected < 52 {
                assert!(game.between.is_some(), "passage ended early at tick {tick}");
                assert_ne!(
                    state(&game),
                    "Menu\tMain\t0",
                    "Main arrived early at tick {tick}"
                );
            }
            assert_eq!(tick, 132 + expected);
        }
        assert_eq!(tick, 184);
        assert!(
            game.between.is_none(),
            "passage did not finish after exactly 52 updates"
        );
        assert_eq!(state(&game), "Menu\tMain\t0");
        let session = second().current_session.unwrap();
        assert!(session.in_area);
        assert_eq!((session.area.id, session.deaths), (1, 1));
        game.close().unwrap();

        let mut game = Application::new(&setup, None).unwrap();
        open_second_file(&mut game);
        let room = state(&game);
        assert_eq!(room.split('\t').next(), Some(session.level.as_str()));
        game.close().unwrap();
        assert_eq!(second().current_session.unwrap().deaths, 2);

        assert_eq!(fs::read(store.path(Slot::First)).unwrap(), first);
        fs::remove_dir_all(folder).unwrap();
    }

    struct TestFolder {
        root: PathBuf,
        canonical: PathBuf,
    }

    impl TestFolder {
        fn new(name: &str) -> Self {
            use std::sync::atomic::{AtomicU64, Ordering};
            use std::time::{SystemTime, UNIX_EPOCH};
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let unique = NEXT.fetch_add(1, Ordering::Relaxed);
            let temp = std::env::temp_dir()
                .canonicalize()
                .expect("temporary directory canonicalizes");
            let root = temp.join(format!(
                "strawberry-exit-proof-{}-{nonce}-{unique}-{name}",
                std::process::id()
            ));
            // Create only this unique leaf. Never pre-delete a predictable path.
            fs::create_dir(&root).expect("fresh task-owned save root");
            let canonical = root.canonicalize().expect("save root canonicalizes");
            assert_eq!(canonical.parent(), Some(temp.as_path()));
            assert!(canonical.starts_with(&temp));
            assert!(!root.is_symlink());
            Self { root, canonical }
        }

        fn path(&self) -> &Path {
            &self.root
        }

        #[cfg(feature = "save-proof")]
        fn assert_contained(&self) {
            let temp = std::env::temp_dir().canonicalize().unwrap();
            let current = self.root.canonicalize().unwrap();
            assert_eq!(current, self.canonical, "save root was replaced");
            assert!(current.starts_with(&temp), "save root escaped temp");
            assert_eq!(current.parent(), Some(temp.as_path()));
            assert!(!self.root.is_symlink(), "save root became a symlink");
        }
    }

    impl Drop for TestFolder {
        fn drop(&mut self) {
            // Delete only the unique canonical leaf after verifying containment.
            if let Ok(current) = self.root.canonicalize() {
                let temp = std::env::temp_dir().canonicalize().unwrap();
                if current == self.canonical
                    && current.starts_with(&temp)
                    && current.parent() == Some(temp.as_path())
                    && !self.root.is_symlink()
                {
                    let _ = fs::remove_dir_all(&current);
                }
            }
        }
    }

    const NAMES: TheoSisterNames<'static> = TheoSisterNames {
        usual: "Alex",
        alternate: "Maddy",
    };

    #[cfg(feature = "save-proof")]
    fn input() -> Input {
        Input::default()
    }

    /// The observer must be the production store's existing clone, not a new
    /// store at the same path. A second real save through that clone must be
    /// visible to the first handle, proving positive and duplicate sensitivity.
    #[test]
    #[cfg(feature = "save-proof")]
    fn save_store_clone_shares_real_counter_and_detects_duplicate_writes() {
        let folder = TestFolder::new("counter-identity");
        folder.assert_contained();
        let production = SaveStore::new(folder.path());
        let observer = production.clone();
        assert_eq!(observer.save_call_count(), 0);
        let mut save = SaveData::new("Madeline", NAMES);
        production.save(Slot::First, &mut save).unwrap();
        assert_eq!(
            observer.save_call_count(),
            1,
            "clone missed the real production write"
        );
        let independent = SaveStore::new(folder.path());
        assert_eq!(
            independent.save_call_count(),
            0,
            "a new store must not share the counter"
        );
        observer.save(Slot::First, &mut save).unwrap();
        assert_eq!(
            production.save_call_count(),
            2,
            "identical duplicate write was not counted"
        );
        assert_eq!(observer.save_call_count(), 2);
        assert_eq!(independent.save_call_count(), 0);
        folder.assert_contained();
    }

    /// Snapshot the real store artifacts, including identical-rewrite evidence
    /// from metadata as well as bytes. Call counts come from the test-only
    /// counter at SaveStore::save, shared by every clone.
    #[cfg(feature = "save-proof")]
    #[derive(Debug, PartialEq, Eq)]
    struct StoreSnapshot {
        calls: usize,
        primary: Option<(Vec<u8>, u64, Option<std::time::SystemTime>)>,
        backup: Option<(Vec<u8>, u64, Option<std::time::SystemTime>)>,
        partial: Option<(Vec<u8>, u64, Option<std::time::SystemTime>)>,
    }

    #[cfg(feature = "save-proof")]
    fn file_snapshot(path: &Path) -> Option<(Vec<u8>, u64, Option<std::time::SystemTime>)> {
        let metadata = fs::metadata(path).ok()?;
        Some((
            fs::read(path).ok()?,
            metadata.len(),
            metadata.modified().ok(),
        ))
    }

    #[cfg(feature = "save-proof")]
    fn snapshot(store: &SaveStore, slot: Slot) -> StoreSnapshot {
        StoreSnapshot {
            calls: store.save_call_count(),
            primary: file_snapshot(&store.path(slot)),
            backup: file_snapshot(&store.backup_path(slot)),
            partial: file_snapshot(&store.path(slot).with_extension("partial")),
        }
    }

    #[cfg(feature = "save-proof")]
    fn assert_same_files(before: &StoreSnapshot, after: &StoreSnapshot) {
        assert_eq!(
            after.primary, before.primary,
            "primary changed or was identically rewritten"
        );
        assert_eq!(
            after.backup, before.backup,
            "backup changed or was identically rewritten"
        );
        assert_eq!(
            after.partial, before.partial,
            "partial changed or was identically rewritten"
        );
    }

    /// Resume a real slot in City's last room. Registration alone must never
    /// take the player out of the campfire or start a second exit write.
    #[test]
    #[cfg(feature = "save-proof")]
    #[ignore = "needs a Celeste install in CELESTE_GAME"]
    fn city_from_title_through_results_saves_once_and_advances() {
        let folder = TestFolder::new("city-results");
        let game = std::env::var_os("CELESTE_GAME").unwrap();
        let arguments = [game, "--save".into(), folder.path().into()];
        let options = Options::parse(arguments.into_iter()).unwrap();
        let setup = Setup::new(&options, NO_LIMIT).unwrap();
        let store = setup.store.clone().unwrap();
        store.save(Slot::First, &mut SaveData::new("First", NAMES)).unwrap();
        let first = snapshot(&store, Slot::First);

        let area = area_for_map("1-ForsakenCity").unwrap();
        let mut save = SaveData::new("Madeline", NAMES);
        save.areas[0].modes[0].completed = true;
        save.unlocked_areas = 1;
        let facts = strawberry::save::MapFacts {
            start_level: "1",
            strawberries: 20,
        };
        save.begin_session(area, Some("end"), facts).unwrap();
        save.save_and_quit();
        store.save(Slot::Second, &mut save).unwrap();

        let mut game = Application::new(&setup, None).unwrap();
        open_second_file(&mut game);
        assert!(state(&game).starts_with("end\t"));
        // Let the resumed player finish spawning before the first hop.
        play(&mut game, "60\n");
        for _ in 0..10 {
            play(&mut game, "8 right jump\n22 right\n");
            if state(&game).contains("\tComplete\t") {
                break;
            }
        }
        assert!(state(&game).contains("\tComplete\t"), "{}", state(&game));
        let before = store.save_call_count();
        for input in &Replay::parse(&"1 confirm\n9\n".repeat(600)).unwrap().0 {
            assert_eq!(game.tick(input), Flow::Continue);
            if game.level.is_none() {
                break;
            }
        }
        assert_eq!(state(&game), "Menu\tHome\tSnow");
        let written = snapshot(&store, Slot::Second);
        assert_eq!(written.calls, before + 1);
        assert!(written.partial.is_none());
        let mut reopened = store.load(Slot::Second, NAMES).unwrap().unwrap();
        assert!(reopened.areas[1].modes[0].completed);
        assert_eq!(reopened.unlocked_areas, 2);
        assert!(!reopened.session().in_area);
        assert_eq!(reopened.session().deaths, 1);
        assert_eq!(reopened.resume(), Resume::ChapterSelect);
        assert_eq!(reopened.last_area.id, 2);

        // A press just as the picture appears cannot dismiss the slide.
        play(&mut game, "190\n");
        assert_eq!(state(&game), "Menu\tHome\tSnow");
        play(&mut game, "10\n1 confirm\n200\n");
        assert_eq!(state(&game), "Menu\tHome\tPicture\tslide=1");
        play(&mut game, "1 confirm\n");
        let mut saw_death = false;
        for _ in 0..900 {
            assert_eq!(game.tick(&input()), Flow::Continue);
            let line = state(&game);
            if line.starts_with("Menu\tHome\tPanel\t") && line.contains("deaths=Some(1)") {
                saw_death = true;
            }
            if line == "Menu\tChapters\tarea=2" {
                break;
            }
        }
        assert!(saw_death);
        assert_eq!(state(&game), "Menu\tChapters\tarea=2");
        game.close().unwrap();
        assert_eq!(written, snapshot(&store, Slot::Second));
        assert_same_files(&first, &snapshot(&store, Slot::First));
        folder.assert_contained();
    }

    /// Full production-path proof uses the existing real setup. It remains
    /// ignored unless CELESTE_GAME is supplied by an authorized isolated run.
    #[test]
    #[cfg(feature = "save-proof")]
    #[ignore = "needs a Celeste install in CELESTE_GAME"]
    fn application_tick_proves_one_exit_save_reopen_menu_and_count_up() {
        let folder = TestFolder::new("application-proof");
        folder.assert_contained();
        let game = std::env::var_os("CELESTE_GAME").expect("CELESTE_GAME is not set");
        let content = PathBuf::from(&game).canonicalize().unwrap();
        assert_ne!(
            content, folder.canonical,
            "content and save root must differ"
        );
        assert!(
            !content.starts_with(folder.path()),
            "content aliases save root"
        );
        assert!(
            !folder.path().starts_with(&content),
            "save root aliases content"
        );
        let arguments = [game, "--save".into(), folder.path().into()];
        let options = Options::parse(arguments.into_iter()).unwrap();
        let setup = Setup::new(&options, NO_LIMIT).unwrap();
        // Observe the exact production store through its existing clone. A new
        // SaveStore would have a different counter and could not prove writes.
        let store = setup.store.clone().expect("production save store");
        // Match the established real setup: slot 0 already exists, so the
        // shared open_second_file navigation starts from its expected state.
        store
            .save(Slot::First, &mut SaveData::new("First", NAMES))
            .unwrap();
        assert_eq!(
            store.save_call_count(),
            1,
            "observer must share production counter identity"
        );
        let mut game = Application::new(&setup, None).unwrap();
        open_second_file(&mut game);
        play(&mut game, include_str!("../tests/replays/prologue.txt"));
        play(&mut game, "400\n1 confirm\n120\n1 confirm\n");
        for _ in 0..120 {
            if game.level.is_none() {
                play(&mut game, "1\n");
            }
        }
        assert!(game.level.is_some());
        folder.assert_contained();

        // Record earlier setup/checkpoint writes separately from the exit write.
        let before_exit = snapshot(&store, Slot::Second);
        let earlier_calls = before_exit.calls;
        confirm_save_and_quit_during_city_entry(&mut game);
        // Choice::Leave fades for Wipe::LENGTH (0.5 s) before Level::finish.
        // Wait on the real state rather than assuming the confirm tick.
        for _ in 0..120 {
            if game.between.is_some() {
                break;
            }
            play(&mut game, "1\n");
        }
        assert!(game.between.is_some(), "exit wait did not start");
        assert!(game.level.is_none(), "level was not finished at wait start");
        let at_wait_start = snapshot(&store, Slot::Second);
        assert_eq!(
            at_wait_start.calls,
            earlier_calls + 1,
            "exit did not call SaveStore::save exactly once"
        );
        assert!(at_wait_start.primary.is_some());
        assert!(at_wait_start.backup.is_some());
        assert!(
            at_wait_start.partial.is_none(),
            "partial remains after successful rename"
        );

        // Fresh-store reopen during the real wait.
        let during = store
            .clone()
            .load(Slot::Second, NAMES)
            .unwrap()
            .expect("mid-wait reopen");
        let session = during.current_session.as_ref().expect("saved session");
        assert!(session.in_area);
        assert_eq!(session.area.id, 1);
        assert_eq!(session.deaths, 1);
        let file_time = during.time;
        let area_time = during.areas[1].modes[0].time_played;
        let session_time = session.time;
        let total_deaths = during.total_deaths;
        let total_strawberries = during.total_strawberries;

        // Every real passage tick: no call and no identical rewrite of any artifact.
        for tick in 1..52 {
            assert_eq!(game.tick(&input()), Flow::Continue);
            let now = snapshot(&store, Slot::Second);
            assert_eq!(
                now.calls, at_wait_start.calls,
                "save called during passage tick {tick}"
            );
            assert_same_files(&at_wait_start, &now);
            assert!(game.between.is_some());
        }
        assert_eq!(game.tick(&input()), Flow::Continue);
        assert!(game.between.is_none(), "passage did not finish on tick 52");
        let at_menu = snapshot(&store, Slot::Second);
        assert_eq!(
            at_menu.calls, at_wait_start.calls,
            "passage end repeated save"
        );
        assert_same_files(&at_wait_start, &at_menu);

        // SaveAndQuit returns to Main, not a CountUp panel. The real trace and
        // input behavior establish the menu handoff without private accessors.
        assert_eq!(state(&game), "Menu\tMain\t0");
        let after = store.load(Slot::Second, NAMES).unwrap().unwrap();
        assert_eq!(after.time, file_time, "file clock changed during passage");
        assert_eq!(
            after.areas[1].modes[0].time_played, area_time,
            "area clock changed"
        );
        assert_eq!(
            after.current_session.as_ref().unwrap().time,
            session_time,
            "session clock changed"
        );
        assert_eq!(after.total_deaths, total_deaths, "death tally changed");
        assert_eq!(
            after.total_strawberries, total_strawberries,
            "berry tally changed"
        );

        game.close().unwrap();
        let at_close = snapshot(&store, Slot::Second);
        assert_eq!(at_close.calls, at_wait_start.calls, "close repeated save");
        assert_same_files(&at_wait_start, &at_close);
        folder.assert_contained();
    }

    /// A real later-stage failure: backup write/readback succeeds, then the
    /// partial path is a task-owned directory so fs::write(partial) fails.
    /// Existing primary and backup remain untouched; no root deletion occurs.
    #[test]
    #[cfg(feature = "save-proof")]
    #[ignore = "needs a Celeste install in CELESTE_GAME"]
    fn application_tick_preserves_prior_files_on_partial_write_failure() {
        let folder = TestFolder::new("partial-failure");
        folder.assert_contained();
        let game = std::env::var_os("CELESTE_GAME").expect("CELESTE_GAME is not set");
        let arguments = [game, "--save".into(), folder.path().into()];
        let options = Options::parse(arguments.into_iter()).unwrap();
        let setup = Setup::new(&options, NO_LIMIT).unwrap();
        // Observe the exact production store through its existing clone. A new
        // SaveStore would have a different counter and could not prove writes.
        let store = setup.store.clone().expect("production save store");
        // Match the established real setup: slot 0 already exists, so the
        // shared open_second_file navigation starts from its expected state.
        store
            .save(Slot::First, &mut SaveData::new("First", NAMES))
            .unwrap();
        assert_eq!(
            store.save_call_count(),
            1,
            "observer must share production counter identity"
        );
        let mut game = Application::new(&setup, None).unwrap();
        open_second_file(&mut game);
        play(&mut game, include_str!("../tests/replays/prologue.txt"));
        play(&mut game, "400\n1 confirm\n120\n1 confirm\n");
        for _ in 0..120 {
            if game.level.is_none() {
                play(&mut game, "1\n");
            }
        }
        assert!(game.level.is_some());

        // Establish a known good primary/backup pair through the real store.
        let mut prior = SaveData::new("Prior", NAMES);
        prior.total_deaths = 11;
        store.save(Slot::Second, &mut prior).unwrap();
        let before = snapshot(&store, Slot::Second);
        assert!(before.primary.is_some() && before.backup.is_some());
        assert!(before.partial.is_none());
        let calls_before_exit = before.calls;

        // Replace only the unique partial leaf with a directory. Root, settings,
        // primary, and backup are not deleted or modified.
        let partial = store.path(Slot::Second).with_extension("partial");
        fs::create_dir(&partial).unwrap();
        folder.assert_contained();
        confirm_save_and_quit_during_city_entry(&mut game);
        for _ in 0..120 {
            if game.between.is_some() {
                break;
            }
            play(&mut game, "1\n");
        }
        assert!(game.between.is_some());
        let failure = {
            let between = game.between.as_ref().unwrap();
            let Destination::Results(_, ending) = &between.next else {
                panic!("expected the production ending");
            };
            assert!(ending.saved.is_err(), "real later-stage error was lost");
            ending.saved.as_ref().unwrap_err().clone()
        };
        assert!(
            failure.contains("cannot write"),
            "existing error policy changed"
        );
        let after_failure = snapshot(&store, Slot::Second);
        assert_eq!(
            after_failure.calls,
            calls_before_exit + 1,
            "failure path call count"
        );
        // Backup may have been rewritten with the new exit save; primary must be
        // the prior good file and partial must still be the injected directory.
        assert_eq!(
            after_failure.primary, before.primary,
            "primary changed on partial failure"
        );
        assert!(partial.is_dir(), "partial failure fixture was removed");
        assert!(after_failure.backup.is_some(), "backup was not preserved");

        while game.between.is_some() {
            assert_eq!(game.tick(&input()), Flow::Continue);
        }
        let after_passage = snapshot(&store, Slot::Second);
        assert_eq!(
            after_passage.calls, after_failure.calls,
            "passage retried failed save"
        );
        assert_eq!(after_passage.primary, before.primary);
        assert!(partial.is_dir());
        game.close().unwrap();
        let after_close = snapshot(&store, Slot::Second);
        assert_eq!(
            after_close.calls, after_failure.calls,
            "close retried failed save"
        );
        assert_eq!(after_close.primary, before.primary);
        assert!(partial.is_dir());
        folder.assert_contained();

        // Remove only the injected partial directory, then verify the prior
        // primary remains loadable through the real store.
        fs::remove_dir(&partial).unwrap();
        let reopened = store.load(Slot::Second, NAMES).unwrap().unwrap();
        assert_eq!(
            reopened.total_deaths, 11,
            "prior good primary was not preserved"
        );
        folder.assert_contained();
    }

    /// CountUp construction and timing use the real public save/session API.
    /// The full Application tests above assert the actual menu handoff; this
    /// test covers the count-up duration without reading private Menu state.
    #[test]
    fn count_up_uses_real_session_stats_and_established_timing() {
        use strawberry::save::{AreaKey, AreaMode, MapFacts};
        use strawberry::scene_flow::CountUp;

        let names = NAMES;
        let area = AreaKey::new(1, AreaMode::Normal);
        let facts = MapFacts {
            start_level: "1",
            strawberries: 0,
        };
        let mut save = SaveData::new("Madeline", names);
        save.begin_session(area, None, facts).unwrap();
        // Real public session/stat updates, not a manually constructed CountUp.
        save.record_death();
        save.record_death();
        save.record_death();
        save.record_death();
        let expected = CountUp::after(&save).expect("real session has count-up inputs");
        let mut count_up = expected;
        let mut updates = 0;
        while !count_up.update(DELTA, false) {
            updates += 1;
            assert!(updates < 10_000, "real count-up did not finish");
        }
        updates += 1;
        // Four deaths on an unfinished A side are not counted until completion;
        // the real routine therefore has only its startup/terminal waits.
        assert_eq!(updates, 4, "real CountUp timing changed");

        // Menu handoff policy remains visible in the full production tests:
        // SaveAndQuit returns to Main; GiveUp returns to Panel and constructs
        // CountUp before clearing current_session.
    }

    fn summit_a_completed_save() -> SaveData {
        use strawberry::save::{AreaKey, AreaMode, LevelTimer, MapFacts};
        let area = AreaKey::new(7, AreaMode::Normal);
        let facts = MapFacts {
            start_level: "a-00-intro",
            strawberries: 0,
        };
        let mut save = SaveData::new("Madeline", NAMES);
        save.assists.dash_assist = true;
        save.begin_session(area, None, facts).unwrap();
        save.complete_area(&mut LevelTimer::default(), [], facts);
        save
    }

    /// From the Summit's completion picture through every credits room, both
    /// the normal end of the roll and Skip Cutscene enter the Epilogue in a
    /// fresh area 8 session of the same save. Area 7 stays complete, no death
    /// is counted, the assist is restored and no credits room is kept.
    #[test]
    #[ignore = "needs a Celeste install in CELESTE_GAME"]
    fn summit_a_completion_enters_the_credits_and_then_the_epilogue() {
        use strawberry::runtime::Button;
        for skip in [false, true] {
            let folder = TestFolder::new(if skip { "credits-skip" } else { "credits-normal" });
            let game_path = std::env::var_os("CELESTE_GAME").unwrap();
            let args = [game_path, "--save".into(), folder.path().into()];
            let options = Options::parse(args.into_iter()).unwrap();
            let setup = Setup::new(&options, NO_LIMIT).unwrap();
            let mut game = Application::new(&setup, None).unwrap();
            game.show_ending(
                Slot::First,
                Ending {
                    exit: Exit::Completed,
                    save: summit_a_completed_save(),
                    saved: Ok(()),
                    audio: None,
                    presentation: None,
                    presentation_seed: 7,
                    snow: None,
                    from_words: false,
                },
            );
            let button = |button: Button| {
                let mut input = Input::default();
                input.held.insert(button);
                input.pressed.insert(button);
                input
            };
            // The titleless Summit picture: no map panel appears.
            let mut saw_picture = false;
            let mut saw_slide_end = false;
            let mut tick = 0;
            while game.level.is_none() && tick < 2000 {
                let line = state(&game);
                assert!(!line.contains("Panel"), "Summit A showed a map panel: {line}");
                saw_picture |= line.starts_with("Menu\tHome\tPicture\t");
                saw_slide_end |= line.starts_with("Menu\tHome\tPicture\tslide=1");
                let input = if tick % 25 == 24 {
                    button(Button::Confirm)
                } else {
                    Input::default()
                };
                assert_eq!(game.tick(&input), Flow::Continue);
                tick += 1;
            }
            assert!(saw_picture, "no completion picture");
            assert!(saw_slide_end, "the picture's slide never finished");
            assert!(game.level.is_some(), "the credits never opened");

            let mut rooms: Vec<String> = Vec::new();
            let mut skipped = false;
            let mut loading = Vec::new();
            let mut pause_step = 0;
            let mut ticks = 0;
            loop {
                let line = state(&game);
                let room = line.split('\t').next().unwrap_or_default().to_owned();
                if room.starts_with("credits-") {
                    assert!(
                        !game.level.as_ref().unwrap().1.save().assists.dash_assist,
                        "dash assist stayed on in the credits"
                    );
                    if rooms.last() != Some(&room) {
                        rooms.push(room.clone());
                    }
                }
                if room == "outside" {
                    break;
                }
                if room == "Menu" {
                    loading.push(line.clone());
                } else {
                    assert!(room.starts_with("credits-"), "unexpected state {line}");
                }
                let input = if skip && !skipped {
                    if pause_step == 0 && line.contains("\tCredits\t") {
                        pause_step = 1;
                        button(Button::Pause)
                    } else if pause_step == 1 {
                        pause_step = 2;
                        button(Button::MenuDown)
                    } else if pause_step == 2 {
                        pause_step = 3;
                        button(Button::Confirm)
                    } else {
                        if pause_step == 3 {
                            skipped = true;
                        }
                        Input::default()
                    }
                } else {
                    Input::default()
                };
                assert_eq!(game.tick(&input), Flow::Continue);
                if skip && !skipped && (1..=2).contains(&pause_step) {
                    // The credits are still black. The menu does not uncover
                    // them, and itself shows from its second tick on.
                    let mut frame = Frame::default();
                    game.draw(&mut frame);
                    let screen = frame.with_hud().expect("the credits have an overlay");
                    let is_black = |pixel: &[u8; 4]| pixel[..3] == [0; 3];
                    let lit = screen.rgba.as_chunks::<4>().0.iter().filter(|it| !is_black(it));
                    let lit = lit.count();
                    let (least, most) = [(0, 0), (1, 200_000)][pause_step - 1];
                    assert!((least..=most).contains(&lit), "{lit} pixels at step {pause_step}");
                }
                ticks += 1;
                assert!(ticks < 40000, "the credits did not end: {line}");
            }
            assert_eq!(loading, ["Menu\tEnterLevel", "Menu\tLoadLevel"]);
            if skip {
                assert!(skipped, "Skip Cutscene was never chosen");
            }
            let expected: Vec<String> = [
                "credits-summit",
                "credits-dashes",
                "credits-walking",
                "credits-tree",
                "credits-clouds",
                "credits-resort",
                "credits-wallslide",
                "credits-payphone",
                "credits-city",
                "credits-prologue",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect();
            if skip {
                assert_eq!(rooms, ["credits-summit"], "skip exits the first room");
            } else {
                assert_eq!(rooms, expected);
            }
            let line = state(&game);
            assert!(line.starts_with("outside\t"), "{line}");
            assert!(line.contains("\tstate-12\t"), "the Epilogue walks in: {line}");
            assert!(game.between.is_none());
            let level = &game.level.as_ref().expect("the Epilogue is running").1;
            let save = level.save();
            assert_eq!(save.session().area, AreaKey::new(8, AreaMode::Normal));
            assert_eq!(save.session().level, "outside");
            assert_eq!(save.last_area, AreaKey::new(8, AreaMode::Normal));
            assert_eq!(save.session().deaths, 0);
            assert_eq!(save.total_deaths, 0);
            assert!(save.assists.dash_assist, "the assist is restored");
            assert!(save.areas[7].modes[0].completed);
            assert_eq!(save.unlocked_areas, 8);
            assert_eq!(level.area(), AreaKey::new(8, AreaMode::Normal));
        }
    }

    /// Runs a tick, which has to mix exactly one tick of sound.
    #[track_caller]
    fn mixed_tick(game: &mut Application, input: &Input) -> Flow {
        let updates = |game: &mut Application| {
            let mut updates = None;
            game.sound(|audio| {
                updates = Some(audio.updates());
                Ok(())
            });
            updates.expect("the sound is on")
        };
        let before = updates(game);
        let at = state(game);
        let flow = game.tick(input);
        assert_eq!(updates(game) - before, 1, "from {at:?} to {:?}", state(game));
        flow
    }

    /// Runs a replay through [`mixed_tick`].
    #[track_caller]
    fn mixed(game: &mut Application, replay: &str) {
        for input in &Replay::parse(replay).unwrap().0 {
            assert_eq!(mixed_tick(game, input), Flow::Continue);
        }
    }

    /// Presses Confirm every 25 ticks until `done`, and counts the ticks.
    #[track_caller]
    fn mixed_until(game: &mut Application, done: impl Fn(&Application) -> bool) -> usize {
        let mut ticks = 0;
        while !done(game) {
            mixed(game, if ticks % 25 == 24 { "1 confirm\n" } else { "1\n" });
            ticks += 1;
            assert!(ticks < 3000, "still at {}", state(game));
        }
        ticks
    }

    /// Leaving a level goes over snow to the map, and shows the sign for the save.
    #[test]
    #[ignore = "needs a Celeste install in CELESTE_GAME"]
    fn snow_lies_between_a_level_and_the_map() {
        let folder = TestFolder::new("snowy-exit");
        let content = std::env::var_os("CELESTE_GAME").unwrap();
        let args = [content, "--save".into(), folder.path().into()];
        let options = Options::parse(args.into_iter()).unwrap();
        let setup = Setup::new(&options, NO_LIMIT).unwrap();
        let mut game = Application::new(&setup, None).unwrap();
        let mut save = setup.load_save().unwrap();
        save.areas[0].modes[0].completed = true;
        save.unlocked_areas = 1;
        let area = AreaKey::new(1, AreaMode::Normal);
        let start = Start::Chapter { area, checkpoint: None };
        game.launch(Launch { slot: Slot::First, save, start }, None);
        play(&mut game, "150\n1 pause\n5\n");
        // Save and Quit, whichever rows are above it.
        while game.level.as_ref().unwrap().1.selected_pause_action()
            != Some(menu::PauseAction::SaveAndQuit)
        {
            play(&mut game, "1 menu-down\n3\n");
        }
        play(&mut game, "1 confirm\n");
        let mut ticks = 0;
        while game.between.is_none() {
            play(&mut game, "1\n");
            ticks += 1;
            assert!(ticks < 60);
        }
        let light = |game: &Application, left: usize| {
            let mut frame = Frame::default();
            game.draw(&mut frame);
            let picture = frame.hud();
            let width = picture.width as usize;
            let (pixels, _) = picture.rgba.as_chunks::<4>();
            let part = (840..1000).flat_map(|y| &pixels[y * width + left..][..160]);
            part.filter(|pixel| pixel[2] > 90).count()
        };
        let whole = |game: &Application| {
            let mut frame = Frame::default();
            game.draw(&mut frame);
            let (pixels, _) = frame.hud().rgba.as_chunks::<4>();
            pixels.iter().filter(|pixel| pixel[..3] != [0; 3]).count()
        };
        assert!(whole(&game) > 1_000_000, "it is not black");
        play(&mut game, "15\n");
        assert!(light(&game, 1680) > 1000, "the mountain draws itself");
        play(&mut game, "35\n");
        assert!(game.between.is_some());
        assert!(light(&game, 1680) < 1000, "and has gone");
        play(&mut game, "3\n");
        assert!(game.between.is_none() && game.level.is_none());
    }

    /// The mixer's clock is the game's: it neither stops behind black screens
    /// nor runs twice when one tick ends a scene and begins another.
    #[test]
    #[ignore = "needs a Celeste install and its sound banks in CELESTE_GAME"]
    fn every_tick_mixes_one_tick_of_sound() {
        let folder = TestFolder::new("one-update");
        let content = std::env::var_os("CELESTE_GAME").unwrap();
        let args = [content, "--save".into(), folder.path().into()];
        let options = Options::parse(args.into_iter()).unwrap();
        let setup = Setup::new(&options, NO_LIMIT).unwrap();
        let open = || Audio::open(&options.content, audio::Output::Silent).unwrap();
        let mut game = Application::new(&setup, Some(open())).unwrap();

        // Into the City, behind its postcard and a black screen.
        mixed(&mut game, "60\n");
        game.set_out(Launch {
            slot: Slot::First,
            save: SaveData::new("Madeline", NAMES),
            start: Start::Chapter {
                area: AreaKey::new(1, AreaMode::Normal),
                checkpoint: None,
            },
        });
        assert!(game.between.as_ref().unwrap().entry.is_some());
        mixed_until(&mut game, |game| game.level.is_some());

        // Out of it by the pause menu. Nothing shows on that way, and nothing
        // but the clock runs.
        mixed(&mut game, "60\n1 pause\n9\n1 menu-down\n9\n1 menu-down\n19\n1 confirm\n");
        mixed_until(&mut game, |game| game.level.is_none());
        let between = game.between.as_ref().expect("the level has just ended");
        assert!(between.entry.is_none());
        let waits = |game: &Application| game.between.is_none();
        assert_eq!(mixed_until(&mut game, waits), 52);
        assert_eq!(state(&game), "Menu\tMain\t0");

        game.start_pico8();
        assert!(game.pico8.is_some());
        mixed(&mut game, "60\n");
        game.pico8 = None;

        // A finished level hands over within its own last tick, so showing the
        // results must not add to the clock.
        let updates = |game: &Application| game.audio.as_ref().unwrap().updates();
        let before = updates(&game);
        let ending = Ending {
            exit: Exit::Completed,
            save: summit_a_completed_save(),
            saved: Ok(()),
            audio: None,
            presentation: None,
            presentation_seed: 7,
            snow: None,
            from_words: false,
        };
        game.show_ending(Slot::First, ending);
        assert_eq!(updates(&game), before);

        // The picture, the credits and their skip, and the way to the Epilogue.
        mixed_until(&mut game, |game| game.level.is_some());
        mixed(&mut game, "60\n1 pause\n1 menu-down\n1 confirm\n");
        mixed_until(&mut game, |game| state(game).starts_with("outside\t"));
        mixed(&mut game, "60\n");

        // Leaving the game counts too.
        let mut game = Application::new(&setup, Some(open())).unwrap();
        mixed(&mut game, "30\n1 confirm\n150\n");
        for _ in 0..3 {
            mixed(&mut game, "1 menu-down\n10\n");
        }
        assert_eq!(state(&game), "Menu\tMain\t3");
        let mut input = Input::default();
        input.held.insert(strawberry::runtime::Button::Confirm);
        input.pressed.insert(strawberry::runtime::Button::Confirm);
        let mut ticks = 0;
        while mixed_tick(&mut game, &input) == Flow::Continue {
            input = Input::default();
            ticks += 1;
            assert!(ticks < 120, "the game never ended");
        }
    }

    /// The windowed application plays the 3D mountain fall while the level
    /// waits, then hands the next update back to Reflection's fall room.
    #[test]
    #[ignore = "needs a Celeste install in CELESTE_GAME"]
    fn reflection_fall_plays_mountain_and_resumes_room_04() {
        let game_path = std::env::var_os("CELESTE_GAME").unwrap();
        let args = [
            game_path,
            "--map".into(),
            "6-Reflection".into(),
            "--room".into(),
            "04".into(),
        ];
        let options = Options::parse(args.into_iter()).unwrap();
        let setup = Setup::new(&options, NO_LIMIT).unwrap();
        let mut game = Application::new(&setup, None).unwrap();
        assert!(state(&game).starts_with("04\t"), "{}", state(&game));
        game.begin_reflection_fall();
        assert!(game.reflection_fall.is_some());
        let mut frame = Frame::default();
        game.draw(&mut frame);
        let mut initial = Vec::new();
        frame.write_ppm(&mut initial).unwrap();
        let body = &initial[initial.len() - 1920 * 1080 * 3..];
        let colors: std::collections::HashSet<[u8; 3]> = body
            .chunks_exact(3)
            .map(|rgb| [rgb[0], rgb[1], rgb[2]])
            .collect();
        let colored = body
            .chunks_exact(3)
            .filter(|rgb| rgb[0] != rgb[1] || rgb[1] != rgb[2])
            .count();
        assert!(
            colors.len() > 32,
            "mountain fall has only {} colors",
            colors.len()
        );
        assert!(
            colored > 500,
            "mountain fall has only {colored} coloured pixels"
        );
        let mut last_hash = initial.iter().fold(0xcbf2_9ce4_8422_2325_u64, |hash, &b| {
            (hash ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        });
        for tick in 1..=364 {
            assert_eq!(game.tick(&Input::default()), Flow::Continue);
            assert!(
                game.reflection_fall.is_some(),
                "fall ended early at tick {tick}"
            );
            if matches!(tick, 24 | 75 | 200 | 315 | 333) {
                game.draw(&mut frame);
                let mut ppm = Vec::new();
                frame.write_ppm(&mut ppm).unwrap();
                let hash = ppm.iter().fold(0xcbf2_9ce4_8422_2325_u64, |hash, &b| {
                    (hash ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
                });
                assert_ne!(hash, last_hash, "fall frame did not change at tick {tick}");
                last_hash = hash;
            }
        }
        assert_eq!(game.tick(&Input::default()), Flow::Continue);
        assert!(
            game.reflection_fall.is_none(),
            "fall did not end at tick 365"
        );
        assert!(state(&game).starts_with("04\t"), "{}", state(&game));
        play(&mut game, "10\n");
        assert!(state(&game).starts_with("04\t"), "{}", state(&game));
        assert!(game.reflection_fall.is_none());
        game.close().unwrap();
    }
}
