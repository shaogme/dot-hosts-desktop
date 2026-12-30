"""Exercise filtered calls on disposable buses with observable, activatable owners."""

import asyncio
import json
import os
import select
import subprocess
import sys
import tempfile
from contextlib import ExitStack
from pathlib import Path

from dbus_next import Message, MessageType
from dbus_next.aio import MessageBus

DBUS = "org.freedesktop.DBus"
DENIED = DBUS + ".Error.AccessDenied"
TEST = "org.example.Activation"


async def serve(name):
    bus = await MessageBus(
        bus_address=os.environ["DBUS_STARTER_ADDRESS"], negotiate_unix_fd=True
    ).connect()

    def reply(message):
        if message.message_type == MessageType.METHOD_CALL:
            if message.member == "Launch":
                pid = 4242
                for fd in message.unix_fds:
                    os.close(fd)

                async def process_exited():
                    await asyncio.sleep(0.1)
                    await bus.send(
                        Message.new_signal(
                            "/com/steampowered/PressureVessel/Launcher1",
                            "com.steampowered.PressureVessel.Launcher1",
                            "ProcessExited",
                            "uu",
                            [pid, 0],
                        )
                    )

                asyncio.create_task(process_exited())
                return Message.new_method_return(message, "u", [pid])
            if message.member == "Terminate":
                return Message.new_method_return(message)
            return Message.new_method_return(message, "s", [name])

    bus.add_message_handler(reply)
    await bus.request_name(name)
    try:
        await bus.wait_for_disconnect()
    except EOFError:
        pass  # Private daemon stopped during cleanup.


async def call(bus, name, member, path="/test", interface=TEST, signature="", body=None, deny=False):
    reply = await asyncio.wait_for(
        bus.call(
            Message(
                destination=name,
                path=path,
                interface=interface,
                member=member,
                signature=signature,
                body=body or [],
            )
        ),
        5,
    )
    if deny:
        assert reply.error_name == DENIED, (name, member, reply.error_name, reply.body)
    else:
        assert reply.message_type == MessageType.METHOD_RETURN, (name, member, reply.body)
    return reply.body


async def driver(bus, member, signature="", body=None, deny=False):
    return await call(bus, DBUS, member, "/org/freedesktop/DBus", DBUS, signature, body, deny)


async def start(bus, name, deny=False):
    result = await driver(bus, "StartServiceByName", "su", [name, 0], deny)
    if not deny:
        assert result == [1], (name, result)


def launch(stack, argv, **kwargs):
    process = stack.enter_context(subprocess.Popen(argv, **kwargs))
    stack.callback(process.terminate)
    return process


def daemon(stack, directory, binary, names):
    directory.mkdir()
    for name in names:
        (directory / f"{name}.service").write_text(
            f"[D-BUS Service]\nName={name}\n"
            f"Exec={sys.executable} {Path(__file__).resolve()} serve {name} {directory}/starts\n"
        )
    config = directory / "bus.conf"
    config.write_text(f"""<busconfig>
        <type>session</type><listen>unix:path={directory}/bus</listen>
        <servicedir>{directory}</servicedir><auth>EXTERNAL</auth>
        <policy context="default">
          <allow send_destination="*"/><allow receive_sender="*"/><allow own="*"/>
        </policy></busconfig>""")
    process = launch(
        stack,
        [binary, "--nofork", "--print-address=1", f"--config-file={config}"],
        stdout=subprocess.PIPE,
        text=True,
    )
    assert select.select([process.stdout], [], [], 5)[0]
    return process.stdout.readline().strip().split(",")[0]


def exact(name):
    return {"kind": "exact", "base": name}


def policy(name, *, calls=False, start=False, listing=False, see=False, backend="session"):
    rule = dict(exact(name), backend=backend)
    return {
        "activation": {"start": [rule] if start else [], "list": [rule] if listing else []},
        "client_calls": [
            {
                "name": exact(name),
                "member": "Identify",
                "interface": TEST,
                "path": {"kind": "exact", "value": "/test"},
            }
        ]
        if calls
        else [],
        "see": [exact(name)] if see else [],
    }


