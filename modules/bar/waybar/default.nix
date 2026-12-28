{
  config,
  pkgs,
  lib,
  options,
  ...
}:

with lib;

let
  cfg = config.desktop.bar.waybar;
  waybarDataPackage = import ./rust-data.nix { inherit pkgs; };

  availableThemes = import ./themes { inherit pkgs lib config waybarDataPackage; };
  selectedTheme = availableThemes.${cfg.theme} or availableThemes.default-theme;

  mergedSettings = recursiveUpdate selectedTheme.settings cfg.settings;
  waybarConfText = builtins.toJSON mergedSettings;

  finalStyleText =
    (if cfg.style != "" then cfg.style else selectedTheme.style)
    + optionalString (cfg.extraStyle != "") "\n${cfg.extraStyle}";
in
{
  imports = [
    ./data-service.nix
  ];

  options.desktop.bar.waybar = {
    enable = mkOption {
      type = types.bool;
      default = true;
      description = "是否启用 Waybar 高性能 Wayland 桌面状态栏组件。";
    };

    package = mkPackageOption pkgs "waybar" { };

    theme = mkOption {
      type = types.str;
      default = "default-theme";
      description = "Waybar 视觉子主题方案。默认使用 default-theme（极简多胶囊浮动主题，复刻 V7 并集成通知中心与全套快捷控制）。";
    };

    position = mkOption {
      type = types.enum [ "top" "bottom" "left" "right" ];
      default = "top";
      description = "状态栏放置屏幕边缘方位。";
    };

    settings = mkOption {
      type = types.attrsOf types.anything;
      default = { };
      description = "以 Nix 结构化数据编写的 Waybar 模块配置，将与所选子主题预设深度合并。";
    };

    style = mkOption {
      type = types.lines;
      default = "";
      description = "自定义 Waybar CSS 样式表内容（若设置则完全替换子主题预设）。";
    };

    extraStyle = mkOption {
      type = types.lines;
      default = "";
      description = "追加到 Waybar 样式表的自定义 CSS 规则。";
    };

    commands = {
      menu = mkOption {
        type = types.str;
        default = "";
        description = "点击菜单图标执行的应用启动器命令行。";
      };

      terminal = mkOption {
        type = types.str;
        default = "";
        description = "右键菜单图标执行的终端命令行（必须显式配置，禁止提供默认 fallback）。";
      };

      cpu = mkOption {
        type = types.str;
        default = "";
        description = "点击 CPU 监控模块执行的性能监控命令行（必须显式配置，禁止提供默认 fallback）。";
      };

      memory = mkOption {
        type = types.str;
        default = "";
        description = "点击内存监控模块执行的性能监控命令行（必须显式配置，禁止提供默认 fallback）。";
      };

      network = mkOption {
        type = types.str;
        default = "";
        description = "点击网络状态模块执行的网络配置命令行（必须显式配置，禁止提供默认 fallback）。";
      };

      networkSpeed = mkOption {
        type = types.str;
        default = "";
        description = "点击实时网速监控模块执行的命令行（必须显式配置，禁止提供默认 fallback）。";
      };

      bluetooth = mkOption {
        type = types.str;
        default = "";
        description = "点击蓝牙状态模块执行的蓝牙管理命令行（必须显式配置，禁止提供默认 fallback）。";
      };

      audioControl = mkOption {
        type = types.str;
        default = "";
        description = "点击音量控制模块执行的音频控制台命令行。";
      };

      audioMuteToggle = mkOption {
        type = types.str;
        default = "${pkgs.wireplumber}/bin/wpctl set-mute ${escapeShellArg cfg.data.audio.sink} toggle";
        description = "右键音量控制模块执行的静音切换命令行。";
      };

      powerMenu = mkOption {
        type = types.str;
        default = "";
        description = "点击电源管理按钮执行的电源菜单命令行。";
      };

      power = mkOption {
        type = types.str;
        default = "";
        description = "点击实时功耗监控模块执行的命令行（必须显式配置，禁止提供默认 fallback）。";
      };

      brightnessControl = mkOption {
        type = types.str;
        default = "";
        description = "点击屏幕亮度控制模块执行的命令行（设为空字符串则不执行动作）。";
      };
    };

    niri = {
      autostart = mkOption {
        type = types.bool;
        default = true;
        description = "是否在图形会话中自动启动 Waybar 与数据采集服务。";
      };

      keybind = mkOption {
        type = types.str;
        default = "Mod+B";
        description = "在 Niri 中切换/显隐 Waybar 的快捷键绑定（设为空字符串则不注册）。";
      };
    };

    data = {
      enable = mkOption {
        type = types.bool;
        default = true;
        description = "是否启动统一 Waybar Rust 数据采集服务。";
      };

      intervals = {
        cpu = mkOption { type = types.ints.positive; default = 2; };
        memory = mkOption { type = types.ints.positive; default = 2; };
        network = mkOption { type = types.ints.positive; default = 1; description = "网速采样间隔（秒）。"; };
        networkSync = mkOption { type = types.ints.positive; default = 60; description = "网络状态事件订阅的兜底刷新间隔（秒）。"; };
        battery = mkOption { type = types.ints.positive; default = 5; };
        power = mkOption { type = types.ints.positive; default = 2; };
        clock = mkOption { type = types.ints.positive; default = 1; };
        audio = mkOption { type = types.ints.positive; default = 60; description = "音频事件订阅的兜底刷新间隔（秒）。"; };
        bluetooth = mkOption { type = types.ints.positive; default = 60; description = "蓝牙事件订阅的兜底刷新间隔（秒）。"; };
        backlight = mkOption { type = types.ints.positive; default = 2; };
        media = mkOption { type = types.ints.positive; default = 60; description = "媒体事件订阅的兜底刷新间隔（秒）。"; };
      };

      network.excludeInterfaces = mkOption {
        type = types.listOf types.str;
        default = [ "lo" "docker*" "veth*" "br-*" "virbr*" ];
        description = "从聚合网速采样中排除的接口名或通配符。";
      };

      backlight = {
        enable = mkOption {
          type = types.bool;
          default = true;
          description = "是否显示背光状态及滚轮调节。";
        };

        device = mkOption {
          type = types.str;
          default = "";
          description = "首选 /sys/class/backlight 设备名，留空时自动选择。";
        };

        scrollStep = mkOption {
          type = types.float;
          default = 5.0;
          description = "背光滚轮步进百分比。";
        };
      };

      audio = {
        sink = mkOption {
          type = types.str;
          default = "@DEFAULT_AUDIO_SINK@";
          description = "wpctl 显示、滚轮调节和默认静音切换使用的 sink 标识。";
        };

        scrollStep = mkOption {
          type = types.float;
          default = 5.0;
          description = "音量滚轮步进百分比。";
        };
      };

      power = {
        enable = mkOption {
          type = types.bool;
          default = true;
          description = "是否显示 RAPL、hwmon、电池和可选 NVIDIA 硬件功耗。";
        };

        nvidiaSmi = mkOption {
          type = types.str;
          default =
            let
              nvidiaEnabled = lib.attrByPath [ "hardware" "nvidia" "enabled" ] false config;
              package = lib.attrByPath [ "hardware" "nvidia" "package" ] null config;
            in if !nvidiaEnabled || package == null then "" else "${package}/bin/nvidia-smi";
          description = "由 Nix 注入的 nvidia-smi 绝对路径；留空时不探测 NVIDIA。";
        };
      };
    };

    homeManager = {
      enable = mkOption {
        type = types.bool;
        default = true;
        description = "若系统中启用了 Home Manager，是否自动将 Waybar 配置注入到所有 Home Manager 用户中。";
      };
    };
  };

  config = mkIf cfg.enable (mkMerge [
    {
      assertions = [
        {
          assertion = cfg.data.enable;
          message = "desktop.bar.waybar: Waybar state modules require desktop.bar.waybar.data.enable = true.";
        }
        {
          assertion = cfg.commands.terminal != "";
          message = "desktop.bar.waybar: 启用了 Waybar 状态栏时，必须显式配置终端命令 (desktop.bar.waybar.commands.terminal)，禁止提供默认 fallback。";
        }
        {
          assertion = cfg.commands.cpu != "";
          message = "desktop.bar.waybar: 启用了 Waybar 状态栏时，必须显式配置 CPU 监控命令 (desktop.bar.waybar.commands.cpu)，禁止提供默认 fallback。";
        }
        {
          assertion = cfg.commands.memory != "";
          message = "desktop.bar.waybar: 启用了 Waybar 状态栏时，必须显式配置内存监控命令 (desktop.bar.waybar.commands.memory)，禁止提供默认 fallback。";
        }
        {
          assertion = cfg.commands.network != "";
          message = "desktop.bar.waybar: 启用了 Waybar 状态栏时，必须显式配置网络管理命令 (desktop.bar.waybar.commands.network)，禁止提供默认 fallback。";
        }
        {
          assertion = cfg.commands.networkSpeed != "";
          message = "desktop.bar.waybar: 启用了 Waybar 状态栏时，必须显式配置网速监控命令 (desktop.bar.waybar.commands.networkSpeed)，禁止提供默认 fallback。";
        }
        {
          assertion = cfg.commands.bluetooth != "";
          message = "desktop.bar.waybar: 启用了 Waybar 状态栏时，必须显式配置蓝牙管理命令 (desktop.bar.waybar.commands.bluetooth)，禁止提供默认 fallback。";
        }
        {
          assertion = cfg.commands.power != "";
          message = "desktop.bar.waybar: 启用了 Waybar 状态栏时，必须显式配置功耗监控命令 (desktop.bar.waybar.commands.power)，禁止提供默认 fallback。";
        }
      ];

      environment.systemPackages = [
        cfg.package
        waybarDataPackage
        pkgs.bluetuith
      ] ++ selectedTheme.extraPackages;

      environment.etc = {
        "xdg/waybar/config.jsonc".text = waybarConfText;
        "xdg/waybar/config".text = waybarConfText;
        "xdg/waybar/style.css".text = finalStyleText;
      };

      # ── 主题联动：经 hookExtraPackages 追加（base 由 theme 固定） ──
      desktop.theme.hookExtraPackages = mkIf (config.desktop.theme.enable or false) [
        pkgs.procps
      ];
      desktop.theme.hookFragmentsReload = mkIf (config.desktop.theme.enable or false) [''
        # --- Waybar 主题联动 reload（由 modules/bar/waybar 注入，需 waybar 进程，seed 跳过） ---
        if pgrep -x waybar >/dev/null 2>&1; then
          if command -v pkill >/dev/null 2>&1; then
            if ! pkill -x -SIGUSR2 waybar; then echo "[theme-switch] warn: waybar reload failed" >&2; fi
          elif [ -x "${pkgs.procps}/bin/pkill" ]; then
            if ! ${pkgs.procps}/bin/pkill -x -SIGUSR2 waybar; then echo "[theme-switch] warn: waybar reload failed" >&2; fi
          fi
        else
          echo "[theme-switch] diag: waybar not running, skipping reload" >&2
        fi
      ''];

      # 由 graphical-session.target 管理 Waybar 生命周期；进程意外退出时由 systemd 重启。
      systemd.user.services.waybar = {
        description = "Waybar status bar";
        partOf = [ "graphical-session.target" ];
        requires = [ "waybar-data.service" ];
        after = [ "graphical-session.target" "waybar-data.service" ];
        wantedBy = optional cfg.niri.autostart "graphical-session.target";
        # Click handlers execute outside an interactive shell. Give them the
        # same package commands available in the NixOS system profile.
        path = [ "/run/current-system/sw" "/run/wrappers" ];
        unitConfig.ConditionEnvironment = "WAYLAND_DISPLAY";
        serviceConfig = {
          Type = "simple";
          ExecStart = "${cfg.package}/bin/waybar";
          Restart = "always";
          RestartSec = 2;
        };
      };

      # 联动向 Niri 注册自启动与快捷键
      desktop.windowManager.niri = mkIf (config ? desktop && config.desktop ? windowManager && config.desktop.windowManager ? niri && config.desktop.windowManager.niri.enable) {
        autostart = mkIf cfg.niri.autostart [
          "${pkgs.systemd}/bin/systemctl --user import-environment WAYLAND_DISPLAY NIRI_SOCKET DBUS_SESSION_BUS_ADDRESS && ${pkgs.systemd}/bin/systemctl --user start waybar-data.service waybar.service"
        ];
        extraBinds = mkIf (cfg.niri.keybind != "") {
          "${cfg.niri.keybind}" = {
            _props.hotkey-overlay-title = "Toggle Waybar";
            spawn-sh = [ "pkill -x -SIGUSR1 waybar" ];
          };
        };
      };
    }

    (optionalAttrs (options ? home-manager) {
      home-manager = mkIf cfg.homeManager.enable {
        sharedModules = [
          ({ ... }: {
            home.packages = [ cfg.package waybarDataPackage ] ++ selectedTheme.extraPackages;
            xdg.configFile = {
              "waybar/config.jsonc".text = waybarConfText;
              "waybar/config".text = waybarConfText;
              "waybar/style.css".text = finalStyleText;
            };
          })
        ];
      };
    })
  ]);
}
