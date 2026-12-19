{ lib, config, ... }:
let
  policy = import ./policy.nix { inherit lib; };
  cfg = config.desktop.appPolicy;
  active = lib.concatMap lib.attrValues (lib.attrValues cfg.active);
  paths = lib.concatMap (entry: map (g: {
    inherit (entry) domain;
    source = "${g.base}/${g.path}";
    inherit (g) kind mode share;
  }) (lib.attrValues entry.grants)) active;
  compatibleSharedGrant = a: b:
    a.source == b.source
    && a.kind == "directory"
    && b.kind == "directory"
    && a.mode == b.mode
    && a.share != null
    && a.share == b.share;
in
{
  options.desktop.appPolicy = policy.systemOptions // {
    active = lib.mkOption {
      type = lib.types.attrsOf lib.types.raw;
      internal = true;
      default = {};
    };
  };
  config.assertions = [
    {
      assertion = lib.all (a: lib.all (b:
        a.domain == b.domain
        || !policy.overlap a.source b.source
        || compatibleSharedGrant a b
      ) paths) paths;
      message = "desktop.apps: overlapping grants in different state domains";
    }
    {
      assertion = lib.all policy.safeName (builtins.attrNames cfg.roots);
      message = "desktop.appPolicy.roots requires safe names and absolute paths";
    }
    {
      assertion = lib.all (name: builtins.hasAttr name cfg.roots) (builtins.attrNames cfg.devices);
      message = "desktop.appPolicy.devices requires a registered data root";
    }
  ];
}
