{ pkgs, lib }:

let
  fhsBasesLib = import ./fhs-bases.nix { inherit lib; };
in
{
  # 专用 FHS 构造器
  mkFhsEnv =
    {
      pname,
      fhsBase,
      extraBuildCommands ? "",
      multiArch ? false,
      multiPkgs ? null,
      includeClosures ? false,
    }:
    let
      resolvedMulti = fhsBasesLib.resolveMultiPkgs fhsBase;
      effectiveMultiPkgs =
        if multiPkgs != null then
          (if lib.isFunction multiPkgs then (p: fhsBasesLib.dedupePkgs (multiPkgs p)) else multiPkgs)
        else
          resolvedMulti;
      effectiveMultiArch = multiArch || (effectiveMultiPkgs != null);

    in
    (pkgs.buildFHSEnv (
      {
        name = "${pname}-fhs";
        inherit extraBuildCommands;
        targetPkgs =
          p:
          fhsBasesLib.resolveTargetPkgs fhsBase p
          ++ [
            p.dejavu_fonts
            p.noto-fonts-cjk-sans
            p.adwaita-icon-theme
          ];
      }
      // lib.optionalAttrs effectiveMultiArch {
        multiArch = true;
        multiPkgs = effectiveMultiPkgs;
      }
      // lib.optionalAttrs includeClosures {
        includeClosures = true;
      }
    )).fhsenv;
}
