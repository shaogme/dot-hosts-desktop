{ pkgs, lib ? pkgs.lib, settings ? {}, mkSandboxedApp ? import ../lib/mk-sandboxed-app { inherit pkgs lib settings; } }:

let
  sources = import ./npins;

  version =
    let
      match = builtins.match ".*/microsoft-edge-stable_([0-9.]+)-.*" sources.microsoft-edge.url;
    in
    if match != null then builtins.head match
    else throw "microsoft-edge: Could not parse version from URL: ${sources.microsoft-edge.url}";
in
mkSandboxedApp.electronApp {
  pname = "microsoft-edge";
  inherit version;
  src = { deb = mkSandboxedApp.fetchWithRetry sources.microsoft-edge; };
  execPath = "opt/microsoft/msedge/microsoft-edge";

  fhsBase = mkSandboxedApp.extend mkSandboxedApp.fhsBases.desktop-gui-electron-media (pkgs: [
    pkgs.xdg-utils
    pkgs.libuuid
  ]);


  preRunHooks = [
    ''
      EXTRA_FLAGS=(
        "--simulate-outdated-no-au=Tue, 31 Dec 2099 23:59:59 GMT"
      )
      if [ -n "$WAYLAND_DISPLAY" ]; then
        EXTRA_FLAGS+=(
          "--ozone-platform=wayland"
          "--enable-features=WaylandWindowDecorations"
          "--enable-wayland-ime=true"
          "--wayland-text-input-version=3"
        )
      fi
      set -- "''${EXTRA_FLAGS[@]}" "$@"
    ''
  ];

  postUnpackHooks = [
    ''
      for icon_file in $out/opt/microsoft/msedge/product_logo_[0-9]*.png; do
        num_and_suffix="''${icon_file##*logo_}"
        icon_size="''${num_and_suffix%.*}"
        logo_output_path="$out/share/icons/hicolor/''${icon_size}x''${icon_size}/apps"
        mkdir -p "$logo_output_path"
        cp "$icon_file" "$logo_output_path/microsoft-edge.png"
      done
      if [ -f "$out/opt/microsoft/msedge/product_logo_128.png" ]; then
        mkdir -p "$out/share/pixmaps"
        cp "$out/opt/microsoft/msedge/product_logo_128.png" "$out/share/pixmaps/microsoft-edge.png"
      fi
    ''
  ];

  icons = { hicolor.auto = true; };

  aliases = [ "edge" "microsoft-edge-stable" ];

  desktop = {
    desktopName = "Microsoft Edge";
    genericName = "Web Browser";
    comment = "Microsoft Edge Web Browser (Bubblewrap Isolated)";
    categories = [ "Network" "WebBrowser" ];
    icon = "microsoft-edge";
    startupWMClass = "microsoft-edge";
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
