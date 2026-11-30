import json
from pathlib import Path
import tempfile
import unittest

from build_region_signal_index import native_tracks


class NativeSignalTracksTest(unittest.TestCase):
    def test_catalog_requires_configured_tracks_and_sample_file_mapping(self):
        config = "[tracks.example]\ndatadir = /data/TopoView/example/\nsubsetsorder = MAX\n  embryo_plus\n"
        catalog = {
            "release": "FB2026_03",
            "sources": {"m": {"directory": "example"}},
            "tracks": {"example": {"source": "m", "samples": {"embryo_plus": "embryo.wig"}}},
        }
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "catalog.json"
            path.write_text(json.dumps(catalog))
            self.assertEqual(native_tracks(path, "FB2026_03", config)["example"]["samples"],
                             {"embryo_plus": "embryo.wig"})
            catalog["tracks"]["example"]["samples"] = ["embryo_plus"]
            path.write_text(json.dumps(catalog))
            with self.assertRaisesRegex(ValueError, "Invalid native sample mapping"):
                native_tracks(path, "FB2026_03", config)
            catalog.update(sources={}, tracks={})
            path.write_text(json.dumps(catalog))
            with self.assertRaisesRegex(ValueError, "configured selectors differ"):
                native_tracks(path, "FB2026_03", config)


if __name__ == "__main__":
    unittest.main()
