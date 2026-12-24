{
  id = "clash-verge";
  state.homeDirs = [
    ".config/clash-verge"
    ".config/clash-verge-rev"
  ];
  entries.app = {
    optional.portal = [ "desktop" ];
    reasons.portal = "读取桌面配色并接收深浅色切换通知";
    optional.fileChooser = [ "desktop" ];
    reasons.fileChooser = "向桌面文件选择器请求单项文档授权";
    repeatOpen = {
      strategy = "activate-window";
      windowAppIds = [ "clash-verge" "clash-verge-rev" ];
    };
    required.display = "wayland";
    required.network = "host";
    optional.graphics = [ "render" ];
    optional.fonts = [ "system" ];
    optional.tray = [ "status-notifier" ];
    optional.xdgOpen = [ "host" ];
    optional.route = [ "bypass" ];
    optional.files.import = {
      kind = "file";
      modes = [ "ro" ];
    };
    reasons."display" = "Wayland 图形界面";
    reasons."network" = "订阅、出站与本机代理监听";
    reasons."graphics" = "GPU 加速图形渲染";
    reasons."fonts" = "读取系统统一字体包以渲染界面";
    reasons.tray = "通过会话总线向桌面托盘注册 StatusNotifierItem";
    reasons."xdgOpen" = "调用宿主机默认应用或其他桌面应用";
    reasons."route" = "防止透明代理回环";
    reasons."files.import" = "读取指定文件";
  };
}
