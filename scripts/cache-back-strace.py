#!/usr/bin/env python3
"""Prove a cached back navigation issues no listing getdents64.

Runs tfm under strace in a pty over a temp root with one subdirectory, enters
the subdirectory, then goes back. Timestamps separate the two phases, so any
`getdents64` on the root after the back key is a cache miss.
"""

import fcntl
import os
import pty
import select
import shutil
import struct
import subprocess
import sys
import tempfile
import termios
import time

binary = os.path.abspath(sys.argv[1] if len(sys.argv) > 1 else "target/release/tfm")

root = tempfile.mkdtemp(prefix="tfm-cache-strace-")
sub = os.path.join(root, "sub")
os.mkdir(sub)
with open(os.path.join(root, "root.txt"), "w") as handle:
    handle.write("root")
with open(os.path.join(sub, "sub.txt"), "w") as handle:
    handle.write("sub")

master, slave = pty.openpty()
fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 100, 0, 0))
log = os.path.join(root, "strace.log")
proc = subprocess.Popen(
    ["strace", "-f", "-tt", "-y", "-e", "trace=getdents64", "-o", log, binary],
    cwd=root,
    stdin=slave,
    stdout=slave,
    stderr=slave,
    env={**os.environ, "TERM": "xterm-256color"},
    start_new_session=True,
)
os.close(slave)


def drain(seconds):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        ready, _, _ = select.select([master], [], [], 0.05)
        if ready:
            try:
                os.read(master, 65536)
            except OSError:
                return


def send(text):
    os.write(master, text.encode())


drain(1.5)
enter_at = time.time()
send("\r")
drain(1.2)
back_at = time.time()
send("\x1b[1;3D")
drain(1.2)
send("\x11")
drain(0.5)
proc.terminate()
try:
    proc.wait(timeout=3)
except subprocess.TimeoutExpired:
    proc.kill()

text = open(log).read() if os.path.exists(log) else ""
sub_lines = [line for line in text.splitlines() if sub in line]
after_enter = [line for line in text.splitlines() if line and float(line.split()[0]) >= enter_at - 0.5]
after_back = [line for line in text.splitlines() if line and float(line.split()[0]) >= back_at - 0.2]
root_lines = [line for line in after_back if root + "/" in line or root + '"' in line]
print(f"root={root}")
print("getdents64 on root after the back key:", len(root_lines))
for line in root_lines:
    print("  ", line)
print("getdents64 on sub after enter:", len(sub_lines))
for line in sub_lines:
    print("  ", line)
print(f"back sent at monotonic {back_at:.3f}")
print(f"log lines: {len(text.splitlines())}")
if not sub_lines:
    print(text[-4000:])
shutil.rmtree(root, ignore_errors=True)
sys.exit(0 if any(sub in line for line in text.splitlines()) and not root_lines else 1)