// Copyright (C) 2026 Daniel Kurdoghlian
// Pushing Pixels, Vienna <https://pushingpixels.at>
//
// This program is free software; you can redistribute it and/or modify it
// under the terms of the GNU General Public License as published by the Free
// Software Foundation; either version 3 of the License, or (at your option)
// any later version.
//
// This program is distributed in the hope that it will be useful, but
// WITHOUT ANY WARRANTY; without even the implied warranty of MERCHANTABILITY
// or FITNESS FOR A PARTICULAR PURPOSE.  See the GNU General Public License
// for more details.
//
// You should have received a copy of the GNU General Public License along
// with this program; if not, see <https://www.gnu.org/licenses>.
//
// Additional permission under GNU GPL version 3 section 7
//
// If you modify this Program, or any covered work, by linking or combining
// it with NVIDIA CUDA (the libraries of the NVIDIA CUDA Toolkit, such as
// libcudart, libcublas and libcublasLt, and the CUDA driver library libcuda
// of the NVIDIA driver) (or a modified version of that library), containing
// parts covered by the terms of the NVIDIA CUDA Toolkit End User License
// Agreement or the NVIDIA Driver License Agreement, the licensors of this
// Program grant you additional permission to convey the resulting work.

//! The one-time move of the palette's frecency file out of the daemon's state folder (phase 1, block 10b-2 of
//! `PLAN-phase-1-core-split.md`; decision of nox, 21.12.2026, after the review of block 10b-1, F1).
//!
//! Before the palette became a program of its own, the daemon kept `frecency.json` next to `history.jsonl` in
//! `~/.local/state/dictate`, and before that under the name `palette.json`, which is also the name of Noctalia's colour
//! file. `dictate-palette` has its own state folder (`StateDirectory=dictate-palette`) and cannot see the daemon's
//! (`InaccessiblePaths=-%S/dictate`), so it never moves or empties an old copy. The daemon does, once at start, and this
//! module is all it does with the palette's folder. It links no palette code and reads no palette file.
//!
//! The palette is a network process. Its folder is the one place a compromised palette can write, so the daemon, which
//! writes anywhere in the home directory, treats everything in it as hostile:
//!
//! - It only **creates** there: `write_new` (an exclusive temporary file and a hard link, which never replaces or follows
//!   a name). It never reads, parses, `chmod`s, follows or removes anything in the palette's folder that it did not create
//!   itself (its own temporary name, after the link). A temporary name that is taken is no target: `write_new` takes the
//!   next name, and if all are taken the migration fails and the old copy stays. "The target exists"
//!   is the `AlreadyExists` of that link (checked once more with `lstat`), which also holds for a dangling symbolic link that the palette planted;
//!   `Path::exists` would say "absent" for it. The folder itself is made by the daemon, mode 0700, when it is missing
//!   (not recursively: the state folder above it must exist), and is refused when the name is a link or no folder.
//! - Only a file **recognised by its content** is read or emptied in the old folder (a JSON object with exactly the keys
//!   `version` and `entries`, as the palette writes it; Noctalia's colour file never matches). It is opened once with
//!   `O_NOFOLLOW`, must be a regular file, and the emptying acts on that very inode through the open descriptor, and only
//!   while the path still names it.
//! - The order is: `write_new`, `fsync` of the palette's folder (an error ends the migration with the old copy whole), only then the old copy is emptied. A crash in between
//!   leaves both files; the next start finds the target and empties the old copy. A crash inside `write_new` can leave a
//!   `.frecency.json.tmp-*` in the palette's folder (litter that the palette may remove).
//! - **The target wins.** If the target exists, nothing is moved and nothing is merged (merging would make the unsandboxed
//!   daemon parse a file that the network process can write), but a recognised old copy is emptied all the same: after the
//!   split nothing else can reach it, and the user believes `Clear` removed it. Cost: if the palette ran before the daemon
//!   ever did, its older counts are lost instead of merged.
//! - The old `frecency.json` is not the colour file, so its name is removed after it is emptied; `palette.json` stays as an
//!   empty file, because Noctalia may replace it at any time and a name must never be removed under it.
//!
//! No content reaches a log: only paths, counts and the outcome.

use anyhow::{Context, Result};
use dictate_socket::private_file::{try_sync_dir, write_new};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

/// The name of the file, in the old folder and in the palette's folder (`dictate_palette::sources::frecency::FILE_NAME`,
/// pinned by `tests/daemon_palette.rs`).
pub const FILE_NAME: &str = "frecency.json";
/// The name before W6, and the name of Noctalia's colour file.
pub const LEGACY_FILE_NAME: &str = "palette.json";
/// The name of the palette's state folder, beside the daemon's (`dictate_palette::STATE_DIR_NAME`, pinned by
/// `tests/daemon_palette.rs`; the unit has `StateDirectory=dictate-palette`).
pub const PALETTE_DIR_NAME: &str = "dictate-palette";
/// Largest file that is read (as the palette reads it; 500 entries with long paths stay far below).
const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;

