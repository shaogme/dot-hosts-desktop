{
  config,
  pkgs,
  lib,
  options,
  ...
}:

with lib;

let
  cfg = config.desktop.theme;
  paletteLib = import ./palette.nix { inherit lib; };

  # 只有自动模式提供位置，否则 Darkman 会在下一次日出/日落覆盖固定模式。
  darkmanConfig = optionalString (cfg.mode == "auto") ''
    lat: ${toString cfg.solar.latitude}
    lng: ${toString cfg.solar.longitude}
  '' + ''
    usegeoclue: ${boolToString (cfg.mode == "auto" && cfg.solar.useGeoclue)}
    portal: ${boolToString cfg.portal.enable}
  '';

  # 同目录原子替换，避免读者看到半份 CSS、GTK 配置或完成标记。
  themeFiles = ''
    RUNTIME_DIR="''${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"
    THEME_DIR="$RUNTIME_DIR/desktop-theme"
    CONFIG_DIR="''${XDG_CONFIG_HOME:-$HOME/.config}"
    mkdir -p "$THEME_DIR"
    atomic_write() {
      local dst="$1" tmp
      mkdir -p "$(dirname "$dst")"
      tmp=$(mktemp "$dst.XXXXXX")
      if ! install -Dm644 /dev/stdin "$tmp" || ! mv -fT "$tmp" "$dst"; then
        rm -f "$tmp"
        return 1
      fi
    }
    sync_gtk() {
      local dst
      for dst in "$CONFIG_DIR"/gtk-{3,4}.0/settings.ini; do
        if ! ${pkgs.diffutils}/bin/cmp -s "$THEME_DIR/gtk-settings.ini" "$dst"; then
          atomic_write "$dst" < "$THEME_DIR/gtk-settings.ini"
        fi
      done
    }
  '';

  # 正常切换直接调用 sync_gtk。路径单元只负责外部修改和删除后的修复。
  themeSyncScriptBin = pkgs.writeShellScriptBin "theme-sync-apply" ''
    set -euo pipefail
    export PATH="${lib.makeBinPath [ pkgs.coreutils pkgs.darkman ]}:$PATH"
    ${themeFiles}
    exec 9>"$THEME_DIR/apply.lock"
    ${pkgs.util-linux}/bin/flock -w 15 9
    if [ -f "$THEME_DIR/gtk-settings.ini" ]; then
      sync_gtk
    else
      mode=$(darkman get)
      exec 9>&-
      THEME_SEED=1 exec ${themeSwitchScript} "$mode"
    fi
  '';
  themeSyncScript = "${themeSyncScriptBin}/bin/theme-sync-apply";

  # 全局主题切换 Hook 脚本（部署到 XDG_DATA_DIRS/darkman/）
  # Darkman 异步触发，mode 只在配置、广播及刷新钩子全部完成后发布。
  themeSwitchScript = pkgs.writeShellScript "theme-switch" ''
    set -euo pipefail
    DCONF_BIN="${pkgs.dconf}/bin/dconf"
    GSETTINGS_BIN="${pkgs.glib}/bin/gsettings"
    export PATH="${lib.makeBinPath (cfg.hookBasePackages ++ cfg.hookExtraPackages)}:$PATH"
    export GIO_EXTRA_MODULES="${pkgs.dconf.lib}/lib/gio/modules''${GIO_EXTRA_MODULES:+:$GIO_EXTRA_MODULES}"
    export GSETTINGS_BACKEND=dconf
    export XDG_DATA_DIRS="${pkgs.gsettings-desktop-schemas}/share/gsettings-schemas/${pkgs.gsettings-desktop-schemas.name}:''${XDG_DATA_DIRS:-/run/current-system/sw/share}"
    MODE="''${1:-}"
    case "$MODE" in dark|light) ;; *) echo "Invalid theme: $MODE" >&2; exit 2 ;; esac
    ${themeFiles}
    exec 9>"$THEME_DIR/apply.lock"
    ${pkgs.util-linux}/bin/flock -w 15 9
    rm -f "$THEME_DIR/mode"

    # 选取当前模式的主题变量（仅核心 GTK/光标/dconf，Niri 等由各模块自注入） ──
    if [ "$MODE" = "dark" ]; then
      GTK_THEME="${cfg.dark.gtkTheme}"
      ICON_THEME="${cfg.dark.iconTheme}"
      CURSOR_NAME="${cfg.dark.cursor.name}"
      CURSOR_SIZE="${toString cfg.dark.cursor.size}"
      DCONF_COLOR_SCHEME="'prefer-dark'"
    else
      GTK_THEME="${cfg.light.gtkTheme}"
      ICON_THEME="${cfg.light.iconTheme}"
      CURSOR_NAME="${cfg.light.cursor.name}"
      CURSOR_SIZE="${toString cfg.light.cursor.size}"
      DCONF_COLOR_SCHEME="'prefer-light'"
    fi

    # ── 3. 写入运行时 SSOT ──────────────────────────────────────────────
    GTK_SETTINGS_CONTENT="[Settings]
