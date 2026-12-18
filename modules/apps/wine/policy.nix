{
  id = "wine";
  state.homeDirs = [
    "wineprefix"
    "Downloads"
    "Games"
    ".cache/winetricks"
  ];
  entries.app = {
    required.display = "x11";
    optional.graphics = [ "render" ];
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
    reasons."graphics" = "GPU 加速渲染";
    reasons."files.import" = "读取指定文件";
    reasons."files.download" = "独立下载目录";
    reasons."files.games" = "游戏安装目录";
  };
}
