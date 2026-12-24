{ pkgs, lib ? pkgs.lib, settings ? {}, mkSandboxedApp ? import ../lib/mk-sandboxed-app { inherit pkgs lib settings; } }:

let
  sources = import ./npins;
  wechatPin = sources.wechat;

  version =
    let
      match = builtins.match ".*/com\\.tencent\\.wechat_([0-9.]+)_.*\\.deb" wechatPin.url;
    in
    if match != null then builtins.head match
    else throw "wechat: Could not parse version from URL: ${wechatPin.url}";

  src = mkSandboxedApp.fetchWithRetry {
    pin = wechatPin;
    userAgent = "debian APT-HTTP/1.3 (1.6.11)";
  };
in
mkSandboxedApp.qt5App {
  pname = "wechat";
  inherit version;
  src = { deb = src; };
  execPath = "opt/apps/com.tencent.wechat/files/wechat";
  runInDirectory = "opt/apps/com.tencent.wechat/files";

  # 固定 deb 的 wechat ELF 静态包含 Qt 5（可见 Qt5Core、QApplication、QWidget 和
  # QT_QPA_PLATFORM 字符串），所以 DT_NEEDED 中没有动态 libQt 依赖；FHS 仍需 Qt 5
  # 平台插件。扩展 Qt 5 基底以确保 XKB 键盘配置可用。
  fhsBase = mkSandboxedApp.extend mkSandboxedApp.fhsBases.desktop-gui-electron-media-xcb-qt5 (pkgs: [
    pkgs.xkeyboard_config
  ]);


  env = {
    QT_AUTO_SCREEN_SCALE_FACTOR = "1";
    QT_SCALE_FACTOR_ROUNDING_POLICY = "PassThrough";
    QT_XKB_CONFIG_ROOT = "${pkgs.xkeyboard_config}/share/X11/xkb";
    XKB_CONFIG_ROOT = "${pkgs.xkeyboard_config}/share/X11/xkb";
    QTCOMPOSE = "${pkgs.libx11}/share/X11/locale";
  };

  # 虚拟环境兼容: 提供 /usr/bin/lsblk 脚本, 避免微信调用 lsblk 探测块设备时因 coreutils 报错
  fhsExtraCommands = [
    ''
      mkdir -p $out/usr/bin
      cat << 'EOF' > $out/usr/bin/lsblk
#!/bin/sh
exit 0
EOF
      chmod +x $out/usr/bin/lsblk
    ''
  ];

  preRunHooks = [
    ''mkdir -p "$HOME/.xwechat/crashinfo/attachments"''
  ];

  postUnpackHooks = [
    ''
      if [ -d "$out/opt/apps/com.tencent.wechat/entries/icons" ]; then
        mkdir -p $out/share
        cp -a --reflink=auto $out/opt/apps/com.tencent.wechat/entries/icons $out/share/ 2>/dev/null \
          || cp -rn $out/opt/apps/com.tencent.wechat/entries/icons $out/share/
        chmod -R u+w $out/share/icons 2>/dev/null || true
        find "$out/share/icons" -type f -name "com.tencent.wechat.png" -exec sh -c '
          link="$1"
          d=$(dirname "$link")
          if [ ! -e "$d/wechat.png" ]; then
            ln -sf "$link" "$d/wechat.png"
          fi
        ' _ {} \;
      fi
    ''
  ];

  icons = { hicolor.auto = true; };

  aliases = [ "wechat-universal" "weixin" ];

  desktop = {
    desktopName = "WeChat";
    genericName = "Instant Messaging";
    comment = "WeChat Desktop Client (Bubblewrap Isolated)";
    categories = [ "Network" "InstantMessaging" "Chat" ];
    icon = "wechat";
    startupWMClass = "wechat";
  };
}
