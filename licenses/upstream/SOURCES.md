# Lizenzdateien aus den Upstream-Repositories

Für Pakete, deren veröffentlichtes Crate keine Lizenzdatei enthält (Feld `license` in `Cargo.toml` ohne Datei), und
für den YaRN-Hinweis in ggml. Unverändert geladen am 23.11.2026 (aktualisierte Crates am 13.12.2026); Commit aus `.cargo_vcs_info.json` des Crates
(der Stand, aus dem es veröffentlicht wurde). `scripts/third-party-licenses.py` ordnet die Ordner den Paketen zu
(`UPSTREAM`) und bricht ab, wenn sich eine Version ändert oder ein Ordner nicht mehr gebraucht wird.

| Ordner | Pakete | Quelle |
|---|---|---|
| `accesskit-0.25.2` | accesskit 0.25.2 | github.com/AccessKit/accesskit, Commit `f3026222559c7f5f46d8f25cb7404de68eb149f0`: `LICENSE-APACHE`, `LICENSE-MIT`, `LICENSE.chromium` |
| `accesskit-0.25.2` | accesskit_atspi_common 0.21.2, accesskit_consumer 0.39.3, accesskit_unix 0.24.2, accesskit_winit 0.34.3 | github.com/AccessKit/accesskit, commit `6d0a5fef47a2b4a4395b8689eb6db9d35874f7f8` (same three files, byte for byte) |
| `egui-0.38.0` | ecolor, eframe, egui, egui-wgpu, egui-winit, egui_glow, emath, epaint 0.38.0 | github.com/emilk/egui, Commit `21a8dcf42b84f2e8cbdcfd8b2b414488535d0d67` (Release `0.38.0`): `LICENSE-APACHE`, `LICENSE-MIT` |
| `gl-0.14.0` | gl 0.14.0 | github.com/brendanzab/gl-rs, Commit `ea503e8d5fb6d73c6030e6191ce738cd3bf3433e` (Tag `gl-v0.14.0`): `LICENSE` |
| `gtk4-layer-shell-0.9.0` | gtk4-layer-shell 0.9.0 | github.com/pentamassiv/gtk4-layer-shell-gir, Commit `c9ff4ba89735403e343c3503caf99e2dccdf4e16`: `LICENSE` |
| `gtk4-layer-shell-sys-0.7.0` | gtk4-layer-shell-sys 0.7.0 | github.com/pentamassiv/gtk4-layer-shell-gir, Commit `d7171e60419971440cf29b05f32079690eb0f339`: `LICENSE` |
| `profiling-1.0.18` | profiling 1.0.18 | github.com/aclysma/profiling, Commit `8271551172eb6fa4cba47369aedd93790c623df9`: `LICENSE-APACHE`, `LICENSE-MIT` |
| `whisper-rs-sys-0.15.0` | whisper-rs-sys 0.15.0 (Unlicense; der gebündelte whisper.cpp bringt seine `LICENSE` selbst mit) | codeberg.org/tazz4843/whisper-rs, Commit `7558e1b72f54f2f22a53589afb77e65681834c36`: `LICENSE` |
| `yarn` | YaRN-Code in `ggml/src/ggml-cpu/ops.cpp` und `ggml/src/ggml-cuda/rope.cu` (Hinweis „MIT licensed. Copyright (c) 2023 Jeffrey Quesnelle and Bowen Peng.“) | github.com/jquesnelle/yarn, Commit `995db5b575e75230b3384d658f8b944c9662f775` (HEAD am 23.11.2026): `LICENSE` |

niri-ipc (GPL-3.0-or-later) hat ebenfalls keine Datei im Crate; sein Text ist der von `LICENSE` (Liste
`SAME_AS_DICTATE` im Skript).
