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

//! Model catalog, local file checks and verification receipts. Transfers live in `dictate-model-download`.

#[cfg(feature = "verification")]
pub mod upgrade_status;
#[cfg(feature = "verification")]
pub mod verification;

pub const SILERO_VAD_FILE: &str = "ggml-silero-v5.1.2.bin";
pub const SILERO_VAD_ID: &str = "silero-v5.1.2";
/// Admission budget for the optional fp32 encoder, including headroom above the measured peak.
pub const PARAKEET_CUDA_MIB: u32 = 4096;
pub const PARAKEET_INT8_ID: &str = "parakeet-tdt-0.6b-v3-int8";
pub const WHISPER_DEFAULT_ID: &str = "large-v3-turbo-q5_0";

/// Kurzgrund, warum Parakeet in einer Fassung ohne ONNX nicht läuft (Zeile im Katalog, Hinweis am Feld).
pub const NO_ONNX: &str = "this build has no ONNX support";

/// Ob diese Fassung Modelle über ONNX Runtime (Parakeet) ausführen kann: heute das Cargo-Feature `onnx`.
pub const fn onnx_available() -> bool {
    cfg!(feature = "onnx")
}

/// Meldung für ein Parakeet-Modell in einer Fassung ohne ONNX (Start des Daemons, Speichern der Einstellungen): nennt die
/// Ursache und was zu tun ist, ohne Pfade.
pub fn no_onnx_message() -> String {
    format!("The configured speech model cannot run: {NO_ONNX}. Choose a Whisper model, or install a build with ONNX support (the Arch packages dictate and dictate-cpu have it)")
}

/// Was eine Engine-Art vom Aufrufer annimmt: die Tabelle, aus der das Einstellungsfenster seine Hinweise ableitet und aus
/// der `dictate-engines` die Fähigkeiten seiner Engines bildet (eine Quelle, kein zweiter Satz von Werten).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accepts {
    /// Die Engine wertet einen Prompt (Vokabular-Begriffe, Ende des festgeschriebenen Texts) aus.
    pub vocabulary_prompt: bool,
    /// Die Engine nimmt eine feste Sprache (Konfiguration, Profil) entgegen; sonst erkennt sie die Sprache selbst.
    pub language_hint: bool,
}

/// Whisper nimmt Prompt und Sprache an.
pub const WHISPER_ACCEPTS: Accepts = Accepts { vocabulary_prompt: true, language_hint: true };
/// Parakeet erkennt die Sprache selbst und kennt keinen Prompt.
pub const PARAKEET_ACCEPTS: Accepts = Accepts { vocabulary_prompt: false, language_hint: false };

/// Was die Engine-Art annimmt (das VAD-Modell wie Whisper, es wird nie als Erkennungsmodell gewählt).
pub const fn accepts_for_engine(engine: Engine) -> Accepts {
    match engine {
        Engine::Parakeet => PARAKEET_ACCEPTS,
        Engine::Whisper | Engine::SileroVad => WHISPER_ACCEPTS,
    }
}

/// Was das Modell an diesem Pfad annimmt, ohne eine Engine zu laden.
pub fn accepts_for_path(path: &std::path::Path) -> Accepts {
    accepts_for_engine(engine_for_path(path))
}

/// Ob die Modellangabe ein Parakeet-Modell meint: ein Ordner (die vier ONNX-Dateien), auch ein noch nicht
/// heruntergeladener Katalogordner. Alles andere ist eine Whisper-Datei.
pub fn is_parakeet_path(model: &std::path::Path) -> bool {
    model.is_dir() || model == parakeet_int8_path()
}

/// Katalog-ID des Standardmodells der gebauten Fassung.
pub const fn default_model_id() -> &'static str {
    if cfg!(all(feature = "onnx", not(feature = "cuda"))) {
        PARAKEET_INT8_ID
    } else {
        WHISPER_DEFAULT_ID
    }
}

/// Datenverzeichnis für heruntergeladene Modelle.
pub fn models_dir() -> std::path::PathBuf {
    dirs::data_dir().unwrap_or_else(|| std::path::PathBuf::from(".")).join("dictate/models")
}

pub fn parakeet_int8_path() -> std::path::PathBuf {
    models_dir().join(PARAKEET_INT8_ID)
}

