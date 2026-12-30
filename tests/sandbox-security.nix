let
  sources = import ../hosts/virtual-box/npins;
  pkgs = import sources.nixpkgs {
    system = "x86_64-linux";
    config.allowUnfree = true;
  };
  rustRuntime = import ../modules/apps/lib/rust-runtime.nix { inherit pkgs; };
  inherit (pkgs) lib;
  managedSource = lib.toLower (builtins.readFile ../modules/apps/lib/managed.nix);
  fhsBasesLib = import ../modules/apps/lib/mk-sandboxed-app/fhs-bases.nix { inherit lib; };
  mkSandboxedApp = import ../modules/apps/lib/mk-sandboxed-app { inherit pkgs; };
  hasPkg = expected: packages: lib.any (package: toString package == toString expected) packages;
  mixedQtBasesRejected =
    !(builtins.tryEval (
      builtins.deepSeq (fhsBasesLib.combine [
        fhsBasesLib.fhsBases.qt5
        fhsBasesLib.fhsBases.qt6
      ]) true
    )).success;
  extendedQt5Base = fhsBasesLib.extend fhsBasesLib.fhsBases.qt5 (_: [ ]);
  multiQt5Base = fhsBasesLib.mkMultiFhsBase {
    label = "qt5-multi";
    pkgsList = _: [ ];
    multiPkgsList = _: [ ];
    qtMajor = 5;
  };
  extendedMultiQt5Base = fhsBasesLib.extend multiQt5Base (_: [ ]);
  mismatchedQtBaseRejected =
    let
      app = mkSandboxedApp.qt5App {
        pname = "mismatched-qt-base";
        version = "1.0";
        src = {
          custom = pkgs.hello;
          stripRoot = false;
        };
        execPath = "bin/hello";
        icons.none = true;
        fhsBase = fhsBasesLib.fhsBases.desktop-gui-electron-media-xcb-qt6;
      };
    in
    !(builtins.tryEval app.passthru.qtMajor).success;
  evaluate =
    settings:
    (import (pkgs.path + "/nixos/lib/eval-config.nix") {
      inherit pkgs;
      modules = [
        ../modules/apps
        { system.stateVersion = "26.05"; }
        settings
      ];
    }).config;
  evaluateWithDataDefaults =
    settings:
    (import (pkgs.path + "/nixos/lib/eval-config.nix") {
      inherit pkgs;
      modules = [
        ../modules/apps
        ../modules/fileManager
        ../modules/terminal
        ../modules/theme
        ../modules/portal
        ../modules/services/socks-tun.nix
        ../modules/storage
        ../config/storage/default.nix
        ../config/apps/default.nix
        ({ lib, ... }: {
          options.desktop.windowManager.niri = {
            enable = lib.mkOption {
              type = lib.types.bool;
              default = false;
            };
            fileManager = lib.mkOption {
              type = lib.types.attrsOf lib.types.anything;
              default = { };
            };
            portal = lib.mkOption {
              type = lib.types.attrsOf lib.types.anything;
              default = { };
            };
          };
        })
        {
          system.stateVersion = "26.05";
          desktop.fileManager.yazi.enable = lib.mkForce true;
          desktop.fileManager.yazi.terminal = lib.mkForce "${pkgs.rio}/bin/rio";
          desktop.fileManager.yazi.editor = "hx";
          desktop.terminal.rio.editor.program = "hx";
          desktop.portal.termfilechooser.enable = lib.mkForce false;
        }
        settings
      ];
    }).config;
  niriWineProbe =
    (import (pkgs.path + "/nixos/lib/eval-config.nix") {
      inherit pkgs;
      modules = [
        ../modules/apps
        ({ lib, ... }: {
          options.desktop.windowManager.niri = {
            enable = lib.mkEnableOption "Niri regression probe";
            autostart = lib.mkOption {
              type = lib.types.listOf lib.types.str;
              default = [ ];
            };
          };
          config.desktop.windowManager.niri.enable = true;
        })
        {
          system.stateVersion = "26.05";
          desktop.apps.wine.enable = true;
        }
      ];
    }).config;
  apps =
    (evaluate {
      desktop.apps.steam.enable = true;
      desktop.apps."steam-run".enable = true;
    }).desktop.apps;
  plans = lib.mapAttrs (_: app: app.package.passthru.plans) (
    lib.filterAttrs (_: app: app ? entries) apps
  );
  proxy =
    id:
    let
      r = plans.${id}.app.run;
    in
    r.permissions == {
      display = if id == "v2rayn" then "x11" else "wayland";
      network = "host";
    }
    && r.busProxy == null
    && r.capabilities == [ ]
    && r.grants == { };
  inspect =
    id: entries:
    entries ? app
    && lib.all (
      entry:
      let
        r = entries.${entry}.run;
        launcher = {
          kind = "namespace";
          base = "com.steampowered.PressureVessel.LaunchAlongsideSteam";
          backend = "session";
        };
        activationListOK =
          if r.busProxy == null then
            id != "steam"
          else if id == "steam" then
            r.busProxy.policy.activation.list == [ launcher ]
          else
            r.busProxy.policy.activation.list == [ ];
        closureMounts = lib.filter (mount: mount.kind == "closure") r.mounts;
      in
      r.id == id
      && r.version == 11
      && (!(entries.${entry} ? bootstrap) || (
        entries.${entry}.bootstrap.version == 11 && entries.${entry}.bootstrap.busProxy == null
      ))
      && activationListOK
      && r.entry == entry
      && !(r ? bus)
      && !(r ? fileManager)
      && !(r ? launcherName)
      && !(r ? sandboxIdentity)
      && r.grants == { }
      && builtins.length closureMounts == (if id == "chatgpt" then 0 else 1)
      && (
        id == "chatgpt"
        || (
          lib.hasPrefix "/nix/store/" (builtins.head closureMounts).source
          && lib.hasSuffix "/store" (builtins.head closureMounts).source
        )
      )
      && lib.all (k: r.reasons.${k} != "") (builtins.attrNames r.permissions)
      && lib.all (
        m:
        m.reason != ""
        && m.presence == "required"
        && m.kind != "grant"
        && m.target != "/dev/dri"
        && m.target != "/sys"
        && m.target != "/nix/store"
        || (m.kind == "closure" && m.access == "ro")
      ) r.mounts
      && ((r.permissions ? network) != (builtins.elem "net" r.namespaces))
    ) (builtins.attrNames entries);
  file = {
    purpose = "import";
    mode = "ro";
    source.home = "配置 目录/代理.yaml";
    reason = "订阅";
  };
  withFile =
    (evaluate { desktop.apps.v2rayn.entries.app.grants.input = file; })
    .desktop.apps.v2rayn.package.plans.app.run;
  reject =
    id: config:
    let
      result = (evaluate config).desktop.apps.${id}.package.plans;
    in
    !(builtins.tryEval (builtins.deepSeq result true)).success;
  rejectProxy = opts: reject "v2rayn" { desktop.apps.v2rayn.entries.app = opts; };
  project = {
    purpose = "project";
    mode = "rw";
    source.home = "Projects/demo";
    reason = "开发";
  };
  steamRunOnly = evaluate { desktop.apps."steam-run".enable = true; };
  steamShellOnly = evaluate { desktop.apps."steam-shell".enable = true; };
  configuredSteamShellOnly = evaluateWithDataDefaults {
    desktop.apps.steam.enable = false;
    desktop.apps.steam.entries.app.tray = lib.mkForce null;
    desktop.apps."steam-shell".enable = true;
  };
  crossDomain = evaluate {
    desktop.appPolicy.roots = {
      data = "/data/dev";
      media = "/mnt/dev";
    };
    desktop.apps.vscode.enable = true;
    desktop.apps.vscode.entries.app.grants.repo = project // {
      source = {
        root = "data";
        relative = "repo";
      };
    };
    desktop.apps.vscode-insiders.enable = true;
    desktop.apps.vscode-insiders.entries.app.grants.repo = project // {
      source = {
        root = "media";
        relative = "repo";
      };
    };
  };
  vscodeGuiPackage = (evaluate { desktop.apps.vscode.enable = true; }).desktop.apps.vscode.package;
  crossPlan = crossDomain.desktop.apps.vscode.package.plans.app.run;
  conflictSource = {
    base = "/data";
    path = "coding";
    kind = "directory";
    device = null;
    mode = "rw";
    share = "coding";
    purpose = "project";
    reason = "test";
    target.home = null;
  };
  aggregatedConflictPlan =
    (evaluate {
      desktop.apps.vscode.enable = true;
      desktop.appPolicy.active.syntheticOne.app = {
        domain = "one";
        grants.repo = conflictSource;
      };
      desktop.appPolicy.active.syntheticTwo.app = {
        domain = "two";
        grants.repo = conflictSource // {
          reason = "other";
        };
      };
    }).desktop.apps.vscode.package.plans.app.run;
  homeTarget =
    (evaluate {
      desktop.apps.firefox.enable = true;
      desktop.apps.firefox.entries.app.grants.downloads = {
        purpose = "download";
        mode = "rw";
        target.home = "Downloads";
        source.home = "Downloads";
        reason = "browser downloads";
      };
    }).desktop.apps.firefox.package.plans.app.run;
  sharedData = evaluate {
    desktop.appPolicy.roots.data = "/data";
    desktop.apps.vscode.enable = true;
    desktop.apps.vscode-insiders.enable = true;
    desktop.apps.vscode.entries.app.grants.coding = project // {
      share = "coding";
      source = {
        root = "data";
        relative = "coding";
      };
    };
    desktop.apps.vscode-insiders.entries.app.grants.coding = project // {
      share = "coding";
      source = {
        root = "data";
        relative = "coding";
      };
    };
  };
  sharedDataAssertions = sharedData.assertions;
  unsharedData = evaluate {
    desktop.appPolicy.roots.data = "/data";
    desktop.apps.vscode.enable = true;
    desktop.apps.vscode-insiders.enable = true;
    desktop.apps.vscode.entries.app.grants.coding = project // {
      source = {
        root = "data";
        relative = "coding";
      };
    };
    desktop.apps.vscode-insiders.entries.app.grants.coding = project // {
      source = {
        root = "data";
        relative = "coding";
      };
    };
  };
  invalidShareAssertions = unsharedData.assertions;
  configuredData = evaluateWithDataDefaults {
    desktop.apps.steam.enable = true;
    desktop.apps."steam-run".enable = true;
    desktop.apps.firefox.enable = true;
    desktop.apps.firefox-developer-edition.enable = true;
    desktop.apps.microsoft-edge.enable = true;
    desktop.apps.microsoft-edge-dev.enable = true;
    desktop.apps.vscode.enable = true;
    desktop.apps.vscode-insiders.enable = true;
    desktop.apps.peazip.enable = true;
    desktop.apps.telegram-desktop.enable = true;
    desktop.apps.clash-verge.enable = true;
    desktop.apps.qq.enable = true;
    desktop.apps.wechat.enable = true;
    desktop.apps.v2rayn.enable = true;
    desktop.apps.wine.enable = true;
    desktop.apps.onlyoffice.enable = true;
  };
  steamRunChooser = evaluateWithDataDefaults {
    desktop.apps.steam.enable = true;
    desktop.apps."steam-run".enable = true;
    desktop.apps.steam.entries.steam-run.fileChooser = "desktop";
  };
  proxyIds = [
    "v2rayn"
    "clash-verge"
  ];
  bypassData = evaluateWithDataDefaults {
    services.socks-tun.enable = true;
  };
  bypassDisabledData = evaluateWithDataDefaults {
    services.socks-tun.enable = true;
    desktop.apps = lib.genAttrs proxyIds (_: {
      entries.app.route = lib.mkForce null;
    });
  };
  conflictingProxyChooserRejected =
    id:
    let
      data = evaluateWithDataDefaults {
        services.socks-tun.enable = true;
        desktop.apps.${id}.entries.app.fileChooser = "desktop";
      };
    in
    !(builtins.tryEval (builtins.deepSeq data.desktop.apps.${id}.package.passthru.plans true)).success;
  proxyChooserEnabled =
    data: id:
    let
      package = data.desktop.apps.${id}.package;
      run = package.passthru.plans.app.run;
    in
    run.bypassGid == null
    && (run.permissions.fileChooser or null) == "desktop"
    && (run.environment.GTK_USE_PORTAL or null) == "1"
    && lib.any (mount: mount.kind == "document-portal") run.mounts
    && lib.any (mount: mount.target == "/run/yazi") run.mounts;
  proxyBypassWithoutChooser =
    id:
    let
      package = bypassData.desktop.apps.${id}.package;
      run = package.passthru.plans.app.run;
    in
    run.bypassGid == bypassData.users.groups.proxy-bypass.gid
    && run.permissions.route == "bypass"
    && run.permissions.network == "host"
    && run.permissions.portal == "desktop"
    && run.permissions.tray == "status-notifier"
    && run.permissions.xdgOpen == "host"
    && builtins.elem "import" run.transfers
    && !(run.permissions ? fileChooser)
    && !(run.environment ? GTK_USE_PORTAL)
    && !(lib.any (mount: mount.kind == "document-portal") run.mounts)
    && !(lib.any (
      rule: rule.interface == "org.freedesktop.portal.FileChooser"
    ) run.busProxy.policy.client_calls)
    && !(lib.any (mount: mount.target == "/run/app-filechooser") run.mounts)
    && !(bypassData.desktop.fileChooser.managedEntries ? "managed-app-filechooser-${id}-app");
  disabledFileManagerData = evaluateWithDataDefaults {
    desktop.apps.firefox.enable = true;
    desktop.apps.firefox.entries.app.fileManager = lib.mkForce null;
  };
  unknownFileManagerRejected =
    let
      data = evaluateWithDataDefaults {
        desktop.apps.firefox.enable = true;
        desktop.apps.firefox.entries.app.fileManager = "missing-backend";
      };
    in
    !(builtins.tryEval (builtins.deepSeq data.desktop.apps.firefox.package.passthru.plans true))
    .success;
  unknownFileChooserRejected =
    let
      data = evaluateWithDataDefaults {
        desktop.apps.firefox.enable = true;
        desktop.apps.firefox.entries.app.fileManager = lib.mkForce null;
        desktop.fileChooser.managedBackend = lib.mkForce "missing-backend";
      };
    in
    !(builtins.tryEval (
      builtins.deepSeq (map (
        mount: mount.target
      ) data.desktop.apps.firefox.package.passthru.plans.app.run.mounts) true
    )).success;
  configuredFirefoxPlan = configuredData.desktop.apps.firefox.package.passthru.plans.app.run;
  configuredFirefoxFileManagerPlan =
    configuredData.desktop.apps.firefox.package.passthru.fileManagerPlans.app.run;
  configuredFirefoxDefaultOpenData =
    (lib.findFirst (mount: mount.target == "/run/app-defaults") { } configuredFirefoxPlan.mounts)
    .source;
  configuredFirefoxDeveloperPlan =
    configuredData.desktop.apps.firefox-developer-edition.package.passthru.plans.app.run;
  configuredTelegramPlan =
    configuredData.desktop.apps.telegram-desktop.package.passthru.plans.app.run;
  configuredClashPlan = configuredData.desktop.apps.clash-verge.package.passthru.plans.app.run;
  configuredQQPlan = configuredData.desktop.apps.qq.package.passthru.plans.app.run;
  configuredWeChatPackage = configuredData.desktop.apps.wechat.package;
  configuredWeChatPlan = configuredWeChatPackage.passthru.plans.app.run;
  configuredV2RayNPlan = configuredData.desktop.apps.v2rayn.package.passthru.plans.app.run;
  configuredSteamPlan = configuredData.desktop.apps.steam.package.passthru.plans.app.run;
  configuredSteamRunPlan = configuredData.desktop.apps.steam.package.passthru.plans."steam-run".run;
  configuredWineShell = configuredData.desktop.apps.wine.package.passthru.plans.shell.run;
  configuredWinePlan = configuredData.desktop.apps.wine.package.passthru.plans.app.run;
  configuredChatGPTApp = configuredData.desktop.apps.chatgpt.package.passthru.plans.app.run;
  configuredChatGPTShell = configuredData.desktop.apps.chatgpt.package.passthru.plans.shell.run;
  configuredChatGPTFileManagerPlans =
    configuredData.desktop.apps.chatgpt.package.passthru.fileManagerPlans;
  configuredChatGPTShellFileManagerPlan = configuredChatGPTFileManagerPlans.shell.run;
  configuredFirefoxYaziConfig =
    (lib.findFirst (mount: mount.target == "/run/yazi") { } configuredFirefoxPlan.mounts).source;
  configuredChatGPTShellYaziConfig =
    (lib.findFirst (mount: mount.target == "/run/yazi") { } configuredChatGPTShell.mounts).source;
  disabledFileManagerPackage = disabledFileManagerData.desktop.apps.firefox.package;
  customNoMetadataPlan =
    (evaluateWithDataDefaults {
      desktop.apps.firefox.enable = true;
      desktop.apps.firefox.entries.app.fileManager = "custom-no-default";
      desktop.fileManager.backends.custom-no-default = {
        command = [ "${pkgs.hello}/bin/hello" ];
        executableName = "custom-opener";
      };
    }).desktop.apps.firefox.package.passthru.plans.app.run;
  onlyofficeHybridPackage =
    (evaluate {
      desktop.apps.onlyoffice.entries.app.inputMethod = "fcitx-ibus";
    }).desktop.apps.onlyoffice.package;
  onlyofficeHybrid = onlyofficeHybridPackage.passthru.plans.app.run;
  onlyofficeIbusPackage =
    (evaluate {
      desktop.apps.onlyoffice.entries.app.inputMethod = "ibus";
    }).desktop.apps.onlyoffice.package;
  onlyofficeIbus = onlyofficeIbusPackage.passthru.plans.app.run;
  onlyofficeXimPackage =
    (evaluate {
      desktop.apps.onlyoffice.entries.app.inputMethod = "fcitx-xim";
    }).desktop.apps.onlyoffice.package;
  onlyofficeXim = onlyofficeXimPackage.passthru.plans.app.run;
  onlyofficeFcitxPackage =
    (evaluate {
      desktop.apps.onlyoffice.entries.app.inputMethod = "fcitx";
    }).desktop.apps.onlyoffice.package;
  peazipFcitxPackage =
    (evaluate {
      desktop.apps.peazip.entries.app.inputMethod = "fcitx";
    }).desktop.apps.peazip.package;
  firefoxFcitxPackage =
    (evaluate {
      desktop.apps.firefox.entries.app.inputMethod = "fcitx";
    }).desktop.apps.firefox.package;
  onlyofficeFcitx = onlyofficeFcitxPackage.passthru.plans.app.run;
  peazipFcitx = peazipFcitxPackage.passthru.plans.app.run;
  firefoxFcitx = firefoxFcitxPackage.passthru.plans.app.run;
  systemFonts =
    (evaluate {
      desktop.apps.onlyoffice.entries.app.fonts = "system";
    }).desktop.apps.onlyoffice.package.passthru.plans.app.run;
  policyLib = import ../modules/apps/lib/policy.nix { inherit lib; };
  testBus = value:
    let
      result = (lib.evalModules {
        modules = [
          { options.bus = lib.mkOption { type = policyLib.bus; }; }
          { bus = value; }
        ];
      }).config.bus;
    in builtins.deepSeq result (policyLib.mkBusProxy result);
  portalStart = { kind = "exact"; base = "org.freedesktop.portal.Desktop"; backend = "session"; };
  firefoxStart = base: { kind = "namespace"; inherit base; backend = "session"; };
  xdgOpenOnlyPlan =
    (evaluate {
      desktop.apps.clash-verge.entries.app.xdgOpen = "host";
    }).desktop.apps.clash-verge.package.passthru.plans.app.run;
  portalOnlyPlan =
    (evaluateWithDataDefaults {
      desktop.apps.clash-verge.enable = true;
      desktop.apps.clash-verge.entries.app = {
        fileChooser = lib.mkForce null;
        xdgOpen = lib.mkForce null;
        tray = lib.mkForce null;
      };
    }).desktop.apps.clash-verge.package.passthru.plans.app.run;
  fileChooserOnlyPlan =
    (evaluateWithDataDefaults {
      desktop.apps.clash-verge.enable = true;
      desktop.apps.clash-verge.entries.app = {
        portal = lib.mkForce null;
        xdgOpen = lib.mkForce null;
        tray = lib.mkForce null;
      };
    }).desktop.apps.clash-verge.package.passthru.plans.app.run;
  noPortalCapabilitiesPlan =
    (evaluateWithDataDefaults {
      desktop.apps.clash-verge.enable = true;
      desktop.apps.clash-verge.entries.app = {
        portal = lib.mkForce null;
        fileChooser = lib.mkForce null;
        xdgOpen = lib.mkForce null;
        tray = lib.mkForce null;
      };
    }).desktop.apps.clash-verge.package.passthru.plans.app.run;
  deniedPortalDefaultsRejected =
    let
      data = evaluateWithDataDefaults {
        desktop.apps.firefox.enable = true;
        desktop.appPolicy.deny = [ "portal" ];
      };
    in
    !(builtins.tryEval (builtins.deepSeq data.desktop.apps.firefox.package.passthru.plans true))
    .success;
  portalRule = interface: member: {
    name = {
      kind = "exact";
      base = "org.freedesktop.portal.Desktop";
    };
    path = {
      kind = "exact";
      value = "/org/freedesktop/portal/desktop";
    };
    inherit interface member;
  };
