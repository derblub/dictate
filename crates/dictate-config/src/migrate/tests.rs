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

use super::*;
use crate::test_dir::TestDir;

/// Configurations as the released versions wrote and read them, with invented values.
const RELEASED: [(&str, &str); 4] = [
    ("0.1.0", include_str!("../../../../tests/fixtures/config/v0.1.0.toml")),
    ("0.2.1", include_str!("../../../../tests/fixtures/config/v0.2.1.toml")),
    ("0.3.2", include_str!("../../../../tests/fixtures/config/v0.3.2.toml")),
    ("0.4.0", include_str!("../../../../tests/fixtures/config/v0.4.0.toml")),
];

/// An invented key that begins like a real one
const KEY: &str = "sk-ant-PRIVATE-0123456789abcdefABCDEF";

fn with(name: &str, text: &str) -> (TestDir, PathBuf) {
    let dir = TestDir::new(&format!("migrate-{name}"));
    let path = dir.join("config.toml");
    std::fs::write(&path, text).unwrap();
    (dir, path)
}

fn listing(dir: &Path) -> Vec<(String, String)> {
    let all = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap());
    let mut all: Vec<_> = all.map(|e| (e.file_name().into_string().unwrap(), std::fs::read_to_string(e.path()).unwrap())).collect();
    all.sort();
    all
}

fn without_locks(mut all: Vec<(String, String)>) -> Vec<(String, String)> {
    all.retain(|(name, _)| !name.ends_with(".lock"));
    all
}

/// The settings that the new files hold, as one configuration.
fn split_config(path: &Path) -> Config {
    read_all(&ConfigSet::of(path), &[]).unwrap()
}

fn text_of(plan: &Plan, file: File) -> &str {
    &plan.files.iter().find(|p| p.file == file).unwrap().text
}

