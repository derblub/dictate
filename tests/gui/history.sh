#!/usr/bin/env bash
# Copyright (C) 2026 Daniel Kurdoghlian
# Pushing Pixels, Vienna <https://pushingpixels.at>
# SPDX-License-Identifier: GPL-3.0-or-later
# Seite History des Einstellungsfensters im verschachtelten niri gegen den Mock (tests/gui/lib.sh), F3:
#  1. Die Seite lädt die Liste ohne Suchbegriff (Anfrage `history` ohne `query`).
#  2. Suche: Begriff eintippen und Return -> Anfrage `history` mit `query`; „Show all“ -> wieder ohne.
#  3. Delete in der ersten Zeile -> Anfrage `history_delete` mit der Kennung des Eintrags, danach wird neu geladen.
#  4. Tage der Aufbewahrung: Feld ändern, Apply -> `history.retention_days` kommt im set_config an.
# Klickziele aus dem Lage-Log des Fensters (lib.sh, src/gui/layout_log.rs). Screenshots nach $LOGS/history-*.png (zum
# Ansehen, nicht geprüft). Baut niri, Mock und Fenster auch bei Abbruch ab.
# Aufruf: history.sh BINARY        Umgebung: LOGS (Screenshots und Logs)
set -u
BIN=$1
# shellcheck source=lib.sh
source "$(dirname "$0")/lib.sh"
gui_up || exit 1
check() { # name, ist, soll
  if [ "$2" = "$3" ]; then echo "PASS  $1"; else echo "FAIL  $1 (got: $2, expected: $3)"; fail=$((fail + 1)); fi
}
shot() { gshot "$LOGS/history-$1.png"; }
# Anfragen des Mocks als JSON-Zeilen: Ausdruck über die Liste `reqs` (Python)
mock() { python3 -c '
import json, sys
reqs = [json.loads(l) for l in open(sys.argv[1]) if l.strip()]
print(json.dumps(eval(sys.argv[2], {"reqs": reqs}), sort_keys=True))' "$MOCK_LOG" "$1" 2>/dev/null; }
n_cmd() { mock "len([r for r in reqs if r[\"cmd\"] == \"$1\"])" | tr -d '"'; }
click_id() { gclick_id "$1" && sleep 0.3; }

if gui_start -- "$BIN" --page history; then
  gui_waitfor "[ \$(n_cmd history) -ge 1 ]" 5
  check "open: the list is requested without a search term" "$(mock '[r.get("query") for r in reqs if r["cmd"] == "history"][-1]')" null
  shot top

  # 2. Suche
  click_id history.search
  gtype anna
  gkey return
  gui_waitfor "[ \$(n_cmd history) -ge 2 ]" 5
  check "search: Return sends the term to the daemon" "$(mock '[r.get("query") for r in reqs if r["cmd"] == "history"][-1]')" '"anna"'
  shot search

  # 3. Löschen: die Suche zeigt nur den Eintrag mit „Anna“ (Kennung ...0002 im Mock)
  click_id "history.delete[0]"
  gui_waitfor "[ \$(n_cmd history_delete) -ge 1 ]" 5
  check "delete: the id of the shown entry goes to the daemon" "$(mock '[r["id"] for r in reqs if r["cmd"] == "history_delete"][-1]')" '"0000000000000002"'
  gui_waitfor "[ \$(n_cmd history) -ge 3 ]" 5
  check "delete: the list is loaded again with the same search term" "$(mock '[r.get("query") for r in reqs if r["cmd"] == "history"][-1]')" '"anna"'
  shot deleted

  # 4. Tage der Aufbewahrung
  click_id history.retention_days
  gkey ctrl+a
  gtype 3
  gkey tab
  sleep 0.4
  gclick_id apply
  gui_waitfor "[ \$(n_cmd set_config) -ge 1 ]" 5
  check "retention: Apply sends history.retention_days" "$(mock '[r["config"]["history"] for r in reqs if r["cmd"] == "set_config"][-1]')" '{"max_entries": 200, "retention_days": 3}'
  shot retention

  # Das Fenster läuft mit DICTATE_DEBUG: weder der Suchbegriff noch ein Eintragstext darf in seinem Log stehen
  if grep -qiE "anna|Großglockner|schnelle Antwort" "$GUI_LOG" 2>/dev/null; then
    echo "FAIL  log: the window log holds a search term or an entry text"
    fail=$((fail + 1))
  else
    echo "PASS  log: no search term or entry text in the window log"
  fi
fi
gui_stop

# 5. The daemon cannot delete the file: the page says so and asks no more for a confirmation
if gui_start MOCK_CLEAR_FAILS=1 -- "$BIN" --page history; then
  click_id history.clear
  click_id history.clear_confirm
  gui_waitfor '[[ $(gui_spot history.error) == *visible ]]' 5
  check "clear: a failure is shown" "$([[ $(gui_spot history.error) == *visible ]] && echo yes)" yes
  check "clear: the entries stay" "$([[ $(gui_spot 'history.delete[0]') == *[0-9]* ]] && echo yes)" yes
  shot clear-failed
fi
gui_stop

echo "== $fail check(s) failed, screenshots: $LOGS/history-*.png =="
[ "$fail" -eq 0 ]
