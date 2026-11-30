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

//! Decode audio files (WAV in any rate, channel count and bit depth, FLAC, MP3, Ogg Vorbis, M4A/AAC, WebM/MKV) to
//! 16 kHz mono f32 for `dictate transcribe`. Pure Rust (symphonia, rubato), no child process.
//!
//! Limits (duration, file size, decode errors) make a hostile or broken file end in an error message instead of a crash
//! or unbounded memory: the resampler runs chunk by chunk, so memory is bounded by the 16-kHz output, never by the
//! source rate. Neither samples nor tags ever reach the log.

use crate::wav;
use anyhow::{anyhow, bail, Context, Result};
use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Resampler};
use std::fs::File;
use std::io::ErrorKind;
use std::path::Path;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

pub const TARGET_RATE: u32 = 16_000;

/// Bounds for one file. The defaults hold 2 hours (460 MB of f32 at 16 kHz) and 2 GiB on disk.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub max_seconds: u64,
    pub max_file_bytes: u64,
    /// Corrupt packets that are skipped before the file counts as damaged.
    pub max_decode_errors: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { max_seconds: 2 * 3600, max_file_bytes: 2 << 30, max_decode_errors: 16 }
    }
}

/// Read any supported audio file as 16 kHz mono f32 in [-1, 1].
pub fn read_16k_mono_any(path: &Path) -> Result<Vec<f32>> {
    read_with(path, &Limits::default())
}

pub fn read_with(path: &Path, limits: &Limits) -> Result<Vec<f32>> {
    let meta = std::fs::metadata(path).with_context(|| format!("opening {}", path.display()))?;
    if !meta.is_file() {
        bail!("{}: not a regular file", path.display());
    }
    if meta.len() > limits.max_file_bytes {
        bail!("{}: file is {} MiB, the limit is {} MiB", path.display(), meta.len() >> 20, limits.max_file_bytes >> 20);
    }
    // Fast path, untouched since before F4: 16 kHz mono WAV goes through hound, so the existing speech tests stay
    // bit-identical. Anything hound cannot read as that (other rate, other layout, damaged) is symphonia's job.
    if let Ok(r) = hound::WavReader::open(path) {
        let s = r.spec();
        if s.sample_rate == TARGET_RATE && s.channels == 1 && (r.duration() as u64) <= limits.max_seconds * TARGET_RATE as u64 {
            drop(r);
            if let Ok(pcm) = wav::read_16k_mono(path) {
                return Ok(pcm);
            }
        }
    }
    decode(path, limits)
}

/// Mono resampler to 16 kHz that works in fixed chunks. Memory stays proportional to the output.
struct To16k {
    rate: u32,
    rs: Option<Fft<f32>>,
    chunk: usize,
    pending: Vec<f32>,
    out: Vec<f32>,
    in_frames: u64,
    scratch: Vec<f32>,
}

impl To16k {
    fn new(rate: u32) -> Result<Self> {
        let chunk = 1024;
        let rs = if rate == TARGET_RATE {
            None
        } else {
            Some(Fft::<f32>::new(rate as usize, TARGET_RATE as usize, chunk, 1, FixedSync::Input).map_err(|e| anyhow!("resampler: {e}"))?)
        };
        let scratch = rs.as_ref().map(|r| vec![0.0; r.output_frames_max()]).unwrap_or_default();
        Ok(To16k { rate, rs, chunk, pending: Vec::new(), out: Vec::new(), in_frames: 0, scratch })
    }

    fn push(&mut self, mono: &[f32]) -> Result<()> {
        self.in_frames += mono.len() as u64;
        let Some(rs) = self.rs.as_mut() else {
            self.out.extend_from_slice(mono);
            return Ok(());
        };
        self.pending.extend_from_slice(mono);
        let mut used = 0;
        while self.pending.len() - used >= self.chunk.max(rs.input_frames_next()) {
            let n = rs.input_frames_next();
            let input = InterleavedSlice::new(&self.pending[used..used + n], 1, n).map_err(|e| anyhow!("resampler: {e}"))?;
            let cap = self.scratch.len();
            let mut output = InterleavedSlice::new_mut(&mut self.scratch[..], 1, cap).map_err(|e| anyhow!("resampler: {e}"))?;
            let (nin, nout) = rs.process_into_buffer(&input, &mut output, None).map_err(|e| anyhow!("resampler: {e}"))?;
            used += nin;
            self.out.extend_from_slice(&self.scratch[..nout]);
        }
        self.pending.drain(..used);
        Ok(())
    }

