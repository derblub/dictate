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

//! `dictate-core`: the speech core of dictate without UI, compositor, audio server, file history or network (phase 1,
//! block 4 of `PLAN-phase-1-core-split.md`). Audio enters as mono PCM at 16 kHz.
//!
//! - [`recognizer`]: the [`Recognizer`] trait that the engines implement (decode passes and Silero VAD speech ranges),
//!   its [`DecodeOpts`] and [`Capabilities`].
//! - [`segment`]: [`Segment`], a piece of recognised text with its time span.
//! - [`gain`]: input gain before VAD and recognition.
//! - [`filter`]: hallucination filter and text smoothing.
//! - [`stream`]: the [`Streamer`] of one dictation session (phrase buffer, VAD gating, partial passes,
//!   LocalAgreement-2, commit, final pass) and its [`SessionOptions`].
//! - [`session`]: a [`Session`] on its own thread with a bounded input queue, session number and events (level, running
//!   text, final text, abort), the API of section 2.3 of the plan.
//! - [`level`]: the input level for the overlay.
//! - [`preroll`]: the ring of the pre-roll buffer (samples of the last 500 ms by capture time).
//!
//! The files moved here from `src/` of the root crate; `dictate` still offers them under the old paths
//! (`dictate::stream`, `dictate::gain`, `dictate::filter`, `dictate::segment`, `dictate::engine::Engine`,
//! `dictate::audio::LevelMeter`, `dictate::preroll::Ring`). The core reads no configuration file and no environment; the
//! caller passes options in. Dictated text and audio never reach a log.

pub mod filter;
pub mod gain;
pub mod level;
pub mod preroll;
pub mod recognizer;
pub mod segment;
pub mod session;
pub mod stream;

pub use recognizer::{Capabilities, DecodeOpts, Recognizer};
pub use segment::Segment;
pub use session::{AbortReason, AudioBlock, Event, EventSink, FeedError, Session, SessionId, StreamTranscriber, Transcriber};
pub use stream::{Partial, SessionOptions, Streamer};
