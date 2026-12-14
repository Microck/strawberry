use std::{
    env,
    fs::File,
    io::{self, Read, Write},
    path::Path,
    process::ExitCode,
};

fn read_limit(path: &Path, max: usize, subject: &str) -> Result<Vec<u8>, String> {
    let mut data = Vec::new();
    File::open(path)
        .and_then(|file| file.take(max as u64 + 1).read_to_end(&mut data))
        .map_err(|e| format!("reading {subject}: {e}"))?;
    if data.len() > max {
        return Err(format!("{subject} exceeds size limit"));
    }
    Ok(data)
}

const ROOM_USAGE: &str = "usage: strawberry-parity replay-room <map.bin> <room> <x> <y> <carry-x> <carry-y> <inputs.txt>";

#[derive(Clone, Copy)]
enum ReplayKind {
    Room,
    Buffered,
    Route,
    Climb,
    Story,
    Collapse,
    Lifecycle,
}

impl ReplayKind {
    fn command(self) -> &'static str {
        match self {
            Self::Room => "replay-room",
            Self::Buffered => "replay-buffered",
            Self::Route => "replay-route",
            Self::Climb => "replay-climb",
            Self::Story => "replay-story",
            Self::Collapse => "replay-collapse",
            Self::Lifecycle => "replay-lifecycle",
        }
    }
}

fn replay_room(
    args: impl Iterator<Item = std::ffi::OsString>,
    kind: ReplayKind,
) -> Result<ExitCode, String> {
    use strawberry_parity::{
        bridge::BridgeEvent,
        locomotion::NormalLocomotion,
        movement::PixelAxis,
        room_run::{GripInput, LifecycleEvent, RoomInput, RoomRun, SideExit, REFERENCE_DT},
        vertical::NormalVertical,
    };
    let follow = !matches!(kind, ReplayKind::Room | ReplayKind::Buffered);
    let story = matches!(
        kind,
        ReplayKind::Story | ReplayKind::Collapse | ReplayKind::Lifecycle
    );
    let with_grip = story || matches!(kind, ReplayKind::Climb);
    let lifecycle = matches!(kind, ReplayKind::Lifecycle);
    let collapse = lifecycle || matches!(kind, ReplayKind::Collapse);
    let args: Vec<_> = args.take(9).collect();
    if args.len() != 7 + usize::from(collapse) {
        let mut usage = ROOM_USAGE.replace("replay-room", kind.command());
        if collapse {
            usage.push_str(" <bridge-durations.txt>");
        }
        return Err(usage);
    }
    let field = |i: usize| {
        args[i]
            .to_str()
            .ok_or_else(|| format!("invalid argument {}", i + 1))
    };
    let number = |i| {
        field(i)?
            .parse::<i32>()
            .map_err(|_| format!("invalid coordinate {}", i + 1))
    };
    let fraction = |i| {
        field(i)?
            .parse::<f32>()
            .map_err(|_| format!("invalid carry {}", i + 1))
    };
    let horizontal =
        PixelAxis::from_snapshot(number(2)?, fraction(4)?).ok_or("invalid horizontal carry")?;
    let vertical =
        PixelAxis::from_snapshot(number(3)?, fraction(5)?).ok_or("invalid vertical carry")?;
    let bytes = read_limit(
        Path::new(&args[0]),
        strawberry_parity::map::MAX_MAP_BYTES,
        "map",
    )?;
    let map = strawberry_parity::map::decode(&bytes).map_err(|e| e.to_string())?;
    let mut room = RoomRun::load(
        &map,
        field(1)?,
        NormalLocomotion {
            horizontal,
            horizontal_speed: 0.0,
            vertical: NormalVertical::new(vertical, 0.0),
        },
    )
    .map_err(|e| e.to_string())?;
    if matches!(kind, ReplayKind::Buffered) {
        room.enable_buffered_jump();
    }
    if lifecycle {
        room.enable_fall_lifecycle(&map);
    }
    let mut durations = Vec::new();
    if collapse {
        room.enable_bridge_collapse().map_err(|e| e.to_string())?;
        let bytes = read_limit(Path::new(&args[7]), 32_768, "bridge durations")?;
        for token in std::str::from_utf8(&bytes)
            .map_err(|_| "invalid bridge duration encoding")?
            .split_ascii_whitespace()
        {
            durations.push(
                token
                    .parse::<f32>()
                    .ok()
                    .filter(|v| (0.1..=0.5).contains(v))
                    .ok_or("invalid bridge shake duration")?,
            );
        }
    }
    let mut durations = durations.into_iter();
    let bytes = read_limit(Path::new(&args[6]), 36_002, "inputs")?;
    let script = bytes
        .strip_suffix(b"\r\n")
        .or_else(|| bytes.strip_suffix(b"\n"))
        .unwrap_or(&bytes);
    if script.is_empty() || script.len() > 36_000 {
        return Err("expected 1 to 36000 input ticks".into());
    }
    let inputs: Vec<_> = script
        .iter()
        .copied()
        .enumerate()
        .map(|(i, b)| {
            let cue = match (story, b) {
                (true, b'm') => Some(0),
                (true, b'r') => Some(1),
                (true, b'e') => Some(2),
                _ => None,
            };
            let control = if cue.is_some() { b'0' } else { b };
            let step = if with_grip {
                GripInput::replay(control)
            } else {
                RoomInput::from_code(control).map(|input| (input, GripInput::default()))
            };
            step.map(|(input, grip)| (input, grip, cue))
                .ok_or_else(|| format!("invalid input at tick {}", i + 1))
        })
        .collect::<Result<_, _>>()?;
    let mut out = io::BufWriter::new(io::stdout().lock());
    let write_error = |e: io::Error| format!("writing replay: {e}");
    let mut columns = "tick\tx\ty\tvx-bits\tvy-bits\tcarry-x-bits\tcarry-y-bits\tblocked-x\tblocked-y\tgrounded\texit".to_string();
    if follow {
        columns.insert_str(0, "room\t");
    }
    if with_grip {
        columns.push_str("\tattached\tstamina-bits");
    }
    if story {
        columns.push_str("\tscripted");
    }
    if collapse {
        columns.push_str("\tbridge-events");
    }
    if lifecycle {
        columns.push_str("\tlifecycle");
    }
    writeln!(out, "{columns}").map_err(write_error)?;
    for (i, (input, grip, cue)) in inputs.into_iter().enumerate() {
        if let Some(cue) = cue {
            let accepted = if cue == 2 {
                room.story_finish()
            } else {
                room.story_walk_cue(cue)
            };
            if !accepted {
                return Err(format!("invalid scene cue at tick {}", i + 1));
            }
        }
        let (row, phase) = if lifecycle {
            room.step_with_lifecycle(&map, input, grip)
                .map_err(|e| format!("lifecycle at tick {}: {e}", i + 1))?
        } else {
            let row = if story {
                room.step_with_story(input, grip)
            } else {
                room.step_with_grip(input, grip)
            }
            .ok_or_else(|| format!("invalid motion at tick {}", i + 1))?;
            (row, LifecycleEvent::Active)
        };
        let mut bridge_error = false;
        let bridge_events = if collapse {
            let player_present = !matches!(
                phase,
                LifecycleEvent::Died | LifecycleEvent::Absent | LifecycleEvent::Spawned
            );
            room.advance_bridge_world(player_present, REFERENCE_DT, |min, max| {
                if let Some(duration) = durations.next().filter(|v| (min..=max).contains(v)) {
                    duration
                } else {
                    bridge_error = true;
                    min
                }
            })
        } else {
            Vec::new()
        };
        if bridge_error {
            return Err(format!(
                "missing or out-of-range bridge duration at tick {}",
                i + 1
            ));
        }
        let a = room.actor;
        let exit = match (row.side_exit, row.left_bounds) {
            (Some(SideExit::Left), _) => "left",
            (Some(SideExit::Right), _) => "right",
            (Some(SideExit::Up), _) => "up",
            (Some(SideExit::Down), _) => "down",
            (None, true) => "bounds",
            (None, false) => "-",
        };
        if follow {
            write!(out, "{}\t", room.name.escape_default()).map_err(write_error)?;
        }
        write!(
            out,
            "{}\t{}\t{}\t{:08x}\t{:08x}\t{:08x}\t{:08x}\t{}\t{}\t{}\t{}",
            i + 1,
            a.horizontal.position(),
            a.vertical.axis.position(),
            a.horizontal_speed.to_bits(),
            a.vertical.speed.to_bits(),
            a.horizontal.remainder().to_bits(),
            a.vertical.axis.remainder().to_bits(),
            u8::from(row.motion.blocked_x),
            u8::from(row.motion.blocked_y),
            u8::from(row.motion.before_move_grounded),
            exit
        )
        .map_err(write_error)?;
        if with_grip {
            write!(
                out,
                "\t{}\t{:08x}",
                u8::from(room.attached()),
                room.stamina().to_bits()
            )
            .map_err(write_error)?;
        }
        if story {
            write!(out, "\t{}", u8::from(room.story_locked())).map_err(write_error)?;
        }
        if collapse {
            write!(out, "\t").map_err(write_error)?;
            if bridge_events.is_empty() {
                write!(out, "-").map_err(write_error)?;
            }
            for (event_index, (bridge, event)) in bridge_events.into_iter().enumerate() {
                let (kind, plank) = match event {
                    BridgeEvent::Queued(plank) => ("q", plank),
                    BridgeEvent::Released(plank) => ("r", plank),
                };
                let sep = if event_index == 0 { "" } else { "," };
                write!(out, "{sep}{kind}{bridge}:{plank}").map_err(write_error)?;
            }
        }
        if lifecycle {
            let label = match phase {
                LifecycleEvent::Active => "-",
                LifecycleEvent::Died => "died",
                LifecycleEvent::Absent => "absent",
                LifecycleEvent::Spawned => "spawned",
                LifecycleEvent::Recovering => "recovering",
                LifecycleEvent::ControlsReady => "ready",
            };
            write!(out, "\t{label}").map_err(write_error)?;
        }
        writeln!(out).map_err(write_error)?;
        if let Some(side) = row.side_exit.filter(|_| follow) {
            room = room
                .enter_side_room(&map, side)
                .map_err(|e| e.to_string())?;
        } else if exit != "-" {
            break;
        }
    }
    if durations.next().is_some() {
        return Err("unused bridge durations".into());
    }
    out.flush().map_err(write_error)?;
    Ok(ExitCode::SUCCESS)
}

#[cfg(all(feature = "sdl2", target_os = "linux"))]
mod campaign;
#[cfg(all(feature = "sdl2", target_os = "linux"))]
mod sdl_frontend;

#[cfg(all(feature = "sdl2", target_os = "linux"))]
const PLAY_USAGE: &str = "<map.bin> <room> <x> <y> [--atlas-dir <dir> | --graphics-dir <dir>] [--story-content <content-dir> | --ordinary-dash [--city-content <content-dir>] [--dormant-dream-blocks | --dream-dash]] [--grab-mode <hold|invert|toggle>]";
#[cfg(all(feature = "sdl2", target_os = "linux"))]
const LATERAL_RETRY_USAGE: &str = " [--lateral-retry-preview]";

#[cfg(all(feature = "sdl2", target_os = "linux"))]
const GRAB_MODE_USAGE: &str = "[--grab-mode <hold|invert|toggle>]";
#[cfg(all(feature = "sdl2", target_os = "linux"))]
const CAMPAIGN_USAGE: &str =
    "play-campaign-preview <content-dir> <save.strawberry> [--chapter-select] [--old-site-save-quit]";

#[cfg(all(feature = "sdl2", target_os = "linux"))]
fn read_grab_mode(
    args: &mut impl Iterator<Item = std::ffi::OsString>,
) -> Option<sdl_frontend::GrabMode> {
    sdl_frontend::GrabMode::parse(args.next()?.to_str()?)
}

#[cfg(all(feature = "sdl2", target_os = "linux"))]
#[derive(Clone, Copy, PartialEq, Eq)]
enum ReflectionPreview {
    OpeningRoom,
    Onward,
}

#[cfg(all(feature = "sdl2", target_os = "linux"))]
#[derive(Clone, Copy)]
enum ReflectionOnwardPath {
    Opening,
    FirstArrival,
    SecondArrival,
}

#[cfg(all(feature = "sdl2", target_os = "linux"))]
impl ReflectionOnwardPath {
    fn next(
        self,
        room: &strawberry_parity::room_run::RoomRun,
        side: strawberry_parity::room_run::SideExit,
    ) -> Option<(&'static str, Self)> {
        use strawberry_parity::room_run::SideExit;
        match (self, room.name.as_str(), side) {
            (Self::Opening, "lvl_00", SideExit::Up) => Some(("lvl_01", Self::FirstArrival)),
            // The ordinary follower validates the genuine pending Up row,
            // unique named neighbor, vertical gap and both swept hulls.
            (Self::FirstArrival, "lvl_01", SideExit::Up) => Some(("lvl_02", Self::SecondArrival)),
            _ => None,
        }
    }
}

#[cfg(all(feature = "sdl2", target_os = "linux"))]
mod old_site_c_preview;

#[cfg(all(feature = "sdl2", target_os = "linux"))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum SideContinuation {
    #[default]
    None,
    RidgeBOnward,
    RidgeCFirst,
    CityBFirst,
    CityBSecond,
    ResortBFirst,
    ResortBRight,
    ResortCNorth,
    ResortCFirstShelf,
    CoreAFirst,
    CoreAOnwardClosed,
    CoreBFirst,
    OldSiteCFirst,
    TempleBFirstRed,
    TempleBRedReturn,
}

