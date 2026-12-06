use std::{env, fs::File, io::Read, path::Path, process::ExitCode};

fn run() -> Result<ExitCode, String> {
    let mut args = env::args_os().skip(1);
    let command = args.next();
    match command.as_deref().and_then(|s| s.to_str()) {
        Some("-h" | "--help") => {
            println!("Usage: strawberry-parity compare <reference.tsv> <candidate.tsv>\n       strawberry-parity map-info <map.bin>");
            return Ok(ExitCode::SUCCESS);
        }
        Some("map-info") => {
            let (Some(path), None) = (args.next(), args.next()) else {
                return Err("usage: strawberry-parity map-info <map.bin>".into());
            };
            let mut data = Vec::new();
            File::open(path)
                .and_then(|file| {
                    file.take(strawberry_parity::map::MAX_MAP_BYTES as u64 + 1)
                        .read_to_end(&mut data)
                })
                .map_err(|e| format!("reading map: {e}"))?;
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
