//! Chooses the music and ambience of a level, as Celeste 1.4 does.
//!
//! What should be playing is stored in [`Session::audio`], so it survives death
//! and saving. A chapter or checkpoint fills it in ([`Session::new`]). Rooms,
//! triggers and puzzles then change it, and [`Music`] sends it to [`Audio`].
//! Some effects, such as fades, skip the session on purpose: they last only
//! until the next room or respawn.
//!
//! The caller drives it in this order:
//!
//! ```ignore
//! let mut music = Music::new(&map, session.area);
//! music.enter(&mut audio, &mut session, room, Entry::Start)?;
//! // Each tick:
//! music.touch(&mut audio, &mut session, player)?; // while the player is in control
//! music.update(&mut audio, &mut session, player)?; // also during transitions
//! // When the player dies:
//! music.leave_triggers(&mut audio, &mut session)?;
//! music.enter(&mut audio, &mut session, room, Entry::Respawn)?;
//! // When the player crosses into another room:
//! music.enter(&mut audio, &mut session, next, Entry::Transition)?;
//! music.finish_transition(&mut audio, next)?; // once the camera has arrived
//! // When the level closes:
//! music.end(&mut audio)?;
//! ```
//!
//! An event that no bank has is silence here, not an error, as in the game.

use crate::audio::{Audio, AudioError, Result, Sound, Stop, event_for_handle};
use crate::maps::{Attributes, Entity, Map, Room};
use crate::rooms::Body;
use crate::save::{AreaKey, AreaMode, AudioState, AudioTrack, CoreMode, Session};

const OLD_SITE: AreaKey = AreaKey::new(2, AreaMode::Normal);
const MIRROR_TEMPLE: usize = 5;
const CORE: AreaKey = AreaKey::new(9, AreaMode::Normal);

const CHASE_MUSIC: &str = "event:/music/lvl2/chase";
/// World x where the Old Site chase begins and where it is at its height.
const CHASE_SPAN: (f32, f32) = (1150.0, 2832.0);
const MIRROR_MUSIC: &str = "event:/music/lvl5/mirror";
const CORE_MUSIC: &str = "event:/music/lvl9/main";
const FINAL_ASCENT_MUSIC: &str = "event:/music/lvl7/final_ascent";
const ELECTRICITY: &str = "event:/new_content/env/10_electricity";

const PROGRESS: &str = "progress";
/// Music that fits the "whisper" rooms has the whispers on this layer.
const WHISPER_LAYER: &str = "layer6";
/// Where in a bar the Farewell cassette music starts. Setting it again would
/// make the music jump, so only the start of a level sends it.
const START_NOTE: &str = "sixteenth_note";
/// How far above the player's feet the water has to reach to muffle the music.
const EAR_HEIGHT: f32 = 12.0;

/// How the player comes into a room.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry {
    /// The level opens: a new chapter, a checkpoint or a continued save.
    Start,
    /// The same room again after a death or a retry.
    Respawn,
    /// Walking in from a room next door.
    Transition,
    /// A cutscene moves the player.
    Teleport,
}

/// Pausing owns a separate mix. The selected speed can still change in its menu.
pub(crate) fn level_speed(
    speed: i32,
    player: bool,
    cutscene: bool,
    wiping: bool,
    frozen: bool,
) -> i32 {
    if player && !cutscene && !wiping && !frozen {
        speed
    } else {
        10
    }
}

/// The sound of one open level.
pub struct Music {
    mix: crate::audio::LevelMix,
    pub(crate) dialogue: Option<crate::dialog::Dialogue>,
    pub(crate) local: RoomSounds,
    pub(crate) idle: crate::player::IdleSounds,
    pub(crate) aim: crate::player::AimSound,
    ambience: Ambience,
    area: AreaKey,
    /// The mode last given to [`Music::set_core_mode`].
    core_mode: CoreMode,
    /// The current room's audio triggers, in map order.
    triggers: Vec<Trigger>,
    /// The current room's water, in world pixels.
    water: Vec<Body>,
    has_conveyors: bool,
    electricity: Option<Sound>,
    /// World x where the Mirror Temple's last stretch begins and ends.
    temple_span: Option<(f32, f32)>,
    in_temple_ending: bool,
}

impl Music {
    pub fn new(map: &Map, area: AreaKey) -> Music {
        let temple_span = (area == AreaKey::new(MIRROR_TEMPLE, AreaMode::Normal))
            .then(|| {
                let (first, last) = (map.room("e-01")?.bounds, map.room("e-09")?.bounds);
                Some((first.x as f32, (last.x + last.width) as f32))
            })
            .flatten();
        Music {
            ambience: Ambience::default(),
            mix: Default::default(),
            dialogue: None,
            local: Default::default(),
            idle: Default::default(),
            aim: Default::default(),
            area,
            core_mode: CoreMode::None,
            triggers: Vec::new(),
            water: Vec::new(),
            has_conveyors: false,
            electricity: None,
            temple_span,
            in_temple_ending: false,
        }
    }

