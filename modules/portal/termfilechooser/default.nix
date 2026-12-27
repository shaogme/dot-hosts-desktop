{
  config,
  pkgs,
  lib,
  options,
  ...
}:

with lib;

let
  cfg = config.desktop.portal.termfilechooser;
  sources = import ./npins;
  source = sources.termfilechooser-rs { inherit pkgs; };
  defaultHostExecutor = config.desktop.fileChooser.managedBackends.yazi.hostPortalExecutor or null;
  tomlString = value: builtins.toJSON value;
  tomlArray = values: "[ ${concatStringsSep ", " (map tomlString values)} ]";
  executorTables = concatMapStringsSep "\n" (executor: ''
    [[executors]]
    id = ${tomlString executor.id}
    display_name = ${tomlString executor.displayName}
    sort_order = ${toString executor.sortOrder}
    command = ${tomlArray executor.command}
  '') cfg.executors;
  routeTables = concatMapStringsSep "\n" (route: ''
    [[routes]]
    operation = ${tomlString route.operation}
    executors = ${tomlArray route.executors}
  '') cfg.routes;
  executionLauncher = cfg.terminalLauncher ++ [
    "{ui}"
    "--session-bootstrap"
    "{session_bootstrap}"
  ];
  configContent = ''
    schema_version = 1

    [general]
    log_level = ${tomlString cfg.logLevel}
    max_parallel_requests = ${toString cfg.maxParallelRequests}
    request_start_timeout_ms = ${toString cfg.requestStartTimeoutMs}
    interaction_timeout_ms = ${toString cfg.interactionTimeoutMs}

    [session_channel]
    ipc_timeout_ms = ${toString cfg.ipcTimeoutMs}
    max_frame_bytes = ${toString cfg.maxFrameBytes}

    [chooser]
    initial_directory = ${tomlString cfg.initialDirectory}

    [limits]
    max_uri_count = ${toString cfg.maxUriCount}
    max_path_bytes = ${toString cfg.maxPathBytes}

    [placement]
    default_location = "host"

    [[execution_locations]]
    id = "host"
    launcher = ${tomlArray executionLauncher}
    title_format = ${tomlString cfg.titleFormat}

    ${executorTables}
    ${routeTables}
  '';
