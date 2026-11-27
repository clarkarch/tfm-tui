#!/usr/bin/env python3
"""Time to first pty output and byte growth for one tfm launch directory."""

import os
import pty
import select
import subprocess
import sys
import time

binary = sys.argv[1]
directory = sys.argv[2]
seconds = float(sys.argv[3]) if len(sys.argv) > 3 else 6.0
rows = int(sys.argv[4]) if len(sys.argv) > 4 else 24
columns = int(sys.argv[5]) if len(sys.argv) > 5 else 80

master, slave = pty.openpty()
import fcntl
import struct
import termios

fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", rows, columns, 0, 0))
start = time.monotonic()
proc = subprocess.Popen(
    [binary],
    cwd=directory,
    stdin=slave,
    stdout=slave,
    stderr=slave,
    env={**os.environ, "TERM": "xterm-256color"},
    start_new_session=True,
)
os.close(slave)

first = None
total = 0
samples = []
last_sample = start

while time.monotonic() - start < seconds:
    ready, _, _ = select.select([master], [], [], 0.05)
    if ready:
        try:
            chunk = os.read(master, 65536)
        except OSError:
            break
        if chunk:
            if first is None:
                first = time.monotonic() - start
            total += len(chunk)
    now = time.monotonic()
    if now - last_sample >= 0.25:
        samples.append((round(now - start, 2), total))
        last_sample = now
    if proc.poll() is not None:
        break

cpu = 0.0
try:
    with open(f"/proc/{proc.pid}/stat") as handle:
        fields = handle.read().split()
    cpu = (int(fields[13]) + int(fields[14])) / os.sysconf("SC_CLK_TCK")
except OSError:
    pass

proc.terminate()
try:
    proc.wait(timeout=2)
except subprocess.TimeoutExpired:
    proc.kill()

print(f"first-output={first if first is not None else 'none'} total-bytes={total} cpu-s={cpu:.2f}")
print("samples:", samples)