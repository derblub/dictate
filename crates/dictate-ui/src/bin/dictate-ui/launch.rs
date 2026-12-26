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

//! Only the overlay can issue a launch. The child inherits the overlay's sandbox
//! (no network, read-only home) and receives only a random ticket on stdin.
//! No selection, question or other user data crosses the process boundary here.
use crate::link::Msg;
use crate::ui::panel_link::Kind;
use dictate_guard::{wipe_bytes, SecretText};
use dictate_protocol::Source;
use std::io::{Read, Write};
use std::os::fd::OwnedFd;
use std::process::{ChildStdin, Command, Stdio};
use std::time::{Duration, Instant};

pub struct Start {
    /// Which panel to launch, and which kind of session its ticket opens (block 10c-1)
    pub kind: Kind,
    pub source: Source,
    pub question: SecretText,
    /// Fields that go into the reply to `panel_open`; they may carry search terms of the palette's handoff
    pub meta: Meta,
}

/// A JSON object that is wiped when it drops, whatever way the launch ends (not redeemed, refused, session over)
pub struct Meta(serde_json::Value);

impl From<serde_json::Value> for Meta {
    fn from(v: serde_json::Value) -> Meta {
        Meta(v)
    }
}
impl std::ops::Deref for Meta {
    type Target = serde_json::Value;
    fn deref(&self) -> &serde_json::Value {
        &self.0
    }
}
impl std::ops::DerefMut for Meta {
    fn deref_mut(&mut self) -> &mut serde_json::Value {
        &mut self.0
    }
}
impl Drop for Meta {
    fn drop(&mut self) {
        dictate_socket::panel::wipe_value(&mut self.0);
    }
}

impl Default for Start {
    fn default() -> Self {
        Self { kind: Kind::Actions, source: Source::Selection, question: SecretText::default(), meta: serde_json::json!({}).into() }
    }
}

pub struct Ticket {
    pub pid: u32,
    secret: SecretText,
    until: Instant,
    pub start: Start,
    pub lifetime: crate::scopes::Lifetime,
}

/// A panel process that this overlay has started and that still runs
pub struct Child {
    /// Its systemd scope ([`crate::scopes`]), also if systemd did not make it
    pub scope: String,
    pub process: OwnedFd,
    /// It goes on without a session and shows the text of a Replace: it ends like the panels of earlier overlays
    pub left: bool,
}

#[cfg(test)]
impl Ticket {
    pub fn for_test(pid: u32, secret: SecretText, until: Instant, start: Start) -> Self {
        Self { pid, secret, until, start, lifetime: crate::scopes::Lifetime::Parent }
    }
}

impl Ticket {
    /// The panel waits on stdin until the overlay knows which lifetime applies.
    pub fn release(&mut self, mut input: ChildStdin, lifetime: crate::scopes::Lifetime) -> std::io::Result<()> {
        if self.start.kind == Kind::Actions {
            self.start.meta["managed"] = matches!(lifetime, crate::scopes::Lifetime::Managed(..)).into();
            self.start.meta["parent_pid"] = std::process::id().into();
        }
        self.lifetime = lifetime;
        input.write_all(self.secret.as_str().as_bytes())
    }
}

/// Redeem the ticket for a `panel_open` of `kind` (the wire name) from process `pid` with `secret`. The ticket belongs to
/// one kind of session: a ticket of the text actions never opens a palette session, nor the other way round. A refusal
/// keeps the ticket, so the program that was launched may still ask for the right kind
pub fn redeem(slot: &mut Option<Ticket>, pid: u32, secret: &SecretText, kind: &str) -> Option<Ticket> {
    let t = slot.as_ref()?;
    if pid != t.pid || Instant::now() >= t.until || t.secret.as_str() != secret.as_str() || t.start.kind.wire() != kind {
        return None;
    }
    slot.take()
}

pub const WAIT: Duration = Duration::from_secs(10);

/// The program of a kind of panel: a fixed name next to the overlay, never anything from a request
fn program(kind: Kind) -> &'static str {
    match kind {
        Kind::Actions => "dictate-actions",
        Kind::Palette => "dictate-palette",
        Kind::Diagnose => "dictate-diagnose",
    }
}

