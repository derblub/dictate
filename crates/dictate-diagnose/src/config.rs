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

//! The sections of the configuration file of dictation that the diagnosis reads, read-only and again for every request
//! (plan section 2.4: until block 12 every section has one writer, the daemon, and a change made in the settings window
//! applies at once): `[diagnose]` and `[ai]` through [`dictate_ai::ai_from_value`], the reader that the other tools use too.
//!
//! The types are this program's own, so it does not link the configuration of dictation. Defaults, bounds, messages and the
//! table of the profiles are those of `dictate-config`; a test of the root package (`tests/diagnose_config_agreement.rs`)
//! reads sample files with both and compares the result. The other sections of the file are not read. Errors name the
//! field; they never quote a key, an endpoint or a value of the wrong type.

use dictate_ai::AiCfg;
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// Default of `diagnose.temp_log_dir`: empty, no temperature log (the probe `temps_tail` reports "not set up")
pub const DEFAULT_TEMP_LOG_DIR: &str = "";
/// Default model on a Claude server: a report of up to 192 KiB with causes and evidence needs more than the default model
/// of dictation
pub const ANTHROPIC_DEFAULT_MODEL: &str = "claude-sonnet-5-5";
/// Default and range of `diagnose.timeout_ms`
pub const DEFAULT_TIMEOUT_MS: u64 = 90_000;
pub const TIMEOUT_RANGE: (u64, u64) = (5_000, 300_000);
/// Default and range of `diagnose.report_kib` (the numbers of [`super::report::ReportBudget`])
pub const DEFAULT_REPORT_KIB: usize = 48;
pub const REPORT_KIB_RANGE: (usize, usize) = (8, 192);
/// Default and range of `diagnose.rounds`
pub const DEFAULT_ROUNDS: u32 = 3;
pub const ROUNDS_RANGE: (u32, u32) = (1, 5);
/// At most this many `diagnose.ping_targets`
pub const MAX_PING_TARGETS: usize = 16;
/// Longest name of a ping target (as the search term `PingTarget` of the probe `net_reach`)
pub const PING_NAME_MAX: usize = 64;

/// A profile as settings window, panel and prompt name it: name on the wire, heading and description.
pub struct ProfileInfo {
    pub name: &'static str,
    pub label: &'static str,
    pub description: &'static str,
}

/// The profiles in the order of [`super::Profile::ALL`].
pub const PROFILES: [ProfileInfo; 6] = [
    ProfileInfo {
        name: "last_crash",
        label: "Last crash",
        description: "What the previous boot left behind: end of its journal, kernel errors, crash dump, temperature log, package changes",
    },
    ProfileInfo { name: "now", label: "Now", description: "Failed units, kernel warnings, memory, load, disks and temperatures right now" },
    ProfileInfo { name: "unit", label: "Unit", description: "State and journal of one unit" },
    ProfileInfo { name: "docker", label: "Docker", description: "Containers and why the ones that are not running stopped" },
    ProfileInfo { name: "network", label: "Network", description: "Interfaces, DNS, listening sockets, Tailscale and network mounts" },
    ProfileInfo { name: "heat", label: "Heat", description: "Temperatures, GPU, load and the heaviest processes" },
];

/// What the diagnosis reads of the configuration file.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Config {
    pub diagnose: DiagnoseCfg,
    pub ai: AiCfg,
}

/// A target of the probe `net_reach`: the name under which the model and the panel know it, and the address that is pinged.
/// Only targets of this list are ever pinged. **The name goes unchanged into the system prompt** (the address never does):
/// the user chose it for this purpose, and the settings window says so next to the field.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PingTargetEntry {
    pub name: String,
    pub address: String,
}

impl PingTargetEntry {
    /// Checks the name by the rule of the probe's search term (`Term::Target`): first a letter or digit, then letters,
    /// digits and `_ . : -`, at most [`PING_NAME_MAX`] characters. A test in `service.rs` keeps the two rules equal.
    pub fn check_name(name: &str) -> Result<(), String> {
        let len = name.chars().count();
        if len == 0 {
            return Err("must not be empty".into());
        }
        if len > PING_NAME_MAX {
            return Err(format!("must be at most {PING_NAME_MAX} characters, got {len}"));
        }
        if !name.starts_with(|c: char| c.is_ascii_alphanumeric()) {
            return Err("must start with a letter or digit".into());
        }
        if let Some(c) = name.chars().find(|c| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | ':' | '-'))) {
            return Err(format!("may only contain letters, digits and _ . : -, found {c:?}"));
        }
        Ok(())
    }

    /// Checks the address: an IPv4 or IPv6 address, or a host name after RFC 1123 (labels of letters, digits and `-`, 1 to
    /// 63 characters each, no `-` at an edge, at most 253 in total). None of them can start with `-`, so `ping` never
    /// reads one as an option.
    pub fn check_address(address: &str) -> Result<(), String> {
        if address.parse::<std::net::IpAddr>().is_ok() {
            return Ok(());
        }
        let host = address.strip_suffix('.').unwrap_or(address);
        if host.is_empty() {
            return Err("must not be empty".into());
        }
        if host.len() > 253 {
            return Err(format!("must be at most 253 characters, got {}", host.len()));
        }
        for label in host.split('.') {
            let ok = (1..=63).contains(&label.len())
                && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                && !label.starts_with('-')
                && !label.ends_with('-');
            if !ok {
                return Err(format!("must be an IP address or a host name (letters, digits and -, dot-separated), got \"{address}\""));
            }
        }
        Ok(())
    }
}

