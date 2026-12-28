{
  pkgs,
  lib,
  config,
  waybarDataPackage,
  ...
}:

with lib;

let
  cfg = config.desktop.bar.waybar;
  paletteLib = import ../../../theme/palette.nix { inherit lib; };
  # 优先使用用户通过 desktop.theme.palette 配置的调色板，回退至 palette.nix 默认
  paletteDark = (config.desktop.theme.palette.dark or paletteLib.palettes.dark);
  fallbackCss = paletteLib.toCss paletteDark;
  dataCfg = cfg.data;
  powerEnabled = dataCfg.power.enable;
  backlightEnabled = dataCfg.backlight.enable;
  stream = module: "${waybarDataPackage}/bin/waybar-data stream ${module}";
  mediaAction = action: ''
    player=$(${waybarDataPackage}/bin/waybar-data target media) || exit 1
    exec ${pkgs.playerctl}/bin/playerctl --player="$player" ${action}
  '';
  brightnessAction = direction: ''
    device=$(${waybarDataPackage}/bin/waybar-data target backlight) || exit 1
    exec ${pkgs.brightnessctl}/bin/brightnessctl --device="$device" set ${toString dataCfg.backlight.scrollStep}%${direction}
  '';
  swayncClient = "${config.desktop.notification.swaync.package}/bin/swaync-client";

  waybarGamemodeToggleScript = pkgs.writeShellScriptBin "waybar-gamemode-toggle" ''
    set -u
    CACHE_FILE="''${XDG_CACHE_HOME:-$HOME/.cache}/niri_gamemode"
    CONFIG_DIR="''${XDG_CONFIG_HOME:-$HOME/.config}/niri"

    if [ ! -f "$CONFIG_DIR/config.kdl" ]; then
      CONFIG_DIR="/etc/xdg/niri"
    fi

    if [ -f "$CACHE_FILE" ]; then
      rm -f "$CACHE_FILE"
      ${pkgs.niri}/bin/niri msg action load-config-file --path "$CONFIG_DIR/config.kdl" >/dev/null 2>&1 || true
    else
      mkdir -p "$(dirname "$CACHE_FILE")"
      touch "$CACHE_FILE"
      ${pkgs.niri}/bin/niri msg action load-config-file --path "$CONFIG_DIR/config-gamemode.kdl" >/dev/null 2>&1 || true
    fi
  '';

  settings = {
    reload_style_on_change = true;
    layer = "top";
    position = cfg.position;
    spacing = 0;
    height = 42;
    margin-top = 4;
    margin-left = 10;
    margin-right = 10;
    modules-left = [ ];
    modules-center = [
      "group/center4"
      "group/center3"
      "custom/workspaces"
      "group/center2"
    ];
    modules-right = [ ];

    "group/center4" = {
      orientation = "inherit";
      modules = [
        "custom/menu"
        "custom/window"
        "custom/separator#blank"
        "custom/separator#dot"
        "tray"
        "custom/network"
        "custom/netspeed"
        "custom/bluetooth"
      ];
    };

    "group/center3" = {
      orientation = "inherit";
      modules = [
        "custom/separator#blank"
        "custom/gamemode"
        "custom/notification"
        "custom/wallpaper"
        "custom/media"
      ];
    };

    "group/center2" = {
      orientation = "inherit";
      modules = [
        "custom/clock"
        "custom/audio"
      ]
      ++ optional backlightEnabled "custom/backlight"
      ++ [ "custom/battery" ]
      ++ optional powerEnabled "custom/power-consumption"
      ++ [
        "custom/cpu"
        "custom/memory"
        "custom/power-menu"
      ];
    };

    "custom/menu" = {
      format = "<span size='11500'></span>";
      tooltip = true;
      tooltip-format = "应用启动器 (Anyrun)\n• 左键：搜索并启动应用\n• 右键：打开终端";
      on-click-right = cfg.commands.terminal;
    } // optionalAttrs (cfg.commands.menu != "") {
      on-click = cfg.commands.menu;
    };

    "custom/window" = {
      exec = stream "window";
      return-type = "json";
      tooltip = true;
    };

    "custom/workspaces" = {
      exec = stream "workspaces";
      return-type = "json";
      tooltip = true;
    };

    "custom/gamemode" = {
      exec = stream "gamemode";
      on-click = "${waybarGamemodeToggleScript}/bin/waybar-gamemode-toggle";
      return-type = "json";
      tooltip = true;
    };

    "custom/notification" = {
      tooltip = false;
      format = "{icon}";
      format-icons = {
        notification = "<sup></sup>";
        none = "";
        dnd-notification = "<sup></sup>";
        dnd-none = "";
        inhibited-notification = "<sup></sup>";
        inhibited-none = "";
        dnd-inhibited-notification = "<sup></sup>";
        dnd-inhibited-none = "";
      };
      return-type = "json";
      exec-if = "${pkgs.coreutils}/bin/test -x ${swayncClient}";
      exec = "${swayncClient} -swb";
      on-click = "${swayncClient} -t -sw";
      on-click-right = "${swayncClient} -d -sw";
      escape = true;
    };

    "custom/wallpaper" = {
      format = "󰸉";
      tooltip = true;
      tooltip-format = "桌面壁纸管理\n• 左键：随机换壁纸\n• 右键：选择壁纸\n• 中键：恢复上次壁纸";
      on-click = "awww-random";
      on-click-right = "awww-switch";
      on-click-middle = "awww-restore";
    };

    "custom/media" = {
      exec = stream "media";
      return-type = "json";
      on-click = mediaAction "play-pause";
      on-click-right = mediaAction "next";
      on-click-middle = mediaAction "previous";
      tooltip = true;
    };

    "custom/clock" = {
      exec = stream "clock";
      return-type = "json";
      tooltip = true;
    };

    "custom/cpu" = {
      exec = stream "cpu";
      return-type = "json";
      tooltip = true;
      on-click = cfg.commands.cpu;
    };

    "custom/memory" = {
      exec = stream "memory";
      return-type = "json";
      tooltip = true;
      on-click = cfg.commands.memory;
    };

    "custom/network" = {
      exec = stream "network";
      return-type = "json";
      tooltip = true;
      on-click = cfg.commands.network;
    };

    "custom/netspeed" = {
      exec = stream "netspeed";
      return-type = "json";
      tooltip = true;
      on-click = cfg.commands.networkSpeed;
    };

    "custom/bluetooth" = {
      exec = stream "bluetooth";
      return-type = "json";
      tooltip = true;
      on-click = cfg.commands.bluetooth;
    };

    "custom/audio" = {
      exec = stream "audio";
      return-type = "json";
      tooltip = true;
      on-click = cfg.commands.audioControl;
      on-click-right = cfg.commands.audioMuteToggle;
      on-scroll-up = "${pkgs.wireplumber}/bin/wpctl set-volume ${escapeShellArg dataCfg.audio.sink} ${toString dataCfg.audio.scrollStep}%+";
      on-scroll-down = "${pkgs.wireplumber}/bin/wpctl set-volume ${escapeShellArg dataCfg.audio.sink} ${toString dataCfg.audio.scrollStep}%-";
    };

    "custom/backlight" = {
      exec = stream "backlight";
      return-type = "json";
      tooltip = true;
      on-scroll-up = brightnessAction "+";
      on-scroll-down = brightnessAction "-";
    } // optionalAttrs (cfg.commands.brightnessControl != "") {
      on-click = cfg.commands.brightnessControl;
    };

    "custom/battery" = {
      exec = stream "battery";
      return-type = "json";
      tooltip = true;
    } // optionalAttrs (cfg.commands.powerMenu != "") {
      on-click = cfg.commands.powerMenu;
    };

    "custom/power-consumption" = {
      exec = stream "power";
      return-type = "json";
      tooltip = true;
      on-click = cfg.commands.power;
    };

    tray = {
      icon-size = 16;
      spacing = 8;
    };

    "custom/separator#blank" = {
      format = " ";
      interval = "once";
      tooltip = false;
    };

    "custom/separator#dot" = {
      format = " ";
      interval = "once";
      tooltip = false;
    };

    "custom/power-menu" = {
      format = "";
      tooltip = false;
      on-click = cfg.commands.powerMenu;
    };
  };

  style = ''
    /* 统一调色板 fallback (palette.dark)：由 modules/theme/palette.nix 提供 */
    ${fallbackCss}
    /* 动态覆盖：由 desktop.theme 在 $XDG_RUNTIME_DIR/desktop-theme/colors.css 及 $XDG_CONFIG_HOME/waybar/colors.css 生成，Waybar SIGUSR2 热重载 */
    /* 若 colors.css 存在则覆盖上方 fallback；缺失则静默回退 */
    @import "colors.css";

    * {
      border: none;
      border-radius: 0;
      min-height: 0;
      font-family: "Geist", "TsangerJinKai04", "Maple Mono NF CN", "Symbols Nerd Font", sans-serif;
      font-size: 13px;
    }

    window#waybar {
      background-color: transparent;
      transition-property: background-color;
      transition-duration: .5s;
    }

    window#waybar.empty #custom-window {
      background: transparent;
      background-color: transparent;
      border: none;
      border-radius: 0;
      color: transparent;
      padding: 0;
      margin: 0;
    }

    /* 居中胶囊岛风格分组容器 (Pills) */
    #group-center4,
    #group_center4,
    #center4,
    #group-center3,
    #group_center3,
    #center3,
    #group-center2,
    #group_center2,
    #center2,
    #custom-workspaces {
      background-color: @background;
      border: 1px solid @border-color;
      border-radius: 14px;
      padding: 0 8px;
      margin: 4px 3px;
      box-shadow: 0 4px 12px rgba(0, 0, 0, 0.35);
      color: @foreground;
    }

    /* 工作区指示器 */
    #custom-workspaces {
      padding: 0 6px;
    }

    /* 活动窗口组件 (紧凑卡片) */
    #custom-window {
      padding: 2px 8px;
      margin-top: 2px;
      margin-bottom: 2px;
      border-radius: 10px;
      background: @background-card;
      font-size: 12px;
    }

    /* 实时网速组件 (双行紧凑卡片) */
    #custom-netspeed {
      padding: 2px 6px;
      margin-top: 2px;
      margin-bottom: 2px;
      border-radius: 8px;
      background: @background-card;
      color: @accent;
      font-size: 10px;
      font-family: "Maple Mono NF CN", "Geist", monospace;
    }

    /* 时钟组件 (双行排版) */
    #custom-clock {
      margin-left: 4px;
      margin-right: 6px;
      font-weight: 700;
      font-size: 11px;
    }

    /* 启动器图标 */
    #custom-menu {
      margin-left: 4px;
      margin-right: 6px;
      font-size: 14px;
      color: @accent;
    }

    #custom-menu:hover {
      color: @foreground;
    }

    /* 系统托盘 */
    #tray {
      background: transparent;
      padding: 0 4px;
      margin: 0 2px;
    }

    #tray > .passive {
      -gtk-icon-effect: dim;
    }

    #tray > .needs-attention {
      -gtk-icon-effect: highlight;
      background-color: @critical;
    }

    /* 基础功能模块通用样式 */
    #custom-network,
    #custom-netspeed,
    #custom-bluetooth,
    #custom-audio,
    #custom-backlight,
    #custom-gamemode,
    #custom-notification,
    #custom-wallpaper,
    #custom-media,
    #custom-cpu,
    #custom-memory,
    #custom-battery,
    #custom-power-consumption,
    #custom-power-menu {
      padding: 0 5px;
      margin: 0 1px;
      color: @foreground;
      transition: all 0.2s ease;
    }

    #custom-backlight:hover {
      color: @accent;
    }

    #custom-network,
    #custom-netspeed {
      color: @accent;
    }

    #custom-network.disconnected {
      color: @critical;
    }

    #custom-bluetooth.connected {
      color: @accent;
    }

    #custom-bluetooth.disabled,
    #custom-audio.muted {
      color: @foreground-dim;
    }

    #custom-gamemode.active {
      color: @critical;
      font-weight: bold;
    }

    #custom-wallpaper {
      color: #cba6f7;
    }

    #custom-wallpaper:hover {
      color: #f5c2e7;
    }

    #custom-notification {
      font-size: 13px;
    }

    #custom-notification.notification,
    #custom-notification.dnd-notification,
    #custom-notification.inhibited-notification,
    #custom-notification.dnd-inhibited-notification {
      color: @critical;
    }

    #custom-notification:hover {
      color: @accent;
    }

    #custom-cpu, #custom-memory, #custom-power-consumption {
      font-size: 12px;
    }

    #custom-power-consumption {
      font-family: "Maple Mono NF CN", "Geist", monospace;
    }

    #custom-power-consumption:hover {
      color: @accent;
    }

    #custom-power-consumption.charging {
      color: #a6e3a1;
    }

    #custom-power-consumption.discharging {
      color: @warning;
    }

    #custom-power-consumption.high {
      color: @critical;
    }

    #custom-battery.warning {
      color: @warning;
    }

    #custom-battery.critical {
      color: @critical;
      animation-name: blink;
      animation-duration: 0.8s;
      animation-timing-function: linear;
      animation-iteration-count: infinite;
      animation-direction: alternate;
    }

    @keyframes blink {
      to {
        color: #ffffff;
        background-color: @critical;
      }
    }

    #custom-power-menu {
      color: @critical;
      font-size: 14px;
      font-weight: bold;
      margin-right: 2px;
    }

    #custom-power-menu:hover {
      color: @critical;
      background-color: alpha(@critical, 0.2);
      border-radius: 6px;
    }

    tooltip {
      background: @background-card;
      border: 1px solid @border-color;
      border-radius: 10px;
      box-shadow: 0 4px 16px rgba(0, 0, 0, 0.4);
    }

    tooltip label {
      color: @foreground;
      padding: 4px;
    }
  '';
in
{
  inherit settings style;
  extraPackages = [
    waybarGamemodeToggleScript
    pkgs.playerctl
    pkgs.brightnessctl
    pkgs.pamixer
    pkgs.pavucontrol
  ];
}
