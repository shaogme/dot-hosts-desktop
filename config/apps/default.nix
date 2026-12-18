{ config, lib, ... }:

{
  # ==========================================
  # 通用桌面应用配置
  # ==========================================
  desktop.apps = {
    v2rayn.entries.app.route = lib.mkIf config.services.socks-tun.enable (lib.mkDefault "bypass");
    clash-verge.entries.app.route = lib.mkIf config.services.socks-tun.enable (lib.mkDefault "bypass");
    clash-verge.enable = lib.mkDefault true;
    v2rayn.enable = lib.mkDefault true;
    firefox-developer-edition.enable = lib.mkDefault true;
    wechat.enable = lib.mkDefault true;
    qq.enable = lib.mkDefault true;
    vscode-insiders.enable = lib.mkDefault true;
    microsoft-edge.enable = lib.mkDefault true;
    wine.enable = lib.mkDefault true;
    telegram-desktop.enable = lib.mkDefault true;
    peazip.enable = lib.mkDefault true;
    steam.enable = lib.mkDefault true;
    chatgpt.enable = lib.mkDefault true;
    chatgpt.entries.container.enable = lib.mkDefault true;
    chatgpt.entries.vm.enable = lib.mkDefault true;
  };
}
