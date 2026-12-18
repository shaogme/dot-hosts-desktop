{ pkgs, lib }:

{
  # 构建期预烘焙环境与启动脚本.
  mkLauncherEnv =
    { pname
    , unpacked
    , execPath
    , env ? { }
    , preRunHooks ? [ ]
    , runInDirectory ? null
    }:
    let
      customExports = lib.concatStringsSep "\n"
        (lib.mapAttrsToList (k: v: "export ${k}=${lib.escapeShellArg (toString v)}") env);

      preRunLines = lib.concatStringsSep "\n" (map
        (h: builtins.replaceStrings [ "@UNPACKED@" ] [ (toString unpacked) ] (toString h))
        preRunHooks);

      runDir =
        if runInDirectory == null then null
        else if lib.hasPrefix "/" runInDirectory then runInDirectory
        else "${unpacked}/${runInDirectory}";

      profile = customExports;

      targetBin = "${unpacked}/${execPath}";

      runScript =
        if preRunHooks == [ ] && runDir == null then
          targetBin
        else
          pkgs.writeShellScript "${pname}-run" ''
            ${preRunLines}
            ${if runDir != null then "cd \"${runDir}\"" else ""}
            exec "${targetBin}" "$@"
          '';
    in
    { inherit profile runScript; };
}
