# Bauen, Prüfen und Testisolation

Aus der früheren `CLAUDE.md` (Abschnitte „Bauen und installieren“, „Arbeitsweise mit Agenten“ und die Fallen zu Tests,
Bau und Hitze), unverändert verschoben.

## Bauen und installieren

```bash
scripts/check.sh --list        # Prüfschritte: fmt xref deps recorder licenses clippy unit startup wayland gui speech gpu (billig zuerst)
scripts/check.sh --only fmt,clippy,unit   # nur betroffene Schritte; ohne --only alles, Abbruch beim ersten Fehler
cargo build --release          # Toolchain 1.95.0 über rust-toolchain.toml (eframe 0.37); Default-Toolchain 1.91 bleibt
scripts/install.sh             # (--cpu, --cuda --onnx; --dry-run zeigt die Befehle) installiert alle sechzehn Programme nach ~/.cargo/bin
sudo systemctl --user -M blub@.host restart dictate dictate-ui   # aus einer Claude-Shell geht systemctl --user nur so
```

`niri/dictate-binds.kdl` kommt über chezmoi nach `~/.config/niri/` (nur mit Daniels Zustimmung, nur zusammen mit
passenden Binaries: Fensterregeln „dictate: leaving“ und Ecken von `dictate-settings` gehören zum Code). Prüfen ohne die echte
Sitzung: `niri validate -c niri/dictate-binds.kdl`.
In zsh Befehle mit Umgebungsvariablen nicht in einer Variable speichern (keine Wortaufteilung), sondern als Funktion.

**Testordner `DICTATE_TEST_ROOT`** (seit O7, `scripts/test-root.sh`, in Rust `tests/test_root/mod.rs`, Wächter
`tests/wayland/nested/src/guard.rs`): Logs, Sperre von `check.sh`, Laufzeitordner des verschachtelten niri (`wl-run/`)
und Testaudio liegen darunter. Vorgabe `${XDG_CACHE_HOME:-$HOME/.cache}/dictate-test`; nur absolut, ohne `.`/`..`,
Zeichen `A-Z a-z 0-9 . _ - /`, höchstens 55 Zeichen (Unix-Sockets der verschachtelten Sitzung). Auf dem Rechner des Autors gehören Logs
und Testaudio nach `/home/data/stt-test`: Daniel setzt die Variable in `~/.zshenv` (über chezmoi); Agenten setzen sie nicht in
Dotfiles, sondern im Befehl, etwa `DICTATE_TEST_ROOT=/home/data/stt-test scripts/check.sh --only fmt,clippy,unit`.
Zwei Ordner heißen zwei Sperren: ein Lauf ohne Variable sperrt einen Lauf mit Variable nicht (dann nie zwei
gleichzeitig starten, Hitze). `check.sh` nennt den Ordner in der ersten Zeile; ohne Aufnahmen im Ordner wird `speech`
übersprungen, `gpu` scheitert. Die Spikes unter `spikes/` prüfen noch den festen Ordner `/home/data/stt-test/wl-run`.

## Arbeitsweise mit Agenten

Ergänzt `~/.claude/CLAUDE.md`. **`scripts/check.sh` ist die einzige Prüfquelle** (Schritte und Logs im Kopf des
Skripts; Logs unter `$DICTATE_TEST_ROOT/logs/check/latest/`, auf dem Rechner des Autors `/home/data/stt-test/…`, im Terminal nur
Ergebnis und Zeit). Agenten lassen nur
die Schritte laufen, die ihre Änderung berührt; die volle Suite (ca. 25 min, gemessen 22.11.: unit 7–10, wayland 8–11, speech 4, gui 2, gpu 2) läuft einmal am Ende in der Hauptsitzung.

