# Overlay `dictate-ui`, Textausgabe, Design und espanso

Aus der früheren `CLAUDE.md` (Abschnitt „Arbeitsweise mit Agenten“ und Fallen), unverändert verschoben.

## Arbeitsweise mit Agenten

- **Textausgabe unter Wayland** (`dictate-ui`, W2): Reihenfolge Eingabemethode (T3) → Einfügen (nicht in Terminals,
  nicht bei unbekannter `app_id`) → eigene virtuelle Tastatur (T2). Zeichen von T2 nur auf den Codes in
  `ui::keymap::STANDARD` (Chromium deutet z. B. Code 14 als Rücktaste). Ein Programm unter XWayland liest eine Taste mit der
  Belegung, die beim Verarbeiten gilt, nicht mit der beim Drücken (Block 11c): darum für jeden Text, für Rücktasten und für
  `Ctrl+V` dieselbe Belegung mit zwei Zeichen je Taste, seltene Zeichen nur auf Plätzen, die der Text nicht braucht
  (`Keymap::for_text`), und auf dem Code von V nie etwas anderes als `v` und `V`. niri verschickt eine Belegung nur, wenn sie
  nicht die zuletzt verschickte ist; ein seitdem gestartetes Programm läse sonst mit der echten Tastatur, darum trägt jede
  einen eigenen Namen (`to_xkb`). Jede Taste in einem `flush` drücken und
  loslassen (niri 26.04 lässt beim Zerstören nicht los).
  Keep the virtual keyboard for the lifetime of the output connection. On niri 26.12 removing it restores the seat
  keymap immediately, so delayed XWayland clients can read the wrong punctuation. Release keys and modifiers after
  every job. Physical input restores the configured keymap (see the X11, xterm and Shift+3 checks in `tests/wayland/output.sh`).
  Trägt die Zwischenablage `x-kde-passwordManagerHint: secret`,
  wird getippt und nur der Hinweis gelesen. Eingabemethode nur für die Dauer einer Ausgabe (eine dauerhafte legte
  fcitx5/ibus lahm); niri schickt ihr `activate` erst nach einer Rundreise. Inhalte und Text nie loggen.
  **Ein Text, ein Weg** (Block 11c, `ui::output::route`, `tests/wayland/order.sh`): Text über T3 und Tasten von T2 haben keine
  gemeinsame Reihenfolge, und kein `done` und kein `surrounding_text` belegt, dass das Feld eine Taste verarbeitet hat. Ein Text
  geht darum nie über beide: Umbrüche gehen im Commit mit (T3), mit Rücktasten dahinter wird alles getippt. Keine neue
  Wartefrist einbauen, die das umgeht. Ein Commit nur aus `\n` wird in Chromium zum Enter-Druck (sendet im Chat): einzelne
  Umbrüche bleiben Shift+Return (`one_commit`, `commits`). Ausnahme Firefox samt Ablegern und Flatpaks (`loses_line_breaks`): Quill verliert dort die
  Umbrüche eines Commits, darum einfügen. Gemessen, Tabelle in `PLAN-phase-1-core-split.md`, Block 11c.
  **Einfügen** (`clip.rs`): das Protokoll sagt nicht, wer abholt (Feld oder Verlauf). Den alten Inhalt nie nach Ablauf einer
  Frist zurücklegen, nur nach einer Abholung (`back_at`); sonst fügt ein beschäftigtes Feld ihn ein. Ein Feld, das beim Start
  der Ausgabe länger als `IM_SETTLE` hängt, meldet keine Eingabemethode und bekommt den Text eingefügt.
  „niri antwortet nicht“ (`niri::NoAnswer`) ist nicht „kein Fenster“.

