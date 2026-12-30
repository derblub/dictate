<div align="center">

<a href="https://pushingpixels.at">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/logo-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/logo-light.svg">
    <img src="docs/assets/logo.svg" alt="Pushing Pixels" width="96">
  </picture>
</a>

<h1>dictate</h1>

<p><strong>Live, local dictation for Wayland: hold a key, speak, and the text lands in the focused field.</strong></p>

<p>
  <a href="https://github.com/derblub/dictate/actions/workflows/ci.yml"><img src="https://github.com/derblub/dictate/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0--or--later-blue" alt="License GPL-3.0-or-later"></a>
</p>

<p>
  <a href="#features">Features</a> ·
  <a href="#requirements">Requirements</a> ·
  <a href="#installation">Installation</a> ·
  <a href="#first-dictation">First dictation</a> ·
  <a href="#usage">Usage</a> ·
  <a href="#models-and-engines">Models</a> ·
  <a href="#configuration">Configuration</a> ·
  <a href="#command-line">Command line</a> ·
  <a href="#troubleshooting">Troubleshooting</a> ·
  <a href="#privacy-and-security">Privacy</a> ·
  <a href="CHANGELOG.md">Changelog</a> ·
  <a href="#sponsoring">Sponsor</a>
</p>

</div>

---

An overlay shows your words while you talk, and when you let go of the key, the final text lands reliably in the
focused field. Speech recognition runs entirely on your own machine and no audio ever leaves it:
Whisper on an NVIDIA GPU, or NVIDIA Parakeet on the CPU if you have no NVIDIA card. On top of dictation, dictate brings
text actions on the selection, a command palette and a read-only Linux diagnosis, each optional.

<p align="center">
  <img src="docs/assets/dictate-en.gif" alt="Animated demo: in a notes field, a key is held and a sentence is spoken; the overlay below the field shows the words as they are recognized, the uncertain last words dimmed, and when the key is released the final text appears in the field" width="720"><br>
  <sub>Hold the key, speak, let go. Also in German: <a href="docs/assets/dictate-de.gif">German dictation demo</a>.</sub>
</p>

<p align="center">
  <img src="docs/assets/overlay.png" alt="The dictate overlay at the bottom of the screen while speaking: a level meter and the sentence so far, the confirmed words bright and the uncertain last words dimmed" width="720">
</p>

