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

//! Vorlauf-Puffer gegen einen echten Pulse-/PipeWire-Server, ohne GPU und ohne Modell (Attrappe als Engine):
//! `cargo test --release --test daemon_preroll_pulse -- --ignored --nocapture --test-threads=1`
//!
//! Eine eigene Nullsenke (`module-null-sink`) steht für das Mikrofon: der Dauerstream öffnet beim Start des Daemons, im
//! Leerlauf liegt genau ein Stream auf dem Server, der Tastendruck öffnet keinen zweiten, und die Aufnahme beginnt mit
//! dem Vorlauf. Standardquelle und -senke des Users werden weder angefasst noch gelesen außer zur Kontrolle am Ende.
//!
//! **Nicht automatisierbar (am 03.12.2026 mit PipeWire 1.6.12 gemessen, dabei hat der Test das echte Mikrofon kurz
//! berührt):** Gerät weg. Entlädt man die Senke unter dem laufenden Stream, oder nennt man beim Öffnen eine Quelle, die es
//! nicht gibt, beendet PipeWire den Stream nicht und verweigert das Öffnen nicht, sondern legt ihn auf die Standardquelle des
//! Users. Ein Test dafür liest also vom echten Mikrofon und darf nicht laufen. Für den Daemon ist das der Fall „Strom
//! lebt weiter“. Meldet ein Server doch einen Fehler, deckt der Neuöffnen-Weg `a_missing_device_is_retried_without_an_error_state`
//! in `daemon_preroll.rs` ab.

mod daemon_common;
mod pulse_common;

use daemon_common::{temp_dir, Ctl, MockBackend, Sub};
use dictate::audio::PulseSource;
use dictate::config::Config;
use dictate::daemon::{run_at_path, Deps};
use dictate::protocol::{Event, State};
use pulse_common::pactl;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Hat dieser Prozess gerade einen Aufnahme-Stream auf dem Server?
fn have_stream() -> bool {
    let json = pactl(&["--format=json", "list", "source-outputs"]);
    let v: serde_json::Value = serde_json::from_str(&json).expect("pactl json");
    let me = std::process::id().to_string();
    v.as_array().is_some_and(|a| a.iter().any(|o| o["properties"]["application.process.id"] == me.as_str()))
}

fn wait(what: &str, secs: u64, f: impl Fn() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed() < Duration::from_secs(secs), "timeout waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
#[ignore]
fn the_standing_stream_over_pulse_gives_the_lead_in() {
    let (default_source, default_sink) = (pactl(&["get-default-source"]), pactl(&["get-default-sink"]));
    let name = format!("dictate_e2e_pre_{}", std::process::id());
    let module = pactl(&["load-module", "module-null-sink", &format!("sink_name={name}"), "sink_properties=device.description=dictate-e2e-preroll"]);

    let dir = temp_dir();
    let sock = dir.join("run/control.sock");
    let ctl = Arc::new(Ctl::default());
    let deps = Deps {
        backend: Arc::new(MockBackend(ctl.clone())),
        audio: Arc::new(PulseSource),
        history: dir.join("state/history.jsonl"),
        act_ttl: dictate::actions::store::TTL,
        palette_env: None,
        diagnose: dictate::diagnose::service::DiagDeps::unavailable(),
    };
    let mut cfg = Config { source: format!("{name}.monitor"), idle_unload_s: 0, ..Config::default() };
    cfg.features.preroll = true;
    let s2 = sock.clone();
    let handle = std::thread::spawn(move || run_at_path(cfg, None, &s2, deps, false));
    wait("daemon", 5, || std::os::unix::net::UnixStream::connect(&sock).is_ok());
    let cmd = |c: &str| daemon_common::raw_cmd(&sock, c);

    wait("the always-open stream on the server", 10, have_stream);
    std::thread::sleep(Duration::from_millis(800));
    assert!(cmd("status").contains("idle"));
    let mut sub = Sub::connect(&sock);
    sub.until(|e| matches!(e, Event::State { state: State::Idle }));
    cmd("start");
    std::thread::sleep(Duration::from_millis(100));
    cmd("stop");
    let events = sub.until(|e| matches!(e, Event::Final { .. }));
    let Some(Event::Final { text, .. }) = events.last() else { panic!("{events:?}") };
    let n: usize = text.rsplit("samples=").next().unwrap().trim().parse().unwrap_or_else(|_| panic!("{text:?}"));
    assert!(n >= 8000, "{n} samples: the lead-in is missing");
    assert!(have_stream(), "the stream stays open after the dictation");

    cmd("shutdown");
    let _ = handle.join();
    wait("the stream to close with the daemon", 5, || !have_stream());
    pactl(&["unload-module", &module]);
    assert_eq!(pactl(&["get-default-source"]), default_source, "default source changed");
    assert_eq!(pactl(&["get-default-sink"]), default_sink, "default sink changed");
    let _ = std::fs::remove_dir_all(&dir);
}
