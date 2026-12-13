# Plan: kleine Funktionen und freie Modellwahl (Bausteine 7 und 8)

Stand 13.12.2026: **v0.3.2 ist veröffentlicht**, **F1 bis F5 (ohne WirePlumber-Regel) sind umgesetzt**, **E0 ist gemessen und
entschieden, E1, E2, E3, E3a, E4, E5, E6 und E7 sind umgesetzt** (E2: PR #19, E3: PR #20, E3a: Vorgabemodell, geführter
Erststart PR #29, treiberlose Abnahme PR #30, AUR-Rezepte `dictate`/`dictate-cpu`, E5: PR #50, E6: PR #52, E7: `dictate bench`). F5 Schritt 2 (WirePlumber-Regel) bleibt zurückgestellt.
Die fünf offenen Entscheidungen aus Abschnitt 3.4 hat Daniel am 26.11.2026 getroffen; sie stehen dort und sind in den
betroffenen Schritten nachgezogen. Dieser Plan gehört zu `ROADMAP.md`
(Bausteine 7 und 8). Er hält fest, was Daniel am 25./26.11. wünschte: das GlobalShortcuts-Portal prüfen (Ergebnis: Abschnitt 1), vier kleine
Funktionen planen (Abschnitt 2) und eine freie Modellwahl über mehrere Erkennungs-Engines samt CPU-Weg planen
(Abschnitt 3). Aufwandsangaben sind grobe Schätzungen von Claude für einen Arbeitstag mit Prüfläufen; sie sind kein
Maßstab für die Entscheidung (Arbeitsweise: fachlich richtige Lösung, nicht die leichtere).

Kennzeichnung wie in `PLAN-wayland.md`: **gemessen** (selbst gelaufen), **gelesen** (Quelltext oder Beschreibung
Dritter, nicht ausgeführt), **abgeleitet** (Schluss daraus), **ungemessen** (offen).

## 1. GlobalShortcuts-Portal auf blub: Messung am 26.11.2026

**Ergebnis: geht auf blub heute nicht.** Der Wunsch war, die Gruppe `input` (liest `/dev/input/event*`, also jeden
Tastendruck) durch das Portal zu ersetzen. Das ist mit niri 26.04 nicht möglich; die `input`-Gruppe bleibt.

| Punkt | Befund | Art |
|---|---|---|
| Umgebung | niri 26.04 (`8ed0da4`), `xdg-desktop-portal` 1.22.1, `-gnome` 51.0, `-gtk` 1.15.3; `niri-portals.conf`: `default=gnome;gtk` | gemessen |
| Frontend | `org.freedesktop.portal.GlobalShortcuts`, Version 2, ist auf dem Session-Bus exportiert (`busctl --user introspect`) | gemessen |
| Backend | `org.freedesktop.impl.portal.desktop.gnome` läuft und exportiert `org.freedesktop.impl.portal.GlobalShortcuts` | gemessen |
| App-ID | Ohne App-ID antwortet `CreateSession` mit `NotAllowed: An app id is required`. Programme außerhalb einer Sandbox brauchen `org.freedesktop.host.portal.Registry.Register(app_id)` **und** eine passende `<app_id>.desktop` in den Anwendungsordnern (sonst „App info not found“). dictate bräuchte also eine Desktop-Datei mit fester App-ID. | gemessen |
| `CreateSession` | mit App-ID: Antwortcode 0, Sitzung entsteht | gemessen |
| `BindShortcuts` | **Antwortcode 2 (Fehler) nach 1 ms.** Mitschnitt zwischen Portal und Backend: das Backend ruft `org.gnome.Settings.GlobalShortcutsProvider.BindShortcuts` auf, der Bus antwortet `ServiceUnknown` („The name is not activatable“), das Backend meldet sofort Code 2. Es folgt weder ein Aufruf an `org.gnome.Shell` noch ein eigener Dialog von `-gnome`. Den Namen besitzt auf blub niemand: `gnome-control-center` ist nicht installiert (gemessen, `pacman -Q`), und in dessen Quelltext liegt der Dienst `org.gnome.Settings.GlobalShortcutsProvider` (gelesen, GNOME/gnome-control-center, Ordner `global-shortcuts-provider`). | gemessen / gelesen |
| niri | besitzt von den `org.gnome.*`-Namen auf dem Session-Bus nur `org.gnome.Mutter.*`, `org.gnome.Shell.Introspect` und `org.gnome.Shell.Screenshot`, **nicht** `org.gnome.Shell`; das Binary enthält keine Zeichenkette „GlobalShortcut“ (0 Treffer) | gemessen |
| Drücken und Loslassen | **nicht prüfbar**: ohne erfolgreichen `BindShortcuts` kommt weder `Activated` noch `Deactivated` | gemessen |

**Vorgehen (Wegwerfskript, ändert nichts):** nur der Session-Bus, keine niri-Einstellung, kein Dienst neu gestartet;
eine Wegwerf-Desktop-Datei `at.example.DictateProbe.desktop` lag für die Dauer des Tests in
`~/.local/share/applications/` und ist wieder entfernt; die Sitzung wurde am Ende mit `Session.Close` geschlossen. Skript,
Ausgabe und Mitschnitt: `/home/data/stt-test/portal-probe/` (`gs_probe.py`, `gs_probe3.out`, `gs_monitor4.log`; der
Mitschnitt enthält Bus-Verkehr und gehört nicht ins Repo).

**Es fehlen zwei Teile, nicht einer.** (1) Der **Provider** `org.gnome.Settings.GlobalShortcutsProvider`: gemessen
fehlend, das ist der Fehler oben. (2) niris Seite der **Tastenbelegung** (`org.gnome.Shell`, `GrabAccelerator`): fehlt in
niri 26.04 (abgeleitet aus dem Binary und dem Bus, der Aufruf kam im Test gar nicht so weit).

**Was upstream passiert (gelesen, nicht getestet):** niri-wm/niri #3587 (eigene Umsetzung des Providers,
Konfig-Abschnitt für Kürzel) wurde geschlossen und durch **#4744** „Implement the GlobalShortcuts portal through
xdg-desktop-portal-gnome“ ersetzt, **gemergt am 07.11.2026** (`b4789dd`). Es ist **nicht in v26.04** (25.04.2026,
neuester Release; `main` liegt 331 Commits voraus). Laut Quelltext des PR implementiert niri **nur Teil (2)**:
`GrabAccelerator`/`UngrabAccelerator` von `org.gnome.Shell`, und sendet `AcceleratorActivated` **und**
`AcceleratorDeactivated` (das Loslassen läuft als eigene Aktion `release`); damit wäre Halten zum Sprechen
grundsätzlich tragbar. Den Provider lässt #4744 bewusst weg: dann zeige `xdg-desktop-portal-gnome` selbst den Dialog
zur Tastenwahl (laut PR-Text läuft das beim Verfasser mit Discord). **Das deckt sich nicht mit dem Mitschnitt oben:**
`-gnome` 51.0 ruft auf blub den Provider, scheitert und fällt weder auf einen eigenen Dialog noch auf
`org.gnome.Shell` zurück. **Ungemessen** bleibt, ob ein niri mit #4744 allein genügt oder zusätzlich
`gnome-control-center` (liefert den Provider auf GNOME) installiert sein muss; das klärt nur der Test K1b.

**Folgen und Wiedervorlage**

- Die `input`-Gruppe bleibt Voraussetzung für das Halten (`EVIOCGKEY`). `PLAN-wayland.md` (Tabelle „Portale“ und
  Abschnitt 3.1, Zeile C) ist entsprechend berichtigt: die Aussage „kein GNOME-Portal-Backend“ stimmte nicht, das Backend
  läuft; es scheitert beim Binden.
- **Wiedervorlage K1b:** sobald ein niri-Release mit #4744 erscheint (oder Daniel niri-git nutzt), dasselbe Skript noch
  einmal laufen lassen, **erst ohne, dann mit `gnome-control-center`** (nur zum Test; Daniel entscheidet über das
  Installieren); zusätzlich ein Tastendruck von Hand mit Zeitstempeln für `Activated` und `Deactivated`.
  Abnahme: `BindShortcuts` Code 0, beide Signale je Druck und Loslassen, `Deactivated` kommt auch, wenn die Taste lange
  gehalten wird und das Fenster wechselt. Bindet es nur mit `gnome-control-center`, ist das eine schwere Abhängigkeit
  (GNOME-Einstellungen) für den Ersatz der Gruppe `input` und gehört vor K2 zu Daniel.
- **K2 (nur wenn K1b besteht):** das Portal als **zusätzlicher, optionaler** Weg für Halten und Umschalten, ohne
  `input`-Gruppe; `EVIOCGKEY` bleibt der Weg, wenn das Portal fehlt. Aufwand grob 3 bis 5 Tage (Desktop-Datei mit App-ID,
  `Registry.Register`, Sitzung mit Wiederherstellung nach Neustart von Portal und niri, Tastenwahl über den Dialog,
  Test im verschachtelten niri mit einem Fake-Backend, Härtung der Unit prüfen). Ein Unterschied bleibt: die
  `niri/dictate-binds.kdl`-Tasten sind dann nicht mehr die Quelle; Hinweis in README und Einstellungen.

## 2. Baustein 7: fünf kleine Funktionen

Jede Funktion bekommt einen eigenen Branch und PR. Vorgeschlagene Reihenfolge: F1, F4, F3, F5, F2 (die letzte berührt
die Härtung der Unit und braucht die meisten Prüfläufe; F5 ist am 30.11.2026 dazugekommen). Gemeinsame Regeln: sichtbare Texte englisch, README und
`CHANGELOG.md` (Unreleased) mitziehen, neue Module von `dictate-ui` in `MODULES` (`sources_stay_apart`), nie Inhalt
loggen (auch nicht mit `DICTATE_DEBUG`), neue `.rs`-Dateien mit dem Lizenzkopf.

### F1 Letztes Diktat erneut einfügen (Kürzel)

**Befund (gelesen):** `Typed` im Daemon (`src/pipeline/mod.rs`) merkt nur Länge, `app_id` und Zeit des letzten getippten
Diktats für „rückgängig“ (`UNDO_WINDOW`), **nie den Text** (bewusst). `dictate-ui` bekommt den Text mit `Event::Final`
und gibt ihn aus. Der Verlauf (`features.history`) ist aus und kein Ersatz.

**Entwurf:** `dictate-ui` merkt den letzten Endtext **nur im Speicher**, unabhängig von `features.history`, und gibt ihn
auf den neuen Steuerbefehl `dictate-ui paste-last` (`src/ui/ctl.rs`) noch einmal über dieselbe Ausgabekette aus
(Eingabemethode → Einfügen, nicht in Terminals und nicht bei unbekannter `app_id` → eigene Tastatur). **Entschieden
(Daniel, 26.11.2026): nur im Arbeitsspeicher, 30 Minuten, nie auf der Platte.** Lebensdauer also höchstens 30 Minuten
nach dem Endtext, kürzer bei dem, was zuerst eintritt: nächster Endtext, Sperre, Ende von `dictate-ui`. Die Frist ist
eine feste Konstante, kein Einstellungswert.

**Abnahme**
1. `dictate-ui paste-last` gibt den letzten Endtext genau einmal aus; zweimal aufgerufen zweimal; nach `Mod+Ctrl+E`
   (Abbruch) bleibt der Text des vorigen Diktats erhalten, ein abgebrochenes Diktat wird nie gemerkt.
2. Stimme der Palette und Textaktionen gelten nicht als Diktat und werden nie gemerkt; das Einfügen sichert und
   stellt die Zwischenablage wie bisher her (`clip.rs`, Regeln zu `x-kde-passwordManagerHint: secret` unverändert).
3. Sperre über logind löscht den Speicher; danach meldet `paste-last` im Overlay „nothing to paste“ (englischer Text).
4. **30 Minuten:** nach Ablauf wird der Text **verworfen** (Zeitgeber, nicht nur beim nächsten Aufruf ignoriert), danach
   meldet `paste-last` „nothing to paste“; Test mit eingespeister Uhr: bei 29:59 wird ausgegeben, bei 30:01 nicht mehr,
   und der Speicher ist leer.
5. **Nie auf der Platte:** kein Schreibpfad für den Text (Test: Zustands-, Cache- und Laufzeitordner von `dictate-ui` sind
   nach Merken und Ausgeben unverändert), nicht in `history.jsonl`, nicht in der Konfiguration, nicht im Log (Prüfung mit
   den Marker-Wörtern wie in `tests/wayland/run.sh`), nicht im Daemon (kein neues Feld in `Typed`). Auslagern in den Swap
   und Core-Dumps kann ein Prozess allein nicht ausschließen: beim Bau prüfen, ob `dictate-ui.service` `LimitCORE=0`
   bekommt (`docs/systemd-hardening.md`), und die Grenze in der README ehrlich nennen.
