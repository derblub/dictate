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

//! The socket of `dictate-diagnose`: the ten requests `diag_plan`, `diag_units`, `diag_collect`, `diag_preview`,
//! `diag_check`, `diag_send`, `diag_copy`, `diag_boot_hint`, `diag_cancel` and `diag_clear` (`docs/interfaces/diagnose.md`),
//! one reply line per request, `progress` lines before the reply of `diag_collect` and `diag_check`. The socket, the uid
//! check, the limits and the line reader are the shared server of the tools ([`dictate_socket::server`]): only the user who
//! runs the program may connect, one of another uid gets [`REFUSED`].
//!
//! The requests moved here from the daemon of dictation (phase 1, block 11) with their behaviour; the session lives in
//! [`crate::service::Diagnose`]. The configuration file of dictation is read for every request ([`crate::config`]), so a
//! change made in the settings window applies at once. If the client hangs up while probes or a provider call run, the work
//! is cancelled. **A request never carries a command:** it names a profile, a unit, a container or probes of the catalogue,
//! and each is validated there ([`crate::probe`]). Reports, outputs, parameters and answers never reach a log.

use crate::config::Config;
use crate::reply::Reply;
use crate::service::{CollectRequest, DiagDeps, DiagSweeper, Diagnose};
use dictate_ai::CancelFlag;
use dictate_guard::{wipe, SecretText};
use dictate_socket::server::{err, Handler, Service};
use dictate_socket::watch::Watch;
use serde_json::{json, Map, Value};
use std::io::Write;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use tracing::debug;

pub use crate::NAME;
/// Fixed answer to a connection of another user.
pub const REFUSED: &str = "refused: dictate-diagnose serves only the user who runs it";
/// Fixed answer to a request that names another configuration file than the one this program reads (field `config`).
pub const OTHER_CONFIG: &str = "refused: dictate-diagnose reads another configuration file than the request names";
/// Fixed answer when [`dictate_socket::server::MAX_CONNECTIONS`] are open.
pub const BUSY: &str = "busy: dictate-diagnose serves too many connections";
/// Fixed answer to a request line over [`MAX_LINE`].
pub const TOO_LARGE: &str = "request too large";
/// Longest request line in bytes, the newline and the field `config` (added by the daemon's forward) not counted: the limit
/// to which the daemon holds its clients.
pub const MAX_LINE: usize = 64 * 1024;

/// What the server needs besides the socket.
#[derive(Clone)]
pub struct Options {
    /// Configuration file of dictation, read for every request
    pub config: PathBuf,
    /// The only uid that may connect (the uid of the process)
    pub owner: u32,
    /// The probes, the identity, the life of a session and the state file ([`DiagDeps::system`]; the tests give fakes)
    pub deps: DiagDeps,
}

impl Options {
    /// The file `config`, the uid of this process and `deps`.
    pub fn new(config: PathBuf, deps: DiagDeps) -> Options {
        Options { config, owner: dictate_socket::own_uid(), deps }
    }

    fn service(&self) -> Service {
        Service { name: NAME, owner: self.owner, refused: REFUSED, busy: BUSY }
    }
}

/// The program behind the socket: the one session of the diagnosis, shared by all connections. Dropping it ends the session.
pub struct Server {
    config: PathBuf,
    diag: Diagnose,
    _sweeper: DiagSweeper,
}

impl Server {
    /// The service with its expiry thread.
    pub fn new(opts: Options) -> std::io::Result<Server> {
        let (diag, sweeper) = Diagnose::start(opts.deps)?;
        Ok(Server { config: opts.config, diag, _sweeper: sweeper })
    }
}

impl Handler for Server {
    fn handle(&self, line: &[u8], peer: &dyn Fn() -> Option<UnixStream>) -> Option<Value> {
        Some(handle(line, self, peer))
    }

    /// `diag_cancel` and `diag_clear` are served on a place in reserve too: a report must not stay in memory because
    /// sixteen connections are open (security review of PR 111)
    fn has_urgent(&self) -> bool {
        true
    }

    fn urgent(&self, line: &[u8]) -> Option<Value> {
        let mut fields = Fields::parse(line).ok()?;
        fields.ends_work().then(|| match request(&mut fields) {
            Ok(req) => reply_value(run(req, self, &|| None)),
            Err(e) => e,
        })
    }
}