/// The palette's state folder that belongs to the daemon's folder `old_dir`: its sibling `dictate-palette`. In a session
/// both lie in `$XDG_STATE_HOME`; a daemon of a test with its own history file gets its own sibling.
pub fn palette_dir_for(old_dir: &Path) -> Option<PathBuf> {
    old_dir.file_name()?;
    Some(old_dir.with_file_name(PALETTE_DIR_NAME))
}

/// What [`migrate`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Outcome {
    /// A recognised old copy was found (`frecency.json` first, else `palette.json`).
    pub found: bool,
    /// Its content now stands in the palette's folder (`false`: the target existed and won, or nothing was found).
    pub moved: bool,
    /// The target existed already (a name, whatever it is): nothing was moved.
    pub target_won: bool,
    /// Old copies emptied (a second recognised copy counts too).
    pub emptied: usize,
    /// Old copies that were recognised but stay: replaced in between, a second name, or not writable.
    pub left: usize,
}

/// Moves the old frecency of `old_dir` to `new_dir`, as described in the module. `Ok` also when nothing is there.
pub fn migrate(old_dir: &Path, new_dir: &Path) -> Result<Outcome> {
    migrate_with(old_dir, new_dir, Hooks::default())
}

/// A replacement of the folder `fsync` of the migration (tests only).
pub(crate) type SyncDir<'a> = Box<dyn FnOnce(&Path) -> std::io::Result<()> + 'a>;

/// Points inside [`migrate`] where the tests act (a crash, a write by another program).
#[derive(Default)]
pub(crate) struct Hooks<'a> {
    /// After `write_new` and `sync_dir`, before anything old is emptied; an `Err` ends [`migrate`] there (a crash).
    pub(crate) before_empty: Option<Box<dyn FnOnce() -> Result<()> + 'a>>,
    /// Instead of the `fsync` of the palette's folder (a test makes it fail; `None` = the real one).
    pub(crate) sync_dir: Option<SyncDir<'a>>,
    /// Directly before each check that the old path still names the file that was read.
    pub(crate) before_check: Option<Box<dyn FnMut() + 'a>>,
    /// Directly after that check, before the emptying.
    pub(crate) after_check: Option<Box<dyn FnMut() + 'a>>,
}

pub(crate) fn migrate_with(old_dir: &Path, new_dir: &Path, mut hooks: Hooks) -> Result<Outcome> {
    let mut found: Vec<Old> = Vec::new();
    // `frecency.json` first: it was the later name, and the one that `adopt_legacy` preferred
    for name in [FILE_NAME, LEGACY_FILE_NAME] {
        if let Some(old) = read_old(&old_dir.join(name))? {
            found.push(old);
        }
    }
    let mut out = Outcome { found: !found.is_empty(), ..Outcome::default() };
    let Some(first) = found.first() else { return Ok(out) };
    let target = new_dir.join(FILE_NAME);
    make_folder(new_dir)?;
    match write_new(&target, &first.bytes) {
        Ok(()) => out.moved = true,
        // The target name exists: a file, a folder or a link, also a dangling one; whoever wrote it, it wins. `write_new` says
        // `AlreadyExists` only for the target (a taken temporary name is another error), and `lstat` follows nothing: if
        // the name is gone again by now, nothing is known to have won and the old copy stays (review of 10b-2, S1)
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            std::fs::symlink_metadata(&target).with_context(|| format!("{} was reported as existing, but is not there", target.display()))?;
            out.target_won = true;
        }
        Err(e) => return Err(e).with_context(|| format!("writing {}", target.display())),
    }
    // the new entry durable first, the old copy emptied after: a crash in between loses nothing. A folder that cannot be
    // synced leaves the old copy whole (review of 10b-2, N7)
    let synced = match hooks.sync_dir.take() {
        Some(f) => f(new_dir),
        None => try_sync_dir(new_dir),
    };
    synced.with_context(|| format!("syncing {}", new_dir.display()))?;
    if let Some(before_empty) = hooks.before_empty.take() {
        before_empty()?;
    }
    for old in &found {
        if let Some(h) = hooks.before_check.as_mut() {
            h();
        }
        let same = old.unchanged();
        if let Some(h) = hooks.after_check.as_mut() {
            h();
        }
        if !same {
            tracing::warn!("{} was replaced while its frecency was moved and stays", old.path.display());
            out.left += 1;
            continue;
        }
        match old.empty() {
            Ok(()) => {
                out.emptied += 1;
                // only the old `frecency.json`: it is no colour file, so its name may go (`unlink` follows nothing). Only
                // while the name still is that inode: after the emptying a different file there is none of ours
                if old.removable() && old.unchanged_name() {
                    if let Err(e) = std::fs::remove_file(&old.path) {
                        tracing::warn!("emptied {} but could not remove it ({e})", old.path.display());
                    }
                }
            }
            Err(e) => {
                tracing::warn!("could not empty {} ({e}); it stays", old.path.display());
                out.left += 1;
            }
        }
    }
    tracing::info!(
        "palette frecency: moved={} target_won={} emptied={} left={} (from {} to {})",
        out.moved,
        out.target_won,
        out.emptied,
        out.left,
        old_dir.display(),
        new_dir.display()
    );
    Ok(out)
}

