"""Build the MCP's template catalog from a FlyBase release query-ui directory."""

import argparse
import hashlib
import json
import re
from pathlib import Path


MAX_TEMPLATE_ID_BYTES = 32


def template_catalog(root):
    manifest = json.loads((root / "query-ui.json").read_bytes())
    if (manifest["scope"] != "complete-query-ui" or manifest["complete"] is not True
            or not re.fullmatch(r"FB[0-9]{4}_[0-9]{2}", manifest["release"])):
        raise ValueError("expected a complete FlyBase release query-ui manifest")
    templates = {}
    for entry in manifest["files"]:
        path = entry["file"]
        if not path.startswith("templates/"):
            continue
        if not re.fullmatch(r"templates/[1-9][0-9]*\.template", path):
            raise ValueError(f"unexpected template filename {path!r}")
        name = path.split("/")[1]
        if len(name) > MAX_TEMPLATE_ID_BYTES:
            raise ValueError(f"template filename too long {path!r}")
        raw = (root / path).read_bytes()
        if (name in templates or len(raw) != entry["bytes"]
                or hashlib.sha256(raw).hexdigest() != entry["sha256"]):
            raise ValueError(f"duplicate or mismatched template {name}")
        text = raw.decode("utf-8")
        target, description, keywords = "", "", set()
        for line in re.split(r"[\r\n]", text):
            key, delim, value = line.partition("=")
            if not delim:
                continue
            key = key.lower()
            if key == "target" and re.fullmatch("fb[a-z]{2}", value.lower()):
                target = value.lower()
            elif key == "description":
                description = re.sub(r"</?[bi]>", "", value)
            elif key in {"keyword", "keywords"}:
                for part in re.split(r"[,;\t]", value):
                    words = re.findall(r"[^ \t\r\n\f\v]+", part)
                    if words:
                        keywords.add("_".join(words))
        if not target or not description:
            raise ValueError(f"missing target or description in {name}")
        templates[name] = dict(target=target, description=description,
                               keywords=sorted(keywords), query_text=text)
    if not templates or len(templates) != manifest["template_count"]:
        raise ValueError("incomplete template catalog")
    return {"release": manifest["release"], "templates": templates}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--query-ui", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    catalog = template_catalog(args.query_ui)
    args.output.write_text(json.dumps(catalog, indent=2, ensure_ascii=False, sort_keys=True) + "\n",
                           encoding="utf-8")
