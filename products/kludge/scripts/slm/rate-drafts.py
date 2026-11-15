#!/usr/bin/env python3
"""Blind-rate the drafts of a `kludge slm eval --no-rate` file, later.

usage: python3 -I rate-drafts.py <evals/STAMP.json>
Commits set: each commit's files, the real message and the drafts. Chat set:
the question, the reference answer and its source. Tests set: the function
(and, for Python, whether the generated tests ran green). The drafts show as
A/B/C... (the file's own seeded labels; agent names are never printed until
the end); 1-3 per draft (3 right as it is, 2 small edits, 1 unusable). Saves
<STAMP>.rated.json beside it and prints the same summary as `slm eval`: per
agent mean, share of 3s, share of 2s+3s, p50 latency, and per size bucket
(commits) or per kind (chat: kludge / absent).
Ctrl-D stops early; ratings so far are kept.
"""
import json, subprocess, sys, statistics, os

def stat(repo, commit):
    try:
        return subprocess.run(["git", "-C", repo, "show", "--stat", "--format=", commit],
                              capture_output=True, text=True).stdout.rstrip()
    except Exception:
        return "(no stat)"

def main(path):
    d = json.load(open(path))
    kind = d.get("set", "commits")
    items, rated = d["items"], {}
    done = False
    for i, it in enumerate(items):
        if done:
            break
        if kind == "chat":
            print(f"\n=== {i+1} of {len(items)}: {it['id']} ({it['kind']}) ===")
            print("-- question --\n" + it["question"])
            print(f"-- reference answer ({it.get('source') or 'not in kludge'}) --\n" + it["reference"])
        elif kind == "tests":
            print(f"\n=== {i+1} of {len(items)}: {it['id']} ({it['lang']}) ===")
            print(f"-- function ({it['lang']}, {it['name']}) --\n" + it["code"].rstrip())
        else:
            print(f"\n=== {i+1} of {len(items)}: {os.path.basename(it['repo'])} {it['commit'][:8]} "
                  f"({it['changed_lines']} changed lines, {it['bucket']}) ===")
            print("-- files --\n" + stat(it["repo"], it["commit"]))
            print("-- reference (the real message) --\n" + it["reference"])
        for lab in sorted(it["labels"]):
            dr = it["drafts"][it["labels"][lab]]
            t = dr["text"].strip() or "(no draft)"
            if dr.get("pytest"):
                t += "\n  [pytest: " + dr["pytest"] + "]"
            print(f"-- {lab} --\n{t}")
        it["ratings"] = {}
        for lab in sorted(it["labels"]):
            for _ in range(3):
                try:
                    s = input(f"{lab}: ").strip()
                except EOFError:
                    done = True
                    break
                if s in ("1", "2", "3"):
                    it["ratings"][it["labels"][lab]] = int(s)
                    break
                print("  1, 2 or 3")
            if done:
                break
    agents = d["agents"]
    rows = []
    for a in agents:
        r = [it["ratings"][a] for it in items if a in it.get("ratings", {})]
        lat = [it["drafts"][a]["latency_ms"] for it in items if a in it["drafts"]]
        n = len(r)
        rows.append((a, n, sum(r)/n if n else 0, sum(x == 3 for x in r)/n if n else 0,
                     sum(x >= 2 for x in r)/n if n else 0,
                     statistics.median(lat)/1000 if lat else 0))
    print("\n%-22s %5s %5s %5s %6s %8s" % ("agent", "rated", "mean", "3s", "2s+3s", "p50"))
    for a, n, m, s3, s23, p in rows:
        print("%-22s %5d %5.2f %4.0f%% %5.0f%% %6.1f s" % (a, n, m, s3*100, s23*100, p))
    if kind == "commits":
        groups = [("bucket " + b, lambda it, b=b: it["bucket"] == b)
                  for b in ("1-50", "51-150", "151-300", "over 300")]
    elif kind == "chat":
        groups = [("kind " + k, lambda it, k=k: it["kind"] == k) for k in ("kludge", "absent")]
    else:
        groups = []
    for name, pick in groups:
        parts = []
        for a in agents:
            r = [it["ratings"][a] for it in items if pick(it) and a in it.get("ratings", {})]
            if r:
                parts.append("%s: n=%d 2s+3s %.0f%%" % (a, len(r), 100*sum(x >= 2 for x in r)/len(r)))
        if parts:
            print(f"  {name}: " + "; ".join(parts))
    out = path.replace(".json", ".rated.json")
    json.dump(d, open(out, "w"), indent=2)
    print("written", out)

if __name__ == "__main__":
    main(sys.argv[1])
