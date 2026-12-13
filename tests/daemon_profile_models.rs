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

//! E5: Per-profile speech model choice, LRU engine cache (RAM and VRAM limits), window switching without losing
//! dictations, and E3a missing/unloadable profile model handling.
mod daemon_common;

use daemon_common::*;
use dictate::config::{Config, ProfileCfg};
use dictate::daemon::{MAX_GPU_ENGINES, MAX_LOADED_ENGINES};
use dictate::protocol::{Event, State};
use serde_json::json;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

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

fn window_dictate(h: &Harness, s: &mut Sub, app: Option<&str>, finish_text: Option<&str>, stop_before_focus: bool) -> (String, String, u64) {
    *h.ctl.finish_text.lock().unwrap() = finish_text.map(str::to_string);
    let stream = UnixStream::connect(&h.sock).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut conn = BufReader::new(stream);
    writeln!(conn.get_mut(), r#"{{"cmd":"window_start"}}"#).unwrap();
    let mut line = String::new();
    conn.read_line(&mut line).unwrap();
    let reply: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["focus_pending"], true, "{reply}");

    s.until(|e| matches!(e, Event::Level { .. }));
    if stop_before_focus {
        h.cmd("stop");
        writeln!(conn.get_mut(), "{}", serde_json::to_string(&app).unwrap()).unwrap();
    } else {
        writeln!(conn.get_mut(), "{}", serde_json::to_string(&app).unwrap()).unwrap();
        std::thread::sleep(Duration::from_millis(60));
        h.cmd("stop");
    }

    let ev = s.until(|e| matches!(e, Event::Final { .. }));
    s.until_state(State::Idle);
    match ev.last().unwrap().clone() {
        Event::Final { text, raw, cancelled: false, audio_ms, .. } => (text, raw, audio_ms),
        e => panic!("unexpected {e:?}"),
    }
}

fn profile(name: &str, app: &str, model: &str) -> ProfileCfg {
    ProfileCfg { name: name.into(), match_class: vec![app.into()], capitalize_first: true, model: model.into(), ..ProfileCfg::default() }
}

/// Switching windows between a GPU global model (Whisper CUDA) and a CPU profile model (Parakeet CPU) lazy-loads on
/// first use, keeps both resident for instant switching, and never loses a dictation (even when stopping while loading
/// or during pending focus IPC).
#[test]
fn profile_model_switches_cleanly_across_windows_without_losing_dictation() {
    let ctl = Arc::new(Ctl::default());
    let global = PathBuf::from("/models/whisper-global.bin");
    let parakeet = PathBuf::from("/models/parakeet-cpu");
    *ctl.gpu_models.lock().unwrap() = Some(vec![global.clone()]);

    let mut cfg = quick_cfg();
    cfg.model = global.display().to_string();
    cfg.profiles = vec![profile("notes", "obsidian", &parakeet.display().to_string()), profile("plain", "kitty", "")];
    let h = Harness::start_with(cfg, ctl.clone());
    h.wait_state("idle");
    let mut s = h.subscribe();
    s.until_state(State::Idle);

    // Startup preloaded only the global model, not the profile's model.
    assert_eq!(*ctl.loaded_models.lock().unwrap(), vec![global.clone()]);

    // Profile without its own model uses the global model (no extra load).
    assert_eq!(dictate_app(&h, &mut s, Some("kitty"), "Global one."), "Global one. ");
    assert_eq!(ctl.loads.load(Ordering::SeqCst), 1);

    // First use of the profile with a custom model lazy-loads it, even when stop arrives during a slow load + pending focus.
    // Leave `finish_text` unset so the engine returns its actual received sample count (`Grüße samples=N`) and dropping any
    // buffered audio block fails this test.
    ctl.load_delay_ms.store(200, Ordering::SeqCst);
    let (text, raw, audio_ms) = window_dictate(&h, &mut s, Some("obsidian"), None, true);
    let sent = *ctl.sent_samples.lock().unwrap().last().unwrap();
    assert!(sent > 0, "recording must have emitted audio");
    assert_eq!(raw, format!("Grüße samples={sent}"), "all buffered audio must reach the newly loaded profile engine");
    assert_eq!(text, format!("Grüße samples={sent} "));
    assert_eq!(audio_ms, (sent as u64) / 16);
    assert_eq!(*ctl.loaded_models.lock().unwrap(), vec![global.clone(), parakeet.clone()]);
    assert_eq!(ctl.unloads.load(Ordering::SeqCst), 0, "1 GPU + 1 CPU stay resident together");

    // Switching back and forth between windows hits the cache with zero reloads.
    ctl.load_delay_ms.store(0, Ordering::SeqCst);
    let (text, _, _) = window_dictate(&h, &mut s, Some("firefox"), Some("Back to global."), false);
    assert_eq!(text, "Back to global. ");
    let (text, _, _) = window_dictate(&h, &mut s, Some("obsidian"), Some("Back to parakeet."), false);
    assert_eq!(text, "Back to parakeet. ");
    assert_eq!(ctl.loads.load(Ordering::SeqCst), 2);
    assert_eq!(ctl.unloads.load(Ordering::SeqCst), 0);
    assert_eq!(*ctl.finished_models.lock().unwrap(), vec![global.clone(), parakeet.clone(), global, parakeet]);
    assert_eq!(ctl.peak_sessions.load(Ordering::SeqCst), MAX_LOADED_ENGINES);
    assert_eq!(ctl.peak_gpu_sessions.load(Ordering::SeqCst), MAX_GPU_ENGINES);
}