gtk-theme-name=$GTK_THEME
gtk-icon-theme-name=$ICON_THEME
gtk-cursor-theme-name=$CURSOR_NAME
gtk-cursor-theme-size=$CURSOR_SIZE
gtk-application-prefer-dark-theme=$([ "$MODE" = "dark" ] && echo 1 || echo 0)
"
    printf '%s' "$GTK_SETTINGS_CONTENT" | atomic_write "$THEME_DIR/gtk-settings.ini"
    # 与 theme-sync 共用同步逻辑，不等待另一个 systemd 任务。
    sync_gtk

    # gsettings 使用 dconf 后端。缺失 schema 时仍可直接写入 dconf。
    set_interface() {
      if ! "$GSETTINGS_BIN" set org.gnome.desktop.interface "$1" "$2"; then
        echo "[theme-switch] gsettings set $1 failed, falling back to dconf write" >&2
        "$DCONF_BIN" write "/org/gnome/desktop/interface/$1" "$2"
      fi
    }
    set_interface color-scheme "$DCONF_COLOR_SCHEME"
    set_interface gtk-theme "'$GTK_THEME'"
    set_interface icon-theme "'$ICON_THEME'"
    set_interface cursor-theme "'$CURSOR_NAME'"
    set_interface cursor-size "$CURSOR_SIZE"

    # ── 5. 各模块 seedSafe 钩子（冷启动可安全执行，仅落盘，不阻塞） ─────
    ${lib.concatStringsSep "\n" cfg.hookFragmentsSeedSafe}
    # ── 6. 各模块 reload 钩子（需守护进程就绪，seed 阶段跳过） ──
    if [ -z "''${THEME_SEED:-}" ]; then
      :
      ${lib.concatStringsSep "\n" cfg.hookFragmentsReload}
      ${lib.concatStringsSep "\n" cfg.hookFragments}
      ${cfg.extraSwitchHooks}
    fi
    printf '%s\n' "$MODE" | atomic_write "$THEME_DIR/mode"
  '';


  # Darkman 的 socket 和脚本分别异步更新。两者一致才算完成。
  waitForTheme = ''
    wait_for_theme() {
      local expected="$1" i current
      for ((i=0; i<150; i++)); do
        if [ -s "$THEME_STATE" ] && current=$(darkman get) &&
           [[ "$current" =~ ^(dark|light)$ ]] &&
           [[ "$expected" == auto || "$expected" == "$current" ]] &&
           [[ "$(cat "$THEME_STATE")" == "$current" ]]; then
          return 0
        fi
        sleep 0.1
      done
      echo "等待主题 $expected 应用超时，请检查 journalctl --user -u darkman.service" >&2
      return 1
    }
  '';

  themeCtlScript = pkgs.writeShellScriptBin "theme-ctl" ''
    set -euo pipefail
    export PATH="${lib.makeBinPath cfg.hookBasePackages}:$PATH"
    RUNTIME_DIR="''${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"
    THEME_STATE="$RUNTIME_DIR/desktop-theme/mode"
    DCONF_BIN="${pkgs.dconf}/bin/dconf"
    HOOK_SH="/etc/xdg/darkman/theme-switch.sh"
    ${waitForTheme}

    lock_command() {
      exec 8>"$RUNTIME_DIR/theme-ctl.lock"
      ${pkgs.util-linux}/bin/flock -w 20 8
    }

    apply_mode() {
      local current
      current=$(darkman get)
      if [[ "$current" == "$1" ]]; then
        # 同模式 set 不产生事件，显式修复缺失的文件。
        timeout 15s ${themeSwitchScript} "$1"
      else
        rm -f "$THEME_STATE"
        darkman set "$1"
      fi
      wait_for_theme "$1"
    }

    usage() {
      echo "用法: theme-ctl <status [--strict]|doctor|set dark|set light|auto|toggle>"
      echo ""
      echo "命令:"
      echo "  status [--strict]  显示当前主题状态（含 portal/dconf/hook 自检；--strict 下不一致即非零）"
      echo "  doctor          只读深度诊断（portal 聚合/dconf/hook PATH），FAIL 即非零"
      echo "  set dark        强制切换为深色模式"
      echo "  set light       强制切换为浅色模式"
      echo "  auto            切换为根据太阳起落自适应模式"
      echo "  toggle          翻转当前主题"
    }

    get_current_mode() {
      if [ -f "$THEME_STATE" ]; then
        local m; m="$(cat "$THEME_STATE" | tr -d '\n' | tr -d ' ')"
        if [ "$m" = "dark" ] || [ "$m" = "light" ]; then
          echo "$m"
        else
          echo "dark"
        fi
      elif command -v darkman >/dev/null 2>&1; then
        if ! darkman get; then echo "unknown"; fi
      else
        echo "unknown"
      fi
    }

    # 期望聚合值：dark→u 1，light→u 2
    expected_aggregate() {
      if [ "$1" = "dark" ]; then echo "u 1"; else echo "u 2"; fi
    }
    expected_dconf() {
      if [ "$1" = "dark" ]; then echo "'prefer-dark'"; else echo "'prefer-light'"; fi
    }

    do_status() {
      STRICT=0
      if [ "''${1:-}" = "--strict" ]; then STRICT=1; fi
      FAIL=0
      MODE=$(get_current_mode)
      echo "当前模式: $MODE"
      if [[ ! -s "$THEME_STATE" ]] || ! grep -Exq 'dark|light' "$THEME_STATE"; then FAIL=1; fi
      for app in waybar swaync anyrun; do
        if ! cmp -s "$RUNTIME_DIR/desktop-theme/colors.css" "''${XDG_CONFIG_HOME:-$HOME/.config}/$app/colors.css"; then
          echo "$app 调色板未同步" >&2
          FAIL=1
        fi
      done
      ${optionalString ((config.desktop.windowManager.niri.enable or false) && (config.desktop.windowManager.niri.themeIntegration.enable or false)) ''
        focus=${escapeShellArg cfg.dark.niri.focusRingActiveColor}
        if [[ "$MODE" == light ]]; then focus=${escapeShellArg cfg.light.niri.focusRingActiveColor}; fi
        if ! grep -Fq "    active-color \"$focus\"" "$HOME/.config/niri/theme.kdl"; then
          echo "Niri 焦点环未同步" >&2
          FAIL=1
        fi
      ''}
      for dst in "''${XDG_CONFIG_HOME:-$HOME/.config}"/gtk-{3,4}.0/settings.ini; do
        if ! cmp -s "$RUNTIME_DIR/desktop-theme/gtk-settings.ini" "$dst"; then
          echo "GTK 配置未同步: $dst" >&2
          FAIL=1
        fi
      done
      if command -v darkman >/dev/null 2>&1; then
        if DM="$(darkman get)"; then
          echo "Darkman 模式: $DM"
          if [[ "$DM" != "$MODE" ]]; then FAIL=1; fi
        else
          echo "Darkman 模式: 未运行" >&2
          FAIL=1
        fi
      fi
      if [ -f "$RUNTIME_DIR/desktop-theme/gtk-settings.ini" ]; then
        echo "GTK 配置 (runtime SSOT):"
        grep -E "^gtk-theme-name|^gtk-icon-theme-name" "$RUNTIME_DIR/desktop-theme/gtk-settings.ini" | sed 's/^/  /' || echo "  warn: gtk-settings.ini 为空" >&2
        echo "  运行时文件: $RUNTIME_DIR/desktop-theme/gtk-settings.ini"
      elif [ -f "$RUNTIME_DIR/desktop-theme/mode" ]; then
        echo "GTK 配置: (runtime 部分初始化: mode=$MODE 但 gtk-settings.ini 缺失)"
        echo "  运行时文件: $RUNTIME_DIR/desktop-theme/gtk-settings.ini (缺失)"
        echo "  建议: 运行 theme-ctl set $MODE 或 systemctl --user restart theme-seed.service"
        FAIL=1
      else
        echo "GTK 配置: (runtime 未初始化)"
        FAIL=1
      fi
      GTK3_HOST="''${XDG_CONFIG_HOME:-$HOME/.config}/gtk-3.0/settings.ini"
      GTK4_HOST="''${XDG_CONFIG_HOME:-$HOME/.config}/gtk-4.0/settings.ini"
      if [ -L "$GTK3_HOST" ]; then
        echo "宿主机 GTK3: symlink -> $(readlink "$GTK3_HOST") (将被 theme-sync 替换)"
      elif [ -f "$GTK3_HOST" ]; then
        echo "宿主机 GTK3: $(grep -E "^gtk-theme-name" "$GTK3_HOST" | head -1 | sed 's/^/  /')"
      else
        echo "宿主机 GTK3: 未找到 ($GTK3_HOST)"
      fi
      if [ -L "$GTK4_HOST" ]; then
        echo "宿主机 GTK4: symlink -> $(readlink "$GTK4_HOST")"
      elif [ -f "$GTK4_HOST" ]; then
        echo "宿主机 GTK4: $(grep -E "^gtk-theme-name" "$GTK4_HOST" | head -1 | sed 's/^/  /')"
      else
        echo "宿主机 GTK4: 未找到 ($GTK4_HOST)"
      fi
      if command -v systemctl >/dev/null 2>&1; then
        _svc_active() {
          systemctl --user is-active "$1" >/dev/null 2>&1
        }
        if _svc_active theme-sync.service; then
          echo "theme-sync 服务: active"
        else
          echo "theme-sync 服务: inactive (oneshot, normal)"
        fi
        if _svc_active theme-seed.service; then
          echo "theme-seed 服务: active"
        else
          echo "theme-seed 服务: inactive"
        fi
      fi
      if command -v darkman >/dev/null 2>&1 && systemctl --user is-active darkman.service >/dev/null 2>&1; then
        echo "darkman 服务: active (running)"
        darkman get | sed 's/^/  /' || echo "  warn: darkman get 失败" >&2
      else
        if command -v systemctl >/dev/null 2>&1; then
          if systemctl --user is-active darkman.service >/dev/null 2>&1; then
            echo "darkman 服务: active"
          else
            echo "darkman 服务: inactive"
          fi
        else
          echo "darkman 服务: inactive"
        fi
      fi
      if [ ! -f "$RUNTIME_DIR/desktop-theme/gtk-settings.ini" ]; then
        if [ -d "$RUNTIME_DIR/desktop-theme/gtk-settings.ini" ]; then
          echo "  诊断: gtk-settings.ini 为目录"
        fi
        echo "  建议: theme-ctl set $MODE"
      fi
      # ── 1/3：portal 聚合值 vs 期望 ──
      if command -v busctl >/dev/null 2>&1; then
        if AGGR="$(busctl --user call org.freedesktop.portal.Desktop /org/freedesktop/portal/desktop org.freedesktop.portal.Settings Read ss "org.freedesktop.appearance" "color-scheme" 2>&1)"; then
          echo "portal 聚合 color-scheme: $AGGR (期望 $(expected_aggregate "$MODE"))"
          if ! echo "$AGGR" | grep -q "$(expected_aggregate "$MODE")$"; then
            echo "warn: portal 聚合值与 mode=$MODE 不一致" >&2
            FAIL=1
          fi
        else
          echo "warn: busctl Desktop Read color-scheme 调用失败: $AGGR" >&2
          FAIL=1
        fi
      else
        echo "warn: busctl 缺失，跳过 portal 聚合检查" >&2
        FAIL=1
      fi
      # ── 2/3：dconf vs 期望 ──
      if [ -x "$DCONF_BIN" ]; then
        if DVAL="$("$DCONF_BIN" read /org/gnome/desktop/interface/color-scheme 2>&1)"; then
          if [ -z "$DVAL" ]; then
            echo "warn: dconf color-scheme 为空（期望 $(expected_dconf "$MODE")）" >&2
            FAIL=1
          else
            echo "dconf color-scheme: $DVAL (期望 $(expected_dconf "$MODE"))"
            if [ "$DVAL" != "$(expected_dconf "$MODE")" ]; then
              echo "warn: dconf 值与 mode=$MODE 不一致" >&2
              FAIL=1
            fi
          fi
        else
          echo "warn: dconf read 失败: $DVAL" >&2
          FAIL=1
        fi
      else
        echo "warn: $DCONF_BIN 缺失" >&2
        FAIL=1
      fi
      # ── 3/3：hook 自检（绝对路径 + base 非空） ──
      if [ -f "$HOOK_SH" ]; then
        if grep -q "DCONF_BIN=" "$HOOK_SH" && grep -q "${pkgs.dconf}/bin/dconf" "$HOOK_SH"; then
          echo "hook 自检: DCONF 绝对路径 OK"
        else
          echo "warn: hook 未含 dconf 绝对路径 ($HOOK_SH)" >&2
          FAIL=1
        fi
        if grep -q "GSETTINGS_BIN=" "$HOOK_SH"; then
          echo "hook 自检: GSETTINGS 绝对路径 OK"
        else
          echo "warn: hook 未含 gsettings 绝对路径" >&2
          FAIL=1
        fi
        if grep -q "2>/dev/null || true" "$HOOK_SH"; then
          echo "warn: hook 仍含静默掩盖 2>/dev/null || true" >&2
          FAIL=1
        fi
      else
        echo "warn: hook 脚本缺失: $HOOK_SH" >&2
        FAIL=1
      fi
      if [ "$STRICT" = "1" ] && [ "$FAIL" != "0" ]; then
        echo "status --strict: 检查未通过 (exit 2)" >&2
        return 2
      fi
      if [ "$FAIL" != "0" ]; then
        echo "warn: status 发现不一致（详见上文 warn），建议运行 theme-ctl doctor" >&2
      fi
      return 0
    }

    do_doctor() {
      local status_failed=0
      do_status --strict || status_failed=1
      FAIL=$status_failed
      echo "MODE  EXPECTED_AGG  EXPECTED_DCONF"
      MODE=$(get_current_mode)
      echo "mode=$MODE aggregate=$(expected_aggregate "$MODE") dconf=$(expected_dconf "$MODE")"
      echo "--- [1/5] busctl Desktop 直调 ---"
      if command -v busctl >/dev/null 2>&1; then
        if busctl --user call org.freedesktop.portal.Desktop /org/freedesktop/portal/desktop org.freedesktop.portal.Settings Read ss "org.freedesktop.appearance" "color-scheme"; then
          echo "OK: Desktop Read"
        else
          echo "FAIL: Desktop Read" >&2; FAIL=1
        fi
        if command -v darkman >/dev/null 2>&1; then
          echo "--- [2/5] darkman 直调 ---"
          if darkman get; then echo "OK: darkman get"; else echo "FAIL: darkman get" >&2; FAIL=1; fi
        fi
        echo "--- [3/5] portal 配置文件 ---"
        for f in /etc/xdg/xdg-desktop-portal/niri-portals.conf /etc/xdg/xdg-desktop-portal/portals.conf /run/current-system/sw/share/xdg-desktop-portal/portals/darkman.portal; do
          if [ -f "$f" ]; then echo "== $f =="; cat "$f" || { echo "FAIL: cat $f" >&2; FAIL=1; }; else echo "skip: $f 缺失"; fi
        done
        if grep -rq "org.freedesktop.impl.portal.Settings" /etc/xdg/xdg-desktop-portal/ 2>/dev/null; then
          echo "OK: Settings 路由存在"
        else
          echo "FAIL: Settings 路由缺失" >&2; FAIL=1
        fi
      else
        echo "FAIL: busctl 缺失" >&2; FAIL=1
      fi
      echo "--- [4/5] dconf dump ---"
      if [ -x "$DCONF_BIN" ]; then
        if "$DCONF_BIN" dump /org/gnome/desktop/interface/; then echo "OK: dconf dump"; else echo "FAIL: dconf dump" >&2; FAIL=1; fi
      else
        echo "FAIL: $DCONF_BIN 缺失" >&2; FAIL=1
      fi
      echo "--- [5/5] hook PATH/绝对路径 + bind ---"
      if [ -f "$HOOK_SH" ]; then
        grep -m1 "^export PATH\|DCONF_BIN" "$HOOK_SH" || { echo "FAIL: hook PATH/DCONF_BIN 缺失" >&2; FAIL=1; }
        if grep -q "2>/dev/null || true" "$HOOK_SH"; then echo "FAIL: hook 含静默掩盖" >&2; FAIL=1; else echo "OK: hook 无静默掩盖"; fi
      else
        echo "FAIL: $HOOK_SH 缺失" >&2; FAIL=1
      fi
      ls -i "$RUNTIME_DIR/desktop-theme/" 2>&1 || { echo "FAIL: runtime ls" >&2; FAIL=1; }
      if [ "$FAIL" != "0" ]; then echo "doctor: FAIL (exit 1)" >&2; return 1; fi
      echo "doctor: OK"
      return 0
    }

    case "''${1:-}" in
      status)
        do_status "''${2:-}"
        ;;
      doctor)
        do_doctor
        ;;
      set)
        TARGET_MODE="''${2:-}"
        if [ "$TARGET_MODE" != "dark" ] && [ "$TARGET_MODE" != "light" ]; then
          echo "错误: 必须指定 dark 或 light" >&2
          usage
          exit 1
        fi
        lock_command
        apply_mode "$TARGET_MODE"
        ;;
      auto)
        ${optionalString (cfg.mode != "auto") ''
          echo "当前 Nix 配置锁定了 ${cfg.mode}，请先将 desktop.theme.mode 设置为 auto。" >&2
          exit 1
        ''}
        lock_command
        systemctl --user restart darkman.service
        wait_for_theme auto
        ;;
      toggle)
        lock_command
        CURRENT=$(darkman get)
        if [[ "$CURRENT" == dark ]]; then apply_mode light; else apply_mode dark; fi
        ;;
      *)
        usage
        exit 1
        ;;
    esac
  '';


