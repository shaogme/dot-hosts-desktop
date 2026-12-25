{ config, lib, ... }:

let
  dataRoot = "/data";
  dataDirectories = [
    "coding"
    "work"
    "games"
    "wines"
    "files"
    "downloads"
    "downloads/firefox"
    "downloads/firefox-developer-edition"
    "downloads/microsoft-edge"
    "downloads/microsoft-edge-dev"
    "downloads/telegram-desktop"
    "downloads/qq"
    "downloads/wechat"
    "downloads/wine"
  ];
  dataSource = relative: {
    root = "data";
    inherit relative;
  };
  codingGrant = {
    purpose = "project";
    mode = "rw";
    share = "coding-workspaces";
    source = dataSource "coding";
    reason = "编辑开发仓库";
  };
  sharedFilesGrant = {
    purpose = "shared";
    mode = "ro";
    share = "outgoing-files";
    source = dataSource "files";
    reason = "读取待上传或发送的共享文件";
  };
  workGrant = {
    purpose = "work";
    mode = "rw";
    source = dataSource "work";
    reason = "编辑办公文档";
  };
  steamGamesGrant = {
    purpose = "library";
    mode = "rw";
    share = "games-library";
    source = dataSource "games";
    reason = "Steam 导入额外游戏库";
  };
  wineGamesGrant = {
    purpose = "games";
    mode = "rw";
    share = "games-library";
    source = dataSource "games";
    reason = "Wine 运行共享游戏目录中的游戏";
  };
  wineFilesGrant = {
    purpose = "games";
    mode = "rw";
    source = dataSource "wines";
    reason = "Wine 启动和运行游戏";
  };
  downloadGrant = app: {
    purpose = "download";
    mode = "rw";
    target.home = "Downloads";
    source = dataSource "downloads/${app}";
    reason = "将下载保存到独立的数据目录";
  };
  downloadAndSharedGrants = app: {
    downloads = downloadGrant app;
    shared = sharedFilesGrant;
  };

  graphics = enabled: lib.mkIf enabled (lib.mkDefault "render");
  systemFonts = enabled: lib.mkIf enabled (lib.mkDefault "system");
  fileManagerDefault = enabled: lib.mkIf enabled (lib.mkDefault "yazi");
  appEnabled =
    name: aliases:
    (config.desktop.apps.${name}.enable or false)
    || lib.any (alias: config.desktop.apps.${alias}.enable or false) aliases;

  appEntryDefaults = enabled: appEntries: {
    entries.app = {
      xdgOpen = lib.mkIf enabled (lib.mkDefault "host");
      fileChooser = lib.mkIf enabled (lib.mkDefault "desktop");
      portal = lib.mkIf enabled (lib.mkDefault "desktop");
      fileManager = fileManagerDefault enabled;
      graphics = graphics enabled;
      fonts = systemFonts enabled;
    } // lib.optionalAttrs enabled appEntries;
  };

  defaultApp =
    enabled: appEntries:
    (appEntryDefaults enabled appEntries)
    // {
      enable = lib.mkDefault true;
    };

  proxyApp = name:
    defaultApp config.desktop.apps.${name}.enable {
      tray = lib.mkDefault "status-notifier";
      route = lib.mkIf config.services.socks-tun.enable (lib.mkDefault "bypass");
      # The document portal's FUSE mount checks the real, effective and saved GID.
      # sg changes those credentials for the entire application, not just its sockets.
      fileChooser = lib.mkDefault (
        if config.desktop.apps.${name}.entries.app.route == "bypass" then null else "desktop"
      );
    };

  notificationImeApp =
    enabled: extraEntries:
    defaultApp enabled (
      {
        notifications = lib.mkDefault "notify";
        inputMethod = lib.mkDefault "fcitx";
      }
      // extraEntries
    );

  notificationWaylandImeApp =
    enabled: extraEntries:
    defaultApp enabled (
      {
        notifications = lib.mkDefault "notify";
        inputMethod = lib.mkDefault "wayland-text-v3";
      }
      // extraEntries
    );

  inputMethodApp =
    enabled: extraEntries:
    defaultApp enabled (
      {
        inputMethod = lib.mkDefault "fcitx";
      }
      // extraEntries
    );

