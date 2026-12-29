import asyncio
import os
import re
from pathlib import Path
import sys
from urllib.parse import unquote, urlparse

from dbus_next import Message, MessageType, Variant
from dbus_next.aio import MessageBus


def caller_path(uri):
    parsed = urlparse(uri)
    if parsed.scheme != "file" or parsed.netloc not in {"", "localhost"}:
        raise RuntimeError(f"FileChooser returned a non-local file URI: {uri}")
    return Path(unquote(parsed.path))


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
    response_waiters = {}
    early_responses = {}

    def receive_response(message):
        if (
            message.message_type == MessageType.SIGNAL
            and message.interface == "org.freedesktop.portal.Request"
            and message.member == "Response"
        ):
            waiter = response_waiters.get(message.path)
            if waiter is None:
                early_responses[message.path] = message.body
            elif not waiter.done():
                waiter.set_result(message.body)
        return False

    bus.add_message_handler(receive_response)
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
            response_waiters[request_path] = response
            if request_path in early_responses:
                response.set_result(early_responses.pop(request_path))
            try:
                result = await asyncio.wait_for(response, timeout=10)
            finally:
                response_waiters.pop(request_path, None)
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
        if probe == "namespace-contract":
            status, results = await request("OpenFile", "coding-grant", {})
            paths = [caller_path(uri) for uri in results.get("uris", Variant("as", [])).value]
            if status != 0 or [str(path) for path in paths] != ["/grants/coding/a"]:
                raise RuntimeError(f"coding grant returned the wrong caller path: {paths}")
            if paths[0].read_text(encoding="utf-8").rstrip("\n") != "coding fixture":
                raise RuntimeError("coding grant URI could not be opened in the caller namespace")

            status, results = await request(
                "OpenFile", "coding-directory", {"directory": Variant("b", True)}
            )
            paths = [caller_path(uri) for uri in results.get("uris", Variant("as", [])).value]
            if status != 0 or [str(path) for path in paths] != ["/grants/coding"]:
                raise RuntimeError(f"coding directory returned the wrong caller path: {paths}")
            if not paths[0].is_dir() or (paths[0] / "a").read_text(encoding="utf-8").strip() != "coding fixture":
                raise RuntimeError("coding directory URI could not be opened in the caller namespace")

            status, results = await request("OpenFile", "home-target", {})
            paths = [caller_path(uri) for uri in results.get("uris", Variant("as", [])).value]
            expected_home_target = "/home/app/Chooser target/readme.txt"
            if status != 0 or [str(path) for path in paths] != [expected_home_target]:
                raise RuntimeError(f"HOME target grant returned the wrong caller path: {paths}")
            if paths[0].read_text(encoding="utf-8").strip() != "home target fixture":
                raise RuntimeError("HOME target grant URI could not be opened in the caller namespace")

            status, results = await request("OpenFile", "coding-multiple", {"multiple": Variant("b", True)})
            paths = [caller_path(uri) for uri in results.get("uris", Variant("as", [])).value]
            if status != 0 or [str(path) for path in paths] != [
                "/grants/coding/a",
                expected_home_target,
            ]:
                raise RuntimeError(f"multiple selection changed caller path order: {paths}")
            if [path.read_text(encoding="utf-8").strip() for path in paths] != [
                "coding fixture",
                "home target fixture",
            ]:
                raise RuntimeError("multiple grant URIs could not be opened in the caller namespace")

            status, results = await request("SaveFile", "home-target-save", {})
            paths = [caller_path(uri) for uri in results.get("uris", Variant("as", [])).value]
            expected_save_path = "/home/app/Chooser target/saved.txt"
            if status != 0 or [str(path) for path in paths] != [expected_save_path]:
                raise RuntimeError(f"SaveFile returned the wrong caller path: {paths}")
            paths[0].write_text("saved through HOME target grant", encoding="utf-8")
            if paths[0].read_text(encoding="utf-8") != "saved through HOME target grant":
                raise RuntimeError("SaveFile caller path could not be written in the caller namespace")
            print("Managed FileChooser returned usable caller namespace paths")
            return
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
        selected = caller_path(results["uris"].value[0])
        if selected.read_text(encoding="utf-8").rstrip("\n") != "private app file":
            raise RuntimeError("selected document contents do not match")

        status, results = await request(
            "OpenFile", "multiple", {"multiple": Variant("b", True)}
        )
        multiple_paths = [caller_path(uri) for uri in results["uris"].value]
        if status != 0 or [str(path) for path in multiple_paths] != [
            "/home/app/portal-source",
            "/grants/input",
        ]:
            raise RuntimeError("multiple FileChooser selection failed")
        if [path.read_text(encoding="utf-8").strip() for path in multiple_paths] != [
            "private app file",
            "chooser grant file",
        ]:
            raise RuntimeError("multiple FileChooser URIs could not be opened in the caller namespace")

        status, results = await request(
            "OpenFile", "directory", {"directory": Variant("b", True)}
        )
        if status != 0 or len(results["uris"].value) != 1:
            raise RuntimeError("directory FileChooser selection failed")
        directory = caller_path(results["uris"].value[0])
        if not directory.is_dir():
            raise RuntimeError("directory chooser result was not a directory")

        status, results = await request("SaveFile", "save", {})
        if status != 0 or len(results["uris"].value) != 1:
            raise RuntimeError("SaveFile selection failed")
        save_path = caller_path(results["uris"].value[0])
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
            selected = caller_path(results["uris"].value[0])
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
