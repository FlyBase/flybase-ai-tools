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
    groups = {}
    for row in rows:
        if row.startswith('#'):
            break
        key, label = row.split('\t', 1)
        if key == f"{len(labels) + 1:02d}" and label:
            labels.append(html.unescape(label))
        elif re.fullmatch(r"[0-9]{4}", key) and label:
            first, last = int(key[:2]), int(key[2:])
            label = html.unescape(label)
            if not 1 <= first <= last <= width or label in groups:
                raise ValueError(f"invalid sample range {row}")
            groups[label] = [first, last]
        else:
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
    return {"samples": labels, "groups": groups, "profiles": profiles}


GROUP_SOURCE = "htdocs/js/rna-seq/rna-seq_profile_search.js"
GROUP_SERIES = {"cell.B": "cell_lines", "treatments": "treatments", "tissues": "tissues"}


def published_groups(raw, datasets):
    # Read the release's literal categories table without running site JavaScript.
    marker = "var modENCODE_categories_data = "
    script = raw.decode().split(marker)
    if len(script) != 2:
        raise ValueError("missing or ambiguous modENCODE categories table")
    literal = re.sub(r"^//[^\n]*|/\*.*?\*/", "", script[1], flags=re.M | re.S)
    series = json.loads(re.sub(r",\s*([}\]])", r"\1", literal.strip().rstrip(";")))
    for suffix, name in GROUP_SERIES.items():
        rows = series[f"modENCODE_mRNA-Seq_{suffix}"]
        ds = datasets[f"modENCODE_{name}"]
        if len(rows) != len(ds["samples"]):
            raise ValueError(f"group/sample width mismatch for {name}")
        groups = {}
        for position, row in enumerate(rows, 1):
            for field in ("group1", "group2"):
                if row.get(field):
                    groups.setdefault(row[field], []).append(position)
        for label, members in groups.items():
            if members != list(range(members[0], members[-1] + 1)):
                raise ValueError(f"non-contiguous group {label}")
            ds["groups"][label] = [members[0], members[-1]]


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
    if GROUP_SOURCE in spec["sha256"]:
        raw = (root / GROUP_SOURCE).read_bytes()
        if hashlib.sha256(raw).hexdigest() != spec["sha256"][GROUP_SOURCE]:
            raise ValueError("release digest mismatch for group definitions")
        published_groups(raw, datasets)
    else:
        import warnings
        warnings.warn("No release group-definition digest supplied. Only matrix-header groups are indexed.", stacklevel=2)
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
