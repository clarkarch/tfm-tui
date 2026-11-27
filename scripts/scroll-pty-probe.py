#!/usr/bin/env python3
"""Drive a wheel burst in a pty and sample frame timings.

This is a throwaway probe. It builds the directory and config itself, runs the
release binary, sends wheel notches for one wall-clock second, and records every
output chunk with a monotonic timestamp. The raw capture stays under
target/scroll-pty/. The screenshots are decoded by a tiny ANSI cursor parser so
the file area can be checked for blank rows.

Override with TFM_PROBE_ENTRIES, TFM_PROBE_WIDTH, TFM_PROBE_HEIGHT,
TFM_PROBE_GLYPHS=0, and TFM_PROBE_VIEW=list.
"""
import fcntl
import os
import pty
import re
import select
import shutil
import struct
import subprocess
import termios
import time

ROOT = "/home/clark/Projects/vibecoded/js/tfm-tui"
OUT = os.path.join(ROOT, "target", "scroll-pty")
ENTRIES = int(os.environ.get("TFM_PROBE_ENTRIES", "20000"))
WIDTH = int(os.environ.get("TFM_PROBE_WIDTH", "200"))
HEIGHT = int(os.environ.get("TFM_PROBE_HEIGHT", "60"))
GLYPHS = os.environ.get("TFM_PROBE_GLYPHS", "1") == "1"
VIEW = os.environ.get("TFM_PROBE_VIEW", "grid")


def build_fixture():
    shutil.rmtree(OUT, ignore_errors=True)
    os.makedirs(os.path.join(OUT, "files"))
    os.makedirs(os.path.join(OUT, "config"))
    for index in range(ENTRIES):
        with open(os.path.join(OUT, "files", f"f{index:05d}.txt"), "wb") as handle:
            handle.write(b"x")
    config = os.path.join(OUT, "config", "config.toml")
    with open(config, "w") as handle:
        handle.write("[appearance]\n")
        if GLYPHS:
            handle.write("forced-glyphs = true\n")
        if VIEW != "grid":
            handle.write(f"[file-view]\nview = \"{VIEW}\"\n")
        handle.write("[advanced]\ndebug-overlay = true\ndebug-overlay-corner = \"top-right\"\n")
    return os.path.join(OUT, "files"), config


class Screen:
    """The subset of ANSI the app emits for a screen capture."""

    def __init__(self, width, height):
        self.width = width
        self.height = height
        self.rows = [[" "] * width for _ in range(height)]
        self.row = 0
        self.column = 0

    def feed(self, data):
        index = 0
        while index < len(data):
            if data.startswith(b"\x1b_G", index):
                end = data.find(b"\x1b\\", index)
                index = len(data) if end < 0 else end + 2
                continue
            if data.startswith(b"\x1b]", index):
                bel = data.find(b"\x07", index)
                st = data.find(b"\x1b\\", index)
                ends = [value for value in (bel, st) if value >= 0]
                index = len(data) if not ends else min(ends) + (2 if min(ends) == st else 1)
                continue
            if data.startswith(b"\x1b[", index):
                match = re.match(rb"\x1b\[([0-9;?]*)([A-Za-z])", data[index:])
                if not match:
                    index += 1
                    continue
                params, final = match.group(1), match.group(2)
                index += match.end()
                if final in b"Hf":
                    parts = params.split(b";") if params else []
                    if len(parts) >= 2:
                        self.row = max(0, min(self.height - 1, int(parts[0] or 1) - 1))
                        self.column = max(0, min(self.width - 1, int(parts[1] or 1) - 1))
                elif final == b"J" and params in (b"2", b"3"):
                    self.rows = [[" "] * self.width for _ in range(self.height)]
                elif final == b"K":
                    self.rows[self.row][self.column :] = [" "] * (self.width - self.column)
                continue
            if data.startswith(b"\x1b", index):
                index += 2
                continue
            byte = data[index : index + 1]
            if byte == b"\n":
                self.row = min(self.height - 1, self.row + 1)
                index += 1
                continue
            if byte == b"\r":
                self.column = 0
                index += 1
                continue
            try:
                character = data[index : index + 4].decode("utf-8")[0]
                size = len(character.encode())
            except UnicodeDecodeError:
                index += 1
                continue
            if self.column < self.width:
                self.rows[self.row][self.column] = character
            self.column += 1
            index += size

    def text(self):
        return "\n".join("".join(row).rstrip() for row in self.rows)


