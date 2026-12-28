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

//! The socket of `dictate-actions`: the five requests `act_grab`, `act_run`, `act_cancel`, `act_result` and `act_clear`
//! (`docs/interfaces/actions.md`), one reply line per request, streamed `delta` lines before the reply of an answering
//! `act_run`. The socket, the uid check, the limits and the line reader are the shared server of the tools
//! ([`dictate_socket::server`]): only the user who runs the program may connect, one of another uid gets [`REFUSED`].
//!
//! The requests moved here from the daemon of dictation (phase 1, block 9) with their behaviour: one session (the last
//! grabbed text) in [`crate::store`], the checks at grab time (switch, size, target, secrets) repeated against the
//! settings of the moment before each call, the AI through `dictate-ai`, the result kept for `act_result`. The
//! configuration file of dictation is read for every request ([`crate::config`]). If the client hangs up during a call,
//! the call is cancelled. Texts never reach a log: only sizes, kinds, names of actions and durations.

use crate::catalog::{self, Action, Output};
use crate::config::Config;
use crate::store::{wipe, ActResult, NewSelection, ResultError, RunError, SecretText, Source, Store, Sweeper, TargetKey};
use dictate_ai::{AiError, CancelFlag};
use dictate_socket::server::{err, Handler, Service};
pub use dictate_socket::server::{IDLE, MAX_CONNECTIONS, MAX_LINE};
use dictate_socket::watch::Watch;
use serde_json::{json, Value};
use std::io::Write;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tracing::{debug, info};

/// Name of the program in messages, thread names and the socket unit (`dictate-actions.socket`).
pub const NAME: &str = "dictate-actions";
/// Fixed answer to a connection of another user.
pub const REFUSED: &str = "refused: dictate-actions serves only the user who runs it";
/// Fixed answer to a request that names another configuration file than the one this program reads (field `config`).
pub const OTHER_CONFIG: &str = "refused: dictate-actions reads another configuration file than the request names";
/// Fixed answer when [`MAX_CONNECTIONS`] are open.
pub const BUSY: &str = "busy: dictate-actions serves too many connections";
/// `features.actions` is off.
pub const ACTIONS_OFF: &str = "Text actions are off (Settings › Tools › Text actions)";
/// `palette.enabled` is off (the sources `clipboard` and `question`); the text of the palette in dictation.
pub const PALETTE_OFF: &str = "The command palette is off (Settings › Tools › Command palette)";
/// An id that is not the one of the current session.
pub const UNKNOWN_SELECTION: &str = "Unknown or expired selection, select again";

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
    /// Life of a session without use ([`crate::store::TTL`]; tests shorter)
    pub ttl: Duration,
}

impl Options {
    /// The file `config`, the uid of this process and the life [`crate::store::TTL`].
    pub fn new(config: PathBuf) -> Options {
        Options { config, owner: dictate_socket::own_uid(), ttl: crate::store::TTL }
    }

    fn service(&self) -> Service {
        Service { name: NAME, owner: self.owner, refused: REFUSED, busy: BUSY }
    }
}

/// The program behind the socket: its options and the one session of the text actions, shared by all connections.
pub struct Actions {
    opts: Options,
    store: Store,
    _sweeper: Sweeper,
}

impl Actions {
    /// The store of the session with its expiry thread.
    pub fn new(opts: Options) -> std::io::Result<Actions> {
        let (store, sweeper) = Store::start(opts.ttl)?;
        Ok(Actions { opts, store, _sweeper: sweeper })
    }
}

impl Handler for Actions {
    fn handle(&self, line: &[u8], peer: &dyn Fn() -> Option<UnixStream>) -> Option<Value> {
        Some(handle(line, self, peer))
    }
}

/// Binds `path` without socket activation ([`dictate_socket::server::bind`]).
pub fn bind(path: &Path) -> std::io::Result<(UnixListener, std::fs::File)> {
    dictate_socket::server::bind(path, NAME)
}

/// The listening socket of `dictate-actions.socket`, `Ok(None)` without socket activation.
pub fn activated() -> Result<Option<UnixListener>, String> {
    dictate_socket::server::activated(NAME)
}

/// Serves `listener` until `stop` is set ([`dictate_socket::server::serve`]).
pub fn serve(listener: UnixListener, opts: Options, stop: Arc<AtomicBool>) -> std::io::Result<()> {
    let service = opts.service();
    dictate_socket::server::serve(listener, service, Arc::new(Actions::new(opts)?), stop);
    Ok(())
}