in
{
  options.desktop.theme = {
    enable = mkOption {
      type = types.bool;
      default = true;
      description = "是否启用全局浅色/深色主题控制中枢与视觉管理。";
    };

    mode = mkOption {
      type = types.enum [ "auto" "dark" "light" ];
      default = "auto";
      description = ''
        全局主题运行模式：
        - "auto": 默认根据日出日落时间自动在浅色与深色之间切换；
        - "dark": 强制锁定深色模式；
        - "light": 强制锁定浅色模式。
      '';
    };

    solar = {
      latitude = mkOption {
        type = types.float;
        default = 31.2304;
        description = "日出日落计算纬度（度数）。";
      };
      longitude = mkOption {
        type = types.float;
        default = 121.4737;
        description = "日出日落计算经度（度数）。";
      };
      useGeoclue = mkOption {
        type = types.bool;
        default = false;
        description = "是否启用 GeoClue 动态获取当前地理位置。";
      };
    };

    icons = {
      enable = mkOption {
        type = types.bool;
        default = true;
        description = "是否启用并配置桌面与 GTK 图标主题（如 Adwaita、hicolor-icon-theme）。";
      };

      package = mkPackageOption pkgs "adwaita-icon-theme" { };

      name = mkOption {
        type = types.str;
        default = "Adwaita";
        description = "默认图标主题名称（静态，不随深浅色切换变化）。";
      };
    };

    cursor = {
      name = mkOption {
        type = types.str;
        default = "Adwaita";
        description = "默认光标主题名称（静态，不随深浅色切换变化）。";
      };

      size = mkOption {
        type = types.int;
        default = 24;
        description = "默认光标尺寸大小。";
      };
    };

    # 用于 Niri 焦点环宽度（切换时使用）
    layout = {
      focusRing = {
        width = mkOption {
          type = types.int;
          default = 4;
          description = "焦点环宽度（逻辑像素），在主题切换 KDL 片段中使用。";
        };
      };
    };

    palette = {
      dark = {
        background = mkOption { type = types.str; default = paletteLib.palettes.dark.background; description = "深色模式背景主色。"; };
        backgroundCard = mkOption { type = types.str; default = paletteLib.palettes.dark.backgroundCard; description = "深色模式卡片背景色。"; };
        foreground = mkOption { type = types.str; default = paletteLib.palettes.dark.foreground; description = "深色模式前景主色。"; };
        foregroundMuted = mkOption { type = types.str; default = paletteLib.palettes.dark.foregroundMuted; description = "深色模式前景次级色。"; };
        foregroundDim = mkOption { type = types.str; default = paletteLib.palettes.dark.foregroundDim; description = "深色模式前景暗淡色。"; };
        border = mkOption { type = types.str; default = paletteLib.palettes.dark.border; description = "深色模式边框色。"; };
        activeBorder = mkOption { type = types.str; default = paletteLib.palettes.dark.activeBorder; description = "深色模式活动边框/强调色。"; };
        onAccent = mkOption { type = types.str; default = paletteLib.palettes.dark.onAccent; description = "强调色背景上的文字颜色。"; };
        accent = mkOption { type = types.str; default = paletteLib.palettes.dark.accent; description = "深色模式强调色。"; };
        hoverBg = mkOption { type = types.str; default = paletteLib.palettes.dark.hoverBg; description = "深色模式悬停背景。"; };
        hoverBgLight = mkOption { type = types.str; default = paletteLib.palettes.dark.hoverBgLight; description = "深色模式浅悬停背景。"; };
        selectedBg = mkOption { type = types.str; default = paletteLib.palettes.dark.selectedBg; description = "深色模式选中背景。"; };
        glow = mkOption { type = types.str; default = paletteLib.palettes.dark.glow; description = "深色模式发光/光晕色。"; };
        warning = mkOption { type = types.str; default = paletteLib.palettes.dark.warning; description = "深色模式警告色。"; };
        critical = mkOption { type = types.str; default = paletteLib.palettes.dark.critical; description = "深色模式危险色。"; };
      };
      light = {
        background = mkOption { type = types.str; default = paletteLib.palettes.light.background; description = "浅色模式背景主色。"; };
        backgroundCard = mkOption { type = types.str; default = paletteLib.palettes.light.backgroundCard; description = "浅色模式卡片背景色。"; };
        foreground = mkOption { type = types.str; default = paletteLib.palettes.light.foreground; description = "浅色模式前景主色。"; };
        foregroundMuted = mkOption { type = types.str; default = paletteLib.palettes.light.foregroundMuted; description = "浅色模式前景次级色。"; };
        foregroundDim = mkOption { type = types.str; default = paletteLib.palettes.light.foregroundDim; description = "浅色模式前景暗淡色。"; };
        border = mkOption { type = types.str; default = paletteLib.palettes.light.border; description = "浅色模式边框色。"; };
        activeBorder = mkOption { type = types.str; default = paletteLib.palettes.light.activeBorder; description = "浅色模式活动边框/强调色。"; };
        onAccent = mkOption { type = types.str; default = paletteLib.palettes.light.onAccent; description = "强调色背景上的文字颜色。"; };
        accent = mkOption { type = types.str; default = paletteLib.palettes.light.accent; description = "浅色模式强调色。"; };
        hoverBg = mkOption { type = types.str; default = paletteLib.palettes.light.hoverBg; description = "浅色模式悬停背景。"; };
        hoverBgLight = mkOption { type = types.str; default = paletteLib.palettes.light.hoverBgLight; description = "浅色模式浅悬停背景。"; };
        selectedBg = mkOption { type = types.str; default = paletteLib.palettes.light.selectedBg; description = "浅色模式选中背景。"; };
        glow = mkOption { type = types.str; default = paletteLib.palettes.light.glow; description = "浅色模式发光/光晕色。"; };
        warning = mkOption { type = types.str; default = paletteLib.palettes.light.warning; description = "浅色模式警告色。"; };
        critical = mkOption { type = types.str; default = paletteLib.palettes.light.critical; description = "浅色模式危险色。"; };
      };
    };

    dark = {
      gtkTheme = mkOption {
        type = types.str;
        default = "Adwaita-dark";
        description = "深色模式下的 GTK 主题名称。";
      };
      iconTheme = mkOption {
        type = types.str;
        default = "Adwaita";
        description = "深色模式下的图标主题名称。";
      };
      cursor = {
        name = mkOption { type = types.str; default = "Adwaita"; description = "深色模式下的光标主题名称。"; };
        size = mkOption { type = types.int; default = 24; description = "深色模式下的光标尺寸。"; };
      };
      niri = {
        focusRingActiveColor = mkOption { type = types.str; default = cfg.palette.dark.activeBorder; description = "深色模式下 Niri 焦点环活动颜色。"; };
        borderActiveColor = mkOption { type = types.str; default = cfg.palette.dark.activeBorder; description = "深色模式下 Niri 边框活动颜色。"; };
        inactiveColor = mkOption { type = types.str; default = cfg.palette.dark.foregroundDim; description = "深色模式下 Niri 非活动焦点环颜色。"; };
        borderInactiveColor = mkOption { type = types.str; default = paletteLib.composite cfg.palette.dark.border cfg.palette.dark.background; description = "深色模式下 Niri 非活动静态边框颜色（全局边框色合成到背景色）。"; };
      };
      wallpaper = mkOption {
        type = types.nullOr (types.either types.path types.str);
        default = null;
        description = "深色模式下展示的桌面壁纸图片路径。";
      };
    };

    light = {
      gtkTheme = mkOption {
        type = types.str;
        default = "Adwaita";
        description = "浅色模式下的 GTK 主题名称。";
      };
      iconTheme = mkOption {
        type = types.str;
        default = "Adwaita";
        description = "浅色模式下的图标主题名称。";
      };
      cursor = {
        name = mkOption { type = types.str; default = "Adwaita"; description = "浅色模式下的光标主题名称。"; };
        size = mkOption { type = types.int; default = 24; description = "浅色模式下的光标尺寸。"; };
      };
      niri = {
        focusRingActiveColor = mkOption { type = types.str; default = cfg.palette.light.activeBorder; description = "浅色模式下 Niri 焦点环活动颜色。"; };
        borderActiveColor = mkOption { type = types.str; default = cfg.palette.light.activeBorder; description = "浅色模式下 Niri 边框活动颜色。"; };
        inactiveColor = mkOption { type = types.str; default = cfg.palette.light.foregroundDim; description = "浅色模式下 Niri 非活动焦点环颜色。"; };
        borderInactiveColor = mkOption { type = types.str; default = paletteLib.composite cfg.palette.light.border cfg.palette.light.background; description = "浅色模式下 Niri 非活动静态边框颜色（全局边框色合成到背景色）。"; };
      };
      wallpaper = mkOption {
        type = types.nullOr (types.either types.path types.str);
        default = null;
        description = "浅色模式下展示的桌面壁纸图片路径。";
      };
    };

    extraSwitchHooks = mkOption {
      type = types.lines;
      default = "";
      description = "主题切换时执行的附加 Bash 脚本片段（可接收参数 \$1 为 dark 或 light）。";
    };

    portal = {
      enable = mkOption {
        type = types.bool;
        default = true;
        description = "是否将 darkman 注册为 XDG Settings Portal 后端，使 Firefox、WebKit、Electron 等应用通过 org.freedesktop.portal.Settings 实时感知深浅色切换。启用后 darkman 将作为 Settings Portal 最高优先级后端。注意：本选项只提供排序数据，所有权在 niri 会话路由（niri 聚合器），theme 不再直写任何 xdg.portal.config。";
      };
      settingsBackends = mkOption {
        type = types.listOf types.str;
        default = [ "darkman" "gtk" "gnome" ];
        description = "XDG Settings Portal 后端优先级列表（全局契约，不允许各模块覆盖排序）。首项为 darkman 时由 darkman 直接广播 color-scheme，其余为回退（gtk 读取 dconf，gnome 为兜底）。实际路由由 desktop.windowManager.niri.portal 经聚合器写入 xdg.portal.config.niri。";
      };
    };

    homeManager = {
      enable = mkOption {
        type = types.bool;
        default = true;
        description = "若系统中启用了 Home Manager，是否自动将主题配置注入到所有 Home Manager 用户中。";
      };
    };

    hookBasePackages = mkOption {
      type = types.listOf types.package;
      default = with pkgs; [
        coreutils
        gnugrep
        gnused
        bash
        systemd
        dconf
        glib
        gsettings-desktop-schemas
        darkman
        diffutils
      ];
      defaultText = literalExpression "with pkgs; [ coreutils gnugrep gnused bash systemd dconf glib gsettings-desktop-schemas darkman diffutils ]";
      description = ''
        主题切换钩子基础依赖（theme 内部独占，不允许功能模块覆盖）。
        hook 正确性不再依赖 PATH 拼接（dconf/gsettings 已改绝对路径），此处仅供 doctor/调试使用。
      '';
    };

    hookExtraPackages = mkOption {
      type = types.listOf types.package;
      default = [ ];
      description = ''
        功能模块唯一允许追加的 hook 依赖口子（多定义自动拼接，不丢 base）。
        用法：desktop.theme.hookExtraPackages = [ pkgs.xxx ];（niri/waybar/swaync/awww 等）。
      '';
    };

    hookFragments = mkOption {
      type = types.listOf types.lines;
      default = [];
      description = ''
        各功能模块注入的主题切换钩子片段列表（内部，兼容旧接口，视为 reload 级）。
        由各相关模块通过 desktop.theme.hookFragments 显式声明，
        最终在 theme-switch.sh 中按序拼接于 extraSwitchHooks 之前。
      '';
    };

    hookFragmentsSeedSafe = mkOption {
      type = types.listOf types.lines;
      default = [];
      description = ''
        冷启动 seed 阶段可安全执行的钩子片段（仅落盘，不依赖守护进程存活）。
        例如 niri 的 theme.kdl 生成。由各模块通过 desktop.theme.hookFragmentsSeedSafe 显式声明，
        seed 服务仅执行此级，禁止阻塞 reload 操作。
      '';
    };

    hookFragmentsReload = mkOption {
      type = types.listOf types.lines;
      default = [];
      description = ''
        需在图形会话就绪后执行的 reload 级钩子片段（依赖 swaync/waybar/niri/awww 守护进程）。
        由各模块通过 desktop.theme.hookFragmentsReload 显式声明，seed 阶段跳过，避免 04:13 swaync-client 阻塞。
      '';
    };
  };

  config = mkIf cfg.enable (mkMerge [
    {
      # 0. 统一调色板：运行时 colors.css 生成 (seedSafe, 仅落盘)
      #    生成 $RUNTIME_DIR/desktop-theme/colors.css (SSOT) + $XDG_CONFIG_HOME/* 相对导入副本
      desktop.theme.hookFragmentsSeedSafe = [
        ''
          # --- Unified palette colors.css (由 modules/theme/palette.nix 统一生成, seedSafe 仅落盘) ---
          if [ "$MODE" = "dark" ]; then
            UNIFIED_CSS=${lib.escapeShellArg (paletteLib.toCss cfg.palette.dark)}
          else
            UNIFIED_CSS=${lib.escapeShellArg (paletteLib.toCss cfg.palette.light)}
          fi
          printf '%s' "$UNIFIED_CSS" | atomic_write "$THEME_DIR/colors.css"
          for app in waybar swaync anyrun; do
            atomic_write "$CONFIG_DIR/$app/colors.css" < "$THEME_DIR/colors.css"
          done
        ''
      ];

      # 1. 基础系统软件包（强制包含 dconf/glib/schemas）
      environment.systemPackages = optionals cfg.icons.enable [
        cfg.icons.package
        pkgs.hicolor-icon-theme
      ] ++ [
        pkgs.darkman
        themeCtlScript
        pkgs.dconf
        pkgs.glib
        pkgs.gsettings-desktop-schemas
        themeSyncScriptBin
      ];

      # 2. 全局会话环境变量
      environment.sessionVariables = {
        XCURSOR_THEME = cfg.cursor.name;
        XCURSOR_SIZE = toString cfg.cursor.size;
      };

      # 3. 部署 Darkman 配置文件（符合 XDG 规范：/etc/xdg/darkman/config.yaml）
      environment.etc."xdg/darkman/config.yaml".text = darkmanConfig;

      # 4. 部署主题切换钩子脚本到 XDG_DATA_DIRS
      #    Darkman 会自动搜索 $XDG_DATA_DIRS/darkman/ 下的可执行文件
      environment.etc."xdg/darkman/theme-switch.sh" = {
        source = themeSwitchScript;
        mode = "0755";
      };

      # 5. Systemd 用户服务：Darkman 守护进程
      systemd.user.services.darkman = {
        description = "Framework for dark-mode and light-mode transitions (Darkman)";
        documentation = [ "man:darkman(1)" ];
        partOf = [ "graphical-session.target" ];
        after = [ "graphical-session.target" ];
        wantedBy = [ "graphical-session.target" ];
        unitConfig = {
          ConditionEnvironment = "WAYLAND_DISPLAY";
        };
        serviceConfig = {
          Type = "dbus";
          BusName = "nl.whynothugo.darkman";
          ExecStartPre = "${pkgs.writeShellScript "darkman-prepare" ''
            set -eu
            rm -f "$XDG_RUNTIME_DIR/desktop-theme/mode"
            ${optionalString (cfg.mode != "auto") ''
              cache="''${XDG_CACHE_HOME:-$HOME/.cache}/darkman"
              mkdir -p "$cache"
              printf %s ${cfg.mode} > "$cache/mode.txt"
            ''}
          ''}";
          ExecStart = "${pkgs.darkman}/bin/darkman run";
          Restart = "on-failure";
          TimeoutStopSec = 15;
        } // optionalAttrs (cfg.mode != "auto") {
          ExecStartPost = "${pkgs.darkman}/bin/darkman set ${cfg.mode}";
        };
        environment = {
          XDG_CONFIG_DIRS = "/etc/xdg";
          XDG_DATA_DIRS = "/etc/xdg:/run/current-system/sw/share:/etc/profiles/per-user/%u/share";
        };
      };

      # 等待 Darkman 首次回调，禁止在其启动之前猜测模式。
      systemd.user.services.theme-seed = {
        description = "Wait for the initial Darkman theme";
        partOf = [ "graphical-session.target" ];
        wants = [ "darkman.service" ];
        after = [ "darkman.service" ];
        before = [ "swaync.service" "waybar.service" ];
        wantedBy = [ "graphical-session.target" ];
        unitConfig.ConditionEnvironment = "WAYLAND_DISPLAY";
        serviceConfig = {
          Type = "oneshot";
          RemainAfterExit = true;
          RuntimeDirectory = "desktop-theme";
          RuntimeDirectoryMode = "0755";
          ExecStart = "${pkgs.writeShellScript "theme-seed-apply" ''
            set -euo pipefail
            export PATH="${lib.makeBinPath [ pkgs.darkman pkgs.coreutils ]}:$PATH"
            THEME_STATE="$XDG_RUNTIME_DIR/desktop-theme/mode"
            ${waitForTheme}
            if ! wait_for_theme auto || [ ! -f "$XDG_RUNTIME_DIR/desktop-theme/gtk-settings.ini" ]; then
              THEME_SEED=1 exec ${themeSwitchScript} "$(darkman get)"
            fi
          ''}";
        };
      };

      # 5b. Systemd tmpfiles：预建宿主机 GTK 配置目录
      systemd.user.tmpfiles.rules = [
        "d %h/.config/gtk-3.0 0755 - - -"
        "d %h/.config/gtk-4.0 0755 - - -"
      ];

      # 5c. Systemd 用户服务：theme-sync 同步服务（runtime SSOT → 宿主机可变配置）
      # 注意：不再声明 RuntimeDirectory，避免与 theme-seed 共享目录竞争导致 SSOT 被 systemd 清理
      # 目录生命周期完全由 theme-seed (RuntimeDirectory) + 脚本内 mkdir -p 接管
      systemd.user.services.theme-sync = {
        description = "Synchronize GTK theme from runtime SSOT to user config";
        documentation = [ "man:theme-ctl(1)" ];
        partOf = [ "graphical-session.target" ];
        after = [ "graphical-session.target" ];
        serviceConfig = {
          Type = "oneshot";
          ExecStart = "${themeSyncScript}";
          RemainAfterExit = false;
        };
      };

      # 5d. Systemd path 监听：runtime 变化时自动触发同步
      systemd.user.paths.theme-sync = {
        description = "Watch runtime GTK theme for changes and trigger sync";
        wantedBy = [ "graphical-session.target" ];
        partOf = [ "graphical-session.target" ];
        pathConfig = {
          TriggerLimitIntervalSec = "2s";
          TriggerLimitBurst = 20;
          PathChanged = "%t/desktop-theme/gtk-settings.ini";
          Unit = "theme-sync.service";
        };
      };

      # 6. 确保 dconf 服务可以被 Darkman Hook 调用（强制 true，不允许覆盖）
      programs.dconf.enable = mkForce true;

      # 7. Portal 数据面：theme 只出排序数据，不再直写任何 xdg.portal.config。
      #    niri 会话不读 common，Settings 所有权已移交 niri 聚合器（见 niri/default.nix）。
      #    此处仅保留 dbus 包注册 + 评估期 lint。
      services.dbus.packages = mkIf cfg.portal.enable [ pkgs.darkman ];

      assertions =
        let
          normPortalVal = v:
            if v == null then "<missing>"
            else if builtins.isList v then builtins.concatStringsSep ";" v
            else toString v;
          expectedBackends =
            if cfg.portal.enable then cfg.portal.settingsBackends else [ "gtk" "gnome" ];
        in
        [
          {
            assertion =
              config.xdg.portal.config.common."org.freedesktop.impl.portal.Settings" or null == null;
            message = "portal 配置错误：禁止直写 xdg.portal.config.common.Settings（niri 会话不读 common）。请经 desktop.windowManager.niri.portal / portal 聚合器声明 Settings 排序。";
          }
          {
            assertion =
              !(config.desktop.windowManager.niri.enable or false) ||
              (normPortalVal (config.xdg.portal.config.niri."org.freedesktop.impl.portal.Settings" or null) == normPortalVal expectedBackends);
            message = "portal 配置错误：xdg.portal.config.niri.Settings 与 desktop.theme.portal.settingsBackends 不一致。";
          }
        ];
    }

    (optionalAttrs (options ? home-manager) {
      home-manager = mkIf cfg.homeManager.enable {
        sharedModules = [
          ({ config, lib, ... }: {
            home.packages = optionals cfg.icons.enable [
              cfg.icons.package
              pkgs.hicolor-icon-theme
            ];

            # HM 的 gtk 模块默认会生成指向 /nix/store 的只读 symlink
            # （xdg.configFile."gtk-3.0/settings.ini"），与 runtime SSOT 冲突导致 EROFS。
            # 此处禁用 HM 的 settings.ini 生成，改由 theme-sync.service 原子同步接管；
            # 图标包仍通过 home.packages 提供，主题内容由 darkman 驱动的 runtime 提供。
            gtk = mkIf cfg.icons.enable {
              enable = true;
              iconTheme = {
                name = cfg.icons.name;
                package = cfg.icons.package;
              };
            };

            # 覆盖 HM 生成的只读文件：强制不启用其 settings.ini，交由同步服务管理
            xdg.configFile."gtk-3.0/settings.ini".enable = lib.mkForce false;
            xdg.configFile."gtk-4.0/settings.ini".enable = lib.mkForce false;
          })
        ];
      };
    })
  ]);
}
