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

use super::test_dir::TestDir;
use super::*;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::time::Duration;

/// An old file with a key of every home (synthetic).
const OLD: &str = "language = \"en\"\nthreads = 8\n[features]\nai = true\nactions = true\n[typing]\ndelay_ms = 5\n\
    [ai]\nprovider = \"anthropic\"\napi_key_file = \"~/keys/ai\"\nmodel = \"m-ai\"\ndefault_mode = \"mine\"\nremoved_modes = [\"email\"]\n[ai.modes]\nmine = \"Do it.\"\n\
    [actions]\nmodel = \"m-act\"\nmax_chars = 200\nterminal_classes = [\"foot\"]\n[actions.prompts]\nexplain = \"Short.\"\n\
    [palette]\nenabled = false\nmodel = \"m-pal\"\n[diagnose]\nenabled = true\nrounds = 2\n[[diagnose.ping_targets]]\nname = \"nas\"\naddress = \"192.0.2.1\"\n";

const READERS: [Reader; 5] = [Reader::Dictation, Reader::Text, Reader::Actions, Reader::Palette, Reader::Diagnose];

fn set(name: &str, old: Option<&str>) -> (TestDir, ConfigSet) {
    let dir = TestDir::new(&format!("config-files-{name}"));
    let base = dir.join(OLD_NAME);
    if let Some(t) = old {
        std::fs::write(&base, t).unwrap();
    }
    (dir, ConfigSet::of(&base))
}

fn put(s: &ConfigSet, f: File, text: &str) {
    std::fs::write(s.path(f).unwrap(), text).unwrap();
}

fn put_seed(s: &ConfigSet, f: File) {
    put(s, f, &toml::to_string_pretty(&s.seed(f).unwrap()).unwrap());
}

fn table(text: &str) -> Table {
    toml::from_str(text).unwrap()
}

fn mode(p: &Path) -> u32 {
    std::fs::metadata(p).unwrap().permissions().mode() & 0o777
}

#[test]
fn without_new_files_every_reader_gets_the_old_file() {
    let (_d, s) = set("old", Some(OLD));
    for r in READERS {
        let c = s.compose(r).unwrap();
        assert_eq!((c.doc, c.text_model.as_str()), (table(OLD), ""), "{r:?}");
    }
    let (_d, none) = set("none", None);
    assert_eq!(none.compose(Reader::Dictation).unwrap(), Composed::default());
}

/// Whatever subset of the new files exists, filled with the values of the old one, every reader sees the old values for
/// the keys it reads.
#[test]
fn any_subset_of_new_files_with_the_old_values_reads_the_same() {
    for bits in 0..64u32 {
        let (_d, s) = set("subset", Some(OLD));
        let files: Vec<File> = File::ALL.into_iter().enumerate().filter(|(i, _)| bits >> i & 1 == 1).map(|(_, f)| f).collect();
        files.iter().for_each(|f| put_seed(&s, *f));
        let (whole, at) = (table(OLD), |t: &Table, a: &str, b: &str| t.get(a).and_then(|v| v.get(b)).cloned());
        for r in READERS {
            let got = s.compose(r).unwrap().doc;
            for f in SECTIONS.into_iter().filter(|f| r.reads().contains(f)) {
                let section = f.section().unwrap();
                let (mut x, mut y) = (got.get(section).cloned().unwrap(), whole[section].clone());
                if !r.reads().contains(&File::Dictate) {
                    // the terminals live in dictate.toml, which this reader does not read
                    x.as_table_mut().unwrap().remove("terminal_classes");
                    y.as_table_mut().unwrap().remove("terminal_classes");
                }
                assert_eq!(x, y, "{r:?} {section} {files:?}");
            }
        }
        for r in [Reader::Dictation, Reader::Actions] {
            let got = s.compose(r).unwrap().doc;
            assert_eq!(got.get("language"), whole.get("language"), "{r:?} {files:?}");
            assert_eq!(at(&got, "actions", "terminal_classes"), at(&whole, "actions", "terminal_classes"), "{r:?} {files:?}");
        }
        let d = s.compose(Reader::Dictation).unwrap().doc;
        assert_eq!((d.get("threads"), at(&d, "features", "ai"), d.get("typing")), (whole.get("threads"), at(&whole, "features", "ai"), whole.get("typing")));
        assert_eq!(at(&s.compose(Reader::Actions).unwrap().doc, "features", "actions"), Some(Value::Boolean(true)), "{files:?}");
    }
}

#[test]
fn a_new_file_wins_as_a_whole_and_the_old_one_is_not_needed_afterwards() {
    let (_d, s) = set("wins", Some(OLD));
    put(&s, File::Actions, "schema_version = 2\nmax_chars = 300\n");
    let c = s.compose(Reader::Actions).unwrap();
    assert_eq!(c.doc["actions"].get("max_chars"), Some(&Value::Integer(300)));
    // a key the new file does not set is its default, not the value of the old file; the switch is off then
    assert!(c.doc["actions"].get("model").is_none() && c.doc["features"].get("actions").is_none());
    assert!(c.has(File::Actions) && !c.has(File::Palette));
    // dictation does not read the file of a tool, only its own list of terminals
    let d = s.compose(Reader::Dictation).unwrap().doc;
    assert_eq!(d["actions"], Value::Table(table("terminal_classes = [\"foot\"]")));

    File::ALL.into_iter().for_each(|f| put(&s, f, "schema_version = 2\n"));
    std::fs::write(s.base(), "not = = toml").unwrap();
    for r in READERS {
        assert!(s.compose(r).is_ok(), "{r:?} must not read the old file");
    }
}

#[test]
fn a_mistake_in_another_programs_file_does_not_matter() {
    let (_d, s) = set("other", Some(OLD));
    put(&s, File::Palette, "PRIVATE = = 1");
    for r in [Reader::Dictation, Reader::Text, Reader::Diagnose] {
        assert!(s.compose(r).is_ok(), "{r:?}");
    }
    for r in [Reader::Palette, Reader::Actions] {
        let e = s.compose(r).unwrap_err();
        assert!(e.contains("palette.toml: not a valid TOML file (line 1: ") && !e.contains("PRIVATE"), "{e}");
    }
}

