#!/usr/bin/env bash
# Copyright (C) 2026 Daniel Kurdoghlian
# Pushing Pixels, Vienna <https://pushingpixels.at>
# SPDX-License-Identifier: GPL-3.0-or-later
# Linux screen reader smoke test. Requires at-spi2-core and Python GObject introspection.
# Usage: tests/gui/accessibility.sh target/release/dictate-settings
set -u
source "$(dirname "$0")/lib.sh"
gui_up || exit 1
export HOME="$NESTED_DIR" GSETTINGS_BACKEND=memory
unset AT_SPI_BUS_ADDRESS AT_SPI_BUS NO_AT_BRIDGE
nested_spawn logind env DBUS_SESSION_BUS_ADDRESS="$DBUS_SYSTEM_BUS_ADDRESS" FAKE_LOGIND_LOG="$T/logind.calls" python3 "$GUI_ROOT/tests/wayland/fake-logind"
nested_wait 5 grep -q ready "$T/logind.log" || exit 1
nested_private_bus session || exit 1
export DBUS_SESSION_BUS_ADDRESS="$NESTED_PRIVATE_BUS_ADDR"
nested_spawn bridge env ATSPI_DBUS_IMPLEMENTATION=dbus-daemon /usr/lib/at-spi-bus-launcher
private_bridge() {
    local bus=(gdbus call --session --dest org.a11y.Bus --object-path /org/a11y/bus --method)
    "${bus[@]}" org.freedesktop.DBus.Properties.Set org.a11y.Status IsEnabled '<true>' || return 1
    "${bus[@]}" org.a11y.Bus.GetAddress | grep -Fq "unix:path=$NESTED_RT/"
}
nested_wait 5 private_bridge || { echo "FAIL  no private AT-SPI bus"; exit 1; }
gui_start -- "$1" --page general || exit 1
check_page() {
    python3 - "$1" "$2" "${3:-}" <<'PY' || exit 1
import sys
import gi
gi.require_version("Atspi", "2.0")
from gi.repository import Atspi

def walk(node):
    yield node
    for i in range(node.get_child_count()):
        child = node.get_child_at_index(i)
        if child is not None:
            yield from walk(child)

page, field, value = sys.argv[1:]
nodes = list(walk(Atspi.get_desktop(0)))
tabs = [n for n in nodes if n.get_role() == Atspi.Role.PAGE_TAB]
selected = [n for n in tabs if n.get_state_set().contains(Atspi.StateType.SELECTED)]
if len(tabs) != 12 or len(selected) != 1 or selected[0].get_name() != page:
    raise SystemExit("FAIL  page selection in AT-SPI")
combo = next((n for n in nodes if n.get_role() == Atspi.Role.COMBO_BOX and n.get_name() == field), None)
if combo is None:
    raise SystemExit("FAIL  missing named setting in AT-SPI")
if value and not combo.get_description().startswith("Selected: " + value):
    raise SystemExit("FAIL  closed setting does not describe the selected choice")
print("PASS  named setting and selected tab on", page)
PY
}
check_page General "Spoken language" German
for _ in {1..13}; do gkey tab; done
gkey space
gkey tab
gkey tab
gkey space
check_page General "Spoken language" English
gui_stop
gui_start -- "$1" --page general || exit 1
gkey tab
gkey tab
gkey space
check_page Audio Microphone
gui_stop
exit "$fail"
