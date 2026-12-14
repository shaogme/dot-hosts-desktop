# Sourced at build time by launcher.nix. The bootstrap namespace runs only
# trusted Nix, with no network, no host daemon and one writable output.
root="$HOME/.sandboxes/chatgpt-nix"
home="$HOME/.sandboxes/chatgpt"
mkdir -p "$home" "$root/nix" "$root/workspace"
chmod 700 "$home" "$root"
(
  flock 9
  bwrap --unshare-all --die-with-parent --clearenv --setenv HOME /tmp \
    --setenv NIX_CONFIG 'experimental-features = nix-command
build-users-group =' \
    --proc /proc --dev /dev --tmpfs /tmp \
    --ro-bind /nix/store /nix/store --tmpfs /nix/var --dir /nix/var/nix --setenv NIX_REMOTE local \
    --bind "$root/nix" /target/nix \
    "$bash" -ec '
      "$1-store" --load-db < "$2"
      "$1" copy --offline --quiet --to "local?root=/target" --no-check-sigs "$3"
    ' bootstrap "$nix" "$registration" "$init"
) 9>"$root/bootstrap.lock"

args=(
  --unshare-all --share-net --die-with-parent --new-session
  --cap-add CAP_NET_ADMIN --cap-add CAP_SYS_ADMIN --cap-add CAP_SYS_CHROOT
  --cap-add CAP_SYS_PTRACE --cap-add CAP_SYS_RESOURCE --cap-add CAP_DAC_READ_SEARCH
  --cap-add CAP_AUDIT_WRITE --seccomp 8
  --clearenv --setenv HOME /home/chatgpt --setenv USER chatgpt
  --setenv XDG_RUNTIME_DIR /run/user/chatgpt
  --perms 0700 --dir /run/user/chatgpt
  --proc /proc --dev /dev --tmpfs /dev/shm --tmpfs /tmp
  --dev-bind-try /dev/kvm /dev/kvm --dev-bind-try /dev/net/tun /dev/net/tun
  --ro-bind /sys/fs/cgroup /sys/fs/cgroup
  --bind "$root/nix" /nix --bind "$home" /home/chatgpt
  --bind "$root/workspace" /workspace --chdir /workspace
  --ro-bind "$fhs/usr" /usr --symlink usr/bin /bin
  --symlink usr/lib /lib --symlink usr/lib64 /lib64
  --tmpfs /etc --ro-bind /etc/resolv.conf /etc/resolv.conf
  --ro-bind /etc/hosts /etc/hosts --ro-bind-try /etc/localtime /etc/localtime
  --tmpfs "$glibc/etc" --symlink /etc/ld.so.cache "$glibc/etc/ld.so.cache"
  --symlink /etc/ld.so.conf "$glibc/etc/ld.so.conf" --remount-ro "$glibc/etc"
)
for dir in "${projects[@]}"; do
  [[ -d "$HOME/$dir" && $(realpath "$HOME/$dir") == "$(realpath "$HOME")/$dir" ]] ||
    { echo "Invalid ChatGPT project directory: $dir" >&2; exit 1; }
  args+=(--bind "$HOME/$dir" "/workspace/$dir")
done

if [[ $mode == app ]]; then
  runtime=${XDG_RUNTIME_DIR:?ChatGPT requires a Wayland session}
  display=${WAYLAND_DISPLAY:-wayland-0}
  [[ $display == /* ]] || display="$runtime/$display"
  args+=(--ro-bind "$display" /run/user/chatgpt/wayland-0 --setenv WAYLAND_DISPLAY wayland-0)
  for device in /dev/dri/renderD*; do
    if [[ -c $device ]]; then args+=(--dev-bind "$device" "$device"); fi
  done
  if [[ -S $runtime/bus ]]; then
    proxy=$(mktemp -d "$runtime/chatgpt.XXXXXXXX")
    trap 'rm -rf -- "$proxy"' EXIT
    coproc BUS { exec xdg-dbus-proxy --fd=1 "unix:path=$runtime/bus" "$proxy/bus" \
      --filter --talk=org.freedesktop.portal.Desktop; }
    read -r -N 1 <&"${BUS[0]}"
    args+=(--ro-bind "$proxy/bus" /run/user/chatgpt/bus
           --setenv DBUS_SESSION_BUS_ADDRESS unix:path=/run/user/chatgpt/bus)
  fi
fi
bwrap "${args[@]}" "$init" "$mode" "$@" 8<"$filter"
