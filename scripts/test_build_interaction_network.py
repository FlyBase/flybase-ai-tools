#!/usr/bin/env python3
"""Exercise interaction index projection and its release source guards."""

import hashlib
import sqlite3
import tempfile
import unittest
from contextlib import closing
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

from build_interaction_network import build


class InteractionNetworkBuildTests(unittest.TestCase):
    def test_projection_requires_pinned_complete_sources(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            args = SimpleNamespace(
                release="FB2026_03",
                output=root / "result.sqlite",
                statements=root / "interactions.cat",
                relationships=root / "crossrefs.cat",
                allowed=root / "allowlist.bdb",
                symbols=root / "maps.sqlite",
                statement_rows=4,
                allowed_rows=1,
            )
            args.statements.write_text(
                "FBgn0000001\tppi\t<fbsym>FBgn0000002</fbsym>, "
                "<fbsym>FBgn0000003</fbsym> / <fbsym>FBgn0000004</fbsym>\n"
                "FBal0000001\tenh+\ta phenotype of <fbsym>FBal0000002</fbsym> "
                "<cvterm>FBcv:0000001== dominant</cvterm> <cvterm>dominant</cvterm>\n"
                "FBal0000001\tenh+\ta phenotype of <fbsym>FBal0000002</fbsym> "
                "<cvterm>abnormal wing</cvterm>\n"
                "FBal0000001\tenh+\ta phenotype of <fbsym>FBal0000003</fbsym> "
                "<cvterm>wing</cvterm>\n"
            )
            relations = "FBgn0000001 FBal0000001\n    al:FBal0000002\n"
            args.relationships.write_text(relations)
            args.allowed.write_bytes(b"fixture for the Berkeley DB reader")
            with closing(sqlite3.connect(args.symbols)) as db:
                db.executescript("""
                    CREATE TABLE metadata(key TEXT, value TEXT);
                    INSERT INTO metadata VALUES ('schema','1'),('scope','full-release'),
                        ('complete','true'),('release','FB2026_03');
                    CREATE TABLE maps(source TEXT,id TEXT,value TEXT);
                """)

            def pin(name):
                raw = getattr(args, name).read_bytes()
                setattr(args, f"{name}_sha256", hashlib.sha256(raw).hexdigest())

            for name in ("statements", "relationships", "allowed", "symbols"):
                pin(name)
            with self.assertRaisesRegex(ValueError, "no symbols partition"):
                build(args)
            self.assertFalse(args.output.exists())

            with closing(sqlite3.connect(args.symbols)) as db, db:
                db.executemany(
                    "INSERT INTO maps VALUES ('symbols',?,?)",
                    [
                        ("FBgn0000002", "ordinary"),
                        ("utf8 FBgn0000003", "Dsim\\foreign"),
                        ("FBgn0000004", "split::fusion"),
                    ],
                )
            with self.assertRaisesRegex(ValueError, "SHA-256 pin"):
                build(args)
            pin("symbols")

            with patch(
                "build_interaction_network.subprocess.check_output",
                return_value="FBgn0000001enhFBgn0000002\n",
            ):
                args.relationships.write_text("FBgn0000001 FBrf0000001\n")
                pin("relationships")
                with self.assertRaisesRegex(ValueError, "associations is empty"):
                    build(args)
                self.assertFalse(args.output.exists())
                args.relationships.write_text(relations)
                pin("relationships")
                build(args)

            with closing(sqlite3.connect(args.output)) as db:
                self.assertEqual(
                    db.execute("SELECT * FROM neighbors ORDER BY id").fetchall(),
                    [
                        ("FBal0000001", "enh+", "FBal0000002"),
                        ("FBal0000001", "enh+", "FBal0000003"),
                        ("FBgn0000001", "ppi", "FBgn0000002"),
                    ],
                )
                self.assertEqual(
                    db.execute("SELECT * FROM associations ORDER BY target").fetchall(),
                    [("FBgn0000001", "FBal0000001"), ("FBgn0000001", "FBal0000002")],
                )
                self.assertEqual(
                    db.execute("SELECT label,count FROM features ORDER BY label").fetchall(),
                    [("abnormal wing", 1), ("dominant", 2), ("wing", 1)],
                )
                self.assertEqual(
                    db.execute("SELECT label,neighbor FROM qualified_neighbors ORDER BY label").fetchall(),
                    [
                        ("abnormal wing", "FBal0000002"),
                        ("dominant", "FBal0000002"),
                        ("wing", "FBal0000003"),
                    ],
                )


if __name__ == "__main__":
    unittest.main()
