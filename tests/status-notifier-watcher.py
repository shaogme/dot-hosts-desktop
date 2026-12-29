import asyncio
import os

from dbus_next import Message, MessageType
from dbus_next.aio import MessageBus
from dbus_next.service import ServiceInterface, method


class StatusNotifierWatcher(ServiceInterface):
    def __init__(self):
        super().__init__("org.kde.StatusNotifierWatcher")

    @method()
    def RegisterStatusNotifierItem(self, service: "s") -> "":
        with open("watcher.registered", "a", encoding="utf-8") as stream:
            stream.write(service + "\n")


async def main():
    bus = await MessageBus().connect()
    await bus.request_name("org.kde.StatusNotifierWatcher")
    bus.export("/StatusNotifierWatcher", StatusNotifierWatcher())
    reply = await bus.call(
        Message(
            destination="org.freedesktop.DBus",
            path="/org/freedesktop/DBus",
            interface="org.freedesktop.DBus",
            member="AddMatch",
            signature="s",
            body=["type='signal',interface='com.canonical.dbusmenu',member='LayoutUpdated'"],
        )
    )
    if reply.message_type != MessageType.METHOD_RETURN:
        raise RuntimeError(f"D-Bus match registration failed: {reply}")

    def record_message(message):
        if (
            message.message_type == MessageType.SIGNAL
            and message.interface == "com.canonical.dbusmenu"
            and message.member == "LayoutUpdated"
        ):
            with open("watcher.layout-updated", "a", encoding="utf-8") as stream:
                stream.write(f"{message.sender} {message.path} {message.interface} {message.member}\n")
            return True
        return False

    bus.add_message_handler(record_message)
    with open("watcher.ready", "w", encoding="utf-8") as stream:
        stream.write("ready\n")
    await asyncio.Event().wait()


asyncio.run(main())
