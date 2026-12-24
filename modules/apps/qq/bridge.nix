{ pkgs }:

pkgs.rustPlatform.buildRustPackage {
  pname = "qq-wayland-clipboard-bridge";
  version = "0.1.0";
  src = ../../../rust;
  cargoLock.lockFile = ../../../rust/Cargo.lock;
  cargoBuildFlags = [ "-p" "qq-clipboard-bridge" ];
  dontCargoInstall = true;
  installPhase = ''
    runHook preInstall
    install -Dm755 "target/${pkgs.stdenv.hostPlatform.rust.rustcTarget}/release/libqq_clipboard_bridge.so" "$out/lib/libqq_clipboard_bridge.so"
    runHook postInstall
  '';
  meta = {
    description = "QQ X11 clipboard to Wayland data-control bridge";
    platforms = pkgs.lib.platforms.linux;
  };
}
