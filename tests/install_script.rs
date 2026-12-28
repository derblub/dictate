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

//! `scripts/install.sh` installs the sixteen programs with one feature set. `dictate`, `dictate-settings`
//! and `dictate-model-download` must always get the same features (they read the model catalogue that `cuda` and `onnx` shape), and `dictate-ui`, `dictate-hotkey`,
//! `dictate-text` and `dictate-actions` get none. The test runs the script with `--dry-run`, which only prints the commands.

use std::process::Command;

fn dry_run(args: &[&str]) -> Vec<String> {
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/install.sh");
    let out = Command::new("bash").arg(script).args(args).arg("--dry-run").output().expect("bash runs");
    assert!(out.status.success(), "install.sh failed: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap().lines().map(|l| l.split_whitespace().collect::<Vec<_>>().join(" ")).collect()
}

fn pick<'a>(lines: &'a [String], dir: &str) -> &'a str {
    let one: Vec<&String> = lines.iter().filter(|l| l.split(' ').any(|w| w == dir)).collect();
    assert_eq!(one.len(), 1, "exactly one command for {dir} in {lines:?}");
    one[0]
}

#[test]
fn the_cuda_variant_installs_sixteen_packages_with_the_default_features() {
    let lines = dry_run(&["--cuda"]);
    assert_eq!(lines.len(), 16, "{lines:?}");
    assert_eq!(dry_run(&[]), lines, "cuda is the default");
    for dir in [
        ".",
        "crates/dictate-ui",
        "crates/dictate-hotkey",
        "crates/dictate-settings",
        "crates/dictate-text",
        "crates/dictate-text-settings",
        "crates/dictate-actions",
        "crates/dictate-actions-settings",
        "crates/dictate-actions-panel",
        "crates/dictate-palette",
        "crates/dictate-palette-settings",
        "crates/dictate-palette-panel",
        "crates/dictate-diagnose",
        "crates/dictate-diagnose-settings",
        "crates/dictate-diagnose-panel",
        "crates/dictate-model-download",
    ] {
        assert_eq!(pick(&lines, dir), format!("cargo install --path {dir} --locked"));
    }
}

#[test]
fn the_cpu_variant_gives_the_three_readers_of_the_catalogue_the_same_features() {
    let lines = dry_run(&["--cpu"]);
    assert_eq!(lines.len(), 16, "{lines:?}");
    let features = "--no-default-features --features onnx";
    assert_eq!(pick(&lines, "."), format!("cargo install --path . --locked {features}"));
    assert_eq!(pick(&lines, "crates/dictate-settings"), format!("cargo install --path crates/dictate-settings --locked {features}"));
    assert_eq!(pick(&lines, "crates/dictate-model-download"), format!("cargo install --path crates/dictate-model-download --locked {features}"));
    assert_eq!(pick(&lines, "crates/dictate-ui"), "cargo install --path crates/dictate-ui --locked");
    assert_eq!(pick(&lines, "crates/dictate-hotkey"), "cargo install --path crates/dictate-hotkey --locked");
    assert_eq!(pick(&lines, "crates/dictate-text"), "cargo install --path crates/dictate-text --locked");
    assert_eq!(pick(&lines, "crates/dictate-text-settings"), "cargo install --path crates/dictate-text-settings --locked");
    assert_eq!(pick(&lines, "crates/dictate-actions"), "cargo install --path crates/dictate-actions --locked");
    assert_eq!(pick(&lines, "crates/dictate-actions-settings"), "cargo install --path crates/dictate-actions-settings --locked");
    assert_eq!(pick(&lines, "crates/dictate-palette"), "cargo install --path crates/dictate-palette --locked");
    assert_eq!(pick(&lines, "crates/dictate-palette-settings"), "cargo install --path crates/dictate-palette-settings --locked");
    assert_eq!(pick(&lines, "crates/dictate-palette-panel"), "cargo install --path crates/dictate-palette-panel --locked");
    assert_eq!(pick(&lines, "crates/dictate-diagnose"), "cargo install --path crates/dictate-diagnose --locked");
    assert_eq!(pick(&lines, "crates/dictate-diagnose-settings"), "cargo install --path crates/dictate-diagnose-settings --locked");
    assert_eq!(pick(&lines, "crates/dictate-diagnose-panel"), "cargo install --path crates/dictate-diagnose-panel --locked");
}

#[test]
fn the_cuda_variant_with_onnx_gives_the_three_readers_of_the_catalogue_the_same_features() {
    let lines = dry_run(&["--cuda", "--onnx"]);
    assert_eq!(lines.len(), 16, "{lines:?}");
    assert_eq!(pick(&lines, "."), "cargo install --path . --locked --features onnx");
    assert_eq!(pick(&lines, "crates/dictate-settings"), "cargo install --path crates/dictate-settings --locked --features onnx");
    assert_eq!(pick(&lines, "crates/dictate-model-download"), "cargo install --path crates/dictate-model-download --locked --features onnx");
    assert_eq!(pick(&lines, "crates/dictate-ui"), "cargo install --path crates/dictate-ui --locked");
}

#[test]
fn onnx_with_the_cpu_variant_is_refused() {
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/install.sh");
    let out = Command::new("bash").arg(script).args(["--cpu", "--onnx", "--dry-run"]).output().unwrap();
    assert!(!out.status.success());
}

#[test]
fn arguments_after_the_separator_reach_every_command() {
    let out =
        Command::new("bash").arg(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/install.sh")).args(["--dry-run", "--", "--root", "/nowhere"]).output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(text.lines().filter(|l| l.ends_with("--root /nowhere ") || l.ends_with("--root /nowhere")).count(), 16, "{text}");
}
