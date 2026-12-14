{ config, lib, ... }:
{
  imports = [
    (import ../lib/mk-app-module.nix {
      name = "chatgpt";
      description = "ChatGPT Desktop";
      package =
        args:
        import ./package.nix (
          args
          // {
            inherit (config.desktop.apps.chatgpt) workspaceDirs;
            fontConfigDir = config.environment.etc.fonts.source or null;
          }
        );
      extraOptions.workspaceDirs = lib.mkOption {
        type = lib.types.listOf (
          lib.types.addCheck lib.types.str (
            s: builtins.match "[A-Za-z0-9_-][A-Za-z0-9._ -]*(/[A-Za-z0-9_-][A-Za-z0-9._ -]*)*" s != null
          )
        );
        default = [ ];
        description = "相对 HOME 的项目目录，读写映射至 /workspace 下的同名路径。";
      };
    })
  ];
}
