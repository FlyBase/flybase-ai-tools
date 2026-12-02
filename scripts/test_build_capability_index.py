#!/usr/bin/env python3
"""Unit tests for build_capability_index.py."""
from __future__ import annotations

import json
import math
import struct
import tempfile
import unittest
from pathlib import Path

import build_capability_index as builder


SAMPLE_CATALOG = [
    {
        "key": "tool.get_orthologs",
        "title": "Find human orthologs via DIOPT",
        "category": "Homology and disease",
        "tool": "get_orthologs",
        "selectors": "{}",
        "inputScope": "gene symbol or FBgn",
        "description": "Find human and model-organism orthologs for a Drosophila gene.",
        "topics": ["orthology", "DIOPT"],
        "shape": "dedicated tool",
    },
    {
        "key": "batch.complementation",
        "title": "Allele complementation rows",
        "category": "Reports and exports",
        "tool": "batch_download",
        "selectors": {"mode": "precomputed_files", "files": ["allele_complementation"]},
        "inputScope": "FBal",
        "description": "Retrieve allele complementation data in batch.",
        "topics": ["alleles"],
        "shape": "batch rows",
    },
]


class BuildCapabilityIndexTest(unittest.TestCase):
    def test_lexical_build_and_coverage_checks(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            cat_path = root / "catalog.json"
            cat_path.write_text(json.dumps(SAMPLE_CATALOG), encoding="utf-8")
            out_dir = root / "idx"

            manifest = builder.build_index(
                catalog_in=cat_path,
                out_dir=out_dir,
                release="FB2026_03",
                model="lexical-only",
                alpha=0.70,
                min_cosine_threshold=0.56,
                expected_tools={"get_orthologs", "batch_download", "find_capabilities", "get_help"},
            )
            self.assertEqual(manifest["record_count"], 2)
            self.assertEqual(manifest["release"], "FB2026_03")
            self.assertEqual(manifest["dim"], 0)
            self.assertTrue((out_dir / "manifest.json").exists())
            self.assertTrue((out_dir / "catalog.json").exists())

            # Missing tool coverage must fail
            with self.assertRaises(ValueError):
                builder.build_index(
                    catalog_in=cat_path,
                    out_dir=root / "idx2",
                    release="FB2026_03",
                    model="lexical-only",
                    alpha=0.70,
                    min_cosine_threshold=0.56,
                    expected_tools={"get_orthologs", "batch_download", "resolve"},
                )

    def test_hybrid_keyed_vectors_and_overflow_safe_norm(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            cat_path = root / "catalog.json"
            # SAMPLE_CATALOG has tool.get_orthologs first, batch.complementation second (unsorted).
            cat_path.write_text(json.dumps(SAMPLE_CATALOG), encoding="utf-8")
            onnx = root / "fake.onnx"
            tok = root / "tokenizer.json"
            onnx.write_bytes(b"fake-onnx-model")
            tok.write_text("{}", encoding="utf-8")
            out_dir = root / "hybrid"

            manifest = builder.build_index(
                catalog_in=cat_path,
                out_dir=out_dir,
                release="FB2026_03",
                model="BAAI/bge-base-en-v1.5",
                alpha=0.70,
                min_cosine_threshold=0.56,
                vectors_by_key={
                    "tool.get_orthologs": [1.6e308, 1.6e308],
                    "batch.complementation": [5e-324, 5e-324],
                },
                onnx_model=onnx,
                tokenizer_json=tok,
            )
            self.assertEqual(manifest["dim"], 2)
            self.assertIn("vectors_sha256", manifest)
            self.assertIn("onnx_sha256", manifest)
            self.assertIn("tokenizer_sha256", manifest)
            self.assertEqual(out_dir.stat().st_mode & 0o777, 0o755)
            self.assertEqual((out_dir / "manifest.json").stat().st_mode & 0o777, 0o644)

            cards = json.loads((out_dir / "catalog.json").read_text(encoding="utf-8"))
            self.assertEqual([c["key"] for c in cards], ["batch.complementation", "tool.get_orthologs"])

            raw = (out_dir / "vectors.f32").read_bytes()
            vals = struct.unpack("<4f", raw)
            inv_sqrt2 = 1.0 / math.sqrt(2.0)
            # Both subnormal and near-DBL_MAX pairs normalize cleanly to [1/sqrt(2), 1/sqrt(2)]
            for v in vals:
                self.assertAlmostEqual(v, inv_sqrt2, places=5)

    def test_rejects_invalid_params_null_fields_and_existing_output_dir(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            cat_path = root / "catalog.json"
            cat_path.write_text(json.dumps(SAMPLE_CATALOG), encoding="utf-8")
            out_dir = root / "idx"

            # Build initial valid index
            initial = builder.build_index(
                catalog_in=cat_path,
                out_dir=out_dir,
                release="FB2026_03",
                model="lexical-only",
                alpha=0.70,
                min_cosine_threshold=0.56,
            )
            initial_manifest = (out_dir / "manifest.json").read_text(encoding="utf-8")

            # Refuses overwriting an existing directory (protecting inputs and running mounts)
            with self.assertRaises(FileExistsError):
                builder.build_index(
                    catalog_in=cat_path,
                    out_dir=out_dir,
                    release="FB2026_03",
                    model="lexical-only",
                    alpha=0.70,
                    min_cosine_threshold=0.56,
                )

            # Invalid alpha / min_cosine_threshold rejected
            for bad_alpha, bad_cos in [(math.nan, 0.5), (1.5, 0.5), (0.7, 2.0), (0.7, math.inf)]:
                with self.assertRaises(ValueError):
                    builder.build_index(
                        catalog_in=cat_path,
                        out_dir=root / "idx_bad_param",
                        release="FB2026_03",
                        model="lexical-only",
                        alpha=bad_alpha,
                        min_cosine_threshold=bad_cos,
                    )

            # Null/empty required card field rejected
            bad_cat = root / "bad.json"
            bad_rows = json.loads(json.dumps(SAMPLE_CATALOG))
            bad_rows[0]["description"] = None
            bad_cat.write_text(json.dumps(bad_rows), encoding="utf-8")
            with self.assertRaises(ValueError):
                builder.build_index(
                    catalog_in=bad_cat,
                    out_dir=root / "idx_bad_card",
                    release="FB2026_03",
                    model="lexical-only",
                    alpha=0.70,
                    min_cosine_threshold=0.56,
                )

            # Existing index remained completely untouched
            self.assertEqual((out_dir / "manifest.json").read_text(encoding="utf-8"), initial_manifest)
            self.assertEqual(initial["catalog_sha256"], builder.sha256_file(out_dir / "catalog.json"))


if __name__ == "__main__":
    unittest.main()
