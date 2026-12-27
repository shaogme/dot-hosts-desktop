{
  name,
  description,
  package,
  aliases ? [ ],
  policyAliasTargets ? { },
  removedOptions ? [ ],
  windowRules ? [ ],
  extraOptions ? { },
  extraConfig ? (cfg: { }),
  aliasPackages ? { },
}:
{
  config,
  pkgs,
  lib,
  options,
  ...
}:
with lib;
let
  cfg = config.desktop.apps.${name};
  policy = import ./policy.nix { inherit lib; };
  fileManagerSettings = optionalAttrs (hasAttrByPath [ "desktop" "fileManager" "backends" ] options) {
    fileManagers = config.desktop.fileManager.backends;
  };
  fileChooserSettings =
    optionalAttrs (hasAttrByPath [ "desktop" "fileChooser" "managedBackends" ] options)
      {
        managedFileChooserBackends = config.desktop.fileChooser.managedBackends;
        managedFileChooserBackend = config.desktop.fileChooser.managedBackend;
        hostChooser =
          if
            config.desktop.fileChooser.managedBackend != null
            && builtins.hasAttr config.desktop.fileChooser.managedBackend config.desktop.fileChooser.managedBackends
          then
            config.desktop.fileChooser.managedBackends.${config.desktop.fileChooser.managedBackend}.hostChooser
              or null
          else
            null;
      };
  settings = {
    inherit (cfg) entries;
    niriPackage =
      if options ? desktop.windowManager.niri.package then
        config.desktop.windowManager.niri.package
      else
        pkgs.niri;
    inherit (config.desktop.appPolicy)
      roots
      devices
      deny
      gamepad
      logging
      ;
    fontPackages = config.fonts.packages;
    fontConfig = {
      defaultFonts = config.fonts.fontconfig.defaultFonts;
      localConf = config.fonts.fontconfig.localConf or "";
      confPackages = config.fonts.fontconfig.confPackages or [ ];
    };
    bypassGid =
      if config.services.socks-tun.enable or false then config.users.groups.proxy-bypass.gid else null;
  }
  // fileManagerSettings
  // fileChooserSettings;
  policyAliasFor = alias: policyAliasTargets.${alias} or alias;
  policyAliases = unique (
    filter (entry: hasAttr entry (policy.load name).entries) (map policyAliasFor aliases)
  );
  policyAliasEnabled =
    policyEntry:
    any (alias: policyAliasFor alias == policyEntry && config.desktop.apps.${alias}.enable) aliases;
  packageEntrySettings = settings // {
    entries =
      settings.entries
      // genAttrs policyAliases (
        policyEntry:
        (settings.entries.${policyEntry} or { }) // { enable = policyAliasEnabled policyEntry; }
      );
  };
  activeSettings = packageEntrySettings // {
    entries = packageEntrySettings.entries // {
      app = (packageEntrySettings.entries.app or { }) // {
        enable = cfg.enable;
      };
    };
  };
  packageSettings = packageEntrySettings // {
    globalActive = config.desktop.appPolicy.active;
  };
  resolved = (if isPath package then import package else package) {
    inherit pkgs lib;
    settings = packageSettings;
  };
  enabled = cfg.enable || any (alias: config.desktop.apps.${alias}.enable) aliases;
  resolvedAliases = genAttrs aliases (
    alias:
    if hasAttr alias aliasPackages then
      aliasPackages.${alias} {
        inherit pkgs lib;
        package = resolved;
        settings = packageSettings;
      }
    else
      resolved
  );
  removed =
    field:
    mkRemovedOptionModule [
      "desktop"
      "apps"
      name
      field
    ] "Use desktop.apps.${name}.entries.app.grants with an explicit purpose and mode.";
in
{
  imports = [
    ./system-policy.nix
    (removed "sandbox")
    (removed "isolatedHome")
  ]
  ++ map removed removedOptions
  ++ map (
    alias:
    mkRemovedOptionModule [
      "desktop"
      "apps"
      alias
      "package"
    ] "Configure desktop.apps.${name}.entries instead."
  ) aliases;
  options.desktop.apps = {
    ${name} = {
      enable = mkEnableOption description;
      entries = policy.entriesOption name;
      package = mkOption {
        type = types.package;
        readOnly = true;
      };
      windowRules = mkOption {
        type = types.listOf (types.attrsOf types.anything);
        default = unique (windowRules ++ (resolved.windowRules or [ ]));
      };
    }
    // extraOptions;
  }
  // genAttrs aliases (alias: {
    enable = mkEnableOption "${description} (${alias})";
  });
  config = mkMerge [
    { desktop.apps.${name}.package = resolved; }
    (mkIf enabled {
      desktop.appPolicy.active.${name} = policy.compile name activeSettings;
      environment.pathsToLink = [ "/share/managed-apps" ];
    })
    (
      if hasAttrByPath [ "desktop" "fileChooser" "managedEntries" ] options then
        (mkIf enabled {
          desktop.fileChooser.managedEntries =
            let
              active = config.desktop.appPolicy.active.${name} or { };
              plans = resolved.passthru.plans or resolved.plans or { };
              entries = filterAttrs (
                entry: entryPolicy:
                builtins.hasAttr entry plans && (entryPolicy.permissions.fileChooser or null) == "desktop"
              ) active;
            in
            mapAttrs' (
              entry: policy:
              nameValuePair "managed-app-filechooser-${name}-${entry}" {
                appId = name;
                inherit entry;
                inherit (plans.${entry}.run) domain;
                home = plans.${entry}.run.environment.HOME;
                grants = mapAttrsToList (grantName: grant: {
                  internal =
                    if grant.target.home == null then
                      "/grants/${grantName}"
                    else
                      "${plans.${entry}.run.environment.HOME}/${grant.target.home}";
                  inherit (grant) mode kind;
                  inherit (grant) base path;
                }) plans.${entry}.run.grants;
              }
            ) entries;
        })
      else
        { }
    )
    (mkIf cfg.enable (mkMerge [
      {
        environment.systemPackages = [ cfg.package ];
      }
      (optionalAttrs (options ? desktop.windowManager.niri.extraRules) {
        desktop.windowManager.niri.extraRules = cfg.windowRules;
      })
      (extraConfig cfg)
    ]))
    (mkMerge (
      map (
        alias:
        mkIf config.desktop.apps.${alias}.enable {
          environment.systemPackages = [ resolvedAliases.${alias} ];
        }
      ) aliases
    ))
  ];
}
