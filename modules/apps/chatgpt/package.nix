{
  pkgs,
  lib ? pkgs.lib,
  settings ? { },
}:
let
  pin = (import ./npins).chatgpt;
  version = builtins.elemAt (lib.splitString "/" pin.url) 6;
  fetch = import ../lib/fetch-with-retry.nix { inherit pkgs lib; };
  app =
    pkgs.runCommand "chatgpt-unpacked-${version}"
      {
        nativeBuildInputs = [
          pkgs.zstd
          pkgs.patchelf
        ];
      }
      ''
        mkdir "$out"
        tar --zstd -xf ${fetch pin} -C "$out" --strip-components=1 usr
        test -x "$out/bin/chatgpt"
        # Resolve bundled tools without overlaying paths in the writable Store.
        for binary in "$out/lib/chatgpt/"{ChatGPT,resources/node}; do
          patchelf --add-rpath /usr/lib64 "$binary"
        done
      '';
  bases = import ../lib/mk-sandboxed-app/fhs-bases.nix { inherit lib; };
  base = bases.extend bases.fhsBases.desktop-gui-electron-media (p: [
    p.libusb1
    p.tpm2-tss
    p.qt5.qtbase
    p.qt6.qtbase
    p.dejavu_fonts
  ]);
  # Only use the filesystem tree. The standard launcher binds the entire host /nix.
  fhs =
    (pkgs.buildFHSEnv {
      name = "chatgpt";
      targetPkgs = bases.resolveTargetPkgs base;
    }).fhsenv;
  tools = pkgs.buildEnv {
    name = "chatgpt-tools";
    paths = import ./tools.nix pkgs;
    pathsToLink = [ "/bin" ];
  };
  desktop = (import ../lib/mk-sandboxed-app/mk-desktop.nix { inherit pkgs lib; }).mkDesktopItem {
    pname = "chatgpt";
    binaryName = "chatgpt";
    desktop = {
      desktopName = "ChatGPT";
      categories = [
        "Utility"
        "Development"
      ];
      mimeTypes = [ "x-scheme-handler/codex" ];
    };
  };
  inherit (managed) launcher plans fileManagerPlans fileChooserPlans fileChooserLaunchers;
  managed = import ./launcher.nix {
    inherit
      pkgs
      lib
      app
      fhs
      tools
      settings
      ;
  };
in
assert pkgs.stdenv.hostPlatform.system == "x86_64-linux";
pkgs.runCommand "chatgpt-${version}"
  {
    passthru = {
      inherit
        app
        fhs
        tools
        launcher
        plans
        fileManagerPlans
        fileChooserPlans
        fileChooserLaunchers
        ;
    };
    meta = {
      mainProgram = "chatgpt";
      platforms = [ "x86_64-linux" ];
      license = lib.licenses.unfree;
    };
  }
  ''
    mkdir -p "$out/share"
    ln -s ${desktop}/share/applications "$out/share/applications"
    ln -s ${app}/share/pixmaps "$out/share/pixmaps"
    ln -s ${launcher}/bin "$out/bin"
  ''