/// Memory (at most 2 engines) and VRAM (at most 1 GPU engine) limits are enforced before every load.
#[test]
fn memory_and_vram_limits_evict_before_loading() {
    let ctl = Arc::new(Ctl::default());
    let gpu_a = PathBuf::from("/models/whisper-a.bin");
    let gpu_b = PathBuf::from("/models/whisper-b.bin");
    let cpu_a = PathBuf::from("/models/parakeet-a");
    let cpu_b = PathBuf::from("/models/parakeet-b");
    let cpu_c = PathBuf::from("/models/parakeet-c");
    *ctl.gpu_models.lock().unwrap() = Some(vec![gpu_a.clone(), gpu_b.clone()]);

    let mut cfg = quick_cfg();
    cfg.model = gpu_a.display().to_string();
    cfg.profiles = vec![
        profile("p_gpu_b", "app-gpu-b", &gpu_b.display().to_string()),
        profile("p_cpu_a", "app-cpu-a", &cpu_a.display().to_string()),
        profile("p_cpu_b", "app-cpu-b", &cpu_b.display().to_string()),
        profile("p_cpu_c", "app-cpu-c", &cpu_c.display().to_string()),
    ];
    let h = Harness::start_with(cfg, ctl.clone());
    h.wait_state("idle");
    let mut s = h.subscribe();
    s.until_state(State::Idle);

    // 1. Load CPU A alongside GPU A: both stay loaded (2 total, 1 GPU).
    dictate_app(&h, &mut s, Some("app-cpu-a"), "cpu a");
    assert_eq!(ctl.live_sessions.load(Ordering::SeqCst), 2);
    assert_eq!(ctl.live_gpu_sessions.load(Ordering::SeqCst), 1);

    // 2. Switch to GPU B: evicts GPU A BEFORE loading GPU B, keeping CPU A resident.
    dictate_app(&h, &mut s, Some("app-gpu-b"), "gpu b");
    assert_eq!(*ctl.unloaded_models.lock().unwrap(), vec![gpu_a.clone()]);
    assert_eq!(ctl.live_sessions.load(Ordering::SeqCst), 2);
    assert_eq!(ctl.live_gpu_sessions.load(Ordering::SeqCst), 1);

    // 3. CPU A is still cached (no reload), then CPU B evicts LRU (GPU B).
    dictate_app(&h, &mut s, Some("app-cpu-a"), "cpu a hit");
    assert_eq!(ctl.loads.load(Ordering::SeqCst), 3);
    dictate_app(&h, &mut s, Some("app-cpu-b"), "cpu b");
    assert_eq!(*ctl.unloaded_models.lock().unwrap(), vec![gpu_a, gpu_b]);
    assert_eq!(ctl.live_gpu_sessions.load(Ordering::SeqCst), 0);

    // 4. Third CPU model evicts LRU (CPU A) before loading CPU C.
    dictate_app(&h, &mut s, Some("app-cpu-c"), "cpu c");
    assert_eq!(ctl.unloaded_models.lock().unwrap().last(), Some(&cpu_a));
    assert_eq!(ctl.live_sessions.load(Ordering::SeqCst), 2);

    // Peak counts never exceeded limits at any moment (including during load).
    assert!(ctl.peak_sessions.load(Ordering::SeqCst) <= MAX_LOADED_ENGINES);
    assert!(ctl.peak_gpu_sessions.load(Ordering::SeqCst) <= MAX_GPU_ENGINES);
}

