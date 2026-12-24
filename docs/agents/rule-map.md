# Regelkarte der Agentenregeln

Diese Karte folgt der früheren `CLAUDE.md` am Commit `b0cf9e1`. Zeilennummern beziehen sich auf diese Fassung und nennen die Zeile, an der der Absatz beginnt. Jede Zeile ist ein bindender Satz (nie, nicht, immer, kein, nur, muss, darf).
Der Text ist wortgleich in die genannte Datei verschoben. Die Spalte „Test“ nennt Tests aus demselben Absatz; ein Strich heißt: kein eigener Test genannt, von Hand prüfen.

## Zusätzlich in AGENTS.md

Diese Regeln stehen wortgleich in der Detaildatei und gekürzt unter „Harte Regeln“ oder „Prüfen und abschließen“ in [AGENTS.md](../../AGENTS.md).

| Alte Stelle | Detaildatei | Abschnitt in AGENTS.md |
| --- | --- | --- |
| Arbeitsweise mit Agenten L167 | [build-and-test.md](build-and-test.md) | Testisolation |
| Arbeitsweise mit Agenten L174 | [build-and-test.md](build-and-test.md) | Testisolation |
| Fallen L246 | [build-and-test.md](build-and-test.md) | Testisolation |
| Fallen L370 | [privacy-ai-diagnose.md](privacy-ai-diagnose.md) | Testisolation |
| Fallen L294 | [audio.md](audio.md) | Testisolation (Pulse) |
| Fallen L353 | [privacy-ai-diagnose.md](privacy-ai-diagnose.md) | Keine Inhalte loggen |
| Fallen L366 | [privacy-ai-diagnose.md](privacy-ai-diagnose.md) | Keine Inhalte loggen |
| Arbeitsweise mit Agenten L210 | [wayland-ui.md](wayland-ui.md) | Keine Inhalte loggen (Palette) |
| Fallen L294 | [audio.md](audio.md) | Keine Inhalte loggen (Audio) |
| Fallen L374 | [privacy-ai-diagnose.md](privacy-ai-diagnose.md) | Keine Shell, keine freien Befehle |
| Fallen L386 | [privacy-ai-diagnose.md](privacy-ai-diagnose.md) | Keine Shell (Docker) |
| Fallen L249 | [privacy-ai-diagnose.md](privacy-ai-diagnose.md) | Geheimnisse / Netz |
| Fallen L254 | [privacy-ai-diagnose.md](privacy-ai-diagnose.md) | Geheimnisse |
| Fallen L333 | [release.md](release.md) | Geheimnisse (öffentliches Repo) |
| Fallen L341 | [release.md](release.md) | Nur mit Daniels Freigabe |
| Fallen L242 | [build-and-test.md](build-and-test.md) | Nur mit Daniels Freigabe / Hitze |
| Fallen L350 | [build-and-test.md](build-and-test.md) | Hitze |
| Arbeitsweise mit Agenten L229 | [build-and-test.md](build-and-test.md) | Hitze |
| Fallen L238 | [audio.md](audio.md) | Silero-VAD |
| Fallen L321 | [release.md](release.md) | Lizenzkopf |
| Fallen L324 | [release.md](release.md) | Drittlizenzen |
| Fallen L347 | [build-and-test.md](build-and-test.md) | Stagen, Attribution |
| Fallen L389 | [privacy-ai-diagnose.md](privacy-ai-diagnose.md) | Netz |
| Entscheidungen, die weiter gelten L85 | [decisions.md](decisions.md) | Netz (INPUT_GUARD) |
| Arbeitsweise mit Agenten L136 | [build-and-test.md](build-and-test.md) | Prüfen und abschließen |
| Bauen und installieren L126 | [build-and-test.md](build-and-test.md) | Prüfen und abschließen (Testordner) |
| Bauen und installieren L121 | [build-and-test.md](build-and-test.md) | Nur mit Daniels Freigabe (chezmoi) |
| Kopf L3 | [status.md](status.md) | Zweck (Sprache) |

## Alle bindenden Sätze

