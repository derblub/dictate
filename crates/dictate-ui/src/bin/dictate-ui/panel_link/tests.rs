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
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU32;
use std::sync::{Arc, Mutex};

type Log = Arc<Mutex<Vec<String>>>;
type TicketSlot = Arc<Mutex<Option<crate::launch::Ticket>>>;

const TEST_SECRET: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn dir(tag: &str) -> TestDir {
    TestDir::at(std::env::temp_dir().join(format!("dictate-ui-panel-{tag}-{}", std::process::id())))
}

fn issue_ticket(slot: &TicketSlot, pid: u32, secret: &str, until: Instant) {
    let start = crate::launch::Start {
        source: Source::Selection,
        question: SecretText::default(),
        meta: serde_json::json!({"source": "selection", "lock_off": false}),
    };
    *slot.lock().unwrap() = Some(crate::launch::Ticket::for_test(pid, SecretText::new(secret.into()), until, start));
}

fn open_admitted(path: &Path, slot: &TicketSlot, on_closed: impl Fn(&str) + Send + 'static) -> Result<Link, LinkErr> {
    issue_ticket(slot, std::process::id(), TEST_SECRET, Instant::now() + crate::launch::WAIT);
    Link::launched(path, SecretText::new(TEST_SECRET.into()), on_closed)
}

/// The main thread of the overlay, played: [`Sessions::admit`] with a real launch ticket slot and fake output (the
/// selection is `hallo welt` once the focused window belongs to `focused_pid`). `Msg::Quit` stands for the lock,
/// `Msg::OverlayClick` for a shortcut of a panel of the overlay. The other effects are recorded
fn main_thread(rx: async_channel::Receiver<Msg>, tx: async_channel::Sender<Msg>, focused_pid: u32, ticket: TicketSlot) -> Log {
    main_thread_with_focus(rx, tx, Arc::new(AtomicU32::new(focused_pid)), ticket)
}

