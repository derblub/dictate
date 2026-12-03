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

//! Ein privater PipeWire-Server für Tests, die den Dauerstream des Vorlauf-Puffers gegen einen echten Server prüfen:
//! eigener `pipewire`, `wireplumber` (Profil `policy`: nur die Verknüpfung, keine Hardware) und `pipewire-pulse` in einem
//! eigenen Laufzeitordner unter dem Testordner, ohne Zugang zum D-Bus des Users. Es gibt nur virtuelle Geräte: die
//! Standardsenke `auto_null` und die Nullsenken, die der Test selbst lädt. Der Test kann darum kein echtes Mikrofon
//! berühren, auch wenn ein Server eine Quelle verschiebt oder auf die Standardquelle zurückfällt (gemessen am 03.12.2026:
//! pipewire-pulse tut beides still).
//!
//! `start` bricht ab, wenn der Server ein anderes Gerät als ein virtuelles kennt. `PULSE_SERVER` und `XDG_RUNTIME_DIR` des
//! Prozesses zeigen danach auf diesen Server (jeder libpulse-Aufruf im Test-Binary landet dort); das Test-Binary darf darum
//! nur Tests mit diesem Server enthalten.
//!
//! **Kein Test erreicht je den echten Server, auch nicht in einem parallelen Lauf** (Review PR #40, Runde 2, N1):
//! - Ein statisches Schloss ([`SERVERS`]) hält jeder [`PrivateServer`] für ihre ganze Lebenszeit; Tests im selben Binary laufen
//!   darum nacheinander, auch ohne `--test-threads=1`. Jeder Server hat eine eigene Wurzel (`pw-<pid>-<n>`).
//! - Nach dem Ende zeigt `PULSE_SERVER` auf einen toten Socket statt entfernt zu sein: libpulse fällt nur zurück (auf
//!   `$XDG_RUNTIME_DIR/pulse/native`, den echten Server), wenn die Variable fehlt. `XDG_RUNTIME_DIR` zeigt ebenfalls auf die
//!   (tote) Wurzel, nie auf den Ordner des Users.
//! - [`PrivateServer::assert_isolated`] prüft vor jedem Test-Daemon, dass die Umgebung dieses Prozesses genau auf diesen Server
//!   zeigt; `Daemon::start` verlangt dafür den Server als Argument, ein Daemon ohne Server lässt sich nicht bauen.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Höchstens ein privater Server zugleich im Prozess (die Umgebung ist prozessweit).
static SERVERS: Mutex<()> = Mutex::new(());
static COUNTER: AtomicU32 = AtomicU32::new(0);

pub struct PrivateServer {
    /// Fällt als letztes (nach `Drop::drop`): die Umgebung ist dann schon tot
    _guard: MutexGuard<'static, ()>,
    root: PathBuf,
    children: Vec<(String, Child)>,
    pub pulse: String,
}

/// Ein Aufnahme-Stream auf dem Server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceOutput {
    pub index: u64,
    /// Name der Quelle, auf der der Stream liegt
    pub source: String,
    pub pid: Option<String>,
}

impl PrivateServer {
    pub fn start() -> PrivateServer {
        PrivateServer::start_with(false)
    }

    /// Wie `start`, aber WirePlumber verschiebt keinen Stream auf eine neue Standardquelle (`linking.follow-default-target`
    /// aus): so wirkt ein Server, dessen Richtlinie Streams nicht mitnimmt oder dessen gemerktes Ziel für eine Anwendung gilt.
    pub fn start_without_follow() -> PrivateServer {
        PrivateServer::start_with(true)
    }

    fn start_with(no_follow: bool) -> PrivateServer {
        let guard = SERVERS.lock().unwrap_or_else(|e| e.into_inner());
        let root = crate::test_root::root().join(format!("pw-{}-{}", std::process::id(), COUNTER.fetch_add(1, Ordering::SeqCst)));
        // Unix-Sockets fassen 107 Zeichen; `pulse/native` kommt dazu
        assert!(root.as_os_str().len() <= 80, "test folder too long for sockets: {}", root.display());
        let _ = std::fs::remove_dir_all(&root);
        for d in ["cfg", "st", "ca", "da"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        if no_follow {
            let d = root.join("cfg/wireplumber/wireplumber.conf.d");
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("90-no-follow.conf"), "wireplumber.settings = {\n  linking.follow-default-target = false\n}\n").unwrap();
        }
        let pulse = format!("unix:{}/pulse/native", root.display());
        // Bis der Server steht, führt die Umgebung ins Leere, nie zum Server des Users
        point_at_dead_socket(&root);
        let mut server = PrivateServer { _guard: guard, root: root.clone(), children: Vec::new(), pulse: pulse.clone() };
        server.spawn("pipewire", &["pipewire"]);
        server.wait_for("pipewire", |s| s.root.join("pipewire-0").exists());
        server.spawn("wireplumber", &["wireplumber", "-p", "policy"]);
        server.spawn("pipewire-pulse", &["pipewire-pulse"]);
        server.wait_for("pipewire-pulse", |s| s.try_pactl(&["info"]).is_some());
        server.assert_virtual_only();
        std::env::set_var("PULSE_SERVER", &pulse);
        std::env::set_var("PIPEWIRE_RUNTIME_DIR", &root);
        std::env::set_var("XDG_RUNTIME_DIR", &root);
        server.assert_isolated();
        server
    }

