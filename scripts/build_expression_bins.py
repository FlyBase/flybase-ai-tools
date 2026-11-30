#!/usr/bin/env python3
"""Project full modENCODE expression similarity profiles from release-matched files."""
import argparse
import hashlib
import html
import json
from pathlib import Path
import re
from tempfile import TemporaryDirectory

DATASETS = {"development": ("stages", 30), "tissues": ("tissues", 29),
            "treatments": ("treatments", 25), "cell_lines": ("cells", 24)}


def dataset(raw, width):
    rows = iter(raw.decode().splitlines())
    labels = []
    for row in rows:
        if row.startswith('#'):
            break
        key, label = row.split('\t', 1)
        if key == f"{len(labels) + 1:02d}" and label:
            labels.append(html.unescape(label))
        elif not re.fullmatch(r"[0-9]{4}", key):
            raise ValueError(f"invalid sample {row}")
    if len(labels) != width:
        raise ValueError("expected full set of samples")
    for row in rows:
        if row.startswith('#'):
            break
        if not re.fullmatch(r"[0-9]+\t[0-9]+", row):
            raise ValueError("invalid expression header")
    profiles = {}
    for row in rows:
        gene, *values = row.split()
        if (not re.fullmatch(r"FBgn[0-9]{7}", gene) or gene in profiles or len(values) != width
                or any(v not in "12345678" or len(v) != 1 for v in values)):
            raise ValueError(f"invalid expression profile for {gene}")
        profiles[gene] = list(map(int, values))
    if not profiles:
        raise ValueError("no expression profiles")
    return {"samples": labels, "profiles": profiles}


def build(root, manifest, release, output):
    spec = json.loads(manifest.read_bytes())
    if spec["release"] != release or not re.fullmatch(r"FB[0-9]{4}_[0-9]{2}", release):
        raise ValueError("release manifest mismatch")
    datasets = {}
    for name, (suffix, width) in DATASETS.items():
        path = f"indices/arrays/expr_gensearch_{suffix}2.cat"
        raw = (root / path).read_bytes()
        if hashlib.sha256(raw).hexdigest() != spec["sha256"][path]:
            raise ValueError(f"release digest mismatch for {path}")
        datasets[f"modENCODE_{name}"] = dataset(raw, width)
    with TemporaryDirectory(dir=output.parent) as folder:
        tmp = Path(folder) / "bins.json"
        tmp.write_text(json.dumps({"release": release, "datasets": datasets}, separators=(",", ":")))
        tmp.chmod(0o644)
        tmp.replace(output)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("manifest", type=Path, help="JSON containing release and sha256 keyed by relative source path")
    parser.add_argument("release")
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    build(args.root, args.manifest, args.release, args.output)