fn main_thread_with_focus(rx: async_channel::Receiver<Msg>, tx: async_channel::Sender<Msg>, focused_pid: Arc<AtomicU32>, ticket: TicketSlot) -> Log {
    let log: Log = Arc::default();
    let rec = log.clone();
    std::thread::spawn(move || {
        let mut s = Sessions::default();
        let current = s.current();
        while let Ok(m) = rx.recv_blocking() {
            let effects = match m {
                Msg::Link(m) => {
                    let mut guard = ticket.lock().unwrap();
                    s.admit(&mut guard, m, false, false).1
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
                        let source = s.start.source;
                        let question = s.start.question.clone();
                        let res = read_for(id, pid, &current, &|p| Ok(p == focused_pid.load(Ordering::SeqCst)), &|| match source {
                            Source::Question => Ok(question.clone()),
                            _ => Ok(SecretText::new("hallo welt".into())),
                        });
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
    let ticket: TicketSlot = Arc::default();
    let log = main_thread(rx, tx, std::process::id(), ticket.clone());
    let mut link = open_admitted(&path, &ticket, |_| {}).unwrap();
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
    let ticket: TicketSlot = Arc::default();
    let _log = main_thread(rx, tx, std::process::id().wrapping_add(1), ticket.clone());
    let mut link = open_admitted(&path, &ticket, |_| {}).unwrap();
    assert_eq!(link.read().unwrap_err(), LinkErr::Refused("The panel window does not have the focus".into()));
    assert_eq!(link.copy(SecretText::new("x".into())).unwrap_err(), LinkErr::Refused("nothing was read in this session".into()));
    assert_eq!(link.replace(7, SecretText::new("x".into())).unwrap_err(), LinkErr::Refused("nothing was read in this session".into()));
}

#[test]
fn one_panel_at_a_time_and_the_lock_end_a_session() {
    let (_d, path, _server, tx, rx) = server("one", dictate_socket::own_uid());
    let ticket: TicketSlot = Arc::default();
    let _log = main_thread(rx, tx.clone(), std::process::id(), ticket.clone());
    // a second panel_open without a new ticket is refused and does not displace the open session
    let (closed, on_closed) = closed_log();
    let mut first = open_admitted(&path, &ticket, on_closed).unwrap();
    let e = Link::launched(&path, SecretText::new(TEST_SECRET.into()), |_| {}).err().expect("refused");
    assert_eq!(e, LinkErr::Refused(wire::NO_SESSION.into()));
    assert!(closed.lock().unwrap().is_empty());
    // a second panel_open with a new ticket while open is refused without displacing the open session
    let e = open_admitted(&path, &ticket, |_| {}).err().expect("refused");
    assert_eq!(e, LinkErr::Refused("a panel is open already".into()));
    assert!(closed.lock().unwrap().is_empty());
    let (source, text) = first.read().unwrap();
    assert_eq!((source.as_str(), text.as_str()), ("selection", "hallo welt"));
    first.close();
    // the lock ends the session, also with a read done
    let (closed, on_closed) = closed_log();
    let mut link = open_admitted(&path, &ticket, on_closed).unwrap();
    link.read().unwrap();
    tx.send_blocking(Msg::Quit).unwrap();
    wait_for(&closed, &["locked"]);
    assert_eq!(link.copy(SecretText::new("x".into())).unwrap_err(), LinkErr::Closed("locked".into()));
    // a panel of the overlay is asked for
    let (closed, on_closed) = closed_log();
    let _link = open_admitted(&path, &ticket, on_closed).unwrap();
    tx.send_blocking(Msg::OverlayClick).unwrap();
    wait_for(&closed, &["another_panel"]);
    // after all that a new session opens
    open_admitted(&path, &ticket, |_| {}).unwrap().close();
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
        let ticket: TicketSlot = Arc::default();
        issue_ticket(&ticket, std::process::id(), TEST_SECRET, Instant::now() + crate::launch::WAIT);
        let _log = main_thread(rx, tx, focused, ticket);
        let s = UnixStream::connect(&path).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let mut replies = BufReader::new(s.try_clone().unwrap());
        for step in ex["steps"].as_array().unwrap() {
            let mut req = step["request"].clone();
            if req["secret"] == "$SECRET" {
                req["secret"] = TEST_SECRET.into();
            }
            writeln!(&s, "{req}").unwrap();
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
        // the child: connect with its launch secret, ask for the selection, say what came
        let result = match Link::launched(Path::new(&path), SecretText::new(TEST_SECRET.into()), |_| {}).and_then(|mut l| l.read()) {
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
        let ticket: TicketSlot = Arc::default();
        issue_ticket(&ticket, child.id(), TEST_SECRET, Instant::now() + crate::launch::WAIT);
        let focused = if child_is_focused { child.id() } else { std::process::id() };
        let _log = main_thread(rx, tx, focused, ticket);
        let out = child.wait_with_output().unwrap();
        // libtest prints "test NAME ... " in front of the line of the child
        let said = String::from_utf8_lossy(&out.stdout).into_owned();
        said.lines().find_map(|l| l.find(MARK).map(|at| l[at..].to_string())).unwrap_or_else(|| "the child said nothing".into())
    };
    assert_eq!(run("childfocus", true), format!("{MARK} ok selection hallo welt"));
    // the focused window belongs to this process, not to the one that connected: refused
    assert_eq!(run("parentfocus", false), format!("{MARK} err Refused(\"The panel window does not have the focus\")"));
}

/// Review of PR #104, S1: socket-level ticket admission checks the secret, expiry and single use (replay),
/// without burning a valid ticket on a wrong secret or displacing an open session.
#[test]
fn ticket_admission_checks_secret_expiry_and_replay() {
    let (_d, path, _server, tx, rx) = server("admit", dictate_socket::own_uid());
    let ticket: TicketSlot = Arc::default();
    let _log = main_thread(rx, tx, std::process::id(), ticket.clone());
    // no ticket issued
    assert_eq!(Link::launched(&path, SecretText::new(TEST_SECRET.into()), |_| {}).err().expect("refused"), LinkErr::Refused(wire::NO_SESSION.into()));
    // expired ticket for our own PID and right secret is refused
    issue_ticket(&ticket, std::process::id(), TEST_SECRET, Instant::now());
    assert_eq!(Link::launched(&path, SecretText::new(TEST_SECRET.into()), |_| {}).err().expect("refused"), LinkErr::Refused(wire::NO_SESSION.into()));
    // valid ticket: wrong secret is refused and does not consume the ticket
    issue_ticket(&ticket, std::process::id(), TEST_SECRET, Instant::now() + crate::launch::WAIT);
    let wrong = "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff";
    assert_eq!(Link::launched(&path, SecretText::new(wrong.into()), |_| {}).err().expect("refused"), LinkErr::Refused(wire::NO_SESSION.into()));
    // right secret and PID opens the session
    let mut link = Link::launched(&path, SecretText::new(TEST_SECRET.into()), |_| {}).unwrap();
    let (source, text) = link.read().unwrap();
    assert_eq!((source.as_str(), text.as_str()), ("selection", "hallo welt"));
    // replaying the same secret while open is refused and leaves the session intact
    assert_eq!(Link::launched(&path, SecretText::new(TEST_SECRET.into()), |_| {}).err().expect("refused"), LinkErr::Refused(wire::NO_SESSION.into()));
    link.copy(SecretText::new("still alive".into())).unwrap();
    link.close();
    // replaying the consumed secret after close is still refused
    assert_eq!(Link::launched(&path, SecretText::new(TEST_SECRET.into()), |_| {}).err().expect("refused"), LinkErr::Refused(wire::NO_SESSION.into()));
}

/// Review of PR #104, S1 (probes P1a and P1b): a ticket issued for a child process refuses the right secret from the
/// parent (wrong PID, same uid) without burning the ticket, admits the child (right PID and secret), and refuses a
/// replay of the same secret.
#[test]
fn ticket_admission_binds_to_the_child_pid() {
    const SOCKET: &str = "DICTATE_TEST_PANEL_ADMIT_SOCKET";
    const MARK: &str = "ADMIT-CHILD:";
    if let Some(path) = std::env::var_os(SOCKET) {
        let mut raw_secret = vec![0u8; TEST_SECRET.len()];
        std::io::stdin().read_exact(&mut raw_secret).unwrap();
        let secret = String::from_utf8(raw_secret).unwrap();
        let result = match Link::launched(Path::new(&path), SecretText::new(secret.clone()), |_| {}) {
            Ok(mut link) => {
                let read = link.read();
                let replay = Link::launched(Path::new(&path), SecretText::new(secret), |_| {}).err();
                link.close();
                match read {
                    Ok((source, text)) => format!("{MARK} ok {source} {} | replay {replay:?}", text.as_str()),
                    Err(e) => format!("{MARK} read_err {e:?}"),
                }
            }
            Err(e) => format!("{MARK} open_err {e:?}"),
        };
        println!("{result}");
        return;
    }
    let name = format!("{}::ticket_admission_binds_to_the_child_pid", module_path!().split_once("::").unwrap().1);
    let (_d, path, _server, tx, rx) = server("admitpid", dictate_socket::own_uid());
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name.as_str(), "--nocapture", "--test-threads=1"])
        .env(SOCKET, &path)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let ticket: TicketSlot = Arc::default();
    issue_ticket(&ticket, child.id(), TEST_SECRET, Instant::now() + crate::launch::WAIT);
    let _log = main_thread(rx, tx, child.id(), ticket.clone());
    // parent process (wrong PID, right secret): must be refused and must not consume the child's ticket
    assert_eq!(
        Link::launched(&path, SecretText::new(TEST_SECRET.into()), |_| {}).err().expect("refused"),
        LinkErr::Refused(wire::NO_SESSION.into()),
        "wrong PID with the right secret must be refused"
    );
    assert!(ticket.lock().unwrap().is_some(), "wrong PID attempt must not burn the ticket");
    // release the child by sending the secret on stdin
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(TEST_SECRET.as_bytes()).unwrap();
    drop(stdin);
    let out = child.wait_with_output().unwrap();
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    let line = said.lines().find_map(|l| l.find(MARK).map(|at| l[at..].to_string())).unwrap_or_else(|| "the child said nothing".into());
    assert_eq!(line, format!("{MARK} ok selection hallo welt | replay Some(Refused(\"{}\"))", wire::NO_SESSION));
}

/// The first line of a connection is read up to [`crate::link::FIRST_LINE_MAX`] bytes with its newline (review of block
/// 9c-2b-1, N2): a `panel_open` of that length opens a session, one byte more is `no panel session`
#[test]
fn the_first_line_is_limited_to_its_documented_length() {
    let padded = |total: usize| {
        let base = format!(r#"{{"cmd":"panel_open","kind":"actions","secret":"{TEST_SECRET}","pad":""}}"#).len() + 1;
        format!(r#"{{"cmd":"panel_open","kind":"actions","secret":"{TEST_SECRET}","pad":"{}"}}"#, "x".repeat(total - base))
    };
    for (tag, total, want) in [("cap", crate::link::FIRST_LINE_MAX, "opened"), ("capplus", crate::link::FIRST_LINE_MAX + 1, "refused")] {
        let (_d, path, _server, tx, rx) = server(tag, dictate_socket::own_uid());
        let ticket: TicketSlot = Arc::default();
        issue_ticket(&ticket, std::process::id(), TEST_SECRET, Instant::now() + crate::launch::WAIT);
        let _log = main_thread(rx, tx, std::process::id(), ticket);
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
    let ticket: TicketSlot = Arc::default();
    issue_ticket(&ticket, std::process::id(), TEST_SECRET, Instant::now() + crate::launch::WAIT);
    let _log = main_thread(rx, tx, std::process::id(), ticket);
    let mut s = UnixStream::connect(&path).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let payload = format!("{{\"cmd\":\"panel_open\",\"kind\":\"actions\",\"secret\":\"{TEST_SECRET}\"}}\n{{\"cmd\":\"read\"}}\n");
    s.write_all(payload.as_bytes()).unwrap();
    let mut r = BufReader::new(&s);
    let (mut first, mut second) = (String::new(), String::new());
    r.read_line(&mut first).unwrap();
    r.read_line(&mut second).unwrap();
    assert!(is_open_reply(&first), "{first}");
    assert_eq!(second.trim(), r#"{"ok":true,"source":"selection","text":"hallo welt"}"#);
}

/// Review of PR #104, N5: if the first `read` fails (e.g. window not yet focused), the palette question stays
/// available for the retry and is wiped once a read succeeds.
#[test]
fn a_failed_read_preserves_the_question_for_a_retry() {
    let (_d, path, _server, tx, rx) = server("question-retry", dictate_socket::own_uid());
    let ticket: TicketSlot = Arc::default();
    let start = crate::launch::Start {
        source: Source::Question,
        question: SecretText::new("what is a monad?".into()),
        meta: serde_json::json!({"source": "question", "handoff": true, "lock_off": false}),
    };
    *ticket.lock().unwrap() =
        Some(crate::launch::Ticket::for_test(std::process::id(), SecretText::new(TEST_SECRET.into()), Instant::now() + crate::launch::WAIT, start));
    let focused = Arc::new(AtomicU32::new(std::process::id().wrapping_add(1)));
    let _log = main_thread_with_focus(rx, tx, focused.clone(), ticket);

    let mut link = Link::launched(&path, SecretText::new(TEST_SECRET.into()), |_| {}).unwrap();
    // first read fails because the panel window does not have focus yet
    assert_eq!(link.read().unwrap_err(), LinkErr::Refused("The panel window does not have the focus".into()));
    // once the panel window is focused, a second read still receives the full question
    focused.store(std::process::id(), Ordering::SeqCst);
    let (source, text) = link.read().unwrap();
    assert_eq!((source.as_str(), text.as_str()), ("question", "what is a monad?"));
    assert_eq!(link.read().unwrap_err(), LinkErr::Refused("the text was read already".into()));
    link.close();

    // unit check: ReadDone(Ok) wipes start.question while ReadDone(Err) preserves it
    let mut s = Sessions::default();
    let (otx, _orx) = mpsc::channel();
    let start = crate::launch::Start { source: Source::Question, question: SecretText::new("secret q".into()), meta: serde_json::json!({}) };
    let mut slot = Some(crate::launch::Ticket::for_test(10, SecretText::new(TEST_SECRET.into()), Instant::now() + crate::launch::WAIT, start));
    let (opened, _) = s.admit(
        &mut slot,
        LinkMsg::Open { id: 1, pid: 10, kind: KIND_ACTIONS.into(), secret: SecretText::new(TEST_SECRET.into()), out: Writer(otx) },
        false,
        false,
    );
    assert_eq!(opened, Some(1));
    s.handle(LinkMsg::Req { id: 1, req: Request::Read }, false, false);
    s.handle(LinkMsg::ReadDone { id: 1, res: Err("not focused".into()) }, false, false);
    assert_eq!(s.start.question.as_str(), "secret q", "failed read must keep the question");
    s.handle(LinkMsg::Req { id: 1, req: Request::Read }, false, false);
    s.handle(LinkMsg::ReadDone { id: 1, res: Ok(SecretText::new("secret q".into())) }, false, false);
    assert!(s.start.question.as_str().is_empty(), "successful read must wipe the question");
}
