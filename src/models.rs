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

//! Katalog bekannter Modelle und Liste der installierten Dateien. Heruntergeladen wird im Einstellungsfenster
//! (Fortschritt, SHA-256-Prüfung), der Daemon liefert hier nur die Daten für `list_models`.

use crate::config::SILERO_VAD_FILE;
pub use crate::config::{default_model_id, models_dir, parakeet_int8_path, PARAKEET_INT8_ID, SILERO_VAD_ID, WHISPER_DEFAULT_ID};
use serde_json::{json, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Engine {
    Whisper,
    Parakeet,
    SileroVad,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Languages {
    Multilingual,
    Listed(&'static [&'static str]),
    Independent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CatalogFile {
    pub name: &'static str,
    pub url: &'static str,
    pub sha256: &'static str,
    pub size: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CatalogEntry {
    pub id: &'static str,
    pub engine: Engine,
    pub languages: Languages,
    pub files: &'static [CatalogFile],
    /// Richtwerte in MiB; `None` bedeutet, dass kein passender Wert vorliegt.
    pub ram_mib: Option<u32>,
    pub vram_mib: Option<u32>,
    pub license: &'static str,
    pub attribution: &'static str,
    /// Kurzbeschreibung (Englisch, für die Anzeige)
    pub note: &'static str,
}

impl CatalogEntry {
    pub fn disk_bytes(&self) -> u64 {
        self.files.iter().map(|file| file.size).sum()
    }
}

// Parakeet: feste Revision des ONNX-Exports. SHA-256 aus den LFS-OIDs
// und für vocab.txt aus der Datei selbst.
const PARAKEET_FILES: &[CatalogFile] = &[
    CatalogFile {
        name: "nemo128.onnx",
        url: "https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/8f23f0c03c8761650bdb5b40aaf3e40d2c15f1ce/nemo128.onnx",
        sha256: "a9fde1486ebfcc08f328d75ad4610c67835fea58c73ba57e3209a6f6cf019e9f",
        size: 139_764,
    },
    CatalogFile {
        name: "encoder-model.int8.onnx",
        url: "https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/8f23f0c03c8761650bdb5b40aaf3e40d2c15f1ce/encoder-model.int8.onnx",
        sha256: "6139d2fa7e1b086097b277c7149725edbab89cc7c7ae64b23c741be4055aff09",
        size: 652_183_999,
    },
    CatalogFile {
        name: "decoder_joint-model.int8.onnx",
        url: "https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/8f23f0c03c8761650bdb5b40aaf3e40d2c15f1ce/decoder_joint-model.int8.onnx",
        sha256: "eea7483ee3d1a30375daedc8ed83e3960c91b098812127a0d99d1c8977667a70",
        size: 18_202_004,
    },
    CatalogFile {
        name: "vocab.txt",
        url: "https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/8f23f0c03c8761650bdb5b40aaf3e40d2c15f1ce/vocab.txt",
        sha256: "d58544679ea4bc6ac563d1f545eb7d474bd6cfa467f0a6e2c1dc1c7d37e3c35d",
        size: 93_939,
    },
];

/// Bekannte Modelle samt Dateigrößen und Prüfsummen.
pub const CATALOG: &[CatalogEntry] = &[
    CatalogEntry {
        id: "large-v3-turbo-q5_0",
        engine: Engine::Whisper,
        languages: Languages::Multilingual,
        files: &[CatalogFile {
            name: "ggml-large-v3-turbo-q5_0.bin",
            url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo-q5_0.bin",
            sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2",
            size: 574_041_195,
        }],
        // CUDA-Messung, PLAN-features.md, Abschnitt 3.1.
        ram_mib: Some(674),
        vram_mib: Some(1_152),
        license: "MIT",
        attribution: "OpenAI; GGML conversion from ggerganov/whisper.cpp",
        note: "Default. Whisper large-v3-turbo, 5-bit quantized: fast and accurate, about 1.2 GB of VRAM.",
    },
    CatalogEntry {
        id: "large-v3-turbo",
        engine: Engine::Whisper,
        languages: Languages::Multilingual,
        files: &[CatalogFile {
            name: "ggml-large-v3-turbo.bin",
            url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo.bin",
            sha256: "1fc70f774d38eb169993ac391eea357ef47c88757ef72ee5943879b7e8e2bc69",
            size: 1_624_555_275,
        }],
        ram_mib: None,
        vram_mib: Some(2_400),
        license: "MIT",
        attribution: "OpenAI; GGML conversion from ggerganov/whisper.cpp",
        note: "Whisper large-v3-turbo, full precision: slightly more accurate, about 2.5 GB of VRAM.",
    },
    CatalogEntry {
        id: "small",
        engine: Engine::Whisper,
        languages: Languages::Multilingual,
        files: &[CatalogFile {
            name: "ggml-small.bin",
            url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-small.bin",
            sha256: "1be3a9b2063867b937e64e2ec7483364a79917e157fa98c5d94b5c1fffea987b",
            size: 487_601_967,
        }],
        ram_mib: None,
        vram_mib: None,
        license: "MIT",
        attribution: "OpenAI; GGML conversion from ggerganov/whisper.cpp",
        note: "Whisper small: for weak GPUs or CPU-only use, noticeably less accurate.",
    },
    CatalogEntry {
        id: "medium-q5_0",
        engine: Engine::Whisper,
        languages: Languages::Multilingual,
        files: &[CatalogFile {
            name: "ggml-medium-q5_0.bin",
            url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-medium-q5_0.bin",
            sha256: "19fea4b380c3a618ec4723c3eef2eb785ffba0d0538cf43f8f235e7b3b34220f",
            size: 539_212_467,
        }],
        ram_mib: None,
        vram_mib: None,
        license: "MIT",
        attribution: "OpenAI; GGML conversion from ggerganov/whisper.cpp",
        note: "Whisper medium, 5-bit quantized: middle ground between small and large.",
    },
    CatalogEntry {
        id: "silero-v5.1.2",
        engine: Engine::SileroVad,
        languages: Languages::Independent,
        files: &[CatalogFile {
            name: SILERO_VAD_FILE,
            url: "https://huggingface.co/ggml-org/whisper-vad/resolve/main/ggml-silero-v5.1.2.bin",
            sha256: "29940d98d42b91fbd05ce489f3ecf7c72f0a42f027e4875919a28fb4c04ea2cf",
            size: 885_098,
        }],
        ram_mib: None,
        vram_mib: None,
        license: "MIT",
        attribution: "Silero Team; GGML conversion by ggml-org",
        note: "Silero voice activity detection (needed next to every Whisper model).",
    },
    CatalogEntry {
        id: PARAKEET_INT8_ID,
        engine: Engine::Parakeet,
        languages: Languages::Listed(&[
            "bg", "cs", "da", "de", "el", "en", "es", "et", "fi", "fr", "hr", "hu", "it", "lt", "lv", "mt", "nl", "pl", "pt", "ro", "ru", "sk", "sl", "sv",
            "uk",
        ]),
        files: PARAKEET_FILES,
        // CPU-Messung der Rust-Engine, PLAN-features.md, E3.
        ram_mib: Some(1_660),
        vram_mib: Some(0),
        license: "CC-BY-4.0",
        attribution: "© NVIDIA; ONNX export and quantization by istupakov",
        note: "Parakeet TDT 0.6B v3, int8 quantized, runs on the CPU with ONNX Runtime.",
    },
];

/// Modell aus dem Katalog nach Id.
pub fn find(id: &str) -> Option<&'static CatalogEntry> {
    CATALOG.iter().find(|e| e.id == id)
}

/// Vorgabemodell dieser Build-Konfiguration (Parakeet int8 bei `onnx` ohne `cuda`, sonst Whisper large-v3-turbo-q5_0).
pub fn default_entry() -> &'static CatalogEntry {
    find(default_model_id()).expect("default model must exist in catalog")
}

/// Benötigtes Silero-VAD-Modell aus dem Katalog.
pub fn default_vad_entry() -> &'static CatalogEntry {
    find(SILERO_VAD_ID).expect("Silero VAD model must exist in catalog")
}

