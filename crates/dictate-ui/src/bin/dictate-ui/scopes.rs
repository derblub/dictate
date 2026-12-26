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

//! A systemd scope for each panel. A panel that waits for the end of a Replace holds a text that is nowhere else, so it must
//! outlive a crash of the overlay, and systemd ends every process in the control group of the overlay's unit. The overlay
//! therefore asks the user manager to move the panel into a scope of its own. Everything else of the sandbox belongs to the
//! process and stays (mounts, system calls, capabilities). The panel is handed over as a pidfd: its number could belong to
//! another process by then, if it ended meanwhile.
//!
//! An overlay that starts again has no session with a panel that an earlier one left behind. Such panels end when the session
//! locks and before another panel opens ([`end_others`]). A name proves nothing, any program may choose one, so the overlay
//! notes each scope that it made in a file next to its control socket, with the invocation ID: systemd draws that at random for
//! each start of a unit. A signal goes only to a noted scope whose ID is still in use, through an object of the manager that is valid
//! for this ID alone. Without a note, or if anything does not match, nothing is touched.
//!
//! The panel is asked with SIGTERM and not through `Stop`: a panel that has closed its window and only offers the copied
//! text to other programs ignores the signal, as the text would be gone from the clipboard.
//!
//! In a session without a user manager the actions panel instead binds itself to its parent before asking for Replace.

use gtk::prelude::*;
use gtk::{gio, glib};
use std::io::{Read, Write};
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tracing::{debug, info, warn};

const SYSTEMD: &str = "org.freedesktop.systemd1";
const PATH: &str = "/org/freedesktop/systemd1";
const MANAGER: &str = "org.freedesktop.systemd1.Manager";
const UNIT: &str = "org.freedesktop.systemd1.Unit";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
/// The manager knows no unit with this invocation ID (any more)
const NO_UNIT: &str = "org.freedesktop.systemd1.NoUnitForInvocationID";
/// How long one call may take
const CALL_MS: i32 = 400;
/// How long a panel that does not react may take to end at logout, before systemd kills it
const STOP: Duration = Duration::from_secs(2);
const PREFIX: &str = "dictate-panel-";
/// More than this is no file of the overlay (a line has about 70 bytes, and ended panels are taken out)
const MAX_NOTES: u64 = 64 * 1024;

/// A handle on the process `pid` that stays with it, whatever becomes of the number. Only valid as long as nobody has waited
/// for the child
pub fn pidfd(pid: u32) -> std::io::Result<OwnedFd> {
    // SAFETY: no pointers; the result is a new descriptor or -1
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid as libc::pid_t, 0) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: the kernel has just made it, and nobody else has it
    Ok(unsafe { OwnedFd::from_raw_fd(fd as i32) })
}

/// Asks the process behind `fd` to end
pub fn terminate(fd: &OwnedFd) -> std::io::Result<()> {
    // SAFETY: a valid descriptor, no signal information, no flags
    let r = unsafe { libc::syscall(libc::SYS_pidfd_send_signal, fd.as_raw_fd(), libc::SIGTERM, std::ptr::null::<libc::siginfo_t>(), 0) };
    if r < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// A new name for the scope of the panel `pid`. The random part keeps it apart from a scope of an earlier process with the
/// same number
pub fn name(pid: u32) -> std::io::Result<String> {
    let mut random = [0u8; 4];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut random)?;
    Ok(format!("{PREFIX}{pid}-{:08x}.scope", u32::from_ne_bytes(random)))
}

/// Is this a name of [`name`]?
fn is_panel(unit: &str) -> bool {
    let parts = unit.strip_prefix(PREFIX).and_then(|u| u.strip_suffix(".scope")).and_then(|u| u.split_once('-'));
    parts.is_some_and(|(pid, random)| !pid.is_empty() && pid.len() <= 10 && pid.bytes().all(|b| b.is_ascii_digit()) && random.len() == 8 && is_hex(random))
}

fn is_hex(s: &str) -> bool {
    s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// A scope that an overlay made
#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    name: String,
    invocation: [u8; 16],
}

impl Note {
    fn line(&self) -> String {
        let id: String = self.invocation.iter().map(|b| format!("{b:02x}")).collect();
        format!("{} {id}\n", self.name)
    }

