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

//! The three units of the programs without children (`dictate-text`, `dictate-actions`, `dictate-palette`) carry one
//! hardening, a literal list pinned here (review of block 10b-1, N1), and the palette adds exactly its own state folder
//! (F1, F4). `tests/systemd/probe.py` measures what the options do in a user manager; this test needs no user manager, so a
//! line that goes missing, is added or changes its value or its place in one of the files is found in CI.
//!
//! `dictate-diagnose` is the named deviation (block 11a): its probes are children that must see the real system, so it has no option
//! that needs a namespace. `dictate.service` had the same options while the probes ran there; since block 13a it has the file system
//! options of `dictate-ui.service` and no network, pinned here as well.

use std::collections::BTreeMap;
use std::path::PathBuf;

/// The `[Service]` lines of `systemd/<name>.service` as `(key, value)`, comments and blank lines left out.
fn service(name: &str) -> Vec<(String, String)> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("systemd").join(format!("{name}.service"));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let mut in_service = false;
    let mut out = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        if line.starts_with('[') {
            in_service = line == "[Service]";
        } else if in_service {
            let (k, v) = line.split_once('=').unwrap_or_else(|| panic!("{name}: not a key=value line: {line}"));
            out.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    out
}

/// The hardening: every `[Service]` line except how the program starts and stops (`Type`, `ExecStart`, `Restart`, `RestartSec`, `RestartMode`, the two
/// timeouts), as
/// `key=value` in the order of the file. The order counts: the two `SystemCallFilter` lines are an allow-list and a
/// deny-list on top of it only in this order, and swapped they deny nothing that matters (review of block 10b-1, N1).
fn hardening(name: &str) -> Vec<String> {
    service(name)
        .into_iter()
        .filter(|(k, _)| {
            ![
                "Type",
                "ExecStart",
                "KillMode",
                "Restart",
                "RestartSec",
                "RestartMode",
                "RestartForceExitStatus",
                "TimeoutStartSec",
                "TimeoutStopSec",
                "Environment",
            ]
            .contains(&k.as_str())
        })
        .map(|(k, v)| format!("{k}={v}"))
        .collect()
}

/// The hardening of `dictate-actions.service` (block 9), as a literal list: a change here is a decision of its own, made in
/// this test and in the three units together, never a side effect of editing one unit. Comments in the unit files stay free.
const BASELINE: &[&str] = &[
    "NoNewPrivileges=yes",
    "UMask=0077",
    "LockPersonality=yes",
    "RestrictSUIDSGID=yes",
    "SystemCallArchitectures=native",
    "ProtectSystem=strict",
    "ProtectHome=read-only",
    "PrivateTmp=yes",
    "PrivateUsers=yes",
    "PrivateDevices=yes",
    "PrivateIPC=yes",
    "RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6",
    "RestrictNamespaces=yes",
    "ProtectKernelTunables=yes",
    "ProtectKernelModules=yes",
    "ProtectKernelLogs=yes",
    "ProtectControlGroups=yes",
    "ProtectClock=yes",
    "ProtectHostname=yes",
    "ProtectProc=invisible",
    "ProcSubset=pid",
    "KeyringMode=private",
    "RestrictRealtime=yes",
    "MemoryDenyWriteExecute=yes",
    "TemporaryFileSystem=/run:ro",
    "BindReadOnlyPaths=-/run/systemd/resolve",
    "BindReadOnlyPaths=-/run/NetworkManager",
    "BindReadOnlyPaths=-/run/resolvconf",
    "BindReadOnlyPaths=-/run/avahi-daemon",
    "BindReadOnlyPaths=-/run/media",
    "InaccessiblePaths=-%t",
    "InaccessiblePaths=-/dev/uinput",
    "InaccessiblePaths=-/dev/input",
    "InaccessiblePaths=-%S/dictate",
    "TasksMax=128",
    "MemoryMax=256M",
    "LimitCORE=0",
    "CapabilityBoundingSet=",
    "SystemCallFilter=@system-service",
    "SystemCallFilter=~@privileged @resources",
    "SystemCallErrorNumber=EPERM",
];

