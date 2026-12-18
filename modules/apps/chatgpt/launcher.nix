{
  pkgs,
  lib,
  app,
  fhs,
  tools,
  settings,
  fontConfigDir,
}:
let
  seccomp = pkgs.runCommandCC "chatgpt-seccomp.bpf" { buildInputs = [ pkgs.libseccomp ]; } ''
    $CC ${./seccomp.c} -lseccomp -o compile-filter
    ./compile-filter > "$out"
  '';
  fallbackFonts = pkgs.makeFontsConf {
    fontDirectories = [
      pkgs.dejavu_fonts
      pkgs.noto-fonts-cjk-sans
      pkgs.noto-fonts-color-emoji
    ];
  };
  nixConf = pkgs.writeText "chatgpt-nix.conf" ''
    experimental-features = nix-command flakes
    build-users-group =
    sandbox = true
    sandbox-fallback = false
    accept-flake-config = false
    require-sigs = true
    max-jobs = 2
    cores = 4
  '';
  # All runtime references must be reachable from this single GC root.
  init = pkgs.writeShellScript "chatgpt-init" ''
    set -eu
    export PATH="$HOME/.nix-profile/bin:$HOME/.cargo/bin:${tools}/bin:/usr/bin:/usr/sbin"
    export SSL_CERT_FILE=${pkgs.cacert}/etc/ssl/certs/ca-bundle.crt
    export NIX_SSL_CERT_FILE="$SSL_CERT_FILE" NIX_REMOTE=local
    export NIX_CONF_DIR=${
      pkgs.runCommand "chatgpt-config" { } ''
        mkdir "$out"
        ln -s ${nixConf} "$out/nix.conf"
      ''
    }
    test -d ${pkgs.mesa}
    test -d ${pkgs.glibc}
    ${
      if fontConfigDir != null then
        ''
          # NixOS fonts.conf includes /etc/fonts/conf.d by absolute path.
          ln -s ${fontConfigDir} /etc/fonts
          export FONTCONFIG_FILE=/etc/fonts/fonts.conf
        ''
      else
        ''
          export FONTCONFIG_FILE=${fallbackFonts}
        ''
    }
    export DIRENV_CONFIG="$HOME/.config/direnv"
    mkdir -p "$DIRENV_CONFIG/lib"
    ln -sfn ${pkgs.nix-direnv}/share/nix-direnv/direnvrc "$DIRENV_CONFIG/lib/nix-direnv.sh"
    export TERMINFO_DIRS=${pkgs.ncurses}/share/terminfo
    export RUSTUP_HOME="$HOME/.rustup" CARGO_HOME="$HOME/.cargo"
    export LANG=C.UTF-8
    # Bubblewrap maps a single host UID. VFS can unpack multi-owner layers
    # without delegating host subuid ranges or mounting host container storage.
    if [[ $1 == container ]]; then
    mkdir -p /var/tmp /etc/containers
    ln -s ${pkgs.skopeo.policy}/default-policy.json /etc/containers/policy.json
    cat > /etc/containers/storage.conf <<'EOF'
    [storage]
    driver = "vfs"
    runroot = "/tmp/storage"
    graphroot = "/home/chatgpt/.local/share/containers/vfs"
    [storage.options.vfs]
    ignore_chown_errors = "true"
    EOF
    fi
    mkdir -p /nix/var/nix/gcroots
    ln -sfn "$0" /nix/var/nix/gcroots/chatgpt
    # Keep the FHS tree reachable even though it is mounted at /usr.
    test -d ${fhs}/usr
    printf '/usr/lib64\n' >/etc/ld.so.conf
    ${pkgs.glibc.bin}/bin/ldconfig -X -f /etc/ld.so.conf -C /etc/ld.so.cache
    if [[ $1 != app ]]; then
      shift
      exec ${pkgs.bashInteractive}/bin/bash "$@"
    fi
    shift
    export LD_LIBRARY_PATH=/usr/lib64
    exec ${app}/bin/chatgpt --ozone-platform=wayland "$@"
  '';
in
import ../lib/managed.nix {
  inherit pkgs lib settings fhs;
  id = "chatgpt";
  command = entry: [ (toString init) entry ];
  cwd = "/workspace";
  filter = seccomp;
}
