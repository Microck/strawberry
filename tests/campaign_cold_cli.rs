#![cfg(all(feature = "sdl2", target_os = "linux"))]

use std::{
    fs,
    path::PathBuf,
    process::{self, Command},
};

struct Fixture(PathBuf);

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn normal_campaign_distinguishes_a_missing_slot_from_a_missing_save_directory() {
    let path = std::env::temp_dir().join(format!("strawberry-cold-campaign-{}", process::id()));
    fs::create_dir(&path).unwrap();
    let dir = Fixture(path);
    let content = dir.0.join("content");
    fs::create_dir_all(content.join("Maps")).unwrap();
    // Independently authored malformed signatures let us identify the loaded
    // chapter through the real CLI without needing media or opening a viewport.
    fs::write(content.join("Maps/0-Intro.bin"), b"\x01?").unwrap();
    fs::write(content.join("Maps/3-CelestialResort.bin"), b"\x03???").unwrap();
    let campaign = |slot: &str| {
        let run = Command::new(env!("CARGO_BIN_EXE_strawberry-parity"))
            .current_dir(&dir.0)
            .arg("play-campaign-preview")
            .arg(&content)
            .arg(slot)
            .output()
            .unwrap();
        assert_eq!(run.status.code(), Some(2));
        String::from_utf8(run.stderr).unwrap()
    };

    let valid = b"strawberry-campaign-preview-v1\ncomplete=3\n";
    let invalid = b"synthetic invalid checkpoint\n";
    fs::write(dir.0.join("valid.strawberry"), valid).unwrap();
    fs::write(dir.0.join("malformed.strawberry"), invalid).unwrap();

    let boot_error = campaign("missing/slot.strawberry");
    assert!(
        boot_error.contains("read preview save: preview save directory does not exist: missing"),
        "{boot_error}"
    );
    let invalid_parent = campaign("valid.strawberry/slot.strawberry");
    assert!(
        invalid_parent.contains("read preview save:"),
        "{invalid_parent}"
    );
    for _ in 0..2 {
        assert!(campaign("new.strawberry").contains("map byte 2: incorrect map signature"));
        assert!(campaign("valid.strawberry").contains("map byte 4: incorrect map signature"));
        assert!(campaign("malformed.strawberry").contains("invalid Strawberry preview save"));
    }
    assert!(!dir.0.join("missing").exists());
    assert!(!dir.0.join("new.strawberry").exists());
    fs::create_dir(dir.0.join("missing")).unwrap();
    assert!(campaign("missing/slot.strawberry").contains("map byte 2: incorrect map signature"));
    assert!(!dir.0.join("missing/slot.strawberry").exists());
    assert_eq!(fs::read(dir.0.join("valid.strawberry")).unwrap(), valid);
    assert_eq!(
        fs::read(dir.0.join("malformed.strawberry")).unwrap(),
        invalid
    );
}
