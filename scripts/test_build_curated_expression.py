import hashlib
import io
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch
import warnings
from zipfile import ZipFile

from build_curated_expression import build, gene_rows, populate


GENE = "FBgn0000001"
EMPTY_GENE = "FBgn0000002"
RELEASE = "FB2026_03"


def identity(gene):
    return f'<div>FlyBase ID</div><div class="col-sm-4 col-sm-height">{gene}</div>'


def group(label):
    return f'<div class="row"><div class="row-same-height"><div class="subsection">{label}</div></div></div>'


def link(identifier, label):
    return f'<a href="/reports/{identifier}">{label}</a>'


REF = link("FBrf0000001.html", "Smith et al.,  2001")
STAGE = link("FBdv:0000001", "stage A") + " -- " + link("FBdv:0000002", "stage B")
ANATOMY = link("FBbt:0000003", "tissue") + "<div>• " + link("GO:0000004", "nucleus") + "</div>"
OBS = (f'<div class="row"><div class="col-xs-3">{STAGE}</div><div class="col-xs-9">'
       f'<div class="row row-striped"><div>{ANATOMY}</div><div>{REF}</div></div></div></div>')


def section(category, rows):
    return f'<div class="row" id="{category}_expression"><div class="col-xs-12">{rows}</div></div>'


def source_record():
    reports = link("FBtp0000001.html", "P{a<sup>+</sup>}") + " " + link("FBti0000002", "B")
    term = link("GO:0000005", "membrane")
    # Two evidence rows have the same term but distinct source references.
    localization = ('<div class="datarow"><div class="row border1"><div class="row-same-height">'
                    f'<div>located_in {term}</div><div><div><div>assay one</div><div>{REF}</div></div>'
                    '<div><div>assay two</div><div></div></div></div></div></div></div>')
    return (identity(GENE)
            + section("transcript", group("in situ") + OBS)
            + section("polypeptide", group("Subcellular Localization") + localization)
            + section("reporter", group("Reporter: " + reports) + OBS + group("Reporter:") + OBS)
            + '<div class="row" id="ht_data"></div>').encode()


