{
  pkgs,
  lib,
  source,
}:

let
  upstream = import "${source}/nix/package.nix" {
    inherit lib;
    rustPlatform = pkgs.rustPlatform;
  };
in
upstream.overrideAttrs (old: {
  src = source;
  patches = (old.patches or [ ]) ++ [ ./patches/termfilechooser-hybrid.patch ];
  cargoDeps = pkgs.rustPlatform.importCargoLock {
    lockFile = ./Cargo.lock;
  };
  postPatch = (old.postPatch or "") + ''
    cp ${./Cargo.lock} Cargo.lock
    mkdir -p crates/app-instance-protocol crates/managed-filechooser
    cp -a ${../../../rust/crates/app-instance-protocol}/. crates/app-instance-protocol/
    cp -a ${../../../rust/crates/managed-filechooser}/. crates/managed-filechooser/
  '';
  postInstall = (old.postInstall or "") + ''
    rm -f "$out/bin/managed-filechooser-dispatcher"
    dbus_service="$out/share/dbus-1/services/org.freedesktop.impl.portal.desktop.termfilechooser_rs.service"
    sed -i '/^Exec=/a SystemdService=termfilechooser-rs.service' "$dbus_service"
    portal_file="$out/share/xdg-desktop-portal/portals/termfilechooser-rs.portal"
    if grep -q '^UseIn=' "$portal_file"; then
      sed -i 's/^UseIn=.*/UseIn=niri;/' "$portal_file"
    else
      printf '%s\n' 'UseIn=niri;' >> "$portal_file"
    fi
  '';
  meta = old.meta // {
    license = lib.licenses.unfree;
  };
})
