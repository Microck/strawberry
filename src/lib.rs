use std::io::{self, BufRead};

pub const MAGIC: &str = "strawberry-trace-v1";
const FIELDS: [&str; 9] = [
    "frame", "input", "room", "x", "y", "vx", "vy", "state", "events",
];
const MAX_LINE: u64 = 8192;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Frame {
    pub tick: u32,
    pub input: u16,
    pub room: String,
    pub motion: [u32; 4],
    pub state: u16,
    pub events: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Run {
    pub source: String,
    pub build: String,
    pub scenario: String,
    pub frame_count: u32,
}

pub struct Trace<R> {
    stream: R,
    pub run: Run,
    next_tick: u32,
    ended: bool,
}

fn token(s: &str, max_len: usize) -> bool {
    !s.is_empty()
        && s.len() <= max_len
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.' | b':' | b'/'))
}

fn digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

fn decimal<T: std::str::FromStr>(s: &str) -> Option<T> {
    if !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()) {
        s.parse().ok()
    } else {
        None
    }
}

fn line(reader: &mut impl BufRead) -> Result<Option<String>, String> {
    let mut text = String::new();
    let size = (&mut *reader)
        .take(MAX_LINE + 1)
        .read_line(&mut text)
        .map_err(|e| e.to_string())?;
    if size as u64 > MAX_LINE {
        return Err("line exceeds 8192 bytes".into());
    }
    if size == 0 {
        return Ok(None);
    }
    if !text.ends_with('\n') {
        return Err("unterminated line".into());
    }
    text.pop();
    if text.ends_with('\r') {
        text.pop();
    }
    Ok(Some(text))
}

use std::io::Read;

impl<R: BufRead> Trace<R> {
    pub fn new(mut stream: R) -> Result<Self, String> {
        let header = line(&mut stream)?.ok_or("missing trace header")?;
        let cols: Vec<_> = header.split('\t').collect();
        let [magic, source, build, scenario, count] = cols.as_slice() else {
            return Err("expected five header columns".into());
        };
        if *magic != MAGIC
            || !matches!(*source, "synthetic" | "vanilla" | "rust")
            || !digest(build)
            || !token(scenario, 128)
        {
            return Err("invalid trace version, source, build digest or scenario".into());
        }
        let count = decimal(count)
            .filter(|n: &u32| *n > 0)
            .ok_or("invalid frame count")?;
        Ok(Self {
            stream,
            run: Run {
                source: (*source).into(),
                build: (*build).into(),
                scenario: (*scenario).into(),
                frame_count: count,
            },
            next_tick: 0,
            ended: false,
        })
    }

    pub fn next_frame(&mut self) -> Result<Option<Frame>, String> {
        if self.ended {
            return Ok(None);
        }
        let row = line(&mut self.stream)?;
        if self.next_tick == self.run.frame_count {
            if row.is_some() {
                return Err("data after declared final frame".into());
            }
            self.ended = true;
            return Ok(None);
        }
        let row = row.ok_or_else(|| format!("truncated trace at frame {}", self.next_tick))?;
        let cols: Vec<_> = row.split('\t').collect();
        let [tick, input, room, x, y, vx, vy, state, events] = cols.as_slice() else {
            return Err(format!("expected nine columns at frame {}", self.next_tick));
        };
        let tick = decimal(tick).ok_or("invalid frame index")?;
        if tick != self.next_tick {
            return Err(format!("expected frame {}, found {tick}", self.next_tick));
        }
        let input = decimal(input).ok_or("invalid input mask")?;
        let state = decimal(state).ok_or("invalid player state")?;
        if !token(room, 128)
            || (*events != "-"
                && (events.len() > 4096 || !events.split(',').all(|e| token(e, 128))))
        {
            return Err(format!("invalid room or event token at frame {tick}"));
        }
        let mut motion = [0; 4];
        for (out, col) in motion.iter_mut().zip([x, y, vx, vy]) {
            if col.len() != 8
                || !col
                    .bytes()
                    .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
            {
                return Err(format!("invalid float bits at frame {tick}"));
            }
            *out = u32::from_str_radix(col, 16).map_err(|e| e.to_string())?;
            if !f32::from_bits(*out).is_finite() {
                return Err(format!("non-finite float at frame {tick}"));
            }
        }
        self.next_tick += 1;
        Ok(Some(Frame {
            tick,
            input,
            room: (*room).into(),
            motion,
            state,
            events: (*events).into(),
        }))
    }
}

