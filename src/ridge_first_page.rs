//! First installed Golden Ridge page. No save, callback, or later page.
use super::{dialogue_font, font_sprite_matches, hud_rect, layout, FrameTexture, Glyph, Renderer};
use std::ffi::{c_char, c_int, CString, OsStr};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path};
use strawberry_parity::{
    atlas::{Atlas, Texture},
    dialogue::{compile_reveal_page, DialogueToken as T, RevealClock, RevealPart},
    locomotion::CollisionProbe,
    room_run::{GondolaPhase, RidgeContinuationOwner, RoomRun},
};

const O_DIRECTORY: c_int = 0o200000;
const O_NOFOLLOW: c_int = 0o400000;
const O_NONBLOCK: c_int = 0o4000;
const O_CLOEXEC: c_int = 0o2000000;

extern "C" {
    fn openat(dir: c_int, path: *const c_char, flags: c_int, ...) -> c_int;
}

fn child(dir: &File, name: &OsStr, directory: bool) -> Result<File, &'static str> {
    let raw = name.as_bytes();
    if raw.is_empty() || matches!(raw, b"." | b"..") || raw.contains(&b'/') {
        return Err(BAD);
    }
    let name = CString::new(raw).map_err(|_| BAD)?;
    let flags = O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK | if directory { O_DIRECTORY } else { 0 };
    // Read-only, so openat needs no variadic mode. Each name is a single
    // normal component; the descriptor pins its parent against path races.
    let fd = unsafe { openat(dir.as_raw_fd(), name.as_ptr(), flags) };
    if fd < 0 {
        return Err(BAD);
    }
    let file = unsafe { File::from_raw_fd(fd) };
    let kind = file.metadata().map_err(|_| BAD)?.file_type();
    if (directory && !kind.is_dir()) || (!directory && !kind.is_file()) {
        return Err(BAD);
    }
    Ok(file)
}

pub(crate) struct Content(File);
impl Content {
    pub(crate) fn open(path: &Path) -> Result<Self, &'static str> {
        // This preview has only been qualified on this Linux descriptor ABI.
        // On unsupported targets, reject before opening any supplied content.
        if !cfg!(all(target_arch = "x86_64", target_pointer_width = "64")) {
            return Err("Golden Ridge first-page preview requires Linux x86-64");
        }
        let mut dir = File::open(if path.is_absolute() { "/" } else { "." }).map_err(|_| BAD)?;
        for part in path.components() {
            match part {
                Component::RootDir | Component::CurDir => {}
                Component::Normal(name) => dir = child(&dir, name, true)?,
                _ => return Err(BAD),
            }
        }
        Ok(Self(dir))
    }

    fn file(&self, dirs: &[&str], name: &str) -> Result<File, &'static str> {
        let mut parent = self.0.try_clone().map_err(|_| BAD)?;
        for dir in dirs {
            parent = child(&parent, OsStr::new(dir), true)?;
        }
        child(&parent, OsStr::new(name), false)
    }

    fn read(&self, dirs: &[&str], name: &str, max: usize) -> Result<Vec<u8>, &'static str> {
        let file = self.file(dirs, name)?;
        if file.metadata().map_err(|_| BAD)?.len() > max as u64 {
            return Err(BAD);
        }
        let mut bytes = Vec::new();
        file.take(max as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| BAD)?;
        if bytes.len() > max {
            return Err(BAD);
        }
        Ok(bytes)
    }

    pub(crate) fn map_bytes(&self) -> Result<Vec<u8>, &'static str> {
        let bytes = self.read(&["Maps"], "4-GoldenRidge.bin", 156_892)?;
        let key = bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |key, b| {
            (key ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3)
        });
        if (bytes.len(), key) != (156_892, 0x8181_7b43_793b_e428) {
            return Err(BAD);
        }
        Ok(bytes)
    }
}

const BAD: &str = "could not read the supported local Golden Ridge first page";
const KEY: &[u8] = b"CH4_GONDOLA";
const VALUE_LIMIT: u64 = 65_536;
const PREFIX_LIMIT: usize = 2_048;

