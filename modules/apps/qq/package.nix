{ pkgs, lib ? pkgs.lib, settings ? {}, mkSandboxedApp ? import ../lib/mk-sandboxed-app { inherit pkgs lib settings; } }:

let
  sources = import ./npins;
  system = pkgs.stdenv.hostPlatform.system;
  pin =
    if system == "x86_64-linux" then
      sources.qq-x86_64
    else if system == "aarch64-linux" then
      sources.qq-aarch64
    else
      throw "qq: 不支持的系统架构 '${system}'";

  version =
    let
      match = builtins.match ".*/(linuxqq|QQ)_([0-9.-]+)_.*" pin.url;
    in
    if match != null then builtins.elemAt match 1
    else throw "qq: Could not parse version from URL: ${pin.url}";
  clipboardBridge = import ./bridge.nix { inherit pkgs; };
in
mkSandboxedApp.electronApp {
  pname = "qq";
  inherit version;
  src = { deb = mkSandboxedApp.fetchWithRetry pin; };
  execPath = "opt/QQ/qq";
  runInDirectory = "opt/QQ";

  fhsBase = mkSandboxedApp.extend mkSandboxedApp.fhsBases.desktop-gui-electron-media (
    pkgs: with pkgs; [
      libuuid
      libgcrypt
      libxft
      gnutls
      nettle
      gmp
      clipboardBridge
    ]
  );

  preloadLibraries = [ "${clipboardBridge}/lib/libqq_clipboard_bridge.so" ];

  env = {
    QQ_WAYLAND_CLIPBOARD_BRIDGE = "1";
  };

  preRunHooks = [
    ''set -- --ozone-platform=wayland "$@"''
    ''mkdir -p "$HOME/.config/QQ"''
    ''rm -rf "$HOME/.config/QQ/crash_files"/* 2>/dev/null || true''
  ];

  aliases = [ "linuxqq" ];

  desktop = {
    desktopName = "QQ";
    genericName = "Instant Messaging";
    comment = "Tencent QQ Client (Bubblewrap Isolated)";
    categories = [ "Network" "InstantMessaging" "Chat" ];
    icon = "qq";
    startupWMClass = "QQ";
  };
}
