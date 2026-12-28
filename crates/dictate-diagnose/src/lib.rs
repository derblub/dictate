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

//! `dictate-diagnose`: the Linux diagnosis as a program of its own (phase 1, block 11 of `PLAN-phase-1-core-split.md`; the
//! design is `PLAN-diagnose.md`). A client (today the overlay's panel through the daemon of dictation, which forwards the
//! requests) collects selected, read-only facts about the system, reads and trims the report, and, after the user has seen
//! exactly what leaves the machine, asks the AI for causes and for further read-only checks. The socket is
//! `$XDG_RUNTIME_DIR/dictate-diagnose.sock`, the interface (JSON lines) `docs/interfaces/diagnose.md` with the example lines
//! `docs/interfaces/diagnose.jsonl`, which both sides test against; neither side links the other's types.
//!
//! - [`server`]: the socket (mode 0600, only connections of the owner's uid) and the ten `diag_*` requests.
//! - [`config`]: the sections of the configuration file of dictation that the diagnosis reads, read-only and again for
//!   every request (which file holds which key: `docs/interfaces/configuration.md`).
//! - [`service`]: the session behind the requests, held in memory only and deleted after at most 30 minutes.
//! - [`catalog`], [`probe`], [`argv`]: the probes with their parameters, validation and fixed argv templates, all as data.
//!   [`run`] runs them (deadline, limits, environment), [`probes`] resolves the parameters against the real lists, reads
//!   files and parses the output.
//! - [`profile`], [`report`]: which probes belong to a question, and the report with its budgets and the preview.
//! - [`filter`], [`pseudo`], [`identity`], [`restore`]: what is redacted and replaced by placeholders before anything is
//!   shown or sent, and the way back for the panel (prose only, never code, links, URLs or checks).
//! - [`ai`]: the prompt, the structured answer of each provider and the check of findings, evidence and suggested checks.
//!
//! **A fixed catalogue instead of commands.** Neither the model nor the user types a command. A [`Probe`] is an entry of the
//! catalogue with typed parameters (enumerations and search terms), for example
//! `{"probe":"unit_journal","unit":"docker.service","since":"1h","lines":200}`. The validation in Rust ([`parse_validated`],
//! [`Probe::validate`]) is the only barrier, whatever a request or a model says: an unknown probe, an unknown field and a
//! value out of range are errors. Parameters are resolved against the real lists on this machine and never reach an argv as
//! free text.
//!
//! **Read-only.** There are no actions that change anything; the reason for each probe is at [`probe::Probe`]. Only [`run`]
//! starts programs, and only as an [`Argv`] from the templates (also to resolve parameters: [`argv::resolution`]). The tests
//! check the templates (no forbidden word, the allowed elements of each program, fixed paths) and that there is one place.
//!
//! The one thing the program writes is `diagnose.json` in its state folder: the id of the boot the user was last asked about
//! ([`boot_hint`]); besides that it creates only the empty Docker client folder in the runtime directory ([`run`]). Reports, outputs of the probes and answers never reach a file or a log, also not with `DICTATE_DEBUG` or
//! `DICTATE_LOG=debug`.

pub mod ai;
pub mod argv;
pub mod boot_hint;
pub mod catalog;
pub use dictate_tool_config::diagnose as config;
pub mod filter;
pub mod identity;
pub mod open;
pub mod probe;
pub mod probes;
pub mod profile;
pub mod pseudo;
pub mod reply;
pub mod report;
pub mod restore;
pub mod run;
pub mod server;
pub mod service;

#[cfg(test)]
mod live_eval;
#[cfg(test)]
mod test_support;

use std::ffi::OsString;
use std::path::PathBuf;

/// Name of the program in messages and in the units (`dictate-diagnose.socket`).
pub const NAME: &str = "dictate-diagnose";

/// Name of the state folder of the program (`StateDirectory=dictate-diagnose`): `$XDG_STATE_HOME/dictate-diagnose`.
pub const STATE_DIR_NAME: &str = "dictate-diagnose";

/// The one file in the state folder ([`boot_hint::BootHintState`]).
pub const STATE_FILE: &str = "diagnose.json";