    /// Room settings belong to the session even when the host has no audio device.
    pub(crate) fn set_room_audio(session: &mut Session, room: &Room) {
        let settings = &room.audio;
        let state = &mut session.audio;
        if !settings.music.is_empty() {
            state.music.set_event(event_for_handle(&settings.music));
        }
        // The Core's layers follow its hot and cold modes instead.
        if session.area != CORE {
            for (index, on) in settings.music_layers.iter().enumerate() {
                set_layer(&mut state.music, index + 1, on.unwrap_or(false));
            }
        }
        if let Some(progress) = settings.music_progress.filter(|progress| *progress >= 0) {
            state.music.set_parameter(PROGRESS, progress as f32);
        }
        state
            .music
            .set_parameter(WHISPER_LAYER, switch(room.whisper));
        if !settings.ambience.is_empty() {
            state
                .ambience
                .set_event(event_for_handle(&settings.ambience));
        }
        if let Some(progress) = settings.ambience_progress.filter(|progress| *progress >= 0) {
            state.ambience.set_parameter(PROGRESS, progress as f32);
        }
    }

    /// Applies a room's audio settings. What the room leaves out goes on as it
    /// was, except the layers, which every room sets.
    ///
    /// Reads `session.core_mode`, so store a mode the player changed there
    /// before a transition.
    pub fn enter(
        &mut self,
        audio: &mut Audio,
        session: &mut Session,
        room: &Room,
        entry: Entry,
    ) -> Result<()> {
        self.leave_room(audio)?;
        // The old room's triggers have the last word before the new room.
        self.leave_triggers(audio, session)?;
        match entry {
            Entry::Start => audio.set_underwater(false)?,
            Entry::Respawn => set_music_parameter(audio, "fade", 1.0)?,
            Entry::Transition | Entry::Teleport => {}
        }

        let settings = &room.audio;
        if !settings.delay_alt_music_fade {
            set_alt_music(audio, event_for_handle(&settings.alt_music))?;
        }
        Self::set_room_audio(session, room);
        self.ambience
            .apply(audio, &session.audio, entry == Entry::Start)?;
        let core_mode = session.core_mode;
        self.set_core_mode(audio, session, core_mode)?;

        self.triggers = room
            .triggers
            .iter()
            .filter_map(|t| Trigger::new(t, room))
            .collect();
        self.water = room
            .entities
            .iter()
            .filter(|entity| entity.name == "water")
            .map(|entity| world_area(entity, room))
            .collect();
        if room.underwater {
            self.water.push(Body {
                x: room.bounds.x as f32,
                y: room.bounds.y as f32,
                width: room.bounds.width as f32,
                height: room.bounds.height as f32,
            });
        }
        self.in_temple_ending = room.name.contains("e-");
        self.enter_electricity(audio, session, room)?;

        let has_conveyors = room.entities.iter().any(|e| e.name == "wallBooster");
        if entry == Entry::Transition {
            // The game counts them while both rooms are still loaded.
            let either = has_conveyors || self.has_conveyors;
            self.ambience
                .set_parameter(audio, "has_conveyors", switch(either))?;
        }
        self.has_conveyors = has_conveyors;

        if entry == Entry::Start && self.area.id == MIRROR_TEMPLE {
            // The seekers' controller joins the level after its first room.
            session.audio.music.set_parameter("layer3", 0.0);
            self.apply(audio, session)?;
        }
        Ok(())
    }

    /// Call when the camera has reached the room given to [`Music::enter`].
    pub fn finish_transition(&mut self, audio: &mut Audio, room: &Room) -> Result<()> {
        if room.audio.delay_alt_music_fade {
            set_alt_music(audio, event_for_handle(&room.audio.alt_music))?;
        }
        Ok(())
    }

    /// Runs what depends on where the player is in the chapter. `player` is
    /// their hitbox in world pixels. Skip this while there is no player.
    pub fn update(&mut self, audio: &mut Audio, session: &mut Session, player: Body) -> Result<()> {
        let x = center(player).0;
        if self.area == OLD_SITE && audio.music() == CHASE_MUSIC {
            // Not clamped: FMOD limits it to the parameter's own range.
            let (start, end) = CHASE_SPAN;
            set_music_parameter(audio, "escape", (x - start) / (end - start))?;
        }
        if let Some((start, end)) = self.temple_span
            && self.in_temple_ending
            && audio.music() == MIRROR_MUSIC
        {
            let done = ramp(x, start, end);
            session.audio.music.set_parameter("layer1", 1.0 - done);
            session.audio.music.set_parameter("layer5", done);
            self.apply(audio, session)?;
        }
        Ok(())
    }

    /// Runs the room's audio triggers and muffles the music under water.
    /// `player` is their hitbox in world pixels.
    ///
    /// Call each tick after the player moves, but not during a transition or
    /// once the player is dead.
    pub fn touch(&mut self, audio: &mut Audio, session: &mut Session, player: Body) -> Result<()> {
        for trigger in &mut self.triggers {
            let was_inside = trigger.is_inside;
            trigger.is_inside = overlaps(trigger.area, player);
            if trigger.is_inside {
                if !was_inside {
                    trigger.enter(audio, session, &mut self.ambience)?;
                }
                trigger.stay(audio, session, &mut self.ambience, player)?;
            } else if was_inside {
                trigger.leave(audio, session, &mut self.ambience)?;
            }
        }
        self.hear_water(audio, player)
    }

    /// The part of [`Music::touch`] that is no trigger: water muffles the music. For
    /// a player whom the triggers do not see.
    pub fn hear_water(&self, audio: &mut Audio, player: Body) -> Result<()> {
        let wet = |player| self.water.iter().any(|&water| overlaps(water, player));
        let head = Body {
            y: player.y - EAR_HEIGHT,
            ..player
        };
        audio.set_underwater(wet(player) && wet(head))
    }

