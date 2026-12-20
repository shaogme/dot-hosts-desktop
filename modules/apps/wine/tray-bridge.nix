{ pkgs, lib }:

let
  sources = import ./npins;
  bridge = import "${sources.wine-sni-bridge}/nix/package.nix" {
    inherit lib;
    rustPlatform = pkgs.rustPlatform;
  };
in
bridge.overrideAttrs (old: {
  meta = (old.meta or { }) // {
    description = "Bridge legacy XEmbed tray icons from Wine to StatusNotifierItem";
    homepage = "https://github.com/shaogme/wine-sni-bridge";
    license = lib.licenses.mit;
    mainProgram = "wine-sni-bridge";
    platforms = lib.platforms.linux;
  };
})