#[test]
fn a_key_has_one_home_and_errors_quote_no_value() {
    let (_d, s) = set("home", Some(OLD));
    for (file, reader, text, want) in [
        (File::Actions, Reader::Actions, "model = \"PRIVATE\"", "actions.toml: model: the model of this program is the key model of its section [ai]"),
        (File::Actions, Reader::Actions, "[ai]\nendpoint = \"PRIVATE\"", "actions.toml: ai: only model can be set here, everything else belongs in ai.toml"),
        (File::Actions, Reader::Actions, "[ai]\nmodel = \"m\"\napi_key_file = \"PRIVATE\"", "actions.toml: ai: only model can be set here"),
        (File::Actions, Reader::Actions, "terminal_classes = []", "belongs in dictate.toml (typing.terminal_classes)"),
        (File::Palette, Reader::Palette, "[ai]\nmodel = [\"PRIVATE\"]", "palette.toml: ai.model: a value of the wrong type"),
        (File::Diagnose, Reader::Diagnose, "ai = \"PRIVATE\"", "diagnose.toml: ai: must be a table"),
        (File::Text, Reader::Text, "timeout_ms = 5", "text.toml: only the section [ai] with the key model"),
        (File::Dictate, Reader::Dictation, "[ai]\nmodel = \"PRIVATE\"", "dictate.toml: ai: belongs in ai.toml"),
        (File::Dictate, Reader::Dictation, "[features]\nactions = true", "dictate.toml: features.actions: belongs in actions.toml (enabled)"),
    ] {
        put(&s, file, &format!("schema_version = 2\n{text}\n"));
        let e = s.compose(reader).unwrap_err();
        assert!(e.contains(want) && !e.contains("PRIVATE"), "{text}: {e}");
        std::fs::remove_file(s.path(file).unwrap()).unwrap();
    }
    for (text, want) in [("", "must be 2"), ("schema_version = 3", "newer version"), ("schema_version = \"2\"", "must be 2")] {
        put(&s, File::Ai, text);
        let e = s.compose(Reader::Text).unwrap_err();
        assert!(e.contains("ai.toml: schema_version") && e.contains(want), "{e}");
    }
}

#[test]
fn only_a_file_named_config_toml_has_new_files_next_to_it() {
    let (d, s) = set("single", Some(OLD));
    File::ALL.into_iter().for_each(|f| put(&s, f, "schema_version = 2\n"));
    let own = d.join("mine.toml");
    std::fs::write(&own, OLD).unwrap();
    let single = ConfigSet::of(&own);
    assert_eq!(single.compose(Reader::Dictation).unwrap().doc, table(OLD));
    assert_eq!((single.path(File::Ai), single.dictation_file()), (None, own));
    assert!(single.update(File::Ai, |_| Ok(()), |_| Ok(())).unwrap_err().contains("holds every section"));
    // a new file given as `--config` is no old file
    let e = ConfigSet::of(&s.path(File::Dictate).unwrap()).compose(Reader::Dictation).unwrap_err();
    assert!(e.contains("name the config.toml of its folder"), "{e}");
}

#[test]
fn the_home_of_a_field_is_named() {
    let (_d, s) = set("homes", Some(OLD));
    assert_eq!(s.home_of("ai.model"), s.base());
    put(&s, File::Ai, "schema_version = 2\n");
    put(&s, File::Actions, "schema_version = 2\n");
    for (field, home) in [
        ("ai.modes.x", "ai.toml"),
        ("actions: unknown", "actions.toml"),
        ("features.actions", "actions.toml"),
        ("palette.model", OLD_NAME),
        ("actions.terminal_classes[0]", OLD_NAME),
    ] {
        assert_eq!(s.home_of(field).file_name().unwrap(), home, "{field}");
    }
    assert_eq!(s.home_of("threads").file_name().unwrap(), OLD_NAME);
    put(&s, File::Dictate, "schema_version = 2\n");
    assert_eq!(s.home_of("threads").file_name().unwrap(), "dictate.toml");
}

fn set_key(doc: &mut toml_edit::DocumentMut, key: &str, v: i64) -> Result<(), String> {
    doc.insert(key, toml_edit::value(v));
    Ok(())
}

#[test]
fn update_starts_from_the_old_values_and_leaves_the_old_file_alone() {
    let (d, s) = set("update", Some(OLD));
    s.update(File::Ai, |doc| set_key(doc, "timeout_ms", 9000), |_| Ok(())).unwrap();
    let p = s.path(File::Ai).unwrap();
    let mut want = s.seed(File::Ai).unwrap();
    want.insert("timeout_ms".into(), Value::Integer(9000));
    assert_eq!(table(&std::fs::read_to_string(&p).unwrap()), want);
    assert_eq!(std::fs::read_to_string(s.base()).unwrap(), OLD);
    assert_eq!((mode(&p), mode(&d.join("ai.toml.lock"))), (0o600, 0o600));
    // comments and order of an existing file stay; the same values write nothing
    std::fs::write(&p, "# mine\nschema_version = 2\ntimeout_ms = 1 # why\n").unwrap();
    s.update(
        File::Ai,
        |doc| {
            doc["timeout_ms"] = toml_edit::value(2);
            Ok(())
        },
        |_| Ok(()),
    )
    .unwrap();
    assert!(std::fs::read_to_string(&p).unwrap().starts_with("# mine\nschema_version = 2\ntimeout_ms = 2"));
    let before = std::fs::metadata(&p).unwrap().modified().unwrap();
    s.update(File::Ai, |_| Ok(()), |_| Ok(())).unwrap();
    assert_eq!(std::fs::metadata(&p).unwrap().modified().unwrap(), before);
}

