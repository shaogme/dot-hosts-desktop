import base64
import json
import os
import secrets
import shlex
import stat
import subprocess
import sys
from pathlib import Path


registry = json.loads(Path(@REGISTRY@).read_text(encoding="utf-8"))
fallback_path = @FALLBACK@
capabilities = json.loads(@CAPABILITIES@)
directory_flag = os.O_RDONLY | os.O_DIRECTORY | os.O_CLOEXEC | os.O_NOFOLLOW
file_flag = os.O_CLOEXEC | os.O_NOFOLLOW


def fail(message):
    print(f"managed FileChooser: {message}", file=sys.stderr)
    raise SystemExit(1)


def has_prefix(path, root):
    return path == root or path.startswith(root.rstrip("/") + "/")


def open_directory(path):
    if not os.path.isabs(path):
        fail("authorized root is not absolute")
    descriptor = os.open("/", directory_flag)
    try:
        for part in path.split("/"):
            if not part:
                continue
            child = os.open(part, directory_flag, dir_fd=descriptor)
            os.close(descriptor)
            descriptor = child
        return descriptor
    except BaseException:
        os.close(descriptor)
        raise


def open_or_create_directory(parent, name, private=False):
    if name in ("", ".", "..") or "/" in name or "\x00" in name:
        fail("unsafe chooser state path component")
    try:
        child = os.open(name, directory_flag, dir_fd=parent)
    except FileNotFoundError:
        try:
            os.mkdir(name, 0o700, dir_fd=parent)
        except FileExistsError:
            pass
        child = os.open(name, directory_flag, dir_fd=parent)
    except OSError as error:
        fail(f"chooser state directory is unavailable: {error}")
    info = os.fstat(child)
    if not stat.S_ISDIR(info.st_mode) or info.st_uid != os.getuid():
        os.close(child)
        fail("chooser state directory has unsafe ownership or type")
    if private and stat.S_IMODE(info.st_mode) & 0o077:
        os.close(child)
        fail("chooser state directory has unsafe permissions")
    return child


def state_directory(entry):
    home = os.path.realpath(os.environ["HOME"])
    descriptor = open_directory(home)
    try:
        if os.fstat(descriptor).st_uid != os.getuid():
            fail("host HOME has unexpected ownership")
        for name in (".sandboxes", entry["domain"]):
            child = open_or_create_directory(descriptor, name, private=True)
            os.close(descriptor)
            descriptor = child
        for name in (".local", "state"):
            child = open_or_create_directory(descriptor, name)
            os.close(descriptor)
            descriptor = child
        child = open_or_create_directory(descriptor, "managed-app-filechooser", private=True)
        os.close(descriptor)
        return child
    except BaseException:
        os.close(descriptor)
        raise


def map_path(entry, selected):
    if not selected.startswith("/") or "\x00" in selected:
        fail("chooser returned a non-absolute path")
    parts = selected.split("/")
    if any(part in (".", "..") for part in parts):
        fail("chooser returned a path with traversal components")
    roots = []
    for grant in entry["grants"]:
        if has_prefix(selected, grant["internal"]):
            base = os.environ["HOME"] if grant["base"] == "HOME" else grant["base"]
            root = os.path.join(base, grant["path"])
            suffix = selected[len(grant["internal"]):].lstrip("/")
            roots.append((len(grant["internal"]), root, suffix, grant["mode"]))
    if has_prefix(selected, entry["home"]):
        root = os.path.join(os.environ["HOME"], ".sandboxes", entry["domain"])
        suffix = selected[len(entry["home"]):].lstrip("/")
        roots.append((len(entry["home"]), root, suffix, "rw"))
    if not roots:
        fail("chooser returned a path outside the entry HOME and grants")
    _, root, suffix, mode = max(roots, key=lambda item: item[0])
    relative = [] if not suffix else suffix.split("/")
    if any(part in ("", ".", "..") for part in relative):
        fail("chooser returned an invalid path")
    return root, relative, mode


