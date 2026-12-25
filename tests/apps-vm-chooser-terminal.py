import base64
import json
import os
import pty
import signal
import struct
import sys
import termios
import time
import fcntl


def request_path(arguments):
    if len(arguments) < 2 or not arguments[1].startswith("--managed-filechooser-request="):
        return ""
    token = arguments[1].split("=", 1)[1]
    token += "=" * ((4 - len(token) % 4) % 4)
    return json.loads(base64.urlsafe_b64decode(token))["path"]


def append_report(path, raw_seen, restored, resized, interrupted, status):
    report_path = os.path.join(os.environ.get("HOME", "/tmp"), "apps-vm-terminal-report")
    with open(report_path, "a", encoding="utf-8") as report:
        report.write(
            f"path={path} raw={int(raw_seen)} restored={int(restored)} "
            f"resized={int(resized)} interrupted={int(interrupted)} status={status}\n"
        )


def main():
    command = sys.argv[1:]
    if not command:
        raise SystemExit(2)
    path = request_path(command)
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 80, 0, 0))
    original = termios.tcgetattr(slave)
    pid = os.fork()
    if pid == 0:
        os.close(master)
        os.setsid()
        fcntl.ioctl(slave, termios.TIOCSCTTY, 0)
        for descriptor in (0, 1, 2):
            os.dup2(slave, descriptor)
        if slave > 2:
            os.close(slave)
        os.environ["TERM"] = "xterm-256color"
        os.execv(command[0], command)

    os.set_blocking(master, False)
    started = time.monotonic()
    input_state = "waiting"
    raw_seen = False
    resized = False
    interrupted = False
    screen = bytearray()
    process_status = None
    while process_status is None:
        try:
            chunk = os.read(master, 65536)
            if chunk:
                screen.extend(chunk)
                if len(screen) > 262144:
                    del screen[:-131072]
        except BlockingIOError:
            pass
        except OSError as error:
            if error.errno != 5:
                raise

        try:
            current = termios.tcgetattr(slave)
            raw_seen = raw_seen or current != original
        except OSError:
            pass

        elapsed = time.monotonic() - started
        if path == "/home/app/filechooser-resize" and not resized and elapsed > 1.2:
            fcntl.ioctl(master, termios.TIOCSWINSZ, struct.pack("HHHH", 32, 100, 0, 0))
            resized = True
        if path == "/home/app/filechooser-interrupt" and not interrupted and elapsed > 1.2:
            os.kill(pid, signal.SIGINT)
            interrupted = True
        if path == "/home/app/yazi-keys" and input_state == "waiting":
            if b"\x1b[?1049h" in screen or elapsed > 3:
                os.write(master, b"j")
                input_state = "confirm"
                time.sleep(0.25)
                os.write(master, b"\r")
        if path == "/home/app/yazi-mouse" and input_state == "waiting":
            mouse_enabled = b"\x1b[?1006h" in screen or elapsed > 3
            if mouse_enabled:
                os.write(master, b"\x1b[<0;55;4M\x1b[<0;55;4m")
                input_state = "confirm"
                time.sleep(0.25)
                os.write(master, b"\r")
        if path == "/home/app/yazi-cancel" and input_state == "waiting":
            if b"\x1b[?1049h" in screen or elapsed > 3:
                os.write(master, b"q")
                input_state = "cancel"

        waited, status = os.waitpid(pid, os.WNOHANG)
        if waited:
            process_status = os.waitstatus_to_exitcode(status)
            break
        if elapsed > 20:
            os.kill(pid, signal.SIGTERM)
        time.sleep(0.02)

    time.sleep(0.05)
    try:
        restored = termios.tcgetattr(slave) == original
    except OSError:
        restored = False
    append_report(path, raw_seen, restored, resized, interrupted, process_status)
    if process_status != 0:
        os.write(2, bytes(screen[-8192:]))
    os.close(master)
    os.close(slave)
    raise SystemExit(process_status)


if __name__ == "__main__":
    main()
