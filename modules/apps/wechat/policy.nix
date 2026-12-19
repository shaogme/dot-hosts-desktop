{
  id = "wechat";
  state.homeDirs = [
    "Downloads"
    ".xwechat"
    "Documents/WeChat_Data"
    "xwechat_files"
  ];
  entries.app = {
    required.display = "x11";
    required.network = "host";
    optional.graphics = [ "render" ];
    optional.fonts = [ "system" ];
    optional.tray = [ "status-notifier" ];
    optional.audio = [ "pulse" ];
    optional.notifications = [ "notify" ];
    optional.inputMethod = [ "fcitx" ];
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
    reasons."display" = "X11 图形界面，共享显示有跨窗口风险";
    reasons."network" = "连接远程服务或下载依赖";
    reasons."graphics" = "GPU 加速界面渲染";
    reasons."fonts" = "读取系统统一字体包以渲染界面与消息";
    reasons.tray = "通过会话总线向桌面托盘注册状态项";
    reasons."audio" = "媒体播放或通话，可能录音";
    reasons."notifications" = "发送消息通知";
    reasons."inputMethod" = "中文输入上下文";
    reasons."files.download" = "独立下载目录";
    reasons."files.shared" = "读取待上传或发送的共享文件";
    reasons."files.import" = "读取指定文件";
    reasons."files.export" = "保存接收的文件";
  };
}
