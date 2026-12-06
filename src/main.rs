use std::{env, path::Path, process::ExitCode};

fn run() -> Result<ExitCode, String> {
    let mut args = env::args_os().skip(1);
    let command = args.next();
    if matches!(
        command.as_deref().and_then(|s| s.to_str()),
        Some("-h" | "--help")
    ) {
        println!("Usage: strawberry-parity compare <reference.tsv> <candidate.tsv>");
        return Ok(ExitCode::SUCCESS);
    }
    let (Some(command), Some(reference), Some(candidate), None) =
        (command, args.next(), args.next(), args.next())
    else {
        return Err("usage: strawberry-parity compare <reference.tsv> <candidate.tsv>".into());
    };
    if command != "compare" {
        return Err("unknown command (see --help)".into());
    }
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