/// The program `program(kind)` turns into: the window
fn window(kind: Kind) -> &'static str {
    match kind {
        Kind::Actions => "dictate-actions-panel",
        Kind::Palette => "dictate-palette-panel",
        Kind::Diagnose => "dictate-diagnose-panel",
    }
}

/// Which of the two programs of a panel are not in `dir`, the folder of the overlay (every installation puts them there)
fn missing(kind: Kind, dir: &std::path::Path) -> Vec<&'static str> {
    use std::os::unix::fs::PermissionsExt;
    let there = |name: &str| std::fs::metadata(dir.join(name)).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0);
    [program(kind), window(kind)].into_iter().filter(|name| !there(name)).collect()
}

/// Why a panel was not launched
#[derive(Debug)]
pub enum LaunchError {
    /// Programs that are not installed next to the overlay (block 11c): without this check a missing window program only showed
    /// as a panel that "ended before it opened", with the reason in the journal. `package` has them (block 13b)
    Missing {
        package: &'static str,
        programs: Vec<&'static str>,
    },
    Io(std::io::Error),
}

impl From<std::io::Error> for LaunchError {
    fn from(e: std::io::Error) -> Self {
        LaunchError::Io(e)
    }
}

impl LaunchError {
    /// The notice for the user; `panel` is what the panel is called
    pub fn notice(&self, panel: &str) -> String {
        match self {
            LaunchError::Missing { package, programs } => format!(
                "Cannot open the {panel}: {} {} not installed. Install the package {package}, or run scripts/install.sh",
                programs.join(" and "),
                if programs.len() == 1 { "is" } else { "are" }
            ),
            LaunchError::Io(_) => format!("Cannot open the {panel}. The reason is in the log: journalctl --user -u dictate-ui"),
        }
    }
}

/// Launch the panel of `start.kind`. `fake_programs` (the overlay's `--fake-programs`) goes to the palette's program
/// only, which resolves the programs of its commands there; the text actions run no program of the user's. The second value
/// is a handle on the process, made before anything can wait for the child and free its number for another process
pub fn launch(
    start: Start,
    fake_programs: Option<&std::path::Path>,
    tx: async_channel::Sender<Msg>,
) -> Result<(Ticket, std::io::Result<OwnedFd>, ChildStdin), LaunchError> {
    let exe = std::env::current_exe()?.with_file_name(program(start.kind));
    let missing = missing(start.kind, exe.parent().unwrap_or(std::path::Path::new("/")));
    if !missing.is_empty() {
        return Err(LaunchError::Missing { package: program(start.kind), programs: missing });
    }
    let mut random = vec![0u8; 32];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut random)?;
    let mut code = String::with_capacity(64);
    for byte in &random {
        use std::fmt::Write;
        write!(code, "{byte:02x}").unwrap();
    }
    wipe_bytes(&mut random);
    let secret = SecretText::new(code);
    let mut command = Command::new(exe);
    command.args(["open", "--from-overlay"]);
    if let (Kind::Palette, Some(dir)) = (start.kind, fake_programs) {
        command.arg("--fake-programs").arg(dir);
    }
    let mut child = command.stdin(Stdio::piped()).spawn()?;
    let pid = child.id();
    let process = crate::scopes::pidfd(pid);
    let input = child.stdin.take().unwrap();
    std::thread::spawn(move || {
        let _ = child.wait();
        let _ = tx.send_blocking(Msg::ChildExited(pid));
    });
    Ok((Ticket { pid, secret, until: Instant::now() + WAIT, start, lifetime: Default::default() }, process, input))
}

