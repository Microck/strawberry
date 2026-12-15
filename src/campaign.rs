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
const SELECTED_MAGIC: &str = "strawberry-campaign-preview-v3\n";
const OLD_SITE_RECORD: &str = "hearts=old-site-a";
// Exact grammar of the opt-in journal, excluding its commit newlines.
const CLEAR_RECORDS: [&str; 5] = [
    "complete=1",
    "complete=2",
    "complete=3",
    "complete=4",
    "complete=5",
];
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

fn save_dir(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

// The campaign preview is Linux-only. Lock the already opened parent
// directory rather than leaving a sidecar lock file next to the save.
fn lock_save_dir(path: &Path) -> io::Result<File> {
    let dir = File::open(path)?;
    lock_dir(&dir)?;
    Ok(dir)
}

fn lock_dir(dir: &File) -> io::Result<()> {
    extern "C" {
        fn flock(fd: c_int, operation: c_int) -> c_int;
    }
    const LOCK_EX: c_int = 2;
    loop {
        // dir owns this descriptor until the transaction returns.
        if unsafe { flock(dir.as_raw_fd(), LOCK_EX) } == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

impl CampaignProgress {
    pub(crate) fn load(path: &Path) -> io::Result<Self> {
        if let Some(checkpoint) = Self::read_checkpoint(path)? {
            return Ok(checkpoint);
        }
        // Opening a fresh slot is read-only, but it still needs somewhere
        // to write its first clear. A missing parent otherwise looks like
        // a missing save file and admits an unsavable campaign.
        let dir = save_dir(path);
        let parent = fs::metadata(dir).map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                io::Error::new(
                    error.kind(),
                    format!("preview save directory does not exist: {}", dir.display()),
                )
            } else {
                error
            }
        })?;
        if !parent.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::NotADirectory,
                format!(
                    "preview save directory is not a directory: {}",
                    dir.display()
                ),
            ));
        }
        Ok(Self::default())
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
        if let Some(body) = save.strip_prefix(SELECTED_MAGIC) {
            return Self::decode_selected(body).ok_or_else(invalid);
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

    // Each newline commits the preceding record. A single proper prefix of
    // an allowed next record is recoverable as the last committed checkpoint.
    // Unknown, repeated or out-of-order records never count as progress.
    fn decode_selected(mut records: &str) -> Option<Self> {
        let mut progress = Self::default();
        while let Some((record, rest)) = records.split_once('\n') {
            if Some(record) == progress.next_clear_record() {
                progress.completed += 1;
            } else if record == OLD_SITE_RECORD && progress.can_commit_old_site() {
                progress.hearts.0 = PreviewHeartKey::OldSite.bit();
            } else {
                return None;
            }
            records = rest;
        }
        if progress.completed == 0 {
            return None; // Initial publication must contain a complete clear.
        }
        if records.is_empty()
            || progress
                .next_clear_record()
                .is_some_and(|r| r.starts_with(records))
            || (progress.can_commit_old_site() && OLD_SITE_RECORD.starts_with(records))
        {
            Some(progress)
        } else {
            None
        }
    }

    fn next_clear_record(self) -> Option<&'static str> {
        if self.hearts.count() != 0 {
            return None;
        }
        CLEAR_RECORDS.get(self.completed as usize).copied()
    }

    fn can_commit_old_site(self) -> bool {
        self.completed == 2 && self.hearts.count() == 0
    }

    fn selected_record(self, next: Self) -> io::Result<&'static str> {
        if self.completed.checked_add(1) == Some(next.completed) && self.hearts == next.hearts {
            self.next_clear_record().ok_or_else(slot_changed)
        } else if self.can_commit_old_site()
            && next.completed == self.completed
            && next.hearts.0 == PreviewHeartKey::OldSite.bit()
        {
            Ok(OLD_SITE_RECORD)
        } else {
            Err(slot_changed())
        }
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
        let dir = save_dir(path);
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
        path.file_name().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected a Strawberry preview save file",
            )
        })?;
        // A valid destination can already use the filesystem's entire
        // filename allowance. Stage beside it with a bounded independent name.
        let temp = dir.join(format!(
            ".strawberry-{}-{}.tmp",
            std::process::id(),
            TEMP_ID.fetch_add(1, Ordering::Relaxed)
        ));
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