#[cfg(all(feature = "sdl2", target_os = "linux"))]
impl SideContinuation {
    fn entry_error(self, error: String) -> String {
        match self {
            Self::CityBSecond => error.replacen("--city-b-onward", "--city-b-second-up", 1),
            Self::ResortBRight => {
                error.replacen("--resort-b-first-crossing", "--resort-b-right-onward", 1)
            }
            _ => error,
        }
    }

    fn destination(
        self,
        room: &str,
        side: strawberry_parity::room_run::SideExit,
    ) -> Option<&'static str> {
        use strawberry_parity::room_run::SideExit;
        match (self, room, side) {
            (Self::RidgeBOnward, "lvl_a-00", SideExit::Right) => Some("lvl_a-01"),
            // One more same-actor handoff is qualified; this route does not
            // start in the receiver or continue beyond its ordinary entry.
            (Self::RidgeBOnward, "lvl_a-01", SideExit::Right) => Some("lvl_a-02"),
            (Self::CityBSecond, "lvl_00", SideExit::Up) => Some("lvl_01"),
            (Self::CityBSecond, "lvl_01", SideExit::Up) => Some("lvl_02"),
            (Self::ResortBRight, "lvl_00", SideExit::Right) => Some("lvl_01"),
            (
                Self::CityBFirst | Self::ResortCNorth | Self::ResortCFirstShelf,
                "lvl_00",
                SideExit::Up,
            ) => Some("lvl_01"),
            (
                Self::CoreAFirst | Self::CoreAOnwardClosed | Self::CoreBFirst,
                "lvl_00",
                SideExit::Right,
            ) => Some("lvl_01"),
            (Self::CoreAOnwardClosed, "lvl_01", SideExit::Right) => Some("lvl_02"),
            _ => None,
        }
    }
}

#[cfg(all(feature = "sdl2", target_os = "linux"))]
#[derive(Default)]
struct PreviewOptions<'a> {
    old_site_save: Option<&'a strawberry_parity::room_run::old_site_registration::RunSeal>,
    grab_mode: sdl_frontend::GrabMode,
    story: Option<&'a Path>,
    city_story: Option<&'a Path>,
    old_site_story: Option<&'a Path>,
    resort_intro: Option<&'a Path>,
    ridge_story: Option<&'a Path>,
    ridge_first_page: Option<&'a sdl_frontend::RidgeFirstContent>,
    ridge_first_continuation: Option<sdl_frontend::RidgeFirstContinuation>,
    mirror_intro: Option<&'a Path>,
    old_site_wake: bool,
    epilogue_intro: Option<&'a Path>,
    dormant_dreams: bool,
    dream_dash: bool,
    follow: bool,
    lateral_retry_preview: bool,
    ordinary_dash: bool,
    side_continuation: SideContinuation,
    reflection: Option<ReflectionPreview>,
    campaign: bool,
    summit_checkpoint: bool,
    summit_third_room: bool,
    summit_intro: Option<strawberry_parity::room_summit_intro::SummitIntroRooms>,
    core_closed: bool,
    core_preview_assists: Option<strawberry_parity::room_run::core_runtime_session::PreviewAssists>,
    old_site_heart: sdl_frontend::OldSiteHeartPreview,
    farewell_intro: Option<&'a Path>,
    farewell_opening_camera: bool,
}

#[cfg(all(feature = "sdl2", target_os = "linux"))]
fn play_room(
    args: impl Iterator<Item = std::ffi::OsString>,
    follow: bool,
) -> Result<ExitCode, String> {
    use strawberry_parity::{
        locomotion::NormalLocomotion, movement::PixelAxis, vertical::NormalVertical,
    };
    let mut args = args;
    let required: Vec<_> = args.by_ref().take(4).collect();
    let usage = || {
        let mode = if follow { "play-route" } else { "play-room" };
        let retry = if follow { LATERAL_RETRY_USAGE } else { "" };
        format!("usage: strawberry-parity {mode} {PLAY_USAGE}{retry}")
    };
    if required.len() != 4 {
        return Err(usage());
    }
    let (mut atlas, mut graphics, mut story, mut city_story, mut ordinary_dash) =
        (None, None, None, None, false);
    let mut reflection_swim = false;
    let mut lateral_retry_preview = false;
    let mut dormant_dreams = false;
    let mut dream_dash = false;
    let mut grab_mode = None;
    while let Some(flag) = args.next() {
        match flag.to_str() {
            Some("--atlas-dir") if atlas.is_none() && graphics.is_none() => {
                atlas = Some(args.next().ok_or_else(usage)?)
            }
            Some("--graphics-dir") if atlas.is_none() && graphics.is_none() => {
                graphics = Some(args.next().ok_or_else(usage)?)
            }
            Some("--story-content") if story.is_none() && !ordinary_dash => {
                story = Some(args.next().ok_or_else(usage)?)
            }
            Some("--reflection-swim") if !follow && !reflection_swim => reflection_swim = true,
            Some("--ordinary-dash") if !ordinary_dash && story.is_none() => ordinary_dash = true,
            Some("--lateral-retry-preview") if follow && !lateral_retry_preview => {
                lateral_retry_preview = true;
            }
            Some("--city-content") if city_story.is_none() && story.is_none() => {
                city_story = Some(args.next().ok_or_else(usage)?)
            }
            Some("--dormant-dream-blocks") if !dormant_dreams && !dream_dash => {
                dormant_dreams = true
            }
            Some("--dream-dash") if !dormant_dreams && !dream_dash => dream_dash = true,
            Some("--grab-mode") if grab_mode.is_none() => {
                grab_mode = Some(read_grab_mode(&mut args).ok_or_else(usage)?)
            }
            _ => return Err(usage()),
        }
    }
    if lateral_retry_preview
        && (!ordinary_dash || city_story.is_some() || dormant_dreams || dream_dash)
    {
        return Err(usage());
    }
    if reflection_swim && (!ordinary_dash || city_story.is_some() || dormant_dreams || dream_dash) {
        return Err(usage());
    }
    if (city_story.is_some() || dormant_dreams || dream_dash) && !ordinary_dash {
        return Err(usage());
    }
    let bytes = read_limit(
        Path::new(&required[0]),
        strawberry_parity::map::MAX_MAP_BYTES,
        "map",
    )?;
    let map = strawberry_parity::map::decode(&bytes).map_err(|e| e.to_string())?;
    let room = required[1].to_str().ok_or("invalid room name")?;
    let coord = |i: usize| {
        required[i]
            .to_str()
            .and_then(|v| v.parse::<i32>().ok())
            .ok_or("invalid position")
    };
    let [x, y] = if reflection_swim && required[2] == "spawn" && required[3] == "0" {
        strawberry_parity::room_run::RoomRun::spawn_at(&map, room, 0).map_err(|e| e.to_string())?
    } else {
        [coord(2)?, coord(3)?]
    };
    let actor = NormalLocomotion {
        horizontal: PixelAxis::new(x),
        horizontal_speed: 0.0,
        vertical: NormalVertical::new(PixelAxis::new(y), 0.0),
    };
    play_viewport(
        &map,
        room,
        actor,
        atlas.as_deref().map(Path::new),
        graphics.as_deref().map(Path::new),
        PreviewOptions {
            grab_mode: grab_mode.unwrap_or_default(),
            story: story.as_deref().map(Path::new),
            city_story: city_story.as_deref().map(Path::new),
            old_site_story: None,
            resort_intro: None,
            ridge_story: None,
            ridge_first_page: None,
            ridge_first_continuation: None,
            mirror_intro: None,
            old_site_wake: false,
            epilogue_intro: None,
            dormant_dreams,
            dream_dash,
            follow,
            lateral_retry_preview,
            ordinary_dash,
            side_continuation: SideContinuation::None,
            reflection: reflection_swim.then_some(ReflectionPreview::OpeningRoom),
            campaign: false,
            old_site_save: None,
            summit_checkpoint: false,
            summit_third_room: false,
            summit_intro: None,
            core_closed: false,
            core_preview_assists: None,
            old_site_heart: sdl_frontend::OldSiteHeartPreview::Disabled,
            farewell_intro: None,
            farewell_opening_camera: false,
        },
    )
    .map(|_| ExitCode::SUCCESS)
}

#[cfg(all(feature = "sdl2", target_os = "linux"))]
const SIDE_PREVIEW_USAGE: &str = concat!(
    "play-side-preview <content-dir> <chapter 1–7 or 9> <B|C>",
    " [--city-c-actors (1 C only) | --city-b-onward (1 B only) | --city-b-second-up (1 B only) | --resort-b-first-crossing (3 B only) | --resort-b-right-onward (3 B only) | --resort-c-north (3 C only) | --resort-c-first-sinking-shelf (3 C only) | --ridge-b-onward (4 B only) | --ridge-c-first-booster (4 C only) | --core-b-onward (9 B only) | --old-site-c-dream (2 C only) | --temple-b-first-red (5 B only) | --temple-b-red-return (5 B only)]"
);

#[cfg(all(feature = "sdl2", target_os = "linux"))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct SidePreview([u8; 3]);

#[cfg(all(feature = "sdl2", target_os = "linux"))]
impl SidePreview {
    fn parse(chapter: &std::ffi::OsStr, side: &std::ffi::OsStr) -> Option<Self> {
        let [chapter @ (b'1'..=b'7' | b'9')] = chapter.to_str()?.as_bytes() else {
            return None;
        };
        let side = match side.to_str()? {
            "B" | "b" => b'H',
            "C" | "c" => b'X',
            _ => return None,
        };
        Some(Self([*chapter, side, b'-']))
    }

    fn matches_file(self, path: &Path) -> bool {
        path.extension().is_some_and(|ext| ext == "bin")
            && path
                .file_stem()
                .and_then(std::ffi::OsStr::to_str)
                .is_some_and(|stem| {
                    stem.len() > self.0.len() && stem.as_bytes().starts_with(&self.0)
                })
    }

    fn installed_map(self, content: &Path) -> Result<std::path::PathBuf, String> {
        let error = |e| format!("reading installed Maps directory: {e}");
        let mut found = None;
        for entry in std::fs::read_dir(content.join("Maps")).map_err(error)? {
            let entry = entry.map_err(error)?;
            let candidate = entry.path();
            if !self.matches_file(&candidate) {
                continue;
            }
            if !entry.file_type().map_err(error)?.is_file() {
                return Err("selected side map is not a regular file".into());
            }
            if found.replace(candidate).is_some() {
                return Err("more than one installed map matches the selected side".into());
            }
        }
        found.ok_or_else(|| "no installed map matches the selected side".into())
    }
}

#[cfg(all(feature = "sdl2", target_os = "linux"))]
fn side_preview_spawn<'m>(
    map: &'m strawberry_parity::map::Map<'_>,
) -> Result<(&'m str, [i32; 2]), String> {
    use strawberry_parity::{map::Value, room_run::RoomRun};
    let mut groups = map.root.children.iter().filter(|n| n.name == "levels");
    let levels = groups.next().ok_or("side map has no levels")?;
    if groups.next().is_some() {
        return Err("side map has ambiguous levels".into());
    }
    for level in levels.children.iter().filter(|n| n.name == "level") {
        let has_spawn = level
            .children
            .iter()
            .filter(|n| n.name == "entities")
            .any(|n| n.children.iter().any(|e| e.name == "player"));
        if !has_spawn {
            continue;
        }
        let name = match level.attributes.iter().find(|(k, _)| *k == "name") {
            Some((_, Value::Text(name))) if !name.is_empty() => name.as_ref(),
            _ => return Err("side spawn room has no valid name".into()),
        };
        return RoomRun::spawn_at(map, name, 0)
            .map(|spawn| (name, spawn))
            .map_err(|e| e.to_string());
    }
    Err("side map has no authored player spawn".into())
}

#[cfg(all(feature = "sdl2", target_os = "linux"))]
fn side_preview_options(
    selection: SidePreview,
    args: &mut impl Iterator<Item = std::ffi::OsString>,
) -> Result<PreviewOptions<'static>, String> {
    let usage = || format!("usage: strawberry-parity {SIDE_PREVIEW_USAGE} {GRAB_MODE_USAGE}");
    let mut options = PreviewOptions::default();
    let mut grab_seen = false;
    while let Some(flag) = args.next() {
        match flag.to_str() {
            Some("--grab-mode") if !grab_seen => {
                options.grab_mode = read_grab_mode(args).ok_or_else(usage)?;
                grab_seen = true;
            }
            Some("--city-c-actors") if !options.ordinary_dash && selection.0 == *b"1X-" => {
                options.ordinary_dash = true;
            }
            Some("--city-b-second-up") if !options.ordinary_dash && selection.0 == *b"1H-" => {
                options.ordinary_dash = true;
                options.follow = true;
                options.side_continuation = SideContinuation::CityBSecond;
            }
            Some("--city-b-onward") if !options.ordinary_dash && selection.0 == *b"1H-" => {
                options.ordinary_dash = true;
                options.follow = true;
                options.side_continuation = SideContinuation::CityBFirst;
            }
            Some("--resort-b-right-onward") if !options.ordinary_dash && selection.0 == *b"3H-" => {
                options.ordinary_dash = true;
                options.follow = true;
                options.side_continuation = SideContinuation::ResortBRight;
            }
            Some("--resort-b-first-crossing")
                if !options.ordinary_dash && selection.0 == *b"3H-" =>
            {
                options.ordinary_dash = true;
                options.side_continuation = SideContinuation::ResortBFirst;
            }
            Some("--resort-c-north") if !options.ordinary_dash && selection.0 == *b"3X-" => {
                options.ordinary_dash = true;
                options.follow = true;
                options.side_continuation = SideContinuation::ResortCNorth;
            }
            Some("--resort-c-first-sinking-shelf")
                if !options.ordinary_dash && selection.0 == *b"3X-" =>
            {
                options.ordinary_dash = true;
                options.follow = true;
                options.side_continuation = SideContinuation::ResortCFirstShelf;
            }
            Some("--ridge-b-onward") if !options.ordinary_dash && selection.0 == *b"4H-" => {
                options.ordinary_dash = true;
                options.follow = true;
                options.side_continuation = SideContinuation::RidgeBOnward;
            }
            Some("--ridge-c-first-booster") if !options.ordinary_dash && selection.0 == *b"4X-" => {
                options.ordinary_dash = true;
                options.side_continuation = SideContinuation::RidgeCFirst;
            }
            Some("--old-site-c-dream") if !options.ordinary_dash && selection.0 == *b"2X-" => {
                options.ordinary_dash = true;
                options.dream_dash = true;
                options.side_continuation = SideContinuation::OldSiteCFirst;
            }
            Some("--temple-b-first-red") if !options.ordinary_dash && selection.0 == *b"5H-" => {
                options.ordinary_dash = true;
                options.side_continuation = SideContinuation::TempleBFirstRed;
            }
            Some("--temple-b-red-return") if !options.ordinary_dash && selection.0 == *b"5H-" => {
                options.ordinary_dash = true;
                options.side_continuation = SideContinuation::TempleBRedReturn;
            }
            Some("--core-b-onward") if !options.ordinary_dash && selection.0 == *b"9H-" => {
                options.ordinary_dash = true;
                options.follow = true;
                options.side_continuation = SideContinuation::CoreBFirst;
            }
            _ => return Err(usage()),
        }
    }
    Ok(options)
}

