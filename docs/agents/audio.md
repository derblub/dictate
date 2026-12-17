# Audio, VAD und Vorlauf-Puffer

Aus der früheren `CLAUDE.md` (Fallen), unverändert verschoben.

## Fallen

- **Ohne Silero-VAD erfindet Whisper in Pausen „Vielen Dank.“** VAD nie abschalten.
- **Silero-VAD ist pegelabhängig**: leise Mikrofone (Brio, Sprache um −40 dBFS) nur mit Eingangsverstärkung
  (`crates/dictate-core/src/gain.rs`, `max_gain_db`, Standard 30). Finaler Durchlauf: Schnittkanten weich (`edge_fade_ms`), Pausen unter
  `span_join_ms` bleiben; harte Schnitte kippten Whisper („Test 1, 2, 3“ → „Test“). E2E: `tests/daemon_pulse_real.rs`.

- **Vorlauf-Puffer** (F5 Schritt 3, `src/preroll.rs`, `src/audio/pulse_capture.rs`, `features.preroll`, Standard aus): ein
  Dauerstream mit Ring von 500 ms; der Tastendruck setzt den Ring in derselben Sperre vor die Aufnahme, in der die Weiche
  umstellt (`Standing::go_live`), nie ein zweiter Stream. **Quelle geprüft, nie `pa_simple`:** der Dauerstream und der
  Rückfall beim Tastendruck (`AudioSource::open_pinned`) laufen über `pulse_capture` (asynchrones libpulse, eigener Thread mit
  eigener Hauptschleife): gewählte Quelle vorher auflösen und mit `DONT_MOVE` pinnen, kein PCM vor der Bestätigung
  (`get_device_name` plus Introspektion des eigenen Source-Outputs, alle 5 s erneut; ohne gewählte Quelle wird `@DEFAULT_SOURCE@`
aufgelöst und gepinnt, der Reader abonniert `SERVER` und wechselt auf die neue Standardquelle, ohne eine laufende Aufnahme
zu beenden: `Capture::SourceChanged` leert den Ring, `go_live` fragt vorher den Server), jede Abweichung ist ein Fehler, Frist
  ohne Daten 2 s, `Drop` trennt bestätigt und endet ohne Abkoppeln. PipeWire legt sonst einen Stream auf eine nicht
  vorhandene Quelle oder nach einem Gerätewechsel still auf die Standardquelle, also auf das echte Mikrofon. **Alter nach
  Aufnahmezeit** (`Pace`, `Ring::take`): ein Block ist nur belegt, wenn er im Takt des Servers ankommt; Rückstau, Lücke und
  Verspätung über 50 ms leeren den Ring. **Ende exakt:** `LiveGuard` teilt den Block, der den Zeitpunkt des Endes überspannt;
  nach dem Ende erreicht nichts die Sitzung, und der Ring verwirft alles davor (`floor`). „Aus“ und neue Quelle gelten, sobald
  die Aufnahme zu Ende ist (`sync_standing` liest `pending`), nicht erst nach dem Finalisieren. **Nichts aus Proben ins Log**
  (kein `Tracer`, kein Pegel, keine Position des ersten Signals, keine Ringlänge; Test
  `the_standing_path_has_no_sample_derived_tracing`). Der Ring wird nie geloggt, nie gespeichert, nur an die laufende Aufnahme
  übergeben. Der Dauerstream liest im Leerlauf in 50-ms-Blöcken (`STANDING_FRAGMENT_MS`, Messung dort): 10 ms kosten das
  Vierfache. Tests: Ring und Weiche mit eigener Uhr (`Standing::open_with_clock`), Daemon mit `MockAudio` und
  `realtime_audio`; **echte Pulse-Tests nur gegen den privaten Server** (`tests/pulse_common/private_server.rs`: eigener
  `pipewire`, `wireplumber -p policy`, `pipewire-pulse`, nur virtuelle Geräte, bricht ab, wenn der Server ein anderes Gerät
  kennt) mit Prüfung der Stream-Zahl und der Quelle; der Dauerstream wird nie mitgeschrieben (`Tap`), `DICTATE_E2E_DUMP`
  und `DICTATE_E2E_PREROLL` schließen einander aus.
- **Ort seit Phase 1 Block 4:** der Ring des Vorlauf-Puffers (`Ring`, Takt-Prüfung, `PREROLL_MS`) liegt in
  `crates/dictate-core/src/preroll.rs`; Dauerstream, Weiche (`Standing`, `LiveGuard`) und die Uhr bleiben in
  `src/preroll.rs`. Der Absatz „Vorlauf-Puffer“ bleibt wortgleich wie in der früheren `CLAUDE.md` (Regelkarte).
- **Kern-Sitzung** (`crates/dictate-core/src/session.rs`, Phase 1 Block 4; der Dienst läuft seit Block 6 darauf,
  `src/daemon/live.rs`): Rückstau in einem Schub, höchstens ein Durchlauf, 1 s Pause nach einem Fehler, drei Fehler oder
  Überlauf beenden, außer nach dem Stopp: dann läuft der Finaldurchlauf und der Text bleibt. Die Warteschlange ist in
  Audiozeit begrenzt (`queue_ms`, Standard `stream::QUEUE_MS`, Zahlen im Plan), nicht in Blöcken; eine leere Schlange
  nimmt jeden Block (Vorlauf-Kopf, Audio während des Ladens). Ein Block, der nicht mehr passt, ist verloren: die Sitzung
  endet an der Lücke mit dem Text davor, statt über die Lücke zu raten; der Dienst meldet das sofort (`Msg::AudioCut`)
  und beendet die Aufnahme. Im Dienst greift die Grenze nie (`core_options::service_session`: Längengrenze plus 5 s,
  ohne Längengrenze keine). `finish` wartet nie auf einen laufenden Durchlauf. Der Dienst gibt der
  Sitzung kein `max_listen_s`: er zählt weiter in Wanduhrzeit ab dem Start und beendet dabei auch die Aufnahme; in Audio
  gezählt endete die Sitzung mit Vorlauf früher und verlöre das Ende. Während das Modell lädt, hält der Adapter
  (`live::Feed`) das Audio und gibt es in einem Block an die Sitzung, unter derselben Sperre wie die Aufnahme; der Pegel
  kommt aus der Aufnahme, nicht aus der Sitzung. `tests/core_vs_daemon.rs` prüft Sitzung und Dienst gegen die Fixtures
  von Block 1. Kein Log in der Sitzung, der Sink ist der
  einzige Ausgang. Den Sink ruft sie nie unter einer eigenen Sperre; das letzte Ereignis wartet, bis jede laufende
  Zustellung (ein `Level` im Thread des Aufrufers) zurück ist. Vertrag des Sinks: nicht blockieren, keine Sperre eines
  fütternden Threads abwarten, nicht in die Sitzung zurückrufen.