fn take<R: Read, const N: usize>(r: &mut R) -> Result<[u8; N], &'static str> {
    let mut b = [0; N];
    r.read_exact(&mut b).map_err(|_| BAD)?;
    Ok(b)
}
fn u32le(r: &mut impl Read) -> Result<u32, &'static str> {
    Ok(u32::from_le_bytes(take(r)?))
}
fn length(r: &mut impl Read) -> Result<u64, &'static str> {
    let mut out = 0u64;
    for i in 0..5 {
        let [b] = take(r)?;
        out |= u64::from(b & 127) << (7 * i);
        if b & 128 == 0 {
            if (i > 0 && b == 0) || out > VALUE_LIMIT {
                return Err(BAD);
            }
            return Ok(out);
        }
    }
    Err(BAD)
}
fn skip(r: &mut (impl Read + Seek), bytes: u64, total: u64) -> Result<(), &'static str> {
    let off = r.stream_position().map_err(|_| BAD)?;
    let next = off.checked_add(bytes).filter(|n| *n <= total).ok_or(BAD)?;
    r.seek(SeekFrom::Start(next)).map_err(|_| BAD)?;
    Ok(())
}
fn skip_value(r: &mut (impl Read + Seek), total: u64) -> Result<(), &'static str> {
    let n = length(r)?;
    skip(r, n, total)
}

fn primary(r: &mut (impl Read + Seek), total: u64) -> Result<(u64, u64), &'static str> {
    if total > 2_000_000 {
        return Err(BAD);
    }
    for _ in 0..3 {
        skip_value(r, total)?;
    }
    let _ = u32le(r)?;
    skip_value(r, total)?;
    let _ = u32le(r)?;
    for _ in 0..3 {
        skip_value(r, total)?;
    }
    let _ = u32le(r)?;
    let _ = u32le(r)?;
    let rows = u32le(r)?;
    if !(1..=100_000).contains(&rows) {
        return Err(BAD);
    }
    let mut found = None;
    for _ in 0..rows {
        let n = length(r)?;
        let same = if n == KEY.len() as u64 {
            take::<_, { KEY.len() }>(r)?.eq_ignore_ascii_case(KEY)
        } else {
            skip(r, n, total)?;
            false
        };
        let n = length(r)?;
        if same {
            if found.is_some() {
                return Err(BAD);
            }
            found = Some((r.stream_position().map_err(|_| BAD)?, n));
        }
        skip(r, n, total)?;
        skip_value(r, total)?;
    }
    if r.stream_position().map_err(|_| BAD)? != total {
        return Err(BAD);
    }
    found.ok_or(BAD)
}

// Stop reading at the first page break and the syntax prefix for its next
// callback. Do not fetch callback descriptions, later glyphs or clean text.
fn read_prefix(r: &mut impl Read, n: u64) -> Result<Vec<u8>, &'static str> {
    let mut p = Vec::new();
    let mut r = r.take(n.min(PREFIX_LIMIT as u64));
    loop {
        let [b] = take(&mut r)?;
        p.push(b);
        if p.ends_with(b"{break}") {
            break;
        }
    }
    let start = loop {
        let [b] = take(&mut r)?;
        if !b.is_ascii_whitespace() {
            break b;
        }
    };
    if start != b'{' || take::<_, 10>(&mut r)? != *b"trigger 0 " {
        return Err(BAD);
    }
    // Require syntactic closure without retaining the description. This is
    // not callback admission, and nothing reads the content beyond it.
    for _ in 0..192 {
        match take::<_, 1>(&mut r)?[0] {
            b'}' => return Ok(p),
            b'{' | b'\n' | b'\r' | 0 => return Err(BAD),
            _ => {}
        }
    }
    Err(BAD)
}

