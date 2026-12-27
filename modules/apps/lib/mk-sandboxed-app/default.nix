{
  pkgs,
  lib ? pkgs.lib,
  settings ? { },
}:

let
  typesLib = import ./types.nix { inherit lib; };
  unpackedLib = import ./mk-unpacked.nix { inherit pkgs lib; };
  fhsBasesLib = import ./fhs-bases.nix { inherit lib; };
  fhsEnvLib = import ./mk-fhs-env.nix { inherit pkgs lib; };
  launcherLib = import ./mk-launcher-env.nix { inherit pkgs lib; };
  wineLauncherLib = import ./mk-wine-launcher.nix { inherit pkgs lib; };
  desktopLib = import ./mk-desktop.nix { inherit pkgs lib; };
  fetchWithRetry = import ../fetch-with-retry.nix { inherit pkgs lib; };

  # 核心装配
  mkCore =
    {
      pname,
      version,
      src,
      execPath ? null,
      desktopExecPath ? null,
      desktopPreRunHooks ? [ ],
      desktopBinaryName ? "${pname}-gui",
      winExecPath ? null,
      wine ? null,
      binaryName ? pname,
      fhsBase,
      extraPkgs ? null,
      env ? { },
      preloadLibraries ? [ ],
      preRunHooks ? [ ],
      runInDirectory ? null,
      fhsExtraCommands ? [ ],
      postUnpackHooks ? [ ],
      postBuildHooks ? [ ],
      icons ? null,
      desktop ? { },
      aliases ? [ ],
      entryCommands ? { },
      windowRules ? [ ],
      multiArch ? false,
      multiPkgs ? null,
      includeClosures ? false,
      _expectedQtMajor ? null,
    }:
    let
      isWine = winExecPath != null || wine != null;
      baseQtMajor = fhsBase.qtMajor or null;
      _checkExec =
        if !isWine && execPath == null then
          throw "mkSandboxedApp: 必须提供 execPath (若为 wineApp 可省略 winExecPath 以进入通用 Wine 容器模式)"
        else
          true;
      _checkQtMajor =
        if
          !(builtins.elem _expectedQtMajor [
            null
            5
            6
          ])
        then
          throw "mkSandboxedApp: Qt 主版本必须为 null、5 或 6"
        else if baseQtMajor != _expectedQtMajor then
          throw "mkSandboxedApp: '${pname}' expects Qt ${
            if _expectedQtMajor == null then "none" else toString _expectedQtMajor
          }, but FHS base '${fhsBase.label}' has Qt ${
            if baseQtMajor == null then "none" else toString baseQtMajor
          }"
        else
          true;

      srcADT = typesLib.normalizeSrc { inherit src; };
      unpacked = unpackedLib.mkUnpacked {
        inherit
          pname
          version
          srcADT
          postUnpackHooks
          ;
      };

      normalizedPreloadLibraries = typesLib.normalizePreloadLibraries { inherit preloadLibraries; };
      staticEnv =
        typesLib.normalizeEnv { inherit env; }
        // lib.optionalAttrs (normalizedPreloadLibraries != [ ]) {
          LD_PRELOAD = lib.concatStringsSep ":" normalizedPreloadLibraries;
        };

      launcher =
        if isWine then
          let
            wineCfg = typesLib.normalizeWine (if wine != null then wine else { });
            wineLauncherArgs = {
              inherit
                pname
                unpacked
                winExecPath
                wineCfg
                ;
              env = staticEnv;
              inherit preRunHooks runInDirectory;
            };
          in
          wineLauncherLib.mkWineLauncherEnv wineLauncherArgs
        else
          launcherLib.mkLauncherEnv {
            inherit pname unpacked execPath;
            env = staticEnv;
            inherit preRunHooks runInDirectory;
          };

      desktopLauncher =
        if desktopExecPath == null then
          null
        else
          launcherLib.mkLauncherEnv {
            pname = "${pname}-desktop";
            inherit unpacked;
            env = staticEnv;
            execPath = desktopExecPath;
            preRunHooks = desktopPreRunHooks;
            inherit runInDirectory;
          };

      extraBuildCommands = builtins.replaceStrings [ "@UNPACKED@" ] [ (toString unpacked) ] (
        typesLib.resolveExtraBuildCommands { inherit fhsExtraCommands; }
      );

      appFhsBase =
        if extraPkgs == null then
          fhsBase
        else
          let
            extraFn =
              if lib.isFunction extraPkgs then
                extraPkgs
              else if lib.isList extraPkgs then
                (_: extraPkgs)
              else
                throw "mkSandboxedApp: extraPkgs 必须是列表或函数 (pkgs: [ ... ])";
          in
          fhsBasesLib.extend fhsBase extraFn;
      hasSystemFonts = lib.any (
        entry: (lib.attrByPath [ "entries" entry "fonts" ] null settings) == "system"
      ) (builtins.attrNames (settings.entries or { }));
      appFhsBaseWithFonts =
        if hasSystemFonts then
          fhsBasesLib.extend appFhsBase (_: settings.fontPackages or [ ])
        else
          appFhsBase;
      effectiveFhsBase =
        if lib.attrByPath [ "entries" "app" "inputMethod" ] null settings == "fcitx" then
          fhsBasesLib.extend appFhsBaseWithFonts (
            p:
            [ p.fcitx5-gtk ]
            ++ (if _expectedQtMajor == 5 then [ p.libsForQt5.fcitx5-qt ] else [ ])
            ++ (if _expectedQtMajor == 6 then [ p.qt6Packages.fcitx5-qt ] else [ ])
          )
        else if lib.attrByPath [ "entries" "app" "inputMethod" ] null settings == "ibus" then
          fhsBasesLib.extend appFhsBaseWithFonts (p: [ p.ibus ])
        else if lib.attrByPath [ "entries" "app" "inputMethod" ] null settings == "fcitx-ibus" then
          fhsBasesLib.extend appFhsBaseWithFonts (p: [
            p.fcitx5-gtk
            p.ibus
          ])
        else if lib.attrByPath [ "entries" "app" "inputMethod" ] null settings == "fcitx-xim" then
          fhsBasesLib.extend appFhsBaseWithFonts (p: [ p.glibcLocales ])
        else
          appFhsBaseWithFonts;

      fhs = fhsEnvLib.mkFhsEnv {
        inherit
          pname
          extraBuildCommands
          multiArch
          multiPkgs
          includeClosures
          ;
        fhsBase = effectiveFhsBase;
      };
      init = pkgs.writeShellScript "${pname}-init" ''
        set -e
        ${launcher.profile}
        exec "${launcher.runScript}" "$@"
      '';
      desktopInit =
        if desktopLauncher == null then
          null
        else
          pkgs.writeShellScript "${pname}-desktop-init" ''
            set -e
            ${desktopLauncher.profile}
            exec "${desktopLauncher.runScript}" "$@"
          '';
      managed = import ../managed.nix {
        inherit
          pkgs
          lib
          settings
          fhs
          ;
        env = staticEnv;
        id = pname;
        qtMajor = _expectedQtMajor;
        command = entry: entryCommands.${entry} or (
          [ (toString init) ] ++ lib.optional isWine (if entry == "shell" then "wine-shell" else "wine")
        );
        desktopCommand =
          if desktopInit == null then null else [ (toString desktopInit) ] ++ lib.optional isWine "wine";
        wineAliases = lib.optionals isWine aliases;
        cwd = if runInDirectory == null then "/home/app" else "${unpacked}/${runInDirectory}";
      };
      wrapper = managed.launcher;
      ordinaryAliases =
        if isWine then
          [
            "wine-box"
            "wine-sandboxed"
          ]
        else
          aliases;

      iconsADT = typesLib.normalizeIcons { inherit icons; };
      desktopItem = desktopLib.mkDesktopItem {
        inherit pname desktop;
        binaryName = if desktopExecPath == null then binaryName else desktopBinaryName;
      };
      iconsDrv = desktopLib.mkIcons {
        inherit
          pname
          unpacked
          iconsADT
          aliases
          ;
      };
      aliasesDrv = desktopLib.mkAliases {
        inherit pname binaryName wrapper;
        aliases = ordinaryAliases;
      };
    in
    assert _checkExec;
    assert _checkQtMajor;
    desktopLib.mkFinalPackage {
      inherit
        pname
        version
        wrapper
        desktopItem
        iconsDrv
        aliasesDrv
        postBuildHooks
        unpacked
        fhs
        ;
      fhsBase = effectiveFhsBase;
      qtMajor = _expectedQtMajor;
      inherit (managed) plans fileManagerPlans desktopLauncher;
      windowRules = lib.unique windowRules;
    };

  withDefaults =
    defaults: args:
    let
      mergeExtraPkgs =
        d: a:
        let
          toFn =
            e:
            if e == null then
              null
            else if lib.isFunction e then
              e
            else if lib.isList e then
              (_: e)
            else
              throw "mkSandboxedApp: extraPkgs 必须是列表或函数 (pkgs: [ ... ])";
          dFn = toFn d;
          aFn = toFn a;
        in
        if dFn != null && aFn != null then
          (p: dFn p ++ aFn p)
        else if aFn != null then
          aFn
        else
          dFn;
    in
    mkCore (
      defaults
      // args
      // {
        env = (defaults.env or { }) // (args.env or { });
        preloadLibraries = (defaults.preloadLibraries or [ ]) ++ (args.preloadLibraries or [ ]);
        extraPkgs = mergeExtraPkgs (defaults.extraPkgs or null) (args.extraPkgs or null);
        fhsExtraCommands = (defaults.fhsExtraCommands or [ ]) ++ (args.fhsExtraCommands or [ ]);
        entryCommands = (defaults.entryCommands or { }) // (args.entryCommands or { });
        preRunHooks = (defaults.preRunHooks or [ ]) ++ (args.preRunHooks or [ ]);
        postUnpackHooks = (defaults.postUnpackHooks or [ ]) ++ (args.postUnpackHooks or [ ]);
        postBuildHooks = (defaults.postBuildHooks or [ ]) ++ (args.postBuildHooks or [ ]);
        aliases = (defaults.aliases or [ ]) ++ (args.aliases or [ ]);
        windowRules = (defaults.windowRules or [ ]) ++ (args.windowRules or [ ]);
        includeClosures = args.includeClosures or (defaults.includeClosures or false);
      }
    );

  base = args: mkCore args;

  desktopApp = args: withDefaults { fhsBase = fhsBasesLib.fhsBases.desktop-gui; } args;

  electronApp =
    args: withDefaults { fhsBase = fhsBasesLib.fhsBases.desktop-gui-electron-media; } args;

  firefoxApp =
    args:
    withDefaults {
      fhsBase = fhsBasesLib.fhsBases.desktop-gui-media;
      icons = {
        firefox = { };
      };
      env = {
        MOZ_DBUS_REMOTE = "1";
        MOZ_LEGACY_PROFILES = "1";
        MOZ_ALLOW_DOWNGRADE = "1";
      };
    } args;

  qtAppFor =
    qtMajor: defaultFhsBase: args:
    withDefaults {
      fhsBase = defaultFhsBase;
      _expectedQtMajor = qtMajor;
    } (args // { _expectedQtMajor = qtMajor; });

  qt5App = args: qtAppFor 5 fhsBasesLib.fhsBases.desktop-gui-electron-media-xcb-qt5 args;

  qt6App = args: qtAppFor 6 fhsBasesLib.fhsBases.desktop-gui-electron-media-xcb-qt6 args;

  webkitApp =
    args:
    withDefaults {
      fhsBase = fhsBasesLib.fhsBases.desktop-gui-webkitgtk;
    } args;

  dotnetApp =
    args:
    withDefaults {
      fhsBase = fhsBasesLib.fhsBases.desktop-gui-dotnet;
    } args;

  wineApp =
    args:
    let
      wineNormalized = typesLib.normalizeWine (args.wine or { });
      systemFontPackages =
        if (lib.attrByPath [ "entries" "app" "fonts" ] null settings) == "system" then
          settings.fontPackages or [ ]
        else
          [ ];
      wineWithSystemFonts = wineNormalized // {
        fonts = wineNormalized.fonts // {
          customFonts = wineNormalized.fonts.customFonts ++ systemFontPackages;
        };
      };
      customFhs =
        if wineNormalized.dxvk then
          fhsBasesLib.extend fhsBasesLib.fhsBases.desktop-gui-wine (p: [
            p.dxvk.bin
            (p.dxvk.out or p.dxvk)
          ])
        else
          fhsBasesLib.fhsBases.desktop-gui-wine;
      wineExtraCommands = [
        "mkdir -p $out/usr/bin"
        "ln -sf wine $out/usr/bin/wine64"
      ];
    in
    withDefaults {
      fhsBase = customFhs;
      wine = wineWithSystemFonts;
      fhsExtraCommands = wineExtraCommands;
    } (args // { wine = wineWithSystemFonts; });

in
{
  inherit fetchWithRetry;
  fetchDeb = fetchWithRetry;
  inherit
    base
    desktopApp
    electronApp
    firefoxApp
    qt5App
    qt6App
    webkitApp
    dotnetApp
    wineApp
    ;
  inherit (fhsBasesLib)
    fhsBases
    combine
    extend
    mkMultiFhsBase
    ;
}