#[test]
fn a_configuration_of_every_release_keeps_all_its_settings() {
    for (version, old) in RELEASED {
        let (dir, path) = with(version, old);
        let before = Config::load(Some(&path)).unwrap();
        assert_ne!(before, Config::default());
        let plan = Plan::new(&path).unwrap();
        assert_eq!(listing(&dir), [("config.toml".to_string(), old.to_string())], "{version}: a preview writes nothing");
        assert!(plan.apply().unwrap().is_some());
        // what the preview shows is what the files hold, but for the path of the key file
        for ((name, shown), p) in plan.files().zip(&plan.files) {
            let text = std::fs::read_to_string(dir.join(name)).unwrap();
            assert_eq!(text, p.text);
            let lines = |t: &str| t.lines().filter(|l| !l.starts_with("api_key_file")).map(String::from).collect::<Vec<_>>();
            assert_eq!(lines(&text), lines(shown), "{version}, {name}");
        }
        assert_eq!(split_config(&path), before, "{version}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), old);
        // dictation alone sees its own settings the same, and saves into its own file from now on
        let mut own = Config::load(Some(&path)).unwrap();
        assert_eq!((own.threads, &own.typing, &own.actions.terminal_classes), (before.threads, &before.typing, &before.actions.terminal_classes));
        let after = listing(&dir);
        let again = Plan::new(&path).unwrap();
        assert!(again.is_empty() && again.apply().unwrap().is_none(), "{version}");
        assert_eq!(listing(&dir), after, "{version}: a second one changes nothing");
        ConfigSet::of(&path).undo_split().unwrap().unwrap();
        assert_eq!(without_locks(listing(&dir)), [("config.toml".to_string(), old.to_string())], "{version}");
        assert_eq!(Config::load(Some(&path)).unwrap(), before, "{version}");

        Plan::new(&path).unwrap().apply().unwrap();
        own.threads = 9;
        own.save(&path).unwrap();
        assert_eq!((split_config(&path).threads, std::fs::read_to_string(&path).unwrap().as_str()), (9, old), "{version}");
    }
}

/// Switches that protect the user are as strong after every single file as before, whichever of them is there already.
#[test]
fn no_protection_gets_weaker_on_the_way() {
    let old = "[features]\nai = false\nactions = true\nhistory = false\n[history]\nretention_days = 1\n[ai]\nprovider = \"ollama\"\n\
        [actions]\nsecrets = \"block\"\nterminal_classes = [\"mine\"]\n[palette]\nenabled = false\nfrecency = false\n[diagnose]\nenabled = false\npseudonymize = true\n";
    // the other way round, so that a value that falls back to its default shows as well
    let weak = "[features]\nai = true\nhistory = true\n[actions]\nsecrets = \"local_only\"\n[palette]\nenabled = true\n[diagnose]\nenabled = true\npseudonymize = false\n";
    for old in [old, weak] {
        let (_dir, path) = with("protection", old);
        let before = Config::load(Some(&path)).unwrap();
        let plan = Plan::new(&path).unwrap();
        for p in &plan.files {
            std::fs::write(path.with_file_name(p.file.name()), &p.text).unwrap();
            assert_eq!(split_config(&path), before, "with {}", p.file.name());
        }
    }
}

#[test]
fn a_file_that_is_there_already_stays_and_counts() {
    let (dir, path) = with("kept", RELEASED[3].1);
    let own = "# mine\nschema_version = 2\nprovider = \"ollama\"\nmodel = \"m\"\n";
    std::fs::write(dir.join("ai.toml"), own).unwrap();
    // the old section does not matter any more, whatever stands there
    let text = RELEASED[3].1.replace("model = \"claude-haiku-5-5\"", &format!("model = \"{KEY}\"\nendpoint = \"https://a.example/?k={KEY}\""));
    std::fs::write(&path, &text).unwrap();
    let plan = Plan::new(&path).unwrap();
    assert_eq!(plan.files().map(|(name, _)| name).collect::<Vec<_>>(), ["actions.toml", "palette.toml", "diagnose.toml", "dictate.toml"]);
    assert!(plan.notes()[0].starts_with("ai.toml is there already and stays as it is: section [ai]"), "{:?}", plan.notes());
    plan.apply().unwrap();
    assert_eq!(std::fs::read_to_string(dir.join("ai.toml")).unwrap(), own);
    assert_eq!(split_config(&path).ai.provider, "ollama");
}

/// Every place in which a key may stand. It gets neither into a new file nor into what the user reads.
#[test]
fn a_key_never_gets_into_a_new_file() {
    let hidden = |dir: &TestDir, said: &str| {
        assert!(!said.contains("PRIVATE"), "{said}");
        for (name, text) in listing(dir) {
            let copy_of_old = name == "config.toml" || name.starts_with("config.toml.bak-");
            assert!(copy_of_old || !text.contains("PRIVATE"), "{name}: {text}");
        }
    };
    // in the place of a model: left out
    for (old, field) in [
        (format!("[ai]\nprovider = \"anthropic\"\nmodel = \"{KEY}\"\n"), "ai.model (line 3)"),
        (format!("[ai]\nprovider = \"anthropic\"\n[ai.mode_models]\nto_de = \"{KEY}\"\nclean = \"m\"\n"), "ai.mode_models (line 4)"),
        (format!("[actions]\nmodel = \" {KEY}\"\n"), "actions.model (line 2)"),
        (format!("[palette]\nmodel = \"{KEY}\"\n"), "palette.model (line 2)"),
        (format!("[diagnose]\nmodel = \"{KEY}\"\n"), "diagnose.model (line 2)"),
    ] {
        let (dir, path) = with("model-key", &old);
        let plan = Plan::new(&path).unwrap();
        assert!(plan.notes()[0].starts_with(&format!("{field} looks like an API key and is left out")), "{:?}", plan.notes());
        plan.apply().unwrap();
        hidden(&dir, &format!("{:?} {:?}", plan.notes(), plan.files().collect::<Vec<_>>()));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), old);
        let c = split_config(&path);
        assert!([&c.ai.model, &c.actions.model, &c.palette.model, &c.diagnose.model].iter().all(|m| m.is_empty()));
        assert_eq!(c.ai.mode_models.len(), usize::from(old.contains("clean")));
    }
    // anywhere else: only the user knows what should stand there, and never does the address of a provider step in
    for (old, field) in [
        (format!("[ai]\nprovider = \"openai\"\nendpoint = \"https://ai.example/v1?key={KEY}\"\n"), "- ai.endpoint (line 3): what stands behind ? or #"),
        ("[ai]\nendpoint = \"https://ai.example/v1#PRIVATE\"\n".into(), "- ai.endpoint (line 2): what stands behind ? or #"),
        (format!("[ai]\napi_key_file = \"{KEY}\"\n"), "- ai.api_key_file (line 2): must be the path of a file"),
        ("[ai]\napi_key_file = \"PRIVATE\"\n".into(), "- ai.api_key_file (line 2): must be the path of a file"),
        (format!("[ai]\napi_key_file = \"~/keys/{KEY}\"\n"), "- ai.api_key_file (line 2): must be the path of a file"),
        (format!("[ai.modes]\nmine = \"Use {KEY}.\"\n"), "- ai.modes (line 2): looks like an API key"),
        (format!("initial_prompt = \"{KEY}\"\n"), "- initial_prompt (line 1): looks like an API key"),
        (format!("[vocabulary]\nterms = [\"a\", \"{KEY}\"]\n"), "- vocabulary.terms.1 (line 2): looks like an API key"),
        (format!("[vocabulary.replacements]\n\"{KEY}\" = \"b\"\n"), "- vocabulary.replacements (line 2): looks like an API key"),
        (format!("[actions.prompts]\nexplain = \"{KEY}\"\n"), "- actions.prompts (line 2): looks like an API key"),
    ] {
        let (dir, path) = with("other-key", &old);
        let e = Plan::new(&path).unwrap_err();
        assert!(e.contains("cannot be split yet, nothing is written:\n") && e.contains(field), "{e}");
        assert_eq!(e.lines().count(), 2, "{e}");
        hidden(&dir, &e);
        assert_eq!(listing(&dir).len(), 1);
    }
    // a password in the address, which no program reads at all
    let (dir, path) = with("password", "[ai]\nendpoint = \"https://me:PRIVATE@ai.example/v1\"\n");
    let e = Plan::new(&path).unwrap_err();
    assert!(e.contains("ai.endpoint: must not contain a user name or password. Correct it first"), "{e}");
    hidden(&dir, &e);
    // the path of the key file moves, but the preview does not name it
    let (dir, path) = with("path", "[ai]\napi_key_file = \"~/PRIVATE/key\"\n");
    let plan = Plan::new(&path).unwrap();
    assert!(text_of(&plan, File::Ai).contains("api_key_file = \"~/PRIVATE/key\""));
    assert!(!format!("{:?} {:?}", plan.notes(), plan.files().collect::<Vec<_>>()).contains("PRIVATE"));
    // a comment may hold anything
    std::fs::write(&path, format!("# {KEY}\nthreads = 3 # {KEY}\n")).unwrap();
    let plan = Plan::new(&path).unwrap();
    plan.apply().unwrap();
    hidden(&dir, &format!("{:?}", plan.notes()));
}

