import asyncio
from pathlib import Path
from urllib.parse import unquote, urlparse

from dbus_next import Message, MessageType
from dbus_next.aio import MessageBus


async def main():
    bus = await MessageBus().connect()
    try:
        version = await bus.call(
            Message(
                destination="org.freedesktop.portal.Desktop",
                path="/org/freedesktop/portal/desktop",
                interface="org.freedesktop.DBus.Properties",
                member="Get",
                signature="ss",
                body=["org.freedesktop.portal.FileChooser", "version"],
            )
        )
        if version.message_type != MessageType.METHOD_RETURN or version.body[0].value != 1:
            raise RuntimeError(f"FileChooser Properties.Get failed: {version}")
        reply = await bus.call(
            Message(
                destination="org.freedesktop.portal.Desktop",
                path="/org/freedesktop/portal/desktop",
                interface="org.freedesktop.portal.FileChooser",
                member="OpenFile",
                signature="ssa{sv}",
                body=["", "AppsVM file chooser", {}],
            )
        )
        if reply.message_type != MessageType.METHOD_RETURN:
            raise RuntimeError(f"FileChooser.OpenFile failed: {reply.error_name}")
        request_path = reply.body[0]
        loop = asyncio.get_running_loop()
        response = loop.create_future()

        def receive(message):
            if (
                message.message_type == MessageType.SIGNAL
                and message.path == request_path
                and message.interface == "org.freedesktop.portal.Request"
                and message.member == "Response"
            ):
                response.set_result(message.body)
            return False

        bus.add_message_handler(receive)
        status, results = await asyncio.wait_for(response, timeout=5)
        if status != 0 or len(results["uris"].value) != 1:
            raise RuntimeError("FileChooser did not return one selected document")
        selected = Path(unquote(urlparse(results["uris"].value[0]).path))
        if selected.read_text(encoding="utf-8").rstrip("\n") != "private app file":
            raise RuntimeError("selected document contents do not match")
        try:
            Path("/run/user/1234/doc/unselected/secret.txt").read_text(encoding="utf-8")
        except PermissionError:
            pass
        else:
            raise RuntimeError("unselected document was readable")
        if Path("/home/alice/Downloads/marker").exists():
            raise RuntimeError("host HOME is mounted in the application")
        print("Selected portal document: private app file")
    finally:
        bus.disconnect()


asyncio.run(main())
