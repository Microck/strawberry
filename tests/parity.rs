use std::{io::Cursor, path::PathBuf, process::Command};
use strawberry_parity::compare;

const SAME: &str = include_str!("fixtures/same.tsv");
const CHANGED: &str = include_str!("fixtures/changed.tsv");

fn cmp(a: &str, b: &str) -> Result<strawberry_parity::Comparison, String> {
    compare(Cursor::new(a), Cursor::new(b))
}

#[test]
fn matching_synthetic_frames_are_not_real_parity_evidence() {
    let r = cmp(SAME, SAME).unwrap();
    assert!(r.synthetic);
    assert_eq!((r.frames, r.changed_frames), (2, 0));
}

#[test]
fn single_bit_drift_is_an_exact_mismatch() {
    let r = cmp(SAME, CHANGED).unwrap();
    assert_eq!((r.frames, r.changed_frames), (2, 1));
    assert_eq!(
        r.first_difference.as_deref(),
        Some("frame 1: x: 3f800000 != 3f800001")
    );
}

#[test]
fn truncated_and_trailing_traces_cannot_pass() {
    let truncated = SAME.lines().take(2).collect::<Vec<_>>().join("\n") + "\n";
    assert!(cmp(SAME, &truncated).unwrap_err().contains("truncated"));
    assert!(cmp(SAME, &format!("{SAME}\n"))
        .unwrap_err()
        .contains("final"));
    assert!(cmp(CHANGED, &format!("{SAME}\n")).is_err());
    assert!(cmp(SAME, SAME.trim_end()).is_err());
}

#[test]
fn differing_valid_lengths_are_drift() {
    let shorter = SAME
        .lines()
        .take(2)
        .collect::<Vec<_>>()
        .join("\n")
        .replacen("fixture-movement\t2", "fixture-movement\t1", 1)
        + "\n";
    assert_eq!(cmp(SAME, &shorter).unwrap().changed_frames, 1);
    assert_eq!(
        cmp(&shorter, SAME).unwrap().first_difference.unwrap(),
        "frame 1: reference ended early"
    );
}

#[test]
fn source_and_scenario_are_checked() {
    assert!(cmp(SAME, &SAME.replace("fixture-movement", "unrelated")).is_err());
    assert!(cmp(SAME, &SAME.replace("synthetic", "rust")).is_err());
    assert!(
        !cmp(
            &SAME.replace("synthetic", "vanilla"),
            &SAME.replace("synthetic", "rust")
        )
        .unwrap()
        .synthetic
    );
}

#[test]
fn invalid_pixels_and_gaps_are_rejected() {
    assert!(cmp(SAME, &SAME.replace("3f800000", "7fc00000")).is_err());
    assert!(cmp(SAME, &SAME.replace("\n1\t", "\n2\t")).is_err());
    assert!(cmp(SAME, &SAME.replace("fixture-room", &"x".repeat(9000))).is_err());
}

#[test]
fn binary_exit_codes_separate_match_drift_and_usage() {
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let run = |right: &str| {
        Command::new(env!("CARGO_BIN_EXE_strawberry-parity"))
            .arg("compare")
            .arg(fixture.join("same.tsv"))
            .arg(fixture.join(right))
            .output()
            .unwrap()
    };
    let equal = run("same.tsv");
    assert_eq!(equal.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&equal.stdout).contains("synthetic fixture"));
    assert_eq!(run("changed.tsv").status.code(), Some(1));
    assert_eq!(run("absent.tsv").status.code(), Some(2));
}

#[test]
fn malformed_trace_exits_two_with_a_diagnostic_and_no_match() {
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/same.tsv");
    let dir =
        std::env::temp_dir().join(format!("strawberry-malformed-trace-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let malformed = dir.join("malformed.tsv");
    // Hand-written trace with a valid header whose second row is not hex.
    std::fs::write(
        &malformed,
        "strawberry-trace-v1\tsynthetic\t\
         0000000000000000000000000000000000000000000000000000000000000000\t\
         fixture-movement\t2\n\
         0\t0\tfixture-room\t00000000\t00000000\t00000000\t00000000\t0\t-\n\
         1\t1\tfixture-room\tnot-hex!\t00000000\t3f800000\t00000000\t0\t-\n",
    )
    .unwrap();
    let run = |reference: &PathBuf, candidate: &PathBuf| {
        Command::new(env!("CARGO_BIN_EXE_strawberry-parity"))
            .arg("compare")
            .arg(reference)
            .arg(candidate)
            .output()
            .unwrap()
    };
    let outputs = [run(&fixture, &malformed), run(&malformed, &fixture)];
    std::fs::remove_dir_all(&dir).unwrap();
    for output in outputs {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "stderr: {stderr}");
        assert!(!stderr.trim().is_empty());
        assert!(!stdout.contains("match"), "stdout: {stdout}");
    }
}
