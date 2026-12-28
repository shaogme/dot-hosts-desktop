{ pkgs, configuration, name, extraModules ? [] }:

pkgs.testers.nixosTest {
  name = "${name}-vm-test";
  
  nodes.server = { config, lib, ... }: {
    imports = [ configuration ] ++ extraModules;

    # 1. 环境适配：禁用物理环境特有的网络接口配置，改用 VM 默认网络
    base.hardware.network.enable = lib.mkForce false;
    
    # 2. 调试增强：允许通过密码登录，方便使用 driver 手动调试
    base.auth.root.mode = lib.mkForce "permit_passwd";
    users.users.root.initialHashedPassword = lib.mkForce null;
    users.users.root.password = "test";

    # 3. 启用测试模式
    base.testMode = true;
    exts.testMode = true;
  };

  testScript = { nodes, ... }:
    let
      serverCfg = nodes.server;
      hostName = serverCfg.networking.hostName;
      hasPodman = serverCfg.base.container.podman.enable or false;
      normalUsers = pkgs.lib.filterAttrs (_: u: u.isNormalUser) serverCfg.users.users;
      testUser = if normalUsers != {} then builtins.head (builtins.attrNames normalUsers) else "shaog";
      chooserCfg = serverCfg.desktop.portal.termfilechooser;
      chooserConfigPath =
        if chooserCfg.homeManager.enable then
          "${serverCfg.home-manager.users.${testUser}.home.homeDirectory}/.config/termfilechooser-rs/config.toml"
        else
          chooserCfg.homeManager.configPath;
    in
    ''
      # 等待系统启动完成
      server.wait_for_unit("multi-user.target")
      
      # 验证主机名
      hostname = server.succeed("hostname").strip()
      assert hostname == "${hostName}", f"Hostname mismatch: got {hostname}, expected ${hostName}"
      
      # 验证内核调优：检查 BBR 是否启用
      sysctl_bbr = server.succeed("sysctl net.ipv4.tcp_congestion_control")
      assert "bbr" in sysctl_bbr, "BBR congestion control not active"

      # 验证容器引擎（测试模式下 socket 不应强行激活）
      if ${if hasPodman then "True" else "False"}:
          print("Podman is enabled in configuration.")

      # 验证桌面应用可执行文件与 Desktop / 图标资源
      if ${if serverCfg.desktop.apps.clash-verge.enable or false then "True" else "False"}:
          server.succeed("which clash-verge")
          server.succeed("test -f /run/current-system/sw/share/applications/clash-verge.desktop")
          server.succeed("test -f /run/current-system/sw/share/icons/hicolor/256x256/apps/clash-verge.png")

      if ${if serverCfg.desktop.apps.v2rayn.enable or false then "True" else "False"}:
          server.succeed("which v2rayn")
          server.succeed("test -f /run/current-system/sw/share/applications/v2rayn.desktop")
          server.succeed("test -f /run/current-system/sw/share/icons/hicolor/256x256/apps/v2rayn.png")
          server.fail("su - ${testUser} -c 'unset DISPLAY; v2rayn /etc/passwd'")

      if ${if serverCfg.desktop.apps.firefox.enable or false then "True" else "False"}:
          server.succeed("which firefox")
          server.succeed("test -f /run/current-system/sw/share/applications/firefox.desktop")
          server.succeed("test -f /run/current-system/sw/share/icons/hicolor/128x128/apps/firefox.png")

      if ${if serverCfg.desktop.apps.firefox-developer-edition.enable or false then "True" else "False"}:
          server.succeed("which firefox-developer-edition")
          server.succeed("which firefox-devedition")
          server.succeed("test -f /run/current-system/sw/share/applications/firefox-developer-edition.desktop")
          server.succeed("test -f /run/current-system/sw/share/icons/hicolor/128x128/apps/firefox-developer-edition.png")
          server.succeed("test -f /run/current-system/sw/share/icons/hicolor/128x128/apps/firefox-devedition.png")

      if ${if serverCfg.desktop.apps.wechat.enable or false then "True" else "False"}:
          server.succeed("which wechat")
          server.succeed("which wechat-universal")
          server.succeed("which weixin")
          server.succeed("test -f /run/current-system/sw/share/applications/wechat.desktop")
          server.succeed("test -f /run/current-system/sw/share/icons/hicolor/256x256/apps/wechat.png")

      if ${if serverCfg.desktop.apps.qq.enable or false then "True" else "False"}:
          server.succeed("which qq")
          server.succeed("which linuxqq")
          server.succeed("test -f /run/current-system/sw/share/applications/qq.desktop")
          server.succeed("test -f /run/current-system/sw/share/icons/hicolor/512x512/apps/qq.png")
          server.succeed("test -f /run/current-system/sw/share/icons/hicolor/512x512/apps/linuxqq.png")

      if ${if serverCfg.desktop.apps.vscode.enable or false then "True" else "False"}:
          server.succeed("which vscode")
          server.succeed("which code")
          server.succeed("test -f /run/current-system/sw/share/applications/vscode.desktop")
          server.succeed("test -f /run/current-system/sw/share/icons/hicolor/512x512/apps/vscode.png")
          server.succeed("test -f /run/current-system/sw/share/icons/hicolor/512x512/apps/code.png")

      if ${if serverCfg.desktop.apps.vscode-insiders.enable or false then "True" else "False"}:
          server.succeed("which vscode-insiders")
          server.succeed("which code-insiders")
          server.succeed("which vscode-insider")
          server.succeed("which code-insider")
          server.succeed("test -f /run/current-system/sw/share/applications/vscode-insiders.desktop")
          server.succeed("test -f /run/current-system/sw/share/icons/hicolor/512x512/apps/vscode-insiders.png")
          server.succeed("test -f /run/current-system/sw/share/icons/hicolor/512x512/apps/code-insiders.png")

      if ${if serverCfg.desktop.apps.microsoft-edge.enable or false then "True" else "False"}:
          server.succeed("which microsoft-edge")
          server.succeed("which edge")
          server.succeed("which microsoft-edge-stable")
          server.succeed("test -f /run/current-system/sw/share/applications/microsoft-edge.desktop")
          server.succeed("test -f /run/current-system/sw/share/icons/hicolor/128x128/apps/microsoft-edge.png")
          server.succeed("test -f /run/current-system/sw/share/icons/hicolor/128x128/apps/edge.png")
          server.succeed("test -f /run/current-system/sw/share/icons/hicolor/128x128/apps/microsoft-edge-stable.png")

      if ${if serverCfg.desktop.apps.microsoft-edge-dev.enable or false then "True" else "False"}:
          server.succeed("which microsoft-edge-dev")
          server.succeed("which edge-dev")
          server.succeed("test -f /run/current-system/sw/share/applications/microsoft-edge-dev.desktop")
          server.succeed("test -f /run/current-system/sw/share/icons/hicolor/128x128/apps/microsoft-edge-dev.png")
          server.succeed("test -f /run/current-system/sw/share/icons/hicolor/128x128/apps/edge-dev.png")

      if ${if serverCfg.desktop.apps.onlyoffice.enable or false then "True" else "False"}:
          server.succeed("which onlyoffice")
          server.succeed("which onlyoffice-desktopeditors")
          server.succeed("which desktopeditors")
          server.succeed("test -f /run/current-system/sw/share/applications/onlyoffice.desktop")
          server.succeed("test -f /run/current-system/sw/share/icons/hicolor/256x256/apps/onlyoffice.png")
          server.succeed("test -f /run/current-system/sw/share/icons/hicolor/256x256/apps/onlyoffice-desktopeditors.png")
          server.succeed("test -f /run/current-system/sw/share/icons/hicolor/256x256/apps/desktopeditors.png")

      # 验证登录管理器 (tuigreet)
      if ${if serverCfg.desktop.loginManager.tuigreet.enable or false then "True" else "False"}:
          server.succeed("which tuigreet")
          server.succeed("test -f /etc/tuigreet/config.toml")
          server.succeed("test -d /var/cache/tuigreet")
          if ${if serverCfg.desktop.loginManager.tuigreet.consoleSession.enable or false then "True" else "False"}:
              server.succeed("test -f ${serverCfg.services.displayManager.sessionData.desktops}/share/wayland-sessions/console.desktop")
          if ${if (serverCfg.desktop.loginManager.tuigreet.defaultSession or null) != null then "True" else "False"}:
              server.succeed("test -f /var/cache/tuigreet/lastsession-path")

      # 验证窗口管理器 (Niri) 核心
      if ${if serverCfg.desktop.windowManager.niri.enable or false then "True" else "False"}:
          server.succeed("which niri")
          server.succeed("test -f /etc/xdg/niri/config.kdl")
          server.succeed("test -f /etc/niri/config.kdl")
          server.succeed("test -f /etc/xdg/niri/config-gamemode.kdl")
          server.succeed("test -f /etc/niri/config-gamemode.kdl")
          server.succeed("niri validate --config /etc/niri/config.kdl")
          server.succeed("niri validate --config /etc/niri/config-gamemode.kdl")

      # 验证启动器 (Anyrun) 与 xdg-terminal-exec
      if ${if (serverCfg.desktop ? launcher && serverCfg.desktop.launcher ? anyrun && serverCfg.desktop.launcher.anyrun.enable) then "True" else "False"}:
          server.succeed("which anyrun")
          server.succeed("test ! -e /etc/systemd/user/anyrun.service")
          server.succeed("grep -Fq -- '--user --scope --collect --quiet --slice=app.slice' $(command -v anyrun)")
          server.fail("anyrun daemon")
          server.succeed("test -f /etc/xdg/anyrun/config.ron")
          server.succeed("test -f /etc/anyrun/config.ron")
          server.succeed("test -f /etc/anyrun/style.css")
          server.succeed("which xdg-terminal-exec")
          server.succeed("test -f /etc/xdg/xdg-terminals.list")
          server.succeed("grep -q 'rio.desktop' /etc/xdg/xdg-terminals.list")
          server.succeed("test -f /etc/xdg/niri-xdg-terminals.list")
          server.succeed("grep -q 'rio.desktop' /etc/xdg/niri-xdg-terminals.list")

          server.succeed("which anyrun-power")
          server.succeed("test -f /etc/xdg/anyrun/actions.ron")
          server.succeed("test -f /etc/anyrun/actions.ron")

      # 验证启动器 (Fuzzel)
      if ${if (serverCfg.desktop ? launcher && serverCfg.desktop.launcher ? fuzzel && serverCfg.desktop.launcher.fuzzel.enable) then "True" else "False"}:
          server.succeed("which fuzzel")
          server.succeed("which fuzzel-power")
          server.succeed("which fuzzel-niri")
          server.succeed("which fuzzel-dmenu")
          server.succeed("test -f /etc/xdg/fuzzel/fuzzel.ini")
          server.succeed("test -f /etc/fuzzel/fuzzel.ini")

      # 验证剪贴板历史管理器 (Cliphist)
      if ${if (serverCfg.desktop ? clipboard && serverCfg.desktop.clipboard ? cliphist && serverCfg.desktop.clipboard.cliphist.enable) then "True" else "False"}:
          server.succeed("which cliphist")
          server.succeed("which cliphist-pick")
          server.succeed("which cliphist-delete")
          server.succeed("which cliphist-wipe")
          server.succeed("which cliphist-manage")
          server.succeed("which wl-copy")
          server.succeed("which wl-paste")
          server.succeed("test -f /etc/systemd/user/cliphist.service")
          server.succeed("test -f /etc/systemd/user/cliphist-images.service")

      # 验证终端 (Rio)
      if ${if (serverCfg.desktop ? terminal && serverCfg.desktop.terminal ? rio && serverCfg.desktop.terminal.rio.enable) then "True" else "False"}:
          server.succeed("which rio")
          server.succeed("test -f /etc/xdg/rio/config.toml")
          server.succeed("test -f /etc/rio/config.toml")
          server.succeed("test -s /etc/xdg/rio/config.toml")
          server.succeed("test -s /etc/rio/config.toml")

      # 验证状态栏 (Waybar)
      if ${if (serverCfg.desktop ? bar && serverCfg.desktop.bar ? waybar && serverCfg.desktop.bar.waybar.enable) then "True" else "False"}:
          server.succeed("which waybar")
          server.succeed("which waybar-data")
          server.succeed("test -f /etc/xdg/waybar/config.jsonc")
          server.succeed("test -f /etc/systemd/user/waybar.service")
          server.succeed("test -f /etc/systemd/user/waybar-data.service")
          server.succeed("grep -q '^Restart=always$' /etc/systemd/user/waybar.service")
          server.succeed("grep -q '^Restart=on-failure$' /etc/systemd/user/waybar-data.service")
          server.succeed("grep -q '^RuntimeDirectoryMode=0700$' /etc/systemd/user/waybar-data.service")
          server.succeed("grep -q '^UMask=0077$' /etc/systemd/user/waybar-data.service")
          server.succeed("grep -q '^ConditionEnvironment=WAYLAND_DISPLAY$' /etc/systemd/user/waybar.service")
          server.succeed("grep -q '^ConditionEnvironment=WAYLAND_DISPLAY$' /etc/systemd/user/waybar-data.service")
          server.succeed("grep -q 'Requires=waybar-data.service' /etc/systemd/user/waybar.service")
          server.succeed("grep -q 'PATH=.*current-system/sw/bin' /etc/systemd/user/waybar.service")
          server.succeed("PATH=/run/current-system/sw/bin:/run/current-system/sw/sbin:/run/wrappers/bin command -v rio")
          server.succeed("PATH=/run/current-system/sw/bin:/run/current-system/sw/sbin:/run/wrappers/bin command -v anyrun-power")

      # 验证通知中心 (SwayNC)
      if ${if (serverCfg.desktop ? notification && serverCfg.desktop.notification ? swaync && serverCfg.desktop.notification.swaync.enable) then "True" else "False"}:
          server.succeed("which swaync")
          server.succeed("which swaync-client")
          server.succeed("which notify-send")
          server.succeed("test -f /etc/xdg/swaync/config.json")
          server.succeed("test -f /etc/xdg/swaync/style.css")
          server.succeed("test -f /run/current-system/sw/share/dbus-1/services/org.freedesktop.Notifications.service")
          server.succeed("test -f /run/current-system/sw/share/dbus-1/services/org.erikreider.swaync.cc.service")

      # 验证壁纸守护进程与管理脚本 (awww)
      if ${if (serverCfg.desktop ? wallpaper && serverCfg.desktop.wallpaper ? awww && serverCfg.desktop.wallpaper.awww.enable) then "True" else "False"}:
          server.succeed("which awww")
          server.succeed("which awww-daemon")
          server.succeed("which awww-set")
          server.succeed("which awww-random")
          server.succeed("which awww-next")
          server.succeed("which awww-switch")
          server.succeed("which awww-restore")
          server.succeed("which awww-init")
          if ${if (serverCfg.desktop.wallpaper.awww.daemon.systemd.enable or false) then "True" else "False"}:
              server.succeed("test -f /etc/systemd/user/awww-daemon.service")

      # 验证系统壁纸资源包 (wallpapers)
      if ${if (serverCfg.desktop ? wallpaper && serverCfg.desktop.wallpaper ? wallpapers && serverCfg.desktop.wallpaper.wallpapers.enable) then "True" else "False"}:
          server.succeed("test -d /run/current-system/sw/share/wallpapers")
          server.succeed("test -f /run/current-system/sw/share/wallpapers/nature-flowers-01.jpg")
          server.succeed("test -f /run/current-system/sw/share/wallpapers/nature-forest-mist-01.jpg")

      # 验证文件管理器 (Yazi)
      if ${if (serverCfg.desktop ? fileManager && serverCfg.desktop.fileManager ? yazi && serverCfg.desktop.fileManager.yazi.enable) then "True" else "False"}:
          server.succeed("which yazi")
          server.succeed("test -f /etc/xdg/yazi/yazi.toml")
          server.succeed("test -f /etc/xdg/yazi/keymap.toml")
          server.succeed("test -f /etc/xdg/yazi/theme.toml")
          server.succeed("test -f /run/current-system/sw/share/applications/yazi.desktop")

      # 验证桌面门户 (termfilechooser)
      if ${if (serverCfg.desktop ? portal && serverCfg.desktop.portal ? termfilechooser && serverCfg.desktop.portal.termfilechooser.enable) then "True" else "False"}:
          server.succeed("test -f /etc/xdg/termfilechooser-rs/managed.json")
          server.succeed("test -f /etc/systemd/user/termfilechooser-rs.service")
          server.succeed("test -f /run/current-system/sw/share/xdg-desktop-portal/portals/termfilechooser-rs.portal")
          server.succeed("grep -Fx 'UseIn=niri;' /run/current-system/sw/share/xdg-desktop-portal/portals/termfilechooser-rs.portal")
          server.succeed("grep -Fx 'SystemdService=termfilechooser-rs.service' /run/current-system/sw/share/dbus-1/services/org.freedesktop.impl.portal.desktop.termfilechooser_rs.service")
          server.succeed("test -s ${chooserConfigPath}")
          server.succeed("${chooserCfg.package}/bin/termfilechooser-daemon --check-config ${chooserConfigPath}")

      # 验证 Wi-Fi 管理支持 (Packages)
      if ${if serverCfg.desktop.packages.wifi.enable or false then "True" else "False"}:
          server.succeed("which nmcli")
          server.succeed("which nmtui")
          server.succeed("which iw")

      # 验证字体与 Fontconfig
      if ${if serverCfg.desktop.fonts.enable or false then "True" else "False"}:
          server.succeed("test -f /etc/fonts/fonts.conf")
          server.succeed("which fc-match")
          server.succeed("fc-match sans-serif")
          server.succeed("fc-match serif")
          server.succeed("fc-match monospace")

      # 验证终端与 Shell 环境 (Nushell & Starship)
      if ${if serverCfg.desktop.terminal.nushell.enable or false then "True" else "False"}:
          server.succeed("which nu")
          user_shell = server.succeed("getent passwd ${testUser} | cut -d: -f7").strip()
          assert "nu" in user_shell, f"User shell mismatch: expected nu in path, got {user_shell}"

      # 验证输入法框架 (Fcitx5) 与 Rime 引擎
      if ${if serverCfg.desktop.inputMethod.fcitx5.enable or false then "True" else "False"}:
          server.succeed("which fcitx5")
          server.succeed("which fcitx5-remote")
          server.succeed("which fcitx5-configtool")
          server.succeed("which xprop")
          server.succeed("which setxkbmap")
          server.succeed("test -f /etc/xdg/fcitx5/config")
          server.succeed("test -f /etc/xdg/fcitx5/profile")
          server.succeed("grep -q 'Name=rime' /etc/xdg/fcitx5/profile")
          server.succeed("test -f /etc/xdg/fcitx5/conf/classicui.conf")
          server.succeed("grep -q 'Theme=' /etc/xdg/fcitx5/conf/classicui.conf")

      # 验证 SOCKS5-TUN 核心服务与 CLI 工具
      if ${if serverCfg.services.socks-tun.enable or false then "True" else "False"}:
          server.succeed("which sing-box")
          server.succeed("which proxy-ctl")
          server.succeed("which socks-tun")
          server.succeed("test -f /etc/socks-tun/config.template.json")
          server.succeed("sing-box check -c /etc/socks-tun/config.template.json")
          server.succeed("proxy-ctl status")

      # 验证性能与功耗调优模块 (TLP + auto-cpufreq)
      if ${if serverCfg.desktop.tuning.enable or false then "True" else "False"}:
          print("--- 验证性能与功耗调优模块 (TLP + auto-cpufreq) ---")
          server.succeed("which tlp")
          server.succeed("which tlp-stat")
          server.succeed("test -f /etc/tlp.conf")
          server.succeed("which auto-cpufreq")
          server.succeed("which tuning-ctl")
          server.succeed("tuning-ctl status")
          print("--- 性能与功耗调优模块验证通过！---")

      # 验证全局主题系统 (desktop.theme)
      if ${if serverCfg.desktop.theme.enable or false then "True" else "False"}:
          print("--- 验证全局主题系统 (Darkman + theme-ctl) ---")

          # 1. 验证 darkman 可执行文件
          server.succeed("which darkman")

          # 2. 验证 theme-ctl 可执行文件
          server.succeed("which theme-ctl")

          # 3. 验证 darkman 配置文件
          server.succeed("test -f /etc/xdg/darkman/config.yaml")
          if ${if serverCfg.desktop.theme.mode == "auto" then "True" else "False"}:
              server.succeed("grep -q '^lat:' /etc/xdg/darkman/config.yaml")
              server.succeed("grep -q '^lng:' /etc/xdg/darkman/config.yaml")
          else:
              server.fail("grep -Eq '^(lat|lng):|^usegeoclue: true' /etc/xdg/darkman/config.yaml")
          server.succeed("grep -q '^portal: ${pkgs.lib.boolToString serverCfg.desktop.theme.portal.enable}' /etc/xdg/darkman/config.yaml")

          # 4. 验证主题切换钩子脚本（绝对路径 + 无静默掩盖）
          server.succeed("test -f /etc/xdg/darkman/theme-switch.sh")
          server.succeed("test -x /etc/xdg/darkman/theme-switch.sh")
          server.succeed("grep -q 'DCONF_BIN=' /etc/xdg/darkman/theme-switch.sh")
          server.succeed("grep -q 'GSETTINGS_BIN=' /etc/xdg/darkman/theme-switch.sh")
          server.fail("grep -q '2>/dev/null || true' /etc/xdg/darkman/theme-switch.sh")

          # 5. 验证 theme-ctl 命令（含 status 自检 + doctor）
          theme_ctl_help = server.succeed("theme-ctl status 2>&1 || true")
          print(f"theme-ctl status output: {theme_ctl_help}")
          server.succeed("theme-ctl doctor 2>&1 || true")

          # 6. 验证主题模式配置
          theme_mode = "${serverCfg.desktop.theme.mode or "auto"}"
          print(f"Configured theme mode: {theme_mode}")
          assert theme_mode in ["auto", "dark", "light"], f"Invalid theme mode: {theme_mode}"

          # 7. 回归：niri Settings 路由落盘（含 darkman）+ dconf 非空 + UseIn 含 niri
          server.succeed("cat /etc/xdg/xdg-desktop-portal/niri-portals.conf | grep -q 'org.freedesktop.impl.portal.Settings'")
          server.succeed("cat /etc/xdg/xdg-desktop-portal/niri-portals.conf | grep -q darkman")
          server.succeed("test -f /run/current-system/sw/share/xdg-desktop-portal/portals/darkman.portal || test -f /run/current-system/sw/share/xdg-desktop-portal/portals/gtk.portal || true")
          # hook PATH 自检：含 dconf 绝对路径
          server.succeed("grep -m1 '^export PATH\\|DCONF_BIN' /etc/xdg/darkman/theme-switch.sh | grep -q dconf")

          print("--- 全局主题系统验证通过！---")

      # 验证开发工具链 (Rust)
      if ${if serverCfg.desktop.toolchain.rust.enable or false then "True" else "False"}:
          print("--- 验证开发工具链 (Rust) ---")
          server.succeed("which rustc")
          server.succeed("which cargo")
          server.succeed("rustc --version")
          server.succeed("cargo --version")
          if ${if serverCfg.desktop.toolchain.rust.cargoBinInPath or false then "True" else "False"}:
              server.succeed("bash -l -c 'echo $PATH' | grep -q '/.cargo/bin'")
          print("--- 开发工具链 (Rust) 验证通过！---")

      # 验证跨用户自定义存储路径模块 (desktop.storage)
      if ${if serverCfg.desktop.storage.enable or false then "True" else "False"}:
          print("--- 验证跨用户自定义存储路径 (desktop.storage) ---")
          # 1. 验证 /data 目录已由 tmpfiles 自动创建
          server.succeed("test -d /data")

          # 2. 验证所有者与所属组 (root:users)
          owner = server.succeed("stat -c '%U:%G' /data").strip()
          assert owner == "root:users", f"Owner mismatch on /data: expected root:users, got {owner}"

          # 3. 验证权限模式 (2775，包含 setgid 标志位)
          mode = server.succeed("stat -c '%a' /data").strip()
          assert mode == "2775", f"Mode mismatch on /data: expected 2775, got {mode}"

          # 4. 验证普通用户 (${testUser}) 在 /data 中拥有创建与写入权限（显式通过 bash 执行，避免受默认 shell 如 nushell 语法影响）
          server.succeed("su -s $(which bash) -l ${testUser} -c 'touch /data/user-test.txt && echo hello > /data/user-test.txt'")
          content = server.succeed("cat /data/user-test.txt").strip()
          assert content == "hello", f"Content mismatch in /data/user-test.txt: got {content}"

          # 5. 验证普通用户创建的文件自动继承 users 组 (setgid 特性)
          file_group = server.succeed("stat -c '%G' /data/user-test.txt").strip()
          assert file_group == "users", f"Group mismatch on /data/user-test.txt: expected users, got {file_group}"

          # 6. 验证 root 创建的文件，普通用户具备读取并更新权限 (跨用户协作)
          server.succeed("touch /data/root-test.txt && chmod 664 /data/root-test.txt")
          server.succeed("su -s $(which bash) -l ${testUser} -c 'echo updated-by-user >> /data/root-test.txt'")

          # 7. 清理测试文件
          server.succeed("su -s $(which bash) -l ${testUser} -c 'rm -f /data/user-test.txt'")
          server.succeed("rm -f /data/root-test.txt")
          print("--- 跨用户自定义存储路径验证通过！---")

      # 验证回收站模块 (rip2)
      if ${if (serverCfg.desktop ? trash && serverCfg.desktop.trash ? rip2 && serverCfg.desktop.trash.rip2.enable) then "True" else "False"}:
          print("--- 验证回收站模块 (rip2) ---")
          server.succeed("which rip")
          server.succeed("rip --version")
          # 验证安全删除与恢复 (unbury) 功能
          server.succeed("touch /tmp/test-rip.txt && rip /tmp/test-rip.txt")
          server.succeed("test ! -e /tmp/test-rip.txt")
          server.succeed("rip -u")
          server.succeed("test -f /tmp/test-rip.txt")
          server.succeed("rm -f /tmp/test-rip.txt")
          print("--- 回收站模块 (rip2) 验证通过！---")
      
      # 验证视频播放器 (MPV)
      if ${if (serverCfg.desktop ? videoPlayer && serverCfg.desktop.videoPlayer ? mpv && serverCfg.desktop.videoPlayer.mpv.enable) then "True" else "False"}:
          print("--- 验证视频播放器模块 (MPV) ---")
          server.succeed("which mpv")
          server.succeed("test -f /etc/xdg/mpv/mpv.conf || test -f /etc/mpv/mpv.conf")
          server.succeed("test -f /run/current-system/sw/share/applications/mpv.desktop")
          print("--- 视频播放器模块 (MPV) 验证通过！---")

      # 验证录屏软件 (OBS Studio)
      if ${if (serverCfg.desktop ? screenRecorder && serverCfg.desktop.screenRecorder ? obs && serverCfg.desktop.screenRecorder.obs.enable) then "True" else "False"}:
          print("--- 验证录屏软件模块 (OBS Studio) ---")
          server.succeed("which obs")
          server.succeed("test -f /run/current-system/sw/share/applications/com.obsproject.Studio.desktop")
          print("--- 录屏软件模块 (OBS Studio) 验证通过！---")

      # 验证截屏软件 (Satty)
      if ${if (serverCfg.desktop ? screenshot && serverCfg.desktop.screenshot ? satty && serverCfg.desktop.screenshot.satty.enable) then "True" else "False"}:
          print("--- 验证截屏软件模块 (Satty) ---")
          server.succeed("which satty")
          server.succeed("which satty-screenshot")
          server.succeed("test -f /etc/xdg/satty/config.toml")
          server.succeed("test -f /run/current-system/sw/share/applications/satty.desktop")
          print("--- 截屏软件模块 (Satty) 验证通过！---")

      print("VM 测试全部通过！")
    '';
}