def run_proxy(stack, directory, binary, addresses, policies, routed):
    proxies = []
    for label, rules in policies.items():
        routes = []
        if label in ("wrong", "right"):
            routes.append({"name": exact(routed), "backend": "other"})
        if label == "peer_cross_backend":
            routes.append({
                "name": {
                    "kind": "namespace",
                    "base": "com.steampowered.PressureVessel.LaunchAlongsideSteam",
                },
                "backend": "other",
            })
        proxies.append(
            {
                "name": label,
                "mode": "filter",
                "auth_identity": "proxy",
                "listener": {"kind": "path", "path": str(directory / label)},
                "default_backend": "session",
                "policy": rules,
                "routes": routes,
            }
        )
    config = directory / "proxy.json"
    command = [binary, f"--config={config}"]
    data = {
        "version": 1,
        "limits": {"max_connections": len(proxies) * 2},
        "proxies": proxies,
        "backends": [{"name": k, "address": v} for k, v in addresses.items()],
    }
    config.write_text(json.dumps(data))
    read, write = os.pipe()
    stack.callback(os.close, read)
    with os.fdopen(write, "wb"):
        launch(stack, command + [f"--fd={write}"], pass_fds=[write])
    assert select.select([read], [], [], 10)[0] and os.read(read, 1)
    # Use a fresh path so a bind conflict cannot masquerade as a schema rejection.
    data["proxies"] = [
        dict(
            proxies[0],
            listener={"kind": "path", "path": str(directory / "old")},
            policy={"start_services": []},
        )
    ]
    config.write_text(json.dumps(data))
    old = subprocess.run(command, check=False, capture_output=True, timeout=5)
    assert old.returncode != 0 and b"start_services" in old.stderr, old.stderr


async def steam_round_trip(service, client, host, other_client, launcher):
    # SteamRT3 runs both peers behind one listener. The activation mock below
    # lives on the host bus and cannot exercise the service side of the proxy.
    path = "/com/steampowered/PressureVessel/Launcher1"
    interface = "com.steampowered.PressureVessel.Launcher1"
    instance = launcher + ".Instance79"
    assert await driver(service, "RequestName", "su", [instance, 0]) == [1]
    owner, = await driver(client, "GetNameOwner", "s", [instance])
    other_owner, = await driver(other_client, "GetNameOwner", "s", [instance])
    real_owner, = await driver(host, "GetNameOwner", "s", [instance])
    exited = asyncio.Queue()
    caller = None
    target_disconnected = False

    def handle(message):
        nonlocal caller
        if message.message_type == MessageType.METHOD_CALL and message.interface == interface:
            if message.member == "Launch":
                caller = message.sender
                return Message.new_method_return(message, "u", [4242])
            if message.member == "SendSignal":
                return Message.new_method_return(message)

    def receive(message):
        if message.message_type == MessageType.SIGNAL and message.member == "ProcessExited":
            exited.put_nowait(message)

    service.add_message_handler(handle)
    client.add_message_handler(receive)
    try:
        launch = ("Launch", path, interface, "ayaaya{uh}a{ss}ua{sv}",
                  [b"/\0", [b"true\0"], {}, {}, 0, {}])
        await call(host, real_owner, *launch, deny=True)
        await call(other_client, other_owner, *launch, deny=True)
        await call(client, owner, "Terminate", path, interface, deny=True)
        await call(client, owner, "Launch", path + "/wrong", interface, launch[3], launch[4], deny=True)
        await call(client, owner, "Launch", path, interface, "u", [4242], deny=True)
        await call(client, owner, "SendSignal", path, interface, "u", [4242], deny=True)
        assert await call(client, owner, *launch) == [4242]
        assert caller
        await call(client, owner, "SendSignal", path, interface, "uub", [4242, 15, False])
        await service.send(Message(
            message_type=MessageType.SIGNAL, destination=caller, path=path,
            interface=interface, member="ProcessExited", signature="u", body=[4242],
        ))
        try:
            await asyncio.wait_for(exited.get(), 0.2)
            raise AssertionError("peer signal with the wrong signature was delivered")
        except asyncio.TimeoutError:
            pass
        await service.send(Message(
            message_type=MessageType.SIGNAL, destination=caller, path=path,
            interface=interface, member="ProcessExited", signature="uu", body=[4242, 42 << 8],
        ))
        signal = await asyncio.wait_for(exited.get(), 5)
        assert (signal.sender, signal.body, signal.path, signal.signature) == (
            owner, [4242, 42 << 8], path, "uu"
        )

        assert await driver(service, "ReleaseName", "s", [instance]) == [1]
        assert await driver(host, "RequestName", "su", [instance, 0]) == [1]
        await call(client, instance, *launch, deny=True)

        exit_name = launcher + ".Instance80"
        assert await driver(service, "RequestName", "su", [exit_name, 0]) == [1]
        exit_owner, = await driver(client, "GetNameOwner", "s", [exit_name])
        assert await call(client, exit_owner, *launch) == [4242]
        service.disconnect()
        target_disconnected = True
        closed = await asyncio.wait_for(
            client.call(Message(
                destination=exit_owner,
                path=path,
                interface=interface,
                member="Launch",
                signature=launch[3],
                body=launch[4],
            )),
            5,
        )
        assert closed.message_type == MessageType.ERROR, closed
    finally:
        client.remove_message_handler(receive)
        service.remove_message_handler(handle)
        if not target_disconnected:
            await driver(service, "ReleaseName", "s", [instance])


