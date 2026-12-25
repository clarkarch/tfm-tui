#!/usr/bin/env python3
"""Measure whether a warm icon tier skips rasterization on a relaunch.

Throwaway probe. It builds a fixture, runs the release binary twice under one
cache root in a pty, and reports the tier entries written by each run. A second
run that rewrites the same names rasterized; a run that leaves them untouched
read the tier.

The pty answers the pixel-size report so the protocol gate settles on a reply
instead of the 150 ms deadline. Set TFM_PROBE_SILENT=1 to answer nothing. Every
run ends with a graceful `q` because SIGTERM drops the queued persists.
"""
import fcntl
import os
import pty
import re
import select
import shutil
import signal
import struct
import termios
import time

ROOT = "/home/clark/Projects/vibecoded/js/tfm-tui"
OUT = os.path.join(ROOT, "target", "icon-cache-pty")
FILES = 24
RUN_SECONDS = float(os.environ.get("TFM_PROBE_SECONDS", "2.0"))
SILENT = os.environ.get("TFM_PROBE_SILENT", "0") == "1"
EXTENSIONS = ["png", "jpg", "gif", "bmp", "txt", "rs", "md", "toml", "json", "pdf", "webp", "zip"]


def build():
    shutil.rmtree(OUT, ignore_errors=True)
    files = os.path.join(OUT, "files")
    config = os.path.join(OUT, "config")
    cache = os.path.join(OUT, "cache")
    for path in (files, os.path.join(config, "tfm"), cache):
        os.makedirs(path)
    for index in range(FILES):
        extension = EXTENSIONS[index % len(EXTENSIONS)]
        with open(os.path.join(files, f"file{index:03d}.{extension}"), "wb") as handle:
            handle.write(b"x")
    with open(os.path.join(config, "tfm", "config.toml"), "w") as handle:
        handle.write('[appearance]\nicon-mode = "raster"\n[performance]\nicon-cache = "disk"\n')
    return files, config, cache


def entries(cache):
    root = os.path.join(cache, "tfm", "icons")
    if not os.path.isdir(root):
        return {}
    found = {}
    for name in os.listdir(root):
        path = os.path.join(root, name)
        try:
            with open(path, "rb") as handle:
                header = handle.read(16)
            found[name] = (os.stat(path).st_mtime_ns, struct.unpack("<II", header[8:16]))
        except OSError:
            continue
    return found


def boxes(found):
    counts = {}
    for _, box in found.values():
        counts[box] = counts.get(box, 0) + 1
    return counts


def run(label, files, config, cache):
    pid, fd = pty.fork()
    if pid == 0:
        env = dict(os.environ)
        env.update(
            {
                "TERM": "xterm-kitty",
                "XDG_CONFIG_HOME": config,
                "XDG_CACHE_HOME": cache,
                "COLUMNS": "120",
                "LINES": "32",
            }
        )
        os.execvpe(os.path.join(ROOT, "target", "release", "tfm"), ["tfm", files], env)
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 32, 120, 0, 0))
    started = time.monotonic()
    first_image = None
    first_query = None
    buffer = b""
    raw = b""
    deadline = started + RUN_SECONDS
    while time.monotonic() < deadline:
        ready, _, _ = select.select([fd], [], [], 0.05)
        if not ready:
            continue
        try:
            chunk = os.read(fd, 65536)
        except OSError:
            break
        if not chunk:
            break
        buffer += chunk
        raw += chunk
        if first_image is None and b"\x1b_G" in raw:
            first_image = time.monotonic() - started
        if first_query is None and re.search(rb"\x1b\[14t|\x1b\[16t", raw):
            first_query = time.monotonic() - started
        if not SILENT and re.search(rb"\x1b\[14t|\x1b\[16t", buffer):
            buffer = b""
            os.write(fd, b"\x1b[4;1800;1140t\x1b[6;19;18t")
    os.write(fd, b"q")
    for _ in range(200):
        done, _ = os.waitpid(pid, os.WNOHANG)
        if done:
            break
        time.sleep(0.05)
    else:
        os.kill(pid, signal.SIGTERM)
        os.waitpid(pid, 0)
    with open(os.path.join(OUT, f"run-{label}.log"), "wb") as handle:
        handle.write(raw)
    return first_image, first_query


def compare(before, after):
    return sorted(name for name, (stamp, _) in after.items() if before.get(name, (None, None))[0] != stamp)


def main():
    files, config, cache = build()
    first_cold = run("1", files, config, cache)
    cold = entries(cache)
    print(f"cold entries: {len(cold)} boxes: {boxes(cold)}", flush=True)
    image2, query2 = run("2", files, config, cache)
    warm = entries(cache)
    print(f"warm entries: {len(warm)} boxes: {boxes(warm)}", flush=True)
    print(f"written on the warm run: {len(compare(cold, warm))}", flush=True)
    print(f"settled: {'deadline' if SILENT else 'pixel reply'}", flush=True)
    image, query = first_cold
    if query is not None:
        print(f"pixel query at {query * 1000:.1f} ms", flush=True)
    if image is not None:
        print(f"first image at {image * 1000:.1f} ms on the cold run", flush=True)
    if image2 is not None:
        print(f"first image at {image2 * 1000:.1f} ms on the warm run", flush=True)


main()