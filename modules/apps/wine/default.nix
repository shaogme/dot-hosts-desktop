{ config, pkgs, lib, options, ... }:

let
  appModule = import ../lib/mk-app-module.nix {
    name = "wine";
    description = "Wine Windows 兼容运行环境（Bubblewrap 沙箱隔离）";
    package = ./package.nix;
    aliases = [ "wine-sandboxed" "wine-box" ];
    windowRules = [
      {
        match._props = {
          app-id = "^(wine|winecfg|winefile|explorer.exe)$";
        };
        open-floating = true;
      }
      {
        match._props.app-id = "^(wine-sni-bridge)$";
        open-floating = true;
        open-focused = false;
        opacity = 0.0;
        block-out-from = "screen-capture";
      }
    ];
  };
  bridge = import ./tray-bridge.nix { inherit pkgs lib; };
  wineEnabled = config.desktop.apps.wine.enable
    || config.desktop.apps.wine-sandboxed.enable
    || config.desktop.apps.wine-box.enable;
  importSessionEnvironment = pkgs.writeShellScript "wine-sni-bridge-session-start" ''
    ${pkgs.systemd}/bin/systemctl --user import-environment \
      DISPLAY WAYLAND_DISPLAY XAUTHORITY DBUS_SESSION_BUS_ADDRESS
    ${pkgs.systemd}/bin/systemctl --user restart wine-sni-bridge.service
  '';
in
{
  imports = [
    appModule
    (lib.mkAliasOptionModule [ "desktop" "apps" "wine-shell" "enable" ] [ "desktop" "apps" "wine" "enable" ])
  ];

  config = lib.mkIf wineEnabled (lib.mkMerge [
    {
      desktop.apps.wine.entries.shell = lib.removeAttrs config.desktop.apps.wine.entries.app [
        "enable"
        "logging"
      ];
      environment.systemPackages = [ bridge ];

      systemd.user.services.wine-sni-bridge = {
        description = "Wine XEmbed to StatusNotifier bridge";
        documentation = [ "https://github.com/shaogme/wine-sni-bridge" ];
        partOf = [ "graphical-session.target" ];
        after = [ "graphical-session.target" ];
        wantedBy = [ "graphical-session.target" ];
        unitConfig.ConditionEnvironment = [ "WAYLAND_DISPLAY" "DISPLAY" ];
        serviceConfig = {
          ExecStart = "${bridge}/bin/wine-sni-bridge --byte-order native";
          Restart = "on-failure";
          RestartSec = 5;
          MemoryMax = "256M";
        };
      };
    }
    (lib.optionalAttrs (options ? desktop.windowManager.niri.autostart) {
      desktop.windowManager.niri = lib.mkIf config.desktop.windowManager.niri.enable {
        autostart = [ (toString importSessionEnvironment) ];
      };
    })
  ]);
}