/// Ersetzt ein führendes `~` bzw. `~/` durch das Home-Verzeichnis.
pub fn expand_tilde(p: &str) -> std::path::PathBuf {
    if p == "~" {
        return dirs::home_dir().unwrap_or_else(|| std::path::PathBuf::from(p));
    }
    if let Some(rest) = p.strip_prefix("~/") {
        if let Some(h) = dirs::home_dir() {
            return h.join(rest);
        }
    }
    std::path::PathBuf::from(p)
}

use serde_json::{json, Value};
// the guard of the test directories, shared by the tests of every crate (only for tests, std only)
#[cfg(test)]
#[path = "../../../tests/test_dir/mod.rs"]
mod test_dir;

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
    pub fn includes_fp32(&self) -> bool {
        self.includes_fp32_for(Memory::system().prefers_fp32(), false)
    }

    pub fn includes_fp32_for(&self, cpu_fp32: bool, cuda: bool) -> bool {
        self.id == PARAKEET_INT8_ID && (cpu_fp32 || cuda)
    }

    /// The base files alone determine whether recognition is available.
    pub fn base_bytes(&self) -> u64 {
        self.files.iter().map(|file| file.size).sum()
    }

    pub fn disk_bytes(&self) -> u64 {
        self.disk_bytes_for(Memory::system().prefers_fp32(), false)
    }

    pub fn disk_bytes_for(&self, cpu_fp32: bool, cuda: bool) -> u64 {
        self.base_bytes() + if self.includes_fp32_for(cpu_fp32, cuda) { FP32_BYTES } else { 0 }
    }

    pub fn expected_ram_mib(&self) -> Option<u32> {
        if self.includes_fp32() {
            Some(2480)
        } else {
            self.ram_mib
        }
    }
}

// Keep the base model and optional encoder on the same immutable export.
macro_rules! parakeet_url {
    ($file:literal) => {
        concat!("https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/96a516af41686ac16739edcdf3f3292d8cab5789/", $file)
    };
}

/// The optional encoder shares the int8 bundle's decoder, joiner, preprocessor and vocabulary.
pub const FP32_ENCODER: [CatalogFile; 2] = [
    CatalogFile {
        name: "encoder-model.onnx",
        url: parakeet_url!("encoder-model.onnx"),
        sha256: "98a74b21b4cc0017c1e7030319a4a96f4a9506e50f0708f3a516d02a77c96bb1",
        size: 41_770_866,
    },
    CatalogFile {
        name: "encoder-model.onnx.data",
        url: parakeet_url!("encoder-model.onnx.data"),
        sha256: "9a22d372c51455c34f13405da2520baefb7125bd16981397561423ed32d24f36",
        size: 2_435_420_160,
    },
];
pub const FP32_BYTES: u64 = FP32_ENCODER[0].size + FP32_ENCODER[1].size;

#[derive(Clone, Copy, Debug)]
pub struct Memory {
    total_kib: Option<u64>,
    limit_kib: Option<u64>,
}

impl Memory {
    pub fn system() -> Self {
        static MEMORY: std::sync::OnceLock<Memory> = std::sync::OnceLock::new();
        *MEMORY.get_or_init(|| {
            #[cfg(target_os = "linux")]
            {
                Self::read(std::path::Path::new("/proc/meminfo")).with_cgroup(std::path::Path::new("/proc/self/cgroup"), std::path::Path::new("/sys/fs/cgroup"))
            }
            #[cfg(not(target_os = "linux"))]
            Self { total_kib: None, limit_kib: None }
        })
    }

    fn read(path: &std::path::Path) -> Self {
        let info = std::fs::read_to_string(path).ok();
        let total_kib = info.as_deref().and_then(|text| {
            let mut fields = text.lines().find_map(|line| line.strip_prefix("MemTotal:"))?.split_whitespace();
            let kib = fields.next()?.parse().ok()?;
            (fields.next()? == "kB" && fields.next().is_none()).then_some(kib)
        });
        Self { total_kib, limit_kib: None }
    }

