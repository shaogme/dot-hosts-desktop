import asyncio
import os
import re
from pathlib import Path
import sys
from urllib.parse import unquote, urlparse

from dbus_next import Message, MessageType, Variant
from dbus_next.aio import MessageBus


async def main():
    session_id = os.environ.get("MANAGED_APP_SESSION_ID", "")
    if not re.fullmatch(r"[0-9a-f]{32}", session_id):
        raise RuntimeError("active FileChooser session is missing from the application environment")
    namespace_report = " ".join(
        f"{name}={os.readlink(f'/proc/self/ns/{name}')}"
        for name in ("user", "mnt", "pid", "ipc", "uts", "net")
    )
    Path.home().joinpath("filechooser-app-namespaces").write_text(namespace_report + "\n", encoding="utf-8")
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

        async def request(member, title, options):
            reply = await bus.call(
                Message(
                    destination="org.freedesktop.portal.Desktop",
                    path="/org/freedesktop/portal/desktop",
                    interface="org.freedesktop.portal.FileChooser",
                    member=member,
                    signature="ssa{sv}",
                    body=["", title, options],
                )
            )
            if reply.message_type != MessageType.METHOD_RETURN:
                raise RuntimeError(f"FileChooser.{member} failed: {reply.error_name}")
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
            result = await asyncio.wait_for(response, timeout=10)
            close_reply = await bus.call(
                Message(
                    destination="org.freedesktop.portal.Desktop",
                    path=request_path,
                    interface="org.freedesktop.portal.Request",
                    member="Close",
                )
            )
            if close_reply.message_type != MessageType.METHOD_RETURN:
                raise RuntimeError("Request.Close failed")
            return result

        probe = sys.argv[1] if len(sys.argv) > 1 else "full"
        if probe == "no-log":
            status, results = await request("OpenFile", "keys", {})
            if status != 0 or len(results["uris"].value) != 1:
                raise RuntimeError("no-log chooser request failed")
            return
        if probe in {"latency-under-cap", "latency-at-cap"}:
            status, results = await request("OpenFile", probe, {})
            if status != 0 or len(results["uris"].value) != 1:
                raise RuntimeError(f"{probe} chooser request failed")
            return
        if probe == "concurrent":
            results = await asyncio.gather(
                request("OpenFile", "concurrent-one", {}),
                request("OpenFile", "concurrent-two", {}),
            )
            if any(status != 0 or len(result["uris"].value) != 1 for status, result in results):
                raise RuntimeError("concurrent chooser requests failed")
            return

        status, results = await request("OpenFile", "single", {})
        if status != 0 or len(results["uris"].value) != 1:
            raise RuntimeError("single FileChooser selection failed")
        selected = Path(unquote(urlparse(results["uris"].value[0]).path))
        if selected.read_text(encoding="utf-8").rstrip("\n") != "private app file":
            raise RuntimeError("selected document contents do not match")

        status, results = await request(
            "OpenFile", "multiple", {"multiple": Variant("b", True)}
        )
        if status != 0 or len(results["uris"].value) != 2:
            raise RuntimeError("multiple FileChooser selection failed")

        status, results = await request(
            "OpenFile", "directory", {"directory": Variant("b", True)}
        )
        if status != 0 or len(results["uris"].value) != 1:
            raise RuntimeError("directory FileChooser selection failed")
        directory = Path(unquote(urlparse(results["uris"].value[0]).path))
        if not directory.is_dir():
            raise RuntimeError("directory chooser result was not a directory")

        status, results = await request("SaveFile", "save", {})
        if status != 0 or len(results["uris"].value) != 1:
            raise RuntimeError("SaveFile selection failed")
        save_path = Path(unquote(urlparse(results["uris"].value[0]).path))
        save_path.write_text("saved through portal", encoding="utf-8")

        for member, title, options in [
            ("OpenFile", "outside", {}),
            ("SaveFile", "readonly-save", {}),
            ("OpenFile", "symlink", {}),
            ("OpenFile", "replace-result", {}),
            ("OpenFile", "oversize-result", {}),
            ("OpenFile", "unsafe-result-mode", {}),
            ("OpenFile", "cancel", {}),
        ]:
            status, results = await request(member, title, options)
            if status == 0 or results.get("uris", Variant("as", [])).value:
                raise RuntimeError(f"{title} chooser request should have been cancelled")

        for title, expected_contents in [
            ("keys", "keyboard-target"),
            ("mouse", "mouse-target"),
            ("resize", "private app file"),
        ]:
            status, results = await request("OpenFile", title, {})
            if status != 0 or len(results["uris"].value) != 1:
                raise RuntimeError(f"{title} interactive chooser selection failed")
            selected = Path(unquote(urlparse(results["uris"].value[0]).path))
            actual_contents = selected.read_text(encoding="utf-8").rstrip("\n")
            if actual_contents != expected_contents:
                raise RuntimeError(
                    f"{title} selected the wrong file: path={selected} content={actual_contents!r}"
                )

        for title in ["interrupt", "yazi-cancel"]:
            status, results = await request("OpenFile", title, {})
            if status == 0 or results.get("uris", Variant("as", [])).value:
                raise RuntimeError(f"{title} chooser request should have been cancelled")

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
