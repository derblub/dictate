# KI, Inhalte, Geheimnisse, Diagnose und Netz

Aus der früheren `CLAUDE.md` (Fallen), unverändert verschoben.

## Fallen

- Anthropic: kein `temperature` senden. Denk-Parameter je Modell (`Thinking` in `crates/dictate-ai/src/client.rs`, Tabelle in
  `SPEC-v2.md`): Sonnet 5.5 `between_tools` (`disabled` = HTTP 400), Opus 5.5/Fable nicht abschaltbar (`effort: low`,
  mehr `max_tokens`), Haiku 5.5/Opus 5/Sonnet 5 `disabled`, 4.x und älter nichts; unbekannte Modelle lernen aus der
  400-Meldung. Neue Modelle in die Tabelle eintragen (Skill `claude-api`). Der Schlüssel des Users liegt in
  `~/.config/anthropic/api-key` (0600), dictate liest ihn nur über `ai.api_key_file`; das KI-Umschreiben nach dem Diktat
  liest ihn seit Phase 1, Block 8 im Programm `dictate-text` (Schnittstelle `docs/interfaces/text.md`), die Textaktionen
  und die Frage der Palette seit Block 9 im Programm `dictate-actions` (`docs/interfaces/actions.md`; der Daemon reicht
  `act_*` nur weiter) und die Diagnose seit Block 11a im Programm `dictate-diagnose` (`docs/interfaces/diagnose.md`). Schlüssel nie ausgeben, nie in Logs oder die Config.
- Config `~/.config/dictate/config.toml` existiert (vom Fenster geschrieben); Agents ändern sie nie selbst. Schreiben
  nur über `Config::save` (toml_edit, Kommentare bleiben, 0600). Im Speicher und im JSON stehen alle wirksamen
  Modi/Prompts, in der Datei nur Abweichungen (`Config::from_toml`/`render_toml`). `ai.model` leer = Vorgabemodell des Anbieters (`AiCfg::effective_model`);
  Modellprüfung nur beim Speichern (`Config::validate_new`), nie beim Laden.
- Seit Block 12 kann jede Einstellung in einer eigenen Datei stehen (`dictate.toml`, `ai.toml`, eine je Werkzeug;
  [configuration.md](../interfaces/configuration.md)). Gelesen und geschrieben wird nur über `dictate-config-files`
  (`ConfigSet::update`), `ai.toml` und die Datei eines Werkzeugs nur von dessen Fenster (`crates/dictate-tool-window/src/file.rs`): Sperre, neu lesen, prüfen, 0600, atomar, nie durch einen
  Link. Fehlertexte nennen Datei, Zeile und Feld, nie einen Text aus der Datei
  (ein falsch eingefügter Schlüssel stünde sonst in Antwort und Journal): Zahlen dürfen darin stehen, Namen von Modi nur über
  `dictate_ai_config::shown_name` (am Feld `shown_mode`), Fehler von serde nur über `refused`. Eine unbekannte Einstellung wird
  nie genannt, nur Abschnitt, Zeile und der wahrscheinlich gemeinte Name (`unknown_key`). Die Werkzeuge lesen ihre Abschnitte
  über `dictate_ai_config::section` und melden wortgleich mit dem Diktat (`tests/*_config_agreement.rs`).
- Fehlt eine einmal geschriebene `ai.toml` (`ConfigSet::lost`, Merkmal ist der Inhalt von `ai.toml.lock`), gilt nie der alte
  Abschnitt `[ai]`: Wer die Konfiguration liest, übernimmt `Composed::ai_off` nach `AiCfg::off`, und `dictate_ai` lehnt damit
  jeden Aufruf ab. Ein neuer Leser muss das auch tun. Das Diktat verliert dabei den Vorgabemodus und fragt gar nicht erst: Es
  meldet den Grund darum selbst, beim Laden und beim ersten Diktat. Er nennt nur Auswege, die funktionieren.
- Dasselbe Merkmal gilt für die Datei eines Werkzeugs: Fehlt sie nach einem Schreiben, liefert `ConfigSet::compose` für dieses
  Werkzeug einen Fehler (`ConfigSet::why_lost`), nie den alten Abschnitt mit womöglich schwächeren Schutzschaltern. Für andere Leser ist
  das Werkzeug aus (`Composed::lost`).
- Auch für `dictate.toml` gilt das Merkmal: Fehlt sie nach einem Schreiben, startet das Diktat nicht mit der alten `config.toml` (dort kann
  der Verlauf noch eingeschaltet sein), und die Textaktionen halten an, weil ihnen die Liste der Terminals fehlt. Ein beim ersten Mal
  unterbrochenes Schreiben hinterlässt einen eigenen Vermerk (`ConfigSet::unfinished`): Dann gilt inhaltlich noch der alte Abschnitt.
- Ein Modell im alten Abschnitt, das wie ein Schlüssel aussieht (`is_key_model`), übernimmt das Fenster nie in eine neue Datei und
  sagt es, ohne den Wert zu zeigen; `config.toml` bleibt unverändert. Ebenso eine Adresse mit `?` oder `#`: Dann entsteht keine
  neue `ai.toml`, bis der User eine Adresse gewählt hat (`Form::hidden_address`), nie springt still die eines Anbieters ein.