/// A freshly selected campaign preview slot, tied to its opened directory and
/// only the checkpoint inodes this invocation successfully publishes.
pub(crate) struct SelectedSlot {
    directory: File,
    parent: std::path::PathBuf,
    name: std::ffi::CString,
    checkpoint: Option<OwnedCheckpoint>,
}

struct OwnedCheckpoint {
    file: File,
    stamp: Stamp,
    bytes: Vec<u8>,
}

#[derive(Debug, Eq, PartialEq)]
struct Stamp {
    dev: u64,
    ino: u64,
    len: u64,
    mtime: (i64, i64),
    ctime: (i64, i64),
}

impl Stamp {
    fn get(file: &File) -> io::Result<Self> {
        use std::os::unix::fs::MetadataExt;
        let m = file.metadata()?;
        if !m.is_file() || m.nlink() != 1 || m.len() > MAX_SAVE_BYTES {
            return Err(slot_changed());
        }
        Ok(Self {
            dev: m.dev(),
            ino: m.ino(),
            len: m.len(),
            mtime: (m.mtime(), m.mtime_nsec()),
            ctime: (m.ctime(), m.ctime_nsec()),
        })
    }
}

fn slot_changed() -> io::Error {
    io::Error::other("selected preview save changed; no Old Site heart saved")
}

