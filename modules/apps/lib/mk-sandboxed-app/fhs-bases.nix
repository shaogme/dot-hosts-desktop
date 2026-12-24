{ lib }:

let
  # 注意：禁止使用 p.pname 作为 key，因为同名不同主版本的包 (如 qt5.qtbase 与 qt6.qtbase)
  # 会因 pname 相同 ("qtbase") 导致后者被静默覆盖丢弃。优先使用 outPath / name 进行安全去重。
  dedupePkgs = list:
    builtins.attrValues
      (builtins.listToAttrs
        (map
          (p:
            let
              key =
                if builtins.isAttrs p && p ? outPath then builtins.unsafeDiscardStringContext (builtins.toString p.outPath)
                else if builtins.isAttrs p && p ? name then p.name
                else builtins.toString p;
            in
            { name = key; value = p; })
          list));

  mkFhsBase = { label, pkgsList, qtMajor ? null }:
    assert builtins.elem qtMajor [ null 5 6 ];
    {
      inherit label pkgsList qtMajor;
      _isFhsBase = true;
    };

  combine = bases:
    let
      qtMajors = lib.unique (lib.filter (major: major != null) (map (b: b.qtMajor or null) bases));
    in
    if builtins.length qtMajors > 1 then
      throw "mkSandboxedApp: cannot combine FHS bases with different Qt major versions (${lib.concatStringsSep ", " (map toString qtMajors)})"
    else
      mkFhsBase {
        label = lib.concatStringsSep "+" (map (b: b.label) bases);
        pkgsList = p: lib.concatMap (b: b.pkgsList p) bases;
        qtMajor = if qtMajors == [ ] then null else builtins.head qtMajors;
      };

  # 增量扩展: fhsBase.extend (pkgs: [ ... ])
  extend = base: extraFn:
    assert lib.isFunction extraFn;
    if base ? multiPkgsList && base.multiPkgsList != null then
      mkMultiFhsBase {
        label = "${base.label}+extra";
        pkgsList = p: base.pkgsList p ++ extraFn p;
        multiPkgsList = base.multiPkgsList;
        qtMajor = base.qtMajor or null;
      }
    else
      mkFhsBase {
        label = "${base.label}+extra";
        pkgsList = p: base.pkgsList p ++ extraFn p;
        qtMajor = base.qtMajor or null;
      };

  resolveTargetPkgs = base: p: dedupePkgs (base.pkgsList p);

  # ── 自包含包集 ──
  # NOTE: 包引用一律显式 `pkgs.` 限定, 禁止 `with pkgs`.
  # P 为 `rec` 自引用集合, 裸名 (`wayland`/`gtk3`/`qt5`/`qt6` 等) 会优先解析到
  # P 自身同名函数而非 nixpkgs 包, 曾导致 derivation 列表混入函数
  # (cannot coerce a function to a string). 同胞组合 (`qt`/`desktop-gui`)
  # 保留裸名自引用 (有意为之).
  P = rec {
    base = pkgs: [
      pkgs.glibc
      pkgs.gcc.cc.lib
      pkgs.zlib
      pkgs.bzip2
      pkgs.xz
      pkgs.dbus
      pkgs.openssl
    ];

    x11 = pkgs: [
      pkgs.libx11
      pkgs.libxcomposite
      pkgs.libxdamage
      pkgs.libxext
      pkgs.libxfixes
      pkgs.libxrandr
      pkgs.libxrender
      pkgs.libxtst
      pkgs.libxcb
      pkgs.libxi
      pkgs.libxcursor
      pkgs.libICE
      pkgs.libSM
      pkgs.libxinerama
      pkgs.libxscrnsaver
      pkgs.libxshmfence
      pkgs.libxkbfile
      pkgs.xkeyboard_config
    ];

    wayland = pkgs: [
      pkgs.wayland
      pkgs.libxkbcommon
      pkgs.xkeyboard_config
    ];

    graphics = pkgs: [
      pkgs.libGL
      pkgs.libGLU
      pkgs.libgbm
      pkgs.mesa
      pkgs.libva
      pkgs.libdrm
      pkgs.vulkan-loader
      pkgs.pciutils
    ];

    audio = pkgs: [
      pkgs.pipewire
      pkgs.alsa-lib
      pkgs.libpulseaudio
    ];

    fonts = pkgs: [
      pkgs.fontconfig.lib
      pkgs.freetype
      pkgs.harfbuzz
    ];

    gtk3 = pkgs: [
      pkgs.gtk3
      pkgs.glib
      pkgs.cairo
      pkgs.pango
      pkgs.atk
      pkgs.gdk-pixbuf
      pkgs.libayatana-appindicator
      pkgs.libappindicator-gtk3
      pkgs.gsettings-desktop-schemas
      pkgs.dconf
      pkgs.dconf.lib
    ];

    qt5 = pkgs: [
      pkgs.qt5.qtbase
      pkgs.qt5.qtwayland
      pkgs.qt5.qtx11extras
      pkgs.qt5.qtsvg
      pkgs.qt5.qtdeclarative
    ];

    qt6 = pkgs: [
      pkgs.qt6.qtbase
      pkgs.qt6.qtwayland
      pkgs.qt6.qtsvg
      pkgs.qt6.qtdeclarative
    ];

    webkitgtk = pkgs: [
      pkgs.webkitgtk_4_1
      pkgs.libsoup_3
    ];

    dotnet = pkgs: [
      pkgs.icu
      pkgs.sqlite
    ];

    media = pkgs: [
      pkgs.ffmpeg
      pkgs.libvpx
      pkgs.libevent
      pkgs.nss
      pkgs.nspr
      pkgs.curl
      pkgs.krb5
      pkgs.cups
    ];

    electron = pkgs: [
      pkgs.at-spi2-core
      pkgs.cups
      pkgs.expat
      pkgs.libgbm
      pkgs.libsecret
      pkgs.libnotify
      pkgs.nspr
      pkgs.nss
      pkgs.systemdLibs
    ];

    xcb = pkgs: [
      pkgs.libxcb
      pkgs.libxcb-util
      pkgs.libxcb-image
      pkgs.libxcb-keysyms
      pkgs.libxcb-render-util
      pkgs.libxcb-wm
      pkgs.libxcb-cursor
      pkgs.libxcb-errors
    ];

    wine = pkgs:
      let
        # 补丁 winetricks：使 winetricks_get_file_arch 支持探测 Nixpkgs 被 wrapper 包装的 ELF 真实二进制文件 (如 /usr/bin/.wine)
        # 从而准确识别 x86_64 架构与 new WoW64 模式，防止因 ELF 头部探测失败导致 WINE_ARCH 为空与 echo %AppData% 崩溃
        patchedWinetricks = pkgs.winetricks.overrideAttrs (old: {
          patches = (old.patches or [ ]) ++ [
            ./patches/winetricks-elf-arch-wrapper.patch
          ];
        });
      in
      [
        pkgs.wineWow64Packages.stagingFull
        pkgs.vulkan-loader
        pkgs.vulkan-tools
        pkgs.mesa
        pkgs.libGL
        pkgs.libGLU
        pkgs.libdrm
        pkgs.libva
        pkgs.pipewire
        pkgs.alsa-lib
        pkgs.libpulseaudio
        pkgs.gst_all_1.gstreamer
        pkgs.gst_all_1.gst-plugins-base
        pkgs.gst_all_1.gst-plugins-good
        pkgs.gst_all_1.gst-plugins-bad
        pkgs.gst_all_1.gst-plugins-ugly
        pkgs.gst_all_1.gst-libav
        pkgs.gnutls
        pkgs.openssl
        pkgs.samba
        pkgs.cups
        pkgs.sane-backends
        pkgs.fontconfig.lib
        pkgs.freetype
        pkgs.harfbuzz
        pkgs.cabextract
        pkgs.gnupg
        pkgs.libxcursor
        pkgs.libxi
        pkgs.libxinerama
        pkgs.libxcomposite
        pkgs.libxfixes
        pkgs.libxrandr
        pkgs.xkeyboard_config
        pkgs.zstd
        (pkgs.sevenZip or pkgs._7zip-zstd)
        patchedWinetricks
        pkgs.unzip
        pkgs.which
        pkgs.zenity
        pkgs.wget
      ];

    desktop-gui = pkgs:
      base pkgs
      ++ x11 pkgs
      ++ wayland pkgs
      ++ graphics pkgs
      ++ audio pkgs
      ++ fonts pkgs
      ++ gtk3 pkgs
      ++ xcb pkgs;
  };

  b = name: pkgsList: mkFhsBase { label = name; inherit pkgsList; };

  mkMultiFhsBase = { label, pkgsList, multiPkgsList, qtMajor ? null }:
    assert builtins.elem qtMajor [ null 5 6 ];
    {
      inherit label pkgsList multiPkgsList qtMajor;
      _isFhsBase = true;
      _isMulti = true;
    };

  resolveMultiPkgs = base:
    if base ? multiPkgsList && base.multiPkgsList != null then
      p: dedupePkgs (base.multiPkgsList p)
    else
      null;

  fhsBases = rec {
    base = b "base" P.base;
    x11 = b "x11" P.x11;
    wayland = b "wayland" P.wayland;
    graphics = b "graphics" P.graphics;
    audio = b "audio" P.audio;
    fonts = b "fonts" P.fonts;
    gtk3 = b "gtk3" P.gtk3;
    qt5 = mkFhsBase { label = "qt5"; pkgsList = P.qt5; qtMajor = 5; };
    qt6 = mkFhsBase { label = "qt6"; pkgsList = P.qt6; qtMajor = 6; };
    webkitgtk = b "webkitgtk" P.webkitgtk;
    dotnet = b "dotnet" P.dotnet;
    media = b "media" P.media;
    electron = b "electron" P.electron;
    xcb = b "xcb" P.xcb;
    wine = b "wine" P.wine;

    desktop-gui = b "desktop-gui" P.desktop-gui;

    desktop-gui-media = combine [ desktop-gui media ];
    desktop-gui-electron = combine [ desktop-gui electron ];
    desktop-gui-electron-media = combine [ desktop-gui electron media ];
    desktop-gui-electron-media-xcb-qt5 = combine [ desktop-gui electron media xcb qt5 ];
    desktop-gui-electron-media-xcb-qt6 = combine [ desktop-gui electron media xcb qt6 ];
    desktop-gui-webkitgtk = combine [ desktop-gui webkitgtk ];
    desktop-gui-dotnet = combine [ desktop-gui dotnet ];
    desktop-gui-wine = combine [ desktop-gui wine media ];
  };
in
{
  inherit mkFhsBase mkMultiFhsBase combine extend resolveTargetPkgs resolveMultiPkgs fhsBases dedupePkgs;
}
