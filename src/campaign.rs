//! Minimal, versioned progress for the campaign preview. It never writes
//! Celeste's own save files or treats the debug preview as a complete campaign.

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::{fd::AsRawFd, raw::c_int},
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

const MAGIC: &str = "strawberry-campaign-preview-v1";
const LEDGER_MAGIC: &str = "strawberry-campaign-preview-v2";
// Includes the longest valid v2 record. A read of one more byte detects
// oversize input rather than accepting a truncated prefix.
const MAX_SAVE_BYTES: u64 = 128;
pub(crate) const PLAYABLE_CHAPTERS: usize = 6;
const MAX_CLEARED_CHAPTERS: u8 = 5;
static TEMP_ID: AtomicU64 = AtomicU64::new(0);

/// Completed previews form a prefix of the campaign. The value also identifies
/// the next preview to open, rather than marking any unsupported area complete.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct CampaignProgress {
    completed: u8,
    hearts: PreviewHeartLedger,
}

/// The four characterized preview A-side sources, not a complete list of
/// original collectibles. Parsing identities does not prove acquisition.
#[derive(Clone, Copy)]
enum PreviewHeartKey {
    OldSite,
    CelestialResort,
    GoldenRidge,
    MirrorTemple,
}

impl PreviewHeartKey {
    const ORDERED: [(Self, &'static str); 4] = [
        (Self::OldSite, "old-site-a"),
        (Self::CelestialResort, "celestial-resort-a"),
        (Self::GoldenRidge, "golden-ridge-a"),
        (Self::MirrorTemple, "mirror-temple-a"),
    ];

    fn bit(self) -> u8 {
        match self {
            Self::OldSite => 1,
            Self::CelestialResort => 2,
            Self::GoldenRidge => 4,
            Self::MirrorTemple => 8,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct PreviewHeartLedger(u8);

impl PreviewHeartLedger {
    fn decode(tokens: &str) -> Option<Self> {
        let mut ledger = Self::default();
        let mut previous = 0;
        for token in tokens.split(',') {
            let bit = PreviewHeartKey::ORDERED
                .into_iter()
                .find(|&(_, name)| name == token)?
                .0
                .bit();
            // The on-disk list has a single order and never repeats a key.
            if bit <= previous {
                return None;
            }
            ledger.0 |= bit;
            previous = bit;
        }
        Some(ledger)
    }

    fn count(self) -> u32 {
        self.0.count_ones()
    }

    fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    fn write(self, out: &mut impl Write) -> io::Result<()> {
        let mut delim = "hearts=";
        for (key, name) in PreviewHeartKey::ORDERED {
            if self.0 & key.bit() != 0 {
                write!(out, "{delim}{name}")?;
                delim = ",";
            }
        }
        writeln!(out)
    }
}

fn validate_path(path: &Path) -> io::Result<()> {
    if path.extension().and_then(|ext| ext.to_str()) != Some("strawberry") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a .strawberry preview save",
        ));
    }
    match fs::symlink_metadata(path) {
        Ok(meta) if !meta.file_type().is_file() => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "refusing to overwrite a non-regular preview save",
        )),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

// The campaign preview is Linux-only. Lock the already opened parent
// directory rather than leaving a sidecar lock file next to the save.
fn lock_save_dir(path: &Path) -> io::Result<File> {
    extern "C" {
        fn flock(fd: c_int, operation: c_int) -> c_int;
    }
    const LOCK_EX: c_int = 2;
    let dir = File::open(path)?;
    loop {
        // dir owns this descriptor until the transaction returns.
        if unsafe { flock(dir.as_raw_fd(), LOCK_EX) } == 0 {
            return Ok(dir);
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

impl CampaignProgress {
    pub(crate) fn load(path: &Path) -> io::Result<Self> {
        Ok(Self::read_checkpoint(path)?.unwrap_or_default())
    }

    fn read_checkpoint(path: &Path) -> io::Result<Option<Self>> {
        validate_path(path)?;
        let file = match File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let mut bytes = String::new();
        file.take(MAX_SAVE_BYTES + 1).read_to_string(&mut bytes)?;
        Self::decode(&bytes).map(Some)
    }

    fn decode(save: &str) -> io::Result<Self> {
        let invalid = || {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid Strawberry preview save",
            )
        };
        if save.len() as u64 > MAX_SAVE_BYTES {
            return Err(invalid());
        }
        let (body, has_ledger) = if let Some(body) = save.strip_prefix(MAGIC) {
            (body, false)
        } else {
            (save.strip_prefix(LEDGER_MAGIC).ok_or_else(invalid)?, true)
        };
        let body = body
            .strip_prefix("\ncomplete=")
            .and_then(|s| s.strip_suffix('\n'))
            .ok_or_else(invalid)?;
        let (clear_prefix, hearts) = if has_ledger {
            let (clear_prefix, keys) = body.split_once("\nhearts=").ok_or_else(invalid)?;
            (
                clear_prefix,
                PreviewHeartLedger::decode(keys).ok_or_else(invalid)?,
            )
        } else {
            (body, PreviewHeartLedger::default())
        };
        let [digit] = clear_prefix.as_bytes() else {
            return Err(invalid());
        };
        let completed = digit
            .checked_sub(b'0')
            .filter(|&n| n <= MAX_CLEARED_CHAPTERS)
            .ok_or_else(invalid)?;
        Ok(Self { completed, hearts })
    }

    fn merge(self, existing: Self) -> Self {
        Self {
            completed: self.completed.max(existing.completed),
            hearts: self.hearts.union(existing.hearts),
        }
    }

    fn write(self, out: &mut impl Write) -> io::Result<()> {
        if self.hearts.count() == 0 {
            writeln!(out, "{MAGIC}\ncomplete={}", self.completed)
        } else {
            writeln!(out, "{LEDGER_MAGIC}\ncomplete={}", self.completed)?;
            self.hearts.write(out)
        }
    }

    pub(crate) fn next(self) -> Option<u8> {
        (usize::from(self.completed) < PLAYABLE_CHAPTERS).then_some(self.completed)
    }

    /// Advance only to the adjacent, already unlocked preview.
    pub(crate) fn after(self, chapter: u8) -> Option<u8> {
        chapter.checked_add(1).filter(|&next| {
            usize::from(next) < PLAYABLE_CHAPTERS && next <= self.unlocked_through()
        })
    }

    pub(crate) fn unlocked_through(self) -> u8 {
        self.completed
    }

    /// Recording a replay, out-of-order clear, or arrival-only preview cannot advance this save.
    pub(crate) fn record(&mut self, chapter: u8) -> bool {
        if self.completed != chapter || chapter >= MAX_CLEARED_CHAPTERS {
            return false;
        }
        self.completed += 1;
        true
    }

    pub(crate) fn save(self, path: &Path) -> io::Result<()> {
        validate_path(path)?;
        let dir = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let locked_dir = lock_save_dir(dir)?;
        // Read under the same lock as replacement: two preview windows must not
        // both approve their writes against the same earlier checkpoint.
        let existing = Self::read_checkpoint(path)?;
        let merged = self.merge(existing.unwrap_or_default());
        // Keep a valid checkpoint intact when the merge adds nothing. An
        // absent file is still created, even for default progress.
        if existing == Some(merged) {
            // An earlier attempt may have renamed successfully but failed
            // to sync the directory. A retry must still make it durable.
            return locked_dir.sync_all();
        }
        let dest = path.file_name().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected a Strawberry preview save file",
            )
        })?;
        let mut suffix = std::ffi::OsString::from(".");
        suffix.push(dest);
        suffix.push(format!(
            ".{}-{}.tmp",
            std::process::id(),
            TEMP_ID.fetch_add(1, Ordering::Relaxed)
        ));
        let temp = dir.join(suffix);
        let mut f = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temp)?;
        let update = (|| {
            merged.write(&mut f)?;
            f.sync_all()?;
            drop(f);
            // Recheck the staged replacement's destination while cooperating
            // preview writes remain serialized under the directory lock.
            validate_path(path)?;
            fs::rename(&temp, path)?;
            locked_dir.sync_all()
        })();
        if update.is_err() {
            let _ = fs::remove_file(temp);
        }
        update
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ChapterCursor {
    selected: u8,
    last: u8,
}

impl ChapterCursor {
    pub(crate) fn new(progress: CampaignProgress) -> Self {
        let last = progress.unlocked_through().min(PLAYABLE_CHAPTERS as u8 - 1);
        Self {
            selected: last,
            last,
        }
    }