/// A server on its own thread, for the tests of both sides: stops and removes its socket when dropped.
pub struct Running(dictate_socket::server::Running);

impl Running {
    /// Binds `path` ([`bind`]) and serves with `opts` until dropped.
    pub fn start(path: &Path, opts: Options) -> std::io::Result<Running> {
        let service = opts.service();
        dictate_socket::server::Running::start(path, service, Actions::new(opts)?).map(Running)
    }

    pub fn path(&self) -> &Path {
        self.0.path()
    }
}

/// `{"ok": true, ...fields}`
fn data(mut v: Value) -> Value {
    if let Some(o) = v.as_object_mut() {
        o.insert("ok".into(), Value::Bool(true));
    }
    v
}

/// An error that belongs to a field of the configuration (`field`, as `actions.max_chars`).
fn field_err(msg: impl Into<String>, field: &str) -> Value {
    let mut v = err(msg);
    v["field"] = json!(field);
    v
}

/// Takes the string field `key` out of `v` (so that it can be wiped after use).
fn take_str(v: &mut Value, key: &str) -> Option<String> {
    match v.get_mut(key).map(Value::take) {
        Some(Value::String(s)) => Some(s),
        _ => None,
    }
}

/// A required string field, trimmed and not empty, with the message of the protocol of dictation.
fn required(v: &mut Value, cmd: &str, name: &str) -> Result<String, Value> {
    take_str(v, name).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).ok_or_else(|| err(format!("{cmd} needs \"{name}\"")))
}

/// Answer to one request line. `peer` gives a copy of the connection, for the hang-up watch and the `delta` lines.
pub fn handle(line: &[u8], a: &Actions, peer: &dyn Fn() -> Option<UnixStream>) -> Value {
    // the parse error of serde_json names line and column, never the text
    let mut req: Value = match serde_json::from_slice(line) {
        Ok(v @ Value::Object(_)) => v,
        Ok(_) => return err("a request is a JSON object"),
        Err(e) => return err(format!("invalid request ({:?} error at column {})", e.classify(), e.column())),
    };
    let cmd = req.get("cmd").and_then(Value::as_str).unwrap_or_default().to_string();
    // The caller names the configuration file it uses: if this program reads another one, nothing is stored and nothing
    // goes to a provider (as `dictate-text`, re-check of block 8, R3)
    if let Some(named) = req.get("config") {
        if !named.as_str().is_some_and(|n| same_file(Path::new(n), &a.opts.config)) {
            if let Some(mut t) = take_str(&mut req, "text") {
                wipe(&mut t);
            }
            debug!("refused: the request names another configuration file");
            return json!({"ok": false, "error": OTHER_CONFIG, "other_config": true});
        }
    }
    let reply = match cmd.as_str() {
        "act_grab" => match take_str(&mut req, "text") {
            None => err("act_grab needs \"text\""),
            Some(text) => {
                let text = SecretText::new(text);
                let app = take_str(&mut req, "app").map(|a| a.trim().to_string()).filter(|a| !a.is_empty());
                match req.get("source").map(|s| s.as_str().and_then(Source::parse)) {
                    None => act_grab(text, app, Source::Selection, a),
                    Some(Some(source)) => act_grab(text, app, source, a),
                    Some(None) => err("act_grab \"source\" must be \"selection\", \"clipboard\" or \"question\""),
                }
            }
        },
        "act_run" => match (required(&mut req, "act_run", "id"), required(&mut req, "act_run", "action")) {
            (Ok(id), Ok(action)) => act_run(&id, &action, a, peer),
            (Err(e), _) | (_, Err(e)) => e,
        },
        "act_cancel" => match required(&mut req, "act_cancel", "id") {
            Ok(id) => {
                if parse_id(&id).is_some_and(|id| a.store.cancel(id)) {
                    info!("act cancel");
                }
                // idempotent: without a running call (done, replaced, expired) there is nothing to cancel
                data(json!({}))
            }
            Err(e) => e,
        },
        "act_result" => match required(&mut req, "act_result", "id") {
            Ok(id) => match parse_id(&id).ok_or(ResultError::Unknown).and_then(|id| a.store.result(id)) {
                Ok(r) => data(json!({"text": r.text.as_str(), "output": r.output.as_str(), "truncated": r.truncated, "action": r.action})),
                Err(ResultError::Unknown) => err(UNKNOWN_SELECTION),
                Err(ResultError::NotReady) => err("No result yet"),
            },
            Err(e) => e,
        },
        "act_clear" => {
            if let Some(id) = req.get("id") {
                if let Some(id) = id.as_str().and_then(parse_id) {
                    a.store.clear_if_current(id);
                }
            } else {
                a.store.clear();
            }
            data(json!({}))
        }
        "" => err("missing field cmd"),
        _ => err("unknown request"),
    };
    if let Some(mut t) = take_str(&mut req, "text") {
        wipe(&mut t);
    }
    reply
}

