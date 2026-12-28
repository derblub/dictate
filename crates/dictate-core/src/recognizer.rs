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

//! The recogniser seen by the core: one speech engine with its voice activity detection (Silero VAD). The engines
//! (Whisper, Parakeet) implement [`Recognizer`] in the root crate today and in `dictate-engines` from block 5 of
//! `PLAN-phase-1-core-split.md`; the core never names a concrete engine.
//!
//! Section 2.3 of the plan sketches separate `Recognizer` and `Vad` traits. Today one engine object owns both the model
//! and the Silero context, and the streamer asks the same object for speech ranges and decodes, so the trait keeps
//! `speech_ranges` until the engines move (block 5) and can hand out a separate VAD.

use crate::segment::Segment;
use anyhow::Result;
use std::ops::Range;
use std::time::Duration;

/// Parameter eines Durchlaufs. `audio_ctx` und `beam_size` sind Begriffe von Whisper; Engines, die sie nicht
/// kennen, ignorieren sie.
#[derive(Debug, Clone)]
pub struct DecodeOpts<'a> {
    /// Encoder-Kontext in Frames (1500 = volle 30 s); kleiner = schneller, nur für Zwischenstände.
    pub audio_ctx: Option<i32>,
    /// 1 = Greedy, >1 = Beam Search
    pub beam_size: usize,
    /// Vokabular-Prompt; wirkt nur bei `Capabilities::vocabulary_prompt` (siehe [`Capabilities::prompt`])
    pub prompt: &'a str,
}

/// Was eine Engine kann und braucht.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capabilities {
    /// Die Engine wertet einen Prompt (Vokabular-Begriffe, Ende des festgeschriebenen Texts) aus.
    pub vocabulary_prompt: bool,
    /// Die Engine nimmt eine feste Sprache (Konfiguration, Profil) entgegen; sonst erkennt sie die Sprache selbst.
    pub language_hint: bool,
    /// Größte Audiolänge, die eine Vorschau je Durchlauf neu berechnen darf (`None` = keine Grenze). Mit `Some`
    /// rechnet `stream.rs` nur das letzte Fenster neu und hält den Text davor fest (`PLAN-features.md` 3.1); die
    /// Engine liefert dann in `decode_partial` ein Segment je Wort mit Zeiten, deren Texte das Leerzeichen am
    /// Wortanfang selbst tragen (der Aufrufer setzt sie unverändert zusammen).
    pub preview_window: Option<Duration>,
    /// Der erste Durchlauf ist deutlich langsamer als die folgenden, `dictate::engine::warm_up` lohnt nach dem Laden.
    pub warmup: bool,
}

impl Capabilities {
    /// Der Prompt für diese Engine: leer, wenn sie keinen auswertet.
    pub fn prompt<'a>(&self, prompt: &'a str) -> &'a str {
        if self.vocabulary_prompt {
            prompt
        } else {
            ""
        }
    }
}

/// Eine Erkennungs-Engine (im Hauptpaket `dictate::engine::Engine`). Aufrufe brauchen `&mut self`; es läuft höchstens ein Durchlauf gleichzeitig. Drop gibt
/// Modell und Speicher (bei CUDA den VRAM) frei.
pub trait Recognizer: Send {
    fn capabilities(&self) -> Capabilities;
    /// Finish the current recording, then release this engine instead of caching it.
    fn needs_reload(&self) -> bool {
        false
    }
    /// Zwischenstand einer laufenden Phrase: ein Segment ohne Zeitstempel, ohne Temperatur-Fallback und mit einer
    /// Obergrenze für die Länge nach Audiolänge (jeder Fallback ist ein weiterer kompletter Lauf, im Test bis 2,7 s
    /// statt 150 ms; Wiederholungsschleifen dürfen den Takt nicht sprengen).
    fn decode_partial(&mut self, pcm: &[f32], opts: &DecodeOpts) -> Result<Vec<Segment>>;
    /// Endgültiger Durchlauf über eine abgeschlossene Phrase.
    fn decode_final(&mut self, pcm: &[f32], opts: &DecodeOpts) -> Result<Vec<Segment>>;
    /// Sprachabschnitte als Sample-Bereiche (16 kHz) laut Silero-VAD
    fn speech_ranges(&mut self, pcm: &[f32]) -> Result<Vec<Range<usize>>>;
    /// Sprache für die folgenden Durchläufe (`None` = aus der Konfiguration); nur für Engines mit
    /// `Capabilities::language_hint`, der Aufrufer fragt das vorher ab.
    fn set_language(&mut self, _lang: Option<&str>) {}
    /// Ein kurzer Durchlauf über Stille, der den langsamen ersten Lauf vorwegnimmt (nur sinnvoll mit
    /// `Capabilities::warmup`, Aufruf über `dictate::engine::warm_up`).
    fn warmup(&mut self) -> Result<()> {
        let warm = vec![0.0f32; 16_000];
        self.decode_partial(&warm, &DecodeOpts { audio_ctx: None, beam_size: 1, prompt: "" })?;
        self.speech_ranges(&warm)?;
        Ok(())
    }
}
