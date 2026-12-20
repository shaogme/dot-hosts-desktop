# The build prepends immutable paths to the manifest, bubblewrap and proxy.
import contextlib
import array
import fcntl
import grp
import json
import os
import pwd
import re
import select
import shutil
import secrets
import socket
import stat
import struct
import subprocess
import sys
import tempfile
import time
import urllib.parse
from pathlib import Path


def require(condition, message):
    if not condition:
        raise ValueError(message)


def mount_id(fd):
    return re.search(r"mnt_id:\s+(\d+)", Path(f"/proc/self/fdinfo/{fd}").read_text())[1]


def parts(path):
    components = path.split("/")
    require(all(p not in ("", ".", "..") and not re.search(r"[\x00-\x1f\x7f]", p)
                for p in components), "noncanonical path")
    return components


def identity(fd):
    info = os.fstat(fd)
    return info.st_dev, info.st_ino


def walk(parent, path, *, create=False, cross=False, directory=True, identity_chain=None):
    """Pin each component relative to its already verified parent."""
    components = parts(path)
    fd = os.dup(parent)
    if identity_chain is not None:
        identity_chain.append(identity(fd))
    try:
        for i, component in enumerate(components):
            flags = os.O_NOFOLLOW | os.O_CLOEXEC
            if directory or i + 1 < len(components):
                flags |= os.O_DIRECTORY | os.O_RDONLY
            else:
                flags |= os.O_PATH
            if create:
                with contextlib.suppress(FileExistsError):
                    os.mkdir(component, 0o700, dir_fd=fd)
            child = os.open(component, flags, dir_fd=fd)
            try:
                info = os.fstat(child)
                require(not stat.S_ISLNK(info.st_mode), "symbolic link")
                require(cross or mount_id(fd) == mount_id(child), "mount boundary")
                if create:
                    require(info.st_uid == os.getuid(), "foreign private directory")
                    os.fchmod(child, 0o700)
                if identity_chain is not None:
                    identity_chain.append((info.st_dev, info.st_ino))
            except BaseException:
                os.close(child)
                raise
            os.close(fd)
            fd = child
        return fd
    except BaseException:
        os.close(fd)
        raise


def absolute(path, directory=True):
    require(path.startswith("/"), "absolute path required")
    if path == "/":
        return os.open("/", os.O_RDONLY | os.O_DIRECTORY)
    root = os.open("/", os.O_RDONLY | os.O_DIRECTORY)
    try:
        return walk(root, path[1:], directory=directory, cross=True)
    finally:
        os.close(root)


def graphics_sysfs_mount(args, device_fd, bind, *, sys_root="/sys", open_directory=absolute):
    """Expose only the sysfs subtree needed to identify one DRM render device."""
    info = os.fstat(device_fd)
    require(stat.S_ISCHR(info.st_mode), "expected character device for graphics sysfs")

    sys_root = os.path.realpath(sys_root)
    devices_root = os.path.join(sys_root, "devices")

    def under(path, parent):
        try:
            return os.path.commonpath((parent, path)) == parent
        except ValueError:
            return False

    major, minor = os.major(info.st_rdev), os.minor(info.st_rdev)
    char_path = os.path.join(sys_root, "dev", "char", f"{major}:{minor}")
    require(os.path.islink(char_path), "DRM sysfs character-device link is missing")
    node_path = os.path.realpath(char_path)
    physical_path = os.path.realpath(os.path.join(char_path, "device"))
    require(under(node_path, devices_root) and under(physical_path, devices_root)
            and os.path.isdir(physical_path), "DRM sysfs device is outside /sys/devices")

    node_target = "/sys/" + os.path.relpath(node_path, sys_root)
    physical_target = "/sys/" + os.path.relpath(physical_path, sys_root)
    link_target = os.path.relpath(node_target, "/sys/dev/char")

    # libdrm resolves the PCI subsystem and driver symlinks while identifying
    # the node. pciutils also scans /sys/bus/pci/devices, so expose one GPU link.
    placeholder_dirs = set()
    pci_device_link = None
    for name in ("subsystem", "driver"):
        link = os.path.join(physical_path, name)
        if os.path.islink(link):
            resolved = os.path.realpath(link)
            if under(resolved, os.path.join(sys_root, "bus")):
                placeholder_dirs.add("/sys/" + os.path.relpath(resolved, sys_root))
                if name == "subsystem" and resolved == os.path.join(sys_root, "bus", "pci"):
                    bdf = os.path.basename(physical_path)
                    require(re.fullmatch(r"[0-9a-fA-F]{4,}:[0-9a-fA-F]{2}:[0-9a-fA-F]{2}\.[0-7]", bdf),
                            "invalid PCI device name in DRM sysfs")
                    pci_devices = "/sys/bus/pci/devices"
                    placeholder_dirs.add(pci_devices)
                    pci_device_link = (
                        os.path.relpath(physical_target, pci_devices),
                        f"{pci_devices}/{bdf}",
                    )

    dirs = {
        "/sys/dev", "/sys/dev/char", "/sys/devices", physical_target,
        "/sys/fs", "/sys/fs/cgroup",
    }
    dirs.update(placeholder_dirs)
    for path in tuple(dirs):
        parent = os.path.dirname(path)
        while parent.startswith("/sys/"):
            dirs.add(parent)
            parent = os.path.dirname(parent)

    args.extend(["--tmpfs", "/sys"])
    for path in sorted(dirs, key=lambda item: (item.count("/"), item)):
        args.extend(["--dir", path])

    physical_fd = open_directory(physical_path)
    bind(physical_fd, physical_target, "ro")
    args.extend(["--symlink", link_target, f"/sys/dev/char/{major}:{minor}"])
    if pci_device_link is not None:
        args.extend(["--symlink", *pci_device_link])


