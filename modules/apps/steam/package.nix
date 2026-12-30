{
  pkgs,
  lib ? pkgs.lib,
  settings ? {
    entries.app.enable = true;
    entries.steam-run.enable = true;
  },
  mkSandboxedApp ? import ../lib/mk-sandboxed-app { inherit pkgs lib settings; },
  extraCompatPackages ? [ ],

}:

let
  sources = import ./npins;

  version =
    let
      match = builtins.match ".*/steam-launcher_([0-9.]+)_.*" sources.steam.url;
    in
    if match != null then
      builtins.head match
    else
      throw "steam: Could not parse version from URL: ${sources.steam.url}";

  compatPaths = lib.makeSearchPathOutput "steamcompattool" "" extraCompatPackages;
  compatEnv = lib.optionalAttrs (extraCompatPackages != [ ]) {
    STEAM_EXTRA_COMPAT_TOOLS_PATHS = compatPaths;
  };

  # SteamRT3 的 steamui.so 仍依赖 GTK2。当前 Nixpkgs 将 GTK2 标记为 broken（已弃用），
  # 因此仅在 Steam 的运行时包上移除该标记。
  steamGtk2 = pkgs:
    pkgs.gtk2.overrideAttrs (old: {
      meta = old.meta // {
        problems = builtins.removeAttrs (old.meta.problems or { }) [ "broken" ];
      };
    });

  # 64 位 Steam 运行时基础工具链（对齐 Valve 官方 steam-launcher.deb 依赖与 Steam Linux Runtime 规范）
  steamTargetPkgs = pkgs: [
    # 核心 Shell 与系统工具链
    pkgs.bash
    pkgs.coreutils
    pkgs.diffutils
    pkgs.findutils
    pkgs.gnutar
    pkgs.xz
    pkgs.file
    pkgs.which
    pkgs.procps
    pkgs.util-linux
    pkgs.strace
    pkgs.ibus

    # 桌面与外设环境发现（官方 Depends: lsof, zenity, xdg-user-dirs, xdg-utils）
    pkgs.lsof
    pkgs.zenity
    pkgs.xdg-utils
    pkgs.xdg-user-dirs
    pkgs.lsb-release
    pkgs.pciutils
    pkgs.usbutils

    # 网络与下载诊断工具
    pkgs.curl
    pkgs.wget

    # 音频控制工具 (提供 pactl，用于 Steam 探测系统音频设备与音量状态)
    pkgs.pulseaudio

    # 字体工具与内置中文字体包（确保 FHS 内部 /usr/share/fonts 具备完整 CJK 回退字体）
    pkgs.fontconfig
    pkgs.noto-fonts-cjk-sans
    pkgs.wqy_zenhei

    # Glibc 基础二进制工具 (ldd, getconf, locale 等)
    pkgs.glibc.bin

    # X11 Locale 数据软链接（避免 libX11 启动因找不到 Locale 闪退）
    (pkgs.runCommand "xorg-locale" { } ''
      mkdir -p $out
      ln -s ${pkgs.libx11}/share $out/share
    '')
  ];

  # 32 位与 64 位双架构运行时依赖库（对齐 Valve 官方 steam-libs-amd64 与 steam-libs-i386 元包规范）
  steamMultiPkgs = pkgs: [
    # C/C++ 基础运行时与底层系统库
    pkgs.glibc
    pkgs.gcc.cc.lib
    pkgs.libxcrypt
    pkgs.libgpg-error
    pkgs.attr
    pkgs.zlib
    pkgs.bzip2

    # 图形驱动与硬件加速基础设施
    pkgs.mesa
    pkgs.libGL
    pkgs.SDL2 # ubuntu12_{32,64}/gldriverquery
    pkgs.libGLU
    pkgs.libdrm
    pkgs.libgbm
    pkgs.vulkan-loader
    pkgs.libva
    pkgs.libvdpau

    # 窗口系统与 GUI 工具包 (X11 / XCB / GTK2 / GTK3 / Cairo 依赖)
    pkgs.libx11
    pkgs.libxcomposite
    pkgs.libxdamage
    pkgs.libxext
    pkgs.libxfixes
    pkgs.libxrandr
    pkgs.libxrender
    pkgs.libxtst
    pkgs.libSM
    pkgs.libICE
    pkgs.libxcb
    pkgs.libxi
    pkgs.libxcursor
    pkgs.libxinerama
    pkgs.libxscrnsaver
    pkgs.libxshmfence
    pkgs.libxkbfile
    pkgs.libxkbcommon
    (steamGtk2 pkgs)
    pkgs.gtk3
    pkgs.glib
    pkgs.libappindicator
    pkgs.libayatana-appindicator
    pkgs.libdbusmenu-gtk3
    pkgs.cairo
    pkgs.pixman
    pkgs.libpng
    pkgs.expat
    pkgs.brotli
    pkgs.pango
    pkgs.atk
    pkgs.gdk-pixbuf

    # 音频服务与驱动通道 (PipeWire, ALSA, PulseAudio)
    pkgs.pipewire
    pkgs.alsa-lib
    pkgs.alsa-plugins
    pkgs.libpulseaudio

    # 字体与排版引擎
    pkgs.fontconfig.lib
    pkgs.freetype
    pkgs.harfbuzz

    # 网络协议、安全证书与系统服务通信
    pkgs.dbus
    pkgs.networkmanager
    pkgs.openssl
    pkgs.gnutls
    pkgs.nss
    pkgs.nspr
    pkgs.libcap
    pkgs.udev
    pkgs.libudev0-shim
  ];

  # libgbm 和 Mesa 后端位于不同的 store 输出，不能依赖解析加载器路径后查找相邻目录。
  gbmBackends = "/usr/lib64/gbm:/usr/lib32/gbm";

  # FHS 构建补充指令：
  # SteamRT/pressure-vessel 会从 PATH、/sbin 和 /usr/sbin 找 ldconfig 并检查 ELF 架构；
  # buildFHSEnv 默认暴露的是 shell 包装器，因此在这些入口安装真实的 glibc ELF。
  steamExtraCommands = [
    # 让 PATH 和 /sbin 找到的 ldconfig 都是 ELF，避免 provider 架构探测读到包装脚本。
    "install -m 0755 ${pkgs.glibc.bin}/bin/ldconfig $out/usr/bin/ldconfig"
    "install -m 0755 ${pkgs.glibc.bin}/bin/ldconfig $out/usr/sbin/ldconfig"
    # SteamRT/pressure-vessel 按 Debian 多架构路径查找 provider；buildFHSEnv
    # 将 32 位库放在 /usr/lib32。pressure-vessel 从 /run/host 访问 provider，
    # 因此这里的目录链接必须相对，避免绝对链接跳回 SteamRT 容器根目录。
    "ln -sfn usr/bin $out/bin"
    "ln -sfn usr/sbin $out/sbin"
    "ln -sfn usr/lib $out/lib"
    "ln -sfn usr/lib64 $out/lib64"
    "ln -sfn usr/lib32 $out/lib32"
    "ln -sfn lib64 $out/usr/lib"
    "mkdir -p $out/usr/lib64"
    "ln -sfn ../lib32 $out/usr/lib64/i386-linux-gnu"
    # ubuntu12_32/gldriverquery 需要 SDL2。显式固定 SONAME 链接，确保
    # pressure-vessel 的 i386 provider 扫描能从 /usr/lib/i386-linux-gnu 找到它。
    "mkdir -p $out/usr/lib32"
    "ln -sfn ${pkgs.pkgsi686Linux.SDL2}/lib/libSDL2-2.0.so.0 $out/usr/lib32/libSDL2-2.0.so.0"
    # 在 provider 内保留真实文件，避免 pressure-vessel 跟随绝对链接离开 /usr。
    "install -Dm755 ${pkgs.mesa}/lib/gbm/dri_gbm.so $out/usr/lib64/gbm/dri_gbm.so"
    "install -Dm755 ${pkgs.pkgsi686Linux.mesa}/lib/gbm/dri_gbm.so $out/usr/lib32/gbm/dri_gbm.so"
    "ln -s @UNPACKED@/bin/steam $out/usr/bin/steam"
  ];

  # Steam 专用 profile 环境准备
  steamProfile = ''
    # 防止 SteamRT GTK 尝试加载宿主机 GIO 模块导致错误日志刷屏
    unset GIO_EXTRA_MODULES

    # pressure-vessel 按 PATH 查找 ldconfig；优先使用 /usr/sbin 下的 ELF，
    # 避免 buildFHSEnv 的 /usr/bin/ldconfig shell 包装器破坏架构探测。
    export PATH="/usr/sbin:$PATH"

    # 容器内 udev 事件通知不稳定，引导 SDL2 回退为基于 inotify 扫描设备
    export SDL_JOYSTICK_DISABLE_UDEV=1

  '';