    /// Undoes the triggers the player is in. Call when the player dies;
    /// [`Music::enter`] does it for the other ways out of a room.
    pub fn leave_triggers(&mut self, audio: &mut Audio, session: &mut Session) -> Result<()> {
        for trigger in &mut self.triggers {
            if std::mem::take(&mut trigger.is_inside) {
                trigger.leave(audio, session, &mut self.ambience)?;
            }
        }
        Ok(())
    }

    /// Sends `session.audio` to the mixer. Call after changing it directly, as
    /// cutscenes do.
    pub fn apply(&mut self, audio: &mut Audio, session: &Session) -> Result<()> {
        self.ambience.apply(audio, &session.audio, false)
    }

    /// Changes the ambience until the next room, without telling the session.
    /// `None` stops it. Use this and not [`Audio::set_ambience`], or later
    /// changes here would go to the wrong event.
    pub fn set_ambience(&mut self, audio: &mut Audio, event: Option<&str>) -> Result<()> {
        self.ambience.set(audio, event.unwrap_or(""), &[])
    }

    /// Sets this for the ambience that plays, without telling the session.
    pub fn set_ambience_parameter(
        &mut self,
        audio: &mut Audio,
        name: &str,
        value: f32,
    ) -> Result<()> {
        self.ambience.set_parameter(audio, name, value)
    }

    /// Switches the Core's sound between hot and cold.
    pub fn set_core_mode(
        &mut self,
        audio: &mut Audio,
        session: &mut Session,
        mode: CoreMode,
    ) -> Result<()> {
        if self.core_mode == mode {
            return Ok(());
        }
        self.core_mode = mode;
        self.ambience
            .set_parameter(audio, "room_state", switch(mode != CoreMode::Hot))?;
        if audio.music() == CORE_MUSIC {
            set_layer(&mut session.audio.music, 1, mode == CoreMode::Hot);
            set_layer(&mut session.audio.music, 2, mode == CoreMode::Cold);
            self.apply(audio, session)?;
        }
        Ok(())
    }

    /// Fits the ambience to the wind. `target` is the speed the wind is heading
    /// for. Call whenever the wind pattern sets a new one.
    pub fn set_wind(&mut self, audio: &mut Audio, target: (f32, f32), strong: bool) -> Result<()> {
        let along = if target.0 != 0.0 { target.0 } else { target.1 };
        let direction = if along == 0.0 { 0.0 } else { along.signum() };
        self.ambience
            .set_parameter(audio, "wind_direction", direction)?;
        self.ambience
            .set_parameter(audio, "strong_wind", switch(strong))
    }

    /// Moves the music on by one step: a resort clutter switch, or a lock block
    /// whose `stepMusicProgress` is set.
    pub fn step_progress(&mut self, audio: &mut Audio, session: &mut Session) -> Result<()> {
        let music = &mut session.audio.music;
        // The game keeps progress as a whole number.
        let next = music.parameter(PROGRESS).trunc() + 1.0;
        music.set_parameter(PROGRESS, next);
        self.apply(audio, session)
    }

    /// Moves the Summit's music on after a launch, once the player is in the
    /// next room. `section` is the launch's `index`, from 0; the introduction's
    /// launch has none and changes nothing.
    pub fn reach_summit_section(
        &mut self,
        audio: &mut Audio,
        session: &mut Session,
        section: u8,
    ) -> Result<()> {
        if self.area.mode != AreaMode::Normal {
            return Ok(());
        }
        let music = &mut session.audio.music;
        if section < 5 {
            music.set_parameter(PROGRESS, f32::from(section) + 1.0);
        } else {
            music.set_event(Some(FINAL_ASCENT_MUSIC));
        }
        self.apply(audio, session)
    }

    /// Applies the sound changes of a `lightningBlock` that breaks, and stops
    /// the hum of the lightning it turns off.
    pub fn break_lightning_box(
        &mut self,
        audio: &mut Audio,
        session: &mut Session,
        lightning_box: &Entity,
    ) -> Result<()> {
        let attributes = &lightning_box.attributes;
        let handle = attributes.text("music").filter(|name| !name.is_empty());
        let progress = attributes
            .int("music_progress")
            .filter(|progress| *progress >= 0)
            .map(|progress| progress as f32);
        if attributes.bool("music_session").unwrap_or(false) {
            let music = &mut session.audio.music;
            if let Some(handle) = &handle {
                music.set_event(event_for_handle(handle));
            }
            if let Some(progress) = progress {
                music.set_parameter(PROGRESS, progress);
            }
            self.apply(audio, session)?;
        } else {
            // Dying brings the old music back, since the session keeps it.
            if let Some(handle) = &handle {
                // Sent with the event, because it has to be there at the start.
                let parameters = progress.map(|progress| (PROGRESS, progress));
                let event = event_for_handle(handle).unwrap_or("");
                silent_if_unknown(audio.set_music(event, parameters.as_slice()))?;
            } else if let Some(progress) = progress {
                set_music_parameter(audio, PROGRESS, progress)?;
            }
        }
        self.stop_electricity(audio);
        Ok(())
    }

    fn enter_electricity(
        &mut self,
        audio: &mut Audio,
        session: &Session,
        room: &Room,
    ) -> Result<()> {
        let is_disabled = session.flag("disable_lightning");
        let has_lightning = room.entities.iter().any(|entity| {
            entity.name == "lightning"
                && (!is_disabled || entity.attributes.bool("perLevel").unwrap_or(false))
        });
        if !has_lightning {
            self.stop_electricity(audio);
        } else if self.electricity.is_none() {
            self.electricity = Some(audio.play_loop(ELECTRICITY, None, &[])?);
        }
        Ok(())
    }