#[test]
fn a_failed_change_or_check_writes_nothing() {
    let (_d, s) = set("fails", Some(OLD));
    let p = s.path(File::Ai).unwrap();
    assert_eq!(s.update(File::Ai, |_| Err("no".into()), |_| Ok(())), Err("no".into()));
    assert_eq!(s.update(File::Ai, |d| set_key(d, "a", 1), |_| Err("bad".into())), Err("bad".into()));
    assert!(!p.exists());
    std::fs::write(&p, "PRIVATE = = 1").unwrap();
    let e = s.update(File::Ai, |_| Ok(()), |_| Ok(())).unwrap_err();
    assert!(e.contains("ai.toml: not a valid TOML file") && !e.contains("PRIVATE"), "{e}");
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "PRIVATE = = 1");
}

#[test]
fn links_are_never_followed_for_writing() {
    let (d, s) = set("links", Some(OLD));
    let (p, target) = (s.path(File::Ai).unwrap(), d.join("elsewhere"));
    for exists in [true, false] {
        if exists {
            std::fs::write(&target, "schema_version = 2\n").unwrap();
        } else {
            std::fs::remove_file(&target).unwrap();
        }
        symlink(&target, &p).unwrap();
        let e = s.update(File::Ai, |d| set_key(d, "a", 1), |_| Ok(())).unwrap_err();
        assert!(e.contains("is a link"), "{e}");
        assert!(std::fs::symlink_metadata(&p).unwrap().is_symlink() && target.exists() == exists);
        // a dangling link is an error for a reader, not a silent way back to the old file
        assert_eq!(s.compose(Reader::Text).is_ok(), exists);
        std::fs::remove_file(&p).unwrap();
    }
    symlink(&target, d.join("ai.toml.lock")).unwrap();
    assert!(s.update(File::Ai, |d| set_key(d, "a", 1), |_| Ok(())).unwrap_err().contains("ai.toml.lock is a link"));
    assert!(!target.exists() && !p.exists());
    // the way out takes the mark away: the message says before what holds then, but only where that is so
    let e = |file| s.update(file, |d| set_key(d, "a", 1), |_| Ok(())).unwrap_err();
    assert!(e(File::Ai).contains("Until the next save the old section [ai] of config.toml with its provider holds again"), "{}", e(File::Ai));
    std::fs::write(&p, "schema_version = 2\n").unwrap();
    assert!(e(File::Ai).contains("Delete it") && !e(File::Ai).contains("[ai]"), "{}", e(File::Ai));
    std::fs::remove_file(&p).unwrap();
    symlink(&target, d.join("text.toml.lock")).unwrap();
    assert!(e(File::Text).contains("Delete it") && !e(File::Text).contains("[ai]"), "{}", e(File::Text));
}

#[test]
fn a_held_lock_ends_in_an_error_and_not_in_a_write() {
    let (_d, s) = set("held", None);
    let held = s.lock(File::Ai).unwrap();
    let e = s.lock_within(File::Ai, Duration::from_millis(50)).unwrap_err();
    assert!(e.contains("being saved by another program"), "{e}");
    s.lock_within(File::Actions, Duration::ZERO).unwrap();
    // A process that is just starting has a copy of the lock until it runs its own program. Another test does that at times; here
    // one always does, for half a second.
    let starting = std::thread::spawn(|| {
        use std::os::unix::process::CommandExt;
        let mut c = std::process::Command::new("true");
        // SAFETY: only sleeps, which is allowed between fork and exec
        unsafe {
            c.pre_exec(|| {
                libc::usleep(500_000);
                Ok(())
            })
        };
        c.status()
    });
    std::thread::sleep(Duration::from_millis(200));
    drop(held);
    s.lock_within(File::Ai, Duration::from_secs(5)).unwrap();
    starting.join().unwrap().unwrap();
}

const CHILD: &str = "DICTATE_CONFIG_FILES_TEST_WRITER";
const ROUNDS: i64 = 100;

/// Not a test of its own: the second process of `two_processes_lose_no_change`.
#[test]
fn writer_child() {
    let Some(v) = std::env::var_os(CHILD) else { return };
    let (key, base) = v.to_str().unwrap().split_once(':').unwrap();
    let s = ConfigSet::of(Path::new(base));
    for i in 1..=ROUNDS {
        s.update(
            File::Ai,
            |d| {
                // every write builds on the one before it: a lost one would show as a gap
                assert_eq!(d.get(key).and_then(|v| v.as_integer()).unwrap_or(0), i - 1, "a change of {key} was lost");
                set_key(d, key, i)
            },
            |_| Ok(()),
        )
        .unwrap();
    }
}

#[test]
fn two_processes_lose_no_change() {
    let (d, s) = set("two", Some(OLD));
    let mut children: Vec<_> = ["first", "second"]
        .iter()
        .map(|key| {
            std::process::Command::new(std::env::current_exe().unwrap())
                .args(["tests::writer_child", "--exact"])
                .env(CHILD, format!("{key}:{}", s.base().display()))
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap()
        })
        .collect();
    // a reader never sees half a file meanwhile
    let mut reads = 0;
    while children.iter_mut().any(|c| c.try_wait().unwrap().is_none()) {
        if let Some(t) = s.read(File::Ai).unwrap() {
            assert_eq!(table(&t).get("provider"), Some(&Value::String("anthropic".into())), "a half-written file");
            reads += 1;
        }
    }
    assert!(children.iter_mut().all(|c| c.wait().unwrap().success()) && reads > 0);
    let end = table(&s.read(File::Ai).unwrap().unwrap());
    assert_eq!((end["first"].as_integer(), end["second"].as_integer()), (Some(ROUNDS), Some(ROUNDS)));
    let mut left: Vec<_> = std::fs::read_dir(d.path()).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    left.sort();
    assert_eq!(left, ["ai.toml", "ai.toml.lock", OLD_NAME], "no temporary file is left");
}