in
mkSandboxedApp.base {
  pname = "steam";
  inherit version;
  includeClosures = true;
  src = {
    deb = mkSandboxedApp.fetchWithRetry sources.steam;
  };
  execPath = "bin/steam";

  postUnpackHooks = [
    # 移除 Debian 专有的 steamdeps 脚本（其依赖 apt），避免启动时输出缺少 python3-apt 的无害日志
    "rm -f $out/bin/steamdeps $out/lib/steam/bin_steamdeps.py"

    # 补丁 bin_steam.sh：强制使用 cp -f 覆盖 bootstrap 归档文件。
    # 从 Nix Store 复制出的 bootstrap 归档为只读权限 (0444)，后续客户端自检时裸 cp 会因权限不足导致覆写失败
    "substituteInPlace $out/lib/steam/bin_steam.sh --replace-fail 'cp \"$LAUNCHSTEAMBOOTSTRAPFILE\"' 'cp -f \"$LAUNCHSTEAMBOOTSTRAPFILE\"'"
  ];

  fhsBase = mkSandboxedApp.mkMultiFhsBase {
    label = "steam-fhs";
    pkgsList = steamTargetPkgs;
    multiPkgsList = steamMultiPkgs;
  };

  fhsExtraCommands = steamExtraCommands;
  entryCommands.steam-run = [
    "${pkgs.bash}/bin/bash"
    "-ec"
    ''
      export GBM_BACKENDS_PATH=${lib.escapeShellArg gbmBackends}
      test "$#" -gt 0 && exec "$@"
    ''
    "steam-run"
  ];
  preRunHooks = [ steamProfile ];
  env = compatEnv // { GBM_BACKENDS_PATH = gbmBackends; };

  desktop = {
    desktopName = "Steam";
    genericName = "游戏分发平台";
    comment = "在 Bubblewrap 沙箱隔离容器中运行 Steam 游戏与 Proton Windows 兼容环境";
    categories = [
      "Network"
      "Game"
    ];
    icon = "steam";
    mimeTypes = [
      "x-scheme-handler/steam"
      "x-scheme-handler/steamlink"
    ];
    actions = {
      Store = {
        name = "Store";
        exec = "steam steam://store";
      };
      Community = {
        name = "Community";
        exec = "steam steam://url/CommunityHome/";
      };
      Library = {
        name = "Library";
        exec = "steam steam://open/games";
      };
      Servers = {
        name = "Servers";
        exec = "steam steam://open/servers";
      };
      Screenshots = {
        name = "Screenshots";
        exec = "steam steam://open/screenshots";
      };
      News = {
        name = "News";
        exec = "steam steam://openurl/https://store.steampowered.com/news";
      };
      Settings = {
        name = "Settings";
        exec = "steam steam://open/settings";
      };
      BigPicture = {
        name = "Big Picture";
        exec = "steam steam://open/bigpicture";
      };
      Friends = {
        name = "Friends";
        exec = "steam steam://open/friends";
      };
    };
  };
}
