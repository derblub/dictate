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

#[test]
fn an_unknown_setting_is_kept_as_a_comment_and_reported() {
    let old = format!(
        "threads = 3\nmargin = 5\n[overlay]\nshadow = \"soft\"\n[ai]\nprovider = \"anthropic\"\napi_key = \"PRIVATE\"\n[palette]\nproject_depth = 1\nrecent = [1, 2]\n\
         [[profiles]]\nname = \"mail\"\ncolour = \"red\"\n[later]\na = true\n[diagnose]\nid = \"PRIVATE0123456789abcdef\"\n{KEY} = 1\n"
    );
    let (dir, path) = with("unknown", &old);
    // no program reads such a file, and the message of the migration does not stop there
    assert!(Config::load(Some(&path)).is_err());
    let plan = Plan::new(&path).unwrap();
    for (file, comment) in [
        (File::Dictate, "#   margin = 5\n"),
        (File::Dictate, "#   [overlay] shadow = \"soft\"\n"),
        (File::Dictate, "#   [profiles.…] colour = \"red\"\n"),
        (File::Dictate, "#   later = { a = true }\n"),
        (File::Palette, "#   recent = [1, 2]\n"),
    ] {
        let text = text_of(&plan, file);
        let comment = if file == File::Palette { comment.replace("#   ", "#   [palette] ") } else { comment.into() };
        assert!(text.contains("# From config.toml, unknown to this version of dictate:\n") && text.contains(&comment), "{comment}: {text}");
    }
    let notes = plan.notes().join("\n");
    for note in [
        "A setting at the top level (line 2) is unknown to this version of dictate. It goes to dictate.toml as a comment.",
        "A setting in [overlay] (line 4) is unknown",
        "A setting in [ai] (line 7) is unknown to this version of dictate. It is not taken over, because it may be a secret.",
        "A setting in [palette] (line 10) is unknown to this version of dictate. It goes to palette.toml as a comment.",
        "A setting in [diagnose] (line 17) is unknown to this version of dictate. It is not taken over",
        "A setting in [diagnose] (line 18) is unknown to this version of dictate. It is not taken over",
    ] {
        assert!(notes.contains(note), "{note}: {notes}");
    }
    plan.apply().unwrap();
    let c = split_config(&path);
    assert_eq!((c.threads, c.palette.project_depth, c.profiles[0].name.as_str(), c.ai.provider.as_str()), (3, 1, "mail", "anthropic"));
    for (name, text) in listing(&dir) {
        assert!(name.starts_with("config.toml") && name != "config.toml.migration" || !text.contains("PRIVATE"), "{name}: {text}");
    }
    assert!(!notes.contains("PRIVATE"));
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