    fn leave_room(&mut self, audio: &mut Audio) -> Result<()> {
        self.local.stop(audio);
        self.idle.stop(audio);
        self.dialogue = None;
        self.mix.dialogue(audio, None)
    }

    pub(crate) fn update_mix(
        &mut self,
        audio: &mut Audio,
        speed: i32,
        speaking: bool,
        remark: Option<&crate::dialog::MiniTextbox>,
    ) -> Result<()> {
        self.local.position(audio, audio.camera());
        if !speaking {
            self.dialogue = None;
        }
        let words = self
            .dialogue
            .or_else(|| remark.and_then(crate::dialog::Dialogue::from_remark));
        self.mix.dialogue(audio, words)?;
        self.mix.speed(audio, speed)
    }

    fn stop_electricity(&mut self, audio: &Audio) {
        if let Some(sound) = self.electricity.take() {
            audio.stop(sound, Stop::Fade);
        }
    }

    /// Ends the level's sounds. The music goes on, because what comes next
    /// decides about it: the map, the results screen or the level again.
    pub fn end(mut self, audio: &mut Audio) -> Result<()> {
        self.leave_room(audio)?;
        self.mix.speed(audio, 10)?;
        self.stop_electricity(audio);
        audio.stop_bus("bus:/gameplay_sfx", Stop::Fade)?;
        audio.set_underwater(false)?;
        self.set_ambience(audio, None)?;
        set_alt_music(audio, None)
    }
}

/// The ambience that is playing. [`Audio`] does not tell, and changing one
/// parameter of it takes the event's path.
#[derive(Default)]
struct Ambience {
    path: String,
}

impl Ambience {
    fn set(&mut self, audio: &mut Audio, path: &str, parameters: &[(&str, f32)]) -> Result<()> {
        let result = audio.set_ambience(path, parameters);
        // A failed change leaves no ambience.
        let playing = if result.is_ok() { path } else { "" };
        if self.path != playing {
            self.path = playing.to_owned();
        }
        silent_if_unknown(result)
    }

    /// Does nothing when there is no ambience.
    fn set_parameter(&self, audio: &mut Audio, name: &str, value: f32) -> Result<()> {
        audio.set_ambience(&self.path, &[(name, value)])
    }

    /// `is_start` also sends [`START_NOTE`].
    fn apply(&mut self, audio: &mut Audio, state: &AudioState, is_start: bool) -> Result<()> {
        let mut for_music = parameters(&state.music);
        for_music.retain(|&(name, _)| is_start || name != START_NOTE);
        silent_if_unknown(audio.set_music(state.music.event().unwrap_or(""), &for_music))?;
        let ambience = state.ambience.event().unwrap_or("");
        self.set(audio, ambience, &parameters(&state.ambience))
    }
}

/// An area of a room that changes the sound.
struct Trigger {
    /// World pixels.
    area: Body,
    is_inside: bool,
    kind: TriggerKind,
}

enum TriggerKind {
    Music {
        event: Option<&'static str>,
        /// 0 leaves it alone.
        progress: i32,
        resets: bool,
        /// What played when the player came in.
        previous: String,
    },
    AltMusic {
        event: Option<&'static str>,
        resets: bool,
    },
    /// Sets a parameter of the playing music only. The session never learns.
    MusicFade {
        parameter: String,
        direction: Direction,
        from: f32,
        to: f32,
    },
    AmbienceParameter {
        parameter: String,
        direction: Direction,
        from: f32,
        to: f32,
    },
}

#[derive(Clone, Copy)]
enum Direction {
    /// The far value everywhere.
    None,
    LeftToRight,
    RightToLeft,
    TopToBottom,
    BottomToTop,
    /// Highest in the middle.
    HorizontalCenter,
    VerticalCenter,
}

impl Trigger {
    /// `None` for triggers that have nothing to do with sound.
    fn new(entity: &Entity, room: &Room) -> Option<Trigger> {
        let attributes = &entity.attributes;
        let event = || event_for_handle(&attributes.text("track").unwrap_or_default());
        let resets = attributes.bool("resetOnLeave").unwrap_or(true);
        let float = |key, default| attributes.float(key).unwrap_or(default);
        let text = |key| attributes.text(key).unwrap_or_default().into_owned();
        let kind = match entity.name.as_str() {
            "musicTrigger" => TriggerKind::Music {
                event: event(),
                progress: attributes.int("progress").unwrap_or(0),
                resets,
                previous: String::new(),
            },
            "altMusicTrigger" => TriggerKind::AltMusic {
                event: event(),
                resets,
            },
            "musicFadeTrigger" => TriggerKind::MusicFade {
                parameter: match text("parameter") {
                    name if name.is_empty() => "fade".to_owned(),
                    name => name,
                },
                direction: match attributes.text("direction").as_deref() {
                    None | Some("leftToRight") => Direction::LeftToRight,
                    Some(_) => Direction::TopToBottom,
                },
                from: float("fadeA", 0.0),
                to: float("fadeB", 1.0),
            },
            "ambienceParamTrigger" => TriggerKind::AmbienceParameter {
                parameter: text("parameter"),
                direction: Direction::read(attributes),
                from: float("from", 0.0),
                to: float("to", 0.0),
            },
            _ => return None,
        };
        Some(Trigger {
            area: world_area(entity, room),
            is_inside: false,
            kind,
        })
    }

