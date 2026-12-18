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
//! the example requests and read the replies as the examples mean them. Plus the three failures of plan section 2.4.

use super::*;
use std::io::{BufRead, BufReader};
use std::os::unix::net::UnixListener;
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::Arc;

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

/// A fake program that reads one line, hands it out and answers with `reply` (no answer with `None`).
fn fake(sock: &Path, reply: Option<Value>) -> std::thread::JoinHandle<Value> {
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
            // dictation builds the rewrite request itself
            rewrite(&sock, req["mode"].as_str().unwrap(), req["text"].as_str().unwrap(), wait, None).map(|t| json!({"text": t}))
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
    assert_eq!(e.event_message(), format!("AI rewriting skipped, raw text typed: {MISSING}"));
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

    let t = fake(&sock_again(&dir), None);
    let cancel: CancelFlag = Arc::new(AtomicBool::new(true));
    let started = Instant::now();
    assert_eq!(rewrite(&sock_again(&dir), "clean", "hallo", Duration::from_secs(5), Some(&cancel)).unwrap_err(), Failure::Cancelled);
    assert!(started.elapsed() < Duration::from_millis(200));
    t.join().unwrap();
}

fn sock_again(dir: &Dir) -> PathBuf {
    dir.0.join("dictate-text-2.sock")
}

#[test]
fn the_wait_is_the_ai_timeout_of_the_mode_plus_grace() {
    let ai = dictate_ai::AiCfg { timeout_ms: 4000, ..Default::default() };
    assert_eq!(rewrite_wait(&ai, "clean"), Duration::from_millis(4000) + GRACE);
    assert_eq!(rewrite_wait(&ai, dictate_ai::REFINE_MODE), Duration::from_millis(20_000) + GRACE);
}