/// Ids are decimal numbers as strings (`"7"`); anything else is unknown.
fn parse_id(id: &str) -> Option<u64> {
    id.trim().parse().ok()
}

/// The configuration of the moment, or the error reply.
fn config(a: &Actions) -> Result<Config, Value> {
    Config::load(&a.opts.config).map_err(|e| err(format!("configuration: {e}")))
}

/// The AI target as resolved, with the host for the preview; an error as the reply.
fn target(ai: &dictate_ai::AiCfg) -> Result<(TargetKey, String), Value> {
    dictate_ai::resolve(ai).map_err(|e| err(format!("AI error: {e}")))?;
    let (protocol, base) = ai.resolved();
    let host = dictate_ai::parse_endpoint(&base).map(|e| e.host).unwrap_or_default();
    Ok((TargetKey { protocol, base, cloud: ai.is_cloud() }, host))
}

/// A note when the answer of a growing action (`chars` characters for `input` characters of selection) is longer than its
/// target [`dictate_ai::refine_target_chars`]; else `None`.
fn long_note(input: usize, chars: usize) -> Option<String> {
    (chars > dictate_ai::refine_target_chars(input)).then(|| {
        let factor = chars as f64 / input.max(1) as f64;
        format!("Longer than aimed for: {factor:.1} times the selection (target at most {} times). Check it before replacing.", dictate_ai::REFINE_GROWTH)
    })
}

fn too_long(source: Source, chars: usize, max: usize) -> Value {
    let what = match source {
        Source::Selection => "Selection",
        Source::Clipboard => "Clipboard text",
        Source::Question => "Question",
    };
    field_err(format!("{what} too long: {chars} characters, at most {max} (Settings › Tools › Text actions)"), "actions.max_chars")
}

/// The kinds for messages: "Private key, GitHub token"
fn describe_secrets(kinds: &[&str]) -> String {
    kinds.iter().map(|k| dictate_guard::secrets::describe(k).unwrap_or(k)).collect::<Vec<_>>().join(", ")
}

/// The switch of the source: the selection belongs to the text actions, clipboard and question to the command palette.
fn source_off(cfg: &Config, source: Source) -> Option<Value> {
    if source.is_palette() {
        (!cfg.palette.enabled).then(|| err(PALETTE_OFF))
    } else {
        (!cfg.features.actions).then(|| err(ACTIONS_OFF))
    }
}

/// The actions of a session: the catalogue for the selection, else the one action of the palette.
fn source_actions(cfg: &Config, source: Source) -> Vec<Action> {
    match catalog::source_action(cfg, source) {
        Some(a) => vec![a],
        None => catalog::catalog(cfg),
    }
}

/// Model of an action: for the selection `actions.model` (AI modes their own), for the palette `palette.model` (empty =
/// the default of the server, the same chain as the palette's AI path).
fn source_model<'a>(cfg: &'a Config, source: Source, mode: Option<&str>) -> &'a str {
    if source.is_palette() {
        cfg.palette.model_for(&cfg.ai)
    } else {
        cfg.actions.model_for(mode, &cfg.ai)
    }
}

/// `actions.secrets = "block"` holds only for selections; the palette blocks the cloud on a secret and allows local
/// servers (as `pal_ask`, PLAN-palette.md "Secrets").
fn block_all_secrets(cfg: &Config, source: Source) -> bool {
    !source.is_palette() && cfg.actions.secrets == "block"
}

