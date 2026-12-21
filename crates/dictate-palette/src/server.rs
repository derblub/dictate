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

//! The socket of `dictate-palette`: the five requests `pal_resolve`, `pal_ask`, `pal_chosen`, `pal_sources_refresh` and
//! `pal_frecency_clear` (`docs/interfaces/palette.md`), one reply line per request. The socket, the uid check, the limits
//! and the line reader are the shared server of the tools ([`dictate_socket::server`]): only the user who runs the program
//! may connect, one of another uid gets [`REFUSED`].
//!
//! The requests moved here from the daemon of dictation (phase 1, block 10) with their behaviour: the sources, the
//! frecency and the offered candidates live in [`crate::service::Palette`], the AI path is [`crate::ai`] over
//! `dictate-ai`. The configuration file of dictation is read for every request ([`crate::config`]) and handed to the
//! service, so a change made in the settings window applies at once. If the client hangs up during `pal_ask`, the call is
//! cancelled. Input, context and answers never reach a log: only names of intents, counts and durations; every string of
//! a request is wiped when the request is done.

use crate::config::Config;
use crate::service::{Palette, PaletteError, SessionEnv};
use crate::sources::{frecency, DesktopEnv};
use dictate_ai::CancelFlag;
use dictate_guard::SecretText;
use dictate_socket::server::{err, Handler, Service};
pub use dictate_socket::server::{IDLE, MAX_CONNECTIONS, MAX_LINE};
use dictate_socket::watch::Watch;
use serde_json::{json, Value};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Instant;
use tracing::{debug, info};

/// Name of the program in messages, thread names and the socket unit (`dictate-palette.socket`).
pub const NAME: &str = "dictate-palette";
/// Fixed answer to a connection of another user.
pub const REFUSED: &str = "refused: dictate-palette serves only the user who runs it";
/// Fixed answer to a request that names another configuration file than the one this program reads (field `config`).
pub const OTHER_CONFIG: &str = "refused: dictate-palette reads another configuration file than the request names";
/// Fixed answer when [`MAX_CONNECTIONS`] are open.
pub const BUSY: &str = "busy: dictate-palette serves too many connections";
/// Fixed answer to a request line over its limit.
pub const TOO_LARGE: &str = "request too large";

/// Longest `pal_resolve` and `pal_ask` line in bytes, the newline not counted: the input and the context (window titles),
/// up to 256 KiB as the former client of the palette took, with the session's environment and the JSON escaping. The
/// daemon of dictation holds its clients to the same limit (`dictate_protocol::MAX_PAL_RESOLVE_LINE`, pinned by
/// `tests/daemon_palette.rs`). A request that comes through the daemon names the daemon's configuration file in the
/// field `config`; that field is not counted, so the line the daemon accepted is accepted here too.
pub const MAX_PAL_RESOLVE_LINE: usize = 512 * 1024;
/// Longest line of the other requests (`pal_chosen`, `pal_sources_refresh`, `pal_frecency_clear`), as in the daemon.
pub const MAX_SMALL_LINE: usize = 64 * 1024;
/// Longest value of a field of the session environment (`PATH` and the like), in bytes.
pub use crate::service::MAX_ENV_BYTES;

/// The same path, or two paths of the same existing file; a path that cannot be resolved here is another file.
fn same_file(a: &Path, b: &Path) -> bool {
    a == b || matches!((std::fs::canonicalize(a), std::fs::canonicalize(b)), (Ok(x), Ok(y)) if x == y)
}

/// What the server needs besides the socket.
#[derive(Debug, Clone)]
pub struct Options {
    /// Configuration file of dictation, read for every request
    pub config: PathBuf,
    /// The only uid that may connect (the uid of the process)
    pub owner: u32,
    /// The state folder of the program: `frecency.json` is written here and nowhere else
    pub state_dir: PathBuf,
    /// Programs and folders of the process (`None` = the process's own, as in a session; the tests give their own)
    pub desktop: Option<DesktopEnv>,
}

