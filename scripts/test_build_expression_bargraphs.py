"""Exercise the release manifest and non-destructive publication contract."""

import hashlib
import json
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
import unittest

import build_expression_bargraphs as builder


class BuildRelease(unittest.TestCase):
    def test_verified_build_and_refused_replacements(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source, definitions, manifest, output = [
                root / name
                for name in ("data.db", "defs.json", "manifest.json", "index.sqlite")
            ]
            rows = []
            for key in builder.STUDIES:
                row = dict(
                    Category_ID="example",
                    Category_Name="sample",
                    Expression_Value="0",
                    BinID=1,
                )
                if key == "/expression/flycellatlas":
                    row["Spread_Value"] = 0
                rows.append(
                    key
                    + "/FBgn0000001\t"
                    + json.dumps({"FBgn": "FBgn0000001", "expression": [row]})
                )
            subprocess.run(
                [
                    "perl",
                    "-MDB_File",
                    "-MFcntl=O_CREAT,O_RDWR",
                    "-e",
                    'tie %h,"DB_File",$ARGV[0],O_CREAT|O_RDWR,0600,$DB_HASH or die $!; '
                    "while (<STDIN>) {chomp; ($k,$v)=split(/\\t/,$_,2); $h{$k}=$v} untie %h;",
                    str(source),
                ],
                input="\n".join(rows) + "\n",
                text=True,
                check=True,
            )
            defs = {
                key: {
                    "bins": [{"min": 0}],
                    "metadata": {"project": "test"},
                    "pairs": {},
                }
                for key in builder.STUDIES
            }
            definitions.write_text(json.dumps(defs))
            manifest.write_text(
                json.dumps(
                    {
                        "release": "FB2026_03",
                        "source_sha256": hashlib.sha256(
                            source.read_bytes()
                        ).hexdigest(),
                        "metadata_sha256": hashlib.sha256(
                            definitions.read_bytes()
                        ).hexdigest(),
                    }
                )
            )
            cmd = [
                sys.executable,
                builder.__file__,
                "--manifest",
                str(manifest),
                "--source",
                str(source),
                "--metadata",
                str(definitions),
                "--release",
                "FB2026_03",
                "--output",
                str(output),
            ]
            subprocess.run(cmd, check=True)
            db = sqlite3.connect(output)
            try:
                self.assertEqual(
                    db.execute("SELECT count(*) FROM profiles").fetchone()[0], 5
                )
                row = json.loads(
                    db.execute(
                        "SELECT items FROM profiles WHERE section='flycellatlas'"
                    ).fetchone()[0]
                )[0]
                self.assertEqual((row["value"], row["percent_expressing"]), (0, 0))
            finally:
                db.close()
            self.assertTrue(output.stat().st_mode & 0o004)
            self.assertNotEqual(subprocess.run(cmd, capture_output=True).returncode, 0)
            output.unlink()
            definitions.write_text("{}")
            self.assertNotEqual(subprocess.run(cmd, capture_output=True).returncode, 0)
            self.assertFalse(output.exists())
