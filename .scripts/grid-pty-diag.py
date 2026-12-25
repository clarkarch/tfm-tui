#!/usr/bin/env python3
"""Throwaway pty harness: run tfm under a fake kitty terminal, log graphics frames."""
import os, pty, select, subprocess, sys, time, fcntl, termios, struct, re, signal

ROOT = "/tmp/opencode/pty-diag"
os.makedirs(ROOT, exist_ok=True)
FILES = ["alpha.txt", "beta.rs", "gamma.md", "delta.png", "epsilon.toml", "zeta.log",
         "eta.json", "theta.py", "iota.go", "kappa.c", "lambda.zip", "mu.mp4"]
for name in FILES:
    with open(os.path.join(ROOT, name), "wb") as f:
        f.write(b"x")
os.makedirs(os.path.join(ROOT, "folder"), exist_ok=True)
os.makedirs(os.path.join(ROOT, "another-dir"), exist_ok=True)
os.makedirs(os.path.join(ROOT, "xdg"), exist_ok=True)

env = dict(os.environ)
env["TERM"] = "xterm-kitty"
env["XDG_CONFIG_HOME"] = os.path.join(ROOT, "xdg")
env.pop("TFM_CONFIG", None)

pid, fd = pty.fork()
if pid == 0:
    os.execve(os.environ.get("TFM_BIN", "target/debug/tfm"), ["tfm", ROOT], env)

fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 120, 1080, 432))

log = open("/tmp/opencode/pty-out.bin", "wb")
events = []  # (time, direction, summary)
start = time.time()
pixel_reply_sent = False
LATE_PIXELS = os.environ.get("LATE_PIXELS", "0") == "1"

def reply(data: bytes):
    os.write(fd, data)
    events.append((time.time() - start, "in", repr(data)))

def handle(chunk: bytes):
    global pixel_reply_sent
    log.write(chunk); log.flush()
    # kitty graphics query
    if b"\x1b_Gi=31337" in chunk:
        reply(b"\x1b_Gi=31337;OK\x1b\\")
    # DA1
    if b"\x1b[c" in chunk or b"\x1b[0c" in chunk:
        reply(b"\x1b[?62;22c")
    # cursor position
    if b"\x1b[6n" in chunk:
        reply(b"\x1b[1;1R")
    # xtversion
    if b"\x1b[>0q" in chunk or b"\x1b[>q" in chunk:
        reply(b"\x1bP>|kitty 0.35.0\x1b\\")
    # pixel size query CSI 14 t
    if b"\x1b[14t" in chunk:
        if LATE_PIXELS:
            events.append((time.time() - start, "note", "pixel query seen, delaying reply 1.5s"))
            # reply later via scheduled time
            pending_pixels.append(time.time() + 1.5)
        else:
            reply(b"\x1b[4;432;1080t")
            pixel_reply_sent = True
    # OSC fg/bg queries
    for osc in (b"\x1b]10;?", b"\x1b]11;?"):
        if osc in chunk:
            color = b"rgb:c9c9/d1d1/d9d9" if osc == b"\x1b]10;?" else b"rgb:1a1a/1b1b/2626"
            reply(b"\x1b]" + osc[2:4] + b";" + color + b"\x1b\\")
    # DECRQM
    for m in re.finditer(rb"\x1b\[\?(\d+)\$p", chunk):
        reply(b"\x1b[?" + m.group(1) + b";2$y")

pending_pixels = []

def pump(duration):
    end = time.time() + duration
    while time.time() < end:
        now = time.time()
        while pending_pixels and pending_pixels[0] <= now:
            pending_pixels.pop(0)
            reply(b"\x1b[4;432;1080t")
            events.append((now - start, "note", "late pixel reply sent"))
        r, _, _ = select.select([fd], [], [], 0.05)
        if r:
            try:
                chunk = os.read(fd, 65536)
            except OSError:
                return False
            if not chunk:
                return False
            handle(chunk)
    return True

# startup
pump(2.0)
events.append((time.time() - start, "note", "=== sending escape (open menu) ==="))
os.write(fd, b"\x1b")
pump(1.0)
events.append((time.time() - start, "note", "=== sending escape (close menu) ==="))
os.write(fd, b"\x1b")
pump(0.5)
events.append((time.time() - start, "note", "=== clicking tile at col 27 row 5 ==="))
os.write(fd, b"\x1b[<0;27;5M")
os.write(fd, b"\x1b[<0;27;5m")
pump(1.0)
events.append((time.time() - start, "note", "=== opening menu again ==="))
os.write(fd, b"\x1b")
pump(1.0)
events.append((time.time() - start, "note", "=== quit ==="))
os.write(fd, b"\x11")  # ctrl+q
pump(1.0)
try:
    os.kill(pid, signal.SIGTERM)
except ProcessLookupError:
    pass
os.waitpid(pid, 0)
log.close()

with open("/tmp/opencode/pty-events.txt", "w") as f:
    for t, d, s in events:
        f.write(f"{t:7.3f} {d:5} {s}\n")
print("done; output in /tmp/opencode/pty-out.bin")
