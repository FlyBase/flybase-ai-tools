#!/usr/bin/env python3
"""Check local release file verification and FASTA indexing semantics."""

import gzip
import hashlib
import io
import json
from pathlib import Path
import sqlite3
import stat
import tempfile
import unittest
from unittest.mock import MagicMock, patch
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

    def test_build_publishes_a_sealed_index_with_database_only_accessions(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            metadata = {"release": "FB_TEST", "scope": "full-release"}
            manifest = {**metadata, "schema": 1, "complete": True, "dbs": {}, "sources": {}}
            offsets = {**metadata, "schema": "1", "complete": "true"}
            catalogs = {}
            for kind in index.KINDS:
                base = f"indices/blast/dmel/{kind}"
                database_file = root / (base + ".index")
                database_file.parent.mkdir(parents=True, exist_ok=True)
                database_file.write_bytes(b"BLAST index fixture")
                manifest["dbs"][kind] = [base]
                manifest["sources"][base + ".index"] = source_info(database_file.read_bytes())
                catalog_file = root / f"indices/fasta/{kind}.cat"
                catalog_file.parent.mkdir(parents=True, exist_ok=True)
                line = (f"{kind}0000002\t{kind}0000002\n").encode()
                catalog_file.write_bytes(line)
                catalogs[kind] = source_info(line)
            genome_file = root / index.CHROMOSOMES
            genome_file.parent.mkdir(parents=True)
            genome_file.write_bytes(gzip.compress(b">X\nACTG\n"))
            manifest["sources"][index.CHROMOSOMES] = source_info(genome_file.read_bytes())
            offsets["sources"] = json.dumps(catalogs)
            manifest_file, offsets_file, output = (root / name for name in ("manifest", "offsets", "release.sqlite"))
            manifest_file.write_text(json.dumps(manifest))
            offsets_file.write_text(json.dumps(offsets))

            def blast_fasta(command, **kwargs):
                kind = Path(command[2]).name
                process = MagicMock()
                process.__enter__.return_value = process
                process.stdout = io.BytesIO(f">{kind}0000001 type=fixture; \nACTG\n".encode())
                process.wait.return_value = 0
                return process

            with (patch.object(index.subprocess, "check_output", return_value="1 sequences;"),
                  patch.object(index.subprocess, "Popen", side_effect=blast_fasta)):
                index.build(root, manifest_file, offsets_file, output, "FB_TEST")
                with self.assertRaises(FileExistsError):
                    index.build(root, manifest_file, offsets_file, output, "FB_TEST")
            self.assertEqual(stat.S_IMODE(output.stat().st_mode), 0o444)
            self.assertEqual(list(root.glob(".bulk-sequence-*")), [])
            db = sqlite3.connect(f"file:{output}?mode=ro", uri=True)
            try:
                records = db.execute("SELECT id FROM records ORDER BY id").fetchall()
                self.assertEqual(records, [(f"{kind}0000001",) for kind in sorted(index.KINDS)])
            finally:
                db.close()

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
