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

//! Parakeet TDT 0.6B v3 über ONNX Runtime (`ort`, Feature `onnx`, E3 in `PLAN-features.md`). Einziges Modul mit `ort`.
//!
//! Model folder (ONNX export `istupakov/parakeet-tdt-0.6b-v3-onnx`, CC-BY-4.0): `nemo128.onnx` for feature extraction,
//! encoder (see [`encoder`]), decoder/joiner (int8 preferred), and `vocab.txt`.
//! Die Erkennung ist zustandslos: jeder Aufruf kodiert das ganze Audio neu
//! und startet den TDT-Decoder mit leerem Zustand. Das Modell erkennt die Sprache selbst und kennt weder Prompt noch
//! Sprachhinweis ([`CAPABILITIES`]). Das Silero-VAD ist dasselbe wie bei Whisper ([`crate::whisper::SileroVad`]).
//!
//! Der Decoder ist die gierige TDT-Schleife von `onnx-asr`: Der Joiner liefert je Encoder-Frame (80 ms) Token- und
//! Dauer-Logits; ein Token außer `<blk>` ändert den Decoder-Zustand, die Dauer springt über Frames, ein Frame darf
//! höchstens [`MAX_TOKENS_PER_FRAME`] Tokens ausgeben. [`greedy`] kennt kein ONNX (Trait [`Joint`]) und ist mit einer
//! Attrappe getestet.
//!
//! Zeitstempel: Die Vorschau ([`Engine::decode_partial`]) liefert **ein Segment je Wort** mit Zeiten relativ zum
//! Eingabeanfang und ihrem eigenen Leerzeichen am Anfang; `stream.rs` setzt sie für das gedeckelte Fenster zusammen
//! (`Capabilities::preview_window`). Der Endlauf liefert ein Segment mit dem ganzen Text.

use crate::whisper::SileroVad;
use crate::{Capabilities, DecodeOpts, Engine, EngineOptions, Segment};
use anyhow::{anyhow, ensure, Context, Result};
use dictate_models::{
    verification::{encoder_records, StartBlock, StartGuard, VerifiedFile},
    Memory, FP32_ENCODER,
};
use ort::session::Session;
use ort::value::Tensor;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

/// Fenster der Live-Vorschau: int8 auf der CPU braucht 172 ms bei 1 bis 2 s, aber 294 ms bei 2 bis 4 s
/// (`PLAN-features.md` 3.1); der Takt ist 250 ms
pub(crate) const PREVIEW_WINDOW: Duration = Duration::from_secs(2);

pub(crate) const CAPABILITIES: Capabilities = crate::PARAKEET_CAPABILITIES;

/// Dauer eines Encoder-Frames (Faktor 8 über 10-ms-Merkmalen)
const FRAME_MS: i64 = 80;
/// Höchstens so viele Tokens je Frame, danach geht es einen Frame weiter (wie `onnx-asr`)
const MAX_TOKENS_PER_FRAME: usize = 10;
/// Breite des Encoder-Ausgangs je Frame
const ENC_DIM: usize = 1024;
/// Form eines LSTM-Zustands des Decoders: Schichten × Batch × Breite
const STATE_SHAPE: [usize; 3] = [2, 1, 640];
const STATE_LEN: usize = 2 * 640;
const SAMPLE_RATE: i64 = 16_000;
/// Kürzeste Eingabe des Merkmalsnetzes (200 ms)
const MIN_SAMPLES: usize = 3_200;

const PREPROCESSOR: &str = "nemo128.onnx";
const VOCAB: &str = "vocab.txt";

/// Dateien eines Modellordners: Merkmalsnetz, Encoder, Decoder/Joiner, Vokabular; int8 hat Vorrang.
fn model_files(dir: &Path, managed: bool) -> Result<[PathBuf; 4]> {
    let need = |f: &str| -> Result<PathBuf> {
        let p = dir.join(f);
        if !p.is_file() || (managed && p.is_symlink()) {
            return Err(crate::model_file_err(format!("{f} not found in {}", dir.display())));
        }
        Ok(p)
    };
    let pick = |int8: &str, fp32: &str| -> Result<PathBuf> {
        if managed {
            return need(int8);
        }
        [int8, fp32]
            .iter()
            .map(|f| dir.join(f))
            .find(|p| p.is_file())
            .ok_or_else(|| crate::model_file_err(format!("{int8} (or {fp32}) not found in {}", dir.display())))
    };
    let files = [
        need(PREPROCESSOR)?,
        pick("encoder-model.int8.onnx", "encoder-model.onnx")?,
        pick("decoder_joint-model.int8.onnx", "decoder_joint-model.onnx")?,
        need(VOCAB)?,
    ];
    for file in &files {
        crate::validate_model_file(file)?;
    }
    Ok(files)
}

/// Keep the initial decision across idle unloads, profile changes and background downloads.
#[derive(Default)]
struct Choice {
    verified: OnceLock<Option<Vec<VerifiedFile>>>,
    fallback: OnceLock<&'static str>,
    active: Mutex<Option<std::sync::Weak<Active>>>,
}

