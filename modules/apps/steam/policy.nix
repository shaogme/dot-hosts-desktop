let
  launcher = {
    kind = "namespace";
    base = "com.steampowered.PressureVessel.LaunchAlongsideSteam";
  };
  a11yBus = { kind = "exact"; base = "org.a11y.Bus"; };

  steamEntry = {
    # own 只允许注册服务名，SteamRT 客户端还需发现并调用启动服务。
    bus.own = [ launcher ];
    # 仅公开实例 owner，供同一代理中的 SteamRT peers 把 launcher 名称解析为 unique name。
    bus.see = [ launcher ];
    # 保留按名称启动和枚举的兼容权限。SteamRT3 自行启动并注册 .Instance<PID>。
    # 它还会通过 ListActivatableNames 发现服务，因此只对这个服务族开放枚举。
    bus.activation.start = [ launcher a11yBus ];
    bus.activation.list = [ launcher ];
    # pressure-vessel 仅需查询辅助功能总线地址；GDBus 可能先按需启动该服务。
    bus.client_calls = [
      {
        name = a11yBus;
        path = { kind = "exact"; value = "/org/a11y/bus"; };
        interface = "org.a11y.Bus";
        member = "GetAddress";
      }
    ];
    bus.inbound.peer = {
      method_calls = [
        {
          sender.kind = "unique";
          destination = launcher;
          path = { kind = "exact"; value = "/com/steampowered/PressureVessel/Launcher1"; };
          interface = "com.steampowered.PressureVessel.Launcher1";
          member = "Launch";
          signature = "ayaaya{uh}a{ss}ua{sv}";
        }
        {
          sender.kind = "unique";
          destination = launcher;
          path = { kind = "exact"; value = "/com/steampowered/PressureVessel/Launcher1"; };
          interface = "com.steampowered.PressureVessel.Launcher1";
          member = "SendSignal";
          signature = "uub";
        }
      ];
      unicast_signals = [
        {
          sender = launcher;
          destination.kind = "unique";
          path = { kind = "exact"; value = "/com/steampowered/PressureVessel/Launcher1"; };
          interface = "com.steampowered.PressureVessel.Launcher1";
          member = "ProcessExited";
          signature = "uu";
        }
      ];
    };

    required.display = "x11";
    required.network = "host";
    required.audio = "pulse";
    required.nested = "user";
    required.graphics = "render";
    required.drivers32 = "enabled";

    optional.portal = [ "desktop" ];
    optional.fileChooser = [ "desktop" ];
    optional.fonts = [ "system" ];
    optional.xdgOpen = [ "host" ];
    optional.tray = [ "status-notifier" ];
    optional.gamepad = [ "joystick" ];
    optional.files.library = {
      kind = "directory";
      modes = [ "rw" ];
    };

    reasons.display = "X11 图形界面，共享显示有跨窗口风险";
    reasons.network = "连接远程服务或下载依赖";
    reasons.audio = "媒体播放或通话，可能录音";
    reasons.nested = "Steam 运行时内部沙箱";
    reasons.graphics = "GPU 加速渲染";
    reasons.drivers32 = "32 位游戏渲染";
    reasons.portal = "读取桌面配色并接收深浅色切换通知";
    reasons.fileChooser = "向桌面文件选择器请求单项文档授权";
    reasons.fonts = "读取系统统一字体包以渲染 Steam 界面与游戏";
    reasons.xdgOpen = "调用宿主机默认应用或其他桌面应用";
    reasons.tray = "通过会话总线向桌面托盘注册状态项";
    reasons.gamepad = "单个已识别的游戏手柄";
    reasons."files.library" = "指定游戏库";

    schemes = [
      "steam"
      "steamlink"
    ];
  };
in
{
  id = "steam";
  state.homeDirs = [
    ".local/share/Steam"
    ".steam"
    ".cache"
    "Games"
  ];

  entries.app = steamEntry // {
    repeatOpen.strategy = "reuse-sandbox";
    optIn = true;
  };

  entries.steam-run = steamEntry // {
    domain = "steam-run";
    launcherName = "steam-run";
    repeatOpen.strategy = "independent";
    optIn = true;
  };
}
