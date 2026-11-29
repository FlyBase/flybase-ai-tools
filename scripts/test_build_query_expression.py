#!/usr/bin/env python3
"""Test source validation for the release-native expression sidecar."""
from contextlib import closing
from pathlib import Path
import sqlite3
from tempfile import TemporaryDirectory
import unittest

from build_query_expression import sealed_species_path, terms


class ExpressionSourceTest(unittest.TestCase):
    def test_terms_keep_positions_and_reject_unqueryable_tokens(self):
        self.assertEqual(
            list(terms(b"| 1 FBdv:00005336 | 3 FBbt:00003624 | 4  | 7 MI:0494 |")),
            [(1, "FBdv:00005336"), (3, "FBbt:00003624"), (7, "MI:0494")],
        )
        for token in [b"3 GO:0005737", b"3 FBbt:0003624", b"7 MI:000494"]:
            with self.subTest(token=token), self.assertRaisesRegex(ValueError, "unsupported expression term"):
                list(terms(b"| " + token + b" |"))

    def test_species_source_must_be_sealed_at_both_paths(self):
        with TemporaryDirectory() as directory:
            source = Path(directory) / "species.sqlite"
            link = source.with_name("species-link.sqlite")
            with closing(sqlite3.connect(source)) as db:
                db.execute("CREATE TABLE members(id)")
                db.commit()
                link.symlink_to(source)
                self.assertEqual(sealed_species_path(link), source)

                alias_journal = link.with_name(link.name + "-journal")
                alias_journal.symlink_to(link.with_name("missing-journal"))
                with self.assertRaisesRegex(ValueError, "SQLite sidecar"):
                    sealed_species_path(link)
                alias_journal.unlink()

                self.assertEqual(db.execute("PRAGMA journal_mode=WAL").fetchone(), ("wal",))
                db.execute("INSERT INTO members VALUES ('FBgn0000055')")
                db.commit()
                with self.assertRaisesRegex(ValueError, "SQLite sidecar"):
                    sealed_species_path(link)
            self.assertFalse(source.with_name(source.name + "-wal").exists())
            with self.assertRaisesRegex(ValueError, "rollback-mode SQLite file"):
                sealed_species_path(link)


if __name__ == "__main__":
    unittest.main()
