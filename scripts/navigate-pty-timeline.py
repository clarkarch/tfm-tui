#!/usr/bin/env python3
"""Navigate inside a running app into a cold directory and watch the frame clock.

Launches in a small directory, lets it settle, drops the caches, then types a
path into the path editor. Reports bytes per 100 ms bucket relative to the
Enter that commits the navigation, so a zero bucket means a blocked loop.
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
target = sys.argv[2]
launch_dir = "/tmp/opencode/tfm-empty"
os.makedirs(launch_dir, exist_ok=True)
settle = float(sys.argv[3]) if len(sys.argv) > 3 else 2.5
seconds = 3.0
BUCKET = 0.1
rows, columns = 40, 160

master, slave = pty.openpty()
fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", rows, columns, 0, 0))
proc = subprocess.Popen(
    [binary],
    cwd=launch_dir,
    stdin=slave,
    stdout=slave,
    stderr=slave,
    env={**os.environ, "TERM": "xterm-256color", "TFM_NO_OPEN": "1"},
    start_new_session=True,
)
os.close(slave)

start = time.monotonic()


def drain(limit):
    while time.monotonic() - start < limit:
        ready, _, _ = select.select([master], [], [], 0.01)
        if ready:
            try:
                os.read(master, 65536)
            except OSError:
                return


drain(settle)
subprocess.run(["sudo", "-n", "sh", "-c", "sync; echo 3 > /proc/sys/vm/drop_caches"], check=True)
os.write(master, b"\x0c")
time.sleep(0.05)
os.write(master, target.encode())
time.sleep(0.05)
commit = time.monotonic()
os.write(master, b"\r")

buckets = {}
window = b""
loading_at = None
while time.monotonic() - commit < seconds:
    ready, _, _ = select.select([master], [], [], 0.01)
    if not ready:
        continue
    try:
        chunk = os.read(master, 65536)
    except OSError:
        break
    if not chunk:
        break
    now = time.monotonic() - commit
    slot = int(now / BUCKET)
    buckets[slot] = buckets.get(slot, 0) + len(chunk)
    window = (window + chunk)[-4000:]
    if loading_at is None and b"loading" in window:
        loading_at = now

try:
    proc.kill()
except OSError:
    pass
proc.wait()

count = int(seconds / BUCKET)
print("bucket(ms after Enter) bytes")
for slot in range(count):
    print(f"{(slot + 1) * BUCKET * 1000:6.0f} {buckets.get(slot, 0)}")
print(f"loading_caption_ms={None if loading_at is None else round(loading_at * 1000)}")