def check_tree(fd):
    with os.scandir(fd) as entries:
        for item in entries:
            mode = os.stat(item.name, dir_fd=fd, follow_symlinks=False).st_mode
            if stat.S_ISLNK(mode):
                # The directory is bind-mounted into the private namespace, so
                # links resolve there and cannot traverse the host filesystem.
                continue
            if stat.S_ISDIR(mode):
                child = walk(fd, item.name)
                try:
                    check_tree(child)
                finally:
                    os.close(child)
            else:
                require(stat.S_ISREG(mode), "special endpoint in grant")


def no_submounts(fd):
    path = os.readlink(f"/proc/self/fd/{fd}")
    for line in Path("/proc/self/mountinfo").read_text().splitlines():
        point = re.sub(r"\\([0-7]{3})", lambda m: chr(int(m[1], 8)), line.split()[4])
        require(not point.startswith(path + "/"), "nested mount in private volume")


def xauthority(path, number):
    fd = absolute(path, False)
    info = os.fstat(fd)
    require(info.st_uid == os.getuid() and stat.S_ISREG(info.st_mode), "invalid Xauthority")
    with open(f"/proc/self/fd/{fd}", "rb") as stream:
        def field():
            length = struct.unpack(">H", stream.read(2))[0]
            value = stream.read(length)
            require(len(value) == length, "truncated Xauthority")
            return value
        while family := stream.read(2):
            host, display, protocol, cookie = (field() for _ in range(4))
            if (family in (b"\x01\x00", b"\xff\xff") and host in (b"", socket.gethostname().encode())
                    and display == number.encode() and protocol == b"MIT-MAGIC-COOKIE-1" and len(cookie) == 16):
                return b"\xff\xff\x00\x00" + b"".join(struct.pack(">H", len(x)) + x
                                                    for x in (display, protocol, cookie))
    raise ValueError("no local X11 cookie for selected display")


def choose_file(initial_path=None):
    """Show a host file chooser without passing unrelated session secrets to it."""
    env = {key: os.environ[key] for key in (
        "DISPLAY", "WAYLAND_DISPLAY", "XAUTHORITY", "XDG_RUNTIME_DIR",
        "DBUS_SESSION_BUS_ADDRESS", "XDG_CURRENT_DESKTOP", "GDK_BACKEND",
        "LANG", "LC_ALL",
    ) if key in os.environ}
    env["GTK_USE_PORTAL"] = "0"
    command = [SELECTOR, "--file-selection", "--title=Select a file to import"]
    if initial_path:
        command.append("--filename=" + initial_path)
    result = subprocess.run(command, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                            stderr=subprocess.DEVNULL, text=True, env=env)
    require(result.returncode == 0, "file selection cancelled")
    selected = result.stdout.rstrip("\n")
    require(selected.startswith("/"), "file chooser returned a non-local path")
    return selected


def select_transfer(session, plan, purpose, initial_path=None, target_name=None):
    """Copy one explicitly selected host file into the private app namespace."""
    require(purpose in plan["transfers"], "file transfer forbidden by policy")
    if purpose == "import":
        path = choose_file(initial_path)
        components = parts(path[1:])
        require(not any(p.startswith(".") for p in components), "private path")
        fd = absolute(path, False)
        info = os.fstat(fd)
        require(stat.S_ISREG(info.st_mode), "expected a single regular file")
        with open(f"/proc/self/fd/{fd}", "rb") as source:
            copy = os.memfd_create("selected-file")
            with os.fdopen(os.dup(copy), "wb") as out:
                shutil.copyfileobj(source, out)
            os.lseek(copy, 0, os.SEEK_SET)
        return copy, "/tmp/import/" + (target_name or components[-1])

    with open("/dev/tty", "r", encoding="utf-8") as terminal, open("/dev/tty", "w") as prompt:
        def ask(question):
            print(question, file=prompt, flush=True)
            return terminal.readline().rstrip("\n")

        path = ask("Export one file relative to the application's private HOME")
        fd = walk(session.volume(plan["domain"]), path, directory=False)
        info = os.fstat(fd)
        require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1, "expected a single regular file")
        with open(f"/proc/self/fd/{fd}", "rb") as source:
            dest = ask("New destination relative to your home directory")
            components = parts(dest)
            require(not any(p.startswith(".") for p in components), "private destination")
            parent = walk(session.root, "/".join(components[:-1])) if len(components) > 1 else session.root
            require(ask(f"Copy {plan['id']} file {path!r} to {dest!r}? Type yes") == "yes", "cancelled")
            output = os.open(components[-1], os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600, dir_fd=parent)
            with os.fdopen(output, "wb") as out:
                shutil.copyfileobj(source, out)


