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

use anyhow::Result;
use clap::{Parser, Subcommand};
use dictate::config::Config;
use dictate::{bench, daemon, decode, models, simulate};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

// Nur noch der Dienst und der Offline-Test: Oberfläche, Kürzel, Textausgabe und Textaktionen sind `dictate-ui`
// (spricht den Socket direkt), Einstellungen `dictate-settings`. Die Clients für AwesomeWM (`start`, `listen`, `act`,
// `palette`, `diag`, `paste` …) entfielen mit W7 (PLAN-wayland.md 6f). Kein Doc-Kommentar: clap zeigte ihn in --help.
#[derive(Parser)]
#[command(name = "dictate", version, about = "Local live dictation (whisper.cpp, CUDA)")]
struct Cli {
    /// Config file (default: ~/.config/dictate/config.toml)
    #[arg(long, global = true, value_name = "FILE")]
    config: Option<PathBuf>,
    #[command(subcommand)]
    command: Sub,
}

#[derive(Subcommand)]
enum Sub {
    /// Run the daemon in the foreground (for systemd)
    Daemon,
    /// Transcribe an audio file (WAV, FLAC, MP3, Ogg Vorbis, M4A/AAC, WebM) offline
    Transcribe {
        file: PathBuf,
        /// Feed the file through the streamer in 20 ms blocks and print events
        #[arg(long)]
        stream: bool,
        /// With --stream: pace the input in real time instead of a virtual clock
        #[arg(long, requires = "stream")]
        realtime: bool,
        /// Batch mode only: override the encoder context in frames (1500 = full 30 s)
        #[arg(long, value_name = "N", conflicts_with = "stream")]
        audio_ctx: Option<i32>,
        /// Fail instead of automatically falling back to Parakeet (CPU) when CUDA is unavailable (same as DICTATE_NO_FALLBACK=1)
        #[arg(long)]
        no_fallback: bool,
    },
    /// Benchmark a speech model on your own test recordings (latency, live preview, CER/WER, memory)
    #[command(
        after_help = "How to prepare the recordings folder:\n  Record 3 to 5 of your own sentences as <id>.wav with the spoken text in <id>.txt\n  (optional; without .txt files, bench measures latency only), then run:\n    dictate bench <model> --dir <folder>\n\nNo bundled samples or synthetic audio are used; without --dir, bench exits with code 2."
    )]
    Bench {
        /// Catalog model ID (see --list) or path to a local Whisper file / Parakeet folder
        #[arg(required_unless_present = "list", value_name = "MODEL")]
        model: Option<String>,
        /// List available catalog models and exit
        #[arg(long)]
        list: bool,
        /// Folder with <id>.wav recordings and optional <id>.txt reference texts (required unless --list)
        #[arg(long, value_name = "DIR")]
        dir: Option<PathBuf>,
        /// Output benchmark results (or --list) as JSON on stdout
        #[arg(long)]
        json: bool,
        /// Live preview: pass the uncapped growing prefix (1-15 s) instead of applying the engine's preview_window cap
        #[arg(long)]
        no_preview_cap: bool,
    },
}

fn init_tracing() {
    let default = if std::env::var_os("DICTATE_DEBUG").is_some() { "debug" } else { "warn" };
    let filter = tracing_subscriber::EnvFilter::try_from_env("DICTATE_LOG").unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(default));
    tracing_subscriber::fmt().with_env_filter(filter).with_writer(std::io::stderr).init();
}

fn transcribe_batch(cfg: &Config, file: &std::path::Path, audio_ctx: Option<i32>, allow_fallback: bool) -> Result<()> {
    let pcm = decode::read_16k_mono_any(file)?;
    let t_load = Instant::now();
    let mut loaded = dictate::engine::load_with_fallback(&dictate::core_options::engine(cfg), allow_fallback)?;
    if loaded.status.fallback {
        eprintln!("dictate: {}", loaded.status.reason);
    }
    let load = t_load.elapsed();
    let t_run = Instant::now();
    let segs = dictate::engine::decode_batch(loaded.engine.as_mut(), &dictate::core_options::decode(cfg), &pcm, audio_ctx)?;
    let run = t_run.elapsed();
    let text = segs.iter().map(|s| s.text.trim()).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ");
    println!("{text}");
    eprintln!("audio {:.1} s, load {} ms, transcribe {} ms", pcm.len() as f64 / 16000.0, load.as_millis(), run.as_millis());
    Ok(())
}

fn run(cli: Cli) -> Result<i32> {
    let cfg = Config::load(cli.config.as_deref())?;
    // The only read of DICTATE_NO_FALLBACK: the engine reads no environment, it gets `allow_fallback` (52-M6)
    let env_allows_fallback = !dictate::engine::fallback_disabled_by(std::env::var("DICTATE_NO_FALLBACK").ok().as_deref());
    Ok(match cli.command {
        Sub::Daemon => {
            daemon::run(cfg, Some(cli.config.unwrap_or_else(Config::default_path)), env_allows_fallback)?;
            0
        }
        Sub::Transcribe { file, stream, realtime, audio_ctx, no_fallback } => {
            if stream {
                simulate::run_with_fallback(&cfg, &file, realtime, !no_fallback && env_allows_fallback)?;
            } else {
                transcribe_batch(&cfg, &file, audio_ctx, !no_fallback && env_allows_fallback)?;
            }
            0
        }
        Sub::Bench { model, list, dir, json, no_preview_cap } => {
            if list {
                let listing = bench::list_catalog_in(&models::models_dir(), cfg!(feature = "onnx"), cfg!(feature = "cuda"));
                if json {
                    println!("{}", serde_json::to_string_pretty(&listing)?);
                } else {
                    print!("{}", bench::format_catalog_table(&listing));
                }
                return Ok(0);
            }
            let spec = model.as_deref().unwrap_or("");
            // 56-M6(1): validate `<model>` before reporting missing `--dir` so typos fail clearly as unknown models.
            bench::validate_model_spec_in(spec, &models::models_dir())?;
            let Some(dir) = dir.as_deref() else {
                eprintln!("{}", bench::missing_dir_help(spec));
                return Ok(2);
            };
            let report = bench::run(&cfg, spec, dir, no_preview_cap)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                print!("{}", bench::format_table(&report));
            }
            0
        }
    })
}

fn main() -> ExitCode {
    dictate_socket::no_core_dump();
    dictate::panic_report::install();
    init_tracing();
    match run(Cli::parse()) {
        Ok(code) => ExitCode::from(code as u8),
        Err(e) => {
            eprintln!("dictate: {e:#}");
            ExitCode::from(1)
        }
    }
}