impl Choice {
    fn pin_int8(&self, label: &'static str) -> &'static str {
        self.fallback.get_or_init(|| {
            tracing::warn!("Parakeet: using {label} until restart");
            label
        })
    }
}

fn choice(dir: &Path) -> Arc<Choice> {
    use std::collections::HashMap;
    static CHOICES: OnceLock<Mutex<HashMap<PathBuf, Arc<Choice>>>> = OnceLock::new();
    let key = dir.canonicalize().unwrap_or_else(|_| dir.to_owned());
    CHOICES.get_or_init(Mutex::default).lock().unwrap().entry(key).or_default().clone()
}

// Count actual catalog reads on this thread, independent of concurrent tests.
#[cfg(test)]
thread_local! {
    static MODEL_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(not(test))]
use dictate_models::verification::hash_catalog_file;

#[cfg(test)]
fn hash_catalog_file(path: &Path, file: &dictate_models::CatalogFile, cancel: &AtomicBool) -> Result<VerifiedFile, dictate_models::verification::HashError> {
    MODEL_READS.set(MODEL_READS.get() + 1);
    dictate_models::verification::hash_catalog_file(path, file, cancel)
}

/// Only custom folders without an installer need to hash a complete pair on load.
fn custom_records(dir: &Path) -> Option<Vec<VerifiedFile>> {
    if let Some(records) = encoder_records(dir) {
        return Some(records);
    }
    let complete = FP32_ENCODER.iter().all(|file| dir.join(file.name).symlink_metadata().is_ok_and(|m| m.is_file() && m.len() == file.size));
    let cancel = AtomicBool::new(false);
    complete.then(|| FP32_ENCODER.iter().map(|file| hash_catalog_file(&dir.join(file.name), file, &cancel).ok()).collect()).flatten()
}

/// Pin managed models before launching the cancellable verifier. Never hash on the load path.
pub fn initial_encoder(dir: &Path) -> bool {
    choice(dir).verified.get_or_init(|| encoder_records(dir)).is_some()
}

pub fn encoder_status(dir: &Path) -> String {
    let active = choice(dir).active.lock().unwrap().as_ref().and_then(std::sync::Weak::upgrade);
    let label = active.as_ref().map_or("pending", |a| a.label);
    format!("Encoder: {label}, {}.", Memory::system().description())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Device {
    Cpu,
    Cuda,
    Fallback(&'static str),
}

const NEED_MODEL: &str = "Download the fp32 encoder on this page and restart dictate to use NVIDIA.";
const NEED_RUNTIME: &str = "Install onnxruntime-cuda with its dependencies and restart dictate to enable NVIDIA.";
const GPU_FAILED: &str = "NVIDIA inference failed, so close GPU applications and reload the model to retry.";

fn select_device(requested: bool, built: bool, provider: bool, fp32: bool, free_mib: Option<u64>) -> Device {
    if !requested {
        Device::Cpu
    } else if !built {
        Device::Fallback("Install the CUDA build of dictate with ONNX support to use NVIDIA.")
    } else if !provider {
        Device::Fallback(NEED_RUNTIME)
    } else if !fp32 {
        Device::Fallback(NEED_MODEL)
    } else {
        match free_mib {
            None => Device::Fallback("Check the NVIDIA driver and restart dictate to make the GPU available."),
            Some(mib) if mib < u64::from(dictate_models::PARAKEET_CUDA_MIB) => {
                Device::Fallback("Free at least 4 GiB of graphics memory and reload the model to use NVIDIA.")
            }
            Some(_) => Device::Cuda,
        }
    }
}

fn device(requested: bool, fp32: bool) -> Device {
    #[cfg(feature = "cuda")]
    let (provider, free) = {
        use ort::ep::{ExecutionProvider, CUDA};
        let available = requested && CUDA::is_available().unwrap_or(false);
        let free = if available && fp32 { crate::whisper::cuda_free_vram_bytes().ok().map(|bytes| bytes >> 20) } else { None };
        (available, free)
    };
    #[cfg(not(feature = "cuda"))]
    let (provider, free) = (false, None);
    select_device(requested, cfg!(feature = "cuda"), provider, fp32, free)
}

struct Active {
    label: &'static str,
    device: Device,
}

/// Read the live session, including any switch during warmup or decoding.
pub fn using_cuda(dir: &Path) -> bool {
    choice(dir).active.lock().unwrap().as_ref().and_then(std::sync::Weak::upgrade).is_some_and(|a| a.device == Device::Cuda)
}

pub fn update_device(status: &mut crate::EngineStatus) {
    let dir = Path::new(&status.model);
    let active = choice(dir).active.lock().unwrap().as_ref().and_then(std::sync::Weak::upgrade);
    status.fallback = false;
    status.cuda_unavailable = false;
    match active.as_ref().map(|a| a.device) {
        Some(Device::Cuda) => {
            status.engine = "Parakeet (CUDA)".into();
            status.reason = "NVIDIA runs the fp32 encoder.".into();
        }
        Some(Device::Fallback(reason)) => {
            status.engine = "Parakeet (CPU)".into();
            status.reason = reason.into();
            status.fallback = true;
            status.cuda_unavailable = true;
        }
        Some(Device::Cpu) => {
            status.engine = "Parakeet (CPU)".into();
            status.reason = encoder_status(dir);
        }
        None => {
            status.engine = "Parakeet (idle)".into();
            status.reason = "The device is checked when the model loads.".into();
        }
    }
}

struct Encoder<T> {
    session: Option<T>,
    base: PathBuf,
    choice: Arc<Choice>,
    active: Arc<Active>,
    warming_fp32: bool,
    needs_reload: bool,
    guard: Option<StartGuard>,
}

impl<T> Encoder<T> {
    #[cfg(test)]
    fn load(base: &Path, choice: Arc<Choice>, prefer: bool, managed: bool, load: impl Fn(&Path) -> Result<T>) -> Result<Self> {
        Self::load_on(base, choice, prefer, managed, Device::Cpu, |path, _| load(path))
    }

    fn load_on(base: &Path, choice: Arc<Choice>, prefer: bool, managed: bool, mut device: Device, load: impl Fn(&Path, bool) -> Result<T>) -> Result<Self> {
        let active = Arc::new(Active { label: "pending", device });
        let mut enc = Self { session: None, base: base.to_owned(), choice, active, warming_fp32: false, needs_reload: false, guard: None };
        let mut load = |path: &Path| {
            if device == Device::Cuda && path.ends_with(FP32_ENCODER[0].name) {
                if let Ok(session) = load(path, true) {
                    return Ok(session);
                }
                device = Device::Fallback("CUDA could not start, so check onnxruntime-cuda and free graphics memory, then restart dictate.");
                if path != base && !Memory::system().prefers_fp32() {
                    anyhow::bail!("CPU needs int8");
                }
            }
            load(path, false)
        };
        if prefer && enc.choice.fallback.get().is_none() {
            if managed {
                match StartGuard::begin(base.parent().context("missing model directory")?) {
                    Ok(guard) => {
                        if guard.repaired {
                            tracing::warn!("Parakeet: repaired malformed fp32 startup marker (invalid length)");
                        }
                        enc.guard = Some(guard);
                    }
                    Err(block) => {
                        let label = enc.choice.pin_int8(match block {
                            StartBlock::Interrupted => "int8 (previous fp32 startup interrupted)",
                            StartBlock::Busy => "int8 (another process is starting fp32)",
                            StartBlock::Inaccessible => "int8 (fp32 startup marker inaccessible)",
                            StartBlock::NotRegular => "int8 (fp32 startup marker is not a regular file)",
                            StartBlock::MultipleLinks => "int8 (fp32 startup marker has multiple links)",
                            StartBlock::Malformed => "int8 (cannot repair invalid fp32 startup marker length)",
                        });
                        enc.set(load(base)?, label, device);
                        return Ok(enc);
                    }
                }
            }
            if let Ok(session) = load(&base.with_file_name(FP32_ENCODER[0].name)) {
                enc.warming_fp32 = true;
                let label = if enc.guard.as_ref().is_some_and(|guard| guard.repaired) { "fp32 (repaired invalid startup marker length)" } else { "fp32" };
                enc.set(session, label, device);
                return Ok(enc);
            }
            enc.fail();
        }
        let label = if base.ends_with(FP32_ENCODER[0].name) {
            "fp32 (custom model)"
        } else if let Some(label) = enc.choice.fallback.get() {
            *label
        } else if Memory::system().prefers_fp32() {
            "int8 (fp32 unavailable at startup)"
        } else {
            "int8"
        };
        enc.set(load(base)?, label, device);
        Ok(enc)
    }

    fn set(&mut self, session: T, label: &'static str, mut device: Device) {
        if device == Device::Cuda && !self.warming_fp32 && !self.base.ends_with(FP32_ENCODER[0].name) {
            device = Device::Fallback("The fp32 startup check failed, so verify the encoder and restart dictate.");
        }
        if let Device::Fallback(reason) = device {
            tracing::warn!("Parakeet (CPU): {reason}");
        }
        self.session = Some(session);
        self.active = Arc::new(Active { label, device });
        *self.choice.active.lock().unwrap() = Some(Arc::downgrade(&self.active));
    }

    fn fail(&mut self) {
        self.choice.pin_int8("int8 (fp32 load failed)");
        self.finish_start();
    }

    fn finish_start(&mut self) {
        self.warming_fp32 = false;
        self.guard = None;
    }

    fn run<R>(&mut self, allow_fallback: bool, mut load: impl FnMut(&Path) -> Result<T>, mut run: impl FnMut(&mut T) -> Result<R>) -> Result<R> {
        // A preview may have exhausted its retry. The final pass can still recover on CPU.
        if self.session.is_none() {
            self.set(load(&self.base)?, self.active.label, self.active.device);
        }
        let result = run(self.session.as_mut().unwrap());
        if result.is_ok() || (!self.warming_fp32 && self.active.device != Device::Cuda) {
            return result;
        }
        let (device, label) = if self.active.device == Device::Cuda {
            if !allow_fallback {
                return result;
            }
            self.finish_start();
            (Device::Fallback(GPU_FAILED), if self.base.ends_with(FP32_ENCODER[0].name) { "fp32 (custom model)" } else { "int8" })
        } else {
            self.fail();
            (self.active.device, "int8 (fp32 load failed)")
        };
        // Release ORT buffers and withdraw the old status before loading the replacement.
        self.session = None;
        self.active = Arc::new(Active { label, device });
        let replacement = match load(&self.base) {
            Ok(session) => session,
            Err(_) => {
                self.needs_reload = true;
                // Keep the features and the current phrase alive for one retry, before the
                // session resets the stream. Never store audio or repeat committed phrases.
                tracing::warn!("Parakeet CPU encoder failed to load, retrying this pass");
                load(&self.base).context("could not reload the Parakeet CPU encoder")?
            }
        };
        self.set(replacement, label, device);
        run(self.session.as_mut().unwrap())
    }
}

/// Whether an ONNX Runtime error code indicates a broken/missing model file rather than a runtime/EP/OOM failure.
fn is_ort_model_file_error(code: ort::ErrorCode) -> bool {
    matches!(code, ort::ErrorCode::InvalidProtobuf | ort::ErrorCode::InvalidGraph | ort::ErrorCode::NoModel | ort::ErrorCode::NoSuchFile)
}

/// Vokabular aus `vocab.txt` (`<Stück> <id>` je Zeile; `▁` steht für ein Leerzeichen am Wortanfang).
struct Vocab {
    /// Text je Token-ID; Sondertokens (`<unk>`, `<|…|>`, `<blk>`) sind leer
    pieces: Vec<String>,
    blank: usize,
}

impl Vocab {
    fn parse(text: &str) -> Result<Vocab> {
        let mut entries = Vec::new();
        for (n, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let (tok, id) = line.rsplit_once(' ').with_context(|| format!("vocab.txt line {}: expected \"<token> <id>\"", n + 1))?;
            let id: usize = id.parse().with_context(|| format!("vocab.txt line {}: bad id", n + 1))?;
            entries.push((tok, id));
        }
        ensure!(!entries.is_empty(), "vocab.txt is empty");
        let size = entries.len();
        ensure!(size < 1 << 20, "vocab.txt: too many entries");
        let mut seen = vec![false; size];
        let mut pieces = vec![String::new(); size];
        let mut blank = None;
        for (tok, id) in entries {
            ensure!(id < size && !seen[id], "vocab.txt: ids must cover 0..{size} exactly once");
            seen[id] = true;
            if tok == "<blk>" {
                blank = Some(id);
            } else if !(tok.starts_with('<') && tok.ends_with('>') && tok.len() > 2) {
                pieces[id] = tok.replace('\u{2581}', " ");
            }
        }
        Ok(Vocab { pieces, blank: blank.context("vocab.txt has no <blk> token")? })
    }

    fn size(&self) -> usize {
        self.pieces.len()
    }
}

/// Ein ausgegebenes Token mit dem Frame, in dem es entstand, und der Dauer, die der Joiner dafür vorsah.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Emitted {
    id: usize,
    frame: usize,
    /// Frames bis zum nächsten Token (mindestens 1)
    frames: usize,
}

/// Ein Rechenschritt des Joiners für das TDT-Verfahren. Die echte Fassung ruft ONNX, der Test eine Attrappe.
trait Joint {
    /// Zustand des Decoders (LSTM)
    type State: Clone;
    fn init(&self) -> Self::State;
    /// Joiner für Frame `frame` mit dem zuletzt ausgegebenen Token (`<blk>` am Anfang): Token, Dauer-Index, neuer
    /// Zustand (nur für `Token != <blk>` zu übernehmen)
    fn step(&mut self, frame: usize, last: usize, state: &Self::State) -> Result<(usize, usize, Self::State)>;
}

/// Gierige TDT-Dekodierung über `n_frames` Encoder-Frames.
fn greedy<J: Joint>(joint: &mut J, n_frames: usize, blank: usize) -> Result<Vec<Emitted>> {
    let mut state = joint.init();
    let mut out: Vec<Emitted> = Vec::new();
    let (mut frame, mut emitted) = (0usize, 0usize);
    while frame < n_frames {
        let last = out.last().map_or(blank, |e| e.id);
        let (token, step, next) = joint.step(frame, last, &state)?;
        if token != blank {
            state = next;
            out.push(Emitted { id: token, frame, frames: step.max(1) });
            emitted += 1;
        }
        if step > 0 {
            frame += step;
            emitted = 0;
        } else if token == blank || emitted == MAX_TOKENS_PER_FRAME {
            frame += 1;
            emitted = 0;
        }
    }
    Ok(out)
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Leerzeichen der Stücke wie `onnx-asr` (`re.sub(r"\A\s|\s\B|(\s)\b", …)`): am Anfang und vor Zeichen, die kein
/// Wortzeichen sind (Satzzeichen, Ende), fallen sie weg, vor einem Wortzeichen bleibt eines. `first` = Anfang des ganzen
/// Texts (dort fällt auch ein Leerzeichen vor einem Wort weg).
fn tidy(chunk: &str, first: bool) -> String {
    let ch: Vec<char> = chunk.chars().collect();
    let mut out = String::with_capacity(chunk.len());
    for (i, &c) in ch.iter().enumerate() {
        if c.is_whitespace() {
            if i == 0 && first {
                continue;
            }
            if ch.get(i + 1).copied().is_some_and(is_word_char) {
                out.push(' ');
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Ein erkanntes Wort mit Zeiten (ms, relativ zum Anfang der Eingabe).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Word {
    /// mit führendem Leerzeichen, wo der Text eins braucht: alle Wörter hintereinander ergeben den Text
    text: String,
    t0_ms: i64,
    t1_ms: i64,
}

/// Tokens zu Wörtern: ein Wort beginnt an einem Stück mit führendem Leerzeichen.
fn words(vocab: &Vocab, toks: &[Emitted]) -> Vec<Word> {
    let mut out: Vec<Word> = Vec::new();
    let mut raw = String::new();
    let (mut t0, mut t1) = (0i64, 0i64);
    let flush = |out: &mut Vec<Word>, raw: &mut String, t0: i64, t1: i64| {
        if !raw.is_empty() {
            let text = tidy(raw, out.is_empty());
            if !text.trim().is_empty() {
                out.push(Word { text, t0_ms: t0, t1_ms: t1 });
            }
            raw.clear();
        }
    };
    for t in toks {
        let piece = &vocab.pieces[t.id];
        if piece.is_empty() {
            continue;
        }
        if piece.starts_with(' ') {
            flush(&mut out, &mut raw, t0, t1);
            t0 = t.frame as i64 * FRAME_MS;
        } else if raw.is_empty() {
            t0 = t.frame as i64 * FRAME_MS;
        }
        raw.push_str(piece);
        t1 = (t.frame + t.frames) as i64 * FRAME_MS;
    }
    flush(&mut out, &mut raw, t0, t1);
    out
}

/// Der Joiner mit dem Encoder-Ausgang einer Aufnahme.
struct OnnxJoint<'a> {
    session: &'a mut Session,
    /// Encoder-Ausgang `[1, ENC_DIM, T]` (Kanal-major)
    enc: Vec<f32>,
    frames: usize,
    vocab: usize,
    frame: Vec<f32>,
}

type State = (Vec<f32>, Vec<f32>);

fn argmax(v: &[f32]) -> usize {
    v.iter().enumerate().fold((0, f32::MIN), |a, (i, &x)| if x > a.1 { (i, x) } else { a }).0
}

impl Joint for OnnxJoint<'_> {
    type State = State;

    fn init(&self) -> State {
        (vec![0.0; STATE_LEN], vec![0.0; STATE_LEN])
    }

    fn step(&mut self, frame: usize, last: usize, state: &State) -> Result<(usize, usize, State)> {
        for (c, v) in self.frame.iter_mut().enumerate() {
            *v = self.enc[c * self.frames + frame];
        }
        let mut run = || -> ort::Result<(usize, usize, State)> {
            let out = self.session.run(ort::inputs![
                "encoder_outputs" => Tensor::from_array(([1usize, ENC_DIM, 1], self.frame.clone()))?,
                "targets" => Tensor::from_array(([1usize, 1], vec![last as i32]))?,
                "target_length" => Tensor::from_array(([1usize], vec![1i32]))?,
                "input_states_1" => Tensor::from_array((STATE_SHAPE, state.0.clone()))?,
                "input_states_2" => Tensor::from_array((STATE_SHAPE, state.1.clone()))?,
            ])?;
            let (_, logits) = out["outputs"].try_extract_tensor::<f32>()?;
            let token = argmax(&logits[..self.vocab]);
            let step = argmax(&logits[self.vocab..]);
            let s1 = out["output_states_1"].try_extract_tensor::<f32>()?.1.to_vec();
            let s2 = out["output_states_2"].try_extract_tensor::<f32>()?.1.to_vec();
            Ok((token, step, (s1, s2)))
        };
        run().map_err(|e| anyhow!("decoder/joiner: {e}"))
    }
}

/// Die Umgebung von ONNX Runtime gibt es höchstens einmal je Prozess, auch nach dem Entladen: `ort` lehnt jede zweite ab
/// („only one environment is allowed per process“), und der Daemon lädt die Engine nach `idle_unload_s` neu. Darum
/// wird sie einmal angelegt und nie freigegeben.
fn environment() -> Result<ort::environment::Environment> {
    static ENV: std::sync::OnceLock<std::result::Result<ort::environment::Environment, String>> = std::sync::OnceLock::new();
    ENV.get_or_init(|| ort::init().with_name("dictate").build().map_err(|e| format!("initializing ONNX Runtime: {e}"))).clone().map_err(|e| anyhow!(e))
}

fn make_session(env: &ort::environment::Environment, threads: usize, f: &Path, cuda: bool) -> Result<Session> {
    let build = || -> ort::Result<Session> {
        let builder = Session::builder(env)?.with_intra_threads(threads)?.with_inter_threads(1)?;
        #[cfg(feature = "cuda")]
        let builder = if cuda {
            // Speech changes shape on almost every pass. Avoid benchmarking kernels for each new length.
            let provider = ort::ep::CUDA::default().with_conv_algorithm_search(ort::ep::cuda::ConvAlgorithmSearch::Heuristic);
            builder.with_execution_providers([provider.build().error_on_failure()])?
        } else {
            builder
        };
        #[cfg(not(feature = "cuda"))]
        debug_assert!(!cuda);
        let mut builder = builder;
        builder.commit_from_file(f)
    };
    build().map_err(|e| {
        let msg = format!("loading {}: {e}", f.display());
        if is_ort_model_file_error(e.code()) {
            crate::model_file_err(msg)
        } else {
            anyhow!("{msg}")
        }
    })
}

pub struct ParakeetEngine {
    allow_fallback: bool,
    // Reihenfolge = Drop-Reihenfolge: erst die Sitzungen, dann die Umgebung
    pre: Session,
    enc: Encoder<Session>,
    threads: usize,
    dec: Session,
    _env: ort::environment::Environment,
    vocab: Vocab,
    vad: SileroVad,
}

impl ParakeetEngine {
    /// Lädt den Modellordner `opts.model_path` und das Silero-VAD. Eigenes Einlesen aller Dateien vor dem ersten Aufruf
    /// (ORT plant je Eingabelänge neu, [`Engine::warmup`] nimmt den ersten langsamen Lauf vorweg).
    pub fn load(opts: &EngineOptions, allow_fallback: bool) -> Result<ParakeetEngine> {
        let dir = opts.model_path.clone();
        if !dir.is_dir() {
            return Err(crate::model_file_err(format!("Parakeet model folder not found: {}", dir.display())));
        }
        let managed = dictate_models::is_managed_parakeet(&dir);
        let [pre_f, enc_f, dec_f, vocab_f] = model_files(&dir, managed)?;
        let vocab_text = std::fs::read_to_string(&vocab_f).map_err(|e| crate::model_file_err(format!("reading {}: {e}", vocab_f.display())))?;
        let vocab = Vocab::parse(&vocab_text).map_err(|e| crate::model_file_err(format!("{e:#}")))?;
        let vad = SileroVad::load(opts)?;
        let env = environment()?;
        let threads = opts.threads.max(1);
        let session = |f: &Path| make_session(&env, threads, f, false);
        let pre = session(&pre_f)?;
        let dec = session(&dec_f)?;
        let choice = choice(&dir);
        let prefer = enc_f.ends_with("encoder-model.int8.onnx")
            && (Memory::system().prefers_fp32() || opts.parakeet_cuda)
            && if managed { initial_encoder(&dir) } else { choice.verified.get_or_init(|| custom_records(&dir)).is_some() };
        let device = device(opts.parakeet_cuda, prefer || enc_f.ends_with(FP32_ENCODER[0].name));
        let prefer = prefer && (Memory::system().prefers_fp32() || device == Device::Cuda);
        let enc = Encoder::load_on(&enc_f, choice.clone(), prefer, managed, device, |path, cuda| {
            if path != enc_f {
                let records = choice.verified.get().and_then(Option::as_ref).unwrap();
                ensure!(
                    records.iter().zip(FP32_ENCODER).all(|(record, file)| dir.join(file.name).symlink_metadata().is_ok_and(|m| record.matches(&m))),
                    "fp32 files changed"
                );
            }
            make_session(&env, threads, path, cuda)
        })?;
        Ok(ParakeetEngine { allow_fallback, pre, enc, threads, dec, _env: env, vocab, vad })
    }

    /// Erkennt `pcm` (16 kHz mono) und gibt die Wörter mit Zeiten zurück.
    fn recognize(&mut self, pcm: &[f32]) -> Result<Vec<Word>> {
        if pcm.is_empty() {
            return Ok(Vec::new());
        }
        // Das Merkmalsnetz spiegelt den Rand (Pad reflect) und scheitert an wenigen Samples: kurze Eingaben mit Stille
        // auffüllen (der Streamer liefert ohnehin mindestens 1 s)
        let padded;
        let pcm = if pcm.len() < MIN_SAMPLES {
            padded = pcm.iter().copied().chain(std::iter::repeat(0.0)).take(MIN_SAMPLES).collect::<Vec<f32>>();
            &padded[..]
        } else {
            pcm
        };
        let n = pcm.len();
        let out = self
            .pre
            .run(ort::inputs![
                "waveforms" => Tensor::from_array(([1usize, n], pcm.to_vec()))?,
                "waveforms_lens" => Tensor::from_array(([1usize], vec![n as i64]))?,
            ])
            .map_err(|e| anyhow!("Parakeet preprocessor: {e}"))?;
        let (shape, feats) = out["features"].try_extract_tensor::<f32>()?;
        let t = shape[2] as usize;
        let (_, flen) = out["features_lens"].try_extract_tensor::<i64>()?;
        let (frames, enc, enc_len) = self
            .enc
            .run(
                self.allow_fallback,
                |path| make_session(&self._env, self.threads, path, false),
                |session| {
                    let eo = session.run(ort::inputs![
                        "audio_signal" => Tensor::from_array(([1usize, 128, t], feats.to_vec()))?,
                        "length" => Tensor::from_array(([1usize], flen.to_vec()))?,
                    ])?;
                    let (es, e) = eo["outputs"].try_extract_tensor::<f32>()?;
                    let (_, elen) = eo["encoded_lengths"].try_extract_tensor::<i64>()?;
                    let frames = es[2] as usize;
                    ensure!(e.len() == ENC_DIM * frames, "unexpected encoder output ({} values for {frames} frames)", e.len());
                    Ok((frames, e.to_vec(), elen[0].max(0) as usize))
                },
            )
            .map_err(|e| anyhow!("Parakeet encoder: {e}"))?;
        let mut joint = OnnxJoint { session: &mut self.dec, enc, frames, vocab: self.vocab.size(), frame: vec![0.0; ENC_DIM] };
        let toks = greedy(&mut joint, enc_len.min(frames), self.vocab.blank)?;
        Ok(words(&self.vocab, &toks))
    }
}

impl Engine for ParakeetEngine {
    fn needs_reload(&self) -> bool {
        self.enc.needs_reload
    }

    fn capabilities(&self) -> Capabilities {
        CAPABILITIES
    }

    fn decode_partial(&mut self, pcm: &[f32], _: &DecodeOpts) -> Result<Vec<Segment>> {
        Ok(self.recognize(pcm)?.into_iter().map(|w| Segment { text: w.text, t0_ms: w.t0_ms, t1_ms: w.t1_ms, no_speech_prob: 0.0 }).collect())
    }

    fn decode_final(&mut self, pcm: &[f32], _: &DecodeOpts) -> Result<Vec<Segment>> {
        let text: String = self.recognize(pcm)?.into_iter().map(|w| w.text).collect();
        if text.trim().is_empty() {
            return Ok(Vec::new());
        }
        Ok(vec![Segment { text, t0_ms: 0, t1_ms: pcm.len() as i64 * 1000 / SAMPLE_RATE, no_speech_prob: 0.0 }])
    }

    fn speech_ranges(&mut self, pcm: &[f32]) -> Result<Vec<Range<usize>>> {
        self.vad.ranges(pcm)
    }

    /// Stille in der Länge von Mindesteingabe und Vorschau-Fenster: ORT plant je neuer Eingabelänge neu
    fn warmup(&mut self) -> Result<()> {
        for secs in [1, PREVIEW_WINDOW.as_secs() as usize] {
            self.recognize(&vec![0.0f32; secs * SAMPLE_RATE as usize])?;
        }
        self.enc.finish_start();
        tracing::info!("Parakeet: {}", encoder_status(self.enc.base.parent().unwrap()));
        self.vad.ranges(&vec![0.0f32; SAMPLE_RATE as usize])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;

    #[test]
    fn device_selection_never_opts_in_automatically() {
        use Device::*;
        assert_eq!(select_device(false, true, true, true, Some(8192)), Cpu);
        assert!(matches!(select_device(true, false, false, true, None), Fallback(_)));
        assert_eq!(select_device(true, true, false, true, None), Fallback(NEED_RUNTIME));
        assert_eq!(select_device(true, true, true, false, None), Fallback(NEED_MODEL));
        for free in [None, Some(0), Some(4095)] {
            assert!(matches!(select_device(true, true, true, true, free), Fallback(_)));
        }
        assert_eq!(select_device(true, true, true, true, Some(4096)), Cuda);
    }

    #[test]
    fn failed_cuda_registration_reuses_the_cpu_model() {
        let dir = TestDir::new("cuda-provider");
        let base = dir.join("encoder-model.onnx");
        let calls = std::cell::RefCell::new(Vec::new());
        let enc = Encoder::load_on(&base, choice(&dir), false, false, Device::Cuda, |path, cuda| {
            assert_eq!(path, base);
            calls.borrow_mut().push(cuda);
            ensure!(!cuda, "missing provider library");
            Ok(())
        })
        .unwrap();
        assert_eq!(*calls.borrow(), [true, false]);
        assert!(matches!(enc.active.device, Device::Fallback(_)));
        assert!(!using_cuda(&dir));
    }

    #[test]
    fn cuda_decode_failure_after_warmup_retries_the_same_input_and_updates_status() {
        let dir = TestDir::new("cuda-decode");
        let base = dir.join("encoder-model.int8.onnx");
        let mut enc = Encoder::load_on(&base, choice(&dir), true, false, Device::Cuda, |_, cuda| Ok(cuda)).unwrap();
        enc.finish_start();
        let mut status =
            crate::EngineStatus { model: dir.display().to_string(), engine: String::new(), reason: String::new(), fallback: false, cuda_unavailable: false };
        update_device(&mut status);
        assert_eq!(status.engine, "Parakeet (CUDA)");
        let mut calls = Vec::new();
        enc.run(
            true,
            |path| {
                assert_eq!(path, base);
                Ok(false)
            },
            |gpu| {
                calls.push(*gpu);
                ensure!(!*gpu, "GPU failed");
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(calls, [true, false]);
        update_device(&mut status);
        assert!(status.fallback && status.cuda_unavailable);
        assert_eq!(status.engine, "Parakeet (CPU)");
        assert_eq!(status.reason, GPU_FAILED);
    }

    #[test]
    fn review_cuda_retry_keeps_input_when_first_cpu_load_fails() {
        let dir = TestDir::new("cuda-retry");
        let base = dir.join("encoder-model.int8.onnx");
        let mut enc = Encoder::load_on(&base, choice(&dir), true, false, Device::Cuda, |_, cuda| Ok(cuda)).unwrap();
        enc.finish_start();
        let mut loads = 0;
        let mut calls = Vec::new();
        let result = enc.run(
            true,
            |_| {
                loads += 1;
                ensure!(loads > 1, "temporary CPU failure");
                Ok(false)
            },
            |gpu| {
                calls.push(*gpu);
                ensure!(!*gpu, "GPU failed");
                Ok(42)
            },
        );
        assert!(!using_cuda(&dir), "failed GPU session must be retired");
        assert_eq!(result.unwrap(), 42);
        assert!(enc.needs_reload);
        assert_eq!(calls, [true, false]);
    }

    #[test]
    fn review_no_fallback_rejects_late_cuda_failure() {
        let dir = TestDir::new("cuda-strict");
        let base = dir.join("encoder-model.int8.onnx");
        let mut enc = Encoder::load_on(&base, choice(&dir), true, false, Device::Cuda, |_, cuda| Ok(cuda)).unwrap();
        enc.finish_start();
        let result = enc.run(
            false,
            |_| Ok(false),
            |gpu| {
                ensure!(!*gpu, "GPU failed");
                Ok(())
            },
        );
        assert!(result.is_err());
        assert_eq!(enc.session, Some(true));
    }

    fn vocab() -> Vocab {
        let text = "<unk> 0\n<|nospeech|> 1\n\u{2581}Der 2\n\u{2581}D 3\naemon 4\n\u{2581}schickt 5\n, 6\n\u{2581}. 7\n\u{2581}a 8\n\u{2581} 9\n\u{2581}1 10\n<blk> 11\n";
        Vocab::parse(text).unwrap()
    }

    fn tok(id: usize, frame: usize, frames: usize) -> Emitted {
        Emitted { id, frame, frames }
    }

    #[test]
    fn vocab_skips_special_tokens() {
        let v = vocab();
        assert_eq!(v.blank, 11);
        assert_eq!(v.size(), 12);
        assert_eq!(v.pieces[0], "");
        assert_eq!(v.pieces[1], "");
        assert_eq!(v.pieces[2], " Der");
        assert_eq!(v.pieces[11], "");
    }

    #[test]
    fn vocab_rejects_broken_files() {
        assert!(Vocab::parse("").is_err());
        assert!(Vocab::parse("a 0\nb 2\n<blk> 3\n").is_err(), "gap");
        assert!(Vocab::parse("a 0\nb 1\n").is_err(), "no blank");
        assert!(Vocab::parse("a x\n").is_err());
    }

    #[test]
    fn tidy_follows_the_python_rule() {
        // Anfang, vor Satzzeichen und am Ende fallen Leerzeichen weg, vor einem Wort bleibt eins
        assert_eq!(tidy(" Der Demon .", true), "Der Demon.");
        assert_eq!(tidy(" Hallo", true), "Hallo");
        assert_eq!(tidy(" Hallo", false), " Hallo");
        assert_eq!(tidy(" .", false), ".");
        assert_eq!(tidy(" ", false), "");
        assert_eq!(tidy("  1", false), " 1");
        assert_eq!(tidy(" _x", false), " _x");
    }

    #[test]
    fn words_join_to_the_whole_text() {
        let v = vocab();
        let toks = [tok(2, 0, 1), tok(3, 2, 1), tok(4, 3, 2), tok(5, 6, 1), tok(6, 6, 1), tok(7, 8, 1), tok(8, 9, 1), tok(9, 9, 1), tok(10, 10, 2)];
        let w = words(&v, &toks);
        let text: String = w.iter().map(|w| w.text.as_str()).collect();
        // Ganzer Text über die Regel von onnx-asr
        let raw: String = toks.iter().map(|t| v.pieces[t.id].as_str()).collect();
        assert_eq!(text, tidy(&raw, true));
        assert_eq!(text, "Der Daemon schickt,. a 1");
        assert_eq!(w[0], Word { text: "Der".into(), t0_ms: 0, t1_ms: 80 });
        // Wort aus zwei Stücken: von Frame 2 bis zum Ende des zweiten Stücks (Frame 5)
        assert_eq!((w[1].text.as_str(), w[1].t0_ms, w[1].t1_ms), (" Daemon", 160, 400));
        // Satzzeichen ohne eigenes Leerzeichen hängt am Wort davor
        assert_eq!(w[2].text, " schickt,");
        assert!(w.windows(2).all(|p| p[0].t0_ms <= p[1].t0_ms));
    }

    /// Joiner-Attrappe: Skript je Aufruf (Token, Dauer-Index); der Zustand zählt die ausgegebenen Tokens
    struct Script {
        steps: Vec<(usize, usize)>,
        calls: Vec<(usize, usize, u32)>,
    }

    impl Joint for Script {
        type State = u32;
        fn init(&self) -> u32 {
            0
        }
        fn step(&mut self, frame: usize, last: usize, state: &u32) -> Result<(usize, usize, u32)> {
            self.calls.push((frame, last, *state));
            let (token, step) = self.steps.get(self.calls.len() - 1).copied().unwrap_or((BLANK, 1));
            Ok((token, step, state + 1))
        }
    }

    const BLANK: usize = 99;

    #[test]
    fn greedy_skips_by_duration_and_keeps_state_only_for_tokens() {
        // Frame 0: Token 5 mit Dauer 2 -> Frame 2; dort <blk> mit Dauer 0 -> ein Frame weiter; Frame 3: Token 6 Dauer 1
        let mut j = Script { steps: vec![(5, 2), (BLANK, 0), (6, 1)], calls: vec![] };
        let out = greedy(&mut j, 5, BLANK).unwrap();
        assert_eq!(out, [tok(5, 0, 2), tok(6, 3, 1)]);
        // Aufrufe: Frame, letztes Token, Zustand (nur nach Tokens erhöht, nicht nach <blk>)
        assert_eq!(j.calls[0], (0, BLANK, 0));
        assert_eq!(j.calls[1], (2, 5, 1));
        assert_eq!(j.calls[2], (3, 5, 1));
        assert_eq!(j.calls[3], (4, 6, 2));
    }

    #[test]
    fn greedy_limits_tokens_per_frame() {
        // Token mit Dauer 0 bleibt auf dem Frame, bis MAX_TOKENS_PER_FRAME erreicht sind
        let mut j = Script { steps: vec![(5, 0); 30], calls: vec![] };
        let out = greedy(&mut j, 1, BLANK).unwrap();
        assert_eq!(out.len(), MAX_TOKENS_PER_FRAME);
        assert!(out.iter().all(|e| e.frame == 0 && e.frames == 1));
    }

    #[test]
    fn greedy_without_frames_decodes_nothing() {
        let mut j = Script { steps: vec![], calls: vec![] };
        assert!(greedy(&mut j, 0, BLANK).unwrap().is_empty());
        assert!(j.calls.is_empty());
    }

    #[test]
    fn managed_selection_never_reads_model_data_on_receipt_miss() {
        let dir = TestDir::new("managed-receipt-miss");
        for file in FP32_ENCODER {
            std::fs::File::create(dir.join(file.name)).unwrap().set_len(file.size).unwrap();
        }
        MODEL_READS.set(0);
        assert!(!initial_encoder(&dir));
        assert_eq!(MODEL_READS.get(), 0);
        // Positive control: the same complete but corrupt pair in a custom
        // directory reaches the reader and fails the first checksum.
        assert!(custom_records(&dir).is_none());
        assert_eq!(MODEL_READS.get(), 1);
    }

    #[test]
    fn partial_upgrade_stays_on_int8_until_restart() {
        let dir = TestDir::new("encoder-upgrade");
        let model = dir.join(FP32_ENCODER[0].name);
        std::fs::File::create(&model).unwrap().set_len(FP32_ENCODER[0].size).unwrap();
        assert!(!initial_encoder(&dir));
        let records = FP32_ENCODER
            .iter()
            .map(|file| {
                let path = dir.join(file.name);
                let f = std::fs::File::create(&path).unwrap();
                f.set_len(file.size).unwrap();
                VerifiedFile::new(&path, file.sha256, &f.metadata().unwrap())
            })
            .collect();
        use dictate_models::verification::{write_receipt, ENCODER_ID};
        write_receipt(&dir, ENCODER_ID, records).unwrap();
        assert!(!initial_encoder(&dir));
        assert!(encoder_records(&dir).is_some());
        assert!(!encoder_status(&dir).contains('/'));
    }

    #[test]
    fn failed_fp32_load_falls_back_once_and_stays_on_int8() {
        let base = Path::new("encoder-model.int8.onnx");
        let choice = Arc::new(Choice::default());
        let attempts = std::cell::Cell::new(0);
        for _ in 0..2 {
            let loaded = Encoder::load(base, choice.clone(), true, false, |path| {
                attempts.set(attempts.get() + 1);
                ensure!(path == base, "out of memory");
                Ok(path.to_owned())
            })
            .unwrap();
            assert_eq!(loaded.session.unwrap(), base);
        }
        assert_eq!(attempts.get(), 3);
        let loaded = Encoder::load(base, Arc::default(), true, false, |p| Ok(p.to_owned())).unwrap();
        assert_eq!(loaded.session.unwrap(), Path::new("encoder-model.onnx"));
    }

    #[test]
    fn first_run_failure_drops_fp32_before_retry_and_suppresses_reload() {
        let dir = TestDir::new("first-run");
        let base = dir.join("encoder-model.int8.onnx");
        let live = Arc::new(());
        let attempts = std::cell::Cell::new(0);
        let load = |path: &Path| {
            if path == base {
                assert_eq!(Arc::strong_count(&live), 1);
                Ok(None)
            } else {
                attempts.set(attempts.get() + 1);
                Ok(Some(live.clone()))
            }
        };
        for _ in 0..2 {
            let mut enc = Encoder::load(&base, choice(&dir), true, false, load).unwrap();
            enc.run(true, load, |session| {
                ensure!(session.is_none(), "allocation failed");
                Ok(())
            })
            .unwrap();
            assert!(encoder_status(&dir).contains("int8 (fp32 load failed)"));
        }
        assert_eq!(attempts.get(), 1);
    }

    #[test]
    fn interrupted_managed_start_pins_int8_even_after_marker_expires() {
        let dir = TestDir::new("managed-start");
        let base = dir.join("encoder-model.int8.onnx");
        let marker = dir.join(".dictate-fp32-starting");
        std::fs::write(&marker, [1]).unwrap();
        let process = choice(&dir);
        let load = |path: &Path| Ok(path.to_owned());
        let start = |state| Encoder::load(&base, state, true, true, load).unwrap();
        let first = start(process.clone());
        assert_eq!(first.session.as_ref().unwrap(), &base);
        let reason = encoder_status(&dir);
        drop(first);
        std::fs::remove_file(marker).unwrap();
        let reloaded = start(process);
        assert_eq!(reloaded.session.as_ref().unwrap(), &base);
        assert_eq!(encoder_status(&dir), reason);
        assert!(reason.contains("interrupted"));
        let mut next = start(Arc::default());
        assert_eq!(next.session.as_ref().unwrap(), &dir.join("encoder-model.onnx"));
        next.finish_start();
        let error = next.run::<()>(true, load, |_| anyhow::bail!("runtime failure")).unwrap_err();
        assert_eq!(error.to_string(), "runtime failure");
        assert!(next.choice.fallback.get().is_none());
    }

    #[test]
    fn malformed_private_marker_is_repaired_and_live_lock_is_distinct() {
        let dir = TestDir::new("marker-repair");
        let base = dir.join("encoder-model.int8.onnx");
        let marker = dir.join(".dictate-fp32-starting");
        std::fs::write(&marker, b"invalid length").unwrap();
        let start = |state| Encoder::load(&base, state, true, true, |path| Ok(path.to_owned())).unwrap();
        let mut first = start(Arc::default());
        assert_eq!(first.session.as_ref().unwrap(), &dir.join("encoder-model.onnx"));
        assert_eq!(marker.metadata().unwrap().len(), 1);
        assert!(first.active.label.contains("repaired"));
        let contender = start(choice(&dir));
        assert_eq!(contender.session.as_ref().unwrap(), &base);
        assert!(encoder_status(&dir).contains("another process"));
        first.finish_start();
        assert_eq!(marker.metadata().unwrap().len(), 0);
        let _reload = start(choice(&dir));
        assert!(encoder_status(&dir).contains("another process"));
    }

    #[test]
    fn managed_loader_requires_int8_before_any_memory_or_receipt_decision() {
        let dir = TestDir::new("managed-loader");
        for name in [PREPROCESSOR, VOCAB, "encoder-model.onnx", "decoder_joint-model.int8.onnx"] {
            std::fs::write(dir.join(name), b"graph").unwrap();
        }
        assert!(model_files(&dir, true).is_err());
        std::fs::write(dir.join("encoder-model.onnx.data"), b"changed").unwrap();
        assert!(model_files(&dir, true).is_err());
        assert!(model_files(&dir, false).unwrap()[1].ends_with("encoder-model.onnx"));
        std::os::unix::fs::symlink("encoder-model.onnx", dir.join("encoder-model.int8.onnx")).unwrap();
        assert!(model_files(&dir, true).is_err());
    }

    #[test]
    fn receipt_and_files_do_not_predict_a_loaded_encoder() {
        let dir = TestDir::new("encoder-pending");
        std::fs::write(dir.join("encoder-model.onnx"), b"graph").unwrap();
        assert!(encoder_status(&dir).contains("pending"));
        let loaded = Encoder::load(&dir.join("encoder-model.int8.onnx"), choice(&dir), true, false, |_| Ok(())).unwrap();
        std::fs::remove_file(dir.join("encoder-model.onnx")).unwrap();
        assert!(encoder_status(&dir).contains("Encoder: fp32,"));
        drop(loaded);
        assert!(encoder_status(&dir).contains("pending"));
    }

    #[test]
    fn model_files_prefer_int8_and_name_what_is_missing() {
        let d = TestDir::at(std::env::temp_dir().join(format!("dictate-pk-{}", std::process::id())));
        std::fs::create_dir_all(&d).unwrap();
        assert!(model_files(&d, false).unwrap_err().to_string().contains(PREPROCESSOR));
        std::fs::write(d.join(VOCAB), "x").unwrap();
        std::fs::write(d.join(PREPROCESSOR), "x").unwrap();
        // Dateiauswahl: ohne Encoder eine klare Meldung, int8 vor fp32
        let e = model_files(&d, false).unwrap_err().to_string();
        assert!(e.contains("encoder-model.int8.onnx"), "{e}");
        for f in ["encoder-model.onnx", "decoder_joint-model.onnx", "encoder-model.int8.onnx"] {
            std::fs::write(d.join(f), "x").unwrap();
        }
        let files = model_files(&d, false).unwrap();
        assert!(files[1].ends_with("encoder-model.int8.onnx"));
        assert!(files[2].ends_with("decoder_joint-model.onnx"));
        std::fs::write(&files[1], []).unwrap();
        let error = model_files(&d, false).unwrap_err().to_string();
        assert!(error.contains("empty model file") && error.contains("encoder-model.int8.onnx"), "{error}");
    }

    #[test]
    fn capabilities_match_the_plan() {
        assert_eq!(CAPABILITIES, Capabilities { vocabulary_prompt: false, language_hint: false, preview_window: Some(Duration::from_secs(2)), warmup: true });
        assert_eq!(CAPABILITIES.preview_window, Some(Duration::from_secs(2)));
    }

    #[test]
    fn ort_error_classification_only_marks_model_file_errors() {
        for code in [ort::ErrorCode::InvalidProtobuf, ort::ErrorCode::InvalidGraph, ort::ErrorCode::NoModel, ort::ErrorCode::NoSuchFile] {
            assert!(is_ort_model_file_error(code), "{code:?}");
        }
        for code in [
            ort::ErrorCode::ExecutionProviderFailure,
            ort::ErrorCode::RuntimeException,
            ort::ErrorCode::EngineError,
            ort::ErrorCode::GenericFailure,
            ort::ErrorCode::DeviceReset,
        ] {
            assert!(!is_ort_model_file_error(code), "{code:?}");
        }
    }

    #[test]
    fn regression_duplicate_id_hiding_a_gap() {
        assert!(Vocab::parse("a 0\nb 0\n<blk> 2\n").is_err());
    }
}
