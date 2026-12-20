{ pkgs }:
let
  rustRuntime = import ./rust-runtime.nix { inherit pkgs; };
in
pkgs.runCommand "sandboxed-xdg-open-rust" { } ''
  install -Dm755 "${rustRuntime}/bin/xdg-open-portal" "$out/bin/xdg-open"
''