    /// Flush the tail with zeros, drop the filter delay and cut to the exact length ceil(frames * 16000 / rate).
    fn finish(mut self) -> Result<Vec<f32>> {
        let Some(mut rs) = self.rs.take() else { return Ok(self.out) };
        let expected = (self.in_frames as f64 * TARGET_RATE as f64 / self.rate as f64).ceil() as usize;
        let delay = rs.output_delay();
        // At most a few chunks of delay are ever needed; the bound only guards against a resampler that stops producing
        let mut rounds = 0;
        while self.out.len() < delay + expected {
            let take = rs.input_frames_next();
            let mut chunk: Vec<f32> = std::mem::take(&mut self.pending);
            chunk.resize(take, 0.0);
            let input = InterleavedSlice::new(&chunk[..], 1, take).map_err(|e| anyhow!("resampler: {e}"))?;
            let cap = self.scratch.len();
            let mut output = InterleavedSlice::new_mut(&mut self.scratch[..], 1, cap).map_err(|e| anyhow!("resampler: {e}"))?;
            let (_, nout) = rs.process_into_buffer(&input, &mut output, None).map_err(|e| anyhow!("resampler: {e}"))?;
            self.out.extend_from_slice(&self.scratch[..nout]);
            rounds += 1;
            if rounds > 64 && nout == 0 {
                bail!("resampler did not flush");
            }
        }
        let end = (delay + expected).min(self.out.len());
        let mut v = self.out.split_off(delay.min(self.out.len()));
        v.truncate(end.saturating_sub(delay));
        Ok(v)
    }
}

fn decode(path: &Path, limits: &Limits) -> Result<Vec<f32>> {
    let shown = path.display();
    let file = File::open(path).with_context(|| format!("opening {shown}"))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let probed = symphonia::default::get_probe()
        .format(&hint, mss, &FormatOptions::default(), &MetadataOptions::default())
        .map_err(|e| anyhow!("{shown}: not a supported audio file ({e}); supported: WAV, FLAC, MP3, Ogg Vorbis, M4A/AAC, WebM/MKV (convert others with: ffmpeg -i in.x -ar 16000 -ac 1 out.wav)"))?;
    let mut format = probed.format;
    let track = format.tracks().iter().find(|t| t.codec_params.codec != CODEC_TYPE_NULL).ok_or_else(|| {
        anyhow!("{shown}: no audio track in a supported codec (Opus and other unsupported codecs: convert with ffmpeg -i in.x -ar 16000 -ac 1 out.wav)")
    })?;
    let id = track.id;
    let declared_frames = track.codec_params.n_frames;
    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|e| anyhow!("{shown}: unsupported audio codec ({e}); convert with: ffmpeg -i in.x -ar 16000 -ac 1 out.wav"))?;

    let mut conv: Option<To16k> = None;
    let mut sbuf: Option<SampleBuffer<f32>> = None;
    let mut mono: Vec<f32> = Vec::new();
    let mut errors = 0u32;
    let mut decoded_frames = 0u64;
    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            // symphonia reports the end of the stream as UnexpectedEof; truncation is caught by the frame count below
            Err(SymError::IoError(e)) if e.kind() == ErrorKind::UnexpectedEof => break,
            Err(SymError::ResetRequired) => break,
            Err(SymError::DecodeError(_)) => {
                errors += 1;
                if errors > limits.max_decode_errors {
                    bail!("{shown}: file is damaged (too many unreadable packets)");
                }
                continue;
            }
            Err(e) => bail!("{shown}: read error: {e}"),
        };
        if packet.track_id() != id {
            continue;
        }
        let buf = match decoder.decode(&packet) {
            Ok(b) => b,
            Err(SymError::DecodeError(_)) | Err(SymError::IoError(_)) => {
                errors += 1;
                if errors > limits.max_decode_errors {
                    bail!("{shown}: file is damaged (too many unreadable packets)");
                }
                continue;
            }
            Err(e) => bail!("{shown}: decode error: {e}"),
        };
        let spec = *buf.spec();
        let ch = spec.channels.count();
        if ch == 0 || spec.rate == 0 {
            bail!("{shown}: invalid audio parameters");
        }
        let c = match conv.as_mut() {
            Some(c) if c.rate == spec.rate => c,
            Some(_) => bail!("{shown}: the sample rate changes inside the file, which is not supported"),
            None => conv.insert(To16k::new(spec.rate)?),
        };
        if sbuf.as_ref().is_none_or(|s| s.capacity() < buf.capacity() * ch) {
            sbuf = Some(SampleBuffer::<f32>::new(buf.capacity() as u64, spec));
        }
        let sb = sbuf.as_mut().expect("just set");
        sb.copy_interleaved_ref(buf);
        let frames = sb.samples().len() / ch;
        decoded_frames += frames as u64;
        if decoded_frames > limits.max_seconds.saturating_mul(spec.rate as u64) {
            bail!("{shown}: longer than {} minutes, the limit for one file", limits.max_seconds / 60);
        }
        mono.clear();
        mono.extend(sb.samples().chunks_exact(ch).map(|f| f.iter().sum::<f32>() / ch as f32));
        c.push(&mono)?;
    }
    let Some(conv) = conv else {
        bail!("{shown}: no audio could be decoded");
    };
    if let Some(n) = declared_frames {
        // WAV and FLAC declare their length; fewer decoded frames than declared means the file was cut off
        if decoded_frames < n {
            bail!("{shown}: file is truncated or damaged ({decoded_frames} of {n} frames readable)");
        }
    }
    if decoded_frames == 0 {
        bail!("{shown}: the file contains no audio");
    }
    conv.finish()
}
