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

//! One uid-checked connection per operation. Dropping the run socket cancels
//! streaming at the service. No provider settings or key file are needed here.
use crate::path;
use dictate_actions_panel::{preview, GrabInfo, RunEv, Source, MISSING, NOT_RUNNING, NO_ANSWER};
use dictate_guard::{wipe, wipe_bytes, SecretText};
use dictate_socket::{
    panel::wipe_value,
    server::{write_line, Lines, Next},
};
use serde_json::{json, Value};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

const INVALID: &str = "Unexpected reply from dictate-actions";

struct Wiped(Value);
impl Drop for Wiped {
    fn drop(&mut self) {
        wipe_value(&mut self.0);
    }
}

fn exchange(req: Value, delta: impl FnMut(String) -> bool) -> Result<Wiped, String> {
    let req = Wiped(req);
    let path = path("DICTATE_ACTIONS_SOCKET", "dictate-actions.sock").ok_or(MISSING)?;
    exchange_with(connect(&path)?, dictate_socket::own_uid(), req, delta)
}

fn connect(path: &std::path::Path) -> Result<UnixStream, String> {
    UnixStream::connect(path).map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { MISSING } else { NOT_RUNNING }.into())
}

fn exchange_with(stream: UnixStream, uid: u32, req: Wiped, mut delta: impl FnMut(String) -> bool) -> Result<Wiped, String> {
    let running = req.0["cmd"] == "act_run";
    dictate_socket::check(&stream, uid).map_err(|_| "The actions socket belongs to another user. Nothing was sent.")?;
    stream.set_write_timeout(Some(Duration::from_secs(5))).map_err(|_| NO_ANSWER)?;
    write_line(&stream, &req.0).map_err(|_| NO_ANSWER)?;
    drop(req);
    let mut lines = Lines::new(stream);
    // The service enforces the configured timeout (120 seconds at most).
    let until = Instant::now() + Duration::from_secs(if running { 125 } else { 10 });
    loop {
        let Next::Line(mut line) = lines.next(until.saturating_duration_since(Instant::now())) else { return Err(NO_ANSWER.into()) };
        let parsed = serde_json::from_slice(&line);
        wipe_bytes(&mut line);
        let mut r = Wiped(parsed.map_err(|_| INVALID)?);
        if r.0["delta"].is_string() {
            if let Value::String(d) = r.0["delta"].take() {
                if !delta(d) {
                    return Err("Cancelled".into());
                }
            }
        } else if r.0["ok"].is_boolean() {
            return Ok(r);
        } else {
            return Err(INVALID.into());
        }
    }
}
fn request(req: Value) -> Result<Wiped, String> {
    let r = exchange(req, |_| false)?;
    if r.0["ok"] == true {
        Ok(r)
    } else {
        Err(r.0["error"].as_str().unwrap_or(INVALID).into())
    }
}
pub fn clear(id: &str) {
    let _ = request(json!({"cmd":"act_clear","id":id}));
}
pub fn cancel(id: &str) {
    let _ = request(json!({"cmd":"act_cancel","id":id}));
}
pub fn grab(text: &SecretText, source: Source, app: Option<String>) -> Result<GrabInfo, String> {
    let mut req = json!({"cmd":"act_grab","text":text.as_str(),"source":source.as_str()});
    if let Some(app) = app.filter(|_| source == Source::Selection) {
        req["app"] = app.into();
    }
    let r = request(req)?;
    GrabInfo::from_json(&r.0, preview(text.as_str()).as_str().to_string()).ok_or_else(|| INVALID.into())
}
pub fn run(id: &str, action: &str, delta: impl FnMut(String) -> bool) -> RunEv {
    match exchange(json!({"cmd":"act_run","id":id,"action":action}), delta) {
        Ok(mut r) => RunEv::from_reply(&mut r.0),
        Err(e) => RunEv::Error(e),
    }
}
pub fn result(id: &str, block: Option<usize>) -> Result<SecretText, String> {
    let mut reply = request(json!({"cmd":"act_result","id":id}))?;
    let Value::String(text) = reply.0["text"].take() else { return Err(INVALID.into()) };
    let text = SecretText::new(text);
    let Some(n) = block else { return Ok(text) };
    let mut blocks = dictate_guard::markdown::code_blocks(text.as_str());
    let picked = n.checked_sub(1).and_then(|i| blocks.get_mut(i)).map(std::mem::take);
    for b in &mut blocks {
        wipe(b);
    }
    picked.map(SecretText::new).ok_or_else(|| format!("No code block {n}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};

    #[test]
    fn refuses_another_uid_before_sending() {
        let (client, mut peer) = UnixStream::pair().unwrap();
        let other = dictate_socket::own_uid().wrapping_add(1);
        assert!(exchange_with(client, other, Wiped(json!({"cmd":"act_grab","text":"example"})), |_| false).is_err());
        assert_eq!(peer.read(&mut [0]).unwrap(), 0);
    }

    #[test]
    fn missing_service_explains_how_to_enable_it() {
        let dir = std::env::temp_dir().join(format!("dictate-actions-panel-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("s.sock");
        assert_eq!(connect(&sock).err().as_deref(), Some(MISSING));
        drop(std::os::unix::net::UnixListener::bind(&sock).unwrap());
        assert_eq!(connect(&sock).err().as_deref(), Some(NOT_RUNNING));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_connection_that_ends_early_is_no_answer() {
        let (client, peer) = UnixStream::pair().unwrap();
        peer.shutdown(std::net::Shutdown::Write).unwrap();
        let r = exchange_with(client, dictate_socket::own_uid(), Wiped(json!({"cmd":"act_run"})), |_| true);
        assert_eq!(r.err().as_deref(), Some(NO_ANSWER));
    }

    #[test]
    fn closing_during_streaming_hangs_up() {
        let (client, mut peer) = UnixStream::pair().unwrap();
        let server = std::thread::spawn(move || {
            peer.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut line = String::new();
            BufReader::new(&peer).read_line(&mut line).unwrap();
            assert!(line.contains("act_run"));
            peer.write_all(b"{\"delta\":\"piece\"}\n").unwrap();
            assert_eq!(peer.read(&mut [0]).unwrap(), 0);
        });
        let result = exchange_with(client, dictate_socket::own_uid(), Wiped(json!({"cmd":"act_run"})), |_| false);
        assert_eq!(result.err().as_deref(), Some("Cancelled"));
        server.join().unwrap();
    }
}
