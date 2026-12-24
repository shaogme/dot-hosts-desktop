import asyncio
import os
from pathlib import Path
import stat
import subprocess
import sys
from urllib.parse import quote

from dbus_next import Message, MessageType, Variant
from dbus_next.aio import MessageBus
from dbus_next.errors import DBusError
from dbus_next.service import ServiceInterface, method


target_app, log_path = sys.argv[1:]
runtime = os.environ["XDG_RUNTIME_DIR"]
document_path = Path(runtime) / "doc" / "xdg-open-test" / "received.txt"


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
            and message.member == "OpenFile"
        ):
            request_path = "/org/freedesktop/portal/desktop/request/filechooser"
            bus.send(Message.new_method_return(message, "o", [request_path]))
            uri = "file://" + quote(str(document_path), safe="/")

            def send_response():
                bus.send(
                    Message(
                        message_type=MessageType.SIGNAL,
                        destination=message.sender,
                        path=request_path,
                        interface="org.freedesktop.portal.Request",
                        member="Response",
                        signature="ua{sv}",
                        body=[0, {"uris": Variant("as", [uri])}],
                    )
                )

            asyncio.get_running_loop().call_later(0.1, send_response)
            return True
        if (
            message.path == "/org/freedesktop/portal/desktop/request/filechooser"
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