    // A unit can inherit a tighter limit even when its own limit is missing or unlimited.
    fn with_cgroup(mut self, membership: &std::path::Path, root: &std::path::Path) -> Self {
        let Ok(groups) = std::fs::read_to_string(membership) else { return self };
        self.limit_kib = groups
            .lines()
            .filter_map(|line| {
                let mut fields = line.splitn(3, ':');
                let id = fields.next()?;
                let controllers = fields.next()?;
                let path = std::path::Path::new(fields.next()?.strip_prefix('/')?);
                if path.components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
                    return None;
                }
                let (mount, file) = if id == "0" && controllers.is_empty() {
                    (root.to_owned(), "memory.max")
                } else if controllers.split(',').any(|controller| controller == "memory") {
                    (root.join("memory"), "memory.limit_in_bytes")
                } else {
                    return None;
                };
                path.ancestors()
                    .filter_map(|ancestor| {
                        let text = std::fs::read_to_string(mount.join(ancestor).join(file)).ok()?;
                        let bytes = text.trim().parse::<u64>().ok()?;
                        // v1 represents unlimited memory as LONG_MAX rounded down to a page.
                        const V1_UNLIMITED: u64 = (i64::MAX as u64) & !0xffff;
                        (file == "memory.max" || bytes < V1_UNLIMITED).then_some(bytes / 1024)
                    })
                    .min()
            })
            .min();
        self
    }

    pub fn prefers_fp32(self) -> bool {
        const THRESHOLD: u64 = 16 * 1024 * 1024;
        self.total_kib.is_some_and(|kib| kib >= THRESHOLD) && self.limit_kib.is_none_or(|kib| kib >= THRESHOLD)
    }

    pub fn description(self) -> String {
        match self.total_kib {
            Some(kib) => {
                let limit = self.limit_kib.map(|n| format!(", {} MiB cgroup limit", n / 1024)).unwrap_or_default();
                format!("{} MiB RAM{limit}, 16 GiB threshold", kib / 1024)
            }
            None => "RAM unknown".into(),
        }
    }
}

