import asyncio
import os
import sys
from pathlib import Path

from dbus_next import Message, MessageType
from dbus_next.aio import MessageBus
from dbus_next.service import ServiceInterface, method


class StatusNotifierMenu(ServiceInterface):
    def __init__(self):
        super().__init__("com.canonical.dbusmenu")
        self.event_received = asyncio.Event()

    @method()
    def Event(self, item_id: "i", event_id: "s", data: "v", timestamp: "u") -> "":
        self._record_event(item_id, event_id, data, timestamp)

    @method()
    def EventGroup(self, events: "a(isvu)") -> "":
        for item_id, event_id, data, timestamp in events:
            self._record_event(item_id, event_id, data, timestamp)

    def _record_event(self, item_id, event_id, data, timestamp):
        Path.home().joinpath("status-notifier-menu-event").write_text(
            f"{item_id} {event_id} {data.value} {timestamp}\n",
            encoding="utf-8",
        )
        self.event_received.set()


async def main():
    mode = sys.argv[1] if len(sys.argv) > 1 else None
    bus = await MessageBus().connect()
    if mode is not None and (mode.startswith("event-unique-") or mode == "signal-unique"):
        item_name = bus.unique_name
    else:
        item_name = f"org.kde.StatusNotifierItem-{os.getpid()}-1234"
        await bus.request_name(item_name)
    menu = StatusNotifierMenu()
    bus.export("/com/canonical/dbusmenu", menu)
    reply = await bus.call(
        Message(
            destination="org.kde.StatusNotifierWatcher",
            path="/StatusNotifierWatcher",
            interface="org.kde.StatusNotifierWatcher",
            member="RegisterStatusNotifierItem",
            signature="s",
            body=[item_name],
        )
    )
    if reply.message_type != MessageType.METHOD_RETURN:
        raise RuntimeError(f"StatusNotifier registration failed: {reply}")
    if mode is not None and mode.startswith("event-"):
        await asyncio.wait_for(menu.event_received.wait(), timeout=20)
        await asyncio.sleep(0.2)
    elif mode is not None and mode.startswith("signal-"):
        bus.send(
            Message(
                message_type=MessageType.SIGNAL,
                path="/com/canonical/dbusmenu",
                interface="com.canonical.dbusmenu",
                member="LayoutUpdated",
                signature="ui",
                body=[2, 0],
            )
        )
        await asyncio.sleep(0.5)
    else:
        await asyncio.sleep(0.5)
    bus.disconnect()


asyncio.run(main())
