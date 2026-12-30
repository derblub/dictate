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
python3 - <<'PY' || exit 1
import gi
gi.require_version("Atspi", "2.0")
from gi.repository import Atspi

def has_field(node):
    if node.get_name() == "Spoken language":
        return True
    return any(has_field(node.get_child_at_index(i)) for i in range(node.get_child_count()))

if not has_field(Atspi.get_desktop(0)):
    raise SystemExit("FAIL  settings page missing from the AT-SPI tree")
print("PASS  settings page reaches AT-SPI")
PY
gui_stop
exit "$fail"
