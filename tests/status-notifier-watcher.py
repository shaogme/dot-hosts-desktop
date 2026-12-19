import asyncio
import os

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
    with open("watcher.ready", "w", encoding="utf-8") as stream:
        stream.write("ready\n")
    await asyncio.Event().wait()


asyncio.run(main())
