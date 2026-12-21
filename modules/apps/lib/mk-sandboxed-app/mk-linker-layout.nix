{ pkgs, lib ? pkgs.lib, fhs, name, searchPaths ? [ "/usr/lib64" "/usr/lib32" "/usr/lib" ] }:

pkgs.runCommand "${name}-linker-layout" { } ''
  mkdir -p "$out/etc"
  : > "$TMPDIR/ld.so.conf"
  : > "$out/etc/ld.so.conf"
  for search_path in ${lib.escapeShellArgs searchPaths}; do
    fhs_directory="${fhs}$search_path"
    if [ -d "$fhs_directory" ]; then
      printf '%s\n' "$fhs_directory" >> "$TMPDIR/ld.so.conf"
      printf '%s\n' "$search_path" >> "$out/etc/ld.so.conf"
    fi
  done
  test -s "$TMPDIR/ld.so.conf"
  ${fhs}/usr/bin/ldconfig -X -f "$TMPDIR/ld.so.conf" -C "$out/etc/ld.so.cache"
  test -s "$out/etc/ld.so.cache"
''