in
{
  desktop.fileChooser.backend = lib.mkDefault "yazi";

  # Host logs stay outside the sandbox and are not an application permission.
  desktop.appPolicy.logging.maxBytes = lib.mkDefault (16 * 1024 * 1024);
  desktop.appPolicy.logging.level = lib.mkDefault "info";
  desktop.appPolicy.logging.format = lib.mkDefault "json";
  desktop.appPolicy.roots.data = lib.mkDefault dataRoot;

  desktop.storage.paths = lib.genAttrs (map (relative: "${dataRoot}/${relative}") dataDirectories) (
    _: { }
  );

  desktop.apps = {
    clash-verge = proxyApp "clash-verge";
    v2rayn = proxyApp "v2rayn";

    firefox-developer-edition = notificationWaylandImeApp (appEnabled "firefox-developer-edition" [
      "firefox-devedition"
    ]) { grants = downloadAndSharedGrants "firefox-developer-edition"; };
    wechat =
      notificationImeApp
        (appEnabled "wechat" [
          "wechat-universal"
          "weixin"
        ])
        {
          tray = lib.mkDefault "status-notifier";
          inputMethod = lib.mkDefault "wayland-text-v3";
          grants = downloadAndSharedGrants "wechat";
        };
    qq = notificationWaylandImeApp (appEnabled "qq" [ "linuxqq" ]) {
      tray = lib.mkDefault "status-notifier";
      grants = downloadAndSharedGrants "qq";
    };
    vscode-insiders = inputMethodApp (appEnabled "vscode-insiders" [
      "code-insiders"
      "vscode-insider"
      "code-insider"
    ]) { grants.coding = codingGrant; };
    microsoft-edge = notificationImeApp (appEnabled "microsoft-edge" [
      "edge"
      "microsoft-edge-stable"
    ]) { grants = downloadAndSharedGrants "microsoft-edge"; };
    wine =
      defaultApp
        (appEnabled "wine" [
          "wine-sandboxed"
          "wine-box"
        ])
        {
          grants = {
            Downloads = downloadGrant "wine";
            Games = wineGamesGrant;
            Wines = wineFilesGrant;
          };
        };
    telegram-desktop = notificationImeApp (appEnabled "telegram-desktop" [ "telegram" ]) {
      tray = lib.mkDefault "status-notifier";
      inputMethod = lib.mkDefault "wayland-text-v3";
      grants = downloadAndSharedGrants "telegram-desktop";
    };
    peazip = defaultApp (appEnabled "peazip" [ "PeaZip" ]) { };

    # Steam 和 ChatGPT 主入口已在各自策略中要求 graphics = "render"。
    steam = {
      enable = lib.mkDefault true;
      entries = {
        app = {
          xdgOpen = lib.mkIf config.desktop.apps.steam.enable (lib.mkDefault "host");
          fileChooser = lib.mkIf config.desktop.apps.steam.enable (lib.mkDefault "desktop");
          portal = lib.mkIf config.desktop.apps.steam.enable (lib.mkDefault "desktop");
          fileManager = fileManagerDefault config.desktop.apps.steam.enable;
          tray = lib.mkDefault "status-notifier";
          fonts = systemFonts config.desktop.apps.steam.enable;
          grants = lib.mkIf config.desktop.apps.steam.enable {
            library = steamGamesGrant;
          };
        };
        steam-run = {
          fileChooser = lib.mkIf config.desktop.apps."steam-run".enable (lib.mkDefault "desktop");
          fileManager = fileManagerDefault config.desktop.apps."steam-run".enable;
          fonts = systemFonts config.desktop.apps."steam-run".enable;
        };
      };
    };
    chatgpt = {
      enable = lib.mkDefault true;
      entries = {
        app = {
          xdgOpen = lib.mkIf config.desktop.apps.chatgpt.enable (lib.mkDefault "host");
          fileChooser = lib.mkIf config.desktop.apps.chatgpt.enable (lib.mkDefault "desktop");
          portal = lib.mkIf config.desktop.apps.chatgpt.enable (lib.mkDefault "desktop");
          fileManager = fileManagerDefault config.desktop.apps.chatgpt.enable;
          notifications = lib.mkDefault "notify";
          tray = lib.mkDefault "status-notifier";
          inputMethod = lib.mkDefault "fcitx";
          fonts = systemFonts config.desktop.apps.chatgpt.enable;
          grants = lib.mkIf config.desktop.apps.chatgpt.enable {
            coding = codingGrant;
            shared = sharedFilesGrant;
          };
        };
        shell = {
          fileChooser = lib.mkIf config.desktop.apps.chatgpt.enable (lib.mkDefault "desktop");
          fileManager = fileManagerDefault config.desktop.apps.chatgpt.enable;
          grants = lib.mkIf config.desktop.apps.chatgpt.enable {
            coding = codingGrant;
            shared = sharedFilesGrant;
          };
        };
        container.enable = lib.mkDefault true;
        vm.enable = lib.mkDefault true;
        container.fileManager = fileManagerDefault (config.desktop.apps.chatgpt.entries.container.enable == true);
        vm.fileManager = fileManagerDefault (config.desktop.apps.chatgpt.entries.vm.enable == true);
      };
    };

    # 这些应用由主机配置启用；这里只为已启用的入口补上常用权限默认值。
    onlyoffice =
      appEntryDefaults
        (appEnabled "onlyoffice" [
          "onlyoffice-desktopeditors"
          "desktopeditors"
        ])
        {
          # ONLYOFFICE 文档区使用 CEF；通过 GTK XIM 和 Fcitx5 的 XIM 前端接入输入法。
          inputMethod = lib.mkDefault "fcitx-xim";
          grants.work = workGrant;
        };
    firefox = appEntryDefaults config.desktop.apps.firefox.enable {
      notifications = lib.mkDefault "notify";
      inputMethod = lib.mkDefault "fcitx";
      grants = downloadAndSharedGrants "firefox";
    };
    microsoft-edge-dev = appEntryDefaults (appEnabled "microsoft-edge-dev" [ "edge-dev" ]) {
      notifications = lib.mkDefault "notify";
      inputMethod = lib.mkDefault "fcitx";
      grants = downloadAndSharedGrants "microsoft-edge-dev";
    };
    vscode = appEntryDefaults (appEnabled "vscode" [ "code" ]) {
      inputMethod = lib.mkDefault "fcitx";
      grants.coding = codingGrant;
    };
  };

  # Only assign defaults for unique application protocols. Browser defaults
  # remain a host preference because several browsers can be installed.
  xdg.mime.defaultApplications = {
    "x-scheme-handler/codex" = lib.mkIf config.desktop.apps.chatgpt.enable (
      lib.mkDefault [ "chatgpt.desktop" ]
    );
    "x-scheme-handler/steam" = lib.mkIf config.desktop.apps.steam.enable (
      lib.mkDefault [ "steam.desktop" ]
    );
    "x-scheme-handler/steamlink" = lib.mkIf config.desktop.apps.steam.enable (
      lib.mkDefault [ "steam.desktop" ]
    );
    "x-scheme-handler/tg" = lib.mkIf (appEnabled "telegram-desktop" [ "telegram" ]) (
      lib.mkDefault [ "telegram-desktop.desktop" ]
    );
  };
}
