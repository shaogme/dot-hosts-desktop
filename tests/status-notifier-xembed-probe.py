import time

from Xlib import X, Xatom, display, protocol


dpy = display.Display()
screen = dpy.screen()
root = screen.root
icon = root.create_window(
    10,
    10,
    32,
    32,
    0,
    screen.root_depth,
    X.InputOutput,
    X.CopyFromParent,
    background_pixel=screen.white_pixel,
)
icon.set_wm_class("status-notifier-xembed-probe", "status-notifier-xembed-probe")
icon.change_property(
    dpy.intern_atom("_NET_WM_ICON"),
    Xatom.CARDINAL,
    32,
    [1, 1, 0xFFFF0000],
)
icon.map()
dpy.sync()

screen_number = dpy.get_default_screen()
selection = dpy.intern_atom(f"_NET_SYSTEM_TRAY_S{screen_number}")
manager_id = dpy.get_selection_owner(selection)
if not manager_id:
    raise RuntimeError("X11 tray manager did not claim the screen selection")
manager = dpy.create_resource_object("window", manager_id)
request = protocol.event.ClientMessage(
    window=manager.id,
    client_type=dpy.intern_atom("_NET_SYSTEM_TRAY_OPCODE"),
    data=(32, [X.CurrentTime, 0, icon.id, 0, 0]),
)
manager.send_event(request, event_mask=0)
dpy.flush()
time.sleep(2)
dpy.close()