in
assert mixedQtBasesRejected;
assert mismatchedQtBaseRejected;
assert extendedQt5Base.qtMajor == 5;
assert extendedMultiQt5Base.qtMajor == 5;
assert fhsBasesLib.fhsBases.desktop-gui-electron-media-xcb-qt5.qtMajor == 5;
assert fhsBasesLib.fhsBases.desktop-gui-electron-media-xcb-qt6.qtMajor == 6;
assert !(fhsBasesLib.fhsBases ? qt);
assert !(fhsBasesLib.fhsBases ? desktop-gui-electron-media-xcb-qt);
assert lib.all (appName: !(lib.hasInfix appName managedSource)) [
  "firefox"
  "chatgpt"
  "steam-run"
];
assert !(lib.hasInfix "rio" managedSource);
assert builtins.length (builtins.attrNames plans) == 16;
assert builtins.deepSeq plans (lib.all lib.id (lib.mapAttrsToList inspect plans));
assert proxy "v2rayn" && proxy "clash-verge";
assert lib.all proxyBypassWithoutChooser proxyIds;
assert lib.all conflictingProxyChooserRejected proxyIds;
assert lib.all (proxyChooserEnabled configuredData) proxyIds;
assert lib.all (proxyChooserEnabled bypassDisabledData) proxyIds;
assert plans.steam.steam-run.run.domain != plans.steam.app.run.domain;
assert
  configuredData.desktop.appPolicy.active.steam.app.permissions
  == configuredData.desktop.appPolicy.active.steam."steam-run".permissions;