#[cfg(all(feature = "sdl2", target_os = "linux"))]
fn qualify_side_actor_entry(
    options: &PreviewOptions<'_>,
    map: &str,
    room: &str,
) -> Result<(), String> {
    let result: Result<(), String> = match options.side_continuation {
        SideContinuation::CityBFirst | SideContinuation::CityBSecond
            if (map, room) != ("1H-ForsakenCity", "lvl_00") =>
        {
            Err("--city-b-onward requires the authored Forsaken City B starting room".into())
        }
        SideContinuation::ResortBFirst | SideContinuation::ResortBRight
            if (map, room) != ("3H-CelestialResort", "lvl_00") =>
        {
            Err(RESORT_B_FIRST_ERROR.into())
        }
        SideContinuation::ResortCNorth if (map, room) != ("3X-CelestialResort", "lvl_00") => {
            Err(RESORT_C_NORTH_ERROR.into())
        }
        SideContinuation::ResortCFirstShelf if (map, room) != ("3X-CelestialResort", "lvl_00") => {
            Err(RESORT_C_NORTH_ERROR.replace("--resort-c-north", "--resort-c-first-sinking-shelf"))
        }
        SideContinuation::RidgeBOnward if (map, room) != ("4H-GoldenRidge", "lvl_a-00") => {
            Err("--ridge-b-onward requires the authored Golden Ridge B starting room".into())
        }
        SideContinuation::RidgeCFirst if (map, room) != ("4X-GoldenRidge", "lvl_00") => {
            Err(RIDGE_C_FIRST_ERROR.into())
        }
        SideContinuation::OldSiteCFirst if (map, room) != ("2X-OldSite", "lvl_00") => {
            Err(old_site_c_preview::ERROR.into())
        }
        SideContinuation::TempleBFirstRed if (map, room) != ("5H-MirrorTemple", "lvl_a-00") => {
            Err("--temple-b-first-red requires the authored Mirror Temple B entrance".into())
        }
        SideContinuation::TempleBRedReturn if (map, room) != ("5H-MirrorTemple", "lvl_a-00") => {
            Err("--temple-b-red-return requires the authored Mirror Temple B entrance".into())
        }
        SideContinuation::CoreBFirst if (map, room) != ("9H-Core", "lvl_00") => {
            Err("--core-b-onward requires the authored Core B starting room".into())
        }
        SideContinuation::None
            if options.ordinary_dash && (map, room) != ("1X-ForsakenCity", "lvl_00") =>
        {
            Err("--city-c-actors requires the authored Forsaken City C starting room".into())
        }
        _ => Ok(()),
    };
    result.map_err(|error| options.side_continuation.entry_error(error))
}

#[cfg(all(feature = "sdl2", target_os = "linux"))]
const RESORT_B_FIRST_ERROR: &str =
    "--resort-b-first-crossing requires the supported authored Resort B entrance";

