{
  id = "peazip";
  state.homeDirs = [
    ".config/peazip"
    ".local/share/peazip"
    ".cache/peazip"
  ];
  entries.app = {
    required.display = "x11";
    optional.files.import = {
      kind = "file";
      modes = [ "ro" ];
    };
    optional.files.output = {
      kind = "directory";
      modes = [ "rw" ];
    };
    reasons."display" = "X11 图形界面，共享显示有跨窗口风险";
    reasons."files.import" = "读取指定文件";
    reasons."files.output" = "解压输出";
  };
}