    fn parse(line: &str) -> Option<Note> {
        let (name, id) = line.split_once(' ')?;
        if !is_panel(name) || id.len() != 32 || !is_hex(id) {
            return None;
        }
        let mut invocation = [0u8; 16];
        for (i, b) in invocation.iter_mut().enumerate() {
            *b = u8::from_str_radix(&id[2 * i..2 * i + 2], 16).ok()?;
        }
        (invocation != [0; 16]).then(|| Note { name: name.into(), invocation })
    }
}

/// Keep the original file for the standard socket on upgrade. Only that socket may adopt it.
/// All other sockets use their complete lock name, even when they have no extension.
pub fn file_for(socket: &Path) -> PathBuf {
    if socket.file_name().is_some_and(|n| n == "ui.sock") {
        return socket.with_file_name("ui.panels");
    }
    let mut file = socket.to_owned();
    file.add_extension("lock.panels");
    file
}

fn notes(file: &Path) -> std::io::Result<Vec<Note>> {
    let mut f = match std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(file) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e),
    };
    let m = f.metadata()?;
    // SAFETY: no arguments, always succeeds
    if !m.is_file() || m.uid() != unsafe { libc::geteuid() } || m.mode() & 0o022 != 0 || m.len() > MAX_NOTES {
        return Err(std::io::Error::other("not a file of the overlay"));
    }
    let mut text = String::new();
    (&mut f).take(MAX_NOTES + 1).read_to_string(&mut text)?;
    if text.len() as u64 > MAX_NOTES || (!text.is_empty() && !text.ends_with('\n')) {
        return Err(std::io::Error::other("incomplete panel records"));
    }
    text.lines().map(|l| Note::parse(l).ok_or_else(|| std::io::Error::other("invalid panel record"))).collect()
}

/// Replace the file atomically and check that the next overlay can read the entire result.
fn change_notes(file: &Path, change: impl FnOnce(&mut Vec<Note>)) -> std::io::Result<()> {
    let old = notes(file)?;
    let mut new = old.clone();
    change(&mut new);
    if new == old {
        return Ok(());
    }
    let text = new.iter().map(Note::line).collect::<String>();
    if text.len() as u64 > MAX_NOTES {
        return Err(std::io::Error::other("too many panel records"));
    }
    let mut part = file.to_owned();
    part.add_extension("new");
    // Only the holder of the socket lock writes this file.
    let _ = std::fs::remove_file(&part);
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&part)?;
    f.write_all(text.as_bytes())?;
    std::fs::rename(&part, file)?;
    if notes(file)? != new {
        return Err(std::io::Error::other("cannot verify panel records"));
    }
    Ok(())
}

#[derive(Default)]
pub enum Lifetime {
    #[default]
    Unavailable,
    Parent,
    Managed(PathBuf, Note),
}

impl Lifetime {
    pub fn allows_replace(&self) -> bool {
        match self {
            Self::Unavailable => false,
            Self::Parent => true, // the panel also checks its parent after arming the death signal
            Self::Managed(file, note) => notes(file).is_ok_and(|saved| saved.contains(note)),
        }
    }
}

/// Is there a session bus to ask? If not, [`end_others`] has nothing to find
pub fn available() -> bool {
    crate::mpris::bus_configured()
}

async fn ask(conn: &gio::DBusConnection, to: (&str, &str, &str), args: glib::Variant, reply: &str) -> Result<glib::Variant, glib::Error> {
    let ty = glib::VariantTy::new(reply).expect("a fixed type");
    conn.call_future(Some(SYSTEMD), to.0, to.1, to.2, Some(&args), Some(ty), gio::DBusCallFlags::NO_AUTO_START, CALL_MS).await
}

fn why(e: glib::Error) -> String {
    e.message().to_string()
}

async fn property(conn: &gio::DBusConnection, unit: &str, key: &str) -> Result<glib::Variant, String> {
    let v = ask(conn, (unit, PROPERTIES, "Get"), (UNIT, key).to_variant(), "(v)").await.map_err(why)?;
    v.child_value(0).as_variant().ok_or_else(|| "no value".into())
}

async fn bus() -> Result<gio::DBusConnection, String> {
    if !available() {
        return Err("no session bus".into());
    }
    let conn = gio::bus_get_future(gio::BusType::Session).await.map_err(why)?;
    // the overlay goes on without the bus
    conn.set_exit_on_close(false);
    Ok(conn)
}

