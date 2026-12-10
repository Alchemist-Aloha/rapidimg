#!/usr/bin/env python3
"""Median launch-to-first-image (ms) per viewer and image, with a bootstrap 95% CI of the
median and the IQR, from bench.sh JSONL. usage: summarize.py OUT.jsonl"""
import json, random, statistics as st, sys
from collections import defaultdict

rows = [json.loads(l) for l in open(sys.argv[1]) if l.strip()]
rows = [r for r in rows if not r.get("warmup")]
cells, fails = defaultdict(list), defaultdict(int)
for r in rows:
    k = (r["img"], r["viewer"])
    if r.get("image") is None:
        fails[k] += 1
    else:
        cells[k].append((r["map"], r["image"]))
viewers = sorted({r["viewer"] for r in rows}, key=lambda v: [r["viewer"] for r in rows].index(v))
imgs = list(dict.fromkeys(r["img"] for r in rows))
random.seed(1)

def ci(xs):
    meds = sorted(st.median(random.choices(xs, k=len(xs))) for _ in range(2000))
    return meds[50], meds[1949]

def q(xs):
    qs = st.quantiles(xs, n=4) if len(xs) > 1 else [xs[0]] * 3
    return qs[0], qs[2]

print("## first image on screen (ms from spawn): median [95% CI] (IQR), n")
print("| image | " + " | ".join(viewers) + " |")
print("|---|" + "---|" * len(viewers))
for im in imgs:
    out = []
    for v in viewers:
        xs = [i for _, i in cells[(im, v)]]
        if not xs:
            out.append(f"failed ×{fails[(im, v)]}")
            continue
        lo, hi = ci(xs); a, b = q(xs)
        f = f", {fails[(im, v)]} failed" if fails[(im, v)] else ""
        out.append(f"**{st.median(xs):.0f}** [{lo:.0f}–{hi:.0f}] ({a:.0f}–{b:.0f}), n={len(xs)}{f}")
    print(f"| {im.split('/')[-1]} | " + " | ".join(out) + " |")
print()
print("## window first visible (map, ms): median")
print("| image | " + " | ".join(viewers) + " |")
print("|---|" + "---|" * len(viewers))
for im in imgs:
    print(f"| {im.split('/')[-1]} | " + " | ".join(
        f"{st.median([m for m, _ in cells[(im, v)]]):.0f}" if cells[(im, v)] else "—" for v in viewers) + " |")
