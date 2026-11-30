import tempfile
import unittest
import sqlite3
from unittest.mock import patch
from pathlib import Path

from build_term_memberships import FILES, build, memberships


class ReleaseMembershipTests(unittest.TestCase):
    def test_indexes_only_requested_entities_under_positive_single_terms(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "cvassobjects.cat"
            path.write_bytes(
                b"!GO:1\n FBgn0000001\n"
                b"GO:1\n FBgn0000002 FBrf0000001\n FBgg0000003\n"
                b"FBbt:2|FBdv:3\n FBim0000004\n"
                b"FBbt:2\n FBim0000005 FBim0000005-extra\n"
            )
            self.assertEqual(list(memberships(path)), [
                ("GO:1", "FBgn", "FBgn0000002"),
                ("GO:1", "FBgg", "FBgg0000003"),
                ("FBbt:2", "FBim", "FBim0000005"),
            ])

    def test_indexes_source_ids_without_dictionary_labels(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for filename in FILES[:2]:
                (root / filename).touch()
            (root / FILES[2]).write_bytes(
                b"GO:1\n FBgn0000001 FBgg0000002\n"
                b"FBbt:3\n FBim0000001\nFBbt:5\n FBal0000001\n"
                b"!FBbt:7\n FBim0000002\nFBbt:8|FBdv:9\n FBim0000002\n!FBbt:8|FBdv:9\n FBim0000003\n"
            )
            inputs = {"terms": [("GO:1",)], "children": [("FBbt:6", "FBbt:4")]}
            with patch("build_term_memberships.bdb_rows", side_effect=lambda path, table: inputs[table]):
                build(root, "FB2026_03", root / "data.sqlite")
            with patch("build_term_memberships.bdb_rows", return_value=[]):
                with self.assertRaisesRegex(ValueError, "empty release term dictionary"):
                    build(root, "FB2026_03", root / "data.sqlite")
            with sqlite3.connect(root / "data.sqlite") as db:
                self.assertEqual(set(row[0] for row in db.execute("select id from terms")),
                                 {"GO:1","FBbt:3","FBbt:4","FBbt:5","FBbt:6"})
                self.assertEqual(db.execute("select id from members where term='FBbt:3'").fetchall(),
                                 [("FBim0000001",)])


if __name__ == "__main__":
    unittest.main()