/// Prüft, ob alle Komponenten eines Katalogeintrags in erwarteter Größe unter `dir` liegen.
pub fn is_entry_installed_in(entry: &CatalogEntry, dir: &std::path::Path) -> bool {
    let has_file =
        |base: &std::path::Path, file: &CatalogFile| base.join(file.name).symlink_metadata().is_ok_and(|meta| meta.is_file() && meta.len() == file.size);
    match entry.files {
        [] => false,
        [file] => has_file(dir, file),
        files => {
            let target = dir.join(entry.id);
            target.symlink_metadata().is_ok_and(|meta| meta.is_dir()) && files.iter().all(|file| has_file(&target, file))
        }
    }
}

/// Fehlende Einträge aus Vorgabemodell und Silero-VAD unter `dir`.
pub fn missing_default_entries_in(dir: &std::path::Path) -> Vec<&'static CatalogEntry> {
    [default_entry(), default_vad_entry()].into_iter().filter(|entry| !is_entry_installed_in(entry, dir)).collect()
}

fn non_empty_file(path: &std::path::Path) -> bool {
    path.metadata().is_ok_and(|meta| meta.is_file() && meta.len() > 0)
}

fn parakeet_folder_present(dir: &std::path::Path) -> bool {
    non_empty_file(&dir.join("nemo128.onnx"))
        && (non_empty_file(&dir.join("encoder-model.int8.onnx")) || non_empty_file(&dir.join("encoder-model.onnx")))
        && (non_empty_file(&dir.join("decoder_joint-model.int8.onnx")) || non_empty_file(&dir.join("decoder_joint-model.onnx")))
        && non_empty_file(&dir.join("vocab.txt"))
}

