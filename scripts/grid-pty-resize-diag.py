#!/usr/bin/env python3
"""Pty harness v2: large dir, resize while menu open, menu icon tracking."""
import os, pty, select, time, fcntl, termios, struct, re, signal, sys

ROOT = "/tmp/opencode/pty-diag2"
NFILES = int(sys.argv[1]) if len(sys.argv) > 1 else 60
os.makedirs(ROOT, exist_ok=True)
for i in range(NFILES):
    with open(os.path.join(ROOT, f"file-{i:03}.txt"), "wb") as f:
        f.write(b"x")
os.makedirs(os.path.join(ROOT, "xdg"), exist_ok=True)

env = dict(os.environ)
env["TERM"] = "xterm-kitty"
env["XDG_CONFIG_HOME"] = os.path.join(ROOT, "xdg")
env.pop("TFM_CONFIG", None)

pid, fd = pty.fork()
if pid == 0:
    os.execve(os.environ.get("TFM_BIN", "target/debug/tfm"), ["tfm", ROOT], env)

fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 120, 1080, 432))
log = open("/tmp/opencode/pty-out2.bin", "wb")
start = time.time()
marks = []

def mark(s):
    marks.append((time.time() - start, s))
    # write a unique OSC comment into the output stream so offsets can be aligned
    os.write(fd, b"")  # no-op; alignment via log position below

def reply(data):
    os.write(fd, data)

logpos_at_mark = []

def handle(chunk):
    log.write(chunk); log.flush()
    if b"\x1b_Gi=31337" in chunk:
        reply(b"\x1b_Gi=31337;OK\x1b\\")
    if b"\x1b[c" in chunk or b"\x1b[0c" in chunk:
        reply(b"\x1b[?62;22c")
    if b"\x1b[6n" in chunk:
        reply(b"\x1b[1;1R")
    if b"\x1b[>0q" in chunk or b"\x1b[>q" in chunk:
        reply(b"\x1bP>|kitty 0.35.0\x1b\\")
    if b"\x1b[14t" in chunk:
        # reply with the CURRENT window pixel size
        rows, cols, xp, yp = struct.unpack("HHHH", fcntl.ioctl(fd, termios.TIOCGWINSZ, struct.pack("HHHH", 0, 0, 0, 0)))
        reply(f"\x1b[4;{yp};{xp}t".encode())
    for osc in (b"\x1b]10;?", b"\x1b]11;?"):
        if osc in chunk:
            color = b"rgb:c9c9/d1d1/d9d9" if osc == b"\x1b]10;?" else b"rgb:1a1a/1b1b/2626"
            reply(b"\x1b]" + osc[2:4] + b";" + color + b"\x1b\\")
    for m in re.finditer(rb"\x1b\[\?(\d+)\$p", chunk):
        reply(b"\x1b[?" + m.group(1) + b";2$y")

def pump(duration):
    end = time.time() + duration
    while time.time() < end:
        r, _, _ = select.select([fd], [], [], 0.05)
        if r:
            try:
                chunk = os.read(fd, 65536)
            except OSError:
                return
            if not chunk:
                return
            handle(chunk)

pump(3.0)
mark("open menu")
logpos_at_mark.append((log.tell(), "open menu"))
os.write(fd, b"\x1b")
pump(1.5)
mark("resize to 100x20 while menu open")
logpos_at_mark.append((log.tell(), "resize"))
fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 20, 100, 1000, 400))
pump(2.0)
mark("close menu")
logpos_at_mark.append((log.tell(), "close menu"))
os.write(fd, b"\x1b")
pump(1.0)
mark("open menu again")
logpos_at_mark.append((log.tell(), "open menu 2"))
os.write(fd, b"\x1b")
pump(1.5)
mark("quit")
logpos_at_mark.append((log.tell(), "quit"))
os.write(fd, b"\x11")
pump(1.0)
try:
    os.kill(pid, signal.SIGTERM)
except ProcessLookupError:
    pass
os.waitpid(pid, 0)
log.close()
with open("/tmp/opencode/pty-marks2.txt", "w") as f:
    for off, name in logpos_at_mark:
        f.write(f"{off} {name}\n")
print("done")
