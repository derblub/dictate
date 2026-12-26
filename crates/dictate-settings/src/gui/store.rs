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

//! Ohne Daemon: TOML direkt lesen und schreiben. Validierung, Kommentar erhaltendes Schreiben (toml_edit),
//! atomares Ersetzen und Modus 0600 kommen aus `config.rs` (dieselbe Logik wie im Daemon).

use super::dto::Settings;
use std::path::{Path, PathBuf};

/// Fehler mit optionalem Feldpfad (`ai.timeout_ms`).
#[derive(Debug, Clone)]
pub struct FieldError {
    pub field: Option<String>,
    pub msg: String,
}

pub fn config_path() -> PathBuf {
    crate::config::Config::default_path()
}

/// Liest die TOML (fehlt sie, gelten die Defaults) als `Settings`. Eine fehlende Datei fällt nicht auf den
/// Standardpfad zurück (sonst läse ein Test oder `--config` die echte Konfiguration).
pub fn load(path: &Path) -> Result<Settings, String> {
    let cfg = crate::config::Config::load_or_default(path).map_err(|e| format!("{e:#}"))?;
    Settings::from_value(cfg.to_json())
}

/// Why dictation works without the AI settings, `None` when it has them or [`load`] fails.
pub fn ai_off(path: &Path) -> Option<String> {
    crate::config::Config::load_or_default(path).ok()?.ai.off
}

/// The file that [`load`] takes the settings of dictation from, `None` when there is none.
pub fn source(path: &Path) -> Option<PathBuf> {
    Some(crate::config::ConfigSet::of(path).dictation_file()).filter(|p| std::fs::symlink_metadata(p).is_ok())
}

