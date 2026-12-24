#!/usr/bin/env bash
set -euo pipefail

tests_dir="$(cd "$(dirname "$0")" && pwd)"
test_file="$tests_dir/onlyoffice-fcitx5-headless.nix"
if [ "${1:-}" = "--session" ]; then
  cd "$TEST_TMP"
  export PATH="$TEST_TOOLS/bin:$PATH"
  export XDG_CONFIG_HOME="$TEST_TMP/config"
  export XDG_DATA_HOME="$TEST_TMP/data"
  export XDG_CACHE_HOME="$TEST_TMP/cache"
  export FCITX_ADDON_DIRS="$TEST_TOOLS/lib/fcitx5"
  export XDG_DATA_DIRS="$TEST_TOOLS/share:/usr/share"
  export QT_PLUGIN_PATH="$TEST_TOOLS/lib/qt-5.15.19/plugins"
  export XDG_RUNTIME_DIR="/run/user/$TEST_UID"
  export XMODIFIERS=@im=fcitx
  unset WAYLAND_DISPLAY
  export XDG_SESSION_TYPE=wayland
  export SWAY_RUNTIME_DIR="$TEST_TMP/sway-runtime"
  export WLR_BACKENDS=headless
  export WLR_HEADLESS_OUTPUTS=1
  export WLR_LIBINPUT_NO_DEVICES=1
  export WLR_RENDERER=pixman
  mkdir -m 700 -p "$XDG_CONFIG_HOME/fcitx5" "$XDG_CACHE_HOME" "$SWAY_RUNTIME_DIR"

  cat >"$XDG_CONFIG_HOME/fcitx5/profile" <<'EOF'
[Groups/0]
Name=Default
Default Layout=us
DefaultIM=pinyin

[Groups/0/Items/0]
Name=pinyin
Layout=

[GroupOrder]
0=Default
EOF

  python3 - "$TEST_DOC" <<'PY'
from pathlib import Path
from zipfile import ZIP_DEFLATED, ZipFile
import sys

target = Path(sys.argv[1])
with ZipFile(target, "w", ZIP_DEFLATED) as archive:
    archive.writestr("[Content_Types].xml", '''<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
</Types>''')
    archive.writestr("_rels/.rels", '''<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
</Relationships>''')
    archive.writestr("word/document.xml", '''<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t></w:t></w:r></w:p><w:sectPr/></w:body></w:document>''')
PY

  cat >"$TEST_TMP/sway.conf" <<'EOF'
