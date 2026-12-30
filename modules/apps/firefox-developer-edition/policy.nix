{
  id = "firefox-developer-edition";
  state.homeDirs = [
    "Downloads"
    ".mozilla"
  ];
  entries.app = {
    bus = {
      talk = [
        { kind = "namespace"; base = "org.mozilla.firefox_dev"; }
        { kind = "namespace"; base = "org.mozilla.firefox"; }
      ];
      activation.start = [
        { kind = "namespace"; base = "org.mozilla.firefox_dev"; }
        { kind = "namespace"; base = "org.mozilla.firefox"; }
      ];
      client_calls = [
        {
          name = { kind = "namespace"; base = "org.mozilla.firefox_dev"; };
          path = { kind = "exact"; value = "/org/mozilla/firefox/Remote"; };
          interface = "org.mozilla.firefox";
          member = "OpenURL";
        }
        {
          name = { kind = "namespace"; base = "org.mozilla.firefox"; };
          path = { kind = "exact"; value = "/org/mozilla/firefox/Remote"; };
          interface = "org.mozilla.firefox";
          member = "OpenURL";
        }
      ];
      own = [
        { kind = "namespace"; base = "org.mozilla.firefox_dev"; }
        { kind = "namespace"; base = "org.mozilla.firefox"; }
      ];
      backend_broadcast_signals = [
        {
          name = { kind = "namespace"; base = "org.mozilla.firefox_dev"; };
          interface = null;
          member = null;
          path = null;
        }
        {
          name = { kind = "namespace"; base = "org.mozilla.firefox"; };
          interface = null;
          member = null;
          path = null;
        }
      ];
      inbound.backend.method_calls = [
        {
          sender.kind = "unique";
          destination.kind = "unique";
          path = { kind = "exact"; value = "/org/mozilla/firefox/Remote"; };
          interface = "org.mozilla.firefox";
          member = "OpenURL";
        }
        {
          sender.kind = "unique";
          destination = { kind = "namespace"; base = "org.mozilla.firefox_dev"; };
          path = { kind = "exact"; value = "/org/mozilla/firefox/Remote"; };
          interface = "org.mozilla.firefox";
          member = "OpenURL";
        }
        {
          sender.kind = "unique";
          destination = { kind = "namespace"; base = "org.mozilla.firefox"; };
          path = { kind = "exact"; value = "/org/mozilla/firefox/Remote"; };
          interface = "org.mozilla.firefox";
          member = "OpenURL";
        }
      ];
      inbound.peer.method_calls = [
        {
          sender.kind = "unique";
          destination = { kind = "namespace"; base = "org.mozilla.firefox_dev"; };
          path = { kind = "exact"; value = "/org/mozilla/firefox/Remote"; };
          interface = "org.mozilla.firefox";
          member = "OpenURL";
        }
        {
          sender.kind = "unique";
          destination = { kind = "namespace"; base = "org.mozilla.firefox"; };
          path = { kind = "exact"; value = "/org/mozilla/firefox/Remote"; };
          interface = "org.mozilla.firefox";
          member = "OpenURL";
        }
      ];
    };
    optional.portal = [ "desktop" ];
    reasons.portal = "读取桌面配色并接收深浅色切换通知";
    optional.fileChooser = [ "desktop" ];
    reasons.fileChooser = "向桌面文件选择器请求单项文档授权";
    repeatOpen.strategy = "reuse-sandbox";
    required.display = "wayland";
    required.network = "host";
    required.audio = "pulse";
    required.nested = "user";
    optional.graphics = [ "render" ];
    optional.fonts = [ "system" ];
    optional.notifications = [ "notify" ];
    optional.xdgOpen = [ "host" ];
    optional.inputMethod = [ "fcitx" "wayland-text-v3" ];
    optional.files.download = {
      kind = "directory";
      modes = [ "rw" ];
    };
    optional.files.shared = {
      kind = "directory";
      modes = [ "ro" ];
    };
    reasons."display" = "Wayland 图形界面";
    reasons."network" = "连接远程服务或下载依赖";
    reasons."audio" = "媒体播放或通话，可能录音";
    reasons."nested" = "内部沙箱或隔离构建";
    reasons."graphics" = "GPU 加速网页渲染";
    reasons."fonts" = "读取系统统一字体包以渲染网页";
    reasons."notifications" = "网页通知";
    reasons."xdgOpen" = "从网页调用宿主机默认应用或其他桌面应用";
    reasons."inputMethod" = "通过 GTK Fcitx 模块或原生 Wayland text-input-v3 输入中文";
    reasons."files.download" = "独立下载目录";
    reasons."files.shared" = "读取待上传或发送的共享文件";
    schemes = [
      "http"
      "https"
    ];
  };
}