/// Prüft mit der Validierung aus `config.rs` (gegenüber der bisher gespeicherten Datei, siehe
/// `Config::from_request`) und schreibt die Datei. Only the fields that differ from `saved` are taken from `s`. `from` is the
/// file that `saved` was loaded from ([`source`]): if it is gone, all of `s` is written, or nothing. A setting that both the window and
/// the file have changed since, each in its own way, stops the save. Returns the settings that the file holds then.
pub fn save(path: &Path, from: Option<&Path>, saved: &Settings, s: &Settings) -> Result<Settings, FieldError> {
    use crate::config::{ChangedTwice, Config, ConfigError};
    let other = |msg| FieldError { field: None, msg };
    let refused = |e: ConfigError| FieldError { field: (!e.field.is_empty()).then_some(e.field), msg: e.msg };
    let gone = from.filter(|f| std::fs::symlink_metadata(f).is_err());
    let cfg = match gone {
        Some(f) if f != path => {
            // once a program has written it, the old file does not step in when the window is opened again either
            let set = crate::config::ConfigSet::of(path);
            let or = match set.dictation_is_lost() {
                Some(lock) => format!("delete {} too and open this window again to use {} with its old values", lock.display(), path.display()),
                None => "open this window again to start from the files that are there".into(),
            };
            return Err(other(format!("{} is gone, nothing saved. Put it back, or {or}", f.display())));
        }
        // the whole state of the window: the file held more than the last change
        Some(_) if source(path).is_none() => {
            let before = Config::from_value(saved.to_value()).map_err(|e| other(e.to_string()))?;
            let cfg = Config::from_request(s.to_value(), Some(&before), Some(path)).map_err(refused)?;
            cfg.save(path).map(|()| cfg)
        }
        _ => {
            // the file is read under its lock: a save that waits for another program sees what that one has written
            Config::save_request(&saved.to_value(), &s.to_value(), path)
        }
    }
    .map_err(|e| match (e.downcast_ref::<ChangedTwice>(), e.downcast_ref::<ConfigError>()) {
        (Some(twice), _) => FieldError {
            field: Some(twice.field.clone()),
            msg: format!(
                "{e}. Note your changes, then press Revert: it shows the new value and drops everything that you have not saved yet. Make your changes there"
            ),
        },
        (_, Some(e)) => refused(e.clone()),
        _ => other(format!("{e:#}")),
    })?;
    Settings::from_value(cfg.to_json()).map_err(|e| other(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::{TestDir, TestPath};

    /// The configuration file in a directory of the test, removed when the returned guard drops.
    fn tmp(name: &str) -> TestPath {
        let dir = TestDir::new(&format!("gui-{name}"));
        TestPath { path: dir.join("config.toml"), _dir: dir }
    }

    /// `s` with one change
    fn gain(s: &Settings) -> Settings {
        let mut s = s.clone();
        s.max_gain_db = 7;
        s
    }

    /// [`super::save`] for a window that loaded the file as it is now.
    fn save(path: &Path, s: &Settings) -> Result<(), FieldError> {
        super::save(path, super::source(path).as_deref(), &load(path).unwrap_or_default(), s).map(drop)
    }

    /// Another program changed the file after this window had loaded it: only what the user changed here is written, and the settings in `ai.toml` neither come back old nor block saving.
    #[test]
    fn saving_puts_back_nothing_that_changed_meanwhile() {
        let p = tmp("meanwhile");
        std::fs::write(&p, "threads = 4\n[vocabulary]\nterms = [\"old\"]\n[ai]\nprovider = \"anthropic\"\n").unwrap();
        let loaded = load(&p).unwrap();
        std::fs::write(&p, "threads = 5\n[vocabulary]\nterms = [\"new\"]\n[ai]\nprovider = \"anthropic\"\n").unwrap();
        let ai = p.with_file_name("ai.toml");
        std::fs::write(&ai, "schema_version = 2\nprovider = \"openai\"\nmodel = \"m\"\n").unwrap();
        let mut s = loaded.clone();
        s.language = "en".into();
        assert_eq!(s.changes(&loaded).keys().collect::<Vec<_>>(), ["language"]);
        super::save(&p, super::source(&p).as_deref(), &loaded, &s).unwrap();
        let now = load(&p).unwrap();
        assert_eq!((now.language.as_str(), now.threads, now.vocabulary.terms[0].as_str(), now.ai.provider.as_str()), ("en", 5, "new", "openai"));
        assert!(std::fs::read_to_string(&ai).unwrap().contains("model = \"m\""));
        // a change of the moved section is refused with the name of its file
        let mut s = now.clone();
        s.ai.model = "other".into();
        let e = super::save(&p, super::source(&p).as_deref(), &now, &s).unwrap_err();
        assert!(e.field.as_deref() == Some("ai") && e.msg.contains("ai.toml"), "{e:?}");
    }

    /// The file has a mistake, as valid TOML that dictation refuses or as none at all. Saving names the mistake and leaves the file alone; it never
    /// puts the defaults in its place.
    #[test]
    fn a_file_with_a_mistake_is_never_replaced() {
        let p = tmp("mistake");
        for own in ["config.toml", "dictate.toml"] {
            let file = p.with_file_name(own);
            let start = if own == "config.toml" { "" } else { "schema_version = 2\n" };
            for wrong in ["threads = 999\n", "[typing]\ndelay = 9\n", "language = 5\n", "= = 1\n"] {
                std::fs::write(&file, format!("{start}support_url = \"https://a.example\"\n")).unwrap();
                let loaded = load(&p).unwrap();
                let broken = format!("{start}support_url = \"https://a.example\"\n{wrong}");
                std::fs::write(&file, &broken).unwrap();
                // the mistake was there before the window opened, or came while it was open
                for saved in [Settings::default(), loaded] {
                    let s = gain(&saved);
                    let e = super::save(&p, Some(&file), &saved, &s).unwrap_err();
                    assert!(e.field.is_none() && e.msg.contains(own), "{own}, {wrong}: {e:?}");
                    assert_eq!(std::fs::read_to_string(&file).unwrap(), broken, "{own}, {wrong}");
                }
            }
            // the old file is read for the tools, too
            std::fs::remove_file(&file).unwrap();
        }
    }

    /// The file is gone since the window loaded it: the window has everything that stood there, so it writes all of it, not its
    /// last change on top of the defaults. The old file is no substitute for a lost `dictate.toml`.
    #[test]
    fn a_file_that_vanished_is_written_whole_or_not_at_all() {
        let p = tmp("vanished");
        let text = "language = \"it\"\n[typing]\ndelay_ms = 7\n[[profiles]]\nname = \"mail\"\n";
        std::fs::write(&p, text).unwrap();
        let loaded = load(&p).unwrap();
        std::fs::remove_file(&p).unwrap();
        let s = gain(&loaded);
        let now = super::save(&p, Some(&p), &loaded, &s).unwrap();
        assert_eq!((now.language.as_str(), now.typing.delay_ms, now.profiles.len(), now.max_gain_db), ("it", 7, 1, 7));
        assert_eq!(load(&p).unwrap(), now);
        // never there: only what differs from the defaults
        std::fs::remove_file(&p).unwrap();
        super::save(&p, None, &Settings::default(), &gain(&Settings::default())).unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap().trim(), "max_gain_db = 7");

        std::fs::write(&p, text).unwrap();
        let own = p.with_file_name("dictate.toml");
        std::fs::write(&own, "schema_version = 2\nlanguage = \"fr\"\n").unwrap();
        let loaded = load(&p).unwrap();
        std::fs::remove_file(&own).unwrap();
        let e = super::save(&p, Some(&own), &loaded, &gain(&loaded)).unwrap_err();
        assert!(e.msg.contains("dictate.toml is gone"), "{e:?}");
        assert!(!own.exists() && std::fs::read_to_string(&p).unwrap() == text);
    }

    /// The window read no file, or one that an editor had only half written, and the whole one is there before Apply. The entries of both
    /// sides go together where a list is a set; any other list stops the save, or every entry that the window has never seen would go.
    #[test]
    fn a_list_that_changed_on_both_sides_is_not_replaced() {
        let p = tmp("list");
        let whole = "threads = 4\n[vocabulary]\nterms = [\"one\", \"two\"]\n[[profiles]]\nname = \"mail\"\n[[profiles]]\nname = \"chat\"\n";
        for own in ["config.toml", "dictate.toml"] {
            let file = p.with_file_name(own);
            let version = if own == "config.toml" { "" } else { "schema_version = 2\n" };
            for seen in [None, Some("threads = 4\n[vocabulary]\nterms = [\"one\"]\n")] {
                let _ = std::fs::remove_file(&file);
                if let Some(half) = seen {
                    std::fs::write(&file, format!("{version}{half}")).unwrap();
                }
                let (loaded, from) = (load(&p).unwrap(), super::source(&p));
                std::fs::write(&file, format!("{version}{whole}")).unwrap();
                let (mut terms, mut profiles) = (loaded.clone(), loaded.clone());
                terms.vocabulary.terms.push("mine".into());
                profiles.profiles.push(crate::gui::dto::Profile { name: "mine".into(), ..Default::default() });
                let e = super::save(&p, from.as_deref(), &loaded, &profiles).unwrap_err();
                assert!(e.field.as_deref() == Some("profiles") && e.msg.contains("nothing saved") && e.msg.contains(own), "{own}: {e:?}");
                assert!(e.msg.contains("press Revert") && !e.msg.contains("mine"), "{e:?}");
                assert_eq!(std::fs::read_to_string(&file).unwrap(), format!("{version}{whole}"), "{own}");
                let now = super::save(&p, from.as_deref(), &loaded, &terms).unwrap();
                assert_eq!((now.vocabulary.terms, now.profiles.len()), (vec!["one".to_string(), "two".into(), "mine".into()], 2), "{own}");
                std::fs::write(&file, format!("{version}{whole}")).unwrap();
                // what is no list is saved, and the lists of the file stay
                let now = super::save(&p, from.as_deref(), &loaded, &gain(&loaded)).unwrap();
                assert_eq!((now.max_gain_db, now.vocabulary.terms.len(), now.profiles.len()), (7, 2, 2), "{own}");
                // both sides made the same change
                let mut same = loaded.clone();
                same.vocabulary.terms = now.vocabulary.terms.clone();
                super::save(&p, from.as_deref(), &loaded, &same).unwrap();
            }
            std::fs::remove_file(&file).unwrap();
        }
    }

    /// Without a daemon a save waits for the split of `config.toml` and reads after it, as docs/interfaces/configuration.md says: what the
    /// split has written counts, and the change lands in the new file.
    #[test]
    fn a_save_that_waits_reads_after_the_lock() {
        let p = tmp("waits");
        std::fs::write(&p, "threads = 3\n[vocabulary]\nterms = [\"one\"]\n").unwrap();
        let loaded = load(&p).unwrap();
        let split = crate::config::ConfigSet::of(&p).lock_old().unwrap();
        let mut s = gain(&loaded);
        s.vocabulary.terms.push("mine".into());
        let saver = std::thread::spawn({
            let (path, loaded) = (p.to_path_buf(), loaded.clone());
            move || super::save(&path, Some(&path), &loaded, &s)
        });
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(!saver.is_finished(), "the save waits");
        let own = p.with_file_name("dictate.toml");
        std::fs::write(&own, "schema_version = 2\nthreads = 5\n[vocabulary]\nterms = [\"one\", \"hand\"]\n").unwrap();
        drop(split);
        let now = saver.join().unwrap().unwrap();
        assert_eq!((now.threads, now.max_gain_db, now.vocabulary.terms.join(" ")), (5, 7, "one hand mine".to_string()));
        assert_eq!(load(&p).unwrap(), now);
        assert!(!std::fs::read_to_string(&p).unwrap().contains("mine"));
    }

    /// The window and the file write the same list in the same form: with a file that nobody else has changed, every list can be saved.
    #[test]
    fn a_list_that_only_the_window_changed_is_saved() {
        let p = tmp("list-alone");
        let rest = "[vocabulary]\nterms = [\"one\"]\n[vocabulary.replacements]\n\"post gress\" = \"PostgreSQL\"\n[[profiles]]\nname = \"mail\"\nmatch_class = [\"thunderbird\"]\n[[profiles]]\nname = \"chat\"\nmatch_class = [\"a\", \"b\"]\nlanguage = \"en\"\n";
        for (own, start) in
            [("config.toml", "[actions]\nterminal_classes = [\"kitty\"]\n"), ("dictate.toml", "schema_version = 2\n[typing]\nterminal_classes = [\"kitty\"]\n")]
        {
            let file = p.with_file_name(own);
            let text = format!("{start}{rest}");
            let changes: [fn(&mut Settings); 5] = [
                |s| s.vocabulary.terms.push("two".into()),
                |s| s.vocabulary.replacements.push(("vue ex".into(), "Vuex".into())),
                |s| s.profiles[1].match_class.push("c".into()),
                |s| drop(s.profiles.remove(0)),
                |s| s.actions.terminal_classes.push("foot".into()),
            ];
            for (i, change) in changes.into_iter().enumerate() {
                std::fs::write(&file, &text).unwrap();
                let loaded = load(&p).unwrap();
                let mut s = loaded.clone();
                change(&mut s);
                assert_ne!(s, loaded, "{own}, {i}");
                let now = super::save(&p, super::source(&p).as_deref(), &loaded, &s).unwrap_or_else(|e| panic!("{own}, {i}: {e:?}"));
                assert_eq!(now, s, "{own}, {i}");
            }
            std::fs::remove_file(&file).unwrap();
        }
    }

    /// Without a daemon, too, a change of `dictate.toml` by hand stays, also in the section that the user changes here.
    #[test]
    fn saving_keeps_a_change_by_hand_in_the_same_section() {
        let p = tmp("by-hand");
        for own in ["config.toml", "dictate.toml"] {
            let file = p.with_file_name(own);
            let version = if own == "config.toml" { "" } else { "schema_version = 2\n" };
            std::fs::write(&file, format!("{version}[typing]\ndelay_ms = 5\n")).unwrap();
            let loaded = load(&p).unwrap();
            let text = std::fs::read_to_string(&file).unwrap();
            std::fs::write(&file, text.replace("delay_ms = 5", "delay_ms = 9 # by hand")).unwrap();
            let mut s = loaded.clone();
            s.typing.trailing_space = !s.typing.trailing_space;
            let now = super::save(&p, super::source(&p).as_deref(), &loaded, &s).unwrap();
            assert_eq!((now.typing.delay_ms, now.typing.trailing_space), (9, s.typing.trailing_space), "{own}");
            assert_eq!(load(&p).unwrap(), now);
            assert!(std::fs::read_to_string(&file).unwrap().contains("delay_ms = 9 # by hand"), "{own}");
        }
    }

    #[test]
    fn save_keeps_comments_and_writes_only_changes() {
        let p = tmp("keep");
        std::fs::write(&p, "# mein Kommentar\nthreads = 4\n").unwrap();
        let mut s = load(&p).unwrap();
        s.language = "en".into();
        s.overlay.max_width = 900;
        s.vocabulary.replacements = vec![("post gress".into(), "PostgreSQL".into())];
        save(&p, &s).unwrap();
        let out = std::fs::read_to_string(&p).unwrap();
        assert!(out.contains("# mein Kommentar"));
        assert!(out.contains("language = \"en\""));
        assert!(out.contains("max_width = 900"));
        assert!(out.contains("post gress"));
        assert!(!out.contains("step_ms"), "{out}");
        let back = load(&p).unwrap();
        assert_eq!(back, s);
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    /// G4, decision D5: the region round-trips through the settings page, an old file without the key loads as `auto`,
    /// and `auto` writes nothing.
    #[test]
    fn region_roundtrips_and_auto_is_not_written() {
        let p = tmp("region");
        std::fs::write(&p, "# old file\nthreads = 4\n").unwrap();
        let mut s = load(&p).unwrap();
        assert_eq!(s.region, "auto");
        s.region = "CH".into();
        save(&p, &s).unwrap();
        assert!(std::fs::read_to_string(&p).unwrap().contains("region = \"CH\""));
        assert_eq!(load(&p).unwrap().region, "CH");
        s.region = "AT".into();
        save(&p, &s).unwrap();
        assert_eq!(load(&p).unwrap().region, "AT");
        s.region = "auto".into();
        save(&p, &s).unwrap();
        assert_eq!(load(&p).unwrap().region, "auto");
        s.region = "FR".into();
        let e = save(&p, &s).unwrap_err();
        assert_eq!(e.field.as_deref(), Some("region"));
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    #[test]
    fn save_roundtrips_profiles_and_modes() {
        let p = tmp("prof");
        let mut s = Settings::default();
        s.profiles.push(crate::gui::dto::Profile { name: "term".into(), match_class: vec!["kitty".into()], ..Default::default() });
        s.ai.modes.retain(|(k, _)| k != "email");
        s.features.history = true;
        save(&p, &s).unwrap();
        let back = load(&p).unwrap();
        assert_eq!(back.profiles, s.profiles);
        assert!(back.features.history);
        assert_eq!(back.ai.modes.len(), crate::config::BUILTIN_MODES.len() - 1);
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    #[test]
    fn apply_without_changes_drops_frozen_default_modes() {
        // so hatte das Fenster die eingebauten Modi wortgleich in die Datei geschrieben
        let p = tmp("frozen");
        let mut src = String::from("# mine\n[ai]\npreset = \"anthropic\"\nprovider = \"anthropic\"\n[ai.modes]\n");
        for (name, prompt) in crate::config::BUILTIN_MODES {
            src.push_str(&format!("{name} = \"\"\"\n{prompt}\"\"\"\n"));
        }
        std::fs::write(&p, &src).unwrap();
        let mut s = load(&p).unwrap();
        assert_eq!(s.ai.modes, Settings::default().ai.modes);
        save(&p, &s).unwrap();
        let out = std::fs::read_to_string(&p).unwrap();
        assert!(out.contains("# mine") && !out.contains("[ai.modes]"), "{out}");
        // ein geänderter und ein entfernter Modus: nur diese stehen danach in der Datei
        s.ai.modes.retain(|(k, _)| k != "email");
        s.ai.modes.iter_mut().find(|(k, _)| k == "clean").unwrap().1 = "Fix it.".into();
        save(&p, &s).unwrap();
        let out = std::fs::read_to_string(&p).unwrap();
        assert!(out.contains("removed_modes = [\"email\"]") && out.contains("clean = \"Fix it.\"") && !out.contains("to_de"), "{out}");
        assert_eq!(load(&p).unwrap(), s);
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    #[test]
    fn model_that_cannot_run_names_the_field() {
        let p = tmp("model");
        let mut s = Settings::default();
        s.features.actions = true;
        s.ai.preset = "anthropic".into();
        s.ai.provider = "anthropic".into();
        s.ai.model = "qwen2.5:7b-instruct".into();
        assert_eq!(save(&p, &s).unwrap_err().field.as_deref(), Some("ai.model"));
        s.ai.model.clear();
        save(&p, &s).unwrap();
        assert!(!std::fs::read_to_string(&p).unwrap().contains("model"));
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    #[test]
    fn invalid_value_names_the_field_and_writes_nothing() {
        let p = tmp("bad");
        let mut s = Settings::default();
        s.overlay.opacity = 1.5;
        let e = save(&p, &s).unwrap_err();
        assert_eq!(e.field.as_deref(), Some("overlay.opacity"));
        assert!(!p.exists());
        s.overlay.opacity = 0.5;
        s.profiles.push(Default::default());
        let e = save(&p, &s).unwrap_err();
        assert!(e.field.unwrap().contains("profiles"));
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    #[test]
    fn missing_file_gives_defaults() {
        let p = tmp("none");
        assert_eq!(load(&p).unwrap(), Settings::default());
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    #[test]
    fn unchanged_unavailable_model_does_not_block_saving_other_settings() {
        let p = tmp("unavailable-model");
        let folder = p.parent().unwrap().join("parakeet");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(&p, format!("model = \"{}\"\n", folder.display())).unwrap();
        let mut s = load(&p).unwrap();
        s.language = "en".into();
        // Das Modell steht schon so in der Datei: auch ohne ONNX geht das Speichern des Übrigen durch
        save(&p, &s).unwrap();
        assert!(std::fs::read_to_string(&p).unwrap().contains("language = \"en\""));

        // Erst die Wahl eines solchen Modells scheitert, am Feld model, wenn die Fassung es nicht ausführen kann
        let other = p.parent().unwrap().join("other-folder");
        std::fs::create_dir_all(&other).unwrap();
        s.model = other.display().to_string();
        let verdict = save(&p, &s);
        if dictate_models::onnx_available() {
            verdict.unwrap();
        } else {
            let e = verdict.unwrap_err();
            assert_eq!(e.field.as_deref(), Some("model"));
            assert!(e.msg.contains("no ONNX support"), "{}", e.msg);
        }
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    #[test]
    fn profile_model_saves_only_overrides_and_roundtrips() {
        let p = tmp("profile-model");
        let mut s = Settings::default();
        s.profiles.push(crate::gui::dto::Profile { name: "term".into(), match_class: vec!["kitty".into()], ..Default::default() });
        s.profiles.push(crate::gui::dto::Profile {
            name: "mail".into(),
            match_class: vec!["thunderbird".into()],
            model: "~/models/ggml-small.bin".into(),
            ..Default::default()
        });
        save(&p, &s).unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        let blocks: Vec<&str> = text.split("[[profiles]]").skip(1).collect();
        assert_eq!(blocks.len(), 2, "{text}");
        assert!(!blocks[0].contains("model"), "default empty profile model must not be saved: {}", blocks[0]);
        assert!(blocks[1].contains("model = \"~/models/ggml-small.bin\""), "override must be saved: {}", blocks[1]);
        assert_eq!(load(&p).unwrap(), s);
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }
}