xwayland enable
input * {
  xkb_layout us
}
EOF

  cleanup_session() {
    set +e
    [ -n "${app_pid:-}" ] && kill "$app_pid" 2>/dev/null
    [ -n "${dbus_monitor_pid:-}" ] && kill "$dbus_monitor_pid" 2>/dev/null
    [ -n "${xim_probe_pid:-}" ] && kill "$xim_probe_pid" 2>/dev/null
    [ -n "${fcitx_pid:-}" ] && kill "$fcitx_pid" 2>/dev/null
    [ -n "${sway_pid:-}" ] && kill "$sway_pid" 2>/dev/null
    wait 2>/dev/null
    rm -f "$TEST_TMP/sway-runtime/${WAYLAND_DISPLAY:-wayland-1}" \
      "$TEST_TMP/sway-runtime/${WAYLAND_DISPLAY:-wayland-1}.lock"
  }
  trap cleanup_session EXIT

  env -u WAYLAND_DISPLAY XDG_RUNTIME_DIR="$TEST_TMP/sway-runtime" \
    sway --unsupported-gpu --debug -c "$TEST_TMP/sway.conf" >"$TEST_TMP/sway.log" 2>&1 &
  sway_pid=$!
  sway_socket=""
  for _ in $(seq 1 100); do
    sway_socket="$(find "$TEST_TMP/sway-runtime" -maxdepth 1 -type s -name 'wayland-*' -print -quit)"
    if [ -n "$sway_socket" ]; then
      break
    fi
    if ! kill -0 "$sway_pid" 2>/dev/null; then
      cat "$TEST_TMP/sway.log" >&2
      exit 1
    fi
    sleep 0.2
  done
  [ -n "$sway_socket" ] || { cat "$TEST_TMP/sway.log" >&2; echo "Sway did not create a Wayland socket" >&2; exit 1; }
  export WAYLAND_DISPLAY="$(basename "$sway_socket")"
  export DISPLAY=:0
  sway_ipc="$(find "$SWAY_RUNTIME_DIR" -maxdepth 1 -type s -name 'sway-ipc*.sock' -print -quit)"
  if [ -n "$sway_ipc" ]; then
    export SWAYSOCK="$sway_ipc"
    swaymsg -t get_seats >"$TEST_TMP/sway-seats.json" 2>&1 || true
  fi

  fcitx5 --replace --disable=wayland >"$TEST_TMP/fcitx5.log" 2>&1 &
  fcitx_pid=$!
  fcitx_ready=0
  for _ in $(seq 1 100); do
    if fcitx5-remote --check >/dev/null 2>&1; then
      fcitx_ready=1
      break
    fi
    sleep 0.2
  done
  [ "$fcitx_ready" -eq 1 ] || { cat "$TEST_TMP/sway.log" "$TEST_TMP/fcitx5.log" >&2; echo "Fcitx5 did not register on the session bus" >&2; exit 1; }
  sleep 2
  fcitx5-remote -o
  fcitx5-remote -g Default
  fcitx5-remote -s pinyin
  sleep 1
  echo "Fcitx5 group before ONLYOFFICE: $(fcitx5-remote -q 2>/dev/null || true)"
  xprop -display "$DISPLAY" -root XIM_SERVERS >"$TEST_TMP/xim-servers.txt" 2>&1 || true
  cat "$TEST_TMP/xim-servers.txt"

  xterm -T Fcitx-XIM-probe -e /bin/sh -c 'read -r line; printf "%s" "$line" > "$TEST_TMP/xterm-input.txt"' &
  xim_probe_pid=$!
  xim_probe_window=""
  for _ in $(seq 1 50); do
    xim_probe_window="$(xdotool search --name Fcitx-XIM-probe 2>/dev/null | head -n 1 || true)"
    [ -n "$xim_probe_window" ] && break
    sleep 0.2
  done
  [ -n "$xim_probe_window" ] || { echo "XIM probe window did not appear" >&2; exit 1; }
  xdotool windowactivate --sync "$xim_probe_window" || xdotool windowfocus --sync "$xim_probe_window"
  sleep 1
  XDG_RUNTIME_DIR="$SWAY_RUNTIME_DIR" wtype -s 500 -d 100 "nihao "
  sleep 1
  xdotool key --clearmodifiers Return
  for _ in $(seq 1 50); do
    [ -f "$TEST_TMP/xterm-input.txt" ] && break
    sleep 0.2
  done
  if [ ! -f "$TEST_TMP/xterm-input.txt" ]; then
    xdotool key --clearmodifiers Return
    for _ in $(seq 1 25); do
      [ -f "$TEST_TMP/xterm-input.txt" ] && break
      sleep 0.2
    done
  fi
  if [ ! -f "$TEST_TMP/xterm-input.txt" ]; then
    kill "$xim_probe_pid" 2>/dev/null || true
    wait "$xim_probe_pid" 2>/dev/null || true
    echo "Xterm XIM probe did not receive Enter" >&2
    exit 1
  fi
  wait "$xim_probe_pid" || true
  python3 - "$TEST_TMP/xterm-input.txt" <<'PY'
from pathlib import Path
import sys
text = Path(sys.argv[1]).read_text()
if not any("\u4e00" <= char <= "\u9fff" for char in text):
    raise SystemExit(f"Fcitx XIM probe did not commit Chinese text: {text!r}")
