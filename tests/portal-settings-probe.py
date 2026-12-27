import asyncio

from dbus_next import Message, MessageType
from dbus_next.aio import MessageBus


PORTAL_NAME = "org.freedesktop.portal.Desktop"
PORTAL_PATH = "/org/freedesktop/portal/desktop"
SETTINGS_INTERFACE = "org.freedesktop.portal.Settings"


async def start_service(bus, service_name):
    return await bus.call(
        Message(
            destination="org.freedesktop.DBus",
            path="/org/freedesktop/DBus",
            interface="org.freedesktop.DBus",
            member="StartServiceByName",
            signature="su",
            body=[service_name, 0],
        )
    )


async def main():
    bus = await MessageBus().connect()
    setting_changed = asyncio.get_running_loop().create_future()

    def receive(message):
        if (
            message.message_type == MessageType.SIGNAL
            and message.path == PORTAL_PATH
            and message.interface == SETTINGS_INTERFACE
            and message.member == "SettingChanged"
        ):
            if not setting_changed.done():
                setting_changed.set_result(message)
        return False

    bus.add_message_handler(receive)
    try:
        match_reply = await bus.call(
            Message(
                destination="org.freedesktop.DBus",
                path="/org/freedesktop/DBus",
                interface="org.freedesktop.DBus",
                member="AddMatch",
                signature="s",
                body=[
                    "type='signal',path='/org/freedesktop/portal/desktop',"
                    "interface='org.freedesktop.portal.Settings',member='SettingChanged'"
                ],
            )
        )
        if match_reply.message_type != MessageType.METHOD_RETURN:
            raise RuntimeError(f"could not subscribe to SettingChanged: {match_reply}")

        activation = await start_service(bus, PORTAL_NAME)
        if activation.message_type != MessageType.METHOD_RETURN or activation.body not in ([1], [2]):
            raise RuntimeError(f"Portal service activation failed: {activation}")

        property_reply = await bus.call(
            Message(
                destination=PORTAL_NAME,
                path=PORTAL_PATH,
                interface="org.freedesktop.DBus.Properties",
                member="Get",
                signature="ss",
                body=[SETTINGS_INTERFACE, "version"],
            )
        )
        if property_reply.message_type != MessageType.METHOD_RETURN:
            raise RuntimeError(f"Settings Properties.Get failed: {property_reply}")
        if property_reply.body[0].value != 2:
            raise RuntimeError("Settings portal version did not match")

        for member in ("Read", "ReadOne"):
            read_reply = await bus.call(
                Message(
                    destination=PORTAL_NAME,
                    path=PORTAL_PATH,
                    interface=SETTINGS_INTERFACE,
                    member=member,
                    signature="ss",
                    body=["org.freedesktop.appearance", "color-scheme"],
                )
            )
            if read_reply.message_type != MessageType.METHOD_RETURN or read_reply.body[0].value != 1:
                raise RuntimeError(f"Settings.{member} did not return the dark scheme: {read_reply}")

        read_all_reply = await bus.call(
            Message(
                destination=PORTAL_NAME,
                path=PORTAL_PATH,
                interface=SETTINGS_INTERFACE,
                member="ReadAll",
                signature="as",
                body=[["org.freedesktop.appearance"]],
            )
        )
        if read_all_reply.message_type != MessageType.METHOD_RETURN:
            raise RuntimeError(f"Settings.ReadAll failed: {read_all_reply}")
        color_scheme = read_all_reply.body[0]["org.freedesktop.appearance"]["color-scheme"]
        if color_scheme.value != 1:
            raise RuntimeError("Settings.ReadAll returned the wrong color scheme")

        changed = await asyncio.wait_for(setting_changed, timeout=3)
        if changed.body[0:2] != ["org.freedesktop.appearance", "color-scheme"]:
            raise RuntimeError(f"SettingChanged used the wrong key: {changed.body}")
        if changed.body[2].value != 2:
            raise RuntimeError("SettingChanged did not carry the light scheme")

        denied_service = await start_service(bus, "org.example.NotAllowed")
        if (
            denied_service.message_type != MessageType.ERROR
            or denied_service.error_name != "org.freedesktop.DBus.Error.AccessDenied"
        ):
            raise RuntimeError(f"unlisted service activation was not denied: {denied_service}")

        denied_method = await bus.call(
            Message(
                destination=PORTAL_NAME,
                path=PORTAL_PATH,
                interface="org.freedesktop.portal.FileChooser",
                member="OpenFile",
                signature="ssa{sv}",
                body=["", "Settings-only probe", {}],
            )
        )
        if (
            denied_method.message_type != MessageType.ERROR
            or denied_method.error_name != "org.freedesktop.DBus.Error.AccessDenied"
        ):
            raise RuntimeError(f"activation permission allowed an unrelated method: {denied_method}")
    finally:
        bus.disconnect()


asyncio.run(main())