def main():
    files, config = build_fixture()
    binary = os.path.join(ROOT, "target", "release", "tfm")
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", HEIGHT, WIDTH, 0, 0))
    child = subprocess.Popen(
        [binary, "--config", config, files],
        stdin=slave,
        stdout=slave,
        stderr=slave,
        close_fds=True,
        env={**os.environ, "TERM": "xterm-256color", "COLORTERM": "truecolor"},
    )
    os.close(slave)
    chunks = []
    start = time.monotonic()
    screen = Screen(WIDTH, HEIGHT)

    def drain(until):
        while time.monotonic() < until:
            ready, _, _ = select.select([master], [], [], max(0.0, until - time.monotonic()))
            if not ready:
                break
            try:
                data = os.read(master, 1 << 20)
            except OSError:
                return
            if not data:
                return
            chunks.append((time.monotonic() - start, data))

    drain(time.monotonic() + 3.0)
    burst_start = time.monotonic() - start
    down = b"\x1b[<65;100;20M"
    up = b"\x1b[<64;100;20M"
    for _ in range(24):
        os.write(master, down)
        time.sleep(0.008)
    burst_end = time.monotonic() - start
    drain(time.monotonic() + 0.5)
    settle_at = time.monotonic() - start
    pre_quit = len(b"".join(data for _, data in chunks))
    os.write(master, b"\x11")
    drain(time.monotonic() + 0.5)
    child.wait(timeout=5)

    raw = b"".join(data for _, data in chunks)
    exit_at = raw.find(b"\x1b[?1049l")
    screen.feed(raw[:exit_at if exit_at >= 0 else pre_quit])
    with open(os.path.join(OUT, "capture.bin"), "wb") as handle:
        handle.write(raw)
    with open(os.path.join(OUT, "chunks.txt"), "w") as handle:
        for at, data in chunks:
            handle.write(f"{at:.6f} {len(data)}\n")
    with open(os.path.join(OUT, "screen.txt"), "w") as handle:
        handle.write(screen.text())

    rows = [tuple(map(float, line.split())) for line in open(os.path.join(OUT, "chunks.txt"))]
    offsets = []
    total = 0
    for at, count in rows:
        offsets.append((total, at))
        total += int(count)

    def time_at(offset):
        for start_offset, at in offsets:
            if start_offset > offset:
                return at
        return rows[-1][0]

    starts = [index for index in range(len(raw)) if raw.startswith(b"\x1b[?2026h", index)]
    ends = [index for index in range(len(raw)) if raw.startswith(b"\x1b[?2026l", index)]
    durations = []
    for begin in starts:
        end = next((candidate for candidate in ends if candidate > begin), None)
        if end is not None:
            durations.append((time_at(end) - time_at(begin)) * 1000)
    drain_starts = [start for start in starts if time_at(start) >= burst_end]
    window_start = time_at(drain_starts[0]) if drain_starts else burst_end
    window_end = window_start + 0.20
    drain_starts = [start for start in drain_starts if time_at(start) <= window_end]
    fps = 0.0
    if len(drain_starts) > 1:
        span = time_at(drain_starts[-1]) - time_at(drain_starts[0])
        fps = (len(drain_starts) - 1) / span if span > 0 else 0.0
    drain_durations = [
        (time_at(end) - time_at(begin)) * 1000
        for begin, end in zip(starts, ends)
        if window_start <= time_at(begin) <= window_end
    ] or [0.0]

    screen_text = screen.text()
    stats = re.findall(r"Frame: (\d+(?:\.\d+)?)ms", screen_text)
    callbacks = re.findall(r"Frame Callback: (\d+(?:\.\d+)?)ms", screen_text)
    body = screen.text().splitlines()[2:HEIGHT - 2]
    labels = [index + 3 for index, row in enumerate(body) if re.search(r"f\d{5}\.txt", row)]
    blank = [index + 3 for index, row in enumerate(body) if len(row[25:].strip()) == 0]
    print(f"entries={ENTRIES} size={WIDTH}x{HEIGHT} burst={burst_start:.3f}-{burst_end:.3f} settle={settle_at:.3f}")
    print(f"chunks={len(chunks)} bytes={len(raw)} drain_frames={len(drain_starts)} drain_fps={fps:.1f}")
    print(f"drain_frame_ms min/avg/max={min(drain_durations):.1f}/{sum(drain_durations) / len(drain_durations):.1f}/{max(drain_durations):.1f}")
    print(f"overlay_paint_ms={stats[-3:]} overlay_callback_ms={callbacks[-3:]}")
    print(f"label_rows={len(labels)} blank_rows={len(blank)} first_labels={labels[:6]}")


if __name__ == "__main__":
    main()