print(f"Fcitx XIM probe committed Chinese text: {text!r}")
PY

  dbus_monitor_pid=""
  if [ "${MONITOR_DBUS:-0}" = 1 ]; then
    dbus-monitor --address "$DBUS_SESSION_BUS_ADDRESS" --monitor \
      >"$TEST_TMP/dbus-monitor.log" 2>&1 &
    dbus_monitor_pid=$!
    sleep 1
  fi

  "$TEST_APP/bin/onlyoffice" "$TEST_DOC" >"$TEST_TMP/onlyoffice.log" 2>&1 &
  app_pid=$!
  window=""
  for _ in $(seq 1 120); do
    window="$(xdotool search --class ONLYOFFICE 2>/dev/null | head -n 1 || true)"
    [ -n "$window" ] && break
    if ! kill -0 "$app_pid" 2>/dev/null; then
      cat "$TEST_TMP/onlyoffice.log" >&2
      cat "$TEST_TMP/fcitx5.log" >&2
      exit 1
    fi
    sleep 1
  done
  if [ -z "$window" ]; then
    grim "$TEST_TMP/sway-failure.png" || true
    xwininfo -root -tree >&2 || true
    cat "$TEST_TMP/sway.log" "$TEST_TMP/fcitx5.log" "$TEST_TMP/onlyoffice.log" >&2
    echo "ONLYOFFICE window did not appear" >&2
    exit 1
  fi

  xdotool windowactivate --sync "$window" || xdotool windowfocus --sync "$window"
  sleep 10
  # XIM focus is not exposed as a D-Bus input context, so focus the document
  # canvas directly instead of using fcitx5-remote to detect it.
  swaymsg '[class="ONLYOFFICE"] focus' >/dev/null
  swaymsg seat seat0 cursor set 370 292 >/dev/null
  swaymsg seat seat0 cursor press button1 >/dev/null
  swaymsg seat seat0 cursor release button1 >/dev/null
  sleep 2
  XDG_RUNTIME_DIR="$SWAY_RUNTIME_DIR" grim "$TEST_TMP/sway-$TEST_CASE-before-input.png" || true
  echo "Focused ONLYOFFICE document canvas for XIM input."
  fcitx5-remote -s pinyin
  sleep 1
  # wtype sends virtual-keyboard events through Sway, which mirrors a real
  # keyboard on this headless Wayland/Xwayland session.
  XDG_RUNTIME_DIR="$SWAY_RUNTIME_DIR" wtype -s 500 -d 100 "nihao "
  # Close the active composition before saving so Fcitx does not consume
  # subsequent keyboard input in this headless Xwayland session.
  fcitx5-remote -c
  xdotool mousemove --sync 20 74 click 1
  swaymsg -t get_seats >"$TEST_TMP/sway-seats-after-keyboard.json" 2>&1 || true
  sleep 1
  XDG_RUNTIME_DIR="$SWAY_RUNTIME_DIR" grim "$TEST_TMP/sway-$TEST_CASE-during-input.png" || true
  sleep 1
  sleep 4
  XDG_RUNTIME_DIR="$SWAY_RUNTIME_DIR" grim "$TEST_TMP/sway-$TEST_CASE.png" || true

  if [ "${MONITOR_DBUS:-0}" = 1 ]; then
    tail -200 "$TEST_TMP/dbus-monitor.log" >&2 || true
  fi

  python3 - "$TEST_DOC" <<'PY'
from pathlib import Path
from zipfile import ZipFile
import sys
import xml.etree.ElementTree as ET

path = Path(sys.argv[1])
with ZipFile(path) as archive:
    root = ET.fromstring(archive.read("word/document.xml"))
text = "".join(node.text or "" for node in root.iter("{http://schemas.openxmlformats.org/wordprocessingml/2006/main}t"))
if not any("\u4e00" <= char <= "\u9fff" for char in text):
    raise SystemExit(f"Fcitx5 did not commit Chinese text; saved document contains {text!r}")
print(f"{sys.argv[1]} contains committed Chinese text: {text!r}")
PY

  exit 0
fi
tmp_dir="$(mktemp -d "${TMPDIR:-/tmp}/onlyoffice-fcitx5.XXXXXX")"
chmod 711 "$tmp_dir"
test_user=""
bus_backup=""
bus_pid=""
documents_created=0
sandbox_backup=""
sandbox_created=0

cleanup() {
  if [ -n "$bus_pid" ]; then
    kill "$bus_pid" 2>/dev/null || true
    wait "$bus_pid" 2>/dev/null || true
  fi
  if [ -n "$bus_backup" ] && [ -S "$bus_backup" ]; then
    rm -f "/run/user/$test_uid/bus"
    mv "$bus_backup" "/run/user/$test_uid/bus"
  fi
  rm -f "/home/dev/Documents/ime-test-$$-current.docx"
  rm -f "/home/dev/Documents/.~lock.ime-test-$$-current.docx#"
  if [ "$documents_created" = 1 ]; then
    rmdir /home/dev/Documents 2>/dev/null || true
  fi
  if [ -n "$sandbox_backup" ] && [ -d "$sandbox_backup" ]; then
    rm -rf /home/dev/.sandboxes/onlyoffice
    mv "$sandbox_backup" /home/dev/.sandboxes/onlyoffice
  elif [ "$sandbox_created" = 1 ]; then
    rm -rf /home/dev/.sandboxes/onlyoffice
  fi
  if [ "${KEEP_TEST_TMP:-0}" = 1 ]; then
    echo "Keeping headless logs and snapshots in $tmp_dir" >&2
  else
    rm -rf "$tmp_dir"
  fi
}
trap cleanup EXIT

need() {
  command -v "$1" >/dev/null || { echo "required command missing: $1" >&2; exit 1; }
}

need nix-build
echo "Building the pinned headless test tools and current ONLYOFFICE package with Nix..."
tools="$(nix-build "$test_file" -A testTools --no-out-link)"
current_app="$(nix-build "$test_file" -A app --no-out-link)"

