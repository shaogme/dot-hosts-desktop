{ config, lib, ... }:

let
  graphics = enabled: lib.mkIf enabled (lib.mkDefault "render");

  appEntryDefaults = enabled: appEntries: {
    entries.app = (lib.optionalAttrs enabled appEntries) // {
      graphics = graphics enabled;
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

    firefox-developer-edition = notificationImeApp config.desktop.apps.firefox-developer-edition.enable;
    wechat = notificationImeApp config.desktop.apps.wechat.enable;
    qq = notificationImeApp config.desktop.apps.qq.enable;
    vscode-insiders = inputMethodApp config.desktop.apps.vscode-insiders.enable;
    microsoft-edge = notificationImeApp config.desktop.apps.microsoft-edge.enable;
    wine = defaultApp config.desktop.apps.wine.enable { };
    telegram-desktop = notificationImeApp config.desktop.apps.telegram-desktop.enable;
    peazip = defaultApp config.desktop.apps.peazip.enable { };

    # Steam 和 ChatGPT 主入口已在各自策略中要求 graphics = "render"。
    steam.enable = lib.mkDefault true;
    chatgpt = {
      enable = lib.mkDefault true;
      entries = {
        app = {
          notifications = lib.mkDefault "notify";
          inputMethod = lib.mkDefault "fcitx";
        };
        container.enable = lib.mkDefault true;
        vm.enable = lib.mkDefault true;
      };
    };

    # 这些应用由主机配置启用；这里只为已启用的入口补上常用权限默认值。
    onlyoffice = appEntryDefaults config.desktop.apps.onlyoffice.enable {
      # ONLYOFFICE 文档区使用 CEF；通过 GTK XIM 和 Fcitx5 的 XIM 前端接入输入法。
      inputMethod = lib.mkDefault "fcitx-xim";
    };
    firefox = appEntryDefaults config.desktop.apps.firefox.enable {
      notifications = lib.mkDefault "notify";
      inputMethod = lib.mkDefault "fcitx";
    };
    microsoft-edge-dev = appEntryDefaults config.desktop.apps.microsoft-edge-dev.enable {
      notifications = lib.mkDefault "notify";
      inputMethod = lib.mkDefault "fcitx";
    };
    vscode = appEntryDefaults config.desktop.apps.vscode.enable {
      inputMethod = lib.mkDefault "fcitx";
    };
  };
}