def open_relative(root_fd, components, directory=False):
    descriptor = os.dup(root_fd)
    if not components:
        return descriptor
    try:
        for part in components[:-1]:
            child = os.open(part, directory_flag, dir_fd=descriptor)
            os.close(descriptor)
            descriptor = child
        flags = directory_flag if directory else os.O_RDONLY | file_flag | os.O_NONBLOCK
        child = os.open(components[-1], flags, dir_fd=descriptor)
        os.close(descriptor)
        return child
    except BaseException:
        os.close(descriptor)
        raise


def open_absolute_leaf(path, directory=False, save=False):
    parent_path, name = os.path.split(path)
    if name in ("", ".", ".."):
        fail("authorized path has an invalid name")
    parent_fd = open_directory(parent_path)
    try:
        if directory:
            flags = directory_flag
        elif save:
            flags = os.O_PATH | file_flag
        else:
            flags = os.O_RDONLY | file_flag | os.O_NONBLOCK
        return os.open(name, flags, dir_fd=parent_fd)
    finally:
        os.close(parent_fd)


def validate_result(entry, selected, directory, save):
    root, components, grant_mode = map_path(entry, selected)
    if save and grant_mode != "rw":
        fail("SaveFile cannot use a read-only grant")
    root_real = os.path.realpath(root)
    if not components:
        descriptor = open_absolute_leaf(root_real, directory=directory, save=save)
        try:
            info = os.fstat(descriptor)
            if directory and not stat.S_ISDIR(info.st_mode):
                fail("directory chooser returned a non-directory")
            if not directory and not stat.S_ISREG(info.st_mode):
                fail("file chooser returned a non-regular file")
        finally:
            os.close(descriptor)
        return root_real

    root_fd = open_directory(root_real)
    try:
        if save:
            parent_fd = open_relative(root_fd, components[:-1], directory=True)
            try:
                try:
                    descriptor = os.open(
                        components[-1], os.O_PATH | file_flag, dir_fd=parent_fd
                    )
                except FileNotFoundError:
                    descriptor = os.open(
                        components[-1],
                        os.O_WRONLY | os.O_CREAT | os.O_EXCL | file_flag,
                        0o600,
                        dir_fd=parent_fd,
                    )
                try:
                    if not stat.S_ISREG(os.fstat(descriptor).st_mode):
                        fail("SaveFile target is not a regular file")
                finally:
                    os.close(descriptor)
            finally:
                os.close(parent_fd)
        else:
            descriptor = open_relative(root_fd, components, directory=directory)
            try:
                info = os.fstat(descriptor)
                if directory and not stat.S_ISDIR(info.st_mode):
                    fail("directory chooser returned a non-directory")
                if not directory and not stat.S_ISREG(info.st_mode):
                    fail("file chooser returned a non-regular file")
            finally:
                os.close(descriptor)
        return os.path.join(root_real, *components)
    finally:
        os.close(root_fd)


def write_output(path, resolved):
    parent_path, name = os.path.split(path)
    if name in ("", ".", ".."):
        fail("portal output file has an invalid name")
    parent_fd = open_directory(parent_path)
    descriptor = os.open(
        name,
        os.O_WRONLY | os.O_CREAT | os.O_TRUNC | file_flag,
        0o600,
        dir_fd=parent_fd,
    )
    try:
        info = os.fstat(descriptor)
        if not stat.S_ISREG(info.st_mode) or info.st_uid != os.getuid():
            fail("portal output file has unsafe identity or type")
        payload = "".join(value + "\n" for value in resolved).encode("utf-8")
        view = memoryview(payload)
        while view:
            written = os.write(descriptor, view)
            view = view[written:]
    finally:
        os.close(descriptor)
        os.close(parent_fd)