6. **Kürzel `Mod+Alt+E`** (Entscheidung Daniel, 26.11.2026) in `niri/dictate-binds.kdl` mit `hotkey-overlay-title`
   (`niri validate -c niri/dictate-binds.kdl`), KDL und Binary nur zusammen installieren. Im Repo ist die Taste frei
   (26.11.2026 geprüft); **beim Bau** noch gegen espanso (`toggle_key`, `search_shortcut`) und niri-coach
   (`coach-binds*.kdl`) prüfen, weil espanso Tasten über evdev vor niri liest.
7. Tests: Wayland-Ausgabetest im verschachtelten niri (`output.sh`: Fenster, Terminal, unbekannte `app_id`),
   `cargo test --release --bin dictate-ui`.

**Prüfschritte:** `fmt,clippy,unit,wayland`. **Aufwand:** grob 1 Tag.

### F2 Medien pausieren, solange man diktiert (MPRIS)

**Entwurf:** `dictate-ui` fragt über gio den Session-Bus (wie `lock.rs` den logind-Bus) nach `org.mpris.MediaPlayer2.*`.
Beginnt eine Aufnahme (nach einer kurzen Halteschwelle, Vorschlag 300 ms, damit ein kurzes Antippen nichts pausiert),
pausiert es genau die Player mit `PlaybackStatus == Playing` (`Pause()`), merkt sich nur diese und setzt nach dem Ende
(Endtext, Abbruch, Sperre, Fehler, Daemon weg) genau diese mit `Play()` fort, **wenn sie noch `Paused` sind**. Kein
`playerctl` als Kindprozess (Kinder erben die Sandbox der Unit; siehe `docs/systemd-hardening.md`). Metadaten (Titel,
Künstler) werden nie gelesen. Einstellung `features.pause_media`; **entschieden (Daniel, 26.11.2026): Vorgabe an**, mit
der Regel „pausiert nur, was gerade spielt, und setzt danach nur fort, was dictate selbst pausiert hat“; in den
Einstellungen abschaltbar.

**Abnahme**
1. Fake-Player auf einem privaten Session-Bus (wie `tests/wayland/fake-logind`): spielend → beim Halten pausiert,
   beim Loslassen fortgesetzt.
2. Ein Player, der schon pausiert war, bleibt unberührt und wird nie fortgesetzt; zwei Player, einer spielend: nur der
   spielende wird angefasst; hat der Nutzer den Player zwischendurch selbst gestartet, wird er nicht noch einmal
   gestartet.
3. Abbruch, Sperre, Fehler im Daemon, Verschwinden des Players (`NameOwnerChanged`) während der Aufnahme: kein Absturz, kein
   hängender Zustand, nur eigene Pausen werden aufgelöst. Ein Absturz von `dictate-ui` mitten in der Aufnahme lässt die
   Wiedergabe pausiert: akzeptiert und im README genannt.
4. Spielernamen, Titel und Zustände stehen nie im Log.
5. Unter der gehärteten Unit gleich: `DICTATE_UI_UNDER_UNIT=1 tests/wayland/run.sh`, `tests/systemd/probe.py dictate-ui`
   (ob der Session-Bus unter den Netz- und Dateisystem-Optionen erreichbar ist, ist **ungemessen**).
6. Schalter mit Beschreibung auf der passenden Einstellungsseite; neue Klickziele über `layout_log::note`.
7. **Vorgabe an:** `FeaturesCfg::default()` und eine Konfigurationsdatei ohne den Schlüssel ergeben `pause_media = true`
   (Unit-Test). Das gilt auch für bestehende Installationen beim Update; darum nennen README und `CHANGELOG.md` das
   Verhalten (auch Videos in Browser-Tabs, soweit sie MPRIS melden) und den Schalter zum Abschalten.

**Prüfschritte:** `fmt,clippy,unit,wayland,gui`. **Aufwand:** grob 2 bis 3 Tage.

**Stand (1.12.2026): gebaut** (Branch `derblub/dictate-f2-mpris`, PR siehe Verlauf). Umsetzung: reiner Automat
`src/ui/media.rs` (Haltefrist 300 ms, Fortsetzen 400 ms nach dem Ende, damit ein Folgediktat die Musik nicht anlaufen
lässt; pro Aufnahme ein Versuch, ein Busauftrag zugleich, Abgleich nach jeder Eingabe), gio-Teil
`src/bin/dictate-ui/mpris.rs` (nur `ListNames`, `GetNameOwner`, `Properties.Get(PlaybackStatus)`, `Pause`, `Play`; alles
asynchron mit 400 ms je Aufruf und 2,5 s je Auftrag, `NO_AUTO_START`, Aufrufe an den eindeutigen Namen des Besitzers; ohne
konfigurierten Session-Bus keine Verbindung, damit gio nicht `dbus-launch` startet; SIGTERM setzt synchron mit höchstens
1,2 s fort). `features.pause_media` (Vorgabe an) in `FeaturesCfg`, `gui::dto::Features` und `OutCfg` (kommt mit `get_config`),
Schalter „Pause media while you dictate“ auf General › Media (Klickziel `general.pause_media`). Auch die Aufnahme der
Palette zählt (das Mikrofon hört die Musik so oder so).
Tests: 12 Automaten-Tests, Config- und DTO-Tests, `tests/wayland/media.sh` (M1–M11, Fake-Player `tests/wayland/fake-mpris`
auf einem eigenen privaten Session-Bus; Wächter, dass nie der echte Bus erreicht wird), `tests/gui/media.sh`,
`tests/systemd/inside.py` mit der neuen Probe „session bus authenticated call ListNames“.
**Härtung:** keine Änderung an den Units (gemessen: Probe unter beiden Units wie ohne Härtung, `dictate-ui` bleibt 1.4,
`dictate` 5.9; `docs/systemd-hardening.md`, Abschnitt „Pausing media over the session bus“).
**Zero Friction (gemessen im verschachtelten niri):** Drücken bis `start` am Daemon 65 ms ohne Hänger, 186 ms mit einem
per SIGSTOP angehaltenen Player, 199 ms mit einem Player, der `Pause` nie beantwortet; Loslassen bis `stop` 87/84/102 ms
(Rauschen der Messung, Schwelle im Test: höchstens +250 ms). Der Standardweg hat keinen neuen Schritt und kein neues Feld.
**Nicht belegt:** Handtest mit einem echten Player (Firefox-Tab, Spotify, mpv) unter dem installierten `dictate-ui.service`
(Daniel am Ende, wie vereinbart).

### F3 Verlauf mit Suche und kurzer Aufbewahrung

**Befund (gelesen):** `features.history` ist aus (Sicherheitsregel in `ROADMAP.md`: Verlauf nur auf Wunsch).
`history.jsonl` (`ts`, `app`, `raw`, `text`, Datei 0600, Ordner 0700) wird nur durch `history.max_entries` (200)
gekürzt; Anfragen `History { limit }` und `HistoryClear`; die Seite „History“ zeigt eine Liste ohne Suche.
Endtexte der Palette stehen nie darin.

**Entwurf:** `history.retention_days` (Vorgabe 7, 0 = nur `max_entries`); gekürzt wird beim Start, beim Anhängen
und beim Lesen (atomar: temporäre Datei mit 0600, dann `rename`). Die Suche läuft **lokal im Daemon**
(`History { query, limit }`, Teilzeichenkette, Groß/klein egal, über `raw` und `text`) und der Suchbegriff wird nie
geloggt. Die Seite zeigt ein Suchfeld und Rohtext gegen Text; einzelne Einträge lassen sich löschen. **Entschieden
(Daniel, 26.11.2026): `features.history` bleibt aus; eingeschaltet gelten 7 Tage Aufbewahrung, alles lokal** (kein
Netz, Datei 0600, Ordner 0700).

**Abnahme**
1. Eintrag älter als `retention_days` ist nach Start, nach dem nächsten Anhängen und bei jedem Lesen weg
   (Uhr im Test eingespeist); `max_entries` gilt zusätzlich.
2. Suche trifft in `raw` und `text`, ignoriert Groß/klein, liefert höchstens `limit` Treffer neueste zuerst; leere Suche =
   bisheriges Verhalten.
3. Datei 0600, Ordner 0700 bleiben nach jedem Umschreiben; ein Absturz beim Umschreiben lässt die alte Datei ganz
   (Test: Abbruch vor `rename`).
4. Weder Suchbegriff noch Treffer erscheinen im Log (Test wie `reports_and_probe_output_never_reach_the_log`).
5. `validate` prüft `retention_days` (Bereich, Vorschlag 0 bis 3650); Vorgaben: `features.history` aus,
   `retention_days` 7 (Unit-Test auf `Config::default()`); `dictate-settings` zeigt Feld, Suchfeld und Löschen;
   `HistoryClear` löscht alles wie bisher.
6. Tests: Unit-Tests in `src/pipeline/history.rs`, Protokolltest (`tests/daemon_protocol.rs`), Schritt `gui` mit Lage-Log.

**Prüfschritte:** `fmt,clippy,unit,gui`. **Aufwand:** grob 2 bis 3 Tage.

**Stand (30.11.2026, umgesetzt):** `src/pipeline/history.rs` (`Policy`, `prune`, `entries(query, …)`, `delete`, Uhr
eingespeist), `history.retention_days` (Vorgabe 7, 0 bis 3650) in `src/config.rs` und `src/gui/dto.rs`, Anfragen
`history { query, limit }` und `history_delete { id }` (`src/protocol.rs`), Kürzen im Daemon (`sweep_history`: beim
Start, bei geänderter Einstellung, stündlich; dazu beim Anhängen und Lesen), Seite „History“ mit Tage-Feld, Suchfeld,
Umschalter Text/Rohtext und „Delete“ je Eintrag. Abweichungen und Ergänzungen zum Entwurf:
- **Kennung eines Eintrags** für `history_delete` ist ein FNV-1a-Hash der Zeile, beim Lesen berechnet; die Datei
  bekommt kein neues Feld, alte Dateien laufen unverändert weiter. Zeilen mit gleichem Inhalt teilen sich die Kennung.
- **Ausgeschaltet** legt nichts an (Test: kein Verzeichnis, keine Datei), liest nichts und gibt eine leere Liste. Eine
  schon vorhandene Datei wird trotzdem nach `retention_days` gekürzt (Start, Einstellungsänderung, stündlich), damit
  Gespeichertes nicht länger als 7 Tage bleibt; „Clear history“ löscht sie sofort. Ausschalten löscht nichts von selbst.
- Ein Eintrag mit unlesbarem Zeitstempel gilt bei gesetzter Aufbewahrung als abgelaufen; bleibt nichts übrig, wird die
  Datei entfernt. Eine liegengebliebene `history.jsonl.tmp` wird beim nächsten Kürzen oder Löschen entfernt.
- Suchbegriff höchstens 200 Zeichen, serverseitig; Feld `query` steht in `REQUEST_FIELDS` (Fehlermeldungen nennen nie den Wert).
- Tests: `src/pipeline/history.rs` (Uhr, Suche, Abbruch vor `rename`, 0600/0700, Löschen), `src/protocol.rs`,
  `tests/daemon_pipeline.rs` (Vorgaben, aus = keine Datei, Daemon-Ablauf), `tests/daemon_history_log.rs` (kein Inhalt
  im Log, TRACE-Mitschnitt), `tests/gui/history.sh` (Suche, Löschen, Tage über den Injektor).

### F4 `dictate transcribe <Datei>` für Audiodateien

**Befund (gelesen):** `transcribe_batch` (`src/main.rs`) liest über `wav::read_16k_mono` (hound) nur WAV mit 16 kHz Mono.

**Entwurf:** Dekodieren und Umrechnen in reinem Rust, **kein ffmpeg als Kindprozess**: `symphonia` (MPL-2.0, steht in
`deny.toml`) für WAV (beliebige Rate, Kanäle, 16/24/32 Bit, Float), FLAC, MP3, Ogg Vorbis und die Container, die es
beherrscht (M4A/AAC, WebM; **Opus ist ungeprüft** und im Spike zu klären), `rubato` (MIT) auf 16 kHz, Mittelung auf
Mono. Ausgabe wie bisher: Text auf stdout, Zeiten und Ladezeit auf stderr. Bisher geht die ganze Datei in **einem**
Aufruf an die Engine (whisper.cpp arbeitet 30-Sekunden-Fenster ab); ob lange Dateien (zig Minuten) eine Zerlegung über
die VAD-Bereiche (`speech_ranges`) brauchen (Speicher, Wiederholungsschleifen), klärt ein Test mit einer langen
synthetischen Datei, bevor das Verhalten festgelegt wird.

