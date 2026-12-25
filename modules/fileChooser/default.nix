{ config, lib, pkgs, ... }:

with lib;

let
  cfg = config.desktop.fileChooser;
  absoluteTarget = value:
    builtins.isString value
    && hasPrefix "/" value
    && value != "/"
    && all (part: part != "" && part != "." && part != "..") (
      splitString "/" (removePrefix "/" value)
    );
  chooserBackend =
    if cfg.backend == null then null
    else cfg.backends.${cfg.backend} or (throw "desktop.fileChooser.backend '${cfg.backend}' is not registered");
  dispatcher =
    if chooserBackend == null then null
    else
      let
        portalChooser = chooserBackend.portalChooser or null;
        configFile = pkgs.writeText "managed-filechooser-config.json" (builtins.toJSON {
          version = 2;
          registry = cfg.managedEntries;
          fallbackCommand = portalChooser;
          clientCommand = [ "${rustRuntime}/bin/managed-filechooser-client" ];
          capabilities = {
            multiple = chooserBackend.capabilities.multiple;
            directory = chooserBackend.capabilities.directory;
            save = chooserBackend.capabilities.save;
            initialDirectory = chooserBackend.capabilities.initialDirectory;
          };
        });
        rustRuntime = import ../apps/lib/rust-runtime.nix { inherit pkgs; };
      in
      pkgs.writeShellScriptBin "managed-filechooser" ''
        exec ${rustRuntime}/bin/managed-filechooser-dispatcher --config ${configFile} -- "$@"
      '';
in
{
  options.desktop.fileChooser = {
    backend = mkOption {
      type = types.nullOr (types.addCheck types.str (value: builtins.match "[a-zA-Z0-9][a-zA-Z0-9._-]*" value != null));
      default = null;
      description = "Backend used for managed application FileChooser requests.";
    };

    backends = mkOption {
      type = types.attrsOf (types.submodule {
        options = {
          hostChooser = mkOption { type = types.nullOr types.package; default = null; };
          portalChooser = mkOption {
            type = types.nullOr (types.addCheck (types.listOf types.str) (argv: argv != [ ] && hasPrefix "/nix/store/" (head argv)));
            default = null;
          };
          capabilities = mkOption {
            type = types.submodule {
              options = {
                multiple = mkOption { type = types.bool; default = false; };
                directory = mkOption { type = types.bool; default = false; };
                save = mkOption { type = types.bool; default = false; };
                initialDirectory = mkOption { type = types.bool; default = false; };
              };
            };
            default = { };
          };
        };
      });
      default = { };
      description = "Registered managed FileChooser backends.";
    };

    managedEntries = mkOption {
      type = types.attrsOf types.anything;
      default = { };
      internal = true;
      description = "Generated managed app chooser launch registry.";
    };

    portalWrapper = mkOption {
      type = types.nullOr types.package;
      readOnly = true;
      default = if dispatcher == null then null else dispatcher;
      description = "Host-side dispatcher used by the standard FileChooser portal backend.";
    };
  };

  config.assertions = [
    {
      assertion = cfg.backend == null || builtins.hasAttr cfg.backend cfg.backends;
      message = "desktop.fileChooser.backend must reference a registered backend";
    }
  ];
}
