{ pkgs, configuration }:
let
  cfg = (import (pkgs.path + "/nixos/lib/eval-config.nix") {
    inherit pkgs;
    modules = [
      configuration
      {
        desktop.theme.extraSwitchHooks = ''
          sleep 0.15
          echo "$MODE" > "$XDG_RUNTIME_DIR/reloaded"
        '';
      }
    ];
  }).config;
  package = name: pkgs.lib.findFirst (p: (p.pname or p.name or "") == name)
    (throw "Missing package ${name}") cfg.environment.systemPackages;
  etc = cfg.environment.etc;
  check = pkgs.writeShellScript "check-theme" ''
    set -euo pipefail
    darkman run > "$HOME/darkman.log" 2>&1 &
    daemon=$!
    trap 'kill "$daemon" || :; cat "$HOME/darkman.log"' EXIT
    ${cfg.systemd.user.services.theme-seed.serviceConfig.ExecStart}
    state="$XDG_RUNTIME_DIR/desktop-theme"
    check_mode() {
      test "$(darkman get)" = "$1"
      test "$(cat "$state/mode")" = "$1"
      test "$(cat "$XDG_RUNTIME_DIR/reloaded")" = "$1"
      test "$(dconf read /org/gnome/desktop/interface/color-scheme)" = "'prefer-$1'"
      for version in 3 4; do
        cmp "$state/gtk-settings.ini" "$XDG_CONFIG_HOME/gtk-$version.0/settings.ini"
      done
      for app in waybar anyrun swaync; do
        cmp "$state/colors.css" "$XDG_CONFIG_HOME/$app/colors.css"
      done
      grep -F "$2" "$HOME/.config/niri/theme.kdl"
      ${cfg.desktop.windowManager.niri.package}/bin/niri validate --config ${etc."xdg/niri/config.kdl".source}
      grep -F "$3" "$state/colors.css"
    }
    test "$(cat "$state/mode")" = "$(darkman get)"
    theme-ctl set light
    check_mode light '#5AADED' 'rgba(186, 199, 255, 0.85)'
    theme-ctl toggle
    check_mode dark '#1B4BAB' 'rgba(27, 23, 49, 0.85)'
    mv "$XDG_CONFIG_HOME/anyrun/colors.css" "$HOME/previous.css"
    theme-ctl set dark
    check_mode dark '#1B4BAB' 'rgba(27, 23, 49, 0.85)'
    theme-ctl toggle &
    first=$!
    theme-ctl toggle
    wait "$first"
    check_mode dark '#1B4BAB' 'rgba(27, 23, 49, 0.85)'
    mv "$state/gtk-settings.ini" "$HOME/previous.ini"
    theme-sync-apply
    check_mode dark '#1B4BAB' 'rgba(27, 23, 49, 0.85)'
    # 配置路径被目录占用时不能发布成功标记。修复后同模式重试应当成功。
    mv "$XDG_CONFIG_HOME/anyrun/colors.css" "$HOME/before-failure.css"
    mkdir "$XDG_CONFIG_HOME/anyrun/colors.css"
    if theme-ctl set dark; then exit 1; fi
    test ! -e "$state/mode"
    rmdir "$XDG_CONFIG_HOME/anyrun/colors.css"
    theme-ctl set dark
    check_mode dark '#1B4BAB' 'rgba(27, 23, 49, 0.85)'
    if grep -F 'No schemas installed' "$HOME/darkman.log"; then exit 1; fi
  '';
in
pkgs.runCommand "theme-runtime" {
  nativeBuildInputs = [
    pkgs.dbus pkgs.dconf (package "darkman") (package "theme-ctl") (package "theme-sync-apply")
  ];
} ''
  export HOME="$TMPDIR/home" XDG_RUNTIME_DIR="$TMPDIR/run" XDG_CONFIG_HOME="$TMPDIR/config"
  export XDG_DATA_DIRS="$XDG_CONFIG_HOME:${pkgs.dconf}/share"
  mkdir -p "$XDG_CONFIG_HOME/darkman" "$XDG_RUNTIME_DIR" "$HOME"
  cp ${etc."xdg/darkman/theme-switch.sh".source} "$XDG_CONFIG_HOME/darkman/theme-switch.sh"
  cp ${etc."xdg/darkman/config.yaml".source} "$XDG_CONFIG_HOME/darkman/config.yaml"
  grep -Fx 'dark = "desktop-palette-dark"' ${etc."xdg/rio/config.toml".source}
  grep -Fx 'light = "desktop-palette-light"' ${etc."xdg/rio/config.toml".source}
  grep -Fx 'reversed = true' ${etc."xdg/yazi/theme.toml".source}
  dbus-run-session --config-file=${pkgs.dbus}/share/dbus-1/session.conf -- ${check}
  touch "$out"
''