fn baseline() -> Vec<String> {
    BASELINE.iter().map(|l| l.to_string()).collect()
}

#[test]
fn text_and_actions_carry_the_literal_baseline_in_order() {
    assert_eq!(hardening("dictate-actions"), baseline());
    assert_eq!(hardening("dictate-text"), baseline());
}

#[test]
fn the_programs_hide_the_state_folder_of_the_daemon() {
    for unit in ["dictate-text", "dictate-actions", "dictate-palette"] {
        assert!(hardening(unit).contains(&"InaccessiblePaths=-%S/dictate".to_string()), "{unit}");
    }
}

/// The palette is the baseline with its own state folder right after `MemoryDenyWriteExecute`, nothing else.
#[test]
fn the_palette_is_the_baseline_plus_its_own_state_folder() {
    let mut expected = baseline();
    let at = expected.iter().position(|l| l == "MemoryDenyWriteExecute=yes").unwrap() + 1;
    expected.splice(at..at, ["StateDirectory=dictate-palette".to_string(), "StateDirectoryMode=0700".to_string()]);
    assert_eq!(hardening("dictate-palette"), expected);
}

/// A folder that two units own gets the mode of the unit that starts last, so every owner names the same one. The daemon and the overlay
/// share `dictate`, and the daemon makes the folder of the palette for the move of an old `frecency.json`. The palette (a network
/// process) never owns the folder of the daemon.
#[test]
fn a_shared_state_folder_has_one_mode_and_the_palette_never_owns_the_daemons() {
    let mut owners: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for unit in ["dictate", "dictate-ui", "dictate-text", "dictate-actions", "dictate-palette", "dictate-diagnose", "dictate-model-download"] {
        let lines = service(unit);
        for (k, v) in &lines {
            for kind in ["State", "Cache", "Runtime", "Configuration"] {
                if *k == format!("{kind}Directory") {
                    assert!(lines.contains(&(format!("{kind}DirectoryMode"), "0700".into())), "{unit}: {k} without the mode 0700");
                }
            }
            if k == "StateDirectory" {
                for folder in v.split_whitespace() {
                    owners.entry(folder.to_string()).or_default().push(unit);
                }
            }
            if k == "RuntimeDirectory" {
                // shared with the settings window and the other unit: a stop must not remove it
                assert!(lines.contains(&("RuntimeDirectoryPreserve".into(), "yes".into())), "{unit}");
            }
        }
    }
    let expected =
        [("dictate", vec!["dictate", "dictate-ui"]), ("dictate-diagnose", vec!["dictate-diagnose"]), ("dictate-palette", vec!["dictate", "dictate-palette"])];
    assert_eq!(owners, expected.map(|(k, v)| (k.to_string(), v)).into());
}

/// The hardening of `dictate.service` (block 13a), as a literal list like [`BASELINE`]: no network, and nothing writable but its own
/// folders and the one of the models.
const DICTATION: &[&str] = &[
    "RuntimeDirectory=dictate",
    "RuntimeDirectoryMode=0700",
    "RuntimeDirectoryPreserve=yes",
    "StateDirectory=dictate dictate-palette",
    "StateDirectoryMode=0700",
    "CacheDirectory=dictate",
    "CacheDirectoryMode=0700",
    "ConfigurationDirectory=dictate",
    "ConfigurationDirectoryMode=0700",
    "ReadWritePaths=-%D/dictate/models",
    // for systemd before 256, which does not know %D
    "ReadWritePaths=-%h/.local/share/dictate/models",
    "NoNewPrivileges=yes",
    "UMask=0077",
    "LockPersonality=yes",
    "RestrictSUIDSGID=yes",
    "SystemCallArchitectures=native",
    "ProtectSystem=strict",
    "ProtectHome=read-only",
    "PrivateTmp=yes",
    "PrivateUsers=yes",
    "RestrictAddressFamilies=AF_UNIX",
    "IPAddressDeny=any",
    "TemporaryFileSystem=/run:ro",
    "BindReadOnlyPaths=%t",
    "BindReadOnlyPaths=-/run/media",
    "InaccessiblePaths=-%t/bus",
    "InaccessiblePaths=-%t/systemd",
    "InaccessiblePaths=-%t/docker.sock",
    "InaccessiblePaths=-%t/podman",
    "InaccessiblePaths=-/dev/uinput",
    "InaccessiblePaths=-/dev/input",
    "RestrictNamespaces=yes",
    "ProtectKernelTunables=yes",
    "ProtectKernelModules=yes",
    "ProtectKernelLogs=yes",
    "ProtectControlGroups=yes",
    "ProtectClock=yes",
    "ProtectHostname=yes",
    "KeyringMode=private",
    "RestrictRealtime=yes",
    "MemoryDenyWriteExecute=yes",
    "LimitCORE=0",
    "CapabilityBoundingSet=",
    "SystemCallFilter=@system-service",
    "SystemCallFilter=~@privileged @resources",
    "SystemCallErrorNumber=EPERM",
];

