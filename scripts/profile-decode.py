#!/usr/bin/env python3
"""Categorize macOS `sample` output of a decode run into decoder cost buckets.

Leaf-attributed: each sample charges the deepest frame only. The decode thread
is identified by oxideav frames; harness and idle threads are excluded.
Usage: python3 scripts/profile-decode.py sample.txt [more.txt...]
"""
import re
import sys
from collections import Counter

def v0_short(mangled):
    m = re.search(r"C[a-zA-Z0-9]{15,17}_(.*)", mangled)
    if not m:
        return mangled[:80]
    rest = m.group(1)
    parts = []
    i = 0
    while i < len(rest) and len(parts) < 4:
        lm = re.match(r"(\d+)", rest[i:])
        if not lm:
            break
        n = int(lm.group(1))
        i += len(lm.group(1))
        parts.append(rest[i:i+n])
        i += n
    return "::".join(parts) if parts else mangled[:80]

def parse_sample(path):
    lines = open(path).read().splitlines()
    pat = re.compile(r"^([+!|: ]*)(\d+)\s+(.*?)\s*(?:\+\s+\d+\s+\[0x[0-9a-f]+\])?\s*$")
    threadpat = re.compile(r"^\s+(\d+)\s+Thread_\d+(.*)$")
    threads = {}
    current = None
    for line in lines:
        tm = threadpat.match(line)
        if tm:
            current = (tm.group(2).strip() or "unnamed")[:50]
            threads.setdefault(current, [])
            continue
        m = pat.match(line)
        if m and current is not None:
            threads[current].append((len(m.group(1)), int(m.group(2)), m.group(3).strip()))
    return threads

def norm_func(func):
    func = re.sub(r"\s*\+\s+[\d,\.\s]*\s*\[0x[0-9a-f,\s]*\]$", "", func)
    func = re.sub(r"\s*\(in [^)]+\)", "", func)
    return func.strip()

# Order matters: first match wins. deblock before reconstruct because
# reconstruct.rs contains the deblock orchestration functions.
CATS = [
    ("entropy", re.compile(r"cabac|cavlc|bitstream|macroblock_layer|slice_header|slice_data|exp_golomb|BitReader")),
    ("deblocking", re.compile(r"deblock")),
    ("interpolation", re.compile(r"oxideav_h264::mc|oxideav_h2642mc|inter_pred|mv_deriv")),
    ("reconstruction", re.compile(r"reconstruct|transform|intra_pred|scaling_list|sp_transform")),
    ("publication", re.compile(r"frame_thread|dpb_output|publish")),
    ("allocation", re.compile(r"malloc|free|calloc|realloc|xzm_|alloc")),
    ("synchronization", re.compile(r"mutex|condvar|parking|semaphore|ulock|psynch")),
    ("copies", re.compile(r"memmove|memcpy|memset|bzero")),
]

def analyze(path):
    threads = parse_sample(path)
    best = None
    for name, entries in threads.items():
        if any('oxideav' in f for _, _, f in entries):
            best = entries
            break
    if best is None:
        return None
    leaves = Counter()
    for i, (col, count, func) in enumerate(best):
        deeper = i + 1 < len(best) and best[i + 1][0] > col
        if not deeper and count:
            leaves[norm_func(func)] += count
    total = sum(leaves.values())
    buckets = Counter()
    detail = {}
    for func, count in leaves.items():
        short = v0_short(func) if func.startswith("_R") else func
        cat = "other"
        for name, pat in CATS:
            if pat.search(short) or pat.search(func):
                cat = name
                break
        buckets[cat] += count
        detail.setdefault(cat, Counter())[short] += count
    return total, buckets, detail

def main():
    merged = Counter()
    merged_detail = {}
    merged_total = 0
    for path in sys.argv[1:]:
        out = analyze(path)
        if out is None:
            print(f"{path}: no decode thread found")
            continue
        total, buckets, detail = out
        merged_total += total
        for cat, count in buckets.items():
            merged[cat] += count
        for cat, funcs in detail.items():
            merged_detail.setdefault(cat, Counter()).update(funcs)
        print(f"=== {path}: decode-thread samples {total}")
        for cat, count in buckets.most_common():
            print(f"  {cat:15s} {100.0*count/total:5.1f}%")
    if len(sys.argv) > 2 and merged_total:
        print(f"\n=== merged: {merged_total} samples")
        for cat, count in merged.most_common():
            print(f"  {cat:15s} {100.0*count/merged_total:5.1f}%")
            for func, fc in merged_detail[cat].most_common(3):
                print(f"      {100.0*fc/merged_total:4.1f}%  {func[:85]}")

if __name__ == "__main__":
    main()