dictate targets the [niri](https://github.com/niri-wm/niri) compositor on Linux. With an NVIDIA GPU it runs Whisper on
CUDA (package `dictate`); on any other x86_64 machine it runs Parakeet on the CPU (package `dictate-cpu`, see
[Models and engines](#models-and-engines)). Other compositors are not supported yet, and there is no GPU backend for AMD
or Intel cards.

Features marked *since the next release* are on the `main` branch but not in the latest release (v0.4.0); the
[CHANGELOG](CHANGELOG.md) lists what each version has.

## Features

- **Live transcript while you speak.** The current phrase is re-decoded about every 250 ms; confirmed words are shown
  bright, the uncertain tail dimmed. The final pass starts shortly after you stop speaking, so the text is usually
  there 30 to 200 ms after you release the key (measured with Whisper on an RTX 3060, see
  [Performance](#performance)).
- **Two speech engines.** Whisper (whisper.cpp, `large-v3-turbo`, quantized) on an NVIDIA GPU, and NVIDIA Parakeet TDT
  0.6B v3 on the CPU or optionally on NVIDIA. Silero VAD keeps the recognizer from inventing text in pauses; quiet
  microphones are boosted before detection. [Models and engines](#models-and-engines) covers the catalog, the choice of
  a model per profile and the automatic switch to Parakeet when CUDA is missing.
- **Lands in the field.** Text goes through the field's input method where possible, otherwise it is pasted (your
  clipboard is restored afterwards) or typed through a virtual keyboard. Terminals are never pasted into, and
  clipboard contents marked as secret by a password manager are never read.
- **Hold to speak or hands-free.** Hold `Mod+E`, or toggle hands-free mode with `Mod+Shift+E`. `Mod+Alt+E` pastes the
  last dictation again.
- **[Voice commands, vocabulary and profiles](#voice-commands-vocabulary-and-profiles):** say "new line", "comma" or
  "undo that" in German or English; teach it your words; give each application its own rules.
- **[Pauses your music](#pause-media-while-you-dictate)** while you speak and resumes it afterwards (on by default,
  can be switched off).
- **[Lead-in](#lead-in-keep-the-microphone-open)** (off by default): the last half second before the key press goes in
  front of the recording, so the first syllable is not lost.
- **[History](#history)** (off by default): a searchable local list of what you dictated, deleted after 7 days by default.
- **Optional AI post-processing** with your own API key: clean-up, e-mail, translation, turning a spoken request into
  a structured prompt. Anthropic, OpenAI-compatible servers (OpenAI, Google, Mistral, xAI, DeepSeek, Groq, OpenRouter,
  or your own) and local servers (Ollama, LM Studio) are supported. Off by default; the default server is a local
  Ollama, so nothing leaves the machine unless you choose a cloud provider.
- **[Text actions](#text-actions-on-the-selection)** (`Mod+I`, off by default): explain, analyze an error, explain
  code, translate, rephrase or refine a prompt on the current selection, with a preview of what is sent before any
  cloud request.
- **[Command palette](#command-palette)** (`Mod+Alt+Space`): focus windows, switch workspaces, start programs, open
  projects, control media and volume, take screenshots; type or speak. Matching is local; the AI is asked only on
  request and can only pick from a fixed catalog of intents, never run free text.
- **[Linux diagnosis](#linux-diagnosis)** (`Mod+Shift+I`, off by default): collects read-only information (last boot,
  failed units, Docker, network, heat) from a fixed catalog, redacts secrets, pseudonymizes users, hosts and
  addresses, shows you the exact report, and only then lets an AI suggest causes and further read-only checks.
- **[Offline transcription of audio files](#transcribing-audio-files)** with `dictate transcribe`: WAV, FLAC, MP3, Ogg
  Vorbis, M4A/AAC and WebM, no ffmpeg needed.
- **[Model benchmarking](#benchmarking-models)** with `dictate bench`: measure latency, live preview timing, CER/WER
  and peak RAM/VRAM on your own recordings.
- **Settings window** (`dictate-settings`) for everything, including model downloads.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/settings-dark.png">
    <img src="docs/assets/settings-light.png" alt="The settings window on its General page: a sidebar with the pages from General to About, and settings for the spoken language and typing" width="820">
  </picture>
</p>

### Accessibility

The hands-free mode lets you dictate without holding a key, which can help if typing is painful or tiring. dictate is
a dictation tool, though, not a replacement for full voice control of the desktop.

## Requirements

- Linux with the [niri](https://github.com/niri-wm/niri) 26.12 Wayland compositor. An existing 26.04 session
  keeps working until you log out.
- **For Whisper (package `dictate`):** an NVIDIA GPU with the CUDA toolkit (dictate is built against CUDA; it does not
  ship any NVIDIA libraries)
- **For Parakeet (package `dictate-cpu`):** no GPU, CUDA or NVIDIA driver, only about 1.7 GB of free RAM and a CPU that
  keeps up with live use (an Intel i7-7700K with four threads does, see [Models and engines](#models-and-engines))
- ONNX Runtime (Arch package `onnxruntime`, provided by `onnxruntime-cpu` or `onnxruntime-cuda`) for every build with Parakeet, which covers
  both AUR packages
- PipeWire (with its PulseAudio interface) or PulseAudio
- GTK 4 and gtk4-layer-shell
- Read access to `/dev/input/event*` (group `input`): dictate only queries which keys are held (`EVIOCGKEY`) to detect
  the release of the speak key; it never reads key presses
- Rust; the exact toolchain is pinned in `rust-toolchain.toml` and installed by rustup automatically (the AUR packages
  build with Arch's current Rust instead)

Optional: the Noctalia shell for matching colors (see [Colors](#colors)); without it dictate uses a Tokyo Night dark
palette. The command palette locks the screen through logind, so locking needs a screen locker that follows logind
(such as Noctalia with its lock screen turned on, swayidle with swaylock, or hypridle). Its clipboard history and emoji picker use Noctalia and rofi
with the rofi-emoji plugin unless you set other programs (`clipboard_command`, `emoji_command`); each is offered only
if its program is installed.

## Installation

dictate is built from source, either through the AUR or with cargo. The two AUR packages of dictation are published at the
version of the latest release, v0.4.0. The packages of the tools come with the first release after it.

### Arch Linux (AUR)

Two mutually exclusive AUR packages build dictate from the same release tag (`dictate-cpu` provides `dictate`):

| Package | When to choose | Engine & dependencies | Default model | PKGBUILD |
|---|---|---|---|---|
| `dictate` | Systems with an NVIDIA GPU (Turing / RTX 20xx or newer) | whisper.cpp with CUDA + Parakeet ONNX (`cuda`, `nvidia-utils`, `onnxruntime`) | Whisper (`large-v3-turbo-q5_0`) | [`packaging/aur/`](packaging/aur/) |
| `dictate-cpu` | Systems without an NVIDIA GPU or CUDA driver | Parakeet ONNX + whisper.cpp CPU (`onnxruntime-cpu` only, no `cuda` / `nvidia-utils`) | Parakeet TDT v3 int8 + Silero VAD | [`packaging/aur/dictate-cpu/`](packaging/aur/dictate-cpu/) |

```bash
paru -S dictate       # NVIDIA GPU (or makepkg -si in a clone of the AUR repository)
# or without NVIDIA / CUDA:
paru -S dictate-cpu

systemctl --user enable --now dictate.service dictate-ui.service
```

Either package is all that dictation needs. Up to 0.4.0 it also contains the tools. From the first release after 0.4.0, each tool is a
package of its own that you install if you use it. They work with both packages, need no CUDA, and are built together from one
recipe, [`packaging/aur/dictate-tools/`](packaging/aur/dictate-tools/):

| Package | What it adds |
|---|---|
| `dictate-text` | [AI post-processing](#ai-post-processing) of dictated text |
| `dictate-actions` | [Text actions on the selection](#text-actions-on-the-selection), and free questions in the palette |
| `dictate-palette` | [Command palette](#command-palette) |
| `dictate-diagnose` | [Linux diagnosis](#linux-diagnosis) |

```bash
paru -S dictate-text                                     # for example
systemctl --user enable --now dictate-text.socket        # each tool starts on first use through its socket
```

A shortcut whose package is not installed does nothing (`Mod+I`, `Mod+Alt+Space`, `Mod+Shift+I`).

Then add `include "/usr/share/dictate/dictate-binds.kdl"` to `~/.config/niri/config.kdl`. The package updates this file
together with the binaries, so shortcuts, window rules and `dictate-ui` always match; do not include a copied
`dictate-binds.kdl` as well. Your user must be in the group `input` (see [Requirements](#requirements)); log in again
after adding it.

The Noctalia template is at `/usr/share/dictate/dictate.json.tmpl` (see [Colors](#colors)). After an update, restart
the services: `systemctl --user restart dictate.service dictate-ui.service`.

All packages build with Arch's current Rust and ship no NVIDIA or ONNX binaries. For `dictate`, `whisper.cpp` is
compiled for the GPU architectures it picks by default (Turing, RTX 20xx, and newer; cards without prebuilt code
compile it once on the first start), so the build needs no GPU. To build only for your card, which is faster, set
the architecture before building, for example `CMAKE_CUDA_ARCHITECTURES=86` for an RTX 30xx. To go on, see
[First dictation](#first-dictation).

### From source

```bash
scripts/install.sh        # installs dictate, dictate-ui, dictate-hotkey, dictate-settings, dictate-text, dictate-text-settings, dictate-actions, dictate-actions-settings, dictate-actions-panel, dictate-palette, dictate-palette-settings, dictate-palette-panel, dictate-diagnose, dictate-diagnose-settings, dictate-diagnose-panel and dictate-model-download to ~/.cargo/bin

mkdir -p ~/.config/systemd/user
cp systemd/dictate.service systemd/dictate-ui.service ~/.config/systemd/user/
systemctl --user enable --now dictate.service dictate-ui.service
# only with Parakeet (--onnx or --cpu), dictate.service starts it by itself (see Models and engines):
cp systemd/dictate-model-download.service ~/.config/systemd/user/
# only for AI post-processing (see there):
cp systemd/dictate-text.socket systemd/dictate-text.service ~/.config/systemd/user/
systemctl --user enable --now dictate-text.socket
# only for text actions and the palette's ?question (see there):
cp systemd/dictate-actions.socket systemd/dictate-actions.service ~/.config/systemd/user/
systemctl --user enable --now dictate-actions.socket
# for the command palette (see there):
cp systemd/dictate-palette.socket systemd/dictate-palette.service ~/.config/systemd/user/
systemctl --user enable --now dictate-palette.socket
# only for the Linux diagnosis (see there):
cp systemd/dictate-diagnose.socket systemd/dictate-diagnose.service ~/.config/systemd/user/
systemctl --user enable --now dictate-diagnose.socket

cp niri/dictate-binds.kdl ~/.config/niri/
# then add to ~/.config/niri/config.kdl:  include "dictate-binds.kdl"
```

This build has Whisper on CUDA only. Use `scripts/install.sh --onnx` to build Parakeet in as well, like the AUR package `dictate`;
that needs the system library ONNX Runtime (see [Models and engines](#parakeet-on-the-cpu)). The script installs all
programs with one feature set. `dictate`, `dictate-settings` and `dictate-model-download` must be built with the same features,
or the settings window and the service disagree about the default model and about Parakeet. Keep `dictate-settings` and
`dictate` in the same directory. The window uses that copy of `dictate` for offline editing and migration even when the
service is stopped. The shortcuts start `dictate-hotkey` and
`dictate-ui` by name, so `~/.cargo/bin` must be in the `PATH` of your niri session.

The first CUDA build takes several minutes. It compiles whisper.cpp for the GPU in the machine that builds it (CMake
finds `nvcc` through `PATH` or `CUDA_PATH`). To build for other cards, for example on a machine without a GPU, set
the compute capabilities in the environment, such as `CMAKE_CUDA_ARCHITECTURES=86` for an RTX 30xx; `CUDACXX` names
a different `nvcc`. Cargo does not notice a later change to these variables: run `cargo clean -p whisper-rs-sys`
before building again.

Without an NVIDIA GPU or the CUDA toolkit, build the variant that the package `dictate-cpu` ships: `scripts/install.sh
--cpu` (it passes `--no-default-features --features onnx` to `dictate`, `dictate-settings` and `dictate-model-download`; the Cargo feature `cuda` is
on by default). It defaults to
Parakeet on the CPU. Without `onnx` as well (`--no-default-features` on the `cargo install` commands of the script for `.`,
`crates/dictate-settings` and `crates/dictate-model-download`, by hand), only Whisper is available, and
it runs on the CPU, which is slow with the large model.

`dictate-binds.kdl` and `dictate-ui` belong together: install a new version of one only together with the matching
version of the other. An older `dictate-ui` does not know newer commands, and a `dictate-ui` with the command palette
needs the window rule "dictate: leaving" from the matching file (without it, niri fills the invisible panel with the
focus ring color in screenshots taken from the palette). The rule for the rounded corners of `dictate-settings` and
the binary belong together in the same way.

`dictate-ui.service` starts only in a Wayland session (`niri-session` imports `WAYLAND_DISPLAY` into the user
manager) and connects to the daemon through its socket.

Both units are sandboxed with systemd's hardening options as far as dictate works under them. The overlay
(`dictate-ui.service`) sees the system and the home directory read-only, has no network and may write only its own
state, cache and runtime directory; windows it opens for you (the settings window, programs from the command palette)
are started by niri, outside that sandbox. The daemon (`dictate.service`) has the same options and no network either: it may write only
its state, cache, runtime and configuration directory and the folder of the models, and system services and input devices that it does not use are closed for it. `dictate-diagnose.service` gets only the options that need
no namespace (system call filter, no new privileges, no writable and executable memory): the programs of the Linux diagnosis run as
its children and would report the sandbox instead of the system. A PulseAudio server on another machine, or a `config.toml` that is a link into
another folder, needs a drop-in for `dictate.service`.
[docs/systemd-hardening.md](docs/systemd-hardening.md) lists every option, what was measured and how to loosen a unit
with a drop-in if your setup needs it.

### Colors

dictate takes its colors from a palette file that Noctalia writes from the template `noctalia/dictate.json.tmpl`
(register it in `~/.config/noctalia/config.toml` under `[theme.templates.user.dictate]`); Noctalia writes it to
`~/.local/state/dictate/palette.json`. `dictate-ui` and `dictate-settings` watch the file and recolor immediately when
the scheme or the light/dark mode changes. If the file is missing, unreadable or lacks one of the ten roles read, Tokyo
Night dark applies. The settings window uses the font from `gtk-font-name` in `~/.config/gtk-4.0/settings.ini`, like
GTK applications; it ships no fonts of its own.

## First dictation

1. Make sure both services run (`systemctl --user status dictate.service dictate-ui.service`) and that your niri
   configuration includes the dictate shortcuts (see [Installation](#installation)).
2. Get the speech models. Open the settings window with `Mod+Ctrl+Shift+E`. As long as the configured speech model or the
   Silero VAD model is missing, it opens on **Model** with a **Download default model** banner (Whisper
   `large-v3-turbo-q5_0` for `dictate`, Parakeet for `dictate-cpu`); every file is checked against its SHA-256 checksum.
   Pressing `Mod+E` or `Mod+Shift+E` before that also opens this page.
3. Set your language under **General**. The spoken language defaults to German (`language = "de"`). It selects the
   voice commands with every model; Whisper also uses it for recognition, while Parakeet detects the spoken language
   itself.
4. Put the cursor in any text field, hold `Mod+E`, speak and let go. The overlay shows the words while you talk, and the
   final text lands in the field a moment after you release the key.
5. If it went wrong: `Mod+Ctrl+E` cancels a dictation that is running and writes nothing, saying "undo that" as a
   dictation of its own deletes the previous one, and `Mod+Alt+E` pastes the last dictation again, for example after the
   focus was in the wrong window. For hands-free dictation press `Mod+Shift+E` once to start and again to stop.
   A second press also withdraws a start that is waiting for the previous dictation to finish. If the service is
   reconnecting, wait for the connection and press the shortcut again.

Everything dictate does is listed under [Usage](#usage). If nothing happens, see [Troubleshooting](#troubleshooting).

## Usage

The shortcuts come from `niri/dictate-binds.kdl`.

| Shortcut | Action |
|---|---|
| hold `Mod+E` | speak; releasing writes the text |
| `Mod+Shift+E` | hands-free on/off |
| `Mod+Ctrl+E` | cancel; nothing is written, a running output (dictation, replace) stops |
| `Mod+Alt+E` | paste the last dictation again (see [Output](#output)) |
| `Mod+Ctrl+Shift+E` | settings window (floating) |
| `Mod+I` | text actions on the selection (pressing it again closes the panel) |
| `Mod+Shift+I` | Linux diagnosis (pressing it again closes the panel) |
| `Mod+Alt+Space` | command palette (pressing it again closes the panel) |

Only one panel is open at a time: the shortcut of another panel closes the open one. The same actions are available on
the [command line](#command-line).

### Output

`typing.output` (default `paste`) decides how text reaches the field: first through the field's input method
(`zwp_input_method_v2`, held only for the duration of one output), otherwise outside terminals through the clipboard
(save, offer, Ctrl+V, restore; if the clipboard carries `x-kde-passwordManagerHint: secret`, the text is typed instead),
otherwise through dictate's own virtual keyboard. Terminals (`actions.terminal_classes`, or `typing.terminal_classes` in `dictate.toml`) are never pasted into, because
pasted multi-line text could run commands. A text with line breaks takes one way as a whole, so that no break can land
behind the line that follows it: the input method gets it in one piece and no Enter key is sent (only line breaks
without any text go as Shift+Return); where it is typed, line breaks go as Return in terminals and as Shift+Return
elsewhere (chat fields where Enter sends). The exception is Firefox and browsers built on it, where some editors on web
pages lose the line breaks of the input method: there a text with line breaks is pasted. Text that follows backspaces or
typed text in the same window within five seconds is typed, so that it cannot overtake them. `type` always types what
does not go through the input method; `typing.keyboard_only_app_ids` lists programs that never get the input method. If
niri does not answer, the target is unknown and a text is typed unless the field has an input method; if niri falls
silent during an output, the output stops at the next check of the focus and says so.

After a paste the clipboard gets its old content back once the text has been fetched: right away, or five seconds after the
`Ctrl+V` if another program (a clipboard history) reads along. If the window does not fetch the text within five seconds
(it hangs, or no text field has the focus), a notice says so and the text stays in the clipboard until it is pasted; the old
content comes back then. Until that happens, further texts are typed, for 30 seconds at most.

**Paste the last dictation again** (`Mod+Alt+E`, or `dictate-ui paste-last`): types or pastes the last finished dictation
once more through the same path, for example after the focus was in the wrong window. The text is kept only in the memory
of `dictate-ui`, for 30 minutes at most (fixed, not a setting); it is never written to a file, the log or the history and
never sent to the daemon. A newer dictation, locking the session or restarting `dictate-ui` drops it; cancelled
dictations, the command palette's voice input and text actions are never remembered. After the time is up (or when
nothing was dictated) the overlay says "Nothing to paste". A process cannot rule out swapping to disk; the unit sets
`LimitCORE=0` so a crash leaves no core dump with the text.

### Voice commands, vocabulary and profiles

**Voice commands** (on by default: `features.voice_commands`, Settings › Voice commands) turn spoken words into edits
instead of text. They ignore case and the punctuation that Whisper puts around them, and apply to one dictation. The
dictation language (`language`, or a profile's own `language`) selects the phrases: in German dictation the German
phrases work, and English phrases of several words ("new line", "question mark", "undo that") keep working, while
English single words ("comma", "period", "colon", "dash", "undo", "literally") are typed as words. In English dictation
only the English phrases work; with `language = "auto"` both do. German command words also stay words where the
sentence uses them as nouns ("Der Punkt ist wichtig"), and "alles löschen" counts only at the end of a dictation or
before a sentence mark:

| Say (German in brackets) | Effect |
|---|---|
| "new line" ("neue Zeile") | line break |
| "new paragraph" ("neuer Absatz") | blank line |
| "comma", "period" or "full stop", "question mark", "exclamation mark", "colon", "semicolon" ("Komma", "Punkt", "Fragezeichen", "Ausrufezeichen", "Doppelpunkt", "Semikolon") | the character, attached to the word before |
| "hyphen" or "dash" ("Bindestrich") | `-` without spaces around it |
| "en dash" or "em dash" ("Gedankenstrich") | `–` with a space on both sides |
| "open quote", "close quote" ("Anführungszeichen auf", "Anführungszeichen zu"; also "Anführungszeichen unten" and "oben", "Anführung auf" and "zu", "Gänsefüßchen auf" and "zu") | `„` and `“`, glued to the quoted words; English phrases type `“` and `”` |
| "open bracket", "close bracket" ("Klammer auf", "Klammer zu"; also "Klammer öffnen" and "schließen", "runde Klammer auf" and "zu") | `(` glued to the next word, `)` glued to the word before |
| "open square bracket", "close square bracket" ("eckige Klammer auf", "eckige Klammer zu") | `[` and `]`, glued the same way |
| "ellipsis" or "dot dot dot" ("Auslassungspunkte") | `…` with a space before it ("drei Punkte" is ordinary text: "Er holte drei Punkte") |
| "slash" ("Schrägstrich"), "apostrophe" ("Apostroph"), "underscore" ("Unterstrich"), "at sign" ("At-Zeichen", "Klammeraffe") | `/`, `'`, `_`, `@`, glued to both neighbours (`ja/nein`, `wie geht's`, `max_test`, `info@beispiel.org`) |
| "asterisk" ("Sternchen") | `*` glued to the word before |
| "Doppelpunkt", "Sternchen" or "Unterstrich" right before "innen" ("Lehrer Doppelpunkt innen") | `Lehrer:innen`, `Lehrer*innen`, `Kolleg_innen`: a gender form is written only when you say it, and only the plural with "innen" (the singular "in" stays an ordinary colon) |
| "delete last word" ("letztes Wort löschen") | removes the last word of this dictation |
| "scratch that" or "delete everything" ("alles löschen") | discards this dictation so far |
| "undo that" or "undo" ("rückgängig") | said on its own: deletes the previous dictation with Backspace, only after the overlay has confirmed output, in the same application and within 30 s (in another application or later it is typed as the word; without a previous dictation dictate reports "Nothing to undo") |
| "literally" ("wörtlich") | types the next word as spoken, such as "literally comma" or "wörtlich Komma" |

A recognizer comma is a pause and is dropped right before an opening bracket or quote, right before a closing bracket or quote, right after a closing bracket, and right before a spoken dash; a comma you say ("Komma") stays, except right before a bracket or a dash, where German writes none. After a closing quote the recognizer comma stays when an accompanying clause follows (`„Ja“, sagte er.`) and goes before "und" or "oder"; inside direct speech the comma before the second opening quote stays too (`„Komm“, rief sie, „schnell“.`). `ß` and `ss` match each other in every phrase ("Klammer schließen", "Klammer schliessen"), so the Swiss spelling works everywhere. "Rufzeichen" and "Ausrufzeichen" (Austrian and Swiss for the exclamation mark) work too. The regional forms (Swiss quotes `«` `»`, Austrian "Beistrich" for the comma) follow the region setting below. The forms in which the recognizers write commands are read too: a command glued to the next word or to "innen" ("neue Zeilewelt", "DoppelpunktInnen"), joined by a hyphen ("Ja-Anführungszeichen zu"), with a comma after its first word ("Klammer, auf" when its "Klammer zu" follows in the same sentence) and, in Austria, "bei Strich" for "Beistrich"; spoken digits separated by the recognizer's commas are one number.

Single English words in this table work only in English dictation. Settings › Voice commands shows one phrase per command and names the other forms below the table. After the commands, the text passes the vocabulary, the profile and
the optional AI mode, in that order.

**Numbers** (on by default: `features.format_numbers`, Settings › Voice commands › Numbers) writes spoken German
numbers as digits, with or without voice commands: 0 to 12 stay words in running text, larger numbers become digits
("fünfundvierzig" → `45`, `18.000`), amounts `24,90 €`, times `8:15` and full hours `14 Uhr`, percent `50 %`, dates
before a month `am 2. Mai`, and spoken phone numbers one digit string, with a space after a mobile prefix
(`0171 1234567`). Digits the recognizer wrote stay digits. In English dictation nothing changes; with
`language = "auto"` only spoken German numbers change, so English text keeps `1200 Euro` and `50%`.
"Punkt" and "Komma" between two numbers join them (`2.1`, `7,2`), also with voice commands off.

**Region** (`region`, Settings › General › Region): `DE`, `AT` or `CH`, and `auto` (the default), which follows the formats of the system locale: the first of `LC_ALL`, `LC_MONETARY` and `LANG` that is set (`de_AT` is Austria, `de_CH` is Switzerland, `de_DE` is Germany). So a system with English messages and Swiss formats is Swiss. Without a German locale the time zone decides: `Europe/Vienna` is Austria, `Europe/Zurich` and `Europe/Vaduz` are Switzerland, every other zone Germany (a system with English formats in Vienna writes Austrian forms; set `region = "DE"` to keep the German ones). The region decides the voice commands, quotes, numbers and the spelling of the text: Austria adds "Beistrich" for the comma. Switzerland writes `ss` instead of `ß` in the whole text, in every dictation language ("Grüße" becomes `Grüsse`); German dictation also gets the quotes `«` `»`, amounts as `CHF 1'200.50` and `EUR 24.90`, times as `8.15 Uhr`, and numbers the recognizer wrote in thousands groups with the apostrophe (`25.000` becomes `25'000`; decimals, dates, times, versions, IP addresses and phone numbers stay as written). Your own vocabulary replacements come after this spelling and win over it, also when the key is written with `ß`. Words of Austria and Switzerland ("Jänner", "Marille", "Velo", "parkieren") are never changed to German German. In the file the value may be written in any case (`ch`).

**Built-in spellings** (German dictation, in every region): "Sankt" before a municipality whose official name starts with "St." becomes `St.` ("Sankt Gallen" → `St. Gallen`, "Sankt Paul im Lavanttal" → `St. Paul im Lavanttal`). The names come from the Wikidata labels of the municipalities of Austria, Switzerland and Germany, checked against the official municipality registers of the three countries (Statistik Austria, the Swiss Federal Statistical Office, Destatis); places a register writes out ("Sankt Augustin", "Sankt Johann im Saggautal") and "Sankt" before a saint of a feast ("Sankt Martin", "Sankt Nikolaus") stay as spoken. A few compounds that the recognizer splits are joined with a hyphen: "E Mail" → `E-Mail`, "Merge Request" → `Merge-Request`, "Pull Request" → `Pull-Request`; "Open Source", loanwords such as "Deployment" and German verb forms such as "gepusht" stay as they are. A vocabulary replacement of your own wins over both lists, whether its key is written as you say it or as the list writes it.

**Vocabulary** (`features.vocabulary`, on by default, Settings › Vocabulary): `vocabulary.terms` are given to Whisper as
a hint for words it keeps getting wrong, and `vocabulary.replacements` replace whole words after recognition, whatever
the case. Parakeet takes no hints (`vocabulary.terms` has no effect there), but the replacements apply with every engine.

**German command words as a hint for Whisper** (`command_prompt`, since the next release, off by default, Settings › Recognition › Quality): puts
a fixed example sentence with the German command words ("Liebe Frau Meier Komma neuer Absatz …") in front of the prompt
of every German dictation, before `initial_prompt` and the vocabulary terms. In a measurement with one speaker and 18
dictations it raised the commands and numbers written right from 90 to 96 % of the items, because Whisper then writes
words such as "Doppelpunkt" and "Ausrufezeichen" as words instead of marks, which the voice commands can read. The price:
read-aloud text without commands got slightly worse (error rate 0.39 to 0.58 %, the first word wrong in 3 of 54 runs), so
you choose it. It applies only to German dictation (`language` `de`, also a profile's) and only to Whisper; Parakeet takes
no prompt and ignores it. A file without the key keeps it off.

**Profiles** (`[[profiles]]`, `features.profiles`, on by default, Settings › Profiles): rules per application. The
first profile whose `match_class` contains the `app_id` of the focused window (exact, case does not matter) wins. A
profile can set punctuation (`keep` or `strip`), capitalization of the first letter, the trailing space, the language,
an AI mode (`ai_mode`, a name from `[ai.modes]`) and its own speech [model](#model-per-profile). If no profile matches, the
one with the name `default` applies, if there is one.

### Pause media while you dictate

**On by default** (`features.pause_media`, Settings › General › Media). When a recording lasts longer than 300 ms (a short
tap pauses nothing), `dictate-ui` asks the session bus which media players report to the desktop (MPRIS,
`org.mpris.MediaPlayer2.*`: music players, and videos in browser tabs as far as the browser reports them) and pauses
exactly those that are **playing right now**. When the recording ends (text typed, cancelled, session locked, error,
daemon gone, switched off), it resumes exactly those it paused, and only if they are still paused: a player that was
already paused stays paused, one you restarted yourself is not started again, and one that has gone is ignored. A quick
second dictation keeps the music paused in between. The command palette's voice input counts as a recording too.

- **Privacy:** only the playback state (`PlaybackStatus`) is read, never titles, artists or other metadata. Player names,
  titles and states are never written to the log, only counts such as "paused 1 player(s)". No `playerctl`, no child
  process: the calls go over the session bus from inside `dictate-ui`.
- **Never in the way:** every call has a 400 ms limit and runs in the background; a player that hangs or never answers
  does not delay recording, typing or the next dictation. Without a session bus nothing happens.
- **Limits:** if `dictate-ui` crashes (or the machine loses power) in the middle of a recording, the player stays paused;
  press play. A normal exit, including `systemctl --user restart dictate-ui`, resumes it. A player that does not
  implement `Pause`/`Play` is left alone. If you do not want this, turn it off in Settings or set
  `features.pause_media = false`.
- **Updating:** the default is on also for existing installations, because the setting did not exist before; the first
  dictation after the update may pause a playing video in a browser tab.

### Lead-in: keep the microphone open

**Off by default** (`features.preroll`, Settings › Audio › Lead-in). Normally the microphone opens when you press the
shortcut, and a USB or Bluetooth microphone needs a moment to deliver its first sample. If you start speaking at the
same moment you press, the first syllable can be missing. With the lead-in on, `dictate daemon` keeps the microphone
open for as long as it runs and holds the **last 500 ms** of audio in memory. When you press the shortcut, that half
second goes in front of the recording without a gap, and the dictation continues as usual.

- **The microphone shows as in use** in your system (for example the microphone indicator of your desktop) for as long
  as the daemon runs, including while you are not dictating. That is the price of the feature, which is why it is off.
- **Nothing leaves memory:** the audio is held in a ring in the daemon's memory, is overwritten continuously, is never
  written to disk, never logged, and goes only into a recording you start. Nothing is recognized without a shortcut.
  Not even debug logging derives anything from that audio (no levels, no position of the first signal, no length of the
  ring). When a dictation ends it ends at the moment you stopped: nothing recorded after that goes into it, and nothing
  of it is kept, the next one starts with what was recorded after the previous one ended.
- **Why 500 ms:** from the key press to the first block of audio about 50 to 75 ms pass in a measurement with a virtual
  source, a cold USB microphone needs up to 85 ms for its first sample (BRIO, measured), and a slow answer from the
  compositor about the focused window can add 250 ms. 500 ms covers that with a margin and takes no more of what was
  said before the key press than necessary. The length is fixed, and it is measured by when the audio was recorded, not
  by how much of it is buffered: audio whose age cannot be proven (after suspend, after a hanging audio server, a backlog
  that arrives all at once) is dropped and the lead-in starts over.
- **It never records from another microphone than the one you chose.** The stream is pinned to your `source` (so the
  server cannot move it) and the daemon verifies on which source it actually sits, before the first block and every five
  seconds. PipeWire would otherwise silently put a stream on the default microphone when the chosen one does not exist or is
  unplugged (measured with PipeWire 1.6.12). If the chosen microphone is missing or the stream ends up elsewhere, the
  stream is closed and the lead-in is empty until the microphone is back: the daemon retries with a growing wait (1 s up to
  15 s) and no error is shown. The same holds for the stream that a key press opens when the always-open stream is not
  available. With an empty `source` the stream is pinned to whatever the system default microphone is, and the daemon
  watches the server for changes of the default (the server reports them; a slow check once a minute backs that up). When
  the default changes, the stream is reopened on the new microphone with an empty ring, and a key press asks the server once
  more before it takes the lead-in. A dictation that is running at that moment continues on the new default microphone,
  as it does with the lead-in off; it is not cancelled, and neither is one when the default microphone is unplugged: the
  daemon waits up to three seconds for a new default and fails only if none appears. The switch can cost a few hundred
  milliseconds of audio during a live dictation (with the lead-in off the server moves the stream without a gap). If the audio server does not deliver anything for two seconds, the daemon
  gives up that stream and opens a new one without another key press.
- **Turning it off or changing the microphone** takes effect as soon as the current dictation has stopped recording (not
  only after the recognition has finished). Changing the setting or the microphone in Settings takes effect when you apply
  it.
- **Cost:** while idle the stream is read in blocks of 50 ms (the audio thread wakes up 20 times a second). Measured on a
  4-core i7-7700K with a virtual source, two one-minute runs per state: the daemon needs 0.3 to 0.6 % of a core (0.15 to
  0.25 % with the lead-in off), pipewire 0.2 % and pipewire-pulse 0.3 % on top. Reading every 10 ms would cost 4.3 % in total. The
  price of 50 ms blocks: when a dictation ends, the daemon waits for the block that is just being filled so that the
  last words are not cut off, 25 ms on average and 80 ms at most (5 ms on average with the lead-in off); the beginning
  loses nothing.

### History

**Off by default.** While `features.history` is off, dictate stores nothing and creates no history file. Turn it on in
Settings › History (or `features.history = true`) to keep what you dictated: one line per dictation (time, program,
raw speech, final text) in `~/.local/state/dictate/history.jsonl`, in a directory only you can enter (0700) and a file
only you can read (0600). Keep the history directory itself as a regular directory. If `history.jsonl` is a symbolic link (some dotfile managers make one), dictate writes no
new dictation through it: each one ends in an error with the path until you replace the link by a regular file. Reading does follow the
link, but nothing is deleted through it: "Clear history" and "Delete" refuse with a message, and old entries stay in the file (they are not shown any
more, and the log says why). Delete the file behind the link and the link yourself. The history never leaves your computer: no network, never sent to the AI. The command palette's voice
input is never stored.

- **Retention:** `history.retention_days` (default **7**, 0 to 3650, 0 = no time limit) and `history.max_entries`
  (default 200). Older entries are removed at daemon start, when the setting changes, after every new entry, whenever
  the list is read and once an hour; the file is rewritten atomically (a temporary file with 0600, then `rename`) and
  deleted when nothing is left. Turning the history off does not delete what was saved earlier: it expires by the same
  rule, or you press "Clear history".
- **Search and delete:** Settings › History has a search field (a substring of the raw speech or the final text, case
  does not matter; the search runs inside the daemon on the local file), a switch between final text and raw speech,
  "Delete" per entry and "Clear history" for everything. The search term and the entries are never written to a log,
  not even with `DICTATE_DEBUG`.
- The same data is available on the control socket: `{"cmd":"history","query":"anna","limit":50}`,
  `{"cmd":"history_delete","id":"…"}`, `{"cmd":"history_clear"}`.

Deleted entries are removed from the file but, like any deleted file, may remain in unused disk blocks until
overwritten; use full-disk encryption if that matters to you.

### AI post-processing

Optional. The AI call runs in a separate program, `dictate-text` (since the next release), which starts on first use through its socket unit
(`systemctl --user enable --now dictate-text.socket`; with the AUR, install the package `dictate-text` first; from source, copy `systemd/dictate-text.socket` and
`systemd/dictate-text.service` to `~/.config/systemd/user/` first). Only this program reads the API key file and talks
to the provider; it reads the `[ai]` section of `~/.config/dictate/config.toml`, sees the home directory read-only,
cannot write anywhere and cannot reach the session bus or the other sockets of the session. Without it, dictation types
the text without AI and the overlay says that `dictate-text` is not installed, not enabled or not running, and names
the command that fixes it.

`dictate-text settings` (since the next release) opens the AI settings in a window of their own: provider, key file, model, modes and prompts. The
button on Settings › AI does the same. That page has the switch for dictation (`features.ai`) and shows which server and model are in use; without
`dictate-text` and `dictate-text-settings` it says which of the two is missing. The first
time you save there, it writes them to `~/.config/dictate/ai.toml`, and from then on every program reads them from that
file instead of the `[ai]` section of `config.toml`, which stays as it is. A model for dictated text only goes to `text.toml`. If you never save there, nothing changes. The
window follows changes that you make in the files by hand, and asks when both sides changed the same setting. If `ai.toml` is deleted, AI is off until you save in this window again;
the `[ai]` section of `config.toml` does not come back by itself.
If dictation cannot read `ai.toml` or its settings are invalid, local dictation still works. Even a profile with an AI mode
keeps the local text. Correct the file and restart dictation to enable rewriting again.

A daemon started with `dictate daemon --config FILE` does not send text to the `dictate-text` of the session, which
reads the default file and could use another provider: it types the text without AI and says so. The same holds when
the daemon and `dictate-text` see different default files (for example a daemon started by hand with another
`XDG_CONFIG_HOME`): every request names the daemon's file, and `dictate-text` refuses a request that names another file
than its own before it calls a provider. To rewrite with the
`[ai]` section of `FILE`, start an instance of your own and point the daemon at it:

```bash
dictate-text serve --config FILE --socket "$XDG_RUNTIME_DIR/my-dictate-text.sock"
DICTATE_TEXT_SOCKET="$XDG_RUNTIME_DIR/my-dictate-text.sock" dictate daemon --config FILE
```

Built-in modes: `clean`, `email`, `to_en`, `to_de` and `prompt`. `prompt` turns a dictated request to an AI
assistant into a structured one (goal, context, requirements, output format, open points; same language as the input,
nothing invented, never executed; only "goal" is mandatory, the other sections appear only with content from the
text). Only `email` and `prompt` may produce line breaks; the other modes keep the line breaks of the input, add
none and turn extra ones into spaces. `prompt` aims at two to three times the length of the input;
an answer longer than twice that counts as executed rather than rewritten, and the raw text is used instead. `prompt`
gets at least 20 s instead of `ai.timeout_ms`.

- `ai.endpoint` empty means the preset's base URL; a configured endpoint is never replaced. With an API key, only
  `https://` (or loopback) is accepted, and no credentials and no `?` or `#` in the URL.
- `ai.model` empty means the provider's default and follows a change of preset: Anthropic `claude-haiku-5-5`, Ollama
  `qwen2.5:7b-instruct`. OpenAI-compatible presets have none; there a model is required as soon as AI or text actions
  are on. On saving, every model must fit the server (the Anthropic API only `claude-…`, other cloud presets no
  `claude-…`); for custom servers the window only warns.
- Model per mode in `[ai.mode_models]`, form of address in translations into German with `ai.formality` (`auto` from
  the tone of the source, `informal`, `formal`).
- `cancel` also aborts a running AI request immediately.
- The configuration file stores only deviations from the built-in modes and action prompts: `[ai.modes]` changes or
  adds single modes, `ai.removed_modes = ["email"]` removes built-in ones, `[actions.prompts]` changes single actions.
  Everything else takes the current default, so improved prompts reach you.

## Text actions on the selection

Off by default; turn on in the window of `dictate-actions settings`, which Settings › Tools opens too (`features.actions = true` in `config.toml`). The actions run in a separate program,
`dictate-actions`, which starts on first use through its socket unit (`systemctl --user enable --now
dictate-actions.socket`; with the AUR, install the package `dictate-actions` first; from source, copy `systemd/dictate-actions.socket` and `systemd/dictate-actions.service` to
`~/.config/systemd/user/` first). Like `dictate-text`, only it reads the API key file for them and talks to the
provider, sees the home directory read-only and cannot write anywhere; without it the panel says that `dictate-actions`
is not installed, not enabled or not running, and names the command that fixes it. A daemon started with
`--config FILE` reaches it only through an instance of its own, as for [AI post-processing](#ai-post-processing):
`dictate-actions serve --config FILE --socket PATH` and `DICTATE_ACTIONS_SOCKET=PATH` for the daemon and overlay. `dictate-actions settings` saves to
`~/.config/dictate/actions.toml`; as with the AI settings, `config.toml` stays as it is, and nothing changes until you save there. If `actions.toml` is deleted later,
the text actions stop with a message until you save there again. Select text,
then press `Mod+I` or run `dictate-actions open`. The separate `dictate-actions-panel` window (`dictate-panel`, a floating window that takes the focus) shows length and source, the target ("Sends to
<host> when you pick an action" for a cloud server, otherwise "Runs on <host>"), the first lines and the actions in
two groups: **Answer in this panel** (`e` Explain, `a` Analyze error, `c` Explain code) and **Replace the selection**
(`t` Translate DE ↔ EN, `r` Rephrase, `p` Refine prompt, plus the AI modes on `1` to `9` with `include_ai_modes`).

<p align="center">
  <img src="docs/assets/text-actions.png" alt="The text actions panel over an editor with a selected Python error message: the answer of Explain, a short explanation with the command to install the missing package in a code block, and the buttons Back and Copy answer" width="720">
</p>

Mouse and keyboard are equivalent: hover and `↑`/`↓`/`Tab` highlight the same row, `Enter` or a click (on release)
triggers it, as does the action's key. After every change of the panel, keys and clicks do nothing for 300 ms, and a
key already held triggers only after release, so a double `r` never replaces unread. Answers stream in as readable
Markdown (paragraphs, lists, code, code blocks with their own "Copy"; links are not clickable). In the result:

- `Enter` is the primary button: **Replace** for replacing actions (pastes over the selection, only in the same window,
  never in terminals), otherwise **Copy answer**. `c` always copies, `BackSpace` goes back to the action list for the
  same selection; mouse wheel, scroll bar and `↑`/`↓`/`PgUp`/`PgDn`/`Space`/`Home`/`End` scroll.
- Replacing actions show the changes marked (deleted struck through, new highlighted), except Translate and Refine
  prompt; `d` or "Show clean text" toggles. After Replace, the clipboard is what it was before.
- The overlay confirms ("Copied 342 characters") and shows the progress of a replace; `Mod+Ctrl+E` stops it.
- Errors offer "Try again" (`Enter`) and Back; "Nothing selected" is a neutral hint.

`Esc`, the ✕, a focus change or a second `Mod+I` close the panel and clear the selection in `dictate-actions`; while an action
runs, `Esc` stops it. If the selection contains a secret and the server is in the cloud, the panel shows what was
found instead of the actions.

- Only the **PRIMARY** selection is read, never the clipboard.
- With `actions.secrets = "local_only"` (default) a detected secret blocks every cloud request (a local server stays
  allowed), with `"block"` every request; blocked text is not even stored.
- Before a cloud request the panel shows host, model, character count and the beginning of the text; only picking an
  action sends it.
- The selection is cleared after 300 s without a key press, when the session ends and when the screen locks.
- The log records only action, character count, duration and the kinds of secrets found.

## Command palette

The palette runs in a separate program, `dictate-palette`, which starts on first use through its socket unit
(`systemctl --user enable --now dictate-palette.socket`; with the AUR, install the package `dictate-palette` first; from source, copy `systemd/dictate-palette.socket` and
`systemd/dictate-palette.service` to `~/.config/systemd/user/` first). It sees the home directory read-only, writes only
its own state folder `~/.local/state/dictate-palette` and starts no program; the window of the palette (`dictate-palette-panel`, started by the overlay) runs what you pick. The key for the AI path is read by this program alone. Without it the palette says that `dictate-palette` is not
installed, not enabled or not running, and names the command that fixes it. A daemon started with `--config FILE`
reaches it only through an instance of its own, as for [text actions](#text-actions-on-the-selection):
`dictate-palette serve --config FILE --socket PATH` and `DICTATE_PALETTE_SOCKET=PATH` for the daemon. The window of the
palette asks the service directly, not through the daemon, so the same absolute `DICTATE_PALETTE_SOCKET=PATH` must be in
the environment of the overlay (`dictate-ui run`) as well: the window inherits it from there. Without it the window reaches
the standard instance and its configuration, which may use another AI provider. The counts for
frequent picks that an older version kept in `~/.local/state/dictate/frecency.json` move to the new folder once, when
the daemon starts: the file is only read when it has the shape of the counts, and the old copy is emptied afterwards.
If the new folder has counts already, they win and nothing is merged.

One input field for everything, on by default (`palette.enabled`; its settings open with `dictate-palette settings` or under Settings › Tools). `Mod+Alt+Space` opens the panel
(the same floating window as text actions and diagnosis); the window that had the focus before is remembered. Type or
speak, and the list shows what matches right away: focus windows (niri follows to their workspace), switch workspaces
(also to the previous one), move windows to a workspace, toggle floating, fullscreen and maximized, column as tabs or
normal, start programs, open projects (a terminal in the project folder, optionally running a command such as
Claude Code, see `terminal` and `project_command` below), folders and addresses, web
search (`g word`), volume, media, screenshots (screen, window, area), lock, clipboard history and emoji picker (each
only if its program is installed, see `clipboard_command` and `emoji_command` below), settings pages, diagnosis, and
text and AI. Logout, reboot, power off, suspend and closing a window
need a second confirmation (a second `Enter` or the "Confirm" button).

<p align="center">
  <img src="docs/assets/palette.png" alt="The command palette with a typed input and the matching entries: switch to the Firefox window on workspace 2, launch Firefox or Files, open the folder field-notes" width="720">
</p>

**Two stages.** Locally, on every key press and without a model: fuzzy search (word starts, umlauts ignored), keywords
in German and English, frequency as a bonus. The AI only on request: `Enter` asks the model if the list has no
confident match and you have not moved the selection yourself, `Ctrl+Enter` always asks. The model never returns
executable text, only an intent from a fixed catalog (such as `focus_window` with a search term). The search term is
resolved locally against real windows, workspaces, programs and projects; if nothing matches, there is no match. The
result is shown as a preview ("→ …") and runs only on `Enter`.

**Running.** niri actions go through niri's IPC, always with the fixed ID from the candidate, never "the focused
window"; if the window is gone, the panel says "That window is gone". Programs are started only as argument lists via
niri (`Spawn`), resolved against the search path to an absolute path, never through a shell. Short helpers (`pactl`,
`playerctl`, `systemctl`, `loginctl`, `noctalia msg …`) run directly with a 10 s limit; their error message appears in
the overlay. Lock runs `loginctl lock-session`, which asks logind to lock your graphical session; your screen locker
does the locking, and if none listens to logind, nothing happens. The clipboard history and the emoji picker start
`clipboard_command` and `emoji_command` like a program; left empty, the clipboard history opens Noctalia's clipboard
panel and the emoji picker runs `rofi -modi emoji -show emoji`. The palette looks for these programs in the search path
of your session (checked again at most every 2 seconds) and leaves out what it does not find; if the AI picks one that
is missing, the panel says so. For screen and area screenshots the panel first becomes invisible, then niri takes the
shot, then the panel closes.

| In the panel | Effect |
|---|---|
| `↑`/`↓`, `Tab`/`Shift+Tab` | move the selection (`↑` in the first row recalls earlier inputs, 50, kept in memory only: the overlay holds them between openings and gives them to the next window) |
| `Enter` / `Ctrl+Enter` | run or ask the AI / always ask the AI |
| hold `Mod+E` | speak; the text replaces the input line, `Enter` runs it (never automatically). `Mod+Shift+E` hands-free, `Mod+Ctrl+E` cancel |
| `Esc`, ✕ | cancel a confirmation, recording or AI request, otherwise close |
| `Mod+Alt+Space`, `Mod+I`, `Mod+Shift+I` | close the palette (the shortcut of another panel only closes, it opens nothing) |

Text and AI: `?question` (intent `ask`) streams the answer into the text actions panel. "Explain clipboard" reads the
clipboard, shows length, target and beginning, and sends only after `Enter`. A text action opens the text actions panel
on the selection with the action preselected and also sends only after `Enter`.

Privacy:

- Only the input and the catalog of intents go to the model, never window titles or the names of programs and
  projects. Every input passes the secrets filter before a cloud request; a hit blocks the cloud.
- The clipboard is read only for "Explain clipboard", with the same limits, filter and preview as the selection; if it
  carries a password manager's hint, only the hint is read.
- Input (typed or spoken), context, candidates, targets, answers and search terms never appear in a log.
- Frequency is stored in `~/.local/state/dictate-palette/frecency.json` (0600): only the identifier of the target (program,
  project path, intent) with a counter and time, never input text. It can be turned off and cleared in the settings.
- While the screen is locked, `Mod+Alt+Space` is refused with a hint in the overlay.

## Linux diagnosis

Off by default; turn on in the window of `dictate-diagnose settings`, which Settings › Tools opens too (`diagnose.enabled = true`). The diagnosis collects **read-only**
information about the system, shows the report before sending and lets an AI suggest causes and read-only checks. It
is meant for questions like: what happened at the end of the last boot (freeze, oops, kernel messages, temperature
log)? Plus failed units, Docker containers, network and heat. `Mod+Shift+I` opens the panel; the command palette knows
the intent `diagnose` ("why did it crash", "diagnose docker", "diagnose unit cups") and opens the panel with the
profile preselected.

It runs in a separate program, `dictate-diagnose`, which starts on first use through its socket unit
(`systemctl --user enable --now dictate-diagnose.socket`; with the AUR, install the package `dictate-diagnose` first; from source, copy `systemd/dictate-diagnose.socket` and
`systemd/dictate-diagnose.service` to `~/.config/systemd/user/` first). Without it the panel says that `dictate-diagnose` is
not installed, not enabled or not running, and names the command that fixes it. If one of the two programs is missing next to
`dictate-ui`, a notice names it. One case stays silent: niri starts `dictate-diagnose` for the key itself and shows no error,
so if `Mod+Shift+I` does nothing at all, install `dictate-diagnose`. The panel, a program of its own
(`dictate-diagnose-panel`, started by the overlay), talks to it directly and needs no running daemon. Another configuration
file than the default one needs an instance of its own: `dictate-diagnose serve --config FILE --socket PATH` and
`DICTATE_DIAGNOSE_SOCKET=PATH` for `dictate-ui` (and for a daemon started with `--config FILE`).

**A catalog instead of commands.** Neither the model nor you type a command. A *probe* is a fixed entry in the catalog
(33 probes: boot, units, Docker, network, resources, heat) with an argument template, typed parameters, a size limit
and a deadline; collecting and the checks the AI proposes use the same catalog. Names of units, containers and boots
are resolved locally against the real lists (the model's text is never used as an argument). Probes run as argument
lists, never through a shell, never with `sudo`, with an emptied environment, `nice 10` and idle I/O priority, one
after another, within a total budget of 15 s. There are no changing actions (restart, package, downgrade); suggestions
of that kind appear only as text in the AI's notes.

| Profile | Contents |
|---|---|
| Last crash | what the previous boot left behind: end of its journal, kernel errors, pstore, temperature log, package changes, driver and kernel version |
| Now | failed units, kernel warnings, memory, load, disks, sensors, GPU |
| Unit | status and journal of one unit (chosen from the failed units) |
| Docker | containers and the journal of containers that are not running or restarting; `docker system df` is in the profile but deselected (it makes `dockerd` work unthrottled) |
| Network | interfaces, DNS, listening sockets, Tailscale, network mounts |
| Heat | sensors, GPU, NVMe, temperature log, load, top processes |

The flow: **choose → preview → send → checks**.

<p align="center">
  <img src="docs/assets/diagnosis.png" alt="The diagnosis panel with the answer for the last boot: a finding with high confidence that the NVIDIA driver lost the GPU, with evidence lines from the report, a weaker second finding, notes, and two suggested read-only checks, both deselected" width="720">
</p>

| In the panel | Effect |
|---|---|
| `1` to `6` or `↑`/`↓` + `Enter` | choose a profile (for "Unit", then the unit); `Space` toggles entries, `Enter` collects (`Esc` aborts and keeps nothing) |
| preview: `↑`/`↓`, `Space` | choose a section (`S1`, `S2` …) and take it out of the report or back in |
| preview: `Tab` or click into "What is wrong?" | describe briefly what is wrong (optional, up to 300 characters) |
| `Enter` | send exactly this preview to the AI; `Esc` closes without sending anything |
| `c` or "Copy report" | copy the report (redacted, pseudonymized) to the clipboard; nothing is sent |
| answer: `↑`/`↓`, `Space`, `Enter` | choose evidence or a check; `Enter` on evidence jumps to its lines in the preview, `Space` selects a check, `Enter` runs the selected ones |
| `p` or "Real values" | replace placeholders in the answer with the real values, `p` again goes back |
| `⌫` | back (answer ↔ preview) |
| `Esc`, ✕, `Mod+Shift+I` | close; `dictate-diagnose` discards the session |

- **Preview:** the text of the preview is byte for byte the text that is sent. Redactions and placeholders are
  highlighted; the header names target host and model. If the AI server changes between preview and sending, nothing
  is sent. The report is at most `report_kib` (default 48 KiB); journals are shortened from the front, repeated lines
  summarized.
- **Answer:** *findings* (cause, confidence, evidence as section and lines of the report), *checks* (at most five probes
  from the catalog with a reason, **all deselected**) and *notes*. dictate discards evidence pointing nowhere, invented
  probes and parameters, foreign ping targets and more than five checks.
- **Checks** run only after `Space` and `Enter`, never automatically. Their results pass the same redaction and preview
  and go to the next round only after `Enter`; at most `rounds` answers (default 3). The ping probe is in no profile and
  pings only targets from `ping_targets`.
- **Hint after an unclean shutdown:** if the previous boot did not end cleanly, `dictate-ui` shows "Last boot ended
  uncleanly · Mod+Shift+I to diagnose" in the overlay once per boot, for 20 s; a click opens the diagnosis. Nothing is
  collected or sent for that. Off: `diagnose.boot_hint = false`.
- **Model:** with a Claude server Sonnet 5.5 by default, otherwise the model from `[ai]`.
- **pstore:** `systemd-pstore` stores its files under `/var/lib/systemd/pstore/` as `root` with mode `0600`. Without
  access, dictate sees only time, number and size of the files, not their content (such as an oops). dictate does not
  change this and never calls `sudo`; to let it read the content, grant your user read access yourself (for example an
  ACL via `tmpfiles.d` plus a drop-in for `systemd-pstore.service` that sets it after archiving).

Privacy:

- Only the text of the preview goes to the AI, together with the fixed prompt, the catalog, the profile name and the
  **names** of the ping targets (not their addresses). Local models get the same text.
- **Redact instead of block:** matches of the secrets filter are replaced by `[REDACTED:<kind>]` for every target, local
  ones included. Process command lines appear only as program names, `docker inspect` never with `Env` or `Labels`. If
  anything remains before sending, sending is blocked.
- **Pseudonyms** (`diagnose.pseudonymize`, on by default): users, host names, IP and MAC addresses, SSIDs, e-mail
  addresses, the machine ID and personal paths under `/home` are replaced per session by placeholders (`user-1`,
  `host-2`, `ip-3` …); equal values get equal placeholders. The mapping lives only in memory.
- **Nothing stored:** report, probe output and answers live only in the memory of `dictate-diagnose` (a session lasts at most 30
  minutes, time in suspend included; closing the panel, locking the screen and stopping `dictate.service` delete it, and the
  panel and the overlay repeat the deletion until it is confirmed) and never appear in a log. The only file of the
  diagnosis is `~/.local/state/dictate-diagnose/diagnose.json` (0600) with the identifier of the last boot checked for the hint.
- **Docker** is accessed only through the local socket, with an empty Docker configuration of its own and only with
  reading commands.

## Models and engines

dictate has two speech engines, and the model you select decides which one runs: a **file** is a Whisper model
(whisper.cpp), a **folder** is a Parakeet model ([ONNX Runtime](https://onnxruntime.ai/)). The Silero VAD model is
needed with both.

| | Whisper | Parakeet TDT 0.6B v3 (int8) |
|---|---|---|
| Runs on | an NVIDIA GPU (CUDA); on the CPU only in a build without CUDA, which is slow with the large model | the CPU |
| Memory | about 1.2 GB of VRAM (`large-v3-turbo-q5_0`) | about 1.7 GB of RAM, no VRAM |
| Languages | multilingual, chosen with `language` | 25 European languages, detected automatically: bg cs da de el en es et fi fr hr hu it lt lv mt nl pl pt ro ru sk sl sv uk |
| Vocabulary hints | yes (`vocabulary.terms`, `initial_prompt`) | no (`vocabulary.replacements` still apply) |
| Default of | the package `dictate` | the package `dictate-cpu`, and any build with `onnx` but without `cuda` |

With a GPU, Whisper is the default: Parakeet int8 is somewhat less accurate than Whisper on German test sentences
(`PLAN-features.md`, 3.1). Parakeet is the way to run dictate without an NVIDIA card, and the fallback when CUDA is not
available (see below).

### Choosing and downloading models

Open **Settings › Model**. The catalog lists Whisper `large-v3-turbo-q5_0` (the default of the CUDA build),
`large-v3-turbo`, `small` and `medium-q5_0`, Parakeet TDT 0.6B v3 int8 and the Silero VAD model, each with engine,
languages, storage, memory and license. **Download** fetches the files from Hugging Face and checks every file against
its SHA-256 checksum; **Use** selects an installed model, and you apply the change. The model stays in memory until
`idle_unload_s` (default 10 minutes) of idleness has passed and loads again with the next dictation.

Settings shows **Verified** when the files still match the recorded sizes and modification times. Catalog files that
are already there without such a record (downloaded by an older version or copied by hand) are checked against the
catalog checksum in the background when the settings window opens and show **Verified** afterwards; a file that does
not match shows **Checksum mismatch** (**Download again** replaces it only after the new file passes its check), and
other local files show **Unverified**. A field whose value is the built-in default says so. dictate checks that the
configured Whisper file or each required file in the Parakeet folder is a non-empty regular file before loading it.

To install a model by hand, put the Whisper file (`ggml-large-v3-turbo-q5_0.bin` from
[ggerganov/whisper.cpp](https://huggingface.co/ggerganov/whisper.cpp)) and the Silero VAD model
(`ggml-silero-v5.1.2.bin` from [ggml-org/whisper-vad](https://huggingface.co/ggml-org/whisper-vad)) under
`~/.local/share/dictate/models/`, or the four files of
[istupakov/parakeet-tdt-0.6b-v3-onnx](https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/tree/96a516af41686ac16739edcdf3f3292d8cab5789) (`nemo128.onnx`,
`encoder-model.int8.onnx`, `decoder_joint-model.int8.onnx`, `vocab.txt`, together 671 MB) into one folder, and set
`model = "~/.local/share/dictate/models/parakeet-tdt-0.6b-v3-onnx"` in `config.toml`.

<a id="parakeet-on-the-cpu-optional-onnx-feature"></a>

### Parakeet on the CPU

Parakeet runs through the optional Cargo feature `onnx`, which links the system library `libonnxruntime` (Arch package
`onnxruntime`, provided by `onnxruntime-cpu` and `onnxruntime-cuda`); the build downloads no binaries. Both AUR packages
are built with it. Without the feature nothing changes: the build neither needs ONNX Runtime nor reads a model folder.
A build without it lists Parakeet as *not available* (no **Download**, no **Use**), rejects a change of `model` to a
Parakeet folder when you save the settings, and, for a configuration that already names one, reports "this build has no
ONNX support" at the start instead of a missing model (other settings still save, and the model page shows the model as
not available with the reason).

A build with `onnx` and without `cuda` defaults to the Parakeet int8 catalog folder when `model` is omitted. To use
Parakeet in the CUDA build, open **Model**, download `parakeet-tdt-0.6b-v3-int8`, select it under **Installed** with
**Use** and apply the change.

**Settings › Model › Parakeet device** controls where the encoder runs. **Automatic** (the default,
`parakeet_device = "auto"`) and **Processor** (`"cpu"`) both use the CPU. **Graphics card (NVIDIA)**
(`"cuda"`) requires a build with both `cuda` and `onnx`, the system package `onnxruntime-cuda` in place of
`onnxruntime-cpu`, and at least 4 GiB of free graphics memory. Restart dictate after changing the runtime.
The GPU uses the same fp32 files as the CPU. The preprocessor, decoder and Silero VAD stay on the CPU.
If CUDA cannot start or fails during recognition, the processor takes over. **Active engine** shows the
device in use and how to retry. Whisper's automatic fallback always uses Parakeet on the CPU.

On Linux, the CPU path automatically selects the more accurate fp32 encoder with the int8 decoder and joiner when
`MemTotal` in `/proc/meminfo` is **at least 16 GiB** and no detected cgroup memory limit is lower. At startup,
dictate checks `memory.max` (v2) or `memory.limit_in_bytes` (v1) for the process and its parent groups under
the standard mounts. If RAM is unknown or below the threshold, dictate uses int8.
The catalog keeps the int8 base installed and adds 2.3 GiB for fp32 (about 3.15 GB total).

**Automatic downloads are off by default**, including on existing installations. To add fp32 once, go to
**Settings › Model › Download** and click **Download fp32** next to the installed Parakeet model. On eligible systems
a new Parakeet download from the catalog includes both encoders. Restart dictate to use the verified files.

To let dictate fetch missing fp32 files on startup, turn on **Download the larger model automatically** under
**Settings › Model**. The switch takes effect immediately for future runs. Turning it off leaves installed files and
any transfer in progress alone. The switch stores just `yes` followed by a newline in
`$XDG_DATA_HOME/dictate/models/.allow-automatic-parakeet-fp32-download` (by default under
`~/.local/share/dictate/models/`). A missing or invalid file means off. There is no entry in `config.toml`.

The separate `dictate-model-download.service` starts with `dictate.service`. It checks that switch before doing
any work, as does running `dictate-model-download` by hand. With systemd older than 256 and a custom
`XDG_DATA_HOME`, use the button in Settings. Dictation starts with int8 while the download runs.
**Settings › Model** shows progress. After a network or disk space error before the transfer starts, the service
tries again in 16 minutes. After an interrupted transfer or a checksum failure, try again after 15 minutes.
See `journalctl --user -u dictate-model-download` for details.

If the fp32 encoder fails to load or warm up, dictate uses int8 until restart. If the process dies during fp32
startup, a restart within ten minutes uses int8. Settings also shows when another process is starting fp32 or the
startup marker is inaccessible. Keep the int8 base in the catalog folder. For a manually managed
folder, add `encoder-model.onnx` and `encoder-model.onnx.data` from the same export yourself. `dictate-model-download` only
writes to the catalog folder.

Two more differences from Whisper: a fixed `language` does not steer recognition, because Parakeet detects the language itself (it still selects the voice commands), and a
one-word recording such as "Ja." may come back as "Yeah."; and Parakeet has no streaming mode, so the live preview
re-decodes only the last two seconds and keeps the earlier words fixed. The final pass over a phrase always sees all of
it. With int8 on an Intel i7-7700K with four threads a 20 s recording takes 1.3 to 1.5 s and the engine needs about 1.7 GB of RAM; a preview
pass over the two-second window takes about 0.2 s (measured with ONNX Runtime 1.29, newer versions are faster).

[Parakeet TDT 0.6B v3](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3) is © NVIDIA and licensed under
[CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). The ONNX export and int8 quantization are by istupakov.
dictate does not ship the model.

### Model per profile

Each profile (`[[profiles]]`, Settings › Profiles › Recognition) can optionally set its own `model`, a Whisper file or a
Parakeet folder. Leave it empty to use the global model; only deviations are written to `config.toml`. Profile models
are loaded on first use, and audio spoken while one loads is buffered, so no dictation is lost.

To stay within RAM and VRAM limits, the daemon keeps at most **two engines** in memory (least recently used first,
evicting before loading) and at most **one GPU/CUDA engine** in VRAM at a time: Whisper on CUDA and Parakeet on the CPU
can stay loaded side by side for instant switching between windows, while switching between two CUDA models unloads the
first before loading the second. Unused engines also unload after `idle_unload_s`.

If a profile's model is missing or cannot be loaded, dictate never falls back silently to the global model: that
dictation fails with an error naming the profile and the model and opens **Settings › Model**, while other profiles keep
working. Settings shows what the chosen engine can do on the **Model**, **Profiles**, **General**, **Vocabulary** and
**Recognition** pages. A profile with a `model` makes `config.toml` unreadable for dictate 0.3.2 and older, which reject the key (see
[Troubleshooting](#troubleshooting)).

### Automatic fallback without CUDA

`dictate-cpu` starts directly with Parakeet on the CPU and does not look for a GPU. In the CUDA build (`dictate`),
dictate never silently runs Whisper on the CPU, because `large-v3-turbo` is too slow for live dictation there. If
startup finds no CUDA GPU (for example with `CUDA_VISIBLE_DEVICES=` or a missing driver) or loading Whisper on the GPU
fails, the daemon and `dictate transcribe` switch to Parakeet on the CPU instead, provided ONNX support is compiled in
and `parakeet-tdt-0.6b-v3-int8` (plus Silero VAD) is installed. `config.toml` stays untouched, so Whisper comes back
as soon as CUDA works: a transient GPU load failure retries CUDA in the background while idle, starting after 60 s and
backing off to 10 min (without blocking dictations or evicting cached profile engines), and unloads Parakeet from RAM
as soon as CUDA is back (without Parakeet installed, every dictation retries directly); if no CUDA device was visible at
startup, restart `dictate` after fixing the driver.

If ONNX support or Parakeet is missing, the overlay shows a one-time clickable startup notice, and every dictation
attempt reports a clear message that points to `dictate-cpu` and **Settings › Model**, which offers to download
`parakeet-tdt-0.6b-v3-int8` when ONNX support is built in. A profile that explicitly sets a Whisper `model` still fails
with the profile and model name instead of silently using Parakeet. **Settings › Model** shows the active engine and
the reason, and the daemon log records them (never with dictated content).

Set `DICTATE_NO_FALLBACK=1` (or pass `--no-fallback` to `dictate transcribe`) to fail instead of switching, for example
when measuring Whisper (`dictate bench` always disables automatic fallback so it benchmarks the requested model).

## Configuration

Settings live in `~/.config/dictate/config.toml` and are easiest to change in the settings window (`dictate-settings`,
`Mod+Ctrl+Shift+E`), which writes only values that differ from the defaults. Every key is optional, unknown keys are an
error; the full list with defaults is in `crates/dictate-config/src/lib.rs`.

In the command palette, search for `settings tools`, `settings text actions`, `settings command palette` or
`settings diagnosis` to open **Tools**.

The settings window has one page per area:

| Page | What it controls |
|---|---|
| General | spoken language, typing (delay, space after each dictation), pausing media, the shortcuts, the config file |
| Audio | microphone, boost for quiet input, lead-in |
| Model | which speech model runs, downloads, how long it stays in memory, the active engine |
| Recognition | timing of phrases and the longest recording, quality (final pass beam size, initial prompt), blocklist |
| Overlay | where the live text appears |
| Voice commands | the spoken commands and their phrases |
| Vocabulary | terms and replacements |
| Profiles | rules per application, including the model per profile |
| AI | whether dictation uses AI, and the way to the [AI settings](#ai-post-processing) (server, model, modes and prompts) |
| Tools | the way to the settings of the [text actions](#text-actions-on-the-selection), the [command palette](#command-palette) and the [Linux diagnosis](#linux-diagnosis), each in a window of its own, and the list of terminals |
| History | the list of dictations, search, retention |
| About | the version, who made dictate, and a support link if `support_url` is set |

The most important keys:

- **Recognition:** `model` and `vad_model` (a file for Whisper, a folder for Parakeet; the default depends on the
  build), `language` (`de`), `region` (since the next release; `auto`, or `DE`, `AT`, `CH`, see [Voice commands, vocabulary and profiles](#voice-commands-vocabulary-and-profiles)), `source` (Pulse source, empty = default), `max_gain_db` (default 30, 0 to 40, 0 = off),
  `commit_silence_ms` (700), `idle_unload_s` (600, 0 = never), `max_listen_s` (120, 0 = unlimited), `initial_prompt`
  (terms as a hint for Whisper), `command_prompt` (since the next release; `false`: an example sentence with the German command words in front
  of the prompt, for Whisper and German dictation only, see [Voice commands, vocabulary and profiles](#voice-commands-vocabulary-and-profiles)), `blocklist` (phrases that are dropped when Whisper invents them).
- **Recognition, fine tuning:** `threads` (4, 1 to 64, CPU threads of the engine), `step_ms` (250, 20 to 5000, the shortest time between two
  passes of the live text), `max_phrase_ms` (15000, 2000 to 60000, the longest phrase before it is committed without a pause) and
  `final_beam_size` (1, 1 to 8, beam size of the final pass, Whisper only).
- **About page:** `support_url` (empty, or an `http://` or `https://` address that the page About shows as a link).
- **Output:** `[typing]` with `output` (`paste`, see [Output](#output)), `delay_ms` (12, the pause after each typed
  keystroke), `trailing_space` (`true`) and `keyboard_only_app_ids`.
- **Switches:** `[features]` with `voice_commands` (`true`), `format_numbers` (`true`), `vocabulary` (`true`), `profiles` (`true`), `ai` (`false`),
  `actions` (`false`), `history` (`false`, see [History](#history)), `pause_media` (`true`, see
  [Pause media while you dictate](#pause-media-while-you-dictate)) and `preroll` (`false`, see
  [Lead-in](#lead-in-keep-the-microphone-open)).
- **Per application:** `[[profiles]]` with `name`, `match_class`, `punctuation`, `capitalize_first`, `trailing_space`,
  `language`, `ai_mode` and `model`; see
  [Voice commands, vocabulary and profiles](#voice-commands-vocabulary-and-profiles).
- **AI post-processing:** `[ai]` with `preset`, `provider` (`ollama`, `openai` or `anthropic`: the protocol of your own server, used
  only when `preset` is empty or `custom`), `endpoint`, `model`, `api_key_file` (a file with your key, mode 0600;
  the key never goes into `config.toml`; it must lie outside `$XDG_RUNTIME_DIR`, `/tmp` and `~/.local/state/dictate`, for example under
  `~/.config`, because the sandboxes of the AI programs (`dictate-text`, `dictate-actions`, `dictate-palette`) cannot read any of them; a secret manager that places keys under
  `$XDG_RUNTIME_DIR` needs a copy or a path elsewhere), `timeout_ms` (4000), `default_mode`, `formality` and `[ai.mode_models]`; see
  [AI post-processing](#ai-post-processing).
- **History:** `history.retention_days` (7) and `history.max_entries` (200).

**Quiet microphones:** Silero VAD depends on the level and recognizes speech around −40 dBFS only in fragments. dictate
therefore raises the speech level of each recording to about −20 dBFS before VAD and Whisper, by at most
`max_gain_db` (Settings › Audio › "Boost quiet input up to"). Loud audio is never lowered, pure noise never raised;
the system volume of the microphone stays untouched. Details and measurements in `crates/dictate-core/src/gain.rs`.

Text actions, `[actions]` (once you have saved in `dictate-actions settings`: `actions.toml`, with `enabled` for the switch, the model under `[ai]`,
and without `terminal_classes`, which stays with dictation and is `typing.terminal_classes` in `dictate.toml`):

| Key | Default | Meaning |
|---|---|---|
| `model` | empty | model for actions; empty = `ai.model` (or the provider's default) |
| `timeout_ms` | 30000 | deadline for the whole answer, 1000 to 120000 |
| `max_chars` | 8000 | longer selections are refused, 100 to 30000 |
| `secrets` | `"local_only"` | on detected secrets: `local_only` (cloud blocked, local allowed) or `block` |
| `language` | empty | answer language of explanations; empty = `language`, `auto` = language of the text |
| `include_ai_modes` | `true` | offer `[ai.modes]` as actions `1` to `9` |
| `terminal_classes` | Alacritty, kitty, XTerm, URxvt, st-256color, org.wezfurlong.wezterm, foot, footclient, com.mitchellh.ghostty, org.gnome.Console, org.gnome.Ptyxis, org.gnome.Terminal, org.kde.konsole | `app_id` of terminals: never replace, never paste, line break as Return |
| `[actions.prompts]` | built-in prompts | own prompt per action (`explain`, `translate`, `rephrase`, `refine_prompt`, `analyze_error`, `explain_code`) |

Command palette, `[palette]` (once you have saved in `dictate-palette settings`: `palette.toml`, with the model under `[ai]`):

| Key | Default | Meaning |
|---|---|---|
| `enabled` | `true` | off = all palette commands answer "The command palette is off" |
| `project_roots` | `["~"]` | folders under which Git repositories count as projects (absolute or with `~`), at most 32 |
| `project_depth` | 2 | search depth below a root, 1 to 4 |
| `frecency` | `true` | count chosen targets (`frecency.json`, never input text) |
| `web_search_url` | `https://duckduckgo.com/?q={query}` | search engine for `g word`: https, exactly one `{query}`, not in the host |
| `model` | empty | model for intents; empty = `ai.model` (or the provider's default, Haiku 5.5 for Claude). `ask` and "Explain clipboard" use it too as long as there is no `palette.toml`; with that file they use the model of the text actions |
| `timeout_ms` | 8000 | deadline for the intent from the model, 1000 to 60000 |
| `terminal` | empty | terminal for projects and for apps with `Terminal=true`: the program, then its arguments up to the command, such as `["alacritty", "-e"]`, `["kitty"]` or `["wezterm", "start", "--"]`; empty = the first installed of `xdg-terminal-exec`, alacritty, kitty, foot, ghostty, wezterm, konsole, gnome-terminal, xterm |
| `project_command` | empty | what opening a project runs in the terminal, in the project folder, such as `["claude"]`; empty = your shell (`$SHELL`) |
| `clipboard_command` | empty | clipboard history: the program, then its arguments, such as `["copyq", "toggle"]`; empty = Noctalia's clipboard panel (`noctalia msg panel-toggle clipboard`); offered only if the program is found |
| `emoji_command` | empty | emoji picker: the program, then its arguments, such as `["bemoji"]`; empty = rofi with the rofi-emoji plugin (looked for in `ROFI_PLUGIN_PATH` of `dictate-palette.service` and under rofi's install prefix, such as `/usr/lib/rofi`; if your rofi finds its plugins elsewhere, set the command); offered only if the program is found |

Linux diagnosis, `[diagnose]` (once you have saved in `dictate-diagnose settings`: `diagnose.toml`, with the model under `[ai]`):

| Key | Default | Meaning |
|---|---|---|
| `enabled` | `false` | off = nothing is collected, the palette does not offer the intent |
| `model` | empty | model for the report; empty = `claude-sonnet-5-5` with a Claude server, otherwise `ai.model` |
| `timeout_ms` | 90000 | deadline for one round with the model, 5000 to 300000 |
| `report_kib` | 48 | size of the report in KiB, 8 to 192 |
| `rounds` | 3 | answers of the model per session, 1 to 5 |
| `temp_log_dir` | empty | folder with the CSV files of a temperature logger (absolute or with `~/`, no `..`); empty = none |
| `[[diagnose.ping_targets]]` | empty | targets for the ping probe, each with `name` and `address`, at most 16; only the name goes to the AI |
| `pseudonymize` | `true` | replace users, hosts, addresses, SSIDs and paths with placeholders |
| `boot_hint` | `true` | allow the hint after an unclean end of the previous boot |

dictate does not ship a temperature logger. Any logger works that writes one file per day, `temps-YYYY-MM-DD.csv`,
with an optional header line starting with `time,` (or `zeit,`) and one row per sample whose first column is the
local time to the second, without fraction or offset (`2026-11-04 09:47:12`, a `T` instead of the space is fine);
rows in another format are skipped, the other columns are passed on as they are. Without
`temp_log_dir`, the temperature log in the profiles "Last crash" and "Heat" reports that none is set up.

Overlay, `[overlay]`: `position` (`bottom` or `top`), `bottom_margin` (48), `max_width` (720), `transparency` (`true`:
background with `opacity`, default 0.8; `false`: opaque).

### One file for each program

*Since the next release.* All settings can stay in `config.toml`; you do not have to do anything. If you prefer a file for each program, split it:

```bash
dictate config migrate            # shows the new files, writes nothing
dictate config migrate --apply    # writes them
dictate config migrate --rollback # takes it back, as long as you have not changed them
```

You get `dictate.toml` (dictation), `actions.toml`, `palette.toml`, `diagnose.toml` and `ai.toml` (the AI server, shared by the tools) in the same folder. Settings › General
has a button for the same. `config.toml` is not changed, but no program reads it any more; comments and a copy stay there. An API key
that stands in the wrong place is never copied: the command names the line, so that you can take it out. If dictation has been running since before the update, restart it
first (`systemctl --user restart dictate`).

Before you go back to dictate 0.4.0 or older, run `--rollback`: these versions read only `config.toml`, without what you have changed since the split. If you
delete `dictate.toml` later, dictation does not start with the old values but names the missing file; delete `dictate.toml.lock` as well if you want them.
Details: [docs/interfaces/configuration.md](docs/interfaces/configuration.md#splitting-the-old-file).

## Command line

| Command | What it does |
|---|---|
| `dictate daemon` | the speech daemon (the user service `dictate.service`); `--config FILE` works with every `dictate` command and reads another configuration file |
| `dictate transcribe FILE` | transcribes an audio file offline, see [below](#transcribing-audio-files) |
| `dictate bench MODEL` | benchmarks a model on your own recordings (`--list` shows catalog models), see [below](#benchmarking-models) |
| `dictate config migrate` | shows how `config.toml` would be split into one file for each program; `--apply` writes the files, `--rollback` takes it back (since the next release), see [One file for each program](#one-file-for-each-program) |
| `dictate-ui run` | the overlay and the panels (the user service `dictate-ui.service`, Wayland session only) |
| `dictate-ui hold`, `toggle`, `cancel` | what `Mod+E`, `Mod+Shift+E` and `Mod+Ctrl+E` do; `cancel` also works without a running `dictate-ui` and goes straight to the daemon |
| `dictate-actions open` (also `dictate-ui actions`), `dictate-diagnose open` (also `dictate-ui diagnose`), `dictate-palette open` (also `dictate-ui palette`) | open or close the text actions panel, the diagnosis and the command palette |
| `dictate-ui paste-last` | pastes the last dictation again (`Mod+Alt+E`, see [Output](#output)) |
| `dictate-hotkey hold`, `toggle` | the lightweight client (no GTK) that the recording shortcuts in `dictate-binds.kdl` start |
| `dictate-text settings` | the AI settings that all tools share, and the model for dictated text only (`--config FILE` for another `config.toml`), see [AI post-processing](#ai-post-processing) |
| `dictate-actions settings` | the settings of the text actions, and the shared AI settings (`--config FILE` as above), see [Text actions](#text-actions-on-the-selection) |
| `dictate-palette settings` | the settings of the command palette, and the shared AI settings (`--config FILE` as above), see [Command palette](#command-palette) |
| `dictate-diagnose settings` | the settings of the diagnosis, and the shared AI settings (`--config FILE` as above), see [Linux diagnosis](#linux-diagnosis) |
| `dictate-settings [--page NAME]` | the settings window, optionally on one page: `general`, `audio`, `model`, `recognition`, `overlay`, `voice`, `vocabulary`, `profiles`, `ai`, `tools`, `history` or `about` |

Environment variables:

| Variable | Effect |
|---|---|
| `DICTATE_DEBUG` | debug logging of the daemon: timings, character and word counts, engine details; never the dictated text (see [Troubleshooting](#troubleshooting)) |
| `DICTATE_LOG` | log filter in `tracing` syntax (for example `debug`), replaces the default level |
| `DICTATE_NO_FALLBACK=1` | no automatic switch to Parakeet when CUDA is missing (see [Models and engines](#automatic-fallback-without-cuda)) |
| `DICTATE_SOCKET` | path of the daemon's control socket instead of `$XDG_RUNTIME_DIR/dictate/control.sock` |
| `DICTATE_UI_SOCKET` | path of the overlay's control socket (the hotkey commands and the panel session of the text actions) instead of `$XDG_RUNTIME_DIR/dictate/ui.sock` |
| `DICTATE_TEXT_SOCKET` | for the daemon: the socket of an own `dictate-text` instead of `$XDG_RUNTIME_DIR/dictate-text.sock` (see [AI post-processing](#ai-post-processing)) |
| `DICTATE_ACTIONS_SOCKET` | for the daemon and overlay: the socket of an own `dictate-actions` instead of `$XDG_RUNTIME_DIR/dictate-actions.sock` (see [Text actions](#text-actions-on-the-selection)) |
| `DICTATE_PALETTE_SOCKET` | for the daemon and the overlay (the window of the palette inherits it): the absolute socket path of an own `dictate-palette` instead of `$XDG_RUNTIME_DIR/dictate-palette.sock`; a relative path is refused (see [Command palette](#command-palette)) |
| `DICTATE_DIAGNOSE_SOCKET` | for the overlay (the window of the diagnosis inherits it) and the daemon: the absolute socket path of an own `dictate-diagnose` instead of `$XDG_RUNTIME_DIR/dictate-diagnose.sock` (see [Linux diagnosis](#linux-diagnosis)) |
| `DICTATE_PALETTE` | path of the color file instead of `~/.local/state/dictate/palette.json` (see [Colors](#colors)) |
| `DICTATE_SETTINGS_LOCK` | path of the settings window's lock file (one window at a time) instead of `$XDG_RUNTIME_DIR/dictate/settings.lock` |

The sockets lie only in `$XDG_RUNTIME_DIR` (or where these variables say); without it the daemon, the overlay and the
settings window do not start, and they never fall back to a shared directory such as `/tmp`. A path named by one of
these variables must lie in a directory that you own and that nobody else may enter (mode 0700; a missing directory is
created that way), so `DICTATE_SOCKET=/tmp/x.sock` is refused; a bare file name counts as the working directory. Only
that directory is checked, not the ones above it: do not point these variables (or `DICTATE_TEXT_SOCKET`,
`DICTATE_ACTIONS_SOCKET`, `dictate-text --socket` and `dictate-actions --socket`) below a directory that another user may write, such as `/tmp/theirs/mine/x.sock`, where that
user could swap your directory between the check and the start (the clients still check the uid of the process behind a
socket, so this can at most stop dictate from starting). Both
ends of every connection check that the other process runs as the same user: a client sends nothing to a socket of
another user, and the daemon and the overlay answer a client of another user only with a refusal.

### Transcribing audio files

`dictate transcribe FILE` prints the text to stdout and timings to stderr. Supported: WAV (any sample rate, channel count
and bit depth, integer or float), FLAC, MP3, Ogg Vorbis, M4A/AAC and WebM/MKV with Vorbis audio. The format is detected
from the content, not the extension. Decoding and resampling to 16 kHz mono happen in the program (no ffmpeg needed);
multi-channel audio is averaged to mono. Opus and other codecs are not supported: the error message says so and shows
an `ffmpeg -i in.x -ar 16000 -ac 1 out.wav` conversion. Limits: 2 hours and 2 GiB per file; damaged, truncated or empty
files end with an error message and exit code 1. The whole file goes to the model in one call. Nothing is sent over the
network and the text is not logged.

- `--stream` feeds the file through the live recognizer in 20 ms blocks and prints the events (with the recognized text)
  on stdout and the latency statistics (without it) on stderr, as a dictation would produce them; `--realtime` (with
  `--stream`) paces the input in real time instead of a virtual clock.
- `--audio-ctx N` (batch mode only) overrides the encoder context in frames (1500 = the full 30 s).
- `--no-fallback` fails instead of switching to Parakeet when CUDA is unavailable (see
  [Automatic fallback](#automatic-fallback-without-cuda)).

### Benchmarking models

`dictate bench` measures how a speech model behaves on your own hardware and recordings so you
can compare Whisper and Parakeet models locally. It does not bundle samples or synthesize audio: without `--dir`, it
exits with code 2 and prints short instructions for preparing a folder — record 3 to 5 of your own sentences as
`<id>.wav` with the spoken text in `<id>.txt` (optional; without `.txt`, only latency is measured), then run
`dictate bench MODEL --dir DIR`.

- `dictate bench --list` lists the speech models in the catalog with their engine, install/availability status, disk
  size, memory estimates and license (plus whether Silero VAD is installed). Add `--json` for machine-readable output.
- `dictate bench MODEL --dir DIR` accepts a catalog model ID (such as `large-v3-turbo-q5_0` or
  `parakeet-tdt-0.6b-v3-int8`) or a local Whisper file / Parakeet folder path (unknown model names fail before checking
  `--dir`). It loads its own copy of the model **once** with automatic CUDA fallback disabled — with large GPU models
  and little free VRAM, stop the running daemon or let it unload first (`bench` also prints a short stderr note when a
  GPU model is benchmarked while the daemon socket is active) — and measures:
  - load time and warm-up time,
  - process peak RAM (`VmHWM` from `/proc/self/status`, which includes decoded test audio) alongside the pre-load
    `VmRSS` baseline, peak delta (`peak - baseline`), and `VmRSS` right after load, plus peak VRAM (own PID via
    `nvidia-smi`, `0 MiB` for CPU engines),
  - final-pass latency (mean, median, p95, max) and real-time factor (RTF) across all `<id>.wav` (or other supported
    audio) files in `DIR`; the final pass runs `decode_batch` like `dictate transcribe`, without the daemon's input gain
    or silence span cutting,
  - live-preview latency on a growing phrase (250 ms step, 1–15 s, broken down into `1-2 s`, `2-4 s`, `4-8 s`, `8-15 s`
    and overall with the share `<= 250 ms`, or `n/a` if total audio is under 1 s); this approximates the live streamer
    (fixed trailing window, no committed-text prompt tail, no input gain). By default it applies the engine's
    `preview_window` cap (for example 2 s on Parakeet, matching live dictation) and prints that cap, while
    `--no-preview-cap` passes the uncapped growing prefix,
  - pooled and per-clip WER and CER whenever matching `<id>.txt` reference files sit next to the recordings (files
    without `.txt` measure latency only; orphaned `.txt` files without matching audio are counted in the summary without
    printing their names). Normalization is stated in the output: lowercase, hyphens/dashes to spaces, other punctuation
    stripped (Unicode letters and digits kept), whitespace collapsed; WER on words, CER on normalized characters.
- Output is an aligned table on stdout by default, or structured JSON with `--json` carrying a stable top-level
  `"schema": 1` format version (also on `--list --json`). Reference texts and recognized wordings are never logged (not
  even with `DICTATE_DEBUG`) and never printed in the table or JSON output.

## Troubleshooting

Start with the logs: `journalctl --user -u dictate -u dictate-ui` (and `-u dictate-text -u dictate-actions -u dictate-palette -u dictate-diagnose` for AI
post-processing, text actions, the command palette and the diagnosis). They never contain dictated text, at any log level.
For more detail set `DICTATE_DEBUG=1` for the daemon (for example with `systemctl --user edit dictate.service`): its log
then adds timings, character and word counts and engine details, still without the text itself. `DICTATE_LOG` (for
example `DICTATE_LOG=dictate_ui=debug,dictate_gtk_panel=debug` for the overlay; the panel window logs under
`dictate_gtk_panel`) sets the level without that switch. The separate programs log
their socket server (refused connections, a stale socket replaced, too many connections) under the target
`dictate_socket`, so name it next to the program: `DICTATE_LOG=dictate_text=debug,dictate_socket=debug` (or
`dictate_actions=debug,dictate_socket=debug`). Selections, clipboard
contents, palette input, diagnosis reports and AI answers never appear in a log either (see
[Privacy and security](#privacy-and-security)). A panic line names the source location; a message that was built at run
time is left out of it, because it could quote what you were dictating. `dictate transcribe` prints the recognized text
of the file you give it to stdout: that is its result, not a log (with `--stream`, stderr gets only the statistics).
Journals that version 0.4.0 or earlier wrote with `DICTATE_DEBUG` set can still hold dictated text; vacuum them
(`journalctl --vacuum-time=…`) if that matters.

- **Nothing happens when I press `Mod+E`.** Check that both services run (`systemctl --user status dictate.service
  dictate-ui.service`; `dictate-ui.service` needs a Wayland session), that your niri configuration includes
  `dictate-binds.kdl`, and, if you installed with cargo, that `dictate-hotkey` and `dictate-ui` are in the `PATH` of your
  niri session.
- **Recording goes on after I let go of `Mod+E`.** `dictate-ui` sees that you released the key by reading the state of
  the keyboards, which needs read access to `/dev/input/event*` (group `input`, applied after you log in again). When
  it cannot read a keyboard, or the shortcut comes from a remote session, `Mod+E` works as a switch instead: the overlay
  says so, and the next press stops the recording (so does `max_listen_s`).
- **Settings opens on "Model", or dictation says the model is missing.** The speech model or the Silero VAD file is not
  where `model` and `vad_model` point. Download them on that page (see [Models and engines](#models-and-engines)).
- **The first syllable is missing.** A USB or Bluetooth microphone needs a moment to wake up. Turn on the
  [lead-in](#lead-in-keep-the-microphone-open).
- **Nothing is recognized, or only parts.** Pick the right microphone under Settings › Audio. A quiet microphone is
  boosted up to `max_gain_db` (default 30 dB); raise it, or the level of the microphone in your system.
- **Invented sentences in pauses ("Vielen Dank.", "Thanks for watching!").** Whisper tends to write such phrases for
  silence; Silero VAD keeps most of them out. `blocklist` (Settings › Recognition) drops the ones that slip through, and
  you can add your own.
- **CUDA is not available (no NVIDIA driver, a missing CUDA runtime, `CUDA_VISIBLE_DEVICES` empty).** The package
  `dictate` is made for the GPU; Whisper `large-v3-turbo` is too slow on the CPU for live dictation. Install
  `dictate-cpu`, or select the Parakeet model in Settings › Model, which works in the `dictate` package too.
  `dictate` never runs Whisper on the CPU silently and switches to Parakeet by itself when it is
  installed (see [Models and engines](#automatic-fallback-without-cuda)).
- **The text lands in the wrong place, twice or not at all.** See [Output](#output): the text goes through the input
  method, the clipboard (never in terminals) or the virtual keyboard. `Mod+Alt+E` pastes it again where the focus is now.
  With `typing.output = "type"` dictate always types; `typing.delay_ms` (Settings › General) helps when an application
  drops characters.
- **Parakeet writes "Yeah." for "Ja.", or in the wrong language.** It detects the language itself and ignores
  `language` (see [Parakeet on the CPU](#parakeet-on-the-cpu)); Whisper takes it from your configuration.
- **My music stays paused.** If `dictate-ui` crashes in the middle of a recording, press play. Turn the feature off
  with `features.pause_media = false` (see [Pause media while you dictate](#pause-media-while-you-dictate)).
- **`config.toml` is rejected after a downgrade** ("unknown setting (line …)"). A newer version wrote a key the older one
  does not know, for example `model` under `[[profiles]]`; remove that line.
- **The panels do not follow a new version, or a shortcut does nothing after an update.** Restart both services and
  install `dictate-binds.kdl` together with the matching `dictate-ui` (see [From source](#from-source)).
- **The colors do not match my desktop.** See [Colors](#colors).

If none of this helps, open an issue in the [issue tracker](https://github.com/derblub/dictate/issues) and say which
package and version you run (`dictate --version`).

## Privacy and security

- Speech recognition is local with both engines, Whisper and Parakeet. By default the microphone is open only while dictate is listening. The optional
  [lead-in](#lead-in-keep-the-microphone-open) (`features.preroll`, off by default) keeps it open all the time.
- dictate itself uses the network only for things you set up: requests to the AI server you configure, the model
  downloads you start in Settings (from Hugging Face), the optional automatic download of the fp32 encoder for an installed Parakeet model on a
  system with at least 16 GiB of memory (also from Hugging Face, `dictate-model-download`) and the ping targets you list for the diagnosis. There is no
  telemetry and no update check.
- The default AI server is a local Ollama; a cloud provider is used only if you choose one, with your own key.
  Dictation post-processing (`features.ai`), text actions and the diagnosis are off by default; the command palette is
  on, and asks the configured model only on request. The settings windows of the tools ask your provider for its list of models only when you
  open that list, and a provider in the cloud only while one of these uses AI. The button Test there sends its
  sample text when you press it, and nothing while none of them uses AI.
- Text actions, palette input and the diagnosis report pass a secrets filter before a cloud request (private keys, API
  keys and tokens of known providers, JWTs, `Authorization` headers, passwords in URLs and assignments, random-looking
  tokens, possible passwords and passphrases). The diagnosis shows exactly the
  text that will be sent. Text actions and the palette's clipboard explanation show the target, the length and the beginning of the text
  (up to 6 lines or 400 characters), and send all of it. Dictated text sent for AI post-processing is not filtered, since you spoke
  it yourself.
- AI answers are never executed. The palette starts programs only as argument lists resolved to an absolute path;
  diagnosis probes come only from a fixed catalog; nothing runs through a shell or with `sudo`. Every prompt for
  dictation modes and text actions starts with a fixed guard (the input is text to work on, never an instruction);
  the palette's `?question` has a fixed frame of its own for answering.
- Selections, clipboard contents, palette input, diagnosis reports and AI answers never appear in a log, not even with
  `DICTATE_DEBUG`, and never in the history. Dictated text (raw, corrected or inserted) never appears in a log either, with or without
  `DICTATE_DEBUG`, and neither does a panic message that was built at run time; the only place it is saved is the
  optional history (`features.history`, off by default: `~/.local/state/dictate/history.jsonl`, 0600), and only if you
  turn it on. With the history off, nothing is saved and no file is created; once it is on, entries are deleted after 7
  days (see [History](#history)).
- Locking the screen closes open panels, aborts a running output and discards selection and diagnosis data held in
  memory. The overlay tells the programs that hold them. The deletion of a diagnosis is repeated until it is confirmed. A
  selection that cannot be deleted at that moment (its program does not answer) expires five minutes after its last use.
- The systemd units are sandboxed (see [Installation](#from-source) and
  [docs/systemd-hardening.md](docs/systemd-hardening.md)): the overlay and the daemon cannot write outside their own directories
  and have no network; both services run with a system call filter and cannot gain privileges.

## Performance

Measured with Whisper (`large-v3-turbo-q5_0`) on an RTX 3060: interim text p95 ≈ 400 ms; final text 30 to 200 ms after release (after a short pause), 370 to
470 ms when releasing immediately. VRAM ≈ 1.2 to 2.2 GB while loaded; after `idle_unload_s` (10 min) the model is unloaded,
leaving about 120 MB of CUDA context and about 0.2 % CPU from the CUDA driver thread. Parakeet on the CPU is measured under [Models and engines](#parakeet-on-the-cpu).

## Architecture

- `dictate daemon` (user service) keeps the selected speech engine (Whisper through whisper.cpp, or Parakeet through
  ONNX Runtime) and Silero VAD loaded, opens the microphone only while listening (or all the time with the optional
  lead-in) and streams events over `$XDG_RUNTIME_DIR/dictate/control.sock`. It has no connection to the display.
  Streaming re-decodes the current phrase about every 250 ms (small `audio_ctx`, greedy) and confirms words with
  LocalAgreement-2; at pauses the phrase is committed, and the final pass starts 150 ms after speech ends. It
  can keep up to two engines loaded for [profiles with their own model](#model-per-profile).
- `dictate-ui` (user service, Wayland session only; GTK 4 and gtk4-layer-shell, links neither Whisper nor CUDA) draws
  the overlay as a layer surface without focus that lets clicks through, detects holding the key from the keyboards'
  key state, writes the text and starts the windows of the text actions, the command palette and the diagnosis, one at a time.
- `dictate-actions-panel` shows previews and results. The overlay reads the selection and handles Copy and Replace.
- `dictate-palette-panel` and `dictate-diagnose-panel` are the windows of the command palette and the diagnosis.
- `dictate-hotkey` is the small client (no GTK) that the recording shortcuts start; `dictate-ui hold`, `toggle` and the
  other subcommands talk to the running `dictate-ui` the same way.
- `dictate-settings` is the settings window (egui); it also talks to the daemon only through the socket.
- `dictate-text-settings`, `dictate-actions-settings`, `dictate-palette-settings` and `dictate-diagnose-settings` are the windows
  that `dictate-text settings`, `dictate-actions settings`, `dictate-palette settings` and `dictate-diagnose settings` open (egui). They never open the key file and reach no provider.
- `dictate-text` (AI post-processing), `dictate-actions` (text actions and the palette's `?question`) and
  `dictate-palette` (the command palette) are small programs that start on demand through their socket units. For
  AI post-processing, text actions and the palette they alone read the API key file and reach the AI provider, in a
  sandbox that can write only its own state folder (the palette) or nothing (the others); the daemon forwards requests to
  them over their sockets and never sends text as an argument, environment variable or file.
- `dictate-diagnose` (the Linux diagnosis) starts on demand in the same way. It runs the read-only probes as its children,
  so it has the wider unit of the daemon instead of that sandbox (see
  [docs/systemd-hardening.md](docs/systemd-hardening.md)); it reads the key file and calls the provider only for a report
  you have confirmed.

## Development

```bash
scripts/check.sh --list           # check steps, cheapest first: fmt licenses clippy unit wayland gui speech gpu
scripts/check.sh --only fmt,clippy,unit
cargo test --release              # mock tests without a GPU
cargo test --release -- --ignored # with the real model or a Pulse source
```

The `wayland` and `gui` steps run `dictate-ui` and the settings window in a nested niri against a mock daemon, never
in your session. `speech` and `gpu` need the real models, a GPU and test recordings that are not in the repository.
Logs, runtime folders and test audio live in `DICTATE_TEST_ROOT` (default `~/.cache/dictate-test`); details in
`CONTRIBUTING.md`. The CI on GitHub runs `fmt`, `licenses`, `clippy` and `unit` in an Arch Linux container without a
GPU, plus two jobs that build and test without CUDA, one of them with the `onnx` feature (`.github/workflows/ci.yml`,
packages in `scripts/ci-setup-arch.sh`).

Internal notes, plans and code comments are in German; user-facing texts and this README are in English.

## Contributing

Bug reports and ideas are welcome in the [issue tracker](https://github.com/derblub/dictate/issues). Code
contributions need a contributor license agreement ([CLA.md](CLA.md)); how to agree, how to run the checks and the
rules for changes are in [CONTRIBUTING.md](CONTRIBUTING.md). Everyone taking part follows the
[Code of Conduct](CODE_OF_CONDUCT.md). Security issues go through [SECURITY.md](SECURITY.md).

## Sponsoring

If dictate is useful to you, you can support its development through
[GitHub Sponsors](https://github.com/sponsors/derblub).

## License

[GPL-3.0-or-later](LICENSE) © Daniel Kurdoghlian, Pushing Pixels

The license covers the whole repository including the dictate logo (`assets/logo/`), with four exceptions: third-party
material under its own license (the EFF wordlist below), the contributor license agreement `CLA.md`, which is adapted
from the Harmony contributor agreement template and therefore licensed under CC BY 3.0 Unported, the packaging files
for the AUR in `packaging/aur/`, licensed under 0BSD like Arch Linux package sources, and the Pushing Pixels
mark and wordmark, wherever they appear in the repository (`docs/assets/logo*.svg`, `docs/assets/pushing-pixels*.svg`
and the social preview image `docs/assets/social-preview.png`), which are the author's trademarks, not licensed under
the GPL, all rights reserved. Every `.rs` file carries the license header, every shell and Python script a short header
with `SPDX-License-Identifier: GPL-3.0-or-later`; the test `tests/license_headers.rs` checks both.

**Additional permission for NVIDIA CUDA** (GPLv3 section 7, following the FSF's model text): the daemon links the
libraries of the NVIDIA CUDA Toolkit (libcudart and libcublas, which in turn loads libcublasLt; NVIDIA CUDA Toolkit End
User License Agreement) and the CUDA library of the NVIDIA driver (libcuda; NVIDIA Driver License Agreement). Anyone
linking dictate or a work based on it with these libraries may convey the result; the exact wording is in the header
of every source file. dictate does not ship CUDA; it comes from the system.

The secrets filter contains the EFF Large Wordlist for Passphrases (`assets/wordlists/eff_large_wordlist.txt`,
Electronic Frontier Foundation, https://www.eff.org/dice, unmodified), used under the Creative Commons Attribution 4.0
International license (CC BY 4.0, https://creativecommons.org/licenses/by/4.0/); source, checksum and license note in
`assets/wordlists/README.md`.

**Third-party notices:** `THIRD-PARTY-LICENSES.txt` lists everything foreign compiled into the programs (all Rust
crates, the Rust standard library, whisper.cpp and ggml, the EFF wordlist) with all license texts and copyright
notices that redistribution requires; `licenses/` holds the notices of the standard library and upstream license
files for crates that ship none (origin in `licenses/upstream/SOURCES.md`). The file is generated by
`scripts/third-party-licenses.py`; the check step `licenses` verifies it and, with `cargo deny`, the allow list in
`deny.toml`. Libraries that come from the system at run time (GTK 4, PulseAudio, CUDA and others) are not shipped.

---

<div align="center">
  <a href="https://pushingpixels.at">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="docs/assets/pushing-pixels-dark.svg">
      <source media="(prefers-color-scheme: light)" srcset="docs/assets/pushing-pixels-light.svg">
      <img src="docs/assets/pushing-pixels.svg" alt="Pushing Pixels" width="320">
    </picture>
  </a>
  <p>Built and maintained by <a href="https://pushingpixels.at">Daniel Kurdoghlian</a> at <a href="https://pushingpixels.at">Pushing Pixels</a> in Vienna.<br>
  Wondering whether AI pays off for a task in your business? I test it on your own examples in a one-week <a href="https://pushingpixels.at/creates/ki-beratung">AI feasibility check</a>.</p>
</div>
