# Projektstand, offene Punkte und Pläne

Aus der früheren `CLAUDE.md` (Abschnitte Kopf, „Stand“, „Offen“), unverändert verschoben. Der Stand ist vom 26.11.2026;
neuere Fassungen stehen in `CHANGELOG.md` und im Git-Verlauf.
Die früheren Abschnitte „Fallen“ und „Arbeitsweise mit Agenten“ sind nach Thema auf die Dateien in diesem Ordner verteilt
(Index in [AGENTS.md](../../AGENTS.md), „Wann was lesen“).

Lokales Live-Diktat für niri (Wayland), entwickelt auf dem Rechner des Autors (Arch Linux, RTX 3060); Agenten laufen
auf diesem Rechner, „auf dem Rechner des Autors“ meint also die eigene Umgebung. Antworten an den User auf Deutsch,
alle sichtbaren Texte des Tools auf Englisch. Architektur: `PLAN-wayland.md` (niri, `dictate-ui`, Stand je Block), dazu
historisch `PLAN.md` (v1) und `SPEC-v2.md` (Einstellungsfenster, Pipeline, KI; beide mit Archiv-Vermerk), Design:
`DESIGN.md` (Noctalia-Palette für die ganze Anwendung, seit W6 Block E; siehe Fallen), Bedienung: `README.md`.
**Grundplan über das Diktat hinaus** (Textaktionen, Befehlspalette, Linux-Diagnose, Workspaces, Sicherheitsregeln):
`ROADMAP.md`. Textaktionen (Baustein 2): `PLAN-actions.md` (Entscheidungen, Protokoll, Stand). Befehlspalette
(Baustein 3): `PLAN-palette.md`. Linux-Diagnose (Baustein 4): `PLAN-diagnose.md` (Entscheidungen, Protokoll, Stand je
Aufgabe), Messung der Modelle `diagnose-ai.md`. Diese drei Pläne beschreiben den Stand unter AwesomeWM (Archiv-Vermerk);
Protokoll und Daemon-Teile gelten weiter.
Kleine Funktionen und freie Modellwahl über mehrere Engines samt CPU-Weg (Bausteine 7 und 8, nur Plan) sowie die Messung
des GlobalShortcuts-Portals: `PLAN-features.md`.
## Phase 1 am 27.12.2026