/// Makes the palette's folder with mode 0700 when it is missing, not recursively (the state folder above it must exist).
/// A name that is a link or no folder is refused: nothing is written through it.
fn make_folder(dir: &Path) -> Result<()> {
    match std::fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => return Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e).with_context(|| format!("creating {}", dir.display())),
    }
    let meta = std::fs::symlink_metadata(dir).with_context(|| format!("checking {}", dir.display()))?;
    if !meta.file_type().is_dir() {
        anyhow::bail!("{} is not a folder", dir.display());
    }
    Ok(())
}

/// An old copy that was recognised, opened once; the descriptor stays open until the copy is emptied (the inode number is
/// not given out again while it is open).
struct Old {
    path: PathBuf,
    file: std::fs::File,
    meta: std::fs::Metadata,
    bytes: Vec<u8>,
}

impl Drop for Old {
    fn drop(&mut self) {
        // target ids are paths of the user's projects: not left in freed memory
        dictate_guard::wipe_bytes(&mut self.bytes);
    }
}

/// Opens `path` without following a link or blocking, reads at most [`MAX_FILE_BYTES`] of a regular file and recognises
/// it by its content. `None` for anything else (missing, link, folder, FIFO, too large, another content), which is never
/// touched. An error only for a failure that is not about the file's kind.
fn read_old(path: &Path) -> Result<Option<Old>> {
    use std::io::Read;
    let file = match std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY | libc::O_CLOEXEC).open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        // ELOOP: a symbolic link; never followed, never touched
        Err(e) if e.raw_os_error() == Some(libc::ELOOP) => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("opening {}", path.display())),
    };
    let meta = file.metadata().with_context(|| format!("reading {}", path.display()))?;
    if !meta.file_type().is_file() || meta.len() > MAX_FILE_BYTES {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    (&file).take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes).with_context(|| format!("reading {}", path.display()))?;
    if bytes.len() as u64 > MAX_FILE_BYTES || !is_frecency_doc(&bytes) {
        return Ok(None);
    }
    Ok(Some(Old { path: path.to_path_buf(), file, meta, bytes }))
}

/// Exactly the form the palette writes: an object with only `version` (an integer) and `entries` (an object).
fn is_frecency_doc(bytes: &[u8]) -> bool {
    let Ok(serde_json::Value::Object(doc)) = serde_json::from_slice::<serde_json::Value>(bytes) else { return false };
    doc.len() == 2 && doc.get("version").is_some_and(serde_json::Value::is_u64) && doc.get("entries").is_some_and(serde_json::Value::is_object)
}

impl Old {
    /// The name still is the file that was read (device and inode of the open descriptor), and nobody wrote into it since
    /// (length and `mtime` at the descriptor).
    fn unchanged(&self) -> bool {
        let m = &self.meta;
        self.unchanged_name() && self.file.metadata().is_ok_and(|n| n.len() == m.len() && n.mtime() == m.mtime() && n.mtime_nsec() == m.mtime_nsec())
    }

    /// The name still is that inode.
    fn unchanged_name(&self) -> bool {
        std::fs::symlink_metadata(&self.path).is_ok_and(|n| n.dev() == self.meta.dev() && n.ino() == self.meta.ino())
    }

    /// The old `frecency.json` may lose its name; `palette.json` never does.
    fn removable(&self) -> bool {
        self.path.file_name() == Some(std::ffi::OsStr::new(FILE_NAME))
    }

    /// Empties exactly the file that was read: reopened for writing through the own descriptor (`/proc/self/fd`, never
    /// through the name, and only after the recognition, so a colour file is never opened for writing), checked to be the
    /// same inode with one name (a second link would be emptied too), then length 0 and `fsync`. If that fails the file
    /// stays as it is.
    fn empty(&self) -> std::io::Result<()> {
        use std::os::fd::AsRawFd;
        let me = format!("/proc/self/fd/{}", self.file.as_raw_fd());
        let w = std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY | libc::O_CLOEXEC).open(me)?;
        let m = w.metadata()?;
        if m.dev() != self.meta.dev() || m.ino() != self.meta.ino() {
            return Err(std::io::Error::other("reopened a different file"));
        }
        if m.nlink() > 1 {
            return Err(std::io::Error::other("the file has more than one name"));
        }
        w.set_len(0)?;
        w.sync_all()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;
    use std::os::unix::fs::PermissionsExt;

    /// Noctalia's colour file, which has the name `palette.json`
    const COLORS: &str = include_str!("../tests/wayland/palette-tokyo.json");
    /// An old frecency file as the palette writes it
    const OLD: &str =
        "{\n  \"version\": 1,\n  \"entries\": {\n    \"launch_app:firefox.desktop\": {\n      \"count\": 7,\n      \"last\": 1800000000\n    }\n  }\n}\n";
    const NEWER: &str = r#"{"version":1,"entries":{"launch_app:other.desktop":{"count":1,"last":1}}}"#;