    /// Bricht laut ab, wenn dieser Prozess etwas anderes als diesen Server erreichen würde: `PULSE_SERVER` muss auf genau
    /// diesen Server zeigen und `XDG_RUNTIME_DIR` auf seine Wurzel (der Rückfall von libpulse).
    pub fn assert_isolated(&self) {
        assert_eq!(std::env::var("PULSE_SERVER").ok().as_deref(), Some(self.pulse.as_str()), "PULSE_SERVER does not point at the private server");
        assert_eq!(std::env::var_os("XDG_RUNTIME_DIR").as_deref(), Some(self.root.as_os_str()), "XDG_RUNTIME_DIR is not the private root");
        assert!(self.root.join("pulse/native").exists(), "the private server has no socket");
    }

    fn env(&self, c: &mut Command) {
        let r = self.root.display().to_string();
        c.env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", &r)
            .env("XDG_RUNTIME_DIR", &r)
            .env("PIPEWIRE_RUNTIME_DIR", &r)
            .env("XDG_CONFIG_HOME", self.root.join("cfg"))
            .env("XDG_STATE_HOME", self.root.join("st"))
            .env("XDG_CACHE_HOME", self.root.join("ca"))
            .env("XDG_DATA_HOME", self.root.join("da"))
            // kein Zugang zum D-Bus des Users (rtkit, Gerätereservierung)
            .env("DBUS_SESSION_BUS_ADDRESS", format!("unix:path={}/no-bus", r))
            .env("DBUS_SYSTEM_BUS_ADDRESS", format!("unix:path={}/no-bus", r))
            .env("PULSE_SERVER", &self.pulse);
    }

