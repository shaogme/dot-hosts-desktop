{
  config,
  lib,
  pkgs,
  ...
}:

with lib;

let
  cfg = config.desktop.fileChooser;
  managedBackend =
    if cfg.managedBackend == null then null else cfg.managedBackends.${cfg.managedBackend} or null;
  managedConfig =
    if managedBackend == null then
      null
    else
      pkgs.writeText "managed-filechooser-registry.json" (
        builtins.toJSON {
          version = 4;
          resultPathNamespace = "caller-sandbox";
          registry = cfg.managedEntries;
          fallbackCommand = null;
          capabilities = {
            multiple = managedBackend.capabilities.multiple;
            directory = managedBackend.capabilities.directory;
            save = managedBackend.capabilities.save;
            initialDirectory = managedBackend.capabilities.initialDirectory;
          };
        }
      );
in
{
  options.desktop.fileChooser = {
    managedBackend = mkOption {
      type = types.nullOr (
        types.addCheck types.str (value: builtins.match "[a-zA-Z0-9][a-zA-Z0-9._-]*" value != null)
      );
      default = null;
      description = "Managed application FileChooser runner and grant configuration.";
    };

    managedBackends = mkOption {
      type = types.attrsOf (
        types.submodule {
          options = {
            hostChooser = mkOption {
              type = types.nullOr types.package;
              default = null;
              description = "Host chooser used by explicit file import and export commands.";
            };
            hostPortalExecutor = mkOption {
              type = types.nullOr types.package;
              default = null;
              description = "NUL-result adapter for unmanaged desktop portal requests.";
            };
            launcher = mkOption {
              type = types.nullOr types.package;
              default = null;
              description = "Fixed launcher executed by the active app-instance-runner.";
            };
            terminalExecutable = mkOption {
              type = types.nullOr (types.addCheck types.str (value: hasPrefix "/nix/store/" value));
              default = null;
              description = "Store-backed terminal executable mounted inside chooser-enabled app sandboxes.";
            };
            rootPaths = mkOption {
              type = types.listOf types.package;
              default = [ ];
              description = "Store roots needed by chooser launchers, terminal and configuration.";
            };
            configMounts = mkOption {
              type = types.listOf (
                types.submodule {
                  options = {
                    source = mkOption { type = types.package; };
                    target = mkOption {
                      type = types.addCheck types.str (
                        value:
                        builtins.isString value
                        && hasPrefix "/" value
                        && value != "/"
                        && all (part: part != "" && part != "." && part != "..") (splitString "/" (removePrefix "/" value))
                      );
                    };
                  };
                }
              );
              default = [ ];
              description = "Additional read-only configuration mounts for the in-sandbox chooser.";
            };
            capabilities = mkOption {
              type = types.submodule {
                options = {
                  multiple = mkOption {
                    type = types.bool;
                    default = false;
                  };
                  directory = mkOption {
                    type = types.bool;
                    default = false;
                  };
                  save = mkOption {
                    type = types.bool;
                    default = false;
                  };
                  initialDirectory = mkOption {
                    type = types.bool;
                    default = false;
                  };
                };
              };
              default = { };
            };
          };
        }
      );
      default = { };
      description = "Registered sandbox chooser runtimes and host import/export choosers.";
    };

    managedEntries = mkOption {
      type = types.attrsOf types.anything;
      default = { };
      internal = true;
      description = "Generated app, entry, domain and grant registry for managed FileChooser requests.";
    };

    managedConfig = mkOption {
      type = types.nullOr types.path;
      readOnly = true;
      default = managedConfig;
      description = "Trusted registry configuration loaded by the hybrid Portal dispatcher.";
    };
  };

  config.assertions = [
    {
      assertion = cfg.managedBackend == null || managedBackend != null;
      message = "desktop.fileChooser.managedBackend must reference a registered managed backend";
    }
  ];
}
