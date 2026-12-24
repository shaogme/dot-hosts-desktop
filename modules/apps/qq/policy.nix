{
  id = "qq";
  state.homeDirs = [ "Downloads" ".config/QQ" ];
  entries.app = {
    optional.portal = [ "desktop" ];
    reasons.portal = "读取桌面配色并接收深浅色切换通知";
    optional.fileChooser = [ "desktop" ];
    reasons.fileChooser = "向桌面文件选择器请求单项文档授权";
    repeatOpen.strategy = "reuse-sandbox";
    required.display = "wayland-x11";
    required.nested = "user";
    reasons.nested = "Electron 渲染进程的 Chromium 沙箱需要嵌套用户命名空间";
    required.network = "host";
    optional.graphics = [ "render" ];
    optional.fonts = [ "system" ];
    optional.audio = [ "pulse" ];
    optional.notifications = [ "notify" ];
    optional.xdgOpen = [ "host" ];
    optional.tray = [ "status-notifier" ];
    optional.inputMethod = [ "wayland-text-v3" ];
    optional.files.download = {
      kind = "directory";
      modes = [ "rw" ];
    };
    optional.files.shared = {
      kind = "directory";
      modes = [ "ro" ];
    };
    optional.files.import = {
      kind = "file";
      modes = [ "ro" ];
    };
    optional.files.export = {
      kind = "directory";
      modes = [ "rw" ];
    };
    reasons."display" = "原生 Wayland 图形界面和 X11 剪贴板辅助连接";
    reasons."network" = "连接远程服务或下载依赖";
    reasons."graphics" = "GPU 加速界面渲染";
    reasons."fonts" = "读取系统统一字体包以渲染界面";
    reasons."audio" = "媒体播放或通话，可能录音";
    reasons."notifications" = "发送消息通知";
    reasons."xdgOpen" = "调用宿主机默认应用或其他桌面应用";
    reasons.tray = "通过会话总线向桌面托盘注册 StatusNotifierItem";
    reasons."inputMethod" = "Wayland text-input-v3 中文输入上下文";
    reasons."files.download" = "独立下载目录";
    reasons."files.shared" = "读取待上传或发送的共享文件";
    reasons."files.import" = "读取指定文件";
    reasons."files.export" = "保存接收的文件";
  };
}
