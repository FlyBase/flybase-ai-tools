#!/usr/bin/env python3
from hashlib import sha256
from html import escape
import json
from pathlib import Path
import sqlite3
from tempfile import TemporaryDirectory
import unittest
from zipfile import ZipFile

from build_report_bibliography import BASE_ARCHIVES, build


def page(owner, papers, groups):
    return (f'FlyBase ID</div><div class="field">{owner}</div><div id="pubs_json" '
            f'data-pubs="{escape(json.dumps(papers))}" data-pub-types="{escape(json.dumps(groups))}"/>')


class BibliographyBuildTests(unittest.TestCase):
    def test_release_index_and_rejected_inputs(self):
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            manifest = root / "manifest.json"
            out = root / "index.sqlite"
            paper = dict(id="FBrf0000001", title='A & B', miniref="Test", year=2021, type="paper")
            groups = [dict(name=k, displayName=k, count=1) for k in ("all", "paper", "representative")]
            spec = {}
            for cl in sorted(BASE_ARCHIVES):
                file = root / (cl + ".zip")
                with ZipFile(file, "w") as archive:
                    for n in (1, 2):
                        ident = f"{cl}{n:07}"
                        archive.writestr(ident + ".tx", page(ident, [paper, dict(paper, type="representative")], groups))
                spec[cl] = dict(sha256=sha256(file.read_bytes()).hexdigest(), reports=2)
            def save():
                manifest.write_text(json.dumps({"release": "FB2026_03", "archives": spec}))
            save()
            build(root, manifest, "FB2026_03", out)
            with sqlite3.connect(out.as_uri() + "?mode=ro", uri=True) as db:
                self.assertEqual(db.execute("SELECT count(*) FROM owners").fetchone(), (10,))
                self.assertEqual(db.execute("SELECT count(*) FROM bundles").fetchone(), (1,))
                self.assertEqual(db.execute("SELECT count(*) FROM members").fetchone(), (3,))
                rows = [json.loads(r[0]) for r in db.execute("SELECT row_json FROM citations ORDER BY id")]
                self.assertEqual(rows, [paper, dict(paper, type="representative")])
            with self.assertRaises(FileExistsError):
                build(root, manifest, "FB2026_03", out)
            bad = root / "bad.sqlite"
            for archive_name, owners in {"FBsf": ["FBsf0000000001"], "FBtp": ["FBmc0000001", "FBms0000001", "FBtp0000001"]}.items():
                file = root / (archive_name + ".zip")
                with ZipFile(file, "w") as archive:
                    for owner in owners:
                        archive.writestr(owner + ".tx", page(owner, [paper, dict(paper, type="representative")], groups))
                spec[archive_name] = dict(sha256=sha256(file.read_bytes()).hexdigest(), reports=len(owners))
            save()
            expanded = root / "expanded.sqlite"
            build(root, manifest, "FB2026_03", expanded)
            with sqlite3.connect(expanded.as_uri() + "?mode=ro", uri=True) as db:
                self.assertEqual(db.execute("SELECT count(*) FROM owners").fetchone(), (14,))
                self.assertEqual(db.execute("SELECT count(*) FROM bundles").fetchone(), (1,))
            for unsupported in (set(spec) - {"FBgn"}, set(spec) | {"FBig"}):
                manifest.write_text(json.dumps({"release": "FB2026_03", "archives": dict.fromkeys(unsupported)}))
                with self.assertRaisesRegex(ValueError, "five base archives"):
                    build(root, manifest, "FB2026_03", root / "invalid.sqlite")
            cl = "FBba"
            file = root / (cl + ".zip")
            for pubs, group_list, reported_owner in [
                ([paper, paper], groups, cl + "0000001"),
                ([paper], groups, cl + "0000001"),
                ([dict(paper, type="representative")], groups, cl + "0000001"),
                ([paper], groups, cl + "0000002"),
            ]:
                with ZipFile(file, "w") as archive:
                    archive.writestr(cl + "0000001.tx", page(reported_owner, pubs, group_list))
                spec[cl] = dict(sha256=sha256(file.read_bytes()).hexdigest(), reports=1)
                save()
                with self.assertRaises(ValueError):
                    build(root, manifest, "FB2026_03", bad)
                self.assertFalse(bad.exists())
            spec[cl]["sha256"] = "0" * 64
            save()
            with self.assertRaisesRegex(ValueError, "digest"):
                build(root, manifest, "FB2026_03", bad)


if __name__ == "__main__":
    unittest.main()
