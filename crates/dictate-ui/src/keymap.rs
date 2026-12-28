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

//! Belegung der eigenen virtuellen Tastatur (T2, `zwp_virtual_keyboard_v1`; PLAN-wayland.md 3.4, Spike S2) und die
//! Tastenfolgen, die `dictate-ui` darüber schickt. Ohne Wayland: das Gerät selbst steht in `src/bin/dictate-ui/vkbd.rs`.
//!
//! **Belegung.** Zeichen liegen **nur** auf den evdev-Codes von [`STANDARD`] (Buchstaben-, Ziffern- und Satzzeichentasten
//! des Hauptblocks): Chromium deutet manche Codes nach ihrer physischen Bedeutung (gemessen: Code 14 = Rücktaste löschte
//! das vorige Zeichen, wenn dort `:` lag); Esc, Tab, Return, Rücktaste, Ziffernblock, Navigation und Sondertasten
//! bekommen nie ein Zeichen. Leerzeichen, Return, Rücktaste, Shift und Ctrl liegen auf ihren echten Codes ([`FIXED`]).
//!
//! **One map for all ordinary text** (block 11c). A program under XWayland reads a key with the map that is current when it
//! gets to the key, not with the one it was pressed with. Every change of the map while such a program is behind turns
//! characters into others: a letter of 483 characters was right in 1 of 5 runs when each key had one character and the map
//! was made for the text. So the map is always the same ([`STANDARD`], two characters per key, the second one with Shift):
//! for every text, for backspaces and line breaks and for the `Ctrl+V`. Characters that are not in it replace ones that this
//! text does not need ([`Keymap::for_text`]), all others stay where they are. Only a text with more different characters than
//! there are places is split into parts with a map each ([`segments`]).
//!
//! **The key of V carries nothing but `v` and `V`**: a window that hung past the deadline of a paste reads the `Ctrl+V` with
//! the map of the next typed text (measured). Another character on that key would make it another shortcut, such as `Ctrl+W`.
//!
//! **Anschläge.** Jede Taste wird in derselben Nachrichtenfolge gedrückt und losgelassen ([`Stroke`]), Modifikatoren
//! eines Akkords umschließen ihn ganz. Zwischen zwei `flush` hält das Gerät also nie eine Taste: niri lässt beim
//! Zerstören des Geräts und beim Prozessende nicht los (S2), das Zielprogramm wiederholte sonst die Taste.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

/// The standard map: evdev code, character without and with Shift. Letters and digits sit where a German keyboard has them, the
/// rest is what dictated and rewritten text uses most
const STANDARD: [(u32, char, char); 48] = [
    (2, '1', '!'),
    (3, '2', '"'),
    (4, '3', '„'),
    (5, '4', '“'),
    (6, '5', '%'),
    (7, '6', '&'),
    (8, '7', '/'),
    (9, '8', '('),
    (10, '9', ')'),
    (11, '0', '='),
    (12, 'ß', '?'),
    (13, '\'', '*'),
    (16, 'q', 'Q'),
    (17, 'w', 'W'),
    (18, 'e', 'E'),
    (19, 'r', 'R'),
    (20, 't', 'T'),
    (21, 'z', 'Z'),
    (22, 'u', 'U'),
    (23, 'i', 'I'),
    (24, 'o', 'O'),
    (25, 'p', 'P'),
    (26, 'ü', 'Ü'),
    (27, '+', '–'),
    (30, 'a', 'A'),
    (31, 's', 'S'),
    (32, 'd', 'D'),
    (33, 'f', 'F'),
    (34, 'g', 'G'),
    (35, 'h', 'H'),
    (36, 'j', 'J'),
    (37, 'k', 'K'),
    (38, 'l', 'L'),
    (39, 'ö', 'Ö'),
    (40, 'ä', 'Ä'),
    (41, '…', '€'),
    (43, '#', '’'),
    (44, 'y', 'Y'),
    (45, 'x', 'X'),
    (46, 'c', 'C'),
    (KEY_V, 'v', 'V'),
    (48, 'b', 'B'),
    (49, 'n', 'N'),
    (50, 'm', 'M'),
    (51, ',', ';'),
    (52, '.', ':'),
    (53, '-', '_'),
    (86, '@', '°'),
];