def import_portal_document(session, plan, path, target_name):
    """Copy one XDG document-portal file into an app that allows file imports."""
    require("import" in plan["transfers"], "file transfer forbidden by policy")
    prefix = session.runtime + "/doc/"
    require(path.startswith(prefix), "not an XDG document-portal path")
    relative = path[len(prefix):]
    components = parts(relative)
    require(len(components) >= 2, "invalid XDG document-portal path")
    fd = absolute(path, False)
    try:
        info = os.fstat(fd)
        require(stat.S_ISREG(info.st_mode), "XDG document import requires a regular file")
        with open(f"/proc/self/fd/{fd}", "rb") as source:
            copy = os.memfd_create("portal-import")
            with os.fdopen(os.dup(copy), "wb") as out:
                shutil.copyfileobj(source, out)
            os.lseek(copy, 0, os.SEEK_SET)
        return copy, "/tmp/import/" + target_name
    finally:
        os.close(fd)

def rewrite(arg, grants, schemes, allow_ungranted=False):
    require(not re.search(r"[\x00-\x1f\x7f]", arg), "control character in argument")
    uri = urllib.parse.urlsplit(arg)
    if uri.scheme and uri.scheme != "file":
        require(uri.scheme in schemes, "unsupported URL scheme")
        return arg
    if uri.scheme:
        require(not (uri.netloc or uri.query or uri.fragment or re.search("%(?![a-fA-F0-9]{2})", arg)),
                "invalid local file URI")
        arg = urllib.parse.unquote(uri.path, errors="strict")
        require(arg.startswith("/"), "absolute file URI required")
    elif not arg.startswith(("/", "./", "../")):
        if arg.startswith("-") or ("/" not in arg and not os.path.lexists(arg)):
            return arg
        arg = os.path.join(os.getcwd(), arg)
    elif not arg.startswith("/"):
        arg = os.path.join(os.getcwd(), arg.removeprefix("./"))
    parts(arg[1:])
    for source, target, directory in grants:
        if arg == source or (directory and arg.startswith(source + "/")):
            return target + arg[len(source):]
    if allow_ungranted and os.path.lexists(arg):
        return None
    raise ValueError("file outside grants, select a file or configure entries.<entry>.grants")


@contextlib.contextmanager
def bus_proxy(runtime, services):
    if not services:
        yield None
        return
    with tempfile.TemporaryDirectory(dir=runtime) as directory:
        target = directory + "/bus"
        read_fd, write_fd = os.pipe()
        rules = [rule for values in services.values() for rule in values]
        process = subprocess.Popen([PROXY, f"--fd={write_fd}", f"unix:path={runtime}/bus",
                                    target, "--filter", *rules], pass_fds=[write_fd], env={})
        os.close(write_fd)
        try:
            require(select.select([read_fd], [], [], 10)[0] and os.read(read_fd, 1), "bus proxy unavailable")
            yield target
        finally:
            os.close(read_fd)
            if process.poll() is None:
                process.terminate()
            process.wait()


