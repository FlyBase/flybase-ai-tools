#!/usr/bin/env python3
"""Check local release file verification and FASTA indexing semantics."""

import gzip
import hashlib
import io
from pathlib import Path
import sqlite3
import tempfile
import unittest
import zlib

import build_bulk_sequence as index


def source_info(data):
    return {"bytes": len(data), "sha256": hashlib.sha256(data).hexdigest()}


class SequenceIndex(unittest.TestCase):
    def test_catalog_requires_the_pinned_bytes_and_direct_mapping(self):
        with tempfile.TemporaryDirectory() as temp:
            catalog = Path(temp) / "FBgn.cat"
            original = b"FBgn0000001\tFBgn0000001\n"
            catalog.write_bytes(original)
            index.validate_catalog(catalog, source_info(original))
            changed = b"FBgn0000001\tFBgn0000002\n"
            catalog.write_bytes(changed)
            with self.assertRaisesRegex(ValueError, "incorrect source digest"):
                index.validate_catalog(catalog, source_info(original))
            with self.assertRaisesRegex(ValueError, "non-identity accession"):
                index.validate_catalog(catalog, source_info(changed))

    def test_id_fasta_rewraps_without_removing_metadata_space(self):
        raw = b">gnl|FLYBASE|FBgn0000001 type=gene; \r\n" + b"a" * 76 + b"\nACGT\n\n"
        [(header, sequence)] = index.fasta_records(io.BytesIO(raw))
        self.assertEqual(index.fasta_bytes(*index.record_id(header), sequence),
                         b">FBgn0000001 type=gene; \n" + b"a" * 60 + b"\n" + b"a" * 16 + b"ACGT\n")

    def test_genome_blocks_keep_source_bytes_and_index_contig_lengths(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            source = root / index.CHROMOSOMES
            source.parent.mkdir(parents=True)
            gzipped = gzip.compress(b">X description\n" + b"C" * index.BLOCK_SIZE + b"\nacn\n\n>Y\nTN\n")
            source.write_bytes(gzipped)
            db = sqlite3.connect(":memory:")
            try:
                db.executescript(index.SCHEMA)
                index.index_genome(db, root, {"sources": {index.CHROMOSOMES: source_info(gzipped)}})
                self.assertEqual(db.execute("SELECT * FROM chromosomes ORDER BY name").fetchall(),
                                 [("X", index.BLOCK_SIZE + 3), ("Y", 2)])
                blocks = db.execute("SELECT name, block, residues FROM genome ORDER BY name, block")
                self.assertEqual([(name, block, zlib.decompress(data)) for name, block, data in blocks],
                                 [("X", 0, b"C" * index.BLOCK_SIZE), ("X", 1, b"acn"), ("Y", 0, b"TN")])
            finally:
                db.close()


if __name__ == "__main__":
    unittest.main()