| Änderung | Schritte |
|---|---|
| Rust-Logik (Daemon, Pipeline, Protokoll, Aktionen) | `fmt,clippy,unit` |
| Pakete (`packaging/`, `scripts/aur-build.sh`, `scripts/release-source.sh`, `.github/workflows/release.yml`) oder ein neues Programm, eine neue Unit | `scripts/aur-build.sh` je betroffenem Rezept im Container ([release](release.md), Bau-Test der Rezepte); `unit` (Lizenzkopf) |
| Workspace, Kisten unter `crates/` oder Abhängigkeiten zwischen ihnen (`scripts/deps-policy.txt`, `scripts/check-deps.sh`) | `fmt,xref,deps,licenses,clippy,unit`; `deps` allein: `scripts/check.sh --only deps` oder `scripts/check-deps.sh --list` für die Regeln |
| Abhängigkeiten (`Cargo.toml`, `Cargo.lock`, Features) oder Toolchain; Drittlizenzen (`licenses/`, `deny.toml`) | vorher `scripts/third-party-licenses.py`, dann `fmt,licenses,clippy,unit` (bei `crates/dictate-settings`, `crates/dictate-egui-kit` oder egui/eframe dazu `gui` und `--bin dictate-settings`) |
| Einstellungsfenster (`crates/dictate-settings/src/gui/` und `crates/dictate-egui-kit/`: Seiten, Thema, Schrift, Beobachter, Logo) | `fmt,clippy,gui`, vor dem Einzeltest `cargo build --release --bin dictate` (das Fenster nutzt den benachbarten Prozess für Offline-Prüfung, Speichern und Migration), dann `cargo test --release --bin dictate-settings` (Kontrast, Schrift, `watch.rs`, Logo, Vorschau; `gui` baut nur und klickt) |
| Fenster der Werkzeuge (`crates/dictate-tool-window/`: Rahmen, KI-Seite, Lesen und Speichern; `crates/dictate-text-settings/`, `crates/dictate-actions-settings/`, `crates/dictate-palette-settings/`, `crates/dictate-diagnose-settings/`) | `fmt,deps,clippy,gui`, dazu `cargo test --release -p dictate-tool-window -p dictate-text -p dictate-actions-settings -p dictate-palette-settings -p dictate-diagnose-settings`; allein `tests/gui/text.sh target/release/dictate-text`, `tests/gui/actions.sh target/release/dictate-actions`, `tests/gui/palette.sh target/release/dictate-palette` und `tests/gui/diagnose.sh target/release/dictate-diagnose` (je gut 1 min, Host-Lock selbst nehmen); den Weg dorthin prüfen `tests/gui/ai.sh target/release/dictate-settings` (Seite AI) und der letzte Teil von `actions.sh`, `palette.sh` und `diagnose.sh` (Seite Tools) |
| Gemeinsame Teile von Overlay und Einstellungsfenster (`crates/dictate-gtk-kit/src/{wave,palette,fsutil}.rs`) | `fmt,clippy,gui,wayland`, dazu `--bin dictate-settings`, `-p dictate-ui`, `-p dictate-gtk-kit` |
| Teile der Panels (`crates/dictate-gtk-kit/src/{gate,markdown,panel}.rs`, Fenster `crates/dictate-gtk-panel/`) | `fmt,deps,clippy,unit,wayland` (gezielt: `cargo test --release -p dictate-gtk-kit -p dictate-gtk-panel -p dictate-ui`) |
| Konfigurationsdateien (`crates/dictate-config-files/`, `crates/dictate-tool-config/`, `dictate-config`) | `fmt,deps,clippy,unit,gui` (gezielt: `cargo test --release -p dictate-config-files -p dictate-config -p dictate-tool-config -p dictate-tool-window`, `--test config_files`, `--test config_migrate` (Aufteilen mit `dictate config migrate`, alte Dateien unter `tests/fixtures/config/`), `--test actions_config_agreement`, `--test palette_config_agreement`, `--test diagnose_config_agreement`) |
| Audio, Engine, Streaming, Pipeline-Text | `fmt,clippy,unit,speech` (`gpu` bei Engine/Streaming/Audio) |
| Diagnose (`crates/dictate-diagnose/`: Katalog, Proben, Filter, KI, Dienst, Socket) | `fmt,deps,clippy,unit` (gezielt: `cargo test --release -p dictate-diagnose`, `--test daemon_diagnose`, `--test diagnose_ai_http`, `--test diagnose_config_agreement`); beim Probenstarter dazu `tests/systemd/under-unit.py dictate-diagnose -- <daemon_diagnose-Binary>` |
| Fenster der Diagnose (`crates/dictate-diagnose-panel/`) und ihre Seite im Overlay (`diagnose.rs`, `boot_hint.rs`, `panel_link`) | `fmt,deps,clippy,unit,wayland` (gezielt: `cargo test --release -p dictate-diagnose-panel -p dictate-ui -p dictate-socket`) |
| Empfänger für Testdiktate vom Handy (`tests/speech/recorder_server.py`) | `recorder` |
| Android-Werkzeug `android/testrecorder/` (nicht in `check.sh` und CI: kein Android-SDK dort) | `./gradlew testDebugUnitTest lintDebug assembleDebug` unter dem Host-Lock (README dort); bei `gradlew` auch `unit` (Lizenzkopf-Ausnahme) |
| Download des fp32-Encoders (`crates/dictate-model-download/`, `crates/dictate-models/src/upgrade_status.rs`, `src/daemon/encoder.rs`) | `fmt,deps,clippy,unit`, dazu mit `--no-default-features --features onnx`: `cargo clippy --release --all-targets …` und `cargo test --release … -p dictate -p dictate-models -p dictate-model-download` (ohne `onnx` fehlt `encoder.rs`; CI-Job `onnx`) |
| Units (`systemd/*.service`) und alles, was `dictate-diagnose` oder `dictate-ui` als Kindprozess startet (Katalog der Diagnose, Kurzläufer der Palette) | `tests/systemd/probe.py dictate`, `tests/systemd/probe.py dictate-ui`, `tests/systemd/probe.py dictate-model-download`, `tests/systemd/restart_loop.py`, `tests/systemd/run_folder.py`, `tests/systemd/model_download.py` (vorher `cargo build -p dictate-model-download --no-default-features --features onnx`), `tests/systemd/programs.py` (je unter 1 min, lesend, nicht in `check.sh`: sie brauchen den User-Manager), `systemd-analyze --user security --offline=yes systemd/<unit>.service`; bei `dictate-ui.service` dazu `DICTATE_UI_UNDER_UNIT=1 tests/wayland/run.sh`, bei `dictate.service` die GPU-Tests über `tests/systemd/under-unit.py dictate -- <Test-Binary> --ignored …` |
| Independent startup (phase 1, block 14). Each tool service answers on its own socket. Each settings window opens alone. Then the real daemon and overlay connect with no tool service. Nested niri, fresh empty homes, private buses, fake logind and fake keys. No recording or model inference. | `startup` (tests/wayland/startup.sh) |
| Wayland-Oberfläche und Textausgabe (`crates/dictate-ui/`, `niri/dictate-binds.kdl`; die KDL auch `gui`, dort prüft `tests/gui/lib.sh` das Schweben von `dictate-settings`). `wayland` = `tests/wayland/run.sh` mit `output.sh`, `actions.sh`, `diagnose.sh` (Diagnose-Panel, Boot-Hinweis), `palette.sh` (Befehlspalette gegen Mock und Fake-Programme, P1–P27), `lock.sh`, `scope.sh` (die Unit des Repos in einem eigenen User-Manager, `unit.sh`; dort läuft auch der Absturz aus `actions.sh`, 26d: Scopes der Panels, Absturz, Sperre, Kürzel, Abmelden), `logout.sh` (P28, beendet das verschachtelte niri, darum zuletzt) | `fmt,clippy,unit,wayland` (gezielt statt `unit`: `cargo test --release -p dictate-ui` (Binary **und** Bibliothek, 2 s), bei `crates/dictate-ui/src/pal_*`/`cmdpal*` auch `--test palette_ui_mirror` (Hauptpaket, braucht beide Seiten); nur die Bibliothek ließ `sources_stay_apart` vier Commits lang rot) |