impl Options {
    /// The file `config`, the state folder `state_dir` and the uid of this process.
    pub fn new(config: PathBuf, state_dir: PathBuf) -> Options {
        Options { config, owner: dictate_socket::own_uid(), state_dir, desktop: None }
    }

    fn service(&self) -> Service {
        Service { name: NAME, owner: self.owner, refused: REFUSED, busy: BUSY }
    }
}

/// The program behind the socket: its options and the one service state (sources, counts, offered candidates), shared by
/// all connections.
pub struct Server {
    opts: Options,
    palette: Palette,
}

impl Server {
    pub fn new(opts: Options) -> Server {
        let palette = Palette::new(Default::default(), opts.state_dir.join(frecency::FILE_NAME), opts.desktop.clone());
        Server { opts, palette }
    }
}

impl Handler for Server {
    fn handle(&self, line: &[u8], peer: &dyn Fn() -> Option<UnixStream>) -> Option<Value> {
        Some(handle(line, self, peer))
    }
}

/// Binds `path` without socket activation ([`dictate_socket::server::bind`]).
pub fn bind(path: &Path) -> std::io::Result<(UnixListener, std::fs::File)> {
    dictate_socket::server::bind(path, NAME)
}

/// The listening socket of `dictate-palette.socket`, `Ok(None)` without socket activation.
pub fn activated() -> Result<Option<UnixListener>, String> {
    dictate_socket::server::activated(NAME)
}

/// Serves `listener` until `stop` is set ([`dictate_socket::server::serve`]).
pub fn serve(listener: UnixListener, opts: Options, stop: Arc<AtomicBool>) {
    let service = opts.service();
    dictate_socket::server::serve(listener, service, Arc::new(Server::new(opts)), stop);
}

/// A server on its own thread, for the tests of both sides: stops and removes its socket when dropped.
pub struct Running(dictate_socket::server::Running);

impl Running {
    /// Binds `path` ([`bind`]) and serves with `opts` until dropped.
    pub fn start(path: &Path, opts: Options) -> std::io::Result<Running> {
        let service = opts.service();
        dictate_socket::server::Running::start(path, service, Server::new(opts)).map(Running)
    }

    pub fn path(&self) -> &Path {
        &self.0.path()
    }
}

/// A request that wipes every string in it when it drops, whatever way the handler ends.
struct Wiped(Value);

impl Drop for Wiped {
    fn drop(&mut self) {
        dictate_socket::panel::wipe_value(&mut self.0);
    }
}

/// `{"ok": true, ...fields}`
fn data(mut v: Value) -> Value {
    if let Some(o) = v.as_object_mut() {
        o.insert("ok".into(), Value::Bool(true));
    }
    v
}

fn cancelled() -> Value {
    let mut r = err("Cancelled");
    r["cancelled"] = json!(true);
    r
}

fn pal_error(e: PaletteError) -> Value {
    err(e.to_string())
}

/// The request line of the other end that is not JSON, not an object or without a command, with the messages of the
/// protocol of dictation (they name a position or a field, never a value).
fn parse(line: &[u8]) -> Result<Value, String> {
    let value: Value = serde_json::from_slice(line).map_err(|e| format!("bad request: not valid JSON (line {}, column {})", e.line(), e.column()))?;
    let Value::Object(map) = &value else { return Err("bad request: the line must be a JSON object".into()) };
    match map.get("cmd") {
        Some(Value::String(_)) => {}
        None | Some(Value::Null) => return Err("bad request: missing \"cmd\"".into()),
        Some(_) => return Err("bad request: \"cmd\" must be a string".into()),
    }
    // the string fields of the five requests; `null` counts as not given; unknown fields stay allowed
    for name in ["input", "path", "desktop", "data_dirs", "data_home", "intent", "target_id"] {
        if map.get(name).is_some_and(|v| !v.is_null() && !v.is_string()) {
            return Err(format!("bad request: \"{name}\" must be a string"));
        }
    }
    Ok(value)
}

/// Takes the string field `key` out of `v` (so that it can be wiped after use); `null` and a missing field are `None`.
fn take_str(v: &mut Value, key: &str) -> Option<String> {
    match v.get_mut(key).map(Value::take) {
        Some(Value::String(s)) => Some(s),
        _ => None,
    }
}

