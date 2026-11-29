"""Verify source integrity and session-specific field handling for the website menu."""

import hashlib
import json
import tempfile
import unittest
from pathlib import Path

from build_query_field_catalog import field_catalog


class FieldCatalogTest(unittest.TestCase):
    def test_manifest_and_session_boundaries(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            session_id = "example-browser-session"
            source = {"datasets": [
                {"dataset": "go", "default": "go-id", "fields": [
                    {"field": "go-id", "name": "CV term", "type": "id"}]},
                {"dataset": "upload", "default": session_id, "fields": [
                    {"field": session_id, "name": "IDs", "type": None}]},
            ]}
            raw = json.dumps(source).encode()
            (root / "fields.json").write_bytes(raw)
            entry = {"file": "fields.json", "bytes": len(raw), "sha256": hashlib.sha256(raw).hexdigest()}
            manifest = {"scope": "complete-query-ui", "complete": True, "release": "FB2026_03",
                        "files": [entry]}
            (root / "query-ui.json").write_text(json.dumps(manifest))
            result = field_catalog(root)
            self.assertEqual(result["datasets"][0], source["datasets"][0])
            self.assertNotIn(session_id, json.dumps(result))
            self.assertIsNone(result["datasets"][1]["default"])
            self.assertIsNone(result["datasets"][1]["fields"][0]["field"])
            (root / "fields.json").write_bytes(raw.replace(b"CV term", b"cv term"))
            with self.assertRaisesRegex(ValueError, "manifest"):
                field_catalog(root)
            (root / "fields.json").write_bytes(raw)
            manifest["files"].append(entry)
            (root / "query-ui.json").write_text(json.dumps(manifest))
            with self.assertRaisesRegex(ValueError, "manifest"):
                field_catalog(root)


if __name__ == "__main__":
    unittest.main()
