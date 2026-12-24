{
  id = "vscode-insiders";
  state.homeDirs = [
    ".config/Code - Insiders"
    ".vscode-insiders"
  ];
  entries.app = {
    optional.portal = [ "desktop" ];
    reasons.portal = "读取桌面配色并接收深浅色切换通知";
    optional.fileChooser = [ "desktop" ];
    reasons.fileChooser = "向桌面文件选择器请求单项文档授权";
    repeatOpen.strategy = "reuse-sandbox";
    required.display = "wayland";
    required.nested = "user";
    reasons.nested = "Electron 渲染进程的 Chromium 沙箱需要嵌套用户命名空间";
    optional.graphics = [ "render" ];
    optional.fonts = [ "system" ];
    optional.network = [ "host" ];
    optional.inputMethod = [ "fcitx" ];
    optional.xdgOpen = [ "host" ];
    optional.files.project = {
      kind = "directory";
      modes = [
        "ro"
        "rw"
      ];
    };
    reasons."display" = "Wayland 图形界面";
    reasons."network" = "连接远程服务或下载依赖";
    reasons."graphics" = "GPU 加速编辑器渲染";
    reasons."fonts" = "读取系统统一字体包以渲染编辑器界面";
    reasons."inputMethod" = "Fcitx 中文输入上下文";
    reasons."xdgOpen" = "调用宿主机默认应用或其他桌面应用";
    reasons."files.project" = "编辑指定项目";
  };
}
