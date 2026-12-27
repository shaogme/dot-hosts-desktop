set -euo pipefail
for tool in gcc ldd pkg-config python3 node pnpm yarn file fd less wget zip unzip 7z \
  zstd perl ruby ip ping dig strace lsof vim nano tput jq rg gh git curl bwrap rsync \
  nixfmt direnv qemu-system-x86_64 podman; do
  command -v "$tool"
done
perl -MJSON -e 'exit 0'
qemu-system-x86_64 --version
podman --version
test -r "$DIRENV_CONFIG/lib/nix-direnv.sh"
grep -Eq '^Seccomp:[[:space:]]+2$' /proc/self/status
python3 -c 'import os; assert not [n for n in os.listdir("/proc/self/fd") if int(n) > 2 and os.path.exists("/proc/self/fd/" + n)]'
grep -Eq '^CapEff:[[:space:]]+0000000000000000$' /proc/self/status
if [[ $1 == shell ]]; then
  test ! -e /dev/kvm && test ! -e /dev/net/tun && test ! -e /sys/fs/cgroup
  test -z "${WAYLAND_DISPLAY-}${DISPLAY-}${DBUS_SESSION_BUS_ADDRESS-}"
fi
test "$(nix config show sandbox)" = true
test "$(nix config show sandbox-fallback)" = false
touch /workspace/outside
cat > /tmp/build.nix <<'NIX'
derivation {
  name = "chatgpt-isolation";
  system = builtins.currentSystem;
  builder = "/bin/sh";
  args = [ "-ec" "test ! -e /workspace/outside; test ! -d /home/chatgpt; echo isolated > $out" ];
}
NIX
result=$(nix build --offline --impure --no-link --print-out-paths -f /tmp/build.nix)
test "$(cat "$result")" = isolated
