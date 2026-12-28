{ pkgs }:

pkgs.rustPlatform.buildRustPackage {
  pname = "waybar-data";
  version = "0.1.0";
  src = ../../../rust;
  cargoLock.lockFile = ../../../rust/Cargo.lock;
  cargoBuildFlags = [ "-p" "waybar-data" ];
  cargoTestFlags = [ "-p" "waybar-data" ];
  doCheck = true;
}