def read_result(directory_fd, request_id, original_info):
    info = os.stat(request_id, dir_fd=directory_fd, follow_symlinks=False)
    if (info.st_dev, info.st_ino) != (original_info.st_dev, original_info.st_ino):
        fail("chooser replaced its request result file")
    descriptor = os.open(
        request_id, os.O_RDONLY | file_flag | os.O_NONBLOCK, dir_fd=directory_fd
    )
    try:
        opened = os.fstat(descriptor)
        if (
            not stat.S_ISREG(opened.st_mode)
            or opened.st_uid != os.getuid()
            or opened.st_nlink != 1
            or stat.S_IMODE(opened.st_mode) & 0o077
            or opened.st_size > 1048576
            or (opened.st_dev, opened.st_ino) != (original_info.st_dev, original_info.st_ino)
        ):
            fail("chooser result file has unsafe identity or permissions")
        chunks = []
        while True:
            chunk = os.read(descriptor, 65536)
            if not chunk:
                break
            chunks.append(chunk)
        return b"".join(chunks).decode("utf-8").splitlines()
    finally:
        os.close(descriptor)


def main():
    if len(sys.argv) != 8 or any(value not in ("0", "1") for value in sys.argv[1:4]):
        fail("invalid portal wrapper arguments")
    multiple = sys.argv[1] == "1"
    directory = sys.argv[2] == "1"
    save = sys.argv[3] == "1"
    initial_path, output_path, debug, app_id = sys.argv[4:8]
    if debug not in ("0", "1"):
        fail("invalid debug flag")
    terminal = shlex.split(os.environ.get("TERMCMD", ""))
    if not terminal:
        fail("terminal command is missing")
    if multiple and not capabilities.get("multiple", False):
        fail("backend does not support multiple selection")
    if directory and not capabilities.get("directory", False):
        fail("backend does not support directory selection")
    if save and not capabilities.get("save", False):
        fail("backend does not support SaveFile")
    if (directory and save) or (directory and multiple) or (save and multiple):
        fail("unsupported FileChooser mode combination")
    entry = registry.get(app_id)
    if entry is None:
        if app_id.startswith("managed-app-filechooser-"):
            fail("managed caller is not registered")
        if fallback_path is None:
            fail("no host chooser is configured")
        os.execv(fallback_path, [fallback_path, *sys.argv[1:]])

    request_id = secrets.token_hex(16)
    result_relative = ".local/state/managed-app-filechooser"
    result_directory_fd = state_directory(entry)
    result_internal = os.path.join(entry["home"], result_relative, request_id)
    initial_allowed = initial_path.startswith("/") and (
        has_prefix(initial_path, entry["home"])
        or any(has_prefix(initial_path, grant["internal"]) for grant in entry["grants"])
    )
    if (
        not initial_allowed
        or "\x00" in initial_path
        or any(part in (".", "..") for part in initial_path.split("/"))
    ):
        initial_path = entry["home"]

    descriptor = os.open(
        request_id,
        os.O_WRONLY | os.O_CREAT | os.O_EXCL | file_flag,
        0o600,
        dir_fd=result_directory_fd,
    )
    original_info = os.fstat(descriptor)
    os.close(descriptor)
    mode = "save" if save else "directory" if directory else "open"
    request = {
        "mode": mode,
        "multiple": multiple,
        "path": initial_path,
        "result": result_internal,
    }
    request_token = base64.urlsafe_b64encode(
        json.dumps(request, separators=(",", ":")).encode("utf-8")
    ).decode("ascii").rstrip("=")
    command = [
        *terminal,
        entry["launcher"],
        f"--managed-filechooser-request={request_token}",
    ]
    try:
        status = subprocess.run(command, check=False).returncode
        if status != 0:
            fail(f"chooser was cancelled or failed (exit status {status})")
        lines = read_result(result_directory_fd, request_id, original_info)
        if not lines or (not multiple and len(lines) != 1) or (save and len(lines) != 1):
            fail("chooser returned an invalid result count")
        if directory and multiple:
            fail("directory selection cannot be multiple")
        resolved = [validate_result(entry, line, directory, save) for line in lines]
        write_output(output_path, resolved)
    finally:
        try:
            os.unlink(request_id, dir_fd=result_directory_fd)
        except FileNotFoundError:
            pass
        os.close(result_directory_fd)


main()
