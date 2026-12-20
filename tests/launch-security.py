import importlib.util
import os
from pathlib import Path
import sys
import tempfile

source = Path(sys.argv[1]).resolve()
spec = importlib.util.spec_from_file_location("apps_launch", source)
launch = importlib.util.module_from_spec(spec)
spec.loader.exec_module(launch)


def expect_overlap(session, first, second):
    first = {"mode": "rw", "share": None, **first}
    second = {"mode": "rw", "share": None, **second}
    plan = {
        "mounts": [{"kind": "grant", "id": "local.app.first", "source": first, "access": first.get("mode", "rw")}],
        "conflictGrants": [{"id": "other.app.second", "domain": "other", "source": second}],
    }
    try:
        session.check_grant_conflicts(plan)
    except ValueError as error:
        assert "overlapping grants after resolution" in str(error)
    else:
        raise AssertionError("resolved overlapping grants were accepted")


def expect_shared(session, first, second):
    first = {"mode": "rw", "share": None, **first}
    second = {"mode": "rw", "share": None, **second}
    plan = {
        "mounts": [{"kind": "grant", "id": "local.app.first", "source": first,
                    "access": first.get("mode", "rw")}],
        "conflictGrants": [{"id": "other.app.second", "domain": "other", "source": second}],
    }
    pinned = session.check_grant_conflicts(plan)
    for fd, _, _ in pinned.values():
        os.close(fd)