    fn enter(
        &mut self,
        audio: &mut Audio,
        session: &mut Session,
        ambience: &mut Ambience,
    ) -> Result<()> {
        match &mut self.kind {
            TriggerKind::Music {
                event,
                progress,
                resets,
                previous,
            } => {
                if *resets {
                    *previous = audio.music().to_owned();
                }
                session.audio.music.set_event(*event);
                if *progress != 0 {
                    session
                        .audio
                        .music
                        .set_parameter(PROGRESS, *progress as f32);
                }
                ambience.apply(audio, &session.audio, false)
            }
            TriggerKind::AltMusic { event, .. } => set_alt_music(audio, *event),
            TriggerKind::MusicFade { .. } | TriggerKind::AmbienceParameter { .. } => Ok(()),
        }
    }

    fn stay(
        &self,
        audio: &mut Audio,
        session: &mut Session,
        ambience: &mut Ambience,
        player: Body,
    ) -> Result<()> {
        match &self.kind {
            TriggerKind::MusicFade {
                parameter,
                direction,
                from,
                to,
            } => {
                let value = direction.position(self.area, player) * (to - from) + from;
                set_music_parameter(audio, parameter, value)
            }
            TriggerKind::AmbienceParameter {
                parameter,
                direction,
                from,
                to,
            } => {
                let value = direction.position(self.area, player) * (to - from) + from;
                session.audio.ambience.set_parameter(parameter, value);
                ambience.apply(audio, &session.audio, false)
            }
            TriggerKind::Music { .. } | TriggerKind::AltMusic { .. } => Ok(()),
        }
    }

    fn leave(
        &self,
        audio: &mut Audio,
        session: &mut Session,
        ambience: &mut Ambience,
    ) -> Result<()> {
        match &self.kind {
            TriggerKind::Music {
                resets: true,
                previous,
                ..
            } => {
                session.audio.music.set_event(Some(previous));
                ambience.apply(audio, &session.audio, false)
            }
            TriggerKind::AltMusic { resets: true, .. } => set_alt_music(audio, None),
            _ => Ok(()),
        }
    }
}

impl Direction {
    fn read(attributes: &Attributes) -> Direction {
        let name = attributes.text("direction").unwrap_or_default();
        match name.to_ascii_lowercase().as_str() {
            "lefttoright" => Direction::LeftToRight,
            "righttoleft" => Direction::RightToLeft,
            "toptobottom" => Direction::TopToBottom,
            "bottomtotop" => Direction::BottomToTop,
            "horizontalcenter" => Direction::HorizontalCenter,
            "verticalcenter" => Direction::VerticalCenter,
            _ => Direction::None,
        }
    }

    /// How far the player's centre is through `area`, from 0 to 1.
    fn position(self, area: Body, player: Body) -> f32 {
        let (x, y) = center(player);
        let (middle_x, middle_y) = center(area);
        let (left, right) = (area.x, area.x + area.width);
        let (top, bottom) = (area.y, area.y + area.height);
        match self {
            Direction::None => 1.0,
            Direction::LeftToRight => ramp(x, left, right),
            Direction::RightToLeft => ramp(x, right, left),
            Direction::TopToBottom => ramp(y, top, bottom),
            Direction::BottomToTop => ramp(y, bottom, top),
            Direction::HorizontalCenter => ramp(x, left, middle_x).min(ramp(x, right, middle_x)),
            Direction::VerticalCenter => ramp(y, top, middle_y).min(ramp(y, bottom, middle_y)),
        }
    }
}

fn parameters(track: &AudioTrack) -> Vec<(&str, f32)> {
    track
        .parameters()
        .iter()
        .map(|parameter| (parameter.key.as_str(), parameter.value))
        .collect()
}

fn set_layer(music: &mut AudioTrack, layer: usize, on: bool) {
    music.set_parameter(&format!("layer{layer}"), switch(on));
}

/// Changes the playing music without telling the session.
fn set_music_parameter(audio: &mut Audio, name: &str, value: f32) -> Result<()> {
    // Asking for the event that is playing changes only its parameters.
    let playing = audio.music().to_owned();
    audio.set_music(&playing, &[(name, value)])
}

fn set_alt_music(audio: &mut Audio, event: Option<&str>) -> Result<()> {
    silent_if_unknown(audio.set_alt_music(event.unwrap_or("")))
}

fn silent_if_unknown(result: Result<()>) -> Result<()> {
    match result {
        Err(AudioError::UnknownEvent(_)) => Ok(()),
        result => result,
    }
}

/// FMOD parameters are all floats.
fn switch(on: bool) -> f32 {
    f32::from(u8::from(on))
}

/// Where `value` is on the way from `start` to `end`, from 0 to 1. `end` may be
/// the smaller one.
fn ramp(value: f32, start: f32, end: f32) -> f32 {
    ((value - start) / (end - start)).clamp(0.0, 1.0)
}

fn center(body: Body) -> (f32, f32) {
    (body.x + body.width / 2.0, body.y + body.height / 2.0)
}

/// Touching edges do not count.
fn overlaps(a: Body, b: Body) -> bool {
    a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height
}

fn world_area(entity: &Entity, room: &Room) -> Body {
    Body {
        x: entity.position.x + room.bounds.x as f32,
        y: entity.position.y + room.bounds.y as f32,
        width: entity.width as f32,
        height: entity.height as f32,
    }
}

