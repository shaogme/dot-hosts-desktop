{ pkgs }:

pkgs.testers.nixosTest {
  name = "vscode-window-lifecycle";

  nodes.machine = { ... }: {
    imports = [ ../modules/apps ];
    virtualisation.memorySize = 4096;
    virtualisation.cores = 4;

    users.users.alice = {
      isNormalUser = true;
      uid = 1234;
    };

    desktop.apps.vscode.enable = true;
    services.dbus.enable = true;
    environment.systemPackages = with pkgs; [ procps python3 sway ];
  };

  testScript = ''
    import json

    machine.wait_for_unit("multi-user.target")
    machine.succeed("loginctl enable-linger alice; systemctl start user@1234.service")
    machine.succeed("test -x /run/current-system/sw/bin/vscode-gui")
    machine.succeed("grep -Fx 'Exec=vscode-gui %U' /run/current-system/sw/share/applications/vscode.desktop")

    machine.succeed("cat > /tmp/sway.conf <<'EOF'\nxwayland enable\ninput * {\n  xkb_layout us\n}\nEOF")
    machine.succeed("rm -f /run/user/1234/wayland-0 /run/user/1234/wayland-0.lock")
    machine.succeed("su - alice -c 'WAYLAND_DISPLAY=wayland-0 XDG_RUNTIME_DIR=/run/user/1234 SWAY_RUNTIME_DIR=/run/user/1234 WLR_BACKENDS=headless WLR_HEADLESS_OUTPUTS=1 WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman sway --unsupported-gpu --debug -c /tmp/sway.conf >/tmp/sway.log 2>&1 &'")
    try:
        machine.wait_until_succeeds("find /run/user/1234 -maxdepth 1 -type s -name 'wayland-*' -print -quit | grep -q .", timeout=20)
        machine.succeed("find /run/user/1234 -maxdepth 1 -type s -name 'wayland-*' -print -quit > /tmp/wayland-socket; basename $(cat /tmp/wayland-socket) > /tmp/wayland-display; test -s /tmp/wayland-display")
        machine.succeed("socket=$(cat /tmp/wayland-socket); if [ \"$socket\" != /run/user/1234/wayland-0 ]; then ln \"$socket\" /run/user/1234/wayland-0; fi")
    except Exception:
        print(machine.succeed("cat /tmp/sway.log 2>/dev/null || true; ps -u alice -o pid,args"))
        raise
    machine.succeed("find /run/user/1234 -maxdepth 1 -type s -name 'sway-ipc.*.sock' -print -quit > /tmp/sway-socket; test -s /tmp/sway-socket")

    machine.succeed("su - alice -c 'XDG_RUNTIME_DIR=/run/user/1234 WAYLAND_DISPLAY=$(cat /tmp/wayland-display) vscode-gui >/tmp/vscode.log 2>&1 &'")
    renderer_count = "ps -u alice -o args= | awk '/[c]ode.*--type=renderer/ { n++ } END { print n+0 }'"

    # Open a second VS Code window, then close the first by its compositor ID.
    try:
        machine.wait_until_succeeds(f"test $({renderer_count}) -ge 1", timeout=120)
    except Exception:
        print(machine.succeed("cat /tmp/vscode.log /tmp/sway.log 2>/dev/null || true; ps -u alice -o pid,args"))
        raise

    def vscode_window_ids():
        tree = json.loads(machine.succeed("SWAYSOCK=$(cat /tmp/sway-socket) swaymsg -t get_tree"))
        windows = []
        def visit(node):
            props = node.get("window_properties") or {}
            if node.get("pid") and (node.get("app_id") == "code" or props.get("class") == "Code"):
                windows.append(node["id"])
            for key in ("nodes", "floating_nodes"):
                for child in node.get(key, []):
                    visit(child)
        visit(tree)
        return windows

    window_count = "SWAYSOCK=$(cat /tmp/sway-socket) swaymsg -t get_tree | python3 -c 'import json,sys; walk=lambda n: [n]+sum((walk(c) for c in n.get(\"nodes\",[])+n.get(\"floating_nodes\",[])),[]); print(sum(1 for n in walk(json.load(sys.stdin)) if n.get(\"pid\") and (n.get(\"app_id\")==\"code\" or (n.get(\"window_properties\") or {}).get(\"class\")==\"Code\")))'"
    machine.wait_until_succeeds(f"test $({window_count}) -ge 1", timeout=30)
    first_windows = vscode_window_ids()
    assert first_windows
    first_window = first_windows[0]
    machine.succeed("su - alice -c 'XDG_RUNTIME_DIR=/run/user/1234 WAYLAND_DISPLAY=$(cat /tmp/wayland-display) vscode-gui --new-window >/tmp/vscode-second.log 2>&1 &'")
    try:
        machine.wait_until_succeeds(f"test $({window_count}) -ge 2", timeout=60)
        machine.succeed(f"SWAYSOCK=$(cat /tmp/sway-socket) swaymsg '[con_id={first_window}] kill'")

        # The second window must keep its renderer and sandbox alive.
        machine.wait_until_succeeds(f"test $({window_count}) -eq 1", timeout=30)
        machine.succeed(f"sleep 3; test $({renderer_count}) -ge 1")
    except Exception:
        print(machine.succeed("cat /tmp/vscode.log /tmp/vscode-second.log /tmp/sway.log 2>/dev/null || true; ps -u alice -o pid,args"))
        raise
  '';
}