**Abnahme**
1. WAV in anderen Raten, Kanälen und Bittiefen, FLAC, MP3, Ogg Vorbis ergeben dieselben Abtastwerte (Toleranz je
   Codec) und dieselbe Dauer (±1 Frame) wie die Referenz; synthetische Fixtures (Töne, Rauschen, wenige KB, selbst
   erzeugt), keine Aufnahmen von Personen.
2. Nicht unterstützte, beschädigte, abgeschnittene oder sehr große Dateien liefern eine klare Fehlermeldung mit Exit-Code
   ungleich 0, nie Absturz oder unbegrenzten Speicher (Grenzen für Dauer und Größe, eigene Tests mit präparierten
   Dateien).
3. Das Ergebnis der vorhandenen 16-kHz-WAV-Sätze bleibt bit-gleich (`speech`-Schritt unverändert).
4. Neue Abhängigkeiten über `scripts/third-party-licenses.py`, Schritt `licenses` und `cargo deny` grün; Lizenztexte aus
   dem Upstream laut Regel „Drittlizenzen“.
5. README: unterstützte Formate und Grenzen.

**Stand (30.11.2026, umgesetzt):** `src/decode.rs` (symphonia 0.5, rubato 5, Lizenztexte unter `licenses/upstream/symphonia-0.5.5`),
Tests `tests/decode.rs` mit Fixtures `tests/audio_fixtures/`. 16-kHz-Mono-WAV geht weiter über hound (bit-gleich,
Schritt `speech` grün). Grenzen: 2 Stunden und 2 GiB je Datei; das Resampling läuft in Blöcken, der Speicher folgt dem
16-kHz-Ergebnis. **Opus** ist mit symphonia 0.5 nicht lesbar (Fehlermeldung mit ffmpeg-Hinweis, getestet). Lange Datei
gemessen: 9:10 min Testsatz-Wiederholung als FLAC 44,1 kHz Stereo, ein Aufruf an die Engine, 14 s, Wortzahl wie die
Wiederholungen (1040 von 1075 erwartet, kein Verlust, keine Schleife): **keine Zerlegung über die VAD nötig**. Die
Verschiebung durch die ganzzahlig gerundete Verzögerung des Resamplers beträgt höchstens etwa ein Sample.

**Prüfschritte:** `fmt,licenses,clippy,unit`, dazu `speech` (nur wenn `wav.rs` oder der Pfad der Engine berührt wird).
**Aufwand:** grob 1 bis 2 Tage.

### F5 Erste Silbe geht verloren: Wecken der Audioquelle (PipeWire)

Hinweis zur Nummer: Daniel nannte den Baustein am 26.11.2026 „F4“; diese Nummer trägt hier schon `transcribe`, darum
heißt er im Plan F5.

**Befund (Vermutung, zu messen):** Das Mikrofon öffnet erst beim Tastendruck. Schläft die Quelle (PipeWire suspendiert
unbenutzte Quellen, besonders bei Bluetooth), vergeht Zeit bis zum ersten Sample, und der Anfang des Satzes fehlt.

**Schritte (in dieser Reihenfolge)**
1. **Messen:** Zeit von Tastendruck bis zum ersten Sample bei eingebautem Mikrofon, USB und Bluetooth, je kalt
   (Quelle suspendiert) und warm. Ergebnis als Datei unter `$DICTATE_TEST_ROOT`; Bluetooth und USB braucht Daniels Geräte,
   bei Bedarf per `ask` an nox.
2. **Standard:** die Quelle nicht einschlafen lassen (PipeWire-Einstellung `session.suspend-timeout-seconds`/WirePlumber
   für die gewählte Quelle, nur wirksam solange dictate läuft oder als Hinweis in der README; Weg nach der Messung
   festlegen), das Mikrofon bleibt aber nur während des Diktats offen.
3. **Vorlauf-Puffer** als einschaltbare Option (Vorgabe **aus**): das Mikrofon ist dann dauerhaft offen und ein
   Ringpuffer von wenigen hundert Millisekunden geht dem Diktat voran. Klarer Hinweis in den Einstellungen und in der
   README (Mikrofon dauerhaft offen, Anzeige des Systems), nichts verlässt den Arbeitsspeicher, nichts wird ohne
   Tastendruck erkannt oder gespeichert.

**Messung (02.12.2026):** `scripts/measure-audio-start.py` misst ab dem Öffnen über libpulse-simple bis zum
ersten gelesenen 20-ms-Block mit einem 1050-Hz-Testton. Je fünf Öffnungen aus `SUSPENDED` (kalt) und `IDLE`
(warm). Logitech BRIO, Median/Maximum: **67,5/85,1 ms kalt**, **45,6/46,3 ms warm**. Am eingebauten
Analogeingang meldete PipeWire den Mikrofonport als nicht verfügbar. Die ersten Blöcke kamen nach
52,9/63,7 ms kalt und 50,9/57,3 ms warm, enthielten aber in keinem Versuch ein Signal. Die CSV-Dateien
liegen unter `$DICTATE_TEST_ROOT/logs/f5/`. Für die akustische Messung am Analogeingang fehlt ein
angeschlossenes Mikrofon, für Bluetooth ein Termin mit verbundenem Gerät.

**Entscheidung (02.12.2026):** Daniel diktiert meistens mit der BRIO. Die rund 22 ms Differenz zwischen
kalten und warmen Starts erklären allein keine verlorene Silbe. Die WirePlumber-Regel ist zurückgestellt.
Als Nächstes wurde die Aufnahme vom Kürzel bis zum Erkenner gemessen.

Mit `DICTATE_LOG=warn,dictate_capture=debug` protokollieren Daemon und Oberfläche die Stationen vom
Kürzel-Socket bis zur ersten Whisper-Eingabe. `dictate_capture_levels=debug` ergänzt die ersten bis zu
32 Blockpegel zum Abgleich mit einer Testaufnahme.

**Messung vom Kürzel bis zum Erkenner (02.12.2026):** Im isolierten niri unter Xvfb und mit einer virtuellen
Pulse-Quelle brauchte der Start vom eingespeisten Tastendruck bis zum ersten Block 82,7/104,5 ms
(Median/Maximum, zehn Läufe mit Wiedergabe beim Tastendruck). Davon entfielen 40,0/65,2 ms auf den Weg
bis zum Kürzel-Socket. Die Aufnahme begann 33,7/42,6 ms nach Beginn der Testdatei, Whisper erkannte das
erste Wort in sieben von zehn Läufen. Bei Wiedergabe nach dem ersten gelesenen Block war es in zehn
von zehn Läufen dabei. In beiden Reihen begann der erste finale Whisper-Ausschnitt bei Sample null
der Aufnahme.

Mit 250 ms zusätzlicher Wartezeit bei der synchronen niri-Fokusabfrage fehlten 293,2/303,9 ms bereits
vor der Aufnahme. Das erste Wort fehlte in allen zehn Läufen. Einmal nahm der finale VAD-Schnitt
weitere 30 ms weg. Bei einem separaten, absichtlich auf 220 ms gekürzten Fragment ließ Silero in vier
von zehn Läufen gar keinen Block zu Whisper durch. Der 420-ms-Ausschnitt mit dem vollständigen ersten
Wort kam in zehn von zehn Läufen durch. Die Zeiten je Station und die Versuchsreihen stehen im PR
und unter `$DICTATE_TEST_ROOT/logs/f5/`.

**Vorschlag:** Die Aufnahme gleich beim Start anstoßen und die Fokusabfrage parallel ausführen.
Die Audioanfänge bis zur Profilwahl puffern, damit der Erkenner weiter das Profil des gewählten
Fensters verwendet. Dafür mit Tests für verzögerte Fokusantwort und Abbruch 1–2 Tage einplanen.
Danach den Start des Kürzel-Clients und die Dauer bis zum ersten Block erneut messen. Die Ursache
und die Größe des Ausfalls in Daniels Alltagssitzung sind noch offen.