#[test]
fn dictation_has_no_network_and_writes_only_its_own_folders() {
    assert_eq!(hardening("dictate"), DICTATION);
    // the usual place of this cache, ~/.nv, is read-only in the unit
    assert!(service("dictate").contains(&("Environment".into(), "CUDA_CACHE_PATH=%C/dictate/nv".into())));
}

/// The overlay reads the key state for hold-to-speak from `/dev/input`, so that folder is not in its list.
#[test]
fn the_overlay_closes_what_it_does_not_use_and_keeps_the_key_state() {
    let closed: Vec<String> = hardening("dictate-ui").into_iter().filter(|l| l.starts_with("InaccessiblePaths=")).collect();
    let expected = ["-%t/docker.sock", "-%t/podman", "-/dev/uinput"];
    assert_eq!(closed, expected.map(|p| format!("InaccessiblePaths={p}")));
}

/// A panel that waits for the end of a Replace outlives a crash of the overlay: it holds the text. No other program of dictate
/// starts one that should.
#[test]
fn only_the_panels_outlive_their_program() {
    for unit in ["dictate", "dictate-ui", "dictate-text", "dictate-actions", "dictate-palette", "dictate-diagnose", "dictate-model-download"] {
        let mode = service(unit).into_iter().find(|(k, _)| k == "KillMode").map(|(_, v)| v);
        assert_eq!(mode.as_deref(), (unit == "dictate-ui").then_some("process"), "{unit}");
    }
}

/// Every unit but the one of the diagnosis starts from an empty `/run` and names what it needs there. `%t` is never bound writable: only
/// `RuntimeDirectory=` is.
#[test]
fn every_unit_names_what_it_needs_in_run() {
    let resolver = ["-/run/systemd/resolve", "-/run/NetworkManager", "-/run/resolvconf"];
    let tools = [resolver.as_slice(), &["-/run/avahi-daemon", "-/run/media"]].concat();
    for (unit, expected) in [
        ("dictate", vec!["%t", "-/run/media"]),
        ("dictate-ui", vec!["%t", "/run/dbus", "/run/systemd/system"]),
        ("dictate-text", tools.clone()),
        ("dictate-actions", tools.clone()),
        ("dictate-palette", tools),
        ("dictate-model-download", resolver.to_vec()),
    ] {
        let lines = service(unit);
        assert_eq!(lines.iter().filter(|(k, v)| k == "TemporaryFileSystem" && v == "/run:ro").count(), 1, "{unit}");
        let bound: Vec<&str> =
            lines.iter().filter(|(k, _)| k.starts_with("Bind")).map(|(_, v)| v.as_str()).filter(|v| !v.contains("%h") && !v.contains("%D")).collect();
        assert_eq!(bound, expected, "{unit}");
        assert!(!lines.iter().any(|(k, v)| k == "BindPaths" && (v.contains("/run") || v.contains("%t"))), "{unit}");
    }
}

/// Every option of `dictate-ui.service` holds for the daemon as well, but for the folders that a unit writes and what it needs in `/run`.
#[test]
fn dictation_is_hardened_at_least_as_the_overlay() {
    let dictation = hardening("dictate");
    for line in hardening("dictate-ui").iter().filter(|l| !l.contains("Directory") && !l.starts_with("Bind")) {
        assert!(dictation.contains(line), "{line}");
    }
}