/// While nobody has new files, the old one is read as ever; a line that is no TOML is named by its number.
#[test]
fn the_old_file_alone_reads_as_before() {
    let (_d, s) = set("old-messages", Some("PRIVATE = = 1\n"));
    let e = s.compose(Reader::Text).unwrap_err();
    let said = "PRIVATE = = 1\n".parse::<Table>().unwrap_err().message().trim().to_string();
    assert_eq!(e, format!("{}: not a valid TOML file (line 1: {said})", s.base().display()));
    // a key that the tools never looked at
    std::fs::write(s.base(), "schema_version = 2\n[ai]\nmodel = \"m\"\n").unwrap();
    assert_eq!(s.compose(Reader::Text).unwrap().doc["ai"]["model"].as_str(), Some("m"));
}

/// The line of a key in the file it stands in, whatever its place in the old shape.
#[test]
fn the_line_of_a_key_is_the_one_in_its_own_file() {
    let (_dir, s) = set("lines", Some(OLD));
    let line = |s: &ConfigSet, reader: Reader, path: &[&str]| s.compose(reader).unwrap().line_of(path);
    let old = |key: &str| OLD.lines().position(|l| l.starts_with(key)).map(|i| i + 1);
    let paths: [(&[&str], &str); 7] = [
        (&["threads"], "threads"),
        (&["ai", "modes", "mine"], "mine"),
        (&["actions", "terminal_classes"], "terminal_classes"),
        (&["features", "actions"], "actions"),
        (&["typing"], "[typing]"),
        (&["diagnose", "ping_targets", "0", "address"], "address"),
        (&["palette", "enabled"], "enabled"),
    ];
    for (path, key) in paths {
        assert!(old(key).is_some() && line(&s, Reader::Dictation, path) == old(key), "{path:?}");
    }
    for path in [&["nothing"][..], &["ai", "nothing"], &["threads", "0"], &["diagnose", "ping_targets", "1"], &["diagnose", "ping_targets", "x"], &[]] {
        assert_eq!(line(&s, Reader::Dictation, path), None, "{path:?}");
    }

    put(&s, File::Ai, "schema_version = 2\n\n[modes]\nmine = \"x\"\n");
    put(&s, File::Actions, "schema_version = 2\nenabled = true\n[ai]\nmodel = \"m\"\n");
    assert_eq!(line(&s, Reader::Actions, &["ai", "modes", "mine"]), Some(4));
    assert_eq!(line(&s, Reader::Actions, &["features", "actions"]), Some(2));
    assert_eq!(line(&s, Reader::Actions, &["actions", "model"]), Some(4));
    assert_eq!(line(&s, Reader::Actions, &["actions", "terminal_classes", "0"]), old("terminal_classes"));
    put(&s, File::Dictate, "schema_version = 2\n\n[typing]\nterminal_classes = [\n  \"foot\",\n  \"kitty\",\n]\n");
    assert_eq!(line(&s, Reader::Actions, &["actions", "terminal_classes", "1"]), Some(6));
    assert_eq!(line(&s, Reader::Dictation, &["typing"]), Some(3));
    // a file that this reader does not read has no line
    assert_eq!(line(&s, Reader::Dictation, &["actions", "model"]), None);
    assert!(!format!("{:?}", ConfigSet::of(s.base()).compose(Reader::Actions).unwrap().texts).contains("kitty"));
    // Windows line ends and a byte order mark
    assert_eq!(line_of("\u{feff}a = 1\r\n\r\nb.c = 2\r\n", &["b", "c"]), Some(3));
}

/// Once a program has written `ai.toml`, its loss is no way back to the old section, and nothing takes over from it again.
#[test]
fn a_written_ai_file_that_is_gone_is_lost() {
    let (d, s) = set("lost", Some(OLD));
    let ai = s.path(File::Ai).unwrap();
    let ok = |s: &ConfigSet| s.update(File::Ai, |_| Ok(()), |_| Ok(()));
    assert!(!s.lost(File::Ai) && s.compose(Reader::Text).unwrap().ai_off.is_none());
    // a first write that fails leaves everything as it was
    assert!(s.update(File::Ai, |_| Ok(()), |_| Err("bad".into())).is_err());
    assert!(!s.lost(File::Ai) && s.compose(Reader::Text).unwrap().doc["ai"]["provider"].as_str() == Some("anthropic"));

    ok(&s).unwrap();
    assert!(!s.lost(File::Ai) && s.compose(Reader::Text).unwrap().ai_off.is_none());
    std::fs::remove_file(&ai).unwrap();
    assert!(s.lost(File::Ai));
    for (own, reader) in [false, true].into_iter().flat_map(|own| READERS.map(|r| (own, r))) {
        if own {
            put_seed(&s, File::Dictate);
        }
        let c = s.compose(reader).unwrap();
        assert!(c.doc.get("ai").is_none() && !c.has(File::Ai), "{reader:?}: {:?}", c.doc);
        let why = c.ai_off.unwrap();
        assert!(why.contains(&format!("{} is missing", ai.display())) && why.contains("ai.toml.lock"), "{why}");
        // only what works: dictation saves no AI settings while the file is missing, the window of dictate-text does
        assert!(why.contains("Put it back, save the AI settings in `dictate-text settings`, or delete"), "{why}");
        assert!(why.ends_with("of config.toml. Its old values then apply again, even another provider"), "{why}");
    }
    // the settings start anew, without the old provider and its key file
    assert_eq!(s.seed(File::Ai).unwrap(), table("schema_version = 2\n"));
    s.update(File::Ai, |doc| set_key(doc, "timeout_ms", 9000), |_| Ok(())).unwrap();
    assert_eq!(table(&std::fs::read_to_string(&ai).unwrap()), table("schema_version = 2\ntimeout_ms = 9000\n"));
    assert!(!s.lost(File::Ai));

    // a file made by hand counts from the first write of a program on; without both files the old one is back
    std::fs::remove_file(&ai).unwrap();
    std::fs::remove_file(d.join("ai.toml.lock")).unwrap();
    assert!(!s.lost(File::Ai) && s.compose(Reader::Text).unwrap().doc["ai"]["provider"].as_str() == Some("anthropic"));
    put(&s, File::Ai, "schema_version = 2\n");
    ok(&s).unwrap();
    std::fs::remove_file(&ai).unwrap();
    assert!(s.lost(File::Ai));
}

