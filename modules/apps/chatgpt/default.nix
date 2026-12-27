{ lib, ... }:
{
  imports = [
    (import ../lib/mk-app-module.nix {
      name = "chatgpt";
      description = "ChatGPT Desktop";
      package = ./package.nix;
      extraConfig = cfg: {
        # 项目授权仍需在两个入口显式声明，日志按入口独立配置。
        desktop.apps.chatgpt.entries.shell = lib.removeAttrs cfg.entries.app [
          "enable"
          "logging"
          "grants"
        ];
      };
      removedOptions = [ "workspaceDirs" ];
    })
  ];
}