class InstanceManager:
    """Bridge host launch requests into one long-lived sandbox process."""

    def __init__(self, session, plan):
        self.session = session
        self.plan = plan
        self.directory_fd, self.directory = session.instance_directory(plan)
        self.request_path = self.directory + "/requests.sock"
        self.bridge_path = self.directory + "/bridge.sock"
        self.request_server = None
        self.bridge_server = None
        self.bridge_fd = None
        self.inbox_fd = None
        self.pending = []
        try:
            self.request_server = self.listener(self.request_path)
            self.bridge_server = self.listener(self.bridge_path)
            self.bridge_fd = absolute(self.bridge_path, False)
            info = os.fstat(self.bridge_fd)
            require(stat.S_ISSOCK(info.st_mode) and info.st_uid == session.uid,
                    "invalid singleton bridge socket")
            if "import" in plan["transfers"]:
                self.inbox_fd = walk(self.directory_fd, "imports", create=True)
                no_submounts(self.inbox_fd)
                self.clear_inbox()
        except BaseException:
            self.close()
            raise

    @staticmethod
    def listener(path):
        try:
            info = os.stat(path, follow_symlinks=False)
        except FileNotFoundError:
            pass
        else:
            require(stat.S_ISSOCK(info.st_mode) and info.st_uid == os.getuid(),
                    "unexpected file at singleton socket path")
            os.unlink(path)
        server = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        try:
            server.bind(path)
            os.chmod(path, 0o600)
            server.listen(32)
            server.setblocking(False)
            return server
        except BaseException:
            server.close()
            raise

    @staticmethod
    def peer_uid(connection):
        credentials = connection.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, struct.calcsize("3i"))
        _, uid, _ = struct.unpack("3i", credentials)
        return uid

    @staticmethod
    def receive_exact(connection, size):
        chunks = bytearray()
        while len(chunks) < size:
            chunk = connection.recv(size - len(chunks))
            if not chunk:
                raise ConnectionError("incomplete instance request")
            chunks.extend(chunk)
        return bytes(chunks)

    def receive_request(self, connection):
        descriptors = array.array("i")
        handed_off = False
        try:
            header, ancillary, flags, _ = connection.recvmsg(
                4, socket.CMSG_SPACE(32 * array.array("i").itemsize), socket.MSG_CMSG_CLOEXEC)
            for level, kind, payload in ancillary:
                if level == socket.SOL_SOCKET and kind == socket.SCM_RIGHTS:
                    descriptors.frombytes(payload[:len(payload) - len(payload) % descriptors.itemsize])
            require(not flags & socket.MSG_CTRUNC, "truncated singleton file descriptors")
            require(header, "empty singleton request")
            require(len(descriptors) <= 32, "too many singleton file descriptors")
            if len(header) < 4:
                header += self.receive_exact(connection, 4 - len(header))
            size = struct.unpack("!I", header)[0]
            require(0 < size <= 1024 * 1024, "invalid singleton request size")
            request = json.loads(self.receive_exact(connection, size))
            require(isinstance(request, dict)
                    and set(request) == {"command", "arguments", "imports"}
                    and isinstance(request["command"], list)
                    and all(isinstance(arg, str) for arg in request["command"])
                    and request["command"] in self.plan["instance"]["commands"]
                    and isinstance(request["arguments"], list)
                    and all(isinstance(arg, str) and not re.search(r"[\x00-\x1f\x7f]", arg)
                            for arg in request["arguments"]), "invalid singleton request")
            imports = request["imports"]
            require(isinstance(imports, list) and all(
                isinstance(name, str)
                and re.fullmatch(r"import-[a-f0-9]{32}(?:\.[A-Za-z0-9_+-]{1,32}){0,4}", name)
                for name in imports), "invalid singleton import list")
            require(len(imports) == len(set(imports)), "duplicate singleton import name")
            require(len(imports) == len(descriptors) <= 32, "singleton import descriptor mismatch")
            require(not imports or self.inbox_fd is not None, "file import unavailable for singleton")
            targets = {"/tmp/app-import-inbox/" + name for name in imports}
            require(all(not arg.startswith("/tmp/app-import-inbox/") or arg in targets
                        for arg in request["arguments"]), "unregistered singleton import path")
            handed_off = True
            return request, list(descriptors)
        finally:
            if not handed_off:
                for fd in descriptors:
                    os.close(fd)

    def clear_inbox(self):
        with os.scandir(self.inbox_fd) as entries:
            for item in entries:
                mode = os.stat(item.name, dir_fd=self.inbox_fd, follow_symlinks=False).st_mode
                require(stat.S_ISREG(mode) or stat.S_ISLNK(mode), "unexpected singleton import entry")
                os.unlink(item.name, dir_fd=self.inbox_fd)

    def store_imports(self, names, descriptors):
        for name, source_fd in zip(names, descriptors, strict=True):
            info = os.fstat(source_fd)
            require(stat.S_ISREG(info.st_mode), "singleton import requires regular file")
            target_fd = os.open(name, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_CLOEXEC | os.O_NOFOLLOW,
                                0o600, dir_fd=self.inbox_fd)
            try:
                with os.fdopen(os.dup(source_fd), "rb") as source, os.fdopen(os.dup(target_fd), "wb") as target:
                    shutil.copyfileobj(source, target)
                os.fchmod(target_fd, 0o400)
            finally:
                os.close(target_fd)

    def dispatch(self, bridge, connection, request, descriptors):
        try:
            self.store_imports(request["imports"], descriptors)
            invocation = {"command": request["command"], "arguments": request["arguments"]}
            payload = json.dumps(invocation, ensure_ascii=True, separators=(",", ":")).encode()
            bridge.sendall(struct.pack("!I", len(payload)) + payload)
            response = self.receive_exact(bridge, 1)
            connection.sendall(response)
        except (OSError, ValueError, KeyError, struct.error, ConnectionError):
            with contextlib.suppress(OSError):
                connection.sendall(b"\x00")
        finally:
            for fd in descriptors:
                os.close(fd)
            connection.close()

    def run(self, process):
        bridge = None
        while process.poll() is None:
            readers = [self.request_server]
            if bridge is None:
                readers.append(self.bridge_server)
            ready, _, _ = select.select(readers, [], [], 0.1)
            if bridge is None and self.bridge_server in ready:
                bridge, _ = self.bridge_server.accept()
                bridge.settimeout(100)
                require(self.peer_uid(bridge) == self.session.uid, "wrong singleton bridge peer")
                for connection, request, descriptors in self.pending:
                    self.dispatch(bridge, connection, request, descriptors)
                self.pending.clear()
            if self.request_server in ready:
                connection, _ = self.request_server.accept()
                connection.settimeout(100)
                try:
                    require(self.peer_uid(connection) == self.session.uid, "wrong singleton client peer")
                    request, descriptors = self.receive_request(connection)
                except (OSError, ValueError, KeyError, struct.error, ConnectionError) as error:
                    with contextlib.suppress(OSError):
                        connection.sendall(b"\x00")
                    connection.close()
                    continue
                if bridge is None:
                    self.pending.append((connection, request, descriptors))
                else:
                    self.dispatch(bridge, connection, request, descriptors)
        if bridge is not None:
            bridge.close()
        return process.wait()

    def close(self):
        for connection, _, descriptors in self.pending:
            connection.close()
            for fd in descriptors:
                os.close(fd)
        self.pending.clear()
        for descriptor in (self.bridge_fd, self.inbox_fd, self.directory_fd):
            if descriptor is not None:
                with contextlib.suppress(OSError):
                    os.close(descriptor)
        for server in (self.request_server, self.bridge_server):
            if server is not None:
                server.close()
        for path in (self.request_path, self.bridge_path):
            if path:
                with contextlib.suppress(FileNotFoundError):
                    os.unlink(path)