#[cfg(all(feature = "sdl2", target_os = "linux"))]
fn qualify_resort_b_first(
    bytes: &[u8],
    map: &strawberry_parity::map::Map<'_>,
    room: &str,
    spawn: [i32; 2],
) -> Result<(), String> {
    use strawberry_parity::room_run::RoomRun;

    // Compatibility fingerprint, not a cryptographic trust boundary.
    let key = bytes.iter().fold(0xcbf2_9ce4_8422_2325, |key, b| {
        (key ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    let second = RoomRun::spawn_at(map, room, 1).map_err(|_| RESORT_B_FIRST_ERROR)?;
    if (bytes.len(), key) != (133_908, 0x6ea8_e6d5_b294_795a)
        || (map.name, room) != ("3H-CelestialResort", "lvl_00")
        || RoomRun::spawn_at(map, room, 0).ok() != Some(spawn)
        || second[0] <= spawn[0]
        || second[1] != spawn[1]
        || RoomRun::spawn_at(map, room, 2).is_ok()
    {
        return Err(RESORT_B_FIRST_ERROR.into());
    }
    Ok(())
}

#[cfg(all(feature = "sdl2", target_os = "linux"))]
const RESORT_C_NORTH_ERROR: &str =
    "--resort-c-north requires the supported authored Resort C entrance";

#[cfg(all(feature = "sdl2", target_os = "linux"))]
fn qualify_resort_c_north(bytes: &[u8], spawn: [i32; 2]) -> Result<(), String> {
    // Compatibility fingerprint, not a cryptographic trust boundary.
    let key = bytes.iter().fold(0xcbf2_9ce4_8422_2325, |key, b| {
        (key ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    if (bytes.len(), key) != (20_917, 0x9cf8_3373_59c6_387f) || spawn != [-40, 16] {
        return Err(RESORT_C_NORTH_ERROR.into());
    }
    Ok(())
}

#[cfg(all(feature = "sdl2", target_os = "linux"))]
const RIDGE_C_FIRST_ERROR: &str =
    "--ridge-c-first-booster requires the supported authored Golden Ridge C entrance";

#[cfg(all(feature = "sdl2", target_os = "linux"))]
fn qualify_ridge_c_first(bytes: &[u8], spawn: [i32; 2]) -> Result<(), String> {
    // Compatibility fingerprint, not a cryptographic trust boundary.
    let key = bytes.iter().fold(0xcbf2_9ce4_8422_2325, |key, b| {
        (key ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    if (bytes.len(), key) != (18_778, 0xe993_5cbc_6fb2_f7c0) || spawn != [-400, -16] {
        return Err(RIDGE_C_FIRST_ERROR.into());
    }
    Ok(())
}

#[cfg(all(feature = "sdl2", target_os = "linux"))]
fn qualify_ridge_b_west_start(
    map: &strawberry_parity::map::Map<'_>,
    room: &str,
    west: [i32; 2],
) -> Result<(), String> {
    use strawberry_parity::room_run::RoomRun;
    let [east, _] = RoomRun::spawn_at(map, room, 1)
        .map_err(|_| "--ridge-b-onward needs distinct authored west and east starts")?;
    if west[0] >= east || RoomRun::spawn_at(map, room, 2).is_ok() {
        return Err("--ridge-b-onward needs the first of two authored starts to be west".into());
    }
    Ok(())
}

#[cfg(all(feature = "sdl2", target_os = "linux"))]
fn qualify_city_b_start(map: &strawberry_parity::map::Map<'_>, room: &str) -> Result<(), String> {
    use strawberry_parity::room_run::RoomRun;
    if RoomRun::spawn_at(map, room, 0).is_err() || RoomRun::spawn_at(map, room, 1).is_ok() {
        return Err("--city-b-onward requires one authored starting point".into());
    }
    Ok(())
}

#[cfg(all(feature = "sdl2", target_os = "linux"))]
fn qualify_core_b_opening(
    bytes: &[u8],
    map: &strawberry_parity::map::Map<'_>,
    room: &str,
) -> Result<(), String> {
    use strawberry_parity::core_b_closed_preview;
    if room != "lvl_00"
        || !core_b_closed_preview::supported(bytes)
        || !core_b_closed_preview::qualified(map)
    {
        return Err(core_b_closed_preview::ERROR.into());
    }
    Ok(())
}

#[cfg(all(feature = "sdl2", target_os = "linux"))]
fn qualify_temple_b_first_red(
    bytes: &[u8],
    map: &strawberry_parity::map::Map<'_>,
    room: &str,
    spawn: [i32; 2],
) -> Result<(), String> {
    use strawberry_parity::room_run::RoomRun;
    // Compatibility fingerprint, not a cryptographic trust boundary.
    // The local actor's type and room inventory are verified independently.
    let key = bytes.iter().fold(0xcbf2_9ce4_8422_2325, |key, b| {
        (key ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    let recovery = RoomRun::spawn_at(map, room, 1).map_err(|e| e.to_string())?;
    if (bytes.len(), key) != (120_928, 0xc3c2_0dce_7f14_9df0)
        || (map.name, room) != ("5H-MirrorTemple", "lvl_a-00")
        || RoomRun::spawn_at(map, room, 0).ok() != Some(spawn)
        || recovery[0] <= spawn[0]
        || recovery[1] >= spawn[1]
        || RoomRun::spawn_at(map, room, 2).is_ok()
    {
        return Err("--temple-b-first-red requires the supported local Mirror Temple B map".into());
    }
    Ok(())
}

#[cfg(all(feature = "sdl2", target_os = "linux"))]
fn play_side_preview(
    mut args: impl Iterator<Item = std::ffi::OsString>,
) -> Result<ExitCode, String> {
    use strawberry_parity::{
        locomotion::NormalLocomotion, map, movement::PixelAxis, vertical::NormalVertical,
    };
    let usage = || format!("usage: strawberry-parity {SIDE_PREVIEW_USAGE} {GRAB_MODE_USAGE}");
    let (Some(content), Some(chapter), Some(side)) = (args.next(), args.next(), args.next()) else {
        return Err(usage());
    };
    let selection = SidePreview::parse(&chapter, &side).ok_or_else(usage)?;
    let options = side_preview_options(selection, &mut args)?;
    let path = selection.installed_map(Path::new(&content))?;
    let bytes = read_limit(&path, map::MAX_MAP_BYTES, "side map")?;
    let map = map::decode(&bytes).map_err(|e| e.to_string())?;
    if path.file_stem() != Some(std::ffi::OsStr::new(map.name)) {
        return Err("installed side map header does not match its filename".into());
    }
    let (room, [x, y]) = side_preview_spawn(&map)?;
    qualify_side_actor_entry(&options, map.name, room)?;
    match options.side_continuation {
        SideContinuation::RidgeBOnward => qualify_ridge_b_west_start(&map, room, [x, y])?,
        SideContinuation::RidgeCFirst => qualify_ridge_c_first(&bytes, [x, y])?,
        SideContinuation::CityBFirst | SideContinuation::CityBSecond => {
            qualify_city_b_start(&map, room)
                .map_err(|error| options.side_continuation.entry_error(error))?
        }
        SideContinuation::ResortBFirst | SideContinuation::ResortBRight => {
            qualify_resort_b_first(&bytes, &map, room, [x, y])
                .map_err(|error| options.side_continuation.entry_error(error))?
        }
        SideContinuation::ResortCNorth => qualify_resort_c_north(&bytes, [x, y])?,
        SideContinuation::ResortCFirstShelf => qualify_resort_c_north(&bytes, [x, y])
            .map_err(|error| error.replace("--resort-c-north", "--resort-c-first-sinking-shelf"))?,
        SideContinuation::CoreBFirst => qualify_core_b_opening(&bytes, &map, room)?,
        SideContinuation::OldSiteCFirst => old_site_c_preview::qualify(&bytes, &map, room, [x, y])?,
        SideContinuation::TempleBFirstRed => {
            qualify_temple_b_first_red(&bytes, &map, room, [x, y])?
        }
        SideContinuation::TempleBRedReturn => {
            qualify_temple_b_first_red(&bytes, &map, room, [x, y])
                .map_err(|error| error.replace("--temple-b-first-red", "--temple-b-red-return"))?
        }
        SideContinuation::CoreAFirst | SideContinuation::CoreAOnwardClosed => unreachable!(),
        SideContinuation::None => (),
    }
    let actor = NormalLocomotion {
        horizontal: PixelAxis::new(x),
        horizontal_speed: 0.0,
        vertical: NormalVertical::new(PixelAxis::new(y), 0.0),
    };
    play_viewport(&map, room, actor, None, None, options).map(|_| ExitCode::SUCCESS)
}

#[cfg(all(feature = "sdl2", target_os = "linux"))]
#[derive(Clone, Copy)]
enum PreviewChapter {
    Prologue,
    ForsakenCity,
    OldSite,
    CelestialResort,
    GoldenRidge,
    MirrorTemple,
    Epilogue,
    Farewell,
    FarewellOpeningCamera,
    SummitCheckpoint,
    SummitIntro,
}

#[cfg(all(feature = "sdl2", target_os = "linux"))]
impl PreviewChapter {
    const ALL: [Self; campaign::PLAYABLE_CHAPTERS] = [
        Self::Prologue,
        Self::ForsakenCity,
        Self::OldSite,
        Self::CelestialResort,
        Self::GoldenRidge,
        Self::MirrorTemple,
    ];

    fn command(self) -> &'static str {
        match self {
            Self::Prologue => "play-prologue-preview",
            Self::ForsakenCity => "play-city-preview",
            Self::OldSite => "play-old-site-preview",
            Self::CelestialResort => "play-resort-preview",
            Self::GoldenRidge => "play-ridge-preview",
            Self::MirrorTemple => "play-mirror-temple-preview",
            Self::SummitCheckpoint => "play-summit-checkpoint-preview",
            Self::SummitIntro => "play-summit-intro-preview",
            Self::Epilogue => "play-epilogue-preview",
            Self::Farewell => "play-farewell-preview",
            Self::FarewellOpeningCamera => "play-farewell-opening-camera-preview",
        }
    }

    fn is_summit(self) -> bool {
        matches!(self, Self::SummitCheckpoint | Self::SummitIntro)
    }

    fn third_room_usage(self) -> &'static str {
        if self.is_summit() {
            " [--third-room]"
        } else {
            ""
        }
    }

    fn arrival(self) -> (&'static str, &'static str) {
        match self {
            Self::Prologue => ("Maps/0-Intro.bin", "lvl_-1"),
            Self::ForsakenCity => ("Maps/1-ForsakenCity.bin", "lvl_1"),
            Self::OldSite => ("Maps/2-OldSite.bin", "lvl_start"),
            Self::CelestialResort => ("Maps/3-CelestialResort.bin", "lvl_s0"),
            Self::GoldenRidge => ("Maps/4-GoldenRidge.bin", "lvl_a-00"),
            Self::MirrorTemple => ("Maps/5-MirrorTemple.bin", "lvl_a-00b"),
            Self::SummitCheckpoint => ("Maps/7-Summit.bin", "lvl_a-00"),
            Self::SummitIntro => (
                "Maps/7-Summit.bin",
                strawberry_parity::room_summit_intro::SUMMIT_INTRO_ROOM,
            ),
            Self::Epilogue => ("Maps/8-Epilogue.bin", "lvl_outside"),
            Self::Farewell | Self::FarewellOpeningCamera => {
                ("Maps/LostLevels.bin", "lvl_intro-00-past")
            }
        }
    }
}

#[cfg(all(feature = "sdl2", target_os = "linux"))]
fn play_chapter_preview(
    args: impl Iterator<Item = std::ffi::OsString>,
    chapter: PreviewChapter,
) -> Result<ExitCode, String> {
    let mut args = args;
    let usage = || {
        format!(
            "usage: strawberry-parity {} <content-dir> {GRAB_MODE_USAGE}{}",
            chapter.command(),
            chapter.third_room_usage()
        )
    };
    let content = args.next().ok_or_else(usage)?;
    let (grab_mode, third_room) = chapter_preview_flags(args, chapter).ok_or_else(usage)?;
    play_chapter(
        Path::new(&content),
        chapter,
        false,
        grab_mode,
        third_room,
        None,
    )
    .map(|_| ExitCode::SUCCESS)
}

#[cfg(all(feature = "sdl2", target_os = "linux"))]
fn chapter_preview_flags(
    mut args: impl Iterator<Item = std::ffi::OsString>,
    chapter: PreviewChapter,
) -> Option<(sdl_frontend::GrabMode, bool)> {
    let mut grab_mode = None;
    let mut third_room = false;
    while let Some(flag) = args.next() {
        if flag == "--grab-mode" && grab_mode.is_none() {
            grab_mode = Some(read_grab_mode(&mut args)?);
        } else if flag == "--third-room" && chapter.is_summit() && !third_room {
            third_room = true;
        } else {
            return None;
        }
    }
    Some((grab_mode.unwrap_or_default(), third_room))
}

#[cfg(all(feature = "sdl2", target_os = "linux"))]
fn play_chapter(
    content: &Path,
    chapter: PreviewChapter,
    campaign: bool,
    grab_mode: sdl_frontend::GrabMode,
    summit_third_room: bool,
    old_site_save: Option<&strawberry_parity::room_run::old_site_registration::RunSeal>,
) -> Result<sdl_frontend::PreviewExit, String> {
    use strawberry_parity::{
        locomotion::NormalLocomotion, movement::PixelAxis, room_run::RoomRun,
        vertical::NormalVertical,
    };
    if summit_third_room && (campaign || !chapter.is_summit()) {
        return Err("third room requires a standalone Summit preview".into());
    }
    let (map_file, room) = chapter.arrival();
    let bytes = read_limit(
        &content.join(map_file),
        strawberry_parity::map::MAX_MAP_BYTES,
        "chapter map",
    )?;
    let map = strawberry_parity::map::decode(&bytes).map_err(|e| e.to_string())?;
    let summit_checkpoint = matches!(chapter, PreviewChapter::SummitCheckpoint);
    if summit_checkpoint && map.name != "7-Summit" {
        return Err("expected the Summit A-side map".into());
    }
    let summit_intro = matches!(chapter, PreviewChapter::SummitIntro)
        .then(|| strawberry_parity::room_summit_intro::SummitIntroRooms::resolve(&map))
        .transpose()
        .map_err(|e| e.to_string())?;
    let summit_geometry = summit_checkpoint || summit_intro.is_some();
    let spawn = match chapter {
        PreviewChapter::SummitIntro => summit_intro.map(|rooms| rooms.intro_spawn).ok_or(
            strawberry_parity::terrain::TerrainError("missing Summit intro rooms"),
        ),
        PreviewChapter::OldSite
        | PreviewChapter::CelestialResort
        | PreviewChapter::GoldenRidge
        | PreviewChapter::MirrorTemple
        | PreviewChapter::Farewell
        | PreviewChapter::FarewellOpeningCamera
        | PreviewChapter::SummitCheckpoint => RoomRun::spawn_at(&map, room, 0),
        _ => RoomRun::single_spawn(&map, room),
    }
    .map_err(|e| e.to_string())?;
    let [x, y] = spawn;
    let actor = NormalLocomotion {
        horizontal: PixelAxis::new(x),
        horizontal_speed: 0.0,
        vertical: NormalVertical::new(PixelAxis::new(y), 0.0),
    };
    let prologue = matches!(chapter, PreviewChapter::Prologue);
    let graphics = content.join("Graphics");
    play_viewport(
        &map,
        room,
        actor,
        None,
        // The isolated Summit previews are geometry-only.
        (!summit_geometry).then_some(graphics.as_path()),
        PreviewOptions {
            lateral_retry_preview: false,
            grab_mode,
            story: prologue.then_some(content),
            city_story: matches!(chapter, PreviewChapter::ForsakenCity).then_some(content),
            old_site_story: matches!(chapter, PreviewChapter::OldSite).then_some(content),
            old_site_wake: matches!(chapter, PreviewChapter::OldSite),
            epilogue_intro: matches!(chapter, PreviewChapter::Epilogue).then_some(content),
            resort_intro: matches!(chapter, PreviewChapter::CelestialResort).then_some(content),
            ridge_story: matches!(chapter, PreviewChapter::GoldenRidge).then_some(content),
            ridge_first_page: None,
            ridge_first_continuation: None,
            mirror_intro: matches!(chapter, PreviewChapter::MirrorTemple).then_some(content),
            dormant_dreams: matches!(chapter, PreviewChapter::OldSite),
            dream_dash: false,
            farewell_intro: matches!(
                chapter,
                PreviewChapter::Farewell | PreviewChapter::FarewellOpeningCamera
            )
            .then_some(content),
            farewell_opening_camera: matches!(chapter, PreviewChapter::FarewellOpeningCamera),
            follow: !summit_geometry
                && !matches!(
                    chapter,
                    PreviewChapter::Farewell | PreviewChapter::FarewellOpeningCamera
                ),
            ordinary_dash: !prologue,
            side_continuation: SideContinuation::None,
            reflection: None,
            campaign,
            old_site_save,
            summit_checkpoint,
            summit_intro,
            summit_third_room,
            core_closed: false,
            core_preview_assists: None,
            old_site_heart: sdl_frontend::OldSiteHeartPreview::Disabled,
        },
    )
}

#[cfg(all(feature = "sdl2", target_os = "linux"))]
const RIDGE_FIRST_PAGE_USAGE: &str =
    "play-ridge-first-page-preview <content-dir> [--first-camera | --first-guide-arrival | --first-guide-second-stop]";

#[cfg(all(feature = "sdl2", target_os = "linux"))]
fn play_ridge_first_page_preview(
    mut args: impl Iterator<Item = std::ffi::OsString>,
) -> Result<ExitCode, String> {
    use strawberry_parity::{
        locomotion::NormalLocomotion, movement::PixelAxis, room_run::RoomRun,
        vertical::NormalVertical,
    };
    let usage = || format!("usage: strawberry-parity {RIDGE_FIRST_PAGE_USAGE}");
    let directory = args.next().ok_or_else(usage)?;
    use sdl_frontend::RidgeFirstContinuation::{Camera, GuideArrival, GuideSecondStop};
    let continuation = match args.next() {
        None => None,
        Some(flag) if flag == "--first-camera" => Some(Camera),
        Some(flag) if flag == "--first-guide-arrival" => Some(GuideArrival),
        Some(flag) if flag == "--first-guide-second-stop" => Some(GuideSecondStop),
        Some(_) => return Err(usage()),
    };
    if args.next().is_some() {
        return Err(usage());
    }
    let content = sdl_frontend::RidgeFirstContent::open(Path::new(&directory))?;
    let bytes = content.map_bytes()?;
    let map = strawberry_parity::map::decode(&bytes)
        .map_err(|_| "unsupported Golden Ridge first-station map")?;
    const ROOM: &str = "lvl_d-10";
    if map.name != "4-GoldenRidge" {
        return Err("unsupported Golden Ridge first-station map".into());
    }
    let [x, y] = RoomRun::single_spawn(&map, ROOM)
        .map_err(|_| "unsupported Golden Ridge first-station entrance")?;
    let actor = NormalLocomotion {
        horizontal: PixelAxis::new(x),
        horizontal_speed: 0.0,
        vertical: NormalVertical::new(PixelAxis::new(y), 0.0),
    };
    play_viewport(
        &map,
        ROOM,
        actor,
        None,
        None,
        PreviewOptions {
            ordinary_dash: true,
            ridge_first_page: Some(&content),
            ridge_first_continuation: continuation,
            ..PreviewOptions::default()
        },
    )
    .map(|_| ExitCode::SUCCESS)
}

#[cfg(all(feature = "sdl2", target_os = "linux"))]
fn play_old_site_heart_preview(
    mut args: impl Iterator<Item = std::ffi::OsString>,
) -> Result<ExitCode, String> {
    use strawberry_parity::{
        locomotion::NormalLocomotion, movement::PixelAxis, room_run::RoomRun,
        vertical::NormalVertical,
    };
    let usage = || {
        format!(
            "usage: strawberry-parity play-old-site-heart-preview <content-dir> {GRAB_MODE_USAGE}"
        )
    };
    let content = args.next().ok_or_else(usage)?;
    let (grab_mode, _) = chapter_preview_flags(args, PreviewChapter::OldSite).ok_or_else(usage)?;
    let bytes = read_limit(
        &Path::new(&content).join("Maps/2-OldSite.bin"),
        strawberry_parity::map::MAX_MAP_BYTES,
        "Old Site A map",
    )?;
    let map = strawberry_parity::map::decode(&bytes).map_err(|e| e.to_string())?;
    if map.name != "2-OldSite" {
        return Err("expected the Old Site A-side map".into());
    }
    const ROOM: &str = "lvl_start";
    let [x, y] = RoomRun::spawn_at(&map, ROOM, 0).map_err(|e| e.to_string())?;
    let actor = NormalLocomotion {
        horizontal: PixelAxis::new(x),
        horizontal_speed: 0.0,
        vertical: NormalVertical::new(PixelAxis::new(y), 0.0),
    };
    play_viewport(
        &map,
        ROOM,
        actor,
        None,
        None,
        PreviewOptions {
            grab_mode,
            dormant_dreams: true,
            follow: true,
            ordinary_dash: true,
            old_site_heart: sdl_frontend::OldSiteHeartPreview::Standalone,
            ..PreviewOptions::default()
        },
    )
    .map(|_| ExitCode::SUCCESS)
}

#[cfg(all(feature = "sdl2", target_os = "linux"))]
const REFLECTION_ONWARD_USAGE: &str = "play-reflection-onward-preview <content-dir>";

#[cfg(all(feature = "sdl2", target_os = "linux"))]
fn play_reflection_onward_preview(
    mut args: impl Iterator<Item = std::ffi::OsString>,
) -> Result<ExitCode, String> {
    use strawberry_parity::{
        locomotion::NormalLocomotion, movement::PixelAxis, room_run::RoomRun,
        vertical::NormalVertical,
    };
    let usage = || format!("usage: strawberry-parity {REFLECTION_ONWARD_USAGE}");
    let content = args.next().ok_or_else(usage)?;
    if args.next().is_some() {
        return Err(usage());
    }
    let bytes = read_limit(
        &Path::new(&content).join("Maps/6-Reflection.bin"),
        strawberry_parity::map::MAX_MAP_BYTES,
        "Reflection A map",
    )?;
    let map = strawberry_parity::map::decode(&bytes).map_err(|e| e.to_string())?;
    if map.name != "6-Reflection" {
        return Err("expected the Reflection A-side map".into());
    }
    const ROOM: &str = "lvl_00";
    let [x, y] = RoomRun::spawn_at(&map, ROOM, 0).map_err(|e| e.to_string())?;
    let actor = NormalLocomotion {
        horizontal: PixelAxis::new(x),
        horizontal_speed: 0.0,
        vertical: NormalVertical::new(PixelAxis::new(y), 0.0),
    };
    play_viewport(
        &map,
        ROOM,
        actor,
        None,
        None,
        PreviewOptions {
            follow: true,
            ordinary_dash: true,
            reflection: Some(ReflectionPreview::Onward),
            ..PreviewOptions::default()
        },
    )
    .map(|_| ExitCode::SUCCESS)
}

#[cfg(all(feature = "sdl2", target_os = "linux"))]
const CORE_A_APPROACH_ROOM: &str = "lvl_00";

#[cfg(all(feature = "sdl2", target_os = "linux"))]
const CORE_A_APPROACH_USAGE: &str =
    "usage: strawberry-parity play-core-approach-preview <content-dir> [--onward-closed]";

#[cfg(all(feature = "sdl2", target_os = "linux"))]
const CORE_A_APPROACH_ERROR: &str =
    "play-core-approach-preview requires the supported local Core A map and authored entrance";

#[cfg(all(feature = "sdl2", target_os = "linux"))]
fn core_a_approach_start(
    bytes: &[u8],
    map: &strawberry_parity::map::Map<'_>,
) -> Result<[i32; 2], String> {
    use strawberry_parity::room_run::RoomRun;

    // Compatibility fingerprint, not a cryptographic trust boundary.
    let key = bytes.iter().fold(0xcbf2_9ce4_8422_2325, |key, b| {
        (key ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    let spawn =
        RoomRun::spawn_at(map, CORE_A_APPROACH_ROOM, 0).map_err(|_| CORE_A_APPROACH_ERROR)?;
    if (bytes.len(), key) != (156_723, 0xff5c_fbdf_b00e_dce7)
        || map.name != "9-Core"
        || spawn != [-152, 64]
    {
        return Err(CORE_A_APPROACH_ERROR.into());
    }
    Ok(spawn)
}

#[cfg(all(feature = "sdl2", target_os = "linux"))]
fn play_core_approach_preview(
    mut args: impl Iterator<Item = std::ffi::OsString>,
) -> Result<ExitCode, String> {
    let usage = || CORE_A_APPROACH_USAGE.to_owned();
    let content = args.next().ok_or_else(usage)?;
    let continuation = match args.next() {
        None => SideContinuation::CoreAFirst,
        Some(flag) if flag == "--onward-closed" && args.next().is_none() => {
            SideContinuation::CoreAOnwardClosed
        }
        _ => return Err(usage()),
    };
    run_core_approach_preview(content, continuation, None)
}

#[cfg(all(feature = "sdl2", target_os = "linux"))]
fn play_core_session_preview(
    mut args: impl Iterator<Item = std::ffi::OsString>,
) -> Result<ExitCode, String> {
    use strawberry_parity::room_run::core_runtime_session::PreviewAssists;
    let usage = || {
        "usage: strawberry-parity play-core-session-preview <content-dir> <standard|invincible>"
            .to_owned()
    };
    let content = args.next().ok_or_else(usage)?;
    let policy = args
        .next()
        .as_deref()
        .and_then(PreviewAssists::parse)
        .ok_or_else(usage)?;
    if args.next().is_some() {
        return Err(usage());
    }
    run_core_approach_preview(content, SideContinuation::CoreAOnwardClosed, Some(policy))
}

#[cfg(all(feature = "sdl2", target_os = "linux"))]
fn run_core_approach_preview(
    content: std::ffi::OsString,
    continuation: SideContinuation,
    core_preview_assists: Option<strawberry_parity::room_run::core_runtime_session::PreviewAssists>,
) -> Result<ExitCode, String> {
    use strawberry_parity::{
        locomotion::NormalLocomotion, map, movement::PixelAxis, vertical::NormalVertical,
    };
    let bytes = read_limit(
        &Path::new(&content).join("Maps/9-Core.bin"),
        map::MAX_MAP_BYTES,
        "Core A map",
    )?;
    let map = map::decode(&bytes).map_err(|e| e.to_string())?;
    let [x, y] = core_a_approach_start(&bytes, &map)?;
    if continuation == SideContinuation::CoreAOnwardClosed {
        strawberry_parity::core_heart_gate::CoreGateRoom::from_map(&map, "lvl_02", None)
            .ok_or("unsupported closed Core A receiving gate")?;
    }
    let actor = NormalLocomotion {
        horizontal: PixelAxis::new(x),
        horizontal_speed: 0.0,
        vertical: NormalVertical::new(PixelAxis::new(y), 0.0),
    };
    play_viewport(
        &map,
        CORE_A_APPROACH_ROOM,
        actor,
        None,
        None,
        PreviewOptions {
            ordinary_dash: true,
            follow: true,
            side_continuation: continuation,
            core_preview_assists,
            ..PreviewOptions::default()
        },
    )
    .map(|_| ExitCode::SUCCESS)
}

#[cfg(all(feature = "sdl2", target_os = "linux"))]
fn play_core_closed_preview(
    mut args: impl Iterator<Item = std::ffi::OsString>,
) -> Result<ExitCode, String> {
    use strawberry_parity::{
        locomotion::NormalLocomotion, movement::PixelAxis, room_run::RoomRun,
        vertical::NormalVertical,
    };
    let usage = || "usage: strawberry-parity play-core-closed-preview <content-dir>".to_owned();
    let content = args.next().ok_or_else(usage)?;
    if args.next().is_some() {
        return Err(usage());
    }
    let bytes = read_limit(
        &Path::new(&content).join("Maps/9-Core.bin"),
        strawberry_parity::map::MAX_MAP_BYTES,
        "Core A map",
    )?;
    let map = strawberry_parity::map::decode(&bytes).map_err(|e| e.to_string())?;
    const ROOM: &str = "lvl_02";
    if map.name != "9-Core" {
        return Err("expected the Core A-side map".into());
    }
    let [x, y] = RoomRun::spawn_at(&map, ROOM, 0).map_err(|e| e.to_string())?;
    let actor = NormalLocomotion {
        horizontal: PixelAxis::new(x),
        horizontal_speed: 0.0,
        vertical: NormalVertical::new(PixelAxis::new(y), 0.0),
    };
    play_viewport(
        &map,
        ROOM,
        actor,
        None,
        None,
        PreviewOptions {
            core_closed: true,
            ..PreviewOptions::default()
        },
    )
    .map(|_| ExitCode::SUCCESS)
}

#[cfg(all(feature = "sdl2", target_os = "linux"))]
fn play_campaign(args: impl Iterator<Item = std::ffi::OsString>) -> Result<ExitCode, String> {
    let mut args = args;
    let usage = || format!("usage: strawberry-parity {CAMPAIGN_USAGE} {GRAB_MODE_USAGE}");
    let (Some(content), Some(save)) = (args.next(), args.next()) else {
        return Err(usage());
    };
    let (mut choose, mut grab_mode, mut old_site_save) = (false, None, false);
    while let Some(flag) = args.next() {
        match flag.to_str() {
            Some("--chapter-select") if !choose => choose = true,
            Some("--old-site-save-quit") if !old_site_save => old_site_save = true,
            Some("--grab-mode") if grab_mode.is_none() => {
                grab_mode = Some(read_grab_mode(&mut args).ok_or_else(usage)?)
            }
            _ => return Err(usage()),
        }
    }
    let grab_mode = grab_mode.unwrap_or_default();
    let (content, save) = (Path::new(&content), Path::new(&save));
    let mut selected = old_site_save
        .then(|| campaign::SelectedSlot::fresh(save))
        .transpose()
        .map_err(|error| format!("select new preview save: {error}"))?;
    let mut progress = if selected.is_some() {
        campaign::CampaignProgress::default()
    } else {
        campaign::CampaignProgress::load(save)
            .map_err(|error| format!("read preview save: {error}"))?
    };
    let mut next = if choose {
        sdl_frontend::chapter_menu::select(content, campaign::ChapterCursor::new(progress))?
    } else {
        progress.next()
    };
    while let Some(index) = next {
        let chapter = PreviewChapter::ALL[usize::from(index)];
        let old_site_run = if let Some(slot) = selected
            .as_ref()
            .filter(|_| matches!(chapter, PreviewChapter::OldSite))
        {
            slot.qualify_old_site(progress)
                .map_err(|error| format!("open selected preview save: {error}"))?;
            Some(strawberry_parity::room_run::old_site_registration::RunSeal::fresh())
        } else {
            None
        };
        let result = play_chapter(
            content,
            chapter,
            true,
            grab_mode,
            false,
            old_site_run.as_ref(),
        )?;
        if let Some(earned) = result.old_site_save {
            let (Some(slot), Some(run)) = (selected.as_mut(), old_site_run.as_ref()) else {
                return Err("unqualified Old Site Save & Quit intent".into());
            };
            slot.save_earned_old_site(progress, earned, run)
                .map_err(|error| format!("write selected preview save: {error}"))?;
            return Ok(ExitCode::SUCCESS);
        }
        let new_clear = result.completed && progress.record(index);
        if new_clear {
            if let Some(slot) = selected.as_mut() {
                slot.write(progress)
            } else {
                progress.save(save)
            }
            .map_err(|error| format!("write preview save: {error}"))?;
        }
        next = if result.advance && result.completed {
            progress.after(index)
        } else {
            None
        };
    }
    Ok(ExitCode::SUCCESS)
}

#[cfg(all(feature = "sdl2", target_os = "linux"))]
fn play_viewport(
    map: &strawberry_parity::map::Map<'_>,
    room: &str,
    actor: strawberry_parity::locomotion::NormalLocomotion,
    atlas: Option<&Path>,
    graphics: Option<&Path>,
    options: PreviewOptions<'_>,
) -> Result<sdl_frontend::PreviewExit, String> {
    use std::cell::Cell;
    use strawberry_parity::room_run::RoomRun;
    if (options.ridge_first_continuation.is_some() && options.ridge_first_page.is_none())
        || (options.ridge_first_page.is_some()
            && (options.campaign || options.follow || !options.ordinary_dash))
    {
        return Err("first station requires an isolated standalone preview".into());
    }
    let reflection_path = (options.reflection == Some(ReflectionPreview::Onward))
        .then(|| Cell::new(ReflectionOnwardPath::Opening));
    sdl_frontend::play(
        map,
        sdl_frontend::PlayConfig {
            campaign: options.campaign,
            core_preview_assists: options.core_preview_assists,
            farewell_opening_camera: options.farewell_opening_camera,
            old_site_save: options.old_site_save,
            old_site_heart: options.old_site_heart,
            ridge_first_page: options.ridge_first_page,
            ridge_first_continuation: options.ridge_first_continuation,
            grab_mode: options.grab_mode,
            atlas_dir: atlas,
            graphics_dir: graphics,
            core_b_first: options.side_continuation == SideContinuation::CoreBFirst,
            temple_b_red: match options.side_continuation {
                SideContinuation::TempleBFirstRed => {
                    Some(sdl_frontend::TempleBRedPreview::FirstHold)
                }
                SideContinuation::TempleBRedReturn => Some(sdl_frontend::TempleBRedPreview::Return),
                _ => None,
            },
            old_site_c_first: options.side_continuation == SideContinuation::OldSiteCFirst,
            summit_checkpoint: options.summit_checkpoint,
            summit_intro: options.summit_intro,
            summit_third_room: options.summit_third_room,
            story_content: options
                .story
                .map(sdl_frontend::SceneContent::Prologue)
                .or_else(|| options.city_story.map(sdl_frontend::SceneContent::Campfire))
                .or_else(|| {
                    options
                        .old_site_story
                        .map(sdl_frontend::SceneContent::OldSite)
                })
                .or(options.resort_intro.map(sdl_frontend::SceneContent::Resort))
                .or(options.ridge_story.map(sdl_frontend::SceneContent::Ridge))
                .or(options
                    .mirror_intro
                    .map(sdl_frontend::SceneContent::MirrorTemple))
                .or(options
                    .epilogue_intro
                    .map(sdl_frontend::SceneContent::Epilogue))
                .or(options
                    .farewell_intro
                    .map(sdl_frontend::SceneContent::Farewell)),
        },
        |name| {
            let level = map
                .root
                .children
                .iter()
                .filter(|n| n.name == "levels")
                .flat_map(|n| &n.children)
                .find(|n| {
                    n.name == "level" && n.attributes.iter().any(|(key, value)| {
                        *key == "name"
                            && matches!(value, strawberry_parity::map::Value::Text(s) if s == name)
                    })
                })
                .ok_or("room artwork not found")?;
            strawberry_parity::terrain::RoomTiles::background(level).map_err(|e| e.to_string())
        },
        || {
            let mut viewport = if options.core_closed {
                RoomRun::load_core_closed_unknown(map, room, actor)
            } else {
                RoomRun::load(map, room, actor)
            }
            .map_err(|e| e.to_string())?;
            viewport.enable_buffered_jump();
            if options.epilogue_intro.is_some() {
                viewport
                    .enable_epilogue_intro(map)
                    .map_err(|e| e.to_string())?;
            }
            if options.ordinary_dash {
                viewport.enable_ordinary_dash();
                viewport.enable_timed_side_handoffs();
                if matches!(
                    options.side_continuation,
                    SideContinuation::TempleBFirstRed | SideContinuation::TempleBRedReturn
                ) {
                    viewport
                        .enable_temple_b_first_red(map)
                        .map_err(|e| e.to_string())?;
                }
                if matches!(
                    options.side_continuation,
                    SideContinuation::ResortCNorth | SideContinuation::ResortCFirstShelf
                ) {
                    viewport
                        .mount_resort_c_preview_dust(map)
                        .map_err(|e| e.to_string())?;
                }
                if options.resort_intro.is_some() {
                    viewport
                        .enable_resort_locks(map)
                        .map_err(|e| e.to_string())?;
                }
                if options.dream_dash {
                    viewport.enable_dream_dash(map).map_err(|e| e.to_string())?;
                } else if options.dormant_dreams {
                    viewport
                        .enable_dormant_dream_blocks(map)
                        .map_err(|e| e.to_string())?;
                }
                if options.old_site_story.is_some() {
                    viewport
                        .enable_old_site_story(map)
                        .map_err(|e| e.to_string())?;
                }
                if options.old_site_wake {
                    viewport.enable_old_site_wake();
                }
                if options.mirror_intro.is_some() && !viewport.enable_mirror_entrance(map) {
                    return Err("unsupported Mirror Temple entrance".into());
                }
                viewport
                    .enable_city_ending(map)
                    .map_err(|e| e.to_string())?;
                viewport
                    .enable_spike_respawn(map)
                    .map_err(|e| e.to_string())?;
                viewport
                    .enable_floor_springs(map)
                    .map_err(|e| e.to_string())?;
                viewport.enable_zip_movers(map).map_err(|e| e.to_string())?;
                viewport
                    .enable_crumble_blocks(map)
                    .map_err(|e| e.to_string())?;
                viewport
                    .enable_falling_blocks(map)
                    .map_err(|e| e.to_string())?;
                viewport
                    .enable_dash_blocks(map)
                    .map_err(|e| e.to_string())?;
                match options.reflection {
                    Some(ReflectionPreview::OpeningRoom) => viewport
                        .enable_reflection_swim(map)
                        .map_err(|e| e.to_string())?,
                    Some(ReflectionPreview::Onward) => viewport
                        .enable_reflection_onward_preview(map)
                        .map_err(|e| e.to_string())?,
                    None => {}
                }
                viewport
                    .enable_dash_refills(map)
                    .map_err(|e| e.to_string())?;
            } else {
                viewport.enable_fall_lifecycle(map);
            }
            if options.ridge_first_continuation.is_some() {
                viewport
                    .enable_ridge_first_camera(map)
                    .map_err(|e| e.to_string())?;
            }
            if options.farewell_intro.is_some() {
                viewport
                    .enable_farewell_intro(map)
                    .map_err(|e| e.to_string())?;
            }
            if viewport.has_fall_lifecycle() {
                viewport
                    .enable_bridge_collapse()
                    .map_err(|e| e.to_string())?;
            }
            if let Some(path) = &reflection_path {
                path.set(ReflectionOnwardPath::Opening);
            }
            Ok(viewport)
        },
        |room, side| {
            if options.follow {
                let side_destination = if options.side_continuation == SideContinuation::None {
                    None
                } else {
                    let Some(name) = options.side_continuation.destination(&room.name, side) else {
                        return Ok(None);
                    };
                    Some(name)
                };
                let reflection_step = if let Some(path) = &reflection_path {
                    match path.get().next(room, side) {
                        Some((name, state)) => Some((path, name, state)),
                        None => return Ok(None),
                    }
                } else {
                    None
                };
                let mut next = room.enter_side_room(map, side).map_err(|e| e.to_string())?;
                if side_destination.is_some_and(|name| next.name != name) {
                    return Err(match options.side_continuation {
                        SideContinuation::RidgeBOnward => {
                            "unsupported Golden Ridge B receiving room"
                        }
                        SideContinuation::CityBFirst | SideContinuation::CityBSecond => {
                            "unsupported Forsaken City B receiving room"
                        }
                        SideContinuation::CoreAFirst | SideContinuation::CoreAOnwardClosed => {
                            "unsupported Core A receiving room"
                        }
                        SideContinuation::CoreBFirst => "unsupported Core B receiving room",
                        SideContinuation::ResortCNorth | SideContinuation::ResortCFirstShelf => {
                            "unsupported Resort C receiving room"
                        }
                        SideContinuation::ResortBRight => "unsupported Resort B receiving room",
                        SideContinuation::ResortBFirst
                        | SideContinuation::RidgeCFirst
                        | SideContinuation::OldSiteCFirst
                        | SideContinuation::TempleBFirstRed
                        | SideContinuation::TempleBRedReturn
                        | SideContinuation::None => unreachable!(),
                    }
                    .into());
                }
                if matches!(
                    options.side_continuation,
                    SideContinuation::ResortCNorth | SideContinuation::ResortCFirstShelf
                ) {
                    next.mount_resort_c_preview_dust(map)
                        .map_err(|e| e.to_string())?;
                    if options.side_continuation == SideContinuation::ResortCFirstShelf {
                        next.mount_resort_c_first_shelf(map)
                            .map_err(|e| e.to_string())?;
                    }
                }
                if options.side_continuation == SideContinuation::CoreBFirst {
                    next.mount_core_b_closed_preview(map)
                        .map_err(|e| e.to_string())?;
                }
                if options.side_continuation == SideContinuation::CoreAOnwardClosed
                    && side_destination == Some("lvl_02")
                {
                    next.mount_core_a_onward_closed_preview(map)
                        .map_err(|e| e.to_string())?;
                }
                if reflection_step.is_some_and(|(_, name, _)| next.name != name) {
                    return Err("unsupported Reflection receiving room".into());
                }
                if options.ordinary_dash {
                    next.enable_city_ending(map).map_err(|e| e.to_string())?;
                    next.enable_spike_respawn(map).map_err(|e| e.to_string())?;
                    if options.lateral_retry_preview {
                        next.stage_lateral_retry_target(map);
                    }
                    next.enable_floor_springs(map).map_err(|e| e.to_string())?;
                    next.enable_zip_movers(map).map_err(|e| e.to_string())?;
                    next.enable_crumble_blocks(map).map_err(|e| e.to_string())?;
                }
                if next.has_fall_lifecycle() {
                    next.enable_bridge_collapse().map_err(|e| e.to_string())?;
                }
                if let Some((path, _, state)) = reflection_step {
                    path.set(state);
                }
                Ok(Some(next))
            } else {
                Ok(None)
            }
        },
    )
}

fn run() -> Result<ExitCode, String> {
    let mut args = env::args_os().skip(1);
    let command = args.next();
    match command.as_deref().and_then(|s| s.to_str()) {
        Some("-h" | "--help") => {
            println!("Usage: strawberry-parity compare <reference.tsv> <candidate.tsv>\n       strawberry-parity map-info <map.bin>");
            println!("{ROOM_USAGE}");
            println!("{}", ROOM_USAGE.replace("replay-room", "replay-buffered"));
            println!("{}", ROOM_USAGE.replace("replay-room", "replay-route"));
            println!("{}", ROOM_USAGE.replace("replay-room", "replay-climb"));
            println!("{}", ROOM_USAGE.replace("replay-room", "replay-story"));
            println!(
                "{} <bridge-durations.txt>",
                ROOM_USAGE.replace("replay-room", "replay-collapse")
            );
            println!(
                "{} <bridge-durations.txt>",
                ROOM_USAGE.replace("replay-room", "replay-lifecycle")
            );
            #[cfg(all(feature = "sdl2", target_os = "linux"))]
            {
                println!("usage: strawberry-parity play-room {PLAY_USAGE}");
                println!("usage: strawberry-parity play-room <map.bin> lvl_00 spawn 0 --ordinary-dash --reflection-swim");
                println!("usage: strawberry-parity {REFLECTION_ONWARD_USAGE}");
                println!("usage: strawberry-parity {RIDGE_FIRST_PAGE_USAGE}");
                println!("{CORE_A_APPROACH_USAGE}");
                println!("usage: strawberry-parity play-core-session-preview <content-dir> <standard|invincible>");
                println!("usage: strawberry-parity play-core-closed-preview <content-dir>");
                println!("usage: strawberry-parity play-old-site-heart-preview <content-dir> {GRAB_MODE_USAGE}");
                println!("usage: strawberry-parity play-route {PLAY_USAGE}{LATERAL_RETRY_USAGE}");
                println!("usage: strawberry-parity {SIDE_PREVIEW_USAGE} {GRAB_MODE_USAGE}");
                println!("usage: strawberry-parity {CAMPAIGN_USAGE} {GRAB_MODE_USAGE}");
                for chapter in PreviewChapter::ALL.into_iter().chain([
                    PreviewChapter::Epilogue,
                    PreviewChapter::Farewell,
                    PreviewChapter::SummitCheckpoint,
                    PreviewChapter::SummitIntro,
                ]) {
                    println!(
                        "usage: strawberry-parity {} <content-dir> {GRAB_MODE_USAGE}{}",
                        chapter.command(),
                        chapter.third_room_usage()
                    );
                }
            }
            return Ok(ExitCode::SUCCESS);
        }
        Some("replay-room") => return replay_room(args, ReplayKind::Room),
        Some("replay-buffered") => return replay_room(args, ReplayKind::Buffered),
        Some("replay-route") => return replay_room(args, ReplayKind::Route),
        Some("replay-climb") => return replay_room(args, ReplayKind::Climb),
        Some("replay-story") => return replay_room(args, ReplayKind::Story),
        Some("replay-collapse") => return replay_room(args, ReplayKind::Collapse),
        Some("replay-lifecycle") => return replay_room(args, ReplayKind::Lifecycle),
        #[cfg(all(feature = "sdl2", target_os = "linux"))]
        Some("play-room") => return play_room(args, false),
        #[cfg(all(feature = "sdl2", target_os = "linux"))]
        Some("play-route") => return play_room(args, true),
        #[cfg(all(feature = "sdl2", target_os = "linux"))]
        Some("play-side-preview") => return play_side_preview(args),
        #[cfg(all(feature = "sdl2", target_os = "linux"))]
        Some("play-prologue-preview") => {
            return play_chapter_preview(args, PreviewChapter::Prologue)
        }
        #[cfg(all(feature = "sdl2", target_os = "linux"))]
        Some("play-city-preview") => {
            return play_chapter_preview(args, PreviewChapter::ForsakenCity)
        }
        #[cfg(all(feature = "sdl2", target_os = "linux"))]
        Some("play-campaign-preview") => return play_campaign(args),
        #[cfg(all(feature = "sdl2", target_os = "linux"))]
        Some("play-reflection-onward-preview") => return play_reflection_onward_preview(args),
        #[cfg(all(feature = "sdl2", target_os = "linux"))]
        Some("play-core-approach-preview") => return play_core_approach_preview(args),
        #[cfg(all(feature = "sdl2", target_os = "linux"))]
        Some("play-core-closed-preview") => return play_core_closed_preview(args),
        #[cfg(all(feature = "sdl2", target_os = "linux"))]
        Some("play-core-session-preview") => return play_core_session_preview(args),
        #[cfg(all(feature = "sdl2", target_os = "linux"))]
        Some("play-old-site-heart-preview") => return play_old_site_heart_preview(args),
        #[cfg(all(feature = "sdl2", target_os = "linux"))]
        Some("play-old-site-preview") => {
            return play_chapter_preview(args, PreviewChapter::OldSite)
        }
        #[cfg(all(feature = "sdl2", target_os = "linux"))]
        Some("play-resort-preview") => {
            return play_chapter_preview(args, PreviewChapter::CelestialResort)
        }
        #[cfg(all(feature = "sdl2", target_os = "linux"))]
        Some("play-ridge-first-page-preview") => return play_ridge_first_page_preview(args),
        #[cfg(all(feature = "sdl2", target_os = "linux"))]
        Some("play-ridge-preview") => {
            return play_chapter_preview(args, PreviewChapter::GoldenRidge)
        }
        #[cfg(all(feature = "sdl2", target_os = "linux"))]
        Some("play-mirror-temple-preview") => {
            return play_chapter_preview(args, PreviewChapter::MirrorTemple)
        }
        #[cfg(all(feature = "sdl2", target_os = "linux"))]
        Some("play-farewell-preview") => {
            return play_chapter_preview(args, PreviewChapter::Farewell)
        }
        #[cfg(all(feature = "sdl2", target_os = "linux"))]
        Some("play-farewell-opening-camera-preview") => {
            return play_chapter_preview(args, PreviewChapter::FarewellOpeningCamera)
        }
        #[cfg(all(feature = "sdl2", target_os = "linux"))]
        Some("play-epilogue-preview") => {
            return play_chapter_preview(args, PreviewChapter::Epilogue)
        }
        #[cfg(all(feature = "sdl2", target_os = "linux"))]
        Some("play-summit-checkpoint-preview") => {
            return play_chapter_preview(args, PreviewChapter::SummitCheckpoint)
        }
        #[cfg(all(feature = "sdl2", target_os = "linux"))]
        Some("play-summit-intro-preview") => {
            return play_chapter_preview(args, PreviewChapter::SummitIntro)
        }
        Some("map-info") => {
            let (Some(path), None) = (args.next(), args.next()) else {
                return Err("usage: strawberry-parity map-info <map.bin>".into());
            };
            let data = read_limit(
                Path::new(&path),
                strawberry_parity::map::MAX_MAP_BYTES,
                "map",
            )?;
            let map = strawberry_parity::map::decode(&data).map_err(|e| e.to_string())?;
            let rooms = map
                .root
                .children
                .iter()
                .filter(|n| n.name == "levels")
                .flat_map(|levels| &levels.children)
                .filter(|n| n.name == "level")
                .count();
            println!(
                "{}: {} room records ({})",
                map.name.escape_default(),
                rooms,
                map.root.name.escape_default()
            );
            return Ok(ExitCode::SUCCESS);
        }
        Some("compare") => {}
        _ => return Err("unknown command (see --help)".into()),
    }
    let (Some(reference), Some(candidate), None) = (args.next(), args.next(), args.next()) else {
        return Err("usage: strawberry-parity compare <reference.tsv> <candidate.tsv>".into());
    };
    let r = strawberry_parity::open_trace(Path::new(&reference))
        .map_err(|e| format!("opening reference: {e}"))?;
    let c = strawberry_parity::open_trace(Path::new(&candidate))
        .map_err(|e| format!("opening candidate: {e}"))?;
    let result = strawberry_parity::compare(r, c)?;
    let evidence = if result.synthetic {
        "synthetic fixture"
    } else {
        "supplied vanilla/Rust traces"
    };
    if let Some(first) = result.first_difference {
        println!(
            "{evidence}: {} of {} frames differ; first mismatch: {first}",
            result.changed_frames, result.frames
        );
        Ok(ExitCode::from(1))
    } else {
        println!("{evidence}: {} frames match", result.frames);
        Ok(ExitCode::SUCCESS)
    }
}

fn main() -> ExitCode {
    run().unwrap_or_else(|e| {
        eprintln!("{e}");
        ExitCode::from(2)
    })
}

#[cfg(all(test, feature = "sdl2", target_os = "linux"))]
mod side_preview_tests {
    use super::*;
    use std::{borrow::Cow, ffi::OsStr};
    use strawberry_parity::map::{Map, Node, Value};

    #[test]
    fn temple_b_return_selector_is_mutually_exclusive_and_room_scoped() {
        let options = |chapter, side, flags: &[&str]| {
            let selection = SidePreview::parse(OsStr::new(chapter), OsStr::new(side)).unwrap();
            side_preview_options(
                selection,
                &mut flags.iter().copied().map(std::ffi::OsString::from),
            )
        };
        let flag = "--temple-b-red-return";
        let hold = "--temple-b-first-red";
        let new = options("5", "B", &[flag]).unwrap();
        let old = options("5", "B", &[hold]).unwrap();
        assert_eq!(new.side_continuation, SideContinuation::TempleBRedReturn);
        assert_eq!(old.side_continuation, SideContinuation::TempleBFirstRed);
        assert!(new.ordinary_dash && !new.follow && !new.campaign);
        assert!(qualify_side_actor_entry(&new, "5H-MirrorTemple", "lvl_a-00").is_ok());
        assert!(qualify_side_actor_entry(&new, "5H-MirrorTemple", "lvl_a-01").is_err());
        assert!(options("5", "C", &[flag]).is_err());
        assert!(options("4", "B", &[flag]).is_err());
        for flags in [
            [flag, flag],
            [flag, hold],
            [hold, flag],
            [flag, "--city-c-actors"],
        ] {
            assert!(options("5", "B", &flags).is_err());
        }
    }

    #[test]
    fn side_selection_uses_a_bounded_chapter_and_file_prefix() {
        for chapter in ["1", "2", "3", "4", "5", "6", "7", "9"] {
            for (side, file_mode) in [("B", 'H'), ("c", 'X')] {
                let plan = SidePreview::parse(OsStr::new(chapter), OsStr::new(side)).unwrap();
                assert!(plan.matches_file(Path::new(&format!("{chapter}{file_mode}-fixture.bin"))));
                assert!(!plan.matches_file(Path::new(&format!("{chapter}{file_mode}-.bin"))));
                assert!(!plan.matches_file(Path::new(&format!("{chapter}{file_mode}-fixture.txt"))));
                assert!(!plan.matches_file(Path::new(&format!("{chapter}-fixture.bin"))));
            }
        }
        for chapter in ["", "0", "8", "10", "../1", "01"] {
            assert!(SidePreview::parse(OsStr::new(chapter), OsStr::new("B")).is_none());
        }
        for side in ["", "A", "H", "X", "side-c", "../C"] {
            assert!(SidePreview::parse(OsStr::new("1"), OsStr::new(side)).is_none());
        }
    }

    #[test]
    fn side_actor_mount_is_narrow_explicit_and_never_follows_or_credits() {
        let options = |chapter, side, flags: &[&str]| {
            let selection = SidePreview::parse(OsStr::new(chapter), OsStr::new(side)).unwrap();
            side_preview_options(
                selection,
                &mut flags.iter().copied().map(std::ffi::OsString::from),
            )
        };
        let staged = options("1", "C", &[]).unwrap();
        assert!(!staged.ordinary_dash && !staged.follow && !staged.campaign);
        assert!(options("1", "C", &["--grab-mode", "hold"]).is_ok());

        let flags = ["--city-c-actors", "--grab-mode", "toggle"];
        let mounted = options("1", "c", &flags).unwrap();
        assert!(mounted.ordinary_dash && !mounted.follow && !mounted.campaign);
        assert!(matches!(mounted.grab_mode, sdl_frontend::GrabMode::Toggle));
        assert!(options("1", "C", &["--grab-mode", "hold", "--city-c-actors"]).is_ok());

        for (chapter, side) in [("1", "B"), ("2", "C"), ("9", "C")] {
            assert!(options(chapter, side, &["--city-c-actors"]).is_err());
            assert!(options(chapter, side, &[]).is_ok());
        }
        for flags in [
            &["--city-c-actors", "--city-c-actors"][..],
            &["--grab-mode"][..],
            &["--grab-mode", "odd"][..],
            &["--grab-mode", "hold", "--grab-mode", "toggle"][..],
            &["--ordinary-dash"][..],
            &["--city-c-actors", "--follow"][..],
        ] {
            assert!(options("1", "C", flags).is_err());
        }

        assert!(qualify_side_actor_entry(&mounted, "1X-ForsakenCity", "lvl_00").is_ok());
        assert!(qualify_side_actor_entry(&mounted, "1X-fixture", "lvl_00").is_err());
        assert!(qualify_side_actor_entry(&mounted, "1X-ForsakenCity", "lvl_01").is_err());
        assert!(qualify_side_actor_entry(&staged, "1X-fixture", "lvl_01").is_ok());
    }

    #[test]
    fn city_b_onward_requires_an_opt_in_exact_entry_and_one_up_seam() {
        use strawberry_parity::room_run::SideExit;
        let options = |chapter, side, flags: &[&str]| {
            let selection = SidePreview::parse(OsStr::new(chapter), OsStr::new(side)).unwrap();
            side_preview_options(
                selection,
                &mut flags.iter().copied().map(std::ffi::OsString::from),
            )
        };
        let plain = options("1", "B", &[]).unwrap();
        assert_eq!(plain.side_continuation, SideContinuation::None);
        assert!(!plain.follow && !plain.ordinary_dash && !plain.campaign);
        let mode = options("1", "b", &["--city-b-onward", "--grab-mode", "hold"]).unwrap();
        assert_eq!(mode.side_continuation, SideContinuation::CityBFirst);
        assert!(mode.follow && mode.ordinary_dash && !mode.campaign);
        assert!(qualify_side_actor_entry(&mode, "1H-ForsakenCity", "lvl_00").is_ok());
        for (map, room) in [
            ("1H-ForsakenCity", "lvl_01"),
            ("1H-Other", "lvl_00"),
            ("1X-ForsakenCity", "lvl_00"),
        ] {
            assert!(qualify_side_actor_entry(&mode, map, room).is_err());
        }
        for side in [
            SideExit::Right,
            SideExit::Left,
            SideExit::Up,
            SideExit::Down,
        ] {
            assert_eq!(
                mode.side_continuation.destination("lvl_00", side),
                (side == SideExit::Up).then_some("lvl_01")
            );
            assert_eq!(mode.side_continuation.destination("lvl_01", side), None);
        }
        for (c, s) in [("1", "C"), ("2", "B"), ("4", "B")] {
            assert!(options(c, s, &["--city-b-onward"]).is_err());
        }
        for flags in [
            &["--city-b-onward", "--city-b-onward"][..],
            &["--city-b-onward", "--city-c-actors"][..],
            &["--city-b-onward", "--ridge-b-onward"][..],
            &["--city-b-onward", "--follow"][..],
        ] {
            assert!(options("1", "B", flags).is_err());
        }
        let start = |players| {
            let mut first = level("lvl_00", true);
            first.children[0].children.truncate(players);
            Map {
                name: "1H-ForsakenCity",
                root: node("root", vec![node("levels", vec![first])]),
            }
        };
        assert!(qualify_city_b_start(&start(0), "lvl_00").is_err());
        assert!(qualify_city_b_start(&start(1), "lvl_00").is_ok());
        assert!(qualify_city_b_start(&start(2), "lvl_00").is_err());
    }

    #[test]
    fn ridge_b_onward_is_opt_in_and_confines_both_east_seams() {
        use strawberry_parity::room_run::SideExit;
        let options = |chapter, side, flags: &[&str]| {
            let selection = SidePreview::parse(OsStr::new(chapter), OsStr::new(side)).unwrap();
            side_preview_options(
                selection,
                &mut flags.iter().copied().map(std::ffi::OsString::from),
            )
        };
        let plain = options("4", "B", &[]).unwrap();
        assert_eq!(plain.side_continuation, SideContinuation::None);
        assert!(!plain.follow && !plain.ordinary_dash);
        let mode = options("4", "b", &["--ridge-b-onward", "--grab-mode", "hold"]).unwrap();
        assert_eq!(mode.side_continuation, SideContinuation::RidgeBOnward);
        assert!(mode.follow && mode.ordinary_dash && !mode.campaign);
        assert!(qualify_side_actor_entry(&mode, "4H-GoldenRidge", "lvl_a-00").is_ok());
        assert!(qualify_side_actor_entry(&mode, "4H-GoldenRidge", "lvl_a-01").is_err());
        assert!(qualify_side_actor_entry(&mode, "4H-GoldenRidge", "lvl_a-02").is_err());
        assert!(qualify_side_actor_entry(&mode, "4X-GoldenRidge", "lvl_a-00").is_err());
        for side in [
            SideExit::Right,
            SideExit::Left,
            SideExit::Up,
            SideExit::Down,
        ] {
            assert_eq!(
                mode.side_continuation.destination("lvl_a-00", side),
                (side == SideExit::Right).then_some("lvl_a-01")
            );
            assert_eq!(
                mode.side_continuation.destination("lvl_a-01", side),
                (side == SideExit::Right).then_some("lvl_a-02")
            );
            assert_eq!(mode.side_continuation.destination("lvl_a-02", side), None);
            assert_eq!(mode.side_continuation.destination("lvl_a-03", side), None);
        }
        for (c, s) in [("4", "C"), ("1", "C"), ("1", "B"), ("5", "B")] {
            assert!(options(c, s, &["--ridge-b-onward"]).is_err());
        }
        for flags in [
            &["--ridge-b-onward", "--ridge-b-onward"][..],
            &["--ridge-b-onward", "--city-c-actors"][..],
            &["--ridge-b-onward", "--follow"][..],
        ] {
            assert!(options("4", "B", flags).is_err());
        }
    }

    #[test]
    fn ridge_b_start_rejects_reversed_mismatched_and_extra_spawns() {
        let map = |players: usize, reversed| {
            let mut first = level("lvl_a-00", true);
            let entities = &mut first.children[0].children;
            match players {
                1 => {
                    entities.pop();
                }
                2 => {}
                3 => {
                    let mut third = node("player", vec![]);
                    third.attributes = vec![("x", Value::Int(76)), ("y", Value::Int(90))];
                    entities.push(third);
                }
                _ => panic!("test input"),
            }
            if reversed {
                entities.swap(0, 1);
            }
            Map {
                name: "4H-GoldenRidge",
                root: node("root", vec![node("levels", vec![first])]),
            }
        };
        let correct = map(2, false);
        let (room, start) = side_preview_spawn(&correct).unwrap();
        assert!(qualify_ridge_b_west_start(&correct, room, start).is_ok());
        for bad in [map(2, true), map(3, false), map(1, false)] {
            let (room, start) = side_preview_spawn(&bad).unwrap();
            assert!(qualify_ridge_b_west_start(&bad, room, start).is_err());
        }
    }

    #[test]
    fn separate_side_continuations_only_receive_their_owned_directions_and_rooms() {
        use strawberry_parity::room_run::SideExit::{Down, Left, Right, Up};
        let options = |selection, flags: &[&str]| {
            side_preview_options(
                selection,
                &mut flags.iter().copied().map(std::ffi::OsString::from),
            )
        };
        for (selection, wrong, flag, legacy, mode, map, edges) in [
            (
                SidePreview(*b"1H-"),
                SidePreview(*b"1X-"),
                "--city-b-second-up",
                "--city-b-onward",
                SideContinuation::CityBSecond,
                "1H-ForsakenCity",
                &[("lvl_00", Up, "lvl_01"), ("lvl_01", Up, "lvl_02")][..],
            ),
            (
                SidePreview(*b"3H-"),
                SidePreview(*b"3X-"),
                "--resort-b-right-onward",
                "--resort-b-first-crossing",
                SideContinuation::ResortBRight,
                "3H-CelestialResort",
                &[("lvl_00", Right, "lvl_01")][..],
            ),
        ] {
            let got = options(selection, &[flag]).unwrap();
            assert_eq!(got.side_continuation, mode);
            assert!(got.ordinary_dash && got.follow && !got.campaign);
            assert!(qualify_side_actor_entry(&got, map, "lvl_00").is_ok());
            let wrong_room = qualify_side_actor_entry(&got, map, "lvl_01").unwrap_err();
            assert!(wrong_room.starts_with(flag), "{wrong_room}");
            assert!(qualify_side_actor_entry(&got, "wrong", "lvl_00").is_err());
            for flags in [
                [flag, flag],
                [flag, legacy],
                [legacy, flag],
                [flag, "--follow"],
            ] {
                assert!(options(selection, &flags).is_err());
            }
            assert!(options(wrong, &[flag]).is_err());
            for room in ["lvl_00", "lvl_01", "lvl_02", "lvl_03", "lvl_other"] {
                for side in [Up, Down, Left, Right] {
                    let want = edges.iter().find_map(|&(source, direction, dest)| {
                        (room == source && side == direction).then_some(dest)
                    });
                    assert_eq!(mode.destination(room, side), want);
                }
            }
        }
    }

    #[test]
    fn resort_b_first_crossing_is_bounded_and_opt_in() {
        use strawberry_parity::room_run::SideExit;
        let options = |chapter, side, flags: &[&str]| {
            let selection = SidePreview::parse(OsStr::new(chapter), OsStr::new(side)).unwrap();
            side_preview_options(
                selection,
                &mut flags.iter().copied().map(std::ffi::OsString::from),
            )
        };
        let flag = "--resort-b-first-crossing";
        let plain = options("3", "B", &[]).unwrap();
        assert_eq!(plain.side_continuation, SideContinuation::None);
        assert!(!plain.ordinary_dash && !plain.follow && !plain.campaign);
        let mode = options("3", "B", &[flag]).unwrap();
        assert_eq!(mode.side_continuation, SideContinuation::ResortBFirst);
        assert!(mode.ordinary_dash && !mode.follow && !mode.campaign);
        assert!(qualify_side_actor_entry(&mode, "3H-CelestialResort", "lvl_00").is_ok());
        assert!(qualify_side_actor_entry(&mode, "3H-CelestialResort", "lvl_01").is_err());
        assert!(qualify_side_actor_entry(&mode, "3X-CelestialResort", "lvl_00").is_err());
        for side in [
            SideExit::Right,
            SideExit::Left,
            SideExit::Up,
            SideExit::Down,
        ] {
            assert!(mode.side_continuation.destination("lvl_00", side).is_none());
        }
        for (chapter, side) in [("3", "C"), ("2", "B"), ("5", "B"), ("9", "B")] {
            assert!(options(chapter, side, &[flag]).is_err());
        }
        assert!(options("3", "B", &[flag, flag]).is_err());
        assert!(options("3", "B", &[flag, "--follow"]).is_err());
    }

    #[test]
    fn resort_c_north_follows_only_the_first_earned_up_exit() {
        use strawberry_parity::room_run::SideExit;
        let options = |chapter, side, flags: &[&str]| {
            let selection = SidePreview::parse(OsStr::new(chapter), OsStr::new(side)).unwrap();
            side_preview_options(
                selection,
                &mut flags.iter().copied().map(std::ffi::OsString::from),
            )
        };
        let flag = "--resort-c-north";
        let plain = options("3", "C", &[]).unwrap();
        assert_eq!(plain.side_continuation, SideContinuation::None);
        assert!(!plain.ordinary_dash && !plain.follow && !plain.campaign);
        let mode = options("3", "C", &[flag]).unwrap();
        assert_eq!(mode.side_continuation, SideContinuation::ResortCNorth);
        assert!(mode.ordinary_dash && mode.follow && !mode.campaign);
        assert!(mode.resort_intro.is_none());
        assert!(qualify_side_actor_entry(&mode, "3X-CelestialResort", "lvl_00").is_ok());
        assert!(qualify_side_actor_entry(&mode, "3H-CelestialResort", "lvl_00").is_err());
        assert!(qualify_side_actor_entry(&mode, "3X-CelestialResort", "lvl_01").is_err());
        assert!(qualify_resort_c_north(&[0; 20_917], [-40, 16]).is_err());
        for selection in [("3", "B"), ("4", "C"), ("2", "C")] {
            assert!(options(selection.0, selection.1, &[flag]).is_err());
        }
        assert!(options("3", "C", &[flag, flag]).is_err());
        assert!(options("3", "C", &[flag, "--follow"]).is_err());
        let shelf = "--resort-c-first-sinking-shelf";
        let mode = options("3", "C", &[shelf]).unwrap();
        assert_eq!(mode.side_continuation, SideContinuation::ResortCFirstShelf);
        assert!(mode.ordinary_dash && mode.follow && !mode.campaign);
        assert!(mode.resort_intro.is_none());
        assert!(qualify_side_actor_entry(&mode, "3X-CelestialResort", "lvl_00").is_ok());
        assert!(qualify_side_actor_entry(&mode, "3X-CelestialResort", "lvl_01").is_err());
        assert!(mode
            .side_continuation
            .destination("lvl_01", SideExit::Up)
            .is_none());
        assert_eq!(
            mode.side_continuation.destination("lvl_00", SideExit::Up),
            Some("lvl_01")
        );
        assert!(options("3", "C", &[shelf, shelf]).is_err());
        assert!(options("3", "C", &[flag, shelf]).is_err());
        assert!(options("3", "C", &[shelf, flag]).is_err());
        assert!(options("3", "B", &[shelf]).is_err());
        assert!(options("4", "C", &[shelf]).is_err());

        for side in [
            SideExit::Left,
            SideExit::Right,
            SideExit::Up,
            SideExit::Down,
        ] {
            assert_eq!(
                mode.side_continuation.destination("lvl_00", side),
                (side == SideExit::Up).then_some("lvl_01"),
            );
            assert_eq!(mode.side_continuation.destination("lvl_01", side), None);
        }
    }

    #[test]
    fn ridge_c_first_booster_is_bounded_and_opt_in() {
        use strawberry_parity::room_run::SideExit;
        let options = |chapter, side, flags: &[&str]| {
            let selection = SidePreview::parse(OsStr::new(chapter), OsStr::new(side)).unwrap();
            side_preview_options(
                selection,
                &mut flags.iter().copied().map(std::ffi::OsString::from),
            )
        };
        let flag = "--ridge-c-first-booster";
        let plain = options("4", "C", &[]).unwrap();
        assert_eq!(plain.side_continuation, SideContinuation::None);
        assert!(!plain.ordinary_dash && !plain.follow && !plain.campaign);
        let mode = options("4", "C", &[flag]).unwrap();
        assert_eq!(mode.side_continuation, SideContinuation::RidgeCFirst);
        assert!(mode.ordinary_dash && !mode.follow && !mode.campaign);
        assert!(qualify_side_actor_entry(&mode, "4X-GoldenRidge", "lvl_00").is_ok());
        assert!(qualify_side_actor_entry(&mode, "4X-GoldenRidge", "lvl_01").is_err());
        assert!(qualify_side_actor_entry(&mode, "4H-GoldenRidge", "lvl_00").is_err());
        assert!(qualify_ridge_c_first(&[0; 18_778], [-400, -16]).is_err());
        for side in [
            SideExit::Right,
            SideExit::Left,
            SideExit::Up,
            SideExit::Down,
        ] {
            assert!(mode.side_continuation.destination("lvl_00", side).is_none());
        }
        for (chapter, side) in [("4", "B"), ("5", "C"), ("1", "C"), ("9", "B")] {
            assert!(options(chapter, side, &[flag]).is_err());
        }
        assert!(options("4", "C", &[flag, flag]).is_err());
        assert!(options("4", "C", &[flag, "--follow"]).is_err());
    }

    #[test]
    fn core_a_approach_allows_only_the_first_right_handoff() {
        use strawberry_parity::room_run::SideExit;
        let mode = SideContinuation::CoreAFirst;
        let onward = SideContinuation::CoreAOnwardClosed;
        for side in [
            SideExit::Right,
            SideExit::Left,
            SideExit::Up,
            SideExit::Down,
        ] {
            assert_eq!(
                mode.destination(CORE_A_APPROACH_ROOM, side),
                (side == SideExit::Right).then_some("lvl_01")
            );
            assert_eq!(mode.destination("lvl_01", side), None);
            assert_eq!(mode.destination("lvl_02", side), None);
            assert_eq!(
                onward.destination("lvl_00", side),
                mode.destination("lvl_00", side)
            );
            assert_eq!(
                onward.destination("lvl_01", side),
                (side == SideExit::Right).then_some("lvl_02")
            );
            assert_eq!(onward.destination("lvl_02", side), None);
        }
    }

    #[test]
    fn core_a_approach_requires_the_local_map_and_qualified_arguments() {
        let map = Map {
            name: "9-Core",
            root: node("root", vec![]),
        };
        assert_eq!(
            core_a_approach_start(b"wrong map", &map),
            Err(CORE_A_APPROACH_ERROR.into())
        );
        for args in [
            &[][..],
            &["/unused", "--follow"],
            &["/unused", "--core-b-onward"],
            &["/unused", "--onward-closed", "--follow"],
            &["/unused", "--onward-closed", "--onward-closed"],
        ] {
            assert_eq!(
                play_core_approach_preview(args.iter().map(std::ffi::OsString::from)),
                Err(CORE_A_APPROACH_USAGE.into())
            );
        }
    }

    #[test]
    fn core_b_onward_restricts_command_and_room_direction() {
        use strawberry_parity::room_run::SideExit;
        let options = |chapter, side, flags: &[&str]| {
            let selection = SidePreview::parse(OsStr::new(chapter), OsStr::new(side)).unwrap();
            side_preview_options(
                selection,
                &mut flags.iter().copied().map(std::ffi::OsString::from),
            )
        };
        let plain = options("9", "B", &[]).unwrap();
        assert_eq!(plain.side_continuation, SideContinuation::None);
        assert!(!plain.follow && !plain.ordinary_dash);
        let mode = options("9", "B", &["--core-b-onward"]).unwrap();
        assert_eq!(mode.side_continuation, SideContinuation::CoreBFirst);
        assert!(mode.follow && mode.ordinary_dash && !mode.campaign);
        assert!(qualify_side_actor_entry(&mode, "9H-Core", "lvl_00").is_ok());
        assert!(qualify_side_actor_entry(&mode, "9H-Core", "lvl_01").is_err());
        assert!(qualify_side_actor_entry(&mode, "9X-Core", "lvl_00").is_err());
        for side in [
            SideExit::Right,
            SideExit::Left,
            SideExit::Up,
            SideExit::Down,
        ] {
            assert_eq!(
                mode.side_continuation.destination("lvl_00", side),
                (side == SideExit::Right).then_some("lvl_01")
            );
            assert!(mode.side_continuation.destination("lvl_01", side).is_none());
        }
        for (c, s) in [("9", "C"), ("1", "B"), ("4", "B")] {
            assert!(options(c, s, &["--core-b-onward"]).is_err());
        }
        for bad in [
            &["--core-b-onward", "--core-b-onward"][..],
            &["--core-b-onward", "--ridge-b-onward"][..],
            &["--core-b-onward", "--follow"][..],
        ] {
            assert!(options("9", "B", bad).is_err());
        }
    }

    #[test]
    fn core_b_opening_rejects_unknown_content_before_play() {
        let generic = Map {
            name: "9H-Core",
            root: node("root", vec![]),
        };
        assert!(qualify_core_b_opening(b"wrong map", &generic, "lvl_00").is_err());
    }

    fn node<'a>(name: &'a str, children: Vec<Node<'a>>) -> Node<'a> {
        Node {
            name,
            attributes: vec![],
            children,
        }
    }

    fn level(name: &str, player: bool) -> Node<'_> {
        let mut children = vec![];
        if player {
            let mut first = node("player", vec![]);
            first.attributes = vec![("x", Value::Int(12)), ("y", Value::Int(20))];
            let mut second = node("player", vec![]);
            second.attributes = vec![("x", Value::Int(52)), ("y", Value::Int(60))];
            children.push(node("entities", vec![first, second]));
        }
        let mut room = node("level", children);
        room.attributes = vec![
            ("name", Value::Text(Cow::Borrowed(name))),
            ("x", Value::Int(100)),
            ("y", Value::Int(200)),
            ("width", Value::Int(320)),
            ("height", Value::Int(180)),
        ];
        room
    }

    #[test]
    fn side_geometry_entry_uses_first_authored_room_and_spawn() {
        let map = Map {
            name: "3X-fixture",
            root: node(
                "root",
                vec![node(
                    "levels",
                    vec![
                        level("empty", false),
                        level("first", true),
                        level("later", true),
                    ],
                )],
            ),
        };
        assert_eq!(side_preview_spawn(&map).unwrap(), ("first", [112, 220]));
    }

    #[test]
    fn side_geometry_entry_rejects_missing_or_ambiguous_starts() {
        let map = |groups| Map {
            name: "1H-fixture",
            root: node("root", groups),
        };
        assert!(side_preview_spawn(&map(vec![])).is_err());
        assert!(
            side_preview_spawn(&map(vec![node("levels", vec![level("empty", false)])])).is_err()
        );
        assert!(side_preview_spawn(&map(vec![
            node("levels", vec![level("first", true)]),
            node("levels", vec![])
        ]))
        .is_err());
        assert!(side_preview_spawn(&map(vec![node(
            "levels",
            vec![level("same", true), level("same", false)]
        )]))
        .is_err());
        let mut invalid = level("invalid", true);
        invalid.attributes.retain(|(key, _)| *key != "x");
        assert!(side_preview_spawn(&map(vec![node(
            "levels",
            vec![invalid, level("later", true)]
        )]))
        .is_err());
    }
}

#[cfg(all(test, feature = "sdl2", target_os = "linux"))]
mod chapter_preview_arguments {
    use super::*;

    #[test]
    fn third_room_is_explicit_and_summit_only() {
        let flags = |chapter, tokens: &[&str]| {
            chapter_preview_flags(tokens.iter().map(std::ffi::OsString::from), chapter)
                .map(|(_, third)| third)
        };
        for chapter in [
            PreviewChapter::SummitCheckpoint,
            PreviewChapter::SummitIntro,
        ] {
            assert_eq!(flags(chapter, &[]), Some(false));
            assert_eq!(flags(chapter, &["--grab-mode", "invert"]), Some(false));
            for args in [
                &["--third-room"][..],
                &["--third-room", "--grab-mode", "toggle"],
                &["--grab-mode", "hold", "--third-room"],
            ] {
                assert_eq!(flags(chapter, args), Some(true));
            }
            for args in [
                &["--third-room", "true"][..],
                &["--third-room", "--third-room"],
                &["--grab-mode"],
                &["--grab-mode", "invalid"],
                &["--grab-mode", "hold", "--grab-mode", "toggle"],
            ] {
                assert_eq!(flags(chapter, args), None);
            }
        }
        for chapter in PreviewChapter::ALL
            .into_iter()
            .chain([PreviewChapter::Epilogue, PreviewChapter::Farewell])
        {
            assert_eq!(flags(chapter, &["--third-room"]), None);
            assert_eq!(flags(chapter, &["--grab-mode", "toggle"]), Some(false));
        }
    }
}
