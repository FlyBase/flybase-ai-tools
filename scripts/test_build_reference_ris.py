import gzip
import hashlib
import sqlite3
import tempfile
import unittest
import zlib
from argparse import Namespace
from contextlib import closing
from pathlib import Path

from build_reference_ris import AUTHORS, FIELDS, PUBS, build

RELEASE = "FB2026_03"
PUBLICATION = "FBrf0000001"
ORPHAN = "FBrf0000002"


def dump_table(table, row):
    name = table.decode()
    columns = sorted(FIELDS[table])
    schema = ",\n".join(f"  `{column}` text" for column in columns)
    values = ",".join(f"'{row[column]}'" if column in row else "NULL" for column in columns)
    return f"CREATE TABLE `{name}` (\n{schema}\n);\nINSERT INTO `{name}` VALUES ({values});\nUNLOCK TABLES;\n"


class ReferenceRisBuildTests(unittest.TestCase):
    def test_completeness_rejects_orphan_authors_even_when_counts_match(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            source, output = root / "references.sql.gz", root / "references.sqlite"
            args = Namespace(dump=source, release=RELEASE, publications=1, authors=1, output=output)
            publications = dump_table(PUBS, {"fbid_key": PUBLICATION, "publication_type": "paper"})
            for author_key in (ORPHAN, PUBLICATION):
                authors = dump_table(AUTHORS, {
                    "fbid_key": author_key, "fbrank": "1", "surname": "Example", "givennames": "A.",
                })
                source.write_bytes(gzip.compress((
                    f"-- Host: local    Database: {RELEASE}\n" + publications + authors
                ).encode()))
                args.dump_sha256 = hashlib.sha256(source.read_bytes()).hexdigest()
                if author_key == ORPHAN:
                    with self.assertRaisesRegex(ValueError, ORPHAN):
                        build(args)
                    self.assertFalse(output.exists())
                else:
                    build(args)
                    with closing(sqlite3.connect(output)) as db:
                        record = db.execute("SELECT id,body FROM ris").fetchone()
                        self.assertEqual(record[0], PUBLICATION)
                        self.assertIn(b"AU  - Example, A.\n", zlib.decompress(record[1]))


if __name__ == "__main__":
    unittest.main()