/// The arguments of `StartTransientUnit` for the scope `name` around the process whose pidfd is the number `fd` of the list that
/// goes along. The scope ends with the graphical session, and nothing of it stays in the list of units
fn request(name: &str, fd: i32) -> glib::Variant {
    let property = |key: &str, value: glib::Variant| (key.to_string(), value);
    let properties = vec![
        property("Description", "dictate - a panel of the overlay".to_variant()),
        property("PIDFDs", vec![glib::variant::Handle(fd)].to_variant()),
        property("PartOf", vec!["graphical-session.target"].to_variant()),
        property("CollectMode", "inactive-or-failed".to_variant()),
        property("TimeoutStopUSec", (STOP.as_micros() as u64).to_variant()),
    ];
    let auxiliary: Vec<(String, Vec<(String, glib::Variant)>)> = vec![];
    (name, "fail", properties, auxiliary).to_variant()
}

/// The object path of an answer `(o)`
fn path_of(answer: &glib::Variant) -> Result<String, String> {
    answer.child_value(0).str().map(String::from).ok_or_else(|| "no object".into())
}

/// The manager returns the name and invocation together for the process behind this descriptor.
/// Until the start job runs the process may still belong to the overlay's unit.
async fn lookup(conn: &gio::DBusConnection, fds: &gio::UnixFDList, fd: i32) -> Result<Option<Note>, String> {
    let ty = glib::VariantTy::new("(osay)").expect("a fixed type");
    let args = (glib::variant::Handle(fd),).to_variant();
    let (answer, _) = conn
        .call_with_unix_fd_list_future(
            Some(SYSTEMD),
            PATH,
            MANAGER,
            "GetUnitByPIDFD",
            Some(&args),
            Some(ty),
            gio::DBusCallFlags::NO_AUTO_START,
            CALL_MS,
            Some(fds),
        )
        .await
        .map_err(why)?;
    let name = answer.child_value(1).str().unwrap_or_default().to_owned();
    let id = answer.child_value(2).get::<Vec<u8>>().unwrap_or_default();
    Ok(<[u8; 16]>::try_from(id).ok().filter(|id| *id != [0; 16]).map(|invocation| Note { name, invocation }))
}

fn record(file: PathBuf, first: Note, current: Option<Note>) -> Result<Lifetime, String> {
    if current.as_ref() != Some(&first) {
        return Err("the panel scope changed during startup".into());
    }
    change_notes(&file, |n| n.push(first.clone())).map_err(|e| e.to_string())?;
    Ok(Lifetime::Managed(file, first))
}

async fn start_scope(file: PathBuf, name: &str, process: &OwnedFd) -> Result<Lifetime, String> {
    let Ok(conn) = bus().await else { return Ok(Lifetime::Parent) };
    let fds = gio::UnixFDList::new();
    let fd = fds.append(process.as_fd()).map_err(why)?;
    let args = request(name, fd);
    let ty = glib::VariantTy::new("(o)").expect("a fixed type");
    let flags = gio::DBusCallFlags::NO_AUTO_START;
    if let Err(e) =
        conn.call_with_unix_fd_list_future(Some(SYSTEMD), PATH, MANAGER, "StartTransientUnit", Some(&args), Some(ty), flags, CALL_MS, Some(&fds)).await
    {
        return match gio::DBusError::remote_error(&e).as_deref() {
            Some("org.freedesktop.DBus.Error.ServiceUnknown" | "org.freedesktop.DBus.Error.NameHasNoOwner") => Ok(Lifetime::Parent),
            _ => Err(why(e)),
        };
    }
    for _ in 0..40 {
        if let Some(first) = lookup(&conn, &fds, fd).await?.filter(|n| n.name == name) {
            return record(file, first, lookup(&conn, &fds, fd).await?);
        }
        glib::timeout_future(Duration::from_millis(25)).await;
    }
    Err("it did not start in time".into())
}