/// Files under the care of a dotfile manager: whatever stands in the place of the lock file is a mark, except the empty regular
/// file that a writer leaves which has written nothing yet.
#[test]
fn everything_but_an_empty_lock_file_is_a_mark() {
    let (d, s) = set("marks", Some(OLD));
    let lock = d.join("ai.toml.lock");
    let old_provider = || s.compose(Reader::Text).unwrap().doc.get("ai").is_some();
    assert!(!s.lost(File::Ai) && old_provider(), "nothing there");
    std::fs::write(&lock, "").unwrap();
    assert!(!s.lost(File::Ai) && old_provider(), "empty");
    std::fs::rename(&lock, d.join("empty")).unwrap();
    std::fs::write(d.join("full"), "x").unwrap();
    for target in ["full", "empty", "nowhere"] {
        symlink(d.join(target), &lock).unwrap();
        assert!(s.lost(File::Ai) && !old_provider(), "a link to {target}");
        let e = s.update(File::Ai, |_| Ok(()), |_| Ok(())).unwrap_err();
        assert!(e.contains(&format!("{} is a link or no regular file. Delete it", lock.display())), "{e}");
        std::fs::remove_file(&lock).unwrap();
    }
    std::fs::create_dir(&lock).unwrap();
    assert!(s.lost(File::Ai) && !old_provider(), "a folder");
}

/// The same for the file of a tool: the tool stops and says why, instead of going back to values that the user has replaced. The
/// other readers go on without that section.
#[test]
fn a_written_file_of_a_tool_that_is_gone_stops_the_tool() {
    for (file, reader, program, even) in [
        (File::Actions, Reader::Actions, "dictate-actions", ", even a weaker `secrets`"),
        (File::Palette, Reader::Palette, "dictate-palette", ""),
        (File::Diagnose, Reader::Diagnose, "dictate-diagnose", ", even a `pseudonymize` that is switched off"),
    ] {
        let (d, s) = set(&format!("lost-{program}"), Some(OLD));
        let (section, path) = (file.section().unwrap(), s.path(file).unwrap());
        let before = s.compose(reader).unwrap();
        // a write that fails, and a file made by hand, leave no mark
        assert!(s.update(file, |_| Ok(()), |_| Err("bad".into())).is_err());
        put_seed(&s, file);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(s.compose(reader).unwrap(), before, "{program}: nothing was written");

        s.update(file, |_| Ok(()), |_| Ok(())).unwrap();
        std::fs::remove_file(&path).unwrap();
        for own in [false, true] {
            if own {
                put_seed(&s, File::Dictate);
            }
            let e = s.compose(reader).unwrap_err();
            let ways = format!(
                "Put it back, save the settings in `{program} settings`, or delete {}.lock too to use the section [{section}] of {OLD_NAME}. Its old values then \
                 apply again{even}",
                path.display()
            );
            assert!(e.starts_with(&format!("{} is missing", path.display())) && e.ends_with(&ways), "{e}");
            for other in READERS.into_iter().filter(|r| *r != reader) {
                let doc = s.compose(other).unwrap().doc;
                let left: Vec<&str> = doc.get(section).and_then(Value::as_table).map(|t| t.keys().map(String::as_str).collect()).unwrap_or_default();
                assert!(left.iter().all(|k| *k == "terminal_classes"), "{other:?}: {left:?}");
                if file == File::Actions {
                    assert!(doc.get("features").and_then(|f| f.get("actions")).is_none(), "{other:?}");
                }
            }
            if !own && file == File::Actions {
                let terminals = |c: &Composed| c.doc["actions"]["terminal_classes"].clone();
                assert_eq!(terminals(&s.compose(Reader::Dictation).unwrap()), terminals(&before), "the terminals belong to dictation");
            }
        }
        // the settings start anew, and the new text can be checked before it is written
        assert_eq!(s.seed(file).unwrap(), table("schema_version = 2\n"));
        s.compose_with(reader, Some((Some(file), "schema_version = 2\n"))).unwrap();
        // both ways out
        s.update(file, |_| Ok(()), |_| Ok(())).unwrap();
        s.compose(reader).unwrap();
        std::fs::remove_file(&path).unwrap();
        std::fs::remove_file(d.join(format!("{}.lock", file.name()))).unwrap();
        std::fs::remove_file(s.path(File::Dictate).unwrap()).unwrap();
        assert_eq!(s.compose(reader).unwrap(), before);
    }
}

thread_local! {
    /// After how many more points ([`point`]) the program is interrupted
    static STOP_AFTER: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
    /// The configuration whose old file has to be locked at the interruption. Taken if it is
    static BUSY_OLD: std::cell::Cell<Option<ConfigSet>> = const { std::cell::Cell::new(None) };
}

/// Called by the writer between two steps. The panic stands for a kill: nothing after it runs but the release of the locks.
pub(crate) fn point(after: &str) {
    match STOP_AFTER.get() {
        Some(0) => {
            STOP_AFTER.set(None);
            BUSY_OLD.set(BUSY_OLD.take().filter(|s| s.lock_old_within(Duration::ZERO).is_ok()));
            std::panic::panic_any(format!("interrupted after {after}"));
        }
        n => STOP_AFTER.set(n.map(|n| n - 1)),
    }
}

/// Runs `f` and interrupts it after `n` steps. Whether it came to its end before that.
fn interrupted<T>(n: usize, f: impl FnOnce() -> T) -> Option<T> {
    STOP_AFTER.set(Some(n));
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).ok();
    STOP_AFTER.set(None);
    r
}

