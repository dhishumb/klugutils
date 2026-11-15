"""Mix the slm datasets into one train / valid set (build-model.sh's step).

usage: mix-data.py <out dir> <seed> <mix> <label>=<dir>...

- Each <dir> holds train.jsonl and valid.jsonl (mlx-lm chat lines). Its
  label is `commits`, `chat` or `pr` (build-model.sh infers it from the
  dataset directory's name: `<stamp>-chat`, `<stamp>-pr`, else commits).
- The `chat` set's refusal lines (the assistant reply starts with "The
  excerpts I have don't cover that") are their own source, `absent`.
- <mix> is `chat=1,commits=1,pr=2,absent=0.5` (any subset; a missing source
  keeps weight 1; empty: every weight 1). A weight multiplies a source's
  train lines: 2 repeats every line twice, 0.5 keeps half (seeded), 1.5
  repeats all once and half again. valid.jsonl is never weighted.
- The lines are shuffled with the seed. The shares are printed, and a
  source under 15% of the mix is named on stderr.
"""
import json
import os
import random
import sys

REFUSAL = "The excerpts I have don't cover that"
SOURCES = ("commits", "chat", "pr", "absent")


def read(path):
    if not os.path.exists(path):
        return []
    with open(path, encoding="utf-8") as f:
        return [l if l.endswith("\n") else l + "\n" for l in f if l.strip()]


def is_refusal(line):
    try:
        msgs = json.loads(line)["messages"]
    except (ValueError, KeyError):
        return False
    return any(m.get("role") == "assistant" and m.get("content", "").lstrip().startswith(REFUSAL) for m in msgs)


def parse_mix(text):
    w = {s: 1.0 for s in SOURCES}
    for part in filter(None, (p.strip() for p in text.split(","))):
        name, _, val = part.partition("=")
        name = name.strip()
        if name not in SOURCES:
            sys.exit(f"--mix: `{name}` is not one of {', '.join(SOURCES)}")
        try:
            w[name] = float(val)
        except ValueError:
            sys.exit(f"--mix: `{part}` needs a number (chat=1.5)")
        if w[name] < 0:
            sys.exit(f"--mix: `{part}` is negative")
    return w


def weighted(lines, weight, rng):
    whole = int(weight)
    out = lines * whole
    frac = weight - whole
    if frac > 0 and lines:
        out += rng.sample(lines, round(frac * len(lines)))
    return out


def main():
    if len(sys.argv) < 5:
        sys.exit(__doc__)
    out, seed, mix = sys.argv[1], int(sys.argv[2]), parse_mix(sys.argv[3])
    sets = {s: {"train": [], "valid": []} for s in SOURCES}
    for arg in sys.argv[4:]:
        label, _, d = arg.partition("=")
        if label not in ("commits", "chat", "pr"):
            sys.exit(f"{arg}: the label is commits, chat or pr")
        for part in ("train", "valid"):
            for l in read(os.path.join(d, f"{part}.jsonl")):
                src = "absent" if label == "chat" and is_refusal(l) else label
                sets[src][part].append(l)
    rng = random.Random(seed)
    train, valid, counts = [], [], {}
    for s in SOURCES:
        t = weighted(sets[s]["train"], mix[s], rng)
        counts[s] = (len(sets[s]["train"]), len(t))
        train += t
        valid += sets[s]["valid"]
    rng.shuffle(train)
    rng.shuffle(valid)
    os.makedirs(out, exist_ok=True)
    for name, lines in (("train.jsonl", train), ("valid.jsonl", valid)):
        with open(os.path.join(out, name), "w", encoding="utf-8") as f:
            f.writelines(lines)
    total = max(len(train), 1)
    for s in SOURCES:
        have, used = counts[s]
        share = used / total
        print(f"mix: {s:8} {have:6} lines x {mix[s]:g} = {used:6}  ({share:.0%})", file=sys.stderr)
        if have and share < 0.15:
            print(f"mix: {s} is {share:.0%} of the mix, under 15%", file=sys.stderr)
    print(f"mix: train {len(train)} lines, valid {len(valid)} (seed {seed})", file=sys.stderr)


main()