class CuratedExpressionTests(unittest.TestCase):
    def test_rows_preserve_joint_reporters_assays_and_evidence(self):
        transcript, first, second, joint, unnamed = list(gene_rows(source_record(), GENE))
        self.assertEqual(transcript["assay"], "in situ")
        self.assertEqual(transcript["stage"]["text"], "stage A -- stage B")
        self.assertEqual(transcript["anatomy"], {"text": "tissue • nucleus", "links": [
            {"id": "FBbt:0000003", "label": "tissue"}, {"id": "GO:0000004", "label": "nucleus"}]})
        self.assertEqual(first["term"]["text"], "located_in membrane")
        self.assertEqual(first["references"], [{"id": "FBrf0000001", "label": "Smith et al., 2001"}])
        self.assertEqual(second["references"], [])
        self.assertEqual(second["evidence"]["text"], "assay two")
        self.assertEqual(joint["reporters"], [{"id": "FBtp0000001", "label": "P{a+}"},
                                             {"id": "FBti0000002", "label": "B"}])
        self.assertEqual(unnamed["reporters"], [])
        self.assertEqual(unnamed["references"], first["references"])

    def test_field_labels_and_citations_for_separate_observations(self):
        def field(label, content):
            return (f'<div class="row"><div class="row-same-height"><div class="field_label">{label}</div>'
                    f'<div>{content}</div></div></div>')

        def cells(left, right):
            return f'<div class="row"><div>{left}</div><div>{right}</div></div>'

        second_ref = link("FBrf0000002", "Jones, 1990")
        entries = cells("one tissue", REF) + cells("other tissue", second_ref)
        stage = f'<div class="row"><div class="col-xs-3">adult</div><div>{entries}</div></div>'
        titles = "<div>Tissue/Position (including subcellular localization)</div><div>Reference</div>"
        transcript = (group("Additional Descriptive Data") + field("", cells("Free text", REF))
                      + group("Marker for") + field("", cells(link("FBbt:0000001", "brain"), REF))
                      + group("Subcellular Localization") + field("CV Term", cells("cytoplasm", second_ref)))
        protein = (group("western blot") + field("Stage", titles) + stage
                   + group("Subcellular Localization")
                   + '<div><div class="row-same-height"><div class="field_label">'
                     '<div>CV Term</div><div>Evidence</div><div>References</div></div></div></div>'
                   + '<div class="datarow"></div>')
        raw = (identity(GENE) + section("transcript", transcript) + section("polypeptide", protein)
               + section("reporter", "") + '<div class="row" id="ht_data"></div>').encode()
        note, marker, localization, one, other = list(gene_rows(raw, GENE))
        self.assertEqual((note["kind"], note["value"]["text"]), ("description", "Free text"))
        self.assertEqual((marker["kind"], marker["value"]["links"][0]["id"]), ("marker", "FBbt:0000001"))
        self.assertEqual(localization["term"]["text"], "cytoplasm")
        self.assertEqual(localization["evidence"], {"text": "", "links": []})
        self.assertEqual((one["assay"], one["category"], one["stage"]["text"]),
                         ("western blot", "polypeptide", "adult"))
        self.assertEqual(one["references"][0]["id"], "FBrf0000001")
        self.assertEqual(other["references"][0]["id"], "FBrf0000002")
        self.assertEqual(other["anatomy"]["text"], "other tissue")

    def test_rejects_partially_recognized_attributions_and_layouts(self):
        for old, new in [
            (REF.encode(), b"unknown source"),
            (REF.encode(), REF.encode() + b", another paper"),
            (b"/reports/FBrf0000001.html", b"/other/FBrf0000001.html"),
            (b"/reports/FBrf0000001.html", b"/reports/FBgn0000001"),
            (b"Reporter: <a", b"Reporter: additional unlinked reporter + <a"),
            (b"/reports/FBti0000002", b"/other/FBti0000002"),
            (b'<div class="datarow">', b'<div class="datarow">unexpected content'),
            (b'<div>located_in', b'<div>extra column</div><div>located_in'),
            (b'<div class="subsection">in situ</div>', b'<div class="subsection">in situ</div><div>extra</div>'),
            (b'id="transcript_expression"', b'id="different_start"'),
        ]:
            with self.subTest(old=old, new=new), self.assertRaises(ValueError):
                list(gene_rows(source_record().replace(old, new), GENE))

    def test_publication_is_pinned_complete_immutable_and_no_clobber(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            archive, manifest, output = (root / name for name in ("FBgn.zip", "source.json", "index.sqlite"))
            with ZipFile(archive, "w") as source:
                source.writestr(f"{GENE}.tx", source_record())
                source.writestr(f"{EMPTY_GENE}.tx", identity(EMPTY_GENE))

            def pin():
                manifest.write_text(json.dumps({"release": RELEASE, "bytes": archive.stat().st_size,
                                                "sha256": hashlib.sha256(archive.read_bytes()).hexdigest()}))

            pin()
            with self.assertRaisesRegex(ValueError, "release mismatch"):
                build(archive, manifest, "FB2000_01", output)
            with ZipFile(archive, "a") as source:
                source.comment = b"changed"
            with self.assertRaisesRegex(ValueError, "size differs"):
                build(archive, manifest, RELEASE, output)
            pin()
            data = json.loads(manifest.read_text())
            manifest.write_text(json.dumps(dict(data, sha256="0" * 64)))
            with self.assertRaisesRegex(ValueError, "SHA-256"):
                build(archive, manifest, RELEASE, output)
            pin()
            build(archive, manifest, RELEASE, output)
            self.assertEqual(output.stat().st_mode & 0o777, 0o444)
            db = sqlite3.connect(f"{output.as_uri()}?mode=ro", uri=True)
            try:
                self.assertEqual(db.execute("SELECT * FROM genes ORDER BY gene_id").fetchall(),
                                 [(GENE,), (EMPTY_GENE,)])
                self.assertEqual(db.execute("SELECT ordinal FROM expression WHERE gene_id=? ORDER BY ordinal",
                                            (GENE,)).fetchall(), [(n,) for n in range(5)])
                self.assertEqual(dict(db.execute("SELECT * FROM metadata")), {
                    "release": RELEASE, "schema_version": "1", "complete": "true", "source_sha256": data["sha256"]})
                self.assertEqual(db.execute("SELECT count(*) FROM expression WHERE gene_id=?",
                                            (EMPTY_GENE,)).fetchone(), (0,))
                saved = db.execute("SELECT row_json FROM expression WHERE gene_id=? ORDER BY ordinal", (GENE,))
                self.assertEqual([json.loads(row) for row, in saved], list(gene_rows(source_record(), GENE)))
            finally:
                db.close()
            with self.assertRaises(FileExistsError):
                build(archive, manifest, RELEASE, output)
            output.unlink()
            with ZipFile(archive, "a") as source:
                source.writestr("FBgn0000003.tx", source_record())
            pin()
            with self.assertRaisesRegex(ValueError, "gene ID does not match"):
                build(archive, manifest, RELEASE, output)
            self.assertFalse(output.exists())
            self.assertEqual(list(root.glob(".expression-*")), [])

    def test_rejects_incomplete_or_oversized_archive_data(self):
        with tempfile.TemporaryDirectory() as folder:
            archive = Path(folder, "FBgn.zip")

            def check(members, expected):
                with ZipFile(archive, "w") as source, warnings.catch_warnings():
                    warnings.filterwarnings("ignore", message="Duplicate name:")
                    for member in members:
                        source.writestr(member, source_record())
                db = sqlite3.connect(":memory:")
                try:
                    with ZipFile(archive) as source, self.assertRaisesRegex(ValueError, expected):
                        populate(db, source)
                finally:
                    db.close()

            member = f"{GENE}.tx"
            check([], "empty")
            check(["notes.txt"], "unexpected archive member")
            check([member, member], "UNIQUE")
            with patch("build_curated_expression.MAX_MEMBER_BYTES", 10):
                check([member], "unexpected archive member")
            with patch("build_curated_expression.MAX_ROW_BYTES", 10):
                check([member], "supported response size")
            db = sqlite3.connect(":memory:")
            try:
                with ZipFile(archive) as source, patch.object(source, "open", return_value=io.BytesIO(b"short")):
                    with self.assertRaisesRegex(ValueError, "unexpected uncompressed gene report size"):
                        populate(db, source)
            finally:
                db.close()

    def test_declared_member_is_read_with_bounded_lookahead(self):
        data = source_record()
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder, "FBgn.zip")
            with ZipFile(path, "w") as archive:
                archive.writestr(f"{GENE}.tx", data)
            db = sqlite3.connect(":memory:")
            try:
                stream = io.BytesIO(data + b"long")
                with (ZipFile(path) as archive, patch.object(stream, "read", wraps=stream.read) as read,
                      patch.object(archive, "open", return_value=stream),
                      patch("build_curated_expression.MAX_MEMBER_BYTES", len(data))):
                    with self.assertRaisesRegex(ValueError, "uncompressed gene report size"):
                        populate(db, archive)
                    read.assert_called_once_with(len(data) + 1)
            finally:
                db.close()

    def test_nonregular_source_and_mid_build_change_do_not_publish(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            fifo, archive, manifest, output = (root / name for name in ("input-pipe", "gene.zip", "pin", "index"))
            os.mkfifo(fifo)
            with ZipFile(archive, "w") as source:
                source.writestr(f"{GENE}.tx", source_record())
            data = archive.read_bytes()
            manifest.write_text(json.dumps(dict(release=RELEASE, bytes=len(data), sha256=hashlib.sha256(data).hexdigest())))
            proc = subprocess.run([sys.executable, "-B", str(Path(__file__).with_name("build_curated_expression.py")),
                                   "--archive", str(fifo), "--source-manifest", str(manifest), "--release", RELEASE,
                                   "--output", str(output)], capture_output=True, timeout=5, text=True)
            self.assertEqual(proc.returncode, 1)
            self.assertIn("expected a regular gene report archive", proc.stderr)

            def change_source_timestamp(db, source):
                populate(db, source)
                info = archive.stat()
                os.utime(archive, ns=(info.st_atime_ns, info.st_mtime_ns + 1_000_000_000))

            with patch("build_curated_expression.populate", side_effect=change_source_timestamp):
                with self.assertRaisesRegex(ValueError, "source archive changed during build"):
                    build(archive, manifest, RELEASE, output)
            self.assertFalse(output.exists())
            self.assertEqual(list(root.glob(".expression-*")), [])

    def test_rejects_missing_sections(self):
        with self.assertRaisesRegex(ValueError, "missing or duplicated"):
            list(gene_rows(source_record().replace(b'id="polypeptide_expression"', b'id="missing"'), GENE))
        with self.assertRaisesRegex(ValueError, "missing end"):
            list(gene_rows(source_record().replace(b'id="ht_data"', b'id="missing"'), GENE))


if __name__ == "__main__":
    unittest.main()