if [ "$(id -u)" -eq 0 ]; then
  need setpriv
  if awk -F: '$1 == "dev" { found = 1 } END { exit !found }' /etc/passwd; then
    test_user=dev
  else
    echo "Running as root without a dedicated unprivileged account; sandbox isolation cannot be safely exercised." >&2
    exit 1
  fi
  test_uid="$(id -u "$test_user")"
  test_gid="$(id -g "$test_user")"
else
  test_uid="$(id -u)"
  test_gid="$(id -g)"
fi

runtime="/run/user/$test_uid"
bus_backup="$runtime/bus.onlyoffice-test-$$"
if [ -S "$runtime/bus" ]; then
  mv "$runtime/bus" "$bus_backup"
fi
setpriv --reuid="$test_uid" --regid="$test_gid" --clear-groups env XDG_RUNTIME_DIR="$runtime" \
  "$tools/bin/dbus-daemon" --nofork --nopidfile \
  --config-file="$tools/share/dbus-1/session.conf" \
  --address="unix:path=$runtime/bus" >"$tmp_dir/dbus.log" 2>&1 &
bus_pid=$!
for _ in $(seq 1 100); do
  [ -S "$runtime/bus" ] && break
  if ! kill -0 "$bus_pid" 2>/dev/null; then
    cat "$tmp_dir/dbus.log" >&2
    exit 1
  fi
  sleep 0.1
done
[ -S "$runtime/bus" ] || { cat "$tmp_dir/dbus.log" >&2; echo "private D-Bus session did not become ready" >&2; exit 1; }

run_case() {
  local name="$1"
  local app="$2"
  local home="$tmp_dir/home-$name"
  local doc="$home/Documents/ime-test-$$-$name.docx"
  local script="$home/run-case.sh"

  if [ "$name" = current ]; then
    doc="/home/dev/Documents/ime-test-$$-$name.docx"
    if [ ! -d /home/dev/Documents ]; then
      mkdir -p /home/dev/Documents
      chown "$test_uid:$test_gid" /home/dev/Documents
      documents_created=1
    fi
  fi

  mkdir -p "$home/Documents"
  chmod 700 "$home"
  cp "$0" "$script"
  chmod 755 "$script"
  if [ -n "$test_user" ]; then
    chown -R "$test_uid:$test_gid" "$home" "$script"
    echo "Running $name ONLYOFFICE in headless Sway..."
    setpriv --reuid="$test_uid" --regid="$test_gid" --clear-groups env -u LC_ALL \
      HOME="$home" XDG_RUNTIME_DIR="$runtime" DBUS_SESSION_BUS_ADDRESS="unix:path=$runtime/bus" \
      LOCALE_ARCHIVE="$tools/lib/locale/locale-archive" LC_CTYPE=zh_CN.UTF-8 \
      XDG_CONFIG_HOME="$home/config" \
      TEST_TMP="$home" TEST_DOC="$doc" TEST_CASE="$name" TEST_APP="$app" TEST_TOOLS="$tools" \
      TEST_UID="$test_uid" TEST_GID="$test_gid" SWAY_RUNTIME_DIR="$home/sway-runtime" \
      MONITOR_DBUS="${MONITOR_DBUS:-0}" \
      "$script" --session
  else
    echo "Running $name ONLYOFFICE in headless Sway..."
    env -u LC_ALL HOME="$home" LOCALE_ARCHIVE="$tools/lib/locale/locale-archive" LC_CTYPE=zh_CN.UTF-8 \
      XDG_CONFIG_HOME="$home/config" TEST_CASE="$name" TEST_APP="$app" TEST_TOOLS="$tools" \
      TEST_UID="$test_uid" TEST_GID="$test_gid" TEST_TMP="$home" TEST_DOC="$doc" \
      SWAY_RUNTIME_DIR="$home/sway-runtime" MONITOR_DBUS="${MONITOR_DBUS:-0}" \
      DBUS_SESSION_BUS_ADDRESS="unix:path=$runtime/bus" "$script" --session
  fi
}

if [ -n "$test_user" ]; then
  sandbox_backup="$tmp_dir/onlyoffice-sandbox-backup"
  if [ -e /home/dev/.sandboxes/onlyoffice ]; then
    mv /home/dev/.sandboxes/onlyoffice "$sandbox_backup"
  else
    sandbox_backup=""
    sandbox_created=1
  fi
fi
run_case current "$current_app"
echo "Current ONLYOFFICE accepted and saved Chinese input through Fcitx5."
exit 0