/// Binds `path` without socket activation ([`dictate_socket::server::bind`]).
pub fn bind(path: &Path) -> std::io::Result<(UnixListener, std::fs::File)> {
    dictate_socket::server::bind(path, NAME)
}

/// The listening socket of `dictate-diagnose.socket`, `Ok(None)` without socket activation.
pub fn activated() -> Result<Option<UnixListener>, String> {
    dictate_socket::server::activated(NAME)
}

/// Serves `listener` until `stop` is set ([`dictate_socket::server::serve`]).
pub fn serve(listener: UnixListener, opts: Options, stop: Arc<AtomicBool>) -> std::io::Result<()> {
    let service = opts.service();
    dictate_socket::server::serve(listener, service, Arc::new(Server::new(opts)?), stop);
    Ok(())
}

/// A server on its own thread, for the tests of both sides: stops and removes its socket when dropped.
pub struct Running(dictate_socket::server::Running);

impl Running {
    /// Binds `path` ([`bind`]) and serves with `opts` until dropped.
    pub fn start(path: &Path, opts: Options) -> std::io::Result<Running> {
        let service = opts.service();
        dictate_socket::server::Running::start(path, service, Server::new(opts)?).map(Running)
    }

    pub fn path(&self) -> &Path {
        self.0.path()
    }
}

/// The same path, or two paths of the same existing file; a path that cannot be resolved here is another file.
fn same_file(a: &Path, b: &Path) -> bool {
    a == b || matches!((std::fs::canonicalize(a), std::fs::canonicalize(b)), (Ok(x), Ok(y)) if x == y)
}

/// The JSON type of a field.
#[derive(Clone, Copy)]
enum Kind {
    Str,
    Bool,
    Uint,
    UintList,
    StrList,
    List,
}

impl Kind {
    fn accepts(self, v: &Value) -> bool {
        match self {
            Kind::Str => v.is_string(),
            Kind::Bool => v.is_boolean(),
            Kind::Uint => v.is_u64(),
            Kind::UintList | Kind::StrList | Kind::List => v.is_array(),
        }
    }

    fn expected(self) -> &'static str {
        match self {
            Kind::Str => "a string",
            Kind::Bool => "true or false",
            Kind::Uint => "a non-negative integer",
            Kind::UintList | Kind::StrList | Kind::List => "an array",
        }
    }
}

/// The fields of the ten requests, in the order and with the types of the protocol of dictation.
const FIELDS: &[(&str, Kind)] = &[
    ("id", Kind::Str),
    ("profile", Kind::Str),
    ("unit", Kind::Str),
    ("container", Kind::Str),
    ("skip", Kind::UintList),
    ("deselected", Kind::StrList),
    ("symptom", Kind::Str),
    ("checks", Kind::List),
    ("network", Kind::Bool),
    ("preview", Kind::Uint),
];

/// The fields of a request; what is still in it is wiped when it drops, whatever way the handler ends. The user's own words
/// (`symptom`) are taken out as [`SecretText`], which wipes itself; ids, the profile and the names of a unit or container are
/// taken out as plain strings (the session and the argv of a probe hold those names anyway).
struct Fields(Map<String, Value>);

impl Drop for Fields {
    fn drop(&mut self) {
        let mut v = Value::Object(std::mem::take(&mut self.0));
        dictate_socket::panel::wipe_value(&mut v);
    }
}

impl Fields {
    /// Reads a request line and checks the types. The messages are those of the protocol of dictation: they name a position
    /// or a field, never a value or an unknown key.
    fn parse(line: &[u8]) -> Result<Fields, String> {
        let value: Value = serde_json::from_slice(line).map_err(|e| format!("bad request: not valid JSON (line {}, column {})", e.line(), e.column()))?;
        let Value::Object(map) = value else { return Err("bad request: the line must be a JSON object".into()) };
        let f = Fields(map);
        match f.0.get("cmd") {
            Some(Value::String(_)) => {}
            None | Some(Value::Null) => return Err("bad request: missing \"cmd\"".into()),
            Some(_) => return Err("bad request: \"cmd\" must be a string".into()),
        }
        for &(name, kind) in FIELDS {
            let Some(v) = f.0.get(name).filter(|v| !v.is_null()) else { continue };
            if !kind.accepts(v) {
                return Err(format!("bad request: \"{name}\" must be {}", kind.expected()));
            }
            let (item, expected): (fn(&Value) -> bool, &str) = match kind {
                Kind::UintList => (Value::is_u64, "a non-negative integer"),
                Kind::StrList => (Value::is_string, "a string"),
                _ => continue,
            };
            if let Some(i) = v.as_array().and_then(|l| l.iter().position(|x| !item(x))) {
                return Err(format!("bad request: \"{name}\"[{i}] must be {expected}"));
            }
        }
        Ok(f)
    }