pub async fn enclose(file: PathBuf, name: String, pid: u32, process: OwnedFd) -> Lifetime {
    match start_scope(file, &name, &process).await {
        Ok(Lifetime::Parent) => {
            debug!("panel process {pid} has no scope of its own");
            Lifetime::Parent
        }
        Ok(lifetime) => lifetime,
        Err(e) => {
            warn!("cannot register panel process {pid}: {e}");
            Lifetime::Unavailable
        }
    }
}

/// Asks the noted scope to end, if it is still the same one. `false`: it is gone
async fn end(conn: &gio::DBusConnection, note: &Note) -> Result<bool, String> {
    // the object of the answer stands for the ID and not for the name: it is not valid for a later unit of the same name
    let unit = match ask(conn, (PATH, MANAGER, "GetUnitByInvocationID"), (note.invocation.to_vec(),).to_variant(), "(o)").await {
        Ok(v) => path_of(&v)?,
        Err(e) if gio::DBusError::remote_error(&e).is_some_and(|n| n == NO_UNIT) => return Ok(false),
        Err(e) => return Err(why(e)),
    };
    if property(conn, &unit, "Id").await?.str() != Some(note.name.as_str()) {
        warn!("a panel that was noted has another name now, it is left alone");
        return Ok(true);
    }
    info!("ending a panel that an earlier overlay left behind");
    ask(conn, (&unit, UNIT, "Kill"), ("all", libc::SIGTERM).to_variant(), "()").await.map_err(why)?;
    Ok(true)
}

/// Ends the panels of earlier overlays, then calls `done`, also if nothing could be asked. `mine`: the scopes of the panels that
/// this overlay has started, which are not touched
pub fn end_others(file: std::path::PathBuf, mine: impl Fn() -> Vec<String> + 'static, done: impl FnOnce() + 'static) {
    glib::spawn_future_local(async move {
        let noted = match notes(&file) {
            Ok(notes) => notes,
            Err(e) => {
                warn!("cannot read panel records: {e}");
                return done();
            }
        };
        let mut gone = vec![];
        let ended = async {
            if noted.is_empty() {
                return Ok(());
            }
            let conn = bus().await?;
            for note in noted {
                if !mine().contains(&note.name) && !end(&conn, &note).await? {
                    gone.push(note);
                }
            }
            Ok::<_, String>(())
        }
        .await;
        if let Err(e) = ended {
            warn!("cannot look for panels of earlier overlays: {e}");
        }
        if let Err(e) = change_notes(&file, |n| n.retain(|n| !gone.contains(n))) {
            warn!("cannot remove old panel records: {e}");
        }
        done();
    });
}

#[test]
fn only_a_complete_note_of_a_panel_scope_counts() {
    let own = name(4242).unwrap();
    assert!(is_panel(&own) && own.starts_with("dictate-panel-4242-"), "{own}");
    assert_ne!(own, name(4242).unwrap());
    for no in [
        "dictate-ui.service",
        "dictate-panel-.scope",
        "dictate-panel-1.scope",
        "dictate-panel-1-0123456.scope",
        "dictate-panel-1-0123456g.scope",
        "dictate-panel-1-012345678.scope",
        "dictate-panel-x-01234567.scope",
        "dictate-panel-1-01234567.service",
        "dictate-panel--01234567.scope",
        "app-dictate-panel-1-01234567.scope",
        "dictate-panel-1-01234567.scope.scope",
        "",
    ] {
        assert!(!is_panel(no), "{no}");
    }
    let id = "00112233445566778899aabbccddeeff";
    let note = Note::parse(&format!("{own} {id}")).unwrap();
    assert_eq!((note.name.as_str(), note.invocation[1], note.line()), (own.as_str(), 0x11, format!("{own} {id}\n")));
    for no in [own.clone(), format!("{own} "), format!("{own} {}", &id[1..]), format!("{own} {id}0"), format!("{own} {id} "), format!("a.scope {id}")] {
        assert_eq!(Note::parse(&no), None, "{no}");
    }
}