pub use argv::{expand_probe, Arg, Argv, Bindings, Command, Exec, ExpandError, Program, ResolvedUnit};
pub use catalog::{catalog_text, combined_schema, flat_schema, Group, ParamKind, ProbeSpec, Term};
pub use filter::{filter_line, filter_output, filter_outputs, FilterCounts, Filtered};
pub use probe::{parse_validated, BootOffset, ContainerRef, Days, Lines, PingTarget, Probe, ProbeError, Since, UnitRef, WindowMin};
pub use probes::{
    CollectOptions, Collector, Filter, Listed, ListedContainer, ListedUnit, Part, PingTargetCfg, ProbeContext, ProbeOutput, ProbePaths, Redaction, Status,
};
pub use profile::{failed_unit_choices, problem_containers, Plan, PlanError, PlanItem, Profile, ProfileArgs, Step, MAX_PROBLEM_CONTAINERS};
pub use pseudo::{Category, Identity, Pseudonyms};
pub use report::{
    gather_plan, gather_probes, list_failed_units, CollectError, CollectGuard, CollectLock, CollectParams, Collected, CutPolicy, Gathered, Progress, Report,
    ReportBudget, SectionView, SelectError, Session, COLLECT_BUDGET, MAX_SECTIONS, MIN_PROBE_TIME,
};
pub use run::{run, stuck_processes, Captured, Exit, Keep, ProbeEnv, Reason, RunLimits, RunResult};

/// The state folder of the program: the first entry of `$STATE_DIRECTORY` (set by systemd for `StateDirectory=`, an
/// absolute path), else `$XDG_STATE_HOME/dictate-diagnose`, else `~/.local/state/dictate-diagnose`.
pub fn state_dir() -> Option<PathBuf> {
    state_dir_from(std::env::var_os("STATE_DIRECTORY"), dirs::state_dir())
}

/// [`state_dir`] from the value of `STATE_DIRECTORY` and the state folder of the user.
pub fn state_dir_from(unit: Option<OsString>, user_state: Option<PathBuf>) -> Option<PathBuf> {
    let first = unit.and_then(|v| std::env::split_paths(&v).next()).filter(|p| p.is_absolute());
    first.or_else(|| user_state.map(|s| s.join(STATE_DIR_NAME)))
}

/// Socket of the program: `DICTATE_DIAGNOSE_SOCKET` if set, else `$XDG_RUNTIME_DIR/dictate-diagnose.sock` (the socket unit
/// `dictate-diagnose.socket` listens there). Without either there is no private place for the socket: an error, never a
/// shared directory such as `/tmp`.
pub fn socket_path() -> Result<PathBuf, String> {
    socket_path_from(std::env::var_os("DICTATE_DIAGNOSE_SOCKET"), std::env::var_os("XDG_RUNTIME_DIR"))
}

/// [`socket_path`] from the values of `DICTATE_DIAGNOSE_SOCKET` and `XDG_RUNTIME_DIR`.
pub fn socket_path_from(own: Option<OsString>, runtime_dir: Option<OsString>) -> Result<PathBuf, String> {
    if let Some(p) = own.filter(|p| !p.is_empty()) {
        return Ok(PathBuf::from(p));
    }
    match runtime_dir.map(PathBuf::from).filter(|d| d.is_absolute()) {
        Some(dir) => Ok(dir.join("dictate-diagnose.sock")),
        None => Err("XDG_RUNTIME_DIR is not set; start dictate-diagnose in the user session, or pass --socket PATH".into()),
    }
}

/// The configuration file of dictation, `~/.config/dictate/config.toml` (as `Config::default_path` of `dictate-config`).
pub fn default_config_path() -> PathBuf {
    dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("dictate/config.toml")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_socket_lies_in_the_runtime_directory_and_never_in_a_shared_one() {
        let own = Some(OsString::from("/x/own.sock"));
        let run = Some(OsString::from("/run/user/1000"));
        assert_eq!(socket_path_from(own.clone(), None).unwrap(), PathBuf::from("/x/own.sock"));
        assert_eq!(socket_path_from(own, run.clone()).unwrap(), PathBuf::from("/x/own.sock"));
        assert_eq!(socket_path_from(Some(OsString::new()), run).unwrap(), PathBuf::from("/run/user/1000/dictate-diagnose.sock"));
        assert!(socket_path_from(None, None).unwrap_err().contains("XDG_RUNTIME_DIR is not set"));
        assert!(socket_path_from(None, Some(OsString::from("relative/dir"))).is_err());
    }

    #[test]
    fn the_state_folder_is_that_of_the_unit_or_a_folder_of_its_own() {
        let user = Some(PathBuf::from("/h/.local/state"));
        assert_eq!(state_dir_from(Some("/s/dictate-diagnose:/s/b".into()), user.clone()), Some(PathBuf::from("/s/dictate-diagnose")));
        for unit in [None, Some(OsString::new()), Some(OsString::from("relative"))] {
            assert_eq!(state_dir_from(unit, user.clone()), Some(PathBuf::from("/h/.local/state/dictate-diagnose")));
        }
        assert_eq!(state_dir_from(None, None), None);
    }
}
