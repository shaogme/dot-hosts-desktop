{
  pkgs,
  lib,
  id,
  settings,
  fhs,
  qtMajor ? null,
  command,
  cwd,
  chooser ? (
    if (settings.hostChooser or null) != null then
      settings.hostChooser
    else
      pkgs.writeShellScriptBin "app-host-chooser" ''
        echo "app-host-chooser: configure a host chooser backend to use app import/export" >&2
        exit 1
      ''
  ),
  env ? { },
  filter ? null,
  desktopCommand ? null,
  wineAliases ? [ ],
  linkerSearchPaths ? [
    "/usr/lib64"
    "/usr/lib32"
    "/usr/lib"
  ],
}:
let
  xdgOpenHelper = import ./xdg-open.nix { inherit pkgs; };
  rustRuntime = import ./rust-runtime.nix { inherit pkgs; };
  busProxyPackage = import ./xdg-dbus-proxy.nix { inherit pkgs; };
  policies = (import ./policy.nix { inherit lib; }).compile id settings;
  regularFileMimeTypes = pkgs.runCommand "managed-app-regular-file-mime-types" { } ''
    ${pkgs.gnugrep}/bin/grep -Ev '^(inode/|x-scheme-handler/|x-content/)' \
      "${pkgs.shared-mime-info}/share/mime/types" > "$out"
  '';
  fileManagerFor =
    entry: policy:
    if policy.fileManager == null then
      null
    else
      let
        backendId = policy.fileManager;
        backend =
          (settings.fileManagers or { }).${backendId}
            or (throw "${id}.${entry}: fileManager backend '${backendId}' is not registered");
        xdgOpen = (policy.permissions.xdgOpen or null) == "host";
        configFor = backend.configFor or null;
        configDirectory = if configFor == null then null else configFor xdgOpen;
        configTarget = backend.configTarget or null;
        runtimePackages = backend.runtimePackages or [ ];
        command = backend.command or (throw "${id}.${entry}: backend '${backendId}' has no command argv");
        executableName =
          backend.executableName
            or (throw "${id}.${entry}: backend '${backendId}' has no executable name");
        defaultOpen = backend.defaultOpen or null;
        defaultOpenExecutableName = if defaultOpen == null then null else "${executableName}-default-open";
        backendEnvironment = lib.concatStringsSep "\n" (
          lib.mapAttrsToList (
            name: value: "export ${lib.escapeShellArg "${name}=${value}"}"
          ) (backend.environment or { })
        );
        launcher = pkgs.writeShellScript "${id}-${entry}-${backendId}-file-manager" ''
          ${backendEnvironment}
          exec ${lib.escapeShellArgs command} "$@"
        '';
        defaultOpenLauncher =
          if defaultOpen == null then
            null
          else
            pkgs.writeShellScript "${id}-${entry}-${backendId}-default-open" ''
              ${backendEnvironment}
              if [ -t 0 ] && [ -t 1 ] && [ -t 2 ]; then
                exec /run/app-bin/${executableName} "$@"
              fi
              exec ${lib.escapeShellArgs defaultOpen.command} "$@"
            '';
        defaultOpenDesktopFile = "${id}-${entry}-default-opener.desktop";
        defaultOpenData =
          if defaultOpen == null then
            null
          else
            pkgs.runCommand "${id}-${entry}-default-opener-data" { } ''
              mkdir -p "$out/share/applications"
              mime_types="$(
                {
                  cat "${regularFileMimeTypes}"
                  printf '%s\n' application/octet-stream inode/directory
                } | sort -u
              )"
              mime_list="$(printf '%s\n' "$mime_types" | tr '\n' ';')"
              {
                printf '%s\n' '[Desktop Entry]'
                printf '%s\n' 'Type=Application'
                printf '%s\n' 'Name=${defaultOpen.desktopName}'
                printf '%s\n' 'Icon=${defaultOpen.icon}'
                printf '%s\n' 'Exec=/run/app-bin/${defaultOpenExecutableName} %F'
                printf '%s\n' 'Terminal=false'
                printf '%s\n' 'NoDisplay=true'
                printf 'MimeType=%s\n' "$mime_list"
              } > "$out/share/applications/${defaultOpenDesktopFile}"
              {
                printf '%s\n' '[Default Applications]'
                while IFS= read -r mime_type; do
                  printf '%s=%s;\n' "$mime_type" '${defaultOpenDesktopFile}'
                done <<EOF
              $mime_types
              EOF
              } > "$out/share/applications/mimeapps.list"
            '';
        tools =
          if runtimePackages == [ ] then
            null
          else
            pkgs.buildEnv {
              name = "${id}-${entry}-${backendId}-file-manager-tools";
              paths = runtimePackages;
              pathsToLink = [ "/bin" ];
            };
      in
      assert command != [ ];
      assert lib.hasPrefix "/nix/store/" (builtins.head command);
      assert configDirectory == null || configTarget != null;
      {
        inherit
          configDirectory
          configTarget
          executableName
          launcher
          defaultOpen
          defaultOpenData
          defaultOpenExecutableName
          defaultOpenLauncher
          runtimePackages
          tools
          ;
        rootPaths = [ (builtins.head command) launcher ]
          ++ lib.optional (configDirectory != null) configDirectory
          ++ lib.optional (tools != null) tools
          ++ runtimePackages
          ++ lib.optional (defaultOpenData != null) defaultOpenData
          ++ lib.optional (defaultOpenLauncher != null) defaultOpenLauncher
          ++ lib.optionals (defaultOpen != null) (
            builtins.filter (argument: lib.hasPrefix "/nix/store/" argument) defaultOpen.command
          )
          ++ (backend.rootPaths or [ ]);
      };
  fileManagerRuntimes = lib.mapAttrs (entry: policy: fileManagerFor entry policy) policies;
  fileChooserFor =
    entry: policy:
    if (policy.permissions.fileChooser or null) != "desktop" then
      null
    else
      let
        backendId = settings.fileChooserBackend or null;
        backend =
          if backendId == null then
            throw "${id}.${entry}: FileChooser permission is enabled but desktop.fileChooser.backend is not configured"
          else
            (settings.fileChooserBackends or { }).${backendId}
              or (throw "${id}.${entry}: FileChooser backend '${backendId}' is not registered");
        command = backend.command or (throw "${id}.${entry}: FileChooser backend '${backendId}' has no command argv");
        executableName = backend.executableName or (throw "${id}.${entry}: FileChooser backend '${backendId}' has no executable name");
        configFor = backend.configFor or null;
        configDirectory = if configFor == null then null else configFor false;
        configTarget = backend.configTarget or null;
        runtimePackages = backend.runtimePackages or [ ];
        tools =
          if runtimePackages == [ ] then null
          else pkgs.buildEnv {
            name = "${id}-${entry}-${backendId}-file-chooser-tools";
            paths = runtimePackages;
            pathsToLink = [ "/bin" ];
          };
      in
      assert command != [ ];
      assert lib.hasPrefix "/nix/store/" (builtins.head command);
      assert configDirectory == null || configTarget != null;
      {
        inherit command executableName configDirectory configTarget runtimePackages tools;
        environment = backend.environment or { };
        capabilities = backend.capabilities or { };
        rootPaths = [ (builtins.head command) ]
          ++ lib.optional (configDirectory != null) configDirectory
          ++ lib.optional (tools != null) tools
          ++ runtimePackages
          ++ (backend.rootPaths or [ ]);
      };
  fileChooserRuntimes = lib.mapAttrs (entry: policy: fileChooserFor entry policy) policies;
  globalGrants = lib.concatMap (
    appId:
    let
      entries = settings.globalActive.${appId};
    in
    lib.concatMap (
      entryName:
      let
        entryPolicy = entries.${entryName};
      in
      lib.mapAttrsToList (grantName: source: {
        id = "${appId}.${entryName}.${grantName}";
        domain = entryPolicy.domain;
        inherit source;
      }) (entryPolicy.grants or { })
    ) (builtins.attrNames entries)
  ) (builtins.attrNames (settings.globalActive or { }));
  enabledEntryCount = lib.foldl' (
    count: appId: count + builtins.length (builtins.attrNames settings.globalActive.${appId})
  ) 0 (builtins.attrNames (settings.globalActive or { }));
  conflictKey =
    grant:
    builtins.toJSON [
      grant.source.base
      grant.source.path
      grant.source.kind
      grant.source.mode
      grant.source.share
      grant.source.device
    ];
  aggregateConflicts =
    grants:
    let
      grouped = lib.foldl' (
        groups: grant:
        let
          key = conflictKey grant;
        in
        groups // { ${key} = (groups.${key} or [ ]) ++ [ grant ]; }
      ) { } grants;
    in
    map (group: {
      ids = map (grant: grant.id) group;
      source = (builtins.head group).source;
    }) (builtins.attrValues grouped);
  linkerLayout = import ./mk-sandboxed-app/mk-linker-layout.nix {
    inherit pkgs lib fhs;
    searchPaths = linkerSearchPaths;
    name = id;
  };
  desktopArgv = desktopCommand;
  fallbackFontPackages = [
    pkgs.dejavu_fonts
    pkgs.noto-fonts-cjk-sans
    pkgs.noto-fonts-color-emoji
  ];
  systemFontPackages = settings.fontPackages or [ ];
  fontConfigSettings = settings.fontConfig or { };
  fontDefaultFamilies = fontConfigSettings.defaultFonts or { };
  fontLocalConf = fontConfigSettings.localConf or "";
  fontConfigConfDirs = map (package: "${package}/etc/fonts/conf.d") (
    fontConfigSettings.confPackages or [ ]
  );
  escapeXml =
    value:
    lib.replaceStrings [ "&" "<" ">" "\"" "'" ] [ "&amp;" "&lt;" "&gt;" "&quot;" "&apos;" ] value;
  fontsFor =
    p:
    let
      fontPackages =
        fallbackFontPackages ++ lib.optionals ((p.fonts or null) == "system") systemFontPackages;
      baseFontsConf = pkgs.makeFontsConf { fontDirectories = fontPackages; };
      fontFamilies = {
        serif = fontDefaultFamilies.serif or [ ];
        sans-serif = fontDefaultFamilies.sansSerif or [ ];
        monospace = fontDefaultFamilies.monospace or [ ];
        emoji = fontDefaultFamilies.emoji or [ ];
      };
      fontAliases =
        lib.concatMapStrings
          (
            family:
            let
              preferred = fontFamilies.${family};
            in
            lib.optionalString (preferred != [ ]) ''
              <alias>
                <family>${escapeXml family}</family>
                <prefer>
                  ${lib.concatMapStringsSep "\n" (name: "<family>${escapeXml name}</family>") preferred}
                </prefer>
              </alias>
            ''
          )
          [
            "serif"
            "sans-serif"
            "monospace"
            "emoji"
          ];
      fontLocalConfFile =
        if (p.fonts or null) == "system" && fontConfigConfDirs == [ ] && fontLocalConf != "" then
          pkgs.writeText "${id}-fontconfig-local.conf" fontLocalConf
        else
          null;
      fontConfigIncludes = lib.concatMapStrings (
        directory: "<include>${directory}</include>\n"
      ) fontConfigConfDirs;
      fontConfigFallbacks = lib.optionalString (fontConfigConfDirs == [ ]) (
        lib.optionalString (fontLocalConfFile != null) "<include>${fontLocalConfFile}</include>\n"
        + fontAliases
      );
    in
    if (p.fonts or null) == "system" then
      pkgs.writeText "${id}-fonts.conf" ''
        <?xml version="1.0"?>
        <!DOCTYPE fontconfig SYSTEM "urn:fontconfig:fonts.dtd">
        <fontconfig>
          <include>${baseFontsConf}</include>
          ${fontConfigIncludes}
          ${fontConfigFallbacks}
        </fontconfig>
      ''
    else
      baseFontsConf;
  storeRootPath =
    path:
    let
      normalized = toString path;
      suffix = lib.removePrefix "/nix/store/" normalized;
      name = builtins.head (lib.splitString "/" suffix);
    in
    assert lib.hasPrefix "/nix/store/" normalized;
    "/nix/store/${name}";
  bootstrapRootsFor =
    entry: policy:
    let
      candidateArgv = command entry;
      fileManager = fileManagerRuntimes.${entry};
      fileChooser = fileChooserRuntimes.${entry};
      rootPaths = [
        (builtins.head candidateArgv)
        (toString (fontsFor policy.permissions))
        linkerLayout
      ]
      ++ lib.optional (
        policy.repeatOpen.strategy == "reuse-sandbox"
      ) "${rustRuntime}/bin/app-instance-runner"
      ++ (if fileManager == null then [ ] else fileManager.rootPaths)
      ++ (if fileChooser == null then [ ] else fileChooser.rootPaths);
    in
    map storeRootPath rootPaths;
  domainBootstrapRoots =
    domain:
    let
      entries = lib.filterAttrs (_: policy: policy.domain == domain) policies;
      roots = lib.concatLists (lib.mapAttrsToList bootstrapRootsFor entries);
    in
    lib.unique (lib.sort builtins.lessThan roots);
  ca = "${pkgs.cacert}/etc/ssl/certs/ca-bundle.crt";
  inputMethodMachineId = pkgs.writeText "${id}-input-method-machine-id" "${
    builtins.substring 0 32 (builtins.hashString "sha256" id)
  }\n";
  exactName = base: {
    kind = "exact";
    inherit base;
  };
  pidIdName = base: {
    kind = "pid_id";
    inherit base;
  };
  exactPath = value: {
    kind = "exact";
    inherit value;
  };
  namespacePath = value: {
    kind = "namespace";
    inherit value;
  };
  call = name: interface: member: path: {
    inherit
      name
      interface
      member
      path
      ;
  };
  portalName = exactName "org.freedesktop.portal.Desktop";
  fcitxName = exactName "org.fcitx.Fcitx5";
  ibusName = exactName "org.freedesktop.IBus";
  fcitxCalls = [
    (call fcitxName "org.fcitx.Fcitx.InputMethod1" "CreateInputContext" (
      exactPath "/org/freedesktop/portal/inputmethod"
    ))
    (call fcitxName "org.fcitx.Fcitx.InputContext1" null null)
  ];
  fcitxBroadcasts = [
    (call fcitxName "org.fcitx.Fcitx.InputContext1" null null)
  ];
  ibusCalls = [
    (call ibusName "org.freedesktop.IBus" "CreateInputContext" (exactPath "/org/freedesktop/IBus"))
    (call ibusName "org.freedesktop.DBus.Properties" "Get" (exactPath "/org/freedesktop/IBus"))
    (call ibusName "org.freedesktop.IBus.InputContext" null (namespacePath "/org/freedesktop/IBus"))
  ];
  ibusBroadcasts = [
    (call ibusName "org.freedesktop.IBus" "GlobalEngineChanged" (exactPath "/org/freedesktop/IBus"))
    (call ibusName "org.freedesktop.IBus.InputContext" null (namespacePath "/org/freedesktop/IBus"))
  ];
  record = owner: kind: source: target: access: reason: {
    inherit
      owner
      kind
      source
      target
      access
      reason
      ;
    id = "${owner}:${target}";
    presence = "required";
  };
  temp = path: record "baseline" "tmpfs" null path "rw" "私有临时空间";
  volume = source: target: record "state" "volume" source target "rw" "持久化私有状态";
  base = [
    (temp "/tmp")
    (temp "/run")
    (temp "/etc")
    (temp "/var/tmp")
    (record "baseline" "kernel" "proc" "/proc" "rw" "私有进程视图")
    (record "baseline" "kernel" "dev" "/dev" "rw" "最小设备集")
    (temp "/dev/shm")
  ];
  phases =
    entry: policy:
    let
      inherit (policy) domain permissions reasons;
      p = permissions;
      repeatOpen = policy.repeatOpen;
      reuseSandbox = repeatOpen.strategy == "reuse-sandbox";
      fileManager = fileManagerRuntimes.${entry};
      fileChooserBackendRuntime = fileChooserRuntimes.${entry};
      sandboxIdentity = policy.sandboxIdentity;
      fileManagerEnabled = fileManager != null;
      display = p.display or null;
      xdgOpen = (p.xdgOpen or null) == "host";
      fileChooser = (p.fileChooser or null) == "desktop";
      localDefaultOpenEnabled = fileManagerEnabled && fileManager.defaultOpen != null;
      xdgOpenExecutable =
        if !xdgOpen then
          null
        else if localDefaultOpenEnabled then
          pkgs.writeShellScript "${id}-${entry}-xdg-open-local" ''
            exec ${rustRuntime}/bin/xdg-open-portal \
              --local-handler /run/app-bin/${fileManager.defaultOpenExecutableName} -- "$@"
          ''
        else
          "${xdgOpenHelper}/bin/xdg-open";
      home = sandboxIdentity.home;
      downloadGrant = lib.findFirst (
        grant: grant.purpose == "download" && grant.target.home != null
      ) null (builtins.attrValues policy.grants);
      store = "${domain}-nix";
      runtime = "/run/user/@uid@";
      drivers =
        lib.optionalAttrs (p ? graphics) { "/run/opengl-driver" = toString pkgs.mesa; }
        // lib.optionalAttrs (p ? drivers32) {
          "/run/opengl-driver-32" = toString pkgs.pkgsi686Linux.mesa;
        };
      ibusEnabled = builtins.elem (p.inputMethod or null) [
        "ibus"
        "fcitx-ibus"
      ];
      fcitxEnabled = builtins.elem (p.inputMethod or null) [
        "fcitx"
        "fcitx-ibus"
      ];
      inputMethodEnabled = builtins.elem (p.inputMethod or null) [
        "fcitx"
        "ibus"
        "fcitx-ibus"
      ];
      waylandTextInput = (p.inputMethod or null) == "wayland-text-v3";
      fonts = fontsFor p;
      gtkInputMethodModule =
        if fcitxEnabled then
          "${pkgs.fcitx5-gtk}/lib/gtk-3.0/3.0.0/immodules/im-fcitx5.so"
        else if ibusEnabled then
          "${pkgs.ibus}/lib/gtk-3.0/3.0.0/immodules/im-ibus.so"
        else
          null;
      gtkInputMethodCache =
        if gtkInputMethodModule != null then
          pkgs.runCommand "${id}-gtk-immodules-cache"
            {
              nativeBuildInputs = [ pkgs.gtk3.dev ];
            }
            ''
              ${pkgs.gtk3.dev}/bin/gtk-query-immodules-3.0 \
                ${pkgs.gtk3}/lib/gtk-3.0/3.0.0/immodules/*.so \
                ${gtkInputMethodModule} > "$out"
            ''
        else
          null;
      busCalls =
        (policy.bus.calls or [ ])
        ++ lib.optional (p ? portal) (
          call portalName "org.freedesktop.portal.Settings" "Read" (
            exactPath "/org/freedesktop/portal/desktop"
          )
        )
        ++ lib.optional (p ? portal) (
          call portalName "org.freedesktop.portal.Settings" "ReadAll" (
            exactPath "/org/freedesktop/portal/desktop"
          )
        )
        ++ lib.optional xdgOpen (
          (call portalName "org.freedesktop.portal.OpenURI" "OpenURI" (
            exactPath "/org/freedesktop/portal/desktop"
          ))
        )
        ++ lib.optional (xdgOpen && !localDefaultOpenEnabled) (
          call portalName "org.freedesktop.portal.OpenURI" "OpenFile" (
            exactPath "/org/freedesktop/portal/desktop"
          ))
        ++ lib.optional fileChooser (
          call portalName "org.freedesktop.portal.FileChooser" "OpenFile" (
            exactPath "/org/freedesktop/portal/desktop"
          )
        )
        ++ lib.optional fileChooser (
          call portalName "org.freedesktop.portal.FileChooser" "SaveFile" (
            exactPath "/org/freedesktop/portal/desktop"
          )
        )
        ++ lib.optional ((p ? portal) || fileChooser) (
          call portalName "org.freedesktop.DBus.Properties" "Get" (
            exactPath "/org/freedesktop/portal/desktop"
          )
        )
        ++ lib.optional fileChooser (
          call portalName "org.freedesktop.portal.Request" "Close" (
            namespacePath "/org/freedesktop/portal/desktop/request"
          )
        )
        ++ lib.optional (p ? notifications) (
          call (exactName "org.freedesktop.Notifications") "org.freedesktop.Notifications" "Notify" (
            exactPath "/org/freedesktop/Notifications"
          )
        )
        ++ lib.optionals fcitxEnabled fcitxCalls
        ++ lib.optionals ibusEnabled ibusCalls;
      busBroadcasts =
        (policy.bus.broadcasts or [ ])
        ++ lib.optional (p ? portal) (
          call portalName "org.freedesktop.portal.Settings" "SettingChanged" (
            exactPath "/org/freedesktop/portal/desktop"
          )
        )
        ++ lib.optionals fcitxEnabled fcitxBroadcasts
        ++ lib.optionals ibusEnabled ibusBroadcasts;
      busCallbacks = policy.bus.callbacks or [ ];
      busUnicastSignals =
        (policy.bus.unicast_signals or [ ])
        ++ lib.optional fileChooser {
          sender = portalName;
          destination = {
            kind = "unique";
          };
          path = namespacePath "/org/freedesktop/portal/desktop/request";
          interface = "org.freedesktop.portal.Request";
          member = "Response";
        };
      busTalk =
        (policy.bus.talk or [ ])
        ++ lib.optionals ((p.tray or null) == "status-notifier") [
          (exactName "org.kde.StatusNotifierWatcher")
          (exactName "org.freedesktop.StatusNotifierWatcher")
        ];
      busOwn =
        (policy.bus.own or [ ])
        ++ lib.optionals ((p.tray or null) == "status-notifier") [
          (pidIdName "org.kde.StatusNotifierItem")
          (pidIdName "org.freedesktop.StatusNotifierItem")
        ];
      busStartServices =
        lib.unique (
          (policy.bus.start_services or [ ])
          ++ lib.optional ((p ? portal) || fileChooser || xdgOpen) "org.freedesktop.portal.Desktop"
        );
      busProxy =
        if
          busCalls != [ ]
          || busBroadcasts != [ ]
          || busCallbacks != [ ]
          || busUnicastSignals != [ ]
          || busTalk != [ ]
          || busOwn != [ ]
          || busStartServices != [ ]
        then
          {
            backends = [
              {
                name = "session";
                address.kind = "session";
              }
            ];
            defaultBackend = "session";
            routes = [ ];
            deny = [ ];
            aliases = [ ];
            policy = {
              see = [ ];
              talk = busTalk;
              own = busOwn;
              calls = busCalls;
              broadcasts = busBroadcasts;
              callbacks = busCallbacks;
              unicast_signals = busUnicastSignals;
              start_services = busStartServices;
            };
          }
        else
          null;
      environment = {
        HOME = home;
        USER = sandboxIdentity.name;
        PATH =
          (if xdgOpen || fileManagerEnabled then "/run/app-bin:" else "")
          + (if fileManagerEnabled then "/run/app-tools:" else "")
          + "/usr/bin:/usr/sbin";
        LANG = "C.UTF-8";
        TZ = "UTC";
        XDG_RUNTIME_DIR = runtime;
        XDG_DATA_HOME = "${home}/.local/share";
        XDG_CONFIG_HOME = "${home}/.config";
        XDG_CACHE_HOME = "${home}/.cache";
        XDG_DATA_DIRS = lib.concatStringsSep ":" (
          lib.optional localDefaultOpenEnabled "/run/app-defaults"
          ++ [ "/usr/share" ]
          ++ map (d: "${d}/share") (builtins.attrNames drivers)
        );
        SSL_CERT_FILE = ca;
        MANAGED_APP_ID = id;
        MANAGED_APP_ENTRY = entry;
        MANAGED_APP_LOG_LEVEL = policy.logging.level;
        MANAGED_APP_LOG_FORMAT = policy.logging.format;
      }
      // lib.optionalAttrs ((xdgOpen && !localDefaultOpenEnabled) || fileChooser) {
        GIO_USE_PORTALS = "1";
      }
      // lib.optionalAttrs fileChooser {
        GTK_USE_PORTAL = "1";
      }
      // lib.optionalAttrs (downloadGrant != null) {
        XDG_DOWNLOAD_DIR = "${home}/${downloadGrant.target.home}";
      }
      // lib.optionalAttrs ((p.inputMethod or null) == "fcitx-xim") {
        # Fcitx XIM rejects clients whose LC_CTYPE is C/POSIX. The editor
        # process uses CEF/XIM, so provide a real UTF-8 locale in this mode.
        LC_CTYPE = "zh_CN.UTF-8";
        LOCALE_ARCHIVE = "${pkgs.glibcLocales}/lib/locale/locale-archive";
      }
      // {
        FONTCONFIG_FILE = toString fonts;
      }
      // lib.optionalAttrs (builtins.elem display [ "wayland" "wayland-x11" ]) {
        WAYLAND_DISPLAY = "wayland-0";
        XDG_SESSION_TYPE = "wayland";
        GDK_BACKEND = "wayland";
        QT_QPA_PLATFORM = "wayland";
        ELECTRON_OZONE_PLATFORM_HINT = "wayland";
        NIXOS_OZONE_WL = "1";
      }
      // lib.optionalAttrs (builtins.elem display [ "x11" "wayland-x11" ]) {
        DISPLAY = "@display@";
        XAUTHORITY = "${runtime}/Xauthority";
      }
      // lib.optionalAttrs (display == "x11") {
        XDG_SESSION_TYPE = "x11";
        GDK_BACKEND = "x11";
        QT_QPA_PLATFORM = "xcb";
      }
      // lib.optionalAttrs (p ? audio) { PULSE_SERVER = "unix:${runtime}/pulse/native"; }
      // lib.optionalAttrs (p ? inputMethod && !waylandTextInput) {
        XMODIFIERS = "@im=fcitx";
      }
      // lib.optionalAttrs (p ? inputMethod && !waylandTextInput) {
        GTK_IM_MODULE =
          if p.inputMethod == "fcitx-xim" then
            "xim"
          else if p.inputMethod == "fcitx-ibus" then
            "fcitx"
          else
            p.inputMethod;
      }
      // lib.optionalAttrs (waylandTextInput) {
        # Leave GTK_IM_MODULE unset so GTK Wayland clients use their native
        # text-input-v3 frontend; QT_IM_MODULE selects the corresponding Qt frontend.
        QT_IM_MODULE = "text-input-unstable-v3";
      }
      // lib.optionalAttrs (p ? inputMethod && p.inputMethod != "fcitx-xim" && !waylandTextInput) {
        QT_IM_MODULE =
          if p.inputMethod == "fcitx-ibus" then
            "ibus"
          else if p.inputMethod == "fcitx" then
            "fcitx"
          else
            p.inputMethod;
      }
      // lib.optionalAttrs ((p.inputMethod or null) == "fcitx" && qtMajor == 5) {
        QT_PLUGIN_PATH = "/usr/${pkgs.qt5.qtbase.qtPluginPrefix}";
      }
      // lib.optionalAttrs ((p.inputMethod or null) == "fcitx" && qtMajor == 6) {
        QT_PLUGIN_PATH = "/usr/${pkgs.qt6.qtbase.qtPluginPrefix}";
      }
      // lib.optionalAttrs (gtkInputMethodCache != null) {
        GTK_IM_MODULE_FILE = toString gtkInputMethodCache;
      }
      // lib.optionalAttrs (busProxy != null) { DBUS_SESSION_BUS_ADDRESS = "unix:path=${runtime}/bus"; }
      // (
        if p ? graphics then
          {
            LIBGL_DRIVERS_PATH = lib.concatStringsSep ":" (
              map (d: "${d}/lib/dri") (builtins.attrNames drivers)
            );
          }
        else
          { LIBGL_ALWAYS_SOFTWARE = "1"; }
      );
      argv = command entry;
      # Private Store bootstrap must copy the singleton runner with the primary app.
      bootstrapRoots = domainBootstrapRoots domain;
      bootstrapGeneration = builtins.hashString "sha256" (
        builtins.toJSON {
          formatVersion = 1;
          roots = bootstrapRoots;
        }
      );
      closure = pkgs.closureInfo {
        rootPaths = [
          fhs
          linkerLayout
          pkgs.glibc
          pkgs.glibc.bin
          pkgs.cacert
          fonts
        ]
        ++ lib.optional xdgOpen xdgOpenExecutable
        ++ lib.optional reuseSandbox rustRuntime
        ++ lib.optional inputMethodEnabled inputMethodMachineId
        ++ lib.optional (gtkInputMethodCache != null) gtkInputMethodCache
        ++ builtins.attrValues drivers
        ++ bootstrapRoots
        ++ (if fileManagerEnabled then fileManager.rootPaths else [ ])
        ++ (if fileChooserBackendRuntime == null then [ ] else fileChooserBackendRuntime.rootPaths)
        ++ [ (builtins.head argv) ]
        ++ lib.optional (desktopArgv != null) (builtins.head desktopArgv);
      };
      closureView =
        pkgs.runCommand "${id}-${entry}-closure-view"
          {
            nativeBuildInputs = [ pkgs.coreutils ];
          }
          ''
            mkdir -p "$out/store"
            while IFS= read -r store_path; do
              cp -a --reflink=never --no-preserve=ownership "$store_path" "$out/store/"
            done < ${closure}/store-paths
          '';
      resource =
        owner: kind: source: target: access:
        record owner kind source target access reasons.${owner};
      device = owner: path: resource owner "device" path path "rw";
      mounts =
        base
        ++ (
          if sandboxIdentity.privateStore then
            [
              (volume "${store}/nix" "/nix")
              (volume "${store}/workspace" "/workspace")
            ]
          else
            [ (record "baseline" "closure" "${closureView}/store" "/nix/store" "ro" "入口运行闭包") ]
        )
        ++ [
          (record "baseline" "link" "${fhs}/usr" "/usr" "ro" "FHS 运行树")
          (volume domain home)
          (record "baseline" "generated" "passwd" "/etc/passwd" "ro" "当前用户")
          (record "baseline" "generated" "group" "/etc/group" "ro" "当前组")
          (record "baseline" "link" ca "/etc/ssl/certs/ca-certificates.crt" "ro" "CA 根证书")
        ]
        ++ lib.optional inputMethodEnabled (
          record "baseline" "link" inputMethodMachineId "/etc/machine-id" "ro" "应用私有 machine-id"
        )
        ++ map (name: record "baseline" "link" "usr/${name}" "/${name}" "ro" "FHS 兼容链接") [
          "bin"
          "lib"
          "sbin"
          "lib32"
          "lib64"
          "libexec"
        ]
        ++ [
          (temp "${pkgs.glibc}/etc")
          (record "baseline" "link" "${linkerLayout}/etc/ld.so.cache" "/etc/ld.so.cache" "ro" "构建期动态链接缓存")
          (record "baseline" "link" "${linkerLayout}/etc/ld.so.conf" "/etc/ld.so.conf" "ro" "构建期动态链接配置")
          (record "baseline" "link" "${linkerLayout}/etc/ld.so.cache" "${pkgs.glibc}/etc/ld.so.cache" "ro"
            "动态链接器缓存"
          )
          (record "baseline" "link" "${linkerLayout}/etc/ld.so.conf" "${pkgs.glibc}/etc/ld.so.conf" "ro"
            "动态链接器配置"
          )
        ]
        ++ lib.mapAttrsToList (
          name: g:
          record "files.${g.purpose}" "grant" g (
            if g.target.home == null then "/grants/${name}" else "${home}/${g.target.home}"
          ) g.mode g.reason
        ) policy.grants
        ++ lib.optionals (p ? network) (
          map (n: resource "network" "generated" n "/etc/${n}" "ro") [
            "hosts"
            "resolv.conf"
          ]
        )
        ++ lib.optional (builtins.elem display [ "wayland" "wayland-x11" ]) (
          resource "display" "socket" "wayland" "${runtime}/wayland-0" "ro"
        )
        ++ lib.optionals (builtins.elem display [ "x11" "wayland-x11" ]) [
          (resource "display" "socket" "x11" "/tmp/.X11-unix/X@number@" "ro")
          (resource "display" "generated" "xauth" "${runtime}/Xauthority" "ro")
        ]
        ++ lib.optional (p ? audio) (resource "audio" "socket" "pulse" "${runtime}/pulse/native" "ro")
        ++ lib.optional (busProxy != null) (
          record "busProxy" "socket" "proxy" "${runtime}/bus" "ro" "按方法过滤的会话代理"
        )
        ++ lib.optional fileChooser (
          record "fileChooser" "document-portal" "doc" "${runtime}/doc" "rw" "逐项授权的桌面文档视图"
        )
        ++ lib.optional xdgOpen (
          resource "xdgOpen" "executable" xdgOpenExecutable "/run/app-bin/xdg-open" "ro"
        )
        ++ lib.optional fileManagerEnabled (
          record "baseline" "executable" "${fileManager.launcher}" "/run/app-bin/${fileManager.executableName}" "ro" "入口专属文件管理器"
        )
        ++ lib.optional localDefaultOpenEnabled (
          record "baseline" "executable" "${fileManager.defaultOpenLauncher}" "/run/app-bin/${fileManager.defaultOpenExecutableName}" "ro" "入口专属默认文件处理器"
        )
        ++ lib.optional localDefaultOpenEnabled (
          record "baseline" "link" (toString fileManager.defaultOpenData) "/run/app-defaults" "ro" "入口专属 MIME 默认关联"
        )
        ++ lib.optional (fileManagerEnabled && fileManager.tools != null) (
          record "baseline" "link" "${fileManager.tools}/bin" "/run/app-tools" "ro" "文件管理器运行工具"
        )
        ++ lib.optional (fileManagerEnabled && fileManager.configDirectory != null) (
          record "baseline" "link" (toString fileManager.configDirectory) fileManager.configTarget "ro" "入口专属文件管理器配置"
        )
        ++ lib.optional (p ? graphics) (device "graphics" "/dev/dri/renderD128")
        ++ lib.mapAttrsToList (
          target: src:
          resource (if lib.hasSuffix "-32" target then "drivers32" else "graphics") "link" src target "ro"
        ) drivers
        ++ lib.optional (p ? gamepad) (device "gamepad" "/dev/input/${policy.gamepad.event}")
        ++ lib.optional (p ? kvm) (device "kvm" "/dev/kvm")
        ++ lib.optional (p ? tun) (device "tun" "/dev/net/tun")
        ++ lib.optional (p ? cgroup) (resource "cgroup" "kernel" "cgroup" "/sys/fs/cgroup" "ro");
      common = {
        version = 8;
        inherit id entry domain;
        capabilities = [ ];
        descriptors = [
          "stdin"
          "stdout"
          "stderr"
        ];
        enabledEntryCount = enabledEntryCount;
        namespaces = [
          "user"
          "pid"
          "ipc"
          "uts"
          "mount"
          "cgroup"
        ];
      };
      bootstrap = common // {
        phase = "bootstrap";
        namespaces = common.namespaces ++ [ "net" ];
        permissions = { };
        grants = { };
        busProxy = null;
        generation = bootstrapGeneration;
        roots = bootstrapRoots;
        cwd = "/tmp";
        environment = {
          HOME = "/tmp";
          NIX_REMOTE = "local";
          NIX_CONFIG = "experimental-features = nix-command\nbuild-users-group =";
        };
        mounts = base ++ [
          (record "bootstrap" "kernel" "store" "/nix/store" "ro" "离线复制注册闭包")
          (temp "/nix/var")
          (volume "${store}/nix" "/target/nix")
        ];
        command = [
          pkgs.runtimeShell
          "-ec"
          ''
            "$1-store" --load-db < "$2"
            "$1" copy --offline --quiet --to "local?root=/target" --no-check-sigs ${lib.escapeShellArgs bootstrapRoots}
          ''
          "bootstrap"
          "${pkgs.nix}/bin/nix"
          "${closure}/registration"
        ];
      };
      instanceCommands = lib.unique (
        [ argv ]
        ++ map (alias: [
          (builtins.head argv)
          alias
        ]) wineAliases
        ++ lib.optional (entry == "app" && desktopArgv != null) desktopArgv
      );
      instanceRuntimeRoots = lib.unique (
        lib.sort builtins.lessThan (
          map storeRootPath (
            [
              (toString fonts)
              linkerLayout
              closureView
              "${rustRuntime}/bin/app-instance-runner"
              "${pkgs.nix}/bin/nix-store"
            ]
            ++ map builtins.head instanceCommands
          )
        )
      );
      runBase =
        common
        // (lib.removeAttrs policy [ "bus" "fileManager" "sandboxIdentity" "launcherName" ])
        // {
          phase = "run";
          # Host-side logging settings do not enter sandbox permissions or mounts.
          aliasCommands = lib.genAttrs wineAliases (alias: [
            (builtins.head argv)
            alias
          ]);
          inherit
            mounts
            busProxy
            cwd
            environment
            ;
          packageEnvironment = if entry == "app" then env else { };
          command = argv;
          namespaces = common.namespaces ++ lib.optional (!(p ? network)) "net";
          seccomp = if p ? seccomp then toString filter else null;
          conflictGrants = aggregateConflicts (lib.filter (grant: grant.domain != domain) globalGrants);
        };
      instanceIdentity =
        builtins.removeAttrs runBase [
          "enabledEntryCount"
          "command"
        ]
        // {
          repeatOpenCommands = instanceCommands;
          repeatOpenRuntimeRoots = instanceRuntimeRoots;
        };
      run = runBase // {
        instance =
          if reuseSandbox then
            {
              runner = "${rustRuntime}/bin/app-instance-runner";
              key = builtins.substring 0 24 (builtins.hashString "sha256" (builtins.toJSON instanceIdentity));
              commands = instanceCommands;
              activeKey = "/run/current-system/sw/share/managed-apps/${id}/${entry}.key";
              nixStore = "${pkgs.nix}/bin/nix-store";
              runtimeRoots = instanceRuntimeRoots;
            }
          else
            null;
      };
    in
    {
      inherit run;
    }
    // lib.optionalAttrs sandboxIdentity.privateStore { inherit bootstrap; };
  # Only the constructor can introduce children of these internal mounts.
  checked =
    privateStore: plan:
    let
      targets = map (m: m.target) plan.mounts;
      home = plan.environment.HOME or null;
      parents = [
        "/dev"
        "/tmp"
        "/etc"
        "/run"
        "/usr"
        "${pkgs.glibc}/etc"
      ]
      ++ lib.optional privateStore "/nix"
      ++ lib.optional (home != null) home;
      valid =
        path:
        lib.all (
          parent:
          !(lib.hasPrefix (parent + "/") path)
          || builtins.elem parent parents
          || (
            parent == "/nix/store" && (path == "${pkgs.glibc}/etc" || lib.hasPrefix "${pkgs.glibc}/etc/" path)
          )
        ) targets;
    in
    assert lib.unique targets == targets && lib.all valid targets;
    plan;
  plans = lib.mapAttrs (
    entry: policy: lib.mapAttrs (_: checked policy.sandboxIdentity.privateStore) (phases entry policy)
  ) policies;
  fileManagerPlans = lib.mapAttrs (
    entry: fileManager:
    {
      run = plans.${entry}.run // {
        repeatOpen = {
          strategy = "independent";
        };
        instance = null;
        command = [ "/run/app-bin/${fileManager.executableName}" ];
      };
    }
    // lib.optionalAttrs policies.${entry}.sandboxIdentity.privateStore { inherit (plans.${entry}) bootstrap; }
  ) (lib.filterAttrs (_: fileManager: fileManager != null) fileManagerRuntimes);
  fileChooserPlans = lib.mapAttrs (
    entry: backend:
    let
      basePlan = plans.${entry};
      run = basePlan.run;
      configMount = lib.optional (backend.configDirectory != null) (
        record "fileChooser" "link" (toString backend.configDirectory) backend.configTarget "ro" "入口专属文件选择器配置"
      );
      toolsMount = lib.optional (backend.tools != null) (
        record "fileChooser" "link" "${backend.tools}/bin" "/run/filechooser-tools" "ro" "入口文件选择器运行工具"
      );
      launcherMount = record "fileChooser" "executable" (builtins.head backend.command)
        "/run/app-bin/${backend.executableName}" "ro" "入口专属文件选择器";
      chooserPath = "/run/app-bin/${backend.executableName}";
      environment = run.environment // backend.environment // {
        PATH = "/run/app-bin:"
          + lib.optionalString (backend.tools != null) "/run/filechooser-tools/bin:"
          + (run.environment.PATH or "/usr/bin:/usr/sbin");
      };
    in
    {
      run = run // {
        repeatOpen = {
          strategy = "independent";
        };
        instance = null;
        command = [ chooserPath ];
        inherit environment;
        mounts = run.mounts ++ [ launcherMount ] ++ configMount ++ toolsMount;
      };
    }
    // lib.optionalAttrs policies.${entry}.sandboxIdentity.privateStore { inherit (basePlan) bootstrap; }
  ) (lib.filterAttrs (_: backend: backend != null) fileChooserRuntimes);
  wrapper =
    name: plan:
    let
      manifest = pkgs.writeText "${name}-plan.json" (builtins.toJSON plan);
      niriArgument = lib.optionalString (plan.run.repeatOpen.strategy == "activate-window") ''
        --niri ${lib.escapeShellArg "${settings.niriPackage or pkgs.niri}/bin/niri"} \
      '';
    in
    pkgs.writeScriptBin name ''
      #!${pkgs.runtimeShell}
      wrapper_path="$(${pkgs.coreutils}/bin/readlink -f -- "$0")"
      wrapper_root="''${wrapper_path%%/bin/*}"
      exec ${rustRuntime}/bin/app-launcher \
        --manifest ${lib.escapeShellArg (toString manifest)} \
        --bubblewrap ${lib.escapeShellArg "${pkgs.bubblewrap}/bin/bwrap"} \
        --proxy ${lib.escapeShellArg "${busProxyPackage}/bin/xdg-dbus-proxy"} \
        --chooser ${lib.escapeShellArg "${chooser}/bin/app-host-chooser"} \
        --wrapper-root "$wrapper_root" \
        ${niriArgument} \
        -- "$@"
    '';
  launcher = pkgs.symlinkJoin {
    name = "${id}-launchers";
    paths =
      lib.mapAttrsToList (
        entry: plan:
        wrapper policies.${entry}.launcherName plan
      ) plans
      ++ lib.mapAttrsToList (
        entry: plan:
        wrapper "${policies.${entry}.launcherName}-file-manager" plan
      ) fileManagerPlans
      ++ lib.mapAttrsToList (
        entry: plan:
        wrapper "${policies.${entry}.launcherName}-file-chooser" plan
      ) fileChooserPlans
      ++ [ keyFiles ]
      ++ map (
        name:
        wrapper name {
          run = plans.app.run // {
            command = plans.app.run.aliasCommands.${name};
          };
        }
      ) wineAliases;
  };
  desktopLauncher =
    if desktopArgv == null then
      null
    else
      let
        appRun = plans.app.run;
        desktopRun = appRun // {
          command = desktopArgv;
          instance =
            if appRun.instance == null then
              null
            else
              appRun.instance
              // {
                commands = lib.unique (appRun.instance.commands ++ [ desktopArgv ]);
              };
        };
      in
      wrapper "${id}-gui" (plans.app // { run = desktopRun; });
  fileChooserLaunchers = lib.mapAttrs (
    entry: plan: wrapper "${policies.${entry}.launcherName}-file-chooser" plan
  ) fileChooserPlans;
  keyFiles = pkgs.runCommand "${id}-managed-app-keys" { } ''
    mkdir -p "$out/share/managed-apps/${id}"
    ${lib.concatStringsSep "\n" (
      lib.mapAttrsToList (
        entry: plan:
        lib.optionalString (plan.run.instance != null) ''
          printf '%s\n' '${plan.run.instance.key}' > "$out/share/managed-apps/${id}/${entry}.key"
        ''
      ) plans
    )}
  '';
in
{
  inherit
    plans
    fileManagerPlans
    fileChooserPlans
    fileChooserLaunchers
    launcher
    desktopLauncher
    ;
}