/// Room sound sources are placed again after the listener moves, including
/// during transitions when the room itself does not update.
#[derive(Default)]
pub(crate) struct RoomSounds {
    sources: Vec<(Sound, Source)>,
    lamps: Vec<Lamp>,
    seeds: Vec<SeedClock>,
}

#[derive(Clone, Copy)]
enum Source {
    Fixed(f32, f32),
    Big(Body),
    Small(Body),
}

impl Source {
    fn at(self, camera: (f32, f32)) -> (f32, f32) {
        let eye = (camera.0 + 160.0, camera.1 + 90.0);
        // Calc.Clamp takes height itself as its upper bound, even in rooms
        // with a nonzero origin. The small fall uses a relative Y offset.
        let y = |area: Body| crate::runtime::calc::clamp(eye.1, area.y, area.height);
        match self {
            Self::Fixed(x, y) => (x, y),
            Self::Big(area) => (area.x + (center(area).0 - eye.0) * 0.2, y(area)),
            Self::Small(area) => (area.x, area.y + y(area)),
        }
    }
}

fn waterfall(
    mut area: Body,
    bottom: i32,
    water: &[Body],
    solids: &crate::solids::World,
) -> (Body, bool) {
    area.width = 8.0;
    area.height = 8.0;
    while area.y + area.height < bottom as f32 {
        let y = area.y + area.height;
        let probe = |height| crate::solids::Rect::new(area.x as i32, y as i32, 8, height);
        if water.iter().any(|&pool| {
            overlaps(
                pool,
                Body {
                    y,
                    height: 8.0,
                    ..area
                },
            )
        }) {
            return (area, solids.solid_at(probe(16)).is_none());
        }
        if solids.solid_at(probe(8)).is_some() {
            break;
        }
        area.height += 8.0;
    }
    (area, false)
}

impl RoomSounds {
    fn start(
        &mut self,
        audio: &mut Audio,
        room: &Room,
        water: &[Body],
        solids: &crate::solids::World,
        total: usize,
    ) -> Result<()> {
        let mut add = |path: &str, source: Source| -> Result<()> {
            let sound = audio.play_loop(path, Some(source.at(audio.camera())), &[])?;
            self.sources.push((sound, source));
            Ok(())
        };
        for entity in &room.entities {
            let area = world_area(entity, room);
            match entity.name.as_str() {
                "bigWaterfall"
                    if entity
                        .attributes
                        .text("layer")
                        .is_some_and(|layer| layer.eq_ignore_ascii_case("FG")) =>
                {
                    add("event:/env/local/waterfall_big_main", Source::Big(area))?;
                }
                "waterfall" => {
                    let (fall, deep) =
                        waterfall(area, room.bounds.y + room.bounds.height, water, solids);
                    add("event:/env/local/waterfall_small_main", Source::Small(fall))?;
                    let splash = if deep {
                        "event:/env/local/waterfall_small_in_deep"
                    } else {
                        "event:/env/local/waterfall_small_in_shallow"
                    };
                    add(splash, Source::Fixed(area.x, area.y + fall.height))?;
                }
                "kevins_pc" => add(
                    "event:/new_content/env/local/kevinpc",
                    Source::Fixed(area.x, area.y - 16.0),
                )?,
                "hanginglamp" | "resortLantern" => self
                    .lamps
                    .push(Lamp::new(area, entity.name == "hanginglamp")),
                _ => {}
            }
        }
        for decal in room.foreground_decals.iter().chain(&room.background_decals) {
            let key = decal.texture.trim_end_matches(|c: char| c.is_ascii_digit());
            if key.eq_ignore_ascii_case("decals/7-summit/summitflag") {
                add(
                    "event:/env/local/07_summit/flag_flap",
                    Source::Fixed(
                        room.bounds.x as f32 + decal.position.x,
                        room.bounds.y as f32 + decal.position.y,
                    ),
                )?;
            }
        }
        self.seeds
            .extend((0..total).map(|index| SeedClock::new(index, total)));
        Ok(())
    }

    fn position(&self, audio: &Audio, camera: (f32, f32)) {
        for &(sound, source) in &self.sources {
            audio.set_position(sound, source.at(camera));
        }
    }

    pub(crate) fn update(
        &mut self,
        audio: &mut Audio,
        player: Option<&crate::player::Player>,
        entities: &crate::entities::Entities,
        delta: f32,
    ) -> Result<()> {
        for lamp in &mut self.lamps {
            if let Some((event, at)) = lamp.tick(player, delta) {
                audio.play(event, Some(at), &[])?;
            }
        }
        if !self.seeds.is_empty() {
            let seeds = entities
                .strawberries()
                .flat_map(|berry| berry.seeds.iter().enumerate());
            for ((index, seed), clock) in seeds.zip(&mut self.seeds) {
                if clock.tick(delta) && seed.is_visible() {
                    audio.play(
                        "event:/game/general/seed_pulse",
                        Some((seed.position.x, seed.position.y)),
                        &[("count", index as f32)],
                    )?;
                }
            }
        }
        Ok(())
    }

    fn stop(&mut self, audio: &Audio) {
        for (sound, _) in self.sources.drain(..) {
            audio.stop(sound, Stop::Cut);
        }
        self.lamps.clear();
        self.seeds.clear();
    }
}

impl Music {
    pub(crate) fn start_sources(
        &mut self,
        audio: &mut Audio,
        room: &Room,
        solids: &crate::solids::World,
        entities: &crate::entities::Entities,
    ) -> Result<()> {
        let total = entities.strawberries().map(|berry| berry.seeds.len()).sum();
        self.local.start(audio, room, &self.water, solids, total)
    }
}

