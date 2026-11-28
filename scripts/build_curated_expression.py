#!/usr/bin/env python3
"""Build the offline curated-expression index from a released FlyBase gene report archive."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import sqlite3
import stat
import tempfile
from zipfile import BadZipFile, ZipFile
from zlib import error as ZlibError

from lxml import etree, html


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


def attributed_links(node, id_pattern, surrounding_pattern):
    items = links(node)
    surrounding = "".join(node.xpath(".//text()[not(ancestor::a)]")).strip()
    if (len(items) != len(list(node.iter("a"))) or not re.fullmatch(surrounding_pattern, surrounding)
            or any(not re.fullmatch(id_pattern, item["id"]) for item in items)):
        raise ValueError("unrecognized publication or reporter attribution")
    return items


def publications(node):
    return attributed_links(node, r"FBrf[0-9]{7}", r"[\s(),;]*")


def has_class(node, name):
    return name in node.get("class", "").split()


def require_container(node):
    # These elements group cells. Text belongs in individual cells, including
    # when an empty collection is explicitly shown by the website.
    if (node.text or "").strip() or any((child.tail or "").strip() for child in node):
        raise ValueError("unexpected text outside expression cells")


def pair(node):
    require_container(node)
    if len(node) != 2:
        raise ValueError("expected two data columns")
    return node[0], node[1]


def expression_rows(section, category):
    group = None
    reporters = []
    if len(section) != 1 or not has_class(section[0], "col-xs-12"):
        raise ValueError("unrecognized curated expression section")
    require_container(section)
    require_container(section[0])
    for row in section[0]:
        require_container(row)
        if has_class(row, "datarow"):
            if group != "localization":
                raise ValueError("unexpected evidence table")
            for term_group in row:
                require_container(term_group)
                if len(term_group) != 1 or not has_class(term_group[0], "row-same-height"):
                    raise ValueError("unrecognized localization term group")
                term, evidence = pair(term_group[0])
                require_container(evidence)
                if not len(evidence):
                    raise ValueError("missing localization evidence rows")
                for record in evidence:
                    detail, refs = pair(record)
                    yield {"category": category, "kind": group, "term": value(term),
                           "evidence": value(detail), "references": publications(refs)}
            continue
        if not len(row):
            raise ValueError("unexpected empty report row")
        if has_class(row[0], "col-xs-3"):
            stage, observations = pair(row)
            require_container(observations)
            if not group or group in GROUPS.values() or not len(observations):
                raise ValueError("unexpected stage group")
            for record in observations:
                position, refs = pair(record)
                fields = {"reporters": reporters} if category == "reporter" else {"assay": group}
                yield {"category": category, "kind": "observation", **fields,
                       "stage": value(stage), "anatomy": value(position), "references": publications(refs)}
            continue
        header = row[0]
        require_container(header)
        if len(row) != 1 or not has_class(header, "row-same-height") or not len(header):
            raise ValueError("unrecognized expression layout")
        if has_class(header[0], "subsection"):
            label = display(header[0])
            if len(header) != 1 or not label:
                raise ValueError("unrecognized expression subsection heading")
            group = GROUPS.get(label, label)
            if category == "reporter":
                reporters = attributed_links(header[0], r"FB(?:tp|ti)[0-9]{7}", r"Reporter:[\s,;&+/-]*")
            continue
        if has_class(header[0], "field_label"):
            if group not in GROUPS.values():
                left, right = pair(header)
                if (display(left) != "Stage" or display(right)
                        != "Tissue/Position (including subcellular localization) Reference"):
                    raise ValueError("unrecognized observation header")
                continue
            if len(header) == 1 and group == "localization":
                if display(header[0]) != "CV Term Evidence References":
                    raise ValueError("unrecognized localization evidence heading")
                continue
            left, entries = pair(header)
            if display(left) != ("CV Term" if group == "localization" else ""):
                raise ValueError("unrecognized curated expression field label")
            require_container(entries)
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
                                        parser=html.HTMLParser(encoding="UTF-8", no_network=True, remove_comments=True))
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
            with archive.open(member) as entry:
                raw = entry.read(MAX_MEMBER_BYTES + 1)
            if len(raw) != member.file_size or len(raw) > MAX_MEMBER_BYTES:
                raise ValueError("unexpected uncompressed gene report size")
            for ordinal, row in enumerate(gene_rows(raw, identifier)):
                data = json.dumps(row, ensure_ascii=False, separators=(",", ":"))
                if len(data.encode()) > MAX_ROW_BYTES:
                    raise ValueError("expression row exceeds supported response size")
                db.execute("INSERT INTO expression VALUES (?,?,?)", (identifier, ordinal, data))
        except (BadZipFile, EOFError, IndexError, RuntimeError, ValueError,
                ZlibError, etree.LxmlError, sqlite3.IntegrityError) as error:
            raise ValueError(f"{identifier}: {error}") from error


def build(source, manifest_path, release, output):
    manifest = json.loads(manifest_path.read_text())
    if not isinstance(manifest, dict):
        raise ValueError("expected a JSON source manifest object")
    if not re.fullmatch(r"FB[0-9]{4}_[0-9]{2}", release) or manifest["release"] != release:
        raise ValueError("source manifest release mismatch")
    digest = manifest["sha256"]
    if not isinstance(digest, str) or not re.fullmatch(r"[0-9a-f]{64}", digest):
        raise ValueError("invalid source archive digest")
    if os.path.lexists(output):
        raise FileExistsError(output)

    def file_identity(st):
        return st.st_dev, st.st_ino, st.st_size, st.st_mtime_ns, st.st_ctime_ns

    with os.fdopen(os.open(source, os.O_RDONLY | os.O_NONBLOCK), "rb") as stream:
        initial = os.fstat(stream.fileno())
        if not stat.S_ISREG(initial.st_mode):
            raise ValueError("expected a regular gene report archive")
        if type(manifest["bytes"]) is not int or initial.st_size != manifest["bytes"]:
            raise ValueError("gene archive size differs from source manifest")
        actual = hashlib.sha256()
        hashed = 0
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            actual.update(block)
            hashed += len(block)
        if hashed != initial.st_size or actual.hexdigest() != digest:
            raise ValueError("gene archive SHA-256 differs from source manifest")
        fd, temporary = tempfile.mkstemp(prefix=".expression-", dir=output.parent)
        os.close(fd)
        try:
            db = sqlite3.connect(temporary)
            try:
                with db, ZipFile(stream) as archive:
                    populate(db, archive)
                    if file_identity(os.fstat(stream.fileno())) != file_identity(initial):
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
