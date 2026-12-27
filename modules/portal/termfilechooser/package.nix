{
  pkgs,
  lib,
}:

let
  pin = (import ./npins).termfilechooser-rs;
  source = pin { inherit pkgs; };
  upstream = import "${source}/nix/package.nix" {
    inherit lib;
    rustPlatform = pkgs.rustPlatform;
  };
  daemon = pkgs.rustPlatform.buildRustPackage {
    pname = "managed-portal-daemon";
    version = upstream.version;
    src = lib.fileset.toSource {
      root = ../../..;
      fileset = lib.fileset.unions [
        ./daemon/Cargo.toml
        ./daemon/Cargo.lock
        ./daemon/src
        ../../../rust/Cargo.toml
        ../../../rust/crates/app-instance-protocol
        ../../../rust/crates/managed-filechooser
      ];
    };
    sourceRoot = "source/modules/portal/termfilechooser/daemon";
    cargoLock = {
      lockFile = ./daemon/Cargo.lock;
      outputHashes."termfilechooser-backend-${upstream.version}" = pin.hash;
    };
    meta.license = lib.licenses.unfree;
  };
in
assert lib.assertMsg
  (lib.hasInfix "termfilechooser-rs?branch=main#${pin.revision}" (builtins.readFile ./daemon/Cargo.lock))
  "termfilechooser-rs pin and daemon/Cargo.lock differ. Run modules/portal/termfilechooser/update.sh";
upstream.overrideAttrs (old: {
  postInstall = (old.postInstall or "") + ''
    install -m755 ${daemon}/bin/managed-portal-daemon "$out/bin/termfilechooser-daemon"
    dbus_service="$out/share/dbus-1/services/org.freedesktop.impl.portal.desktop.termfilechooser_rs.service"
    sed -i '/^Exec=/a SystemdService=termfilechooser-rs.service' "$dbus_service"
    portal_file="$out/share/xdg-desktop-portal/portals/termfilechooser-rs.portal"
    if grep -q '^UseIn=' "$portal_file"; then
      sed -i 's/^UseIn=.*/UseIn=niri;/' "$portal_file"
    else
      printf '%s\n' 'UseIn=niri;' >> "$portal_file"
    fi
  '';
})