    /// Is this one of the two requests that only end work and delete data?
    fn ends_work(&self) -> bool {
        matches!(self.0.get("cmd").and_then(Value::as_str), Some("diag_cancel" | "diag_clear"))
    }

    /// The string `name` as it came, taken out of the request.
    fn take_str(&mut self, name: &str) -> Option<String> {
        match self.0.get_mut(name).map(Value::take) {
            Some(Value::String(s)) => Some(s),
            _ => None,
        }
    }

    /// The string `name`, trimmed; an empty one counts as not given.
    fn optional(&mut self, name: &str) -> Option<String> {
        self.take_str(name).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
    }

    fn required(&mut self, cmd: &str, name: &str) -> Result<String, Value> {
        self.optional(name).ok_or_else(|| err(format!("{cmd} needs \"{name}\"")))
    }

    fn list(&mut self, name: &str) -> Option<Vec<Value>> {
        match self.0.get_mut(name).map(Value::take) {
            Some(Value::Array(l)) => Some(l),
            _ => None,
        }
    }
}

/// A checked request: only these ten exist, and none of them has a field for a command.
enum Request {
    Plan {
        profile: Option<String>,
        unit: Option<String>,
        container: Option<String>,
    },
    Units,
    Collect(CollectRequest),
    Preview {
        id: String,
        deselected: Option<Vec<String>>,
        symptom: Option<SecretText>,
    },
    Check {
        id: String,
        checks: Vec<Value>,
        network: bool,
    },
    Send {
        id: String,
        preview: u64,
    },
    Copy {
        id: String,
    },
    BootHint,
    Cancel {
        id: String,
    },
    /// With `id` only the session of that number, without it whatever session there is
    Clear {
        id: Option<String>,
    },
}

fn request(f: &mut Fields) -> Result<Request, Value> {
    let cmd = f.0.get("cmd").and_then(Value::as_str).unwrap_or_default().to_string();
    let cmd = cmd.as_str();
    Ok(match cmd {
        "diag_plan" => Request::Plan { profile: f.optional("profile"), unit: f.optional("unit"), container: f.optional("container") },
        "diag_units" => Request::Units,
        "diag_collect" => Request::Collect(CollectRequest {
            profile: f.required(cmd, "profile")?,
            unit: f.optional("unit"),
            container: f.optional("container"),
            // an index that does not fit is no item of the plan
            skip: f.list("skip").unwrap_or_default().iter().filter_map(Value::as_u64).map(|n| usize::try_from(n).unwrap_or(usize::MAX)).collect(),
        }),
        "diag_preview" => Request::Preview {
            id: f.required(cmd, "id")?,
            deselected: f.list("deselected").map(|l| l.iter().filter_map(Value::as_str).map(str::to_string).collect()),
            symptom: f.take_str("symptom").map(SecretText::new),
        },
        "diag_check" => Request::Check {
            id: f.required(cmd, "id")?,
            checks: f.list("checks").ok_or_else(|| err("diag_check needs \"checks\" (a list of probes)"))?,
            network: f.0.get("network").and_then(Value::as_bool).unwrap_or(false),
        },
        "diag_send" => Request::Send {
            id: f.required(cmd, "id")?,
            preview: f.0.get("preview").and_then(Value::as_u64).ok_or_else(|| err("diag_send needs \"preview\" (the number of the preview that was shown)"))?,
        },
        "diag_copy" => Request::Copy { id: f.required(cmd, "id")? },
        "diag_boot_hint" => Request::BootHint,
        "diag_cancel" => Request::Cancel { id: f.required(cmd, "id")? },
        "diag_clear" => Request::Clear { id: f.optional("id") },
        _ => return Err(err("unknown request")),
    })
}

