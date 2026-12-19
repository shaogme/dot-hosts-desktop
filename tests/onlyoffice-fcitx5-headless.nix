{ root ? toString ../. }:

let
  rootPath = /. + root;
  sources = import (rootPath + "/hosts/home-7950x/npins");
  pkgs = import sources.nixpkgs {
    system = "x86_64-linux";
    config.allowUnfree = true;
  };
  # The pinned Sway 1.12 source misses a new libinput enum in a diagnostic
  # switch. Keep the test tool buildable without changing behavior.
  swayUnwrappedHeadless = pkgs.sway-unwrapped.overrideAttrs (old: {
    patches = (old.patches or [ ]) ++ [ (pkgs.writeText "sway-libinput-scroll-circular.patch" ''
      --- a/sway/ipc-json.c
      +++ b/sway/ipc-json.c
      @@ -1061,6 +1061,8 @@
      		const char *scroll_method = "unknown";
      		switch (libinput_device_config_scroll_get_method(device)) {
      +		default:
      +			break;
      		case LIBINPUT_CONFIG_SCROLL_NO_SCROLL:
      			scroll_method = "none";
    '') ];
  });
  swayHeadless = pkgs.sway.override { sway-unwrapped = swayUnwrappedHeadless; };
  fcitx5 = pkgs.qt6Packages.fcitx5-with-addons.override {
    addons = [ pkgs.qt6Packages.fcitx5-chinese-addons ];
  };
  wtypeHeadless = pkgs.wtype.overrideAttrs (old: {
    patches = (old.patches or [ ]) ++ [ ./wtype-sway-keymap.patch ];
  });
  testTools = pkgs.buildEnv {
    name = "onlyoffice-fcitx5-headless-tools";
    paths = with pkgs; [
      swayHeadless
      xwayland
      fcitx5
      libsForQt5.fcitx5-qt
      ibus
      dbus
      xdotool
      wtypeHeadless
      xauth
      xprop
      xwininfo
      grim
      xterm
      glibcLocales
      python3
      unzip
      procps
      util-linux
      coreutils
      gawk
      gnugrep
    ];
    pathsToLink = [ "/bin" "/share" "/lib" "/libexec" ];
    ignoreCollisions = true;
  };
  settings = {
    entries.app = {
      inputMethod = "fcitx-xim";
      grants.work = {
        purpose = "work";
        mode = "rw";
        source.home = "Documents";
        reason = "headless ONLYOFFICE input method test";
      };
    };
  };
  sandboxedApp = import (rootPath + "/modules/apps/lib/mk-sandboxed-app") {
    inherit pkgs settings;
  };
  app =
    let
      package = import (rootPath + "/modules/apps/onlyoffice/package.nix");
    in
    package { inherit pkgs settings; mkSandboxedApp = sandboxedApp; };
in
{
  inherit app testTools;
}
