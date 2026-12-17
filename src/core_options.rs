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

//! The one place that turns the dictation configuration into the options of the core and the engines (block 2 of
//! the phase 1 plan). `stream`, `filter`, `gain` and `engine` take these small structs instead of `&Config`; the
//! daemon, `simulate`, `bench` and `main` build them here, so the mapping cannot drift between them.

use crate::config::Config;
use crate::engine::{DecodeOptions, EngineOptions};
use crate::pipeline::vocabulary::prompt_base;
use crate::stream::SessionOptions;

/// Options of a dictation session (`stream::Streamer`).
pub fn session(cfg: &Config) -> SessionOptions {
    SessionOptions {
        step_ms: cfg.step_ms,
        commit_silence_ms: cfg.commit_silence_ms,
        max_phrase_ms: cfg.max_phrase_ms,
        max_gain_db: cfg.max_gain_db,
        final_beam_size: cfg.final_beam_size,
        blocklist: cfg.blocklist.clone(),
        initial_prompt: prompt_base(cfg),
        // the language of a profile is the service's choice per session; the length limit and the queue are the core's
        language: None,
        max_listen_s: cfg.max_listen_s,
        queue_blocks: crate::stream::QUEUE_BLOCKS,
    }
}

/// Options to load the configured engine (`engine::load`, `engine::load_with_fallback`, `engine::plan_global`).
pub fn engine(cfg: &Config) -> EngineOptions {
    EngineOptions { model_path: cfg.model_path(), vad_model_path: cfg.vad_model_path(), threads: cfg.threads, language: cfg.language.clone() }
}

/// Options of a decode over a whole recording (`engine::decode_batch`).
pub fn decode(cfg: &Config) -> DecodeOptions {
    DecodeOptions { beam_size: cfg.final_beam_size, prompt: prompt_base(cfg) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The defaults of the streamer (used where no configuration exists, e.g. its own tests) are the numbers of the
    /// default configuration.
    #[test]
    fn session_defaults_match_the_default_configuration() {
        let cfg = Config::default();
        let opts = session(&cfg);
        assert_eq!(SessionOptions { blocklist: cfg.blocklist.clone(), initial_prompt: prompt_base(&cfg), ..SessionOptions::default() }, opts);
    }

    /// The core keeps its own copy of the gain limit (it reads no configuration); both must stay the same number.
    #[test]
    fn the_gain_limit_of_the_core_is_the_limit_of_the_configuration() {
        assert_eq!(crate::gain::MAX_GAIN_DB_LIMIT, crate::config::MAX_GAIN_DB_LIMIT);
    }

    #[test]
    fn every_field_comes_from_the_configuration() {
        let mut cfg = Config {
            step_ms: 300,
            commit_silence_ms: 900,
            max_phrase_ms: 9000,
            max_gain_db: 12,
            final_beam_size: 3,
            threads: 2,
            max_listen_s: 30,
            ..Config::default()
        };
        cfg.initial_prompt = "Prompt".into();
        cfg.language = "en".into();
        cfg.blocklist = vec!["Untertitel".into()];
        let s = session(&cfg);
        assert_eq!((s.step_ms, s.commit_silence_ms, s.max_phrase_ms, s.max_gain_db, s.final_beam_size), (300, 900, 9000, 12, 3));
        assert_eq!(s.blocklist, ["Untertitel"]);
        assert_eq!((s.max_listen_s, s.language), (30, None));
        assert_eq!(s.initial_prompt, prompt_base(&cfg));
        let e = engine(&cfg);
        assert_eq!((e.model_path, e.vad_model_path, e.threads, e.language.as_str()), (cfg.model_path(), cfg.vad_model_path(), 2, "en"));
        let d = decode(&cfg);
        assert_eq!((d.beam_size, d.prompt), (3, prompt_base(&cfg)));
    }
}