fn c_component(s: &std::ffi::OsStr) -> io::Result<std::ffi::CString> {
    use std::os::unix::ffi::OsStrExt;
    std::ffi::CString::new(s.as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid preview save path"))
}

use std::{
    ffi::{c_char, CStr},
    os::fd::FromRawFd,
};

const O_DIRECTORY: c_int = 0o200000;
const O_NOFOLLOW: c_int = 0o400000;
const O_NONBLOCK: c_int = 0o4000;
const O_CLOEXEC: c_int = 0o2000000;
const O_TMPFILE: c_int = 0o20000000 | O_DIRECTORY;
const AT_SYMLINK_FOLLOW: c_int = 0x400;
const O_RDWR: c_int = 2;

extern "C" {
    fn openat(directory: c_int, name: *const c_char, flags: c_int, ...) -> c_int;
    fn linkat(
        old_directory: c_int,
        old_name: *const c_char,
        new_directory: c_int,
        new_name: *const c_char,
        flags: c_int,
    ) -> c_int;

}

fn relative_file(dir: &File, name: &CStr, flags: c_int) -> io::Result<File> {
    let fd = unsafe {
        // Both existing and create-new operations use a descriptor-relative
        // single component. The extra mode is used only when creating.
        openat(
            dir.as_raw_fd(),
            name.as_ptr(),
            flags | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK,
            0o600 as c_int,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn status(result: c_int) -> io::Result<()> {
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

impl OwnedCheckpoint {
    fn snapshot(file: File) -> io::Result<Self> {
        use std::os::unix::fs::FileExt;
        let stamp = Stamp::get(&file)?;
        let mut bytes = vec![0; stamp.len as usize];
        file.read_exact_at(&mut bytes, 0)
            .map_err(|_| slot_changed())?;
        if Stamp::get(&file)? != stamp {
            return Err(slot_changed());
        }
        Ok(Self { file, stamp, bytes })
    }
}

fn open_parent(parent: &Path) -> io::Result<File> {
    use std::path::Component;
    let mut directory = File::open(if parent.is_absolute() { "/" } else { "." })?;
    for part in parent.components() {
        match part {
            Component::RootDir | Component::CurDir => {}
            Component::Normal(name) => {
                directory = relative_file(&directory, &c_component(name)?, O_DIRECTORY)?;
            }
            _ => return Err(slot_changed()),
        }
    }
    Ok(directory)
}

fn same_inode(a: &File, b: &File) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    let (a, b) = (a.metadata()?, b.metadata()?);
    Ok((a.dev(), a.ino()) == (b.dev(), b.ino()))
}

impl SelectedSlot {
    pub(crate) fn fresh(path: &Path) -> io::Result<Self> {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
        if !cfg!(all(target_arch = "x86_64", target_pointer_width = "64")) {
            return Err(io::Error::other(
                "Old Site Save & Quit requires Linux x86-64",
            ));
        }
        let raw_final = path
            .as_os_str()
            .as_bytes()
            .rsplit(|b| *b == b'/')
            .next()
            .map(OsStr::from_bytes);
        let name = path
            .file_name()
            .filter(|&name| {
                Some(name) == raw_final && path.extension().is_some_and(|ext| ext == "strawberry")
            })
            .ok_or_else(|| {
                io::Error::other("expected an initially absent .strawberry preview save")
            })?;
        let parent = path.parent().ok_or_else(slot_changed)?.to_owned();
        let directory = open_parent(&parent)?;
        let slot = Self {
            directory,
            parent,
            name: c_component(name)?,
            checkpoint: None,
        };
        let lock = slot.lock()?;
        slot.verify(&lock)?;
        Ok(slot)
    }

    fn verify_parent(&self, lock: &File) -> io::Result<()> {
        let current = open_parent(&self.parent).map_err(|_| slot_changed())?;
        if same_inode(lock, &current)? {
            Ok(())
        } else {
            Err(slot_changed())
        }
    }

    fn lock(&self) -> io::Result<File> {
        // Reopening "." gets a separate open description; drop unlocks it,
        // without ever following a renamed/symlinked external parent path.
        let lock = relative_file(&self.directory, c".", O_DIRECTORY)?;
        lock_dir(&lock)?;
        Ok(lock)
    }

    fn verify(&self, lock: &File) -> io::Result<()> {
        self.verify_parent(lock)?;
        let found = relative_file(lock, &self.name, 0);
        match (self.checkpoint.as_ref(), found) {
            (None, Err(e)) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            (Some(expected), Ok(file)) => {
                let current = OwnedCheckpoint::snapshot(file)?;
                if current.stamp == expected.stamp
                    && current.bytes == expected.bytes
                    && Stamp::get(&expected.file)? == expected.stamp
                {
                    Ok(())
                } else {
                    Err(slot_changed())
                }
            }
            _ => Err(slot_changed()),
        }
    }

    /// The Old Site viewport can earn only in this invocation's actual
    /// checkpoint after the two ordinary earlier clears.
    pub(crate) fn qualify_old_site(&self, progress: CampaignProgress) -> io::Result<()> {
        let lock = self.lock()?;
        self.verify(&lock)?;
        let bytes = &self.checkpoint.as_ref().ok_or_else(slot_changed)?.bytes;
        let stored =
            CampaignProgress::decode(std::str::from_utf8(bytes).map_err(|_| slot_changed())?)?;
        if stored != progress || stored.completed != 2 || stored.hearts.count() != 0 {
            return Err(slot_changed());
        }
        Ok(())
    }

    pub(crate) fn save_earned_old_site(
        &mut self,
        mut progress: CampaignProgress,
        earned: strawberry_parity::room_run::old_site_registration::Earned,
        run: &strawberry_parity::room_run::old_site_registration::RunSeal,
    ) -> io::Result<()> {
        if !earned.belongs_to(run) {
            return Err(slot_changed());
        }
        self.qualify_old_site(progress)?;
        progress.hearts.0 |= PreviewHeartKey::OldSite.bit();
        self.write(progress)
    }

    pub(crate) fn write(&mut self, progress: CampaignProgress) -> io::Result<()> {
        use std::os::unix::fs::{FileExt, MetadataExt};
        let lock = self.lock()?;
        self.verify(&lock)?;
        let (file, expected) = if let Some(checkpoint) = self.checkpoint.as_ref() {
            let previous = CampaignProgress::decode(
                std::str::from_utf8(&checkpoint.bytes).map_err(|_| slot_changed())?,
            )?;
            let record = previous.selected_record(progress)?.as_bytes();
            let offset = checkpoint.stamp.len;
            if offset + record.len() as u64 + 1 > MAX_SAVE_BYTES {
                return Err(slot_changed());
            }
            let file = checkpoint.file.try_clone()?;
            // Only the retained inode can receive data. No rename can overwrite
            // an unrelated selected name, even if a writer ignores our lock.
            // If that name is moved during the write, the post-check refuses
            // success; a detached original may contain its own new record.
            file.write_all_at(record, offset)?;
            file.sync_all()?;
            self.verify_parent(&lock)?;
            let named = relative_file(&lock, &self.name, 0).map_err(|_| slot_changed())?;
            if !same_inode(&file, &named)? {
                return Err(slot_changed());
            }
            file.write_all_at(b"\n", offset + record.len() as u64)?;
            file.sync_all()?;
            let mut expected = checkpoint.bytes.clone();
            expected.extend_from_slice(record);
            expected.push(b'\n');
            (file, expected)
        } else {
            let record = CampaignProgress::default().selected_record(progress)?;
            let expected = format!("{SELECTED_MAGIC}{record}\n").into_bytes();
            // Anonymous staging has no scratch name to leak or to mistake for
            // another inode. Unsupported filesystems and missing procfs fail
            // before a visible checkpoint has been created.
            let mut file = relative_file(&lock, c".", O_TMPFILE | O_RDWR)?;
            let descriptor_path =
                std::ffi::CString::new(format!("/proc/self/fd/{}", file.as_raw_fd()))
                    .expect("ASCII descriptor path");
            file.write_all(&expected)?;
            file.sync_all()?;
            // Root can open a mode-zero file; do not make a checkpoint that
            // cannot be cold-reopened by its owning user.
            if file.metadata()?.mode() & 0o600 != 0o600 {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "preview save is not owner-readable and writable",
                ));
            }
            use std::os::unix::ffi::OsStrExt;
            let reopen = File::open(std::ffi::OsStr::from_bytes(descriptor_path.as_bytes()))?;
            if !same_inode(&file, &reopen)? {
                return Err(slot_changed());
            }
            self.verify(&lock)?;
            status(unsafe {
                linkat(
                    lock.as_raw_fd(),
                    descriptor_path.as_ptr(),
                    lock.as_raw_fd(),
                    self.name.as_ptr(),
                    AT_SYMLINK_FOLLOW,
                )
            })?;
            (file, expected)
        };
        let check = OwnedCheckpoint::snapshot(file)?;
        let named = OwnedCheckpoint::snapshot(relative_file(&lock, &self.name, 0)?)?;
        self.verify_parent(&lock)?;
        if named.stamp != check.stamp || check.bytes != expected || named.bytes != expected {
            return Err(slot_changed());
        }
        lock.sync_all()?;
        self.checkpoint = Some(check);
        Ok(())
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

    #[test]
    fn ordinary_save_publishes_maximum_length_slots() {
        for name in ["x".repeat(244), format!("{}xy", "é".repeat(121))] {
            for existing in [false, true] {
                let dir = TestDir::new();
                let file = dir.file(&name);
                assert_eq!(file.file_name().unwrap().len(), 255);
                if existing {
                    fs::write(&file, b"strawberry-campaign-preview-v1\ncomplete=0\n").unwrap();
                }
                let mut progress = CampaignProgress::load(&file).unwrap();
                assert!(progress.record(0));
                progress.save(&file).unwrap();
                assert_eq!(CampaignProgress::load(&file).unwrap(), progress);

                assert!(progress.record(1));
                progress.save(&file).unwrap();
                assert_eq!(CampaignProgress::load(&file).unwrap(), progress);
                let entries = fs::read_dir(&dir.0)
                    .unwrap()
                    .map(|entry| entry.unwrap().path())
                    .collect::<Vec<_>>();
                assert_eq!(entries, [file]);
            }
        }
    }

    #[test]
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    fn selected_slot_never_adopts_another_invocations_checkpoint() {
        use std::os::unix::fs::MetadataExt;
        let mut dir = TestDir::new();
        dir.0 = dir.0.canonicalize().unwrap();
        let a = dir.file("selected");
        let b = dir.file("other");
        let hold = dir.file("displaced");
        let mut selected = SelectedSlot::fresh(&a).unwrap();
        let mut other = SelectedSlot::fresh(&b).unwrap();
        assert!(!a.exists() && !b.exists());
        let mut progress = CampaignProgress::default();
        assert!(progress.record(0));
        selected.write(progress).unwrap();
        other.write(progress).unwrap();
        assert!(selected.qualify_old_site(progress).is_err());
        assert!(progress.record(1));
        selected.write(progress).unwrap();
        other.write(progress).unwrap();
        selected.qualify_old_site(progress).unwrap();
        let stamped = |p: &Path| (fs::metadata(p).unwrap().ino(), fs::read(p).unwrap());
        let aa = stamped(&a);
        let bb = stamped(&b);
        assert_ne!(aa.0, bb.0);
        assert_eq!(aa.1, bb.1);
        fs::rename(&a, &hold).unwrap();
        fs::rename(&b, &a).unwrap();
        assert!(selected.qualify_old_site(progress).is_err());
        assert!(selected.write(progress).is_err());
        assert_eq!(stamped(&a), bb);
        assert_eq!(stamped(&hold), aa);
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 2);
    }

    #[test]
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    fn selected_slot_refuses_old_files_and_a_later_first_writer() {
        use std::os::unix::fs::symlink;
        let mut dir = TestDir::new();
        dir.0 = dir.0.canonicalize().unwrap();
        let target = dir.file("a");
        let absent = dir.file("b");
        let alias = dir.file("link");
        let mut pending = SelectedSlot::fresh(&target).unwrap();
        let mut progress = CampaignProgress::default();
        assert!(progress.record(0));
        progress.save(&target).unwrap(); // competing normal preview
        let actual = fs::read(&target).unwrap();
        assert!(pending.write(progress).is_err());
        assert_eq!(fs::read(&target).unwrap(), actual);
        assert!(SelectedSlot::fresh(&target).is_err());
        symlink(&absent, &alias).unwrap();
        assert!(SelectedSlot::fresh(&alias).is_err());
        assert!(!absent.exists());
        assert!(SelectedSlot::fresh(&dir.0.join("wrong.sav")).is_err());
    }

    #[test]
    fn selected_journal_only_advances_on_canonical_commits() {
        let decode = |body: &str| CampaignProgress::decode(&format!("{SELECTED_MAGIC}{body}"));
        let one = decode("complete=1\n").unwrap();
        let two = decode("complete=1\ncomplete=2\n").unwrap();
        assert_eq!((one.completed, two.completed), (1, 2));
        for n in 1..=OLD_SITE_RECORD.len() {
            let torn = &OLD_SITE_RECORD[..n];
            assert_eq!(
                decode(&format!("complete=1\ncomplete=2\n{torn}")).unwrap(),
                two
            );
        }
        let earned = decode(&format!("complete=1\ncomplete=2\n{OLD_SITE_RECORD}\n")).unwrap();
        assert_eq!(earned.completed, 2);
        assert_eq!(earned.hearts.0, PreviewHeartKey::OldSite.bit());
        assert_eq!(earned.unlocked_through(), two.unlocked_through());
        for malformed in [
            "",
            "complete=1",
            "complete=0\n",
            "complete=2\n",
            "complete=1\ncomplete=1\n",
            "complete=1\ncomplete=3",
            "complete=1\nhearts=old-site-a",
            "complete=1\ncomplete=2\nhearts=mirror-temple-a",
            "complete=1\ncomplete=2\nhearts=old-site-a\ncomplete=3",
            "complete=1\ncomplete=2\nhearts=old-site-a\nhearts=old-site-a\n",
            "complete=1\ncomplete=2\ncomplete=3\nhearts=old-site-a\n",
            "complete=1\ncomplete=2\ncomplete=3\ncomplete=4\ncomplete=5\ncomplete=6\n",
        ] {
            assert_eq!(
                decode(malformed).unwrap_err().kind(),
                io::ErrorKind::InvalidData,
                "{malformed:?}"
            );
        }
        assert_eq!(
            decode("complete=1\ncomplete=2\ncomplete=3\ncomplete=4\ncomplete=5\n")
                .unwrap()
                .completed,
            5
        );
    }

    #[test]
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    fn selected_slot_checks_original_parent_and_preserves_inode() {
        use std::{os::unix::fs::MetadataExt, path::PathBuf};
        let mut dir = TestDir::new();
        dir.0 = dir.0.canonicalize().unwrap();
        let home = dir.0.join("home");
        let retired = dir.0.join("retired");
        fs::create_dir(&home).unwrap();
        let target = home.join("progress.strawberry");
        for suffix in ["/", "/.", "/./", "//"] {
            let mut raw = target.as_os_str().to_os_string();
            raw.push(suffix);
            assert!(SelectedSlot::fresh(&PathBuf::from(raw)).is_err());
        }
        let mut selected = SelectedSlot::fresh(&home.join("./progress.strawberry")).unwrap();
        let mut progress = CampaignProgress::default();
        assert!(progress.record(0));
        selected.write(progress).unwrap();
        let first = fs::metadata(&target).unwrap().ino();
        assert!(progress.record(1));
        selected.write(progress).unwrap();
        selected.qualify_old_site(progress).unwrap();
        assert_eq!(fs::metadata(&target).unwrap().ino(), first);
        assert_eq!(CampaignProgress::load(&target).unwrap(), progress);
        assert_eq!(fs::read_dir(&home).unwrap().count(), 1);
        let saved = fs::read(&target).unwrap();
        fs::rename(&home, &retired).unwrap();
        fs::create_dir(&home).unwrap();
        let replacement = home.join("progress.strawberry");
        CampaignProgress::default().save(&replacement).unwrap();
        let unrelated = fs::read(&replacement).unwrap();
        assert!(selected.qualify_old_site(progress).is_err());
        assert!(progress.record(2));
        assert!(selected.write(progress).is_err());
        assert_eq!(fs::read(&replacement).unwrap(), unrelated);
        assert_eq!(
            fs::read(retired.join("progress.strawberry")).unwrap(),
            saved
        );
    }

    #[test]
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    fn selected_slot_never_publishes_without_owner_read_access() {
        use std::{os::unix::process::CommandExt, process::Command};
        const CHILD_ROOT: &str = "STRAWBERRY_TEST_READABLE_CHILD_ROOT";
        if let Some(root) = std::env::var_os(CHILD_ROOT) {
            let root = std::path::PathBuf::from(root);
            let name = root.join("inaccessible.strawberry");
            let mut slot = SelectedSlot::fresh(&name).unwrap();
            let mut progress = CampaignProgress::default();
            assert!(progress.record(0));
            assert_eq!(
                slot.write(progress).unwrap_err().kind(),
                io::ErrorKind::PermissionDenied
            );
            assert!(!name.exists());
            assert_eq!(fs::read_dir(root).unwrap().count(), 0);
            return;
        }

        let dir = TestDir::new();
        let parent = dir.0.canonicalize().unwrap();
        let mut child = Command::new(std::env::current_exe().unwrap());
        child.args([
            "--exact",
            "campaign::tests::selected_slot_never_publishes_without_owner_read_access",
        ]);
        child.env(CHILD_ROOT, parent);
        unsafe {
            child.pre_exec(|| {
                extern "C" {
                    fn umask(mask: u32) -> u32;
                }
                // Set restrictive creation permissions in the child only.
                umask(0o777);
                Ok(())
            });
        }
        let output = child.output().unwrap();
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn selected_ledger_cold_opens_and_merges_in_ordinary_preview() {
        use std::os::unix::fs::MetadataExt;
        let dir = TestDir::new();
        let name = dir.file("committed-v3");
        let fixture = format!("{SELECTED_MAGIC}complete=1\ncomplete=2\n{OLD_SITE_RECORD}\n");
        fs::write(&name, &fixture).unwrap();
        let ino = fs::metadata(&name).unwrap().ino();
        let mut progress = CampaignProgress::load(&name).unwrap();
        assert_eq!(progress.completed, 2);
        assert_eq!(progress.hearts.0, PreviewHeartKey::OldSite.bit());
        progress.save(&name).unwrap();
        assert_eq!(fs::metadata(&name).unwrap().ino(), ino);
        assert_eq!(fs::read_to_string(&name).unwrap(), fixture);
        assert!(progress.record(2));
        progress.save(&name).unwrap();
        assert_eq!(
            fs::read_to_string(&name).unwrap(),
            format!("{LEDGER_MAGIC}\ncomplete=3\n{OLD_SITE_RECORD}\n")
        );
        assert_eq!(CampaignProgress::load(&name).unwrap(), progress);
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