#[test]
fn ticket_is_private_expires_and_cannot_be_replayed() {
    let key = SecretText::new("example".into());
    let mut slot = Some(Ticket {
        lifetime: Default::default(),
        pid: 42,
        secret: SecretText::new(key.as_str().into()),
        until: Instant::now() + WAIT,
        start: Start::default(),
    });
    assert!(redeem(&mut slot, 41, &key, "actions").is_none());
    assert!(redeem(&mut slot, 42, &SecretText::default(), "actions").is_none());
    assert!(redeem(&mut slot, 42, &key, "actions").is_some());
    assert!(redeem(&mut slot, 42, &key, "actions").is_none());
    let mut expired =
        Some(Ticket { lifetime: Default::default(), pid: 42, secret: SecretText::new(key.as_str().into()), until: Instant::now(), start: Start::default() });
    assert!(redeem(&mut expired, 42, &key, "actions").is_none());
}

/// Block 10c-1: a ticket opens only the kind of session it was issued for; a refusal keeps the ticket for the right kind
#[test]
fn a_ticket_belongs_to_one_kind_of_session() {
    let key = SecretText::new("example".into());
    let ticket = |kind| {
        Some(Ticket {
            lifetime: Default::default(),
            pid: 42,
            secret: SecretText::new(key.as_str().into()),
            until: Instant::now() + WAIT,
            start: Start { kind, ..Start::default() },
        })
    };
    let mut actions = ticket(Kind::Actions);
    assert!(redeem(&mut actions, 42, &key, "palette").is_none(), "an actions ticket opens no palette session");
    assert!(redeem(&mut actions, 42, &key, "other").is_none());
    assert!(redeem(&mut actions, 42, &key, "actions").is_some(), "the refusals kept the ticket");
    let mut palette = ticket(Kind::Palette);
    assert!(redeem(&mut palette, 42, &key, "actions").is_none(), "a palette ticket opens no actions session");
    assert_eq!(redeem(&mut palette, 42, &key, "palette").map(|t| t.start.kind), Some(Kind::Palette));
    assert_eq!(program(Kind::Actions), "dictate-actions");
    assert_eq!(program(Kind::Palette), "dictate-palette");
    let mut diagnose = ticket(Kind::Diagnose);
    for other in ["actions", "palette"] {
        assert!(redeem(&mut diagnose, 42, &key, other).is_none(), "a ticket of the diagnosis opens no {other} session");
    }
    assert_eq!(redeem(&mut diagnose, 42, &key, "diagnose").map(|t| t.start.kind), Some(Kind::Diagnose));
    assert!(redeem(&mut ticket(Kind::Palette), 42, &key, "diagnose").is_none());
    assert_eq!(program(Kind::Diagnose), "dictate-diagnose");
}

/// Block 11c: each missing program is named, with the way to install it
#[test]
fn a_missing_program_is_named_with_the_way_to_install_it() {
    use std::os::unix::fs::PermissionsExt;
    let dir = crate::test_dir::TestDir::new("launch-missing");
    let install = |name: &str, mode: u32| {
        std::fs::write(dir.join(name), b"").unwrap();
        std::fs::set_permissions(dir.join(name), std::fs::Permissions::from_mode(mode)).unwrap();
    };
    assert_eq!(missing(Kind::Diagnose, &dir), ["dictate-diagnose", "dictate-diagnose-panel"]);
    install("dictate-diagnose", 0o755);
    assert_eq!(missing(Kind::Diagnose, &dir), ["dictate-diagnose-panel"]);
    install("dictate-diagnose-panel", 0o644);
    assert_eq!(missing(Kind::Diagnose, &dir), ["dictate-diagnose-panel"], "not a program");
    install("dictate-diagnose-panel", 0o755);
    assert!(missing(Kind::Diagnose, &dir).is_empty());
    assert_eq!(missing(Kind::Palette, &dir).len() + missing(Kind::Actions, &dir).len(), 4);
    let text = LaunchError::Missing { package: "dictate-diagnose", programs: vec!["dictate-diagnose-panel"] }.notice("diagnosis");
    assert_eq!(text, "Cannot open the diagnosis: dictate-diagnose-panel is not installed. Install the package dictate-diagnose, or run scripts/install.sh");
    assert!(LaunchError::Missing { package: "a", programs: vec!["a", "b"] }.notice("diagnosis").contains("a and b are not installed"));
}
