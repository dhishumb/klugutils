#!/usr/bin/env python3
"""Measure how *this* terminal advances the cursor for the glyphs kludge draws.

Run it in the same terminal pane you run kludge in (ghostty, zellij, …):

    python3 scripts/termprobe.py

For each glyph it prints the glyph, asks the terminal where the cursor
landed (CPR, ESC[6n) and compares that with the one-column advance
ratatui assumes. Anything marked WIDE or ZERO is a glyph that shifts
every row it appears on. It finishes by drawing two small boxes so a
misdraw is visible at a glance.
"""
import os
import re
import sys
import termios
import tty
import unicodedata

GLYPHS = [
    ("space", " "), ("a", "a"), ("box │", "│"), ("box ─", "─"), ("box ┌", "┌"),
    ("mid dot ·", "·"), ("arrow →", "→"), ("guide │ (same as box)", "│"),
    ("ellipsis …", "…"), ("em dash —", "—"), ("tri ▾", "▾"),
    ("tri ▸", "▸"), ("tri ▶", "▶"), ("circle ●", "●"), ("branch ⎇", "⎇"),
    ("check ✓", "✓"), ("return ⏎", "⏎"), ("pause ⏸", "⏸"),
    ("block ▏", "▏"), ("block ▌", "▌"), ("bullet •", "•"),
    ("é", "é"), ("naïve ï", "ï"), ("folder 📁", "\U0001f4c1"),
    ("braille ⠋", "⠋"), ("∑", "∑"), ("⚠", "⚠"), ("tab \\t", "\t"),
]


def cpr(fd):
    sys.stdout.write("\x1b[6n")
    sys.stdout.flush()
    buf = b""
    while not buf.endswith(b"R"):
        buf += os.read(fd, 1)
        if len(buf) > 32:
            break
    m = re.search(rb"\x1b\[(\d+);(\d+)R", buf)
    return (int(m.group(1)), int(m.group(2))) if m else (0, 0)


def main():
    if not sys.stdin.isatty() or not sys.stdout.isatty():
        print("needs a real terminal: run it directly in the pane, not through a pipe")
        return 1
    fd = sys.stdin.fileno()
    old = termios.tcgetattr(fd)
    print(f"TERM={os.environ.get('TERM')} TERM_PROGRAM={os.environ.get('TERM_PROGRAM')} "
          f"ZELLIJ={os.environ.get('ZELLIJ')} LANG={os.environ.get('LANG')}")
    print(f"{'glyph':26} {'codepoint':>10} {'EAW':>4} {'advance':>8}  verdict")
    rows = []
    try:
        tty.setraw(fd)
        for name, g in GLYPHS:
            sys.stdout.write("\r\x1b[2K")
            _, c0 = cpr(fd)
            sys.stdout.write(g)
            sys.stdout.flush()
            _, c1 = cpr(fd)
            rows.append((name, g, c1 - c0))
    finally:
        termios.tcsetattr(fd, termios.TCSADRAIN, old)
    sys.stdout.write("\r\x1b[2K")
    for name, g, adv in rows:
        cp = f"U+{ord(g):04X}"
        eaw = unicodedata.east_asian_width(g)
        expect = 2 if g == "\U0001f4c1" else 1
        verdict = "ok" if adv == expect else ("WIDE" if adv > expect else "ZERO/NARROW")
        if g == "\t":
            verdict = f"tab stop (+{adv})"
        print(f"{name:26} {cp:>10} {eaw:>4} {adv:>8}  {verdict}")
    print()
    print("Boxes (both should be closed rectangles with aligned right edges):")
    inner = "│" + "···let x = 1;   …  ⎇ main  ▾  →" + " " * 4 + "│"
    w = len(inner) - 2
    print("┌" + "─" * w + "┐")
    print(inner)
    print("│" + "|".ljust(w) + "│")
    print("└" + "─" * w + "┘")
    return 0


if __name__ == "__main__":
    sys.exit(main())
