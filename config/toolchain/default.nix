{ lib, ... }:

{
  # ==========================================
  # 开发工具链 (Rust)
  # ==========================================
  desktop.toolchain.rust = {
    enable = lib.mkDefault true;
    targets = lib.mkDefault [
      "x86_64-unknown-linux-musl"
      "wasm32-unknown-unknown"
    ];
  };
}