- Namen, die der Nutzer selbst wählt (`names_are_free`), zeigt eine Meldung nur bei Modi und eingebauten Aktionen, sonst Tabelle und
  Zeile. Eine neue Tabelle dieser Art gehört dort hinein (Test `every_table_with_free_names_is_known`).
- Ein Feld für den Pfad der Schlüsseldatei zeigt Punkte, sobald der Inhalt kein Pfad ist (`hides_key`). Es ist immer ein
  `secret_edit_hint`: egui liest `password` vor der Eingabe, darum urteilt das Feld nach jeder Änderung selbst. Ein Schlüssel
  mit bekanntem Anfang gilt auch hinter einem Pfad als Schlüssel (`contains_key`) und wird als Modell abgelehnt, beim Speichern und vor
  dem Senden (`check_model`); lesbar bleibt er im Feld Model ([configuration.md](../interfaces/configuration.md), auch die Grenzen).
- Dasselbe gilt für das Log auf jeder Stufe: kein Modellname der KI, kein Name eines eigenen Modus (`mode_for_log`), kein
  Projektordner, kein Pfad aus `api_key_file`. Ausnahme ist das Diktat mit Sprachmodell und Mikrofon (aus einer Liste gewählt).
- Den Fehlertext eines KI-Servers zeigen nur die Einstellungsfenster (`ai_test`, `ai_models`): ohne den gesendeten Schlüssel und
  das gesendete Modell (`sent_values` in `dictate-ai`, vor dem Kürzen) und danach durch `secrets::redact` (`for_window`).

- **Diktat nie loggen** (auch nicht mit `DICTATE_DEBUG`): weder Rohtext noch korrigierten oder eingefügten Text, weder
  Zwischenstände noch Antworten der KI-Korrektur; im Log nur Zeichen- und Wortzahlen, Zeiten, Engine, Fensterklasse.
  Einen Schalter dafür gibt es nicht mehr (`debug_text()` und `log_text` sind entfernt). Auch Panic-Meldungen tragen
  keinen Text: `panic_report` (Hook in `dictate`, `dictate-ui`, `dictate-settings`) zeigt Ort und nur feste Meldungen,
  eine zur Laufzeit gebaute (`format!`, `unwrap` auf `Err(text)`, `assert_eq!`) bleibt weg; der Daemon gibt dasselbe an
  Log und Clients weiter (`panic_text`); der Hook ignoriert Schreibfehler auf stderr (ein Panic im Hook bricht den
  Prozess ab). Zeilen von whisper.cpp kommen nur ab INFO ins Log (`whisper_log_trampoline`): whisper-rs-sys definiert
  `WHISPER_DEBUG` in jedem Build mit Debug-Assertions, dann druckt whisper.cpp auf DEBUG-Ebene Prompt-Token (Ende des
  festgeschriebenen Texts) und jedes dekodierte Token im Klartext. `dictate transcribe --stream` meldet den Text nur
  auf stdout, nie in den Statistiken auf stderr. Test `tests/privacy_log.rs` (Marker `DICTATE-PRIVACY-MARKER-7f3a` durch Daemon,
  Streamer, KI-Client, Fehlerpfade).
- Textaktionen: Markierung und Antworten nie loggen (auch nicht mit `DICTATE_DEBUG`), nie in `history.rs`. Nur PRIMARY,
  nie CLIPBOARD lesen. Zwei Ausnahmen: (1) das Einfügen von `dictate-ui` (`crates/dictate-ui/src/bin/dictate-ui/clip.rs`) sichert
  CLIPBOARD, um sie nach dem Einfügen unverändert zurückzulegen; Inhalt nur im Speicher dieses Prozesses, nie loggen,
  nie an Daemon oder KI (trägt sie `x-kde-passwordManagerHint: secret`, wird nur der Hinweis gelesen und getippt).
  (2) Absicht `explain_clipboard` der Befehlspalette: CLIPBOARD wird nur auf diese ausdrückliche Absicht gelesen, mit
  gleicher Frist und Grenze wie PRIMARY (`actions::selection`); bis W7 tat das `dictate act grab --source clipboard`,
  unter niri seit W5 nur `clip::read_clipboard_text` ← `Cmd::ReadClipboard` ← `OutTx::read_clipboard` ← `panel_link::start_read`
  (einziger Weg, Hinweis `secret` = leer). Der Daemon prüft Geheimnisse (Treffer + Cloud = gesperrt mit `describe`),
  speichert die Sitzung und gibt nur die Vorschau zurück; gesendet wird erst mit `act_run` nach Bestätigung im Panel.
  Inhalt nie loggen, nie in `history.rs`, nie ohne Vorschau senden. Keine Shell: ausgeführt wird nur per argv, nie über
  `sh -c` (bis W7 prüfte der Xephyr-Test das für Lua: kein `with_shell`/`io.popen`/`os.execute`).