/// The files in the order of `dictate config migrate`, each with what its section says.
fn planned(s: &ConfigSet) -> Vec<Planned> {
    [File::Ai, File::Actions, File::Palette, File::Diagnose, File::Dictate]
        .into_iter()
        .filter(|f| !s.has(*f))
        .map(|file| Planned { file, text: toml::to_string_pretty(&s.seed(file).unwrap()).unwrap() })
        .collect()
}

/// Every file of the folder but the lock files, with its text.
fn listing(dir: &Path) -> Vec<(String, String)> {
    let mut all: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap()).collect();
    all.retain(|e| !e.file_name().to_string_lossy().ends_with(".lock"));
    let mut all: Vec<_> = all.iter().map(|e| (e.file_name().into_string().unwrap(), std::fs::read_to_string(e.path()).unwrap())).collect();
    all.sort();
    all
}

/// All settings as the programs see them.
fn everything(s: &ConfigSet) -> Table {
    s.compose(Reader::Everything).unwrap().doc
}

fn old_text(s: &ConfigSet) -> String {
    std::fs::read_to_string(s.base()).unwrap()
}

#[test]
fn a_split_changes_no_setting_and_the_way_back_restores_every_byte() {
    let (d, s) = set("split", Some(OLD));
    let before = listing(&d);
    let done = s.apply_split(OLD, &planned(&s)).unwrap().unwrap();
    assert_eq!(done.written, [File::Ai, File::Actions, File::Palette, File::Diagnose, File::Dictate]);
    assert_eq!((everything(&s), old_text(&s).as_str()), (table(OLD), OLD));
    assert_eq!(std::fs::read_to_string(&done.backup).unwrap(), OLD);
    for e in std::fs::read_dir(d.path()).unwrap().map(|e| e.unwrap()).filter(|e| e.file_name() != OLD_NAME) {
        assert_eq!(mode(&e.path()), 0o600, "{:?}", e.file_name());
    }
    // a second one has nothing to do and touches nothing, not even with a new backup
    let after = listing(&d);
    assert_eq!(after.len(), 8, "the old file, five new ones, backup and manifest");
    assert_eq!(s.apply_split(OLD, &planned(&s)), Ok(None));
    assert_eq!(listing(&d), after);

    let undone = s.undo_split().unwrap().unwrap();
    assert_eq!((undone.removed.first(), undone.removed.len(), undone.backup), (Some(&File::Dictate), 5, None));
    assert_eq!(listing(&d), before);
    for r in READERS {
        assert_eq!(s.compose(r).unwrap().doc, table(OLD), "{r:?}: no mark is left that would stop a program");
    }
    assert_eq!(s.undo_split(), Ok(None));
}

/// The program is killed after every single step. At each point every setting holds or, for the moment between the mark and the
/// file, the program that misses its file says so; never do other values hold. The next run finishes it.
#[test]
fn a_split_interrupted_at_any_step_loses_nothing_and_can_be_finished() {
    let mut stops = 0;
    for n in 0.. {
        let (d, s) = set("interrupted", Some(OLD));
        let before = listing(&d);
        let done = interrupted(n, || s.apply_split(OLD, &planned(&s)).unwrap()).is_some();
        assert_eq!((everything(&s), old_text(&s).as_str()), (table(OLD), OLD), "step {n}");
        let half: Vec<File> = File::ALL.into_iter().filter(|f| s.unfinished(*f)).collect();
        for r in READERS {
            match s.compose(r) {
                Ok(c) => {
                    assert!(half.is_empty() || c.ai_off.is_some() == half.contains(&File::Ai), "step {n}, {r:?}");
                    for f in SECTIONS.into_iter().filter(|f| r.reads().contains(f) && !half.contains(f)) {
                        let (now, old) = (c.doc[f.section().unwrap()].clone(), table(OLD)[f.section().unwrap()].clone());
                        let same = |k: &str| k == "terminal_classes" || now.get(k) == old.get(k);
                        assert!(old.as_table().unwrap().keys().all(|k| same(k)), "step {n}, {r:?}, {f:?}");
                    }
                }
                Err(e) => assert!(!half.is_empty() && e.contains("was interrupted. `dictate config migrate --apply` finishes"), "step {n}, {r:?}: {e}"),
            }
        }
        if !done {
            stops += 1;
            s.apply_split(OLD, &planned(&s)).unwrap();
        }
        assert_eq!(everything(&s), table(OLD), "step {n}");
        let names: Vec<String> = listing(&d).into_iter().map(|(name, _)| name).filter(|n| !n.contains(".tmp-")).collect();
        assert_eq!(names.len(), 8, "step {n}: one backup only, {names:?}");
        for f in [File::Ai, File::Actions, File::Palette, File::Diagnose, File::Dictate] {
            let text = std::fs::read_to_string(d.join(format!("{}.lock", f.name()))).unwrap();
            assert!(text.contains("dictate has written"), "step {n}, {f:?}: {text}");
        }
        // the way back covers what both runs have written
        s.undo_split().unwrap().unwrap();
        assert_eq!(listing(&d), before, "step {n}");
        if done {
            break;
        }
    }
    assert_eq!(stops, 2 + 5 * 2, "backup, manifest, and mark and file of five files");
}

#[test]
fn a_way_back_interrupted_at_any_step_can_be_finished() {
    for n in 0.. {
        let (d, s) = set("undo-interrupted", Some(OLD));
        let before = listing(&d);
        s.apply_split(OLD, &planned(&s)).unwrap();
        let done = interrupted(n, || s.undo_split().unwrap()).is_some();
        assert_eq!(old_text(&s), OLD);
        for r in READERS {
            let c = s.compose(r).unwrap_or_else(|e| panic!("step {n}, {r:?}: {e}"));
            assert!(c.ai_off.is_none(), "step {n}, {r:?}");
        }
        assert_eq!(everything(&s), table(OLD), "step {n}");
        if done {
            assert!(n > 10);
            break;
        }
        s.undo_split().unwrap();
        // killed between the two last steps, the backup was gone and the manifest was not
        assert_eq!(listing(&d), before, "step {n}");
    }
}