/// The section `[diagnose]`, as `DiagnoseCfg` of `dictate-config`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DiagnoseCfg {
    /// Off = every `diag_*` request is refused with [`super::service::DISABLED`]; nothing is collected
    pub enabled: bool,
    /// Model for the report; empty = [`DiagnoseCfg::model_for`]. Server, provider and key come from `[ai]`
    pub model: String,
    /// Time limit of one round with the model in milliseconds ([`TIMEOUT_RANGE`])
    pub timeout_ms: u64,
    /// Size of the report for the model in KiB ([`REPORT_KIB_RANGE`])
    pub report_kib: usize,
    /// Rounds with the model per session ([`ROUNDS_RANGE`])
    pub rounds: u32,
    /// Folder with the CSV files of a temperature logger (absolute or with `~/`, without `..`); empty = none
    pub temp_log_dir: String,
    /// The allowed targets of `net_reach`; empty = none (the probe says so)
    pub ping_targets: Vec<PingTargetEntry>,
    /// Replace personal data (user, host, addresses, SSIDs, paths) in the report by placeholders
    pub pseudonymize: bool,
    /// Show one hint after an unclean end of the previous boot
    pub boot_hint: bool,
}

impl Default for DiagnoseCfg {
    fn default() -> Self {
        DiagnoseCfg {
            enabled: false,
            model: String::new(),
            timeout_ms: DEFAULT_TIMEOUT_MS,
            report_kib: DEFAULT_REPORT_KIB,
            rounds: DEFAULT_ROUNDS,
            temp_log_dir: DEFAULT_TEMP_LOG_DIR.to_string(),
            ping_targets: Vec::new(),
            pseudonymize: true,
            boot_hint: true,
        }
    }
}

impl DiagnoseCfg {
    /// The model of the diagnosis: `diagnose.model`; empty = [`ANTHROPIC_DEFAULT_MODEL`] on a server whose default is the
    /// Claude model of dictation, else [`AiCfg::effective_model`]. Empty means "default" and follows a change of the server:
    /// a fixed Claude model would go to the wrong server after a change to Ollama.
    pub fn model_for<'a>(&'a self, ai: &'a AiCfg) -> &'a str {
        match self.model.trim() {
            "" if ai.default_model() == dictate_ai::ANTHROPIC_DEFAULT_MODEL => ANTHROPIC_DEFAULT_MODEL,
            "" => ai.effective_model(),
            m => m,
        }
    }

    /// Checks the name of target `i`: its form, and that no target before it has the same name (ignoring case).
    pub fn check_ping_target_name(&self, i: usize) -> Result<(), String> {
        let name = &self.ping_targets[i].name;
        PingTargetEntry::check_name(name)?;
        if self.ping_targets[..i].iter().any(|o| o.name.eq_ignore_ascii_case(name)) {
            return Err(format!("duplicate target name \"{name}\""));
        }
        Ok(())
    }

    /// Checks target `i`, the name first. `Err` is the field (`name` or `address`) and the message without the field name.
    pub fn check_ping_target(&self, i: usize) -> Result<(), (&'static str, String)> {
        self.check_ping_target_name(i).map_err(|m| ("name", m))?;
        PingTargetEntry::check_address(&self.ping_targets[i].address).map_err(|m| ("address", m))
    }

    /// The folder of the temperature logger as a path (`~` resolved); `None` when there is none.
    pub fn temp_log_path(&self) -> Option<PathBuf> {
        let dir = self.temp_log_dir.trim();
        (!dir.is_empty()).then(|| expand_tilde(dir))
    }

    /// Checks `temp_log_dir`: empty (no logger), or without control characters, absolute or with `~/`, without `..` (the
    /// probes read only below one fixed folder).
    pub fn check_temp_log_dir(dir: &str) -> Result<(), String> {
        if dir.trim().is_empty() {
            return Ok(());
        }
        if dir.chars().any(char::is_control) {
            return Err("must not contain control characters".into());
        }
        if !(dir.starts_with('/') || dir == "~" || dir.starts_with("~/")) {
            return Err(format!("must be an absolute path or start with ~/, got \"{dir}\""));
        }
        if Path::new(dir).components().any(|c| matches!(c, std::path::Component::ParentDir)) {
            return Err("must not contain ..".into());
        }
        Ok(())
    }
}

/// `~` and `~/…` resolved against the home directory (as `expand_tilde` of `dictate-models`).
pub fn expand_tilde(p: &str) -> PathBuf {
    if p == "~" {
        return dirs::home_dir().unwrap_or_else(|| PathBuf::from(p));
    }
    if let Some(rest) = p.strip_prefix("~/") {
        if let Some(h) = dirs::home_dir() {
            return h.join(rest);
        }
    }
    PathBuf::from(p)
}

