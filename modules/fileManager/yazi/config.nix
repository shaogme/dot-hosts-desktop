{
  pkgs,
  lib,
  cfg,
  portalOpen ? true,
  terminalKeybinds ? true,
  chooserMode ? false,
}:

with lib;

let
  themes = import ./themes.nix;
  tomlFormat = pkgs.formats.toml { };
  hasVideoPlayer = cfg.videoPlayer != null && cfg.videoPlayer != "";

  defaultSettings = {
    mgr = {
      ratio = [
        1
        4
        3
      ];
      sort_by = "alphabetical";
      sort_sensitive = false;
      sort_reverse = false;
      sort_dir_first = true;
      show_hidden = false;
      show_symlink = true;
      scrolloff = 5;
    };
    preview = {
      tab_size = 2;
      max_width = 1200;
      max_height = 1500;
      image_filter = "triangle";
      image_quality = 85;
    };
    opener = {
      edit = [
        {
          run = "${cfg.editor} %s";
          block = true;
          desc = "Edit";
        }
      ];
    }
    // optionalAttrs portalOpen {
      open = [
        {
          run = "xdg-open %s1";
          desc = "Open";
        }
      ];
      reveal = [
        {
          run = "xdg-open %d1";
          desc = "Reveal";
        }
      ];
    }
    // optionalAttrs hasVideoPlayer {
      play = [
        {
          run = ''${cfg.videoPlayer} "$@"'';
          orphan = true;
          desc = "Play";
        }
      ];
    };
    open.rules = filter (rule: rule.use != [ ]) ([
      {
        url = "*/";
        use = [ "edit" ] ++ optional portalOpen "open" ++ optional portalOpen "reveal";
      }
      {
        mime = "text/*";
        use = [ "edit" ] ++ optional portalOpen "reveal";
      }
      {
        mime = "image/*";
        use = optional portalOpen "open" ++ optional portalOpen "reveal";
      }
      {
        mime = "video/*";
        use = optional hasVideoPlayer "play" ++ optional portalOpen "open" ++ optional portalOpen "reveal";
      }
      {
        mime = "audio/*";
        use = optional hasVideoPlayer "play" ++ optional portalOpen "open" ++ optional portalOpen "reveal";
      }
      {
        url = "*";
        use = optional portalOpen "open" ++ optional portalOpen "reveal";
      }
    ]);
  };

  effectiveTerminalKeybind = if cfg.terminalKey != null then cfg.terminalKey else cfg.terminalKeybind;
  terminalKeybindKey =
    if effectiveTerminalKeybind.key != null then
      effectiveTerminalKeybind.key
    else
      effectiveTerminalKeybind.keybind;
  terminalKeybindCommand =
    if effectiveTerminalKeybind.terminal != null then
      effectiveTerminalKeybind.terminal
    else
      effectiveTerminalKeybind.command;
  terminalKeybindEnabled = effectiveTerminalKeybind.enable;
  terminalKeybindEntry =
    optional (terminalKeybinds && effectiveTerminalKeybind.enable && terminalKeybindCommand != "")
      {
        on = if isList terminalKeybindKey then terminalKeybindKey else [ terminalKeybindKey ];
        run = ''shell "${terminalKeybindCommand}" ${optionalString effectiveTerminalKeybind.orphan "--orphan"}'';
        desc = "在当前工作目录打开终端";
      };
  defaultKeymap = {
    mgr.prepend_keymap = [
      {
        on = [ "<C-q>" ];
        run = "close";
        desc = "关闭当前标签页或退出 Yazi";
      }
    ]
    ++ terminalKeybindEntry;
  };

  presetTheme = themes.presets.${cfg.themePreset} or { };
  mergedTheme = recursiveUpdate presetTheme cfg.theme;
  mergedSettings = recursiveUpdate defaultSettings cfg.settings;
  effectiveSettings = if chooserMode then recursiveUpdate mergedSettings {
    opener = { };
    open.rules = [ ];
  } else mergedSettings;
  baseMergedKeymap = recursiveUpdate defaultKeymap cfg.keymap;
  mergedKeymap =
    if cfg.keymap ? mgr && cfg.keymap.mgr ? prepend_keymap then
      recursiveUpdate baseMergedKeymap {
        mgr.prepend_keymap = defaultKeymap.mgr.prepend_keymap ++ cfg.keymap.mgr.prepend_keymap;
      }
    else
      baseMergedKeymap;

  baseYaziToml = tomlFormat.generate "yazi-base.toml" effectiveSettings;
  yaziTomlFile =
    if cfg.extraConfig != "" then
      pkgs.runCommand "yazi.toml" { } ''
        cat ${baseYaziToml} > $out
        echo "" >> $out
        cat ${pkgs.writeText "yazi-extra.toml" cfg.extraConfig} >> $out
      ''
    else
      baseYaziToml;
  keymapTomlFile = tomlFormat.generate "keymap.toml" mergedKeymap;
  themeTomlFile = tomlFormat.generate "theme.toml" mergedTheme;
  vfsTomlFile = tomlFormat.generate "vfs.toml" cfg.vfs;

  finalPackage =
    if cfg.package ? override && cfg.extraPackages != [ ] then
      cfg.package.override (old: {
        extraPackages = (old.extraPackages or [ ]) ++ cfg.extraPackages;
      })
    else
      cfg.package;

  baseFiles = {
    "yazi.toml".source = yaziTomlFile;
    "keymap.toml".source = keymapTomlFile;
    "theme.toml".source = themeTomlFile;
  }
  // optionalAttrs (cfg.vfs != { }) {
    "vfs.toml".source = vfsTomlFile;
  }
  // optionalAttrs (cfg.initLua != null) {
    "init.lua" =
      if builtins.isPath cfg.initLua then { source = cfg.initLua; } else { text = cfg.initLua; };
  }
  // (mapAttrs' (
    name: package: nameValuePair "plugins/${name}.yazi" { source = package; }
  ) cfg.plugins)
  // (mapAttrs' (
    name: package: nameValuePair "flavors/${name}.yazi" { source = package; }
  ) cfg.flavors);
  extraFiles = mapAttrs' (
    name: value:
    nameValuePair name (
      if isAttrs value && (value ? text || value ? source) then value else { text = value; }
    )
  ) cfg.extraConfigFiles;
  configFiles = baseFiles // extraFiles;
  fileSource =
    name: value:
    if isAttrs value && value ? source then
      value.source
    else if isAttrs value && value ? text then
      pkgs.writeText (baseNameOf name) value.text
    else
      value;
  configDirectory = pkgs.linkFarm "yazi-config" (
    mapAttrsToList (name: value: {
      inherit name;
      path = fileSource name value;
    }) configFiles
  );
  etcFiles = mapAttrs' (name: value: nameValuePair "xdg/yazi/${name}" value) configFiles;
  hmConfigFiles = mapAttrs' (name: value: nameValuePair "yazi/${name}" value) configFiles;
in
{
  inherit
    configDirectory
    etcFiles
    finalPackage
    hmConfigFiles
    keymapTomlFile
    terminalKeybindCommand
    terminalKeybindEnabled
    themeTomlFile
    vfsTomlFile
    yaziTomlFile
    ;
}