/// Nobody knows what an unknown setting holds: a password under a misspelled name looks like any other word. So nothing of it is
/// taken over, neither its value nor its name, and the section and the line say where it stands in `config.toml`.
#[test]
fn an_unknown_setting_is_reported_and_never_taken_over() {
    let old = format!(
        "threads = 3\nmargin = 5\n[overlay]\nshadow = \"PRIVATE\"\n[ai]\nprovider = \"anthropic\"\nadress = \"https://me:PRIVATE@ai.example/v1\"\n[palette]\nproject_depth = 1\n\
         pwd = \"PRIVATE\"\nPRIVATE = 1\nmore.PRIVATE = [1, 2]\n[[profiles]]\nname = \"mail\"\n[[profiles]]\nname = \"chat\"\ncolour = \"PRIVATE\"\n[diagnose]\nid = 4711\n{KEY} = 1\n"
    );
    let (dir, path) = with("unknown", &old);
    // no program reads such a file, and the message of the migration does not stop there
    assert!(Config::load(Some(&path)).is_err());
    let plan = Plan::new(&path).unwrap();
    let notes = plan.notes().join("\n");
    for (place, line) in [
        ("at the top level", 2),
        ("in [overlay]", 4),
        ("in [ai]", 7),
        ("in [palette]", 10),
        ("in [palette]", 11),
        ("in [palette]", 12),
        ("in [profiles.…]", 17),
        ("in [diagnose]", 19),
        ("in [diagnose]", 20),
    ] {
        let note = format!("A setting {place} (line {line}) is unknown to this version of dictate and is not taken over. It still stands in config.toml.");
        assert!(notes.contains(&note), "{note}: {notes}");
        assert!(old.lines().nth(line - 1).is_some_and(|l| ["margin", "PRIVATE", "4711"].iter().any(|w| l.contains(w))), "line {line} is the one");
    }
    assert_eq!(notes.matches("is unknown").count(), 9, "{notes}");
    let shown = format!("{notes}{:?}", plan.files().collect::<Vec<_>>());
    plan.apply().unwrap();
    for (name, text) in listing(&dir).into_iter().chain([("what the user reads".into(), shown)]) {
        let copy_of_old = name == "config.toml" || name.starts_with("config.toml.bak-");
        assert!(copy_of_old || !["PRIVATE", "4711", "margin", "colour", "me:"].iter().any(|w| text.contains(w)), "{name}: {text}");
    }
    let c = split_config(&path);
    assert_eq!((c.threads, c.palette.project_depth, c.profiles.len(), c.ai.provider.as_str()), (3, 1, 2, "anthropic"));
    // the forms that only a file has are no unknown settings
    for text in ["trailing_space = false\nmargin = 1\n", "margin = 1\n[ai]\nremoved_modes = [\"email\"]\n", "margin = 1\n[overlay]\ntransparency = \"argb\"\n"]
    {
        std::fs::remove_dir_all(dir.path()).unwrap();
        std::fs::create_dir(dir.path()).unwrap();
        std::fs::write(&path, text).unwrap();
        let notes = Plan::new(&path).unwrap().notes().join("\n");
        assert_eq!(notes.matches("is unknown").count(), 1, "{text}: {notes}");
    }
}