/// `act_grab`: check the text and keep it as the new session (the previous one is cleared in any case). For the clipboard
/// this is the preview: it is sent only with `act_run`, after the confirmation in the panel.
fn act_grab(text: SecretText, app: Option<String>, source: Source, a: &Actions) -> Value {
    a.store.clear();
    let cfg = match config(a) {
        Ok(c) => c,
        Err(r) => return r,
    };
    if let Some(r) = source_off(&cfg, source) {
        return r;
    }
    if text.as_str().trim().is_empty() {
        return err(match source {
            Source::Selection => "Nothing selected",
            Source::Clipboard => "The clipboard is empty",
            Source::Question => "Nothing to ask",
        });
    }
    let chars = text.as_str().chars().count();
    if chars > cfg.actions.max_chars {
        return too_long(source, chars, cfg.actions.max_chars);
    }
    let (target, host) = match target(&cfg.ai) {
        Ok(t) => t,
        Err(r) => return r,
    };
    let lines = text.as_str().lines().count();
    let secret = dictate_guard::secrets::scan(text.as_str());
    let blocked = !secret.is_empty() && (target.cloud || block_all_secrets(&cfg, source));
    let replace_ok = !source.is_palette() && app.as_deref().is_some_and(|a| !cfg.actions.is_terminal(a));
    let cloud = target.cloud;
    // blocked: the text is not kept at all (`text` overwrites itself when it is dropped)
    let id = a.store.grab(NewSelection { text: (!blocked).then_some(text), chars, target, secret: secret.clone(), source });
    let actions: Vec<Value> = source_actions(&cfg, source)
        .iter()
        .map(|act| {
            json!({
                "key": act.key.to_string(),
                "name": act.name,
                "label": act.label,
                "output": act.output.as_str(),
                "allowed": !blocked,
                "model": source_model(&cfg, source, act.mode.as_deref()),
            })
        })
        .collect();
    info!("act grab ({}): {chars} chars, {lines} lines, cloud={cloud}, secrets {secret:?}, blocked={blocked}, replace_ok={replace_ok}", source.as_str());
    data(json!({
        "id": id.to_string(),
        "source": source.as_str(),
        "chars": chars,
        "lines": lines,
        "target": {"host": host, "model": source_model(&cfg, source, None), "cloud": cloud},
        "secret": secret,
        "blocked": blocked,
        "replace_ok": replace_ok,
        "actions": actions,
    }))
}

/// Writes one line (without `\n`) on the connection of a request, before its reply.
type LineOut = Box<dyn FnMut(&str) -> std::io::Result<()> + Send>;

/// At most one `delta` line per interval (the first piece goes at once)
const DELTA_INTERVAL: Duration = Duration::from_millis(50);
/// From this much collected text the line goes out before the interval too
const DELTA_MAX_BYTES: usize = 4096;

/// What the writer of the intermediate lines managed (for the log)
#[derive(Default)]
struct DeltaStats {
    lines: usize,
    first_ms: Option<u128>,
}

/// The line `{"delta": text}` of a streamed answer (as `delta_line` of the protocol of dictation).
fn delta_line(text: &str) -> String {
    json!({ "delta": text }).to_string()
}

/// Writer of the intermediate lines of `act_run` on its own thread: bundles the pieces of `ask`, so the panel is not
/// flooded with thousands of lines. The first piece and each after a pause of [`DELTA_INTERVAL`] go out at once (time to
/// the first text), else at most one line per interval, sooner from [`DELTA_MAX_BYTES`]. Ends when the sender drops and
/// then writes the rest, so always before the reply line. If writing fails (the client is gone), the AI call is cancelled
/// through `cancel` and the rest is only dropped.
fn send_deltas(rx: Receiver<String>, mut out: LineOut, cancel: CancelFlag, started: Instant) -> DeltaStats {
    let mut stats = DeltaStats::default();
    let mut pending = String::new();
    let mut last_sent: Option<Instant> = None;
    let mut broken = false;
    let mut flush = |pending: &mut String, stats: &mut DeltaStats, broken: &mut bool| {
        if !*broken {
            let mut line = delta_line(pending);
            if out(&line).is_ok() {
                stats.lines += 1;
                stats.first_ms.get_or_insert(started.elapsed().as_millis());
            } else {
                *broken = true;
                cancel.store(true, Ordering::Relaxed);
            }
            wipe(&mut line);
        }
        wipe(pending);
    };
    loop {
        let next = match last_sent {
            Some(t) if !pending.is_empty() => match rx.recv_timeout((t + DELTA_INTERVAL).saturating_duration_since(Instant::now())) {
                Ok(s) => Some(s),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => break,
            },
            _ => match rx.recv() {
                Ok(s) => Some(s),
                Err(_) => break,
            },
        };
        if let Some(mut s) = next {
            pending.push_str(&s);
            wipe(&mut s);
        }
        let due = last_sent.is_none_or(|t| t.elapsed() >= DELTA_INTERVAL) || pending.len() >= DELTA_MAX_BYTES;
        if due && !pending.is_empty() {
            flush(&mut pending, &mut stats, &mut broken);
            last_sent = Some(Instant::now());
        }
    }
    if !pending.is_empty() {
        flush(&mut pending, &mut stats, &mut broken);
    }
    stats
}

