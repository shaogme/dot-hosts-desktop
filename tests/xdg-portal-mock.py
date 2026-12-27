import asyncio
import ctypes
import os
from pathlib import Path
import re
import stat
import subprocess
import sys
from urllib.parse import quote

from dbus_next import Message, MessageType, Variant
from dbus_next.aio import MessageBus
from dbus_next.errors import DBusError
from dbus_next.service import ServiceInterface, method


target_app, log_path, dispatcher, terminal_command, gio_library, gobject_library, systemd_library = sys.argv[1:]
runtime = os.environ["XDG_RUNTIME_DIR"]
document_path = Path(runtime) / "doc" / "xdg-open-test" / "received.txt"
request_counter = [0]


def resolve_app_identity(caller_pid):
    cgroups = Path(f"/proc/{caller_pid}/cgroup").read_text(encoding="utf-8")
    systemd = ctypes.CDLL(systemd_library)
    systemd.sd_pid_get_user_unit.argtypes = [ctypes.c_int, ctypes.POINTER(ctypes.c_void_p)]
    systemd.sd_pid_get_user_unit.restype = ctypes.c_int
    unit_pointer = ctypes.c_void_p()
    result = systemd.sd_pid_get_user_unit(caller_pid, ctypes.byref(unit_pointer))
    if result != 0 or not unit_pointer:
        raise RuntimeError(f"sd_pid_get_user_unit failed for caller PID {caller_pid}: {result}")
    try:
        unit_name = ctypes.string_at(unit_pointer).decode()
    finally:
        libc = ctypes.CDLL(None)
        libc.free.argtypes = [ctypes.c_void_p]
        libc.free(unit_pointer)
    cgroup_units = {
        component
        for line in cgroups.splitlines()
        for component in line.split(":", 2)[-1].split("/")
        if component.endswith(".scope")
    }
    if unit_name not in cgroup_units:
        raise RuntimeError(f"systemd unit {unit_name} is absent from caller cgroups {cgroup_units}")
    parsed = re.fullmatch(
        r"app-(?:[A-Za-z0-9]+-)?(.+?)(?:-[A-Za-z0-9]*)(?:\.scope|\.slice)",
        unit_name,
    )
    if parsed is None:
        raise RuntimeError(f"systemd unit does not match the portal 1.22.1 parser: {unit_name}")
    app_id = parsed.group(1)
    if re.fullmatch(r"managed-app-filechooser-.+-[0-9a-f]{32}", app_id) is None:
        raise RuntimeError(f"systemd unit produced an invalid managed app ID: {app_id}")
    expected_session = app_id.rsplit("-", 1)[1]
    environment = Path(f"/proc/{caller_pid}/environ").read_bytes().split(b"\0")
    session_values = [
        value.partition(b"=")[2].decode()
        for value in environment
        if value.startswith(b"MANAGED_APP_SESSION_ID=")
    ]
    if session_values != [expected_session]:
        raise RuntimeError(
            f"unit app ID session {expected_session} does not match caller environment {session_values}"
        )

    gio = ctypes.CDLL(gio_library)
    gobject = ctypes.CDLL(gobject_library)
    gio.g_desktop_app_info_new.argtypes = [ctypes.c_char_p]
    gio.g_desktop_app_info_new.restype = ctypes.c_void_p
    gio.g_app_info_get_id.argtypes = [ctypes.c_void_p]
    gio.g_app_info_get_id.restype = ctypes.c_char_p
    gio.g_desktop_app_info_get_filename.argtypes = [ctypes.c_void_p]
    gio.g_desktop_app_info_get_filename.restype = ctypes.c_char_p
    gobject.g_object_unref.argtypes = [ctypes.c_void_p]
    app_info = gio.g_desktop_app_info_new(f"{app_id}.desktop".encode())
    if not app_info:
        raise RuntimeError(f"GDesktopAppInfo could not resolve {app_id}.desktop")
    try:
        resolved_id = gio.g_app_info_get_id(app_info).decode()
        desktop_path = gio.g_desktop_app_info_get_filename(app_info).decode()
    finally:
        gobject.g_object_unref(app_info)
    if resolved_id != f"{app_id}.desktop":
        raise RuntimeError(f"GDesktopAppInfo resolved unexpected desktop ID {resolved_id}")
    if Path(desktop_path).name != resolved_id:
        raise RuntimeError(f"GDesktopAppInfo returned unexpected desktop path {desktop_path}")
    return app_id, unit_name, desktop_path, session_values[0]


