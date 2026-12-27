#!/usr/bin/env bash
set -euo pipefail
XDG_RUNTIME_DIR=$(mktemp -d)
export XDG_RUNTIME_DIR
export HOME="$XDG_RUNTIME_DIR"
export XDG_CONFIG_HOME="$XDG_RUNTIME_DIR/config"
export TERMFILECHOOSER_MANAGED_CONFIG="$2"
mkdir -p "$XDG_CONFIG_HOME/termfilechooser-rs"
cat >"$XDG_CONFIG_HOME/termfilechooser-rs/config.toml" <<TOML
schema_version = 1
[chooser]
initial_directory = "home"
[placement]
default_location = "host"
[[execution_locations]]
id = "host"
launcher = ["{ui}", "--session-bootstrap", "{session_bootstrap}"]
title_format = "File chooser test"
[[executors]]
id = "probe"
display_name = "Probe"
sort_order = 1
command = ["$BASH", "$XDG_RUNTIME_DIR/choose", "{operation}", "{start_directory}", "{result_file}"]
[[routes]]
operation = "open-file"
executors = ["probe"]
TOML
cat >"$XDG_RUNTIME_DIR/choose" <<'SCRIPT'
echo host >> "$XDG_RUNTIME_DIR/calls"
printf '%s\0' "$HOME/host-file" > "$3"
SCRIPT
touch "$HOME/host-file"
"$1/bin/termfilechooser-daemon" &
daemon=$!
trap 'kill "$daemon" || true; wait "$daemon" || true; rm -rf "$XDG_RUNTIME_DIR"' EXIT
backend=org.freedesktop.impl.portal.desktop.termfilechooser_rs
for i in {1..100}; do
    busctl --user --no-pager list | grep -F "$backend" >/dev/null && break
    sleep .05
done
choose() {
    busctl --user call "$backend" /org/freedesktop/portal/desktop org.freedesktop.impl.portal.FileChooser OpenFile 'osssa{sv}' /request/test "$1" "" Test 0
}
choose managed-app-filechooser-demo-app-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa | grep -F ' 2 0'
test ! -e "$XDG_RUNTIME_DIR/calls"
choose ordinary.desktop | grep -F "file://$HOME/host-file"
test "$(cat "$XDG_RUNTIME_DIR/calls")" = host
