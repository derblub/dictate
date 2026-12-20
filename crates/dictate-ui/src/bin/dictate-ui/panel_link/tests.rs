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

//! The panel session over a real control socket ([`CtlServer`]) with a stand-in for the main thread: the automaton and
//! the writers are the real ones, the output thread and niri are fakes.

use super::*;
use crate::link::CtlServer;
use crate::output::Still;
use crate::test_dir::TestDir;
use dictate_socket::panel::{Link, LinkErr, KIND_ACTIONS};
use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

type Log = Arc<Mutex<Vec<String>>>;

fn dir(tag: &str) -> TestDir {
    TestDir::at(std::env::temp_dir().join(format!("dictate-ui-panel-{tag}-{}", std::process::id())))
}

/// The main thread of the overlay, played: [`Sessions`] with fake output (the selection is `hallo welt` once the focused
/// window belongs to `focused_pid`). `Msg::Quit` stands for the lock, `Msg::OverlayClick` for a shortcut of a panel of
/// the overlay. The other effects are recorded
fn main_thread(rx: async_channel::Receiver<Msg>, tx: async_channel::Sender<Msg>, focused_pid: u32) -> Log {
    let log: Log = Arc::default();
    let rec = log.clone();
    std::thread::spawn(move || {
        let mut s = Sessions::default();
        let current = s.current();
        while let Ok(m) = rx.recv_blocking() {
            let effects = match m {
                Msg::Link(m) => {
                    if matches!(m, LinkMsg::Open { .. }) {
                        s.start.meta = serde_json::json!({"source":"selection","lock_off":false});
                    }
                    s.handle(m, false, false)
                }
                Msg::Quit => s.lock(),
                Msg::OverlayClick => s.own_panel_asked().1,
                _ => vec![],
            };
            for e in effects {
                let mut rec = rec.lock().unwrap();
                match e {
                    Effect::Output { blocked } => rec.push(format!("output blocked {blocked}")),
                    Effect::StartRead { id, pid } => {
                        let res = read_for(id, pid, &current, &|p| Ok(p == focused_pid), &|| Ok(SecretText::new("hallo welt".into())));
                        let _ = tx.send_blocking(Msg::Link(LinkMsg::ReadDone { id, res }));
                    }
                    Effect::StartCopy { id, text } => {
                        let copied = std::cell::RefCell::new(None);
                        let res = copy_for(id, &current, text, &|t| {
                            *copied.borrow_mut() = Some(t.as_str().to_string());
                            Ok(())
                        });
                        if let Some(c) = copied.take() {
                            rec.push(format!("copy {c}"));
                        }
                        let _ = tx.send_blocking(Msg::Link(LinkMsg::CopyDone { id, res, chars: 0 }));
                    }
                    Effect::Replace { text, window } => rec.push(format!("replace {window} {}", text.as_str())),
                    Effect::CloseOwn => rec.push("close own".into()),
                    other => panic!("written by Sessions: {other:?}"),
                }
            }
        }
    });
    log
}

/// One line on a fresh connection, and the reply line
fn raw(path: &Path, line: &str) -> String {
    let mut s = UnixStream::connect(path).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    // the server may answer and hang up before the line is written (another uid; a first line longer than it reads)
    let _ = writeln!(s, "{line}");
    let mut reply = String::new();
    BufReader::new(&s).read_line(&mut reply).unwrap();
    reply.trim().to_string()
}

fn is_open_reply(line: &str) -> bool {
    let reply: Value = serde_json::from_str(line).unwrap();
    reply["ok"] == true && reply["session"].as_u64().is_some_and(|id| id > 0)
}

/// The requests of a session, each as a first line
const REQUESTS: [&str; 6] = [
    r#"{"cmd":"read"}"#,
    r#"{"cmd":"replace","window":7,"text":"neu"}"#,
    r#"{"cmd":"copy","text":"neu"}"#,
    r#"{"cmd":"close"}"#,
    r#"{"cmd":"chosen"}"#,
    r#"{"cmd":"settings"}"#,
];

fn server(tag: &str, uid: u32) -> (TestDir, PathBuf, CtlServer, async_channel::Sender<Msg>, async_channel::Receiver<Msg>) {
    let d = dir(tag);
    let path = d.join("ui.sock");
    let (tx, rx) = async_channel::unbounded::<Msg>();
    let server = CtlServer::bind_for(path.clone(), tx.clone(), uid).unwrap();
    (d, path, server, tx, rx)
}

/// Waits until `log` holds `want` (the main thread records after it wrote the reply), at most ten seconds
fn wait_for(log: &Log, want: &[&str]) {
    let until = Instant::now() + Duration::from_secs(10);
    while *log.lock().unwrap() != want && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(*log.lock().unwrap(), want);
}

