{ config, lib, ... }:

let
  graphics = enabled: lib.mkIf enabled (lib.mkDefault "render");

  defaultApp = enabled: appEntries: {
    enable = lib.mkDefault true;
    entries.app = appEntries // {
      graphics = graphics enabled;
    };
  };

  graphicsApp = enabled: {
    entries.app.graphics = graphics enabled;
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

    firefox-developer-edition = defaultApp config.desktop.apps.firefox-developer-edition.enable { };
    wechat = defaultApp config.desktop.apps.wechat.enable { };
    qq = defaultApp config.desktop.apps.qq.enable { };
    vscode-insiders = defaultApp config.desktop.apps.vscode-insiders.enable { };
    microsoft-edge = defaultApp config.desktop.apps.microsoft-edge.enable { };
    wine = defaultApp config.desktop.apps.wine.enable { };
    telegram-desktop = defaultApp config.desktop.apps.telegram-desktop.enable { };
    peazip = defaultApp config.desktop.apps.peazip.enable { };

    # Steam 和 ChatGPT 主入口已在各自策略中要求 graphics = "render"。
    steam.enable = lib.mkDefault true;
    chatgpt = {
      enable = lib.mkDefault true;
      entries = {
        container.enable = lib.mkDefault true;
        vm.enable = lib.mkDefault true;
      };
    };

    # 这些应用由主机配置启用；这里只为已启用的入口补上默认 GPU 权限。
    onlyoffice = graphicsApp config.desktop.apps.onlyoffice.enable;
    firefox = graphicsApp config.desktop.apps.firefox.enable;
    vscode = graphicsApp config.desktop.apps.vscode.enable;
  };
}