/// Characters of [`STANDARD`] that give up their place first; then the others in the order of the table
const SPARE: &str = "°’#*+=…&%_@€–/'";

/// How many different characters a map takes for certain (without the space and `v`, `V`, whose key is never given away)
pub const PLACES: usize = (STANDARD.len() - 1) * 2;

pub const KEY_BACKSPACE: u32 = 14;
pub const KEY_ENTER: u32 = 28;
pub const KEY_LEFTCTRL: u32 = 29;
pub const KEY_LEFTSHIFT: u32 = 42;
pub const KEY_V: u32 = 47;
pub const KEY_SPACE: u32 = 57;

/// Tasten auf ihren echten Codes, in jeder Belegung
pub const FIXED: [(u32, &str); 5] =
    [(KEY_BACKSPACE, "BackSpace"), (KEY_ENTER, "Return"), (KEY_LEFTCTRL, "Control_L"), (KEY_LEFTSHIFT, "Shift_L"), (KEY_SPACE, "space")];

/// Bits der Modifikatoren in `zwp_virtual_keyboard_v1.modifiers` (Standard-Maske: Shift, Lock, Control, …)
pub const MOD_SHIFT: u32 = 1;
pub const MOD_CTRL: u32 = 4;

/// Keysym eines Zeichens: Buchstaben und Ziffern mit Namen, Latin-1 mit dem klassischen Wert (wie wtype; mit
/// `U`-Keysyms verlor Chromium Zeichen, S2), alles andere als `U+XXXX`-Keysym
pub fn keysym(c: char) -> String {
    match c {
        ' ' => "space".into(),
        c if c.is_ascii_alphanumeric() => c.to_string(),
        c if matches!(c as u32, 0x21..=0x7e | 0xa0..=0xff) => format!("0x{:x}", c as u32),
        c => format!("U{:04X}", c as u32),
    }
}

/// A map: evdev code → keysyms without and with Shift
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keymap {
    keys: BTreeMap<u32, (String, Option<String>)>,
    /// Character → code, with Shift?
    chars: BTreeMap<char, (u32, bool)>,
}

impl Keymap {
    /// The map for ordinary text, keys without text and the `Ctrl+V`
    pub fn standard() -> Keymap {
        Keymap::with(&BTreeMap::from_iter(STANDARD.iter().flat_map(|&(code, plain, shifted)| [(plain, (code, false)), (shifted, (code, true))])))
    }

    fn with(places: &BTreeMap<char, (u32, bool)>) -> Keymap {
        let mut keys: BTreeMap<u32, (String, Option<String>)> = FIXED.iter().map(|&(c, s)| (c, (s.to_string(), None))).collect();
        for (&c, &(code, shift)) in places {
            let key = keys.entry(code).or_insert_with(|| ("NoSymbol".into(), None));
            if shift {
                key.1 = Some(keysym(c));
            } else {
                key.0 = keysym(c);
            }
        }
        let mut chars = places.clone();
        chars.insert(' ', (KEY_SPACE, false));
        Keymap { keys, chars }
    }

    /// One map with every character of `text`: the standard map, in which characters it lacks take the places of ones that
    /// `text` does not contain. `None`: too many different characters, or a control character other than a line break (the
    /// output removes those before, `output::sanitize`; line breaks are keys of their own)
    pub fn for_text(text: &str) -> Option<Keymap> {
        let needed: BTreeSet<char> = text.chars().filter(|&c| c != '\n').collect();
        if needed.iter().any(|c| c.is_control()) {
            return None;
        }
        let mut map = Keymap::standard();
        let missing: Vec<char> = needed.iter().copied().filter(|c| !map.chars.contains_key(c)).collect();
        if missing.is_empty() {
            return Some(map);
        }
        let table = STANDARD.iter().filter(|(code, ..)| *code != KEY_V).flat_map(|&(_, plain, shifted)| [plain, shifted]);
        let mut spare = SPARE.chars().chain(table.filter(|c| !SPARE.contains(*c))).filter(|c| !needed.contains(c));
        let mut places = std::mem::take(&mut map.chars);
        places.remove(&' ');
        for c in missing {
            let place = places.remove(&spare.next()?)?;
            places.insert(c, place);
        }
        Some(Keymap::with(&places))
    }

