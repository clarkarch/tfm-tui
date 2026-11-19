#!/usr/bin/env python3
"""Summarize kitty graphics frames from the pty capture."""
import re, sys

data = open(sys.argv[1], "rb").read()
events_file = sys.argv[2] if len(sys.argv) > 2 else None

# find all APC kitty frames
frames = []
for m in re.finditer(rb"\x1b_G([^\x1b]*)\x1b\\", data):
    body = m.group(1)
    ctrl, _, payload = body.partition(b";")
    fields = dict()
    for kv in ctrl.split(b","):
        k, _, v = kv.partition(b"=")
        fields[k.decode()] = v.decode()
    frames.append((m.start(), fields, len(payload)))

markers = []
if events_file:
    for line in open(events_file):
        parts = line.split(None, 2)
        if len(parts) == 3 and parts[1] == "note":
            markers.append(parts[2].strip())

# We cannot map byte offsets to times directly; instead print sequence with
# approximate phase boundaries found by searching for the marker-adjacent output.
print(f"total kitty frames: {len(frames)}")
transmits = [f for f in frames if f[1].get("a") == "t" or ("s" in f[1] and "a" not in f[1])]
placements = [f for f in frames if f[1].get("a") == "p"]
deletes = [f for f in frames if f[1].get("a") == "d"]
queries = [f for f in frames if f[1].get("a") == "q"]
print(f"transmits: {len(transmits)}  placements: {len(placements)}  deletes: {len(deletes)}  queries: {len(queries)}")
print("\n--- transmit sizes (s x v), image id, offset ---")
for off, f, plen in transmits[:80]:
    print(f"off={off:8} i={f.get('i','?'):>4} s={f.get('s','?'):>4} v={f.get('v','?'):>4} f={f.get('f','?')} payload={plen} m={f.get('m','0')}")
print("\n--- placements ---")
for off, f, plen in placements[:120]:
    print(f"off={off:8} i={f.get('i','?'):>4} p={f.get('p','?'):>4} c={f.get('c','?'):>3} r={f.get('r','?'):>3} x={f.get('x','?'):>3} y={f.get('y','?'):>3} X={f.get('X','?')} o={f.get('o','?')}")
print("\n--- deletes ---")
for off, f, plen in deletes[:80]:
    print(f"off={off:8} i={f.get('i','?'):>4} p={f.get('p','?'):>4} d={f.get('d','?')}")