- Run `startup` locally under the host build lock. The remote build container denied execution of `sway`
  (exit 126, `Operation not permitted`) before it could create its IPC socket.
- **Testsatz:** `tests/speech/testset.tsv`, Aufnahmen des Users unter `$DICTATE_TEST_ROOT/audio/testset/<id>.wav`
  (nur er nimmt auf: `scripts/record-testset.sh` braucht ein Terminal). Schwellen und harte Prüfungen in
  `tests/speech/thresholds.tsv`, nur nach absichtlicher Änderung neu ableiten (Regel steht dort), nie zum Grünmachen.
  Ergebnis je Satz: `logs/check/latest/speech.tsv`. Stand 23.10.: `speech` grün (t11 behoben: Satzzeichen von Whisper
  vor einem Umbruchbefehl bleiben, siehe Kopf von `commands.rs`). 21.11.: t18 (Absatz) wackelt, Whisper ließ in 2 von 3
  Läufen einen Halbsatz aus (CER 0,104/0,094, max 0,09), der nächste Lauf 0,0; Schwelle nicht angefasst (`PLAN-wayland.md`
  6e, Abschluss).

- **Deutscher synthetischer Satz** (G5 von `PLAN-german-commands.md`, 6.3): `scripts/synth-german-testset.py` liest die
  gesprochenen Zeilen von `crates/dictate-finish/tests/german/set.tsv`, spricht sie mit lokalen Stimmen (Piper, Apptor; Namen
  und Lizenzen im Plan, M7) und legt `<id>.wav` samt `index.tsv` unter `$DICTATE_TEST_ROOT/audio/german/` ab (nicht im Repo;
  Aufruf im Kopf des Skripts, Python mit `onnxruntime`, `numpy`, `num2words`). `tests/speech_german.rs` spielt sie wie
  den Testsatz ab (Schritt `speech`, danach, nur wenn der Ordner da ist) und prüft je Zeile `marks` und `start`;
  bekannte, reproduzierbare Fehlschläge mit Ursache stehen in `tests/speech/german-known-misses.tsv` (nie zum Grünmachen
  ändern). Derselbe Test hat einen privaten Lauf (`private_set_over_pulse`, nur mit `DICTATE_PRIVATE_DIR` und
  `DICTATE_PRIVATE_OUT`): fremde oder private Aufnahmen werden an Ort und Stelle gelesen, Texte nur in die Ausgabedatei
  (Modus 0600), im Terminal nur Kennungen und Zeiten.
  **Zahlenblinde CER (G7):** `tests/speech_text/mod.rs` hat neben `char_errors` die Funktion `char_errors_blind`: jede Zahl (Ziffern,
  Zahlwörter, auch falsch geschriebene, Ordnungszahlen) ist ein Platzhalter, eine Telefonnummer mit anderer Gruppierung kostet nichts;
  die Zahlen messen die Zahl-Punkte. `speech_testset` und `speech_german` melden beide (Spalte `cer_blind` am Ende der TSV, `total_blind`),
  die Schwellen bleiben auf der einfachen CER. `DICTATE_SPEECH_PROMPT='…'` gibt Whisper in `speech_testset`, `speech_german` und
  `private_set_over_pulse` einen `initial_prompt` (nur zum Messen; Standard leer).

