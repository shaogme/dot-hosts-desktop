{ pkgs, lib ? pkgs.lib, settings ? {}, mkSandboxedApp ? import ../lib/mk-sandboxed-app { inherit pkgs lib settings; } }:

let
  sources = import ./npins;

  version =
    let
      match = builtins.match ".*/releases/([^/]+)/.*" sources.firefox.url;
    in
    if match != null then builtins.head match else "latest";
in
mkSandboxedApp.firefoxApp {
  pname = "firefox";
  inherit version;
  src = { tarball = mkSandboxedApp.fetchWithRetry sources.firefox; };
  execPath = "firefox";


  env = {
    MOZ_ENABLE_WAYLAND = "1";
    MOZ_LEGACY_PROFILES = "1";
    MOZ_ALLOW_DOWNGRADE = "1";
  };

  desktop = {
    desktopName = "Firefox";
    genericName = "Web Browser";
    comment = "Mozilla Firefox Web Browser (Bubblewrap Isolated)";
    categories = [ "Network" "WebBrowser" ];
    mimeTypes = [
      "text/html"
      "text/xml"
      "application/xhtml+xml"
      "application/vnd.mozilla.xul+xml"
      "x-scheme-handler/http"
      "x-scheme-handler/https"
      "x-scheme-handler/ftp"
    ];
  };
}
