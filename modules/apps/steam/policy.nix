{
  id = "steam";
  state.homeDirs = [
    ".local/share/Steam"
    ".steam"
    ".cache"
  ];
  entries.app = {
    bus.own = [
      {
        kind = "namespace";
        base = "com.steampowered.PressureVessel.LaunchAlongsideSteam";
      }
    ];
    optional.portal = [ "desktop" ];
    reasons.portal = "读取桌面配色并接收深浅色切换通知";
    optional.fileChooser = [ "desktop" ];
    reasons.fileChooser = "向桌面文件选择器请求单项文档授权";
    repeatOpen.strategy = "reuse-sandbox";
    optIn = true;
    required.display = "x11";
    required.network = "host";
    required.audio = "pulse";
    required.nested = "user";
    required.graphics = "render";
    required.drivers32 = "enabled";
    optional.fonts = [ "system" ];
    optional.xdgOpen = [ "host" ];
    optional.tray = [ "status-notifier" ];
    optional.gamepad = [ "joystick" ];
    reasons.tray = "通过会话总线向桌面托盘注册状态项";
    reasons.gamepad = "单个已识别的游戏手柄";
    optional.files.library = {
      kind = "directory";
      modes = [ "rw" ];
    };
    reasons."display" = "X11 图形界面，共享显示有跨窗口风险";
    reasons."network" = "连接远程服务或下载依赖";
    reasons."audio" = "媒体播放或通话，可能录音";
    reasons."nested" = "内部沙箱或隔离构建";
    reasons."graphics" = "GPU 加速渲染";
    reasons."drivers32" = "32 位游戏渲染";
    reasons."fonts" = "读取系统统一字体包以渲染 Steam 界面与游戏";
    reasons."xdgOpen" = "调用宿主机默认应用或其他桌面应用";
    reasons."files.library" = "指定游戏库";
    schemes = [
      "steam"
      "steamlink"
    ];
  };
  entries.steam-run = {
    domain = "steam-run";
    launcherName = "steam-run";
    repeatOpen.strategy = "independent";
    optIn = true;
    optional.display = [
      "wayland"
      "wayland-x11"
      "x11"
    ];
    reasons.display = "运行需要图形界面的 Steam 兼容程序，并显示应用内文件选择器";
    optional.fileChooser = [ "desktop" ];
    reasons.fileChooser = "向桌面文件选择器请求单项文档授权";
    optional.fonts = [ "system" ];
    reasons.fonts = "读取系统统一字体包以渲染运行程序界面";
  };
}
