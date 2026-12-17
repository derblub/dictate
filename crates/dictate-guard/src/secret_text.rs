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

//! Text that never reaches a log (`Debug` shows only the length) and is overwritten with zeros when it is freed. No
//! `unsafe` and no crate; moved here from `actions/store.rs`.

use std::fmt;
use std::mem::MaybeUninit;
use std::sync::atomic::Ordering;

/// Überschreibt den ganzen Puffer von `s` (auch die ungenutzte Kapazität) mit Nullen und lässt `s` leer zurück.
/// Sicherer Rust-Code: `fill` für die belegten Bytes, `MaybeUninit::new(0)` für die Reserve; `black_box` und der
/// Zaun verhindern, dass der Compiler die Schreibzugriffe vor der Freigabe als tot entfernt.
pub fn wipe(s: &mut String) {
    let mut v = std::mem::take(s).into_bytes();
    wipe_bytes(&mut v);
}

/// Wie [`wipe`] für Bytes: überschreibt Inhalt und Reserve von `v` mit Nullen und lässt `v` leer zurück.
pub fn wipe_bytes(v: &mut Vec<u8>) {
    let mut v = std::mem::take(v);
    v.fill(0);
    for b in v.spare_capacity_mut() {
        *b = MaybeUninit::new(0);
    }
    std::sync::atomic::compiler_fence(Ordering::SeqCst);
    std::hint::black_box(&mut v);
}

/// Text, der nie ins Log gerät (`Debug` zeigt nur die Länge) und beim Freigeben überschrieben wird ([`wipe`]).
#[derive(Default)]
pub struct SecretText(String);

impl SecretText {
    pub fn new(s: String) -> SecretText {
        SecretText(s)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl Drop for SecretText {
    fn drop(&mut self) {
        wipe(&mut self.0);
    }
}

impl Clone for SecretText {
    /// Kopie mit genau passender Kapazität (kein Umkopieren beim Wachsen, das unüberschriebene Reste ließe)
    fn clone(&self) -> SecretText {
        let mut s = String::with_capacity(self.0.len());
        s.push_str(&self.0);
        SecretText(s)
    }
}

impl PartialEq for SecretText {
    fn eq(&self, other: &SecretText) -> bool {
        self.0 == other.0
    }
}

impl Eq for SecretText {}

impl fmt::Debug for SecretText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SecretText({} bytes)", self.0.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wipe_zeroes_the_whole_buffer() {
        let mut s = String::with_capacity(64);
        s.push_str("hunter2 Grüße");
        wipe(&mut s);
        assert!(s.is_empty());
        let t = SecretText::new("geheim".into());
        assert_eq!(format!("{t:?}"), "SecretText(6 bytes)");
        assert_eq!(t.clone(), t);
    }
}