assert configuredData.desktop.apps."steam-shell".enable;
assert !(steamRunOnly.desktop.apps.steam.package.plans ? app);
assert steamRunOnly.desktop.apps.steam.package.plans ? steam-run;
assert
  !(builtins.elem steamRunOnly.desktop.apps.steam.package steamRunOnly.environment.systemPackages);
assert lib.any (package: package.name == "steam-run-entry") steamRunOnly.environment.systemPackages;
assert steamRunOnly.hardware.graphics.enable;
assert steamRunOnly.desktop.apps.steam.package.plans."steam-run".run.permissions == {
  display = "x11";
  network = "host";
  audio = "pulse";
  nested = "user";
  graphics = "render";
  drivers32 = "enabled";
};
assert !(steamShellOnly.desktop.apps.steam.package.plans ? app);
assert steamShellOnly.desktop.apps.steam.package.plans ? steam-run;
assert
  !(builtins.elem steamShellOnly.desktop.apps.steam.package steamShellOnly.environment.systemPackages);
assert lib.any (package: package.name == "steam-shell") steamShellOnly.environment.systemPackages;
assert steamShellOnly.desktop.apps.steam.package.plans."steam-run".run.domain == "steam-run";
assert
  steamShellOnly.desktop.apps.steam.package.plans."steam-run".run.repeatOpen.strategy
  == "independent";
