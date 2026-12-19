# dictate

Lokales Live-Diktat für niri (Wayland) mit Overlay `dictate-ui` und Einstellungsfenster `dictate-settings`, entwickelt
auf dem Rechner des Autors (Arch, RTX 3060), auf dem auch die Agenten laufen. Antworten an Daniel auf Deutsch, interne
Doku deutsch, sichtbare Texte des Tools und `README.md` nur Englisch.

## Harte Regeln

- **Testisolation:** Wayland- und GUI-Tests nur im verschachtelten niri, nie gegen die echte Sitzung, nie `niri msg`
  an das echte niri, keine uinput-Geräte. System- und Session-Bus privat, logind gefälscht, echte Pulse-Tests nur gegen den
  privaten Server, Proben nur gegen Fakes, Test-Daemons mit eigenem `DICTATE_SOCKET` und `--config`. Echte Sitzung und Dienste `dictate`,
  `dictate-ui` nur bewusst anfassen; Prozesse nur per PID beenden, nie `pkill -f`.
- **Keine Inhalte loggen** (auch nicht mit `DICTATE_DEBUG`): Diktat, Markierung, Zwischenablage, Palette,
  Diagnose-Bericht, Probenausgaben, Antworten, Audio; nie in `history.rs`. Textaktionen lesen nur PRIMARY, nie
  CLIPBOARD (Ausnahmen in [privacy-ai-diagnose](docs/agents/privacy-ai-diagnose.md)), und senden nie ohne Vorschau.
- **Keine Shell, keine freien Befehle:** nur argv, nie `sh -c`, nie `sudo`; der Katalog der Diagnose ist die einzige
  Schranke, ändernde Aktionen gibt es nicht. Docker nur über den lokalen Socket mit eigenem leerem `DOCKER_CONFIG`.
- **Netz:** alle Aufrufe über `dictate-net` (`crates/dictate-net`, im Hauptpaket `dictate::http`); nie „Zertifikat ignorieren“. Vor jedem Modus- und Aktions-Prompt steht `INPUT_GUARD`
  (einzige Ausnahme: `ask` mit `ASK_FRAME`); an Anthropic kein `temperature`.
- **Geheimnisse:** Schlüssel nie ausgeben oder loggen; `~/.config/dictate/config.toml` nie selbst ändern. Das Repo ist
  öffentlich: keine Geheimnisse, fremden Namen oder Geschäftliches.
- **Nur mit Daniels Freigabe:** Tag, Release, AUR, chezmoi-Dateien, Units installieren, `cargo clean -p whisper-rs-sys`.
- **Hitze:** `CARGO_BUILD_JOBS=4`, nie zwei cargo-, GPU- oder Pulse-Läufe gleichzeitig, nie `cargo clean`.
- Silero-VAD nie abschalten. Lizenzkopf in jeder neuen `.rs`-Datei und jedem Skript; `THIRD-PARTY-LICENSES.txt` nur
  erzeugen. Nur eigene Pfade stagen, nie `git add -A`, keine Attributionszeilen.

## Prüfen und abschließen

- `scripts/check.sh` ist die einzige Prüfquelle: `--list`, `--only fmt,clippy,unit`. Welche Schritte je Änderung:
  Tabelle in [Bauen und Testen](docs/agents/build-and-test.md).
- Testordner im Befehl setzen, nie in Dotfiles: `DICTATE_TEST_ROOT=/home/data/stt-test scripts/check.sh --only …`.
- Volle Suite (ca. 25 min) einmal am Ende in der Hauptsitzung. Selbst Gestartetes selbst beenden.

## Wann was lesen

Pfade in den Leitfäden sind relativ zur Wurzel des Repos.

- Vor jeder Prüfung, vor Wayland-, GUI-, Sprach- oder GPU-Tests und vor dem Installieren: [build-and-test](docs/agents/build-and-test.md)
  (Schritte je Änderung, Testordner, Sperren, Aufräumen).
- Vor Änderungen an `crates/dictate-ui/`, `crates/dictate-gtk-kit/`, `crates/dictate-gtk-panel/`, `crates/dictate-settings/`, `crates/dictate-egui-kit/`, der KDL, Farben oder Kürzeln:
  [wayland-ui](docs/agents/wayland-ui.md) (Textausgabe, GTK- und niri-Regeln, Design, espanso).
- Vor Änderungen an Audio, Engine, VAD, Vorlauf oder Pulse: [audio](docs/agents/audio.md) (Pegel, Quelle pinnen, Tests).
- Vor Änderungen an KI, Prompts, Config, Textaktionen, Geheimnisfilter, Diagnose, Docker oder HTTP:
  [privacy-ai-diagnose](docs/agents/privacy-ai-diagnose.md) und [decisions](docs/agents/decisions.md) (Modelle, Schutzrahmen, Logging).
- Vor Änderungen an `systemd/*.service` oder neuen Kindprozessen von Daemon oder Overlay: [systemd](docs/agents/systemd.md)
  (Sandbox-Grenzen, Pflichttests).
- Vor neuen Abhängigkeiten, Lizenzfragen, einem Push nach außen, Release oder AUR: [release](docs/agents/release.md)
  (Lizenzdateien erzeugen, Leak-Prüfung, Freigaben).
- Für Stand, offene Punkte und die Liste der Pläne: [status](docs/agents/status.md) (Stand vom 26.11.2026).

## Übergabe

Geänderte Bereiche, gelaufene und nicht gelaufene Prüfschritte, Restrisiken. Regel und Test gemeinsam ändern; die
Herkunft jeder Regel steht in der [Regelkarte](docs/agents/rule-map.md).
