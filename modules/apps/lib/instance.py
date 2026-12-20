"""Run one app command in a sandbox and dispatch later argv to that process."""

import json
import os
import socket
import struct
import subprocess
import sys
import time


MAX_MESSAGE = 1024 * 1024
STARTUP_GRACE = 2.0


def receive_exact(connection, size):
    chunks = bytearray()
    while len(chunks) < size:
        chunk = connection.recv(size - len(chunks))
        if not chunk:
            raise ConnectionError("instance bridge closed")
        chunks.extend(chunk)
    return bytes(chunks)


def receive_invocation(connection):
    size = struct.unpack("!I", receive_exact(connection, 4))[0]
    if not 0 < size <= MAX_MESSAGE:
        raise ValueError("invalid instance request size")
    invocation = json.loads(receive_exact(connection, size))
    if not isinstance(invocation, dict) or set(invocation) != {"command", "arguments"}:
        raise ValueError("invalid instance request")
    command, arguments = invocation["command"], invocation["arguments"]
    if (not isinstance(command, list) or not command or not all(isinstance(arg, str) for arg in command)
            or not isinstance(arguments, list) or not all(isinstance(arg, str) for arg in arguments)):
        raise ValueError("invalid instance request command or arguments")
    if any("\x00" in arg for arg in command + arguments):
        raise ValueError("NUL in instance request argument")
    return command, arguments


def serve(socket_path, command, initial_arguments):
    bridge = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    bridge.connect(socket_path)
    try:
        application = subprocess.Popen(command + initial_arguments, close_fds=True)
    except BaseException:
        bridge.close()
        raise

    try:
        forwarded_processes = []
        ready_at = time.monotonic() + STARTUP_GRACE
        while application.poll() is None and time.monotonic() < ready_at:
            time.sleep(0.05)

        while (application.poll() is None
               or any(process.poll() is None for process in forwarded_processes)):
            forwarded_processes = [process for process in forwarded_processes if process.poll() is None]
            try:
                forwarded_command, arguments = receive_invocation(bridge)
                forwarded = subprocess.Popen(
                    forwarded_command + arguments,
                    stdin=subprocess.DEVNULL,
                    stdout=subprocess.DEVNULL,
                    stderr=subprocess.DEVNULL,
                    close_fds=True,
                    start_new_session=True,
                )
                forwarded_processes.append(forwarded)
                bridge.sendall(b"\x01")
            except ConnectionError:
                break
            except (OSError, ValueError, json.JSONDecodeError):
                try:
                    bridge.sendall(b"\x00")
                except OSError:
                    pass
        return application.wait()
    finally:
        bridge.close()


def main():
    if len(sys.argv) != 4:
        raise SystemExit("usage: instance.py SOCKET-PATH COMMAND-JSON ARGS-JSON")
    socket_path, command_json, arguments_json = sys.argv[1:]
    command = json.loads(command_json)
    arguments = json.loads(arguments_json)
    if (not isinstance(command, list) or not command or not all(isinstance(arg, str) for arg in command)
            or not isinstance(arguments, list) or not all(isinstance(arg, str) for arg in arguments)):
        raise SystemExit("invalid application command")
    return serve(socket_path, command, arguments)


if __name__ == "__main__":
    sys.exit(main())
