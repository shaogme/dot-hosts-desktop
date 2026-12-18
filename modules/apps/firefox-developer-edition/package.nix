{ pkgs, lib ? pkgs.lib, settings ? {}, mkSandboxedApp ? import ../lib/mk-sandboxed-app { inherit pkgs lib settings; } }:

let
  sources = import ./npins;

  version =
    let
      match = builtins.match ".*/releases/([^/]+)/.*" sources.firefox-developer-edition.url;
    in
    if match != null then builtins.head match else "latest";
in
mkSandboxedApp.firefoxApp {
  pname = "firefox-developer-edition";
  inherit version;
  src = { tarball = mkSandboxedApp.fetchWithRetry sources.firefox-developer-edition; };
  execPath = "firefox";

  aliases = [ "firefox-devedition" ];


  env = {
    MOZ_ENABLE_WAYLAND = "1";
    MOZ_LEGACY_PROFILES = "1";
    MOZ_ALLOW_DOWNGRADE = "1";
  };

  desktop = {
    desktopName = "Firefox Developer Edition";
    genericName = "Web Browser";
    comment = "Mozilla Firefox Developer Edition (Bubblewrap Isolated)";
    categories = [ "Network" "WebBrowser" "Development" ];
    mimeTypes = [
      "text/html"
      "text/xml"
      "application/xhtml+xml"
      "application/vnd.mozilla.xul+xml"
      "x-scheme-handler/http"
      "x-scheme-handler/https"
    ];
  };
}