- **dictate-ui und GTK/niri:** einen abgelaufenen glib-Zeitgeber (`timeout_add_local_once`, Rückgabe `Break`) nie mit
  `SourceId::remove` entfernen (Panic): im Rückruf das gemerkte `SourceId` nur vergessen. `glib::set_prgname` vor
  `gtk::init` setzt die `app_id` der Fenster (`dictate-panel`, Fensterregel in `niri/dictate-binds.kdl`). Schreibende
  niri-Aktionen (`set_window_height`, `move_window_by`) nur auf das eigene Fenster (`niri::own_window`/`placement`:
  `app_id` **und** eigene PID, Entscheidung 13). Ragt das Panel nach dem Wachsen unten hinaus, schiebt es der Resizer
  relativ hoch (`dictate_gtk_kit::panel::shift_into_view`; niri behält die Oberkante und klemmt nicht, `SetFixed` zählt im
  Arbeitsbereich, den IPC nicht nennt). Hover im Panel baut nichts neu auf (`Effect::Highlight`), sonst verschluckt der Neuaufbau Klicks.
  Die Sperre (`lock.rs`) läuft über gio im Hauptthread, Abos nur mit Absender `org.freedesktop.login1`, vor
  `GetSession`; `exit-on-close` aus (sonst endete `dictate-ui` mit 0, ohne Neustart), Neuverbindung mit Backoff.
  Beobachtet werden die Sitzungen aus `XDG_SESSION_ID` **und** `auto` (gelöscht wird bei jeder), das Öffnen sperrt
  nur der `LockedHint` der Sitzung hinter `auto` (auf dem Rechner des Autors war die Wayland-Sitzung am 20.11. Nummer 2, im Spike 4).
  Sperre: Panel zu, `act_clear`/`diag_clear` auf eigenen Verbindungen (`app::locked`), Ausgabe abgebrochen
  wie Mod+Ctrl+E, Mod+I verweigert (Hinweis im Overlay).
- **dictate-ui, Panel-Sitzung auf `ui.sock`** (Phase 1, Block 9c-2b, `docs/interfaces/actions.md`): `read`, `replace`
  und `copy` nur auf der Verbindung, deren erste Zeile `panel_open` war, nie über eine ID oder ein Token; ein Panel zur
  Zeit auch mit den eigenen Panels; Sperre beendet die Sitzung (`closed` `locked`). PRIMARY nur nach der Fensterprüfung
  über niri (fokussiertes Fenster mit `app_id` des Panels **und** PID der Gegenstelle) in `panel_link.rs`; der Ausgabe-Thread prüft auf seinem eigenen Thread direkt vor dem Lesen von PRIMARY und vor dem
  Füllen der Zwischenablage, ob die Sitzung noch offen ist (`output::Still`).
  The overlay admits only the PID it started with the one-time launch secret on stdin. The GTK window exists at
  admission and becomes visible afterwards. The panel closes on focus loss and the overlay ends sessions without
  a verified window after ten seconds. Never log the ticket or session text.
- **dictate-ui, Regeln aus der Durchsicht W3:** Befehle an den Ausgabe-Thread mit Frist nur über den Anspruchs-Slot
  (`output::Claim`: aufgegeben = nie mehr ausgeführt; ein „gescheitertes“ Copy setzte sonst später doch CLIPBOARD).
  `panel_visible` (Hauptthread setzt es bei `Show`/`Hide`) sperrt jede Ausgabe ins Panel, auch je Zeichen, unabhängig
  von niri. Jedes neue Modul in `crates/dictate-ui/src/bin/dictate-ui/` gehört in die Liste von `sources_stay_apart` (`primary.rs`).
  Markdown aus KI-Antworten: Schachtelung höchstens 8, Suchen gemerkt (`Finder`), Test mit langen Markenketten.
- **Diagnose-Panel, Regeln aus der Durchsicht W4 (seit Block 11b im Programm `crates/dictate-diagnose-panel`, nicht mehr in `dictate-ui`):** Das Panel
  startet kein Programm, liest keine Datei, weder Markierung noch Zwischenablage (Test `the_sources_start_no_program_and_read_no_selection`,
  `deny-src` in `scripts/deps-policy.txt`); Copy geht über das Overlay. Beim Schließen löscht es den Bericht direkt bei `dictate-diagnose` und
  wiederholt das bis zur Bestätigung; das Overlay tut dasselbe bei Sitzungsende, Sperre und Start (`diagnose.rs`, `Clearer`). Das Feld „What is wrong?“ nur mit `grab_focus_without_selecting`
  fokussieren (sonst markiert GTK den Inhalt und bietet das ungefilterte Symptom als PRIMARY an; Prüfung über
  `nested-clip watch-primary`), `InputHints::PRIVATE`. Das Diagnose-Panel schließt mit Ablauf der Sitzung von `dictate-diagnose`
  (`expires_in_s`, auch bei aktiver Nutzung) und löscht Bericht und Antwort, sobald ein Aufruf die Sitzung als
  unbekannt meldet (`CallErr::unknown_session`, etwa nach Neustart des Programms).
  Klickziele im Panel erst berechnen, wenn es liegt und ruht (`panel_settled` in `tests/wayland/actions.sh`: das
  Hochschieben läuft im Resizer-Thread). Neue Zeilen oder längere Texte auf einer Seite des Einstellungsfensters
  prüft der Schritt `gui`; seit W6 Block B kommen die Klickziele dort aus dem Lage-Log, nicht aus festen Zahlen.