/// `secret = "block"` instead of `secrets`: no program starts with it, so the user learns that the protection does not hold. After
/// a split that only mentions it, everything would start, without the protection.
#[test]
fn a_misspelled_protection_stops_the_split() {
    for (old, place) in [
        ("[actions]\nsecret = \"block\"\n", "in [actions] (line 2)"),
        ("[features]\nactions = true\nhistroy = false\n", "in [features] (line 3)"),
        ("[history]\nretention = 1\n", "in [history] (line 2)"),
        ("features.histroy = false\n", "in [features] (line 1)"),
        ("actions = { secret = \"block\" }\n", "in [actions] (line 1)"),
        // the name of the section itself
        ("threads = 3\n[action]\nsecrets = \"block\"\n", "at the top level (line 2)"),
        ("[[historie]]\nretention_days = 1\n", "at the top level (line 1)"),
    ] {
        let (dir, path) = with("misspelled", old);
        assert!(Config::load(Some(&path)).is_err(), "{old}");
        let e = Plan::new(&path).unwrap_err();
        assert!(e.contains("cannot be split yet, nothing is written:\n") && e.contains(&format!("- a setting {place} is unknown")), "{e}");
        assert!(e.contains("protects you") && !e.contains("block") && e.lines().count() == 2, "{e}");
        assert_eq!(listing(&dir).len(), 1);
    }
    // in a section with a file of its own that is there already it does not matter any more
    let (dir, path) = with("misspelled-kept", "threads = 3\n[actions]\nsecret = \"block\"\n");
    std::fs::write(dir.join("actions.toml"), "schema_version = 2\nsecrets = \"block\"\n").unwrap();
    assert!(Plan::new(&path).unwrap().apply().unwrap().is_some());
    assert_eq!(split_config(&path).actions.secrets, "block");
}

