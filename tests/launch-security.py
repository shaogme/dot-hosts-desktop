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
    plan = {
        "mounts": [{"kind": "grant", "id": "local.app.first", "source": first}],
        "conflictGrants": [{"id": "other.app.second", "domain": "other", "source": second}],
    }
    try:
        session.check_grant_conflicts(plan)
    except ValueError as error:
        assert "overlapping grants after resolution" in str(error)
    else:
        raise AssertionError("resolved overlapping grants were accepted")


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

    session = object.__new__(launch.Session)
    session.uid = os.getuid()
    session.imported = []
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
    parent = {"base": "HOME", "path": "shared", "kind": "directory", "device": None}
    child = {"base": "HOME", "path": "shared/child", "kind": "file", "device": None}
    expect_overlap(session, parent, child)
    os.close(session.root)
