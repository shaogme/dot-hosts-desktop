import asyncio
import os

from dbus_next import Message, MessageType
from dbus_next.aio import MessageBus


async def main():
    item_name = f"org.kde.StatusNotifierItem-{os.getpid()}-1234"
    bus = await MessageBus().connect()
    await bus.request_name(item_name)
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
    await asyncio.sleep(0.5)
    bus.disconnect()


asyncio.run(main())
