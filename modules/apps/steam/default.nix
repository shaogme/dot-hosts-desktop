{
  config,
  pkgs,
  lib,
  ...
}:

{
  imports = [
    (import ../lib/mk-app-module.nix {
      name = "steam";
      description = "Steam 游戏分发平台与 Proton 兼容运行环境（Bubblewrap 沙箱与 FHS 隔离）";
      package =
        args:
        let
          settings = args.settings // {
            entries = args.settings.entries // {
              app = (args.settings.entries.app or { }) // {
                enable = config.desktop.apps.steam.enable;
              };
              steam-run = (args.settings.entries.steam-run or { }) // {
                enable =
                  (args.settings.entries.steam-run.enable or false) || config.desktop.apps."steam-shell".enable;
              };
            };
          };
        in
        import ./package.nix (
          args
          // {
            inherit settings;
            inherit (config.desktop.apps.steam) extraCompatPackages;
          }
        );
      aliases = [
        "steam-run"
        "steam-shell"
      ];
      policyAliasTargets = {
        steam-shell = "steam-run";
      };
      removedOptions = [ "extraGameDirs" ];
      aliasPackages.steam-run =
        { pkgs, package, ... }:
        pkgs.runCommand "steam-run-entry" { } ''
          mkdir -p "$out/bin"
          ln -s "${package}/bin/steam-run" "$out/bin/steam-run"
        '';
      aliasPackages.steam-shell =
        { pkgs, package, ... }:
        pkgs.writeShellScriptBin "steam-shell" ''
          exec "${package}/bin/steam-run" bash "$@"
        '';
      extraOptions = {
        extraCompatPackages = lib.mkOption {
          type = lib.types.listOf lib.types.package;
          default = [ ];
          example = lib.literalExpression "with pkgs; [ proton-ge-bin ]";
          description = "注入 Steam 的额外兼容性工具包（如 Proton-GE），将自动添加至 STEAM_EXTRA_COMPAT_TOOLS_PATHS。";
        };
        remotePlay.openFirewall = lib.mkOption {
          type = lib.types.bool;
          default = false;
          description = "是否在防火墙中开放 Steam Remote Play 端口。";
        };
        dedicatedServer.openFirewall = lib.mkOption {
          type = lib.types.bool;
          default = false;
          description = "是否在防火墙中开放 Source Dedicated Server 端口。";
        };
        localNetworkGameTransfers.openFirewall = lib.mkOption {
          type = lib.types.bool;
          default = false;
          description = "是否在防火墙中开放 Steam 本地网络游戏传输端口。";
        };
      };
      extraConfig = cfg: {
        hardware.graphics = {
          enable = true;
          enable32Bit = true;
        };

        services.pipewire.alsa.support32Bit = config.services.pipewire.alsa.enable or true;
        networking.firewall = lib.mkMerge [
          (lib.mkIf (cfg.remotePlay.openFirewall || cfg.localNetworkGameTransfers.openFirewall) {
            allowedUDPPorts = [ 27036 ];
          })
          (lib.mkIf cfg.remotePlay.openFirewall {
            allowedTCPPorts = [
              27036
              27037
            ];
            allowedUDPPorts = [
              10400
              10401
            ];
            allowedUDPPortRanges = [
              {
                from = 27031;
                to = 27035;
              }
            ];
          })
          (lib.mkIf cfg.dedicatedServer.openFirewall {
            allowedTCPPorts = [ 27015 ];
            allowedUDPPorts = [ 27015 ];
          })
          (lib.mkIf cfg.localNetworkGameTransfers.openFirewall {
            allowedTCPPorts = [ 27040 ];
          })
        ];
      };
      windowRules = [
        {
          match._props = {
            app-id = "^(steam)$";
            title = "^(Friends List|Settings|Steam - News|Steam Guard.*|Steam - Self Updater|Steam Settings)$";
          };
          open-floating = true;
        }
      ];
    })
  ];

  config = lib.mkIf (
    config.desktop.apps.steam.entries.steam-run.enable == true
    || config.desktop.apps."steam-run".enable
    || config.desktop.apps."steam-shell".enable
  ) {
    hardware.graphics = {
      enable = true;
      enable32Bit = true;
    };

    services.pipewire.alsa.support32Bit = config.services.pipewire.alsa.enable or true;
  };
}
