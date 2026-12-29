import os
import pty
import signal
import struct
import sys
import termios
import time
import fcntl


def request_path(arguments):
    if not any(argument.startswith("--chooser-file=") for argument in arguments):
        return ""
    paths = [argument for argument in arguments if not argument.startswith("--")]
    return paths[0] if len(paths) == 1 else ""


def append_report(path, raw_seen, restored, resized, interrupted, status):
    report_path = os.path.join(os.environ.get("HOME", "/tmp"), "apps-vm-terminal-report")
    with open(report_path, "a", encoding="utf-8") as report:
        report.write(
            f"path={path} raw={int(raw_seen)} restored={int(restored)} "
            f"resized={int(resized)} interrupted={int(interrupted)} status={status}\n"
        )


def run_latency_probe(master, slave, child, path, original):
    record_path = os.path.join(os.environ["HOME"], "filechooser-latency-record")
    deadline = time.monotonic() + 5
    while time.monotonic() < deadline:
        try:
            lines = open(record_path, encoding="utf-8").read().splitlines()
        except FileNotFoundError:
            lines = []
        if lines and lines[0] == "ready":
            break
        time.sleep(0.005)
    else:
        os.kill(child, signal.SIGTERM)
        raise SystemExit("latency probe did not become ready")

    latencies = []
    screen = bytearray()
    for sequence in range(100):
        sent = time.monotonic_ns()
        payload = f"{sequence} {sent}\n".encode()
        offset = 0
        while offset < len(payload):
            try:
                offset += os.write(master, payload[offset:])
            except BlockingIOError:
                time.sleep(0.001)
        deadline = time.monotonic() + 2
        while time.monotonic() < deadline:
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
                lines = open(record_path, encoding="utf-8").read().splitlines()
            except FileNotFoundError:
                lines = []
            for line in lines[1:]:
                recorded_sequence, received = line.split()
                if int(recorded_sequence) == sequence:
                    latencies.append(int(received) - sent)
                    break
            else:
                time.sleep(0.001)
                continue
            break
        else:
            os.kill(child, signal.SIGTERM)
            raise SystemExit(f"latency probe did not receive input sequence {sequence}")

    stop = b"stop\n"
    try:
        os.write(master, stop)
    except BlockingIOError:
        raise SystemExit("latency probe input queue remained full")

    process_status = None
    deadline = time.monotonic() + 15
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

        waited, status = os.waitpid(child, os.WNOHANG)
        if waited:
            process_status = os.waitstatus_to_exitcode(status)
            break
        if time.monotonic() >= deadline:
            os.kill(child, signal.SIGTERM)
            raise SystemExit("latency probe did not exit after stop")
        time.sleep(0.002)

    try:
        restored = termios.tcgetattr(slave) == original
    except OSError:
        restored = False
    append_report(path, b"PTY_LATENCY_FLOOD" in screen, restored, False, False, process_status)
    ordered = sorted(latencies)
    p95 = ordered[94] / 1_000_000
    p99 = ordered[98] / 1_000_000
    with open(os.path.join(os.environ["HOME"], "apps-vm-terminal-report"), "a", encoding="utf-8") as report:
        report.write(f"latency-probe p95_ms={p95:.3f} p99_ms={p99:.3f} samples={len(latencies)}\n")
    if process_status != 0 or not restored or b"PTY_LATENCY_FLOOD" not in screen:
        raise SystemExit("latency probe failed forwarding, exit, or termios restoration")
    if p95 >= 50 or p99 >= 100:
        raise SystemExit(f"PTY input latency exceeded budget: p95={p95:.3f}ms p99={p99:.3f}ms")
    label = "at-cap" if path.endswith("at-cap") else "under-cap"
    stats_path = os.path.join(os.environ["HOME"], f"filechooser-latency-{label}.stats")
    with open(stats_path, "w", encoding="utf-8") as stats:
        stats.write(f"p95_ms={p95:.6f}\np99_ms={p99:.6f}\n")
    with open(os.path.join(os.environ["HOME"], "apps-vm-terminal-report"), "a", encoding="utf-8") as report:
        report.write(f"latency={label} p95_ms={p95:.3f} p99_ms={p99:.3f} samples={len(latencies)}\n")


def main():
    command = sys.argv[1:]
    invocation_path = os.path.join(os.environ.get("HOME", "/tmp"), "filechooser-terminal-invocations")
    with open(invocation_path, "a", encoding="utf-8") as invocations:
        invocations.write(repr(command) + "\n")
    if len(command) < 5 or command[:3] != [
        "--app-id=termfilechooser",
        "--title-placeholder=termfilechooser",
        "-e",
    ]:
        raise SystemExit(f"invalid terminal chooser arguments: {command!r}")
    yazi_command = command[3:]
    if yazi_command[0] != "/run/app-bin/yazi":
        raise SystemExit(f"terminal did not launch the sandbox Yazi entry: {yazi_command[0]}")
    path = request_path(yazi_command[1:])
    if not path:
        raise SystemExit("terminal received invalid Yazi chooser arguments")
    namespace_report = " ".join(
        f"{name}={os.readlink(f'/proc/self/ns/{name}')}"
        for name in ("user", "mnt", "pid", "ipc", "uts", "net")
    )
    config_ok = (
        os.environ.get("XDG_CONFIG_HOME") == "/run"
        and os.path.isfile("/run/rio/config.toml")
        and os.path.isfile("/run/rio/themes/apps-vm-probe.toml")
    )
    with open(os.path.join(os.environ["HOME"], "apps-vm-terminal-report"), "a", encoding="utf-8") as report:
        report.write(
            "terminal app-id=termfilechooser title=termfilechooser "
            f"config={int(config_ok)} namespace={namespace_report}\n"
        )
    with open(os.path.join(os.environ["HOME"], "filechooser-rio-namespaces"), "a", encoding="utf-8") as report:
        report.write(namespace_report + "\n")
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 80, 0, 0))
    original = termios.tcgetattr(slave)
    if path.startswith("/home/app/filechooser-latency-"):
        record_path = os.path.join(os.environ["HOME"], "filechooser-latency-record")
        try:
            os.unlink(record_path)
        except FileNotFoundError:
            pass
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
        os.execv(yazi_command[0], yazi_command)

    os.set_blocking(master, False)
    if path.startswith("/home/app/filechooser-latency-"):
        try:
            run_latency_probe(master, slave, pid, path, original)
        except SystemExit as error:
            with open(os.path.join(os.environ["HOME"], "apps-vm-terminal-report"), "a", encoding="utf-8") as report:
                report.write(f"latency-error={error}\n")
            raise
        os.close(master)
        os.close(slave)
        raise SystemExit(0)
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
            if b"keyboard-target.txt" in screen or elapsed > 5:
                os.write(master, b"j")
                input_state = "confirm"
                time.sleep(0.5)
                os.write(master, b"\r")
        if path == "/home/app/yazi-mouse" and input_state == "waiting":
            mouse_enabled = b"\x1b[?1006h" in screen or elapsed > 3
            if mouse_enabled and (b"mouse-target.txt" in screen or elapsed > 5):
                os.write(master, b"\x1b[<0;55;4M\x1b[<0;55;4m")
                input_state = "confirm"
                time.sleep(0.5)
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