- Geheimnisfilter: `assets/wordlists/eff_large_wordlist.txt` ist die unveränderte EFF-Liste (Test prüft die Prüfsumme,
  Lizenz CC BY 4.0 seit O1, Hinweis in README); nicht bearbeiten. Neue Arten in `secrets::KINDS` brauchen `describe` (GUI und Panel).
- **Diagnose-Bericht, Ausgaben der Proben und Antworten nie loggen** (auch nicht mit `DICTATE_DEBUG`) und nie in
  `history.rs`; im Log nur Probe, Dauer, Bytes, Zahl der Schwärzungen, Modell und Tokens (Test
  `reports_and_probe_output_never_reach_the_log`). Der Klartext der Pseudonyme erscheint nie im Log, in Copy report oder in
  Aufrufen an den Daemon. Bericht, Ergebnisse und Antworten leben nur im Speicher der Sitzung (höchstens 30 min).
- **Proben in Tests nur gegen Fakes und synthetische Fixtures**, nie gegen das echte System: `ProbeContext::system` und
  `ProbePaths::system` gibt es unter `cfg(test)` nicht (Tests nehmen `ProbePaths::rooted`, `ProbeEnv::with_bin_dir` und
  Fake-Programme in Temp-Ordnern). Keine echten Logs des Rechners des Autors im Repo, auch nicht gekürzt; der Korpus der Fehlalarm-Messung
  entsteht aus `tests/diagnose/corpus/generate.py`.
- **Der Katalog ist die einzige Schranke, keine freien Befehle.** Eine neue Probe ist ein neuer Eintrag in
  `crates/dictate-diagnose/src/`
  (argv-Vorlage als Daten, typisierte Parameter, Grenze, Frist, Begründung „Read-only, weil …“ am Enum; die Tests prüfen
  verbotene Wörter und eine Erlaubnisliste je Programm). Nie `sh -c`, nie `sudo`; Unit, Container, Boot und Ping-Ziel nur
  nach lokaler Auflösung gegen die echten Listen, nie ein Text des Modells als argv-Element. Ändernde Aktionen gibt es nicht.
  Seit Block 11a läuft alles in `dictate-diagnose` (eigener Socket, `docs/interfaces/diagnose.md`); der Daemon leitet nur noch
  für alte Clients weiter, Panel und Overlay fragen seit Block 11b direkt. Prozesse startet nur `run.rs`, eine zweite Stelle fällt in `processes_start_in_one_place_from_the_fixed_programs` auf.
- **`secrets::redact` hat den Modus `Log`** (`Strictness`), `scan` der Textaktionen bleibt unverändert (`Selection`). Das
  Netz vor dem Senden ist `secrets::residue` (was `redact` noch fände), nicht `scan`: `scan` meldete Zeilen wie
  `systemctl show` und sperrte jeden Bericht. Wer `secrets.rs` ändert, hält die Tests der Textaktionen und den
  Fehlalarm-Korpus (Kopf von `crates/dictate-diagnose/src/filter.rs`) grün.
- **Schema der Antwort flach wegen der Grenze der strict-Grammatik:** ein `anyOf` über die damals 34 Proben lehnte die API ab
  („compiled grammar is too large“), und das Produkt fiel still auf „ohne strict“ zurück. Darum `catalog::flat_schema` (ein
  Objekt, `probe` als Aufzählung, jeder Parameter Pflichtfeld „Wert oder null“; Rust entfernt `null` und prüft mit
  `parse_value`). Nicht zu Vereinigungen zurückbauen.
- **Docker nur über den lokalen Socket**, mit eigenem leerem `DOCKER_CONFIG` (`$XDG_RUNTIME_DIR/dictate/diag-docker-config`,
  0500) und `DOCKER_HOST=unix:///var/run/docker.sock`; die Gruppe `docker` ist root-gleich, darum nur lesende Befehle mit
  fester Vorlage (nie `Env`, `Labels`, `exec`).
- **Ein HTTP-Stack:** alle Netzaufrufe (KI gestreamt und am Stück, `/models`, `AiTest`, Modell-Downloads) laufen über
  `crates/dictate-net` (eigenes HTTP/1.1; das Hauptpaket hat es seit Block 11c in keinem Feature-Satz mehr, den fp32-Encoder lädt `dictate-model-download`; rustls *ring* + webpki-roots, `httparse`, Socket-Fristen 50 ms, abbrechbarer
  Connect mit Happy Eyeballs, DNS im Hilfsthread). Kein ureq mehr: ureq 2 kann Gesamtfrist, Leerlauf und sofortigen
  Abbruch nicht zugleich (Begründung im Modulkopf und `PLAN-actions.md`, Aufgabe 7). Nach jedem Socket-Aufruf
  `Limits` prüfen; KI folgt nie Weiterleitungen, nur Downloads über `get_following_https` (nur https, ohne
  Zugangsdaten bei Ursprungswechsel). Test-Wurzeln nur über `test_tls` unter `cfg(test)`, Produktion immer
  webpki-roots; nie „Zertifikat ignorieren“.