/// Nothing that changed after the split is removed, and nothing at all then.
#[test]
fn the_way_back_removes_no_change() {
    for lost in [false, true] {
        let (d, s) = set("undo-changed", Some(OLD));
        s.apply_split(OLD, &planned(&s)).unwrap();
        s.update(File::Diagnose, |doc| set_key(doc, "rounds", 1), |_| Ok(())).unwrap();
        if lost {
            std::fs::remove_file(s.path(File::Diagnose).unwrap()).unwrap();
        }
        let before = listing(&d);
        let e = s.undo_split().unwrap_err();
        assert!(e.starts_with("Changed since the split: diagnose.toml. Nothing is removed"), "{e}");
        assert_eq!(listing(&d), before);
        // the way out of the message
        let away = TestDir::new("config-files-away");
        for name in ["diagnose.toml", "diagnose.toml.lock"] {
            if d.join(name).exists() {
                std::fs::rename(d.join(name), away.join(name)).unwrap();
            }
        }
        assert_eq!(s.undo_split().unwrap().unwrap().removed.len(), 4);
        assert_eq!(listing(&d), [(OLD_NAME.to_string(), OLD.to_string())]);
    }
    // the old file is another one by now: it stays as it is, and so does the backup. Without it nothing is removed
    let (d, s) = set("undo-old", Some(OLD));
    s.apply_split(OLD, &planned(&s)).unwrap();
    std::fs::remove_file(s.base()).unwrap();
    let before = listing(&d);
    assert!(s.undo_split().unwrap_err().contains("without it the defaults would apply. The backup is config.toml.bak-"));
    assert_eq!(listing(&d), before);
    std::fs::write(s.base(), "threads = 1\n").unwrap();
    let backup = s.undo_split().unwrap().unwrap().backup.unwrap();
    assert_eq!((old_text(&s).as_str(), std::fs::read_to_string(backup).unwrap().as_str()), ("threads = 1\n", OLD));
}

/// What stands between the plan and the files: nothing that somebody else has written is replaced, and no lost file is filled
/// with the values that the user had replaced.
#[test]
fn a_split_replaces_nothing_that_came_in_between() {
    let (d, s) = set("between", Some(OLD));
    let plan = planned(&s);
    let refused = |want: &str| {
        let before = listing(&d);
        let e = s.apply_split(OLD, &plan).unwrap_err();
        assert!(e.contains(want), "{e}");
        assert_eq!(listing(&d), before);
    };
    std::fs::write(s.base(), "threads = 1\n").unwrap();
    refused("config.toml was changed meanwhile");
    std::fs::write(s.base(), OLD).unwrap();
    s.update(File::Palette, |doc| set_key(doc, "project_depth", 1), |_| Ok(())).unwrap();
    refused("palette.toml is there meanwhile");
    std::fs::remove_file(s.path(File::Palette).unwrap()).unwrap();
    refused("palette.toml is missing. Put it back");
    std::fs::remove_file(d.join("palette.toml.lock")).unwrap();
    symlink(d.join("nowhere"), s.path(File::Palette).unwrap()).unwrap();
    let e = s.apply_split(OLD, &plan).unwrap_err();
    assert!(e.contains("palette.toml is there meanwhile") && !d.join("nowhere").exists(), "{e}");
    std::fs::remove_file(s.path(File::Palette).unwrap()).unwrap();

    // the files that were there before the split stay after the way back, and a link in the place of the manifest is not followed
    symlink(d.join("nowhere"), d.join(MANIFEST_NAME)).unwrap();
    assert!(s.apply_split(OLD, &plan).unwrap_err().contains("is a link or no regular file"));
    std::fs::remove_file(d.join(MANIFEST_NAME)).unwrap();
    s.update(File::Ai, |doc| set_key(doc, "timeout_ms", 9000), |_| Ok(())).unwrap();
    let before = listing(&d);
    assert_eq!(s.apply_split(OLD, &planned(&s)).unwrap().unwrap().written.len(), 4);
    s.undo_split().unwrap().unwrap();
    assert_eq!(listing(&d), before);
}

/// From the comparison with the old file to the last new one nobody can write the old file ([`ConfigSet::lock_old`]), and nothing
/// but the split makes a file for that: an installation that is never split keeps its folder as it is.
#[test]
fn the_old_file_is_locked_while_it_is_split() {
    let (d, s) = set("locked-old", Some(OLD));
    drop(s.lock_old().unwrap().unwrap());
    assert_eq!(listing(&d).len(), 1, "no lock file");
    let held = s.lock_old().unwrap();
    assert!(s.lock_old_within(Duration::from_millis(50)).unwrap_err().contains("config.toml is being saved by another program"));
    drop(held);
    for (n, undo) in [(1, false), (4, false), (1, true)] {
        if undo {
            s.apply_split(OLD, &planned(&s)).unwrap();
        }
        BUSY_OLD.set(Some(s.clone()));
        let done = interrupted(n, || if undo { s.undo_split().map(drop) } else { s.apply_split(OLD, &planned(&s)).map(drop) });
        assert!(done.is_none() && BUSY_OLD.take().is_none(), "step {n}, undo {undo}: the old file could be written");
    }
    // a file of another name is never split, and one in a folder that is not there yet neither
    assert!(ConfigSet::of(&d.join("mine.toml")).lock_old().unwrap().is_none());
    assert!(ConfigSet::of(&d.join("none/config.toml")).lock_old().unwrap().is_none());
}

const LIMITED: &str = "DICTATE_CONFIG_FILES_TEST_LIMITED";

/// Not a test of its own: the process of `a_split_without_room_loses_nothing` that may write files of a few bytes only.
#[test]
fn limited_child() {
    let Some(v) = std::env::var_os(LIMITED) else { return };
    let (limit, base) = v.to_str().unwrap().split_once(':').unwrap();
    let limit = limit.parse().unwrap();
    // SAFETY: both calls change only this process, which runs this one test
    unsafe {
        libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
        libc::setrlimit(libc::RLIMIT_FSIZE, &libc::rlimit { rlim_cur: limit, rlim_max: limit });
    }
    let s = ConfigSet::of(Path::new(base));
    let e = s.apply_split(OLD, &planned(&s)).unwrap_err();
    assert!(e.contains("writing "), "{e}");
}

