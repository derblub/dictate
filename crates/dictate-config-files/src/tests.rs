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
    drop(held);
    s.lock_within(File::Ai, Duration::ZERO).unwrap();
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