- **Befehlspalette, Regeln aus W5 (seit Block 10c-2 im Programm `crates/dictate-palette-panel`, nicht mehr in `dictate-ui`):** Neue Module des Overlays in `crates/dictate-ui/src/bin/dictate-ui/` in `MODULES`
  (`sources_stay_apart`), neue Quelldateien des Panels in `SOURCES` (`no_shell_anywhere` in `crates/dictate-palette-panel/src/main.rs`). Das Overlay hat kein `Command::new` mit aufgelöstem Programm mehr; `no_shell_anywhere` des Panels erlaubt genau ein `Command::new(exe.path())` (`pal_host.rs`) und genau ein
  `Action::Spawn` (`niri.rs`), kein `SpawnSh`, `Launch::new(` nur in `pal_exec.rs`, `Programs::session(` nur in `main.rs`; der Test des Overlays liest den Ordner des Panels mit und kennt nur diese zwei Ausnahmen. Das Panel liest keine Datei (`deny-src std::fs`) und hat kein `dictate-config`; die argv eines Desktop-Eintrags aus der Antwort der Palette gelten als vertraut (`docs/interfaces/palette.md`); die Teile ohne GTK (Bibliothek von `crates/dictate-ui`, `crates/dictate-gtk-kit`, `ctl.rs` in `dictate-protocol`) und das Fenster der Panels (`crates/dictate-gtk-panel`) starten keinen Prozess; Programme nur über die Naht
  `Programs` (Suchpfad, Tests legen ihn auf Fake-Programme, `run.sh` bricht ohne sie ab). Jede niri-Aktion nur mit
  der ID aus dem Kandidaten bzw. dem Fenster vor dem Öffnen, nie „das fokussierte“. Nie `{:?}` auf Palettentypen;
  `CallErr` und `pal::Origin` ohne `Debug`. Jeder Auftrag an eine Bahn in `pal.rs` antwortet genau einmal. In `app.rs`
  nie `match this.borrow()…` mit `borrow_mut` im Rumpf. Eingabe, Kontext, Kandidaten, Ziel-IDs, Antworten,
  CLIPBOARD, Frage und Suchbegriffe nie loggen (Log-Prüfung in `run.sh` mit den Wörtern `qq…` des Mocks); auch die
  gesprochene Eingabe nicht mit `DICTATE_DEBUG`; seit dem 16.12.2026 gilt das auch für das Fensterdiktat: kein Text
  kommt in ein Log, `DICTATE_DEBUG` zeigt nur Längen, Zeiten und Zahlen (Tests `tests/daemon_voice_log.rs` und
  `tests/privacy_log.rs`, je eigenes Binary). Aus der Durchsicht
  (Entscheidung 18): `text_action` aus der Palette zeigt die Vorschau und sendet erst auf Return (wie
  `explain_clipboard`); eine offene Bestätigung nimmt nur Return oder „Confirm“, kein zweiter Klick auf die Zeile.
  **Abgang vor Screenshots** (`full`/`area`, Entscheidung 17): Deckkraft 1/255 (bei 0 übergibt GTK 4.24 keinen
  Frame, niri behält den deckenden) und Titel „dictate: leaving“; beide stellt nur `show` vor `present` zurück, nie
  `hide` (ein deckender Frame vor dem Verbergen wäre wieder im Bild). Der Titel und die Fensterregel „dictate: leaving“
  in `niri/dictate-binds.kdl` gehören zusammen (ohne Regel füllt niri die Fläche in Ringfarbe, Ring und Schatten im
  Bild); darum `dictate-ui` und KDL nur zusammen installieren. Im Abgang wirkt keine Eingabe (L39, Entscheidung 19: auch Esc nicht; GTK 4 stellt
  Tasten erst mit dem nächsten Takt der Frame-Uhr zu, die bis zum Frame-Rückruf von niri steht, ein Esc käme ohnehin
  zu spät).

