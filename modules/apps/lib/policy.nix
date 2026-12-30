{ lib }:
with lib;
let
  dimensions = {
    network = [ "host" ];
    display = [
      "wayland"
      "wayland-x11"
      "x11"
    ];
    audio = [ "pulse" ];
    route = [ "bypass" ];
    graphics = [ "render" ];
    fonts = [ "system" ];
    drivers32 = [ "enabled" ];
    nested = [ "user" ];
    portal = [ "desktop" ];
    fileChooser = [ "desktop" ];
    xdgOpen = [ "host" ];
    notifications = [ "notify" ];
    tray = [ "status-notifier" ];
    inputMethod = [
      "fcitx"
      "ibus"
      "fcitx-ibus"
      "fcitx-xim"
      "wayland-text-v3"
    ];
    seccomp = [ "development" ];
    cgroup = [ "read" ];
    kvm = [ "device" ];
    tun = [ "device" ];
    gamepad = [ "joystick" ];
  };
  safeName = s: builtins.match "[a-zA-Z0-9][a-zA-Z0-9._-]*" s != null;
  relative =
    s:
    builtins.isString s
    && !builtins.hasContext s
    && all (
      part:
      !(elem part [
        ""
        "."
        ".."
      ])
      && builtins.match ".*[[:cntrl:]$`~\\\\].*" part == null
    ) (splitString "/" s);
  protected = [
    ".sandboxes"
    ".ssh"
    ".gnupg"
    ".aws"
    ".kube"
    ".pki"
    ".password-store"
    ".config"
    ".local"
    ".docker"
    ".netrc"
    ".git-credentials"
    ".mozilla"
    ".azure"
    ".cargo"
    ".npmrc"
    ".configstore"
  ];
  dataPath = s: relative s && !any (part: elem part protected) (splitString "/" s);
  rootPath =
    s:
    builtins.isString s
    && !builtins.hasContext s
    && hasPrefix "/" s
    && s != "/"
    && dataPath (removePrefix "/" s);
  option = type: mkOption { inherit type; };
  default =
    type: value:
    mkOption {
      inherit type;
      default = value;
    };
  nullable = t: default (types.nullOr t) null;
  reason = types.addCheck types.str (s: builtins.match ".*[^[:space:]].*" s != null);
  mode = types.enum [
    "ro"
    "rw"
  ];
  name = types.addCheck types.str safeName;
  grant = types.submodule {
    options = {
      purpose = option name;
      mode = option mode;
      reason = option reason;
      share = nullable name;
      target = default (types.submodule {
        options.home = nullable (types.addCheck types.str dataPath);
      }) { };
      source = option (
        types.submodule {
          options = {
            home = nullable (types.addCheck types.str dataPath);
            root = nullable name;
            relative = nullable (types.addCheck types.str dataPath);
          };
        }
      );
    };
  };
  selection = mapAttrs (_: values: nullable (types.enum values)) dimensions;
  repeatOpen = types.submodule {
    options = {
      strategy = option (
        types.enum [
          "reuse-sandbox"
          "activate-window"
          "independent"
        ]
      );
      windowAppIds = nullable (types.listOf name);
    };
  };
  maxLogBytes = types.addCheck types.int (value: value >= 4096 && value <= 1073741824);
  logLevel = types.enum [
    "trace"
    "debug"
    "info"
    "warn"
    "error"
    "off"
  ];
  logFormat = types.enum [
    "json"
    "text"
  ];
  logging = types.submodule {
    options = {
      enable = default types.bool true;
      maxBytes = nullable maxLogBytes;
      level = nullable logLevel;
      format = nullable logFormat;
    };
  };
  entry = types.submodule {
    options = selection // {
      enable = nullable types.bool;
      grants = default (types.attrsOf grant) { };
      fileManager = nullable (types.addCheck types.str safeName);
      logging = default logging { };
    };
  };
  sandboxIdentity = types.submodule {
    options = {
      name = default (types.addCheck types.str safeName) "app";
      home = default (types.addCheck types.str rootPath) "/home/app";
      privateStore = default types.bool false;
    };
  };
  activationRule = types.submodule {
    options = {
      kind = option (types.enum [ "exact" "namespace" ]);
      base = option (types.addCheck types.str (
        value:
        stringLength value <= 255
        && builtins.match "[a-zA-Z_][a-zA-Z0-9_-]*([.][a-zA-Z_][a-zA-Z0-9_-]*)+" value != null
      ));
      backend = default (types.enum [ "session" ]) "session";
    };
  };
  inboundRuleGroup = types.submodule {
    options = {
      method_calls = default (types.listOf types.attrs) [ ];
      unicast_signals = default (types.listOf types.attrs) [ ];
    };
  };
  inboundPolicy = types.submodule {
    options = {
      backend = default inboundRuleGroup { };
      peer = default inboundRuleGroup { };
    };
  };
  bus = types.submodule {
    options = genAttrs [ "see" "talk" "own" "client_calls" "client_broadcast_signals" "backend_broadcast_signals" ] (
      _: default (types.listOf types.attrs) [ ]
    ) // {
      inbound = default inboundPolicy { };
      activation = default (types.submodule {
        options = {
          start = default (types.listOf activationRule) [ ];
          list = default (types.listOf activationRule) [ ];
        };
      }) { };
    };
  };
  mkBusProxy =
    policy:
    if all (rules: rules == [ ]) [
      policy.see
      policy.talk
      policy.own
      policy.client_calls
      policy.client_broadcast_signals
      policy.backend_broadcast_signals
      policy.inbound.backend.method_calls
      policy.inbound.backend.unicast_signals
      policy.inbound.peer.method_calls
      policy.inbound.peer.unicast_signals
      policy.activation.start
      policy.activation.list
    ]
    then null
    else {
      policy = policy // { activation = mapAttrs (_: unique) policy.activation; };
      backends = [ { name = "session"; address.kind = "session"; } ];
      defaultBackend = "session";
      routes = [ ];
      deny = [ ];
      aliases = [ ];
    };
  budget = types.submodule {
    options = {
      optIn = default types.bool false;
      bus = default bus { };
      domain = nullable (types.addCheck types.str safeName);
      launcherName = nullable (types.addCheck types.str safeName);
      repeatOpen = option repeatOpen;
      schemes = default (types.listOf name) [ ];
      required = default (types.submodule { options = selection; }) { };
      optional = default (types.submodule {
        options = mapAttrs (_: values: default (types.listOf (types.enum values)) [ ]) dimensions // {
          files = default (types.attrsOf (
            types.submodule {
              options = {
                kind = option (
                  types.enum [
                    "file"
                    "directory"
                  ]
                );
                modes = option (types.listOf mode);
              };
            }
          )) { };
        };
      }) { };
      reasons = default (types.attrsOf reason) { };
    };
  };
  load =
    id:
    let
      raw = import (../. + "/${id}/policy.nix");
      p =
        (evalModules {
          prefix = [ id ];
          modules = [
            {
              options = {
                id = option name;
                sandboxIdentity = default sandboxIdentity { };
                state.homeDirs = option (types.listOf (types.addCheck types.str relative));
                entries = option (types.attrsOf budget);
              };
            }
            raw
          ];
        }).config;
    in
    assert p.id == id && p.entries ? app && all safeName (attrNames p.entries);
    assert all (
      spec:
      let
        ids = spec.repeatOpen.windowAppIds or null;
      in
      if spec.repeatOpen.strategy == "activate-window" then
        builtins.isList ids && ids != [ ] && length (unique ids) == length ids
      else
        ids == null
    ) (attrValues p.entries);
    builtins.deepSeq p p;
  overlap = a: b: a == b || hasPrefix (a + "/") b || hasPrefix (b + "/") a;
  disjoint = paths: all (a: length (filter (overlap a) paths) == 1) paths;
  compile =
    id: settings:
    let
      policy = load id;
      entries = settings.entries or { };
      deny = settings.deny or [ ];
      resolve =
        key: spec:
        let
          cfg = entries.${key} or { };
          selected = filterAttrs (k: v: hasAttr k dimensions && v != null) cfg;
          required = filterAttrs (_: v: v != null) spec.required;
          optional = filterAttrs (k: v: k != "files" && v != [ ]) spec.optional;
          permissions = required // selected;
          reasons = spec.reasons;
          domain =
            if spec.domain != null then
              spec.domain
            else if key == "app" || key == "shell" then
              id
            else
              "${id}-${key}";
          resolveFile =
            label: g:
            let
              purpose =
                spec.optional.files.${g.purpose} or (throw "${id}.${key}: forbidden purpose ${g.purpose}");
              s = g.source;
              targetConfig = g.target or { };
              targetHome = targetConfig.home or null;
              share = g.share or null;
              root = s.root or null;
              home = s.home or null;
              rel = s.relative or null;
              base =
                if root == null then "HOME" else settings.roots.${root} or (throw "Unregistered data root ${root}");
              path = if root == null then home else rel;
            in
            assert safeName label && dataPath path;
            assert (root == null && rel == null) || (root != null && home == null && rootPath base);
            assert elem g.mode purpose.modes && !(elem "files" deny || elem "files.${g.purpose}" deny);
            assert share == null || purpose.kind == "directory";
            assert targetHome == null || purpose.kind == "directory";
            {
              inherit base path;
              inherit (purpose) kind;
              inherit (g) mode purpose reason;
              inherit share;
              target.home = targetHome;
              device = if root == null then null else settings.devices.${root} or null;
            };
          grants = mapAttrs resolveFile (cfg.grants or { });
          paths = mapAttrsToList (_: g: "${g.base}/${g.path}") grants;
          targets = mapAttrsToList (
            label: g: if g.target.home == null then "grants/${label}" else "HOME/${g.target.home}"
          ) grants;
          requested = cfg.enable or null;
          enabled = if requested == null then !spec.optIn else requested;
          fileManager = cfg.fileManager or null;
          launcherName =
            if spec.launcherName != null then
              spec.launcherName
            else if key == "app" then
              id
            else
              "${id}-${key}";
          loggingSettings = cfg.logging or { };
          logging = {
            enabled = loggingSettings.enable or true;
            maxBytes =
              if (loggingSettings.maxBytes or null) == null then
                settings.logging.maxBytes or (16 * 1024 * 1024)
              else
                loggingSettings.maxBytes;
            level =
              if (loggingSettings.level or null) == null then
                settings.logging.level or "info"
              else
                loggingSettings.level;
            format =
              if (loggingSettings.format or null) == null then
                settings.logging.format or "json"
              else
                loggingSettings.format;
          };
        in
        assert enabled || (spec.optIn && selected == { } && grants == { });
        assert all (k: elem selected.${k} (optional.${k} or [ ]) && !(hasAttr k required)) (
          attrNames selected
        );
        assert !enabled || all (k: !(elem k deny)) (attrNames permissions);
        assert !enabled || !(permissions ? gamepad) || (settings.gamepad or null) != null;
        assert all (
          k:
          hasAttr k dimensions
          || elem k [
            "enable"
            "grants"
            "fileManager"
            "logging"
          ]
        ) (attrNames cfg);
        assert all (k: safeName k && spec.optional.files.${k}.modes != [ ]) (attrNames spec.optional.files);
        assert all (k: hasAttr k reasons) (
          attrNames (required // optional) ++ map (k: "files.${k}") (attrNames spec.optional.files)
        );
        assert
          !(permissions ? route)
          || (permissions.network or null == "host" && (settings.bypassGid or null) != null);
        assert
          !(permissions ? route && permissions ? fileChooser)
          || throw "${id}.${key}: route=bypass is incompatible with fileChooser=desktop (document portal FUSE requires the original GID)";
        assert disjoint paths;
        assert disjoint targets;
        {
          inherit
            enabled
            domain
            required
            selected
            permissions
            reasons
            grants
            deny
            fileManager
            launcherName
            logging
            ;
          inherit (policy) sandboxIdentity;
          inherit (spec) bus;
          inherit (spec) schemes;
          repeatOpen = {
            inherit (spec.repeatOpen) strategy;
          }
          // optionalAttrs (spec.repeatOpen.strategy == "activate-window") {
            windowAppIds = spec.repeatOpen.windowAppIds;
          };
          gamepad = if permissions ? gamepad then settings.gamepad else null;
          transfers =
            filter
              (
                purpose: hasAttr purpose spec.optional.files && !(elem "files" deny || elem "files.${purpose}" deny)
              )
              [
                "import"
                "export"
              ];
          bypassGid = if permissions ? route then settings.bypassGid else null;
          homeDirs = policy.state.homeDirs;
        };
      resolved = mapAttrs resolve policy.entries;
    in
    assert all safeName (attrNames (settings.roots or { }));
    assert all (k: hasAttr k policy.entries) (attrNames entries);
    assert !(resolved ? shell) || resolved.app.domain != resolved.shell.domain
      || (resolved.app.grants == resolved.shell.grants && resolved.app.permissions == resolved.shell.permissions);
    builtins.deepSeq resolved (filterAttrs (_: v: v.enabled) resolved);
in
{
  inherit
    bus
    mkBusProxy
    load
    compile
    overlap
    safeName
    ;
  entriesOption =
    id:
    default (types.submodule {
      options = mapAttrs (_: _: default entry { }) (load id).entries;
    }) { };
  systemOptions = {
    logging = default (types.submodule {
      options = {
        maxBytes = default maxLogBytes (16 * 1024 * 1024);
        level = default logLevel "info";
        format = default logFormat "json";
      };
    }) { };
    gamepad = nullable (
      types.submodule {
        options = {
          event = option (types.strMatching "event[0-9]+");
          serial = option (types.strMatching "[A-Za-z0-9_+.-]+");
        };
      }
    );
    roots = default (types.attrsOf (types.addCheck types.str rootPath)) { };
    devices = default (types.attrsOf (types.strMatching "[0-9]+:[0-9]+")) { };
    deny = default (types.listOf (types.enum (attrNames dimensions ++ [ "files" ]))) [ ];
  };
}
