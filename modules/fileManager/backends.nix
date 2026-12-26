{ lib, ... }:

let
  inherit (lib) mkOption types;
  absoluteTarget =
    value:
    builtins.isString value
    && lib.hasPrefix "/" value
    && value != "/"
    && lib.all (part: part != "" && part != "." && part != "..") (
      lib.splitString "/" (lib.removePrefix "/" value)
    );
  configMount = types.submodule {
    options = {
      source = mkOption {
        type = types.package;
        description = "Store-backed configuration directory mounted read-only in the app sandbox.";
      };

      target = mkOption {
        type = types.addCheck types.str absoluteTarget;
        description = "Absolute configuration mount target inside the app sandbox.";
      };
    };
  };
in
{
  options.desktop.fileManager.backends = mkOption {
    type = types.attrsOf (
      types.submodule {
        options = {
          command = mkOption {
            type = types.addCheck (types.listOf types.str) (
              argv: argv != [ ] && lib.hasPrefix "/nix/store/" (builtins.head argv)
            );
            description = "Host store argv used to start this file manager backend.";
          };

          executableName = mkOption {
            type = types.addCheck types.str (value: builtins.match "[a-zA-Z0-9][a-zA-Z0-9._-]*" value != null);
            description = "Command name exposed inside the app sandbox.";
          };

          runtimePackages = mkOption {
            type = types.listOf types.package;
            default = [ ];
            description = "Additional packages exposed through the sandbox tools path.";
          };

          configMountsFor = mkOption {
            type = types.nullOr (types.functionTo (types.listOf configMount));
            default = null;
            description = "Build read-only configuration mounts for an entry, using its host xdg-open permission.";
          };

          environment = mkOption {
            type = types.attrsOf types.str;
            default = { };
            description = "Environment variables set when the backend starts.";
          };

          rootPaths = mkOption {
            type = types.listOf types.package;
            default = [ ];
            description = "Additional store roots kept in the app closure and private store bootstrap.";
          };

          defaultOpen = mkOption {
            default = null;
            type = types.nullOr (
              types.submodule {
                options = {
                  desktopName = mkOption {
                    type = types.addCheck types.str (
                      value: builtins.match "[a-zA-Z0-9][a-zA-Z0-9 ._-]*" value != null
                    );
                    description = "Display name for the sandbox-local default opener desktop entry.";
                  };

                  icon = mkOption {
                    type = types.addCheck types.str (
                      value: builtins.match "[a-zA-Z0-9][a-zA-Z0-9._-]*" value != null
                    );
                    description = "Icon name for the sandbox-local default opener desktop entry.";
                  };

                  mimeTypes = mkOption {
                    type = types.enum [ "all-regular-files-and-directories" ];
                    description = "MIME association strategy provided by this backend.";
                  };

                  command = mkOption {
                    type = types.addCheck (types.listOf types.str) (
                      argv: argv != [ ] && lib.hasPrefix "/nix/store/" (builtins.head argv)
                    );
                    description = "Store-backed argv used when the opener has no controlling terminal.";
                  };
                };
              }
            );
            description = "Optional sandbox-local XDG default opener metadata for this backend.";
          };
        };
      }
    );
    default = { };
    description = "Registered managed file manager backends.";
  };
}
