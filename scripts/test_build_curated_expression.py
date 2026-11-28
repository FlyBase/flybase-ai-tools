import hashlib
import json
from pathlib import Path
import sqlite3
import tempfile
import unittest
from zipfile import ZipFile

from build_curated_expression import build, gene_rows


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
                self.assertEqual(dict(db.execute("SELECT * FROM metadata"))["complete"], "true")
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

    def test_rejects_missing_sections(self):
        with self.assertRaisesRegex(ValueError, "missing or duplicated"):
            list(gene_rows(source_record().replace(b'id="polypeptide_expression"', b'id="missing"'), GENE))
        with self.assertRaisesRegex(ValueError, "missing end"):
            list(gene_rows(source_record().replace(b'id="ht_data"', b'id="missing"'), GENE))


if __name__ == "__main__":
    unittest.main()