/// The JSON text of a context, in one buffer of exactly its size (no growing `String` that frees prefixes unwiped), wiped
/// when the [`SecretText`] drops.
fn json_text(v: &Value) -> SecretText {
    struct Count(usize);
    impl std::io::Write for Count {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0 += b.len();
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut n = Count(0);
    let _ = serde_json::to_writer(&mut n, v);
    let mut buf = Vec::with_capacity(n.0);
    let _ = serde_json::to_writer(&mut buf, v);
    // JSON written by serde_json is UTF-8
    SecretText::new(String::from_utf8(buf).unwrap_or_default())
}

/// Answer to one request line. `peer` gives a copy of the connection, for the hang-up watch.
pub fn handle(line: &[u8], s: &Server, peer: &dyn Fn() -> Option<UnixStream>) -> Value {
    let mut req = match parse(line) {
        Ok(v) => Wiped(v),
        Err(m) => return err(m),
    };
    let cmd = req.0.get("cmd").and_then(Value::as_str).unwrap_or_default().to_string();
    // The caller names the configuration file it uses: if this program reads another one, nothing is read and nothing goes
    // to a provider (as `dictate-text` and `dictate-actions`)
    let mut counted = line.len();
    if let Some(named) = req.0.get("config") {
        if !named.as_str().is_some_and(|n| same_file(Path::new(n), &s.opts.config)) {
            debug!("refused: the request names another configuration file");
            return json!({"ok": false, "error": OTHER_CONFIG, "other_config": true});
        }
        // `,"config":<path>` is the daemon's addition to the line it accepted: not counted against the limit
        counted = counted.saturating_sub(",\"config\":".len() + serde_json::to_string(named).map_or(0, |t| t.len()));
    }
    // the line without its newline, and (for the daemon's clients) without the field `config`
    let counted = counted.saturating_sub(usize::from(line.last() == Some(&b'\n')));
    let limit = if matches!(cmd.as_str(), "pal_resolve" | "pal_ask") { MAX_PAL_RESOLVE_LINE } else { MAX_SMALL_LINE };
    if counted > limit {
        return err(TOO_LARGE);
    }
    match cmd.as_str() {
        "pal_resolve" | "pal_ask" => {
            let Some(input) = take_str(&mut req.0, "input").map(SecretText::new) else {
                return err(format!("{cmd} needs \"input\" (a string, may be empty)"));
            };
            let context = match req.0.get("context") {
                None | Some(Value::Null) => None,
                Some(c) if c.is_object() => Some(json_text(c)),
                Some(_) => return err(format!("{cmd} \"context\" must be an object")),
            };
            let env = SessionEnv {
                path: take_str(&mut req.0, "path"),
                desktop: take_str(&mut req.0, "desktop"),
                data_dirs: take_str(&mut req.0, "data_dirs"),
                data_home: take_str(&mut req.0, "data_home"),
            };
            let cfg = match config(s) {
                Ok(c) => c,
                Err(r) => return r,
            };
            if cmd == "pal_ask" {
                pal_ask(input, context, env, &cfg, s, peer)
            } else {
                pal_resolve(input, context, env, s)
            }
        }
        "pal_chosen" => {
            let intent = take_str(&mut req.0, "intent").map(|i| i.trim().to_string()).filter(|i| !i.is_empty());
            // target ids (paths) are never trimmed: they must equal what was offered
            let target = take_str(&mut req.0, "target_id").filter(|t| !t.is_empty());
            match (intent, target) {
                (None, _) => err("pal_chosen needs \"intent\""),
                (_, None) => err("pal_chosen needs \"target_id\""),
                (Some(intent), Some(target)) => match config(s) {
                    Err(r) => r,
                    Ok(_) => match s.palette.chosen(&intent, &target) {
                        Ok(recorded) => data(json!({"recorded": recorded})),
                        Err(e) => pal_error(e),
                    },
                },
            }
        }
        "pal_sources_refresh" => match config(s) {
            Err(r) => r,
            Ok(_) => s.palette.refresh().map_or_else(pal_error, |()| data(json!({}))),
        },
        "pal_frecency_clear" => match config(s) {
            Err(r) => r,
            Ok(_) => s.palette.clear_history().map_or_else(pal_error, |()| data(json!({}))),
        },
        _ => err("unknown request"),
    }
}

/// The configuration of the moment, handed to the service, or the error reply.
fn config(s: &Server) -> Result<Config, Value> {
    let cfg = Config::load(&s.opts.config).map_err(|e| err(format!("configuration: {e}")))?;
    s.palette.configure(&cfg.palette);
    s.palette.set_diagnose_enabled(cfg.diagnose.enabled);
    Ok(cfg)
}

/// `pal_resolve`: the input and the context resolved locally, without a model.
fn pal_resolve(input: SecretText, context: Option<SecretText>, env: SessionEnv, s: &Server) -> Value {
    match s.palette.resolve(input.as_str(), context.as_ref().map(SecretText::as_str), &env) {
        Ok(r) => {
            let mut v = serde_json::to_value(&r.resolution).unwrap_or_else(|_| json!({}));
            r.prefs.add_to(&mut v);
            data(v)
        }
        Err(e) => pal_error(e),
    }
}

/// `pal_ask`: the AI path. First the context and the environment are checked (no model call for an invalid request), then
/// the input alone, without the context, goes to the model, the validated intent is resolved locally and its candidates are
/// offered for `pal_chosen`. If the client hangs up (panel closed, the daemon's forward closed), [`Watch`] cancels the
/// call. The log has the model, the name of the intent, counts and the duration.
fn pal_ask(input: SecretText, context: Option<SecretText>, env: SessionEnv, cfg: &Config, s: &Server, peer: &dyn Fn() -> Option<UnixStream>) -> Value {
    use crate::ai::{ask_intent, AskError};
    let prepared = match s.palette.prepare(context.as_ref().map(SecretText::as_str), &env) {
        Ok(p) => p,
        Err(e) => return pal_error(e),
    };
    drop(context);
    let cancel: CancelFlag = Arc::new(AtomicBool::new(false));
    let _watch = Watch::start(peer(), cancel.clone(), None);
    let model = cfg.palette.model_for(&cfg.ai).to_string();
    let started = Instant::now();
    let asked = ask_intent(&cfg.ai, &cfg.palette, input.as_str(), &cancel);
    let ms = started.elapsed().as_millis();
    // the input stays until after the resolving: an address of the model needs its host
    let resolved = asked.map(|intent| {
        let r = s.palette.resolve_intent(&prepared, &intent, input.as_str());
        (intent, r)
    });
    drop(input);
    match resolved {
        Ok((intent, Ok(candidates))) => {
            info!("pal ask with {model}: {} -> {} candidates in {ms} ms", intent.name(), candidates.len());
            let mut v = json!({"intent": intent, "candidates": candidates});
            prepared.prefs.add_to(&mut v);
            data(v)
        }
        Ok((intent, Err(e))) => {
            info!("pal ask with {model}: {} without target in {ms} ms", intent.name());
            err(e.to_string())
        }
        Err(AskError::Ai(dictate_ai::AiError::Cancelled)) => {
            info!("pal ask: cancelled after {ms} ms");
            cancelled()
        }
        Err(AskError::Blocked(kinds)) => {
            info!("pal ask: blocked, secrets {kinds:?}");
            let mut r = err(AskError::Blocked(kinds.clone()).to_string());
            r["secret"] = json!(kinds);
            r
        }
        Err(e) => {
            let kind = match &e {
                AskError::Ai(_) => "AI error",
                AskError::Invalid(_) => "invalid intent",
                AskError::NoMatch => "no match",
                AskError::Empty | AskError::TooLong(_) => "bad input",
                AskError::Blocked(_) => "blocked",
            };
            info!("pal ask with {model}: {kind} after {ms} ms");
            err(e.to_string())
        }
    }
}

#[cfg(test)]
mod tests;
