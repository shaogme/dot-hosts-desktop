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

request = protocol.event.ClientMessage(
    window=root,
    client_type=dpy.intern_atom("_NET_SYSTEM_TRAY_OPCODE"),
    data=(32, [X.CurrentTime, 0, icon.id, 0, 0]),
)
root.send_event(request, event_mask=X.StructureNotifyMask)
dpy.flush()
time.sleep(2)
dpy.close()