/// The disk gets full, or the folder cannot be written.
#[test]
fn a_split_without_room_loses_nothing() {
    let (_d, whole) = set("room-size", Some(OLD));
    let sizes = planned(&whole).iter().map(|p| p.text.len()).chain([OLD.len()]).collect::<Vec<_>>();
    for limit in [0, 60, *sizes.iter().min().unwrap() - 1, OLD.len() + 10] {
        let (d, s) = set("room", Some(OLD));
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["tests::limited_child", "--exact"])
            .env(LIMITED, format!("{limit}:{}", s.base().display()))
            .output()
            .unwrap();
        assert!(child.status.success(), "limit {limit}: {}", String::from_utf8_lossy(&child.stdout));
        assert_eq!((everything(&s), old_text(&s).as_str()), (table(OLD), OLD), "limit {limit}");
        for r in READERS {
            assert!(s.compose(r).unwrap().ai_off.is_none(), "limit {limit}, {r:?}");
        }
        s.apply_split(OLD, &planned(&s)).unwrap().unwrap();
        s.undo_split().unwrap().unwrap();
        assert_eq!(listing(&d), [(OLD_NAME.to_string(), OLD.to_string())], "limit {limit}");
    }
    // SAFETY: only asks for the user of this process
    if unsafe { libc::geteuid() } == 0 {
        return; // root writes anywhere
    }
    let (d, s) = set("read-only", Some(OLD));
    let plan = planned(&s);
    std::fs::set_permissions(d.path(), std::fs::Permissions::from_mode(0o500)).unwrap();
    let r = s.apply_split(OLD, &plan);
    std::fs::set_permissions(d.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(r.unwrap_err().contains("dictate.toml.lock"));
    s.apply_split(OLD, &plan).unwrap().unwrap();
    std::fs::set_permissions(d.path(), std::fs::Permissions::from_mode(0o500)).unwrap();
    let r = s.undo_split();
    let same = everything(&s) == table(OLD) && READERS.into_iter().all(|r| s.compose(r).is_ok());
    std::fs::set_permissions(d.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(r.unwrap_err().contains("removing ") && same && s.has(File::Dictate));
    std::fs::remove_file(s.path(File::Dictate).unwrap()).unwrap();
    assert!(s.lost(File::Dictate), "the mark is back after a removal that failed");
}

/// `dictate.toml` was written and is gone: dictation and the text actions, which take the list of terminals from it, stop with a
/// message. A file made by hand leaves no mark, so without it everything is as before.
#[test]
fn a_lost_dictate_file_never_brings_the_old_settings_back() {
    let (d, s) = set("lost-dictate", Some(OLD));
    let own = s.path(File::Dictate).unwrap();
    put_seed(&s, File::Dictate);
    std::fs::remove_file(&own).unwrap();
    assert_eq!(s.compose(Reader::Dictation).unwrap().doc, table(OLD));
    s.update(File::Dictate, |_| Ok(()), |_| Ok(())).unwrap();
    std::fs::remove_file(&own).unwrap();
    for r in READERS {
        let stops = matches!(r, Reader::Dictation | Reader::Actions);
        match s.compose(r) {
            Err(e) => {
                assert!(stops && e.starts_with(&format!("{} is missing. Put it back, or delete {}.lock too", own.display(), own.display())), "{r:?}: {e}")
            }
            Ok(_) => assert!(!stops, "{r:?}"),
        }
    }
    assert_eq!(s.seed(File::Dictate).unwrap(), table("schema_version = 2\n"));
    std::fs::remove_file(d.join("dictate.toml.lock")).unwrap();
    assert_eq!(s.compose(Reader::Dictation).unwrap().doc, table(OLD));
}

/// Which switches count as "AI is on", in the old file and in the new ones.
#[test]
fn who_uses_ai() {
    let dir = TestDir::new("ai-users");
    let set = ConfigSet::of(&dir.join("config.toml"));
    std::fs::write(set.base(), "[features]\nai = true\n").unwrap();
    put(&set, File::Ai, "invalid = = 1");
    assert!(set.for_dictation(None).unwrap().ai_off.is_some());
    assert!(set.ai_users(None).is_empty());
    std::fs::remove_file(set.path(File::Ai).unwrap()).unwrap();
    std::fs::remove_file(set.base()).unwrap();
    assert!(set.ai_users(Some(File::Text)).is_empty(), "nothing is on from the start");
    assert_eq!(set.ai_users(Some(File::Palette)), ["the command palette"], "the palette in its own window");
    assert!(set.ai_users(None).is_empty(), "a request that names no window");
    for (old, new, text, who) in [
        ("[features]\nai = true\n", "dictate.toml", "[features]\nai = true\n", "dictation"),
        ("[features]\nactions = true\n", "actions.toml", "enabled = true\n", "the text actions"),
        ("[diagnose]\nenabled = true\n", "diagnose.toml", "enabled = true\n", "the diagnosis"),
    ] {
        std::fs::write(set.base(), old).unwrap();
        assert_eq!(set.ai_users(None), [who], "{old}");
        std::fs::remove_file(set.base()).unwrap();
        std::fs::write(dir.join(new), format!("schema_version = 2\n{text}")).unwrap();
        assert_eq!(set.ai_users(None), [who], "{new}");
        std::fs::remove_file(dir.join(new)).unwrap();
    }
    std::fs::write(set.base(), "[palette]\nenabled = false\n").unwrap();
    assert!(set.ai_users(Some(File::Palette)).is_empty());
    std::fs::write(set.base(), "[features\n").unwrap();
    assert!(set.ai_users(Some(File::Palette)).is_empty() && set.ai_users(Some(File::Text)).is_empty(), "what cannot be read is off");
}
