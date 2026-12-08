//! Minimal, versioned progress for the campaign preview. It never writes
//! Celeste's own save files or treats the debug preview as a complete campaign.

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

const MAGIC: &str = "strawberry-campaign-preview-v1";
pub(crate) const PLAYABLE_CHAPTERS: usize = 6;
const MAX_CLEARED_CHAPTERS: u8 = 5;
static TEMP_ID: AtomicU64 = AtomicU64::new(0);

/// Completed previews form a prefix of the campaign. The value also identifies
/// the next preview to open, rather than marking any unsupported area complete.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct CampaignProgress {
    completed: u8,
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

impl CampaignProgress {
    pub(crate) fn load(path: &Path) -> io::Result<Self> {
        validate_path(path)?;
        let file = match File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(error),
        };
        let mut bytes = String::new();
        file.take(81).read_to_string(&mut bytes)?;
        Self::decode(&bytes)
    }

    fn decode(save: &str) -> io::Result<Self> {
        let invalid = || {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid Strawberry preview save",
            )
        };
        let body = save
            .strip_prefix(MAGIC)
            .and_then(|s| s.strip_prefix("\ncomplete="))
            .and_then(|s| s.strip_suffix('\n'))
            .ok_or_else(invalid)?;
        let [digit] = body.as_bytes() else {
            return Err(invalid());
        };
        let count = digit
            .checked_sub(b'0')
            .filter(|&n| n <= MAX_CLEARED_CHAPTERS)
            .ok_or_else(invalid)?;
        Ok(Self { completed: count })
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
        // Preserve a newer checkpoint when a stale preview window is closed.
        if Self::load(path)?.completed > self.completed {
            return Ok(());
        }
        let dir = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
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
            writeln!(f, "{MAGIC}\ncomplete={}", self.completed)?;
            f.sync_all()?;
            drop(f);
            fs::rename(&temp, path)?;
            File::open(dir)?.sync_all()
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
}
