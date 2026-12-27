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

//! Offline operations of the settings window. Use the same validators, locks and migration plan as dictation.

use crate::{migrate::Plan, AiCfg, ChangedTwice, Config, ConfigError, ConfigSet};
use dictate_protocol::window::{Defaults, Display, FieldError, Loaded, Preview, Reply, Request};
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::FileTypeExt;
use std::path::Path;

fn path(bytes: &[u8]) -> &Path {
    Path::new(std::ffi::OsStr::from_bytes(bytes))
}

fn refused(e: ConfigError) -> FieldError {
    FieldError { field: (!e.field.is_empty()).then_some(e.field), msg: e.msg }
}

fn save(path: &Path, from: Option<&Path>, before: Value, wanted: Value) -> Result<Config, FieldError> {
    let set = ConfigSet::of(path);
    let gone = from.filter(|f| std::fs::symlink_metadata(f).is_err());
    match gone {
        Some(f) if f != path => {
            let or = match set.dictation_is_lost() {
                Some(lock) => format!("delete {} too and open this window again to use {} with its old values", lock.display(), path.display()),
                None => "open this window again to start from the files that are there".into(),
            };
            return Err(format!("{} is gone, nothing saved. Put it back, or {or}", f.display()).into());
        }
        // The missing legacy file held more than the last change. Restore the complete state of the window.
        Some(_) if std::fs::symlink_metadata(set.dictation_file()).is_err() => {
            let before = Config::from_value(before).map_err(|e| e.to_string())?;
            let cfg = Config::from_request(wanted, Some(&before), Some(path)).map_err(refused)?;
            cfg.save(path).map(|()| cfg)
        }
        _ => Config::save_request(&before, &wanted, path),
    }
    .map_err(|e| match (e.downcast_ref::<ChangedTwice>(), e.downcast_ref::<ConfigError>()) {
        (Some(twice), _) => FieldError {
            field: Some(twice.field.clone()),
            msg: format!(
                "{e}. Note your changes, then press Revert: it shows the new value and drops everything that you have not saved yet. Make your changes there"
            ),
        },
        (_, Some(e)) => refused(e.clone()),
        _ => format!("{e:#}").into(),
    })
}

fn display(section: Value) -> Display {
    let field = |key: &str| section[key].as_str().unwrap_or_default().to_owned();
    let ai = AiCfg { preset: field("preset"), provider: field("provider"), endpoint: field("endpoint"), model: field("model"), ..Default::default() };
    let (_, base) = ai.resolved();
    let host = crate::parse_endpoint(&base).map_or_else(|_| "not a valid address".into(), |e| e.host);
    let model = ai.effective_model();
    let model = if dictate_ai_config::is_key_model(model) { "not shown, it looks like an API key" } else { model };
    Display { host, cloud: ai.is_cloud(), model: model.to_owned() }
}

fn loaded(cfg: Config) -> Reply {
    let config = cfg.to_json();
    Ok(json!(Loaded { server: display(config["ai"].clone()), config, off: cfg.ai.off }))
}

fn handle(request: Request, pending: &mut Option<Plan>) -> Reply {
    let previous = pending.take();
    match request {
        Request::Defaults => {
            let config = Config::default().to_json();
            Ok(json!(Defaults { server: display(config["ai"].clone()), config, region: crate::system_auto_region().code().into() }))
        }
        Request::Label(field) => Ok(json!(crate::field_label(&field))),
        Request::Display(section) => Ok(json!(display(section))),
        Request::Load { path: p } => {
            let cfg = Config::load_or_default(path(&p)).map_err(|e| format!("{e:#}"))?;
            loaded(cfg)
        }
        Request::Save { path: p, from, before, wanted } => {
            let cfg = save(path(&p), from.as_deref().map(path), before, wanted)?;
            loaded(cfg)
        }
        Request::Preview { path: p } => {
            let plan = Plan::new(path(&p))?;
            let files = plan.files().map(|(name, shown)| (name.to_owned(), shown.to_owned())).collect();
            let preview = Preview { files, notes: plan.notes().to_owned(), digest: plan.digest() };
            *pending = Some(plan);
            Ok(json!(preview))
        }
        Request::CheckSplit { path: p, names, digest } => Ok(json!(ConfigSet::of(path(&p)).matches_split(&names, digest)?)),
        Request::Apply => {
            let plan = previous.ok_or_else(|| "No preview".to_string())?;
            Ok(json!(plan.apply()?.map(|done| done.written.iter().map(|f| f.name()).collect::<Vec<_>>())))
        }
        Request::Validate(value) => Ok(Config::from_value(value).map_err(refused)?.to_json()),
        Request::Merge { before, wanted, now } => Ok(crate::merge_changes(&before, &wanted, &now)?),
    }
}

/// The parent passes one private socket as both standard streams. Never write configuration data to a terminal or file.
/// A preview belongs to this connection only. Closing the window discards the original plan without writing.
pub fn serve() -> anyhow::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let input = std::fs::metadata("/proc/self/fd/0")?;
    let output = std::fs::metadata("/proc/self/fd/1")?;
    anyhow::ensure!(input.file_type().is_socket() && input.dev() == output.dev() && input.ino() == output.ino(), "expected a private socket");
    let mut pending = None;
    let mut out = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines() {
        let request = serde_json::from_str(&line?).map_err(|_| anyhow::anyhow!("invalid settings request"))?;
        let reply = handle(request, &mut pending);
        serde_json::to_writer(&mut out, &reply)?;
        out.write_all(b"\n")?;
        out.flush()?;
    }
    Ok(())
}
