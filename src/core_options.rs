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
use crate::pipeline::vocabulary::{prompt_base, prompt_for_language};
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
        queue_ms: crate::stream::QUEUE_MS,
    }
}

/// Options of the core session the service runs per recording (`daemon::live`), in the language of the session's
/// profile. Two choices differ from [`session`]:
///
/// - No length limit in the session: the service keeps its own in wall-clock time from the start and stops the capture
///   with it (`max_listen_s`); counted in audio, a pre-roll head would end the session before the service stops
///   listening, and the end of what was said would be lost.
/// - The bound of the queue covers the whole length limit, so it never fires in the service: queued audio can never
///   exceed the captured audio, and the limit bounds that. A slow machine only delays the text, as before the core
///   session (S5 of the review of block 4). Without a limit (`max_listen_s = 0`) the queue has no bound, as before
///   block 6. Memory is bounded by the captured audio in both cases, not by the bound (64 KB per second; at the
///   largest limit, 86,400 s, the bound alone would allow 5.5 GB); in practice the queue holds the audio of one pass.
pub fn service_session(cfg: &Config, language: Option<String>) -> SessionOptions {
    let queue_ms = match cfg.max_listen_s {
        0 => u64::MAX,
        s => crate::stream::QUEUE_MS.max(s.saturating_mul(1000).saturating_add(SERVICE_QUEUE_MARGIN_MS)),
    };
    // the prompt follows the language of the session, not only the global one (the German command prompt is for German)
    let initial_prompt = prompt_for_language(cfg, language.as_deref().unwrap_or(&cfg.language));
    SessionOptions { language, initial_prompt, max_listen_s: 0, queue_ms, ..session(cfg) }
}

/// Room in the queue beyond the length limit of the service: the pre-roll head (500 ms) and the block in flight.
pub const SERVICE_QUEUE_MARGIN_MS: u64 = 5_000;

/// Options to load the configured engine (`engine::load`, `engine::load_with_fallback`, `engine::plan_global`).
pub fn engine(cfg: &Config) -> EngineOptions {
    EngineOptions {
        parakeet_cuda: cfg.parakeet_device == "cuda",
        model_path: cfg.model_path(),
        vad_model_path: cfg.vad_model_path(),
        threads: cfg.threads,
        language: cfg.language.clone(),
    }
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

    /// The service's session has no length limit of its own, and its queue holds the whole limit of the service.
    #[test]
    fn the_service_session_keeps_the_limit_in_the_service() {
        let cfg = Config { max_listen_s: 600, ..Config::default() };
        let s = service_session(&cfg, Some("en".into()));
        assert_eq!((s.max_listen_s, s.language.as_deref()), (0, Some("en")));
        assert_eq!(s.queue_ms, 605_000);
        assert_eq!(s.step_ms, session(&cfg).step_ms);
        // a short limit never shrinks the bound of the core, no limit keeps it
        assert_eq!(service_session(&Config { max_listen_s: 1, ..Config::default() }, None).queue_ms, crate::stream::QUEUE_MS);
        // no limit: no bound, as the unbounded channel of the service before block 6 (F2 of the review of block 6)
        assert_eq!(service_session(&Config { max_listen_s: 0, ..Config::default() }, None).queue_ms, u64::MAX);
    }

    /// The core keeps its own copy of these limits (it reads no configuration); both must stay the same number.
    #[test]
    fn the_limits_of_the_core_are_the_limits_of_the_configuration() {
        assert_eq!(crate::gain::MAX_GAIN_DB_LIMIT, crate::config::MAX_GAIN_DB_LIMIT);
        assert_eq!(dictate_core::stream::MIN_MAX_PHRASE_MS, crate::config::limits::MAX_PHRASE_MS.0);
        assert_eq!(dictate_core::stream::MIN_STEP_MS, crate::config::limits::STEP_MS.0);
    }

    /// Decision D12: the prompt of the German command words is off by default; on, German dictation passes it to the
    /// Whisper decoder in front of the user's own prompt, and Parakeet, which takes no prompt, never gets it.
    #[test]
    fn the_command_prompt_is_off_by_default_and_reaches_only_whisper() {
        use crate::engine::{PARAKEET_CAPABILITIES, WHISPER_CAPABILITIES};
        use dictate_finish::vocabulary::COMMAND_PROMPT;
        let off = Config { initial_prompt: "Hinweis".into(), ..Config::default() };
        assert!(!off.command_prompt && !Config::from_toml("language = \"de\"\n").unwrap().command_prompt);
        assert_eq!(session(&off).initial_prompt, "Hinweis");
        assert_eq!(WHISPER_CAPABILITIES.prompt(&decode(&off).prompt), "Hinweis");

        let on = Config { command_prompt: true, initial_prompt: "Hinweis".into(), ..Config::default() };
        let want = format!("{COMMAND_PROMPT} Hinweis");
        assert_eq!(session(&on).initial_prompt, want);
        assert_eq!(service_session(&on, None).initial_prompt, want);
        assert_eq!(WHISPER_CAPABILITIES.prompt(&decode(&on).prompt), want);
        assert_eq!(PARAKEET_CAPABILITIES.prompt(&decode(&on).prompt), "");
        assert_eq!(PARAKEET_CAPABILITIES.prompt(&session(&on).initial_prompt), "");

        // without a prompt of the user the command prompt stands alone
        let alone = Config { command_prompt: true, ..Config::default() };
        assert_eq!(decode(&alone).prompt, COMMAND_PROMPT);
    }

    /// The command prompt is German: a session in another language than German (a profile, or `auto`) does not get it.
    #[test]
    fn the_command_prompt_follows_the_language_of_the_session() {
        let on = Config { command_prompt: true, ..Config::default() };
        assert_eq!(service_session(&on, Some("en".into())).initial_prompt, "");
        assert_eq!(service_session(&on, Some("auto".into())).initial_prompt, "");
        assert_eq!(service_session(&on, Some("de-AT".into())).initial_prompt, dictate_finish::vocabulary::COMMAND_PROMPT);
        let english = Config { command_prompt: true, language: "en".into(), ..Config::default() };
        assert_eq!(session(&english).initial_prompt, "");
        assert_eq!(service_session(&english, Some("de".into())).initial_prompt, dictate_finish::vocabulary::COMMAND_PROMPT);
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
