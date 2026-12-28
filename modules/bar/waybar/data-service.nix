{
  config,
  pkgs,
  lib,
  ...
}:

let
  cfg = config.desktop.bar.waybar;
  waybarDataPackage = import ./rust-data.nix { inherit pkgs; };
in
{
  config = lib.mkIf (cfg.enable && cfg.data.enable) {
    systemd.user.services.waybar-data = {
      description = "Waybar data collection service";
      wantedBy = lib.optional cfg.niri.autostart "graphical-session.target";
      partOf = [ "graphical-session.target" ];
      after = [ "graphical-session.target" ];
      path = [ pkgs.pulseaudio pkgs.wireplumber pkgs.coreutils ];
      unitConfig.ConditionEnvironment = "WAYLAND_DISPLAY";
      serviceConfig = {
        Type = "simple";
        ExecStart = "${waybarDataPackage}/bin/waybar-data daemon";
        Restart = "on-failure";
        RestartSec = 2;
        RuntimeDirectory = "waybar-data";
        RuntimeDirectoryMode = "0700";
        UMask = "0077";
        NoNewPrivileges = true;
        PrivateTmp = true;
        ProtectSystem = "strict";
        ProtectHome = "read-only";
        ReadWritePaths = [ "%t/waybar-data" ];
        RestrictAddressFamilies = [ "AF_UNIX" ];
        Environment = [
          "WAYBAR_AUDIO_SINK=${cfg.data.audio.sink}"
          "WAYBAR_INTERVAL_AUDIO=${toString cfg.data.intervals.audio}"
          "WAYBAR_INTERVAL_BLUETOOTH=${toString cfg.data.intervals.bluetooth}"
          "WAYBAR_INTERVAL_BACKLIGHT=${toString cfg.data.intervals.backlight}"
          "WAYBAR_INTERVAL_CPU=${toString cfg.data.intervals.cpu}"
          "WAYBAR_INTERVAL_MEMORY=${toString cfg.data.intervals.memory}"
          "WAYBAR_INTERVAL_NETWORK=${toString cfg.data.intervals.network}"
          "WAYBAR_INTERVAL_NETWORK_SYNC=${toString cfg.data.intervals.networkSync}"
          "WAYBAR_INTERVAL_BATTERY=${toString cfg.data.intervals.battery}"
          "WAYBAR_INTERVAL_POWER=${toString cfg.data.intervals.power}"
          "WAYBAR_INTERVAL_CLOCK=${toString cfg.data.intervals.clock}"
          "WAYBAR_INTERVAL_MEDIA=${toString cfg.data.intervals.media}"
          "WAYBAR_BACKLIGHT_ENABLED=${if cfg.data.backlight.enable then "1" else "0"}"
          "WAYBAR_BACKLIGHT_DEVICE=${cfg.data.backlight.device}"
          "WAYBAR_POWER_ENABLED=${if cfg.data.power.enable then "1" else "0"}"
          "WAYBAR_NETWORK_EXCLUDE_INTERFACES=${lib.concatStringsSep "," cfg.data.network.excludeInterfaces}"
          "WAYBAR_NVIDIA_SMI=${cfg.data.power.nvidiaSmi}"
        ];
      };
    };
  };
}
