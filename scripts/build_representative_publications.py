#!/usr/bin/env python3
"""Extract the ranked representative publications from the release's FBgn.zip."""
import argparse
import hashlib
from html import unescape
import json
from pathlib import Path
import re
import tempfile
from zipfile import ZipFile

OWNER = re.compile(rb'FlyBase ID\s*</div>\s*<div class="[^"]*">([^<]*)</div>')
MOUNT = re.compile(rb'<div\s+id="pubs_json"\s+data-pubs="([^"]*)"\s+data-pub-types="([^"]*)"\s*/?>')


def publications(owner, raw):
    identity = OWNER.search(raw)
    blocks = list(MOUNT.finditer(raw))
    if not identity or identity[1].strip() != owner.encode() or len(blocks) != 1:
        raise ValueError(f"{owner}: invalid report identity or publication data")
    pubs, categories = (json.loads(unescape(attr.decode())) for attr in blocks[0].groups())
    ids = [p["id"] for p in pubs if p["type"] == "representative"]
    counts = [c["count"] for c in categories if c["name"] == "representative"]
    all_ids = {p["id"] for p in pubs if p["type"] != "representative"}
    if (counts != [len(ids)] and not (counts == [] and not ids)
            or len(ids) != len(set(ids)) or not set(ids) <= all_ids
            or any(not re.fullmatch(r"FBrf[0-9]{7}", i) for i in ids)):
        raise ValueError(f"{owner}: invalid representative publications")
    return ids


def build(archive, release, sha256, output):
    if not re.fullmatch(r"FB[0-9]{4}_[0-9]{2}", release):
        raise ValueError("invalid FlyBase release identifier")
    genes = {}
    with archive.open("rb") as stream:
        if hashlib.file_digest(stream, "sha256").hexdigest() != sha256:
            raise ValueError("archive does not match supplied release digest")
        with ZipFile(stream) as reports:
            for entry in reports.infolist():
                match = re.fullmatch(r"(FBgn[0-9]{7})\.tx", entry.filename)
                if not match or match[1] in genes or entry.file_size > 64 * 1024 * 1024:
                    raise ValueError(f"unexpected report {entry.filename}")
                genes[match[1]] = publications(match[1], reports.read(entry))
    if not genes:
        raise ValueError("empty gene report archive")
    data = {"release": release, "gene_count": len(genes), "genes": genes}
    with tempfile.NamedTemporaryFile(dir=output.parent, mode="w", delete=False) as tmp:
        try:
            json.dump(data, tmp, separators=(",", ":"))
            tmp.close()
            Path(tmp.name).chmod(0o644)
            Path(tmp.name).replace(output)
        finally:
            Path(tmp.name).unlink(missing_ok=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("release")
    parser.add_argument("sha256", help="trusted SHA-256 for this release's archive")
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    build(args.archive, args.release, args.sha256, args.output)