/// A writer of lines on the connection of the request (a copy of it), each line wiped after writing.
fn line_writer(peer: &dyn Fn() -> Option<UnixStream>) -> Option<LineOut> {
    let mut s = peer()?;
    Some(Box::new(move |l: &str| {
        let mut line = String::with_capacity(l.len() + 1);
        line.push_str(l);
        line.push('\n');
        let r = s.write_all(line.as_bytes());
        wipe(&mut line);
        r
    }))
}

/// Free request of an action with a streamed answer: pieces go to the client as intermediate lines through
/// [`send_deltas`]. Without a writer (the connection cannot be copied) or a thread, without streaming.
fn ask_streamed(
    ai: &dictate_ai::AiCfg,
    model: &str,
    prompt: &str,
    text: &str,
    opts: dictate_ai::AskOpts,
    cancel: &CancelFlag,
    peer: &dyn Fn() -> Option<UnixStream>,
) -> (Result<dictate_ai::Answer, AiError>, DeltaStats) {
    let plain = |opts| (dictate_ai::ask(ai, Some(model), prompt, text, &opts, Some(cancel)), DeltaStats::default());
    let Some(out) = line_writer(peer) else { return plain(opts) };
    let (tx, rx) = mpsc::channel::<String>();
    let (c, started) = (cancel.clone(), Instant::now());
    let Ok(writer) = std::thread::Builder::new().name("dictate-act-delta".into()).spawn(move || send_deltas(rx, out, c, started)) else {
        return plain(opts);
    };
    let r = {
        let send = |d: &str| {
            let _ = tx.send(d.to_string());
        };
        dictate_ai::ask(ai, Some(model), prompt, text, &opts.on_delta(&send), Some(cancel))
    };
    drop(tx);
    (r, writer.join().unwrap_or_default())
}

/// The name of an action for the log: an AI mode of the user has a name from the configuration (`mode_for_log`).
fn for_log(action: &str) -> String {
    match action.strip_prefix("mode:") {
        Some(mode) => format!("mode:{}", dictate_ai::mode_for_log(mode)),
        None => action.to_string(),
    }
}