class OpenURIPortal(ServiceInterface):
    def __init__(self):
        super().__init__("org.freedesktop.portal.OpenURI")

    @method()
    def OpenURI(self, parent_window: "s", uri: "s", options: "a{sv}") -> "o":
        with open(log_path, "a", encoding="utf-8") as log:
            log.write("URI " + uri + "\n")
        return "/org/freedesktop/portal/desktop/request/uri"

    @method()
    def OpenFile(self, parent_window: "s", fd: "h", options: "a{sv}") -> "o":
        descriptor_info = os.fstat(fd)
        if stat.S_ISDIR(descriptor_info.st_mode):
            with open(log_path, "a", encoding="utf-8") as log:
                log.write("DIRECTORY\n")
            return "/org/freedesktop/portal/desktop/request/directory"
        if not stat.S_ISREG(descriptor_info.st_mode):
            raise DBusError("org.freedesktop.DBus.Error.InvalidArgs", "unsupported file type")
        os.makedirs(document_path.parent, mode=0o700, exist_ok=True)
        with os.fdopen(os.dup(fd), "rb") as source, open(document_path, "wb") as target:
            target.write(source.read())
        uri = "file://" + quote(str(document_path), safe="/")
        result = subprocess.run(
            [target_app, uri], text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
            env=os.environ.copy(), check=False,
        )
        if result.returncode != 0:
            raise DBusError("org.freedesktop.DBus.Error.Failed", result.stderr)
        with open(log_path, "a", encoding="utf-8") as log:
            log.write("FILE " + uri + "\n")
        return "/org/freedesktop/portal/desktop/request/file"


