"""Check that the projection verifies its selected source rows before publication."""

import hashlib
import sqlite3
import subprocess
import sys
import tempfile
import unittest
from contextlib import closing
from pathlib import Path

import build_quicksearch_suggestions as builder


class QuickSearchSuggestions(unittest.TestCase):
    def test_projects_only_complete_verified_dictionaries(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source, output = root / "website.sqlite", root / "suggestions.sqlite"
            with closing(sqlite3.connect(source)) as db, db:
                db.executescript("""
                    CREATE TABLE metadata (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                    INSERT INTO metadata VALUES
                      ('schema','1'), ('release','FB2026_03'), ('scope','full-release'),
                      ('complete','true'), ('lookup_key_bytes','12');
                    CREATE TABLE dictionaries (
                        name TEXT PRIMARY KEY, raw BLOB, available INTEGER,
                        raw_sha256 TEXT, entries INTEGER
                    );
                    CREATE TABLE offsets (
                        dictionary TEXT, key BLOB, value BLOB, PRIMARY KEY (dictionary, key)
                    );
                """)
                for suffix in builder.DICTIONARIES:
                    name = f"indices/FBSQLdicts/{suffix}.full.dict"
                    raw = b"smo\tsmo\nDvir\\smoky\tDvir\\smoky\n"
                    digest = hashlib.sha256(raw).hexdigest()
                    db.execute("INSERT INTO dictionaries VALUES (?,?,1,?,2)", (name, raw, digest))
                    db.executemany(
                        "INSERT INTO offsets VALUES (?,?,?)",
                        [(name, b"smo", b"0"), (name, b"\\--smo", b"8")],
                    )
            command = [
                sys.executable, builder.__file__, "--source", str(source),
                "--release", "FB2026_03", "--output", str(output),
            ]
            subprocess.run(command, check=True, capture_output=True)
            with closing(sqlite3.connect(output)) as db:
                self.assertEqual(db.execute("SELECT count(*) FROM offsets").fetchone(), (18,))
            output.unlink()

            for mutation, error in (
                ("DELETE FROM offsets WHERE dictionary LIKE '%cv-GO.full.dict' AND key=x'736d6f'",
                 b"Incomplete dictionary"),
                ("UPDATE dictionaries SET raw=x'616263' WHERE name LIKE '%cv-GO.full.dict'",
                 b"Dictionary checksum"),
                ("UPDATE offsets SET value=zeroblob(1048577) WHERE dictionary LIKE '%cv-GO.full.dict'",
                 b"oversized lookup offset"),
                ("UPDATE offsets SET value=x'32' WHERE dictionary LIKE '%cv-GO.full.dict'",
                 b"does not start a dictionary row"),
            ):
                # A fresh clone of the same verified source isolates each mutation.
                mutated = root / "broken.sqlite"
                mutated.write_bytes(source.read_bytes())
                with closing(sqlite3.connect(mutated)) as db, db:
                    db.execute(mutation)
                result = subprocess.run(
                    [str(mutated) if arg == str(source) else arg for arg in command],
                    capture_output=True,
                )
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(error, result.stderr)
                self.assertFalse(output.exists())


if __name__ == "__main__":
    unittest.main()