with tempfile.TemporaryDirectory(prefix="app chooser ") as directory:
    root = Path(directory)
    outside = root / "external config.yaml"
    outside.write_text("selected from another mount\n")
    chooser = root / "chooser"
    chooser.write_text(
        f"#!{sys.executable}\n"
        "import os, sys\n"
        "assert 'SSH_AUTH_SOCK' not in os.environ\n"
        "print(next(arg.split('=', 1)[1] for arg in sys.argv if arg.startswith('--filename=')))\n"
    )
    chooser.chmod(0o755)
    launch.SELECTOR = str(chooser)
    os.environ["SSH_AUTH_SOCK"] = "/host/agent.sock"
    fd, target = launch.select_transfer(None, {"transfers": ["import"]}, "import", str(outside))
    with os.fdopen(os.dup(fd), "rb") as imported:
        assert imported.read() == b"selected from another mount\n"
    assert target == "/tmp/import/external config.yaml"
    assert launch.rewrite("file://" + str(outside), [], [], allow_ungranted=True) is None
    os.close(fd)

    document_root = root / "runtime" / "doc" / "document-id"
    document_root.mkdir(parents=True)
    document_file = document_root / "received.txt"
    document_file.write_text("passed through the XDG document portal\n")
    session = object.__new__(launch.Session)
    session.runtime = str(root / "runtime")
    copied, target = launch.import_portal_document(
        session, {"transfers": ["import"]}, str(document_file), "0-portal-file")
    with os.fdopen(os.dup(copied), "rb") as imported:
        assert imported.read() == b"passed through the XDG document portal\n"
    assert target == "/tmp/import/0-portal-file"
    os.close(copied)
    try:
        launch.import_portal_document(
            session, {"transfers": []}, str(document_file), "denied")
    except ValueError as error:
        assert "file transfer forbidden by policy" in str(error)
    else:
        raise AssertionError("portal document import bypassed files.import policy")

    session = object.__new__(launch.Session)
    session.uid = os.getuid()
    session.imported = []
    session.runtime = str(root / "runtime")
    captured = []
    old_call, old_bwrap = launch.subprocess.call, getattr(launch, "BWRAP", None)
    launch.BWRAP = "/bin/bwrap"
    launch.subprocess.call = lambda command, **kwargs: captured.append(command) or 0
    plan = {
        "id": "fixture", "entry": "app", "phase": "run", "permissions": {},
        "namespaces": [], "environment": {}, "mounts": [], "conflictGrants": [],
        "transfers": ["import"], "schemes": [], "cwd": "/", "command": ["/bin/probe"],
    }
    try:
        assert session.execute(plan, ["file://" + str(outside)]) == 0
    finally:
        launch.subprocess.call = old_call
        if old_bwrap is None:
            del launch.BWRAP
        else:
            launch.BWRAP = old_bwrap
    command = captured[0]
    assert command[-2:] == ["/bin/probe", "/tmp/import/0-external config.yaml"]
    batch = os.pread(int(command[2]), 65536, 0).decode()
    assert "--ro-bind-data" in batch and "/tmp/import/0-external config.yaml" in batch
    for fd, _ in session.imported:
        os.close(fd)
    session.imported = []

    captured.clear()
    launch.BWRAP = "/bin/bwrap"
    launch.subprocess.call = lambda command, **kwargs: captured.append(command) or 0
    portal_plan = dict(plan)
    portal_plan["command"] = ["/bin/portal-target"]
    portal_plan["cwd"] = "/"
    try:
        assert session.execute(portal_plan, ["file://" + str(document_file)]) == 0
    finally:
        launch.subprocess.call = old_call
    assert captured[0][-2:] == ["/bin/portal-target", "/tmp/import/0-portal-file"]
    portal_batch = os.pread(int(captured[0][2]), 65536, 0).decode()
    assert "--ro-bind-data" in portal_batch and "/tmp/import/0-portal-file" in portal_batch
    for fd in session.imported:
        os.close(fd[0])

    # The graphics sysfs view exposes one DRM device subtree and only empty
    # bus target directories needed to resolve its subsystem/driver links.
    sys_root = root / "sys"
    physical = sys_root / "devices/pci0000:00/0000:00:01.0"
    node = physical / "drm/renderD3"
    node.mkdir(parents=True)
    (node / "device").symlink_to(os.path.relpath(physical, node))
    bus = sys_root / "bus/pci"
    (physical / "subsystem").symlink_to(os.path.relpath(bus, physical))
    driver = bus / "drivers/amdgpu"
    (physical / "driver").symlink_to(os.path.relpath(driver, physical))
    char_dir = sys_root / "dev/char"
    char_dir.mkdir(parents=True)
    (char_dir / "1:3").symlink_to(os.path.relpath(node, char_dir))
    drm_fd = os.open("/dev/null", os.O_RDONLY)
    args, binds = [], []

    def capture_bind(fd, target, access):
        binds.append((os.fstat(fd).st_ino, target, access))
        os.close(fd)

    launch.graphics_sysfs_mount(
        args, drm_fd, capture_bind, sys_root=str(sys_root),
        open_directory=lambda path: os.open(path, os.O_RDONLY | os.O_DIRECTORY),
    )
    assert args[:2] == ["--tmpfs", "/sys"]
    assert [item for item in args if item == "/sys/dev/char/1:3"]
    assert ["--symlink", "../../devices/pci0000:00/0000:00:01.0/drm/renderD3",
            "/sys/dev/char/1:3"] in [args[i:i + 3] for i in range(len(args) - 2)]
    assert ["--symlink", "../../../devices/pci0000:00/0000:00:01.0",
            "/sys/bus/pci/devices/0000:00:01.0"] in [args[i:i + 3] for i in range(len(args) - 2)]
    assert len(binds) == 1 and binds[0][1:] == (
        "/sys/devices/pci0000:00/0000:00:01.0", "ro")
    os.close(drm_fd)

    escaped = sys_root / "dev/char/1:3"
    escaped.unlink()
    escaped.symlink_to("../../etc")
    drm_fd = os.open("/dev/null", os.O_RDONLY)
    try:
        launch.graphics_sysfs_mount(
            [], drm_fd, capture_bind, sys_root=str(sys_root),
            open_directory=lambda path: os.open(path, os.O_RDONLY | os.O_DIRECTORY),
        )
    except ValueError as error:
        assert "outside /sys/devices" in str(error)
    else:
        raise AssertionError("DRM sysfs link escaped the device tree")
    finally:
        os.close(drm_fd)

    home = root / "home"
    (home / "a").mkdir(parents=True)
    (home / "b").mkdir()
    (home / "a" / "file").write_text("same inode\n")
    os.link(home / "a" / "file", home / "b" / "file")
    session = object.__new__(launch.Session)
    session.home = str(home)
    session.root = os.open(home, os.O_RDONLY | os.O_DIRECTORY)
    file_a = {"base": "HOME", "path": "a/file", "kind": "file", "device": None}
    file_b = {"base": "HOME", "path": "b/file", "kind": "file", "device": None}
    expect_overlap(session, file_a, file_b)

    (home / "shared").mkdir()
    (home / "shared" / "child").write_text("child\n")
    (home / "shared" / "link").symlink_to("child")
    shared_fd = os.open(home / "shared", os.O_RDONLY | os.O_DIRECTORY)
    try:
        launch.check_tree(shared_fd)
    finally:
        os.close(shared_fd)
    parent = {"base": "HOME", "path": "shared", "kind": "directory", "device": None,
              "mode": "rw", "share": None}
    child = {"base": "HOME", "path": "shared/child", "kind": "file", "device": None,
             "mode": "rw", "share": None}
    expect_overlap(session, parent, child)
    same_shared = {**parent, "share": "outgoing-files", "mode": "ro"}
    expect_shared(session, same_shared, {**same_shared})
    expect_overlap(session, same_shared, {**same_shared, "mode": "rw"})
    os.close(session.root)