/// Prüft ohne Hashing, ob Modellpfad und Silero-VAD lokal vorliegen.
pub fn configured_paths_present(model: &std::path::Path, vad: &std::path::Path) -> bool {
    let model_ok = if model.is_dir() {
        cfg!(feature = "onnx") && parakeet_folder_present(model)
    } else if cfg!(all(feature = "onnx", not(feature = "cuda"))) && model == parakeet_int8_path() {
        false
    } else {
        non_empty_file(model)
    };
    model_ok && non_empty_file(vad)
}

/// Prüft ohne Hashing, ob das konfigurierte Erkennungsmodell samt Silero-VAD lokal vorliegt.
pub fn configured_models_present(cfg: &crate::config::Config) -> bool {
    configured_paths_present(&cfg.model_path(), &cfg.vad_model_path())
}

/// Eine installierte Modelldatei.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub file: String,
    pub size: u64,
}

/// Dateien `*.bin` in `dir`, nach Namen sortiert; ein fehlendes Verzeichnis ergibt eine leere Liste.
pub fn installed_in(dir: &std::path::Path) -> Vec<Installed> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut v: Vec<Installed> = rd
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().is_some_and(|x| x == "bin"))
        .filter_map(|e| {
            let md = e.metadata().ok().filter(|m| m.is_file())?;
            Some(Installed { file: e.file_name().to_string_lossy().into_owned(), size: md.len() })
        })
        .collect();
    v.sort_by(|a, b| a.file.cmp(&b.file));
    v
}

pub fn installed() -> Vec<Installed> {
    installed_in(&models_dir())
}

/// Antwortdaten für `list_models` (die Dateien kommen aus `dir`).
pub fn list_json_in(dir: &std::path::Path) -> Value {
    let installed: Vec<Value> = installed_in(dir).into_iter().map(|i| json!({"file": i.file, "size": i.size})).collect();
    // Das bisherige Protokoll bedient den Ein-Datei-Download. Mehrdateien-Einträge folgen mit dem neuen Download.
    let catalog: Vec<Value> = CATALOG
        .iter()
        .filter_map(|entry| match entry.files {
            [file] => Some(json!({
                "id": entry.id, "file": file.name, "url": file.url,
                "sha256": file.sha256, "size": file.size, "note": entry.note
            })),
            _ => None,
        })
        .collect();
    json!({"installed": installed, "catalog": catalog, "dir": dir.display().to_string()})
}

