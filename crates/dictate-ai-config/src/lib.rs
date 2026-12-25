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

//! `dictate-ai-config`: the AI part that dictate, the settings window and the text tools share and that needs neither a
//! network stack nor a UI (phase 1, block 3c of `PLAN-phase-1-core-split.md`; split from `dictate-ai` in block 8, so that
//! the configuration and the front ends can link the AI types without the provider client and its network crates).
//!
//! - [`AiCfg`] with [`AiPreset`] (`AI_PRESETS`, [`ai_preset`]) and [`parse_endpoint`]: the section `[ai]` of the
//!   configuration, its resolution (protocol, base URL, model) and its checks.
//! - The prompts: [`INPUT_GUARD`] in front of every mode and action prompt ([`with_guard`] is the only place that inserts
//!   it), [`ASK_FRAME`] for the question of the command palette, the default prompts of the modes, the length note
//!   and the form of address.
//! - [`replace_tokens`]: the token limit for an answer of a given length.
//! - [`expand_modes`] and [`AiCfg::check`]: the file form of `[ai]` and its checks, shared by the configuration of dictation
//!   and `dictate-text`, which reads the same section (block 8).
//!
//! The code moved here unchanged from `src/config.rs` and `src/actions/mod.rs`; the root crate `dictate` still offers it
//! under the old paths (`config::AiCfg`, `config::INPUT_GUARD`); `actions::replace_tokens`
//! went with the text actions to `dictate-actions` (block 9).
//! The provider client is the crate `dictate-ai` (block 8), which re-exports everything of this crate, so `INPUT_GUARD`
//! and the prompts have one definition.

pub mod actions;
mod cfg;
mod file;
pub mod limits;
mod preset;
mod prompts;
mod section;
#[cfg(test)]
mod tests;

pub use cfg::{
    builtin_mode, call_timeout_ms, contains_key, field_label, hides_key, is_key_model, is_key_path, is_superseded_mode_prompt, mode_for_log, AiCfg,
    BUILTIN_MODES,
};
pub use file::{expand_modes, names_are_free, refused, shown_mode, shown_name, unknown_key, FieldError, LineOf, Step};
pub use preset::{ai_preset, parse_endpoint, AiPreset, Endpoint, AI_PRESETS, ANTHROPIC_DEFAULT_MODEL, OLLAMA_DEFAULT_MODEL};
pub use prompts::{
    formality_line, length_budget_note, refine_max_chars, refine_target_chars, replace_tokens, with_guard, with_length_budget, ADDRESS_AUTO, ASK_FRAME,
    BUDGET_STATED_PERCENT, FORMALITY, INPUT_GUARD, PROMPT_CLEAN, PROMPT_EMAIL, PROMPT_REFINE, PROMPT_TO_DE, PROMPT_TO_EN, REFINE_GROWTH, REFINE_HARD_PERCENT,
    REFINE_MODE,
};
pub use section::{ai_from_value, ai_section, section, value};