/// What only may be a secret is taken over, because the setting would not work without it. The user learns of it, and the
/// preview does not show it.
#[test]
fn what_may_be_a_secret_is_named_and_not_shown() {
    for (old, field, file) in [
        ("[palette]\nweb_search_url = \"https://search.example/?token=PRIVATE&q={query}\"\n", "palette.web_search_url (line 2)", File::Palette),
        ("[palette]\nweb_search_url = \"https://search.example/s?q={query}#session_id=PRIVATE\"\n", "palette.web_search_url (line 2)", File::Palette),
        ("[palette]\nweb_search_url = \"https://search.example/PRIVATE0a1b2c3d4e5f6a7b/?q={query}\"\n", "palette.web_search_url (line 2)", File::Palette),
        ("[ai]\nprovider = \"openai\"\nmodel = \"PRIVATE0a1b2c3d4e5f6a7b8c9d\"\n", "ai.model (line 3)", File::Ai),
        ("[ai.mode_models]\nclean = \"PRIVATE0a1b2c3d4e5f6a7b8c9d\"\n", "ai.mode_models (line 2)", File::Ai),
        ("[actions]\nmodel = \"PRIVATE0a1b2c3d4e5f6a7b8c9d\"\n", "actions.model (line 2)", File::Actions),
        ("[diagnose]\nmodel = \"PRIVATE0a1b2c3d4e5f6a7b8c9d\"\n", "diagnose.model (line 2)", File::Diagnose),
    ] {
        let (_dir, path) = with("maybe", old);
        let plan = Plan::new(&path).unwrap();
        let said = format!("{:?} {:?}", plan.notes(), plan.files().collect::<Vec<_>>());
        assert!(said.contains(&format!("{field} may be a secret. It is taken over into {}", file.name())), "{said}");
        assert!(!said.contains("PRIVATE") && said.contains(HIDDEN), "{said}");
        assert!(text_of(&plan, file).contains("PRIVATE"), "the setting itself stays");
    }
    for harmless in [
        "[palette]\nweb_search_url = \"https://www.example.com/search?hl=de&q={query}&source=keyboard\"\n",
        "[ai]\nmodel = \"claude-haiku-4-5-20251001\"\n",
        "[ai]\nmodel = \"hf.co/bartowski/Llama-3.2-3B-Instruct-GGUF:Q4_K_M\"\n",
    ] {
        let (_dir, path) = with("no-secret", harmless);
        let plan = Plan::new(&path).unwrap();
        assert!(!plan.notes().join("\n").contains("may be a secret"), "{harmless}: {:?}", plan.notes());
        assert!(!format!("{:?}", plan.files().collect::<Vec<_>>()).contains(HIDDEN));
    }
}

#[test]
fn what_cannot_be_split_says_why_and_writes_nothing() {
    let (dir, path) = with("mistake", "threads = 999\n");
    assert!(Plan::new(&path).unwrap_err().contains("config.toml: threads: must be between 1 and 64, got 999. Correct it first, nothing is written"));
    std::fs::write(&path, "PRIVATE = = 1\n").unwrap();
    let e = Plan::new(&path).unwrap_err();
    assert!(e.contains("config.toml: not a valid TOML file (line 1") && !e.contains("PRIVATE"), "{e}");
    let mine = dir.join("mine.toml");
    std::fs::write(&mine, "threads = 3\n").unwrap();
    assert!(Plan::new(&mine).unwrap_err().contains("mine.toml holds every section and stays one file"));
    std::fs::remove_file(&mine).unwrap();
    std::fs::remove_file(&path).unwrap();
    let plan = Plan::new(&path).unwrap();
    assert!(plan.is_empty() && plan.notes()[0].contains("so there is nothing to split") && plan.apply().unwrap().is_none());
    assert!(listing(&dir).is_empty());

    // the preview is no longer what would be written
    std::fs::write(&path, "threads = 3\n").unwrap();
    let plan = Plan::new(&path).unwrap();
    std::fs::write(&path, "threads = 4\n").unwrap();
    assert!(plan.apply().unwrap_err().contains("changed meanwhile, nothing is written"));
    assert_eq!(listing(&dir).len(), 1);
    // a file that is lost is not filled with the old values that the user had replaced
    Plan::new(&path).unwrap().apply().unwrap();
    std::fs::remove_file(dir.join("diagnose.toml")).unwrap();
    assert!(Plan::new(&path).unwrap_err().contains("diagnose.toml is missing. Put it back"));
}

/// Dictation saves while the split is running: it waits, and what the user has changed lands in the file that counts from then
/// on. It must not be written to the old file, which no program reads any more.
#[test]
fn a_save_during_the_split_is_not_lost() {
    for whole in [false, true] {
        let (_dir, path) = with("save-meanwhile", "threads = 3\n");
        let set = ConfigSet::of(&path);
        let before = Config::load(Some(&path)).unwrap();
        // the split has compared the old file and is about to write the last new one
        let split = set.lock_old().unwrap();
        let saver = std::thread::spawn({
            let (path, before) = (path.clone(), before.clone());
            move || {
                let mut now = before.clone();
                now.threads = 4;
                if whole {
                    now.save(&path).map(|()| now)
                } else {
                    now.save_changes(&before, &path)
                }
            }
        });
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "threads = 3\n", "the save waits");
        std::fs::write(path.with_file_name("dictate.toml"), "schema_version = 2\nthreads = 3\n").unwrap();
        drop(split);
        assert_eq!(saver.join().unwrap().unwrap().threads, 4);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "threads = 3\n");
        assert_eq!(Config::load(Some(&path)).unwrap().threads, 4, "whole: {whole}");
    }
}
