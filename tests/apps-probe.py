import json
import os
from pathlib import Path
import socket
import sys
import urllib.parse

app, action, *args = sys.argv[1:]
home = Path.home()
assert home == Path("/home/app")
assert os.getuid() == 1234
assert (Path("/run/user/1234").stat().st_mode & 0o777) == 0o700
assert not {"SSH_AUTH_SOCK", "HTTP_PROXY", "DBUS_SESSION_BUS_ADDRESS"} & os.environ.keys()
assert not Path("/proc/self/fd/9").exists()
assert "CapEff:\t0000000000000000" in Path("/proc/self/status").read_text()
assert "NoNewPrivs:\t1" in Path("/proc/self/status").read_text()
mounts = Path("/proc/self/mountinfo").read_text()
assert " /home/app " in mounts and " /nix/store " not in mounts
for path in ["/home/alice", "/mnt", "/media", "/data", "/run/media", "/dev/shm",
             "/home/app/Downloads", "/home/app/下载"]:
    marker = Path(path, "marker")
    assert not marker.exists() and not os.access(marker, os.W_OK)
for path in ["/run/user/1234/bus", "/run/dbus/system_bus_socket", "/dev/dri", "/sys",
             "/home/alice/.sandboxes", "/nix/var/nix/daemon-socket/socket"]:
    assert not Path(path).exists()
if action == "office":
    dest = Path("/grants/work/document")
    dest.write_text("before")
    tmp = dest.with_suffix(".tmp")
    tmp.write_text("saved")
    tmp.replace(dest)
elif action == "archive":
    assert Path("/grants/out").is_dir()
elif action == "read":
    assert args == ["/grants/input"]
    assert Path(args[0]).read_text().strip() == "fixture"
    assert not os.access(args[0], os.W_OK)
elif action == "import":
    assert len(args) == 1 and args[0].startswith("/tmp/import/")
    assert Path(args[0]).read_text().strip() == "fixture"
    assert not os.access(args[0], os.W_OK)
    assert not Path("/home/app/Downloads/marker").exists()
elif action.startswith("/tmp/import/"):
    assert Path(action).read_text().strip() == "fixture"
    assert not os.access(action, os.W_OK)
elif action == "write":
    assert args == ["/grants/repo"]
    assert socket.socket().connect_ex(("127.0.0.1", 18081)) != 0
    Path(args[0], "written").touch()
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