fn closed_log() -> (Log, impl Fn(&str) + Send + 'static) {
    let log: Log = Arc::default();
    let rec = log.clone();
    (log, move |reason: &str| rec.lock().unwrap().push(reason.to_string()))
}

#[test]
fn each_request_is_refused_without_a_session() {
    let (_d, path, _server, _tx, rx) = server("nosession", dictate_socket::own_uid());
    let long = format!(r#"{{"cmd":"replace","window":7,"text":"{}"}}"#, "x".repeat(1000));
    for line in REQUESTS.iter().copied().chain([long.as_str(), r#"{"cmd":"bogus"}"#]) {
        assert_eq!(raw(&path, line), r#"{"error":"no panel session","ok":false}"#, "{}", line);
    }
    assert!(rx.try_recv().is_err(), "a request without a session must not reach the main thread");
}

#[test]
fn each_request_is_refused_from_another_uid() {
    let (_d, path, _server, _tx, rx) = server("otheruid", dictate_socket::own_uid().wrapping_add(1));
    let open = r#"{"cmd":"panel_open","kind":"actions"}"#;
    for line in REQUESTS.iter().copied().chain([open]) {
        assert_eq!(raw(&path, line), format!("error {}", crate::protocol::peer::REFUSED));
    }
    let e = Link::open(&path, KIND_ACTIONS, |_| {}).err().expect("refused");
    assert_eq!(e, LinkErr::Refused(crate::protocol::peer::REFUSED.to_string()));
    assert!(rx.try_recv().is_err(), "a request of another uid must not reach the main thread");
}

#[test]
fn a_session_reads_copies_replaces_and_closes() {
    let (_d, path, _server, tx, rx) = server("session", dictate_socket::own_uid());
    let log = main_thread(rx, tx, std::process::id());
    let mut link = Link::open(&path, KIND_ACTIONS, |_| {}).unwrap();
    assert!(link.session() > 0);
    // a session is its connection: the same request on another connection is refused
    assert_eq!(raw(&path, REQUESTS[0]), r#"{"error":"no panel session","ok":false}"#);
    let (source, text) = link.read().unwrap();
    assert_eq!((source.as_str(), text.as_str()), ("selection", "hallo welt"));
    assert_eq!(link.read().unwrap_err(), LinkErr::Refused("the text was read already".into()));
    link.copy(SecretText::new("kopie".into())).unwrap();
    link.replace(7, SecretText::new("neu".into())).unwrap();
    link.close();
    wait_for(&log, &["output blocked true", "copy kopie", "output blocked false", "replace 7 neu", "output blocked false"]);
}

#[test]
fn the_selection_needs_the_focused_panel_window_of_the_session() {
    let (_d, path, _server, tx, rx) = server("focus", dictate_socket::own_uid());
    let _log = main_thread(rx, tx, std::process::id().wrapping_add(1));
    let mut link = Link::open(&path, KIND_ACTIONS, |_| {}).unwrap();
    assert_eq!(link.read().unwrap_err(), LinkErr::Refused("The panel window does not have the focus".into()));
    assert_eq!(link.copy(SecretText::new("x".into())).unwrap_err(), LinkErr::Refused("nothing was read in this session".into()));
    assert_eq!(link.replace(7, SecretText::new("x".into())).unwrap_err(), LinkErr::Refused("nothing was read in this session".into()));
}

#[test]
fn one_panel_at_a_time_and_the_lock_end_a_session() {
    let (_d, path, _server, tx, rx) = server("one", dictate_socket::own_uid());
    let _log = main_thread(rx, tx.clone(), std::process::id());
    // a second panel_open closes the open session and is refused (the shortcut toggles)
    let (closed, on_closed) = closed_log();
    let mut first = Link::open(&path, KIND_ACTIONS, on_closed).unwrap();
    let e = Link::open(&path, KIND_ACTIONS, |_| {}).err().expect("refused");
    assert_eq!(e, LinkErr::Refused("a panel was open; it was closed".into()));
    assert_eq!(first.read().unwrap_err(), LinkErr::Closed("toggled".into()));
    assert_eq!(*closed.lock().unwrap(), ["toggled"]);
    // the lock ends the session, also with a read done
    let (closed, on_closed) = closed_log();
    let mut link = Link::open(&path, KIND_ACTIONS, on_closed).unwrap();
    link.read().unwrap();
    tx.send_blocking(Msg::Quit).unwrap();
    wait_for(&closed, &["locked"]);
    assert_eq!(link.copy(SecretText::new("x".into())).unwrap_err(), LinkErr::Closed("locked".into()));
    // a panel of the overlay is asked for
    let (closed, on_closed) = closed_log();
    let _link = Link::open(&path, KIND_ACTIONS, on_closed).unwrap();
    tx.send_blocking(Msg::OverlayClick).unwrap();
    wait_for(&closed, &["another_panel"]);
    // after all that a new session opens
    Link::open(&path, KIND_ACTIONS, |_| {}).unwrap().close();
}

/// The examples of `docs/interfaces/actions.jsonl` for this socket (`"socket": "ui.sock"`), step by step on one
/// connection; `focus` says whether the focused window is the panel window of the session's process
#[test]
fn the_examples_of_the_interface_on_ui_sock() {
    let mut n = 0;
    for line in include_str!("../../../../../../docs/interfaces/actions.jsonl").lines().filter(|l| !l.trim().is_empty()) {
        let ex: Value = serde_json::from_str(line).unwrap();
        if ex["socket"] != "ui.sock" {
            continue;
        }
        let case = ex["case"].as_str().unwrap();
        let (_d, path, _server, tx, rx) = server(&format!("example{n}"), dictate_socket::own_uid());
        let focused = if ex["focus"] == "panel" { std::process::id() } else { std::process::id().wrapping_add(1) };
        let _log = main_thread(rx, tx, focused);
        let s = UnixStream::connect(&path).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let mut replies = BufReader::new(s.try_clone().unwrap());
        for step in ex["steps"].as_array().unwrap() {
            writeln!(&s, "{}", step["request"]).unwrap();
            let mut got = String::new();
            replies.read_line(&mut got).unwrap();
            let got: Value = serde_json::from_str(&got).unwrap_or_else(|e| panic!("{case}: {e}: {got:?}"));
            let mut want = step["reply"].clone();
            if want["session"] == "$SESSION" {
                assert!(got["session"].as_u64().is_some_and(|n| n > 0), "{case}: {got}");
                want["session"] = got["session"].clone();
            }
            assert_eq!(got, want, "{case}: {}", step["request"]);
        }
        n += 1;
    }
    assert_eq!(n, 4, "examples on ui.sock");
}

/// As the built-in panel did before it grabbed or copied (`act.rs`): a read or copy whose session ended while it waited
/// (lock, close) neither reads the selection nor fills the clipboard
#[test]
fn nothing_is_read_or_copied_for_a_session_that_ended() {
    let current = AtomicU64::new(2);
    let touched = std::cell::Cell::new(false);
    let read = || {
        touched.set(true);
        Ok(SecretText::new("x".into()))
    };
    let res = read_for(1, 7, &current, &|_| Ok(true), &read);
    assert_eq!(res.err().as_deref(), Some(ENDED));
    let res = copy_for(1, &current, SecretText::new("x".into()), &|_| {
        touched.set(true);
        Ok(())
    });
    assert_eq!(res.err().as_deref(), Some(ENDED));
    assert!(!touched.get(), "nothing was read or copied");
    // the open session itself
    current.store(1, Ordering::SeqCst);
    assert_eq!(read_for(1, 7, &current, &|_| Ok(true), &read).unwrap().as_str(), "x");
    assert!(touched.get());
}

/// Review of block 9c-2b-1, S5: the read asks niri for the panel window (`app_id` of `dictate-gtk-panel`) of the process of
/// the session, reads only after a yes, and gives the output thread the check of the session
#[test]
fn the_read_asks_for_the_panel_window_of_the_session_process() {
    let current = Arc::new(AtomicU64::new(3));
    let asked = std::cell::RefCell::new(Vec::new());
    let read_with = |still: Still| {
        // the check of the output thread follows the open session
        let before = still();
        current.store(0, Ordering::SeqCst);
        let after = still();
        current.store(3, Ordering::SeqCst);
        assert_eq!((before, after), (true, false));
        Ok(SecretText::new("x".into()))
    };
    let res = read_task(
        3,
        4242,
        &current,
        &|app, pid| {
            asked.borrow_mut().push((app.to_string(), pid));
            Ok(true)
        },
        &read_with,
    );
    assert_eq!(res.unwrap().as_str(), "x");
    assert_eq!(*asked.borrow(), [(dictate_gtk_panel::APP_ID.to_string(), 4242)]);
    assert!(!dictate_gtk_panel::APP_ID.is_empty());
    // another window has the focus: nothing is read
    let read = std::cell::Cell::new(false);
    let res = read_task(3, 4242, &current, &|_, _| Ok(false), &|_| {
        read.set(true);
        Ok(SecretText::default())
    });
    assert_eq!(res.err().as_deref(), Some("The panel window does not have the focus"));
    assert!(!read.get(), "nothing was read");
}

/// Review of block 9c-2b-1, S5 and N3: the copy gets the check of the output thread, and nothing is copied for a session
/// that ended
#[test]
fn the_copy_gets_the_check_of_the_output_thread() {
    let current = Arc::new(AtomicU64::new(3));
    let seen = std::cell::Cell::new(None);
    let res = copy_task(3, &current, SecretText::new("kopie".into()), &|t, still| {
        assert_eq!(t.as_str(), "kopie");
        seen.set(Some(still()));
        current.store(0, Ordering::SeqCst);
        seen.set(seen.get().map(|b: bool| b && !still()));
        Ok(())
    });
    assert_eq!((res, seen.get()), (Ok(()), Some(true)));
    // the session ended: the copy does not even start
    let res = copy_task(3, &current, SecretText::new("kopie".into()), &|_, _| panic!("copied for a session that ended"));
    assert_eq!(res, Err(ENDED.to_string()));
}

/// The role of this test depends on the environment: with the socket in it, it is the panel program (a child process of
/// the test that starts it); without, it starts two such children. Review of block 9c-2b-1, S5 and the probe A2: the
/// process id of the session is the one of the process that connected, not the overlay's own
#[test]
fn the_session_pid_is_the_pid_of_the_connecting_process() {
    const SOCKET: &str = "DICTATE_TEST_PANEL_CHILD_SOCKET";
    const MARK: &str = "CHILD-RESULT:";
    if let Some(path) = std::env::var_os(SOCKET) {
        // the child: connect, ask for the selection, say what came
        let result = match Link::open(Path::new(&path), KIND_ACTIONS, |_| {}).and_then(|mut l| l.read()) {
            Ok((source, text)) => format!("{MARK} ok {source} {}", text.as_str()),
            Err(e) => format!("{MARK} err {e:?}"),
        };
        println!("{result}");
        return;
    }
    let name = format!("{}::the_session_pid_is_the_pid_of_the_connecting_process", module_path!().split_once("::").unwrap().1);
    // the window of `focused` has the focus: the child's own, or the one of this process
    let run = |tag: &str, child_is_focused: bool| -> String {
        let (_d, path, _server, tx, rx) = server(tag, dictate_socket::own_uid());
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name.as_str(), "--nocapture", "--test-threads=1"])
            .env(SOCKET, &path)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        // the opening of the child waits in the channel until the main thread runs
        let focused = if child_is_focused { child.id() } else { std::process::id() };
        let _log = main_thread(rx, tx, focused);
        let out = child.wait_with_output().unwrap();
        // libtest prints "test NAME ... " in front of the line of the child
        let said = String::from_utf8_lossy(&out.stdout).into_owned();
        said.lines().find_map(|l| l.find(MARK).map(|at| l[at..].to_string())).unwrap_or_else(|| "the child said nothing".into())
    };
    assert_eq!(run("childfocus", true), format!("{MARK} ok selection hallo welt"));
    // the focused window belongs to this process, not to the one that connected: refused
    assert_eq!(run("parentfocus", false), format!("{MARK} err Refused(\"The panel window does not have the focus\")"));
}

/// The first line of a connection is read up to [`crate::link::FIRST_LINE_MAX`] bytes with its newline (review of block
/// 9c-2b-1, N2): a `panel_open` of that length opens a session, one byte more is `no panel session`
#[test]
fn the_first_line_is_limited_to_its_documented_length() {
    let padded = |total: usize| {
        let base = r#"{"cmd":"panel_open","kind":"actions","pad":""}"#.len() + 1;
        format!(r#"{{"cmd":"panel_open","kind":"actions","pad":"{}"}}"#, "x".repeat(total - base))
    };
    for (tag, total, want) in [("cap", crate::link::FIRST_LINE_MAX, "opened"), ("capplus", crate::link::FIRST_LINE_MAX + 1, "refused")] {
        let (_d, path, _server, tx, rx) = server(tag, dictate_socket::own_uid());
        let _log = main_thread(rx, tx, std::process::id());
        let line = padded(total);
        assert_eq!(line.len() + 1, total);
        let reply = raw(&path, &line);
        match want {
            "opened" => assert!(is_open_reply(&reply), "{tag}: {reply}"),
            _ => assert_eq!(reply, r#"{"error":"no panel session","ok":false}"#, "{tag}"),
        }
    }
}

/// Review of block 9c-2b-1, N2: a request sent in the same write as `panel_open` is served, not lost with a buffer
#[test]
fn a_request_after_panel_open_in_the_same_write_is_served() {
    let (_d, path, _server, tx, rx) = server("pipelined", dictate_socket::own_uid());
    let _log = main_thread(rx, tx, std::process::id());
    let mut s = UnixStream::connect(&path).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    s.write_all(b"{\"cmd\":\"panel_open\",\"kind\":\"actions\"}\n{\"cmd\":\"read\"}\n").unwrap();
    let mut r = BufReader::new(&s);
    let (mut first, mut second) = (String::new(), String::new());
    r.read_line(&mut first).unwrap();
    r.read_line(&mut second).unwrap();
    assert!(is_open_reply(&first), "{first}");
    assert_eq!(second.trim(), r#"{"ok":true,"source":"selection","text":"hallo welt"}"#);
}