/// Answer to one request line. `peer` gives a copy of the connection, for the hang-up watch and the `progress` lines.
pub fn handle(line: &[u8], s: &Server, peer: &dyn Fn() -> Option<UnixStream>) -> Value {
    let mut fields = match Fields::parse(line) {
        Ok(f) => f,
        Err(m) => return err(m),
    };
    // The caller names the configuration file it uses: if this program reads another one, no probe runs and nothing goes to
    // a provider (as the other tools)
    let mut counted = line.len();
    if let Some(named) = fields.0.get("config") {
        // `diag_cancel` and `diag_clear` start nothing and only end what this program holds: accepted whatever file is named
        // (security review of PR 111)
        if !fields.ends_work() && !named.as_str().is_some_and(|n| same_file(Path::new(n), &s.config)) {
            debug!("refused: the request names another configuration file");
            return json!({"ok": false, "error": OTHER_CONFIG, "other_config": true});
        }
        // `,"config":<path>` is the daemon's addition to the line it accepted: not counted against the limit
        counted = counted.saturating_sub(",\"config\":".len() + serde_json::to_string(named).map_or(0, |t| t.len()));
    }
    if counted.saturating_sub(usize::from(line.last() == Some(&b'\n'))) > MAX_LINE {
        return err(TOO_LARGE);
    }
    match request(&mut fields) {
        Ok(req) => reply_value(run(req, s, peer)),
        Err(e) => e,
    }
}

fn reply_value(r: Reply) -> Value {
    serde_json::to_value(r).unwrap_or_else(|_| err("internal: the reply has no JSON form"))
}

fn run(req: Request, s: &Server, peer: &dyn Fn() -> Option<UnixStream>) -> Reply {
    let d = &s.diag;
    // these two always work: a broken configuration file must not keep a session or a running probe alive
    match &req {
        Request::Cancel { id } => return d.cancel(id),
        Request::Clear { id } => return d.clear(id.as_deref()),
        _ => {}
    }
    let cfg = match Config::load(&s.config) {
        Ok(c) => c,
        Err(e) => return Reply::err(format!("configuration: {e}")),
    };
    // Cancelled by: the client hangs up, `diag_cancel`, a new collection or the end of the session
    let watched = || {
        let cancel: CancelFlag = Arc::new(AtomicBool::new(false));
        let watch = Watch::start(peer(), cancel.clone(), None);
        (cancel, watch)
    };
    match req {
        Request::Plan { profile, unit, container } => d.plan(&cfg, profile.as_deref(), unit.as_deref(), container.as_deref()),
        Request::Units => {
            let (cancel, _watch) = watched();
            d.units(&cfg, &cancel)
        }
        Request::Collect(req) => {
            let (cancel, _watch) = watched();
            d.collect(&cfg, &req, cancel, &mut line_writer(peer))
        }
        Request::Preview { id, deselected, symptom } => d.preview(&cfg, &id, deselected.as_deref(), symptom.as_ref().map(SecretText::as_str)),
        Request::Check { id, checks, network } => {
            let (cancel, _watch) = watched();
            d.check(&cfg, &id, &checks, network, cancel, &mut line_writer(peer))
        }
        Request::Send { id, preview } => {
            let (cancel, _watch) = watched();
            d.send(&cfg, &id, preview, cancel)
        }
        Request::Copy { id } => d.copy(&cfg, &id),
        Request::BootHint => {
            let (cancel, _watch) = watched();
            d.boot_hint(&cfg, &cancel)
        }
        Request::Cancel { id } => d.cancel(&id),
        Request::Clear { id } => d.clear(id.as_deref()),
    }
}

/// A writer of `progress` lines on the connection of the request (a copy of it), each line wiped after writing: it names the
/// parameters of a probe. Without a copy of the connection the lines are dropped.
fn line_writer(peer: &dyn Fn() -> Option<UnixStream>) -> impl FnMut(&str) -> std::io::Result<()> {
    let mut stream = peer();
    move |l: &str| {
        let Some(s) = stream.as_mut() else { return Ok(()) };
        let mut line = String::with_capacity(l.len() + 1);
        line.push_str(l);
        line.push('\n');
        let r = s.write_all(line.as_bytes());
        wipe(&mut line);
        r
    }
}

#[cfg(test)]
mod tests;