- **Wayland-Tests** nur im verschachtelten niri (`tests/wayland/nested/harness.sh`: kopfloses sway, eigener
  Laufzeitordner unter `$DICTATE_TEST_ROOT/wl-run`), nie gegen die echte Sitzung, nie `niri msg` an das echte niri,
  keine uinput-Geräte; `dictate-ui` liest den Tastenzustand dort aus einer Datei (`--fake-keys`). `crates/dictate-ui/src/keys.rs`
  darf Eingabegeräte nur mit `ioctl` (`EVIOCGKEY`, `EVIOCGBIT`) abfragen, nie lesen (Test im Modul). Der System-Bus ist
  in jedem Wayland-Test ein privater `dbus-daemon` im Laufzeitordner (`DBUS_SYSTEM_BUS_ADDRESS`, `XDG_SESSION_ID`
  entfernt; `run.sh` bricht ohne ihn ab), darauf ein falsches logind (`tests/wayland/fake-logind`) für
  `tests/wayland/lock.sh`; nie das echte logind. Klickziele im Panel kommen aus dem Debug-Log `panel: layout <id> …`.
- **GUI-Tests** (`tests/gui/`, Einstellungsfenster gegen `tests/gui/mock_daemon.py`) laufen ebenfalls im verschachtelten
  niri, gemeinsame Teile in `tests/gui/lib.sh`: Ausgabe 2600x1950 bei 1,625 (erst ab dieser Höhe öffnet niri das
  schwebende Fenster in voller Größe 1180x860; `gui_start` prüft Größe und Schweben, bevor geklickt wird), Belegung
  `us` (der Injektor drückt evdev-Codes an US-Positionen), eine Raste des Mausrads 40 Pixel. Klickziele seit W6
  Block B aus dem Lage-Log des Fensters (`crates/dictate-egui-kit/src/layout_log.rs`, nur mit `DICTATE_DEBUG`, das `gui_start` setzt;
  `gclick_id`, `gui_reveal`, `gui_spot` in `lib.sh`), nie feste Zahlen; ein neues Ziel braucht ein
  `layout_log::note` mit fester ID (nie aus Inhalten). Fixtures unter `tests/gui/fixtures/` (Schrift über
  `gtk-4.0/settings.ini`, nach Messpunkt M1 die einzige Quelle von GTK 4 unter niri; Palette dunkel/hell als
  `DICTATE_PALETTE`, `GUI_PALETTE=light`), nie Daniels Einstellungen. Ein Skript hält Harness, Mock und Fenster selbst
  (trap). Manuell: `tests/gui/shots.sh BINARY [PREFIX]` (alle Seiten), `tests/gui/interact.sh` (nicht in `check.sh`).