async def main():
    bus = await MessageBus(negotiate_unix_fd=True).connect()
    await bus.request_name("org.freedesktop.portal.Desktop")
    bus.export("/org/freedesktop/portal/desktop", OpenURIPortal())

    def handle_file_chooser(message):
        if (
            message.message_type != MessageType.METHOD_CALL
            or message.destination != "org.freedesktop.portal.Desktop"
        ):
            return False
        if (
            message.path == "/org/freedesktop/portal/desktop"
            and message.interface == "org.freedesktop.DBus.Properties"
            and message.member == "Get"
            and message.body[0] in {
                "org.freedesktop.portal.Settings",
                "org.freedesktop.portal.FileChooser",
            }
            and message.body[1] == "version"
        ):
            version = 2 if message.body[0] == "org.freedesktop.portal.Settings" else 1
            bus.send(Message.new_method_return(message, "v", [Variant("u", version)]))
            return True
        if (
            message.path == "/org/freedesktop/portal/desktop"
            and message.interface == "org.freedesktop.portal.Settings"
            and message.member in {"Read", "ReadOne"}
        ):
            bus.send(Message.new_method_return(message, "v", [Variant("u", 1)]))
            return True
        if (
            message.path == "/org/freedesktop/portal/desktop"
            and message.interface == "org.freedesktop.portal.Settings"
            and message.member == "ReadAll"
        ):
            bus.send(
                Message.new_method_return(
                    message,
                    "a{sa{sv}}",
                    [{"org.freedesktop.appearance": {"color-scheme": Variant("u", 1)}}],
                )
            )

            def send_setting_changed():
                bus.send(
                    Message(
                        message_type=MessageType.SIGNAL,
                        path="/org/freedesktop/portal/desktop",
                        interface="org.freedesktop.portal.Settings",
                        member="SettingChanged",
                        signature="ssv",
                        body=["org.freedesktop.appearance", "color-scheme", Variant("u", 2)],
                    )
                )

            asyncio.get_running_loop().call_later(0.1, send_setting_changed)
            return True
        if (
            message.path == "/org/freedesktop/portal/desktop"
            and message.interface == "org.freedesktop.portal.FileChooser"
            and message.member in {"OpenFile", "SaveFile"}
        ):
            request_counter[0] += 1
            current_request = request_counter[0]
            request_path = f"/org/freedesktop/portal/desktop/request/filechooser_{current_request}"
            bus.send(Message.new_method_return(message, "o", [request_path]))

            async def send_response():
                method = message.member
                title = message.body[1]
                options = message.body[2]
                multiple = method == "OpenFile" and options.get("multiple", Variant("b", False)).value
                directory = method == "OpenFile" and options.get("directory", Variant("b", False)).value
                save = method == "SaveFile"
                flags = ["1" if multiple else "0", "1" if directory else "0", "1" if save else "0"]
                caller = await bus.call(
                    Message(
                        destination="org.freedesktop.DBus",
                        path="/org/freedesktop/DBus",
                        interface="org.freedesktop.DBus",
                        member="GetConnectionUnixProcessID",
                        signature="s",
                        body=[message.sender],
                    )
                )
                caller_pid = caller.body[0]
                app_id, unit_name, desktop_path, session_id = resolve_app_identity(caller_pid)
                with open(log_path + ".filechooser", "a", encoding="utf-8") as log:
                    log.write(
                        f"CALLER pid={caller_pid} session_present={session_id == app_id.rsplit('-', 1)[1]} "
                        f"unit={unit_name} "
                        f"desktop={desktop_path}\n"
                    )
                output_path = Path(runtime) / f"filechooser-output-{current_request}"
                descriptor = os.open(output_path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
                os.close(descriptor)
                environment = os.environ.copy()
                environment["TERMCMD"] = terminal_command
                initial_path = {
                    "outside": "/home/app/filechooser-outside",
                    "readonly-save": "/grants/input",
                    "symlink": "/home/app/filechooser-symlink",
                    "replace-result": "/home/app/filechooser-replace",
                    "oversize-result": "/home/app/filechooser-oversize",
                    "unsafe-result-mode": "/home/app/filechooser-unsafe-result-mode",
                    "cancel": "/home/app/filechooser-cancel",
                    "resize": "/home/app/filechooser-resize",
                    "interrupt": "/home/app/filechooser-interrupt",
                    "keys": "/home/app/yazi-keys",
                    "mouse": "/home/app/yazi-mouse",
                    "yazi-cancel": "/home/app/yazi-cancel",
                    "latency-under-cap": "/home/app/filechooser-latency-under-cap",
                    "latency-at-cap": "/home/app/filechooser-latency-at-cap",
                    "coding-grant": "/home/app/filechooser-coding-grant",
                    "coding-directory": "/home/app/filechooser-coding-directory",
                    "coding-multiple": "/home/app/filechooser-coding-multiple",
                    "home-target": "/home/app/filechooser-home-target",
                    "home-target-save": "/home/app/filechooser-home-target-save",
                }.get(title, "/home/app")
                command = [dispatcher, *flags, initial_path, str(output_path), "0", app_id]
                result = subprocess.run(command, env=environment, check=False)
                uris = []
                status = 0 if result.returncode == 0 else 1
                if status == 0:
                    selected_paths = output_path.read_text(encoding="utf-8").splitlines()
                    uris = ["file://" + quote(selected_path, safe="/") for selected_path in selected_paths]
                output_path.unlink(missing_ok=True)
                with open(log_path + ".filechooser", "a", encoding="utf-8") as log:
                    log.write(f"{method} {title} status={status} app={app_id}\n")
                bus.send(
                    Message(
                        message_type=MessageType.SIGNAL,
                        destination=message.sender,
                        path=request_path,
                        interface="org.freedesktop.portal.Request",
                        member="Response",
                        signature="ua{sv}",
                        body=[status, {"uris": Variant("as", uris)}],
                    )
                )

            asyncio.create_task(send_response())
            return True
        if (
            message.path.startswith("/org/freedesktop/portal/desktop/request/")
            and message.interface == "org.freedesktop.portal.Request"
            and message.member == "Close"
        ):
            bus.send(Message.new_method_return(message, "", []))
            return True
        return False

    bus.add_message_handler(handle_file_chooser)
    Path(log_path + ".ready").touch()
    await bus.wait_for_disconnect()


asyncio.run(main())
