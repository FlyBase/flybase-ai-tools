#!/usr/bin/env python3
"""Build the offline curated-expression index from a released FlyBase gene report archive."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import sqlite3
import tempfile
from zipfile import BadZipFile, ZipFile

from lxml import html


CATEGORIES = ("transcript", "polypeptide", "reporter")
GROUPS = {"Additional Descriptive Data": "description", "Marker for": "marker",
          "Subcellular Localization": "localization"}
GENE_ID = re.compile(rb'FlyBase ID\s*</div><div class="col-sm-4 col-sm-height">(FBgn[0-9]{7})</div>')
REPORT_LINK = re.compile(r"/reports/([a-zA-Z][a-zA-Z0-9]*:?[0-9]+)(?:\.html)?")
SECTION_START = b'<div class="row" id="transcript_expression">'
SECTION_END = b'<div class="row" id="ht_data">'
MAX_MEMBER_BYTES = 64 * 1024 * 1024
MAX_ROW_BYTES = 240 * 1024


def display(node):
    # Block boundaries separate notes and localization terms. Inline markup such
    # as superscripts in reporter symbols must stay attached to the symbol.
    pieces = []

    def visit(element):
        if not isinstance(element.tag, str):
            return
        boundary = element.tag in ("div", "p", "br", "li")
        if boundary:
            pieces.append(" ")
        pieces.append(element.text or "")
        for child in element:
            visit(child)
            pieces.append(child.tail or "")
        if boundary:
            pieces.append(" ")

    visit(node)
    return " ".join("".join(pieces).split())


def links(node):
    result = []
    for anchor in node.iter("a"):
        match = REPORT_LINK.fullmatch(anchor.get("href", ""))
        if match:
            result.append({"id": match[1], "label": display(anchor)})
    return result


def value(node):
    return {"text": display(node), "links": links(node)}


def publications(node):
    result = links(node)
    if any(not re.fullmatch(r"FBrf[0-9]{7}", item["id"]) for item in result):
        raise ValueError("unexpected report ID in reference column")
    return result


def has_class(node, name):
    return name in node.get("class", "").split()


def pair(node):
    if len(node) != 2:
        raise ValueError("expected two data columns")
    return node[0], node[1]


def expression_rows(section, category):
    group = None
    reporters = []
    if len(section) != 1 or not has_class(section[0], "col-xs-12"):
        raise ValueError("unrecognized curated expression section")
    for row in section[0]:
        if has_class(row, "datarow"):
            if group != "localization":
                raise ValueError("unexpected evidence table")
            for term_group in row:
                term, evidence = pair(term_group[0])
                for record in evidence:
                    detail, refs = pair(record)
                    yield {"category": category, "kind": group, "term": value(term),
                           "evidence": value(detail), "references": publications(refs)}
            continue
        if not len(row):
            raise ValueError("unexpected empty report row")
        if has_class(row[0], "col-xs-3"):
            stage, observations = pair(row)
            if not group or group in GROUPS.values() or not len(observations):
                raise ValueError("unexpected stage group")
            for record in observations:
                position, refs = pair(record)
                fields = {"reporters": reporters} if category == "reporter" else {"assay": group}
                yield {"category": category, "kind": "observation", **fields,
                       "stage": value(stage), "anatomy": value(position), "references": publications(refs)}
            continue
        header = row[0]
        if not has_class(header, "row-same-height") or not len(header):
            raise ValueError("unrecognized expression layout")
        if has_class(header[0], "subsection"):
            label = display(header[0])
            group = GROUPS.get(label, label)
            if category == "reporter":
                reporters = links(header[0])
                if not label.startswith("Reporter:") or (not reporters and label != "Reporter:"):
                    raise ValueError("unrecognized reporter heading")
            continue
        if has_class(header[0], "field_label"):
            if group not in GROUPS.values():
                if display(header[0]) != "Stage":
                    raise ValueError("unrecognized observation header")
                continue
            if len(header) == 1 and group == "localization":
                continue  # Column headings for the following GO evidence table.
            _, entries = pair(header)
            for entry in entries:
                data, refs = pair(entry)
                if group == "localization":
                    fields = {"term": value(data), "evidence": {"text": "", "links": []}}
                else:
                    fields = {"value": value(data)}
                yield {"category": category, "kind": group, **fields, "references": publications(refs)}
            continue
        raise ValueError("unrecognized curated expression row")


def gene_rows(raw, gene_id):
    identity = GENE_ID.search(raw)
    if not identity or identity[1].decode() != gene_id:
        raise ValueError("gene ID does not match archive member")
    start = raw.find(SECTION_START)
    if start == -1:
        # Several classes of gene reports have no Expression Data section.
        if any(marker in raw for marker in (b'id="expression_sub"', b'id="polypeptide_expression"',
                                            b'id="reporter_expression"', b'id="transcript_expression"')):
            raise ValueError("incomplete expression section")
        return
    end = raw.find(SECTION_END, start)
    if end == -1:
        raise ValueError("missing end of curated expression section")
    fragment = html.fragment_fromstring(raw[start:end], create_parent="div",
                                        parser=html.HTMLParser(encoding="UTF-8", no_network=True))
    for category in CATEGORIES:
        sections = fragment.xpath('.//div[@id=$key]', key=category + "_expression")
        if len(sections) != 1:
            raise ValueError(f"missing or duplicated {category} expression")
        yield from expression_rows(sections[0], category)


def populate(db, archive):
    db.executescript("""
        CREATE TABLE metadata(key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
        CREATE TABLE genes(gene_id TEXT PRIMARY KEY) WITHOUT ROWID;
        CREATE TABLE expression(gene_id TEXT NOT NULL REFERENCES genes(gene_id), ordinal INTEGER NOT NULL,
                                row_json TEXT NOT NULL, PRIMARY KEY(gene_id,ordinal)) WITHOUT ROWID;
    """)
    members = sorted(archive.infolist(), key=lambda item: item.filename)
    if not members:
        raise ValueError("empty gene report archive")
    for member in members:
        match = re.fullmatch(r"(FBgn[0-9]{7})\.tx", member.filename)
        if not match or member.file_size > MAX_MEMBER_BYTES:
            raise ValueError(f"unexpected archive member {member.filename}")
        identifier = match[1]
        try:
            db.execute("INSERT INTO genes VALUES (?)", (identifier,))
            for ordinal, row in enumerate(gene_rows(archive.read(member), identifier)):
                data = json.dumps(row, ensure_ascii=False, separators=(",", ":"))
                if len(data.encode()) > MAX_ROW_BYTES:
                    raise ValueError("expression row exceeds supported response size")
                db.execute("INSERT INTO expression VALUES (?,?,?)", (identifier, ordinal, data))
        except (IndexError, ValueError, sqlite3.IntegrityError) as error:
            raise ValueError(f"{identifier}: {error}") from error


def build(source, manifest_path, release, output):
    manifest = json.loads(manifest_path.read_text())
    if not re.fullmatch(r"FB[0-9]{4}_[0-9]{2}", release) or manifest["release"] != release:
        raise ValueError("source manifest release mismatch")
    digest = manifest["sha256"]
    if not isinstance(digest, str) or not re.fullmatch(r"[0-9a-f]{64}", digest):
        raise ValueError("invalid source archive digest")
    with source.open("rb") as stream:
        initial = os.fstat(stream.fileno())
        if type(manifest["bytes"]) is not int or initial.st_size != manifest["bytes"]:
            raise ValueError("gene archive size differs from source manifest")
        actual = hashlib.sha256()
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            actual.update(block)
        if actual.hexdigest() != digest:
            raise ValueError("gene archive SHA-256 differs from source manifest")
        fd, temporary = tempfile.mkstemp(prefix=".expression-", dir=output.parent)
        os.close(fd)
        try:
            db = sqlite3.connect(temporary)
            try:
                with db, ZipFile(stream) as archive:
                    populate(db, archive)
                    if os.fstat(stream.fileno()).st_ctime_ns != initial.st_ctime_ns:
                        raise ValueError("source archive changed during build")
                    db.executemany("INSERT INTO metadata VALUES (?,?)", [
                        ("release", release), ("schema_version", "1"), ("source_sha256", digest), ("complete", "true")])
                if db.execute("PRAGMA integrity_check").fetchall() != [("ok",)]:
                    raise ValueError("curated expression index failed integrity check")
            finally:
                db.close()
            os.chmod(temporary, 0o444)
            os.link(temporary, output)
        finally:
            os.unlink(temporary)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--archive", required=True, type=Path, help="released data/xslate/FBgn.zip")
    parser.add_argument("--source-manifest", required=True, type=Path,
                        help="trusted JSON with release, bytes, and sha256 for the gene report archive")
    parser.add_argument("--release", required=True)
    parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args()
    try:
        build(args.archive, args.source_manifest, args.release, args.output)
    except (OSError, ValueError, BadZipFile, KeyError, sqlite3.Error) as error:
        parser.exit(1, f"{error}\n")
