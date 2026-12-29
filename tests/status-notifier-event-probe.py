import asyncio
import sys

from dbus_next import Message, MessageType, Variant
from dbus_next.aio import MessageBus


async def main():
    if len(sys.argv) not in (2, 3):
        raise SystemExit("usage: status-notifier-event-probe.py ITEM_NAME [Event|EventGroup]")
    member = sys.argv[2] if len(sys.argv) == 3 else "Event"
    if member == "Event":
        signature = "isvu"
        body = [1, "clicked", Variant("s", "quit"), 0]
    elif member == "EventGroup":
        signature = "a(isvu)"
        body = [[[1, "clicked", Variant("s", "quit"), 0]]]
    else:
        raise SystemExit(f"unsupported DBusMenu member: {member}")
    bus = await MessageBus().connect()
    reply = await bus.call(
        Message(
            destination=sys.argv[1],
            path="/com/canonical/dbusmenu",
            interface="com.canonical.dbusmenu",
            member=member,
            signature=signature,
            body=body,
        )
    )
    if reply.message_type != MessageType.METHOD_RETURN:
        raise RuntimeError(
            f"DBusMenu.{member} failed: "
            f"type={reply.message_type.name} error={reply.error_name} body={reply.body}"
        )
    print(f"delivered DBusMenu.{member} to {sys.argv[1]}")
    bus.disconnect()


asyncio.run(main())