    /// `state/dictate` (the old folder) and the path of `state/dictate-palette` (the new one, not made)
    struct Fx {
        root: TestDir,
        old: PathBuf,
        new: PathBuf,
    }

    impl Fx {
        fn new(name: &str) -> Fx {
            let root = TestDir::new(name);
            let old = root.join("state/dictate");
            std::fs::create_dir_all(&old).unwrap();
            let new = root.join("state/dictate-palette");
            Fx { root, old, new }
        }

        fn write(&self, rel: &str, content: &str) -> PathBuf {
            let p = self.root.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, content).unwrap();
            p
        }

        fn old_file(&self, name: &str, content: &str) -> PathBuf {
            self.write(&format!("state/dictate/{name}"), content)
        }

        fn new_folder(&self) {
            std::fs::DirBuilder::new().mode(0o700).create(&self.new).unwrap();
        }

        fn run(&self) -> Outcome {
            migrate(&self.old, &self.new).unwrap()
        }
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut n: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        n.sort();
        n
    }

    fn mode(p: &Path) -> u32 {
        std::fs::metadata(p).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn the_palette_folder_is_the_sibling_of_the_daemons_folder() {
        assert_eq!(palette_dir_for(Path::new("/home/u/.local/state/dictate")), Some(PathBuf::from("/home/u/.local/state/dictate-palette")));
        assert_eq!(palette_dir_for(Path::new("/")), None);
        assert_eq!(PALETTE_DIR_NAME, "dictate-palette", "the name of StateDirectory in systemd/dictate-palette.service");
    }

    #[test]
    fn no_old_file_does_nothing_and_makes_no_folder() {
        let fx = Fx::new("fm-none");
        assert_eq!(fx.run(), Outcome::default());
        assert!(!fx.new.exists(), "no folder is made when there is nothing to move");
        assert_eq!(names(&fx.old), Vec::<String>::new());
        // a file that is none of ours: untouched, and still no folder
        fx.old_file("history.jsonl", "{\"text\":\"x\"}\n");
        fx.old_file("diagnose.json", "{}");
        assert_eq!(fx.run(), Outcome::default());
        assert!(!fx.new.exists());
        assert_eq!(names(&fx.old), ["diagnose.json", "history.jsonl"]);
    }

    #[test]
    fn an_old_frecency_file_moves_byte_for_byte_and_loses_its_name() {
        let fx = Fx::new("fm-old-only");
        let old = fx.old_file(FILE_NAME, OLD);
        std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o644)).unwrap();
        let out = fx.run();
        assert_eq!(out, Outcome { found: true, moved: true, target_won: false, emptied: 1, left: 0 });
        assert_eq!(std::fs::read_to_string(fx.new.join(FILE_NAME)).unwrap(), OLD);
        assert_eq!(mode(&fx.new.join(FILE_NAME)), 0o600);
        assert_eq!(mode(&fx.new), 0o700, "the daemon made the folder private");
        assert_eq!(names(&fx.new), [FILE_NAME], "no temporary file is left");
        assert_eq!(names(&fx.old), Vec::<String>::new(), "the old frecency.json is no colour file: its name goes");
        // the next start finds nothing
        assert_eq!(fx.run(), Outcome::default());
        assert_eq!(std::fs::read_to_string(fx.new.join(FILE_NAME)).unwrap(), OLD);
    }

    #[test]
    fn an_old_palette_json_moves_and_stays_as_an_empty_file() {
        let fx = Fx::new("fm-legacy-only");
        let old = fx.old_file(LEGACY_FILE_NAME, OLD);
        let ino = std::fs::metadata(&old).unwrap().ino();
        let out = fx.run();
        assert_eq!(out, Outcome { found: true, moved: true, target_won: false, emptied: 1, left: 0 });
        assert_eq!(std::fs::read_to_string(fx.new.join(FILE_NAME)).unwrap(), OLD);
        assert_eq!(names(&fx.old), [LEGACY_FILE_NAME], "palette.json is never removed by name: Noctalia may replace it any time");
        assert_eq!(std::fs::metadata(&old).unwrap().len(), 0, "emptied through its descriptor");
        assert_eq!(std::fs::metadata(&old).unwrap().ino(), ino, "the same inode");
        assert_eq!(fx.run(), Outcome::default(), "an empty file is no frecency");
    }

    /// The target wins; the recognised old copy is emptied anyway; nothing is merged
    #[test]
    fn when_both_exist_the_target_wins_the_old_copy_is_emptied_and_nothing_is_merged() {
        let fx = Fx::new("fm-both");
        fx.new_folder();
        let target = fx.write("state/dictate-palette/frecency.json", NEWER);
        let target_ino = std::fs::metadata(&target).unwrap().ino();
        let old = fx.old_file(FILE_NAME, OLD);
        let legacy = fx.old_file(LEGACY_FILE_NAME, OLD);
        let out = fx.run();
        assert_eq!(out, Outcome { found: true, moved: false, target_won: true, emptied: 2, left: 0 });
        assert_eq!(std::fs::read_to_string(&target).unwrap(), NEWER, "not replaced and not merged");
        assert_eq!(std::fs::metadata(&target).unwrap().ino(), target_ino);
        assert!(!old.exists(), "the old frecency.json is gone");
        assert_eq!(std::fs::metadata(&legacy).unwrap().len(), 0, "the old palette.json is emptied");
        assert_eq!(names(&fx.new), [FILE_NAME], "no temporary file is left");
    }

    #[test]
    fn the_old_frecency_json_wins_over_palette_json_and_both_are_emptied() {
        let fx = Fx::new("fm-two-old");
        let first = r#"{"version":1,"entries":{"launch_app:first.desktop":{"count":2,"last":5}}}"#;
        fx.old_file(FILE_NAME, first);
        fx.old_file(LEGACY_FILE_NAME, OLD);
        let out = fx.run();
        assert_eq!(out, Outcome { found: true, moved: true, target_won: false, emptied: 2, left: 0 });
        assert_eq!(std::fs::read_to_string(fx.new.join(FILE_NAME)).unwrap(), first);
        assert_eq!(std::fs::metadata(fx.old.join(LEGACY_FILE_NAME)).unwrap().len(), 0);
    }

    /// Recognition by content: the colour file, and every file that is not exactly the frecency shape, is never read
    /// further, never emptied and never moved
    #[test]
    fn only_a_file_recognised_by_its_content_is_touched() {
        let fx = Fx::new("fm-recognition");
        let colors = fx.old_file(LEGACY_FILE_NAME, COLORS);
        let ino = std::fs::metadata(&colors).unwrap().ino();
        assert_eq!(fx.run(), Outcome::default());
        assert!(!fx.new.exists());
        assert_eq!(std::fs::read_to_string(&colors).unwrap(), COLORS);
        assert_eq!(std::fs::metadata(&colors).unwrap().ino(), ino, "not rewritten");
        for content in [
            r##"{"version":1,"entries":{},"primary":"#7aa2f7"}"##,
            r#"{"version":1,"entries":{},"mode":"dark"}"#,
            r#"{"version":1,"entries":{},"note":"x"}"#,
            r#"{"version":"1","entries":{}}"#,
            r#"{"version":-1,"entries":{}}"#,
            r#"{"version":1.5,"entries":{}}"#,
            r#"{"version":1,"entries":[]}"#,
            r#"{"version":1}"#,
            r#"{"entries":{}}"#,
            r#"[{"version":1,"entries":{}}]"#,
            "not json",
            "",
            "\u{fffd}\u{0}",
        ] {
            for name in [FILE_NAME, LEGACY_FILE_NAME] {
                let p = fx.old_file(name, content);
                assert_eq!(fx.run(), Outcome::default(), "{name}: {content:?}");
                assert_eq!(std::fs::read_to_string(&p).unwrap(), content, "{name}: {content:?}");
                std::fs::remove_file(&p).unwrap();
            }
        }
        assert!(!fx.new.exists());
        // the empty frecency (written once without entries) is one
        fx.old_file(LEGACY_FILE_NAME, r#"{"version":1,"entries":{}}"#);
        assert!(fx.run().moved);
    }

    #[test]
    fn a_link_a_folder_a_fifo_and_a_large_file_are_never_followed_or_touched() {
        let fx = Fx::new("fm-kinds");
        for name in [FILE_NAME, LEGACY_FILE_NAME] {
            let old = fx.old.join(name);
            // a link to a frecency file: never followed, nothing moved, nothing emptied
            let victim = fx.write("elsewhere.json", OLD);
            std::os::unix::fs::symlink(&victim, &old).unwrap();
            assert_eq!(fx.run(), Outcome::default(), "{name}");
            assert!(std::fs::symlink_metadata(&old).unwrap().file_type().is_symlink());
            assert_eq!(std::fs::read_to_string(&victim).unwrap(), OLD, "the file behind the link is untouched");
            assert!(!fx.new.exists());
            std::fs::remove_file(&old).unwrap();
            // a dangling link: the same
            std::os::unix::fs::symlink(fx.root.join("nowhere"), &old).unwrap();
            assert_eq!(fx.run(), Outcome::default());
            std::fs::remove_file(&old).unwrap();
            // a folder
            std::fs::create_dir(&old).unwrap();
            assert_eq!(fx.run(), Outcome::default());
            assert!(old.is_dir());
            std::fs::remove_dir(&old).unwrap();
            // a FIFO without a writer: no blocking
            let c = std::ffi::CString::new(old.as_os_str().as_encoded_bytes()).unwrap();
            // SAFETY: a valid, NUL-terminated path
            assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
            assert_eq!(fx.run(), Outcome::default());
            std::fs::remove_file(&old).unwrap();
            // too large, although the beginning fits
            let big = format!("{{\"version\":1,\"entries\":{{}}}}{}", " ".repeat(MAX_FILE_BYTES as usize));
            std::fs::write(&old, &big).unwrap();
            assert_eq!(fx.run(), Outcome::default());
            assert_eq!(std::fs::metadata(&old).unwrap().len(), big.len() as u64);
            std::fs::remove_file(&old).unwrap();
        }
        assert!(!fx.new.exists());
    }

    /// A compromised palette plants a link under the target name. It is a name that exists (`AlreadyExists` of the link),
    /// even when it dangles, and nothing is written through it; the old copy is emptied all the same
    #[test]
    fn a_link_as_target_is_a_name_that_exists_and_is_not_followed() {
        let fx = Fx::new("fm-target-link");
        fx.new_folder();
        let planted = fx.root.join("planted-by-the-palette");
        // dangling: `Path::exists` says "absent" for this, and a write would create the file behind the link
        std::os::unix::fs::symlink(&planted, fx.new.join(FILE_NAME)).unwrap();
        let old = fx.old_file(FILE_NAME, OLD);
        let out = fx.run();
        assert_eq!(out, Outcome { found: true, moved: false, target_won: true, emptied: 1, left: 0 });
        assert!(!planted.exists(), "nothing was created behind the link");
        assert!(std::fs::symlink_metadata(fx.new.join(FILE_NAME)).unwrap().file_type().is_symlink(), "the link is left as it is");
        assert!(!old.exists(), "the old copy is emptied although the target is a link");
        assert_eq!(names(&fx.new), [FILE_NAME], "no temporary file is left");

        // a link to an existing file of the user: the same
        let fx = Fx::new("fm-target-link-file");
        fx.new_folder();
        let victim = fx.write("victim.txt", "keep");
        std::os::unix::fs::symlink(&victim, fx.new.join(FILE_NAME)).unwrap();
        fx.old_file(LEGACY_FILE_NAME, OLD);
        assert!(fx.run().target_won);
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep");

        // a folder under the target name: it exists as well
        let fx = Fx::new("fm-target-dir");
        fx.new_folder();
        std::fs::create_dir(fx.new.join(FILE_NAME)).unwrap();
        fx.old_file(FILE_NAME, OLD);
        assert!(fx.run().target_won);
        assert!(fx.new.join(FILE_NAME).is_dir());
    }

    /// The palette's folder is a link or no folder: nothing is written, nothing old is emptied
    #[test]
    fn a_folder_that_is_a_link_or_a_file_is_refused() {
        let fx = Fx::new("fm-folder-link");
        let elsewhere = fx.root.join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &fx.new).unwrap();
        let old = fx.old_file(FILE_NAME, OLD);
        let err = migrate(&fx.old, &fx.new).unwrap_err();
        assert!(format!("{err:#}").contains("is not a folder"), "{err:#}");
        assert_eq!(names(&elsewhere), Vec::<String>::new(), "nothing written through the link");
        assert_eq!(std::fs::read_to_string(&old).unwrap(), OLD, "the old copy stays");

        let fx = Fx::new("fm-folder-file");
        fx.write("state/dictate-palette", "a file");
        let old = fx.old_file(FILE_NAME, OLD);
        assert!(migrate(&fx.old, &fx.new).is_err());
        assert_eq!(std::fs::read_to_string(&old).unwrap(), OLD);
    }

    /// The daemon makes the one folder; the state folder above it must exist already (no `mkdir -p`)
    #[test]
    fn the_folder_is_made_private_and_not_recursively() {
        let fx = Fx::new("fm-folder");
        fx.old_file(FILE_NAME, OLD);
        let deep = fx.root.join("no-state-folder/dictate-palette");
        let err = migrate(&fx.old, &deep).unwrap_err();
        assert!(format!("{err:#}").contains("creating"), "{err:#}");
        assert!(!fx.root.join("no-state-folder").exists(), "no parent made");
        assert_eq!(std::fs::read_to_string(fx.old.join(FILE_NAME)).unwrap(), OLD, "the old copy stays");
        // an existing folder keeps its mode: the daemon never chmods in the palette's folder
        fx.new_folder();
        std::fs::set_permissions(&fx.new, std::fs::Permissions::from_mode(0o750)).unwrap();
        assert!(fx.run().moved);
        assert_eq!(mode(&fx.new), 0o750);
    }

    /// Review of 10b-2, S1: a temporary name that is taken (a leftover of a crash, a planted name) is no target. The old copy
    /// is not emptied, the migration fails, and no planted name is touched.
    #[test]
    fn taken_temporary_names_are_no_target_and_the_old_copy_stays() {
        let fx = Fx::new("fm-taken-temp");
        fx.new_folder();
        let old = fx.old_file(FILE_NAME, OLD);
        let pid = std::process::id();
        // every name that `write_new` tries: 4096 are more than any counter of a test process reaches
        for n in 0..4096 {
            std::fs::write(fx.new.join(format!(".{FILE_NAME}.tmp-{pid}-{n}")), "planted").unwrap();
        }
        let before = names(&fx.new);
        let err = migrate(&fx.old, &fx.new).unwrap_err();
        assert!(format!("{err:#}").contains("temporary name"), "{err:#}");
        assert_eq!(std::fs::read_to_string(&old).unwrap(), OLD, "the old copy is whole");
        assert!(!fx.new.join(FILE_NAME).exists(), "no target was written");
        assert_eq!(names(&fx.new), before, "no name of the palette's folder was removed or added");
        assert_eq!(std::fs::read_to_string(fx.new.join(format!(".{FILE_NAME}.tmp-{pid}-0"))).unwrap(), "planted");
    }

    /// Review of 10b-2, N7: a folder that cannot be synced ends the migration before anything old is emptied
    #[test]
    fn a_failed_fsync_of_the_folder_keeps_the_old_copy() {
        let fx = Fx::new("fm-sync-fails");
        let old = fx.old_file(FILE_NAME, OLD);
        let legacy = fx.old_file(LEGACY_FILE_NAME, OLD);
        let hooks = Hooks { sync_dir: Some(Box::new(|_| Err(std::io::Error::other("injected fsync failure")))), ..Hooks::default() };
        let err = migrate_with(&fx.old, &fx.new, hooks).unwrap_err();
        assert!(format!("{err:#}").contains("injected fsync failure"), "{err:#}");
        assert_eq!(std::fs::read_to_string(&old).unwrap(), OLD);
        assert_eq!(std::fs::read_to_string(&legacy).unwrap(), OLD);
        // the next start: the target stands, the old copies are emptied
        let out = fx.run();
        assert!(out.target_won && out.emptied == 2, "{out:?}");
    }

    /// A crash after `write_new` and before the emptying: both files exist, the next start finishes the job
    #[test]
    fn a_crash_between_the_move_and_the_emptying_is_safe_to_rerun() {
        let fx = Fx::new("fm-crash");
        let old = fx.old_file(FILE_NAME, OLD);
        let hooks = Hooks { before_empty: Some(Box::new(|| anyhow::bail!("crash"))), ..Hooks::default() };
        assert!(migrate_with(&fx.old, &fx.new, hooks).is_err());
        assert_eq!(std::fs::read_to_string(fx.new.join(FILE_NAME)).unwrap(), OLD, "the new copy is complete");
        assert_eq!(std::fs::read_to_string(&old).unwrap(), OLD, "the old copy is whole");
        // the rerun: the target exists and wins, the old copy is emptied, nothing changes in the target
        let out = fx.run();
        assert_eq!(out, Outcome { found: true, moved: false, target_won: true, emptied: 1, left: 0 });
        assert_eq!(std::fs::read_to_string(fx.new.join(FILE_NAME)).unwrap(), OLD);
        assert!(!old.exists());
        assert_eq!(fx.run(), Outcome::default());
    }

    /// The order: the new copy stands (written, folder synced) before anything old is touched
    #[test]
    fn the_old_copy_is_emptied_only_after_the_new_one_stands() {
        let fx = Fx::new("fm-order");
        let old = fx.old_file(LEGACY_FILE_NAME, OLD);
        let (new, old2) = (fx.new.join(FILE_NAME), old.clone());
        let seen = std::cell::Cell::new(false);
        let hooks = Hooks {
            before_empty: Some(Box::new(|| {
                assert_eq!(std::fs::read_to_string(&new).unwrap(), OLD, "the new copy stands first");
                assert_eq!(std::fs::read_to_string(&old2).unwrap(), OLD, "the old copy is still whole");
                seen.set(true);
                Ok(())
            })),
            ..Hooks::default()
        };
        assert!(migrate_with(&fx.old, &fx.new, hooks).unwrap().moved);
        assert!(seen.get(), "the hook ran");
        assert_eq!(std::fs::metadata(&old).unwrap().len(), 0);
    }

    /// A failed move (the folder cannot be written) leaves the old copy whole
    #[test]
    fn a_failed_write_leaves_the_old_copy_alone() {
        let fx = Fx::new("fm-write-fails");
        fx.new_folder();
        std::fs::set_permissions(&fx.new, std::fs::Permissions::from_mode(0o500)).unwrap();
        let old = fx.old_file(FILE_NAME, OLD);
        // a process with the rights of root would write anyway; the tests run as the user
        let result = migrate(&fx.old, &fx.new);
        std::fs::set_permissions(&fx.new, std::fs::Permissions::from_mode(0o700)).unwrap();
        if result.is_ok() {
            return;
        }
        assert_eq!(std::fs::read_to_string(&old).unwrap(), OLD);
        assert_eq!(names(&fx.new), Vec::<String>::new());
    }

    /// Noctalia replaces `palette.json` while the frecency is moved: the colour file stays, the frecency is saved
    #[test]
    fn a_colour_file_that_replaces_the_old_one_meanwhile_stays() {
        let fx = Fx::new("fm-race-before");
        fx.old_file(LEGACY_FILE_NAME, OLD);
        let old_dir = fx.old.clone();
        let root = &fx.root;
        let replace = || {
            let tmp = root.join("state/dictate/.palette.json.noctalia");
            std::fs::write(&tmp, COLORS).unwrap();
            std::fs::rename(tmp, old_dir.join(LEGACY_FILE_NAME)).unwrap();
        };
        let hooks = Hooks { before_check: Some(Box::new(replace)), ..Hooks::default() };
        let out = migrate_with(&fx.old, &fx.new, hooks).unwrap();
        assert_eq!(out, Outcome { found: true, moved: true, target_won: false, emptied: 0, left: 1 });
        assert_eq!(std::fs::read_to_string(fx.old.join(LEGACY_FILE_NAME)).unwrap(), COLORS, "the colour file stays");
        assert_eq!(std::fs::read_to_string(fx.new.join(FILE_NAME)).unwrap(), OLD, "the frecency is saved");

        // written in place (the same inode, another length): left as well
        let fx = Fx::new("fm-race-inplace");
        fx.old_file(LEGACY_FILE_NAME, OLD);
        let path = fx.old.join(LEGACY_FILE_NAME);
        let hooks = Hooks { before_check: Some(Box::new(|| std::fs::write(&path, COLORS).unwrap())), ..Hooks::default() };
        let out = migrate_with(&fx.old, &fx.new, hooks).unwrap();
        assert_eq!((out.moved, out.emptied, out.left), (true, 0, 1));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), COLORS);
    }

    /// Replaced after the check, before the emptying: the descriptor still names the old inode, the new file is untouched
    #[test]
    fn a_colour_file_renamed_in_after_the_check_survives() {
        let fx = Fx::new("fm-race-after");
        fx.old_file(LEGACY_FILE_NAME, OLD);
        let old_dir = fx.old.clone();
        let root = &fx.root;
        let replace = || {
            let tmp = root.join("state/dictate/.palette.json.noctalia");
            std::fs::write(&tmp, COLORS).unwrap();
            std::fs::rename(tmp, old_dir.join(LEGACY_FILE_NAME)).unwrap();
        };
        let hooks = Hooks { after_check: Some(Box::new(replace)), ..Hooks::default() };
        let out = migrate_with(&fx.old, &fx.new, hooks).unwrap();
        assert!(out.moved);
        assert_eq!(std::fs::read_to_string(fx.old.join(LEGACY_FILE_NAME)).unwrap(), COLORS, "the colour file stays");
        assert_eq!(std::fs::read_to_string(fx.new.join(FILE_NAME)).unwrap(), OLD);
        assert_eq!(names(&fx.old), [LEGACY_FILE_NAME]);
    }

    /// A second name of the old file would be emptied with it: the file stays and the move is reported as it is
    #[test]
    fn an_old_file_with_a_second_name_stays() {
        let fx = Fx::new("fm-second-name");
        let old = fx.old_file(LEGACY_FILE_NAME, OLD);
        let other = fx.root.join("other-name.json");
        std::fs::hard_link(&old, &other).unwrap();
        let out = fx.run();
        assert_eq!(out, Outcome { found: true, moved: true, target_won: false, emptied: 0, left: 1 });
        assert_eq!(std::fs::read_to_string(&old).unwrap(), OLD);
        assert_eq!(std::fs::read_to_string(&other).unwrap(), OLD, "the second name is untouched");
        assert_eq!(std::fs::read_to_string(fx.new.join(FILE_NAME)).unwrap(), OLD, "the frecency is saved all the same");
        // the next start: the target wins, the old copy still cannot be emptied
        let out = fx.run();
        assert_eq!((out.moved, out.target_won, out.emptied, out.left), (false, true, 0, 1));

        // the old frecency.json with a second name keeps its name too
        let fx = Fx::new("fm-second-name-frecency");
        let old = fx.old_file(FILE_NAME, OLD);
        std::fs::hard_link(&old, fx.root.join("other.json")).unwrap();
        assert_eq!(fx.run().left, 1);
        assert_eq!(std::fs::read_to_string(&old).unwrap(), OLD);
    }

    /// The old `frecency.json` is replaced by a link after it was emptied: the name is not removed under the link
    #[test]
    fn the_name_of_an_emptied_frecency_json_is_removed_only_while_it_still_is_that_file() {
        let fx = Fx::new("fm-name");
        let old = fx.old_file(FILE_NAME, OLD);
        let victim = fx.write("elsewhere.json", OLD);
        let (old2, victim2) = (old.clone(), victim.clone());
        // `after_check` runs before the emptying; the swap there models a writer that is faster than the removal
        let hooks = Hooks {
            after_check: Some(Box::new(move || {
                std::fs::remove_file(&old2).unwrap();
                std::os::unix::fs::symlink(&victim2, &old2).unwrap();
            })),
            ..Hooks::default()
        };
        let out = migrate_with(&fx.old, &fx.new, hooks).unwrap();
        assert!(out.moved);
        assert!(std::fs::symlink_metadata(&old).unwrap().file_type().is_symlink(), "the link that took the name stays");
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), OLD, "and what it points to is untouched");
    }

    #[test]
    fn the_migration_logs_no_content() {
        // the outcome is counts only, and `Old` wipes what it read when it drops
        let fx = Fx::new("fm-log");
        fx.old_file(FILE_NAME, OLD);
        let out = fx.run();
        let line = format!("{out:?}");
        assert!(!line.contains("firefox") && !line.contains("count"), "{line}");
    }
}
