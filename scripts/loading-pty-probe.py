#!/usr/bin/env python3
"""Capture one tfm launch and report whether the loading caption ever painted."""

import fcntl
import os
import pty
import select
import struct
import subprocess
import sys
import termios
import time

binary = sys.argv[1]
directory = sys.argv[2]
seconds = float(sys.argv[3]) if len(sys.argv) > 3 else 3.0
rows, columns = 40, 160

master, slave = pty.openpty()
fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", rows, columns, 0, 0))
start = time.monotonic()
proc = subprocess.Popen(
    [binary],
    cwd=directory,
    stdin=slave,
    stdout=slave,
    stderr=slave,
    env={**os.environ, "TERM": "xterm-256color", "TFM_NO_OPEN": "1"},
    start_new_session=True,
)
os.close(slave)

first = None
loading_at = None
total = 0
window = b""

while time.monotonic() - start < seconds:
    ready, _, _ = select.select([master], [], [], 0.02)
    if not ready:
        continue
    try:
        chunk = os.read(master, 65536)
    except OSError:
        break
    if not chunk:
        break
    now = time.monotonic() - start
    if first is None:
        first = now
    total += len(chunk)
    window = (window + chunk)[-2000:]
    if loading_at is None and b"loading" in window:
        loading_at = now
        print(f"loading caption painted at {loading_at * 1000:.0f} ms")

try:
    proc.kill()
except OSError:
    pass
proc.wait()

print(f"root={directory} first_output={None if first is None else round(first * 1000)}ms bytes={total}")
print(f"loading_caption={'yes' if loading_at is not None else 'no'}")