    /// The stroke for a character of this map
    pub fn stroke(&self, c: char) -> Option<Stroke> {
        self.chars.get(&c).map(|&(code, shift)| if shift { Stroke::chord(KEY_LEFTSHIFT, MOD_SHIFT, code) } else { Stroke::tap(code) })
    }

    /// Alle belegten Codes (für Tests)
    pub fn codes(&self) -> impl Iterator<Item = u32> + '_ {
        self.keys.keys().copied()
    }

    /// XKB-Text der Belegung (xkb-Keycode = evdev-Code + 8), wie ihn `zwp_virtual_keyboard_v1.keymap` erwartet.
    /// `upload` has to differ for every upload and becomes part of the name: niri sends a map to the programs only if it is
    /// not the one it sent last. A program that started since then got the map of the real keyboard and would read the keys of
    /// an unchanged map with that one (measured, block 11c)
    pub fn to_xkb(&self, upload: u128) -> String {
        let mut s = String::from("xkb_keymap {\nxkb_keycodes \"dictate\" {\nminimum = 8;\nmaximum = 255;\n");
        for code in self.keys.keys() {
            let _ = writeln!(s, "<K{code}> = {};", code + 8);
        }
        s += "};\nxkb_types \"dictate\" { include \"complete\" };\nxkb_compat \"dictate\" { include \"complete\" };\n";
        let _ = writeln!(s, "xkb_symbols \"dictate_{upload}\" {{");
        for (code, (plain, shifted)) in &self.keys {
            let _ = match shifted {
                Some(shifted) => writeln!(s, "key <K{code}> {{[ {plain}, {shifted} ]}};"),
                None => writeln!(s, "key <K{code}> {{[ {plain} ]}};"),
            };
        }
        let _ = writeln!(s, "modifier_map Shift {{ <K{KEY_LEFTSHIFT}> }};");
        let _ = writeln!(s, "modifier_map Control {{ <K{KEY_LEFTCTRL}> }};");
        s += "};\n};\n";
        s
    }
}

/// `text` in parts with a map each (the order stays): one part unless it has more different characters than a map takes.
/// `None`: a control character other than a line break
pub fn segments(text: &str) -> Option<Vec<(Keymap, String)>> {
    if text.is_empty() {
        return Some(Vec::new());
    }
    if text.chars().any(|c| c.is_control() && c != '\n') {
        return None;
    }
    if let Some(map) = Keymap::for_text(text) {
        return Some(vec![(map, text.to_string())]);
    }
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut distinct = BTreeSet::new();
    for c in text.chars() {
        if !distinct.contains(&c) && distinct.len() == PLACES {
            out.push((Keymap::for_text(&cur)?, std::mem::take(&mut cur)));
            distinct.clear();
        }
        distinct.insert(c);
        cur.push(c);
    }
    out.push((Keymap::for_text(&cur)?, cur));
    Some(out)
}

/// Ein Tastenereignis: Code und gedrückt/losgelassen, dazu die Modifikator-Maske, die danach gilt
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ev {
    pub code: u32,
    pub down: bool,
    /// `Some(maske)`: danach `modifiers(maske, …)` senden
    pub mods: Option<u32>,
}

/// Ein ganzer Anschlag (Taste oder Akkord): wird ohne `flush` dazwischen gesendet und lässt alles wieder los
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stroke(pub Vec<Ev>);

impl Stroke {
    /// Eine Taste drücken und loslassen
    pub fn tap(code: u32) -> Stroke {
        Stroke(vec![Ev { code, down: true, mods: None }, Ev { code, down: false, mods: None }])
    }