async def cross_backend_peer_isolation(client, target_address, launcher):
    # This owner lives directly on a second backend. It can be routed to, but
    # it never completed Hello through this listener and therefore is not a
    # peer registered by the proxy.
    target = await asyncio.wait_for(MessageBus(bus_address=target_address).connect(), 5)
    instance = launcher + ".CrossBackend"
    path = "/com/steampowered/PressureVessel/Launcher1"
    interface = "com.steampowered.PressureVessel.Launcher1"
    try:
        assert await driver(target, "RequestName", "su", [instance, 0]) == [1]
        owner, = await driver(client, "GetNameOwner", "s", [instance])
        await call(
            client,
            owner,
            "Launch",
            path,
            interface,
            "ayaaya{uh}a{ss}ua{sv}",
            [b"/\0", [b"true\0"], {}, {}, 0, {}],
            deny=True,
        )
    finally:
        target.disconnect()


async def exercise(stack, directory, binary, dbus, policies):
    ordinary, explicit, implicit, listed, visible, routed = [
        TEST + "." + suffix for suffix in ("Calls", "Start", "Both", "List", "See", "Routed")
    ]
    policies.update(
        {
            "other_steam": policies["steam"],
            "peer_cross_backend": policies["steam"],
            "client_calls": policy(ordinary, calls=True),
            "start": policy(explicit, start=True),
            "both": policy(implicit, start=True, calls=True),
            "list": policy(listed, listing=True),
            "see": policy(visible, see=True),
            "wrong": policy(routed, start=True, listing=True),
            "right": policy(routed, start=True, listing=True, backend="other"),
        }
    )
    services = [
        (
            "firefox",
            "org.freedesktop.Notifications",
            "Notify",
            "/org/freedesktop/Notifications",
            "org.freedesktop.Notifications",
        ),
        (
            "input",
            "org.fcitx.Fcitx5",
            "CreateInputContext",
            "/org/freedesktop/portal/inputmethod",
            "org.fcitx.Fcitx.InputMethod1",
        ),
        (
            "input",
            "org.freedesktop.IBus",
            "CreateInputContext",
            "/org/freedesktop/IBus",
            "org.freedesktop.IBus",
        ),
        ("steam", "org.a11y.Bus", "GetAddress", "/org/a11y/bus", "org.a11y.Bus"),
        ("steam", "com.steampowered.PressureVessel.LaunchAlongsideSteam", "Identify", "/test", TEST),
    ]
    families = ["org.mozilla.firefox", "org.mozilla.firefox_dev"]
    names = [ordinary, explicit, implicit, listed, visible] + [s[1] for s in services]
    names += [base + suffix for base in families for suffix in ("", ".Profile", "Extra")]
    addresses = {
        "session": daemon(stack, directory / "main", dbus, names),
        "other": daemon(stack, directory / "second", dbus, [routed]),
    }

    async def connect(address):
        bus = await asyncio.wait_for(MessageBus(bus_address=address).connect(), 5)
        stack.callback(bus.disconnect)
        return bus

    host = await connect(addresses["session"])
    other = await connect(addresses["other"])
    assert set(names) <= set((await driver(host, "ListActivatableNames"))[0])
    assert routed in (await driver(other, "ListActivatableNames"))[0]

    async def check(name, count):
        remote = name == routed
        owner = await driver(other if remote else host, "NameHasOwner", "s", [name])
        log = directory / ("second" if remote else "main") / "starts"
        starts = log.read_text().splitlines() if log.exists() else []
        assert owner == [bool(count)] and starts.count(name) == count, (name, owner, starts)

    for name in names + [routed]:
        await check(name, 0)
    run_proxy(stack, directory, binary, addresses, policies, routed)
    clients = {}
    for label in policies:
        client = clients[label] = await connect(f"unix:path={directory / label}")
        expected = {
            "list": [listed],
            "right": [routed],
            "steam": ["com.steampowered.PressureVessel.LaunchAlongsideSteam"],
            "other_steam": ["com.steampowered.PressureVessel.LaunchAlongsideSteam"],
            "peer_cross_backend": ["com.steampowered.PressureVessel.LaunchAlongsideSteam"],
        }.get(label, [])
        result = await driver(client, "ListActivatableNames")
        assert result == [expected], (label, result)

    # Steam Runtime Tools discovers and addresses the launcher service through
    # org.freedesktop.DBus before calling it. Exercise those exact management
    # calls through the same filtered proxy used by Steam.
    launcher = "com.steampowered.PressureVessel.LaunchAlongsideSteam"
    await steam_round_trip(
        await connect(f"unix:path={directory / 'steam'}"),
        await connect(f"unix:path={directory / 'steam'}"),
        host,
        clients["other_steam"], launcher,
    )
    await cross_backend_peer_isolation(
        clients["peer_cross_backend"], addresses["other"], launcher
    )
    assert await driver(clients["steam"], "RequestName", "su", [launcher, 0]) == [1]
    launch_client = os.environ.get("SRT_LAUNCH_CLIENT")
    if launch_client:
        environment = os.environ.copy()
        environment["DBUS_SESSION_BUS_ADDRESS"] = f"unix:path={directory / 'steam'}"
        result = subprocess.run(
            [launch_client, "--list"],
            check=False,
            capture_output=True,
            text=True,
            env=environment,
            timeout=10,
        )
        assert result.returncode == 0, result.stderr
        assert f"--bus-name={launcher}" in result.stdout, result.stdout
    owner = (await driver(clients["steam"], "GetNameOwner", "s", [launcher]))[0]
    assert owner.startswith(":"), owner
    pid = (await driver(clients["steam"], "GetConnectionUnixProcessID", "s", [owner]))[0]
    assert pid > 0, pid
    if launch_client:
        environment = os.environ.copy()
        environment["DBUS_SESSION_BUS_ADDRESS"] = f"unix:path={directory / 'steam'}"
        environment["G_MESSAGES_DEBUG"] = "all"
        try:
            result = subprocess.run(
                [launch_client, "--alongside-steam", "--", "/bin/true"],
                check=False,
                capture_output=True,
                text=True,
                env=environment,
                timeout=10,
            )
        except subprocess.TimeoutExpired as error:
            raise AssertionError(
                f"steam-runtime-launch-client timed out: stdout={error.stdout!r} "
                f"stderr={error.stderr!r}"
            ) from error
        assert result.returncode == 0, result.stderr
    owner = (await driver(clients["steam"], "GetNameOwner", "s", [launcher]))[0]
    assert owner.startswith(":"), owner
    pid = (await driver(clients["steam"], "GetConnectionUnixProcessID", "s", [owner]))[0]
    assert pid > 0, pid
    assert await driver(clients["steam"], "ReleaseName", "s", [launcher]) == [1]
    await start(clients["steam"], launcher)
    await call(clients["steam"], launcher, "Identify", deny=True)
    await check(launcher, 1)

    a11y = "org.a11y.Bus"
    await start(clients["steam"], a11y)
    await check(a11y, 1)
    assert await call(clients["steam"], a11y, "GetAddress", "/org/a11y/bus", "org.a11y.Bus") == [a11y]

    async def ordinary_only(client, name, *method):
        await call(client, name, *method, deny=True)
        await check(name, 0)
        await start(host, name)
        await check(name, 1)
        assert await call(client, name, *method) == [name]
        await start(client, name, deny=True)
        print(name, method[0], "cold=AccessDenied warm=success explicit=AccessDenied", flush=True)

    await ordinary_only(clients["client_calls"], ordinary, "Identify")
    await call(clients["start"], explicit, "Identify", deny=True)
    await check(explicit, 0)
    await start(clients["start"], explicit)
    await check(explicit, 1)
    await call(clients["start"], explicit, "Identify", deny=True)
    await call(clients["both"], implicit, "Forbidden", deny=True)
    await check(implicit, 0)
    assert await call(clients["both"], implicit, "Identify") == [implicit]
    await check(implicit, 1)
    await call(clients["both"], implicit, "Forbidden", deny=True)
    for label, name in [("list", listed), ("see", visible), ("wrong", routed)]:
        await start(clients[label], name, deny=True)
        await call(clients[label], name, "Identify", deny=True)
        await check(name, 0)
    await start(clients["right"], routed)
    await check(routed, 1)
    for label, name, *method in services:
        if name in {launcher, a11y}:
            continue
        await ordinary_only(clients[label], name, *method)
    await start(clients["firefox"], families[1], deny=True)
    await check(families[1], 0)
    for label, base in zip(("firefox", "developer"), families):
        await start(clients[label], base + "Extra", deny=True)
        await check(base + "Extra", 0)
        for suffix in ("", ".Profile"):
            await start(clients[label], base + suffix)
            await check(base + suffix, 1)


async def main():
    with ExitStack() as stack:
        path = stack.enter_context(tempfile.TemporaryDirectory(dir="/tmp"))
        await exercise(stack, Path(path), sys.argv[1], sys.argv[2], json.loads(Path(sys.argv[3]).read_text()))


if __name__ == "__main__":
    if sys.argv[1] == "serve":
        with open(sys.argv[3], "a") as log:
            print(sys.argv[2], file=log)
        asyncio.run(serve(sys.argv[2]))
    else:
        asyncio.run(main())
