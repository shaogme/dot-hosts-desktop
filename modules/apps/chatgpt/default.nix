{ ... }:
{
  imports = [
    (import ../lib/mk-app-module.nix {
      name = "chatgpt";
      description = "ChatGPT Desktop";
      package = ./package.nix;
      removedOptions = [ "workspaceDirs" ];
    })
  ];
}