class Session:
    def __init__(self):
        self.uid = os.getuid()
        self.home = pwd.getpwuid(self.uid).pw_dir
        self.root = absolute(self.home)
        require(os.fstat(self.root).st_uid == self.uid, "invalid account HOME")
        self.runtime = f"/run/user/{self.uid}"
        self.volumes = {}
        self.rule = "baseline"
        self.imported = []

    def volume(self, source):
        if source not in self.volumes:
            fd = walk(self.root, ".sandboxes/" + source, create=True)
            no_submounts(fd)
            if source == "wine":
                try:
                    nested = walk(fd, ".sandboxes/wine/wineprefix")
                except FileNotFoundError:
                    pass
                else:
                    require(not os.listdir(nested), "old nested Wine prefix, back up and migrate before launch")
                    os.close(nested)
            self.volumes[source] = fd
        return self.volumes[source]

    def resolve_source(self, source, *, inspect_tree=False):
        directory = source["kind"] == "directory"
        owned_root = None
        if source["base"] == "HOME":
            root, base = self.root, self.home
        else:
            base = source["base"]
            require(not (base == self.home or base.startswith(self.home + "/")
                         or self.home.startswith(base + "/")), "registered root overlaps HOME")
            root = absolute(base)
            owned_root = root
        try:
            if source["base"] != "HOME":
                device = os.fstat(root).st_dev
                parent = absolute(str(Path(base).parent))
                try:
                    separate_mount = mount_id(root) != mount_id(parent)
                finally:
                    os.close(parent)
                if source["device"]:
                    require(f"{os.major(device)}:{os.minor(device)}" == source["device"]
                            and separate_mount, "expected registered mount and device")
                else:
                    require(not separate_mount, "external mount requires registered device identity")
            chain = []
            fd = walk(root, source["path"], directory=directory, identity_chain=chain)
            if inspect_tree and directory:
                check_tree(fd)
            if not directory:
                require(stat.S_ISREG(os.fstat(fd).st_mode), "expected regular file")
            return fd, base + "/" + source["path"], directory, chain
        finally:
            if owned_root is not None:
                os.close(owned_root)

    def grant(self, source):
        return self.resolve_source(source, inspect_tree=True)[:3]

    def check_grant_conflicts(self, plan):
        current = []
        pinned = {}
        for mount in plan["mounts"]:
            if mount["kind"] != "grant":
                continue
            fd, path, directory, chain = self.resolve_source(mount["source"], inspect_tree=True)
            pinned[mount["id"]] = (fd, path, directory)
            current.append({"id": mount["id"], "directory": directory,
                            "target": chain[-1], "chain": chain,
                            "mode": mount["access"],
                            "share": mount["source"].get("share")})

        def overlaps(left, right):
            return (left["target"] == right["target"]
                    or (left["directory"] and left["target"] in right["chain"])
                    or (right["directory"] and right["target"] in left["chain"]))

        def compatible_shared_grant(left, right):
            return (left["directory"] and right["directory"]
                    and left["target"] == right["target"]
                    and left["mode"] == right["mode"]
                    and left["share"] is not None
                    and left["share"] == right["share"])

        for other in plan.get("conflictGrants", []):
            try:
                fd, _, directory, chain = self.resolve_source(other["source"])
            except (OSError, ValueError):
                # Missing or currently unmounted grants cannot overlap a mounted grant.
                continue
            candidate = {"id": other["id"], "directory": directory,
                         "target": chain[-1], "chain": chain,
                         "mode": other["source"]["mode"],
                         "share": other["source"].get("share")}
            os.close(fd)
            for own in current:
                require(not overlaps(own, candidate) or compatible_shared_grant(own, candidate),
                        f"overlapping grants after resolution: {own['id']} and {candidate['id']}")

        for index, left in enumerate(current):
            for right in current[index + 1:]:
                require(not overlaps(left, right),
                        f"overlapping grants after resolution: {left['id']} and {right['id']}")
        return pinned

    def instance_directory(self, plan):
        key = plan["instance"]["key"]
        require(re.fullmatch(r"[a-f0-9]{24}", key), "invalid singleton key")
        runtime_fd = absolute(self.runtime)
        try:
            directory_fd = walk(runtime_fd, "managed-apps/" + key, create=True)
        finally:
            os.close(runtime_fd)
        return directory_fd, self.runtime + "/managed-apps/" + key

    @staticmethod
    def imported_name(target):
        suffix = "".join(Path(target).suffixes)
        if not re.fullmatch(r"(?:\.[A-Za-z0-9_+-]{1,32}){1,4}", suffix):
            suffix = ""
        return "import-" + secrets.token_hex(16) + suffix

    def make_instance_request(self, plan, arguments):
        pinned = self.check_grant_conflicts(plan)
        grants = []
        for mount in plan["mounts"]:
            if mount["kind"] == "grant":
                _, path, directory = pinned[mount["id"]]
                grants.append((path, mount["target"], directory))

        descriptors = []
        names = []
        rewritten = []
        try:
            for fd, target in self.imported:
                name = self.imported_name(target)
                descriptors.append(fd)
                names.append(name)
                if not arguments:
                    rewritten.append("/tmp/app-import-inbox/" + name)

            for argument in arguments:
                value = rewrite(argument, grants, plan["schemes"],
                                allow_ungranted="import" in plan["transfers"])
                if value is None:
                    parsed = urllib.parse.urlsplit(argument)
                    initial = (urllib.parse.unquote(parsed.path, errors="strict")
                               if parsed.scheme == "file" else argument)
                    if not initial.startswith("/"):
                        initial = os.path.abspath(initial)
                    name = self.imported_name(initial)
                    if initial.startswith(self.runtime + "/doc/"):
                        fd, _ = import_portal_document(self, plan, initial, name)
                    else:
                        fd, _ = select_transfer(self, plan, "import", initial, name)
                    descriptors.append(fd)
                    names.append(name)
                    value = "/tmp/app-import-inbox/" + name
                rewritten.append(value)

            require(len(descriptors) <= 32, "too many files in singleton request")
            request = {"command": plan["command"], "arguments": rewritten, "imports": names}
            return request, descriptors
        except BaseException:
            for fd in descriptors:
                os.close(fd)
            raise
        finally:
            for fd, _ in self.imported:
                if fd not in descriptors:
                    with contextlib.suppress(OSError):
                        os.close(fd)
            self.imported.clear()
            for fd, _, _ in pinned.values():
                os.close(fd)

    def try_instance_forward(self, plan, arguments, path):
        client = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        descriptors = []
        try:
            client.settimeout(0.5)
            try:
                client.connect(path)
            except (FileNotFoundError, ConnectionRefusedError, TimeoutError):
                return False
            client.settimeout(100)
            request, descriptors = self.make_instance_request(plan, arguments)
            payload = json.dumps(request, ensure_ascii=True, separators=(",", ":")).encode()
            require(0 < len(payload) <= 1024 * 1024, "singleton request is too large")
            frame = struct.pack("!I", len(payload)) + payload
            ancillary = []
            if descriptors:
                fd_array = array.array("i", descriptors)
                ancillary = [(socket.SOL_SOCKET, socket.SCM_RIGHTS, fd_array)]
            sent = client.sendmsg([frame], ancillary)
            while sent < len(frame):
                sent += client.send(frame[sent:])
            response = self.receive_socket_byte(client)
            require(response == b"\x01", "application instance rejected request")
            return True
        finally:
            client.close()
            for fd in descriptors:
                with contextlib.suppress(OSError):
                    os.close(fd)

    @staticmethod
    def receive_socket_byte(connection):
        response = connection.recv(1)
        require(response, "application instance closed before acknowledging request")
        return response

    def claim_instance(self, plan, arguments):
        directory_fd, directory = self.instance_directory(plan)
        try:
            lock_fd = os.open("lock", os.O_RDWR | os.O_CREAT | os.O_CLOEXEC | os.O_NOFOLLOW,
                              0o600, dir_fd=directory_fd)
        finally:
            os.close(directory_fd)
        info = os.fstat(lock_fd)
        require(stat.S_ISREG(info.st_mode) and info.st_uid == self.uid
                and not info.st_mode & 0o077, "invalid singleton lock")
        deadline = time.monotonic() + 95
        try:
            while True:
                try:
                    fcntl.flock(lock_fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    return lock_fd
                except BlockingIOError:
                    if self.try_instance_forward(plan, arguments, directory + "/requests.sock"):
                        os.close(lock_fd)
                        return None
                    if time.monotonic() >= deadline:
                        raise ValueError("existing application instance did not become ready")
                    time.sleep(0.1)
        except BaseException:
            os.close(lock_fd)
            raise

    def execute(self, plan, arguments, proxy=None):
        uid = str(self.uid)
        permissions = plan["permissions"]
        display = os.environ.get("DISPLAY", "")
        number = ""
        if permissions.get("display") == "x11":
            match = re.fullmatch(r":([0-9]+)(?:\.[0-9]+)?", display)
            require(match, "local DISPLAY required")
            number = match[1]

        xauth_content = None
        if permissions.get("display") == "x11":
            xauth_path = os.environ.get("XAUTHORITY")
            if xauth_path:
                try:
                    xauth_content = xauthority(xauth_path, number)
                except FileNotFoundError as error:
                    raise ValueError(f"XAUTHORITY file not found: {xauth_path}") from error
            else:
                try:
                    xauth_content = xauthority(self.home + "/.Xauthority", number)
                except FileNotFoundError:
                    # Some rootless Xwayland servers, including Niri's
                    # xwayland-satellite integration, do not use an auth file.
                    # In that case the X11 display grant is provided by the
                    # display socket itself.
                    pass

        def expand(value):
            return value.replace("@uid@", uid).replace("@number@", number).replace("@display@", display)

        args = ["--unshare-all", "--unshare-user", "--die-with-parent", "--new-session",
                "--cap-drop", "ALL", "--clearenv"]
        if "net" not in plan["namespaces"]:
            args.append("--share-net")
        if "nested" not in permissions:
            args.append("--disable-userns")
        for key, value in plan["environment"].items():
            if key == "XAUTHORITY" and xauth_content is None:
                continue
            args.extend(["--setenv", key, expand(value)])
        pinned_grants = self.check_grant_conflicts(plan)
        passed = []
        grants = []
        seen = set()

        def pass_fd(fd):
            passed.append(fd)
            return str(fd)

        def data(content):
            fd = os.memfd_create("app-data")
            with os.fdopen(os.dup(fd), "wb") as out:
                out.write(content)
            os.lseek(fd, 0, os.SEEK_SET)
            return pass_fd(fd)

        def bind(fd, target, access):
            info = os.fstat(fd)
            identity = (info.st_dev, info.st_ino)
            require(identity not in seen, "duplicate source")
            seen.add(identity)
            args.extend(["--ro-bind-fd" if access == "ro" else "--bind-fd", pass_fd(fd), target])

        for mount in plan["mounts"]:
            self.rule = mount["id"] + " " + mount["reason"]
            kind, src, target = mount["kind"], mount["source"], expand(mount["target"])
            if kind == "tmpfs":
                args.extend(["--tmpfs", target])
                if target == "/run":
                    args.extend(["--perms", "0700", "--dir", self.runtime])
            elif kind == "kernel":
                if src in ("dev", "proc"):
                    args.extend(["--" + src, target])
                else:
                    args.extend(["--ro-bind", target, target])
            elif kind == "closure":
                for path in Path(src).read_text().splitlines():
                    require(path.startswith("/nix/store/"), "invalid closure")
                    args.extend(["--ro-bind", path, path])
            elif kind == "link":
                args.extend(["--symlink", src, target])
            elif kind == "executable":
                fd = absolute(src, False)
                info = os.fstat(fd)
                require(stat.S_ISREG(info.st_mode) and info.st_mode & 0o111,
                        "expected executable file")
                args.extend(["--dir", os.path.dirname(target)])
                bind(fd, target, "ro")
            elif kind == "volume":
                fd = self.volume(src)
                if src == plan["domain"]:
                    for path in plan["homeDirs"]:
                        os.close(walk(fd, path, create=True))
                bind(fd, target, "rw")
            elif kind == "grant":
                fd, path, directory = pinned_grants[mount["id"]]
                bind(fd, target, mount["access"])
                grants.append((path, target, directory))
            elif kind == "generated":
                user = plan["environment"]["USER"]
                if src == "passwd":
                    content = f"{user}:x:{uid}:{os.getegid()}::{plan['environment']['HOME']}:/bin/bash\n".encode()
                elif src == "group":
                    content = f"{user}:x:{os.getegid()}:\n".encode()
                elif src == "xauth":
                    if xauth_content is None:
                        continue
                    content = xauth_content
                elif src in ("hosts", "resolv.conf"):
                    content = Path("/etc", src).read_bytes()
                else:
                    raise ValueError(src)
                args.extend(["--ro-bind-data", data(content), target])
            elif kind == "socket":
                if src == "wayland":
                    path = os.path.join(self.runtime, os.environ.get("WAYLAND_DISPLAY", "wayland-0"))
                elif src == "pulse":
                    path = self.runtime + "/pulse/native"
                elif src == "x11":
                    path = target
                elif src == "proxy":
                    path = proxy
                else:
                    raise ValueError(src)
                fd = absolute(path, False)
                info = os.fstat(fd)
                require(stat.S_ISSOCK(info.st_mode) and info.st_uid in
                        ([0, self.uid] if src == "x11" else [self.uid]), "wrong socket type or owner")
                bind(fd, target, "ro")
            elif kind == "device":
                fd = absolute(src, False)
                info = os.fstat(fd)
                require(stat.S_ISCHR(info.st_mode), "expected character device")
                if mount["owner"] == "gamepad":
                    key = f"c{os.major(info.st_rdev)}:{os.minor(info.st_rdev)}"
                    props = Path("/run/udev/data", key).read_text().splitlines()
                    require("E:ID_INPUT_JOYSTICK=1" in props and "E:ID_INPUT_KEYBOARD=1" not in props
                            and "E:ID_SERIAL=" + plan["gamepad"]["serial"] in props, "unrecognized controller")
                pass_fd(fd)
                # Let bwrap retain this descriptor in its supervisor only.
                args.extend(["--dev-bind", f"/proc/self/fd/{fd}", target, "--sync-fd", str(fd)])
                if mount["owner"] == "graphics":
                    self.rule = "graphics.sysfs"
                    graphics_sysfs_mount(args, fd, bind)
            else:
                raise ValueError(kind)

        self.rule = plan["phase"]
        if plan.get("seccomp"):
            args.extend(["--seccomp", pass_fd(os.open(plan["seccomp"], os.O_RDONLY))])
        if plan["phase"] == "run":
            if plan["entry"] == "app":
                rewritten = []
                for argument in arguments:
                    value = rewrite(argument, grants, plan["schemes"],
                                    allow_ungranted="import" in plan["transfers"])
                    if value is None:
                        parsed = urllib.parse.urlsplit(argument)
                        initial = (urllib.parse.unquote(parsed.path, errors="strict")
                                   if parsed.scheme == "file" else argument)
                        if not initial.startswith("/"):
                            initial = os.path.abspath(initial)
                        if initial.startswith(self.runtime + "/doc/"):
                            value_fd, target = import_portal_document(
                                self, plan, initial, f"{len(self.imported)}-portal-file")
                        else:
                            value_fd, target = select_transfer(
                                self, plan, "import", initial,
                                f"{len(self.imported)}-{Path(initial).name}")
                        self.imported.append((value_fd, target))
                        value = target
                    rewritten.append(value)
                arguments = rewritten
                if self.imported and not arguments:
                    arguments = [target for _, target in self.imported]
                for fd, target in self.imported:
                    args.extend(["--ro-bind-data", pass_fd(fd), target])
        else:
            args.extend(["--dir", "/nix/var/nix"])
        instance_manager = InstanceManager(self, plan) if plan.get("instance") else None
        try:
            if instance_manager is not None:
                bridge_target = self.runtime + "/app-control.sock"
                args.extend(["--file", data(b""), bridge_target])
                bind(instance_manager.bridge_fd, bridge_target, "ro")
                if instance_manager.inbox_fd is not None:
                    args.extend(["--dir", "/tmp/app-import-inbox"])
                    bind(instance_manager.inbox_fd, "/tmp/app-import-inbox", "ro")

            args.extend(["--chdir", plan["cwd"]])
            batch = data(b"".join(os.fsencode(arg) + b"\0" for arg in args))
            command = plan["command"]
            if instance_manager is not None:
                instance = plan["instance"]
                command = [instance["python"], instance["helper"], bridge_target,
                           json.dumps(plan["command"]), json.dumps(arguments)]
                arguments = []
            if instance_manager is not None:
                process = subprocess.Popen([BWRAP, "--args", batch, "--", *command, *arguments],
                                           pass_fds=passed, env={}, cwd="/")
                return instance_manager.run(process)
            return subprocess.call([BWRAP, "--args", batch, "--", *command, *arguments],
                                   pass_fds=passed, env={}, cwd="/")
        finally:
            if instance_manager is not None:
                instance_manager.close()


def main():
    os.umask(0o077)
    with open(MANIFEST) as manifest:
        phases = json.load(manifest)
    run = phases["run"]
    try:
        session = Session()
    except (OSError, ValueError) as error:
        sys.exit(f"{run['id']}.{run['entry']} account: {error}")
    instance_lock = None
    try:
        arguments = sys.argv[1:]
        gid = run["bypassGid"]
        if gid is not None:
            session.rule = "route.bypass"
            require(grp.getgrnam("proxy-bypass").gr_gid == gid and gid in os.getgroups(), "group unavailable")
            if os.getegid() != gid:
                require("APP_ROUTE_ARGS" not in os.environ, "group switch failed")
                env = {k: os.environ[k] for k in ("DISPLAY", "XAUTHORITY", "WAYLAND_DISPLAY", "XDG_RUNTIME_DIR")
                       if k in os.environ}
                env["APP_ROUTE_ARGS"] = json.dumps(arguments)
                # The command is the immutable script, never a caller-supplied argv[0].
                script = os.path.realpath(__file__)
                require(re.fullmatch(r"/nix/store/[A-Za-z0-9+._/-]+", script), "invalid launcher")
                os.execve("/run/wrappers/bin/sg", ["sg", "proxy-bypass", "-c", script], env)
            arguments = json.loads(os.environ.get("APP_ROUTE_ARGS", json.dumps(arguments)))
        if run["entry"] == "app" and arguments in (["--app-import"], ["--app-export"]):
            session.rule = "transfer"
            if arguments == ["--app-export"]:
                select_transfer(session, run, "export")
                return 0
            session.imported.append(select_transfer(session, run, "import"))
            arguments = []
        if (run["services"] or run["permissions"].get("display") == "wayland"
                or "audio" in run["permissions"] or run.get("instance") is not None):
            session.rule = "runtime"
            info = os.fstat(absolute(session.runtime))
            require(os.environ.get("XDG_RUNTIME_DIR", session.runtime) == session.runtime
                    and info.st_uid == session.uid and not info.st_mode & 0o077, "invalid XDG_RUNTIME_DIR")
        if run.get("instance") is not None:
            session.rule = "instance"
            instance_lock = session.claim_instance(run, arguments)
            if instance_lock is None:
                return 0
        if "bootstrap" in phases:
            lock = session.volume(run["domain"] + "-nix")
            fcntl.flock(lock, fcntl.LOCK_EX)
            require(session.execute(phases["bootstrap"], []) == 0, "offline private Store bootstrap failed")
            fcntl.flock(lock, fcntl.LOCK_UN)
        with bus_proxy(session.runtime, run["services"]) as proxy:
            return session.execute(run, arguments, proxy)
    except (OSError, KeyError, ValueError, struct.error) as error:
        sys.exit(f"{run['id']}.{run['entry']} {session.rule}: {error}")
    finally:
        if instance_lock is not None:
            os.close(instance_lock)


if __name__ == "__main__":
    sys.exit(main())