impl Frame {
    fn columns(&self) -> [String; 9] {
        let [x, y, vx, vy] = self.motion;
        [
            self.tick.to_string(),
            self.input.to_string(),
            self.room.clone(),
            format!("{x:08x}"),
            format!("{y:08x}"),
            format!("{vx:08x}"),
            format!("{vy:08x}"),
            self.state.to_string(),
            self.events.clone(),
        ]
    }
}

#[derive(Debug)]
pub struct Comparison {
    pub frames: u32,
    pub changed_frames: u32,
    pub first_difference: Option<String>,
    pub synthetic: bool,
}

pub fn compare(reference: impl BufRead, candidate: impl BufRead) -> Result<Comparison, String> {
    let mut left = Trace::new(reference).map_err(|e| format!("reference: {e}"))?;
    let mut right = Trace::new(candidate).map_err(|e| format!("candidate: {e}"))?;
    if left.run.scenario != right.run.scenario {
        return Err("traces are from different scenarios".into());
    }
    let synthetic = match (left.run.source.as_str(), right.run.source.as_str()) {
        ("synthetic", "synthetic") => true,
        ("vanilla", "rust") => false,
        _ => {
            return Err(
                "expected a vanilla reference and Rust candidate, or two synthetic fixtures".into(),
            )
        }
    };
    let mut result = Comparison {
        frames: 0,
        changed_frames: 0,
        first_difference: None,
        synthetic,
    };
    loop {
        let r = left.next_frame().map_err(|e| format!("reference: {e}"))?;
        let c = right.next_frame().map_err(|e| format!("candidate: {e}"))?;
        match (r, c) {
            (Some(r), Some(c)) => {
                result.frames += 1;
                if r != c {
                    result.changed_frames += 1;
                    if result.first_difference.is_none() {
                        let rv = r.columns();
                        let cv = c.columns();
                        let fields: Vec<_> = (0..FIELDS.len())
                            .filter(|&i| rv[i] != cv[i])
                            .map(|i| format!("{}: {} != {}", FIELDS[i], rv[i], cv[i]))
                            .collect();
                        result.first_difference =
                            Some(format!("frame {}: {}", r.tick, fields.join(", ")));
                    }
                }
            }
            (None, None) => break,
            (r, c) => {
                // Both inputs are still validated after the first missing frame.
                result.changed_frames += 1;
                result.first_difference.get_or_insert_with(|| {
                    format!(
                        "frame {}: {} ended early",
                        result.frames,
                        if r.is_none() {
                            "reference"
                        } else {
                            "candidate"
                        }
                    )
                });
                if r.is_some() {
                    result.frames += 1;
                    while left
                        .next_frame()
                        .map_err(|e| format!("reference: {e}"))?
                        .is_some()
                    {
                        result.changed_frames += 1;
                        result.frames += 1;
                    }
                }
                if c.is_some() {
                    result.frames += 1;
                    while right
                        .next_frame()
                        .map_err(|e| format!("candidate: {e}"))?
                        .is_some()
                    {
                        result.changed_frames += 1;
                        result.frames += 1;
                    }
                }
                break;
            }
        }
    }
    Ok(result)
}

pub fn open_trace(path: &std::path::Path) -> io::Result<io::BufReader<std::fs::File>> {
    std::fs::File::open(path).map(io::BufReader::new)
}

pub mod map;
pub mod movement;

pub mod atlas;
mod booster;
pub mod bridge;
pub mod climb;
mod cloud;
pub mod core_b_closed_preview;
pub mod core_heart_gate;
pub mod dialogue;
pub mod font;
pub mod locomotion;
mod phone_scene;
mod pursuit;
mod refill;
mod resort_clutter;
mod resort_lobby;
mod resort_pursuit;
mod resort_roof;
mod ridge_breath;
mod ridge_gate;
mod ridge_gondola;
mod ridge_mover;
pub mod room_collision;
mod room_lock;
pub mod room_run;
pub mod room_strawberry;
pub mod room_summit_intro;
mod room_temple_c10_switch;
pub mod room_water;
mod story;
mod swap_block;
mod switch_gate;
pub mod terrain;
pub mod tileset;
mod travel_platform;
pub mod vertical;
mod wind;

pub mod dash;
mod dream_path;
mod dust_spinner;

pub mod spikes;

mod spring;

pub mod zip_mover;

mod crumble;
mod falling;
