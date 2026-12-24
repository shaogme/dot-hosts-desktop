import asyncio
import sys

from dbus_next import Message, MessageType
from dbus_next.aio import MessageBus


async def main():
    bus = await MessageBus().connect()
    try:
        reply = await bus.call(
            Message(
                destination="org.freedesktop.DBus",
                path="/org/freedesktop/DBus",
                interface="org.freedesktop.DBus",
                member="StartServiceByName",
                signature="su",
                body=[sys.argv[1], 0],
            )
        )
        if (
            reply.message_type != MessageType.ERROR
            or reply.error_name != "org.freedesktop.DBus.Error.AccessDenied"
        ):
            raise RuntimeError(f"talk permission unexpectedly activated a service: {reply}")
    finally:
        bus.disconnect()


asyncio.run(main())