/// Sprite.PlayOffset followed by the idle loop's frame 19 callback. All three
/// seed sprites use the same twenty frames at a tenth of a second each.
struct SeedClock {
    frame: usize,
    elapsed: f32,
}

impl SeedClock {
    fn new(index: usize, total: usize) -> Self {
        let offset = 1.0 - index as f32 / (total as f32 + 1.0);
        let mut elapsed = 2.0 * (0.25 + 0.75 * offset);
        let mut frame = 0;
        while elapsed >= 0.1 {
            elapsed -= 0.1;
            frame += 1;
        }
        Self {
            frame: frame % 20,
            elapsed,
        }
    }

    fn tick(&mut self, delta: f32) -> bool {
        self.elapsed += delta;
        if self.elapsed < 0.1 {
            return false;
        }
        self.elapsed -= 0.1;
        self.frame = (self.frame + 1) % 20;
        self.frame == 19
    }
}

/// The scenery has no swing state. Keep just the audio clock and angle, without
/// the resort lantern's random choice of visual wiggle direction.
struct Lamp {
    area: Body,
    hanging: bool,
    delay: f32,
    angle: f32,
    speed: f32,
}

impl Lamp {
    fn new(mut area: Body, hanging: bool) -> Self {
        area.x -= 4.0;
        area.width = 8.0;
        if hanging {
            area.height = area.height.max(16.0);
        } else {
            area.y -= 4.0;
            area.height = 8.0;
        }
        Self {
            area,
            hanging,
            delay: 0.0,
            angle: 0.0,
            speed: 0.0,
        }
    }

