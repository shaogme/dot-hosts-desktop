{ pkgs }:
pkgs.rustPlatform.buildRustPackage {
  pname = "managed-app-rust-runtime";
  version = "0.1.0";
  src = ../../../rust;
  cargoLock.lockFile = ../../../rust/Cargo.lock;
  nativeBuildInputs = [ pkgs.clippy pkgs.rustfmt ];
  cargoBuildFlags = [ "--workspace" ];
  cargoTestFlags = [ "--workspace" ];
  doCheck = true;
  preCheck = ''
    cargo fmt --all --check --manifest-path Cargo.toml
    cargo clippy --offline --workspace --all-targets -- -D warnings
  '';
  meta.platforms = pkgs.lib.platforms.linux;
}
