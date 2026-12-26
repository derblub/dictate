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
//! process and stays (mounts, system calls, capabilities).
//!
//! The name of the scope is also how an overlay finds a panel that an earlier one left behind: it has no session with it. Such
//! panels end when the session locks and before another panel opens ([`end_others`]). Only names of the exact form of
//! [`name`] are touched, and only at the user's own manager.
//!
//! The panel is asked with SIGTERM and not through `StopUnit`: a panel that has closed its window and only offers the copied
//! text to other programs ignores the signal, as the text would be gone from the clipboard.
//!
//! Without a session bus or a user manager the panel starts all the same. It then stays in the control group of the overlay:
//! under the unit systemd ends both together, so nothing is left behind that the lock would have to reach.

use gtk::prelude::*;
use gtk::{gio, glib};
use std::io::Read;
use std::time::Duration;
use tracing::{debug, info, warn};

const SYSTEMD: &str = "org.freedesktop.systemd1";
const PATH: &str = "/org/freedesktop/systemd1";
const MANAGER: &str = "org.freedesktop.systemd1.Manager";
/// How long one call may take
const CALL_MS: i32 = 400;
/// How long a panel that does not react may take to end at logout, before systemd kills it
const STOP: Duration = Duration::from_secs(2);
const PREFIX: &str = "dictate-panel-";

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
    parts.is_some_and(|(pid, random)| {
        !pid.is_empty()
            && pid.len() <= 10
            && pid.bytes().all(|b| b.is_ascii_digit())
            && random.len() == 8
            && random.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

/// Of the units that the manager lists, the panels that are not `mine`
fn others(units: impl IntoIterator<Item = String>, mine: &[String]) -> Vec<String> {
    units.into_iter().filter(|u| is_panel(u) && !mine.contains(u)).collect()
}

/// Is there a session bus to ask? If not, [`end_others`] has nothing to find
pub fn available() -> bool {
    crate::mpris::bus_configured()
}

async fn call(conn: &gio::DBusConnection, method: &str, args: glib::Variant, reply: &str) -> Result<glib::Variant, String> {
    let ty = glib::VariantTy::new(reply).map_err(|e| e.to_string())?;
    conn.call_future(Some(SYSTEMD), PATH, MANAGER, method, Some(&args), Some(ty), gio::DBusCallFlags::NO_AUTO_START, CALL_MS)
        .await
        .map_err(|e| e.message().to_string())
}

async fn bus() -> Result<gio::DBusConnection, String> {
    if !available() {
        return Err("no session bus".into());
    }
    let conn = gio::bus_get_future(gio::BusType::Session).await.map_err(|e| e.message().to_string())?;
    // the overlay goes on without the bus
    conn.set_exit_on_close(false);
    Ok(conn)
}

/// The arguments of `StartTransientUnit` for the scope `name` around the process `pid`. It ends with the graphical session, and
/// nothing of it stays in the list of units
fn request(name: &str, pid: u32) -> glib::Variant {
    let property = |key: &str, value: glib::Variant| (key.to_string(), value);
    let properties = vec![
        property("Description", "dictate - a panel of the overlay".to_variant()),
        property("PIDs", vec![pid].to_variant()),
        property("PartOf", vec!["graphical-session.target"].to_variant()),
        property("CollectMode", "inactive-or-failed".to_variant()),
        property("TimeoutStopUSec", (STOP.as_micros() as u64).to_variant()),
    ];
    let auxiliary: Vec<(String, Vec<(String, glib::Variant)>)> = vec![];
    (name, "fail", properties, auxiliary).to_variant()
}

/// Moves the panel `pid` into the scope `name`
pub fn enclose(name: String, pid: u32) {
    glib::spawn_future_local(async move {
        let done = async { call(&bus().await?, "StartTransientUnit", request(&name, pid), "(o)").await }.await;
        match done {
            Ok(_) => debug!("panel process {pid} has its own scope"),
            Err(e) => warn!("panel process {pid} has no scope of its own ({e}): systemd ends it together with the overlay"),
        }
    });
}

/// Ends the panels of earlier overlays, then calls `done`, also if nothing could be asked. `mine`: the scopes that are not
/// touched, asked for right before the first signal, as a panel may have started meanwhile
pub fn end_others(mine: impl Fn() -> Vec<String> + 'static, done: impl FnOnce() + 'static) {
    glib::spawn_future_local(async move {
        let ended = async {
            let conn = bus().await?;
            let args = (Vec::<String>::new(), vec![format!("{PREFIX}*.scope")]).to_variant();
            let units = call(&conn, "ListUnitsByPatterns", args, "(a(ssssssouso))").await?.child_value(0);
            for unit in others(units.iter().filter_map(|u| u.child_value(0).get::<String>()), &mine()) {
                info!("ending a panel that an earlier overlay left behind");
                if let Err(e) = call(&conn, "KillUnit", (unit, "all", libc::SIGTERM).to_variant(), "()").await {
                    warn!("it did not end: {e}");
                }
            }
            Ok::<_, String>(())
        }
        .await;
        if let Err(e) = ended {
            debug!("no look for panels of earlier overlays: {e}");
        }
        done();
    });
}

#[test]
fn only_the_names_of_panel_scopes_count() {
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
    let left = "dictate-panel-7-01234567.scope".to_string();
    assert_eq!(others([own.clone(), left.clone(), "session.slice".into()], std::slice::from_ref(&own)), [left]);
}

/// The types that systemd wants (`busctl --user introspect org.freedesktop.systemd1 /org/freedesktop/systemd1`)
#[test]
fn the_request_has_the_types_of_systemd() {
    let v = request("dictate-panel-7-01234567.scope", 7);
    assert_eq!(v.type_().as_str(), "(ssa(sv)a(sa(sv)))");
    let types: Vec<String> = v.child_value(2).iter().map(|p| p.child_value(1).as_variant().unwrap().type_().as_str().to_string()).collect();
    assert_eq!(types, ["s", "au", "as", "s", "t"]);
    assert_eq!((Vec::<String>::new(), vec![String::new()]).to_variant().type_().as_str(), "(asas)");
    assert_eq!((String::new(), "all", libc::SIGTERM).to_variant().type_().as_str(), "(ssi)");
}
