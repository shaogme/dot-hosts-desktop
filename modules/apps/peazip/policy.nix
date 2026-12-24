{
  id = "peazip";
  state.homeDirs = [
    ".config/peazip"
    ".local/share/peazip"
    ".cache/peazip"
  ];
  entries.app = {
    optional.portal = [ "desktop" ];
    reasons.portal = "读取桌面配色并接收深浅色切换通知";
    optional.fileChooser = [ "desktop" ];
    reasons.fileChooser = "向桌面文件选择器请求单项文档授权";
    repeatOpen.strategy = "reuse-sandbox";
    required.display = "x11";
    optional.graphics = [ "render" ];
    optional.fonts = [ "system" ];
    optional.inputMethod = [ "fcitx" "ibus" "fcitx-ibus" "fcitx-xim" ];
    optional.xdgOpen = [ "host" ];
    optional.files.import = {
      kind = "file";
      modes = [ "ro" ];
    };
    optional.files.output = {
      kind = "directory";
      modes = [ "rw" ];
    };
    reasons."display" = "X11 图形界面，共享显示有跨窗口风险";
    reasons."graphics" = "GPU 加速图形渲染";
    reasons."fonts" = "读取系统统一字体包以渲染界面";
    reasons."inputMethod" = "通过匹配 Qt 6 主版本的输入法客户端模块连接会话输入法";
    reasons."xdgOpen" = "调用宿主机默认应用或其他桌面应用";
    reasons."files.import" = "读取指定文件";
    reasons."files.output" = "解压输出";
  };
}
