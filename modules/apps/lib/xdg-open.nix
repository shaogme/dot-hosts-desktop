{ pkgs }:
pkgs.stdenv.mkDerivation {
  pname = "sandboxed-xdg-open";
  version = "1";
  src = ./xdg-open.c;
  dontUnpack = true;
  nativeBuildInputs = [ pkgs.pkg-config ];
  buildInputs = [ pkgs.glib ];
  buildPhase = ''
    $CC -std=c11 -Wall -Wextra -Werror \
      $(pkg-config --cflags gio-unix-2.0) \
      "$src" -o xdg-open \
      $(pkg-config --libs gio-unix-2.0)
  '';
  installPhase = ''
    install -Dm755 xdg-open "$out/bin/xdg-open"
  '';
}