pub fn list_json() -> Value {
    list_json_in(&models_dir())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_is_consistent() {
        let mut ids = std::collections::HashSet::new();
        for entry in CATALOG {
            assert!(ids.insert(entry.id), "{}", entry.id);
            assert!(!entry.files.is_empty() && !entry.license.is_empty() && !entry.attribution.is_empty());
            let mut names = std::collections::HashSet::new();
            for file in entry.files {
                assert!(names.insert(file.name), "{}", file.name);
                assert!(file.url.starts_with("https://huggingface.co/"), "{}", entry.id);
                assert_eq!(file.url.rsplit('/').next(), Some(file.name));
                assert!(!file.name.contains(['/', '\\']) && !matches!(file.name, "" | "." | ".."));
                assert!(file.size > 0);
                assert_eq!(file.sha256.len(), 64);
                assert!(file.sha256.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
            }
        }
        assert_eq!(find("small").unwrap().files[0].name, "ggml-small.bin");
        assert!(find("nope").is_none());
        let c = crate::config::Config::default();
        if cfg!(all(feature = "onnx", not(feature = "cuda"))) {
            assert_eq!(c.model_path(), parakeet_int8_path());
        } else {
            assert!(c.model.ends_with(find("large-v3-turbo-q5_0").unwrap().files[0].name));
        }
        assert!(c.vad_model.ends_with(find("silero-v5.1.2").unwrap().files[0].name));
    }

    #[test]
    fn parakeet_int8_catalog_entry() {
        let entry = find("parakeet-tdt-0.6b-v3-int8").unwrap();
        assert_eq!(entry.engine, Engine::Parakeet);
        assert_eq!(entry.license, "CC-BY-4.0");
        assert!(entry.attribution.contains("NVIDIA") && entry.attribution.contains("istupakov"));
        let Languages::Listed(languages) = entry.languages else { panic!("missing languages") };
        assert_eq!(languages.len(), 25);
        assert!(languages.contains(&"de"));
        let names: Vec<_> = entry.files.iter().map(|file| file.name).collect();
        assert_eq!(names, ["nemo128.onnx", "encoder-model.int8.onnx", "decoder_joint-model.int8.onnx", "vocab.txt"]);
        assert_eq!(entry.disk_bytes(), 670_619_706);
        assert_eq!(entry.vram_mib, Some(0));
    }

    #[test]
    fn installed_lists_only_bin_files() {
        let d = std::env::temp_dir().join(format!("dictate-models-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("sub.bin")).unwrap();
        std::fs::write(d.join("b.bin"), [0u8; 10]).unwrap();
        std::fs::write(d.join("a.bin"), [0u8; 3]).unwrap();
        std::fs::write(d.join("note.txt"), "x").unwrap();
        assert_eq!(installed_in(&d), vec![Installed { file: "a.bin".into(), size: 3 }, Installed { file: "b.bin".into(), size: 10 }]);
        let j = list_json_in(&d);
        assert_eq!(j["installed"][1]["file"], "b.bin");
        assert_eq!(j["catalog"].as_array().unwrap().len(), 5);
        assert_eq!(j["catalog"][0]["id"], "large-v3-turbo-q5_0");
        assert!(j["catalog"][0]["sha256"].is_string());
        assert!(installed_in(&d.join("missing")).is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn default_model_follows_build_features_and_checks_vad() {
        let default = default_entry();
        if cfg!(all(feature = "onnx", not(feature = "cuda"))) {
            assert_eq!(default.id, PARAKEET_INT8_ID);
            assert_eq!(default.engine, Engine::Parakeet);
        } else {
            assert_eq!(default.id, WHISPER_DEFAULT_ID);
            assert_eq!(default.engine, Engine::Whisper);
        }
        let vad = default_vad_entry();
        assert_eq!(vad.id, SILERO_VAD_ID);
        assert_eq!(vad.engine, Engine::SileroVad);

        let dir = std::env::temp_dir().join(format!("dictate-default-models-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(missing_default_entries_in(&dir).iter().map(|e| e.id).collect::<Vec<_>>(), vec![default.id, vad.id]);

        let install_entry = |entry: &CatalogEntry| {
            let base = if entry.files.len() > 1 {
                let sub = dir.join(entry.id);
                std::fs::create_dir_all(&sub).unwrap();
                sub
            } else {
                dir.clone()
            };
            for file in entry.files {
                std::fs::File::create(base.join(file.name)).unwrap().set_len(file.size).unwrap();
            }
        };

        install_entry(default);
        assert!(is_entry_installed_in(default, &dir));
        assert_eq!(missing_default_entries_in(&dir).iter().map(|e| e.id).collect::<Vec<_>>(), vec![vad.id]);

        // Falsche Dateigröße zählt nicht als installiert.
        std::fs::write(dir.join(vad.files[0].name), b"too-short").unwrap();
        assert!(!is_entry_installed_in(vad, &dir));
        assert_eq!(missing_default_entries_in(&dir).iter().map(|e| e.id).collect::<Vec<_>>(), vec![vad.id]);

        install_entry(vad);
        assert!(is_entry_installed_in(vad, &dir));
        assert!(missing_default_entries_in(&dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn configured_models_present_checks_model_and_vad() {
        let dir = std::env::temp_dir().join(format!("dictate-configured-models-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let whisper = dir.join("model.bin");
        let vad = dir.join("vad.bin");
        let mut cfg = crate::config::Config { model: whisper.display().to_string(), vad_model: vad.display().to_string(), ..Default::default() };
        assert!(!configured_models_present(&cfg));

        std::fs::write(&whisper, b"whisper").unwrap();
        assert!(!configured_models_present(&cfg), "VAD still missing");

        std::fs::write(&vad, b"").unwrap();
        assert!(!configured_models_present(&cfg), "empty VAD must not count");

        std::fs::write(&vad, b"vad").unwrap();
        assert!(configured_models_present(&cfg));

        let parakeet = dir.join("parakeet");
        std::fs::create_dir_all(&parakeet).unwrap();
        cfg.model = parakeet.display().to_string();
        assert!(!configured_models_present(&cfg));
        for name in ["nemo128.onnx", "encoder-model.int8.onnx", "decoder_joint-model.int8.onnx", "vocab.txt"] {
            std::fs::write(parakeet.join(name), b"x").unwrap();
        }
        assert_eq!(configured_models_present(&cfg), cfg!(feature = "onnx"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
