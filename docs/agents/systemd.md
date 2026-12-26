# Härtung der Units

Aus der früheren `CLAUDE.md` (Fallen), unverändert verschoben. Details: [systemd-hardening.md](../systemd-hardening.md).

## Action window (block 9c-2b)

The action panel is the deliberate exception to the child-window rule below. It needs no network and no writable
home. The overlay supplies a launch secret through stdin to the adjacent `dictate-actions open --from-overlay`
which replaces itself with `dictate-actions-panel`. The panels of the palette (block 10c-2) and of the
diagnosis (block 11b: `dictate-diagnose open --from-overlay`, `dictate-diagnose-panel`) are launched the same way. The overlay then moves each panel into a scope of its own (`scopes.rs`): the sandbox belongs
to the process and stays, only the control group changes. A transient service would lose the sandbox. Settings still opens through niri. Exercise this exception with
`DICTATE_UI_UNDER_UNIT=1 tests/wayland/run.sh` in the isolated harness.

## Fallen

- **Härtung der Units** (`docs/systemd-hardening.md`): Kindprozesse erben die Sandbox ihrer Unit. (1) Ein Fenster nie
  als Kind von `dictate-ui` starten, nur über `niri::spawn_at` (das Einstellungsfenster: `dictate_gtk_kit::programs::settings_launch`,
  auch für „Settings“ in den Panels); ein Kind hätte einen nur lesbaren Heimatordner und kein Netz. (2) Ein neues
  Programm im Katalog der Diagnose oder ein neuer Kurzläufer der Palette kommt in `tests/systemd/programs.py` und muss
  dort ohne und unter der Unit gleich antworten (so fielen `ip`/`ping` am Filter und `findmnt`/`lsblk`/`ss` im
  Namespace auf). Das Skript startet die Programme direkt: was `dictate-diagnose` um eine Probe herum tut, zeigen nur seine
  Tests unter der Unit (`under-unit.py dictate-diagnose -- <daemon_diagnose-Binary>`; so fiel auf, dass der Filter
  `setpriority`/`ioprio_set` der Drossel sperrte und keine Probe mehr startete). Ein neuer Systemaufruf im
  Probenstarter braucht darum diesen Lauf. (3) Darum bekommt `dictate-diagnose.service` keine Option, die einen Namespace
  braucht (im User-Manager auch `ProtectClock`, `ProtectHostname`, `CapabilityBoundingSet`): nicht „nachziehen“, solange die
  Diagnose ihre Programme als Kinder startet. `dictate.service` hat seit Block 11a keine Proben mehr und
  seit Block 13a diese Optionen (Regel 11). (4) `dictate-ui` schreibt nur in Zustands-, Cache- und Laufzeitordner (`StateDirectory`,
  `CacheDirectory`, `RuntimeDirectory`, alle `dictate`); ein neuer Schreibpfad im Overlay braucht eine Zeile in der
  Unit. (5) Flüchtige Test-Units nie mit den Verzeichnis-Direktiven unter dem Namen `dictate` (systemd fasst sonst
  die Ordner der laufenden Dienste an) und nie mit der Umgebung des User-Managers (das ist die echte Sitzung):
  `tests/systemd/unit.py` regelt beides. Kein `MemoryDenyWriteExecute` für `dictate-ui` (NVIDIA-OpenGL-Treiber).
  (6) `dictate-text.service` (Phase 1, Block 8) startet keine Kinder und hat darum auch die Namespace-Optionen; seine
  Pflichtproben in `tests/systemd/inside.py` (Konfiguration lesen, TCP, Namensauflösung) zeigt `probe.py dictate-text`.
  Eine neue Lese- oder Netzquelle des Programms braucht dort eine Probe. `/run` ist für das Programm leer bis auf
  Namensauflösung und `/run/media` (Regel 12; Review Block 8, S2); die Bus-Proben unter „options“ müssen verweigert bleiben.
  Braucht es je etwas unter `%t`, ist das eine neue Entscheidung, keine Lockerung nebenbei. `dictate-actions.service`
  (Block 9) hat dieselbe Härtung und dieselben Pflichtproben (`probe.py dictate-actions`); beide Units ändern sich
  gemeinsam oder mit begründeter Abweichung.
  (7) `dictate-palette.service` (Phase 1, Block 10b-1) hat dieselbe Härtung und dieselben Pflichtproben, dazu als einzige
  Erweiterung einen eigenen Zustandsordner: `StateDirectory=dictate-palette` (`StateDirectoryMode=0700`) für `frecency.json`
  und `InaccessiblePaths=-%S/dictate`. Nie `StateDirectory=dictate`: dort schreibt der ungesicherte Daemon (`history.jsonl`),
  ein Netzprozess mit Schreibrecht könnte ihm einen Symlink unterschieben (Review 10b-1, F1), und systemd setzt den Modus bei
  jedem Start, ein geteilter Ordner bekäme den Modus der zuletzt gestarteten Unit (F4). `probe.py dictate-palette` zeigt in
  „needed“ Schreiben, atomares Umbenennen und eine Datei mit 0600 im Zustandsordner und unter „options“, dass sonst nichts
  unter `$HOME` beschreibbar ist (auch `config.toml` nicht, der Daemon ist ihr einziger Schreiber) und der Ordner des Daemons
  nicht lesbar ist (die Probe nimmt dafür einen Wegwerfordner, `tests/systemd/unit.py`). Unter `under-unit.py
  dictate-palette` gelten die Verzeichnis-Direktiven nicht (Regel 5): was der Befehl schreiben muss, nennt `--rw`, nie
  `~/.local/state/dictate`. Alle drei Units ändern sich gemeinsam oder mit begründeter Abweichung.
  (8) `probe.py` für `dictate` (seit Block 13a), `dictate-text`, `dictate-actions`, `dictate-palette` und `dictate-model-download` endet mit 1, sobald eine Probe unter „options“
  unter der Unit erlaubt ist (Review 10b-1, F2; Ausnahme nur `ProtectProc`), nicht nur bei kaputten Pflichtproben;
  `tests/systemd_units.rs` hält die drei Unit-Dateien ohne User-Manager gegeneinander fest. Der Lauf ohne Härtung (Vergleich)
  verbindet sich mit den echten Sockets `%t/bus`, `%t/systemd/private`
  und `/run/dbus/system_bus_socket`: nur so zeigt die Probe, dass `InaccessiblePaths` wirkt (mit `DICTATE_PROBE_RUNTIME` wäre
  `systemd/private` in beiden Läufen „nicht da“). Bei den Werkzeugen ohne Nachricht (`connect`, keine Anmeldung, kein Aufruf); bei `dictate-ui` ein lesendes
  `ListNames`; bei `dictate` (Block 13a) bitten zwei Proben den User-Manager um eine Wegwerf-Unit mit `/usr/bin/true`. Der Docker-Socket wird
  nur verbunden, `/dev/uinput` und ein Eingabegerät werden nur geöffnet und sofort geschlossen, nie beschrieben oder gelesen. Für `dictate-ui` (nicht streng) nennt
  `MUST_BE_DENIED` in `probe.py` die Proben, die verweigert bleiben müssen. Das sind die einzigen bewussten
  Ausnahmen von „System- und Session-Bus privat“. Eine neue Sperr-Probe muss ohne Härtung „allowed“ sein („takes effect“), sonst beweist sie nichts.
  (9) `dictate-diagnose.service` (Phase 1, Block 11a) hat bewusst **nicht** die Härtung der drei Programme, sondern eine eigene
  Liste ohne Namespace-Optionen (bis Block 13a dieselbe wie `dictate.service`), dazu `PartOf=dictate.service` und einen eigenen Zustandsordner; `tests/systemd_units.rs`
  hält das fest. `RestartMode=direct` in `dictate.service` (Block 11c) gehört dazu: ohne die Zeile beendet jeder automatische
  Neustart nach einem Absturz die Diagnose (`tests/systemd/restart_loop.py`, 30 s, eigener User-Manager). Jede andere Abweichung ändert die Rechte der Proben und braucht `programs.py` vorher und nachher. Das echte
  Programm nie im Test mit `diag_collect`, `diag_units` oder `diag_boot_hint` ansprechen (es läse das echte System): unter der
  Unit laufen die Test-Binaries mit Fixtures.
  (10) `dictate-model-download.service` (Phase 1, Block 11c) ist der einzige Dienst mit leerem Heimatordner (`ProtectHome=tmpfs`,
  nur Programm und Modellordner eingehängt). Nie `ProcSubset=pid` oder `MemoryMax=` ergänzen: das Programm entscheidet nach
  `/proc/meminfo` und den Grenzen seiner cgroup, ob fp32 gewünscht ist, beides schaltet den Download stumm ab. `Wants=` in
  `dictate.service` bleibt ohne `After=` (Diktat wartet nie; `restart_loop.py`), das Programm bekommt keine Argumente. Seine
  Statusdatei ist für den Daemon fremde Eingabe: nur Zustand und Zahl, nie Text oder Pfad daraus anzeigen. Tests nie mit dem
  echten Modellordner (`unit.py` ersetzt `BindPaths=`). Nie `Restart=on-failure` ergänzen (lädt bei falscher Prüfsumme immer
  wieder 2,3 GiB): wiederholt wird nur Exit 75, also ein Versuch ohne Übertragung (`tests/systemd/model_download.py`, 25 s).
  (11) `dictate.service` (Phase 1, Block 13a) hat kein Netz (`RestrictAddressFamilies=AF_UNIX`; `IPAddressDeny=any` wirkt im
  User-Manager nicht), die Optionen von `dictate-ui.service` und keinen Bus (leeres `/run`, Regel 12, dazu `InaccessiblePaths` für `%t/bus`, `%t/systemd`, `/dev/uinput`, `/dev/input`;
  nicht ganz `%t`, er braucht `pulse/native` und die Sockets der Werkzeuge). Kein D-Bus-Aufruf und kein `Type=notify` im Daemon: beides scheitert unter der Unit. Der Daemon startet keine Programme und lädt nichts: Modelle laden das
  Einstellungsfenster und `dictate-model-download`. Er schreibt nur in Laufzeit-, Zustands-, Cache- und Konfigurationsordner, den Zustandsordner der
  Palette (Umzug von `frecency.json`) und den Modellordner (Startmarke für fp32). Ein neuer Schreibpfad im Daemon braucht eine
  Zeile in der Unit und eine Probe in `inside.py`, sonst scheitert er erst beim User mit „Read-only file system“. Teilen sich Units einen Ordner,
  nennen alle den Modus 0700. GPU-Tests unter der Unit: `under-unit.py dictate --rw ORDNER -- <Test-Binary> --ignored`.
  (12) Leeres `/run`: Alle Units außer der Diagnose haben `TemporaryFileSystem=/run:ro` und nennen mit `BindReadOnlyPaths=`, was sie dort brauchen
  (Tabelle in `docs/systemd-hardening.md`). Braucht ein Programm oder ein Kurzläufer der Palette Neues unter `/run`, kommt eine Zeile in die Unit, der Name in
  `IN_RUN` (`inside.py`) und in `every_unit_names_what_it_needs_in_run`. Nur Ordner einhängen, nie einzelne Sockets (nach einem Neustart zeigt die Einhängung auf
  den alten), und `%t` nie mit `BindPaths=` (macht es beschreibbar). `dictate-ui` braucht `/run/systemd/system`, sonst verweigern `loginctl` und `systemctl` den
  Dienst (`programs.py` zeigt es). `tests/systemd/run_folder.py` (2 s, eigener User-Manager mit eigenem `/run`) gehört zu jeder Änderung daran.
