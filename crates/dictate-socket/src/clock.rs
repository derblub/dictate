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

//! The clock for the life of a report (`dictate-diagnose` and its panel). `Instant` is `CLOCK_MONOTONIC`, which stands still while the machine is suspended: a
//! report collected before a night's sleep would live on for the rest of its 30 minutes afterwards. `CLOCK_BOOTTIME` runs on
//! (security review of PR 111).

use std::time::Duration;

/// The time since boot, the time in suspend included.
pub fn boottime() -> Duration {
    // SAFETY: timespec is plain data, and clock_gettime only writes into the valid struct it is given
    let (ok, t) = unsafe {
        let mut t: libc::timespec = std::mem::zeroed();
        (libc::clock_gettime(libc::CLOCK_BOOTTIME, &raw mut t) == 0, t)
    };
    // Linux has had this clock since 2.6.39; a kernel without it is none this program runs on
    assert!(ok, "CLOCK_BOOTTIME is missing");
    Duration::new(t.tv_sec as u64, t.tv_nsec as u32)
}

#[cfg(test)]
mod tests {
    use super::boottime;

    #[test]
    fn the_clock_runs_forward_and_counts_from_the_boot() {
        let a = boottime();
        std::thread::sleep(std::time::Duration::from_millis(5));
        let b = boottime();
        assert!(b > a, "{a:?} {b:?}");
        // /proc/uptime is the same clock
        let up: f64 = std::fs::read_to_string("/proc/uptime").unwrap().split_whitespace().next().unwrap().parse().unwrap();
        assert!((up - b.as_secs_f64()).abs() < 2.0, "{up} {b:?}");
    }
}