#[test]
fn the_notes_are_private_and_a_foreign_file_counts_as_none() {
    use std::os::unix::fs::PermissionsExt;
    let dir = crate::test_dir::TestDir::new("scopes");
    let file = dir.join("ui.panels");
    let note = |n: u8| Note { name: name(n.into()).unwrap(), invocation: [n; 16] };
    let (a, b) = (note(1), note(2));
    assert!(notes(&file).unwrap().is_empty());
    change_notes(&file, |n| n.push(a.clone())).unwrap();
    change_notes(&file, |n| n.push(b.clone())).unwrap();
    assert_eq!(notes(&file).unwrap(), [a.clone(), b.clone()]);
    assert_eq!(std::fs::metadata(&file).unwrap().mode() & 0o777, 0o600);
    change_notes(&file, |n| n.retain(|n| *n != a)).unwrap();
    assert_eq!(notes(&file).unwrap(), std::slice::from_ref(&b));
    assert_eq!(std::fs::read_dir(&*dir).unwrap().count(), 1, "nothing else is left");
    let link = dir.join("link.panels");
    std::os::unix::fs::symlink(&file, &link).unwrap();
    assert!(notes(&link).is_err(), "a link");
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o620)).unwrap();
    assert!(notes(&file).is_err(), "others may write it");
}

/// The types that systemd wants (`busctl --user introspect org.freedesktop.systemd1 /org/freedesktop/systemd1`)
#[test]
fn the_request_has_the_types_of_systemd() {
    let v = request("dictate-panel-7-01234567.scope", 0);
    assert_eq!(v.type_().as_str(), "(ssa(sv)a(sa(sv)))");
    let types: Vec<String> = v.child_value(2).iter().map(|p| p.child_value(1).as_variant().unwrap().type_().as_str().to_string()).collect();
    assert_eq!(types, ["s", "ah", "as", "s", "t"]);
    assert_eq!((vec![0u8; 16],).to_variant().type_().as_str(), "(ay)");
    assert_eq!(("all", libc::SIGTERM).to_variant().type_().as_str(), "(si)");
}

/// The handle belongs to the child also after it has ended, and is no way to another process with its number
#[test]
fn a_handle_of_an_ended_child_reaches_nobody() {
    let mut child = std::process::Command::new("sleep").arg("600").spawn().unwrap();
    let fd = pidfd(child.id()).unwrap();
    terminate(&fd).unwrap();
    assert!(!child.wait().unwrap().success());
    assert_eq!(terminate(&fd).unwrap_err().raw_os_error(), Some(libc::ESRCH));
}

#[test]
fn a_new_invocation_of_the_same_name_is_never_recorded() {
    let dir = crate::test_dir::TestDir::new("scope-change");
    let file = dir.join("ui.panels");
    let first = Note { name: name(42).unwrap(), invocation: [1; 16] };
    let other = Note { invocation: [2; 16], ..first.clone() };
    assert!(record(file.clone(), first.clone(), Some(other)).is_err());
    assert!(record(file.clone(), first, None).is_err());
    assert!(!file.exists());
}

#[test]
fn only_the_standard_socket_inherits_the_old_records() {
    let dir = crate::test_dir::TestDir::new("scope-files");
    let legacy = dir.join("ui.panels");
    let note = Note { name: name(42).unwrap(), invocation: [1; 16] };
    std::fs::write(&legacy, note.line()).unwrap();
    let standard = file_for(&dir.join("ui.sock"));
    for socket in ["ui.test", "ui", "ui.other.sock"] {
        let custom = file_for(&dir.join(socket));
        assert!(notes(&custom).unwrap().is_empty());
        change_notes(&custom, |n| n.push(Note { invocation: [2; 16], ..note.clone() })).unwrap();
        assert_eq!(notes(&standard).unwrap(), std::slice::from_ref(&note));
    }
}

#[test]
fn replace_requires_a_readable_current_record() {
    let dir = crate::test_dir::TestDir::new("scope-replace");
    let file = dir.join("ui.panels");
    let note = Note { name: name(42).unwrap(), invocation: [1; 16] };
    let register = || record(file.clone(), note.clone(), Some(note.clone()));
    let part = dir.join("ui.panels.new");
    std::fs::create_dir(&part).unwrap();
    assert!(register().is_err());
    std::fs::remove_dir(part).unwrap();
    let lifetime = register().unwrap();
    assert!(lifetime.allows_replace());
    std::fs::write(&file, format!("{}partial", note.line())).unwrap();
    assert!(!lifetime.allows_replace());
    assert!(register().is_err());
    std::fs::remove_file(file).unwrap();
    assert!(!lifetime.allows_replace());
    assert!(!Lifetime::Unavailable.allows_replace());
}
