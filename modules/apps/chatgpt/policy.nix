{
  id = "chatgpt";
  sandboxIdentity = {
    name = "chatgpt";
    home = "/home/chatgpt";
    privateStore = true;
  };
  state.homeDirs = [ ];
  entries.app = {
    optional.portal = [ "desktop" ];
    reasons.portal = "读取桌面配色并接收深浅色切换通知";
    optional.fileChooser = [ "desktop" ];
    reasons.fileChooser = "向桌面文件选择器请求单项文档授权";
    repeatOpen = {
      strategy = "activate-window";
      windowAppIds = [ "chatgpt" ];
    };
    required.display = "wayland";
    required.network = "host";
    required.nested = "user";
    required.graphics = "render";
    required.seccomp = "development";
    optional.notifications = [ "notify" ];
    optional.tray = [ "status-notifier" ];
    optional.xdgOpen = [ "host" ];
    optional.inputMethod = [ "fcitx" ];
    optional.fonts = [ "system" ];
    optional.files.project = {
      kind = "directory";
      modes = [
        "ro"
        "rw"
      ];
    };
    optional.files.shared = {
      kind = "directory";
      modes = [ "ro" ];
    };
    reasons."display" = "Wayland 图形界面";
    reasons."network" = "连接远程服务或下载依赖";
    reasons."nested" = "内部沙箱或隔离构建";
    reasons."graphics" = "GPU 加速渲染";
    reasons."xdgOpen" = "调用宿主机默认应用或其他桌面应用";
    reasons."seccomp" = "限制开发进程的内核调用";
    reasons."notifications" = "接收应用通知";
    reasons.tray = "通过会话总线向桌面托盘注册 StatusNotifierItem";
    reasons."inputMethod" = "Fcitx 中文输入上下文";
    reasons."fonts" = "读取系统统一字体包以渲染界面与文档";
    reasons."files.project" = "编辑指定项目";
    reasons."files.shared" = "读取待上传或发送的共享文件";
    schemes = [ "codex" ];
  };
  entries.shell = {
    repeatOpen.strategy = "independent";
    optional.fileChooser = [ "desktop" ];
    required = {
      network = "host";
      nested = "user";
      seccomp = "development";
    };
    optional.files.project = {
      kind = "directory";
      modes = [
        "ro"
        "rw"
      ];
    };
    optional.files.shared = {
      kind = "directory";
      modes = [ "ro" ];
    };
    reasons = {
      network = "开发依赖";
      nested = "严格构建";
      seccomp = "限制内核调用";
      fileChooser = "向桌面文件选择器请求单项文档授权";
      "files.project" = "编辑指定项目";
      "files.shared" = "读取待上传或发送的共享文件";
    };
  };
  entries.container = {
    repeatOpen.strategy = "independent";
    optIn = true;
    required = {
      network = "host";
      nested = "user";
      seccomp = "development";
      cgroup = "read";
      tun = "device";
    };
    reasons = {
      network = "容器联网";
      nested = "容器命名空间";
      seccomp = "限制内核调用";
      cgroup = "读取容器资源限制";
      tun = "容器虚拟网络";
    };
  };
  entries.vm = {
    repeatOpen.strategy = "independent";
    optIn = true;
    required = {
      seccomp = "development";
      kvm = "device";
    };
    reasons = {
      seccomp = "限制内核调用";
      kvm = "虚拟机加速";
    };
  };
}
