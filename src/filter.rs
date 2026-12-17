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

//! Hallucination filter and text smoothing; the code lives in `dictate-core` (phase 1, block 4 of
//! `PLAN-phase-1-core-split.md`), this path stays for existing callers. The tests stay here because they read the
//! default blocklist of the configuration, which the core does not know.

pub use dictate_core::filter::*;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::segment::Segment;

    fn bl() -> Vec<String> {
        crate::config::Config::default().blocklist
    }

    fn seg(text: &str, nsp: f32) -> Segment {
        Segment { text: text.into(), t0_ms: 0, t1_ms: 0, no_speech_prob: nsp }
    }

    #[test]
    fn normalize_basics() {
        assert_eq!(normalize("  Vielen Dank!  "), "vielen dank");
        assert_eq!(normalize("Fluorchlor-Kohlenwasserstoffe, FCKW."), "fluorchlor kohlenwasserstoffe fckw");
        assert_eq!(normalize("Don't"), "dont");
    }

    #[test]
    fn blocklist_matches_whole_phrase_only() {
        assert!(is_blocked("Vielen Dank.", &bl()));
        assert!(is_blocked(" vielen dank ", &bl()));
        assert!(is_blocked("Vielen Dank. Vielen Dank fürs Zuschauen!", &bl()));
        assert!(!is_blocked("Untertitel im Auftrag des ZDF, 2021", &bl()));
        assert!(!is_blocked("Vielen Dank für die Blumen.", &bl()));
        assert!(!is_blocked("", &bl()));
    }

    #[test]
    fn no_speech_segments_dropped() {
        let segs = [seg(" Hallo Welt.", 0.1), seg(" Vielen Dank.", 0.9)];
        assert_eq!(segments_to_text(&segs, &bl()), "Hallo Welt.");
        assert_eq!(segments_to_text(&[seg(" Vielen Dank.", 0.0)], &bl()), "");
    }

    #[test]
    fn loops_are_collapsed() {
        assert_eq!(collapse_repeats("ja ja ja ja ja gut"), "ja gut");
        assert_eq!(collapse_repeats("ja ja ja gut"), "ja ja ja gut");
        assert_eq!(collapse_repeats("Das ist gut. Das ist gut. Das ist gut. Das ist gut. Ende"), "Das ist gut. Ende");
        assert_eq!(collapse_repeats("a b a b a b a b a b c"), "a b c");
        assert_eq!(collapse_repeats("Der Umwelt, der Umwelt, der Umwelt, der Umwelt, der Umwelt, der Umwelt, der Umwelt,"), "Der Umwelt,");
        assert_eq!(collapse_repeats("dass die Welt der Welt der Welt der Welt der Welt der"), "dass die Welt der");
    }

    #[test]
    fn join_smooths_seams() {
        assert_eq!(join("", " Hallo "), "Hallo");
        assert_eq!(join("Hallo", ""), "Hallo");
        assert_eq!(join("Hallo  Welt.", "  Wie geht's?"), "Hallo Welt. Wie geht's?");
        assert_eq!(join("Er sagte...", "dass es geht."), "Er sagte dass es geht.");
        assert_eq!(join("Er sagte", "...dass es geht."), "Er sagte dass es geht.");
        assert_eq!(join("Er sagte...", "Das geht."), "Er sagte... Das geht.");
        assert_eq!(join("wurden seine", "seine Verdienste"), "wurden seine Verdienste");
        assert_eq!(join("Ende.", "Ende gut"), "Ende. Ende gut");
        assert_eq!(join("Hallo", ", Welt"), "Hallo, Welt");
    }
}