    /// Modifikator halten (Code und Bit), Taste drücken und loslassen, Modifikator loslassen
    pub fn chord(modifier: u32, bit: u32, code: u32) -> Stroke {
        Stroke(vec![
            Ev { code: modifier, down: true, mods: Some(bit) },
            Ev { code, down: true, mods: None },
            Ev { code, down: false, mods: None },
            Ev { code: modifier, down: false, mods: Some(0) },
        ])
    }

    pub fn shift_return() -> Stroke {
        Stroke::chord(KEY_LEFTSHIFT, MOD_SHIFT, KEY_ENTER)
    }

    pub fn ctrl_v() -> Stroke {
        Stroke::chord(KEY_LEFTCTRL, MOD_CTRL, KEY_V)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Codes, die nie ein Zeichen tragen dürfen (Sonderbedeutung in Programmen, S2)
    const SPECIAL: [u32; 16] = [1, 14, 15, 28, 29, 42, 54, 55, 56, 57, 58, 96, 97, 100, 125, 126];

    /// The code of the character key in a stroke and whether Shift is held
    fn place(map: &Keymap, c: char) -> (u32, bool) {
        let s = map.stroke(c).unwrap_or_else(|| panic!("{c:?} missing"));
        (s.0.iter().find(|e| e.down && e.code != KEY_LEFTSHIFT).unwrap().code, s.0.len() > 2)
    }

    const ORDINARY: &str = "Sehr geehrte Frau Müller, vielen Dank für Ihre E-Mail vom 12.03.2026 („Angebot Nr. 47“): 30 % Rabatt – das passt! \
        Größe, Übung, Ärger, Öl? Zwölf Boxkämpfer jagen Viktor quer über den großen Sylter Deich; 50 € & mehr … info@example.org/x_y #1 + 2 = 3 * 'a' \"b\" 20 °C it’s";

    #[test]
    fn chars_only_on_allowed_codes() {
        let text = "Grüße, Maß: äöü ÄÖÜ ß € – „ok“ :,-.;!?/()=+*#'<>|@{}[]^°§$%&_~`\\\"";
        for (map, part) in segments(text).unwrap() {
            for c in part.chars().filter(|&c| c != ' ') {
                let (code, _) = place(&map, c);
                assert!(!SPECIAL.contains(&code), "{c:?} on special code {code}");
            }
            assert_eq!(place(&map, ' '), (KEY_SPACE, false));
            for code in map.codes() {
                assert!(STANDARD.iter().any(|&(c, ..)| c == code) || FIXED.iter().any(|&(f, _)| f == code), "{code}");
            }
        }
        assert!(STANDARD.iter().all(|(c, ..)| !SPECIAL.contains(c)));
        // no character twice, none lost
        assert_eq!(Keymap::standard().chars.len(), STANDARD.len() * 2 + 1);
        assert!(SPARE.chars().all(|c| Keymap::standard().stroke(c).is_some()));
    }

    /// Block 11c: ordinary text, keys without text and the paste share one map, whatever the text
    #[test]
    fn ordinary_text_never_changes_the_map() {
        let standard = Keymap::standard();
        for text in [ORDINARY, "x", "", "Zeile\nZeile"] {
            assert_eq!(Keymap::for_text(text).unwrap(), standard, "{text:?}");
        }
        assert_eq!(segments(ORDINARY).unwrap(), vec![(standard, ORDINARY.to_string())]);
    }

    /// Characters outside the standard map take places the text does not need; everything else stays
    #[test]
    fn rare_characters_move_nothing_else() {
        let standard = Keymap::standard();
        let map = Keymap::for_text("ls ~/x | grep [a-z] {§} \\ $HOME ° ’").unwrap();
        for c in "ls ~/x|grep[a-z]{§}\\$HOME°’".chars() {
            assert!(map.stroke(c).is_some(), "{c:?}");
        }
        let moved = standard.chars.iter().filter(|(c, place)| map.chars.get(c) != Some(place)).count();
        assert_eq!(moved, 9, "one place for each of ~ | [ ] {{ }} § \\ $");
    }

    /// Whatever is typed after a paste, a `Ctrl+V` that a program reads late never is another shortcut
    #[test]
    fn the_key_of_v_carries_nothing_but_v() {
        let foreign: String = (0..PLACES as u32).map(|i| char::from_u32(0x4e00 + i).unwrap()).collect();
        for map in [Keymap::standard(), Keymap::for_text(&foreign).unwrap(), Keymap::for_text("ohne den Buchstaben §~|").unwrap()] {
            assert_eq!((place(&map, 'v'), place(&map, 'V')), ((KEY_V, false), (KEY_V, true)));
            assert_eq!(map.chars.values().filter(|(code, _)| *code == KEY_V).count(), 2);
        }
    }

    #[test]
    fn more_distinct_chars_than_places_split_into_segments() {
        let foreign = |n: usize| (0..n as u32).map(|i| char::from_u32(0x4e00 + i).unwrap()).collect::<String>();
        let text = foreign(2 * PLACES + 10);
        let segs = segments(&text).unwrap();
        assert_eq!(segs.len(), 3);
        assert_eq!(segs.iter().map(|(_, t)| t.as_str()).collect::<String>(), text);
        for (map, part) in &segs {
            assert!(part.chars().all(|c| map.stroke(c).is_some()));
        }
        assert_eq!(segments("").unwrap(), vec![]);
        assert_eq!(segments(&(foreign(PLACES) + " vV ")).unwrap().len(), 1);
        assert_eq!(segments(&foreign(PLACES + 1)).unwrap().len(), 2);
    }

    #[test]
    fn control_chars_are_refused() {
        assert!(segments("a\u{1b}b").is_none());
        assert!(segments("a\u{9b}b").is_none());
        assert!(Keymap::for_text("\t").is_none());
    }

    #[test]
    fn keysyms() {
        assert_eq!(keysym('a'), "a");
        assert_eq!(keysym('Z'), "Z");
        assert_eq!(keysym('7'), "7");
        assert_eq!(keysym(':'), "0x3a");
        assert_eq!(keysym('ß'), "0xdf");
        assert_eq!(keysym('€'), "U20AC");
        assert_eq!(keysym('„'), "U201E");
        assert_eq!(keysym(' '), "space");
    }

    #[test]
    fn xkb_text_lists_every_key_once() {
        let x = Keymap::standard().to_xkb(7);
        assert!(x.contains("xkb_symbols \"dictate_7\" {") && x != Keymap::standard().to_xkb(8));
        assert!(x.contains("<K2> = 10;") && x.contains("key <K2> {[ 1, 0x21 ]};"));
        assert!(x.contains("key <K30> {[ a, A ]};") && x.contains("key <K41> {[ U2026, U20AC ]};") && x.contains("key <K47> {[ v, V ]};"));
        assert!(x.contains("key <K14> {[ BackSpace ]};") && x.contains("key <K28> {[ Return ]};"));
        assert!(x.contains("modifier_map Shift { <K42> };") && x.contains("modifier_map Control { <K29> };"));
        assert_eq!(x.matches("key <K").count(), STANDARD.len() + FIXED.len());
    }

    /// Kein Anschlag lässt eine Taste oder einen Modifikator gedrückt
    #[test]
    fn strokes_release_everything() {
        for s in [Stroke::tap(30), Keymap::standard().stroke('A').unwrap(), Stroke::shift_return(), Stroke::ctrl_v(), Stroke::tap(KEY_BACKSPACE)] {
            let mut down = std::collections::BTreeSet::new();
            let mut mods = 0;
            for e in &s.0 {
                if e.down {
                    assert!(down.insert(e.code), "pressed twice: {s:?}");
                } else {
                    assert!(down.remove(&e.code), "released without press: {s:?}");
                }
                if let Some(m) = e.mods {
                    mods = m;
                }
            }
            assert!(down.is_empty() && mods == 0, "{s:?}");
        }
        assert_eq!(Stroke::ctrl_v().0[0], Ev { code: KEY_LEFTCTRL, down: true, mods: Some(MOD_CTRL) });
    }
}