fn compile_first(prefix: &[u8]) -> Result<Vec<RevealPart>, &'static str> {
    let p = std::str::from_utf8(prefix).map_err(|_| BAD)?.trim_start();
    let p = p.strip_prefix("{anchor top}").ok_or(BAD)?.trim_start();
    let p = p.strip_prefix("{portrait ").ok_or(BAD)?;
    let (portrait, p) = p.split_once('}').ok_or(BAD)?;
    // The local atlas-independent receipt never interprets or renders the
    // portrait identifier. Only a single lexically typed field is admitted.
    if !(3..=24).contains(&portrait.len())
        || !portrait
            .bytes()
            .all(|c| c.is_ascii_uppercase() || c == b'_')
    {
        return Err(BAD);
    }
    let mut left = p.strip_suffix("{break}").ok_or(BAD)?.trim();
    let mut tokens = Vec::new();
    let mut names = 0;
    let mut open_color = false;
    while let Some(mark) = left.find('{') {
        let (text, rest) = left.split_at(mark);
        if !text.is_empty() {
            if text.contains(['}', '[', ']', '\n', '\r']) {
                return Err(BAD);
            }
            tokens.push(T::Text(text));
        }
        let (tag, rest) = rest[1..].split_once('}').ok_or(BAD)?;
        match tag {
            "#" if open_color => {
                open_color = false;
                tokens.push(T::Markup(tag));
            }
            t if t
                .strip_prefix("# ")
                .is_some_and(|s| s.len() == 6 && s.bytes().all(|c| c.is_ascii_hexdigit()))
                && !open_color =>
            {
                open_color = true;
                tokens.push(T::Markup(tag));
            }
            "savedata Name" if names == 0 => {
                // Inert declaration separately confirms the null-profile fallback
                // equals the existing Rust preview default. Never used with a loaded slot.
                tokens.push(T::Text("Madeline"));
                names += 1;
            }
            _ => return Err(BAD),
        }
        left = rest;
    }
    if names != 1 || open_color || left.contains(['}', '[', ']', '\n', '\r']) {
        return Err(BAD);
    }
    if !left.is_empty() {
        tokens.push(T::Text(left));
    }
    let parts = compile_reveal_page(b"", &tokens).map_err(|_| BAD)?;
    if !parts.iter().any(|p| matches!(p, RevealPart::Glyph { .. })) {
        return Err(BAD);
    }
    Ok(parts)
}

pub(in super::super) struct Provider<'a> {
    parts: Vec<RevealPart>,
    glyphs: Vec<Glyph>,
    texture: FrameTexture<'a>,
}
impl<'a> Provider<'a> {
    pub(in super::super) fn load(
        renderer: &'a Renderer,
        content: &Content,
    ) -> Result<Self, String> {
        let mut r = content.file(&["Dialog"], "english.txt.export")?;
        let n = r.metadata().map_err(|_| BAD)?.len();
        let (offset, size) = primary(&mut r, n)?;
        r.seek(SeekFrom::Start(offset)).map_err(|_| BAD)?;
        let parts = compile_first(&read_prefix(&mut r, size)?)?;
        let font = dialogue_font(&content.read(
            &["Dialog", "Fonts"],
            "renogare64.fnt",
            2 * 1024 * 1024,
        )?)
        .map_err(|_| BAD)?;
        let dir = &["Graphics", "Atlases"];
        let atlas =
            Atlas::decode(&content.read(dir, "Gui.meta", 4 * 1024 * 1024)?).map_err(|_| BAD)?;
        let sprite = *atlas.sprites.get("renogare64_0").ok_or(BAD)?;
        if !font_sprite_matches(&font, sprite)
            || atlas
                .page_stems
                .get(sprite.page)
                .is_none_or(|stem| stem != "Gui0")
        {
            return Err(BAD.into());
        }
        let page =
            Texture::decode(&content.read(dir, "Gui0.data", 32 * 1024 * 1024)?).map_err(|_| BAD)?;
        let rgba: Vec<_> = page
            .region(sprite.rect)
            .ok_or(BAD)?
            .flatten()
            .copied()
            .collect();
        let texture = renderer.upload(sprite, &rgba).map_err(|_| BAD)?;
        let glyphs = layout(&font, texture.sprite, &parts).map_err(|_| BAD)?;
        if glyphs.is_empty() {
            return Err(BAD.into());
        }
        Ok(Self {
            parts,
            glyphs,
            texture,
        })
    }
}

/// Qualification is based on the live transition and support of the same
/// RoomRun visit. The staged command cannot follow rooms or dispatch cues.
pub(in super::super) fn supported_park(room: &RoomRun) -> bool {
    if room.name != "lvl_d-10"
        || room.gondola_phase() != GondolaPhase::Waiting
        || room.collider_height() != 11
        || room.actor.horizontal_speed != 0.0
        || room.actor.vertical.speed != 0.0
    {
        return false;
    }
    let x = room
        .actor
        .horizontal
        .position()
        .checked_sub(room.bounds.left);
    let y = room
        .actor
        .vertical
        .axis
        .position()
        .checked_add(1)
        .and_then(|y| y.checked_sub(room.bounds.top));
    x.zip(y)
        .is_some_and(|(x, y)| room.collision.blocks_standing(CollisionProbe::Ground, x, y))
}

