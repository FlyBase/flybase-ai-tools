"""Bundle the website QueryBuilder field menu from a released query-ui directory."""

import argparse
import hashlib
import json
import re
from pathlib import Path


def field_catalog(root):
    manifest = json.loads((root / "query-ui.json").read_bytes())
    if (manifest["scope"] != "complete-query-ui" or manifest["complete"] is not True
            or not re.fullmatch(r"FB[0-9]{4}_[0-9]{2}", manifest["release"])):
        raise ValueError("expected a complete FlyBase query-ui release")
    entries = [entry for entry in manifest["files"] if entry["file"] == "fields.json"]
    raw = (root / "fields.json").read_bytes()
    if (len(entries) != 1 or len(raw) != entries[0]["bytes"]
            or hashlib.sha256(raw).hexdigest() != entries[0]["sha256"]):
        raise ValueError("fields.json does not match the release manifest")
    datasets = json.loads(raw)["datasets"]
    seen = set()
    for dataset in datasets:
        code = dataset["dataset"]
        fields = dataset["fields"]
        if not fields or code in seen or not re.fullmatch(r"[a-z]+", code):
            raise ValueError(f"invalid or duplicate dataset {code!r}")
        seen.add(code)
        if code == "upload":
            # The website substitutes the browser session for both identifiers.
            if (len(fields) != 1 or fields[0]["field"] != dataset["default"]
                    or fields[0]["name"] != "IDs" or fields[0]["type"] is not None):
                raise ValueError("unexpected website upload menu")
            dataset["default"] = None
            fields[0]["field"] = None
        else:
            ids = [entry["field"] for entry in fields]
            if (len(set(ids)) != len(ids) or not dataset["default"].startswith(code + "-")
                    or any(not field.startswith(code + "-") for field in ids)):
                raise ValueError(f"unexpected field identifiers for {code}")
    if not seen:
        raise ValueError("empty QueryBuilder field catalog")
    return {"release": manifest["release"], "datasets": datasets}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--query-ui", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    args.output.write_text(json.dumps(field_catalog(args.query_ui), ensure_ascii=False,
                                      indent=2) + "\n", encoding="utf-8")