/// The hardening of `dictate-diagnose.service`, as a literal list: what `dictate.service` had while the probes ran there (until block 11a),
/// two wide limits that count the probes too (measured, `docs/systemd-hardening.md`; far above the 28 MiB and 12 tasks of the
/// largest probe), and its own state folder. Every change here changes the rights of the probes and needs
/// `tests/systemd/programs.py` before and after.
const DIAGNOSIS: &[&str] = &[
    "NoNewPrivileges=yes",
    "UMask=0077",
    "LockPersonality=yes",
    "RestrictSUIDSGID=yes",
    "SystemCallArchitectures=native",
    "RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6 AF_NETLINK",
    "RestrictNamespaces=yes",
    "KeyringMode=private",
    "RestrictRealtime=yes",
    "SystemCallFilter=@system-service",
    "SystemCallFilter=~@privileged @resources",
    "SystemCallFilter=capset setuid setpriority ioprio_set",
    "SystemCallErrorNumber=EPERM",
    "MemoryDenyWriteExecute=yes",
    "LimitCORE=0",
    "TasksMax=512",
    "MemoryMax=1G",
    "StateDirectory=dictate-diagnose",
    "StateDirectoryMode=0700",
];

#[test]
fn the_diagnosis_carries_its_own_literal_list() {
    assert_eq!(hardening("dictate-diagnose"), DIAGNOSIS);
}

/// The `[Unit]` lines of `systemd/<name>.service`.
fn unit_section(name: &str) -> Vec<String> {
    let text = std::fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("systemd/{name}.service"))).unwrap();
    let lines = text.lines().skip_while(|l| *l != "[Unit]").skip(1).take_while(|l| !l.starts_with('['));
    lines.filter(|l| !l.is_empty() && !l.starts_with('#')).map(String::from).collect()
}

/// The download of the fp32 encoder (block 11c) carries the baseline with these differences: an empty home and runtime directory
/// with one writable folder instead of a readable home, fewer tasks, and neither `ProcSubset=pid` nor `MemoryMax=`, which
/// would tell the program that the system has too little memory for fp32.
#[test]
fn the_model_download_is_the_baseline_without_a_home_directory() {
    let mut expected = baseline();
    expected.retain(|l| {
        ![
            "ProcSubset=pid",
            "MemoryMax=256M",
            "InaccessiblePaths=-%t",
            "InaccessiblePaths=-%S/dictate",
            // no key file on a drive, and no server with a name in .local
            "BindReadOnlyPaths=-/run/media",
            "BindReadOnlyPaths=-/run/avahi-daemon",
        ]
        .contains(&l.as_str())
    });
    let at = expected.iter().position(|l| l == "ProtectHome=read-only").unwrap();
    expected.splice(
        at..=at,
        [
            "ProtectHome=tmpfs",
            "BindReadOnlyPaths=-%h/.cargo/bin/dictate-model-download",
            "BindPaths=-%D/dictate/models",
            // for systemd before 256, which does not know %D
            "BindPaths=-%h/.local/share/dictate/models",
        ]
        .map(String::from),
    );
    let at = expected.iter().position(|l| l == "TasksMax=128").unwrap();
    expected[at] = "TasksMax=32".into();
    assert_eq!(hardening("dictate-model-download"), expected);
}