    pub(crate) fn nudge(&mut self, step: i32) {
        self.selected =
            (i32::from(self.selected) + step).rem_euclid(i32::from(self.last) + 1) as u8;
    }

    pub(crate) fn selected(self) -> u8 {
        self.selected
    }

    pub(crate) fn unlocked(self, chapter: u8) -> bool {
        chapter <= self.last
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sequence_does_not_skip_or_recount_a_chapter() {
        let mut p = CampaignProgress::default();
        assert_eq!(p.next(), Some(0));
        assert!(!p.record(1));
        assert_eq!(p.after(0), None);
        assert!(p.record(0));
        assert_eq!(p.after(0), Some(1));
        assert_eq!(p.after(1), None);
        assert!(!p.record(0));
        assert!(p.record(1));
        assert!(p.record(2));
        assert_eq!(p.next(), Some(3));
        assert!(p.record(3));
        assert_eq!(p.next(), Some(4));
        assert_eq!(p.unlocked_through(), 4);
        assert!(p.record(4));
        assert_eq!(p.next(), Some(5));
        assert!(!p.record(4));
        assert!(!p.record(5));
    }

    #[test]
    fn chapter_cursor_wraps_only_through_unlocked_previews() {
        let mut progress = CampaignProgress::default();
        let mut cursor = ChapterCursor::new(progress);
        cursor.nudge(1);
        assert_eq!(cursor.selected(), 0);
        assert!(!cursor.unlocked(1));
        progress.record(0);
        let mut cursor = ChapterCursor::new(progress);
        assert_eq!(cursor.selected(), 1);
        cursor.nudge(1);
        assert_eq!(cursor.selected(), 0);
        cursor.nudge(-1);
        assert_eq!(cursor.selected(), 1);
        assert!(!cursor.unlocked(2));
    }

    #[test]
    fn ridge_clear_unlocks_temple_without_recording_a_temple_clear() {
        let mut progress =
            CampaignProgress::decode("strawberry-campaign-preview-v1\ncomplete=4\n").unwrap();
        let mut cursor = ChapterCursor::new(progress);
        assert!(cursor.unlocked(4));
        assert_eq!(cursor.selected(), 4);
        cursor.nudge(1);
        assert_eq!(cursor.selected(), 0);
        assert_eq!(progress.next(), Some(4));
        assert_eq!(progress.after(3), Some(4));
        assert!(progress.record(4));
        assert_eq!(progress.next(), Some(5));
        assert_eq!(progress.after(4), Some(5));
        assert_eq!(progress.after(5), None);
        assert!(!progress.record(5));
        let mut cursor = ChapterCursor::new(progress);
        assert_eq!(cursor.selected(), 5);
        assert!(cursor.unlocked(5));
        assert!(!cursor.unlocked(6));
        cursor.nudge(1);
        assert_eq!(cursor.selected(), 0);
        assert_eq!(progress.after(u8::MAX), None);
    }

    #[test]
    fn round_trips_and_rejects_non_preview_saves() {
        let dir = std::env::temp_dir().join(format!(
            "strawberry-save-test-{}-{}",
            std::process::id(),
            TEMP_ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        let file = dir.join("test.strawberry");
        let mut p = CampaignProgress::load(&file).unwrap();
        p.record(0);
        p.save(&file).unwrap();
        assert_eq!(CampaignProgress::load(&file).unwrap(), p);
        let stale = p;
        for chapter in 1..5 {
            assert!(p.record(chapter));
        }
        p.save(&file).unwrap();
        stale.save(&file).unwrap();
        assert_eq!(CampaignProgress::load(&file).unwrap(), p);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        for bad in [
            "<SaveData/>",
            "strawberry-campaign-preview-v2\ncomplete=2\n",
            "strawberry-campaign-preview-v1\ncomplete=6\n",
            "strawberry-campaign-preview-v1\ncomplete=3\nextra",
        ] {
            fs::write(&file, bad).unwrap();
            assert_eq!(
                CampaignProgress::load(&file).unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
        }
        fs::remove_dir_all(dir).unwrap();
    }
    struct TestDir(std::path::PathBuf);

    impl TestDir {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "strawberry-ledger-test-{}-{}",
                std::process::id(),
                TEMP_ID.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn file(&self, name: &str) -> std::path::PathBuf {
            self.0.join(format!("{name}.strawberry"))
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn synthetic_progress(completed: u8, keys: &str) -> CampaignProgress {
        CampaignProgress::decode(&format!(
            "{LEDGER_MAGIC}\ncomplete={completed}\nhearts={keys}\n"
        ))
        .unwrap()
    }

    #[test]
    fn legacy_bytes_and_file_profiles_remain_independent_of_ledger() {
        let dir = TestDir::new();
        let zero = dir.file("zero");
        let five = dir.file("five");
        let ledger = dir.file("ledger");
        let bytes = |n| format!("{MAGIC}\ncomplete={n}\n");
        CampaignProgress::load(&zero).unwrap().save(&zero).unwrap();
        assert_eq!(fs::read_to_string(&zero).unwrap(), bytes(0));
        fs::write(&five, bytes(5)).unwrap();
        let completed = CampaignProgress::load(&five).unwrap();
        assert_eq!(completed.hearts.count(), 0);
        completed.save(&five).unwrap();
        assert_eq!(fs::read_to_string(&five).unwrap(), bytes(5));

        let all = "old-site-a,celestial-resort-a,golden-ridge-a,mirror-temple-a";
        let expected = format!("{LEDGER_MAGIC}\ncomplete=0\nhearts={all}\n");
        assert!(expected.len() as u64 <= MAX_SAVE_BYTES);
        synthetic_progress(0, all).save(&ledger).unwrap();
        assert_eq!(fs::read_to_string(&ledger).unwrap(), expected);
        let reloaded = CampaignProgress::load(&ledger).unwrap();
        assert_eq!(reloaded.hearts.count(), 4);
        // A clear-only snapshot created before the v2 write must not
        // downgrade the save or reset its independent ledger.
        let mut stale_v1 = CampaignProgress::load(&zero).unwrap();
        assert!(stale_v1.record(0));
        stale_v1.save(&ledger).unwrap();
        assert_eq!(
            CampaignProgress::load(&ledger).unwrap(),
            synthetic_progress(1, all)
        );
        assert_eq!(CampaignProgress::load(&zero).unwrap().hearts.count(), 0);
        assert_eq!(CampaignProgress::load(&five).unwrap().hearts.count(), 0);
    }

    #[test]
    fn already_saved_progress_keeps_the_existing_checkpoint_file() {
        use std::os::unix::fs::MetadataExt;

        let dir = TestDir::new();
        let file = dir.file("unchanged");
        let snapshot = |path: &Path| {
            let metadata = fs::metadata(path).unwrap();
            (
                metadata.dev(),
                metadata.ino(),
                metadata.modified().unwrap(),
                fs::read(path).unwrap(),
            )
        };

        // A missing file and a saved default have the same decoded progress
        // but only the missing file needs to be created.
        let empty = CampaignProgress::load(&file).unwrap();
        assert!(!file.exists());
        empty.save(&file).unwrap();
        let initial = snapshot(&file);
        assert_eq!(initial.3, format!("{MAGIC}\ncomplete=0\n").as_bytes());
        empty.save(&file).unwrap();
        assert_eq!(snapshot(&file), initial);

        let recorded = synthetic_progress(2, "old-site-a,golden-ridge-a");
        recorded.save(&file).unwrap();
        assert_eq!(CampaignProgress::load(&file).unwrap(), recorded);
        let covered = snapshot(&file);
        assert_ne!(covered.3, initial.3);
        recorded.save(&file).unwrap();
        synthetic_progress(2, "old-site-a").save(&file).unwrap();
        synthetic_progress(1, "golden-ridge-a").save(&file).unwrap();
        assert_eq!(snapshot(&file), covered);

        // A new heart at the same prefix, or a new clear with no hearts in
        // that writer's snapshot, still changes the persisted result.
        synthetic_progress(2, "mirror-temple-a")
            .save(&file)
            .unwrap();
        let all = "old-site-a,golden-ridge-a,mirror-temple-a";
        assert_eq!(
            CampaignProgress::load(&file).unwrap(),
            synthetic_progress(2, all)
        );
        let next = CampaignProgress::decode(&format!("{MAGIC}\ncomplete=3\n")).unwrap();
        next.save(&file).unwrap();
        assert_eq!(
            CampaignProgress::load(&file).unwrap(),
            synthetic_progress(3, all)
        );
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
    }

    #[test]
    fn v2_parser_rejects_malformed_and_oversize_without_overwriting() {
        let dir = TestDir::new();
        let file = dir.file("invalid");
        let template = |keys| format!("{LEDGER_MAGIC}\ncomplete=2\nhearts={keys}\n");
        for bad in [
            template(""),
            template("old-site-a,old-site-a"),
            template("golden-ridge-a,old-site-a"),
            template("old-site-c"),
            template("old-site-a,summit-a"),
            template(" old-site-a"),
            template("old-site-a,"),
            template("old-site-a\nhearts=mirror-temple-a"),
            format!("{LEDGER_MAGIC}\ncomplete=6\nhearts=old-site-a\n"),
            format!("{LEDGER_MAGIC}\ncomplete=2\nhearts=old-site-a"),
            format!("{MAGIC}\ncomplete=2\nhearts=old-site-a\n"),
            format!("{}{}", template("old-site-a"), " ".repeat(128)),
        ] {
            fs::write(&file, &bad).unwrap();
            assert_eq!(
                CampaignProgress::load(&file).unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
            assert_eq!(
                CampaignProgress::default().save(&file).unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
            assert_eq!(fs::read_to_string(&file).unwrap(), bad);
        }
        let bytes = [0xff, 0x80];
        fs::write(&file, bytes).unwrap();
        assert_eq!(
            CampaignProgress::default().save(&file).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(fs::read(&file).unwrap(), bytes);
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
    }

    #[test]
    fn crossed_and_concurrent_writes_union_ledger_and_keep_max_clear() {
        use std::{
            sync::{Arc, Barrier},
            thread,
        };

        let dir = TestDir::new();
        let file = dir.file("concurrent");
        let earlier_progress = synthetic_progress(2, "old-site-a");
        let later_progress = synthetic_progress(5, "golden-ridge-a");
        let overlap = synthetic_progress(3, "old-site-a,mirror-temple-a");
        let expected = synthetic_progress(5, "old-site-a,golden-ridge-a,mirror-temple-a");
        // Test specifically the stale snapshot with a lower clear whose
        // independent collectible must not be dropped.
        later_progress.save(&file).unwrap();
        earlier_progress.save(&file).unwrap();
        let merged = CampaignProgress::load(&file).unwrap();
        assert_eq!(merged, synthetic_progress(5, "old-site-a,golden-ridge-a"));
        let original = fs::read(&file).unwrap();
        earlier_progress.save(&file).unwrap();
        assert_eq!(fs::read(&file).unwrap(), original);

        fs::remove_file(&file).unwrap();
        let start = Arc::new(Barrier::new(3));
        let workers: Vec<_> = [earlier_progress, later_progress, overlap]
            .into_iter()
            .map(|writer| {
                let (start, path) = (Arc::clone(&start), file.clone());
                thread::spawn(move || {
                    start.wait();
                    writer.save(&path).unwrap();
                })
            })
            .collect();
        for worker in workers {
            worker.join().unwrap();
        }
        let actual = CampaignProgress::load(&file).unwrap();
        assert_eq!(actual, expected);
        assert_eq!(actual.hearts.count(), 3);
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
    }

    #[test]
    fn symlink_or_directory_save_targets_are_rejected_without_replacement() {
        use std::os::unix::fs::symlink;

        let dir = TestDir::new();
        let destination = dir.file("link");
        let target = dir.file("target");
        let directory = dir.file("directory");
        let original = format!("{MAGIC}\ncomplete=1\n");
        fs::write(&target, &original).unwrap();
        symlink(&target, &destination).unwrap();
        fs::create_dir(&directory).unwrap();
        for path in [&destination, &directory] {
            assert_eq!(
                CampaignProgress::load(path).unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
            assert_eq!(
                synthetic_progress(3, "mirror-temple-a")
                    .save(path)
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::InvalidInput
            );
        }
        assert!(fs::symlink_metadata(&destination)
            .unwrap()
            .file_type()
            .is_symlink());
        assert!(directory.is_dir());
        assert_eq!(fs::read_to_string(&target).unwrap(), original);
    }

    #[test]
    fn a_waiting_writer_reads_the_newer_checkpoint_under_the_save_lock() {
        use std::{sync::mpsc, thread, time::Duration};

        let dir = std::env::temp_dir().join(format!(
            "strawberry-save-lock-test-{}-{}",
            std::process::id(),
            TEMP_ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        let file = dir.join("progress.strawberry");
        let old = synthetic_progress(2, "old-site-a");
        let latest = synthetic_progress(5, "golden-ridge-a");
        old.save(&file).unwrap();

        let lock = lock_save_dir(&dir).unwrap();
        let (ready_tx, ready_rx) = mpsc::channel();
        let (finished_tx, finished_rx) = mpsc::channel();
        let stale_path = file.clone();
        let waiting = thread::spawn(move || {
            ready_tx.send(()).unwrap();
            finished_tx.send(old.save(&stale_path)).unwrap();
        });
        ready_rx.recv().unwrap();
        let before = finished_rx.recv_timeout(Duration::from_millis(40));
        let mut staged = Vec::new();
        latest.write(&mut staged).unwrap();
        fs::write(&file, staged).unwrap();
        drop(lock);
        let blocked = match before {
            Err(mpsc::RecvTimeoutError::Timeout) => {
                finished_rx
                    .recv_timeout(Duration::from_secs(2))
                    .unwrap()
                    .unwrap();
                true
            }
            Ok(result) => {
                result.unwrap();
                false
            }
            Err(other) => panic!("save writer failed before releasing the lock: {other}"),
        };
        waiting.join().unwrap();
        assert!(blocked);
        assert_eq!(
            CampaignProgress::load(&file).unwrap(),
            synthetic_progress(5, "old-site-a,golden-ridge-a")
        );
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }
}