/// Missing or unloadable profile models never silently fall back to the global model: they fail that dictation with a
/// clear error naming profile and model and trigger E3a's `model_missing` path while leaving other profiles intact.
#[test]
fn missing_or_unloadable_profile_model_fails_without_fallback_and_leaves_others_working() {
    let ctl = Arc::new(Ctl::default());
    let tmp = temp_dir();
    let global = PathBuf::from("/models/whisper-global.bin");
    let missing = PathBuf::from("/models/missing-parakeet");
    let broken = tmp.join("broken.bin");
    let broken_str = broken.display().to_string();
    std::fs::write(&broken, b"corrupt").unwrap();
    *ctl.gpu_models.lock().unwrap() = Some(vec![global.clone(), broken.clone()]);
    *ctl.missing_models.lock().unwrap() = vec![missing.clone()];
    *ctl.fail_load_models.lock().unwrap() = vec![broken.clone()];

    let mut cfg = quick_cfg();
    cfg.model = global.display().to_string();
    cfg.profiles = vec![profile("mail", "thunderbird", &missing.display().to_string()), profile("chat", "signal", &broken_str)];
    let h = Harness::start_with(cfg, ctl.clone());
    h.wait_state("idle");
    let mut s = h.subscribe();
    s.until_state(State::Idle);

    // 1. Direct `start` with known app + missing profile model: synchronous E3a error naming profile and model.
    let r = h.req(r#"{"cmd":"start","app":"thunderbird"}"#);
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(r["model_missing"], true, "{r}");
    assert_eq!(r["profile"], "mail", "{r}");
    let err = r["error"].as_str().unwrap_or_default();
    assert!(err.contains("mail") && err.contains("/models/missing-parakeet") && err.contains("Settings › Model"), "{err}");
    assert_eq!(h.state(), "idle");
    assert_eq!(ctl.opens.load(Ordering::SeqCst), 0);

    // 2. `window_start` (pending focus) + missing profile model: async Error event with `model_missing: true` + cancelled Final.
    let stream = UnixStream::connect(&h.sock).unwrap();
    let mut conn = BufReader::new(stream);
    writeln!(conn.get_mut(), r#"{{"cmd":"window_start"}}"#).unwrap();
    let mut line = String::new();
    conn.read_line(&mut line).unwrap();
    writeln!(conn.get_mut(), r#""thunderbird""#).unwrap();
    let ev = s.until(|e| matches!(e, Event::Final { .. }));
    assert!(
        ev.iter().any(|e| matches!(e, Event::Error { msg, model_missing: true, profile: Some(p) } if p == "mail" && msg.contains("mail") && msg.contains("/models/missing-parakeet"))),
        "{ev:?}"
    );
    assert!(matches!(ev.last(), Some(Event::Final { cancelled: true, .. })));
    s.until_state(State::Idle);
    assert_eq!(ctl.unloads.load(Ordering::SeqCst), 0, "missing profile model check must not evict cached global model");

    // 3. Unloadable GPU profile model (`load` fails): evicts GPU global before attempting load, then returns clear error
    // naming profile and model + `model_missing: true`, no fallback.
    let r = h.req(r#"{"cmd":"start","app":"signal"}"#);
    assert_eq!(r["ok"], true, "{r}");
    let ev = s.until(|e| matches!(e, Event::Final { .. }));
    assert!(
        ev.iter().any(
            |e| matches!(e, Event::Error { msg, model_missing: true, profile: Some(p) } if p == "chat" && msg.contains("chat") && msg.contains(&broken_str))
        ),
        "{ev:?}"
    );
    assert!(matches!(ev.last(), Some(Event::Final { cancelled: true, .. })));
    s.until_state(State::Idle);
    assert_eq!(*ctl.unloaded_models.lock().unwrap(), vec![global.clone()], "GPU load attempt evicts cached GPU global first");

    // 4. Other profiles and global dictation remain completely unaffected: global reloads cleanly on the next dictation.
    assert_eq!(dictate_app(&h, &mut s, Some("firefox"), "Still works."), "Still works. ");
    assert_eq!(ctl.loads.load(Ordering::SeqCst), 2, "global reloaded once after GPU eviction");
    assert_eq!(*ctl.finished_models.lock().unwrap(), vec![global.clone()]);
    assert!(ctl.peak_gpu_sessions.load(Ordering::SeqCst) <= MAX_GPU_ENGINES);

    // 5. Retrying the same unchanged broken profile model fails immediately WITHOUT evicting the cached global engine (M2).
    let r = h.req(r#"{"cmd":"start","app":"signal"}"#);
    assert_eq!(r["ok"], true, "{r}");
    let ev = s.until(|e| matches!(e, Event::Final { .. }));
    assert!(
        ev.iter().any(
            |e| matches!(e, Event::Error { msg, model_missing: true, profile: Some(p) } if p == "chat" && msg.contains("chat") && msg.contains(&broken_str))
        ),
        "{ev:?}"
    );
    assert!(matches!(ev.last(), Some(Event::Final { cancelled: true, .. })));
    s.until_state(State::Idle);
    assert_eq!(ctl.unloads.load(Ordering::SeqCst), 1, "unchanged broken profile model must not evict global again");
    assert_eq!(ctl.live_sessions.load(Ordering::SeqCst), 1);
    assert_eq!(dictate_app(&h, &mut s, Some("firefox"), "Still cached."), "Still cached. ");
    assert_eq!(ctl.loads.load(Ordering::SeqCst), 2, "global remained cached across broken profile retry");

    // 6. Replacing the broken file on disk invalidates the remembered failure and lets the profile model load again.
    std::fs::write(&broken, b"repaired-model-bytes").unwrap();
    ctl.fail_load_models.lock().unwrap().clear();
    assert_eq!(dictate_app(&h, &mut s, Some("signal"), "Repaired."), "Repaired. ");
    assert_eq!(ctl.loads.load(Ordering::SeqCst), 3);
    assert_eq!(*ctl.finished_models.lock().unwrap(), vec![global.clone(), global, broken]);
    assert!(ctl.peak_gpu_sessions.load(Ordering::SeqCst) <= MAX_GPU_ENGINES);

    let _ = std::fs::remove_dir_all(&tmp);
}

/// Live profile changes evict removed/replaced profile models without reloading the global model, and per-model idle
/// unload drops idle engines when `idle_unload_s` elapses.
#[test]
fn live_profile_edit_evicts_unused_model_and_idle_unload_frees_cached_engines() {
    let ctl = Arc::new(Ctl::default());
    let global = PathBuf::from("/models/whisper-global.bin");
    let custom = PathBuf::from("/models/parakeet-cpu");
    *ctl.gpu_models.lock().unwrap() = Some(vec![global.clone()]);

    let mut cfg = Config { idle_unload_s: 1, model: global.display().to_string(), ..Config::default() };
    cfg.profiles = vec![profile("notes", "obsidian", &custom.display().to_string())];
    let h = Harness::start_with_file_ctl(cfg, ctl.clone());
    h.wait_state("idle");
    let mut s = h.subscribe();
    s.until_state(State::Idle);

    // Load custom profile model alongside global.
    dictate_app(&h, &mut s, Some("obsidian"), "hello");
    assert_eq!(ctl.live_sessions.load(Ordering::SeqCst), 2);

    // Removing the profile model via live `set_config` drops it without reloading global.
    let r = h.req(r#"{"cmd":"set_config","config":{"profiles":[]}}"#);
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["reload"], "live");
    h.wait_until("orphaned profile model evicted", || ctl.live_sessions.load(Ordering::SeqCst) == 1);
    assert_eq!(*ctl.unloaded_models.lock().unwrap(), vec![custom]);
    assert_eq!(ctl.loads.load(Ordering::SeqCst), 2, "global model was not reloaded");

    // Idle unload frees the remaining global model after `idle_unload_s`.
    let t = Instant::now();
    while ctl.live_sessions.load(Ordering::SeqCst) > 0 {
        assert!(t.elapsed() < Duration::from_secs(4), "global model not unloaded on idle");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(ctl.unloads.load(Ordering::SeqCst), 2);
}

/// Regression (S1): a cache hit in `Work::Begin` must reset session and counters after an aborted dictation so
/// leftover audio cannot leak into the next dictation in that profile.
#[test]
fn cache_hit_resets_session_and_counters_after_aborted_dictation() {
    let ctl = Arc::new(Ctl::default());
    let global = PathBuf::from("/models/whisper-global.bin");
    let parakeet = PathBuf::from("/models/parakeet-cpu");
    *ctl.gpu_models.lock().unwrap() = Some(vec![global.clone()]);

    let mut cfg = quick_cfg();
    cfg.model = global.display().to_string();
    cfg.profiles = vec![profile("notes", "obsidian", &parakeet.display().to_string())];
    let h = Harness::start_with_file_ctl(cfg, ctl.clone());
    h.wait_state("idle");
    let mut s = h.subscribe();
    s.until_state(State::Idle);

    // Start a profile dictation, let audio reach the profile engine, then abort it mid-dictation.
    let r = h.req(r#"{"cmd":"start","app":"obsidian"}"#);
    assert_eq!(r["ok"], true, "{r}");
    s.until(|e| matches!(e, Event::Level { .. }));
    h.cmd("cancel");
    let ev = s.until(|e| matches!(e, Event::Final { .. }));
    assert!(matches!(ev.last(), Some(Event::Final { cancelled: true, .. })));
    s.until_state(State::Idle);
    assert_eq!(ctl.sent_samples.lock().unwrap().len(), 1);
    assert!(ctl.sent_samples.lock().unwrap()[0] > 0, "first dictation must have emitted audio");

    // Second dictation in the same profile hits the cache: it must reset session and counters so only its own samples appear.
    *ctl.finish_text.lock().unwrap() = None;
    let resets_before = ctl.resets.load(Ordering::SeqCst);
    let r = h.req(r#"{"cmd":"start","app":"obsidian"}"#);
    assert_eq!(r["ok"], true, "{r}");
    s.until(|e| matches!(e, Event::Level { .. }));
    h.cmd("stop");
    let ev = s.until(|e| matches!(e, Event::Final { .. }));
    s.until_state(State::Idle);

    let sent_second = {
        let samples = ctl.sent_samples.lock().unwrap();
        assert_eq!(samples.len(), 2);
        samples[1]
    };
    assert!(sent_second > 0);
    match ev.last().unwrap().clone() {
        Event::Final { text, raw, cancelled: false, audio_ms, .. } => {
            assert_eq!(raw, format!("Grüße samples={sent_second}"), "leftover audio leaked from aborted dictation");
            assert_eq!(text, format!("Grüße samples={sent_second} "));
            assert_eq!(audio_ms, (sent_second as u64) / 16, "audio_ms must reflect only the second dictation");
        }
        e => panic!("unexpected {e:?}"),
    }
    // Cache hit in Work::Begin resets before the session starts (+1) and Finish resets after (+1).
    assert_eq!(ctl.resets.load(Ordering::SeqCst) - resets_before, 2, "cache hit in Begin must reset the session");
}

/// Regression (R2-1): a profile model load failure caused by an external/runtime issue (e.g. CUDA OOM, ONNX Runtime,
/// driver) must NOT be pinned to the file fingerprint; retrying on the unchanged file must load as soon as the cause clears.
#[test]
fn external_profile_load_failure_is_not_blocked_by_fingerprint() {
    let ctl = Arc::new(Ctl::default());
    let tmp = temp_dir();
    let global = PathBuf::from("/models/whisper-global.bin");
    let profile_gpu = tmp.join("profile-whisper.bin");
    let profile_gpu_str = profile_gpu.display().to_string();
    std::fs::write(&profile_gpu, b"valid-model-bytes").unwrap();
    *ctl.gpu_models.lock().unwrap() = Some(vec![global.clone(), profile_gpu.clone()]);
    *ctl.fail_runtime_models.lock().unwrap() = vec![profile_gpu.clone()];

    let mut cfg = quick_cfg();
    cfg.model = global.display().to_string();
    cfg.profiles = vec![profile("chat", "signal", &profile_gpu_str)];
    let h = Harness::start_with(cfg, ctl.clone());
    h.wait_state("idle");
    let mut s = h.subscribe();
    s.until_state(State::Idle);
    assert_eq!(ctl.load_attempts.load(Ordering::SeqCst), 1);

    // 1. External/runtime load failure (CUDA OOM) fails the profile dictation without pinning the unchanged file.
    let r = h.req(r#"{"cmd":"start","app":"signal"}"#);
    assert_eq!(r["ok"], true, "{r}");
    let ev = s.until(|e| matches!(e, Event::Final { .. }));
    assert!(ev.iter().any(|e| matches!(e, Event::Error { msg, profile: Some(p), .. } if p == "chat" && msg.contains("CUDA out of memory"))), "{ev:?}");
    assert!(matches!(ev.last(), Some(Event::Final { cancelled: true, .. })));
    s.until_state(State::Idle);
    assert_eq!(ctl.load_attempts.load(Ordering::SeqCst), 2);

    // 2. Transient condition clears without touching the file, config, unloading, or restarting: retry succeeds at once.
    ctl.fail_runtime_models.lock().unwrap().clear();
    assert_eq!(dictate_app(&h, &mut s, Some("signal"), "Recovered."), "Recovered. ");
    assert_eq!(ctl.load_attempts.load(Ordering::SeqCst), 3, "retry must attempt loading instead of hitting a blocked fingerprint");
    assert_eq!(*ctl.finished_models.lock().unwrap(), vec![profile_gpu]);

    let _ = std::fs::remove_dir_all(&tmp);
}

/// Regression (R2-2): on the default path (no profile models), a failed global load must run once in `Work::Load` and
/// must not run a second time in the queued `Work::Begin`.
#[test]
fn default_path_failed_global_load_runs_once() {
    let ctl = Arc::new(Ctl::default());
    ctl.model_missing.store(true, Ordering::SeqCst);

    let cfg = quick_cfg();
    let h = Harness::start_with(cfg, ctl.clone());
    h.wait_state("idle");
    let mut s = h.subscribe();
    s.until_state(State::Idle);
    assert_eq!(ctl.load_attempts.load(Ordering::SeqCst), 0);

    // Make the model appear present, but fail the load.
    ctl.model_missing.store(false, Ordering::SeqCst);
    ctl.load_fail.store(true, Ordering::SeqCst);

    // 1. Direct `start` on the default path: Load fails once, Begin does NOT reload.
    let r = h.req(r#"{"cmd":"start"}"#);
    assert_eq!(r["ok"], true, "{r}");
    let ev = s.until(|e| matches!(e, Event::Final { .. }));
    assert!(matches!(ev.last(), Some(Event::Final { cancelled: true, .. })));
    s.until_state(State::Error);
    assert_eq!(ctl.load_attempts.load(Ordering::SeqCst), 1, "failed global load must not run twice (Load + Begin)");
    assert_eq!(ev.iter().filter(|e| matches!(e, Event::Error { .. })).count(), 1, "error must be emitted once: {ev:?}");

    // 2. `window_start` on the default path: also attempts load exactly once.
    let stream = UnixStream::connect(&h.sock).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut conn = BufReader::new(stream);
    writeln!(conn.get_mut(), r#"{{"cmd":"window_start"}}"#).unwrap();
    let mut line = String::new();
    conn.read_line(&mut line).unwrap();
    let reply: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(reply["ok"], true, "{reply}");
    writeln!(conn.get_mut(), r#""kitty""#).unwrap();
    let ev = s.until(|e| matches!(e, Event::Final { .. }));
    assert!(matches!(ev.last(), Some(Event::Final { cancelled: true, .. })));
    s.until_state(State::Error);
    assert_eq!(ctl.load_attempts.load(Ordering::SeqCst), 2, "window_start failed global load must also run once");

    // 3. Once the failure clears, the next dictation loads and succeeds normally.
    ctl.load_fail.store(false, Ordering::SeqCst);
    assert_eq!(dictate_app(&h, &mut s, None, "Back online."), "Back online. ");
    assert_eq!(ctl.load_attempts.load(Ordering::SeqCst), 3);
}

/// Regression (R2-3): `Loaded(Err)` of the global model must not cancel an overlapping profile dictation whose own
/// model works (both for direct `start` with a known app and for `window_start` with pending focus).
#[test]
fn global_load_failure_does_not_cancel_working_profile_dictation() {
    let ctl = Arc::new(Ctl::default());
    let global = PathBuf::from("/models/whisper-global.bin");
    let global_bad = PathBuf::from("/models/whisper-bad.bin");
    let global_bad_2 = PathBuf::from("/models/whisper-bad-2.bin");
    let parakeet = PathBuf::from("/models/parakeet-cpu");
    *ctl.gpu_models.lock().unwrap() = Some(vec![global.clone(), global_bad.clone(), global_bad_2.clone()]);

    let mut cfg = quick_cfg();
    cfg.model = global.display().to_string();
    cfg.profiles = vec![profile("notes", "obsidian", &parakeet.display().to_string())];
    let h = Harness::start_with_file_ctl(cfg, ctl.clone());
    h.wait_state("idle");
    let mut s = h.subscribe();
    s.until_state(State::Idle);

    // 1. Direct `start` with known profile app while a failing global reload is in flight.
    *ctl.fail_load_models.lock().unwrap() = vec![global_bad.clone(), global_bad_2.clone()];
    ctl.load_delay_ms.store(120, Ordering::SeqCst);
    *ctl.finish_text.lock().unwrap() = None;
    let r = h.req(&json!({"cmd": "set_config", "config": {"model": global_bad.display().to_string()}}).to_string());
    assert_eq!(r["ok"], true, "{r}");
    let r = h.req(r#"{"cmd":"start","app":"obsidian"}"#);
    assert_eq!(r["ok"], true, "{r}");

    // Wait until the global load error arrives and the profile session is actively listening, then finish.
    let pre_ev = s.until(|e| matches!(e, Event::State { state: State::Listening }));
    assert!(
        pre_ev.iter().any(|e| matches!(
            e,
            Event::Error { msg, model_missing: false, profile: None }
                if msg.starts_with(dictate::protocol::GLOBAL_LOAD_PROFILE_ACTIVE_PREFIX) && msg.contains("cannot load model")
        )),
        "global load failure should use distinct non-blocking profile notice (51-M2): {pre_ev:?}"
    );
    s.until(|e| matches!(e, Event::Level { .. }));
    h.cmd("stop");
    let ev = s.until(|e| matches!(e, Event::Final { .. }));
    s.until_state(State::Idle);
    let sent_first = *ctl.sent_samples.lock().unwrap().last().unwrap();
    assert!(sent_first > 0);
    match ev.last().unwrap().clone() {
        Event::Final { text, raw, cancelled: false, .. } => {
            assert_eq!(raw, format!("Grüße samples={sent_first}"));
            assert_eq!(text, format!("Grüße samples={sent_first} "));
        }
        e => panic!("profile dictation must succeed despite global load error, got {e:?}"),
    }

    // 2. `window_start` (pending focus) resolving to the profile app while a failing global reload is in flight.
    let r = h.req(&json!({"cmd": "set_config", "config": {"model": global_bad_2.display().to_string()}}).to_string());
    assert_eq!(r["ok"], true, "{r}");
    let (text, raw, _) = window_dictate(&h, &mut s, Some("obsidian"), None, false);
    let sent_second = *ctl.sent_samples.lock().unwrap().last().unwrap();
    assert!(sent_second > 0);
    assert_eq!(raw, format!("Grüße samples={sent_second}"));
    assert_eq!(text, format!("Grüße samples={sent_second} "));
    assert_eq!(*ctl.finished_models.lock().unwrap(), vec![parakeet.clone(), parakeet]);
}

/// Regression (51-M3): with `window_start` (`RecModel::Pending`), if a deferred global load failure arrives and the
/// resolved profile model also fails, both the profile error and the deferred global error must be emitted.
#[test]
fn pending_global_load_error_is_emitted_when_profile_model_also_fails() {
    let ctl = Arc::new(Ctl::default());
    let global = PathBuf::from("/models/whisper-global.bin");
    let global_bad = PathBuf::from("/models/whisper-bad.bin");
    let profile_missing = PathBuf::from("/models/profile-missing.bin");
    *ctl.gpu_models.lock().unwrap() = Some(vec![global.clone(), global_bad.clone()]);

    let mut cfg = quick_cfg();
    cfg.model = global.display().to_string();
    cfg.profiles = vec![profile("notes", "obsidian", &profile_missing.display().to_string())];
    let h = Harness::start_with_file_ctl(cfg, ctl.clone());
    h.wait_state("idle");
    let mut s = h.subscribe();
    s.until_state(State::Idle);

    *ctl.fail_load_models.lock().unwrap() = vec![global_bad.clone()];
    *ctl.missing_models.lock().unwrap() = vec![profile_missing];
    ctl.load_delay_ms.store(100, Ordering::SeqCst);

    let r = h.req(&json!({"cmd": "set_config", "config": {"model": global_bad.display().to_string()}}).to_string());
    assert_eq!(r["ok"], true, "{r}");

    let stream = UnixStream::connect(&h.sock).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut conn = BufReader::new(stream);
    writeln!(conn.get_mut(), r#"{{"cmd":"window_start"}}"#).unwrap();
    let mut line = String::new();
    conn.read_line(&mut line).unwrap();
    let reply: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["focus_pending"], true, "{reply}");

    // Hold focus slightly longer than `load_delay_ms` so the global `Loaded(Err)` arrives while `RecModel::Pending`.
    std::thread::sleep(Duration::from_millis(160));
    writeln!(conn.get_mut(), r#""obsidian""#).unwrap();

    let ev = s.until(|e| matches!(e, Event::Final { .. }));
    assert!(
        ev.iter().any(|e| matches!(e, Event::Error { model_missing: true, profile: Some(p), .. } if p == "notes")),
        "profile failure must be emitted: {ev:?}"
    );
    assert!(
        ev.iter().any(|e| matches!(e, Event::Error { msg, model_missing: false, profile: None } if msg.contains("cannot load model"))),
        "deferred global load failure must also be emitted (51-M3): {ev:?}"
    );
    assert!(matches!(ev.last(), Some(Event::Final { cancelled: true, .. })));
    s.until_state(State::Error);
}

/// Regression (M1): on the default path (no profile models), a cold `window_start` must begin loading the global model
/// immediately without waiting for the focus IPC reply.
#[test]
fn cold_window_start_without_profile_models_loads_before_focus() {
    let ctl = Arc::new(Ctl::default());
    ctl.model_missing.store(true, Ordering::SeqCst);

    let mut cfg = quick_cfg();
    cfg.profiles = vec![profile("plain", "kitty", "")];
    let h = Harness::start_with(cfg, ctl.clone());
    h.wait_state("idle");
    let mut s = h.subscribe();
    s.until_state(State::Idle);
    assert_eq!(ctl.loads.load(Ordering::SeqCst), 0);

    ctl.model_missing.store(false, Ordering::SeqCst);
    let stream = UnixStream::connect(&h.sock).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut conn = BufReader::new(stream);
    let t0 = Instant::now();
    writeln!(conn.get_mut(), r#"{{"cmd":"window_start"}}"#).unwrap();
    let mut line = String::new();
    conn.read_line(&mut line).unwrap();
    let reply: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["focus_pending"], true, "{reply}");

    // Do not send the focus line yet: `Work::Load` must finish well before the 2 s focus timeout.
    h.wait_until("global model loads before focus arrives", || ctl.loads.load(Ordering::SeqCst) == 1);
    assert!(t0.elapsed() < Duration::from_millis(800), "load waited for focus reply ({:?})", t0.elapsed());

    writeln!(conn.get_mut(), r#""kitty""#).unwrap();
    s.until(|e| matches!(e, Event::Level { .. }));
    h.cmd("stop");
    let ev = s.until(|e| matches!(e, Event::Final { .. }));
    assert!(matches!(ev.last(), Some(Event::Final { cancelled: false, .. })));
    s.until_state(State::Idle);
    assert_eq!(ctl.loads.load(Ordering::SeqCst), 1, "Begin must reuse the preloaded global engine");
}
