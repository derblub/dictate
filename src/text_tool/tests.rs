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

//! Dictation's side of `docs/interfaces/text.jsonl`: a fake program answers with the example replies; dictation must send
//! the example requests and read the replies as the examples mean them. Plus the three failures of plan section 2.4, the
//! owner check and the choice of the target (review of block 8, S1 and S4).

use super::*;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::Arc;
use std::time::Instant;

const EXAMPLES: &str = include_str!("../../docs/interfaces/text.jsonl");

static DIRS: AtomicUsize = AtomicUsize::new(0);

struct Dir(PathBuf);

impl Dir {
    fn new() -> Dir {
        let n = DIRS.fetch_add(1, Ordering::SeqCst);
        let d = std::env::temp_dir().join(format!("dictate-text-client-test-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A fake program that reads one line, hands it out and answers with `reply` (no answer with `None`). It takes over the
/// socket file of an earlier fake at the same path.
fn fake(sock: &Path, reply: Option<Value>) -> std::thread::JoinHandle<Value> {
    let _ = std::fs::remove_file(sock);
    let l = UnixListener::bind(sock).unwrap();
    std::thread::spawn(move || {
        let (s, _) = l.accept().unwrap();
        let mut line = String::new();
        BufReader::new(s.try_clone().unwrap()).read_line(&mut line).unwrap();
        if let Some(r) = reply {
            writeln!(&s, "{r}").unwrap();
        } else {
            std::thread::sleep(Duration::from_millis(600));
        }
        serde_json::from_str(&line).unwrap()
    })
}

#[test]
fn every_example_is_sent_and_read_as_the_examples_say() {
    let mut n = 0;
    for line in EXAMPLES.lines().filter(|l| !l.trim().is_empty()) {
        let ex: Value = serde_json::from_str(line).unwrap();
        let (case, req, reply) = (ex["case"].as_str().unwrap(), &ex["request"], &ex["reply"]);
        let dir = Dir::new();
        let sock = dir.0.join("dictate-text.sock");
        let got = fake(&sock, Some(reply.clone()));
        let wait = Duration::from_secs(5);
        let outcome = if req["cmd"] == "rewrite" && req.get("text").is_some() {
            // dictation builds the rewrite request itself, naming the configuration file when the example does
            let target = match req.get("config").and_then(Value::as_str) {
                Some(config) => Target::Session { sock: sock.clone(), config: PathBuf::from(config) },
                None => Target::Socket(sock.clone()),
            };
            target.rewrite(req["mode"].as_str().unwrap(), req["text"].as_str().unwrap(), wait, None).map(|t| json!({"text": t}))
        } else {
            // forwarded requests go out as the client sent them
            request(&sock, req, wait, None)
        };
        assert_eq!(&got.join().unwrap(), req, "{case}: the request on the wire");
        match (reply["ok"].as_bool().unwrap(), outcome) {
            (true, Ok(v)) => {
                let mut want = reply.clone();
                want.as_object_mut().unwrap().remove("ok");
                assert_eq!(v, want, "{case}");
            }
            (false, Err(Failure::OtherConfig)) if reply["other_config"] == true => {}
            (false, Err(Failure::Answer(m))) => assert_eq!(m, reply["error"].as_str().unwrap(), "{case}"),
            (_, o) => panic!("{case}: {o:?}"),
        }
        n += 1;
    }
    assert!(n >= 9, "{n} examples");
}

#[test]
fn a_missing_socket_says_not_installed() {
    let dir = Dir::new();
    let e = rewrite(&dir.0.join("dictate-text.sock"), "clean", "hallo", Duration::from_secs(1), None).unwrap_err();
    assert_eq!(e, Failure::Missing);
    assert_eq!(event_message(&e), format!("AI rewriting skipped, raw text typed: {MISSING}"));
}

#[test]
fn a_socket_without_a_program_says_not_running() {
    let dir = Dir::new();
    let sock = dir.0.join("dictate-text.sock");
    drop(UnixListener::bind(&sock).unwrap());
    assert_eq!(rewrite(&sock, "clean", "hallo", Duration::from_secs(1), None).unwrap_err(), Failure::NotRunning);
}

#[test]
fn no_answer_in_time_says_so_and_a_cancel_returns_at_once() {
    let dir = Dir::new();
    let sock = dir.0.join("dictate-text.sock");
    let t = fake(&sock, None);
    let started = Instant::now();
    assert_eq!(rewrite(&sock, "clean", "hallo", Duration::from_millis(200), None).unwrap_err(), Failure::NoAnswer);
    assert!(started.elapsed() < Duration::from_millis(500));
    t.join().unwrap();

    // a cancel that is set before the call: nothing is sent (review of PR 110, second re-check); the fake never blocks
    let l = UnixListener::bind(sock_again(&dir)).unwrap();
    l.set_nonblocking(true).unwrap();
    let cancel: CancelFlag = Arc::new(AtomicBool::new(true));
    let started = Instant::now();
    assert_eq!(rewrite(&sock_again(&dir), "clean", "hallo", Duration::from_secs(5), Some(&cancel)).unwrap_err(), Failure::Cancelled);
    assert!(started.elapsed() < Duration::from_millis(200));
    if let Ok((mut conn, _)) = l.accept() {
        conn.set_nonblocking(true).unwrap();
        let mut buf = [0u8; 64];
        assert!(!matches!(std::io::Read::read(&mut conn, &mut buf), Ok(n) if n > 0), "a request was sent although the cancel was set");
    }
}

fn sock_again(dir: &Dir) -> PathBuf {
    dir.0.join("dictate-text-2.sock")
}

#[test]
fn the_wait_is_the_ai_timeout_of_the_mode_plus_grace() {
    let ai = crate::config::AiCfg { timeout_ms: 4000, ..Default::default() };
    assert_eq!(rewrite_wait(&ai, "clean"), Duration::from_millis(4000) + GRACE);
    assert_eq!(rewrite_wait(&ai, crate::config::REFINE_MODE), Duration::from_millis(20_000) + GRACE);
}

#[test]
fn nothing_goes_to_a_process_of_another_user() {
    assert_eq!(event_message(&Failure::OtherUser), format!("AI rewriting skipped, raw text typed: {OTHER_USER}"));
    // the real check runs on every connection: a program of this user passes it
    let dir = Dir::new();
    let sock = dir.0.join("dictate-text.sock");
    let got = fake(&sock, Some(json!({"ok": true, "text": "Hallo."})));
    assert_eq!(rewrite(&sock, "clean", "hallo", Duration::from_secs(5), None).unwrap(), "Hallo.");
    got.join().unwrap();
}

/// The check runs in [`request_as`] itself, before the first byte (re-check of block 8, R4): with another uid than the one
/// of the fake program, the fake reads end of file and nothing else.
#[test]
fn the_uid_check_runs_before_anything_is_sent() {
    let dir = Dir::new();
    let sock = dir.0.join("dictate-text.sock");
    let l = UnixListener::bind(&sock).unwrap();
    let server = std::thread::spawn(move || {
        let (mut s, _) = l.accept().unwrap();
        let mut got = Vec::new();
        std::io::Read::read_to_end(&mut s, &mut got).unwrap();
        got
    });
    let other = crate::protocol::peer::own_uid().wrapping_add(1);
    let req = json!({"cmd": "rewrite", "mode": "clean", "text": "hallo"});
    assert_eq!(request_as(&sock, &req, Duration::from_secs(5), None, other), Err(Failure::OtherUser));
    assert!(server.join().unwrap().is_empty(), "nothing may reach a process of another user");
}

/// The program of the session gets the daemon's configuration file with every request, and a refusal because it reads
/// another file is the notice of [`OTHER_CONFIG`] (re-check of block 8, R3).
#[test]
fn requests_to_the_program_of_the_session_name_the_configuration_file() {
    let dir = Dir::new();
    let sock = dir.0.join("dictate-text.sock");
    let config = dir.0.join("config.toml");
    let target = Target::Session { sock: sock.clone(), config: config.clone() };
    let got = fake(&sock, Some(json!({"ok": true, "text": "Hallo."})));
    assert_eq!(target.rewrite("clean", "hallo", Duration::from_secs(5), None).unwrap(), "Hallo.");
    assert_eq!(got.join().unwrap(), json!({"cmd": "rewrite", "mode": "clean", "text": "hallo", "config": config.to_str().unwrap()}));
    let got = fake(&sock, Some(json!({"ok": true, "models": []})));
    target.request(&json!({"cmd": "ai_models"}), Duration::from_secs(5), None).unwrap();
    assert_eq!(got.join().unwrap(), json!({"cmd": "ai_models", "config": config.to_str().unwrap()}));
    // the program reads another file: the fixed notice, the program's text is not shown
    let got = fake(&sock, Some(json!({"ok": false, "error": "refused: another file", "other_config": true})));
    assert_eq!(target.rewrite("clean", "hallo", Duration::from_secs(5), None), Err(Failure::OtherConfig));
    got.join().unwrap();
    // an instance named by DICTATE_TEXT_SOCKET gets no such field
    let got = fake(&sock, Some(json!({"ok": true, "text": "Hallo."})));
    Target::Socket(sock.clone()).rewrite("clean", "hallo", Duration::from_secs(5), None).unwrap();
    assert!(got.join().unwrap().get("config").is_none());
}

#[test]
fn the_target_follows_the_environment_and_the_configuration_file() {
    let default = Path::new("/home/u/.config/dictate/config.toml");
    let run = || Some(OsString::from("/run/user/1000"));
    let own = || Some(OsString::from("/run/user/1000/mine.sock"));
    let session = Target::Session { sock: PathBuf::from("/run/user/1000/dictate-text.sock"), config: default.to_path_buf() };
    // the default file: the program of the session
    assert_eq!(resolve(None, run(), Some(default), default), session);
    // another file, or none: never the program of the session, which reads the default file
    assert_eq!(resolve(None, run(), Some(Path::new("/tmp/x.toml")), default), Target::Off(Failure::OtherConfig));
    assert_eq!(resolve(None, run(), None, default), Target::Off(Failure::OtherConfig));
    // DICTATE_TEXT_SOCKET names an instance of the caller's own, whatever the file
    assert_eq!(resolve(own(), run(), Some(Path::new("/tmp/x.toml")), default), Target::Socket(PathBuf::from("/run/user/1000/mine.sock")));
    assert_eq!(resolve(own(), None, None, default), Target::Socket(PathBuf::from("/run/user/1000/mine.sock")));
    assert_eq!(resolve(Some(OsString::new()), run(), Some(default), default), session);
    // no private runtime directory: no socket, never a shared directory
    assert_eq!(resolve(None, None, Some(default), default), Target::Off(Failure::NoRuntimeDir));
    assert_eq!(resolve(None, Some(OsString::new()), Some(default), default), Target::Off(Failure::NoRuntimeDir));
    assert_eq!(resolve(None, Some(OsString::from("run/user")), Some(default), default), Target::Off(Failure::NoRuntimeDir));
    // the same file under another path name counts as the default file
    let dir = Dir::new();
    let file = dir.0.join("config.toml");
    std::fs::write(&file, "").unwrap();
    let other_name = dir.0.join(".").join("config.toml");
    let canonical = std::fs::canonicalize(&file).unwrap();
    assert_eq!(resolve(None, run(), Some(&other_name), &file), Target::Session { sock: PathBuf::from("/run/user/1000/dictate-text.sock"), config: canonical });
}

#[test]
fn a_target_that_is_off_sends_nothing_and_names_its_case() {
    for (f, text) in [(Failure::OtherConfig, OTHER_CONFIG), (Failure::NoRuntimeDir, NO_RUNTIME_DIR)] {
        let t = Target::Off(f.clone());
        assert_eq!(t.rewrite("clean", "hallo", Duration::from_secs(1), None), Err(f.clone()));
        assert_eq!(t.request(&json!({"cmd": "ai_models"}), Duration::from_secs(1), None), Err(f.clone()));
        assert_eq!(event_message(&f), format!("AI rewriting skipped, raw text typed: {text}"));
    }
}

#[test]
fn the_notices_name_a_step_that_works() {
    assert!(MISSING.contains("systemctl --user enable --now dictate-text.socket"), "{MISSING}");
    assert!(!MISSING.contains("package"), "{MISSING}");
    assert!(NOT_RUNNING.contains("systemctl --user restart dictate-text.socket"), "{NOT_RUNNING}");
}