assert steamShellOnly.hardware.graphics.enable;
assert steamShellOnly.desktop.apps.steam.package.plans."steam-run".run.permissions == {
  display = "x11";
  network = "host";
  audio = "pulse";
  nested = "user";
  graphics = "render";
  drivers32 = "enabled";
};
assert steamShellOnly.desktop.apps.steam.package.plans."steam-run".run.grants == { };
assert lib.any (
  mount: mount.target == "/dev/dri/renderD128"
) steamShellOnly.desktop.apps.steam.package.plans."steam-run".run.mounts;
assert !(configuredSteamShellOnly.desktop.apps.steam.package.plans ? app);
assert
  configuredSteamShellOnly.desktop.apps.steam.package.plans."steam-run".run.domain == "steam-run";
assert configuredSteamShellOnly.desktop.appPolicy.active.steam."steam-run".fileManager == "yazi";
assert
  configuredSteamShellOnly.desktop.appPolicy.active.steam."steam-run".permissions.fonts == "system";
assert lib.any (grant: lib.elem "vscode-insiders.app.repo" grant.ids) crossPlan.conflictGrants;
assert lib.any (
  grant: lib.elem "syntheticOne.app.repo" grant.ids && lib.elem "syntheticTwo.app.repo" grant.ids
) aggregatedConflictPlan.conflictGrants;
assert vscodeGuiPackage.passthru.desktopLauncher != null;
assert plans.chatgpt.shell.run.domain == plans.chatgpt.app.run.domain;
assert plans.chatgpt.shell.bootstrap.generation == plans.chatgpt.app.bootstrap.generation;
assert plans.chatgpt.shell.bootstrap.roots == plans.chatgpt.app.bootstrap.roots;
assert lib.any (
  root: lib.hasInfix "chatgpt-app-default-opener-data" root
) configuredData.desktop.apps.chatgpt.package.passthru.plans.app.bootstrap.roots;
assert lib.any (
  root: lib.hasInfix "chatgpt-app-yazi-default-open" root
) configuredData.desktop.apps.chatgpt.package.passthru.plans.app.bootstrap.roots;
assert lib.any (
  root: lib.hasInfix "rio" root
) configuredData.desktop.apps.chatgpt.package.passthru.plans.app.bootstrap.roots;
assert
  plans.chatgpt.app.bootstrap.generation == builtins.hashString "sha256" (
    builtins.toJSON {
      formatVersion = 1;
      roots = plans.chatgpt.app.bootstrap.roots;
    }
  );
assert
  plans.chatgpt.app.bootstrap.roots
  == lib.sort builtins.lessThan (lib.unique plans.chatgpt.app.bootstrap.roots);
assert !(plans.chatgpt ? vm || plans.chatgpt ? container);
assert plans.chatgpt.shell.run.busProxy == null && plans.chatgpt.shell.run.capabilities == [ ];
assert withFile.permissions == plans.v2rayn.app.run.permissions;
assert lib.filter (m: m.kind != "grant") withFile.mounts == plans.v2rayn.app.run.mounts;
assert (lib.findFirst (m: m.kind == "grant") { } withFile.mounts).target == "/grants/input";
assert (lib.findFirst (m: m.kind == "grant") { } homeTarget.mounts).target == "/home/app/Downloads";
assert homeTarget.environment.XDG_DOWNLOAD_DIR == "/home/app/Downloads";
assert
  !(lib.any (
    a: !a.assertion && a.message == "desktop.apps: overlapping grants in different state domains"
  ) sharedDataAssertions);
assert lib.any (
  a: !a.assertion && a.message == "desktop.apps: overlapping grants in different state domains"
) invalidShareAssertions;
assert configuredData.desktop.appPolicy.roots.data == "/data";
assert configuredData.desktop.appPolicy.active.firefox.app.fileManager == "yazi";
assert configuredData.desktop.appPolicy.active.steam.app.fileManager == "yazi";
assert configuredData.desktop.appPolicy.active.steam."steam-run".fileManager == "yazi";
assert configuredData.desktop.appPolicy.active.chatgpt.app.fileManager == "yazi";
assert configuredData.desktop.appPolicy.active.chatgpt.shell.fileManager == "yazi";
assert lib.all
  (id: configuredData.desktop.appPolicy.active.${id}.app.permissions.portal == "desktop")
  [
    "chatgpt"
    "clash-verge"
    "firefox"
    "firefox-developer-edition"
    "microsoft-edge"
    "microsoft-edge-dev"
    "onlyoffice"
    "peazip"
    "qq"
    "steam"
    "telegram-desktop"
    "v2rayn"
    "vscode"
    "vscode-insiders"
    "wechat"
    "wine"
  ];