**Schritt 3 gebaut (03.12.2026, PR #40; Daniel am 03.12.: „Schritt 3 jetzt bauen“, ohne WirePlumber-Regel):**
`features.preroll` (Standard **aus**, Einstellungen › Audio › Lead-in, README „Lead-in: keep the microphone open“).
Bei „an“ liegt im Daemon ein dauerhaft offener Stream (`src/preroll.rs`, `Standing`), dessen Ring die letzten **500 ms**
nur im Arbeitsspeicher hält. Der Tastendruck setzt den Ring in derselben Sperre vor die Aufnahme, in der die Weiche auf
„Sitzung“ umstellt (kein zweiter Stream, darum weder Lücke noch doppeltes Sample); nach der Sitzung wird der Ring geleert.
Begründung für 500 ms: Tastendruck bis erster Block 52 bis 74 ms (PR #38), kalter USB-Start bis 85 ms (BRIO, Messung vom
02.12.), langsame Fokusabfrage bis 250 ms; die Länge ist fest, der Plan sah keine Einstellung vor.

- **Lebt der Strom nicht** (Fehler gemeldet, noch kein Block, nicht mehr im Takt des Servers), öffnet der Tastendruck frisch
  wie bei „aus“, aber **mit geprüfter Quelle** (`AudioSource::open_pinned`, siehe unten), und der Daemon ersetzt den
  Dauerstream danach; nach einem Fehler öffnet er mit wachsender Wartezeit (1 s bis 15 s) neu, ohne Fehlerzustand und ohne
  Meldung an die Oberfläche. Ein Wechsel der Einstellung oder der Quelle schließt und öffnet ihn; **„aus“ und neue Quelle
  gelten, sobald die Aufnahme zu Ende ist** (`sync_standing` liest die aufgeschobene Konfiguration), nicht erst nach dem
  Finalisieren; geöffnet wird nie in einer Sitzung.
- **Durchsicht der Fassung vom 03.12. (Codex, `review-pr40.md`: „fix first“, 2 Blocker, 4 wichtige Befunde) und die Antworten:**
  1. *Falsches Mikrofon (Blocker).* Gemessen am 03.12. mit PipeWire 1.6.12 auf einem privaten Server nur mit virtuellen Geräten:
     eine Quelle, die es nicht gibt, legt pipewire-pulse beim Öffnen still auf die Standardquelle, auch mit `DONT_MOVE`;
     verschwindet das Gerät unter einem Stream ohne `DONT_MOVE`, wird er verschoben (der Move-Rückruf und `get_device_name` nennen
     die neue Quelle, wahrheitsgemäß); mit `DONT_MOVE` endet er mit einem Fehler, und `move-source-output` wird verweigert
     (`Invalid argument`); die Standardquelle zu wechseln, bewegt einen gepinnten Stream nicht, einen ungepinnten verschiebt sie sofort (Move-Rückruf);
     der Server meldet den Wechsel als Ereignis `SERVER` (Korrektur am 03.12. in Runde 2: die Fassung dieses Satzes behauptete das
     Gegenteil). Darum `src/pulse_capture.rs` (asynchrones libpulse statt
     `pa_simple`, das weder `DONT_MOVE` setzen noch die Quelle abfragen kann): gewählte Quelle vorher auflösen (gibt es sie
     nicht, entsteht gar kein Stream) und pinnen; kein PCM vor der Bestätigung der Quelle (`get_device_name` und
     Introspektion des eigenen Source-Outputs, erneut alle 5 s); Abweichung = Fehler, der Ring wird geleert, der Daemon öffnet
     nach der Wartezeit neu („wenn die gewählte Quelle zurückkommt“); ohne gewählte Quelle wird `@DEFAULT_SOURCE@` aufgelöst und der Stream auf diesen Namen gepinnt (Runde 2, N3);
     der Reader abonniert `SERVER`, löst bei jedem Ereignis neu auf und wechselt in derselben Verbindung auf die neue
     Standardquelle (`Capture::SourceChanged` leert den Ring; eine laufende Aufnahme geht weiter, N4), und `go_live` fragt den
     Server vorher noch einmal (`Confirmer`, 300 ms, ohne Antwort kein Vorlauf). Eine Anfrage je Minute sichert den Fall ab, dass
     ein Ereignis ausbleibt. Auch der Rückfall beim Tastendruck
     öffnet so (`open_pinned`) und scheitert mit einem Fehler, statt auf ein anderes Mikrofon aufzunehmen. **Offen:** der
     gewöhnliche Weg bei „aus“ (`pa_simple`, wie auf `main`) hat dieselbe Eigenschaft; ihn umzustellen ändert das
     Verhalten von `main` und den Start (neue Messung) und ist nicht Teil dieses PR.
  2. *Aus Proben abgeleitete Debug-Logs (Blocker).* Der Dauerstream und der Vorlauf haben keinen `Tracer` mehr (kein Pegel, keine
     Position des ersten Signals, keine Länge des Rings); `go_live` loggt nur den Zeitpunkt (`stage=lead_in_handover`). Test
     `the_standing_path_has_no_sample_derived_tracing` (Quelltext) und das Log-Mitschneiden auf Stufe TRACE im Test gegen den
     privaten Server. Die Messung des Starts liest für „an“ das Ergebnis aus dem Erkennungstext (erstes Wort), nicht mehr aus
     dem Log.
  3. *Altersgrenze.* Das Alter richtet sich nach der Aufnahmezeit, nicht nach der Länge: `Pace` vergleicht die Ankunft jedes
     Blocks mit dem Takt des Servers (bis 25 ms zu früh, bis 50 ms zu spät; Takt mit 2 s Zeitkonstante nachgeführt, weil der
     Gerätetakt um etwa 100 ppm gegen `CLOCK_BOOTTIME` driftet), sonst ist das Alter nicht belegt: Ring leeren, Block
     verwerfen, bis ein Block wieder im Takt kommt (dann ist ein Rückstau abgebaut). `Ring::take` schneidet die Proben der letzten
     500 ms probengenau; der jüngste Block darf höchstens einen Block plus 50 ms zurückliegen, sonst gilt der Strom als
     hängend (Beispiel der Durchsicht: 500 ms Ring, jüngster Block 200 ms alt = Proben bis 700 ms alt: jetzt kein Vorlauf).
     Ein verspäteter Block wird auf den Zeitpunkt datiert, an dem er nach dem Takt fertig war. Beim Tastendruck wird ein
     Rückstau im Server (Suspend) nicht diktiert: die Sitzung nimmt Blöcke erst an, wenn einer im Takt ankommt.
  4. *Beenden des Streams.* Der Reader hat einen eigenen Thread mit eigener Hauptschleife, die in `poll` wartet und über ein
     Wecksignal sofort aufwacht; `Drop` trennt den Stream bestätigt (höchstens 300 ms), schließt die Verbindung und endet,
     es gibt kein Abkoppeln mehr. `Standing` setzt `retired`, bevor es den Ring leert: ein später ankommender Block füllt den
     Ring nicht neu. Frist ohne Daten 2 s: der Reader meldet selbst einen Fehler, der Daemon erholt sich ohne Tastendruck
     (Test: Server mit `SIGSTOP` anhalten).
  5. *Aus und Stoppgrenze.* `sync_standing` schließt den Stream, sobald die Aufnahme endet (aufgeschobene Konfiguration gilt
     dafür sofort, Test mit langsamer Erkennung). `LiveGuard` merkt sich den Zeitpunkt des Endes und teilt den Block, der ihn
     überspannt: der Teil davor geht an die Sitzung, der ganze Block in den Ring, der alles vor dem Ende verwirft (`floor`);
     nach dem Ende erreicht nichts die Sitzung, und nichts aus der alten Sitzung beginnt die nächste.
  6. *Test gegen den echten Server.* `tests/daemon_preroll_pulse.rs` läuft nur noch gegen einen privaten Server
     (`pulse_common::private_server`: eigener `pipewire`, `wireplumber -p policy`, `pipewire-pulse`, eigener Laufzeitordner,
     kein D-Bus des Users, bricht ab, wenn er ein anderes als ein virtuelles Gerät kennt) und prüft die **Zahl der
     Aufnahme-Streams und ihre Quelle**; der gemeinsame `Tap` schreibt den Dauerstream nie mit, `DICTATE_E2E_DUMP` und
     `DICTATE_E2E_PREROLL` schließen einander aus.
- **Kosten** (Leerlauf, eine Minute, virtuelle Quelle, 2 Läufe je Zustand, i7-7700K, nach der Prüfung der Quelle, 03.12.2026):
  Daemon 0,15 und 0,25 % („aus“) gegen 0,33 und 0,6 % („an“) eines Kerns, pipewire 0,2 %, pipewire-pulse 0,3 % dazu, Audio-Thread
  20,4 Aufwachen je Sekunde (Aufwachen des ganzen Daemons schwanken mit der Last des Rechners zu stark: 48 bis 122 „aus“, 69 bis 164 „an“,
  keine Aussage daraus). Mit 10-ms-Blöcken wie in der Aufnahme
  waren es 4,3 % in Summe (1,27 % Daemon, 224 Aufwachen), mit 25 ms 1,6 %, mit 50 ms 0,9 %, mit 100 ms 0,8 %. Darum liest
  der Dauerstream in **50-ms-Blöcken** (`audio::STANDING_FRAGMENT_MS`). Preis: das Ende einer Aufnahme wartet auf den Block, der
  gerade gefüllt wird (`LiveGuard::drop`, wie das `join` der Aufnahme ohne Vorlauf; im Schnitt 25 ms statt 5 ms, höchstens
  80 ms), damit das zuletzt Gesprochene nicht fehlt; der Anfang verliert nichts, weil der Rest nach dem Tastendruck als
  Block der Sitzung ankommt.
- **Messung** (`$DICTATE_TEST_ROOT/logs/f5/schritt3/`, Harness aus PR #38 mit Vorlauf-Messpunkt; erstes Wort aus dem
  Erkennungstext, nicht aus dem Log; „an“ misst die Übergabe des Rings ohne Proben im Log): Runde 1 der Fehlerbehebung
  (03.12.2026, zwei Runden zu je zehn Läufen, abwechselnd „aus“, „an“, mit geprüfter und angehefteter Quelle): erstes Wort bei
  Sprachbeginn gleichzeitig mit dem Tastendruck 10/20 („aus“), **20/20 („an“)**; mit +250 ms Fokusverzögerung 13/20, **20/20**.
  Tastendruck bis erster Block (Median/Maximum): 65 bis 77/102 ms („aus“), 20,6 bis 21,0/29 ms („an“, bis zur Übergabe des Rings).
  Die Zahlen der ersten Fassung (drei Runden gegen PR #38: 23/30, 23/30, 30/30) gelten für die Fassung vor der Durchsicht.
- **Tests:** `src/preroll.rs` (Ring und Takt mit übergebenen Zeiten: Reihenfolge, 500 ms probengenau, Verspätung, Rückstau
  nach Suspend, Drift, Boden; Weiche mit eigener Uhr (`Standing::open_with_clock`): Übergabe lückenlos, Ende genau an der
  Stoppzeit, nichts aus der Sitzung im nächsten Vorlauf, Frist, späte Blöcke nach dem Schließen, Rückstau beim Tastendruck, Fehler;
  Quelltext ohne Ableitungen aus Proben), `tests/daemon_preroll.rs` (aus: kein Stream vor dem Start; an: ein Stream, kein
  zweites `open`, Vorlauf vor dem Diktat; Wechsel zur Laufzeit; neue Quelle; Gerät weg; hängender Stream; Rückfall mit geprüfter
  Quelle; „aus“ und neue Quelle bei langsamer Erkennung), `tests/daemon_preroll_pulse.rs` (privater Server: ein Stream auf der
  gewählten Quelle, fehlende Quelle öffnet nie einen Stream, Quelle weg und zurück, `DONT_MOVE`, Standardquelle, angehaltener
  Server, Log ohne Ableitungen aus Proben), `tests/gui/preroll.sh`.

**Abnahme:** Messwerte je Gerät im Bericht; mit Schritt 2 fehlt in der Messung bei jedem Gerät keine Silbe mehr, oder der
Rest ist belegt und benannt; Schritt 3 hat Test mit Attrappe-Quelle (Puffer vorn im Diktat, kein Puffer bei „aus“) und
ist in der Konfiguration standardmäßig aus (Unit-Test auf `Config::default()`). **Prüfschritte:**
`fmt,clippy,unit,speech` (Audio). **Aufwand:** grob 2 bis 3 Tage plus Geräte-Messung.

## 3. Baustein 8: freie Modellwahl über mehrere Engines (Schirm), darin der CPU-Weg

**Ziel:** Nutzer wählen das Erkennungsmodell frei, auch ohne NVIDIA-Karte. dictate bekommt eine Engine-Abstraktion;
Whisper (whisper.cpp, wie heute) und ONNX Runtime (zuerst Parakeet v3) sind Engines dahinter, wählbar je Profil in
den Einstellungen; ein Modellkatalog mit Metadaten und „eigene Modelldatei“ je Engine; ein Rückfall auf CPU ohne CUDA;
ein Befehl `dictate bench <Modell>`, der auf den eigenen Testsätzen der Nutzer misst.
**Vorgabe-Modell (entschieden, Daniel, 26.11.2026):** ohne CUDA automatisch Parakeet (das Paket `dictate-cpu`), mit GPU
bleibt Whisper die Vorgabe (das Paket `dictate`, wie heute); nach E7 mit mehr Sprechern prüfen, ob das so bleibt
(Zahlen unten).

### 3.1 Messlage vom 26.11.2026 (Parakeet gegen Whisper, gemessen in Python)

Rechner: Intel i7-7700K (4 Kerne, AVX2, ohne AVX-512/VNNI), RTX 3060, 62 GB RAM; dictate-Standard 4 Threads. Modell:
NVIDIA Parakeet TDT 0.6B v3 (CC-BY-4.0; Namensnennung nötig), ONNX-Export `istupakov/parakeet-tdt-0.6b-v3-onnx`, ausgeführt
mit `onnx-asr` 0.12.0 und `onnxruntime-gpu` 1.32.0 (für die CPU-Läufe mit dem CPU-Ausführungsanbieter). **Alle Zahlen stammen aus Python, nicht aus Rust** (Rohdaten, Skripte,
Logs: `/home/data/stt-test/parakeet-bench/`). 21 Aufnahmen (155 s Audio, davon 18 mit Referenz = 221 Wörter, ein Sprecher,
vorgelesen).

| | Whisper large-v3-turbo q5_0, CUDA (heute) | Whisper q5_0, CPU | Parakeet v3 int8, CPU | Parakeet v3 fp32, CPU | Parakeet v3 fp32, CUDA-EP |
|---|---|---|---|---|---|
| Endlauf je Aufnahme, Mittel / p95 | 429 / 555 ms | 32,0 s / 44,8 s | **509 / 1256 ms** | 591 / 1466 ms | 101 / 138 ms |
| RTF (Σ Latenz / Σ Audio) | 0,058 | 4,34 | 0,069 | 0,080 | 0,014 |
| WER, alle 18 Sätze streng | 6,8 % (15/221) | 7,2 % | 9,0 % (20/221) | 7,7 % | 7,7 % |
| WER ohne t04, t11, t12 (vorher festgelegt: gesprochene Daten, Satzzeichenbefehle) | 3,6 % (7/192) | 4,2 % | 6,8 % (13/192) | 3,6 % | 3,6 % |
| Live: Neuberechnung einer wachsenden Phrase, Median je Länge 1–2 / 2–4 / 4–8 / 8–15 s | 91 / 78 / 116 / 223 ms | 5,1–6,7 s | 172 / 294 / 405 / 746 ms | 237 / 303 / 535 / 898 ms | 101 / 98 / 124 / 125 ms |
| Anteil der Läufe im Takt von 250 ms (dieselben Längen) | 100 / 100 / 94 / 69 % | 0 % | 100 / 38 / 0 / 0 % | 50 / 0 / 0 / 0 % | 100 / 100 / 100 / 100 % |
| Datei auf der Platte | 574 MB | 574 MB | 671 MB | 2551 MB | 2551 MB |
| RAM-Spitze / VRAM-Spitze | 707 MB / 1152 MiB | 1218 MB / 0 | 1561 MB / 0 | 2794 MB / 0 | 1774 MB / 3618 MiB |
| Laden, warm im Seiten-Cache | 0,36 s | 0,16 s | 1,34 s | 1,47 s | 0,91 s |

221 Wörter von einem Sprecher sind zu wenig, um Engines zu reihen: gelesen wird die Richtung, nicht die Nachkommastelle.
(Der Bericht enthält noch eine nachträglich gewählte Sicht, die Whisper begünstigt; sie ist hier nicht benutzt.)

**Folgerungen (abgeleitet):**
- Whisper large-v3-turbo auf der CPU ist für Diktat **nicht brauchbar** (RTF 4,3; jede Live-Vorschau 5 bis 7 s).
- Parakeet **int8 auf der CPU trägt Diktat mit Einschränkungen**: Endläufe von 5 bis 8 s Sprache brauchen 0,3 bis 0,5 s,
  30 s etwa 2,3 s (4 Threads, i7-7700K). Die **Live-Vorschau** hält den Takt von 250 ms nur bis etwa **2 s** neu berechneter
  Audio (172 ms Median bei 1–2 s, 294 ms bei 2–4 s); darüber braucht sie ein gedeckeltes Fenster von etwa 2 bis 3 s
  mit festem Text davor (Entwurfsänderung in `stream.rs`, kein Parameter), sonst aktualisiert sich das Overlay mit
  2 bis 4 Hz, ab 8 s mit etwa 1 Hz.
- Auf der GPU ist Parakeet im Endlauf 4-mal schneller (101 gegen 429 ms), in der Live-Vorschau nur bei Phrasen über etwa
  8 s vorn; beide halten dort den Takt. Der Gewinn ist Luft, keine neue Fähigkeit. Whisper bleibt dort Vorgabe.
- int8 kostet Genauigkeit gegenüber fp32 (6,8 % gegen 3,6 % in der vorher festgelegten Sicht); ob das für Nutzer ohne GPU
  tragbar ist, ist die offene Frage (E3).

### 3.2 Grenzen von Parakeet (Messung und Bau)

- **Kein Vokabular-Hinweis:** `vocabulary.terms` (geht bei Whisper als Prompt ein) wirkt nicht; `vocabulary.replacements`
  wirken weiter, sie laufen nach der Erkennung.
- **Kein Sprachhinweis:** die Sprache wird erkannt; eine Ein-Wort-Aufnahme („Ja.“) wurde als „Yeah.“ erkannt (t02).
  Profile mit fester Sprache (`ProfileCfg::language`) wirken dort nicht.
- **Kein Streaming-Modus** in diesem Export: jede Live-Vorschau kodiert das ganze Präfix neu (siehe 3.1).
- **Erster Durchlauf ist langsam** (Planung je neuer Eingabelänge; die erste Runde über alle 21 Aufnahmen brauchte
  10,2 s, bei Whisper-CUDA kostete die erste Aufnahme 0,4 s); Aufwärmen beim Laden einplanen. Auf der GPU kosten neue
  Längen etwa 80 ms zusätzlich; Auffüllen auf feste Längenstufen würde das wohl beseitigen (ungemessen).
- **CUDA-Ausführungsanbieter** braucht **cuDNN 9** zusätzlich zu CUDA (Arch: Paket `cudnn` in `extra`, auf blub
  **nicht installiert**; die Messung nutzte das PyPI-Rad `nvidia-cudnn-cu13`). Die Zusatzerlaubnis in `LICENSE` nennt
  nur Bibliotheken des CUDA Toolkits und den Treiber; **cuDNN hat eine eigene Lizenz** und ist ein offener
  Lizenzpunkt (Teil der Anwaltsfragen). Der Umfang von Baustein 8 ist deshalb der **CPU-Ausführungsanbieter**; die
  GPU-Variante für Parakeet folgt erst nach Klärung (E9).
- **Nicht gemessen:** Sprachwechsel innerhalb eines Satzes, mehrere Sprecher, Spontansprache, leise Mikrofone
  (die Verstärkung `gain.rs` bleibt vorgeschaltet), Stille und Pausen (Silero-VAD bleibt davor), schnellere CPUs mit
  VNNI oder mehr Kernen, Parakeet mit 8 Threads.

### 3.3 Schritte, Abnahme, Aufwand

Reihenfolge ist die Abhängigkeit. Jeder Schritt ein Branch und PR; die volle Suite läuft einmal am Ende.

**E0 Messung in Rust (eigener Schritt mit festem Budget, Ergebnis als Datei, vor jedem Bau).**
**Entschieden (Daniel, 26.11.2026):** E0 baut und misst **beide** Bibliotheken, `ort` und `sherpa-onnx`, an **einem Satz**;
danach wählt Daniels Assistent nach den Zahlen (Daniel hat die Wahl übertragen). Kriterien in dieser Reihenfolge:
(1) **AUR-Bau ohne fremde Binärdateien**: nichts Vorkompiliertes beim Bau laden, gebunden wird gegen das Systempaket
`onnxruntime-cpu` (`extra`) oder aus Quelltext; (2) **Aufwand für den Decoder**: Parakeet v3 braucht einen TDT-Decoder und
die Merkmalsberechnung, bei `ort` (`2.0.0-rc.15` auf crates.io, MIT OR Apache-2.0; die Standard-Features laden beim Bau
vorkompilierte ONNX-Runtime-Bibliotheken herunter) wohl eigener Code, bei `sherpa-onnx` (Rust-Crate 2.0.3, Apache-2.0)
**in E0 zu prüfen**, ob beides mitgeliefert wird; (3) **Latenz**.
*Ablauf:* ein Satz aus `tests/speech/testset.tsv` (beim Bau festlegen), Parakeet v3 int8, CPU, 4 Threads, je Bibliothek
ein kleines Wegwerfprogramm außerhalb des Repos.
*Abnahme:* je Bibliothek: gleiches Transkript wie `onnx-asr` für diesen Satz (Abweichungen je Wort aufgelistet);
Endlauf warm, gemessen gegen die Python-Zahl desselben Satzes (ein Satz trennt nur grobe Unterschiede, etwa ab dem Faktor
1,5; die genaue Messung folgt in E3 mit allen 18 Sätzen); Bau im Container `archlinux:latest` ohne Netz nach `cargo fetch`
und ohne heruntergeladene Binärdateien (Kriterium 1 mit Beleg); Aufwandsschätzung für den Decoder (Zeilen, Tage);
Erstbauzeit, Binärgröße, Lizenz- und `licenses`-Befund; Ergebnis als Datei unter `$DICTATE_TEST_ROOT`. *Halt:* nach zwei
erfolglosen Ansätzen je Bibliothek melden. **Aufwand:** 1 bis 2 Tage.
**Ergebnis (gemessen 01.12.2026, i7-7700K, 4 Threads, drei Aufnahmen t02/t05/t18; Wegwerfprogramme außerhalb des Repos):**
**`ort` (`=2.0.0-rc.15`, `default-features = false`, Features `std` + `pkg-config`) gegen das System-`onnxruntime`.**
- *Kriterium 1:* Bau in `archlinux:latest` ohne Netz nach `cargo fetch` in **6,5 s**, **+5 Crates** (ort, ort-sys, ndarray,
  matrixmultiply, rawpointer), `cargo deny check licenses` grün ohne Änderung an `deny.toml`, kein Fremdbinary (gebunden wird
  `libonnxruntime.so.1` aus dem Systempaket). `sherpa-onnx` baut offline nur mit eigenem C++-Bau (**169 s**, 16 gepinnte
  Tarballs, **+40 Crates**, `deny.toml` müsste erweitert werden, C++-Lizenzen von Hand) und **lädt das Katalog-Modell nicht**
  (anderer Export, `vocab_size` fehlt in den Metadaten); die Vorgabe der Crate lädt beim Bau ein vorkompiliertes Archiv.
- *Kriterium 2:* `ort` braucht eigenen Decoder, etwa **100 Zeilen Kern** (Merkmale über das mitgelieferte `nemo128.onnx`,
  TDT-Schleife, Detokenisierer), mit Fehlern und Tests geschätzt 300 Zeilen, 1 bis 2 Tage; er lief beim ersten Durchlauf
  und gab die Transkripte von `onnx-asr` wieder. `sherpa-onnx` braucht fast keinen Code.
- *Kriterium 3:* Gleichstand; t18 (20,6 s) **1,27 bis 1,30 s** (`ort`) gegen 1,36 s (`sherpa-onnx` aus Quelltext).
- *Vorbehalte:* ein Sprecher, drei Aufnahmen; das echte Linken von `ort` in das volle Binary mit `whisper-rs` (CUDA) ist
  **nicht** gebaut (nur Auflösung und Lizenzen geprüft); `rc`-Versionen von `ort` ändern ihre API, darum mit `=` pinnen;
  `ort-sys` verlangt über pkg-config `onnxruntime` ab Nebenversion 17; Rust 1.92 oder neuer (das Repo pinnt 1.95.0).

**E1 Engine-Abstraktion in der Wurzel des Daemons. Umgesetzt (01.12.2026, `src/engine/`).**
Aus dem vorhandenen `Transcriber` (`transcribe`, `speech_ranges`) und `Engine` (whisper-rs) wird ein Trait mit
`load`, `decode_partial`, `decode_final` und einer Beschreibung der Fähigkeiten: `vocabulary_prompt`, `language_hint`,
Kosten einer Vorschau (gemessen beim Laden, daraus wählt `stream.rs` Takt und Fensterlänge), größte sinnvolle
Vorschau-Länge, benötigte Geräte. Das Silero-VAD läuft heute **über whisper-rs** (`WhisperVadContext`, CPU, 1 Thread); es
wird eine eigene Komponente hinter dem Trait und bleibt zunächst dasselbe (jede Engine bekommt es), damit alle
Engines dieselbe Sprachabgrenzung haben.
*Abnahme:* kein Unterschied im Verhalten der Whisper-Engine (`fmt,clippy,unit,speech,gpu` grün, `speech.tsv` im
Rauschen gleich), `whisper_rs` kommt nur noch in einem Modul vor (`grep`), eine Attrappe der Engine testet Daemon und
Stream ohne Modell, die Fähigkeiten steuern Vokabular-Prompt, Sprachhinweis und Vorschau-Strategie. **Aufwand:** 3 bis 5 Tage.
*Umsetzung (Stand):* `src/engine/mod.rs` enthält den Trait `Engine` (`decode_partial`, `decode_final`, `speech_ranges`,
`capabilities`, `set_language`, `warmup`), `Segment`, `DecodeOpts` und `Capabilities` (`vocabulary_prompt`, `language_hint`,
`preview_window`, `warmup`) sowie `load` als einzige Stelle, die den konkreten Typ nennt; `src/engine/whisper.rs` ist der
Adapter `WhisperEngine` samt Silero-VAD als eigener Struktur und der einzige Ort mit `whisper_rs`. `Streamer`, Daemon,
`simulate` und `transcribe` sprechen nur noch gegen den Trait; Vokabular-Prompt und Sprachhinweis gehen nur an Engines, die
sie laut `capabilities()` brauchen. Das Verhalten der Whisper-Engine ist unverändert; `audio_ctx` und `beam_size` bleiben
Aufrufparameter (Whisper-Begriffe, andere Engines ignorieren sie). **Verschoben auf E3:** (1) `preview_window` ist als Feld
vorhanden (Whisper: `None`), `stream.rs` wertet es erst mit dem gedeckelten Fenster samt festem Text davor aus (Entwurfsänderung
von 3.1, ohne zweite Engine nicht prüfbar); (2) die beim Laden gemessenen Kosten einer Vorschau (Takt und Fensterlänge) und
„benötigte Geräte“, weil die Messung Whispers Timing änderte; (3) die Silero-VAD läuft weiter über whisper-rs und hängt am
Trait (`speech_ranges`), nicht als eigene, engine-unabhängige Komponente.

**E2 Bau ohne CUDA (Cargo-Feature `cuda`, Vorgabe an).**
`whisper-rs` hängt heute fest an `features = ["cuda"]`; `cuda` wird ein Feature von dictate, das durchgereicht wird.
*Abnahme:* `cargo build --release --no-default-features --features ui,gui` (Namen beim Bau festlegen) gelingt in einem
Container ohne CUDA-Toolkit (`archlinux:latest` ohne Paket `cuda`), `dictate transcribe` läuft mit Whisper auf der
CPU (langsam, aber richtig), ein CI-Job übersetzt diese Fassung. Das bestehende PKGBUILD `dictate` bleibt unverändert
(CUDA, `cuda` und `nvidia-utils` als Abhängigkeiten); das zweite Paket `dictate-cpu` folgt in E3a. whisper.cpp bleibt in
beiden Fassungen eingebaut (Silero-VAD, E1). **Aufwand:** 1 bis 2 Tage.
*Umsetzung (Stand 01.12.2026):* Feature `cuda = ["whisper-rs/cuda"]` in `Cargo.toml`, in `default` enthalten (der Standardbau
ist unverändert); Bau ohne: `--no-default-features --features gui,ui`. CI-Job `cpu` in `ci.yml` (Container ohne das Paket
`cuda`, `DICTATE_CI_NO_CUDA=1` in `scripts/ci-setup-arch.sh`). Das Feature `onnx` mit `ort` kommt erst mit dem Code von E3
(eine ungenutzte Abhängigkeit würde nur Lockfile und Drittlizenzen bewegen).

**E3 ONNX-Engine mit Parakeet v3 int8 (CPU-Ausführungsanbieter).**
Neue Engine hinter dem Trait aus E1, Bibliothek nach E0. Fähigkeiten: kein Vokabular-Prompt, kein Sprachhinweis,
Vorschau mit gedeckeltem Fenster (3.1), Aufwärmen beim Laden. Eigene Schwellen in einer eigenen Datei
(`tests/speech/thresholds-parakeet.tsv`, nach derselben Regel abgeleitet; **die Schwellen von Whisper werden nie
gelockert**).
*Abnahme:* Transkripte der 18 Testsätze auf blub ≈ `onnx-asr`-Lauf; Endlauf 20,6 s ≤ 1,5 s (gemessen 1,26 s in Python);
Live-Vorschau bei einem Fenster von etwa 2 s höchstens 250 ms je Durchlauf (int8 maß 172 ms bei 1–2 s, aber 294 ms bei 2–4 s,
also gilt das Fenster, nicht 3 s); kein Vokabular-Hinweis im Aufruf
(Test), `replacements` wirken; `speech`-Schritt mit der neuen Schwellen-Datei grün; RAM ≤ 2 GB. **Aufwand:** 1 bis 2 Wochen.
*Hinweis aus E0:* Latenz und int8-Ausgabe hängen von der installierten ONNX-Runtime-Version ab. Mit Arch `onnxruntime` 1.29
maß t18 **1,27 bis 1,36 s**, mit ORT 1.32 (gleiche Binärdatei und Modell) **0,96 bis 1,04 s**, und t05 wich in einem Wort ab
(„Awesome-Modul“ statt „A Modul“). Die Schwellen aus E3 gelten darum für die dokumentierte ORT-Version und können mit einem
Arch-Update wandern; gemessen wird auf dem Host, nicht im Container (dort 1,59 s mit `--cpus 4`).

*Umsetzung (Stand 01.12.2026, Branch `derblub/dictate-e3-parakeet`):* Cargo-Feature `onnx` (nicht in `default`; `ort =2.0.0-rc.15`,
`default-features = false`, `std` + `pkg-config`, +5 Crates), `src/engine/parakeet.rs` (einziges Modul mit `ort`: Merkmale über
`nemo128.onnx`, Encoder, TDT-Schleife `greedy` hinter dem Trait `Joint` mit Attrappe getestet, Detokenisierer wie `onnx-asr`,
ein Segment je Wort mit Zeiten in der Vorschau). Die Silero-VAD ist jetzt eine eigene Struktur `SileroVad` in `whisper.rs`, die
beide Engines nutzen. Gewählt wird nach `model`: Datei = Whisper (unverändert), Ordner = Parakeet (bis E4/E5 der einzige Weg);
ohne das Feature meldet ein Ordner einen klaren Fehler. `preview_window` wertet `stream.rs` aus (`Streamer::advance_window`): nur
das letzte Fenster (2 s) wird neu berechnet, Wörter, die vor der letzten Fensterhälfte beginnen, werden fester Text; nur die
Anzeige, der Endlauf sieht die ganze Phrase. Whisper (`preview_window: None`) läuft den alten Weg. Die Umgebung von ONNX Runtime
wird einmal je Prozess angelegt (`ort` lehnt eine zweite ab, auch nach dem Entladen). Drittlizenzen: `scripts/third-party-licenses.py`
nimmt das Feature `onnx` mit auf (kein neuer Upstream-Eintrag nötig, `cargo deny` grün ohne Änderung); CI-Job `onnx`
(`DICTATE_CI_ONNX=1`, Paket `onnxruntime-cpu`, `--no-default-features --features gui,ui,onnx`, prüft `NEEDED libonnxruntime.so.1`
und keine heruntergeladene Bibliothek). Speech-Lauf mit `DICTATE_SPEECH_ENGINE_MODEL=<Ordner>` und eigenen Schwellen
`tests/speech/thresholds-parakeet.tsv` (2 Ladungen × 3 Läufe, Gesamt-CER 0,0261 und 0,0211); Referenz der 18 Sätze aus dem
`onnx-asr`-Lauf: `tests/speech/parakeet-reference.tsv`.
*Gemessen am 01.12.2026 auf blub (Arch `onnxruntime` 1.29, 4 Threads, `tests/engine_parakeet_real.rs`):* 18 Sätze: 7 von 218 Wörtern
weichen vom Python-Lauf (ORT 1.32) ab (t05, t09, t16, t17; ORT-Version, nicht der Decoder); Endlauf t18 (20,6 s) Median 1,30 bis
1,45 s (Grenze 1,5 s, wenig Luft; läuft unter Last darüber); RAM-Spitze 1,74 GB (Grenze 2 GB); Vorschau über 2 s Median 0,23 s
(Grenze 0,25 s, einzelne Läufe bis 0,32 s); im Streamer-Lauf über t18 im Mittel 0,18 s je Vorschau-Durchlauf. Das Linken von `ort`
mit `whisper-rs` und CUDA im selben Binary ist gebaut und läuft (offener Punkt aus E0 erledigt). `replacements` wirken, weil sie
nach der Erkennung laufen; kein Vokabular-Hinweis im Aufruf: Test `batch_prompt_follows_the_capabilities` und der Test des
Fensters (`Windowed` verlangt einen leeren Prompt). *Offen:* Umgebungsvariablen zum Linken auf blub (kein Systempaket
`onnxruntime` installiert: Messung gegen die entpackte Arch-Bibliothek aus dem E0-Ordner); Takt mit mehr Last, Modellkatalog (E4).

**E3a Zweites AUR-Paket `dictate-cpu` (nach E3 und E4).**
**Entschieden (Daniel, 26.11.2026): zwei AUR-Pakete:** `dictate` (CUDA, wie heute) und `dictate-cpu` (ohne CUDA, Parakeet
über ONNX auf der CPU). Der Name `dictate-cpu` ist im AUR frei (26.11.2026 über die AUR-RPC geprüft: nur `dictate`
existiert). Das Paket baut denselben Tag-Tarball ohne das Feature `cuda` (E2), ohne `cuda` und `nvidia-utils` in
`depends` und `makedepends`, mit der ONNX-Laufzeit nach E0 (bei Bindung ans Systempaket `onnxruntime-cpu` als Abhängigkeit),
und hat Parakeet v3 int8 als Vorgabe-Modell (der erste Start bietet den Download des Katalogs aus E4 an; die Vorgabe der
Fassung ohne CUDA steht im Code, nicht in einer Konfigurationsdatei). Beide Pakete installieren dieselben Dateien und
schließen einander aus (`conflicts`; `provides` beim Bau festlegen).
*Abnahme:* `makepkg` im Container `archlinux:latest` ohne die Pakete `cuda` und `nvidia-utils` gelingt; die Binaries
haben keine Abhängigkeit auf CUDA-Bibliotheken (`readelf -d`, `ldd`); `dictate transcribe` und der Daemon laden Parakeet
und erkennen einen Satz auf einem Rechner ohne NVIDIA-Treiber; README, Abschnitt AUR: beide Pakete und wann welches;
`.SRCINFO` nur aus `makepkg --printsrcinfo`. Release-Regel unverändert (`CLAUDE.md`, „Release und AUR“): Tag, GitHub-Release
und AUR-Upload nur mit Daniels Freigabe je Schritt, Bau-Test unter dem Host-Lock. **Aufwand:** 2 bis 3 Tage.

*Erster Teil:* Ein Build mit `onnx` und ohne `cuda` verwendet den Parakeet-int8-Katalogordner als Vorgabe.
Das benötigte Silero-VAD liegt standardmäßig im selben Download-Verzeichnis. Daemon, `dictate transcribe` und
Einstellungen verwenden dieselben Vorgaben; explizite Modellpfade haben Vorrang.
Ein fehlender Vorgabeordner führt zum Download-Hinweis für die Seite „Model“.
*Zweiter Teil (geführter Erststart):* Fehlt das konfigurierte Modell oder Silero-VAD, zeigt `dictate-ui` beim Start
einmalig einen anklickbaren Hinweis im Overlay; Klick, `Mod+E` und `Mod+Shift+E` öffnen über niri direkt
`dictate-settings --page model`. Ohne `--page` öffnet `dictate-settings` auf „Model“, lädt den Katalog auch ohne
laufenden Daemon aus `models::CATALOG` und bietet oben ein Banner mit „Download default model“, das Vorgabemodell und
Silero-VAD über E4 (Fortschritt, SHA-256) herunterlädt (einheitlich für `dictate` und `dictate-cpu`).
*Dritter Teil (Abnahme ohne NVIDIA-Treiber, 02.12.2026, gemessen):* Im sauberen Container `archlinux:latest` ohne `cuda` und `nvidia-utils` (`onnxruntime-cpu 1.29.0-3`, `pulseaudio 17.0`, `rustc 1.95.0`) gebaut mit `--no-default-features --features gui,ui,onnx`. `readelf -d` und `ldd` zeigen für `dictate`, `dictate-ui` und `dictate-settings` keine Abhängigkeit auf CUDA/NVIDIA-Bibliotheken; `dictate` linkt `libonnxruntime.so.1` und `libpulse*.so.0`, ohne mitgelieferte `.so` in `target/release`. `scripts/verify-no-cuda.sh` bestätigt den Hinweis bei fehlendem Vorgabemodell, die CLI-Erkennung (Batch und `--stream`) sowie den Daemon über eine Pulse-Nullsenke (`module-null-sink`) mit den Vorgaben Parakeet int8 und Silero-VAD (`t01.wav`: „Test eins, zwei, drei.“; `t03.wav`: „Größere Änderungen übernehmen wir erst nach Rücksprache mit Frau Müller.“). Außerdem zeigen „Model file or folder“ und „Voice activity model“ in `dictate-settings` bei fehlendem Pfad „Not installed“ statt „Unverified“.
*Vierter Teil (AUR-Paketrezepte `dictate` und `dictate-cpu`, 02.12.2026, gemessen):* `packaging/aur/` (`dictate`: `--features onnx`, `onnxruntime-cpu`, `conflicts=('dictate-cpu')`, installiert `docs/systemd-hardening.md`) und `packaging/aur/dictate-cpu/` (`dictate-cpu`: `--no-default-features --features gui,ui,onnx`, `onnxruntime-cpu`, ohne `cuda`/`nvidia-utils`, `provides=('dictate')`, `conflicts=('dictate')`, `dictate-cpu.install`); beide `.SRCINFO` aus `makepkg --printsrcinfo`, beide `sha256sums=('SKIP')` bis zum nächsten Release-Tag (`updpkgsums` bei Tag-Freigabe durch Daniel). `namcap PKGBUILD` zeigt für beide 0 Warnungen/Fehler; `makepkg -s` und `pacman -U` im sauberen `archlinux:latest`-Container bestehen für `dictate-cpu` (ohne `cuda`/`nvidia-utils`; `verify-no-cuda.sh --bin-dir /usr/bin` mit Parakeet auf `t01.wav` bestanden) und `dictate` (`CMAKE_CUDA_ARCHITECTURES=86`; `readelf -d` zeigt `libcublas.so.13`, `libcudart.so.13`, `libcuda.so.1`, `libonnxruntime.so.1`), `namcap` auf beiden `.pkg.tar.zst` zeigt nur die bekannten `dlopen`/`niri`-Hinweise. `README.md` (Abschnitt „Arch Linux (AUR)“) vergleicht beide Pakete samt Einsatzbereich. Release-Tag und AUR-Upload bleiben offen bis zu Daniels Freigabe.

**E4 Modellkatalog mit Metadaten.**
`src/models.rs` hat `CATALOG` (`id`, `file`, `url`, `sha256`, `size`, `note`) für Whisper-Dateien; er wird um `engine`,
Sprachen, Platten-, RAM- und VRAM-Bedarf, Lizenz und Namensnennung erweitert. Modelle mit mehreren Dateien (Parakeet:
Kodierer, Decoder/Joiner, Merkmalsnetz, Vokabular) sind ein Eintrag mit Dateiliste, jede mit SHA-256. Dazu **„eigene
Modelldatei“ je Engine**: Pfad oder Ordner, geprüft auf erwartete Dateien und Größe, in den Einstellungen als
„unverified“ gekennzeichnet (keine Prüfsumme, keine Lizenzangabe).
*Abnahme:* Download und SHA-256-Prüfung wie bisher (`gui/downloads.rs`) für Mehrdateien-Modelle, Abbruch bei falscher
Prüfsumme, Anzeige der Daten im Katalog der Einstellungen, Test mit eigenem Modellordner (Attrappe), Lizenzhinweis
(CC-BY-4.0) in der README und im Katalog. **Aufwand:** 2 bis 3 Tage.

*Erster Teil:* Der vorhandene `model`-Pfad wird beim Laden geprüft. Whisper braucht eine reguläre, nicht leere Datei.
Für Parakeet gilt das für alle vier benötigten Dateien; die vorhandene Auswahl mit Vorrang für int8 gilt weiter.
Tests verwenden Attrappen für gültige, fehlende und leere Dateien. README beschreibt die Dateiprüfung.
*Zweiter Teil:* Der Katalog enthält Engine, Sprachangaben, Plattenbedarf als Summe der Dateigrößen, RAM- und
VRAM-Richtwerte, Lizenz und Namensnennung. Speicherwerte ohne passenden Beleg bleiben offen. Die vier Dateien für
Parakeet int8 stehen mit Größe und SHA-256 im Katalog und verweisen auf eine feste Revision des ONNX-Exports.
Die bisherige `list_models`-Antwort für den Ein-Datei-Download bleibt kompatibel.
*Dritter Teil:* Der Download-Worker prüft die SHA-256-Summe jeder Datei eines Mehrdateien-Modells und meldet den
Gesamtfortschritt. Er veröffentlicht den Zielordner erst nach erfolgreicher Prüfung aller Dateien. Bei Fehler oder
Abbruch räumt er die temporären Dateien auf. Ein Folgelauf entfernt auch temporäre Ordner, die nach einem Prozessabbruch
übrig sind. Ein vollständiger, geprüfter Zielordner wird wiederverwendet. Bei fehlenden oder abweichenden Dateien bleibt
ein vorhandener Zielordner erhalten, und die Meldung nennt die betroffene Datei.
*Vierter Teil:* Die Modellseite zeigt Katalogdaten und bietet den Mehrdateien-Download über den vorhandenen
Download-Knopf an. Vollständige Katalogordner erscheinen unter „Installed“ und können über „Use“ gewählt werden.
Die Einstellungen zeigen „Verified“, wenn ein beim Download erstellter SHA-256-Prüfnachweis vorliegt und die Dateien
weiterhin dieselbe Größe und Änderungszeit haben. Ohne gültigen Nachweis steht „Unverified“. Eine nachträgliche
Hintergrundprüfung für Altbestände ohne Nachweis ist offen.
E3a folgt nach E4.

**E5 Wahl je Profil und in den Einstellungen. Umgesetzt (13.12.2026, PR #50).**
`ProfileCfg` bekommt `model` (leer = globales Modell, wie bei `language`); der Daemon lädt beim ersten Gebrauch und hält
höchstens zwei Engines im Speicher (Vorschlag; ein Wechsel kostet das Laden: 0,36 s Whisper-CUDA, 1,3 s Parakeet, bei
kaltem Cache mehr). Die Einstellungen zeigen die Fähigkeiten der gewählten Engine (Vokabular-Hinweis „not used by this
model“, feste Sprache „detected automatically“).
*Abnahme:* Profil mit eigenem Modell schaltet beim Fensterwechsel sauber um, ohne ein Diktat zu verlieren; Speicher- und
VRAM-Grenzen eingehalten (Test mit Attrappe); Einstellungsseite im Schritt `gui` (Lage-Log); Datei speichert nur Abweichungen. **Aufwand:** 2 bis 3 Tage.

*Umsetzung und festgelegte Regeln (13.12.2026, mit nox abgestimmt):*
- **Konfiguration:** `ProfileCfg::model` (`src/config.rs`, `src/gui/dto.rs`, Vorgabe leer = globales Modell; `Config::render_toml` schreibt nur Abweichungen). `Config::validate` prüft Steuerzeichen und reine Leerzeichen; `Config::validate_save` lehnt die Neuwahl eines Parakeet-Ordners je Profil in einer Fassung ohne `onnx` ab (`profiles[i].model`), lässt bereits gespeicherte unverändert bestehen. `pipeline::profile::model` löst das Profilmodell nur bei eingeschaltetem `features.profiles` auf; Profile ohne eigenes Modell laufen den unveränderten Standardweg.
- **Engine-Cache (Speicher- und VRAM-Grenze):** `EngineCache` in `src/daemon.rs` hält **höchstens zwei Engines insgesamt im Speicher** (`MAX_LOADED_ENGINES = 2`, LRU) **und höchstens eine GPU/CUDA-Engine zugleich im VRAM** (`MAX_GPU_ENGINES = 1`). Verdrängt wird immer **vor** dem Laden, sodass Spitzenwerte weder im RAM noch im VRAM überschritten werden: Whisper-CUDA und Parakeet-CPU bleiben zusammen im Speicher (sofortiger Wechsel), zwei CUDA-Modelle lösen einander sauber ab. `idle_unload_s` entlädt ungenutzte Engines je Modell; Live-Änderungen an `profiles` verwerfen nicht mehr referenzierte Profilmodelle ohne das globale Modell neu zu laden. Audio während Fokusabfrage und Erstladung wird gepuffert, sodass beim Fensterwechsel kein Diktat verloren geht.
- **Fehlendes oder nicht ladbares Profilmodell:** **kein stillschweigender Rückfall auf das globale Modell.** Das betroffene Diktat scheitert mit einer klaren Meldung, die Profil und Modell nennt, und folgt direkt dem bestehenden E3a-Weg für fehlende Modelle (`model_missing: true` und optional `profile` in Antwort und `Event::Error` öffnen in `dictate-ui` direkt `dictate-settings --page model`, keine neue UI). Alle übrigen Profile und das globale Diktat bleiben unberührt. Ein unverändert kaputtes Profilmodell wird mit Datei-Fingerabdruck gemerkt und bei erneuten Versuchen abgewiesen, ohne die laufende Engine erneut zu verdrängen, bis sich Datei oder Konfiguration ändern.
- **Bewusste Protokoll-Abweichung bei `window_start` mit Profilmodellen:** Sobald mindestens ein Profil ein eigenes `model` setzt, wird ein fehlendes globales Modell bei `window_start` erst nach der Fokusantwort als `Event::Error { model_missing: true }` samt abgebrochenem `Final` gemeldet (statt synchron in der `window_start`-Antwort), damit Fenster mit eigenem, funktionierendem Profilmodell weiter diktieren können; `dictate-ui` öffnet in beiden Fällen direkt die Modellseite. Ohne Profilmodelle bleibt der Standardweg einschließlich sofortigem Kaltstart-Laden vor der Fokusantwort unverändert wie auf `main`.
- **Einstellungen und Tests:** `dictate-settings` zeigt auf der Seite **Profiles** (Gruppe „Recognition“) das optionale Feld **Speech model** (Pfadfeld, Auswahl installierter Modelle, „Use global“, Prüfstand und Fähigkeiten), aktualisiert die Hinweise auf **Model**, **Profiles**, **General**, **Vocabulary** und **Recognition** anhand von `engine::capabilities_for_path` („detected automatically“, „not used by this model“), und speichert nur Abweichungen. Tests: `config::tests`, `models::tests`, `engine::tests`, `pipeline::profile::tests`, `daemon::tests::engine_cache_enforces_memory_and_vram_limits_before_loading`, `tests/daemon_profile_models.rs`, `gui::pages::model::tests::capability_hints_reflect_whisper_and_parakeet`, `gui::store::tests::profile_model_saves_only_overrides_and_roundtrips`, sowie `tests/gui/profiles.sh` im Schritt `gui` (Lage-Log).

**E6 Automatischer Rückfall ohne CUDA. Umgesetzt (13.12.2026).**
Mit der Entscheidung vom 26.11.2026 ist **Parakeet in `dictate-cpu` von Anfang an die Vorgabe** (E3a); dort wird keine
Karte gesucht. Für die CUDA-Fassung `dictate` gilt: findet der Start keine CUDA-Karte (oder scheitert das Laden auf der
GPU), wählt der Daemon, **wenn die ONNX-Engine eingebaut und das Parakeet-int8-Modell installiert ist**, dieses; sonst eine
Meldung im Overlay, die auf `dictate-cpu` und den Weg zum Modell hinweist. **Nie stillschweigend Whisper-turbo auf der
CPU** (RTF 4,3). Die Wahl und der Grund stehen in den Einstellungen und im Log (ohne Inhalte).
*Abnahme:* Test mit versteckter GPU (`CUDA_VISIBLE_DEVICES=`) wählt in `dictate` die CPU-Engine; fehlt sie oder das Modell,
kommt eine klare Meldung statt eines Absturzes; die GPU-Fassung bleibt, wenn sie lädt; `dictate-cpu` startet mit Parakeet
ohne weitere Wahl. **Aufwand:** 1 bis 2 Tage.

*Umsetzung und festgelegte Regeln (13.12.2026, mit nox abgestimmt):*
- **CUDA-Prüfung, Dateiprüfung und nie stilles CPU-Whisper:** Vor dem Laden prüft `engine::whisper::validate_whisper_file` eine Whisper-GGML-Datei strukturell bis EOF (Kopf, Mel-Filter, Vokabular und alle Tensor-Köpfe samt Größen per Seek), sodass abgeschnittene oder defekte Dateien stets als `ModelFileError` statt als GPU-Fehler gelten. In einer Fassung mit `cuda` prüft `engine::whisper::cuda_device_count` (`ggml_backend_cuda_get_device_count`), ob eine CUDA-Karte sichtbar ist, und `cudaMemGetInfo` prüft vor `whisper.cpp`, ob genug freier VRAM (`Dateigröße + 512 MiB`) vorliegt (schützt vor `GGML_ASSERT`/SIGABRT bei Gewichts-OOM); ohne Karte bricht `WhisperEngine::load` mit `CudaLoadError(CudaFailure::NoDevice)` ab, und der Log-Hook fängt ein stilles Zurückfallen von `whisper.cpp` auf die CPU (`whisper_backend_init_gpu: failed to initialize` / `no GPU found`) sowohl beim Kontext (`new_with_params`) als auch bei `create_state` ab. Fehler beim GPU-Kontext, State, zu wenig freiem VRAM oder GPU-Aufwärmen (nicht CPU-Silero-VAD) melden `CudaLoadError(CudaFailure::LoadFailed)`. `engine::plan_global` und `engine::load_with_fallback` wählen dann für Daemon und `dictate transcribe` (`--stream`) automatisch Parakeet int8 (CPU), sofern `onnx` eingebaut und Parakeet int8 samt Silero-VAD vorhanden sind (abschaltbar über `DICTATE_NO_FALLBACK=1` / `--no-fallback`, gesetzt in `scripts/check.sh` für `speech` und `gpu`); sonst folgt eine klare Meldung mit Hinweis auf `dictate-cpu` und **Settings › Model**. Ein vorübergehender `LoadFailed` wird ohne nutzbares Parakeet gar nicht gespeichert (jeder Start probiert CUDA erneut wie auf `main`); mit Parakeet probiert der Daemon CUDA im Leerlauf auf einem eigenen Probe-Thread im Hintergrund erneut (60 s → 120 → 240 → 480 → 600 s Backoff, ohne Diktate zu verzögern, ohne `State::Loading` zu blitzen und ohne gecachte Profilmodelle zu verdrängen), meldet Nicht-CUDA-Fehler (z. B. defekte Datei) statt still weiter zu warten und gibt Parakeet bei Erholung sofort wieder aus dem RAM frei; `NoDevice` beim Prozessstart bleibt bestehen und weist im Grundtext auf einen Neustart von `dictate` nach behobenem Treiber hin. Ist eine CUDA-Karte da und lädt, bleibt der Standardweg unverändert; `dictate-cpu` (`onnx` ohne `cuda`) startet direkt mit Parakeet ohne GPU-Suche.
- **Explizites Whisper-Profilmodell (Regel E5 + E6, mit nox abgestimmt):** Ein Profil, das ausdrücklich eine eigene Whisper-Datei in `profiles[i].model` setzt, fällt ohne CUDA **nicht** still auf Parakeet zurück, sondern scheitert klar mit Profil- und Modellname samt Hinweis auf Parakeet/`dictate-cpu` (E5-Regel). Das globale Modell und Profile ohne eigene Modellangabe fallen auf Parakeet (CPU) zurück.
- **Overlay-Hinweis, unveränderte `config.toml` und Einstellungen (mit nox abgestimmt):** Fehlt CUDA ohne nutzbaren Parakeet-Rückfall, liefert `get_config` `model_ready: false` samt `model_hint`; `dictate-ui` zeigt den E6-Hinweis einmalig beim Start über den vorhandenen anklickbaren E3a-Hinweisweg und öffnet die Einstellungen erst auf einen Diktatversuch hin (ein gescheiterter Hintergrund-Preload sendet `model_missing: false` mit `BACKGROUND_LOAD_ERROR_PREFIX`, also ohne „Dictation error:“). Bei jedem Diktatversuch wird der volle E6-Text gezeigt. `config.toml` bleibt unberührt; nach dem Herunterladen von `parakeet-tdt-0.6b-v3-int8` greift der Rückfall ohne Neustart. `get_config` meldet die aktive Engine samt Grund (`engine`), **Settings › Model** zeigt sie unter „Active engine“ (bei Rückfall oder fehlender CUDA-GPU als gut sichtbaren Hinweis und mit Parakeet-Download-Banner bei vorhandenem ONNX), und der Daemon loggt Wahl und Grund ohne Diktatinhalte.
- **Tests:** `engine::tests::plan_global_covers_cuda_fallback_dictate_cpu_and_errors`, `engine::whisper::tests::{whisper_structural_check_classifies_broken_files_vs_external_errors, whisper_log_hook_detects_cpu_fallback_and_model_file_errors, whisper_log_watch_catches_cpu_fallback_during_create_state, cuda_vram_gate_rejects_short_vram_and_query_errors}`, `daemon::tests::gpu_retry_delay_backs_off_exponentially_and_caps`, `tests/daemon_cuda_fallback.rs` (Rückfall ohne GPU, Rückfall nach GPU-Ladefehler samt Hintergrund-Erholung und sofortigem Entladen von Parakeet, Backoff im Hintergrund `broken_cuda_backs_off_in_background_without_stalling_dictation`, Off-Worker-Probe ohne Diktat-Verzögerung / Profilverdrängung und Abbruch bei Nicht-CUDA-Fehler `off_worker_cuda_retry_does_not_block_dictation_evict_profiles_or_hide_file_errors`, Preload-Fehler ohne Settings-Öffnen und ohne „Dictation error:“, Cache-Hit nach gelöschter Datei, `DICTATE_NO_FALLBACK`, klare Meldung ohne Parakeet/ONNX und automatische Erholung nach Installation, explizites Whisper-Profil abgelehnt, unveränderter GPU-Weg und `dictate-cpu`, sowie echter Subprozess-Test mit `CUDA_VISIBLE_DEVICES=` für `dictate transcribe` und `dictate daemon`), `tests/daemon_profile_models.rs` (51-M2/51-M3), `dictate-ui` `app::tests::model_missing_notice_keeps_short_e3a_copy_and_preserves_specific_e5_and_e6_messages`, `dictate-settings` `gui::pages::model::tests::runtime_engine_display_and_banner_follow_cuda_fallback`.

**E7 `dictate bench <Modell>`. Umgesetzt (13.12.2026).**
Ein Befehl misst ein Modell auf den **eigenen Testsätzen** des Nutzers (Ordner mit `<id>.wav` und `<id>.txt`, wie
`tests/speech/testset.tsv`; sonst nur Latenz): Endlauf je Datei, Live-Vorschau mit wachsender Phrase (250-ms-Takt),
CER und WER (Normalisierung offengelegt), RAM- und VRAM-Spitze, Ladezeit und Aufwärmen; Ausgabe als Tabelle und JSON,
die Wortlaute der Dateien nie im Log. Damit vergleichen Nutzer Modelle auf ihrer Maschine.
*Abnahme:* ein Lauf je Modell ohne zweite Ladung, Zahlen innerhalb 10 % der Handmessung, `--list` zeigt die
Katalogmodelle, ohne Testsätze läuft nur die Latenz; ein Test mit Attrappe-Engine. **Aufwand:** 2 bis 3 Tage.

*Umsetzung (Stand 13.12.2026):* `src/bench.rs` und Unterbefehl `dictate bench` (`src/main.rs`). `--list` (Tabelle oder
`--json`) listet die Katalog-Sprachmodelle samt Engine, Installations- und Verfügbarkeitsstatus, Platten-, RAM- und
VRAM-Richtwerten sowie dem Silero-VAD-Status. `dictate bench <Modell> --dir <Ordner>` prüft zunächst das Modell
(Katalog-ID oder vorhandener lokaler Pfad; Tippfehler scheitern vor der `--dir`-Prüfung), lädt eine eigene Kopie der
Engine **genau einmal** ohne stillen CUDA-Rückfall (`allow_fallback = false`; bei GPU-Modellen und aktivem Daemon-Socket
erscheint ein kurzer stderr-Hinweis auf den zweiten VRAM-Beleg), misst Lade- und Aufwärmzeit (`engine::warm_up`),
RAM-Spitze (`VmHWM` inkl. decodiertem Audio sowie `VmRSS`-Basislinie vor dem Laden, Delta `Spitze - Basis` und `VmRSS`
direkt nach dem Laden) und VRAM-Spitze (eigene PID über `nvidia-smi` im 1-s-Takt plus feste Messpunkte, `0 MiB` für
CPU-Engines), den Endlauf je Datei (wie `dictate transcribe` über `decode_batch`, ohne Eingangsverstärkung oder
Pausenschnitt des Daemons; Mittel, Median, p95, Max, RTF) sowie die Live-Vorschau auf einer wachsenden Phrase
(250-ms-Takt, 1 bis 15 s in den Bereichen `1-2 s`, `2-4 s`, `4-8 s`, `8-15 s` und gesamt samt Anteil `<= 250 ms`, oder
`n/a` bei weniger als 1 s Audio; sie nähert den Live-Streamer an: festes Nachlauffenster, kein Prompt-Schwanz aus
bestätigtem Text, keine Eingangsverstärkung). Standardmäßig beachtet die Live-Vorschau `Capabilities::preview_window`
(bei Parakeet 2,0 s, in der Ausgabe genannt); `--no-preview-cap` misst das ungedeckelte wachsende Präfix (zum Vergleich
mit der Handmessung aus Abschnitt 3.1). Liegen passende `<id>.txt` vor, werden CER und WER (gesamt und je Datei) mit
offengelegter sprachunabhängiger Normalisierung berechnet (Kleinschreibung, Bindestriche/Gedankenstriche als
Leerzeichen, übrige Satzzeichen entfernt, Leerraum zusammengefasst); ohne `.txt` läuft nur die Latenzmessung, verwaiste
`.txt` ohne passendes Audio werden gezählt (ohne Dateinamen auszugeben). Ohne `--dir` misst der Befehl nichts (keine
synthetischen oder mitgelieferten Proben, Entscheidung Daniel 13.12.2026), sondern beendet sich mit Exit-Code 2 und
einer kurzen Anleitung zum Anlegen des Ordners (3 bis 5 eigene Sätze als `<id>.wav` mit `<id>.txt`, dann
`dictate bench <Modell> --dir <Ordner>`, auch in `--help` und README dokumentiert). Tabelle auf stdout als Vorgabe,
`--json` für JSON mit festem Top-Level-Feld `"schema": 1`; Wortlaute der Dateien und Transkripte landen weder in Logs
(auf Stufe `TRACE` geprüft) noch in Tabelle oder JSON. Tests: `bench::tests` (Attrappe-Engine: einmaliges Laden,
`preview_window` vs. `--no-preview-cap`, `< 1 s`-Audio mit `n/a`, Latenz-only ohne `.txt`, Normalisierung,
`VmHWM`/`VmRSS`/`nvidia-smi`-Parser, Modellprüfung, Daemon-Socket-Probe, Katalog) und `tests/bench.rs`
(`TRACE`-Log-Mitschnitt inkl. verwaistem `.txt`, CLI `--list`/`--list --json`, unbekanntes Modell vor `--dir`).
*Gemessen am 13.12.2026 (ein Lauf je Modell mit `--config /dev/null --dir /home/data/stt-test/audio/testset --no-preview-cap`, 18 Aufnahmen, 110,1 s Audio, i7-7700K, RTX 3060, ORT 1.29.0, 4 Threads):*
- **Whisper `large-v3-turbo-q5_0` (CUDA):** Laden 1,82 s (kalter Seiten-Cache), Aufwärmen 0,45 s, RAM 661 MiB, VRAM
  1152 MiB, Endlauf Mittel/Median/p95 355/348/391 ms (RTF 0,058), WER 6,8 % (15/221), CER 8,7 % (127/1464), Live-Vorschau
  1–2/2–4/4–8/8–15 s Median 60/78/108/217 ms (gesamt 142 ms, 93 % `<= 250 ms`). Gegen Handmessung 26.11.: WER (6,8 %),
  RTF (0,058), VRAM (1152 MiB) und Live-Gesamtmedian (142 ms) identisch; RAM (661 vs. 674 MiB) und Endlauf-Mittel auf
  t01–t18 (355 vs. 389 ms) innerhalb 10 %.
- **Parakeet `parakeet-tdt-0.6b-v3-int8` (CPU, `--no-preview-cap`):** Laden 3,49 s, Aufwärmen 0,32 s, RAM 1804 MiB
  (1541 MiB nach Laden), VRAM 0 MiB, Endlauf Mittel/Median/p95 426/364/779 ms (t18 1280 ms, RTF 0,070), WER 9,0 %
  (20/221), CER 8,9 % (130/1464), Live-Vorschau ungedeckelt 1–2/2–4/4–8/8–15 s Median 188/261/421/755 ms (gesamt 533 ms).
  Gegen Handmessung 26.11.: WER (9,0 %), VRAM (0 MiB), RTF (0,070 vs. 0,069), t18 (1280 vs. 1256 ms) und t01–t18-Mittel
  (426 vs. 411 ms) innerhalb 4 %.

*Testgrundlage für mehr Sprecher (vorgemerkt am 30.11.2026, Daniel 26.11.):* das Polyschnack-Benchmark
(<https://github.com/tilllt/polyschnack-benchmark>, MIT): 207 Proben, etwa 20 Minuten, Telefon, Lärm, Akzente und Zahlen,
feste Prüfsummen und feste Normalisierung. Es verlangt einen OpenAI-kompatiblen `/v1`-Server vor der jeweiligen Engine
(also eine Brücke für Whisper und für Parakeet). **Heute nicht gemessen**, nur vorgemerkt für den Vergleich in Entscheidung 5
(Vorgabe-Modell). Lizenzen der Proben vor einer Weitergabe prüfen; Rohdaten nicht ins Repo.

**E8 Weitere Engines (später, nur bei Bedarf).** Canary und Moonshine, falls sie über ONNX Runtime laufen und die
Fähigkeiten des Traits (E1) genügen; Aufnahme nur mit eigener Messung nach E7 und eigenen Schwellen. **Aufwand:** je nach Modell.

**E9 GPU-Ausführungsanbieter für Parakeet (zurückgestellt).** Erst nach der Klärung der cuDNN-Lizenz (3.2) und mit
`cudnn_conv_algo_search = HEURISTIC` (Standard war langsamer); VRAM-Spitze von 3,6 GiB (ungetunt) gegen 1,15 GiB bei
Whisper beachten. Nutzen gering, solange Whisper auf der GPU gleich schnell im Takt bleibt.

### 3.4 Entschieden am 26.11.2026 (Daniel)

Daniel hat alle fünf Punkte entschieden; die Spalte „Wo“ nennt, wo der Plan sie trägt.

| Nr. | Entscheidung | Wo |
|---|---|---|
| 1 | **Bibliothek für E3:** E0 baut und misst `ort` **und** `sherpa-onnx` an einem Satz; danach wählt Daniels Assistent nach den Kriterien AUR-Bau ohne fremde Binärdateien, Aufwand für den Decoder, Latenz (in dieser Reihenfolge). **Gewählt am 01.12.2026: `ort` (`=2.0.0-rc.15`, `default-features = false`, `std` + `pkg-config`) gegen das System-`onnxruntime`** (Zahlen: E0) | E0, E3 |
| 2 | **Zwei AUR-Pakete:** `dictate` (CUDA, wie heute) und `dictate-cpu` (ohne CUDA, Parakeet über ONNX auf der CPU) | E2, E3a, E6 |
| 3 | **F1** letztes Diktat: nur im Arbeitsspeicher, 30 Minuten, nie auf der Platte. **F2** `features.pause_media`: Vorgabe **an** (pausiert nur, was spielt, setzt danach fort). **F3** Verlauf: Vorgabe **aus**; eingeschaltet 7 Tage Aufbewahrung, lokal | F1, F2, F3 |
| 4 | **F1-Kürzel:** `Mod+Alt+E` (beim Bau gegen espanso und niri-coach prüfen) | F1, Abnahme 6 |
| 5 | **Vorgabe-Modell:** ohne CUDA automatisch Parakeet (`dictate-cpu`), mit GPU bleibt Whisper; nach E7 mit mehr Sprechern prüfen | Abschnitt 3, E3a, E6 |

**Daraus folgt, beim Bau festzulegen (in E3a festgelegt):**
- Die CUDA-Fassung `dictate` baut die ONNX-Engine mit (`--features onnx`) und trägt `onnxruntime-cpu` in `depends`
  (beide Engines in einer Fassung für E4-Katalog, E5 und E6, in E3 als gemeinsam linkbar belegt).
- `dictate-cpu` trägt `provides=('dictate')` und `conflicts=('dictate')`, `dictate` trägt `conflicts=('dictate-cpu')`;
  `README.md` (Abschnitt „Arch Linux (AUR)“) beschreibt beide Pakete im Vergleich.
- Maßstab der Prüfung nach E7 (Punkt 5): die **vorher festgelegten** Sichten der Messung (alle Sätze streng; ohne die
  Sätze mit gesprochenen Daten und Satzzeichenbefehlen), mit weiteren Sprechern; nie eine nachträglich gewählte Sicht.
  Solange Parakeet auf der GPU dort nicht gleich gut oder besser ist, bleibt Whisper mit GPU die Vorgabe.