Auf `main` bei `7e0dd2b` laufen Umschreiben, Textaktionen, Palette und Diagnose als eigene Programme.
Die Blöcke 1 bis 11, 12a bis 12d und 13 sind integriert. Die Paketrezepte sind vorbereitet.
Die [Konfiguration](../interfaces/configuration.md) lässt sich auf Wunsch mit `dictate config migrate` aufteilen.
Block 12e trennt die Werkzeugtypen von der Diktatkonfiguration und den Fenstern.
Für die [Abnahme](../../PLAN-phase-1-core-split.md#block-14-phase-1-acceptance) fehlen noch die vollständigen Laufnachweise
und der Test auf dem echten Desktop. Der folgende Stand vom November ist historisch.

## Stand (26.11.2026)

- **Phase 6 (Wayland unter niri) abgeschlossen:** W0–W7 samt W6-Nachzug gemergt (`main` `6863c6a`), gepusht,
  installiert und am 23.11. von Daniel live abgenommen (Entscheidung 23). Geschichte, Entscheidungen 1–23 und die
  Liste „nicht belegt, beobachten“: `PLAN-wayland.md` (Kopf, 6h „Live-Abnahme W2–W6“, Abschnitt 7).
- **Aufbau:** `dictate` (`daemon` als Dienst, `transcribe` zum Offline-Test), `dictate-ui` (Overlay als Layer-Fläche,
  Halten über `EVIOCGKEY`, Textausgabe, Sperre über logind; die Fenster für Textaktionen, Palette und Diagnose sind seit Block 9c, 10c und 11b eigene Programme `dictate-*-panel`),
  `dictate-settings` (Einstellungsfenster, egui, Noctalia-Farben). AwesomeWM und die X11-Wege sind entfernt (W7, auch
  aus chezmoi und `~`; Reste unter `/home/data/archiv/`); `x11rb` bleibt transitiv über arboard.
- **Bausteine** (`ROADMAP.md`): Textaktionen (`act_*`, `dictate-actions settings`, standardmäßig aus), Befehlspalette (`pal_*`,
  `crates/dictate-palette/`, `dictate-palette settings`, standardmäßig an), Linux-Diagnose (`diag_*`, `crates/dictate-diagnose/` mit 33 lesenden Proben,
  `dictate-diagnose settings`, standardmäßig aus; die drei Fenster öffnet auch die Seite „Tools“). Die Pläne `PLAN-actions.md`, `PLAN-palette.md`, `PLAN-diagnose.md`
  beschreiben den Stand unter AwesomeWM (Archiv); Protokoll und Daemon-Teile gelten weiter.
- **Läuft:** User-Dienste `dictate.service` (`~/.cargo/bin/dictate daemon`) und `dictate-ui.service` (`dictate-ui run`,
  nur in einer Wayland-Sitzung); `niri/dictate-binds.kdl` über chezmoi (gepusht am 23.11.).
- **Härtung der Units** (25.11., `docs/systemd-hardening.md`, englisch, weil die Units darauf verweisen):
  `dictate-ui.service` mit Dateisystem-, Kernel- und Netz-Optionen (`systemd-analyze` offline 9.2 → 1.4),
  `dictate.service` nur mit den Optionen ohne Namespace (9.2 → 5.9), weil die Programme der Diagnose als Kinder des
  Daemons liefen und im Namespace Falsches melden (seit Block 11a unter `dictate-diagnose.service`). Regeln dazu unter „Fallen“. Installiert sind die neuen Units erst,
  wenn Daniel sie nach `~/.config/systemd/user/` kopiert (nur zusammen mit dem passenden `dictate-ui`: ein altes
  startete das Einstellungsfenster in der Sandbox). Beim nächsten AUR-Release installiert der PKGBUILD zusätzlich
  `docs/systemd-hardening.md` nach `/usr/share/doc/dictate/docs/` (der Tarball von 0.1.0 enthält die Seite nicht).
- **Kürzel** (niri): `Mod+E` halten = sprechen, `Mod+Shift+E` freihändig, `Mod+Ctrl+E` abbrechen, `Mod+Ctrl+Shift+E`
  Einstellungen (schwebend), `Mod+I` Textaktionen, `Mod+Shift+I` Diagnose, `Mod+Alt+Space` Befehlspalette (die Suche
  von espanso auf derselben Taste ist abgeschaltet, siehe Fallen).
- **Repository** (seit U5, `PLAN-lizenz.md`): öffentlich auf GitHub `derblub/dictate` (Arbeitsort, kein Spiegel),
  Verlauf beginnt mit einem Start-Commit (H1). Der Verlauf davor liegt privat im archivierten GitLab-Projekt
  (`git@git.pushingpixels.at:daniel/dictate.git`, nur lesen); Commit-Hashes aus der Zeit vor U5 in Plänen, `SPEC-v2.md`
  und dieser Datei gelten nur dort.
- **Lizenz und Veröffentlichung (U1–U5) abgeschlossen** (26.11.2026; Geschichte, Entscheidungen und Belege:
  `PLAN-lizenz.md`): GPL-3.0-or-later mit Zusatzerlaubnis für NVIDIA CUDA (LICENSE, Lizenzkopf in jeder `.rs`-Datei,
  `THIRD-PARTY-LICENSES.txt`), `CONTRIBUTING.md`, `CLA.md`, `SECURITY.md`, CI auf GitHub. Öffentlich seit 24.11.;
  Tag `v0.1.0` mit GitHub-Release und `dictate 0.1.0-1` im AUR (Konto `derblub`) am 24.11.; GitHub Sponsors mit
  `FUNDING.yml` und README-Link (PR #7); README mit Demo-GIFs (PR #9); Ankündigung am 26.11. von Daniel veröffentlicht.
  Die Rohdaten der Prüfläufe (O5) sind am 26.11. gelöscht, die Werkzeuge privat gesichert. Der U5c-Verlauf
  (`u5-stand`) liegt nur als Bundle unter `/home/data/archiv/`.
- Getestet: Mock-Tests, `dictate-ui` im verschachtelten niri (`tests/wayland/run.sh`), Einstellungsfenster gegen den
  Mock im verschachtelten niri (`tests/gui/`), Ende-zu-Ende über eine virtuelle Pulse-Quelle, Claude API live.

## Offen

1. **Lizenz und Veröffentlichung, Reste** (U1–U5 sind abgeschlossen, siehe „Stand“; `PLAN-lizenz.md`): Die
   Anwaltsfragen bleiben ohne Termin offen: CDLA-Permissive-2.0 von webpki-roots neben GPL-3.0 (O2), CLA 1.0 ohne
   anwaltliche Prüfung (G6), Kopplung von `dictate-ui` und niri-ipc (Abschnitt 2 des Plans). Eine Download-Seite gibt es
   erst mit Releases und Builds (V20); bis dahin sind die GitHub-Releases mit Quelltext-Tarball der Download-Ort. Der
   nächste Release folgt „Release und AUR“ unter „Fallen“.
2. **Beobachten** (aus der Live-Abnahme, Liste in `PLAN-wayland.md` 6h): mehrere Monitore, fullscreen/maximized,
   Sperre im Abgang und Weg „Frame gemeldet“ (nur Unit-Test), Hinweis nach echtem unsauberem Boot-Ende, Schwelle
   `CONFIDENT_*` (`crates/dictate-palette/src/resolve.rs`) nach einigen Wochen, `ASK_FRAME` live, Diagnose-Messung mit Symptom und
   mit 33 Proben (`live_eval.rs`; Fall 2 prüft seit W7 die letzte Zeile des temp-loggers statt des Xorg-Logs),
   Prompt-Punkte (t16 knapp über 3×, „Dear Sam“ → „Lieber Sam“), Wackeln von `palette.sh` und `T3: route input method` unter Last (O7: zwei Läufe bei Last 17 mit je anderer Zeitprüfung rot), t18 im Sprachtest. Der Handtest von O6
   (Sperre über logind, Zwischenablage, Emoji, Gruppe „Clipboard and emoji“) ist am 23.11. von Daniel abgenommen.
3. Baustein 5 (Kontext-Workspaces) ist nicht begonnen (`ROADMAP.md`).
   **Bausteine 7 und 8** (kleine Funktionen, Modellwahl mit CPU-Weg) sind am 26.11.2026 geplant, nichts ist gebaut
   (`PLAN-features.md`); Reihenfolge, Abnahme und Daniels Entscheidungen vom 26.11. (Abschnitt 3.4: zwei AUR-Pakete `dictate` und
   `dictate-cpu`, `Mod+Alt+E`, Vorgaben je Funktion, Vorgabe-Modell) stehen dort. **GlobalShortcuts-Portal:**
   auf blub mit niri 26.04 nicht nutzbar (`BindShortcuts` scheitert, gemessen 26.11.: der Provider
   `org.gnome.Settings.GlobalShortcutsProvider` fehlt); niri hat am 07.11.2026 nur die Tastenbelegung gemergt (#4744), noch in
   keinem Release: Wiedervorlage K1b beim nächsten niri-Release (erst ohne, dann mit `gnome-control-center`), bis dahin
   bleibt die Gruppe `input` Voraussetzung.
   **Pakete der Werkzeuge** (Phase 1, Block 13b, 26.12.2026): Rezepte, CI-Bau und Release-Workflow sind im Repo, veröffentlicht ist nichts. Mit dem nächsten
   Release gelten die Schritte in [release](release.md).
4. **Voller Schutz für `dictate.service`**: gebaut in Phase 1, Block 13a (25.12.2026): kein Netz, Dateisystem-Optionen wie
   `dictate-ui.service`, `systemd-analyze` offline 5.9 → 1.2 (`docs/systemd-hardening.md`). Nicht benutzte Systemdienste
   und Eingabegeräte sind in allen Units außer der Diagnose gesperrt. In `/run` sieht jede dieser Units nur, was sie nennt (26.12.2026). Offen bleiben: eine Erlaubnisliste für das Laufzeitverzeichnis des Daemons (eigener Entwurf). Der Schutz von
   `dictate-diagnose.service` selbst: Proben außerhalb der Sandbox starten (etwa als flüchtige Units) ändert den Probenstarter
   (`crates/dictate-diagnose/src/run.rs`: Drossel, Frist, Abholen, Katalog als einzige Schranke) und braucht Entwurf und
   Security-Review. Dazu `MemoryDenyWriteExecute` für
   `dictate-ui` und Daniels Handtest nach dem Installieren der Units (`docs/systemd-hardening.md`, „Open“).
