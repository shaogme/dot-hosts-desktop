{
  pkgs,
  lib,
  config,
  waybarDataPackage,
  ...
}:

let
  defaultTheme = import ./default-theme.nix { inherit pkgs lib config waybarDataPackage; };
in
{
  default-theme = defaultTheme;
  default = defaultTheme;
}
