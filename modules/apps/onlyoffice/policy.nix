{
  id = "onlyoffice";
  state.homeDirs = [
    ".config/onlyoffice"
    ".local/share/onlyoffice"
    ".cache/onlyoffice"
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
    optional.files.work = {
      kind = "directory";
      modes = [
        "ro"
        "rw"
      ];
    };
    reasons."display" = "X11 图形界面，共享显示有跨窗口风险";
    reasons."graphics" = "GPU 加速文档渲染";
    reasons."fonts" = "读取系统统一字体包以排版文档";
    reasons."inputMethod" = "通过输入法客户端模块或 XIM 连接会话输入法";
    reasons."xdgOpen" = "调用宿主机默认应用或其他桌面应用";
    reasons."files.import" = "读取指定文件";
    reasons."files.work" = "文档编辑";
  };
}
