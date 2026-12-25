import asyncio
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import sys
from urllib.parse import quote

from dbus_next import Message, MessageType, Variant
from dbus_next.aio import MessageBus
from dbus_next.errors import DBusError
from dbus_next.service import ServiceInterface, method


target_app, log_path, dispatcher, terminal_command = sys.argv[1:]
runtime = os.environ["XDG_RUNTIME_DIR"]
document_path = Path(runtime) / "doc" / "xdg-open-test" / "received.txt"
request_counter = [0]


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
            bus.send(Message.new_method_return(message, "v", [Variant("u", 1)]))
            return True
        if (
            message.path == "/org/freedesktop/portal/desktop"
            and message.interface == "org.freedesktop.portal.Settings"
            and message.member == "Read"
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
                caller_environment = Path(f"/proc/{caller_pid}/environ").read_bytes().split(b"\0")
                caller_variables = {
                    item.split(b"=", 1)[0].decode(): item.split(b"=", 1)[1].decode()
                    for item in caller_environment
                    if b"=" in item
                }
                app_id = "managed-app-filechooser-" + caller_variables.get("MANAGED_APP_ID", "")
                app_entry = caller_variables.get("MANAGED_APP_ENTRY", "")
                app_id += "-" + app_entry
                session_id = caller_variables.get("MANAGED_APP_SESSION_ID", "")
                with open(log_path + ".filechooser", "a", encoding="utf-8") as log:
                    log.write(f"CALLER pid={caller_pid} session_present={bool(session_id)}\n")
                if re.fullmatch(r"[0-9a-f]{32}", session_id):
                    app_id += "-" + session_id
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
                }.get(title, "/home/app")
                command = [dispatcher, *flags, initial_path, str(output_path), "0", app_id]
                result = subprocess.run(command, env=environment, check=False)
                uris = []
                status = 0 if result.returncode == 0 else 1
                if status == 0:
                    selected_paths = output_path.read_text(encoding="utf-8").splitlines()
                    for index, selected_path in enumerate(selected_paths):
                        selected = Path(selected_path)
                        target_directory = document_path.parent
                        target_directory.mkdir(mode=0o700, parents=True, exist_ok=True)
                        if directory:
                            target = target_directory / f"selected-directory-{current_request}-{index}"
                            shutil.rmtree(target, ignore_errors=True)
                            shutil.copytree(selected, target)
                        else:
                            target = target_directory / f"received-{current_request}-{index}.txt"
                            shutil.copyfile(selected, target)
                        uris.append("file://" + quote(str(target), safe="/"))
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
