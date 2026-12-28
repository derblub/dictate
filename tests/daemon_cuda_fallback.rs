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

//! E6: Automatic CPU fallback (Parakeet ONNX) when CUDA is unavailable or fails to load, never silently running
//! Whisper on the CPU, explicit Whisper profile rejection, Settings/overlay status, and `CUDA_VISIBLE_DEVICES=` test.
mod daemon_common;

use daemon_common::*;
use dictate::config::ProfileCfg;
use dictate::engine::CudaFallbackEnv;
use dictate::protocol::{Event, State};
use serde_json::json;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Arc;

fn create_whisper_file(path: &Path) {
    // Valid GGML magic + 11 positive i32 hparams (matching whisper.cpp header validation).
    let mut bytes = Vec::with_capacity(48);
    bytes.extend_from_slice(&0x6767_6d6cu32.to_le_bytes());
    for v in [51866i32, 1500, 1280, 20, 32, 448, 1280, 20, 4, 128, 8] {
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    std::fs::write(path, bytes).unwrap();
}

fn create_parakeet_dir(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    for name in ["nemo128.onnx", "encoder-model.int8.onnx", "decoder_joint-model.int8.onnx", "vocab.txt"] {
        std::fs::write(dir.join(name), b"fixture").unwrap();
    }
}

fn dictate_app(h: &Harness, s: &mut Sub, app: Option<&str>, raw: &str) -> String {
    *h.ctl.finish_text.lock().unwrap() = Some(raw.to_string());
    let r = match app {
        Some(a) => h.req(&json!({"cmd": "start", "app": a}).to_string()),
        None => h.req(r#"{"cmd":"start"}"#),
    };
    assert_eq!(r["ok"], true, "{r}");
    h.cmd("stop");
    let ev = s.until(|e| matches!(e, Event::Final { .. }));
    s.until_state(State::Idle);
    match ev.last().unwrap().clone() {
        Event::Final { text, cancelled: false, .. } => text,
        e => panic!("unexpected {e:?}"),
    }
}

fn profile(name: &str, app: &str, model: &str) -> ProfileCfg {
    ProfileCfg { name: name.into(), match_class: vec![app.into()], capitalize_first: true, model: model.into(), ..ProfileCfg::default() }
}

#[test]
fn review_recovered_final_discards_damaged_session() {
    let h = Harness::start(quick_cfg());
    h.wait_state("idle");
    let mut s = h.subscribe();
    s.until_state(State::Idle);
    h.ctl.needs_reload.store(true, Ordering::SeqCst);
    assert!(!dictate_app(&h, &mut s, None, "one").is_empty());
    assert_eq!(h.ctl.live_sessions.load(Ordering::SeqCst), 0);
    h.ctl.needs_reload.store(false, Ordering::SeqCst);
    assert!(!dictate_app(&h, &mut s, None, "two").is_empty());
    assert_eq!(h.ctl.loads.load(Ordering::SeqCst), 2);
}

#[test]
fn review_deferred_cpu_choice_keeps_current_engine_until_stop() {
    let tmp = temp_dir();
    let parakeet = tmp.join("parakeet");
    create_parakeet_dir(&parakeet);
    let vad = tmp.join("vad.bin");
    std::fs::write(&vad, b"vad").unwrap();
    let ctl = Arc::new(Ctl::default());
    *ctl.cuda_fallback_env.lock().unwrap() =
        Some(CudaFallbackEnv { cuda_build: true, onnx_build: true, cuda_available: true, parakeet_path: parakeet.clone(), allow_fallback: true });
    let mut cfg = quick_cfg();
    cfg.model = parakeet.display().to_string();
    cfg.vad_model = vad.display().to_string();
    cfg.parakeet_device = "cuda".into();
    let h = Harness::start_with_file_ctl(cfg, ctl);
    h.wait_state("idle");
    h.cmd("start");
    h.wait_state("listening");
    let before = h.req(r#"{"cmd":"get_config"}"#);
    #[cfg(feature = "onnx")]
    assert_eq!(before["engine"]["engine"], "Parakeet (CUDA)");
    let reply = h.req(r#"{"cmd":"set_config","config":{"parakeet_device":"cpu"}}"#);
    assert_eq!(reply["deferred"], true);
    let during = h.req(r#"{"cmd":"get_config"}"#);
    assert_eq!(during["config"]["parakeet_device"], "cpu");
    assert_eq!(during["engine"]["engine"], before["engine"]["engine"]);
    assert_eq!(during["engine"]["pending"], true);
    h.cmd("stop");
    h.wait_state("idle");
    assert_eq!(h.req(r#"{"cmd":"get_config"}"#)["engine"]["engine"], "Parakeet (CPU)");
}

/// Without a CUDA GPU in a CUDA+ONNX build, the daemon automatically selects Parakeet int8 (CPU) when installed,
/// leaves `config.toml` untouched, and reports the choice and reason in `get_config`.
#[test]
fn cuda_missing_falls_back_to_parakeet_cpu_without_modifying_config() {
    let tmp = temp_dir();
    let whisper = tmp.join("ggml-large-v3-turbo-q5_0.bin");
    let vad = tmp.join("ggml-silero-v5.1.2.bin");
    let parakeet = tmp.join("parakeet-tdt-0.6b-v3-int8");
    create_whisper_file(&whisper);
    std::fs::write(&vad, b"vad").unwrap();
    create_parakeet_dir(&parakeet);

    let ctl = Arc::new(Ctl::default());
    *ctl.cuda_fallback_env.lock().unwrap() =
        Some(CudaFallbackEnv { cuda_build: true, onnx_build: true, cuda_available: false, parakeet_path: parakeet.clone(), allow_fallback: true });

    let mut cfg = quick_cfg();
    cfg.model = whisper.display().to_string();
    cfg.vad_model = vad.display().to_string();
    let h = Harness::start_with_file_ctl(cfg, ctl.clone());
    let cfg_path = h.cfg_path.as_ref().unwrap().clone();
    std::fs::create_dir_all(cfg_path.parent().unwrap()).unwrap();
    let original_toml = format!("model = \"{}\"\n", whisper.display());
    std::fs::write(&cfg_path, &original_toml).unwrap();

    h.wait_state("idle");
    let mut s = h.subscribe();
    s.until_state(State::Idle);

    // Preload chose Parakeet CPU (never Whisper, 0 GPU sessions).
    assert_eq!(*ctl.loaded_models.lock().unwrap(), vec![parakeet.clone()]);
    assert_eq!(ctl.live_sessions.load(Ordering::SeqCst), 1);
    assert_eq!(ctl.live_gpu_sessions.load(Ordering::SeqCst), 0);

    // `get_config` exposes the choice and reason for Settings > Model.
    let gc = h.req(r#"{"cmd":"get_config"}"#);
    assert_eq!(gc["ok"], true, "{gc}");
    assert_eq!(gc["model_ready"], true, "{gc}");
    assert!(gc.get("model_hint").is_none(), "{gc}");
    assert_eq!(gc["engine"]["engine"], "Parakeet (CPU)", "{gc}");
    assert_eq!(gc["engine"]["fallback"], true, "{gc}");
    assert_eq!(gc["engine"]["cuda_unavailable"], true, "{gc}");
    assert!(gc["engine"]["reason"].as_str().unwrap_or_default().contains("No CUDA GPU found"), "{gc}");

    // Dictation works on Parakeet CPU without reloading, and `config.toml` stays untouched.
    assert_eq!(dictate_app(&h, &mut s, None, "Fallback works."), "Fallback works. ");
    assert_eq!(*ctl.finished_models.lock().unwrap(), vec![parakeet]);
    assert_eq!(ctl.loads.load(Ordering::SeqCst), 1);
    assert_eq!(std::fs::read_to_string(&cfg_path).unwrap(), original_toml, "config.toml must stay untouched");
}

/// When a CUDA GPU is present but Whisper fails to load on the GPU (`CudaLoadError`), the daemon falls back to
/// installed Parakeet int8 (CPU) instead of running Whisper on CPU or failing.
#[test]
fn cuda_gpu_load_failure_falls_back_to_parakeet_cpu() {
    let tmp = temp_dir();
    let whisper = tmp.join("ggml-large-v3-turbo-q5_0.bin");
    let vad = tmp.join("ggml-silero-v5.1.2.bin");
    let parakeet = tmp.join("parakeet-tdt-0.6b-v3-int8");
    create_whisper_file(&whisper);
    std::fs::write(&vad, b"vad").unwrap();
    create_parakeet_dir(&parakeet);

    let ctl = Arc::new(Ctl::default());
    *ctl.cuda_fallback_env.lock().unwrap() =
        Some(CudaFallbackEnv { cuda_build: true, onnx_build: true, cuda_available: true, parakeet_path: parakeet.clone(), allow_fallback: true });
    *ctl.fail_cuda_models.lock().unwrap() = vec![whisper.clone()];

    let mut cfg = quick_cfg();
    cfg.model = whisper.display().to_string();
    cfg.vad_model = vad.display().to_string();
    let h = Harness::start_with(cfg, ctl.clone());
    h.wait_state("idle");
    let mut s = h.subscribe();
    s.until_state(State::Idle);

    // Whisper GPU load failed once, then Parakeet CPU loaded cleanly.
    assert_eq!(ctl.load_attempts.load(Ordering::SeqCst), 2);
    assert_eq!(*ctl.loaded_models.lock().unwrap(), vec![parakeet.clone()]);
    assert_eq!(ctl.live_gpu_sessions.load(Ordering::SeqCst), 0);

    let gc = h.req(r#"{"cmd":"get_config"}"#);
    assert_eq!(gc["model_ready"], true, "{gc}");
    assert_eq!(gc["engine"]["engine"], "Parakeet (CPU)", "{gc}");
    assert_eq!(gc["engine"]["fallback"], true, "{gc}");
    assert_eq!(gc["engine"]["cuda_unavailable"], true, "{gc}");
    assert!(gc["engine"]["reason"].as_str().unwrap_or_default().contains("CUDA out of memory"), "{gc}");

    // Subsequent dictation reuses the cached Parakeet CPU engine without retrying the failed GPU load.
    assert_eq!(dictate_app(&h, &mut s, None, "After GPU fail."), "After GPU fail. ");
    assert_eq!(ctl.load_attempts.load(Ordering::SeqCst), 2);
    assert_eq!(*ctl.finished_models.lock().unwrap(), vec![parakeet]);
}

/// Without CUDA and without a usable Parakeet fallback (missing model or missing ONNX), the daemon never crashes and
/// never runs Whisper on CPU; it reports a clear hint and error naming `dictate-cpu` and Settings > Model, and picks
/// up Parakeet automatically once downloaded.
#[test]
fn cuda_missing_without_fallback_reports_clear_guidance_and_recovers_after_install() {
    let tmp = temp_dir();
    let whisper = tmp.join("ggml-large-v3-turbo-q5_0.bin");
    let vad = tmp.join("ggml-silero-v5.1.2.bin");
    let parakeet = tmp.join("parakeet-tdt-0.6b-v3-int8");
    create_whisper_file(&whisper);
    std::fs::write(&vad, b"vad").unwrap();

    // Case A: ONNX built in, Parakeet int8 NOT installed yet.
    let ctl = Arc::new(Ctl::default());
    *ctl.cuda_fallback_env.lock().unwrap() =
        Some(CudaFallbackEnv { cuda_build: true, onnx_build: true, cuda_available: false, parakeet_path: parakeet.clone(), allow_fallback: true });

    let mut cfg = quick_cfg();
    cfg.model = whisper.display().to_string();
    cfg.vad_model = vad.display().to_string();
    let h = Harness::start_with(cfg.clone(), ctl.clone());
    h.wait_state("idle");
    let mut s = h.subscribe();
    s.until_state(State::Idle);
    assert_eq!(ctl.load_attempts.load(Ordering::SeqCst), 0, "must not try to load Whisper on CPU");

    let gc = h.req(r#"{"cmd":"get_config"}"#);
    assert_eq!(gc["model_ready"], false, "{gc}");
    let hint = gc["model_hint"].as_str().unwrap_or_default();
    assert!(hint.contains("No CUDA GPU found") && hint.contains("dictate-cpu"), "{hint}");
    assert_eq!(gc["engine"]["engine"], "Unavailable", "{gc}");
    assert_eq!(gc["engine"]["cuda_unavailable"], true, "{gc}");

    let r = h.req(r#"{"cmd":"start"}"#);
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(r["model_missing"], true, "{r}");
    let err = r["error"].as_str().unwrap_or_default();
    assert!(
        err.contains("No CUDA GPU found") && err.contains("dictate-cpu") && err.contains(dictate::models::PARAKEET_INT8_ID) && err.contains("Settings › Model"),
        "{err}"
    );
    assert_eq!(ctl.load_attempts.load(Ordering::SeqCst), 0);

    // Installing Parakeet int8 on disk immediately enables fallback without restarting or touching config.toml.
    create_parakeet_dir(&parakeet);
    let gc = h.req(r#"{"cmd":"get_config"}"#);
    assert_eq!(gc["model_ready"], true, "{gc}");
    assert_eq!(gc["engine"]["engine"], "Parakeet (CPU)", "{gc}");
    assert_eq!(gc["engine"]["fallback"], true, "{gc}");
    assert_eq!(dictate_app(&h, &mut s, None, "Now ready."), "Now ready. ");
    assert_eq!(*ctl.finished_models.lock().unwrap(), vec![parakeet.clone()]);
    drop(s);
    drop(h);

    // Case B: ONNX NOT built in (even when Parakeet files exist on disk).
    let ctl_no_onnx = Arc::new(Ctl::default());
    *ctl_no_onnx.cuda_fallback_env.lock().unwrap() =
        Some(CudaFallbackEnv { cuda_build: true, onnx_build: false, cuda_available: false, parakeet_path: parakeet, allow_fallback: true });
    let h2 = Harness::start_with(cfg, ctl_no_onnx.clone());
    h2.wait_state("idle");
    let gc2 = h2.req(r#"{"cmd":"get_config"}"#);
    assert_eq!(gc2["model_ready"], false, "{gc2}");
    assert!(gc2["model_hint"].as_str().unwrap_or_default().contains("dictate-cpu"), "{gc2}");
    let r2 = h2.req(r#"{"cmd":"start"}"#);
    assert_eq!(r2["ok"], false, "{r2}");
    assert_eq!(r2["model_missing"], true, "{r2}");
    let err2 = r2["error"].as_str().unwrap_or_default();
    assert!(err2.contains("No CUDA GPU found") && err2.contains("no ONNX support") && err2.contains("dictate-cpu"), "{err2}");
    assert_eq!(ctl_no_onnx.load_attempts.load(Ordering::SeqCst), 0);
}

/// E5 + E6 rule: when CUDA is unavailable and the global model falls back to Parakeet CPU, an explicit Whisper profile
/// override fails with a clear no-CUDA error naming the profile and model (never silently falling back), while global
/// dictations and non-override / Parakeet profiles keep working.
#[test]
fn explicit_whisper_profile_fails_without_cuda_while_global_uses_parakeet() {
    let tmp = temp_dir();
    let whisper_global = tmp.join("ggml-large-v3-turbo-q5_0.bin");
    let whisper_profile = tmp.join("ggml-small.bin");
    let vad = tmp.join("ggml-silero-v5.1.2.bin");
    let parakeet = tmp.join("parakeet-tdt-0.6b-v3-int8");
    create_whisper_file(&whisper_global);
    create_whisper_file(&whisper_profile);
    std::fs::write(&vad, b"vad").unwrap();
    create_parakeet_dir(&parakeet);

    let ctl = Arc::new(Ctl::default());
    *ctl.cuda_fallback_env.lock().unwrap() =
        Some(CudaFallbackEnv { cuda_build: true, onnx_build: true, cuda_available: false, parakeet_path: parakeet.clone(), allow_fallback: true });

    let mut cfg = quick_cfg();
    cfg.model = whisper_global.display().to_string();
    cfg.vad_model = vad.display().to_string();
    cfg.profiles = vec![
        profile("mail", "thunderbird", &whisper_profile.display().to_string()),
        profile("plain", "kitty", ""),
        profile("notes", "obsidian", &parakeet.display().to_string()),
    ];
    let h = Harness::start_with(cfg, ctl.clone());
    h.wait_state("idle");
    let mut s = h.subscribe();
    s.until_state(State::Idle);

    // Global and non-override profile use Parakeet CPU fallback.
    assert_eq!(dictate_app(&h, &mut s, Some("firefox"), "Global ok."), "Global ok. ");
    assert_eq!(dictate_app(&h, &mut s, Some("kitty"), "Plain ok."), "Plain ok. ");
    assert_eq!(dictate_app(&h, &mut s, Some("obsidian"), "Notes ok."), "Notes ok. ");
    assert_eq!(ctl.loads.load(Ordering::SeqCst), 1, "all three share the cached Parakeet CPU engine");

    // 1. Direct `start` on the explicit Whisper profile fails clearly with profile + model name, no silent fallback.
    let r = h.req(r#"{"cmd":"start","app":"thunderbird"}"#);
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(r["model_missing"], true, "{r}");
    assert_eq!(r["profile"], "mail", "{r}");
    let err = r["error"].as_str().unwrap_or_default();
    assert!(err.contains("mail") && err.contains("ggml-small.bin") && err.contains("No CUDA GPU found") && err.contains("dictate-cpu"), "{err}");

    // 2. `window_start` resolving to the explicit Whisper profile emits Error + cancelled Final without evicting Parakeet.
    let stream = UnixStream::connect(&h.sock).unwrap();
    let mut conn = BufReader::new(stream);
    writeln!(conn.get_mut(), r#"{{"cmd":"window_start"}}"#).unwrap();
    let mut line = String::new();
    conn.read_line(&mut line).unwrap();
    writeln!(conn.get_mut(), r#""thunderbird""#).unwrap();
    let ev = s.until(|e| matches!(e, Event::Final { .. }));
    assert!(
        ev.iter().any(|e| matches!(
            e,
            Event::Error { msg, model_missing: true, profile: Some(p) }
                if p == "mail" && msg.contains("ggml-small.bin") && msg.contains("No CUDA GPU found") && msg.contains("dictate-cpu")
        )),
        "{ev:?}"
    );
    assert!(matches!(ev.last(), Some(Event::Final { cancelled: true, .. })));
    s.until_state(State::Idle);
    assert_eq!(ctl.unloads.load(Ordering::SeqCst), 0, "rejected Whisper profile must not evict Parakeet");

    // Global dictation still works cleanly.
    assert_eq!(dictate_app(&h, &mut s, Some("firefox"), "Still ok."), "Still ok. ");
    assert_eq!(ctl.loads.load(Ordering::SeqCst), 1);
}

/// With CUDA available, Whisper (CUDA) remains the unchanged default; in `dictate-cpu` (ONNX without CUDA), Parakeet
/// starts directly without searching for a GPU.
#[test]
fn cuda_available_keeps_whisper_gpu_and_dictate_cpu_starts_with_parakeet() {
    let tmp = temp_dir();
    let whisper = tmp.join("ggml-large-v3-turbo-q5_0.bin");
    let vad = tmp.join("ggml-silero-v5.1.2.bin");
    let parakeet = tmp.join("parakeet-tdt-0.6b-v3-int8");
    create_whisper_file(&whisper);
    std::fs::write(&vad, b"vad").unwrap();
    create_parakeet_dir(&parakeet);

    // 1. CUDA available -> Whisper (CUDA) unchanged.
    let ctl_gpu = Arc::new(Ctl::default());
    *ctl_gpu.cuda_fallback_env.lock().unwrap() =
        Some(CudaFallbackEnv { cuda_build: true, onnx_build: true, cuda_available: true, parakeet_path: parakeet.clone(), allow_fallback: true });
    let mut cfg = quick_cfg();
    cfg.model = whisper.display().to_string();
    cfg.vad_model = vad.display().to_string();
    let h = Harness::start_with(cfg, ctl_gpu.clone());
    h.wait_state("idle");
    let mut s = h.subscribe();
    s.until_state(State::Idle);
    let gc = h.req(r#"{"cmd":"get_config"}"#);
    assert_eq!(gc["model_ready"], true, "{gc}");
    assert_eq!(gc["engine"]["engine"], "Whisper (CUDA)", "{gc}");
    assert_eq!(gc["engine"]["fallback"], false, "{gc}");
    assert_eq!(gc["engine"]["cuda_unavailable"], false, "{gc}");
    assert_eq!(ctl_gpu.live_gpu_sessions.load(Ordering::SeqCst), 1);
    assert_eq!(dictate_app(&h, &mut s, None, "GPU ok."), "GPU ok. ");
    assert_eq!(*ctl_gpu.finished_models.lock().unwrap(), vec![whisper]);
    drop(s);
    drop(h);

    // 2. `dictate-cpu` (ONNX without CUDA) -> Parakeet starts directly without fallback.
    let ctl_cpu = Arc::new(Ctl::default());
    *ctl_cpu.cuda_fallback_env.lock().unwrap() =
        Some(CudaFallbackEnv { cuda_build: false, onnx_build: true, cuda_available: false, parakeet_path: parakeet.clone(), allow_fallback: true });
    let mut cfg_cpu = quick_cfg();
    cfg_cpu.model = parakeet.display().to_string();
    cfg_cpu.vad_model = vad.display().to_string();
    let h2 = Harness::start_with(cfg_cpu, ctl_cpu.clone());
    h2.wait_state("idle");
    let mut s2 = h2.subscribe();
    s2.until_state(State::Idle);
    let gc2 = h2.req(r#"{"cmd":"get_config"}"#);
    assert_eq!(gc2["model_ready"], true, "{gc2}");
    assert_eq!(gc2["engine"]["engine"], "Parakeet (CPU)", "{gc2}");
    assert_eq!(gc2["engine"]["fallback"], false, "{gc2}");
    assert_eq!(gc2["engine"]["cuda_unavailable"], false, "{gc2}");
    assert!(gc2["engine"]["reason"].as_str().unwrap_or_default().contains("dictate-cpu"), "{gc2}");
    assert_eq!(dictate_app(&h2, &mut s2, None, "CPU ok."), "CPU ok. ");
    assert_eq!(*ctl_cpu.finished_models.lock().unwrap(), vec![parakeet]);
}

/// Regression (52-S2 scenario A + 52-M1): when a CUDA GPU load fails without a usable Parakeet fallback:
/// - A failed preload outside a session emits `Event::Error { model_missing: false }` (Settings does not open on its own).
/// - The runtime GPU failure is NOT pinned, so after the GPU recovers the next `start` retries and loads Whisper (CUDA).
#[test]
fn transient_cuda_failure_without_parakeet_retries_and_preload_does_not_open_settings() {
    let tmp = temp_dir();
    let whisper = tmp.join("ggml-large-v3-turbo-q5_0.bin");
    let vad = tmp.join("ggml-silero-v5.1.2.bin");
    let parakeet = tmp.join("parakeet-tdt-0.6b-v3-int8");
    create_whisper_file(&whisper);
    std::fs::write(&vad, b"vad").unwrap();

    let ctl = Arc::new(Ctl::default());
    *ctl.cuda_fallback_env.lock().unwrap() =
        Some(CudaFallbackEnv { cuda_build: true, onnx_build: true, cuda_available: true, parakeet_path: parakeet, allow_fallback: true });
    *ctl.fail_cuda_models.lock().unwrap() = vec![whisper.clone()];
    ctl.load_delay_ms.store(80, Ordering::SeqCst);

    let mut cfg = quick_cfg();
    cfg.model = whisper.display().to_string();
    cfg.vad_model = vad.display().to_string();
    let h = Harness::start_with(cfg, ctl.clone());
    let mut s = h.subscribe();

    // 52-M1 / R2-M3: preload fails outside any dictation -> notice (`model_missing: false`) with a non-dictation
    // prefix (so dictate-ui never shows "Dictation error: …") and must NOT open Settings.
    let preload_ev = s.until(|e| matches!(e, Event::Error { .. }));
    assert!(
        preload_ev.iter().any(|e| matches!(
            e,
            Event::Error { msg, model_missing: false, profile: None }
                if msg.starts_with(dictate::protocol::BACKGROUND_LOAD_ERROR_PREFIX)
                    && msg.contains("CUDA out of memory")
                    && msg.contains("dictate-cpu")
                    && !msg.contains("opening Settings")
        )),
        "preload error outside a session must send model_missing: false with background prefix: {preload_ev:?}"
    );
    s.until_state(State::Idle);
    assert_eq!(ctl.load_attempts.load(Ordering::SeqCst), 1);

    // A dictation attempt while the GPU still fails opens Settings (`model_missing: true`).
    ctl.load_delay_ms.store(0, Ordering::SeqCst);
    let r = h.req(r#"{"cmd":"start"}"#);
    assert_eq!(r["ok"], true, "{r}");
    let ev = s.until(|e| matches!(e, Event::Final { .. }));
    assert!(
        ev.iter().any(|e| matches!(e, Event::Error { msg, model_missing: true, profile: None } if msg.contains("CUDA out of memory"))),
        "dictation attempt failure should open Settings: {ev:?}"
    );
    assert!(matches!(ev.last(), Some(Event::Final { cancelled: true, .. })));
    s.until_state(State::Idle);
    assert_eq!(ctl.load_attempts.load(Ordering::SeqCst), 2, "must retry load on each attempt (not stuck)");

    // 52-S2: once the transient GPU failure clears, the very next `start` loads Whisper (CUDA) cleanly.
    ctl.fail_cuda_models.lock().unwrap().clear();
    assert_eq!(dictate_app(&h, &mut s, None, "GPU back."), "GPU back. ");
    assert_eq!(*ctl.finished_models.lock().unwrap(), vec![whisper]);
    assert_eq!(ctl.load_attempts.load(Ordering::SeqCst), 3);
    let gc = h.req(r#"{"cmd":"get_config"}"#);
    assert_eq!(gc["engine"]["engine"], "Whisper (CUDA)", "{gc}");
    assert_eq!(gc["engine"]["fallback"], false, "{gc}");
}

/// Regression (52-S2 scenario B, R2-M1, R2-M4): with Parakeet installed, a transient CUDA GPU load failure falls back
/// to Parakeet, retries CUDA in the background while idle after `gpu_retry_after`, and immediately drops the
/// unreferenced Parakeet fallback from RAM once Whisper (CUDA) recovers (without waiting for `idle_unload_s`).
#[test]
fn transient_cuda_failure_with_parakeet_retries_cuda_after_expiry() {
    use std::time::{Duration, Instant};

    let tmp = temp_dir();
    let whisper = tmp.join("ggml-large-v3-turbo-q5_0.bin");
    let vad = tmp.join("ggml-silero-v5.1.2.bin");
    let parakeet = tmp.join("parakeet-tdt-0.6b-v3-int8");
    create_whisper_file(&whisper);
    std::fs::write(&vad, b"vad").unwrap();
    create_parakeet_dir(&parakeet);

    let ctl = Arc::new(Ctl::default());
    *ctl.cuda_fallback_env.lock().unwrap() =
        Some(CudaFallbackEnv { cuda_build: true, onnx_build: true, cuda_available: true, parakeet_path: parakeet.clone(), allow_fallback: true });
    *ctl.fail_cuda_models.lock().unwrap() = vec![whisper.clone()];
    *ctl.gpu_retry_after.lock().unwrap() = Some(Duration::from_millis(120));

    let mut cfg = quick_cfg();
    cfg.idle_unload_s = 600;
    cfg.model = whisper.display().to_string();
    cfg.vad_model = vad.display().to_string();
    let h = Harness::start_with(cfg, ctl.clone());
    h.wait_state("idle");
    let mut s = h.subscribe();
    s.until_state(State::Idle);

    // Preload fell back to Parakeet.
    assert_eq!(ctl.load_attempts.load(Ordering::SeqCst), 2);
    assert_eq!(*ctl.loaded_models.lock().unwrap(), vec![parakeet.clone()]);
    assert_eq!(ctl.live_sessions.load(Ordering::SeqCst), 1);

    // Clear the GPU failure: before the retry timer fires, dictation still reuses cached Parakeet without probing GPU yet.
    ctl.fail_cuda_models.lock().unwrap().clear();
    assert_eq!(dictate_app(&h, &mut s, None, "Still fallback."), "Still fallback. ");
    assert_eq!(*ctl.finished_models.lock().unwrap(), vec![parakeet.clone()]);
    assert_eq!(ctl.load_attempts.load(Ordering::SeqCst), 2);

    // Once idle reaches the retry deadline, CUDA recovers on the background probe thread and drops Parakeet from RAM immediately (R2-M4).
    let deadline = Instant::now() + Duration::from_secs(5);
    while ctl.live_gpu_sessions.load(Ordering::SeqCst) == 0 || ctl.live_sessions.load(Ordering::SeqCst) > 1 {
        assert!(Instant::now() < deadline, "background CUDA retry did not recover Whisper and unload Parakeet");
        std::thread::sleep(Duration::from_millis(15));
    }
    // Wait briefly for Core to receive `CudaRecoveryInstalled` and update `get_config`.
    let gc_deadline = Instant::now() + Duration::from_secs(5);
    let gc = loop {
        let gc = h.req(r#"{"cmd":"get_config"}"#);
        if gc["engine"]["engine"] == "Whisper (CUDA)" {
            break gc;
        }
        assert!(Instant::now() < gc_deadline, "get_config did not switch back to Whisper (CUDA): {gc}");
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(ctl.load_attempts.load(Ordering::SeqCst), 3);
    assert_eq!(ctl.live_gpu_sessions.load(Ordering::SeqCst), 1);
    assert_eq!(ctl.live_sessions.load(Ordering::SeqCst), 1, "Parakeet fallback must leave RAM immediately after CUDA recovery (R2-M4)");
    assert_eq!(*ctl.unloaded_models.lock().unwrap(), vec![parakeet.clone()]);

    assert_eq!(gc["engine"]["engine"], "Whisper (CUDA)", "{gc}");
    assert_eq!(gc["engine"]["fallback"], false, "{gc}");
    assert_eq!(gc["engine"]["cuda_unavailable"], false, "{gc}");

    // Next dictation uses the already-loaded Whisper (CUDA) without another load.
    assert_eq!(dictate_app(&h, &mut s, None, "Back on CUDA."), "Back on CUDA. ");
    assert_eq!(*ctl.finished_models.lock().unwrap(), vec![parakeet, whisper.clone()]);
    assert_eq!(ctl.load_attempts.load(Ordering::SeqCst), 3);
}

/// Regression (R2-M1): while the GPU stays broken, CUDA retries run in the background with exponential backoff (never
/// stalling dictations, never flashing `State::Loading`, and never evicting the active Parakeet fallback).
#[test]
fn broken_cuda_backs_off_in_background_without_stalling_dictation() {
    use std::time::{Duration, Instant};

    let tmp = temp_dir();
    let whisper = tmp.join("ggml-large-v3-turbo-q5_0.bin");
    let vad = tmp.join("ggml-silero-v5.1.2.bin");
    let parakeet = tmp.join("parakeet-tdt-0.6b-v3-int8");
    create_whisper_file(&whisper);
    std::fs::write(&vad, b"vad").unwrap();
    create_parakeet_dir(&parakeet);

    let ctl = Arc::new(Ctl::default());
    *ctl.cuda_fallback_env.lock().unwrap() =
        Some(CudaFallbackEnv { cuda_build: true, onnx_build: true, cuda_available: true, parakeet_path: parakeet.clone(), allow_fallback: true });
    *ctl.fail_cuda_models.lock().unwrap() = vec![whisper.clone()];
    // Short base cooldown (100 ms -> 200 ms -> 400 ms) so exponential backoff is observable quickly.
    *ctl.gpu_retry_after.lock().unwrap() = Some(Duration::from_millis(100));

    let mut cfg = quick_cfg();
    cfg.idle_unload_s = 600;
    cfg.model = whisper.display().to_string();
    cfg.vad_model = vad.display().to_string();
    let h = Harness::start_with(cfg, ctl.clone());
    h.wait_state("idle");
    let mut s = h.subscribe();
    s.until_state(State::Idle);
    assert_eq!(ctl.load_attempts.load(Ordering::SeqCst), 2);

    // Wait for the first background retry (at ~100 ms) to fail; next backoff becomes 200 ms.
    let deadline = Instant::now() + Duration::from_secs(5);
    while ctl.load_attempts.load(Ordering::SeqCst) < 3 {
        assert!(Instant::now() < deadline, "first background CUDA retry did not run");
        std::thread::sleep(Duration::from_millis(10));
    }
    let after_first_retry = Instant::now();
    // Parakeet remained loaded throughout (never evicted/reloaded).
    assert_eq!(ctl.unloads.load(Ordering::SeqCst), 0);
    assert_eq!(ctl.live_sessions.load(Ordering::SeqCst), 1);

    // Dictate right away: hits cached Parakeet with zero Whisper load attempts and no Loading state from the retry.
    assert_eq!(dictate_app(&h, &mut s, None, "Fast fallback."), "Fast fallback. ");
    assert_eq!(ctl.load_attempts.load(Ordering::SeqCst), 3, "dictation must not trigger a failing Whisper load");
    assert_eq!(*ctl.finished_models.lock().unwrap(), vec![parakeet.clone()]);

    // Wait for the second background retry and verify backoff grew beyond the 100 ms base interval.
    let deadline2 = Instant::now() + Duration::from_secs(5);
    while ctl.load_attempts.load(Ordering::SeqCst) < 4 {
        assert!(Instant::now() < deadline2, "second background CUDA retry did not run");
        std::thread::sleep(Duration::from_millis(10));
    }
    let elapsed_between_retries = after_first_retry.elapsed();
    assert!(elapsed_between_retries >= Duration::from_millis(150), "expected backed-off second retry (~200 ms > 100 ms base), got {elapsed_between_retries:?}");
    assert_eq!(ctl.unloads.load(Ordering::SeqCst), 0);
    assert_eq!(ctl.live_sessions.load(Ordering::SeqCst), 1);
}

/// Regression (55-S1, 55-S3, 55-M3):
/// - A dictation started while a failing CUDA retry blocks for 500 ms on its own probe thread completes immediately
///   without waiting for that load (55-S1).
/// - A cached profile engine survives failed background CUDA retries without being evicted (`unloads == 0`, 55-S3).
/// - A non-CUDA load failure during retry (e.g. corrupt `ModelFileError`) stops silent retries and surfaces the error (55-M3).
#[test]
fn off_worker_cuda_retry_does_not_block_dictation_evict_profiles_or_hide_file_errors() {
    use std::time::{Duration, Instant};

    let tmp = temp_dir();
    let whisper = tmp.join("ggml-large-v3-turbo-q5_0.bin");
    let vad = tmp.join("ggml-silero-v5.1.2.bin");
    let parakeet = tmp.join("parakeet-tdt-0.6b-v3-int8");
    let profile_parakeet = tmp.join("parakeet-profile");
    create_whisper_file(&whisper);
    std::fs::write(&vad, b"vad").unwrap();
    create_parakeet_dir(&parakeet);
    create_parakeet_dir(&profile_parakeet);

    let ctl = Arc::new(Ctl::default());
    *ctl.cuda_fallback_env.lock().unwrap() =
        Some(CudaFallbackEnv { cuda_build: true, onnx_build: true, cuda_available: true, parakeet_path: parakeet.clone(), allow_fallback: true });
    *ctl.fail_cuda_models.lock().unwrap() = vec![whisper.clone()];
    *ctl.gpu_retry_after.lock().unwrap() = Some(Duration::from_millis(120));

    let mut cfg = quick_cfg();
    cfg.idle_unload_s = 600;
    cfg.model = whisper.display().to_string();
    cfg.vad_model = vad.display().to_string();
    cfg.profiles = vec![profile("notes", "obsidian", &profile_parakeet.display().to_string())];
    let h = Harness::start_with(cfg, ctl.clone());
    h.wait_state("idle");
    let mut s = h.subscribe();
    s.until_state(State::Idle);
    assert_eq!(ctl.load_attempts.load(Ordering::SeqCst), 2);

    // Load the profile model into the second cache slot: cache now holds [Parakeet fallback, profile_parakeet].
    assert_eq!(dictate_app(&h, &mut s, Some("obsidian"), "Profile cached."), "Profile cached. ");
    assert_eq!(ctl.loads.load(Ordering::SeqCst), 2);
    assert_eq!(ctl.live_sessions.load(Ordering::SeqCst), 2);
    assert_eq!(ctl.unloads.load(Ordering::SeqCst), 0);

    // Make the next background CUDA probe block for 500 ms before failing.
    ctl.load_delay_ms.store(500, Ordering::SeqCst);
    let deadline = Instant::now() + Duration::from_secs(5);
    while ctl.load_attempts.load(Ordering::SeqCst) < 4 {
        assert!(Instant::now() < deadline, "background CUDA retry did not start");
        std::thread::sleep(Duration::from_millis(10));
    }

    // 55-S1: dictate RIGHT WHILE the 500 ms probe is blocked on the probe thread -> must NOT wait 500 ms.
    let t_dictate = Instant::now();
    assert_eq!(dictate_app(&h, &mut s, None, "No stall during probe."), "No stall during probe. ");
    let dictate_elapsed = t_dictate.elapsed();
    assert!(dictate_elapsed < Duration::from_millis(300), "dictation must not wait behind a 500 ms background CUDA probe (55-S1), took {dictate_elapsed:?}");

    // Wait for the 500 ms probe to finish failing; both Parakeet and the profile model must still be cached (55-S3).
    std::thread::sleep(Duration::from_millis(550));
    assert_eq!(ctl.unloads.load(Ordering::SeqCst), 0, "failed background retry must not evict cached profile engine (55-S3)");
    assert_eq!(ctl.live_sessions.load(Ordering::SeqCst), 2);
    assert_eq!(dictate_app(&h, &mut s, Some("obsidian"), "Profile still cached."), "Profile still cached. ");
    assert_eq!(ctl.loads.load(Ordering::SeqCst), 2, "profile dictation must hit cache without reloading");

    // 55-M3: turn the Whisper failure into a non-CUDA `ModelFileError`; the next retry stops backing off and surfaces it.
    ctl.load_delay_ms.store(0, Ordering::SeqCst);
    ctl.fail_cuda_models.lock().unwrap().clear();
    *ctl.fail_load_models.lock().unwrap() = vec![whisper];

    let stop_deadline = Instant::now() + Duration::from_secs(5);
    let gc = loop {
        let gc = h.req(r#"{"cmd":"get_config"}"#);
        if gc["engine"]["engine"] == "Unavailable" {
            break gc;
        }
        assert!(Instant::now() < stop_deadline, "non-CUDA retry failure did not surface Unavailable status (55-M3): {gc}");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(gc["engine"]["reason"].as_str().unwrap_or_default().contains("mock corrupt model file"), "{gc}");
    let attempts_after_stop = ctl.load_attempts.load(Ordering::SeqCst);
    // Confirm retries stopped (no further attempts after waiting well past the retry window).
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(ctl.load_attempts.load(Ordering::SeqCst), attempts_after_stop, "retries must stop after a non-CUDA failure (55-M3)");
}

/// Regression (52-M4): `Begin` checks the engine cache before `problem`, so an already-loaded global engine keeps
/// working even if its model file disappears on disk until the next unload (matching Core and `main`).
#[test]
fn cached_global_engine_keeps_working_after_model_file_deleted() {
    let tmp = temp_dir();
    let whisper = tmp.join("ggml-large-v3-turbo-q5_0.bin");
    let vad = tmp.join("ggml-silero-v5.1.2.bin");
    let parakeet = tmp.join("parakeet-tdt-0.6b-v3-int8");
    create_whisper_file(&whisper);
    std::fs::write(&vad, b"vad").unwrap();

    let ctl = Arc::new(Ctl::default());
    *ctl.cuda_fallback_env.lock().unwrap() =
        Some(CudaFallbackEnv { cuda_build: true, onnx_build: true, cuda_available: true, parakeet_path: parakeet, allow_fallback: true });

    let mut cfg = quick_cfg();
    cfg.model = whisper.display().to_string();
    cfg.vad_model = vad.display().to_string();
    let h = Harness::start_with(cfg, ctl.clone());
    h.wait_state("idle");
    let mut s = h.subscribe();
    s.until_state(State::Idle);
    assert_eq!(ctl.loads.load(Ordering::SeqCst), 1);

    // Delete the model file on disk while the engine is cached.
    std::fs::remove_file(&whisper).unwrap();
    assert_eq!(dictate_app(&h, &mut s, None, "Still cached."), "Still cached. ");
    assert_eq!(ctl.loads.load(Ordering::SeqCst), 1, "must hit cache without reloading");
    assert_eq!(*ctl.finished_models.lock().unwrap(), vec![whisper]);
}

/// Regression (52-M6): when `allow_fallback` is false (`DICTATE_NO_FALLBACK=1` / `--no-fallback`), the daemon never
/// switches silently to Parakeet even when Parakeet is installed.
#[test]
fn no_fallback_disables_automatic_parakeet_switch() {
    let tmp = temp_dir();
    let whisper = tmp.join("ggml-large-v3-turbo-q5_0.bin");
    let vad = tmp.join("ggml-silero-v5.1.2.bin");
    let parakeet = tmp.join("parakeet-tdt-0.6b-v3-int8");
    create_whisper_file(&whisper);
    std::fs::write(&vad, b"vad").unwrap();
    create_parakeet_dir(&parakeet);

    let ctl = Arc::new(Ctl::default());
    *ctl.cuda_fallback_env.lock().unwrap() =
        Some(CudaFallbackEnv { cuda_build: true, onnx_build: true, cuda_available: false, parakeet_path: parakeet, allow_fallback: false });

    let mut cfg = quick_cfg();
    cfg.model = whisper.display().to_string();
    cfg.vad_model = vad.display().to_string();
    let h = Harness::start_with(cfg, ctl.clone());
    h.wait_state("idle");
    assert_eq!(ctl.load_attempts.load(Ordering::SeqCst), 0, "must not load Parakeet when fallback is disabled");

    let gc = h.req(r#"{"cmd":"get_config"}"#);
    assert_eq!(gc["model_ready"], false, "{gc}");
    assert_eq!(gc["engine"]["engine"], "Unavailable", "{gc}");
    assert_eq!(gc["engine"]["fallback"], false, "{gc}");
    assert!(gc["engine"]["reason"].as_str().unwrap_or_default().contains("DICTATE_NO_FALLBACK"), "{gc}");

    let r = h.req(r#"{"cmd":"start"}"#);
    assert_eq!(r["ok"], false, "{r}");
    assert!(r["error"].as_str().unwrap_or_default().contains("DICTATE_NO_FALLBACK"), "{r}");
}

/// Real binary acceptance test (CUDA build): hiding the GPU via `CUDA_VISIBLE_DEVICES=` prevents Whisper from silently
/// running on the CPU in both `dictate transcribe` and `dictate daemon`, returning a clear E6 message without crashing.
#[cfg(feature = "cuda")]
#[test]
fn real_binary_with_hidden_cuda_gpu_never_runs_whisper_on_cpu() {
    use std::time::{Duration, Instant};

    let tmp = temp_dir();
    let data = tmp.join("data");
    let state = tmp.join("state");
    let models = data.join("dictate/models");
    std::fs::create_dir_all(&models).unwrap();
    std::fs::create_dir_all(&state).unwrap();

    let whisper = models.join("ggml-large-v3-turbo-q5_0.bin");
    let vad = models.join("ggml-silero-v5.1.2.bin");
    create_whisper_file(&whisper);
    std::fs::write(&vad, b"vad").unwrap();

    let cfg_path = tmp.join("config.toml");
    std::fs::write(&cfg_path, format!("model = \"{}\"\nvad_model = \"{}\"\n", whisper.display(), vad.display())).unwrap();

    // 1. `dictate transcribe` with `CUDA_VISIBLE_DEVICES=` must refuse CPU Whisper and name `dictate-cpu`.
    let wav = tmp.join("tone.wav");
    let spec = hound::WavSpec { channels: 1, sample_rate: 16_000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    {
        let mut w = hound::WavWriter::create(&wav, spec).unwrap();
        for _ in 0..1600 {
            w.write_sample(0i16).unwrap();
        }
        w.finalize().unwrap();
    }
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_dictate"))
        .arg("--config")
        .arg(&cfg_path)
        .arg("transcribe")
        .arg(&wav)
        .env("CUDA_VISIBLE_DEVICES", "")
        .env("XDG_DATA_HOME", &data)
        .env("XDG_STATE_HOME", &state)
        .output()
        .unwrap();
    assert!(!out.status.success(), "transcribe must not succeed on CPU Whisper");
    assert!(out.status.code().is_some(), "process must exit cleanly, not crash by signal");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("No CUDA GPU found") && stderr.contains("dictate-cpu"), "stderr was: {stderr}");

    // 1b. `dictate transcribe --no-fallback` and `DICTATE_NO_FALLBACK=1` refuse automatic fallback even with Parakeet present (52-M6).
    create_parakeet_dir(&models.join(dictate::models::PARAKEET_INT8_ID));
    let out_nf = std::process::Command::new(env!("CARGO_BIN_EXE_dictate"))
        .arg("--config")
        .arg(&cfg_path)
        .arg("transcribe")
        .arg("--no-fallback")
        .arg(&wav)
        .env("CUDA_VISIBLE_DEVICES", "")
        .env("XDG_DATA_HOME", &data)
        .env("XDG_STATE_HOME", &state)
        .output()
        .unwrap();
    assert!(!out_nf.status.success(), "--no-fallback must fail without CUDA");
    let stderr_nf = String::from_utf8_lossy(&out_nf.stderr);
    assert!(stderr_nf.contains("DICTATE_NO_FALLBACK"), "stderr was: {stderr_nf}");
    let _ = std::fs::remove_dir_all(models.join(dictate::models::PARAKEET_INT8_ID));

    // 2. `dictate daemon` with `CUDA_VISIBLE_DEVICES=` starts cleanly, reports E6 status/hint, and never crashes.
    let sock = tmp.join("run/control.sock");
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_dictate"))
        .arg("--config")
        .arg(&cfg_path)
        .arg("daemon")
        .env("CUDA_VISIBLE_DEVICES", "")
        .env("DICTATE_SOCKET", &sock)
        .env("XDG_DATA_HOME", &data)
        .env("XDG_STATE_HOME", &state)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();

    let t = Instant::now();
    while UnixStream::connect(&sock).is_err() {
        assert!(t.elapsed() < Duration::from_secs(5), "daemon did not start with CUDA_VISIBLE_DEVICES=");
        std::thread::sleep(Duration::from_millis(20));
    }

    let req = |line: &str| -> serde_json::Value {
        let mut s = UnixStream::connect(&sock).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        writeln!(s, "{line}").unwrap();
        let mut out = String::new();
        BufReader::new(s).read_line(&mut out).unwrap();
        serde_json::from_str(out.trim()).unwrap()
    };

    let gc = req(r#"{"cmd":"get_config"}"#);
    assert_eq!(gc["ok"], true, "{gc}");
    assert_eq!(gc["model_ready"], false, "{gc}");
    assert!(gc["model_hint"].as_str().unwrap_or_default().contains("No CUDA GPU found"), "{gc}");
    assert!(gc["model_hint"].as_str().unwrap_or_default().contains("dictate-cpu"), "{gc}");
    assert_eq!(gc["engine"]["engine"], "Unavailable", "{gc}");
    assert_eq!(gc["engine"]["cuda_unavailable"], true, "{gc}");

    let start = req(r#"{"cmd":"start"}"#);
    assert_eq!(start["ok"], false, "{start}");
    assert_eq!(start["model_missing"], true, "{start}");
    let err = start["error"].as_str().unwrap_or_default();
    assert!(err.contains("No CUDA GPU found") && err.contains("dictate-cpu"), "{err}");

    let _ = req(r#"{"cmd":"shutdown"}"#);
    let status = child.wait().unwrap();
    assert!(status.success(), "daemon must shut down cleanly, got {status:?}");
}

/// Real binary acceptance test (`dictate-cpu`: `onnx` without `cuda`): starts with Parakeet directly without searching
/// for a CUDA GPU and reports Parakeet (CPU) in `get_config`.
#[cfg(all(feature = "onnx", not(feature = "cuda")))]
#[test]
fn real_dictate_cpu_binary_starts_with_parakeet_without_cuda_fallback() {
    use std::time::{Duration, Instant};

    let tmp = temp_dir();
    let data = tmp.join("data");
    let state = tmp.join("state");
    let models = data.join("dictate/models");
    let parakeet = models.join(dictate::models::PARAKEET_INT8_ID);
    std::fs::create_dir_all(&models).unwrap();
    std::fs::create_dir_all(&state).unwrap();
    // Leave Parakeet uninstalled so startup does not attempt to parse dummy ONNX weights, while verifying `dictate-cpu`
    // defaults to Parakeet without searching for CUDA or flagging `cuda_unavailable`.
    let cfg_path = tmp.join("config.toml");
    std::fs::write(&cfg_path, "").unwrap();

    let sock = tmp.join("run/control.sock");
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_dictate"))
        .arg("--config")
        .arg(&cfg_path)
        .arg("daemon")
        .env("DICTATE_SOCKET", &sock)
        .env("XDG_DATA_HOME", &data)
        .env("XDG_STATE_HOME", &state)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();

    let t = Instant::now();
    while UnixStream::connect(&sock).is_err() {
        assert!(t.elapsed() < Duration::from_secs(5), "dictate-cpu daemon did not start");
        std::thread::sleep(Duration::from_millis(20));
    }

    let req = |line: &str| -> serde_json::Value {
        let mut s = UnixStream::connect(&sock).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        writeln!(s, "{line}").unwrap();
        let mut out = String::new();
        BufReader::new(s).read_line(&mut out).unwrap();
        serde_json::from_str(out.trim()).unwrap()
    };

    let gc = req(r#"{"cmd":"get_config"}"#);
    assert_eq!(gc["ok"], true, "{gc}");
    assert_eq!(gc["config"]["model"], parakeet.display().to_string(), "{gc}");
    assert_eq!(gc["engine"]["fallback"], false, "{gc}");
    assert_eq!(gc["engine"]["cuda_unavailable"], false, "{gc}");

    let _ = req(r#"{"cmd":"shutdown"}"#);
    let status = child.wait().unwrap();
    assert!(status.success(), "daemon must shut down cleanly, got {status:?}");
}

#[test]
fn regression_broken_fallback_is_not_running() {
    let tmp = temp_dir();
    let whisper = tmp.join("ggml-large-v3-turbo-q5_0.bin");
    let vad = tmp.join("ggml-silero-v5.1.2.bin");
    let parakeet = tmp.join("parakeet-tdt-0.6b-v3-int8");
    create_whisper_file(&whisper);
    std::fs::write(&vad, b"vad").unwrap();
    create_parakeet_dir(&parakeet);

    let ctl = Arc::new(Ctl::default());
    *ctl.cuda_fallback_env.lock().unwrap() =
        Some(CudaFallbackEnv { cuda_build: true, onnx_build: true, cuda_available: false, parakeet_path: parakeet.clone(), allow_fallback: true });

    let mut cfg = quick_cfg();
    cfg.model = whisper.display().to_string();
    cfg.vad_model = vad.display().to_string();

    *ctl.fail_load_models.lock().unwrap() = vec![parakeet];
    let h = Harness::start_with_file_ctl(cfg, ctl);
    h.wait_state("error");
    let gc = h.req(r#"{"cmd":"get_config"}"#);
    assert_eq!(gc["engine"]["engine"], "Unavailable");
    assert_eq!(gc["engine"]["fallback"], false);
    assert_eq!(gc["model_ready"], false);
    assert!(gc["engine"]["reason"].as_str().unwrap().contains("mock corrupt model file"));
    h.ctl.fail_load_models.lock().unwrap().clear();
    let mut events = h.subscribe();
    assert_eq!(dictate_app(&h, &mut events, None, "Fixed."), "Fixed. ");
    let ready = h.req(r#"{"cmd":"get_config"}"#);
    assert_eq!(ready["model_ready"], true);
    assert_eq!(ready["engine"]["fallback"], true);
}