impl Config {
    /// Reads `path`. A missing file gives the defaults, as the daemon does with a missing file. Errors name the file
    /// and the field.
    pub fn load(path: &Path) -> Result<Config, String> {
        let text = match std::fs::read_to_string(path) {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Config::default()),
            Err(e) => return Err(format!("reading {}: {e}", path.display())),
        };
        Config::from_toml(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// [`Config::load`] on the text of a file.
    pub fn from_toml(text: &str) -> Result<Config, String> {
        // `message()` instead of `Display`: the latter quotes the line of the file
        let doc: toml::Table = toml::from_str(text).map_err(|e| format!("not a valid TOML file ({})", e.message().trim()))?;
        let section = |key: &str| doc.get(key).map(serde_json::to_value).transpose().map_err(|e| format!("{key}: {e}"));
        // the order of dictation: the types of the section first, then the checks, `[ai]` before `[diagnose]`
        let diagnose = typed("diagnose", section("diagnose")?)?;
        let c = Config { diagnose, ai: dictate_ai::ai_from_value(section("ai")?)? };
        c.check()?;
        Ok(c)
    }

    /// The checks of `Config::validate` in `dictate-config` for `[diagnose]`, with the same field paths and messages.
    pub fn check(&self) -> Result<(), String> {
        fn range<T: PartialOrd + std::fmt::Display>(field: &str, v: T, (lo, hi): (T, T)) -> Result<(), String> {
            if v < lo || v > hi {
                return Err(format!("{field}: must be between {lo} and {hi}, got {v}"));
            }
            Ok(())
        }
        let d = &self.diagnose;
        if d.model.chars().any(char::is_control) {
            return Err("diagnose.model: must not contain control characters".into());
        }
        range("diagnose.timeout_ms", d.timeout_ms, TIMEOUT_RANGE)?;
        range("diagnose.report_kib", d.report_kib, REPORT_KIB_RANGE)?;
        range("diagnose.rounds", d.rounds, ROUNDS_RANGE)?;
        DiagnoseCfg::check_temp_log_dir(&d.temp_log_dir).map_err(|m| format!("diagnose.temp_log_dir: {m}"))?;
        if d.ping_targets.len() > MAX_PING_TARGETS {
            return Err(format!("diagnose.ping_targets: at most {MAX_PING_TARGETS} targets, got {}", d.ping_targets.len()));
        }
        for i in 0..d.ping_targets.len() {
            d.check_ping_target(i).map_err(|(field, m)| format!("diagnose.ping_targets[{i}].{field}: {m}"))?;
        }
        Ok(())
    }
}

/// A section as type `T` (its defaults when the file has none). The error of serde quotes a value of the wrong type
/// (`invalid type: string "...", expected u64`): an unknown key keeps its name, any other error names only the section.
fn typed<T: DeserializeOwned + Default>(name: &str, v: Option<Value>) -> Result<T, String> {
    let Some(v) = v else { return Ok(T::default()) };
    if !v.is_object() {
        return Err(format!("{name}: must be a table"));
    }
    serde_json::from_value(v).map_err(|e| {
        let msg = e.to_string();
        match msg.strip_prefix("unknown field `").and_then(|rest| rest.split_once('`')) {
            Some((key, _)) if key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') => format!("{name}: unknown field `{key}`"),
            _ => format!("{name}: a key has a value of the wrong type (see the settings window or the README for the keys of [{name}])"),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_file_and_missing_sections_give_the_defaults() {
        assert_eq!(Config::load(Path::new("/nonexistent/dictate/config.toml")).unwrap(), Config::default());
        assert_eq!(Config::from_toml("threads = 8\n[overlay]\nmax_width = 800\n").unwrap(), Config::default());
        let d = Config::default().diagnose;
        assert!(!d.enabled && d.pseudonymize && d.boot_hint && d.ping_targets.is_empty());
    }

    #[test]
    fn errors_name_the_field_and_never_quote_a_value() {
        for (toml, want) in [
            ("[diagnose]\nbogus = 1", "diagnose: unknown field `bogus`"),
            ("[diagnose]\nrounds = \"PRIVATE\"", "diagnose: a key has a value of the wrong type"),
            ("[diagnose]\nrounds = 6", "diagnose.rounds: must be between 1 and 5, got 6"),
            ("[diagnose]\ntemp_log_dir = \"/a/../b\"", "diagnose.temp_log_dir: "),
            ("[diagnose]\nping_targets = [{name = \"nas\", address = \"-c1\"}]", "diagnose.ping_targets[0].address: "),
            ("diagnose = 1", "diagnose: must be a table"),
            ("[ai]\nendpoint = 5 # PRIVATE", "ai"),
            ("PRIVATE = = 1", "not a valid TOML file ("),
        ] {
            let e = Config::from_toml(toml).unwrap_err();
            assert!(e.starts_with(want) && !e.contains("PRIVATE"), "{toml}: {e}");
        }
    }
}
