#!/usr/bin/env python3
"""Report whether the app keeps painting while a directory read is in flight.

Prints bytes received per 100 ms bucket for the first `seconds`, plus the time
the loading caption first appears. A bucket with zero bytes means the event loop
was blocked.
"""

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
BUCKET = 0.1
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

buckets = {}
first = None
loading_at = None
window = b""

while time.monotonic() - start < seconds:
    ready, _, _ = select.select([master], [], [], 0.01)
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
    slot = int(now / BUCKET)
    buckets[slot] = buckets.get(slot, 0) + len(chunk)
    window = (window + chunk)[-3000:]
    if loading_at is None and b"loading" in window:
        loading_at = now

try:
    proc.kill()
except OSError:
    pass
proc.wait()

count = int(seconds / BUCKET)
print("bucket(ms) bytes")
for slot in range(count):
    print(f"{(slot + 1) * BUCKET * 1000:6.0f} {buckets.get(slot, 0)}")
print(f"root={directory} first_output_ms={None if first is None else round(first * 1000)}")
print(f"loading_caption_ms={None if loading_at is None else round(loading_at * 1000)}")