/// `act_run`: an action on the kept session. Checks switch, target and block against the settings of the moment, calls
/// the AI (modes through `rewrite_as`, else `ask`) and keeps the result for `act_result`. If the client hangs up during
/// the call, it is cancelled.
///
/// Free actions (`ask`) stream: `{"delta":"…"}` lines come before the reply. AI modes do not: their answer is a
/// replacement text that is checked and cleaned only as a whole (cut off = error, length against the input, preamble and
/// enclosing quotes recognisable only at the end, line breaks flattened by their total number). Streamed pieces would not
/// be the final text or would be dropped afterwards; the panel shows the waiting time until the checked result.
fn act_run(id: &str, action: &str, a: &Actions, peer: &dyn Fn() -> Option<UnixStream>) -> Value {
    let Some(id) = parse_id(id) else {
        return err(UNKNOWN_SELECTION);
    };
    let cfg = match config(a) {
        Ok(c) => c,
        Err(r) => return r,
    };
    let Some(source) = a.store.source(id) else {
        return err(UNKNOWN_SELECTION);
    };
    if let Some(r) = source_off(&cfg, source) {
        a.store.clear();
        return r;
    }
    let Some(act) = source_actions(&cfg, source).into_iter().find(|x| x.name == action) else {
        return err(format!("Unknown action \"{action}\""));
    };
    let (target, _) = match target(&cfg.ai) {
        Ok(t) => t,
        Err(r) => return r,
    };
    // the secret filter against the server of the moment: if the target changed since the grab, the check no longer
    // holds (`TargetChanged`); otherwise a secret blocks the cloud as at grab time
    let ticket = match a.store.begin_run(id, &target, block_all_secrets(&cfg, source)) {
        Ok(t) => t,
        Err(RunError::Unknown) => return err(UNKNOWN_SELECTION),
        Err(RunError::TargetChanged) => return err("AI server changed, select again"),
        Err(RunError::Blocked(kinds)) => {
            let what = match source {
                Source::Selection => "the selection contains",
                Source::Clipboard => "the clipboard contains",
                Source::Question => "the question contains",
            };
            let mut r = err(format!("Blocked: {what} secrets ({})", describe_secrets(&kinds)));
            r["secret"] = json!(kinds);
            return r;
        }
    };
    if ticket.chars > cfg.actions.max_chars {
        a.store.finish_run(id, ticket.seq, None);
        return too_long(source, ticket.chars, cfg.actions.max_chars);
    }
    let model = source_model(&cfg, source, act.mode.as_deref());
    let timeout_ms = cfg.actions.timeout_ms;
    let started = Instant::now();
    // the client hangs up (panel closed, the daemon's forward closed): the call is cancelled, also for the AI modes
    let watch = Watch::start(peer(), ticket.cancel.clone(), None);
    let mut stats = DeltaStats::default();
    let r = match &act.mode {
        // AI mode: the same prompt and the same checks as for dictation, the time limit of the text actions
        Some(mode) => {
            let mut ai = cfg.ai.clone();
            ai.timeout_ms = timeout_ms;
            dictate_ai::rewrite_as(&ai, model, mode, ticket.text.as_str(), Some(&ticket.cancel)).map(|t| (t, false))
        }
        None => {
            let opts = dictate_ai::AskOpts::new(timeout_ms, catalog::max_tokens(act.output, act.grows, ticket.chars));
            // growing action (Refine prompt): with the length limit of this selection at the end of the system prompt
            let prompt = act.prompt_for(ticket.chars);
            let (r, s) = ask_streamed(&cfg.ai, model, &prompt, ticket.text.as_str(), opts, &ticket.cancel, peer);
            stats = s;
            r.map(|x| (x.text, x.truncated))
        }
    };
    drop(watch);
    let ms = started.elapsed().as_millis();
    let streamed = match stats.first_ms {
        Some(first) => format!(", {} delta lines, first after {first} ms", stats.lines),
        None => String::new(),
    };
    match r {
        Ok((text, truncated)) => {
            // control characters except `\n`/`\t` out: the result may be typed
            let text = SecretText::new(dictate_ai::strip_controls(&text));
            let chars = text.as_str().chars().count();
            let result = ActResult { action: act.name.clone(), output: act.output, text: text.clone(), truncated };
            if !a.store.finish_run(id, ticket.seq, Some(result)) {
                // cancelled, replaced or cleared meanwhile
                info!("act run {}: cancelled after {ms} ms", for_log(&act.name));
                return cancelled();
            }
            let mut reply = data(json!({"text": text.as_str(), "output": act.output.as_str(), "truncated": truncated}));
            // a growing action (Refine prompt) above its target but below the hard limit (`max_tokens`): show it and say
            // so, instead of throwing away a usable, somewhat long prompt as an error; the user decides
            if let Some(n) = act.grows.then(|| long_note(ticket.chars, chars)).flatten().filter(|_| !truncated) {
                reply["note"] = json!(n);
            }
            // changes to mark in the panel; the pieces are overwritten right after they went into the JSON
            let mut marked = String::new();
            if act.output == Output::Replace && act.marks && !truncated {
                if let Some(mut d) = crate::diff::words(ticket.text.as_str(), text.as_str()) {
                    reply["diff"] = d.iter().map(|(op, s)| json!([op.as_str(), s])).collect();
                    marked = format!(", diff with {} pieces", d.len());
                    for (_, s) in &mut d {
                        wipe(s);
                    }
                }
            }
            info!(
                "act run {}: {} -> {chars} chars{} in {ms} ms{streamed}{marked}",
                for_log(&act.name),
                ticket.chars,
                if truncated { " (truncated)" } else { "" }
            );
            reply
        }
        Err(AiError::Cancelled) => {
            a.store.finish_run(id, ticket.seq, None);
            info!("act run {}: cancelled after {ms} ms", for_log(&act.name));
            cancelled()
        }
        Err(e) => {
            a.store.finish_run(id, ticket.seq, None);
            info!("act run {}: failed after {ms} ms", for_log(&act.name));
            err(match e {
                AiError::Timeout(t) => format!("AI timeout after {} s", t.div_ceil(1000)),
                // never server text to the panel (as `pal_ask`): another endpoint could otherwise write anything into it
                e => format!("AI error: {}", e.client_text()),
            })
        }
    }
}

fn cancelled() -> Value {
    let mut r = err("Cancelled");
    r["cancelled"] = json!(true);
    r
}

#[cfg(test)]
mod tests;
