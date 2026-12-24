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

          configFor = mkOption {
            type = types.nullOr (types.functionTo (types.nullOr types.package));
            default = null;
            description = "Build an entry-specific configuration directory from its host xdg-open permission.";
          };

          configTarget = mkOption {
            type = types.nullOr (types.addCheck types.str absoluteTarget);
            default = null;
            description = "Read-only configuration mount target inside the app sandbox.";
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