in
{
  options.desktop.portal.termfilechooser = {
    enable = mkOption {
      type = types.bool;
      default = true;
      description = "启用 Rust XDG FileChooser hybrid backend。";
    };

    package = mkOption {
      type = types.package;
      default = import ./package.nix { inherit pkgs lib source; };
      description = "固定提交的 termfilechooser-rs hybrid backend 软件包。";
    };

    terminal = mkOption {
      type = types.str;
      description = "宿主执行 chooser 使用的终端可执行文件。";
    };

    terminalLauncher = mkOption {
      type = types.listOf types.str;
      default = [
        cfg.terminal
        "--app-id=termfilechooser"
        "--title-placeholder=termfilechooser"
        "-e"
      ];
      description = "以 argv 数组表示的宿主终端 launcher 前缀。";
    };

    executors = mkOption {
      type = types.listOf (
        types.submodule {
          options = {
            id = mkOption { type = types.str; };
            displayName = mkOption { type = types.str; };
            sortOrder = mkOption {
              type = types.ints.unsigned;
              default = 10;
            };
            command = mkOption { type = types.listOf types.str; };
          };
        }
      );
      default =
        if defaultHostExecutor == null then
          [ ]
        else
          [
            {
              id = "yazi";
              displayName = "Yazi";
              sortOrder = 10;
              command = [
                "${defaultHostExecutor}/bin/termfilechooser-yazi-adapter"
                "{operation}"
                "{start_directory}"
                "{result_file}"
              ];
            }
          ];
      description = "Unmanaged desktop requests routed to host executor argv arrays.";
    };

    routes = mkOption {
      type = types.listOf (
        types.submodule {
          options = {
            operation = mkOption {
              type = types.enum [
                "open-file"
                "open-multiple-files"
                "open-directory"
                "open-multiple-directories"
                "save-directory"
              ];
            };
            executors = mkOption { type = types.listOf types.str; };
          };
        }
      );
      default = [
        {
          operation = "open-file";
          executors = [ "yazi" ];
        }
        {
          operation = "open-multiple-files";
          executors = [ "yazi" ];
        }
        {
          operation = "open-directory";
          executors = [ "yazi" ];
        }
        {
          operation = "save-directory";
          executors = [ "yazi" ];
        }
      ];
      description = "Exact operation routes for unmanaged desktop applications.";
    };

    initialDirectory = mkOption {
      type = types.enum [
        "home"
        "current"
      ];
      default = "home";
      description = "Default host-side chooser directory when the request has no usable suggestion.";
    };

    titleFormat = mkOption {
      type = types.str;
      default = "Select a file";
      description = "Window title prefix passed to the terminal launcher.";
    };

    logLevel = mkOption {
      type = types.enum [
        "error"
        "warn"
        "info"
        "debug"
        "trace"
      ];
      default = "info";
    };

    maxParallelRequests = mkOption {
      type = types.ints.between 1 64;
      default = 4;
    };

    requestStartTimeoutMs = mkOption {
      type = types.ints.between 100 120000;
      default = 10000;
    };

    interactionTimeoutMs = mkOption {
      type = types.ints.between 0 120000;
      default = 0;
    };

    ipcTimeoutMs = mkOption {
      type = types.ints.between 100 120000;
      default = 5000;
    };

    maxFrameBytes = mkOption {
      type = types.ints.between 4096 1048576;
      default = 1048576;
    };

    maxUriCount = mkOption {
      type = types.ints.between 1 4096;
      default = 256;
    };

    maxPathBytes = mkOption {
      type = types.ints.between 1 1048576;
      default = 4096;
    };

    setAsDefaultFileChooser = mkOption {
      type = types.bool;
      default = true;
      description = "将 termfilechooser-rs 设为 Niri 的默认 FileChooser backend。";
    };

    homeManager = {
      enable = mkOption {
        type = types.bool;
        default = true;
        description = "通过 Home Manager 写入上游读取的 XDG TOML 配置。";
      };
      configPath = mkOption {
        type = types.nullOr types.str;
        default = null;
        description = "关闭 Home Manager 注入时，用户手动维护的 termfilechooser-rs/config.toml 绝对路径。";
      };
    };
  };

  config = mkIf cfg.enable (mkMerge [
    {
      assertions = [
        {
          assertion = cfg.terminal != "";
          message = "desktop.portal.termfilechooser.terminal must name an explicit terminal executable";
        }
        {
          assertion = cfg.executors != [ ];
          message = "termfilechooser-rs requires at least one configured executor";
        }
        {
          assertion = config.desktop.fileChooser.managedConfig != null;
          message = "termfilechooser-rs requires a managed FileChooser registry configuration";
        }
        {
          assertion =
            (options ? home-manager && cfg.homeManager.enable) || cfg.homeManager.configPath != null;
          message = "Home Manager injection is disabled; set desktop.portal.termfilechooser.homeManager.configPath to the user's config.toml path";
        }
      ];

      environment.systemPackages = [ cfg.package ];
      environment.etc = optionalAttrs (config.desktop.fileChooser.managedConfig != null) {
        "xdg/termfilechooser-rs/managed.json".source = config.desktop.fileChooser.managedConfig;
      };
      xdg.portal = {
        enable = true;
        extraPortals = [ cfg.package ];
      };
      systemd.user.services.termfilechooser-rs = {
        description = "termfilechooser-rs XDG FileChooser backend";
        partOf = [ "graphical-session.target" ];
        serviceConfig = {
          Type = "dbus";
          BusName = "org.freedesktop.impl.portal.desktop.termfilechooser_rs";
          ExecStart = "${cfg.package}/bin/termfilechooser-daemon";
          Restart = "on-failure";
        };
        environment = {
          PATH = mkDefault "/run/wrappers/bin:/run/current-system/sw/bin:/etc/profiles/per-user/%u/bin";
        }
        // optionalAttrs (!cfg.homeManager.enable) {
          XDG_CONFIG_HOME = dirOf (dirOf cfg.homeManager.configPath);
        }
        // optionalAttrs (config.desktop.fileChooser.managedConfig != null) {
          TERMFILECHOOSER_MANAGED_CONFIG = config.desktop.fileChooser.managedConfig;
        };
      };
      desktop.windowManager.niri =
        mkIf
          (
            config ? desktop
            && config.desktop ? windowManager
            && config.desktop.windowManager ? niri
            && config.desktop.windowManager.niri.enable
            && cfg.setAsDefaultFileChooser
          )
          {
            portal.filechooser = mkDefault "termfilechooser-rs";
          };
    }
    (optionalAttrs (options ? home-manager) {
      home-manager = mkIf cfg.homeManager.enable {
        sharedModules = [
          ({ ... }: {
            xdg.configFile."termfilechooser-rs/config.toml".text = configContent;
          })
        ];
      };
    })
  ]);
}