## Fallen

- **Design: Noctalia-Palette statt Pushing Pixels** (Entscheidung Daniel, 20.11.2026, für die ganze Anwendung): Farben
  aus den Material-Rollen, die Noctalia über die Vorlage `noctalia/dictate.json.tmpl` nach
  `~/.local/state/dictate/palette.json` schreibt (`crates/dictate-gtk-kit/src/palette.rs`, Rückfall Tokyo Night dunkel, Datei wird
  beobachtet; die Häufigkeit der Palette liegt daneben in `frecency.json`, nie unter diesem Namen; eine alte
  Häufigkeit in `palette.json` holt der Daemon nur nach Inhalt ab (`frecency::adopt_legacy`, „Clear“ löscht sie mit
  `frecency::remove_legacy`) und leert sie nur über den eigenen Deskriptor (`Legacy::empty`), nie `unlink` per Namen), Schrift aus
  `gtk-font-name` in `settings.ini`, Ecken 12/8/4 (`RADIUS`, `RADIUS_CONTROL`, `RADIUS_CHIP`). Umgesetzt in
  `dictate-ui` und seit W6 im Einstellungsfenster (`crates/dictate-egui-kit/src/theme.rs`, Farben nur über `theme::th()`); Regeln in
  `DESIGN.md` (seit W6 Block E neu gefasst; Pushing-Pixels-Guide, `design/pushingpixels/`, `assets/brand/` und die PNGs
  unter `src/gui/assets/` sind gelöscht, nur noch in der Git-Geschichte). Neue Textpaarung im Fenster: in
  `Theme::text_pairs` eintragen (Kontrasttest). `assets/logo/` bleibt: `icon-512.png` ist das Fenster-Icon (nach
  Änderung an `icon.svg` neu rendern), `glyph-on-dark.svg`/`lockup-on-dark.svg` sind die Vorlage des aus Rollen
  gezeichneten Logos (Test `logo_follows_the_svg`). Sichtbare Texte weiter nur Englisch.
- **espanso liest Tasten über evdev, vor niri:** eine Bindung in `niri/dictate-binds.kdl` verhindert nicht, dass
  espanso auf dieselbe Taste reagiert. Am 23.11. löste `Mod+Alt+Space` zugleich die Suche von espanso aus; abgeschaltet
  mit `search_shortcut: off` in `~/.config/espanso/config/default.yml` (Daniels Wahl, nicht über chezmoi). Neue Kürzel
  vorher gegen espanso (`toggle_key`, `search_shortcut`) und niri-coach (`coach-binds*.kdl`) prüfen.
- **Synthetische Tasten:** unter Wayland drückt und löst `dictate-ui` jede Taste der eigenen virtuellen Tastatur in
  einem `flush` (siehe „Textausgabe unter Wayland“); ein Abbruch (Mod+Ctrl+E) lässt nichts gedrückt. Die X11-Regeln zu
  `xdotool`, `dictate release-keys` und `dictate synth` entfielen mit W7 (Herleitung in der Git-Geschichte vor
  `remove-awesome`).

- **Medien pausieren** (F2, `crates/dictate-ui/src/media.rs`, `crates/dictate-ui/src/bin/dictate-ui/mpris.rs`, `tests/wayland/media.sh`): nur
  `PlaybackStatus` lesen, nie `GetAll`/`Metadata`, Aufrufe nur an den eindeutigen Namen des Besitzers, den der Automat
  vorgemerkt hat, nie blockierend (async mit Frist je Aufruf), nie Namen, Titel oder Zustände loggen (nur Zahlen). Kein
  `playerctl` als Kind. Die Tests laufen nur gegen den privaten Session-Bus (`nested_private_bus`, Wächter in `media.sh`),
  nie gegen den echten; der Bus wird nur `dictate-ui` und den Fakes über `UI_SESSBUS` mitgegeben, sonst `disabled:`.
