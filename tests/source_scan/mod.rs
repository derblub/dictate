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

//! The source scans of the tests that look at what the code of a program may do (`no_shell_anywhere` of the overlay and of
//! the palette panel): the text of a source file without its comments and without its test module. Only for tests, std only;
//! each program includes this file with `#[path = …] mod source_scan;` in its test module.

#![allow(dead_code)]

/// Quelltext ohne Kommentare und ohne Testmodul. Geschnitten wird nur am Testmodul (`#[cfg(test)]` vor
/// `mod tests`), nicht an einem anderen `#[cfg(test)]` (seit W5 etwa in `niri::socket`): sonst bliebe der Rest der
/// Datei ungeprüft. `//` beginnt nur außerhalb von Strings einen Kommentar (W5 Durchsicht H1: sonst verschwand
/// `let u = "https://x"; Command::new(p)` hinter der Adresse)
pub fn code(src: &str) -> String {
    let body = test_module(src).map_or(src, |i| &src[..i]);
    strip_comments(body)
}

/// Entfernt Zeilenkommentare außerhalb von String-Literalen (gewöhnliche mit Escapes, rohe `r#"…"#`, Zeichen `'"'`)
pub fn strip_comments(src: &str) -> String {
    let b = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    let mut start = 0;
    while i < b.len() {
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'/') => {
                out.push_str(&src[start..i]);
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
                start = i;
                continue;
            }
            b'\'' if b.get(i + 2) == Some(&b'\'') || (b.get(i + 1) == Some(&b'\\') && b.get(i + 3) == Some(&b'\'')) => {
                // Zeichenliteral wie '"' oder '\"'
                i += if b[i + 1] == b'\\' { 4 } else { 3 };
                continue;
            }
            b'r' if matches!(b.get(i + 1), Some(b'"' | b'#')) && (i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_')) => {
                let mut j = i + 1;
                while b.get(j) == Some(&b'#') {
                    j += 1;
                }
                if b.get(j) == Some(&b'"') {
                    let end = format!("\"{}", "#".repeat(j - i - 1));
                    i = src[j + 1..].find(&end).map_or(b.len(), |k| j + 1 + k + end.len());
                    continue;
                }
            }
            b'"' => {
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
            }
            _ => {}
        }
        i += 1;
    }
    out.push_str(&src[start.min(src.len())..]);
    out
}

/// Anfang des Testmoduls: `#[cfg(test)]`, danach höchstens Attribute, dann `mod tests`
pub fn test_module(src: &str) -> Option<usize> {
    src.match_indices("#[cfg(test)]").map(|(i, _)| i).find(|&i| {
        let mut rest = src[i + "#[cfg(test)]".len()..].trim_start();
        while rest.starts_with("#[") {
            rest = rest.split_once('\n').map_or("", |(_, r)| r).trim_start();
        }
        rest.starts_with("mod tests")
    })
}

