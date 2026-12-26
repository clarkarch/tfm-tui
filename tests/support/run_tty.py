#!/usr/bin/env python3
"""Run a command with stdout attached to a pty and stderr to a file.

Usage: run_tty.py STDOUT_FILE STDERR_FILE -- COMMAND [ARGS...]

The pty disables output post-processing so the captured stdout keeps the
script's own carriage returns and newlines without CRLF translation.
"""

from __future__ import annotations

import os
import pty
import select
import subprocess
import sys
import termios


def main() -> int:
    if len(sys.argv) < 5 or sys.argv[3] != "--":
        print("usage: run_tty.py STDOUT_FILE STDERR_FILE -- COMMAND [ARGS...]", file=sys.stderr)
        return 2
    stdout_file, stderr_file = sys.argv[1], sys.argv[2]
    command = sys.argv[4:]
    master, slave = pty.openpty()
    attributes = termios.tcgetattr(slave)
    attributes[1] &= ~termios.OPOST
    attributes[3] &= ~(termios.ECHO | termios.ICANON)
    termios.tcsetattr(slave, termios.TCSANOW, attributes)
    with open(stderr_file, "wb") as err:
        process = subprocess.Popen(
            command,
            stdin=subprocess.DEVNULL,
            stdout=slave,
            stderr=err,
            close_fds=True,
        )
    os.close(slave)
    chunks: list[bytes] = []
    try:
        while True:
            ready, _, _ = select.select([master], [], [], 0.05)
            if ready:
                try:
                    data = os.read(master, 4096)
                except OSError:
                    data = b""
                if data:
                    chunks.append(data)
                    continue
                if process.poll() is not None:
                    break
            elif process.poll() is not None:
                ready, _, _ = select.select([master], [], [], 0)
                if not ready:
                    break
                try:
                    data = os.read(master, 4096)
                except OSError:
                    break
                if not data:
                    break
                chunks.append(data)
    finally:
        returncode = process.wait()
        os.close(master)
    with open(stdout_file, "wb") as out:
        out.write(b"".join(chunks))
    return returncode


if __name__ == "__main__":
    raise SystemExit(main())
