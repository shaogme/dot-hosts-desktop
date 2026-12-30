{ pkgs, configuration, name, extraModules ? [] }:

let
  # 评估 configuration.nix（支持 extraModules 覆盖注入）
  eval = import (pkgs.path + "/nixos/lib/eval-config.nix") {
    modules = [ configuration ] ++ extraModules ++ [
      {
        # 如果需要可以在这里添加覆盖
      }
    ];
    inherit pkgs;
  };
  
  cfg = eval.config;
  lib = pkgs.lib;

  # 只过滤出失败的断言，避免评估已通过断言的 message 导致惰性求值报错
  failedAssertions = pkgs.lib.filter (x: !x.assertion) cfg.assertions;

  # 将失败的断言转换为 Bash 报错语句
  generateFailure = index: assertionObj: ''
    printf '错误: [%s] 静态断言未通过 - %s\n' ${pkgs.lib.escapeShellArg name} ${pkgs.lib.escapeShellArg assertionObj.message}
  '';

  failuresBash = pkgs.lib.concatStringsSep "\n" (pkgs.lib.imap0 generateFailure failedAssertions);
  failedCount = builtins.length failedAssertions;

  # Rio 配置静态语法与有效性验证
  rioEnabled = cfg.desktop.terminal.rio.enable or false;
  rioConfigFile =
    if cfg.environment.etc ? "xdg/rio/config.toml" && cfg.environment.etc."xdg/rio/config.toml" ? source then
      cfg.environment.etc."xdg/rio/config.toml".source
    else if cfg.environment.etc ? "xdg/rio/config.toml" && cfg.environment.etc."xdg/rio/config.toml" ? text then
      pkgs.writeText "${name}-rio-config" cfg.environment.etc."xdg/rio/config.toml".text
    else
      pkgs.emptyFile;

  # Niri 配置静态语法与有效性验证
  niriEnabled = cfg.desktop.windowManager.niri.enable or false;
  niriConfigFile =
    if cfg.environment.etc ? "xdg/niri/config.kdl" && cfg.environment.etc."xdg/niri/config.kdl" ? source then
      cfg.environment.etc."xdg/niri/config.kdl".source
    else if cfg.environment.etc ? "xdg/niri/config.kdl" && cfg.environment.etc."xdg/niri/config.kdl" ? text then
      pkgs.writeText "${name}-niri-config" cfg.environment.etc."xdg/niri/config.kdl".text
    else
      pkgs.emptyFile;

  niriGamemodeConfigFile =
    if cfg.environment.etc ? "xdg/niri/config-gamemode.kdl" && cfg.environment.etc."xdg/niri/config-gamemode.kdl" ? source then
      cfg.environment.etc."xdg/niri/config-gamemode.kdl".source
    else if cfg.environment.etc ? "xdg/niri/config-gamemode.kdl" && cfg.environment.etc."xdg/niri/config-gamemode.kdl" ? text then
      pkgs.writeText "${name}-niri-gamemode-config" cfg.environment.etc."xdg/niri/config-gamemode.kdl".text
    else
      pkgs.emptyFile;

  # ── Waybar 状态栏与 Rust 数据服务静态验证 ─────────────────────────
  waybarEnabled = cfg.desktop.bar.waybar.enable or false;
  waybarDataEnabled = cfg.desktop.bar.waybar.data.enable or false;
  waybarPowerEnabled = cfg.desktop.bar.waybar.data.power.enable or false;
  waybarNvidiaSmi = cfg.desktop.bar.waybar.data.power.nvidiaSmi or "";
  waybarNvidiaEnabled = lib.attrByPath [ "hardware" "nvidia" "enabled" ] false cfg;
  waybarAutostart = cfg.desktop.bar.waybar.niri.autostart or false;
  waybarService = cfg.systemd.user.services.waybar or null;
  waybarDataService = cfg.systemd.user.services.waybar-data or null;
  waybarDataRestart = if waybarDataService == null then "" else waybarDataService.serviceConfig.Restart or "";
  legacyPowerService = cfg.systemd.services.desktop-power-daemon or null;
  legacyWaybarModules = lib.filter (module: builtins.hasAttr module waybarSettings) [
    "cpu" "memory" "network" "bluetooth" "pulseaudio" "backlight" "battery" "clock"
    "niri/window" "niri/workspaces"
  ];
  niriWaybarAutostart = lib.any
    (cmd: if lib.isList cmd then builtins.elem "waybar" cmd else cmd == "waybar")
    (cfg.desktop.windowManager.niri.autostart or [ ]);
  waybarConfigFile =
    if cfg.environment.etc ? "xdg/waybar/config.jsonc" && cfg.environment.etc."xdg/waybar/config.jsonc" ? text then
      pkgs.writeText "${name}-waybar-config" cfg.environment.etc."xdg/waybar/config.jsonc".text
    else
      pkgs.emptyFile;
  waybarSettings =
    if cfg.environment.etc ? "xdg/waybar/config.jsonc" && cfg.environment.etc."xdg/waybar/config.jsonc" ? text then
      builtins.fromJSON (builtins.unsafeDiscardStringContext cfg.environment.etc."xdg/waybar/config.jsonc".text)
    else
      { };
  waybarStreamsWithoutRestart = lib.attrNames (lib.filterAttrs
    (_: module: lib.isAttrs module
      && lib.hasInfix "/bin/waybar-data stream " (module.exec or "")
      && (module.restart-interval or 0) <= 0)
    waybarSettings);
  waybarMenuClick = waybarSettings."custom/menu"."on-click" or "";
  waybarTerminalClick = waybarSettings."custom/menu"."on-click-right" or "";
  waybarPowerClick = waybarSettings."custom/power-consumption"."on-click" or "";
  waybarServicePath = if waybarService == null then "" else waybarService.environment.PATH or "";

  # ── AnyRun transient scope 静态验证 ──────────────────────────────
  anyrunEnabled = cfg.desktop.launcher.anyrun.enable or false;
  anyrunMenuCommand = cfg.desktop.launcher.anyrun.integration.menuCommand or "";
  anyrunLauncherPath = builtins.dirOf (builtins.dirOf anyrunMenuCommand);
  anyrunLauncherPresent = lib.any (p: toString p == anyrunLauncherPath) cfg.environment.systemPackages;
  anyrunPackagePresent = lib.elem cfg.desktop.launcher.anyrun.package cfg.environment.systemPackages;
  anyrunService = cfg.systemd.user.services.anyrun or null;
  homeManagerUsers = cfg.home-manager.users or { };
  termChooserCfg = cfg.desktop.portal.termfilechooser;
  termChooserEnabled = termChooserCfg.enable or false;
  termChooserService = cfg.systemd.user.services.termfilechooser-rs or null;
  termChooserPortalConfig = cfg.environment.etc."xdg/termfilechooser-rs/managed.json".source or null;
  termChooserHmUserNames = lib.filter (
    userName: builtins.hasAttr "termfilechooser-rs/config.toml" (homeManagerUsers.${userName}.xdg.configFile or { })
  ) (builtins.attrNames homeManagerUsers);
  termChooserHmConfig =
    if termChooserHmUserNames == [ ] then null
    else homeManagerUsers.${builtins.head termChooserHmUserNames}.xdg.configFile."termfilechooser-rs/config.toml".source;
  homeManagerAnyRunServicePresent = lib.any
    (u: (u.systemd.user.services or { }) ? anyrun)
    (builtins.attrValues homeManagerUsers);
  homeManagerAnyRunPackagePresent = lib.any
    (u: lib.elem cfg.desktop.launcher.anyrun.package (u.home.packages or [ ]))
    (builtins.attrValues homeManagerUsers);

  # ── Fuzzel 启动器与 Cliphist 剪贴板静态验证 ─────────────────────────
  fuzzelEnabled = cfg.desktop.launcher.fuzzel.enable or false;
  fuzzelConfigFile =
    if cfg.environment.etc ? "xdg/fuzzel/fuzzel.ini" && cfg.environment.etc."xdg/fuzzel/fuzzel.ini" ? text then
      pkgs.writeText "${name}-fuzzel-config" cfg.environment.etc."xdg/fuzzel/fuzzel.ini".text
    else
      pkgs.emptyFile;

  hasFuzzelPowerPkg = lib.any (p: lib.hasInfix "fuzzel-power" (p.name or p.pname or "")) cfg.environment.systemPackages;
  hasFuzzelNiriPkg = lib.any (p: lib.hasInfix "fuzzel-niri" (p.name or p.pname or "")) cfg.environment.systemPackages;
  hasFuzzelDmenuPkg = lib.any (p: lib.hasInfix "fuzzel-dmenu" (p.name or p.pname or "")) cfg.environment.systemPackages;

  cliphistEnabled = cfg.desktop.clipboard.cliphist.enable or false;
  hasCliphistPickPkg = lib.any (p: lib.hasInfix "cliphist-pick" (p.name or p.pname or "")) cfg.environment.systemPackages;
  hasCliphistDeletePkg = lib.any (p: lib.hasInfix "cliphist-delete" (p.name or p.pname or "")) cfg.environment.systemPackages;
  hasCliphistWipePkg = lib.any (p: lib.hasInfix "cliphist-wipe" (p.name or p.pname or "")) cfg.environment.systemPackages;
  hasCliphistManagePkg = lib.any (p: lib.hasInfix "cliphist-manage" (p.name or p.pname or "")) cfg.environment.systemPackages;

  # ── 主题模块静态验证（主配置） ──────────────────────────────────────────
  themeEnabled = cfg.desktop.theme.enable or false;
  darkmanConfigFile =
    if cfg.environment.etc ? "xdg/darkman/config.yaml" && cfg.environment.etc."xdg/darkman/config.yaml" ? text then
      pkgs.writeText "${name}-darkman-config" cfg.environment.etc."xdg/darkman/config.yaml".text
    else
      pkgs.emptyFile;
  darkmanConfigText =
    if cfg.environment.etc ? "xdg/darkman/config.yaml" && cfg.environment.etc."xdg/darkman/config.yaml" ? text then
      cfg.environment.etc."xdg/darkman/config.yaml".text
    else
      "";
  themeHookFile =
    if cfg.environment.etc ? "xdg/darkman/theme-switch.sh" && cfg.environment.etc."xdg/darkman/theme-switch.sh" ? source then
      cfg.environment.etc."xdg/darkman/theme-switch.sh".source
    else
      pkgs.emptyFile;
  themeMode = cfg.desktop.theme.mode or "auto";
  # 用于多项 Nix 属性的 shell 布尔值插值
  hasDarkmanPkg = lib.any (p: lib.hasInfix "darkman" (p.name or p.pname or "")) cfg.environment.systemPackages;
  hasThemeCtlPkg = lib.any (p: lib.hasInfix "theme-ctl" (p.name or p.pname or "")) cfg.environment.systemPackages;
  hasThemeSyncPkg = lib.any (p: lib.hasInfix "theme-sync" (p.name or p.pname or "")) cfg.environment.systemPackages;
  hasDconfPkg = lib.any (p: lib.hasInfix "dconf" (p.name or p.pname or "")) cfg.environment.systemPackages;
  hasAdwaitaPkg = lib.any (p: lib.hasInfix "adwaita-icon-theme" (p.name or p.pname or "")) cfg.environment.systemPackages;
  systemPackagesNames = builtins.concatStringsSep "," (map (p: p.name or p.pname or "") cfg.environment.systemPackages);
  # systemd 派生属性快捷访问
  darkmanService = cfg.systemd.user.services.darkman or null;
  themeSeedService = cfg.systemd.user.services.theme-seed or null;
  themeSyncService = cfg.systemd.user.services.theme-sync or null;
  themeSyncPath = cfg.systemd.user.paths.theme-sync or null;
  tmpfilesRules = cfg.systemd.user.tmpfiles.rules or [];
  themeSyncExec = if themeSyncService != null then themeSyncService.serviceConfig.ExecStart or "" else "";
  themeSeedExec = if themeSeedService != null then themeSeedService.serviceConfig.ExecStart or "" else "";
  hasTmpfilesGtk3 = lib.any (r: lib.hasInfix "gtk-3.0" r) tmpfilesRules;
  hasTmpfilesGtk4 = lib.any (r: lib.hasInfix "gtk-4.0" r) tmpfilesRules;
  hasRuntimeDirSeed = themeSeedService != null && themeSeedService.serviceConfig ? RuntimeDirectory && themeSeedService.serviceConfig.RuntimeDirectory == "desktop-theme";
  hasRuntimeDirSync = themeSyncService != null && themeSyncService.serviceConfig ? RuntimeDirectory && themeSyncService.serviceConfig.RuntimeDirectory == "desktop-theme";

  # ── 主题回归门（theme-fix-solution §8） ─────────────────────────
  niriPortalEnabled = cfg.desktop.windowManager.niri.enable or false;
  xdgDesktopPortalService = cfg.systemd.user.services.xdg-desktop-portal or null;
  niriPortalServiceExpected = niriPortalEnabled && (cfg.desktop.windowManager.niri.portal.enable or false);
  xdgPortalStartupOK = !niriPortalServiceExpected || (
    xdgDesktopPortalService != null
    && builtins.elem "graphical-session.target" (xdgDesktopPortalService.wantedBy or [ ])
    && builtins.elem "graphical-session.target" (xdgDesktopPortalService.partOf or [ ])
    && builtins.elem "graphical-session.target" (xdgDesktopPortalService.after or [ ])
    && (xdgDesktopPortalService.unitConfig.ConditionEnvironment or null) == "WAYLAND_DISPLAY"
    && (xdgDesktopPortalService.environment.XDG_CURRENT_DESKTOP or null) == "niri"
    && (!(cfg.desktop.theme.enable or false)
      || !(cfg.desktop.theme.portal.enable or false)
      || builtins.elem "darkman.service" (xdgDesktopPortalService.after or [ ]))
  );
  themePortalBackends = cfg.desktop.theme.portal.settingsBackends or [ ];
  normPortalVal = v:
    if v == null then "<missing>"
    else if builtins.isList v then builtins.concatStringsSep ";" v
    else toString v;
  themePortalBackendsStr = normPortalVal themePortalBackends;
  niriSettingsVal = cfg.xdg.portal.config.niri."org.freedesktop.impl.portal.Settings" or null;
  niriSettingsStr = normPortalVal niriSettingsVal;
  commonHasSettings = (cfg.xdg.portal.config.common or { }) ? "org.freedesktop.impl.portal.Settings";
  commonHasFileChooser = (cfg.xdg.portal.config.common or { }) ? "org.freedesktop.impl.portal.FileChooser";
  niriFileChooserVal = cfg.xdg.portal.config.niri."org.freedesktop.impl.portal.FileChooser" or null;
  hasHookPackagesOpt = (cfg.desktop.theme ? hookPackages);
  hookBaseNames = builtins.concatStringsSep "," (map (p: p.name or p.pname or "") (cfg.desktop.theme.hookBasePackages or [ ]));
  hookExtraNames = builtins.concatStringsSep "," (map (p: p.name or p.pname or "") (cfg.desktop.theme.hookExtraPackages or [ ]));
  hookExtraLen = builtins.length (cfg.desktop.theme.hookExtraPackages or [ ]);
  hasGsettingsSchemasPkg = lib.any (p: lib.hasInfix "gsettings-desktop-schemas" (p.name or p.pname or "")) cfg.environment.systemPackages;
  hasGlibPkg = lib.any (p: (p.name or p.pname or "") == "glib" || lib.hasPrefix "glib-" (p.name or p.pname or "")) cfg.environment.systemPackages;
  useinSrc = if builtins.pathExists ../modules/portal/niri-usein.nix then builtins.readFile ../modules/portal/niri-usein.nix else "";
  hasUseinNiri = lib.hasInfix "niri" useinSrc;
  socksTunEnabled = cfg.services.socks-tun.enable or false;
  nftBypassContent = cfg.networking.nftables.tables.socks_tun_bypass.content or "";
  hasV2raynBwrapSecurityWrapper = cfg.security.wrappers ? "v2rayn-bwrap";
  proxyBypassGid = cfg.users.groups.proxy-bypass.gid or null;

  # ── 输入法与 Wayland 前端静态验证 ─────────────────────────────────
  fcitx5Enabled = cfg.desktop.inputMethod.fcitx5.enable or false;
  fcitx5WaylandFrontend = cfg.desktop.inputMethod.fcitx5.waylandFrontend or false;
  hasEnvGtkImModule = cfg.environment.sessionVariables ? GTK_IM_MODULE;
  hasHmGtkImModule =
    if cfg ? home-manager && cfg.home-manager ? users then
      lib.any (u: (u.home.sessionVariables or { }) ? GTK_IM_MODULE) (builtins.attrValues cfg.home-manager.users)
    else
      false;
  hasBareFcitxPkg = lib.any (p: (p.pname or "") == "fcitx5" || (p.name or "") == "fcitx5" || lib.hasPrefix "fcitx5-5." (p.name or "")) cfg.environment.systemPackages;
  hasXpropPkg = lib.any (p: (p.pname or "") == "xprop" || (p.name or "") == "xprop" || lib.hasPrefix "xprop-" (p.name or "")) cfg.environment.systemPackages;
  hasSetxkbmapPkg = lib.any (p: (p.pname or "") == "setxkbmap" || (p.name or "") == "setxkbmap" || lib.hasPrefix "setxkbmap-" (p.name or "")) cfg.environment.systemPackages;
  hasHmFcitxLinkFarm =
    if cfg ? home-manager && cfg.home-manager ? users then
      lib.any (u: (u.xdg.configFile or { }) ? fcitx5) (builtins.attrValues cfg.home-manager.users)
    else
      false;
  niriAutostartList = cfg.desktop.windowManager.niri.autostart or [ ];
  niriHasWrappedFcitxAutostart =
    if fcitx5Enabled && (cfg.desktop.windowManager.niri.enable or false) && (cfg.desktop.inputMethod.fcitx5.niri.autostart or false) then
      lib.any (cmd: lib.hasInfix "fcitx5-with-addons" (builtins.unsafeDiscardStringContext (toString cmd))) niriAutostartList
    else
      true;

  # ── 调优模块 (desktop.tuning) 静态验证变量 ────────────────────────
  tuningEnabled = cfg.desktop.tuning.enable or false;
  tuningMode = cfg.desktop.tuning.mode or "desktop";

  # ── 覆盖测试：主题多变体评估（基于当前 host 配置叠加 overlay） ───────
  # 变体1：强制深色模式
  evalThemeDark = import (pkgs.path + "/nixos/lib/eval-config.nix") {
    modules = [ configuration { desktop.theme.mode = lib.mkForce "dark"; } ];
    inherit pkgs;
  };
  cfgThemeDark = evalThemeDark.config;
  hasDarkExecPost = cfgThemeDark.systemd.user.services.darkman.serviceConfig ? ExecStartPost;
  darkExecPostVal = if hasDarkExecPost then cfgThemeDark.systemd.user.services.darkman.serviceConfig.ExecStartPost else "";

  # 变体2：强制浅色模式
  evalThemeLight = import (pkgs.path + "/nixos/lib/eval-config.nix") {
    modules = [ configuration { desktop.theme.mode = lib.mkForce "light"; } ];
    inherit pkgs;
  };
  cfgThemeLight = evalThemeLight.config;
  hasLightExecPost = cfgThemeLight.systemd.user.services.darkman.serviceConfig ? ExecStartPost;
  lightExecPostVal = if hasLightExecPost then cfgThemeLight.systemd.user.services.darkman.serviceConfig.ExecStartPost else "";

  # 变体3：自动模式（应无 ExecStartPost）
  # host 默认已为 auto，直接使用 cfg 验证

  # 变体4：Geoclue 与自定义经纬度
  evalThemeGeoclue = import (pkgs.path + "/nixos/lib/eval-config.nix") {
    modules = [ configuration { desktop.theme.solar = lib.mkForce { latitude = 39.9042; longitude = 116.4074; useGeoclue = true; }; } ];
    inherit pkgs;
  };
  cfgThemeGeoclue = evalThemeGeoclue.config;
  geoclueConfigText =
    if cfgThemeGeoclue.environment.etc ? "xdg/darkman/config.yaml" && cfgThemeGeoclue.environment.etc."xdg/darkman/config.yaml" ? text then
      cfgThemeGeoclue.environment.etc."xdg/darkman/config.yaml".text
    else
      "";
  geoclueHookFile = if cfgThemeGeoclue.environment.etc ? "xdg/darkman/theme-switch.sh" && cfgThemeGeoclue.environment.etc."xdg/darkman/theme-switch.sh" ? source then cfgThemeGeoclue.environment.etc."xdg/darkman/theme-switch.sh".source else pkgs.emptyFile;

  # 变体5：全自定义主题（覆盖 dark/light/cursor/niri/layout/extraHook/wallpaper）
  evalThemeCustom = import (pkgs.path + "/nixos/lib/eval-config.nix") {
    modules = [ configuration {
      desktop.theme = lib.mkForce {
        enable = true;
        mode = "dark";
        solar = { latitude = 22.5; longitude = 114.1; useGeoclue = false; };
        layout.focusRing.width = 6;
        icons = { enable = true; package = pkgs.adwaita-icon-theme; name = "Papirus"; };
        cursor = { name = "Bibata-Modern-Classic"; size = 32; };
        dark = {
          gtkTheme = "Adwaita-dark-custom";
          iconTheme = "Papirus-Dark";
          cursor = { name = "Bibata-Modern-Classic"; size = 32; };
          niri = { focusRingActiveColor = "#ff0000"; borderActiveColor = "#00ff00"; inactiveColor = "#0000ff"; };
          wallpaper = "/tmp/dark.jpg";
        };
        light = {
          gtkTheme = "Adwaita-custom";
          iconTheme = "Papirus-Light";
          cursor = { name = "Bibata-Modern-Ice"; size = 28; };
          niri = { focusRingActiveColor = "#112233"; borderActiveColor = "#445566"; inactiveColor = "#778899"; };
          wallpaper = "/tmp/light.jpg";
        };
        extraSwitchHooks = ''echo "custom-hook-executed"'';
        homeManager.enable = true;
      };
    } ];
    inherit pkgs;
  };
  cfgThemeCustom = evalThemeCustom.config;
  customDarkmanText =
    if cfgThemeCustom.environment.etc ? "xdg/darkman/config.yaml" && cfgThemeCustom.environment.etc."xdg/darkman/config.yaml" ? text then
      cfgThemeCustom.environment.etc."xdg/darkman/config.yaml".text
    else
      "";
  customHookFile = if cfgThemeCustom.environment.etc ? "xdg/darkman/theme-switch.sh" && cfgThemeCustom.environment.etc."xdg/darkman/theme-switch.sh" ? source then cfgThemeCustom.environment.etc."xdg/darkman/theme-switch.sh".source else pkgs.emptyFile;
  customHasAwww = lib.hasInfix "awww-set" customDarkmanText || true; # placeholder, actual check via hook file grep in shell
  customSolarLat = toString cfgThemeCustom.desktop.theme.solar.latitude;
  customSolarLng = toString cfgThemeCustom.desktop.theme.solar.longitude;

  # 变体6：禁用主题
  evalThemeDisabled = import (pkgs.path + "/nixos/lib/eval-config.nix") {
    modules = [ configuration { desktop.theme.enable = lib.mkForce false; } ];
    inherit pkgs;
  };
  cfgThemeDisabled = evalThemeDisabled.config;
  disabledHasDarkmanService = cfgThemeDisabled.systemd.user.services ? darkman;
  disabledHasThemeSeedService = cfgThemeDisabled.systemd.user.services ? theme-seed;
  disabledHasThemeSyncService = cfgThemeDisabled.systemd.user.services ? theme-sync;
  disabledHasThemeSyncPath = cfgThemeDisabled.systemd.user.paths ? theme-sync;
  disabledHasDarkmanEtc = cfgThemeDisabled.environment.etc ? "xdg/darkman/config.yaml";
  disabledHasHookEtc = cfgThemeDisabled.environment.etc ? "xdg/darkman/theme-switch.sh";
  disabledHasDarkmanPkg = lib.any (p: lib.hasInfix "darkman" (p.name or p.pname or "")) cfgThemeDisabled.environment.systemPackages;

  # 变体7：禁用图标主题
  evalThemeIconsDisabled = import (pkgs.path + "/nixos/lib/eval-config.nix") {
    modules = [ configuration { desktop.theme.icons.enable = lib.mkForce false; } ];
    inherit pkgs;
  };
  cfgThemeIconsDisabled = evalThemeIconsDisabled.config;
  iconsDisabledHasAdwaita = lib.any (p: lib.hasInfix "adwaita-icon-theme" (p.name or p.pname or "")) cfgThemeIconsDisabled.environment.systemPackages;
  iconsDisabledHasHicolor = lib.any (p: lib.hasInfix "hicolor-icon-theme" (p.name or p.pname or "")) cfgThemeIconsDisabled.environment.systemPackages;

  # 变体8：禁用 homeManager 集成
  evalThemeHMDisabled = import (pkgs.path + "/nixos/lib/eval-config.nix") {
    modules = [ configuration { desktop.theme.homeManager.enable = lib.mkForce false; } ];
    inherit pkgs;
  };
  cfgThemeHMDisabled = evalThemeHMDisabled.config;
  # home-manager 共享模块是否包含主题集成（通过检查 sharedModules 长度与内容）
  hmEnabledSharedModulesLen = builtins.length (cfg.home-manager.sharedModules or []);
  hmDisabledSharedModulesLen = builtins.length (cfgThemeHMDisabled.home-manager.sharedModules or []);
  # 对于 HM 禁用变体，验证其 sharedModules 不包含 gtk 清理逻辑（长度应更少或为0）
  # 由于无法直接 introspect 函数内容，至少验证启用时有模块，禁用时模块数减少

  # 开发工具链 (Rust) 静态检查变量
  rustEnabled = cfg.desktop.toolchain.rust.enable or false;
  rustHasPackage = cfg.desktop.toolchain.rust ? package && cfg.desktop.toolchain.rust.package != null;
  rustInSystemPackages = builtins.elem (cfg.desktop.toolchain.rust.package or null) cfg.environment.systemPackages;
  rustHasSrcPath = (cfg.desktop.toolchain.rust.setSrcPath or false) && (cfg.environment.sessionVariables ? RUST_SRC_PATH);
  rustCargoBinPath = cfg.desktop.toolchain.rust.cargoBinPath or "$HOME/.cargo/bin";
  rustHasCargoBinInPath = (cfg.desktop.toolchain.rust.cargoBinInPath or false)
    && (cfg.environment.sessionVariables ? PATH)
    && (lib.hasInfix rustCargoBinPath (cfg.environment.sessionVariables.PATH or ""));

  # ── 壁纸模块 (desktop.wallpaper.awww) 静态检查变量 ─────────────────
  awwwEnabled = cfg.desktop.wallpaper.awww.enable or false;
  awwwWallpaperDir = cfg.desktop.wallpaper.awww.wallpaperDir or null;
  awwwScripts = if awwwEnabled then import ../modules/wallpaper/awww/scripts.nix {
    inherit pkgs lib;
    cfg = cfg.desktop.wallpaper.awww;
  } else null;
  awwwRandomScriptBin = if awwwScripts != null then "${awwwScripts.awwwRandomScript}/bin/awww-random" else null;
  awwwNextScriptBin = if awwwScripts != null then "${awwwScripts.awwwNextScript}/bin/awww-next" else null;
  awwwSwitchScriptBin = if awwwScripts != null then "${awwwScripts.awwwSwitchScript}/bin/awww-switch" else null;

  # ── 跨用户存储路径模块 (desktop.storage) 静态验证变量 ─────────────────
  storageEnabled = cfg.desktop.storage.enable or false;
  storageHasData = (cfg.desktop.storage.paths or { }) ? "/data";
  storageDataMode = cfg.desktop.storage.paths."/data".mode or "";
  storageDataGroup = cfg.desktop.storage.paths."/data".group or "";
  hasStorageTmpfilesData = lib.any (r: lib.hasInfix "d /data" r || lib.hasInfix "d /data " r) (cfg.systemd.tmpfiles.rules or [ ]);

  # ── 回收站模块 (desktop.trash.rip2) 静态检查变量 ─────────────────
  trashRip2Enabled = cfg.desktop.trash.rip2.enable or false;
  hasRipPkg = lib.any (p: (p.pname or p.name or "") == "rip2" || lib.hasPrefix "rip2-" (p.name or "")) cfg.environment.systemPackages;
  hasRmAlias = (cfg.environment.shellAliases.rm or "") == "rip";

  # ── 视频播放器模块 (desktop.videoPlayer.mpv) 静态检查变量 ─────────────────
  videoPlayerMpvEnabled = cfg.desktop.videoPlayer.mpv.enable or false;
  hasMpvPkg = lib.any (p: (p.pname or p.name or "") == "mpv" || lib.hasPrefix "mpv-" (p.name or "")) cfg.environment.systemPackages;
  yaziVideoPlayer = cfg.desktop.fileManager.yazi.videoPlayer or null;

  # ── 录屏软件模块 (desktop.screenRecorder.obs) 静态检查变量 ─────────────────
  screenRecorderObsEnabled = cfg.desktop.screenRecorder.obs.enable or false;
  hasObsPkg = lib.any (p: (p.pname or p.name or "") == "obs-studio" || (p.pname or p.name or "") == "wrapped-obs-studio" || lib.hasInfix "obs-studio" (p.name or "")) cfg.environment.systemPackages;
  obsPluginsCount = builtins.length (cfg.desktop.screenRecorder.obs.plugins or [ ]);

  # ── 截屏软件模块 (desktop.screenshot.satty) 静态检查变量 ─────────────────
  screenshotSattyEnabled = cfg.desktop.screenshot.satty.enable or false;
  hasSattyPkg = lib.any (p: (p.pname or p.name or "") == "satty" || lib.hasPrefix "satty-" (p.name or "")) cfg.environment.systemPackages;
  hasSattyScreenshotPkg = lib.any (p: lib.hasInfix "satty-screenshot" (p.name or p.pname or "")) cfg.environment.systemPackages;
  sattyConfigFile =
    if cfg.environment.etc ? "xdg/satty/config.toml" && cfg.environment.etc."xdg/satty/config.toml" ? source then
      cfg.environment.etc."xdg/satty/config.toml".source
    else
      pkgs.emptyFile;

  chatgptPlans = cfg.desktop.apps.chatgpt.package.plans;
  managedPackages = lib.filterAttrs
    (appId: _: builtins.pathExists (../modules/apps + "/${appId}/default.nix"))
    cfg.desktop.apps;
  rustRunnerPathsValid = lib.all
    (app:
      let run = app.package.plans.app.run;
      in run.instance == null || (
        lib.hasPrefix "/nix/store/" run.instance.runner
        && lib.hasSuffix "/bin/app-instance-runner" run.instance.runner
      ))
    (builtins.attrValues managedPackages);
  firefoxStartServicesOK =
    let
      selectors = id: cfg.desktop.apps.${id}.package.plans.app.run.busProxy.policy.activation.start;
      peerMethods = id: cfg.desktop.apps.${id}.package.plans.app.run.busProxy.policy.inbound.peer.method_calls;
      namespace = base: { kind = "namespace"; inherit base; backend = "session"; };
      remotePeerRule = base: {
        sender = { kind = "unique"; };
        destination = { kind = "namespace"; inherit base; };
        path = { kind = "exact"; value = "/org/mozilla/firefox/Remote"; };
        interface = "org.mozilla.firefox";
        member = "OpenURL";
      };
      mozillaSelectors = values: lib.filter (selector: lib.hasPrefix "org.mozilla." selector.base) values;
    in
    mozillaSelectors (selectors "firefox") == [
      (namespace "org.mozilla.firefox")
    ]
    && mozillaSelectors (selectors "firefox-developer-edition") == [
      (namespace "org.mozilla.firefox_dev")
      (namespace "org.mozilla.firefox")
    ]
    && peerMethods "firefox" == [ (remotePeerRule "org.mozilla.firefox") ]
    && peerMethods "firefox-developer-edition" == [
      (remotePeerRule "org.mozilla.firefox_dev")
      (remotePeerRule "org.mozilla.firefox")
    ];
  proxyPolicyOK = lib.all (id:
    let run = cfg.desktop.apps.${id}.package.plans.app.run;
        proxy = run.busProxy;
        exact = base: { kind = "exact"; inherit base; };
        portalName = exact "org.freedesktop.portal.Desktop";
        portalPath = { kind = "exact"; value = "/org/freedesktop/portal/desktop"; };
        hasLocalDefaults = lib.hasPrefix "/run/app-defaults:" run.environment.XDG_DATA_DIRS;
        portalEnabled = (run.permissions.portal or null) == "desktop";
        fileChooserEnabled = (run.permissions.fileChooser or null) == "desktop";
        xdgOpenEnabled = (run.permissions.xdgOpen or null) == "host";
        settingsCall = member: {
          name = portalName;
          interface = "org.freedesktop.portal.Settings";
          inherit member;
          path = portalPath;
        };
        propertiesGet = {
          name = portalName;
          interface = "org.freedesktop.DBus.Properties";
          member = "Get";
          path = portalPath;
        };
        fileChooserCall = member: {
          name = portalName;
          interface = "org.freedesktop.portal.FileChooser";
          inherit member;
          path = portalPath;
        };
        requestPath = { kind = "namespace"; value = "/org/freedesktop/portal/desktop/request"; };
        requestClose = {
          name = portalName;
          interface = "org.freedesktop.portal.Request";
          member = "Close";
          path = requestPath;
        };
        chooserResponse = {
          sender = portalName;
          destination.kind = "unique";
          path = requestPath;
          interface = "org.freedesktop.portal.Request";
          member = "Response";
        };
        trayEnabled = (run.permissions.tray or null) == "status-notifier";
        pidId = base: { kind = "pid_id"; inherit base; };
        trayItemNames = map pidId [
          "org.kde.StatusNotifierItem"
          "org.freedesktop.StatusNotifierItem"
        ];
        trayCallbacks = [
          {
            sender.kind = "unique";
            destination.kind = "unique";
            interface = "org.kde.StatusNotifierItem";
            member = "ContextMenu";
          }
          {
            sender.kind = "unique";
            destination.kind = "unique";
            interface = "org.freedesktop.StatusNotifierItem";
            member = "ContextMenu";
          }
          {
            sender.kind = "unique";
            destination.kind = "unique";
            interface = "com.canonical.dbusmenu";
            member = "Event";
          }
          {
            sender.kind = "unique";
            destination = {
              kind = "pid_id";
              base = "org.kde.StatusNotifierItem";
            };
            interface = "com.canonical.dbusmenu";
            member = "Event";
          }
          {
            sender.kind = "unique";
            destination = {
              kind = "pid_id";
              base = "org.freedesktop.StatusNotifierItem";
            };
            interface = "com.canonical.dbusmenu";
            member = "Event";
          }
          {
            sender.kind = "unique";
            destination.kind = "unique";
            interface = "org.freedesktop.DBus.Properties";
            member = "Get";
          }
        ];
        trayBroadcasts = lib.concatMap (itemName: [
          {
            name = itemName;
            interface = "org.kde.StatusNotifierItem";
            member = "NewStatus";
          }
          {
            name = itemName;
            interface = "org.freedesktop.StatusNotifierItem";
            member = "NewStatus";
          }
          {
            name = itemName;
            interface = "com.canonical.dbusmenu";
            member = "LayoutUpdated";
          }
        ]) trayItemNames;
        trayClientBroadcasts = [
          {
            interface = "org.kde.StatusNotifierItem";
            member = "NewStatus";
          }
          {
            interface = "org.freedesktop.StatusNotifierItem";
            member = "NewStatus";
          }
          {
            interface = "com.canonical.dbusmenu";
            member = "LayoutUpdated";
          }
        ];
    in portalEnabled && !(run ? bus) && run.grants == {} && proxy != null && proxy.backends == [
      { name = "session"; address.kind = "session"; }
    ] && proxy.defaultBackend == "session" && proxy.routes == [] && proxy.deny == [] && proxy.aliases == []
      && proxy.policy.talk == [
        (exact "org.kde.StatusNotifierWatcher")
        (exact "org.freedesktop.StatusNotifierWatcher")
      ]
      && proxy.policy.own == [
        { kind = "pid_id"; base = "org.kde.StatusNotifierItem"; }
        { kind = "pid_id"; base = "org.freedesktop.StatusNotifierItem"; }
      ]
      && proxy.policy.client_calls == (lib.optionals portalEnabled [
        (settingsCall "Read")
        (settingsCall "ReadOne")
        (settingsCall "ReadAll")
      ]
        ++ [
          { name = portalName; interface = "org.freedesktop.portal.OpenURI"; member = "OpenURI"; path = portalPath; }
        ]
        ++ lib.optional (!hasLocalDefaults) {
          name = portalName;
          interface = "org.freedesktop.portal.OpenURI";
          member = "OpenFile";
          path = portalPath;
        }
        ++ lib.optionals fileChooserEnabled [
          (fileChooserCall "OpenFile")
          (fileChooserCall "SaveFile")
        ]
        ++ lib.optional (portalEnabled || fileChooserEnabled) propertiesGet
        ++ lib.optional fileChooserEnabled requestClose)
      && lib.all (rule: lib.elem rule proxy.policy.backend_broadcast_signals) (
        lib.optional portalEnabled (settingsCall "SettingChanged")
        ++ lib.optionals trayEnabled trayBroadcasts
      )
      && lib.all (rule: lib.elem rule proxy.policy.client_broadcast_signals) (
        lib.optionals trayEnabled trayClientBroadcasts
      )
      && proxy.policy.activation == {
        start = lib.optional (portalEnabled || fileChooserEnabled || xdgOpenEnabled)
          (portalName // { backend = "session"; });
        list = [ ];
      }
      && (
        if trayEnabled then
          lib.all (rule: lib.elem rule proxy.policy.inbound.backend.method_calls) trayCallbacks
        else
          proxy.policy.inbound.backend.method_calls == [ ]
      )
      && proxy.policy.inbound.backend.unicast_signals == (lib.optional fileChooserEnabled chooserResponse)
      && run.permissions.network == "host"
      && (!xdgOpenEnabled || (
        (run.environment.GIO_USE_PORTALS or null) == (
          if fileChooserEnabled || !hasLocalDefaults then "1" else null
        )
        && (run.environment.GTK_USE_PORTAL or null) == (if fileChooserEnabled then "1" else null)
        && lib.any (mount:
          mount.target == "/run/app-bin/xdg-open"
          && mount.kind == "executable"
          && lib.hasPrefix "/nix/store/" mount.source
          && (
            if hasLocalDefaults then
              lib.hasSuffix "-xdg-open-local" mount.source
            else
              lib.hasSuffix "/bin/xdg-open" mount.source
          )
        ) run.mounts
        && (hasLocalDefaults == lib.any (mount: mount.target == "/run/app-defaults") run.mounts)
      ))
      && (run.permissions.route or null) == (if socksTunEnabled then "bypass" else null)
      && run.bypassGid == (if socksTunEnabled then proxyBypassGid else null)
      && (!socksTunEnabled || (
        !fileChooserEnabled
        && !(lib.any (mount: mount.kind == "document-portal") run.mounts)
      ))
  ) [ "v2rayn" "clash-verge" ];

  # 安全转义
  escape = v: lib.escapeShellArg (toString v);
in
pkgs.runCommand "${name}-static-check" {
  nativeBuildInputs = [ pkgs.rio pkgs.python3 cfg.desktop.windowManager.niri.package ];
  passthru = { inherit eval evalThemeDark evalThemeLight evalThemeGeoclue evalThemeCustom evalThemeDisabled evalThemeIconsDisabled evalThemeHMDisabled; };
} ''
  echo "--- 正在执行静态检查 [${name}] ---"

  ${if rustRunnerPathsValid then ''
    echo "[${name}] Rust singleton runner 路径检查通过。"
  '' else ''
    echo "错误: singleton manifest 未指向 Rust app-instance-runner"
    exit 1
  ''}

  ${if failedCount > 0 then ''
    ${failuresBash}
    exit 1
  '' else ''
    echo "[${name}] 所有静态断言检查通过！"
  ''}

  ${if anyrunEnabled then ''
    echo "[${name}] 正在验证 AnyRun transient scope 启动入口..."
    if [ "${if anyrunService == null then "true" else "false"}" != "true" ]; then
      echo "错误: NixOS systemd 用户服务中仍定义了 anyrun.service"
      exit 1
    fi
    if [ "${if homeManagerAnyRunServicePresent then "true" else "false"}" != "false" ]; then
      echo "错误: Home Manager 用户服务中仍定义了 anyrun.service"
      exit 1
    fi
    if [ "${if anyrunLauncherPresent then "true" else "false"}" != "true" ]; then
      echo "错误: 系统 PATH 中未安装统一的 anyrun 包装器"
      exit 1
    fi
    if [ "${if anyrunPackagePresent then "true" else "false"}" != "false" ]; then
      echo "错误: 上游 AnyRun 包被直接放入系统 PATH"
      exit 1
    fi
    if [ "${if homeManagerAnyRunPackagePresent then "true" else "false"}" != "false" ]; then
      echo "错误: 上游 AnyRun 包被直接放入 Home Manager PATH"
      exit 1
    fi
    test -x "${anyrunMenuCommand}" || {
      echo "错误: AnyRun 交互入口不可执行: ${anyrunMenuCommand}"
      exit 1
    }
    grep -Fq -- '--user --scope --collect --quiet --slice=app.slice' "${anyrunMenuCommand}" || {
      echo "错误: AnyRun 包装器未创建 app.slice 下的 transient scope"
      exit 1
    }
    grep -Fq 'daemon mode is disabled' "${anyrunMenuCommand}" || {
      echo "错误: AnyRun 包装器未拒绝 daemon 子命令"
      exit 1
    }
    grep -Fq '"$@"' "${anyrunMenuCommand}" || {
      echo "错误: AnyRun 包装器未逐项转发原始参数"
      exit 1
    }
    echo "[${name}] AnyRun transient scope 静态验证通过！"
  '' else ""}

  ${if rioEnabled then ''
    echo "[${name}] 正在验证 Rio 终端 TOML 配置合法性与语法结构..."
    python3 -c "import tomllib; tomllib.load(open('${rioConfigFile}', 'rb'))"
    echo "[${name}] Rio 终端配置合法性验证通过！"
  '' else ""}

  ${if niriEnabled then ''
    echo "[${name}] 正在验证 Niri KDL 配置合法性与语法结构..."
    ${cfg.desktop.windowManager.niri.package}/bin/niri validate --config "${niriConfigFile}"
    ${cfg.desktop.windowManager.niri.package}/bin/niri validate --config "${niriGamemodeConfigFile}"
    echo "[${name}] Niri 核心与游戏模式配置合法性验证通过！"
  '' else ""}

  ${if tuningEnabled then ''
    echo "[${name}] 正在验证性能与功耗调优模块 (desktop.tuning)..."
    if [ "${tuningMode}" != "desktop" ] && [ "${tuningMode}" != "mobile" ] && [ "${tuningMode}" != "vm" ]; then
      echo "错误: 未知的 tuning 模式: ${tuningMode}"
      exit 1
    fi
    if [ "${if cfg.services.tlp.enable or false then "true" else "false"}" != "true" ]; then
      echo "错误: desktop.tuning 启用时 services.tlp 应处于启用状态"
      exit 1
    fi
    if [ "${if cfg.services.auto-cpufreq.enable or false then "true" else "false"}" != "true" ]; then
      echo "错误: desktop.tuning 启用时 services.auto-cpufreq 应处于启用状态"
      exit 1
    fi
    if [ "${if cfg.services.power-profiles-daemon.enable or false then "true" else "false"}" = "true" ]; then
      echo "错误: power-profiles-daemon 与 tlp/auto-cpufreq 冲突，应处于禁用状态"
      exit 1
    fi
    if [ "${if cfg.services.tuned.enable or false then "true" else "false"}" = "true" ]; then
      echo "错误: services.tuned 与 tlp/auto-cpufreq 冲突，应处于禁用状态"
      exit 1
    fi
    echo "[${name}] 性能与功耗调优模块静态验证通过！"
  '' else ""}

  ${if waybarEnabled then ''
    echo "[${name}] 正在验证 Waybar 状态栏与 Rust 数据服务配置..."
    test -s "${waybarConfigFile}" || {
      echo "错误: Waybar 配置文件为空或不存在！"
      exit 1
    }
    if [ "${if waybarService != null then "true" else "false"}" != "true" ]; then
      echo "错误: Waybar 的 systemd 用户服务未定义"
      exit 1
    fi
    if [ "${if lib.hasInfix "/run/current-system/sw/bin" (builtins.unsafeDiscardStringContext waybarServicePath) then "true" else "false"}" != "true" ]; then
      echo "错误: Waybar systemd 用户服务 PATH 未包含当前 NixOS 系统 profile"
      exit 1
    fi
    if [ "${waybarService.serviceConfig.Restart or ""}" != "always" ]; then
      echo "错误: Waybar 服务必须在进程退出后自动重启 (Restart=always)"
      exit 1
    fi
    if [ "${if builtins.elem "waybar-data.service" (waybarService.requires or [ ]) then "true" else "false"}" != "true" ]; then
      echo "错误: Waybar 必须依赖 waybar-data.service"
      exit 1
    fi
    if [ "${if builtins.elem "graphical-session.target" (waybarService.wantedBy or [ ]) then "true" else "false"}" != "${if waybarAutostart then "true" else "false"}" ]; then
      echo "错误: Waybar 服务的 graphical-session.target 自动启动状态与 niri.autostart 不一致"
      exit 1
    fi
    if [ "${if waybarDataEnabled && waybarDataService != null then "true" else "false"}" != "true" ]; then
      echo "错误: Waybar Rust 数据用户服务未定义"
      exit 1
    fi
    if [ "${waybarDataRestart}" != "on-failure" ]; then
      echo "错误: 数据服务必须配置 Restart=on-failure"
      exit 1
    fi
    if [ "${if builtins.elem "graphical-session.target" (waybarDataService.wantedBy or [ ]) then "true" else "false"}" != "${if waybarAutostart then "true" else "false"}" ]; then
      echo "错误: 数据服务的 graphical-session.target 自动启动状态与 niri.autostart 不一致"
      exit 1
    fi
    if [ "${if builtins.elem "graphical-session.target" (waybarDataService.partOf or [ ]) && builtins.elem "graphical-session.target" (waybarDataService.after or [ ]) then "true" else "false"}" != "true" ]; then
      echo "错误: 数据服务必须依附并排在 graphical-session.target 之后"
      exit 1
    fi
    if [ "${waybarDataService.serviceConfig.RuntimeDirectoryMode or ""}" != "0700" ] || [ "${waybarDataService.serviceConfig.UMask or ""}" != "0077" ]; then
      echo "错误: 数据 socket 目录与文件必须限制为当前用户"
      exit 1
    fi
    if [ "${if waybarNvidiaEnabled || waybarNvidiaSmi == "" then "true" else "false"}" != "true" ]; then
      echo "错误: 未启用 NVIDIA 时 Waybar 不应把 NVIDIA 驱动包加入数据服务闭包"
      exit 1
    fi
    if [ "${if lib.hasPrefix "/nix/store/" (builtins.unsafeDiscardStringContext waybarMenuClick) then "true" else "false"}" != "true" ]; then
      echo "错误: Waybar 启动器点击动作必须使用 Nix store 绝对路径"
      exit 1
    fi
    if [ "${if lib.hasPrefix "/nix/store/" (builtins.unsafeDiscardStringContext waybarTerminalClick) then "true" else "false"}" != "true" ]; then
      echo "错误: Waybar 终端点击动作必须使用 Nix store 绝对路径"
      exit 1
    fi
    if [ "${if waybarPowerEnabled && lib.hasPrefix "/nix/store/" (builtins.unsafeDiscardStringContext waybarPowerClick) then "true" else "false"}" != "true" ]; then
      echo "错误: Waybar 功耗点击动作必须使用 Nix store 绝对路径"
      exit 1
    fi
    if [ "${if legacyPowerService == null then "true" else "false"}" != "true" ]; then
      echo "错误: 不应定义系统级 desktop-power-daemon 服务"
      exit 1
    fi
    if [ "${if legacyWaybarModules == [ ] then "false" else "true"}" = "true" ]; then
      echo "错误: 原生 Waybar 模块仍在独立采集状态: ${lib.concatStringsSep ", " legacyWaybarModules}"
      exit 1
    fi
    if [ "${if waybarStreamsWithoutRestart == [ ] then "false" else "true"}" = "true" ]; then
      echo "错误: 以下 Waybar 数据客户端缺少自动重启配置 ${lib.concatStringsSep ", " waybarStreamsWithoutRestart}"
      exit 1
    fi
    for module in cpu memory network netspeed bluetooth audio backlight battery clock media gamemode window workspaces; do
      grep -q "custom/$module" "${waybarConfigFile}" || {
        echo "错误: Waybar 配置文件缺少 Rust stream custom/$module"
        exit 1
      }
    done
    if [ "${if waybarPowerEnabled then "true" else "false"}" = "true" ]; then
      grep -q "custom/power-consumption" "${waybarConfigFile}" || {
        echo "错误: 功耗模块未绑定 Rust stream"
        exit 1
      }
    fi
    if [ "${if niriWaybarAutostart then "true" else "false"}" = "true" ]; then
      echo "错误: Waybar 不应通过 Niri spawn-at-startup 重复启动"
      exit 1
    fi
    echo "[${name}] Waybar 状态栏与 Rust 数据服务静态验证通过！"
  '' else ""}

  ${if themeEnabled then ''
    echo "[${name}] 正在验证全局主题模块 (desktop.theme) 配置..."

    # ── 1. darkman YAML 配置文件格式与内容精确校验 ─────────────────────
    echo "[${name}] 验证 darkman YAML 配置文件..."
    if [ "${if cfg.environment.etc ? "xdg/darkman/config.yaml" then "true" else "false"}" != "true" ]; then
      echo "错误: environment.etc.\"xdg/darkman/config.yaml\" 未配置（XDG 规范路径）！"
      exit 1
    fi
    test -s "${darkmanConfigFile}" || {
      echo "错误: darkman 配置文件为空或不存在！"
      exit 1
    }
    grep -Fx "portal: ${lib.boolToString cfg.desktop.theme.portal.enable}" "${darkmanConfigFile}"
    ${if cfg.desktop.theme.mode == "auto" then ''
      grep -Fx "lat: ${toString cfg.desktop.theme.solar.latitude}" "${darkmanConfigFile}"
      grep -Fx "lng: ${toString cfg.desktop.theme.solar.longitude}" "${darkmanConfigFile}"
      grep -Fx "usegeoclue: ${lib.boolToString cfg.desktop.theme.solar.useGeoclue}" "${darkmanConfigFile}"
    '' else ''
      grep -Fx "usegeoclue: false" "${darkmanConfigFile}"
      if grep -Eq '^(lat|lng):' "${darkmanConfigFile}"; then
        echo "固定模式不能启动日出日落调度"
        exit 1
      fi
    ''}
    echo "[${name}] darkman YAML 配置文件格式验证通过！"

    # ── 2. 主题切换钩子脚本存在性与权限及内容深度校验 ──────────────────
    echo "[${name}] 验证主题切换钩子脚本 theme-switch.sh..."
    test -f "${themeHookFile}" || {
      echo "错误: theme-switch.sh 钩子文件不存在！"
      exit 1
    }
    test -x "${themeHookFile}" || {
      echo "错误: theme-switch.sh 钩子文件无执行权限！"
      exit 1
    }
    # 内容校验：runtime SSOT 架构
    grep -q "RUNTIME_DIR" "${themeHookFile}" || { echo "错误: hook 未包含 RUNTIME_DIR 运行时目录逻辑"; exit 1; }
    grep -q "desktop-theme" "${themeHookFile}" || { echo "错误: hook 未包含 desktop-theme 运行时路径"; exit 1; }
    grep -q "gtk-settings.ini" "${themeHookFile}" || { echo "错误: hook 未包含 gtk-settings.ini 写入逻辑"; exit 1; }
    grep -q "theme-sync" "${themeHookFile}" || { echo "错误: hook 未包含 theme-sync 触发逻辑"; exit 1; }
    grep -q "install -Dm644" "${themeHookFile}" || { echo "错误: hook 未使用 install 声明式写入"; exit 1; }
    # dconf / gsettings 广播
    grep -q "dconf write" "${themeHookFile}" || { echo "错误: hook 未包含 dconf 广播"; exit 1; }
    grep -q "gsettings set" "${themeHookFile}" || { echo "错误: hook 未包含 gsettings 广播"; exit 1; }
    # Niri 动态颜色注入
    grep -q "NIRI_THEME_DIR" "${themeHookFile}" || { echo "错误: hook 未包含 Niri 主题目录逻辑"; exit 1; }
    grep -q "theme.kdl" "${themeHookFile}" || { echo "错误: hook 未包含 Niri theme.kdl 生成"; exit 1; }
    grep -q 'focus-ring' "${themeHookFile}" || { echo "错误: hook 未包含 focus-ring 配置"; exit 1; }
    grep -q 'active-color' "${themeHookFile}" || { echo "错误: hook 未包含 active-color"; exit 1; }
    # 验证深浅色变量已正确内联（来自 Nix 配置）
    grep -q "${cfg.desktop.theme.dark.gtkTheme}" "${themeHookFile}" || { echo "错误: hook 未内联 dark.gtkTheme (${cfg.desktop.theme.dark.gtkTheme})"; exit 1; }
    grep -q "${cfg.desktop.theme.light.gtkTheme}" "${themeHookFile}" || { echo "错误: hook 未内联 light.gtkTheme (${cfg.desktop.theme.light.gtkTheme})"; exit 1; }
    grep -q "${cfg.desktop.theme.dark.iconTheme}" "${themeHookFile}" || { echo "错误: hook 未内联 dark.iconTheme"; exit 1; }
    grep -q "${cfg.desktop.theme.dark.niri.focusRingActiveColor}" "${themeHookFile}" || { echo "错误: hook 未内联 dark niri focusRingActiveColor"; exit 1; }
    grep -q "${cfg.desktop.theme.light.niri.focusRingActiveColor}" "${themeHookFile}" || { echo "错误: hook 未内联 light niri focusRingActiveColor"; exit 1; }
    grep -q "width ${toString cfg.desktop.theme.layout.focusRing.width}" "${themeHookFile}" || { echo "错误: hook 未内联 layout.focusRing.width (${toString cfg.desktop.theme.layout.focusRing.width})"; exit 1; }
    # Waybar / SwayNC 刷新
    grep -q "pkill -x -SIGUSR2 waybar" "${themeHookFile}" || { echo "错误: hook 未包含 Waybar 热重载"; exit 1; }
    grep -q "swaync-client" "${themeHookFile}" || { echo "错误: hook 未包含 SwayNC 刷新"; exit 1; }
    # 壁纸与 extraHooks（若配置了）
    ${lib.optionalString (cfg.desktop.theme.dark.wallpaper != null || cfg.desktop.theme.light.wallpaper != null) ''
      grep -q "awww-set" "${themeHookFile}" || { echo "错误: hook 在配置壁纸时应包含 awww-set"; exit 1; }
    ''}
    ${lib.optionalString (cfg.desktop.theme.extraSwitchHooks != "") ''
      grep -q "custom-hook" "${themeHookFile}" || true
      # 至少验证 extraSwitchHooks 已原样嵌入
      if ! grep -qF ${escape cfg.desktop.theme.extraSwitchHooks} "${themeHookFile}"; then
        echo "错误: hook 未正确嵌入 extraSwitchHooks 内容"
        exit 1
      fi
    ''}
    echo "[${name}] theme-switch.sh 脚本深度验证通过！"

    # ── 3. 主题模式枚举与 darkman ExecStartPost 逻辑 ───────────────────
    THEME_MODE="${themeMode}"
    case "$THEME_MODE" in
      auto|dark|light)
        echo "[${name}] 主题模式 '${themeMode}' 合法！"
        ;;
      *)
        echo "错误: 主题模式 '${themeMode}' 不合法（必须为 auto/dark/light）！"
        exit 1
        ;;
    esac
    # ExecStartPost 仅在非 auto 模式下存在
    if [ "${themeMode}" = "auto" ]; then
      if [ "${if darkmanService != null && darkmanService.serviceConfig ? ExecStartPost then "true" else "false"}" = "true" ]; then
        echo "错误: auto 模式下不应设置 ExecStartPost"
        exit 1
      fi
      echo "[${name}] auto 模式 ExecStartPost 缺省验证通过！"
    else
      if [ "${if darkmanService != null && darkmanService.serviceConfig ? ExecStartPost then "true" else "false"}" != "true" ]; then
        echo "错误: ${themeMode} 模式下应设置 ExecStartPost"
        exit 1
      fi
      echo "[${name}] ${themeMode} 模式 ExecStartPost 验证通过！"
    fi

    # ── 4. 系统软件包包含性验证 ────────────────────────────────────────
    echo "[${name}] 验证 environment.systemPackages..."
    if [ "${if hasDarkmanPkg then "true" else "false"}" != "true" ]; then
      echo "错误: systemPackages 缺少 darkman (当前: ${systemPackagesNames})"
      exit 1
    fi
    if [ "${if hasThemeCtlPkg then "true" else "false"}" != "true" ]; then
      echo "错误: systemPackages 缺少 theme-ctl"
      exit 1
    fi
    if [ "${if hasThemeSyncPkg then "true" else "false"}" != "true" ]; then
      echo "错误: systemPackages 缺少 theme-sync-apply"
      exit 1
    fi
    if [ "${if hasDconfPkg then "true" else "false"}" != "true" ]; then
      echo "错误: systemPackages 缺少 dconf"
      exit 1
    fi
    ${lib.optionalString cfg.desktop.theme.icons.enable ''
      if [ "${if hasAdwaitaPkg then "true" else "false"}" != "true" ]; then
        echo "错误: icons.enable=true 时 systemPackages 应包含 adwaita-icon-theme"
        exit 1
      fi
    ''}
    echo "[${name}] systemPackages 验证通过！"

    # ── 5. 会话环境变量验证 ─────────────────────────────────────────────
    echo "[${name}] 验证 environment.sessionVariables..."
    if [ "${cfg.environment.sessionVariables.XCURSOR_THEME or ""}" != "${cfg.desktop.theme.cursor.name}" ]; then
      echo "错误: XCURSOR_THEME 与 cursor.name 不一致（期望 ${cfg.desktop.theme.cursor.name}，实际 ${cfg.environment.sessionVariables.XCURSOR_THEME or ""})"
      exit 1
    fi
    if [ "${toString cfg.environment.sessionVariables.XCURSOR_SIZE}" != "${toString cfg.desktop.theme.cursor.size}" ]; then
      echo "错误: XCURSOR_SIZE 与 cursor.size 不一致"
      exit 1
    fi
    echo "[${name}] sessionVariables 验证通过！"

    # ── 6. systemd 用户服务与 tmpfiles / path 单元验证 ─────────────────
    echo "[${name}] 验证 systemd 用户单元..."
    # darkman service
    if [ "${if darkmanService != null then "true" else "false"}" != "true" ]; then
      echo "错误: systemd.user.services.darkman 未定义"
      exit 1
    fi
    if [ "${darkmanService.serviceConfig.Type or ""}" != "dbus" ]; then
      echo "错误: darkman service Type 应为 dbus"
      exit 1
    fi
    if [ "${darkmanService.serviceConfig.BusName or ""}" != "nl.whynothugo.darkman" ]; then
      echo "错误: darkman BusName 不正确"
      exit 1
    fi
    if ! echo "${darkmanService.serviceConfig.ExecStart or ""}" | grep -q "darkman run"; then
      echo "错误: darkman ExecStart 应包含 darkman run"
      exit 1
    fi
    if [ "${if darkmanService.unitConfig ? ConditionEnvironment then "true" else "false"}" != "true" ]; then
      echo "错误: darkman 应设置 ConditionEnvironment=WAYLAND_DISPLAY"
      exit 1
    fi
    if [ "${darkmanService.unitConfig.ConditionEnvironment or ""}" != "WAYLAND_DISPLAY" ]; then
      echo "错误: darkman ConditionEnvironment 值不正确"
      exit 1
    fi
    # tmpfiles
    if [ "${if hasTmpfilesGtk3 then "true" else "false"}" != "true" ]; then
      echo "错误: tmpfiles 未包含 gtk-3.0 目录规则"
      exit 1
    fi
    if [ "${if hasTmpfilesGtk4 then "true" else "false"}" != "true" ]; then
      echo "错误: tmpfiles 未包含 gtk-4.0 目录规则"
      exit 1
    fi
    if [ "${if hasRuntimeDirSeed then "true" else "false"}" != "true" ]; then
      echo "错误: theme-seed 未设置 RuntimeDirectory=desktop-theme（用于替代 tmpfiles %t 与 MakeDirectory，避免文件路径被误建为目录）"
      exit 1
    fi
    if [ "${if hasRuntimeDirSync then "true" else "false"}" != "false" ]; then
      echo "错误: theme-sync 不应设置 RuntimeDirectory=desktop-theme（已移除以避免与 theme-seed 共享目录竞争导致 SSOT 被清理）"
      exit 1
    fi
    # theme-sync service (自愈：不再依赖 ConditionPathExists，由脚本内部播种)
    if [ "${if themeSyncService != null then "true" else "false"}" != "true" ]; then
      echo "错误: systemd.user.services.theme-sync 未定义"
      exit 1
    fi
    if [ "${themeSyncService.serviceConfig.Type or ""}" != "oneshot" ]; then
      echo "错误: theme-sync Type 应为 oneshot"
      exit 1
    fi
    if [ "${if themeSyncService.serviceConfig ? RemainAfterExit then (if themeSyncService.serviceConfig.RemainAfterExit then "true" else "false") else "missing"}" != "false" ]; then
      echo "错误: theme-sync RemainAfterExit 应为 false（避免阻塞 path 重触发）"
      exit 1
    fi
    if ! echo "${themeSyncService.serviceConfig.ExecStart or ""}" | grep -q "theme-sync-apply"; then
      echo "错误: theme-sync ExecStart 应指向 theme-sync-apply"
      exit 1
    fi
    if [ "${if themeSyncService.unitConfig ? ConditionPathExists then "true" else "false"}" = "true" ]; then
      echo "错误: theme-sync 不应设置 ConditionPathExists（已由脚本自愈处理，移除以避免启动期跳过）"
      exit 1
    fi
    if [ "${toString (builtins.length (themeSyncService.wantedBy or []))}" != "0" ]; then
      echo "错误: theme-sync 不应设置 wantedBy（应仅由 path 触发，避免启动期空转）"
      exit 1
    fi
    # theme-seed service (冷启动自愈)
    if [ "${if themeSeedService != null then "true" else "false"}" != "true" ]; then
      echo "错误: systemd.user.services.theme-seed 未定义"
      exit 1
    fi
    if [ "${themeSeedService.serviceConfig.Type or ""}" != "oneshot" ]; then
      echo "错误: theme-seed Type 应为 oneshot"
      exit 1
    fi
    if [ "${if themeSeedService.serviceConfig ? RemainAfterExit then "true" else "false"}" != "true" ]; then
      echo "错误: theme-seed 应设置 RemainAfterExit"
      exit 1
    fi
    if [ "${lib.boolToString (lib.elem "darkman.service" themeSeedService.after)}" != true ]; then
      echo "错误: theme-seed 必须在 Darkman 就绪后运行"
      exit 1
    fi
    if [ "${if themeSeedService.unitConfig ? ConditionPathExists then "true" else "false"}" == "true" ]; then
      echo "错误: theme-seed 不应使用 ConditionPathExists（无法区分文件与目录）"
      exit 1
    fi
    if [ "${toString (builtins.length (themeSeedService.wantedBy or []))}" = "0" ]; then
      echo "错误: theme-seed 应设置 wantedBy=graphical-session.target"
      exit 1
    fi
    # theme-sync path (PathChanged 覆盖创建/修改/删除，避免 PathExists+PathModified 冗余)
    if [ "${if themeSyncPath != null then "true" else "false"}" != "true" ]; then
      echo "错误: systemd.user.paths.theme-sync 未定义"
      exit 1
    fi
    if [ "${themeSyncPath.pathConfig.PathChanged or ""}" != "%t/desktop-theme/gtk-settings.ini" ]; then
      echo "错误: theme-sync PathChanged 应为 %t/desktop-theme/gtk-settings.ini（覆盖删除边界）"
      exit 1
    fi
    if [ "${if themeSyncPath.pathConfig ? TriggerLimitIntervalSec then "true" else "false"}" != "true" ]; then
      echo "错误: theme-sync path 应设置 TriggerLimitIntervalSec"
      exit 1
    fi
    if [ "${if themeSyncPath.pathConfig ? TriggerLimitBurst then "true" else "false"}" != "true" ]; then
      echo "错误: theme-sync path 应设置 TriggerLimitBurst"
      exit 1
    fi
    if [ "${toString (themeSyncPath.pathConfig.TriggerLimitBurst or "0")}" -lt 2 ]; then
      echo "错误: theme-sync path TriggerLimitBurst 应允许快速切换"
      exit 1
    fi
    if [ "${themeSyncPath.pathConfig.Unit or ""}" != "theme-sync.service" ]; then
      echo "错误: theme-sync path Unit 应为 theme-sync.service"
      exit 1
    fi
    if grep -q 'theme-sync-apply.*bin/theme-sync-apply' "${themeHookFile}" 2>/dev/null; then
      echo "错误: theme-switch.sh 不应同步调用 theme-sync-apply（仅允许 systemctl --no-block）"
      exit 1
    fi
    echo "[${name}] systemd 单元验证通过！"

    # ── 7. dconf 服务验证（强制 true） ──────────────────────────
    if [ "${if cfg.programs.dconf.enable then "true" else "false"}" != "true" ]; then
      echo "错误: programs.dconf.enable 应为 true（已改为 mkForce，不允许覆盖）"
      exit 1
    fi
    if [ "${if hasGsettingsSchemasPkg then "true" else "false"}" != "true" ]; then
      echo "错误: systemPackages 应包含 gsettings-desktop-schemas (当前: ${systemPackagesNames})"
      exit 1
    fi
    echo "[${name}] dconf 验证通过！"

    # ── 7b. 回归门：portal/hook/dconf（缺一即失败） ─────────────
    echo "[${name}] 验证主题回归门..."
    # hookPackages 已移除
    if [ "${if hasHookPackagesOpt then "true" else "false"}" = "true" ]; then
      echo "错误: desktop.theme.hookPackages 应已删除（请改用 hookExtraPackages）"
      exit 1
    fi
    # hookBase 含 dconf/glib
    if ! echo "${hookBaseNames}" | grep -q "dconf"; then
      echo "错误: hookBasePackages 应含 dconf (实际: ${hookBaseNames})"
      exit 1
    fi
    if ! echo "${hookBaseNames}" | grep -q "glib\|gsettings"; then
      echo "错误: hookBasePackages 应含 glib/gsettings-desktop-schemas (实际: ${hookBaseNames})"
      exit 1
    fi
    # hook 绝对路径 + 无静默掩盖
    grep -q "DCONF_BIN=" "${themeHookFile}" || { echo "错误: theme-switch.sh 未含 DCONF_BIN 绝对路径"; exit 1; }
    grep -q "GSETTINGS_BIN=" "${themeHookFile}" || { echo "错误: theme-switch.sh 未含 GSETTINGS_BIN 绝对路径"; exit 1; }
    if grep -q 'dconf write .*2>/dev/null || true' "${themeHookFile}"; then
      echo "错误: theme-switch.sh 仍含 dconf 静默掩盖 2>/dev/null || true"
      exit 1
    fi
    if grep -q 'gsettings set .*2>/dev/null || true' "${themeHookFile}"; then
      echo "错误: theme-switch.sh 仍含 gsettings 静默掩盖"
      exit 1
    fi
    if grep -q '2>/dev/null || true' "${themeHookFile}"; then
      echo "错误: theme-switch.sh 仍含 2>/dev/null || true 掩盖（fail-loud 要求删除）"
      exit 1
    fi
    # portal：common 不含 Settings/FileChooser，niri.Settings == backends
    if [ "${if commonHasSettings then "true" else "false"}" = "true" ]; then
      echo "错误: xdg.portal.config.common 不应含 Settings（niri 不读 common）"
      exit 1
    fi
    if [ "${if commonHasFileChooser then "true" else "false"}" = "true" ]; then
      echo "错误: xdg.portal.config.common 不应含 FileChooser（已移交 niri 聚合器）"
      exit 1
    fi
    if [ "${if xdgPortalStartupOK then "true" else "false"}" != "true" ]; then
      echo "错误: Niri 图形会话应预启动 xdg-desktop-portal 并传入会话桌面环境"
      exit 1
    fi
    ${lib.optionalString (cfg.desktop.theme.portal.enable or false) ''
      if [ "${niriSettingsStr}" != "${themePortalBackendsStr}" ]; then
        echo "错误: xdg.portal.config.niri.Settings (${niriSettingsStr}) 与 desktop.theme.portal.settingsBackends (${themePortalBackendsStr}) 不一致"
        exit 1
      fi
      if ! echo "${niriSettingsStr}" | grep -q "darkman"; then
        echo "错误: niri.Settings 应含 darkman (实际: ${niriSettingsStr})"
        exit 1
      fi
    ''}
    # hookExtra 非空（当 niri/waybar/swaync 启用时）
    if [ "${toString hookExtraLen}" = "0" ]; then
      echo "警告: hookExtraPackages 为空（若 niri/waybar/swaync 启用则应非空，实际: ${hookExtraNames}）"
    else
      echo "[${name}] hookExtraPackages: ${hookExtraNames}"
    fi
    # UseIn overlay 生效
    if [ "${if hasUseinNiri then "true" else "false"}" != "true" ]; then
      echo "错误: modules/portal/niri-usein.nix 缺失或未含 niri UseIn 补丁"
      exit 1
    fi
    echo "[${name}] 主题回归门验证通过！"

    # ── 8. Home Manager 集成验证（若启用） ─────────────────────────────
    ${lib.optionalString (cfg.homeManager.enable or false) ''
      echo "[${name}] 验证 Home Manager 集成..."
      if [ "${toString hmEnabledSharedModulesLen}" = "0" ]; then
        echo "错误: homeManager.enable=true 时 sharedModules 应非空"
        exit 1
      fi
      echo "[${name}] Home Manager 集成验证通过！(sharedModules 数量: ${toString hmEnabledSharedModulesLen})"
    ''}

    echo "[${name}] 全局主题模块静态配置验证全部通过！"
  '' else ''
    echo "[${name}] 主题模块已禁用，跳过主题启用状态检查..."
    # 禁用时应无主题相关产物
    if [ "${if disabledHasDarkmanService then "true" else "false"}" = "true" ] || [ "${if disabledHasThemeSyncService then "true" else "false"}" = "true" ]; then
      echo "注意: 禁用状态下仍检测到服务（由主配置变体验证覆盖）"
    fi
  ''}

  # ── 9. 主题模块覆盖测试：多变体深度验证（与 host 主配置无关，独立覆盖分支） ──
  echo "[${name}] 正在执行主题模块覆盖测试 (多变体验证)..."

  # 9.1 深色模式变体：ExecStartPost 应为 darkman set dark
  if [ "${if hasDarkExecPost then "true" else "false"}" != "true" ]; then
    echo "错误: [覆盖] dark 模式变体缺失 ExecStartPost"
    exit 1
  fi
  if ! echo ${escape darkExecPostVal} | grep -q "darkman set dark"; then
    echo "错误: [覆盖] dark 变体 ExecStartPost 未包含 'darkman set dark' (实际: ${darkExecPostVal})"
    exit 1
  fi
  echo "[${name}] [覆盖] dark 模式 ExecStartPost 验证通过！"

  # 9.2 浅色模式变体
  if [ "${if hasLightExecPost then "true" else "false"}" != "true" ]; then
    echo "错误: [覆盖] light 模式变体缺失 ExecStartPost"
    exit 1
  fi
  if ! echo ${escape lightExecPostVal} | grep -q "darkman set light"; then
    echo "错误: [覆盖] light 变体 ExecStartPost 未包含 'darkman set light'"
    exit 1
  fi
  echo "[${name}] [覆盖] light 模式 ExecStartPost 验证通过！"

  # 9.3 自动模式已在主配置中验证（无 ExecStartPost），此处额外确认默认 host 为 auto 时无该字段
  if [ "${themeMode}" = "auto" ]; then
    if [ "${if darkmanService != null && darkmanService.serviceConfig ? ExecStartPost then "true" else "false"}" = "true" ]; then
      echo "错误: [覆盖] auto 模式不应有 ExecStartPost"
      exit 1
    fi
    echo "[${name}] [覆盖] auto 模式无 ExecStartPost 验证通过！"
  fi

  # 9.4 Geoclue 变体：darkman 配置应包含 usegeoclue:true 与自定义经纬度
  echo "[${name}] [覆盖] 验证 Geoclue 变体 darkman 配置..."
  if ! echo ${escape geoclueConfigText} | grep -q "usegeoclue: true"; then
    echo "错误: [覆盖] Geoclue 变体 usegeoclue 应为 true"
    echo "实际内容: ${geoclueConfigText}"
    exit 1
  fi
  if ! echo ${escape geoclueConfigText} | grep -q "lat: 39.9042"; then
    echo "错误: [覆盖] Geoclue 变体 lat 应为 39.9042"
    exit 1
  fi
  if ! echo ${escape geoclueConfigText} | grep -q "lng: 116.4074"; then
    echo "错误: [覆盖] Geoclue 变体 lng 应为 116.4074"
    exit 1
  fi
  echo "[${name}] [覆盖] Geoclue 变体验证通过！"

  # 9.5 全自定义变体：hook 内联值与壁纸/extraHook/niri/布局深度校验
  echo "[${name}] [覆盖] 验证全自定义变体..."
  test -f "${customHookFile}" || { echo "错误: [覆盖] 自定义变体 hook 不存在"; exit 1; }
  test -x "${customHookFile}" || { echo "错误: [覆盖] 自定义变体 hook 无执行权限"; exit 1; }
  grep -q "Adwaita-dark-custom" "${customHookFile}" || { echo "错误: [覆盖] 自定义 hook 缺少 Adwaita-dark-custom"; exit 1; }
  grep -q "Adwaita-custom" "${customHookFile}" || { echo "错误: [覆盖] 自定义 hook 缺少 Adwaita-custom"; exit 1; }
  grep -q "Papirus-Dark" "${customHookFile}" || { echo "错误: [覆盖] 自定义 hook 缺少 Papirus-Dark"; exit 1; }
  grep -q "Papirus-Light" "${customHookFile}" || { echo "错误: [覆盖] 自定义 hook 缺少 Papirus-Light"; exit 1; }
  grep -q "Bibata-Modern-Classic" "${customHookFile}" || { echo "错误: [覆盖] 自定义 hook 缺少 Bibata-Modern-Classic"; exit 1; }
  grep -q "Bibata-Modern-Ice" "${customHookFile}" || { echo "错误: [覆盖] 自定义 hook 缺少 Bibata-Modern-Ice"; exit 1; }
  grep -q "#ff0000" "${customHookFile}" || { echo "错误: [覆盖] 自定义 hook 缺少 dark niri #ff0000"; exit 1; }
  grep -q "#112233" "${customHookFile}" || { echo "错误: [覆盖] 自定义 hook 缺少 light niri #112233"; exit 1; }
  grep -q "width 6" "${customHookFile}" || { echo "错误: [覆盖] 自定义 hook 缺少 width 6 (layout.focusRing.width)"; exit 1; }
  grep -q "custom-hook-executed" "${customHookFile}" || { echo "错误: [覆盖] 自定义 hook 未嵌入 extraSwitchHooks"; exit 1; }
  grep -q "awww-set" "${customHookFile}" || { echo "错误: [覆盖] 自定义 hook 在设置 wallpaper 时应包含 awww-set"; exit 1; }
  grep -q "/tmp/dark.jpg" "${customHookFile}" || { echo "错误: [覆盖] 自定义 hook 缺少 /tmp/dark.jpg 壁纸路径"; exit 1; }
  grep -q "/tmp/light.jpg" "${customHookFile}" || { echo "错误: [覆盖] 自定义 hook 缺少 /tmp/light.jpg"; exit 1; }
  if echo ${escape customDarkmanText} | grep -Eq '^(lat|lng):|^usegeoclue: true'; then
    echo "错误: 固定模式启用了太阳调度"
    exit 1
  fi
  echo "[${name}] [覆盖] 全自定义变体验证通过！"

  # 9.6 禁用变体：应无 darkman/ theme-sync 相关产物
  echo "[${name}] [覆盖] 验证禁用变体..."
  if [ "${if disabledHasDarkmanService then "true" else "false"}" = "true" ]; then
    echo "错误: [覆盖] 禁用变体不应存在 darkman service"
    exit 1
  fi
  if [ "${if disabledHasThemeSeedService then "true" else "false"}" = "true" ]; then
    echo "错误: [覆盖] 禁用变体不应存在 theme-seed service"
    exit 1
  fi
  if [ "${if disabledHasThemeSyncService then "true" else "false"}" = "true" ]; then
    echo "错误: [覆盖] 禁用变体不应存在 theme-sync service"
    exit 1
  fi
  if [ "${if disabledHasThemeSyncPath then "true" else "false"}" = "true" ]; then
    echo "错误: [覆盖] 禁用变体不应存在 theme-sync path"
    exit 1
  fi
  if [ "${if disabledHasDarkmanEtc then "true" else "false"}" = "true" ]; then
    echo "错误: [覆盖] 禁用变体不应存在 darkman etc"
    exit 1
  fi
  if [ "${if disabledHasHookEtc then "true" else "false"}" = "true" ]; then
    echo "错误: [覆盖] 禁用变体不应存在 theme-switch.sh"
    exit 1
  fi
  if [ "${if disabledHasDarkmanPkg then "true" else "false"}" = "true" ]; then
    echo "错误: [覆盖] 禁用变体 systemPackages 不应包含 darkman"
    exit 1
  fi
  echo "[${name}] [覆盖] 禁用变体验证通过！"

  # 9.7 图标禁用变体：systemPackages 不应包含 adwaita（hicolor 可能由其他模块提供，仅告警）
  echo "[${name}] [覆盖] 验证图标禁用变体..."
  if [ "${if iconsDisabledHasAdwaita then "true" else "false"}" = "true" ]; then
    echo "错误: [覆盖] icons.disable 变体 systemPackages 不应包含 adwaita-icon-theme"
    exit 1
  fi
  if [ "${if iconsDisabledHasHicolor then "true" else "false"}" = "true" ]; then
    echo "警告: [覆盖] icons.disable 变体 systemPackages 仍包含 hicolor-icon-theme（可能由其他模块提供，非主题模块直接引入）"
  fi
  echo "[${name}] [覆盖] 图标禁用变体验证通过！"

  # 9.8 HomeManager 禁用变体：sharedModules 数量应减少或为0
  echo "[${name}] [覆盖] 验证 HomeManager 禁用变体..."
  if [ "${toString hmDisabledSharedModulesLen}" != "0" ] && [ "${toString hmEnabledSharedModulesLen}" = "${toString hmDisabledSharedModulesLen}" ]; then
    echo "警告: [覆盖] HM 禁用变体 sharedModules 数量未减少（启用: ${toString hmEnabledSharedModulesLen}, 禁用: ${toString hmDisabledSharedModulesLen}），需检查模块是否正确响应 homeManager.enable"
    # 不强制失败，仅警告，因为宿主可能未启用 HM
    true
  fi
  # 若启用时有模块，禁用时应至少不增加
  if [ "${toString hmEnabledSharedModulesLen}" != "0" ]; then
    if [ "${toString hmDisabledSharedModulesLen}" -gt "${toString hmEnabledSharedModulesLen}" ]; then
      echo "错误: [覆盖] HM 禁用变体 sharedModules 数量不应大于启用变体"
      exit 1
    fi
    echo "[${name}] [覆盖] HomeManager 禁用变体验证通过！(启用:${toString hmEnabledSharedModulesLen} -> 禁用:${toString hmDisabledSharedModulesLen})"
  else
    echo "[${name}] [覆盖] HomeManager 未启用，跳过数量对比"
  fi

  echo "[${name}] 主题模块覆盖测试全部通过！"

  # ── 10. SOCKS-TUN 与 bypassProxy 静态验证 ───────────────────────────
  echo "[${name}] 验证 SOCKS-TUN 与 bypassProxy 路由策略..."
  if [ "${if socksTunEnabled then "true" else "false"}" = "true" ]; then
    if [ "${toString proxyBypassGid}" != "1992" ]; then
      echo "错误: users.groups.proxy-bypass.gid 必须为 1992 (实际: ${toString proxyBypassGid})"
      exit 1
    fi
    if [ "${if hasV2raynBwrapSecurityWrapper then "true" else "false"}" = "true" ]; then
      echo "错误: security.wrappers 不应包含失效的 v2rayn-bwrap"
      exit 1
    fi
    if ! echo ${escape nftBypassContent} | grep -q "meta skgid 1992 meta mark set 0x55 accept"; then
      echo "错误: nftables socks_tun_bypass 缺少 meta skgid 1992 规则"
      exit 1
    fi
    if ! echo ${escape nftBypassContent} | grep -q "ip daddr 127.0.0.0/8 accept"; then
      echo "错误: nftables socks_tun_bypass 缺少 loopback accept 规则"
      exit 1
    fi
    echo "[${name}] SOCKS-TUN 与 bypassProxy 静态验证通过！"
  fi

  # ── 11. 输入法与 Wayland 前端静态验证 ───────────────────────────────
  if [ "${if fcitx5Enabled then "true" else "false"}" = "true" ]; then
    echo "[${name}] 验证 Fcitx5 输入法配置与环境安全性..."
    if [ "${if hasBareFcitxPkg then "true" else "false"}" = "true" ]; then
      echo "错误: systemPackages 不应包含 bare unwrapped fcitx5，会导致在 buildEnv 中覆盖 fcitx5-with-addons 导致丢失插件"
      exit 1
    fi
    if [ "${if hasXpropPkg then "true" else "false"}" != "true" ]; then
      echo "错误: systemPackages 应包含 xprop 以支持 XWayland/XIM 诊断与检测"
      exit 1
    fi
    if [ "${if hasSetxkbmapPkg then "true" else "false"}" != "true" ]; then
      echo "错误: systemPackages 应包含 setxkbmap 以支持键盘布局诊断"
      exit 1
    fi
    if [ "${if hasHmFcitxLinkFarm then "true" else "false"}" = "true" ]; then
      echo "错误: Home Manager 不应将 ~/.config/fcitx5 链接为只读 linkFarm，会导致 Rime/状态保存报 EROFS 只读错误"
      exit 1
    fi
    if [ "${if niriHasWrappedFcitxAutostart then "true" else "false"}" != "true" ]; then
      echo "错误: Niri autostart 中 fcitx5 必须使用绝对路径指向 wrapped package (fcitx5-with-addons/bin/fcitx5)"
      exit 1
    fi
    ${if fcitx5WaylandFrontend then ''
      if [ "${if hasEnvGtkImModule then "true" else "false"}" = "true" ]; then
        echo "错误: Wayland 前端启用时，environment.sessionVariables 不应设置 GTK_IM_MODULE"
        exit 1
      fi
      if [ "${if hasHmGtkImModule then "true" else "false"}" = "true" ]; then
        echo "错误: Wayland 前端启用时，Home Manager 用户 home.sessionVariables 不应设置 GTK_IM_MODULE"
        exit 1
      fi
    '' else ""}
    echo "[${name}] Fcitx5 静态配置与集成验证通过！"
  fi

  # ── 12. 开发工具链 (Rust) 静态验证 ───────────────────────────────────
  if [ "${if rustEnabled then "true" else "false"}" = "true" ]; then
    echo "[${name}] 验证开发工具链 (desktop.toolchain.rust)..."
    if [ "${if rustHasPackage then "true" else "false"}" != "true" ]; then
      echo "错误: desktop.toolchain.rust.package 未能有效解析"
      exit 1
    fi
    if [ "${if rustInSystemPackages then "true" else "false"}" != "true" ]; then
      echo "错误: desktop.toolchain.rust.package 未被加入 environment.systemPackages"
      exit 1
    fi
    if [ "${if rustHasSrcPath then "true" else "false"}" != "true" ]; then
      echo "错误: setSrcPath 启用时 environment.sessionVariables.RUST_SRC_PATH 未设置"
      exit 1
    fi
    if [ "${if rustHasCargoBinInPath then "true" else "false"}" != "true" ]; then
      echo "错误: cargoBinInPath 启用时 environment.sessionVariables.PATH 未正确包含 Cargo bin 路径"
      exit 1
    fi
    echo "[${name}] 开发工具链 (Rust) 静态验证通过！"
  fi

  # ── 13. 壁纸模块 (desktop.wallpaper.awww) 静态验证 ─────────────────────
  if [ "${if awwwEnabled then "true" else "false"}" = "true" ]; then
    echo "[${name}] 验证 awww 壁纸管理模块与检索脚本..."
    ${if awwwWallpaperDir == null then ''
      if grep -q "Pictures/Wallpapers" "${awwwRandomScriptBin}" || grep -q "Pictures/wallpaper" "${awwwRandomScriptBin}" || grep -q "/etc/wallpapers" "${awwwRandomScriptBin}"; then
        echo "错误: awww-random 在 wallpaperDir 为空时不应包含 Pictures/Wallpapers、Pictures/wallpaper 或 /etc/wallpapers 回退路径"
        exit 1
      fi
      if grep -q "Pictures/Wallpapers" "${awwwNextScriptBin}" || grep -q "Pictures/wallpaper" "${awwwNextScriptBin}" || grep -q "/etc/wallpapers" "${awwwNextScriptBin}"; then
        echo "错误: awww-next 在 wallpaperDir 为空时不应包含 Pictures/Wallpapers、Pictures/wallpaper 或 /etc/wallpapers 回退路径"
        exit 1
      fi
      if grep -q "Pictures/Wallpapers" "${awwwSwitchScriptBin}" || grep -q "Pictures/wallpaper" "${awwwSwitchScriptBin}" || grep -q "/etc/wallpapers" "${awwwSwitchScriptBin}"; then
        echo "错误: awww-switch 在 wallpaperDir 为空时不应包含 Pictures/Wallpapers、Pictures/wallpaper 或 /etc/wallpapers 回退路径"
        exit 1
      fi
    '' else ''
      grep -q "${toString awwwWallpaperDir}" "${awwwRandomScriptBin}" || {
        echo "错误: awww-random 未包含配置的 wallpaperDir (${toString awwwWallpaperDir})"
        exit 1
      }
      if grep -q "Pictures/Wallpapers" "${awwwRandomScriptBin}" || grep -q "Pictures/wallpaper" "${awwwRandomScriptBin}" || grep -q "/etc/wallpapers" "${awwwRandomScriptBin}"; then
        echo "错误: awww-random 不应包含未显式配置的默认回退路径"
        exit 1
      fi
    ''}
    echo "[${name}] awww 壁纸模块静态验证通过！"
  fi

  ${if fuzzelEnabled then ''
    echo "[${name}] 正在验证 Fuzzel 启动器配置..."
    test -s "${fuzzelConfigFile}" || {
      echo "错误: Fuzzel 配置文件为空或不存在！"
      exit 1
    }
    grep -q "terminal=${cfg.desktop.launcher.fuzzel.terminal}" "${fuzzelConfigFile}" || {
      echo "错误: Fuzzel 配置文件缺少正确的 terminal 项"
      exit 1
    }
    grep -q "match-mode=fzf" "${fuzzelConfigFile}" || {
      echo "错误: Fuzzel 配置文件缺少 match-mode=fzf"
      exit 1
    }
    grep -q "^background=" "${fuzzelConfigFile}" || {
      echo "错误: Fuzzel 配置文件缺少 background 颜色配置"
      exit 1
    }
    ${if (cfg.desktop.launcher.fuzzel.wrappers.powerMenu.enable or false) then ''
      if [ "${if hasFuzzelPowerPkg then "true" else "false"}" != "true" ]; then
        echo "错误: fuzzel.wrappers.powerMenu 启用时 systemPackages 缺少 fuzzel-power"
        exit 1
      fi
    '' else ""}
    ${if (cfg.desktop.launcher.fuzzel.wrappers.windowSwitch.enable or false) then ''
      if [ "${if hasFuzzelNiriPkg then "true" else "false"}" != "true" ]; then
        echo "错误: fuzzel.wrappers.windowSwitch 启用时 systemPackages 缺少 fuzzel-niri"
        exit 1
      fi
    '' else ""}
    ${if (cfg.desktop.launcher.fuzzel.wrappers.dmenuWrapper.enable or false) then ''
      if [ "${if hasFuzzelDmenuPkg then "true" else "false"}" != "true" ]; then
        echo "错误: fuzzel.wrappers.dmenuWrapper 启用时 systemPackages 缺少 fuzzel-dmenu"
        exit 1
      fi
    '' else ""}
    echo "[${name}] Fuzzel 启动器静态验证通过！"
  '' else ""}

  ${if cliphistEnabled then ''
    echo "[${name}] 正在验证 Cliphist 剪贴板管理配置..."
    if [ "${if cfg.systemd.user.services ? cliphist then "true" else "false"}" != "true" ]; then
      echo "错误: Cliphist 启用时 systemd.user.services.cliphist 服务未定义"
      exit 1
    fi
    if [ "${if cfg.desktop.clipboard.cliphist.storage.images.enable then (if cfg.systemd.user.services ? cliphist-images then "true" else "false") else "true"}" != "true" ]; then
      echo "错误: Cliphist storage.images.enable 启用时 systemd.user.services.cliphist-images 服务未定义"
      exit 1
    fi
    if echo "${cfg.systemd.user.services.cliphist.serviceConfig.ExecStart or ""}" | grep -q -- "-max-store-size"; then
      echo "错误: Cliphist ExecStart 包含上游无效的 -max-store-size 参数"
      exit 1
    fi
    if [ "${if hasCliphistPickPkg then "true" else "false"}" != "true" ]; then
      echo "错误: Cliphist 启用时 systemPackages 缺少 cliphist-pick"
      exit 1
    fi
    if [ "${if hasCliphistDeletePkg then "true" else "false"}" != "true" ]; then
      echo "错误: Cliphist 启用时 systemPackages 缺少 cliphist-delete"
      exit 1
    fi
    if [ "${if hasCliphistWipePkg then "true" else "false"}" != "true" ]; then
      echo "错误: Cliphist 启用时 systemPackages 缺少 cliphist-wipe"
      exit 1
    fi
    if [ "${if hasCliphistManagePkg then "true" else "false"}" != "true" ]; then
      echo "错误: Cliphist 启用时 systemPackages 缺少 cliphist-manage"
      exit 1
    fi
    echo "[${name}] Cliphist 剪贴板管理静态验证通过！"
  '' else ""}

  ${if termChooserEnabled then ''
    echo "[${name}] 验证 termfilechooser-rs hybrid backend 配置..."
    test -s "${termChooserPortalConfig}" || {
      echo "错误: termfilechooser managed registry 缺失或为空"
      exit 1
    }
    test ! -x "${termChooserCfg.package}/bin/managed-filechooser-dispatcher" || {
      echo "错误: production package still installs the legacy managed argv dispatcher"
      exit 1
    }
    if [ "${if termChooserService != null then "true" else "false"}" != "true" ]; then
      echo "错误: termfilechooser-rs systemd user service 未定义"
      exit 1
    fi
    if [ "${termChooserService.serviceConfig.Type or ""}" != "dbus" ]; then
      echo "错误: termfilechooser-rs service Type 应为 dbus"
      exit 1
    fi
    if [ "${termChooserService.serviceConfig.BusName or ""}" != "org.freedesktop.impl.portal.desktop.termfilechooser_rs" ]; then
      echo "错误: termfilechooser-rs D-Bus name 不正确"
      exit 1
    fi
    if [ "${if lib.hasInfix "termfilechooser-daemon" (termChooserService.serviceConfig.ExecStart or "") then "true" else "false"}" != "true" ]; then
      echo "错误: termfilechooser-rs service ExecStart 未调用 daemon"
      exit 1
    fi
    if [ "${if termChooserHmConfig != null then "true" else "false"}" != "true" ]; then
      echo "错误: Home Manager 未生成 termfilechooser-rs/config.toml"
      exit 1
    fi
    test -s "${termChooserHmConfig}" || {
      echo "错误: Home Manager termfilechooser-rs TOML 配置缺失或为空"
      exit 1
    }
    "${termChooserCfg.package}/bin/termfilechooser-daemon" --check-config "${termChooserHmConfig}"
    PATH="${pkgs.dbus}/bin:${pkgs.systemd}/bin:$PATH" \
      dbus-run-session --config-file=${pkgs.dbus}/share/dbus-1/session.conf -- \
      bash ${./termfilechooser-routing.sh} ${termChooserCfg.package} \
      ${../modules/portal/termfilechooser/daemon/src/pipeline/registry.json}
    if [ "${if termChooserCfg.setAsDefaultFileChooser && niriEnabled then (if niriFileChooserVal == "termfilechooser-rs" then "true" else "false") else "true"}" != "true" ]; then
      echo "错误: Niri FileChooser backend 未切换为 termfilechooser-rs"
      exit 1
    fi
    echo "[${name}] termfilechooser-rs hybrid backend 配置通过！"
  '' else ""}

  # ── 14. 跨用户存储路径模块 (desktop.storage) 静态验证 ─────────────────────
  if [ "${if storageEnabled then "true" else "false"}" = "true" ]; then
    echo "[${name}] 正在验证跨用户存储路径管理 (desktop.storage)..."
    if [ "${if storageHasData then "true" else "false"}" != "true" ]; then
      echo "错误: desktop.storage 启用时 paths 中未配置 /data"
      exit 1
    fi
    if [ "${storageDataMode}" != "2775" ] && [ "${storageDataMode}" != "0775" ]; then
      echo "错误: /data 存储模式应为 2775 或 0775 (实际: ${storageDataMode})"
      exit 1
    fi
    if [ "${storageDataGroup}" != "users" ]; then
      echo "错误: /data 存储组应为 users (实际: ${storageDataGroup})"
      exit 1
    fi
    if [ "${if hasStorageTmpfilesData then "true" else "false"}" != "true" ]; then
      echo "错误: systemd.tmpfiles.rules 中缺少 /data 的创建规则"
      exit 1
    fi
    echo "[${name}] 跨用户存储路径管理 (desktop.storage) 静态验证通过！"
  fi

  # ── 15. 回收站模块 (desktop.trash.rip2) 静态验证 ─────────────────────
  if [ "${if trashRip2Enabled then "true" else "false"}" = "true" ]; then
    echo "[${name}] 正在验证回收站模块 (desktop.trash.rip2)..."
    if [ "${if hasRipPkg then "true" else "false"}" != "true" ]; then
      echo "错误: desktop.trash.rip2 启用时 environment.systemPackages 应包含 rip2"
      exit 1
    fi
    if [ "${if hasRmAlias then "true" else "false"}" != "true" ]; then
      echo "错误: desktop.trash.rip2 启用且 enableAliases=true 时 environment.shellAliases 应包含 rm=rip 别名"
      exit 1
    fi
    echo "[${name}] 回收站模块 (desktop.trash.rip2) 静态验证通过！"
  fi

  # ── 16. 视频播放器模块 (desktop.videoPlayer.mpv) 静态验证 ─────────────────────
  if [ "${if videoPlayerMpvEnabled then "true" else "false"}" = "true" ]; then
    echo "[${name}] 正在验证视频播放器模块 (desktop.videoPlayer.mpv)..."
    if [ "${if hasMpvPkg then "true" else "false"}" != "true" ]; then
      echo "错误: desktop.videoPlayer.mpv 启用时 environment.systemPackages 应包含 mpv"
      exit 1
    fi
    if [ "${if (yaziVideoPlayer == "mpv") then "true" else "false"}" != "true" ]; then
      echo "错误: desktop.videoPlayer.mpv 启用时 Yazi 应手动绑定 videoPlayer 为 mpv"
      exit 1
    fi
    echo "[${name}] 视频播放器模块 (desktop.videoPlayer.mpv) 静态验证通过！"
  fi

  # ── 17. 录屏软件模块 (desktop.screenRecorder.obs) 静态验证 ─────────────────────
  if [ "${if screenRecorderObsEnabled then "true" else "false"}" = "true" ]; then
    echo "[${name}] 正在验证录屏软件模块 (desktop.screenRecorder.obs)..."
    if [ "${if hasObsPkg then "true" else "false"}" != "true" ]; then
      echo "错误: desktop.screenRecorder.obs 启用时 environment.systemPackages 应包含 obs-studio"
      exit 1
    fi
    if [ "${toString obsPluginsCount}" -le "0" ]; then
      echo "错误: desktop.screenRecorder.obs 默认应包含扩展插件"
      exit 1
    fi
    echo "[${name}] 录屏软件模块 (desktop.screenRecorder.obs) 静态验证通过！"
  fi

  # ── 18. 截屏软件模块 (desktop.screenshot.satty) 静态验证 ─────────────────────
  if [ "${if screenshotSattyEnabled then "true" else "false"}" = "true" ]; then
    echo "[${name}] 正在验证截屏软件模块 (desktop.screenshot.satty)..."
    if [ "${if hasSattyPkg then "true" else "false"}" != "true" ]; then
      echo "错误: desktop.screenshot.satty 启用时 environment.systemPackages 应包含 satty"
      exit 1
    fi
    if [ "${if hasSattyScreenshotPkg then "true" else "false"}" != "true" ]; then
      echo "错误: desktop.screenshot.satty 启用时 environment.systemPackages 应包含 satty-screenshot 包装脚本"
      exit 1
    fi
    if [ ! -f "${sattyConfigFile}" ]; then
      echo "错误: desktop.screenshot.satty 启用时应生成有效的 /etc/xdg/satty/config.toml"
      exit 1
    fi
    echo "[${name}] 正在校验 Satty 配置文件 TOML 语法结构..."
    python3 -c "import tomllib; tomllib.load(open('${sattyConfigFile}', 'rb'))"
    if [ "${if niriEnabled then "true" else "false"}" = "true" ]; then
      if [ "${if (cfg.desktop.windowManager.niri.screenshot.enable or false) then "true" else "false"}" != "true" ]; then
        echo "错误: 当 Niri 与 Satty 同时启用时，Niri screenshot 联动应默认激活"
        exit 1
      fi
    fi
    echo "[${name}] 截屏软件模块 (desktop.screenshot.satty) 静态验证通过！"
  fi

  # ── 19. 沙箱隔离与系统安全性静态验证 ─────────────────────────────────
  test "${lib.boolToString proxyPolicyOK}" = true
  test "${lib.boolToString firefoxStartServicesOK}" = true
  test "${lib.boolToString (chatgptPlans.app.run.permissions ? tun && chatgptPlans.app.run.permissions ? kvm && chatgptPlans.app.run.permissions ? cgroup && chatgptPlans.shell.run.permissions == chatgptPlans.app.run.permissions)}" = true
  echo "[${name}] 沙箱隔离与系统安全性静态验证通过！"

  echo "静态检查通过！"
  touch $out
''