#[derive(Default)]
pub(in super::super) struct Station<'a> {
    state: Visit<'a>,
    // Stored when this textbox is created on the real Approach -> Waiting edge.
    owner: Option<RidgeContinuationOwner>,
    // The textbox waits on this child. No second action can dispatch.
    child: Option<FirstChild>,
}
#[derive(Default)]
enum Visit<'a> {
    #[default]
    Unqualified,
    Park,
    Revealing {
        clock: RevealClock<'a>,
        seen: usize,
        ready: bool,
    },
    Acknowledged,
    Retired,
}
#[derive(Clone, Copy)]
pub(in super::super) enum BoxEvent {
    Ready,
    Acknowledged,
}

enum FirstChild {
    Pending(RidgeContinuationOwner),
    Delay(f32),
}

impl<'a> Station<'a> {
    pub(in super::super) fn observe(&mut self, before: GondolaPhase, room: &RoomRun) {
        if matches!(self.state, Visit::Unqualified)
            && before == GondolaPhase::Approach
            && supported_park(room)
        {
            self.owner = room
                .ridge_first_child_owner()
                .filter(|_| room.ridge_npc_registration_live())
                .cloned();
            self.state = Visit::Park;
        }
    }

    pub(in super::super) fn continue_owned(&mut self, room: &mut RoomRun, dt: f32) -> bool {
        let Some(child) = self.child.take() else {
            return false;
        };
        if !dt.is_finite()
            || dt <= 0.0
            || !supported_park(room)
            || !room.ridge_npc_registration_live()
            || !self
                .owner
                .as_ref()
                .zip(room.ridge_first_child_owner())
                .is_some_and(|(a, b)| a.same(b))
        {
            self.state = Visit::Retired;
            return false;
        }
        match child {
            FirstChild::Pending(owner) => {
                if room.apply_ridge_first_facing(&owner) {
                    self.child = Some(FirstChild::Delay(0.2));
                } else {
                    self.state = Visit::Retired;
                }
                false
            }
            FirstChild::Delay(left) if left > dt => {
                self.child = Some(FirstChild::Delay(left - dt));
                false
            }
            FirstChild::Delay(_) => true,
        }
    }

    pub(in super::super) fn needs_provider(&self) -> bool {
        matches!(self.state, Visit::Park)
    }