// Parakeet: feste Revision des ONNX-Exports. SHA-256 aus den LFS-OIDs
// und für vocab.txt aus der Datei selbst.
const PARAKEET_FILES: &[CatalogFile] = &[
    CatalogFile {
        name: "nemo128.onnx",
        url: parakeet_url!("nemo128.onnx"),
        sha256: "a9fde1486ebfcc08f328d75ad4610c67835fea58c73ba57e3209a6f6cf019e9f",
        size: 139_764,
    },
    CatalogFile {
        name: "encoder-model.int8.onnx",
        url: parakeet_url!("encoder-model.int8.onnx"),
        sha256: "6139d2fa7e1b086097b277c7149725edbab89cc7c7ae64b23c741be4055aff09",
        size: 652_183_999,
    },
    CatalogFile {
        name: "decoder_joint-model.int8.onnx",
        url: parakeet_url!("decoder_joint-model.int8.onnx"),
        sha256: "eea7483ee3d1a30375daedc8ed83e3960c91b098812127a0d99d1c8977667a70",
        size: 18_202_004,
    },
    CatalogFile {
        name: "vocab.txt",
        url: parakeet_url!("vocab.txt"),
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
        note: "Silero voice activity detection (needed next to every speech model).",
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
        vram_mib: Some(PARAKEET_CUDA_MIB),
        license: "CC-BY-4.0",
        attribution: "© NVIDIA; ONNX export and quantization by istupakov",
        note: "Parakeet TDT 0.6B v3 on CPU or NVIDIA. At 16 GiB RAM or more, includes an fp32 encoder (+2.3 GiB).",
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

/// Target file or folder path for a catalog entry under `dir`.
pub fn entry_path_in(entry: &CatalogEntry, dir: &std::path::Path) -> std::path::PathBuf {
    match entry.files {
        [file] => dir.join(file.name),
        _ => dir.join(entry.id),
    }
}

/// Target file or folder path for a catalog entry under [`models_dir`].
pub fn entry_path(entry: &CatalogEntry) -> std::path::PathBuf {
    entry_path_in(entry, &models_dir())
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

pub fn is_managed_parakeet(dir: &std::path::Path) -> bool {
    let managed = parakeet_int8_path();
    dir == managed || matches!((dir.canonicalize(), managed.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

pub fn parakeet_folder_present(dir: &std::path::Path) -> bool {
    folder_present(dir, is_managed_parakeet(dir))
}

fn folder_present(dir: &std::path::Path, managed: bool) -> bool {
    if managed {
        return PARAKEET_FILES.iter().all(|file| dir.join(file.name).symlink_metadata().is_ok_and(|meta| meta.is_file() && meta.len() > 0));
    }
    non_empty_file(&dir.join("nemo128.onnx"))
        && (non_empty_file(&dir.join("encoder-model.int8.onnx")) || non_empty_file(&dir.join("encoder-model.onnx")))
        && (non_empty_file(&dir.join("decoder_joint-model.int8.onnx")) || non_empty_file(&dir.join("decoder_joint-model.onnx")))
        && non_empty_file(&dir.join("vocab.txt"))
}

/// Engine implied by a configured model path (directory or catalog Parakeet folder = Parakeet; file = Whisper).
pub fn engine_for_path(model: &std::path::Path) -> Engine {
    if is_parakeet_path(model) {
        Engine::Parakeet
    } else {
        Engine::Whisper
    }
}

/// Whether `model` uses GPU VRAM when CUDA support is `cuda`.
pub fn uses_gpu_for(model: &std::path::Path, cuda: bool, parakeet_cuda: bool) -> bool {
    cuda && (engine_for_path(model) == Engine::Whisper || parakeet_cuda)
}

/// Whether `model` uses GPU VRAM in this build.
pub fn uses_gpu(model: &std::path::Path, parakeet_cuda: bool) -> bool {
    uses_gpu_for(model, cfg!(feature = "cuda"), parakeet_cuda)
}

/// Short display name for a configured model path (strips the default models directory when under it).
pub fn display_name(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let path = expand_tilde(trimmed);
    if let Ok(rel) = path.strip_prefix(models_dir()) {
        if !rel.as_os_str().is_empty() {
            return rel.display().to_string();
        }
    }
    trimmed.to_string()
}

/// Warum `engine` mit `onnx` (siehe [`onnx_available`]) nicht läuft; `None` = sie läuft. Reine Funktion, damit beide
/// Zweige in einer Fassung prüfbar sind.
pub fn engine_unavailable(engine: Engine, onnx: bool) -> Option<&'static str> {
    match engine {
        Engine::Parakeet if !onnx => Some(NO_ONNX),
        _ => None,
    }
}

/// [`engine_unavailable`] für diese Fassung.
pub fn engine_unavailable_here(engine: Engine) -> Option<&'static str> {
    engine_unavailable(engine, onnx_available())
}

/// Was den Start mit dem konfigurierten Modell verhindert.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelProblem {
    /// Das Modell braucht eine Engine, die diese Fassung nicht hat (Grund wie [`NO_ONNX`]); Herunterladen hilft nicht.
    EngineUnavailable(&'static str),
    /// Modell oder Silero-VAD liegt nicht (nichtleer) vor.
    Missing,
}

impl ModelProblem {
    /// Ursache für Meldungen an den User (englisch, ohne Pfade).
    pub fn message(&self) -> String {
        match self {
            ModelProblem::EngineUnavailable(_) => no_onnx_message(),
            ModelProblem::Missing => "Speech model or Silero VAD is missing".into(),
        }
    }
}

/// Ob das Modell unter `model` eine Engine braucht, die diese Fassung nicht hat (`onnx` wie bei [`engine_unavailable`]);
/// ohne Blick auf die Dateien.
pub fn model_engine_problem(model: &std::path::Path, onnx: bool) -> Option<ModelProblem> {
    is_parakeet_path(model).then(|| engine_unavailable(Engine::Parakeet, onnx)).flatten().map(ModelProblem::EngineUnavailable)
}

/// Prüft ohne Hashing, ob das Modell unter `model` mit der Silero-VAD unter `vad` starten kann; `onnx` wie bei
/// [`engine_unavailable`]. Eine fehlende Engine geht vor: Herunterladen würde daran nichts ändern.
pub fn configured_problem(model: &std::path::Path, vad: &std::path::Path, onnx: bool) -> Option<ModelProblem> {
    if let Some(problem) = model_engine_problem(model, onnx) {
        return Some(problem);
    }
    let model_ok = if is_parakeet_path(model) { parakeet_folder_present(model) } else { non_empty_file(model) };
    (!(model_ok && non_empty_file(vad))).then_some(ModelProblem::Missing)
}

/// [`configured_problem`] für diese Fassung.
pub fn configured_paths_problem(model: &std::path::Path, vad: &std::path::Path) -> Option<ModelProblem> {
    configured_problem(model, vad, onnx_available())
}

/// Prüft ohne Hashing, ob Modellpfad und Silero-VAD lokal vorliegen und das Modell in dieser Fassung läuft.
pub fn configured_paths_present(model: &std::path::Path, vad: &std::path::Path) -> bool {
    configured_paths_problem(model, vad).is_none()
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

fn default_model_entry_path(name: &str) -> String {
    if dirs::data_dir().is_some_and(|dir| dirs::home_dir().is_some_and(|home| dir == home.join(".local/share"))) {
        format!("~/.local/share/dictate/models/{name}")
    } else {
        models_dir().join(name).display().to_string()
    }
}

/// Default model for the enabled engines, before any user override.
pub fn default_model() -> String {
    if default_model_id() == PARAKEET_INT8_ID {
        parakeet_int8_path().display().to_string()
    } else {
        default_model_entry_path("ggml-large-v3-turbo-q5_0.bin")
    }
}

/// Default VAD model, also used with Parakeet.
pub fn default_vad_model() -> String {
    if default_model_id() == PARAKEET_INT8_ID {
        models_dir().join(SILERO_VAD_FILE).display().to_string()
    } else {
        default_model_entry_path(SILERO_VAD_FILE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;

    #[test]
    fn catalog_is_consistent() {
        let mut ids = std::collections::HashSet::new();
        for entry in CATALOG {
            assert!(ids.insert(entry.id), "{}", entry.id);
            assert!(!entry.files.is_empty() && !entry.license.is_empty() && !entry.attribution.is_empty());
            let mut names = std::collections::HashSet::new();
            for file in entry.files.iter().chain(FP32_ENCODER.iter().filter(|_| entry.id == PARAKEET_INT8_ID)) {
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
    }

    #[test]
    fn managed_base_must_not_fall_through_to_an_unverified_graph() {
        let dir = TestDir::new("managed-parakeet");
        for name in ["nemo128.onnx", "decoder_joint-model.int8.onnx", "vocab.txt", "encoder-model.onnx"] {
            std::fs::write(dir.join(name), b"graph").unwrap();
        }
        assert!(!folder_present(&dir, true));
        std::fs::write(dir.join("encoder-model.onnx.data"), b"changed").unwrap();
        assert!(!folder_present(&dir, true));
        assert!(folder_present(&dir, false));
        std::fs::write(dir.join("encoder-model.int8.onnx"), b"base").unwrap();
        assert!(folder_present(&dir, true));
    }

    #[test]
    fn cgroup_uses_the_lowest_ancestor_limit_and_ignores_max() {
        let dir = TestDir::new("memory-limit");
        let proc = dir.join("cgroup");
        let info = dir.join("meminfo");
        let read = || Memory::read(&info).with_cgroup(&proc, &dir);
        std::fs::write(&info, "MemTotal: 67108864 kB").unwrap();
        std::fs::write(&proc, "1:name=systemd:/other\n0::/slice/unit\n").unwrap();
        let leaf = dir.join("slice/unit");
        std::fs::create_dir_all(&leaf).unwrap();
        let parent = dir.join("slice/memory.max");
        std::fs::write(&parent, "2147483648\n").unwrap();
        std::fs::write(leaf.join("memory.max"), "max\n").unwrap();
        assert!(!read().prefers_fp32());
        assert!(read().description().contains("2048 MiB"));
        std::fs::write(&parent, "max").unwrap();
        assert!(read().prefers_fp32());
        std::fs::write(leaf.join("memory.max"), "17179869183").unwrap();
        assert!(!read().prefers_fp32());
        std::fs::write(leaf.join("memory.max"), "17179869184").unwrap();
        assert!(read().prefers_fp32());
        std::fs::write(&info, "MemTotal: 4194304 kB").unwrap();
        assert!(!read().prefers_fp32());
    }

    #[test]
    fn cgroup_v1_memory_limit_handles_missing_unlimited_and_hybrid_hierarchies() {
        let dir = TestDir::new("memory-v1");
        let proc = dir.join("cgroup");
        let info = dir.join("meminfo");
        let read = || Memory::read(&info).with_cgroup(&proc, &dir);
        std::fs::write(&info, "MemTotal: 67108864 kB").unwrap();
        assert_eq!(read().limit_kib, None);
        std::fs::write(&proc, "2:cpu,memory:/slice/unit\n0::/slice/unit\n").unwrap();
        assert_eq!(read().limit_kib, None);
        let parent = dir.join("memory/slice");
        std::fs::create_dir_all(parent.join("unit")).unwrap();
        let limit = parent.join("memory.limit_in_bytes");
        std::fs::write(&limit, "2147483648\n").unwrap();
        assert!(!read().prefers_fp32());
        assert_eq!(read().limit_kib, Some(2 * 1024 * 1024));
        std::fs::write(&limit, "9223372036854771712\n").unwrap();
        assert_eq!(read().limit_kib, None);
        assert!(read().prefers_fp32());
        std::fs::write(parent.join("unit/memory.limit_in_bytes"), "17179869184").unwrap();
        assert!(read().prefers_fp32());
        std::fs::write(dir.join("memory.max"), "4294967296").unwrap();
        assert_eq!(read().limit_kib, Some(4 * 1024 * 1024));
        std::fs::write(&proc, "2:memory:/slice/unit\n").unwrap();
        assert_eq!(read().limit_kib, Some(16 * 1024 * 1024));
    }

    #[test]
    fn encoder_memory_boundary_and_unavailable_proc() {
        let dir = TestDir::at(std::env::temp_dir().join(format!("dictate-meminfo-{}", std::process::id())));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("meminfo");
        assert!(!Memory::read(&path).prefers_fp32());
        assert!(!Memory::read(&dir).prefers_fp32());
        for (total, expected) in
            [("16672358 kB", false), ("16777215 kB", false), ("16777216 kB", true), ("33554432 kB", true), ("16777216 MB", false), ("? kB", false)]
        {
            std::fs::write(&path, format!("MemFree: 99999999 kB\nMemTotal:  {total}\n")).unwrap();
            assert_eq!(Memory::read(&path).prefers_fp32(), expected);
        }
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
        assert_eq!(entry.base_bytes(), 670_619_706);
        assert_eq!(entry.disk_bytes(), if Memory::system().prefers_fp32() { 3_147_810_732 } else { 670_619_706 });
        assert_eq!(entry.vram_mib, Some(PARAKEET_CUDA_MIB));
    }

    #[test]
    fn installed_lists_only_bin_files() {
        let d = TestDir::at(std::env::temp_dir().join(format!("dictate-models-{}", std::process::id())));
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

        let dir = TestDir::at(std::env::temp_dir().join(format!("dictate-default-models-{}", std::process::id())));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(missing_default_entries_in(&dir).iter().map(|e| e.id).collect::<Vec<_>>(), vec![default.id, vad.id]);

        let install_entry = |entry: &CatalogEntry| {
            let base = if entry.files.len() > 1 {
                let sub = dir.join(entry.id);
                std::fs::create_dir_all(&sub).unwrap();
                sub
            } else {
                dir.to_path_buf()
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
    }

    #[test]
    fn configured_paths_present_checks_model_and_vad() {
        let dir = TestDir::at(std::env::temp_dir().join(format!("dictate-configured-models-{}", std::process::id())));
        std::fs::create_dir_all(&dir).unwrap();
        let whisper = dir.join("model.bin");
        let vad = dir.join("vad.bin");
        let mut model = whisper.clone();
        assert!(!configured_paths_present(&model, &vad));

        std::fs::write(&whisper, b"whisper").unwrap();
        assert!(!configured_paths_present(&model, &vad), "VAD still missing");

        std::fs::write(&vad, b"").unwrap();
        assert!(!configured_paths_present(&model, &vad), "empty VAD must not count");

        std::fs::write(&vad, b"vad").unwrap();
        assert!(configured_paths_present(&model, &vad));

        let parakeet = dir.join("parakeet");
        std::fs::create_dir_all(&parakeet).unwrap();
        model = parakeet.clone();
        assert!(!configured_paths_present(&model, &vad));
        for name in ["nemo128.onnx", "encoder-model.int8.onnx", "decoder_joint-model.int8.onnx", "vocab.txt"] {
            std::fs::write(parakeet.join(name), b"x").unwrap();
        }
        assert_eq!(configured_paths_present(&model, &vad), cfg!(feature = "onnx"));
    }

    #[test]
    fn parakeet_needs_onnx_support_and_nothing_else_does() {
        assert_eq!(engine_unavailable(Engine::Parakeet, false), Some(NO_ONNX));
        assert_eq!(engine_unavailable(Engine::Parakeet, true), None);
        for engine in [Engine::Whisper, Engine::SileroVad] {
            assert_eq!(engine_unavailable(engine, false), None);
            assert_eq!(engine_unavailable(engine, true), None);
        }
        assert_eq!(engine_unavailable_here(Engine::Parakeet).is_none(), cfg!(feature = "onnx"));
    }

    #[test]
    fn startup_problem_names_the_real_cause() {
        let dir = TestDir::at(std::env::temp_dir().join(format!("dictate-problem-{}", std::process::id())));
        let parakeet = dir.join("parakeet");
        std::fs::create_dir_all(&parakeet).unwrap();
        for name in ["nemo128.onnx", "encoder-model.int8.onnx", "decoder_joint-model.int8.onnx", "vocab.txt"] {
            std::fs::write(parakeet.join(name), b"x").unwrap();
        }
        let vad = dir.join("vad.bin");
        std::fs::write(&vad, b"vad").unwrap();
        let whisper = dir.join("model.bin");
        std::fs::write(&whisper, b"whisper").unwrap();

        // Ein vollständiges Parakeet-Modell samt VAD: ohne ONNX ist die Engine die Ursache, nicht fehlende Dateien
        assert_eq!(configured_problem(&parakeet, &vad, false), Some(ModelProblem::EngineUnavailable(NO_ONNX)));
        assert_eq!(configured_problem(&parakeet, &vad, true), None);
        // Auch ein noch leerer Ordner: Herunterladen würde ohne ONNX nichts ändern
        let empty = dir.join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        assert_eq!(configured_problem(&empty, &vad, false), Some(ModelProblem::EngineUnavailable(NO_ONNX)));
        assert_eq!(configured_problem(&empty, &vad, true), Some(ModelProblem::Missing));
        // Whisper hängt nie an ONNX
        assert_eq!(configured_problem(&whisper, &vad, false), None);
        assert_eq!(configured_problem(&whisper, &dir.join("gone.bin"), false), Some(ModelProblem::Missing));
        assert_eq!(configured_problem(&dir.join("gone.bin"), &vad, false), Some(ModelProblem::Missing));

        let engine = ModelProblem::EngineUnavailable(NO_ONNX).message();
        assert!(engine.contains("no ONNX support") && engine.contains("Whisper") && engine.contains("Arch packages"), "{engine}");
        assert!(!engine.contains("missing"), "{engine}");
        assert_eq!(ModelProblem::Missing.message(), "Speech model or Silero VAD is missing");

        // Der Weg, den der Daemon nimmt (Pfade aus der Konfiguration)
        assert_eq!(configured_paths_problem(&parakeet, &vad).is_none(), cfg!(feature = "onnx"));
        if !cfg!(feature = "onnx") {
            assert_eq!(configured_paths_problem(&parakeet, &vad), Some(ModelProblem::EngineUnavailable(NO_ONNX)));
        }
    }

    #[test]
    fn engine_gpu_and_display_name_for_paths() {
        let dir = TestDir::at(std::env::temp_dir().join(format!("dictate-engine-path-{}", std::process::id())));
        let parakeet = dir.join("parakeet-custom");
        std::fs::create_dir_all(&parakeet).unwrap();
        let whisper = dir.join("ggml-small.bin");
        std::fs::write(&whisper, b"w").unwrap();

        assert_eq!(engine_for_path(&whisper), Engine::Whisper);
        assert_eq!(engine_for_path(&parakeet), Engine::Parakeet);
        assert_eq!(engine_for_path(&parakeet_int8_path()), Engine::Parakeet);

        assert!(uses_gpu_for(&whisper, true, false));
        assert!(!uses_gpu_for(&whisper, false, false));
        assert!(!uses_gpu_for(&parakeet, true, false));
        assert!(!uses_gpu_for(&parakeet, false, false));
        assert_eq!(uses_gpu(&whisper, false), cfg!(feature = "cuda"));
        assert!(!uses_gpu(&parakeet, false));
        assert!(uses_gpu_for(&parakeet, true, true));
        assert!(!uses_gpu_for(&parakeet, false, true));

        let in_dir = models_dir().join("ggml-small.bin");
        assert_eq!(display_name(&in_dir.display().to_string()), "ggml-small.bin");
        assert_eq!(display_name("/opt/models/custom.bin"), "/opt/models/custom.bin");
        assert_eq!(display_name("   "), "");
    }
}
