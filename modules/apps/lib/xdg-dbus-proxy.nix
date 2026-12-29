{ pkgs }:

let
  sources = import ./npins;
  source = sources.xdg-dbus-proxy;
  revision = source.revision;
in
pkgs.rustPlatform.buildRustPackage {
  pname = "xdg-dbus-proxy-shaogme";
  version = "0.1.0-${builtins.substring 0 12 revision}";
  src = source;
  cargoLock.lockFile = "${source}/Cargo.lock";
  cargoBuildFlags = [ "--package" "xdg-dbus-proxy" ];
  cargoTestFlags = [ "--package" "xdg-dbus-proxy" "--package" "proxy-policy" ];
  postInstall = ''
    install -Dm644 ${source}/LICENSE "$out/share/licenses/xdg-dbus-proxy/LICENSE"
  '';
  meta = {
    description = "A Unix D-Bus proxy with structured policy configuration";
    homepage = "https://github.com/shaogme/xdg-dbus-proxy";
    mainProgram = "xdg-dbus-proxy";
    platforms = pkgs.lib.platforms.linux;
    license = {
      shortName = "LicenseRef-NoAnthropic-1.0";
      fullName = "Permissive No-Anthropic License";
      url = "https://github.com/shaogme/xdg-dbus-proxy/blob/${revision}/LICENSE";
      free = false;
      redistributable = true;
    };
  };
}
