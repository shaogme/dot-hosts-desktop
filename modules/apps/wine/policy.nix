let
  wineEntry = {
    optional.portal = [ "desktop" ];
    reasons.portal = "读取桌面配色并接收深浅色切换通知";
    optional.fileChooser = [ "desktop" ];
    reasons.fileChooser = "向桌面文件选择器请求单项文档授权";
    repeatOpen.strategy = "independent";
    required.audio = "pulse";
    reasons.audio = "Windows 程序播放和录制音频";
    required.display = "x11";
    optional.network = [ "host" ];
    optional.graphics = [ "render" ];
    optional.fonts = [ "system" ];
    optional.xdgOpen = [ "host" ];
    optional.files.import = {
      kind = "file";
      modes = [ "ro" ];
    };
    optional.files.download = {
      kind = "directory";
      modes = [
        "ro"
        "rw"
      ];
    };
    optional.files.games = {
      kind = "directory";
      modes = [
        "ro"
        "rw"
      ];
    };
    reasons."display" = "X11 图形界面，共享显示有跨窗口风险";
    reasons."network" = "连接远程服务或下载依赖";
    reasons."graphics" = "GPU 加速渲染";
    reasons."fonts" = "读取系统统一字体包以渲染 Windows 程序";
    reasons."xdgOpen" = "调用宿主机默认应用或其他桌面应用";
    reasons."files.import" = "读取指定文件";
    reasons."files.download" = "独立下载目录";
    reasons."files.games" = "游戏安装目录";
  };
in
{
  id = "wine";
  state.homeDirs = [
    "wineprefix"
    "Downloads"
    "Games"
    ".cache/winetricks"
  ];
  entries.app = wineEntry;
  entries.shell = wineEntry;
}