assert configuredChatGPTApp.selected.portal == "desktop";
assert !(configuredChatGPTApp.required ? portal);
assert configuredData.desktop.appPolicy.active.chatgpt.shell.permissions.portal == "desktop";
assert configuredSteamPlan.permissions.portal == "desktop";
assert configuredData.desktop.appPolicy.active.steam."steam-run".permissions.portal == "desktop";
assert lib.all (plan: plan.busProxy.policy.activation == {
  start = [ portalStart ];
  list = [ ];
}) [ portalOnlyPlan fileChooserOnlyPlan xdgOpenOnlyPlan configuredClashPlan ];
assert (testBus {
  activation = {
    start = [ portalStart (firefoxStart "org.mozilla.firefox") (removeAttrs portalStart [ "backend" ]) ];
    list = [ portalStart portalStart ];
  };
}).policy.activation == {
  start = [ portalStart (firefoxStart "org.mozilla.firefox") ];
  list = [ portalStart ];
};
assert (testBus { }) == null;
assert (testBus { activation.list = [ (removeAttrs portalStart [ "backend" ]) ]; }).policy.activation == {
  start = [ ];
  list = [ portalStart ];
};
assert lib.all (value: !(builtins.tryEval (testBus value)).success) [
  { start_services = [ ]; }
  { calLs = [ ]; }
  { activation.lsit = [ ]; }
  { activation.start = [ (portalStart // { backend = null; }) ]; }
  { activation.list = [ (portalStart // { backend = "system"; }) ]; }
  { activation.start = [ (portalStart // { kind = "pid_id"; }) ]; }
  { activation.list = [ (portalStart // { base = ":1.22"; }) ]; }
  { activation.list = [ (portalStart // { kind = "unique"; }) ]; }
  { activation.start = [ (portalStart // { base = "org.example.*"; }) ]; }
  { activation.start = [ (portalStart // { extra = true; }) ]; }
];
assert lib.all
  (
    member:
    lib.elem (portalRule "org.freedesktop.portal.Settings" member) portalOnlyPlan.busProxy.policy.client_calls
  )
  [
    "Read"
    "ReadOne"
    "ReadAll"
  ];
assert lib.elem (portalRule "org.freedesktop.DBus.Properties" "Get")
  portalOnlyPlan.busProxy.policy.client_calls;
assert lib.elem (portalRule "org.freedesktop.portal.Settings" "SettingChanged")
  portalOnlyPlan.busProxy.policy.backend_broadcast_signals;
assert
  !(lib.any (
    rule: rule.interface == "org.freedesktop.portal.Settings"
  ) fileChooserOnlyPlan.busProxy.policy.client_calls);
assert lib.elem (portalRule "org.freedesktop.DBus.Properties" "Get")
  fileChooserOnlyPlan.busProxy.policy.client_calls;
assert fileChooserOnlyPlan.busProxy.policy.backend_broadcast_signals == [ ];
assert
  !(lib.any (
    rule: rule.interface == "org.freedesktop.portal.Settings"
  ) fileChooserOnlyPlan.busProxy.policy.client_calls);
assert noPortalCapabilitiesPlan.busProxy == null;
assert deniedPortalDefaultsRejected;
assert configuredData.desktop.appPolicy.active.firefox.app.permissions.fileChooser == "desktop";
assert configuredData.desktop.appPolicy.active.steam."steam-run".permissions.fileChooser == "desktop";
assert builtins.hasAttr "managed-app-filechooser-steam-steam-run"
  configuredData.desktop.fileChooser.managedEntries;
assert
  steamRunChooser.desktop.appPolicy.active.steam."steam-run".permissions.display == "x11";
assert
  steamRunChooser.desktop.appPolicy.active.steam."steam-run".permissions.fileChooser
  == "desktop";
assert builtins.hasAttr "managed-app-filechooser-steam-steam-run"
  steamRunChooser.desktop.fileChooser.managedEntries;
assert builtins.hasAttr "managed-app-filechooser-chatgpt-shell" configuredData.desktop.fileChooser.managedEntries;
assert configuredData.desktop.fileChooser.managedBackend == "yazi";
assert configuredData.desktop.fileChooser.managedConfig != null;
assert
  configuredData.desktop.fileChooser.managedEntries."managed-app-filechooser-firefox-app".appId
  == "firefox";
assert
  configuredData.desktop.fileChooser.managedEntries."managed-app-filechooser-firefox-app".entry
  == "app";
assert
  !(
    configuredData.desktop.fileChooser.managedEntries."managed-app-filechooser-firefox-app" ? launcher
  );
assert lib.any (
  mount: mount.kind == "executable" && mount.target == "/run/app-bin/yazi"
) configuredFirefoxPlan.mounts;
assert lib.any (
  mount: mount.kind == "link" && mount.target == "/run/yazi"
) configuredFirefoxPlan.mounts;
assert
  !(lib.any (mount: lib.hasPrefix "/run/filechooser-" mount.target) configuredFirefoxPlan.mounts);
assert lib.all (entry: lib.any (mount: mount.target == "/run/app-bin/yazi") entry.run.mounts) (
  builtins.attrValues configuredData.desktop.apps.chatgpt.package.passthru.plans
);
assert unknownFileManagerRejected;
assert unknownFileChooserRejected;
assert !(configuredFirefoxPlan ? fileManager);
assert !(configuredFirefoxPlan.permissions ? fileManager);
assert configuredFirefoxFileManagerPlan.command == [ "/run/app-bin/yazi" ];
assert configuredFirefoxFileManagerPlan.repeatOpen.strategy == "independent";
assert configuredFirefoxFileManagerPlan.instance == null;
assert lib.any (
  mount: mount.kind == "executable" && mount.target == "/run/app-bin/yazi"
) configuredFirefoxFileManagerPlan.mounts;
assert lib.any (
  mount: mount.kind == "link" && mount.target == "/run/yazi"
) configuredFirefoxFileManagerPlan.mounts;
assert lib.any (
  mount: mount.kind == "link" && mount.target == "/run/app-tools"
) configuredFirefoxFileManagerPlan.mounts;
assert lib.hasPrefix "/run/app-defaults:/usr/share" configuredFirefoxPlan.environment.XDG_DATA_DIRS;
assert configuredFirefoxPlan.environment.GIO_USE_PORTALS == "1";
assert configuredFirefoxPlan.environment.GTK_USE_PORTAL == "1";
assert lib.any (
  mount:
  mount.kind == "document-portal"
  && mount.source == "doc"
  && mount.target == "/run/user/@uid@/doc"
  && mount.access == "rw"
) configuredFirefoxPlan.mounts;
assert lib.any (
  rule:
  rule.interface == "org.freedesktop.portal.FileChooser"
  && rule.member == "OpenFile"
  && rule.path.kind == "exact"
  && rule.path.value == "/org/freedesktop/portal/desktop"
) configuredFirefoxPlan.busProxy.policy.client_calls;
assert lib.any (
  rule:
  rule.interface == "org.freedesktop.portal.FileChooser"
  && rule.member == "SaveFile"
  && rule.path.kind == "exact"
  && rule.path.value == "/org/freedesktop/portal/desktop"
) configuredFirefoxPlan.busProxy.policy.client_calls;
assert lib.any (
  rule:
  rule.interface == "org.freedesktop.portal.Request"
  && rule.member == "Close"
  && rule.path.kind == "namespace"
  && rule.path.value == "/org/freedesktop/portal/desktop/request"
) configuredFirefoxPlan.busProxy.policy.client_calls;
assert
  !(lib.any (rule: rule.member == "OpenDirectory") configuredFirefoxPlan.busProxy.policy.client_calls);
assert lib.any (
  rule:
  rule.sender == {
    kind = "exact";
    base = "org.freedesktop.portal.Desktop";
  }
  && rule.destination == { kind = "unique"; }
  && rule.path.kind == "namespace"
  && rule.path.value == "/org/freedesktop/portal/desktop/request"
  && rule.interface == "org.freedesktop.portal.Request"
  && rule.member == "Response"
) configuredFirefoxPlan.busProxy.policy.inbound.backend.unicast_signals;
assert
  disabledFileManagerData.desktop.apps.firefox.package.passthru.plans.app.run.environment.GIO_USE_PORTALS
  == "1";
assert lib.any (
  mount: mount.kind == "executable" && mount.target == "/run/app-bin/yazi-default-open"
) configuredFirefoxPlan.mounts;
assert lib.any (
  mount: mount.kind == "executable" && mount.target == "/run/app-bin/xdg-open"
) configuredFirefoxPlan.mounts;
assert lib.any (
  rule: rule.interface == "org.freedesktop.portal.OpenURI" && rule.member == "OpenURI"
) configuredFirefoxPlan.busProxy.policy.client_calls;
assert
  !(lib.any (
    rule: rule.interface == "org.freedesktop.portal.OpenURI" && rule.member == "OpenFile"
  ) configuredFirefoxPlan.busProxy.policy.client_calls);
assert
  !(lib.any (
    mount: mount.kind == "executable" && mount.target == "/run/app-bin/yazi-default-open"
  ) disabledFileManagerPackage.passthru.plans.app.run.mounts);
assert customNoMetadataPlan.environment.GIO_USE_PORTALS == "1";
assert lib.any (
  rule: rule.interface == "org.freedesktop.portal.OpenURI" && rule.member == "OpenFile"
) customNoMetadataPlan.busProxy.policy.client_calls;
assert !(lib.any (mount: mount.target == "/run/app-defaults") customNoMetadataPlan.mounts);
assert lib.all (
  entry: entry.run.repeatOpen.strategy == "independent" && entry.run.instance == null
) (builtins.attrValues configuredChatGPTFileManagerPlans);
assert
  configuredChatGPTFileManagerPlans.app.bootstrap.roots
  == configuredData.desktop.apps.chatgpt.package.passthru.plans.app.bootstrap.roots;
assert
  configuredChatGPTFileManagerPlans.shell.bootstrap.roots
  == configuredData.desktop.apps.chatgpt.package.passthru.plans.shell.bootstrap.roots;
assert disabledFileManagerPackage.passthru.fileManagerPlans == { };
assert lib.any (
  mount: mount.target == "/run/app-bin/yazi"
) disabledFileManagerPackage.passthru.plans.app.run.mounts;
assert lib.any (
  mount: mount.target == "/run/yazi"
) disabledFileManagerPackage.passthru.plans.app.run.mounts;
assert builtins.hasAttr "/data/downloads/firefox" configuredData.desktop.storage.paths;
assert
  (lib.findFirst (
    m: m.kind == "grant" && m.source.purpose == "download"
  ) { } configuredFirefoxPlan.mounts).target == "/home/app/Downloads";
assert
  (lib.findFirst (
    m: m.kind == "grant" && m.source.purpose == "shared"
  ) { } configuredFirefoxPlan.mounts).access == "ro";
assert
  configuredFirefoxPlan.busProxy.policy.talk == [
    {
      kind = "namespace";
      base = "org.mozilla.firefox";
    }
  ];
assert lib.any (
  rule:
  rule.name == {
    kind = "namespace";
    base = "org.mozilla.firefox";
  }
  &&
    rule.path == {
      kind = "exact";
      value = "/org/mozilla/firefox/Remote";
    }
  && rule.interface == "org.mozilla.firefox"
  && rule.member == "OpenURL"
) configuredFirefoxPlan.busProxy.policy.client_calls;
assert configuredFirefoxPlan.busProxy.policy.activation == {
  start = [ (firefoxStart "org.mozilla.firefox") portalStart ];
  list = [ ];
};
assert lib.any (
  rule:
  rule.name == {
    kind = "namespace";
    base = "org.mozilla.firefox";
  }
  && rule.interface == null
  && rule.member == null
  && rule.path == null
) configuredFirefoxPlan.busProxy.policy.backend_broadcast_signals;
assert
  configuredFirefoxPlan.busProxy.policy.inbound.backend.method_calls == [
    {
      sender = {
        kind = "unique";
      };
      destination = {
        kind = "unique";
      };
      path = {
        kind = "exact";
        value = "/org/mozilla/firefox/Remote";
      };
      interface = "org.mozilla.firefox";
      member = "OpenURL";
    }
    {
      sender = {
        kind = "unique";
      };
      destination = {
        kind = "namespace";
        base = "org.mozilla.firefox";
      };
      path = {
        kind = "exact";
        value = "/org/mozilla/firefox/Remote";
      };
      interface = "org.mozilla.firefox";
      member = "OpenURL";
    }
  ];
assert configuredFirefoxPlan.busProxy.policy.inbound.peer.method_calls == [
  {
    sender = { kind = "unique"; };
    destination = { kind = "namespace"; base = "org.mozilla.firefox"; };
    path = { kind = "exact"; value = "/org/mozilla/firefox/Remote"; };
    interface = "org.mozilla.firefox";
    member = "OpenURL";
  }
];
assert builtins.length configuredFirefoxPlan.busProxy.policy.inbound.backend.unicast_signals == 1;
assert
  configuredFirefoxDeveloperPlan.busProxy.policy.talk == [
    {
      kind = "namespace";
      base = "org.mozilla.firefox_dev";
    }
    {
      kind = "namespace";
      base = "org.mozilla.firefox";
    }
  ];
assert configuredFirefoxDeveloperPlan.busProxy.policy.activation == {
  start = [ (firefoxStart "org.mozilla.firefox_dev") (firefoxStart "org.mozilla.firefox") portalStart ];
  list = [ ];
};
assert lib.all
  (
    name:
    lib.any (
      rule:
      rule.name == {
        kind = "namespace";
        base = name;
      }
      &&
        rule.path == {
          kind = "exact";
          value = "/org/mozilla/firefox/Remote";
        }
      && rule.interface == "org.mozilla.firefox"
      && rule.member == "OpenURL"
    ) configuredFirefoxDeveloperPlan.busProxy.policy.client_calls
  )
  [
    "org.mozilla.firefox_dev"
    "org.mozilla.firefox"
  ];
assert lib.all
  (
    name:
    lib.any (
      rule:
      rule.name == {
        kind = "namespace";
        base = name;
      }
      && rule.interface == null
      && rule.member == null
      && rule.path == null
    ) configuredFirefoxDeveloperPlan.busProxy.policy.backend_broadcast_signals
  )
  [
    "org.mozilla.firefox_dev"
    "org.mozilla.firefox"
  ];
assert
  configuredFirefoxDeveloperPlan.busProxy.policy.inbound.backend.method_calls == [
    {
      sender = {
        kind = "unique";
      };
      destination = {
        kind = "unique";
      };
      path = {
        kind = "exact";
        value = "/org/mozilla/firefox/Remote";
      };
      interface = "org.mozilla.firefox";
      member = "OpenURL";
    }
    {
      sender = {
        kind = "unique";
      };
      destination = {
        kind = "namespace";
        base = "org.mozilla.firefox_dev";
      };
      path = {
        kind = "exact";
        value = "/org/mozilla/firefox/Remote";
      };
      interface = "org.mozilla.firefox";
      member = "OpenURL";
    }
    {
      sender = {
        kind = "unique";
      };
      destination = {
        kind = "namespace";
        base = "org.mozilla.firefox";
      };
      path = {
        kind = "exact";
        value = "/org/mozilla/firefox/Remote";
      };
      interface = "org.mozilla.firefox";
      member = "OpenURL";
    }
  ];
assert configuredFirefoxDeveloperPlan.busProxy.policy.inbound.peer.method_calls == [
  {
    sender = { kind = "unique"; };
    destination = { kind = "namespace"; base = "org.mozilla.firefox_dev"; };
    path = { kind = "exact"; value = "/org/mozilla/firefox/Remote"; };
    interface = "org.mozilla.firefox";
    member = "OpenURL";
  }
  {
    sender = { kind = "unique"; };
    destination = { kind = "namespace"; base = "org.mozilla.firefox"; };
    path = { kind = "exact"; value = "/org/mozilla/firefox/Remote"; };
    interface = "org.mozilla.firefox";
    member = "OpenURL";
  }
];
assert builtins.length configuredFirefoxDeveloperPlan.busProxy.policy.inbound.backend.unicast_signals == 1;
assert configuredChatGPTApp.grants == configuredChatGPTShell.grants;
assert configuredChatGPTApp.permissions.tray == "status-notifier";
assert
  configuredChatGPTApp.busProxy.policy.talk == [
    {
      kind = "exact";
      base = "org.kde.StatusNotifierWatcher";
    }
    {
      kind = "exact";
      base = "org.freedesktop.StatusNotifierWatcher";
    }
  ];
assert
  configuredChatGPTApp.busProxy.policy.own == [
    {
      kind = "pid_id";
      base = "org.kde.StatusNotifierItem";
    }
    {
      kind = "pid_id";
      base = "org.freedesktop.StatusNotifierItem";
    }
  ];
assert lib.elem {
  interface = "com.canonical.dbusmenu";
  member = "LayoutUpdated";
} configuredChatGPTApp.busProxy.policy.client_broadcast_signals;
assert lib.elem {
  interface = "org.kde.StatusNotifierItem";
  member = "NewStatus";
} configuredChatGPTApp.busProxy.policy.client_broadcast_signals;
assert configuredChatGPTShell.permissions.fileChooser == "desktop";
assert configuredChatGPTShell.permissions == configuredChatGPTApp.permissions;
assert configuredChatGPTShell.busProxy.policy == configuredChatGPTApp.busProxy.policy;
assert configuredWinePlan.permissions.audio == "pulse";
assert configuredWineShell.permissions == configuredWinePlan.permissions;
assert configuredWineShell.grants == configuredWinePlan.grants;
assert configuredWineShell.domain == configuredWinePlan.domain;
assert configuredWineShell.command == [
  (builtins.head configuredWinePlan.command)
  "wine-shell"
];
assert lib.all (
  plan:
  let
    inherit (plan.busProxy) policy;
    launcher = {
      kind = "namespace";
      base = "com.steampowered.PressureVessel.LaunchAlongsideSteam";
    };
    launcherActivation = launcher // { backend = "session"; };
    a11yBus = { kind = "exact"; base = "org.a11y.Bus"; };
    a11yActivation = a11yBus // { backend = "session"; };
    launcherPath = { kind = "exact"; value = "/com/steampowered/PressureVessel/Launcher1"; };
    launcherInterface = "com.steampowered.PressureVessel.Launcher1";
  in
  lib.elem launcher policy.own
  && lib.elem launcher policy.see
  && !(lib.elem launcher policy.talk)
  && lib.elem launcherActivation policy.activation.start
  && policy.activation.list == [ launcherActivation ]
  && lib.elem a11yActivation policy.activation.start
  && policy.inbound.peer.method_calls == [
    {
      sender = { kind = "unique"; };
      destination = launcher;
      path = launcherPath;
      interface = launcherInterface;
      member = "Launch";
      signature = "ayaaya{uh}a{ss}ua{sv}";
    }
    {
      sender = { kind = "unique"; };
      destination = launcher;
      path = launcherPath;
      interface = launcherInterface;
      member = "SendSignal";
      signature = "uub";
    }
  ]
  && policy.inbound.peer.unicast_signals == [
    {
      sender = launcher;
      destination = { kind = "unique"; };
      path = launcherPath;
      interface = launcherInterface;
      member = "ProcessExited";
      signature = "uu";
    }
  ]
  && !(lib.any (rule: rule.member == "ProcessExited") policy.backend_broadcast_signals)
  && !(lib.elem a11yBus policy.talk)
  && lib.elem {
    name = a11yBus;
    path = { kind = "exact"; value = "/org/a11y/bus"; };
    interface = "org.a11y.Bus";
    member = "GetAddress";
  } policy.client_calls
) [ configuredSteamPlan configuredSteamRunPlan ];
assert lib.all (
  p: hasPkg p.SDL2 (configuredData.desktop.apps.steam.package.passthru.fhsBase.multiPkgsList p)
) [ pkgs pkgs.pkgsi686Linux ];
assert configuredSteamPlan.packageEnvironment.GBM_BACKENDS_PATH == "/usr/lib64/gbm:/usr/lib32/gbm";
assert lib.hasInfix
  "export GBM_BACKENDS_PATH=${lib.escapeShellArg configuredSteamPlan.packageEnvironment.GBM_BACKENDS_PATH}"
  (builtins.elemAt configuredSteamRunPlan.command 2);
assert configuredSteamPlan.permissions.tray == "status-notifier";
assert configuredQQPlan.permissions.tray == "status-notifier";
assert configuredWeChatPlan.permissions.tray == "status-notifier";
assert configuredWeChatPlan.permissions.display == "wayland";
assert configuredWeChatPlan.permissions.inputMethod == "wayland-text-v3";
assert configuredWeChatPackage.passthru.qtMajor == 5;
assert !(hasPkg pkgs.fcitx5-gtk (configuredWeChatPackage.passthru.fhsBase.pkgsList pkgs));
assert configuredWeChatPlan.environment.QT_QPA_PLATFORM == "wayland";
assert configuredWeChatPlan.environment.QT_IM_MODULE == "text-input-unstable-v3";
assert !(configuredWeChatPlan.environment ? DISPLAY);
assert !(configuredWeChatPlan.environment ? GTK_IM_MODULE);
assert !(configuredWeChatPlan.environment ? QT_IM_MODULES);
assert
  !(lib.any (
    rule: rule.name.base == "org.fcitx.Fcitx5" || rule.name.base == "org.freedesktop.IBus"
  ) configuredWeChatPlan.busProxy.policy.client_calls);
assert configuredV2RayNPlan.permissions.tray == "status-notifier";
assert configuredTelegramPlan.permissions.tray == "status-notifier";
assert configuredClashPlan.permissions.tray == "status-notifier";
assert lib.all (plan: plan.busProxy != null) [
  configuredSteamPlan
  configuredQQPlan
  configuredWeChatPlan
  configuredV2RayNPlan
  configuredTelegramPlan
  configuredClashPlan
];
assert lib.hasInfix "/bin/wine-sni-bridge --byte-order native"
  configuredData.systemd.user.services.wine-sni-bridge.serviceConfig.ExecStart;
assert lib.any (
  rule: (rule.match._props.app-id or "") == "^(wine-sni-bridge)$"
) configuredData.desktop.apps.wine.windowRules;
assert niriWineProbe.desktop.windowManager.niri.autostart != [ ];
assert configuredSteamPlan.grants.library.share == configuredWinePlan.grants.Games.share;
assert configuredSteamPlan.grants.library.base == "/data";
assert configuredSteamPlan.grants.library.target.home == "Games";
assert configuredWinePlan.grants.Games.target.home == "Games";
assert configuredSteamRunPlan.grants.library.target.home == "Games";
assert lib.any (mount: mount.owner == "files.library" && mount.target == "/home/app/Games") configuredSteamPlan.mounts;
assert lib.any (mount: mount.owner == "files.games" && mount.target == "/home/app/Games") configuredWinePlan.mounts;
assert lib.any (mount: mount.owner == "files.library" && mount.target == "/home/app/Games") configuredSteamRunPlan.mounts;
assert rejectProxy { extraBwrapArgs = [ ]; };
assert rejectProxy { route = "bypass"; };
assert rejectProxy { audio = "pulse"; };
assert rejectProxy {
  grants.f = file // {
    mode = "rw";
  };
};
assert rejectProxy {
  grants.f = file // {
    reason = " ";
  };
};
assert rejectProxy {
  grants.f = file // {
    target.home = "/tmp";
  };
};
assert rejectProxy {
  grants.f = file // {
    target.home = "../Downloads";
  };
};
assert rejectProxy {
  grants.f = file // {
    share = "shared-file";
  };
};
assert rejectProxy { grants."../x" = file; };
assert lib.all
  (
    home:
    rejectProxy {
      grants.f = file // {
        source = { inherit home; };
      };
    }
  )
  [
    "/data"
    "."
    "foo/../a"
    "a//b"
    ".sandboxes/qq"
    ".ssh/key"
    "bad\nname"
    "$HOME/file"
  ];
assert onlyofficeFcitxPackage.passthru.qtMajor == 5;
assert hasPkg pkgs.fcitx5-gtk (onlyofficeFcitxPackage.passthru.fhsBase.pkgsList pkgs);
assert hasPkg pkgs.libsForQt5.fcitx5-qt (onlyofficeFcitxPackage.passthru.fhsBase.pkgsList pkgs);
assert !(hasPkg pkgs.qt6Packages.fcitx5-qt (onlyofficeFcitxPackage.passthru.fhsBase.pkgsList pkgs));
assert onlyofficeFcitx.environment.GTK_IM_MODULE == "fcitx";
assert onlyofficeFcitx.environment.QT_IM_MODULE == "fcitx";
assert onlyofficeFcitx.environment.QT_PLUGIN_PATH == "/usr/${pkgs.qt5.qtbase.qtPluginPrefix}";
assert peazipFcitxPackage.passthru.qtMajor == 6;
assert hasPkg pkgs.fcitx5-gtk (peazipFcitxPackage.passthru.fhsBase.pkgsList pkgs);
assert hasPkg pkgs.qt6Packages.fcitx5-qt (peazipFcitxPackage.passthru.fhsBase.pkgsList pkgs);
assert !(hasPkg pkgs.libsForQt5.fcitx5-qt (peazipFcitxPackage.passthru.fhsBase.pkgsList pkgs));
assert peazipFcitx.environment.GTK_IM_MODULE == "fcitx";
assert peazipFcitx.environment.QT_IM_MODULE == "fcitx";
assert peazipFcitx.environment.QT_PLUGIN_PATH == "/usr/${pkgs.qt6.qtbase.qtPluginPrefix}";
assert firefoxFcitxPackage.passthru.qtMajor == null;
assert hasPkg pkgs.fcitx5-gtk (firefoxFcitxPackage.passthru.fhsBase.pkgsList pkgs);
assert !(hasPkg pkgs.libsForQt5.fcitx5-qt (firefoxFcitxPackage.passthru.fhsBase.pkgsList pkgs));
assert !(hasPkg pkgs.qt6Packages.fcitx5-qt (firefoxFcitxPackage.passthru.fhsBase.pkgsList pkgs));
assert !(firefoxFcitx.environment ? QT_PLUGIN_PATH);
assert onlyofficeHybrid.permissions.inputMethod == "fcitx-ibus";
assert onlyofficeHybridPackage.passthru.qtMajor == 5;
assert hasPkg pkgs.fcitx5-gtk (onlyofficeHybridPackage.passthru.fhsBase.pkgsList pkgs);
assert hasPkg pkgs.ibus (onlyofficeHybridPackage.passthru.fhsBase.pkgsList pkgs);
assert !(hasPkg pkgs.libsForQt5.fcitx5-qt (onlyofficeHybridPackage.passthru.fhsBase.pkgsList pkgs));
assert
  !(hasPkg pkgs.qt6Packages.fcitx5-qt (onlyofficeHybridPackage.passthru.fhsBase.pkgsList pkgs));
assert onlyofficeHybrid.environment.QT_IM_MODULE == "ibus";
assert onlyofficeHybrid.environment.GTK_IM_MODULE == "fcitx";
assert onlyofficeHybrid.environment.XMODIFIERS == "@im=fcitx";
assert onlyofficeHybrid.environment ? GTK_IM_MODULE_FILE;
assert lib.any (rule: rule.name.base == "org.fcitx.Fcitx5") onlyofficeHybrid.busProxy.policy.client_calls;
assert lib.any (
  rule: rule.name.base == "org.freedesktop.IBus"
) onlyofficeHybrid.busProxy.policy.client_calls;
assert onlyofficeIbus.permissions.inputMethod == "ibus";
assert hasPkg pkgs.ibus (onlyofficeIbusPackage.passthru.fhsBase.pkgsList pkgs);
assert !(hasPkg pkgs.fcitx5-gtk (onlyofficeIbusPackage.passthru.fhsBase.pkgsList pkgs));
assert !(hasPkg pkgs.libsForQt5.fcitx5-qt (onlyofficeIbusPackage.passthru.fhsBase.pkgsList pkgs));
assert !(hasPkg pkgs.qt6Packages.fcitx5-qt (onlyofficeIbusPackage.passthru.fhsBase.pkgsList pkgs));
assert onlyofficeIbus.environment.GTK_IM_MODULE == "ibus";
assert onlyofficeIbus.environment.QT_IM_MODULE == "ibus";
assert onlyofficeIbus.environment ? GTK_IM_MODULE_FILE;
assert !(onlyofficeIbus.environment ? QT_PLUGIN_PATH);
assert onlyofficeXim.permissions.inputMethod == "fcitx-xim";
assert !(hasPkg pkgs.fcitx5-gtk (onlyofficeXimPackage.passthru.fhsBase.pkgsList pkgs));
assert !(hasPkg pkgs.libsForQt5.fcitx5-qt (onlyofficeXimPackage.passthru.fhsBase.pkgsList pkgs));
assert !(hasPkg pkgs.qt6Packages.fcitx5-qt (onlyofficeXimPackage.passthru.fhsBase.pkgsList pkgs));
assert !(onlyofficeXim.environment ? QT_IM_MODULE);
assert onlyofficeXim.environment.GTK_IM_MODULE == "xim";
assert !(onlyofficeXim.environment ? GTK_IM_MODULE_FILE);
assert onlyofficeXim.environment.XMODIFIERS == "@im=fcitx";
assert onlyofficeXim.environment.LC_CTYPE == "zh_CN.UTF-8";
assert systemFonts.permissions.fonts == "system";
assert systemFonts.environment.FONTCONFIG_FILE != "";
assert !(plans.chatgpt.shell.run.permissions ? fonts);
assert !(plans.chatgpt.shell.run.permissions ? fileChooser);
assert plans.chatgpt.shell.run.permissions == plans.chatgpt.app.run.permissions;
assert reject "onlyoffice" {
  desktop.apps.onlyoffice.entries.app.fonts = "system";
  desktop.appPolicy.deny = [ "fonts" ];
};
assert lib.hasInfix "glibc-locales" onlyofficeXim.environment.LOCALE_ARCHIVE;
assert onlyofficeXim.busProxy == null;
assert reject "vscode" {
  desktop.apps.vscode.entries.app.grants = {
    first = project;
    second = project // {
      source.home = "Projects";
    };
  };
};
assert reject "vscode" {
  desktop.appPolicy.roots = {
    a = "/data/dev";
    b = "/data/dev/code";
  };
  desktop.apps.vscode.entries.app.grants = {
    first = project // {
      source = {
        root = "a";
        relative = "code";
      };
    };
    second = project // {
      source = {
        root = "b";
        relative = "demo";
      };
    };
  };
};
assert reject "chatgpt" { desktop.apps.chatgpt.entries.app.grants.repo = project; };
assert reject "chatgpt" {
  desktop.apps.chatgpt.enable = true;
  desktop.apps.chatgpt.entries.shell.portal = lib.mkForce "desktop";
};
assert reject "wine" {
  desktop.apps.wine.enable = true;
  desktop.apps.wine.entries.shell.network = lib.mkForce "host";
};
assert reject "v2rayn" { desktop.apps.v2rayn.entries.shell.enable = true; };
assert reject "v2rayn" { desktop.appPolicy.deny = [ "network" ]; };
assert reject "v2rayn" { desktop.apps.v2rayn.package = pkgs.hello; };
assert reject "v2rayn" { desktop.apps.v2rayn.entries.app.grants.f = project; };
pkgs.runCommand "sandbox-security-check" { } ''
  test -x ${rustRuntime}/bin/app-launcher
  test -x ${rustRuntime}/bin/app-instance-runner
  test -x ${rustRuntime}/bin/xdg-open-portal
  grep -Fx 'inode/directory=firefox-app-default-opener.desktop;' ${configuredFirefoxDefaultOpenData}/share/applications/mimeapps.list
  grep -Fx 'text/plain=firefox-app-default-opener.desktop;' ${configuredFirefoxDefaultOpenData}/share/applications/mimeapps.list
  grep -Fx 'image/png=firefox-app-default-opener.desktop;' ${configuredFirefoxDefaultOpenData}/share/applications/mimeapps.list
  grep -Fx 'application/octet-stream=firefox-app-default-opener.desktop;' ${configuredFirefoxDefaultOpenData}/share/applications/mimeapps.list
  grep -Fx 'Exec=/run/app-bin/yazi-default-open %F' ${configuredFirefoxDefaultOpenData}/share/applications/firefox-app-default-opener.desktop
  grep -F 'xdg-open %s1' ${configuredFirefoxYaziConfig}/yazi.toml
  grep -F 'xdg-open %s1' ${configuredChatGPTShellYaziConfig}/yazi.toml
  ! grep -F 'shell ' ${configuredChatGPTShellYaziConfig}/keymap.toml
  touch "$out"
''