    fn spawn(&mut self, name: &str, argv: &[&str]) {
        let mut c = Command::new(argv[0]);
        c.args(&argv[1..]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        self.env(&mut c);
        let child = c.spawn().unwrap_or_else(|e| panic!("cannot start {name}: {e} (is it installed?)"));
        self.children.push((name.to_string(), child));
    }

    fn wait_for(&self, what: &str, f: impl Fn(&PrivateServer) -> bool) {
        let t = Instant::now();
        while !f(self) {
            assert!(t.elapsed() < Duration::from_secs(15), "the private {what} did not come up");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn try_pactl(&self, args: &[&str]) -> Option<String> {
        let mut c = Command::new("pactl");
        c.args(args);
        self.env(&mut c);
        let o = c.output().ok()?;
        o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
    }

    pub fn pactl(&self, args: &[&str]) -> String {
        self.try_pactl(args).unwrap_or_else(|| panic!("pactl {args:?} failed on the private server"))
    }

    /// Der Server kennt nur virtuelle Geräte: keine Quelle und kein Knoten aus ALSA, Bluetooth oder V4L2.
    pub fn assert_virtual_only(&self) {
        assert!(self.pulse.contains("/pw-"), "not the private server: {}", self.pulse);
        let sources = self.pactl(&["list", "short", "sources"]);
        for line in sources.lines() {
            let name = line.split_whitespace().nth(1).unwrap_or("");
            assert!(name.ends_with(".monitor") || name.starts_with("dictate_"), "the private server has a real source: {line}");
            assert!(!["alsa", "bluez", "v4l2", "usb"].iter().any(|w| name.contains(w)), "hardware source on the private server: {line}");
        }
        let mut c = Command::new("pw-cli");
        c.args(["ls", "Node"]);
        self.env(&mut c);
        let nodes = String::from_utf8_lossy(&c.output().expect("pw-cli").stdout).to_string();
        for w in ["alsa", "bluez", "v4l2", "libcamera"] {
            assert!(!nodes.to_lowercase().contains(w), "the private server has a hardware node ({w}):\n{nodes}");
        }
    }

    /// Lädt eine Nullsenke mit 16 kHz mono; ihre Quelle heißt `<name>.monitor`. Liefert die Modulnummer.
    pub fn load_null_sink(&self, name: &str) -> String {
        self.pactl(&["load-module", "module-null-sink", &format!("sink_name={name}"), "rate=16000", "channels=1", "format=float32le"])
    }

    /// Legt eine virtuelle Quelle an (ein Knoten der Klasse `Audio/Source/Virtual`, 16 kHz mono). Anders als der Monitor einer
    /// Nullsenke kann sie Standardquelle sein: PipeWire wählt als Standard nur echte Quellen, und `@DEFAULT_SOURCE@` löst
    /// sich nur dann auf (gemessen am 03.12.2026).
    pub fn create_virtual_source(&self, name: &str) {
        let props = format!(
            "{{ factory.name=support.null-audio-sink node.name={name} node.description={name} media.class=Audio/Source/Virtual audio.position=[MONO] audio.rate=16000 object.linger=true }}"
        );
        let mut c = Command::new("pw-cli");
        c.args(["create-node", "adapter", &props]).stdout(Stdio::null()).stderr(Stdio::null());
        self.env(&mut c);
        assert!(c.status().expect("pw-cli").success(), "cannot create the virtual source {name}");
        self.wait_for("the virtual source", |s| s.pactl(&["list", "short", "sources"]).lines().any(|l| l.split_whitespace().nth(1) == Some(name)));
    }

    /// Entfernt eine virtuelle Quelle wie ein abgezogenes Mikrofon (`pw-cli destroy` auf den Knoten dieses Servers).
    pub fn destroy_virtual_source(&self, name: &str) {
        let sources: serde_json::Value = serde_json::from_str(&self.pactl(&["--format=json", "list", "sources"])).expect("sources json");
        let id = sources
            .as_array()
            .and_then(|a| a.iter().find(|s| s["name"] == name))
            .and_then(|s| s["properties"]["object.id"].as_str())
            .unwrap_or_else(|| panic!("no object.id for the source {name}"))
            .to_string();
        let mut c = Command::new("pw-cli");
        c.args(["destroy", &id]).stdout(Stdio::null()).stderr(Stdio::null());
        self.env(&mut c);
        assert!(c.status().expect("pw-cli").success(), "cannot destroy the virtual source {name}");
        self.wait_for("the source to disappear", |s| !s.pactl(&["list", "short", "sources"]).lines().any(|l| l.split_whitespace().nth(1) == Some(name)));
    }

    pub fn unload_module(&self, module: &str) {
        self.pactl(&["unload-module", module]);
    }

    pub fn set_default_source(&self, name: &str) {
        self.pactl(&["set-default-source", name]);
    }

    /// Alle Aufnahme-Streams des Servers (`source-outputs`) mit dem Namen ihrer Quelle.
    pub fn source_outputs(&self) -> Vec<SourceOutput> {
        let sources: serde_json::Value = serde_json::from_str(&self.pactl(&["--format=json", "list", "sources"])).expect("sources json");
        let name_of =
            |idx: u64| sources.as_array().and_then(|a| a.iter().find(|s| s["index"] == idx)).and_then(|s| s["name"].as_str()).unwrap_or("?").to_string();
        let v: serde_json::Value = serde_json::from_str(&self.pactl(&["--format=json", "list", "source-outputs"])).expect("source-outputs json");
        v.as_array()
            .map(|a| {
                a.iter()
                    .map(|o| SourceOutput {
                        index: o["index"].as_u64().unwrap_or(0),
                        source: name_of(o["source"].as_u64().unwrap_or(u64::MAX)),
                        pid: o["properties"]["application.process.id"].as_str().map(str::to_string),
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Hält den Server an bzw. setzt ihn fort (ein Server, der nicht antwortet).
    pub fn signal_pulse(&self, sig: &str) {
        if let Some((_, c)) = self.children.iter().find(|(n, _)| n == "pipewire-pulse") {
            let _ = Command::new("kill").args([&format!("-{sig}"), &c.id().to_string()]).status();
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }
}

impl Drop for PrivateServer {
    fn drop(&mut self) {
        self.signal_pulse("CONT");
        for (_, c) in self.children.iter_mut().rev() {
            let _ = Command::new("kill").args(["-TERM", &c.id().to_string()]).status();
        }
        let t = Instant::now();
        for (name, c) in self.children.iter_mut().rev() {
            loop {
                match c.try_wait() {
                    Ok(Some(_)) => break,
                    _ if t.elapsed() > Duration::from_secs(5) => {
                        let _ = c.kill();
                        let _ = c.wait();
                        eprintln!("private {name} had to be killed");
                        break;
                    }
                    _ => std::thread::sleep(Duration::from_millis(20)),
                }
            }
        }
        let _ = std::fs::remove_dir_all(&self.root);
        // nie `remove_var`: ohne `PULSE_SERVER` fiele libpulse auf den Server des Users zurück
        point_at_dead_socket(&self.root);
    }
}

/// Setzt die Umgebung auf einen Socket, den es nicht gibt (unter `root`, das es nicht mehr oder noch nicht gibt).
fn point_at_dead_socket(root: &Path) {
    let dead = root.join("dead");
    std::env::set_var("PULSE_SERVER", format!("unix:{}/native", dead.display()));
    std::env::set_var("PIPEWIRE_RUNTIME_DIR", &dead);
    std::env::set_var("XDG_RUNTIME_DIR", &dead);
}

/// Für Tests: zeigt die Umgebung dieses Prozesses auf einen toten Socket (kein Server, kein Rückfall)?
pub fn environment_is_dead() -> bool {
    let pulse = std::env::var("PULSE_SERVER").unwrap_or_default();
    let xdg = std::env::var("XDG_RUNTIME_DIR").unwrap_or_default();
    let path = pulse.strip_prefix("unix:").unwrap_or("");
    pulse.starts_with("unix:") && !Path::new(path).exists() && !Path::new(&xdg).exists()
}