    fn tick(
        &mut self,
        player: Option<&crate::player::Player>,
        delta: f32,
    ) -> Option<(&'static str, (f32, f32))> {
        self.delay -= delta;
        let player = player.filter(|p| {
            let hit = if self.hanging {
                p.hitbox()
            } else {
                p.hurtbox()
            };
            overlaps(
                self.area,
                Body {
                    x: hit.x as f32,
                    y: hit.y as f32,
                    width: hit.width as f32,
                    height: hit.height as f32,
                },
            )
        });
        if !self.hanging {
            let player = player?;
            if self.delay > 0.0 {
                self.delay = 0.5;
            } else if player.speed != crate::player::Vec2::ZERO {
                self.delay = 0.5;
                return Some(("event:/game/03_resort/lantern_bump", center(self.area)));
            }
            return None;
        }
        let mut hit = false;
        if let Some(player) = player {
            self.speed = -player.speed.x
                * 0.005
                * ((player.position().1 as f32 - self.area.y) / self.area.height);
            if self.speed.abs() < 0.1 {
                self.speed = 0.0;
            } else {
                hit = true;
            }
        }
        let sign = |x: f32| if x == 0.0 { 0.0 } else { x.signum() };
        let was = sign(self.angle);
        let mut strength = if was == sign(self.speed) { 8.0 } else { 6.0 };
        if self.angle.abs() < 0.5 {
            strength *= 0.5;
        }
        if self.angle.abs() < 0.25 {
            strength *= 0.5;
        }
        self.speed -= was * strength * delta;
        self.angle = (self.angle + self.speed * delta).clamp(-0.4, 0.4);
        if self.angle.abs() < 0.02 && self.speed.abs() < 0.2 {
            self.angle = 0.0;
            self.speed = 0.0;
        } else if sign(self.angle) != was && self.speed.abs() > 0.5 {
            hit = true;
        }
        if !hit || self.delay > 0.0 {
            return None;
        }
        self.delay = 0.25;
        let length = self.area.height - 4.0;
        let at = (
            self.area.x + 4.0 - length * self.angle.sin(),
            self.area.y + length * self.angle.cos(),
        );
        Some(("event:/game/02_old_site/lantern_hit", at))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::Output;
    use crate::maps;
    use crate::save::{AreaStats, CHAPTERS, MapFacts};
    use std::path::Path;

    #[test]
    fn speed_is_neutral_during_wipes_cutscenes_and_level_freezes() {
        assert_eq!(level_speed(7, true, false, false, false), 7);
        assert_eq!(level_speed(16, true, false, false, false), 16);
        assert_eq!(level_speed(7, false, false, false, false), 10);
        assert_eq!(level_speed(7, true, true, false, false), 10);
        assert_eq!(level_speed(7, true, false, true, false), 10);
        assert_eq!(level_speed(7, true, false, false, true), 10);
    }

    #[test]
    fn splash_depth_uses_sixteen_pixels_and_lamps_observe_contact_delays() {
        use crate::player::{DELTA, Inventory, Player, vec2};
        use crate::solids::{Rect, World};
        let area = Body {
            x: 0.0,
            y: 0.0,
            width: 8.0,
            height: 16.0,
        };
        let pool = Body { y: 24.0, ..area };
        let mut world = World::default();
        let (fall, deep) = waterfall(area, 64, &[pool], &world);
        assert!(deep);
        assert_eq!(fall.height, 24.0);
        world.add_solid(Rect::new(0, 32, 8, 8));
        assert!(!waterfall(area, 64, &[pool], &world).1);
        assert_eq!(waterfall(area, 64, &[], &world).0.height, 32.0);
        let mut lamp = Lamp::new(area, false);
        let mut player = Player::new((0, 4), Inventory::default());
        player.speed = vec2(90.0, 0.0);
        assert!(
            lamp.tick(Some(&player), DELTA)
                .unwrap()
                .0
                .ends_with("lantern_bump")
        );
        for _ in 0..60 {
            assert!(lamp.tick(Some(&player), DELTA).is_none());
        }
        assert!(lamp.tick(None, 0.51).is_none());
        assert!(lamp.tick(Some(&player), DELTA).is_some());
        let mut hanging = Lamp::new(area, true);
        player.set_position((0, 12));
        assert!(
            hanging
                .tick(Some(&player), DELTA)
                .unwrap()
                .0
                .ends_with("lantern_hit")
        );
        assert!(hanging.tick(Some(&player), DELTA).is_none());
        let mut pulse = SeedClock::new(0, 3);
        assert_eq!((0..240).filter(|_| pulse.tick(DELTA)).count(), 2);
    }

    #[test]
    #[ignore = "requires CELESTE_GAME libraries, banks and maps"]
    fn room_sources_stop_on_reentry_and_level_exit() {
        use crate::solids::{Rect, RoomTiles, TileMap, World};
        let game = std::env::var_os("CELESTE_GAME").unwrap();
        let game = Path::new(&game);
        let mut audio = Audio::open(game, Output::Silent).unwrap();
        for (area_id, name, expected) in [(6, "00", 6), (7, "g-03", 1), (10, "g-06", 1)] {
            let area = AreaKey::new(area_id, AreaMode::Normal);
            let path = CHAPTERS[area_id].mode(area.mode).unwrap().path;
            let map = maps::load(&game.join(format!("Content/Maps/{path}.bin"))).unwrap();
            let room = map.room(name).unwrap();
            let bounds = room.bounds;
            let tiles = RoomTiles {
                bounds: Rect::new(bounds.x, bounds.y, bounds.width, bounds.height),
                columns: room.solids.width,
                cells: &room.solids.cells,
            };
            let world = World::new(TileMap::new(&[tiles], &[]));
            let facts = MapFacts {
                start_level: name,
                strawberries: 0,
            };
            let mut session = Session::new(area, None, facts, AreaStats::new(area_id)).unwrap();
            let mut music = Music::new(&map, area);
            let mut previous = Vec::new();
            for entry in [Entry::Start, Entry::Respawn] {
                music.enter(&mut audio, &mut session, room, entry).unwrap();
                assert!(music.local.sources.is_empty());
                music
                    .local
                    .start(&mut audio, room, &music.water, &world, 0)
                    .unwrap();
                assert_eq!(music.local.sources.len(), expected, "{path} {name}");
                audio.update().unwrap();
                for handle in previous.drain(..) {
                    assert_eq!(audio.playback(handle), crate::audio::Playback::Stopped);
                }
                previous.extend(music.local.sources.iter().map(|source| source.0));
            }
            music.end(&mut audio).unwrap();
            audio.update().unwrap();
            for handle in previous {
                assert_eq!(audio.playback(handle), crate::audio::Playback::Stopped);
            }
        }
    }

    /// Opens no audio device. Run with `CELESTE_GAME=<game folder>` and
    /// `--ignored`.
    #[test]
    #[ignore = "needs the FMOD libraries, banks and maps of a Celeste install"]
    fn follows_the_core_through_modes_rooms_and_death() {
        let game = std::env::var_os("CELESTE_GAME").expect("CELESTE_GAME is not set");
        let game = Path::new(&game);
        let path = CHAPTERS[CORE.id].mode(CORE.mode).unwrap().path;
        let map = maps::load(&game.join(format!("Content/Maps/{path}.bin"))).unwrap();
        let facts = MapFacts {
            start_level: "00",
            strawberries: 0,
        };
        let mut session = Session::new(CORE, None, facts, AreaStats::new(CORE.id)).unwrap();
        let mut audio = Audio::open(game, Output::Silent).unwrap();
        let mut music = Music::new(&map, CORE);
        let room = |name| map.room(name).unwrap();
        let layers = |session: &Session| {
            let track = &session.audio.music;
            (track.parameter("layer1"), track.parameter("layer2"))
        };

        music
            .enter(&mut audio, &mut session, room("00"), Entry::Start)
            .unwrap();
        assert_eq!(audio.music(), CORE_MUSIC);
        assert_eq!(music.ambience.path, "event:/env/amb/09_main");
        // The chapter starts hot, and its rooms' own layers are ignored.
        assert_eq!(layers(&session), (1.0, 0.0));

        music
            .set_core_mode(&mut audio, &mut session, CoreMode::Cold)
            .unwrap();
        assert_eq!(layers(&session), (0.0, 1.0));

        // The caller did not store the switch in the session, so the next room
        // undoes it. Progress stays until another room sets it.
        music
            .enter(&mut audio, &mut session, room("a-00"), Entry::Transition)
            .unwrap();
        music
            .enter(&mut audio, &mut session, room("a-01"), Entry::Transition)
            .unwrap();
        music
            .enter(&mut audio, &mut session, room("a-01"), Entry::Respawn)
            .unwrap();
        assert_eq!(layers(&session), (1.0, 0.0));
        assert_eq!(session.audio.music.parameter(PROGRESS), 1.0);
        assert_eq!(session.audio.ambience.parameter(PROGRESS), 2.0);

        music.end(&mut audio).unwrap();
        assert_eq!(audio.music(), CORE_MUSIC);
    }
}