- **Exklusive Ressourcen:** je Testlauf ein eigener Laufzeitordner des verschachtelten niri (`wl-run/n.*`), eigene
  Sockets und Konfigurationen je Test-Daemon, Pulse-Nullsenken `dictate_e2e_*`/`dictate_check_*`; GPU- und
  Pulse-Schritte nie parallel. `check.sh` sperrt sich selbst (`logs/check/.lock`) und räumt auch bei Abbruch auf
  (Prozessgruppe, eigene Pulse-Module; das verschachtelte niri baut das Testskript per trap ab). Wer Teile von Hand
  startet, beendet sie selbst (`pactl unload-module`; ein abgebrochenes Testskript hinterlässt nichts, sonst
  „teardown left processes“).

## Fallen

- Jeder Worktree braucht sein eigenes cargo-target-Verzeichnis: Teilen sich mehrere eines, übernehmen sie gegenseitig ihre gleichnamigen Kisten, und die Ergebnisse stimmen nicht.
- CUDA-Erstbau dauert ~10 min, nie `cargo clean`. Keine CUDA-Einstellungen im Repo (seit O3): whisper.cpp baut mit
  `GGML_NATIVE` für die eingebaute GPU (auf dem Rechner des Autors 86, gemessen per CMake-Configure), nvcc über `PATH`/`CUDA_PATH` aus
  `/etc/profile.d/cuda.sh`. `build.rs` von whisper-rs-sys beobachtet `CMAKE_*`/`CUDA*` nicht: eine Änderung wirkt
  erst nach `cargo clean -p whisper-rs-sys` (nur mit Daniels Zustimmung, 10 min Bauzeit).
- Die echte niri-Sitzung, `dictate.service` und `dictate-ui.service` nur bewusst anfassen. Tests laufen im
  verschachtelten niri bzw. mit eigenem Socket (`DICTATE_SOCKET`), eigenen Sockets von `dictate-text` und
  `dictate-actions` (`DICTATE_TEXT_SOCKET`, `DICTATE_ACTIONS_SOCKET` oder eigenes `XDG_RUNTIME_DIR`; die Rust-Tests geben
  sie dem Daemon über `daemon::run_with_tools`, Textaktionen mit `Harness::start_actions`) und eigener Config
  (`--config`). Prozesse nur per PID
  beenden, nie `pkill -f`.

- Mehrere Agents im selben Repo: nur eigene Pfade stagen, nie `git add -A`. Keine Attributionszeilen in Commits.
- Große Logs nach `$DICTATE_TEST_ROOT/logs/`, Testaudio unter `$DICTATE_TEST_ROOT/audio/` (von Tests benutzt; auf
  dem Rechner des Autors `/home/data/stt-test`).
- **Hitze**: Builds mit `CARGO_BUILD_JOBS=4`, nie zwei cargo-Läufe parallel, gezielte Testfilter, ganze Suite einmal am
  Ende. GUI-Tests nur gegen den Mock im verschachtelten niri (`tests/gui/lib.sh`, `MOCK_CLOUD=1` für Cloud-Hinweise),
  Screenshots per `tests/gui/shots.sh`; sway, niri und Mock enden mit dem Skript, nichts darf weiterlaufen.
