{ pkgs, lib }:

let
  sources = import ./npins;
  bridgePython = pkgs.python3.withPackages (pythonPackages: [
    pythonPackages.xlib
    pythonPackages.dbus-python
    pythonPackages.pygobject3
  ]);
in
pkgs.stdenvNoCC.mkDerivation {
  pname = "wine-sni-bridge";
  version = "unstable-${builtins.substring 0 7 sources.wine-sni-bridge.revision}";
  src = sources.wine-sni-bridge;
  dontBuild = true;
  nativeBuildInputs = [ pkgs.makeWrapper ];

  installPhase = ''
    mkdir -p "$out/bin"
    makeWrapper ${bridgePython}/bin/python3 "$out/bin/wine-sni-bridge" \
      --add-flags "$src/wine-sni-bridge.py"
  '';

  meta = {
    description = "Bridge legacy XEmbed tray icons from Wine to StatusNotifierItem";
    homepage = "https://github.com/waliori/wine-sni-bridge";
    license = lib.licenses.mit;
    mainProgram = "wine-sni-bridge";
    platforms = lib.platforms.linux;
  };
}