    pub(in super::super) fn tick(
        &mut self,
        renderer: &Renderer,
        provider: Option<&'a Provider<'_>>,
        supported: bool,
        edge: bool,
        dt: f32,
    ) -> Result<Option<BoxEvent>, String> {
        if !supported {
            if !matches!(self.state, Visit::Unqualified) {
                self.state = Visit::Retired;
            }
            return Ok(None);
        }
        let Some(provider) = provider else {
            return Ok(None);
        };
        if matches!(self.state, Visit::Park) {
            self.state = Visit::Revealing {
                clock: RevealClock::new(&provider.parts).map_err(|_| BAD)?,
                seen: 0,
                ready: false,
            };
        }
        let Visit::Revealing { clock, seen, ready } = &mut self.state else {
            return Ok(None);
        };
        if *ready && edge {
            self.state = Visit::Acknowledged;
            self.child = self.owner.clone().map(FirstChild::Pending);
            return Ok(Some(BoxEvent::Acknowledged));
        }
        let f = clock.advance(dt);
        *seen = f.parts_processed;
        let became_ready = f.complete && !*ready;
        *ready = f.complete;
        renderer.color((14, 22, 33))?;
        renderer.fill(24, 10, 272, 42)?;
        for g in provider.glyphs.iter().take_while(|g| g.part < *seen) {
            let at = hud_rect(
                [204.0 + g.dest.x as f32, 90.0 + g.dest.y as f32],
                [g.dest.w as f32, g.dest.h as f32],
            );
            provider
                .texture
                .draw_region(&g.source, &at, (g.color[0], g.color[1], g.color[2]))?;
        }
        if *ready {
            renderer.color((228, 236, 248))?;
            renderer.fill(277, 43, 7, 2)?;
        }
        Ok(became_ready.then_some(BoxEvent::Ready))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    const OK: &[u8] =
        b"{anchor top}{portrait MADELINE}One {# F2EEFF}{savedata Name}{#} test.{break}";
    #[test]
    fn ridge_export_prefix_rejects_later_callbacks_unknown_owners_and_repeated_dependencies() {
        assert!(compile_first(OK).is_ok());
        let synthetic = String::from_utf8(OK.to_vec()).unwrap();
        for (old, new) in [
            ("anchor top", "anchor bottom"),
            ("portrait MADELINE", "portrait malformed alternate"),
            ("savedata Name", "savedata Unknown"),
            ("{savedata Name}", "{savedata Name}{savedata Name}"),
            ("{break}", "{trigger 1 fixture}{break}"),
            ("{break}", "{page}"),
            ("{#}", "{unknown}"),
        ] {
            assert!(compile_first(synthetic.replace(old, new).as_bytes()).is_err());
        }
        let data = [OK, b" {trigger 0 remaining simulated text} later"].concat();
        let n = data.len();
        let mut c = Cursor::new(data);
        assert!(read_prefix(&mut c, n as u64).is_ok());
        assert_eq!(
            c.position() as usize,
            OK.len() + b" {trigger 0 remaining simulated text}".len()
        );
        let data = [OK, b" {trigger 1 withheld} later"].concat();
        let n = data.len();
        assert!(read_prefix(&mut Cursor::new(data), n as u64).is_err());
        let data = [OK, b" {trigger 0 unclosed"].concat();
        let n = data.len();
        assert!(read_prefix(&mut Cursor::new(data), n as u64).is_err());
    }

    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    #[test]
    fn ridge_export_opens_only_bounded_regular_children_and_no_links() {
        use std::{fs, os::unix::fs::symlink};
        let trial = std::env::temp_dir().join(format!(
            "strawberry-ridge-read-{}-{}",
            std::process::id(),
            std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos(),
        ));
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        fs::create_dir(&trial).unwrap();
        let _cleanup = Cleanup(trial.clone());
        fs::create_dir(trial.join("A")).unwrap();
        fs::write(trial.join("A/data"), b"synthetic").unwrap();
        symlink(trial.join("A/data"), trial.join("A/link")).unwrap();
        symlink(trial.join("A"), trial.join("alias")).unwrap();
        let content = Content::open(&trial).unwrap();
        assert_eq!(content.read(&["A"], "data", 9).unwrap(), b"synthetic");
        assert!(content.read(&["A"], "data", 8).is_err());
        assert!(content.file(&["A"], "link").is_err());
        assert!(content.file(&["alias"], "data").is_err());
        assert!(content.file(&["A"], "absent").is_err());
        assert!(content.file(&[], "A").is_err());
        assert!(content.file(&["A"], "../A/data").is_err());
        assert!(content.file(&["A"], "/dev/null").is_err());
        assert!(Content::open(&trial.join("alias")).is_err());
        assert!(Content::open(&trial.join("A/../A")).is_err());
    }

    fn bank(keys: &[&[u8]]) -> Vec<u8> {
        fn strv(v: &mut Vec<u8>, value: &[u8]) {
            assert!(value.len() < 128);
            v.push(value.len() as u8);
            v.extend(value);
        }
        // Header: three empty strings, int, one empty string, single,
        // three empty strings, two ints and the row count.
        let mut v = vec![0; 23];
        v.extend((keys.len() as u32).to_le_bytes());
        for k in keys {
            strv(&mut v, k);
            strv(&mut v, b"first synthetic");
            strv(&mut v, b"second synthetic");
        }
        v
    }

    #[test]
    fn ridge_export_primary_index_rejects_case_alias_duplicates_trailing_data_and_short_files() {
        let v = bank(&[b"OTHER", KEY]);
        let n = v.len();
        let mut c = Cursor::new(v.clone());
        let (p, l) = primary(&mut c, n as u64).unwrap();
        c.seek(SeekFrom::Start(p)).unwrap();
        assert_eq!(l as usize, b"first synthetic".len());
        assert_eq!(take::<_, 15>(&mut c).unwrap(), *b"first synthetic");
        for bad in [
            bank(&[KEY, b"ch4_gondola"]),
            bank(&[b"unrelated"]),
            v[..n - 1].to_vec(),
            [v, b"added".to_vec()].concat(),
        ] {
            let n = bad.len();
            assert!(primary(&mut Cursor::new(bad), n as u64).is_err());
        }
    }
}
