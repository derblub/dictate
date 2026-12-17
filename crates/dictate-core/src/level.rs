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

//! Level of the input for the overlay: RMS in dBFS over windows of about 100 ms with a speech flag. Moved from
//! `dictate::audio` (phase 1, block 4 of `PLAN-phase-1-core-split.md`); the core emits it as `Event::Level`. Levels are
//! numbers, never audio, and are never logged.

use crate::stream::RATE;

/// Pegel pro Messfenster (~100 ms): RMS in dBFS plus Sprach-Flag.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Level {
    pub db: f32,
    pub speech: bool,
}

/// Schwelle für „Sprache“ (RMS über 100 ms). Raumrauschen liegt bei etwa −77 dBFS.
pub const SPEECH_DB: f32 = -50.0;
const WINDOW_SAMPLES: usize = RATE / 10;
/// Nachlauf, damit das Flag zwischen Silben nicht flackert
const HANGOVER_WINDOWS: u32 = 2;

pub fn rms_db(pcm: &[f32]) -> f32 {
    if pcm.is_empty() {
        return -120.0;
    }
    let ms = pcm.iter().map(|s| s * s).sum::<f32>() / pcm.len() as f32;
    (10.0 * ms.max(1e-12).log10()).max(-120.0)
}

/// Fasst Blöcke zu höchstens 10 Pegelwerten pro Sekunde zusammen.
#[derive(Default)]
pub struct LevelMeter {
    sum_sq: f64,
    n: usize,
    hang: u32,
}

impl LevelMeter {
    pub fn push(&mut self, pcm: &[f32]) -> Option<Level> {
        self.sum_sq += pcm.iter().map(|s| (*s as f64) * (*s as f64)).sum::<f64>();
        self.n += pcm.len();
        if self.n < WINDOW_SAMPLES {
            return None;
        }
        let ms = (self.sum_sq / self.n as f64).max(1e-12);
        let db = ((10.0 * ms.log10()) as f32).max(-120.0);
        self.sum_sq = 0.0;
        self.n = 0;
        if db > SPEECH_DB {
            self.hang = HANGOVER_WINDOWS;
        } else {
            self.hang = self.hang.saturating_sub(1);
        }
        Some(Level { db: (db * 10.0).round() / 10.0, speech: db > SPEECH_DB || self.hang > 0 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Capture blocks of 10 ms, as the Linux service reads them (`dictate::audio::BLOCK_SAMPLES`)
    const BLOCK_SAMPLES: usize = RATE / 100;

    fn sine(amp: f32, n: usize) -> Vec<f32> {
        (0..n).map(|i| amp * (i as f32 * 0.3).sin()).collect()
    }

    #[test]
    fn rms_of_full_scale_square_is_zero_db() {
        assert!((rms_db(&vec![1.0; 100])).abs() < 0.01);
        assert_eq!(rms_db(&[]), -120.0);
        assert_eq!(rms_db(&[0.0; 10]), -120.0);
    }

    #[test]
    fn meter_emits_at_most_10_hz() {
        let mut m = LevelMeter::default();
        let mut n = 0;
        for _ in 0..(RATE / BLOCK_SAMPLES) {
            if m.push(&sine(0.1, BLOCK_SAMPLES)).is_some() {
                n += 1;
            }
        }
        assert!((9..=10).contains(&n), "{n}");
    }

    #[test]
    fn speech_flag_with_hangover() {
        let mut m = LevelMeter::default();
        let window = |m: &mut LevelMeter, amp| (0..WINDOW_SAMPLES / BLOCK_SAMPLES).filter_map(|_| m.push(&sine(amp, BLOCK_SAMPLES))).last();
        let loud = |m: &mut LevelMeter| window(m, 0.1);
        let quiet = |m: &mut LevelMeter| window(m, 0.0001);
        assert!(loud(&mut m).unwrap().speech);
        // Nachlauf: die ersten zwei leisen Fenster gelten noch als Sprache
        assert!(quiet(&mut m).unwrap().speech);
        quiet(&mut m);
        let l = quiet(&mut m).unwrap();
        assert!(!l.speech);
        assert!(l.db < -70.0);
    }
}
