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
            fontConfigDir = config.environment.etc.fonts.source or null;
          }
        );
    })
  ];
}
