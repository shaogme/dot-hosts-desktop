{ config, lib, ... }:

let
  graphics = enabled: lib.mkIf enabled (lib.mkDefault "render");
  systemFonts = enabled: lib.mkIf enabled (lib.mkDefault "system");
  appEnabled = name: aliases:
    (config.desktop.apps.${name}.enable or false)
    || lib.any (alias: config.desktop.apps.${alias}.enable or false) aliases;

  appEntryDefaults = enabled: appEntries: {
    entries.app = (lib.optionalAttrs enabled appEntries) // {
      graphics = graphics enabled;
      fonts = systemFonts enabled;
    };
  };

  defaultApp = enabled: appEntries: (appEntryDefaults enabled appEntries) // {
    enable = lib.mkDefault true;
  };

  notificationImeApp = enabled: defaultApp enabled {
    notifications = lib.mkDefault "notify";
    inputMethod = lib.mkDefault "fcitx";
  };

  inputMethodApp = enabled: defaultApp enabled {
    inputMethod = lib.mkDefault "fcitx";
  };

in
{
  desktop.apps = {
    clash-verge = defaultApp config.desktop.apps.clash-verge.enable {
      route = lib.mkIf config.services.socks-tun.enable (lib.mkDefault "bypass");
    };

    v2rayn = defaultApp config.desktop.apps.v2rayn.enable {
      route = lib.mkIf config.services.socks-tun.enable (lib.mkDefault "bypass");
    };

    firefox-developer-edition = notificationImeApp (appEnabled "firefox-developer-edition" [ "firefox-devedition" ]);
    wechat = notificationImeApp (appEnabled "wechat" [ "wechat-universal" "weixin" ]);
    qq = notificationImeApp (appEnabled "qq" [ "linuxqq" ]);
    vscode-insiders = inputMethodApp (appEnabled "vscode-insiders" [ "code-insiders" "vscode-insider" "code-insider" ]);
    microsoft-edge = notificationImeApp (appEnabled "microsoft-edge" [ "edge" "microsoft-edge-stable" ]);
    wine = defaultApp (appEnabled "wine" [ "wine-sandboxed" "wine-box" ]) { };
    telegram-desktop = notificationImeApp (appEnabled "telegram-desktop" [ "telegram" ]);
    peazip = defaultApp (appEnabled "peazip" [ "PeaZip" ]) { };

    # Steam 和 ChatGPT 主入口已在各自策略中要求 graphics = "render"。
    steam = {
      enable = lib.mkDefault true;
      entries = {
        app.fonts = systemFonts config.desktop.apps.steam.enable;
        steam-run.fonts = systemFonts config.desktop.apps."steam-run".enable;
      };
    };
    chatgpt = {
      enable = lib.mkDefault true;
      entries = {
        app = {
          notifications = lib.mkDefault "notify";
          inputMethod = lib.mkDefault "fcitx";
          fonts = systemFonts config.desktop.apps.chatgpt.enable;
        };
        container.enable = lib.mkDefault true;
        vm.enable = lib.mkDefault true;
      };
    };

    # 这些应用由主机配置启用；这里只为已启用的入口补上常用权限默认值。
    onlyoffice = appEntryDefaults (appEnabled "onlyoffice" [ "onlyoffice-desktopeditors" "desktopeditors" ]) {
      # ONLYOFFICE 文档区使用 CEF；通过 GTK XIM 和 Fcitx5 的 XIM 前端接入输入法。
      inputMethod = lib.mkDefault "fcitx-xim";
    };
    firefox = appEntryDefaults config.desktop.apps.firefox.enable {
      notifications = lib.mkDefault "notify";
      inputMethod = lib.mkDefault "fcitx";
    };
    microsoft-edge-dev = appEntryDefaults (appEnabled "microsoft-edge-dev" [ "edge-dev" ]) {
      notifications = lib.mkDefault "notify";
      inputMethod = lib.mkDefault "fcitx";
    };
    vscode = appEntryDefaults (appEnabled "vscode" [ "code" ]) {
      inputMethod = lib.mkDefault "fcitx";
    };
  };
}