/// `Wants=` without an order: a missing, failing or endless download never delays dictation and never takes it down.
/// `tests/systemd/restart_loop.py` and `tests/systemd/model_download.py` show it. The program gets no argument, so nothing outside it says what to download.
#[test]
fn dictation_pulls_the_model_download_in_and_never_waits_for_it() {
    let dictation = unit_section("dictate");
    let named: Vec<&String> = dictation.iter().filter(|l| l.contains("model-download")).collect();
    assert_eq!(named, ["Wants=dictate-model-download.service"]);
    let deps: Vec<String> = unit_section("dictate-model-download").into_iter().filter(|l| !l.starts_with("Description=")).collect();
    assert_eq!(deps, ["PartOf=dictate.service"]);
    let start: Vec<String> = service("dictate-model-download").into_iter().take(6).map(|(k, v)| format!("{k}={v}")).collect();
    // the wait is longer than the 15 minutes of `RETRY_DELAY`, and no `Restart=`: only the exit status 75 leads to a retry
    assert_eq!(
        start,
        [
            "Type=oneshot",
            "ExecStart=%h/.cargo/bin/dictate-model-download",
            "TimeoutStartSec=infinity",
            "TimeoutStopSec=15",
            "RestartForceExitStatus=75",
            "RestartSec=16min"
        ]
    );
    assert!(!service("dictate-model-download").iter().any(|(k, _)| k == "Restart"));
    let text = std::fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("systemd/dictate-model-download.service")).unwrap();
    assert!(!text.contains("[Install]"), "dictate.service pulls it in, nobody enables it");
}

/// The diagnosis stops and restarts with dictation, so a report never outlives it (security review of PR 111); it does not
/// pull dictation in, and dictation does not need it.
#[test]
fn the_diagnosis_is_part_of_dictation() {
    let unit = unit_section("dictate-diagnose");
    let deps: Vec<&String> = unit.iter().filter(|l| ["PartOf=", "Requires=", "Wants=", "BindsTo=", "Requisite="].iter().any(|k| l.starts_with(k))).collect();
    assert_eq!(deps, ["Requires=dictate-diagnose.socket", "PartOf=dictate.service"]);
}

/// Without `RestartMode=direct` every automatic restart of a crashing daemon would end the diagnosis through `PartOf=`, just
/// when it is needed (review of PR 112). `tests/systemd/restart_loop.py` shows both in a user manager of its own.
#[test]
fn a_crash_loop_of_dictation_leaves_the_diagnosis_alone() {
    let start: Vec<String> = service("dictate").into_iter().filter(|(k, _)| k.starts_with("Restart")).map(|(k, v)| format!("{k}={v}")).collect();
    assert_eq!(start, ["Restart=on-failure", "RestartSec=2", "RestartMode=direct"]);
}

/// In a user manager each of these puts the unit into a mount or user namespace: `findmnt` and `lsblk` then report another
/// system and `ss` loses the names of the processes (docs/systemd-hardening.md).
#[test]
fn the_diagnosis_has_no_option_that_needs_a_namespace() {
    const NAMESPACE: &[&str] = &[
        "ProtectSystem",
        "ProtectHome",
        "PrivateTmp",
        "PrivateUsers",
        "PrivateDevices",
        "PrivateIPC",
        "PrivateNetwork",
        "PrivateMounts",
        "PrivatePIDs",
        "ProtectKernelTunables",
        "ProtectKernelModules",
        "ProtectKernelLogs",
        "ProtectControlGroups",
        "ProtectClock",
        "ProtectHostname",
        "ProtectProc",
        "ProcSubset",
        "InaccessiblePaths",
        "ReadOnlyPaths",
        "ReadWritePaths",
        "BindPaths",
        "BindReadOnlyPaths",
        "TemporaryFileSystem",
        "CapabilityBoundingSet",
        "RootDirectory",
    ];
    let found: Vec<_> = service("dictate-diagnose").into_iter().filter(|(k, _)| NAMESPACE.contains(&k.as_str())).collect();
    assert!(found.is_empty(), "{found:?}");
}

/// The socket is private from the moment it exists, and its unit starts the service of the same name.
#[test]
fn the_socket_of_the_diagnosis_is_private() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("systemd/dictate-diagnose.socket");
    let text = std::fs::read_to_string(path).unwrap();
    let lines = text.lines().filter(|l| !l.is_empty() && !l.starts_with('#'));
    let socket: Vec<&str> = lines.skip_while(|l| *l != "[Socket]").skip(1).take_while(|l| !l.starts_with('[')).collect();
    assert_eq!(socket, ["ListenStream=%t/dictate-diagnose.sock", "SocketMode=0600", "Accept=no"]);
}