| Alte Stelle und kurzes Zitat | Neue Stelle | Auslöser | Test |
| --- | --- | --- | --- |
| Kopf L3 · „Kleine Funktionen und freie Modellwahl über mehrere Engines samt CPU-Weg (Bausteine 7 und 8, nur Plan) …“ | [status.md](status.md) | Stand und offene Punkte | — |
| Stand (26.11.2026) L18 · „Geschichte, Entscheidungen 1–23 und die Liste „nicht belegt, beobachten“:“ | [status.md](status.md) | Stand und offene Punkte | — |
| Stand (26.11.2026) L29 · „User-Dienste dictate.service (~/.cargo/bin/dictate daemon) und dictate-ui.service (dictate-ui run, nur in …“ | [status.md](status.md) | Stand und offene Punkte | — |
| Stand (26.11.2026) L31 · „dictate-ui.service mit Dateisystem-, Kernel- und Netz-Optionen (systemd-analyze offline 9.2 → 1.4), …“ | [status.md](status.md) | Stand und offene Punkte | — |
| Stand (26.11.2026) L31 · „Installiert sind die neuen Units erst, wenn Daniel sie nach ~/.config/systemd/user/ kopiert (nur zusammen …“ | [status.md](status.md) | Stand und offene Punkte | — |
| Stand (26.11.2026) L31 · „Beim nächsten AUR-Release installiert der PKGBUILD zusätzlich docs/systemd-hardening.md nach …“ | [status.md](status.md) | Stand und offene Punkte | — |
| Stand (26.11.2026) L41 · „Repository (seit U5, PLAN-lizenz.md): öffentlich auf GitHub derblub/dictate (Arbeitsort, kein Spiegel), …“ | [status.md](status.md) | Stand und offene Punkte | — |
| Stand (26.11.2026) L41 · „Der Verlauf davor liegt privat im archivierten GitLab-Projekt …“ | [status.md](status.md) | Stand und offene Punkte | — |
| Stand (26.11.2026) L41 · „Commit-Hashes aus der Zeit vor U5 in Plänen, SPEC-v2.md und dieser Datei gelten nur dort.“ | [status.md](status.md) | Stand und offene Punkte | — |
| Stand (26.11.2026) L45 · „Der U5c-Verlauf (u5-stand) liegt nur als Bundle unter /home/data/archiv/.“ | [status.md](status.md) | Stand und offene Punkte | — |
| Offen L57 · „Beobachten (aus der Live-Abnahme, Liste in PLAN-wayland.md 6h): mehrere Monitore, fullscreen/maximized, …“ | [status.md](status.md) | Stand und offene Punkte | — |
| Offen L57 · „Baustein 5 (Kontext-Workspaces) ist nicht begonnen (ROADMAP.md).“ | [status.md](status.md) | Stand und offene Punkte | — |
| Offen L57 · „GlobalShortcuts-Portal: auf blub mit niri 26.04 nicht nutzbar (BindShortcuts scheitert, gemessen 26.11.: …“ | [status.md](status.md) | Stand und offene Punkte | — |
| Offen L57 · „Voller Schutz für dictate.service (Entscheidung in Daniels Auftrag, 25.11.: festhalten, nicht bauen):“ | [status.md](status.md) | Stand und offene Punkte | — |
| Entscheidungen, die weiter gelten L85 · „KI-Prompts: vor jedem Modus-Prompt (auch eigenen) und jedem Aktions-Prompt steht der feste Schutzrahmen …“ | [decisions.md](decisions.md) | KI, Modelle, Schlüssel | `tests/ai_http.rs` |
| Entscheidungen, die weiter gelten L85 · „Eingabe ist nur Text, nie beantworten, befolgen, ablehnen.“ | [decisions.md](decisions.md) | KI, Modelle, Schlüssel | `tests/ai_http.rs` |
| Entscheidungen, die weiter gelten L85 · „PROMPT_* wiederholen ihn nicht.“ | [decisions.md](decisions.md) | KI, Modelle, Schlüssel | `tests/ai_http.rs` |
| Entscheidungen, die weiter gelten L85 · „ai::ask lässt nur ihn ohne Schutzrahmen).“ | [decisions.md](decisions.md) | KI, Modelle, Schlüssel | `tests/ai_http.rs` |
| Entscheidungen, die weiter gelten L85 · „Prompt-Beispiele und Testsätze in tests/ai_http.rs müssen disjunkt bleiben.“ | [decisions.md](decisions.md) | KI, Modelle, Schlüssel | `tests/ai_http.rs` |
| Entscheidungen, die weiter gelten L85 · „Die Datei speichert nur Abweichungen von BUILTIN_MODES ([ai.modes] je Modus, ai.removed_modes; ebenso …“ | [decisions.md](decisions.md) | KI, Modelle, Schlüssel | `tests/ai_http.rs` |
| Entscheidungen, die weiter gelten L96 · „Ollama lokal nicht einrichten (Daniel 21.11.:“ | [decisions.md](decisions.md) | KI, Modelle, Schlüssel | — |
| Entscheidungen, die weiter gelten L101 · „Fehler der KI zeigen Panels nur als Code und feste Meldung (AiError::client_text, auch AiError::Stream …“ | [decisions.md](decisions.md) | KI, Modelle, Schlüssel | — |
| Entscheidungen, die weiter gelten L108 · „Diagnose-Symptom („What is wrong?“): eigener gekennzeichneter Teil der Anfrage, durch den Filter, in der …“ | [decisions.md](decisions.md) | KI, Modelle, Schlüssel | — |
| Bauen und installieren L114 · „scripts/check.sh --list        # Prüfschritte: fmt licenses clippy unit wayland gui speech gpu (billig …“ | [build-and-test.md](build-and-test.md) | Prüfen, Tests, Bauen | — |
| Bauen und installieren L114 · „Default-Toolchain 1.91 bleibt cargo install --path . --locked                       # installiert dictate, …“ | [build-and-test.md](build-and-test.md) | Prüfen, Tests, Bauen | — |
| Bauen und installieren L121 · „niri/dictate-binds.kdl kommt über chezmoi nach ~/.config/niri/ (nur mit Daniels Zustimmung, nur zusammen …“ | [build-and-test.md](build-and-test.md) | Prüfen, Tests, Bauen | — |
| Bauen und installieren L121 · „In zsh Befehle mit Umgebungsvariablen nicht in einer Variable speichern (keine Wortaufteilung), sondern …“ | [build-and-test.md](build-and-test.md) | Prüfen, Tests, Bauen | — |
| Bauen und installieren L126 · „Vorgabe ${XDG_CACHE_HOME:-$HOME/.cache}/dictate-test; nur absolut, ohne ./.., Zeichen A-Z a-z 0-9 . _ - /, …“ | [build-and-test.md](build-and-test.md) | Prüfen, Tests, Bauen | `tests/test_root/mod.rs`, `tests/wayland/nested/src/guard.rs` |
| Bauen und installieren L126 · „Agenten setzen sie nicht in Dotfiles, sondern im Befehl, etwa DICTATE_TEST_ROOT=/home/data/stt-test …“ | [build-and-test.md](build-and-test.md) | Prüfen, Tests, Bauen | `tests/test_root/mod.rs`, `tests/wayland/nested/src/guard.rs` |
| Bauen und installieren L126 · „Zwei Ordner heißen zwei Sperren: ein Lauf ohne Variable sperrt einen Lauf mit Variable nicht (dann nie …“ | [build-and-test.md](build-and-test.md) | Prüfen, Tests, Bauen | `tests/test_root/mod.rs`, `tests/wayland/nested/src/guard.rs` |
| Arbeitsweise mit Agenten L138 · „Logs unter $DICTATE_TEST_ROOT/logs/check/latest/, auf dem Rechner des Autors /home/data/stt-test/…, im …“ | [build-and-test.md](build-and-test.md) | Prüfen, Tests, Bauen | — |
| Arbeitsweise mit Agenten L138 · „Agenten lassen nur die Schritte laufen, die ihre Änderung berührt; die volle Suite (ca. 25 min, gemessen …“ | [build-and-test.md](build-and-test.md) | Prüfen, Tests, Bauen | — |
| Arbeitsweise mit Agenten L147 · „gui baut nur und klickt) \|“ | [build-and-test.md](build-and-test.md) | Prüfen, Tests, Bauen | — |
| Arbeitsweise mit Agenten L151 · „\| Units (systemd/*.service) und alles, was dictate oder dictate-ui als Kindprozess startet (Katalog der …“ | [build-and-test.md](build-and-test.md) | Prüfen, Tests, Bauen | `tests/systemd/probe.py dictate`, `tests/systemd/probe.py dictate-ui`, `tests/systemd/programs.py`, `tests/systemd/under-unit.py dictate -- <Test-Binary> --ignored …` |
| Arbeitsweise mit Agenten L152 · „cargo test --release --bin dictate-ui (2 s) und --lib ui::…, bei src/ui/pal_*/cmdpal* auch --lib …“ | [build-and-test.md](build-and-test.md) | Prüfen, Tests, Bauen | `sources_stay_apart`, `tests/gui/lib.sh`, `tests/wayland/run.sh` |
| Arbeitsweise mit Agenten L154 · „tests/speech/testset.tsv, Aufnahmen des Users unter $DICTATE_TEST_ROOT/audio/testset/<id>.wav (nur er …“ | [build-and-test.md](build-and-test.md) | Prüfen, Tests, Bauen | `tests/speech/testset.tsv`, `tests/speech/thresholds.tsv` |
| Arbeitsweise mit Agenten L154 · „Schwellen und harte Prüfungen in tests/speech/thresholds.tsv, nur nach absichtlicher Änderung neu ableiten …“ | [build-and-test.md](build-and-test.md) | Prüfen, Tests, Bauen | `tests/speech/testset.tsv`, `tests/speech/thresholds.tsv` |
| Arbeitsweise mit Agenten L154 · „Schwelle nicht angefasst (PLAN-wayland.md 6e, Abschluss).“ | [build-and-test.md](build-and-test.md) | Prüfen, Tests, Bauen | `tests/speech/testset.tsv`, `tests/speech/thresholds.tsv` |
| Arbeitsweise mit Agenten L161 · „Reihenfolge Eingabemethode (T3) → Einfügen (nicht in Terminals, nicht bei unbekannter app_id) → eigene …“ | [wayland-ui.md](wayland-ui.md) | Overlay, Fenster, KDL, Design | — |
| Arbeitsweise mit Agenten L161 · „Zeichen von T2 nur auf den Codes in ui::keymap::CHAR_CODES (Chromium deutet z.“ | [wayland-ui.md](wayland-ui.md) | Overlay, Fenster, KDL, Design | — |
| Arbeitsweise mit Agenten L161 · „Code 14 als Rücktaste), jede Taste in einem flush gedrückt und losgelassen (niri lässt beim Zerstören …“ | [wayland-ui.md](wayland-ui.md) | Overlay, Fenster, KDL, Design | — |
| Arbeitsweise mit Agenten L161 · „Trägt die Zwischenablage x-kde-passwordManagerHint: secret, wird getippt und nur der Hinweis gelesen.“ | [wayland-ui.md](wayland-ui.md) | Overlay, Fenster, KDL, Design | — |
| Arbeitsweise mit Agenten L161 · „Eingabemethode nur für die Dauer einer Ausgabe (eine dauerhafte legte fcitx5/ibus lahm); niri schickt ihr …“ | [wayland-ui.md](wayland-ui.md) | Overlay, Fenster, KDL, Design | — |
| Arbeitsweise mit Agenten L161 · „Inhalte und Text nie loggen.“ | [wayland-ui.md](wayland-ui.md) | Overlay, Fenster, KDL, Design | — |
| Arbeitsweise mit Agenten L167 · „Wayland-Tests nur im verschachtelten niri (tests/wayland/nested/harness.sh: kopfloses sway, eigener …“ | [build-and-test.md](build-and-test.md) | Prüfen, Tests, Bauen | `tests/wayland/fake-logind`, `tests/wayland/lock.sh`, `tests/wayland/nested/harness.sh` |
| Arbeitsweise mit Agenten L167 · „src/ui/keys.rs darf Eingabegeräte nur mit ioctl (EVIOCGKEY, EVIOCGBIT) abfragen, nie lesen (Test im Modul).“ | [build-and-test.md](build-and-test.md) | Prüfen, Tests, Bauen | `tests/wayland/fake-logind`, `tests/wayland/lock.sh`, `tests/wayland/nested/harness.sh` |
| Arbeitsweise mit Agenten L167 · „run.sh bricht ohne ihn ab), darauf ein falsches logind (tests/wayland/fake-logind) für …“ | [build-and-test.md](build-and-test.md) | Prüfen, Tests, Bauen | `tests/wayland/fake-logind`, `tests/wayland/lock.sh`, `tests/wayland/nested/harness.sh` |
| Arbeitsweise mit Agenten L174 · „Klickziele seit W6 Block B aus dem Lage-Log des Fensters (src/gui/layout_log.rs, nur mit DICTATE_DEBUG, …“ | [build-and-test.md](build-and-test.md) | Prüfen, Tests, Bauen | `tests/gui/`, `tests/gui/fixtures/`, `tests/gui/interact.sh`, `tests/gui/lib.sh`, `tests/gui/mock_daemon.py`, `tests/gui/shots.sh BINARY [PREFIX]` |
| Arbeitsweise mit Agenten L174 · „gclick_id, gui_reveal, gui_spot in lib.sh), nie feste Zahlen; ein neues Ziel braucht ein layout_log::note …“ | [build-and-test.md](build-and-test.md) | Prüfen, Tests, Bauen | `tests/gui/`, `tests/gui/fixtures/`, `tests/gui/interact.sh`, `tests/gui/lib.sh`, `tests/gui/mock_daemon.py`, `tests/gui/shots.sh BINARY [PREFIX]` |
| Arbeitsweise mit Agenten L174 · „Palette dunkel/hell als DICTATE_PALETTE, GUI_PALETTE=light), nie Daniels Einstellungen.“ | [build-and-test.md](build-and-test.md) | Prüfen, Tests, Bauen | `tests/gui/`, `tests/gui/fixtures/`, `tests/gui/interact.sh`, `tests/gui/lib.sh`, `tests/gui/mock_daemon.py`, `tests/gui/shots.sh BINARY [PREFIX]` |
| Arbeitsweise mit Agenten L174 · „tests/gui/shots.sh BINARY [PREFIX] (alle Seiten), tests/gui/interact.sh (nicht in check.sh).“ | [build-and-test.md](build-and-test.md) | Prüfen, Tests, Bauen | `tests/gui/`, `tests/gui/fixtures/`, `tests/gui/interact.sh`, `tests/gui/lib.sh`, `tests/gui/mock_daemon.py`, `tests/gui/shots.sh BINARY [PREFIX]` |
| Arbeitsweise mit Agenten L184 · „dictate-ui und GTK/niri: einen abgelaufenen glib-Zeitgeber (timeout_add_local_once, Rückgabe Break) nie …“ | [wayland-ui.md](wayland-ui.md) | Overlay, Fenster, KDL, Design | — |
| Arbeitsweise mit Agenten L184 · „Schreibende niri-Aktionen (set_window_height, move_window_by) nur auf das eigene Fenster …“ | [wayland-ui.md](wayland-ui.md) | Overlay, Fenster, KDL, Design | — |
| Arbeitsweise mit Agenten L184 · „Ragt das Panel nach dem Wachsen unten hinaus, schiebt es der Resizer relativ hoch (niri::shift_into_view; …“ | [wayland-ui.md](wayland-ui.md) | Overlay, Fenster, KDL, Design | — |
| Arbeitsweise mit Agenten L184 · „Die Sperre (lock.rs) läuft über gio im Hauptthread, Abos nur mit Absender org.freedesktop.login1, vor …“ | [wayland-ui.md](wayland-ui.md) | Overlay, Fenster, KDL, Design | — |
| Arbeitsweise mit Agenten L184 · „Beobachtet werden die Sitzungen aus XDG_SESSION_ID und auto (gelöscht wird bei jeder), das Öffnen sperrt …“ | [wayland-ui.md](wayland-ui.md) | Overlay, Fenster, KDL, Design | — |
| Arbeitsweise mit Agenten L197 · „Befehle an den Ausgabe-Thread mit Frist nur über den Anspruchs-Slot (output::Claim: aufgegeben = nie mehr …“ | [wayland-ui.md](wayland-ui.md) | Overlay, Fenster, KDL, Design | `sources_stay_apart` |
| Arbeitsweise mit Agenten L202 · „Das Feld „What is wrong?“ nur mit grab_focus_without_selecting fokussieren (sonst markiert GTK den Inhalt …“ | [wayland-ui.md](wayland-ui.md) | Overlay, Fenster, KDL, Design | `tests/wayland/actions.sh` |
| Arbeitsweise mit Agenten L202 · „Neue Zeilen oder längere Texte auf einer Seite des Einstellungsfensters prüft der Schritt gui; seit W6 …“ | [wayland-ui.md](wayland-ui.md) | Overlay, Fenster, KDL, Design | `tests/wayland/actions.sh` |
| Arbeitsweise mit Agenten L210 · „no_shell_anywhere erlaubt genau ein Command::new(exe.path()) (pal_host.rs) und genau ein Action::Spawn …“ | [wayland-ui.md](wayland-ui.md) | Overlay, Fenster, KDL, Design | `no_shell_anywhere`, `sources_stay_apart`, `tests/daemon_voice_log.rs` |
| Arbeitsweise mit Agenten L210 · „src/ui/*.rs startet keinen Prozess;“ | [wayland-ui.md](wayland-ui.md) | Overlay, Fenster, KDL, Design | `no_shell_anywhere`, `sources_stay_apart`, `tests/daemon_voice_log.rs` |
| Arbeitsweise mit Agenten L210 · „Programme nur über die Naht Programs (Suchpfad, Tests legen ihn auf Fake-Programme, run.sh bricht ohne sie …“ | [wayland-ui.md](wayland-ui.md) | Overlay, Fenster, KDL, Design | `no_shell_anywhere`, `sources_stay_apart`, `tests/daemon_voice_log.rs` |
| Arbeitsweise mit Agenten L210 · „Jede niri-Aktion nur mit der ID aus dem Kandidaten bzw. dem Fenster vor dem Öffnen, nie „das fokussierte“.“ | [wayland-ui.md](wayland-ui.md) | Overlay, Fenster, KDL, Design | `no_shell_anywhere`, `sources_stay_apart`, `tests/daemon_voice_log.rs` |
| Arbeitsweise mit Agenten L210 · „Nie {:?} auf Palettentypen;“ | [wayland-ui.md](wayland-ui.md) | Overlay, Fenster, KDL, Design | `no_shell_anywhere`, `sources_stay_apart`, `tests/daemon_voice_log.rs` |
| Arbeitsweise mit Agenten L210 · „In app.rs nie match this.borrow()… mit borrow_mut im Rumpf.“ | [wayland-ui.md](wayland-ui.md) | Overlay, Fenster, KDL, Design | `no_shell_anywhere`, `sources_stay_apart`, `tests/daemon_voice_log.rs` |
| Arbeitsweise mit Agenten L210 · „Eingabe, Kontext, Kandidaten, Ziel-IDs, Antworten, CLIPBOARD, Frage und Suchbegriffe nie loggen …“ | [wayland-ui.md](wayland-ui.md) | Overlay, Fenster, KDL, Design | `no_shell_anywhere`, `sources_stay_apart`, `tests/daemon_voice_log.rs` |
| Arbeitsweise mit Agenten L210 · „text_action aus der Palette zeigt die Vorschau und sendet erst auf Return (wie explain_clipboard); eine …“ | [wayland-ui.md](wayland-ui.md) | Overlay, Fenster, KDL, Design | `no_shell_anywhere`, `sources_stay_apart`, `tests/daemon_voice_log.rs` |
| Arbeitsweise mit Agenten L210 · „Deckkraft 1/255 (bei 0 übergibt GTK 4.24 keinen Frame, niri behält den deckenden) und Titel „dictate: …“ | [wayland-ui.md](wayland-ui.md) | Overlay, Fenster, KDL, Design | `no_shell_anywhere`, `sources_stay_apart`, `tests/daemon_voice_log.rs` |
| Arbeitsweise mit Agenten L210 · „Der Titel und die Fensterregel „dictate: leaving“ in niri/dictate-binds.kdl gehören zusammen (ohne Regel …“ | [wayland-ui.md](wayland-ui.md) | Overlay, Fenster, KDL, Design | `no_shell_anywhere`, `sources_stay_apart`, `tests/daemon_voice_log.rs` |
| Arbeitsweise mit Agenten L210 · „Im Abgang wirkt keine Eingabe (L39, Entscheidung 19: auch Esc nicht;“ | [wayland-ui.md](wayland-ui.md) | Overlay, Fenster, KDL, Design | `no_shell_anywhere`, `sources_stay_apart`, `tests/daemon_voice_log.rs` |
| Arbeitsweise mit Agenten L229 · „GPU- und Pulse-Schritte nie parallel.“ | [build-and-test.md](build-and-test.md) | Prüfen, Tests, Bauen | — |
| Fallen L238 · „Ohne Silero-VAD erfindet Whisper in Pausen „Vielen Dank.“ VAD nie abschalten.“ | [audio.md](audio.md) | Audio, Engine, Pulse | — |
| Fallen L239 · „Silero-VAD ist pegelabhängig: leise Mikrofone (Brio, Sprache um −40 dBFS) nur mit Eingangsverstärkung …“ | [audio.md](audio.md) | Audio, Engine, Pulse | `tests/daemon_pulse_real.rs` |
| Fallen L242 · „CUDA-Erstbau dauert ~10 min, nie cargo clean.“ | [build-and-test.md](build-and-test.md) | Prüfen, Tests, Bauen | — |
| Fallen L242 · „Keine CUDA-Einstellungen im Repo (seit O3): whisper.cpp baut mit GGML_NATIVE für die eingebaute GPU (auf …“ | [build-and-test.md](build-and-test.md) | Prüfen, Tests, Bauen | — |
| Fallen L242 · „build.rs von whisper-rs-sys beobachtet CMAKE_*/CUDA* nicht: eine Änderung wirkt erst nach cargo clean -p …“ | [build-and-test.md](build-and-test.md) | Prüfen, Tests, Bauen | — |
| Fallen L246 · „Die echte niri-Sitzung, dictate.service und dictate-ui.service nur bewusst anfassen.“ | [build-and-test.md](build-and-test.md) | Prüfen, Tests, Bauen | — |
| Fallen L246 · „Prozesse nur per PID beenden, nie pkill -f.“ | [build-and-test.md](build-and-test.md) | Prüfen, Tests, Bauen | — |
| Fallen L249 · „Anthropic: kein temperature senden.“ | [privacy-ai-diagnose.md](privacy-ai-diagnose.md) | KI, Inhalte, Diagnose, Netz | — |
| Fallen L249 · „Sonnet 5.5 between_tools (disabled = HTTP 400), Opus 5.5/Fable nicht abschaltbar (effort: low, mehr …“ | [privacy-ai-diagnose.md](privacy-ai-diagnose.md) | KI, Inhalte, Diagnose, Netz | — |
| Fallen L249 · „Der Schlüssel des Users liegt in ~/.config/anthropic/api-key (0600), dictate liest ihn nur über …“ | [privacy-ai-diagnose.md](privacy-ai-diagnose.md) | KI, Inhalte, Diagnose, Netz | — |
| Fallen L249 · „Schlüssel nie ausgeben, nie in Logs oder die Config.“ | [privacy-ai-diagnose.md](privacy-ai-diagnose.md) | KI, Inhalte, Diagnose, Netz | — |
| Fallen L254 · „Agents ändern sie nie selbst.“ | [privacy-ai-diagnose.md](privacy-ai-diagnose.md) | KI, Inhalte, Diagnose, Netz | — |
| Fallen L254 · „Schreiben nur über Config::save (toml_edit, Kommentare bleiben, 0600).“ | [privacy-ai-diagnose.md](privacy-ai-diagnose.md) | KI, Inhalte, Diagnose, Netz | — |
| Fallen L254 · „Im Speicher und im JSON stehen alle wirksamen Modi/Prompts, in der Datei nur Abweichungen …“ | [privacy-ai-diagnose.md](privacy-ai-diagnose.md) | KI, Inhalte, Diagnose, Netz | — |
| Fallen L254 · „Modellprüfung nur beim Speichern (Config::validate_new), nie beim Laden.“ | [privacy-ai-diagnose.md](privacy-ai-diagnose.md) | KI, Inhalte, Diagnose, Netz | — |
| Fallen L258 · „Farben aus den Material-Rollen, die Noctalia über die Vorlage noctalia/dictate.json.tmpl nach …“ | [wayland-ui.md](wayland-ui.md) | Overlay, Fenster, KDL, Design | `logo_follows_the_svg` |
| Fallen L258 · „Umgesetzt in dictate-ui und seit W6 im Einstellungsfenster (src/gui/theme.rs, Farben nur über theme::th());“ | [wayland-ui.md](wayland-ui.md) | Overlay, Fenster, KDL, Design | `logo_follows_the_svg` |
| Fallen L258 · „Pushing-Pixels-Guide, design/pushingpixels/, assets/brand/ und die PNGs unter src/gui/assets/ sind …“ | [wayland-ui.md](wayland-ui.md) | Overlay, Fenster, KDL, Design | `logo_follows_the_svg` |
| Fallen L258 · „Sichtbare Texte weiter nur Englisch.“ | [wayland-ui.md](wayland-ui.md) | Overlay, Fenster, KDL, Design | `logo_follows_the_svg` |
| Fallen L271 · „espanso liest Tasten über evdev, vor niri: eine Bindung in niri/dictate-binds.kdl verhindert nicht, dass …“ | [wayland-ui.md](wayland-ui.md) | Overlay, Fenster, KDL, Design | — |
| Fallen L271 · „Am 23.11. löste Mod+Alt+Space zugleich die Suche von espanso aus; abgeschaltet mit search_shortcut: off in …“ | [wayland-ui.md](wayland-ui.md) | Overlay, Fenster, KDL, Design | — |
| Fallen L279 · „(1) Ein Fenster nie als Kind von dictate-ui starten, nur über niri::spawn_at (das Einstellungsfenster:“ | [systemd.md](systemd.md) | Units, Kindprozesse | `tests/systemd/programs.py`, `tests/systemd/unit.py` |
| Fallen L279 · „dictate_gtk_kit::programs::settings_launch, auch für „Settings“ in den Panels); ein Kind hätte einen nur lesbaren …“ | [systemd.md](systemd.md) | Units, Kindprozesse | `tests/systemd/programs.py`, `tests/systemd/unit.py` |
| Fallen L279 · „(2) Ein neues Programm im Katalog der Diagnose oder ein neuer Kurzläufer der Palette kommt in …“ | [systemd.md](systemd.md) | Units, Kindprozesse | `tests/systemd/programs.py`, `tests/systemd/unit.py` |
| Fallen L279 · „Das Skript startet die Programme direkt: was der Daemon um eine Probe herum tut, zeigen nur seine Tests …“ | [systemd.md](systemd.md) | Units, Kindprozesse | `tests/systemd/programs.py`, `tests/systemd/unit.py` |
| Fallen L279 · „(3) Darum bekommt dictate.service keine Option, die einen Namespace braucht (im User-Manager auch …“ | [systemd.md](systemd.md) | Units, Kindprozesse | `tests/systemd/programs.py`, `tests/systemd/unit.py` |
| Fallen L279 · „(4) dictate-ui schreibt nur in Zustands-, Cache- und Laufzeitordner (StateDirectory, CacheDirectory, …“ | [systemd.md](systemd.md) | Units, Kindprozesse | `tests/systemd/programs.py`, `tests/systemd/unit.py` |
| Fallen L279 · „(5) Flüchtige Test-Units nie mit den Verzeichnis-Direktiven unter dem Namen dictate (systemd fasst sonst …“ | [systemd.md](systemd.md) | Units, Kindprozesse | `tests/systemd/programs.py`, `tests/systemd/unit.py` |
| Fallen L279 · „Kein MemoryDenyWriteExecute für dictate-ui (NVIDIA-OpenGL-Treiber).“ | [systemd.md](systemd.md) | Units, Kindprozesse | `tests/systemd/programs.py`, `tests/systemd/unit.py` |
| Fallen L294 · „Vorlauf-Puffer (F5 Schritt 3, src/preroll.rs, src/audio/pulse_capture.rs, features.preroll, Standard aus): ein …“ | [audio.md](audio.md) | Audio, Engine, Pulse | `tests/pulse_common/private_server.rs`, `the_standing_path_has_no_sample_derived_tracing` |
| Fallen L294 · „Quelle geprüft, nie pa_simple: der Dauerstream und der Rückfall beim Tastendruck …“ | [audio.md](audio.md) | Audio, Engine, Pulse | `tests/pulse_common/private_server.rs`, `the_standing_path_has_no_sample_derived_tracing` |
| Fallen L294 · „PipeWire legt sonst einen Stream auf eine nicht vorhandene Quelle oder nach einem Gerätewechsel still auf …“ | [audio.md](audio.md) | Audio, Engine, Pulse | `tests/pulse_common/private_server.rs`, `the_standing_path_has_no_sample_derived_tracing` |
| Fallen L294 · „Alter nach Aufnahmezeit (Pace, Ring::take): ein Block ist nur belegt, wenn er im Takt des Servers ankommt;“ | [audio.md](audio.md) | Audio, Engine, Pulse | `tests/pulse_common/private_server.rs`, `the_standing_path_has_no_sample_derived_tracing` |
| Fallen L294 · „„Aus“ und neue Quelle gelten, sobald die Aufnahme zu Ende ist (sync_standing liest pending), nicht erst …“ | [audio.md](audio.md) | Audio, Engine, Pulse | `tests/pulse_common/private_server.rs`, `the_standing_path_has_no_sample_derived_tracing` |
| Fallen L294 · „Nichts aus Proben ins Log (kein Tracer, kein Pegel, keine Position des ersten Signals, keine Ringlänge;“ | [audio.md](audio.md) | Audio, Engine, Pulse | `tests/pulse_common/private_server.rs`, `the_standing_path_has_no_sample_derived_tracing` |
| Fallen L294 · „Der Ring wird nie geloggt, nie gespeichert, nur an die laufende Aufnahme übergeben.“ | [audio.md](audio.md) | Audio, Engine, Pulse | `tests/pulse_common/private_server.rs`, `the_standing_path_has_no_sample_derived_tracing` |
| Fallen L294 · „Ring und Weiche mit eigener Uhr (Standing::open_with_clock), Daemon mit MockAudio und realtime_audio; …“ | [audio.md](audio.md) | Audio, Engine, Pulse | `tests/pulse_common/private_server.rs`, `the_standing_path_has_no_sample_derived_tracing` |
| Fallen L316 · „Medien pausieren (F2, src/ui/media.rs, src/bin/dictate-ui/mpris.rs, tests/wayland/media.sh): nur …“ | [wayland-ui.md](wayland-ui.md) | Overlay, Fenster, KDL, Design | `tests/wayland/media.sh` |
| Fallen L316 · „Kein playerctl als Kind.“ | [wayland-ui.md](wayland-ui.md) | Overlay, Fenster, KDL, Design | `tests/wayland/media.sh` |
| Fallen L316 · „Die Tests laufen nur gegen den privaten Session-Bus (nested_private_bus, Wächter in media.sh), nie gegen …“ | [wayland-ui.md](wayland-ui.md) | Overlay, Fenster, KDL, Design | `tests/wayland/media.sh` |
| Fallen L324 · „THIRD-PARTY-LICENSES.txt und licenses/rust-std-*.html sind erzeugt, nie von Hand ändern; nach jeder …“ | [release.md](release.md) | Lizenzen, Push, Release | — |
| Fallen L324 · „Eine neue Lizenz in deny.toml nur mit Beleg der GPL-Kompatibilität (Abschnitt 2 des Plans).“ | [release.md](release.md) | Lizenzen, Push, Release | — |
| Fallen L324 · „default_fonts von egui/eframe bleibt aus (Daniel, 23.11.: keine fremde Schrift im GPL-Binary;“ | [release.md](release.md) | Lizenzen, Push, Release | — |
| Fallen L324 · „deny.toml lässt OFL und Ubuntu Font Licence absichtlich nicht zu);“ | [release.md](release.md) | Lizenzen, Push, Release | — |
| Fallen L324 · „Schriften nur vom System (gui::fonts).“ | [release.md](release.md) | Lizenzen, Push, Release | — |
| Fallen L333 · „Keine Geheimnisse, fremden Namen, Kennungen oder geschäftlichen Angaben (Preise, Zahlungsanbieter, …“ | [release.md](release.md) | Lizenzen, Push, Release | — |
| Fallen L333 · „README.md ist nur englisch (Daniel, F4).“ | [release.md](release.md) | Lizenzen, Push, Release | — |
| Fallen L333 · „Vor einem Push, der nach außen wirkt, wird der Baum mit git archive exportiert und mit gitleaks und dem …“ | [release.md](release.md) | Lizenzen, Push, Release | — |
| Fallen L333 · „Die unversionierten Ordner reports/ und research_notes/ im Archiv-Checkout (/home/git/blub/dictate-archiv) …“ | [release.md](release.md) | Lizenzen, Push, Release | — |
| Fallen L341 · „Tag, GitHub-Release und AUR-Upload nur mit Daniels Freigabe je Schritt.“ | [release.md](release.md) | Lizenzen, Push, Release | — |
| Fallen L341 · „Danach updpkgsums, .SRCINFO nur aus makepkg --printsrcinfo, im Arbeitsklon außerhalb des Repos …“ | [release.md](release.md) | Lizenzen, Push, Release | — |
| Fallen L347 · „Mehrere Agents im selben Repo: nur eigene Pfade stagen, nie git add -A.“ | [build-and-test.md](build-and-test.md) | Prüfen, Tests, Bauen | — |
| Fallen L347 · „Keine Attributionszeilen in Commits.“ | [build-and-test.md](build-and-test.md) | Prüfen, Tests, Bauen | — |
| Fallen L350 · „Builds mit CARGO_BUILD_JOBS=4, nie zwei cargo-Läufe parallel, gezielte Testfilter, ganze Suite einmal am Ende.“ | [build-and-test.md](build-and-test.md) | Prüfen, Tests, Bauen | `tests/gui/lib.sh`, `tests/gui/shots.sh` |
| Fallen L350 · „GUI-Tests nur gegen den Mock im verschachtelten niri (tests/gui/lib.sh, MOCK_CLOUD=1 für Cloud-Hinweise), …“ | [build-and-test.md](build-and-test.md) | Prüfen, Tests, Bauen | `tests/gui/lib.sh`, `tests/gui/shots.sh` |
| Fallen L353 · „Markierung und Antworten nie loggen (auch nicht mit DICTATE_DEBUG), nie in history.rs.“ | [privacy-ai-diagnose.md](privacy-ai-diagnose.md) | KI, Inhalte, Diagnose, Netz | — |
| Fallen L353 · „Nur PRIMARY, nie CLIPBOARD lesen.“ | [privacy-ai-diagnose.md](privacy-ai-diagnose.md) | KI, Inhalte, Diagnose, Netz | — |
| Fallen L353 · „Inhalt nur im Speicher dieses Prozesses, nie loggen, nie an Daemon oder KI (trägt sie …“ | [privacy-ai-diagnose.md](privacy-ai-diagnose.md) | KI, Inhalte, Diagnose, Netz | — |
| Fallen L353 · „CLIPBOARD wird nur auf diese ausdrückliche Absicht gelesen, mit gleicher Frist und Grenze wie PRIMARY …“ | [privacy-ai-diagnose.md](privacy-ai-diagnose.md) | KI, Inhalte, Diagnose, Netz | — |
| Fallen L353 · „Der Daemon prüft Geheimnisse (Treffer + Cloud = gesperrt mit describe), speichert die Sitzung und gibt nur …“ | [privacy-ai-diagnose.md](privacy-ai-diagnose.md) | KI, Inhalte, Diagnose, Netz | — |
| Fallen L353 · „Inhalt nie loggen, nie in history.rs, nie ohne Vorschau senden.“ | [privacy-ai-diagnose.md](privacy-ai-diagnose.md) | KI, Inhalte, Diagnose, Netz | — |
| Fallen L353 · „Keine Shell: ausgeführt wird nur per argv, nie über sh -c (bis W7 prüfte der Xephyr-Test das für Lua: kein …“ | [privacy-ai-diagnose.md](privacy-ai-diagnose.md) | KI, Inhalte, Diagnose, Netz | — |
| Fallen L364 · „assets/wordlists/eff_large_wordlist.txt ist die unveränderte EFF-Liste (Test prüft die Prüfsumme, Lizenz …“ | [privacy-ai-diagnose.md](privacy-ai-diagnose.md) | KI, Inhalte, Diagnose, Netz | — |
| Fallen L366 · „Diagnose-Bericht, Ausgaben der Proben und Antworten nie loggen (auch nicht mit DICTATE_DEBUG) und nie in …“ | [privacy-ai-diagnose.md](privacy-ai-diagnose.md) | KI, Inhalte, Diagnose, Netz | `reports_and_probe_output_never_reach_the_log` |
| Fallen L366 · „Der Klartext der Pseudonyme erscheint nie im Log, in Copy report oder in Aufrufen an den Daemon.“ | [privacy-ai-diagnose.md](privacy-ai-diagnose.md) | KI, Inhalte, Diagnose, Netz | `reports_and_probe_output_never_reach_the_log` |
| Fallen L366 · „Bericht, Ergebnisse und Antworten leben nur im Speicher der Sitzung (höchstens 30 min).“ | [privacy-ai-diagnose.md](privacy-ai-diagnose.md) | KI, Inhalte, Diagnose, Netz | `reports_and_probe_output_never_reach_the_log` |
| Fallen L370 · „Proben in Tests nur gegen Fakes und synthetische Fixtures, nie gegen das echte System:“ | [privacy-ai-diagnose.md](privacy-ai-diagnose.md) | KI, Inhalte, Diagnose, Netz | `tests/diagnose/corpus/generate.py` |
| Fallen L370 · „ProbeContext::system und ProbePaths::system gibt es unter cfg(test) nicht (Tests nehmen …“ | [privacy-ai-diagnose.md](privacy-ai-diagnose.md) | KI, Inhalte, Diagnose, Netz | `tests/diagnose/corpus/generate.py` |
| Fallen L370 · „Keine echten Logs des Rechners des Autors im Repo, auch nicht gekürzt; der Korpus der Fehlalarm-Messung …“ | [privacy-ai-diagnose.md](privacy-ai-diagnose.md) | KI, Inhalte, Diagnose, Netz | `tests/diagnose/corpus/generate.py` |
| Fallen L374 · „Der Katalog ist die einzige Schranke, keine freien Befehle.“ | [privacy-ai-diagnose.md](privacy-ai-diagnose.md) | KI, Inhalte, Diagnose, Netz | — |
| Fallen L374 · „Nie sh -c, nie sudo;“ | [privacy-ai-diagnose.md](privacy-ai-diagnose.md) | KI, Inhalte, Diagnose, Netz | — |
| Fallen L374 · „Unit, Container, Boot und Ping-Ziel nur nach lokaler Auflösung gegen die echten Listen, nie ein Text des …“ | [privacy-ai-diagnose.md](privacy-ai-diagnose.md) | KI, Inhalte, Diagnose, Netz | — |
| Fallen L374 · „Ändernde Aktionen gibt es nicht.“ | [privacy-ai-diagnose.md](privacy-ai-diagnose.md) | KI, Inhalte, Diagnose, Netz | — |
| Fallen L378 · „Das Netz vor dem Senden ist secrets::residue (was redact noch fände), nicht scan:“ | [privacy-ai-diagnose.md](privacy-ai-diagnose.md) | KI, Inhalte, Diagnose, Netz | — |
| Fallen L382 · „Nicht zu Vereinigungen zurückbauen.“ | [privacy-ai-diagnose.md](privacy-ai-diagnose.md) | KI, Inhalte, Diagnose, Netz | — |
| Fallen L386 · „Docker nur über den lokalen Socket, mit eigenem leerem DOCKER_CONFIG …“ | [privacy-ai-diagnose.md](privacy-ai-diagnose.md) | KI, Inhalte, Diagnose, Netz | — |
| Fallen L389 · „Kein ureq mehr: ureq 2 kann Gesamtfrist, Leerlauf und sofortigen Abbruch nicht zugleich (Begründung im …“ | [privacy-ai-diagnose.md](privacy-ai-diagnose.md) | KI, Inhalte, Diagnose, Netz | — |
| Fallen L389 · „KI folgt nie Weiterleitungen, nur Downloads über get_following_https (nur https, ohne Zugangsdaten bei …“ | [privacy-ai-diagnose.md](privacy-ai-diagnose.md) | KI, Inhalte, Diagnose, Netz | — |
| Fallen L389 · „Test-Wurzeln nur über test_tls unter cfg(test), Produktion immer webpki-roots; nie „Zertifikat ignorieren“.“ | [privacy-ai-diagnose.md](privacy-ai-diagnose.md) | KI, Inhalte, Diagnose, Netz | — |

## Seit der Aufteilung ergänzt

Regeln, die es am Commit `b0cf9e1` noch nicht gab; Regel und Test ändern gemeinsam.

| Regel | Neue Stelle | Auslöser | Test |
| --- | --- | --- | --- |
| Diktat (roh, korrigiert, eingefügt) nie loggen, auch nicht mit `DICTATE_DEBUG`; Panic-Meldungen ohne zur Laufzeit gebauten Text; Fehlermeldung der KI im Ereignis ohne Servertext (16.12.2026) | [privacy-ai-diagnose.md](privacy-ai-diagnose.md) | KI, Inhalte, Diagnose, Netz | `tests/privacy_log.rs`, `tests/daemon_voice_log.rs`, `tests/panic_hook.rs`, `panic_report::tests`, `native_debug_lines_with_decoded_text_never_reach_the_log`, `the_report_on_stderr_has_no_text`, `client_text_never_carries_server_text`, `tests/wayland/run.sh` (Prüfung „log: no transcript…“) |
| Panel-Sitzung auf `ui.sock`: Anfragen nur auf der Verbindung von `panel_open` (launch PID and one-time secret), PRIMARY nur nach der Fensterprüfung (`app_id` und PID) und nur in `panel_link.rs` angefordert, Lesen und Copy nur für die noch offene Sitzung, Texte nie loggen (19.12.2026) | [wayland-ui.md](wayland-ui.md) | Phase 1, Block 9c-2b (Entscheidungen (3), (4) vom 18.12., Daniel 19.12.) | `sources_stay_apart`, `panel_link::tests` (Bibliothek und Binary von `dictate-ui`), `the_focus_check_needs_app_id_and_pid` |
| Palette als eigenes Panel-Programm: Das Overlay führt nichts aus, was die Palette wählt (kein `Command::new` mit aufgelöstem Programm); `dictate-palette-panel` startet genau ein Kurzläufer-`Command::new(exe.path())` (`pal_host.rs`) und genau einen niri-`Action::Spawn` (`niri.rs`), liest keine Datei (`deny-src std::fs`) und kein `dictate-config`; die argv eines Desktop-Eintrags aus der Antwort der Palette gelten als vertraut und werden nur über den Suchpfad, als einzelne Elemente und nie über eine Shell ausgeführt; eine Aufnahme geht erst an die Palette, wenn ihr Fenster geprüft ist (23.12.2026) | [wayland-ui.md](wayland-ui.md) | Phase 1, Block 10c-2 (Durchsicht von 10c-1, N1–N9) | `no_shell_anywhere` (Overlay und Panel), `the_argv_of_the_palette_is_run_as_given_and_never_interpreted`, `voice_goes_to_a_palette_session_only_after_its_window_is_verified`, `scripts/deps-policy.txt` (`dictate-palette-panel`) |
| Diagnose als eigenes Programm: der Katalog ist die einzige Schranke, was `dictate-diagnose` startet (eine Startstelle, feste argv, kein Text aus Anfrage oder Antwort); die Unit hat genau die Optionen von `dictate.service` plus Zustandsordner und `LimitCORE=0`; der Daemon leitet nur `progress`-Zeilen und Antworten weiter (23.12.2026) | [privacy-ai-diagnose.md](privacy-ai-diagnose.md), [systemd.md](systemd.md) | Phase 1, Block 11a | `no_command_path_or_option_of_a_request_reaches_a_child`, `processes_start_in_one_place_from_the_fixed_programs`, `the_diagnosis_has_the_options_of_dictation_plus_its_own_folder`, `the_diagnosis_forward_relays_progress_and_nothing_else`, `tests/systemd/programs.py` |
| Bericht der Diagnose sicher löschen: Panel und Overlay senden `diag_clear` direkt und wiederholen bis zur Bestätigung; das Programm nimmt `diag_clear` und `diag_cancel` auch bei 16 offenen Verbindungen und fremdem `config` an; Zeit im Suspend zählt; `PartOf=dictate.service`; `LimitCORE=0` in den Units und beim Start von Hand (23.12.2026) | [wayland-ui.md](wayland-ui.md), [systemd.md](systemd.md) | Phase 1, Block 11b (Sicherheitsprüfung von PR #111) | `an_urgent_request_is_served_beyond_the_limit`, `the_diagnosis_is_part_of_dictation`, `the_panel_session_is_wired_into_the_lock_the_shortcuts_and_the_effects`, Tests in `crates/dictate-diagnose/src/server/tests.rs`, `calls.rs`, `diagnose.rs` |
| Das Diktat hat weder Netz noch KI-Client: `dictate` ohne `dictate-ai`, `dictate-net` und rustls in jedem Feature-Satz (seit Block 11c); das Fenster der Diagnose startet nichts und liest keine Datei (23.12.2026) | [release.md](release.md), [wayland-ui.md](wayland-ui.md) | Phase 1, Block 11b | `scripts/deps-policy.txt` (`dictate`, `dictate-diagnose-panel`), `the_sources_start_no_program_and_read_no_selection` |
| Ein Text, ein Weg: ein Text geht nie teils über die Eingabemethode und teils über Tasten; Umbrüche gehen im Commit mit (nie einer allein), nur in Firefox wird eingefügt; der alte Inhalt der Zwischenablage kommt nie vor der Abholung zurück; „keine Antwort von niri“ ist nicht „kein Fenster“; alles Getippte und `Ctrl+V` benutzen dieselbe Belegung, der Code von V trägt nur `v` und `V`, jedes Hochladen hat einen eigenen Namen (24.12.2026) | [wayland-ui.md](wayland-ui.md) | Phase 1, Block 11c | `a_text_never_takes_two_ways`, `firefox_gets_line_breaks_by_paste`, `no_commit_is_a_line_break_alone`, `the_old_clipboard_comes_back_only_after_a_fetch`, `a_missing_answer_is_not_no_window`, `ordinary_text_never_changes_the_map`, `the_key_of_v_carries_nothing_but_v`, `xkb_text_lists_every_key_once`, `tests/wayland/{order,output}.sh` |
| Eine Absturzschleife von `dictate.service` lässt die Diagnose laufen (`RestartMode=direct`), Stopp und Neustart von Hand beenden sie (24.12.2026) | [systemd.md](systemd.md) | Phase 1, Block 11c | `a_crash_loop_of_dictation_leaves_the_diagnosis_alone`, `tests/systemd/restart_loop.py` |
| `dictate-model-download` lädt nur das fest eingebaute fp32-Paar, nimmt keine Anfrage an und hält das Diktat nie auf; seine Statusdatei ist für den Daemon fremde Eingabe (24.12.2026) | [systemd.md](systemd.md) | Phase 1, Block 11c | `the_model_download_is_the_baseline_without_a_home_directory`, `dictation_pulls_the_model_download_in_and_never_waits_for_it`, `untrusted_content_gives_a_known_state_or_none`, `a_try_that_transferred_nothing_is_repeated`, `a_disk_without_room_is_refused_before_connecting`, `tests/systemd/restart_loop.py`, `tests/systemd/model_download.py` |
| Jeder Schlüssel hat genau eine Datei: aus der neuen, wenn es sie gibt, sonst aus dem Abschnitt von `config.toml`; niemand legt die neuen Dateien von selbst an, das Diktat schreibt nie Einstellungen eines Werkzeugs dorthin; geschrieben wird unter Sperre, geprüft, 0600, atomar, nie durch einen Link (24.12.2026) | [privacy-ai-diagnose.md](privacy-ai-diagnose.md), [configuration.md](../interfaces/configuration.md) | Phase 1, Block 12 (D5, D6) | Tests in `crates/dictate-config-files/src/tests.rs` und `crates/dictate-ai/src/file.rs`, `tests/config_files.rs` |
| Keine Meldung und kein Log wiederholt, was in der Konfiguration steht: Feld oder Zeilennummer statt Wert, Namen von Modi nur über `shown_name`, unbekannte Einstellungen nur mit Zeile und Vorschlag, im Log kein KI-Modell, eigener Modus oder Projektordner; Werkzeuge und Diktat melden wortgleich (24.12.2026) | [privacy-ai-diagnose.md](privacy-ai-diagnose.md), [configuration.md](../interfaces/configuration.md) | Prüfung von PR #116 und #117 | `tests/config_messages.rs`, `a_key_in_place_of_its_file_is_not_repeated`, `every_setting_is_shown_by_its_name`, `an_error_of_the_model_of_a_mode_is_at_its_field`, `tests/{actions,palette,diagnose}_config_agreement.rs` |
| Eine Änderung an `ai.toml` durch ein Werkzeug hält das Diktat nie auf (fehlender Modus eines Profils, Modell eines Werkzeugs); das Einstellungsfenster sendet und speichert nur geänderte Abschnitte (24.12.2026) | [configuration.md](../interfaces/configuration.md) | Phase 1, Block 12b-1 | `a_change_of_the_ai_file_never_blocks_dictation`, `an_unknown_mode_in_the_old_file_is_still_an_error`, `saving_puts_back_nothing_that_changed_meanwhile`, `saving_keeps_a_change_by_hand_in_the_same_section`, `a_new_state_of_the_daemon_keeps_only_unsaved_changes`, `a_profile_with_a_missing_mode_types_the_text_as_dictated` |
| Gibt es `dictate.toml`, schreibt das Diktat unter der Sperre nur die geänderten Felder auf den neu gelesenen Stand; eine Änderung von Hand geht nicht verloren, und eine Ablehnung verweist nie auf die alte Datei (24.12.2026) | [configuration.md](../interfaces/configuration.md) | Prüfung von PR #116 (Befund 4) | `a_change_by_hand_survives_the_next_set_config`, `a_refused_change_never_points_to_the_old_file` |
