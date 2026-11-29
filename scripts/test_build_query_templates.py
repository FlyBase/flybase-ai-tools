import hashlib
import json
from pathlib import Path
import tempfile
import unittest

from build_query_templates import template_catalog


class QueryTemplateCatalog(unittest.TestCase):
    def test_verifies_source_and_preserves_query_text(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "templates").mkdir()
            raw = (b"target=fbal\r\nKEYWORD=Body part, Stage\r\nTARGET=fbgn\r\n"
                   b"keywords=Body   part; Gene\r\ndescription=<b>Length</b> <100\r\n")
            (root / "templates/1.template").write_bytes(raw)
            entry = {"file": "templates/1.template", "bytes": len(raw),
                     "sha256": hashlib.sha256(raw).hexdigest()}
            manifest = {"release": "FB2026_03", "scope": "complete-query-ui", "complete": True,
                        "template_count": 1, "files": [entry]}
            path = root / "query-ui.json"
            path.write_text(json.dumps(manifest))
            template = template_catalog(root)["templates"]["1.template"]
            self.assertEqual(template["query_text"].encode(), raw)
            self.assertEqual(template["keywords"], ["Body_part", "Gene", "Stage"])
            self.assertEqual(template["description"], "Length <100")
            self.assertEqual(template["target"], "fbgn")
            for change in (
                {"complete": False}, {"template_count": 2}, {"files": [entry, entry]},
                {"files": [dict(entry, sha256="0" * 64)]},
                {"files": [dict(entry, file="templates/../1.template")]},
                {"files": [dict(entry, file="templates/" + "1" * 24 + ".template")]},
            ):
                with self.subTest(change=change):
                    path.write_text(json.dumps(manifest | change))
                    with self.assertRaises(ValueError):
                        template_catalog(root)


if __name__ == "__main__":
    unittest.main()
