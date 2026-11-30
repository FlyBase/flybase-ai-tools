import hashlib
from html import escape
import json
from pathlib import Path
import tempfile
import unittest
import zipfile

from build_representative_publications import build, publications


def report(owner, ids):
    ordinary = [{"type": "paper", "id": ref} for ref in sorted(set(ids))]
    pubs = ordinary + [{"type": "representative", "id": ref} for ref in ids]
    counts = [{"name": "representative", "count": len(ids)}] if ids else []
    return (f'FlyBase ID</div><div class="id">{owner}</div>'
            f'<div id="pubs_json" data-pubs="{escape(json.dumps(pubs))}" '
            f'data-pub-types="{escape(json.dumps(counts))}">').encode()


class RepresentativePapers(unittest.TestCase):
    def test_build_and_fail_closed(self):
        gene, empty = "FBgn0000001", "FBgn0000002"
        ids = ["FBrf0000022", "FBrf0000011"]
        with tempfile.TemporaryDirectory() as td:
            archive, output = Path(td) / "FBgn.zip", Path(td) / "papers.json"
            with zipfile.ZipFile(archive, "w") as z:
                for owner, entries in [(gene, ids), (empty, [])]:
                    z.writestr(f"{owner}.tx", report(owner, entries))
            digest = hashlib.sha256(archive.read_bytes()).hexdigest()
            build(archive, "FB2026_03", digest, output)
            self.assertEqual(json.loads(output.read_bytes())["genes"], {gene: ids, empty: []})
            self.assertTrue(output.stat().st_mode & 0o004)
            with self.assertRaises(ValueError):
                build(archive, "FB2026_03", "0" * 64, output)
        for bad in (report(empty, ids), report(gene, ids + ids), b""):
            with self.assertRaises(ValueError):
                publications(gene, bad)


if __name__ == "__main__":
    unittest.main()
