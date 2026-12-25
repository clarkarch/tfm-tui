#!/usr/bin/env python3
"""Fake-kitty pty probe: bytes, image frames, time to settle for one launch dir."""

import fcntl
import os
import pty
import re
import select
import struct
import subprocess
import sys
import termios
import time

binary = sys.argv[1]
directory = sys.argv[2]
seconds = float(sys.argv[3]) if len(sys.argv) > 3 else 10.0
rows = int(sys.argv[4]) if len(sys.argv) > 4 else 50
columns = int(sys.argv[5]) if len(sys.argv) > 5 else 180

master, slave = pty.openpty()
fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", rows, columns, 1080, 432))
env = {**os.environ, "TERM": "xterm-kitty", "XDG_CONFIG_HOME": "/tmp/opencode/kitty-probe-xdg"}
os.makedirs(env["XDG_CONFIG_HOME"], exist_ok=True)

start = time.monotonic()
proc = subprocess.Popen(
    [binary],
    cwd=directory,
    stdin=slave,
    stdout=slave,
    stderr=slave,
    env=env,
    start_new_session=True,
)
os.close(slave)

total = 0
frames = 0
transmit = 0
first = None
last_output = None
pending_pixels = []


def reply(data):
    os.write(master, data)


def handle(chunk):
    global total, frames, transmit, first, last_output
    total += len(chunk)
    now = time.monotonic()
    if first is None:
        first = now - start
    last_output = now
    frames += chunk.count(b"\x1b_G")
    transmit += len(re.findall(rb"\x1b_G[^\x1b]*a=T", chunk))
    if b"\x1b_Gi=31337" in chunk:
        reply(b"\x1b_Gi=31337;OK\x1b\\")
    if b"\x1b[c" in chunk or b"\x1b[0c" in chunk:
        reply(b"\x1b[?62;22c")
    if b"\x1b[6n" in chunk:
        reply(b"\x1b[1;1R")
    if b"\x1b[>0q" in chunk or b"\x1b[>q" in chunk:
        reply(b"\x1bP>|kitty 0.35.0\x1b\\")
    if b"\x1b[14t" in chunk:
        reply(b"\x1b[4;432;1080t")
    for osc in (b"\x1b]10;?", b"\x1b]11;?"):
        if osc in chunk:
            color = b"rgb:c9c9/d1d1/d9d9" if osc == b"\x1b]10;?" else b"rgb:1a1a/1b1b/2626"
            reply(b"\x1b]11;" + color + b"\x1b\\")
    for match in re.finditer(rb"\x1b\[\?(\d+)\$p", chunk):
        reply(b"\x1b[?" + match.group(1) + b";2$y")


while time.monotonic() - start < seconds:
    ready, _, _ = select.select([master], [], [], 0.05)
    if ready:
        try:
            chunk = os.read(master, 1 << 20)
        except OSError:
            break
        if not chunk:
            break
        handle(chunk)
    if proc.poll() is not None:
        break
    if last_output is not None and time.monotonic() - last_output > 0.5:
        # settled: drain anything already queued, then stop
        while select.select([master], [], [], 0)[0]:
            try:
                chunk = os.read(master, 1 << 20)
            except OSError:
                chunk = b""
            if not chunk:
                break
            handle(chunk)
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

print(
    f"first={first if first is not None else 'none'} settle={last_output - start if last_output else 'none'} "
    f"bytes={total} apc={frames} transmit={transmit} cpu={cpu:.2f}"
)