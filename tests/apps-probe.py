import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import urllib.parse

app, action, *args = sys.argv[1:]
home = Path.home()
assert home == Path("/home/app")
assert os.getuid() == 1234
assert (Path("/run/user/1234").stat().st_mode & 0o777) == 0o700
assert not {"SSH_AUTH_SOCK", "HTTP_PROXY"} & os.environ.keys()
assert os.environ.get("DBUS_SESSION_BUS_ADDRESS") in (
    None, f"unix:path=/run/user/{os.getuid()}/bus")
assert not Path("/proc/self/fd/9").exists()
assert "CapEff:\t0000000000000000" in Path("/proc/self/status").read_text()
assert "NoNewPrivs:\t1" in Path("/proc/self/status").read_text()
mounts = Path("/proc/self/mountinfo").read_text()
mount_targets = [line.split()[4] for line in mounts.splitlines()]
assert mount_targets.count("/home/app") == 1
assert mount_targets.count("/nix/store") == 1
assert all(not entry.name.endswith("-closure-view") for entry in Path("/nix/store").iterdir())
hidden_paths = ["/home/alice", "/mnt", "/media", "/data", "/run/media", "/dev/shm",
                "/home/app/Downloads", "/home/app/下载"]
if action == "downloads" or app == "telegram-desktop":
    hidden_paths.remove("/home/app/Downloads")
for path in hidden_paths:
    marker = Path(path, "marker")
    assert not marker.exists() and not os.access(marker, os.W_OK)
for path in ["/run/dbus/system_bus_socket", "/dev/dri", "/sys",
             "/home/alice/.sandboxes", "/nix/var/nix/daemon-socket/socket"]:
    assert not Path(path).exists()
if "DBUS_SESSION_BUS_ADDRESS" in os.environ:
    assert Path("/run/user/1234/bus").exists()
else:
    assert not Path("/run/user/1234/bus").exists()
if action == "wayland":
    assert os.environ["QT_QPA_PLATFORM"] == "wayland"
    assert os.environ["QT_IM_MODULE"] == "text-input-unstable-v3"
    assert os.environ["WAYLAND_DISPLAY"] == "wayland-0"
    assert "DISPLAY" not in os.environ
    assert "GTK_IM_MODULE" not in os.environ
    assert "QT_IM_MODULES" not in os.environ
    socket_path = Path("/run/user/1234/wayland-0")
    assert socket_path.is_socket()
    with socket.socket(socket.AF_UNIX) as wayland:
        wayland.connect(str(socket_path))
elif action == "wayland-x11":
    assert os.environ["XDG_SESSION_TYPE"] == "wayland"
    assert os.environ["WAYLAND_DISPLAY"] == "wayland-0"
    assert os.environ["DISPLAY"] == ":88"
    assert os.environ["GDK_BACKEND"] == "wayland"
    assert os.environ["QT_QPA_PLATFORM"] == "wayland"
    assert os.environ["ELECTRON_OZONE_PLATFORM_HINT"] == "wayland"
    assert os.environ["QT_IM_MODULE"] == "text-input-unstable-v3"
    assert "GTK_IM_MODULE" not in os.environ
    wayland_path = Path("/run/user/1234/wayland-0")
    x11_path = Path("/tmp/.X11-unix/X88")
    authority_path = Path(os.environ["XAUTHORITY"])
    assert wayland_path.is_socket() and x11_path.is_socket()
    assert authority_path.is_file() and authority_path.stat().st_size > 0
    assert "/run/user/1234/wayland-0" in mount_targets
    assert "/tmp/.X11-unix/X88" in mount_targets
    with socket.socket(socket.AF_UNIX) as wayland:
        wayland.connect(str(wayland_path))
    with socket.socket(socket.AF_UNIX) as x11:
        x11.connect(str(x11_path))
elif action == "office":
    listed_fonts = subprocess.run(
        [os.environ["FC_LIST"], "--format=%{file}\n"],
        check=True,
        capture_output=True,
        text=True,
    ).stdout.splitlines()
    assert any("noto-fonts-cjk-serif" in path for path in listed_fonts)
    assert os.environ["QT_IM_MODULE"] == "ibus"
    assert os.environ["GTK_IM_MODULE"] == "fcitx"
    assert os.environ["XMODIFIERS"] == "@im=fcitx"
    assert os.environ["DBUS_SESSION_BUS_ADDRESS"] == f"unix:path=/run/user/{os.getuid()}/bus"
    im_cache = Path(os.environ["GTK_IM_MODULE_FILE"])
    assert "fcitx" in im_cache.read_text()
    assert "im-fcitx5.so" in im_cache.read_text()
    assert Path("/usr/lib64/gtk-3.0/3.0.0/immodules/im-fcitx5.so").exists()
    dest = Path("/grants/work/document")
    dest.write_text("before")
    tmp = dest.with_suffix(".tmp")
    tmp.write_text("saved")
    tmp.replace(dest)
elif action == "downloads":
    downloads = Path.home() / "Downloads"
    assert os.environ["XDG_DOWNLOAD_DIR"] == str(downloads)
    assert (downloads / "marker").read_text().strip() == "download fixture"
    (downloads / "created-by-app").write_text("saved")
    shared = Path("/grants/shared/outgoing")
    assert shared.read_text().strip() == "shared fixture"
    assert not os.access(shared, os.W_OK)
    try:
        shared.write_text("must not be writable")
    except OSError:
        pass
    else:
        raise AssertionError("shared files grant was writable")
elif action == "archive":
    assert Path("/grants/out").is_dir()
elif action == "read":
    assert args == ["/grants/input"]
    assert Path(args[0]).read_text().strip() == "fixture"
    assert not os.access(args[0], os.W_OK)
elif action == "import":
    assert len(args) == 1 and args[0].startswith(("/tmp/import/", "/tmp/app-import-inbox/"))
    assert Path(args[0]).read_text().strip() == "fixture"
    assert not os.access(args[0], os.W_OK)
    assert not Path("/home/app/Downloads/marker").exists()
elif action.startswith(("/tmp/import/", "/tmp/app-import-inbox/")):
    assert Path(action).read_text().strip() == "fixture"
    assert not os.access(action, os.W_OK)
elif action == "write":
    assert args == ["/grants/repo"]
    assert socket.socket().connect_ex(("127.0.0.1", 18081)) != 0
    Path(args[0], "written").touch()
elif action == "repeat-open-argument":
    Path(home, "repeat-open-argument").write_text(args[0])
elif action == "forward-probe":
    assert len(args) == 1
    assert args[0] and "/" not in args[0]
    Path(home, f"forwarded-{args[0]}").write_text("accepted")
else:
    assert os.getegid() == 1992
    assert not Path("/grants").exists()
    if action == "first":
        for ns, original in zip(("user", "mnt", "pid", "ipc", "uts", "net"), args, strict=True):
            assert (os.readlink(f"/proc/self/ns/{ns}") == urllib.parse.unquote(original)) == (ns == "net")
        assert not (home / "private").exists()
        (home / "private").write_text(app)
    else:
        assert (home / "private").read_text() == app
    if action == "forward":
        if app == "v2rayn":
            config = {"inbounds": [{"listen": "127.0.0.1", "port": 18080, "protocol": "http"}],
                      "outbounds": [{"protocol": "freedom"}]}
        else:
            config = {"mixed-port": 18080, "mode": "direct", "allow-lan": False}
        (home / "core.json").write_text(json.dumps(config))
