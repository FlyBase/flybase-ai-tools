#!/usr/bin/env python3
from contextlib import closing
import gzip
import json
from pathlib import Path
import sqlite3
import tempfile
import unittest
from unittest.mock import patch

from build_query_records import (
    CLASSES, RELEASE, SCHEMA, apply_species_membership, check_source_mapping, insert_unique_selector,
    numeric_cell, parse_dictionary, records, row_values, rows, scoped_insert, sha256,
)

from query_gbrowse_catalog import ARMS, build_gbrowse_exons
from query_go_catalog import build_go_catalog


class QueryRecordSourceTests(unittest.TestCase):
    def test_go_catalog_build_preserves_membership_and_guards_native_species(self):
        with tempfile.TemporaryDirectory() as root:
            associations = Path(root) / "cvassobjects.cat"
            associations.write_bytes(
                b"GO:0000001\n FBgg0000001 FBgn0000055\n"
                b"GO:0000002\n FBgn0003996\n\n"
                b"fbgn-GO_MOLECULAR_FUNCTION:GO:0000001\n FBgn0003996\n"
            )
            hierarchy = Path(root) / "go-basic.obo.gz"
            hierarchy.write_bytes(gzip.compress(
                b"[Term]\nid: GO:0000002\n"
                b"relationship: regulates GO:0000001 ! kept\n"
                b"relationship: positively_regulates GO:0000003 ! ignored\n"
            ))
            for mismatch in (None, "extra", "missing", "wrong_digest"):
                with self.subTest(mismatch=mismatch), closing(sqlite3.connect(":memory:")) as db:
                    db.execute("attach database ':memory:' as native_species")
                    db.executescript("""
                        CREATE TABLE records(id TEXT PRIMARY KEY,data_class TEXT,species TEXT,species_member INT);
                        INSERT INTO records VALUES ('FBgn0000055','gene','Dmel',1),
                                                   ('FBgn0003996','gene','Dmel',1);
                        CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT);
                        CREATE TABLE native_species.members(species TEXT,id BLOB,value BLOB);
                        INSERT INTO native_species.members VALUES ('Dmel',cast('FBgn0000055' AS BLOB),x'31');
                    """)
                    args = (db, associations, sha256(associations), hierarchy, sha256(hierarchy))
                    if mismatch != "missing":
                        db.execute("INSERT INTO native_species.members VALUES ('Dmel',cast('FBgn0003996' AS BLOB),x'31')")
                    if mismatch == "extra":
                        db.execute("INSERT INTO native_species.members VALUES ('Dsim',cast('FBgn0000055' AS BLOB),x'31')")
                        with self.assertRaisesRegex(ValueError, "outside its catalog species scope"):
                            build_go_catalog(*args)
                    elif mismatch == "missing":
                        with self.assertRaisesRegex(ValueError, "catalog membership absent from native species"):
                            build_go_catalog(*args)
                    elif mismatch == "wrong_digest":
                        with self.assertRaisesRegex(ValueError, "GO association source checksum mismatch"):
                            build_go_catalog(db, associations, "0" * 64, hierarchy, args[-1])
                    else:
                        result = build_go_catalog(*args)
                        self.assertEqual(result["go_gene_pairs"], "2")
                        self.assertEqual(result["go_tree_edges"], "1")
                        self.assertEqual(
                            db.execute("SELECT * FROM go_genes ORDER BY term,record_id").fetchall(),
                            [("GO:0000001", "FBgn0000055"), ("GO:0000002", "FBgn0003996")],
                        )
                        self.assertEqual(db.execute("SELECT * FROM go_children").fetchall(),
                                         [("GO:0000001", "GO:0000002")])

    def test_gbrowse_build_pins_scalar_gene_counts_and_active_species(self):
        with tempfile.TemporaryDirectory() as root, closing(sqlite3.connect(":memory:")) as db:
            root = Path(root)
            chromosome = root / "X.tsv"
            source = (
                b"gene\tAdh\t-\t3..8\tFBgn0000055\tFlyBase:FBgn0000055;NExons=118;\n"
                b"gene\tLegacy\t-\t30..80\tFBgn0031099\tFlyBase:FBgn0031099;NExons=6;\n"
            )
            for arm in ARMS:
                (root / f"{arm}.tsv").write_bytes(source if arm == "X" else b"")
            manifest = root / "query-gbrowse.json"

            def seal():
                manifest.write_text(json.dumps({"schema": 1, "release": "FB2026_03",
                    "scope": "full-six-chromosome-catalogs", "files": {
                        path.name: {"bytes": path.stat().st_size, "sha256": sha256(path)}
                        for path in root.glob("*.tsv")
                    }}))
                return sha256(manifest)

            pin = seal()
            db.executescript(SCHEMA.read_text())
            db.executescript("""
                ATTACH DATABASE ':memory:' AS native_species;
                CREATE TABLE native_species.members(species TEXT,id BLOB,value BLOB);
                INSERT INTO native_species.members VALUES
                    ('Dmel',cast('FBgn0000055' AS BLOB),x'31'),
                    ('Dmel',cast('FBgn0031099' AS BLOB),x'30');
                INSERT INTO records(id,data_class,species,symbol,location_arm)
                    VALUES ('FBgn0000055','gene','Dmel','Adh','2R');
            """)
            with self.assertRaisesRegex(ValueError, "does not match QueryBuilder record"):
                build_gbrowse_exons(db, root, pin, "FB2026_03")
            db.execute("UPDATE records SET location_arm='X'")
            with self.assertRaisesRegex(ValueError, "manifest checksum mismatch"):
                build_gbrowse_exons(db, root, "0" * 64, "FB2026_03")
            chromosome.write_bytes(source.replace(b"NExons=118", b"NExons=2,3"))
            with self.assertRaisesRegex(ValueError, "source checksum mismatch"):
                build_gbrowse_exons(db, root, pin, "FB2026_03")
            with self.assertRaisesRegex(ValueError, "invalid published scalar"):
                build_gbrowse_exons(db, root, seal(), "FB2026_03")
            chromosome.write_bytes(source)
            result = build_gbrowse_exons(db, root, seal(), "FB2026_03")
            self.assertEqual((result["raw_gene_counts"], result["dmel_gene_counts"]), (2, 1))
            self.assertEqual(db.execute("SELECT * FROM named_values").fetchall(),
                             [("FBgn0000055", "gbrowse_exon_count", 118)])
            self.assertEqual(db.execute("SELECT website_field,record_count FROM field_catalog").fetchall(),
                             [("gbrowse-exonn", 1)])

    def test_dump_release_requires_complete_name(self):
        self.assertEqual(RELEASE.match(b"-- Host: host  Database: FB2026_03\n")[1], b"FB2026_03")
        self.assertIsNone(RELEASE.match(b"-- Host: host  Database: FB2026_03_rc1\n"))

    def test_selected_mapping_cannot_swap_numeric_columns(self):
        check_source_mapping("fbgn", "LOCATION_MIN", ("location_min", "int"), ("location_min", "int"))
        for actual in (("location_max", "int"), ("location_min", "text")):
            with self.subTest(actual=actual), self.assertRaisesRegex(ValueError, "source mapping changed"):
                check_source_mapping("fbgn", "LOCATION_MIN", actual, ("location_min", "int"))

    def test_alternative_scoped_insert_cannot_skip_rows(self):
        self.assertIsNotNone(scoped_insert(b"INSERT INTO `genes__all__main` VALUES (1);"))
        self.assertIsNone(scoped_insert(b"INSERT INTO `ordinary_table` (id) VALUES (1);"))
        for raw in (
            b"INSERT INTO `genes__all__main` (fbid_key) VALUES ('FBgn0000055');",
            b"INSERT IGNORE INTO `genes__all__main` VALUES (1);",
            b"   INSERT INTO `genes__all__main` VALUES (1);",
            b"REPLACE INTO genes__all__main VALUES (1);",
            b"INSERT `genes__all__main` VALUES (1);",
            b"INSERT INTO `FB2026_03`.`genes__all__main` VALUES (1);",
        ):
            with self.subTest(raw=raw), self.assertRaisesRegex(ValueError, "unsupported.*genes"):
                scoped_insert(raw)

    def test_scoped_writes_after_unlock_are_rejected(self):
        dump = (
            b"-- Host: host  Database: FB2026_03\n"
            b"CREATE TABLE `genes__all__main` (\n"
            b"  `fbid_key` text,\n  `species_abbreviation` text,\n  `symbol` text\n"
            b");\n"
            b"INSERT INTO `genes__all__main` VALUES ('FBgn0000055','Dmel','Adh');\n"
            b"UNLOCK TABLES;\n"
            b"INSERT INTO `genes__all__main` VALUES ('FBgn0003996','Dmel','w');\n"
        )
        with tempfile.TemporaryDirectory() as root, patch.dict(
            CLASSES, {b"genes__all__main": ("gene", "fbgn")}, clear=True
        ):
            path = Path(root) / "fixture.sql.gz"
            path.write_bytes(gzip.compress(dump))
            db = sqlite3.connect(":memory:")
            try:
                db.execute("create table records (data_class,id,species,symbol,name,annotation_symbol,feature_type,"
                           "location_arm,location_min,location_max,location_strand,associated_gene,"
                           "associated_gene_id,mutagen)")
                db.execute("create table named_values(record_id,field,value)")
                with self.assertRaisesRegex(ValueError, "table order"):
                    records(db, path, "FB2026_03", {"gene": {}})
            finally:
                db.close()

    def test_tuple_requires_exact_cell_and_row_separators(self):
        self.assertEqual(list(rows(b"('a','b'), ('c','d');\n", 0)),
                         [[b"'a'", b"'b'"], [b"'c'", b"'d'"]])
        for raw in (b"('a' 'b');", b"('a','b);", b"('a','b')('c','d');", b"('a','b'); malformed"):
            with self.subTest(raw=raw), self.assertRaises(ValueError):
                list(rows(raw, 0))

    def test_metadata_has_unique_case_normalized_selectors(self):
        fields = {}
        insert_unique_selector(fields, "LOCATION_MIN", ("location_min", "int"), "fbgn")
        with self.assertRaisesRegex(ValueError, "duplicate QueryBuilder selector"):
            insert_unique_selector(fields, "location_min", ("location_max", "int"), "fbgn")

    def test_source_number_types_are_preserved(self):
        self.assertEqual(numeric_cell("89.8", "predicted_mw", "FBpp0070000"), 89.8)
        self.assertEqual(numeric_cell(-1, "location_strand", "FBgn0000055"), -1)
        for value in ("89.9999999999999999", "90.0000000000000001"):
            with self.subTest(value=value), self.assertRaisesRegex(ValueError, "integer comparisons"):
                numeric_cell(value, "predicted_mw", "FBpp0070000")
        for bad in ("", 2**31, -2**31 - 1, 1.5):
            with self.subTest(bad=bad), self.assertRaisesRegex(ValueError, "location_min"):
                numeric_cell(bad, "location_min", "FBgn0000055")

    def test_linked_values_project_canonical_tagged_ids(self):
        layout = dict(fbid_key=0, species_abbreviation=1, symbol=2, associated_gene=3)
        specs = {
            "id": ("fbid_key", "FBID_KEY", "id", "base", ""),
            "associated_gene": ("associated_gene", "ASSOCIATED_GENE", "linked", "extra", ""),
        }
        data = (
            b"'FBti0000010'", b"'Dmel'", b"'insertion'",
            b"'<fbsym>FBgn0000055 == Adh</fbsym> | <fbsym>FBgn0003996 == w</fbsym>"
            b"| FBgn0000001 | <fbsym>FBgn0000055 == Adh again</fbsym>"
            b"| <fbsym>FBgn0000002 == dangling fragment'",
        )
        _, named, fields = row_values("insertion", "fbti", data, layout, specs)
        self.assertEqual(fields, ["id", "associated_gene"])
        self.assertEqual(named, [("FBti0000010", "associated_gene", "FBgn0000055\nFBgn0003996")])

    def test_all_line_list_modes_reject_crlf_and_blank_entries(self):
        layout = dict(fbid_key=0, species_abbreviation=1, symbol=2, value=3)
        for mode in ("line_label", "symbol_list", "id_list", "word_list", "external_id_list"):
            specs = {"value": ("value", "VALUE", mode, "extra", "")}
            for value in (b"'first\\r\\nsecond'", b"'first\\n\\nsecond'"):
                with self.subTest(mode=mode, value=value), self.assertRaisesRegex(ValueError, "line entries"):
                    row_values("gene", "fbgn", (b"'FBgn0000055'", b"'Dmel'", b"'Adh'", value), layout, specs)

    def test_blank_base_text_is_invalid(self):
        layout = dict(fbid_key=0, species_abbreviation=1, symbol=2, name=3)
        specs = {"name": ("name", "NAME", "word", "base", "")}
        with self.assertRaisesRegex(ValueError, "invalid text cell"):
            row_values("gene", "fbgn", (b"'FBgn0000055'", b"'Dmel'", b"'Adh'", b"'  '"), layout, specs)

    def test_stock_and_reference_use_only_present_identity_columns(self):
        specs = {"id": ("fbid_key", "FBID_KEY", "id", "base", "")}
        reference, _, fields = row_values("reference", "fbrf", (b"'FBrf0035550'",),
                                          {"fbid_key": 0}, specs)
        self.assertEqual(reference[:4], ("reference", "FBrf0035550", None, None))
        self.assertEqual(fields, ["id"])
        stock, _, fields = row_values("stock", "fbst", (b"'FBst0000002'", b"'Dmel'"),
                                      {"fbid_key": 0, "species_abbreviation": 1}, specs)
        self.assertEqual(stock[:4], ("stock", "FBst0000002", "Dmel", None))
        self.assertEqual(fields, ["id"])
        with self.assertRaisesRegex(ValueError, "invalid species"):
            row_values("stock", "fbst", (b"'FBst0000002'", b"NULL"),
                       {"fbid_key": 0, "species_abbreviation": 1}, specs)

    def test_clone_and_library_reject_multiline_scalar_symbols_but_keep_synonym_entries(self):
        layout = dict(fbid_key=0, species_abbreviation=1, symbol=2, value=3)
        synonym = {"symbol_synonyms": ("value", "SYMBOL_SYNONYMS", "symbol_list", "extra", "")}
        for cls, prefix in (("clone", "fbcl"), ("library", "fblc")):
            rid = f"FB{prefix[2:]}0000001"
            row = (f"'{rid}'".encode(), b"'Dmel'", b"'Example'", b"'first\\nsecond'")
            _, named, _ = row_values(cls, prefix, row, layout, synonym)
            self.assertEqual(named, [(rid, "symbol_synonyms", "first\nsecond")])
            with self.assertRaisesRegex(ValueError, "invalid multiline symbol"):
                row_values(cls, prefix, (*row[:2], b"'first\\nsecond'", row[3]), layout, synonym)
        strain = {"strain": ("value", "STRAIN", "symbol", "extra", "")}
        with self.assertRaisesRegex(ValueError, "invalid multiline symbol"):
            row_values("library", "fblc", row, layout, strain)

    def test_construct_primary_ids_share_the_same_source_dataset(self):
        layout = dict(fbid_key=0, species_abbreviation=1, symbol=2, segments=3)
        specs = {
            "id": ("fbid_key", "FBID_KEY", "id", "base", ""),
            "segments": ("segments", "SEGMENTS", "linked", "extra", ""),
        }
        values = (b"'Ssss'", b"'Example'", b"'1 + <fbsym>FBms0000232 == Example segment</fbsym>'")
        for rid in ("FBmc0002959", "FBms0000232", "FBtp0000078"):
            base, named, populated = row_values("construct", "fbtp", (f"'{rid}'".encode(), *values), layout, specs)
            self.assertEqual(base[:4], ("construct", rid, "Ssss", "Example"))
            self.assertEqual(named, [(rid, "segments", "FBms0000232")])
            self.assertEqual(populated, ["id", "segments"])
        with self.assertRaisesRegex(ValueError, "invalid construct identifier"):
            row_values("construct", "fbtp", (b"'FBgn0004647'", *values), layout, specs)

    def test_integer_text_keeps_native_literal_decimal_spelling(self):
        layout = dict(fbid_key=0, species_abbreviation=1, symbol=2, number_in_collection=3)
        specs = {"number_in_collection": ("number_in_collection", "NUMBER_IN_COLLECTION", "integer_text", "extra", "")}
        raw = (b"'FBlc0000001'", b"'Dmel'", b"'AT_cDNA'", b"142200000")
        _, values, fields = row_values("library", "fblc", raw, layout, specs)
        self.assertEqual(values, [("FBlc0000001", "number_in_collection", "142200000")])
        self.assertEqual(fields, ["number_in_collection"])
        _, values, _ = row_values("library", "fblc", (*raw[:3], b"18446744073709551615"), layout, specs)
        self.assertEqual(values[0][2], "18446744073709551615")
        for wrong in (b"'142200000'", b"142200000.5"):
            with self.subTest(source=wrong), self.assertRaisesRegex(ValueError, "invalid integer source"):
                row_values("library", "fblc", (*raw[:3], wrong), layout, specs)

    def test_species_membership_uses_native_byte_truth_and_keeps_all_records(self):
        with tempfile.TemporaryDirectory() as root:
            root = Path(root)
            source = root / "species-filters.sqlite"
            metadata = {
                "schema": "1", "scope": "full-release", "complete": "true", "release": "FB2026_03",
                "species_count": "1", "rows": "3",
            }
            with sqlite3.connect(source) as native:
                native.executescript(
                    "create table metadata(key, value); create table species(name); "
                    "insert into species values ('Dmel'); create table members(species, id, value);"
                )
                native.executemany("insert into metadata values (?, ?)", metadata.items())
                native.executemany("insert into members values ('Dmel', ?, ?)", [
                    (b"FBtr0000001", b"00"), (b"FBtr0000002", b"0"), (b"FBtr0000003", b""),
                ])
            manifest = root / "species-filters.json"
            digest = sha256(source)
            manifest.write_text(json.dumps({**metadata, "sqlite_sha256": digest}))
            with sqlite3.connect(":memory:", uri=True) as db:
                db.executescript(SCHEMA.read_text())
                db.executemany(
                    "insert into records(id, data_class, species, symbol) values (?, 'transcript', 'Dmel', 'example')",
                    [(f"FBtr{i:07}",) for i in range(1, 5)],
                )
                db.executemany("insert into records(id, data_class, species) values (?,?,?)",
                               [("FBst0000002", "stock", "Dmel"), ("FBrf0035550", "reference", None)])
                with self.assertRaisesRegex(ValueError, "species filter checksum mismatch"):
                    apply_species_membership(db, root, "FB2026_03", "0" * 64)
                self.assertEqual(apply_species_membership(db, root, "FB2026_03", digest),
                                 (digest, {"transcript": 1, "stock": 0, "reference": 1}))
                self.assertEqual(db.execute("select species_member from records order by id").fetchall(),
                                 [(1,), (0,), (1,), (0,), (0,), (0,)])
                self.assertEqual(db.execute(
                    "select name, has_index from website_species where name in ('Dmel', 'Aech') order by name"
                ).fetchall(), [("Aech", 0), ("Dmel", 1)])
            self.assertEqual(sha256(source), digest)

            with sqlite3.connect(":memory:", uri=True) as db:
                with self.assertRaisesRegex(ValueError, "incompatible.*source"):
                    apply_species_membership(db, root, "FB2026_02", digest)
                manifest.write_text(json.dumps({**metadata, "sqlite_sha256": "wrong digest"}))
                with self.assertRaisesRegex(ValueError, "incompatible.*source"):
                    apply_species_membership(db, root, "FB2026_03", digest)

    def test_dictionary_values_fit_the_input_contract(self):
        self.assertEqual(parse_dictionary(b"1\t4\n3H\t2\n", "fixture"), (1, 4, {"3H": 2}))
        for value in (b"3H ", b"3H\x7f", "É".encode(), b"A" * 201):
            with self.subTest(value=value), self.assertRaises(ValueError):
                parse_dictionary(b"1\t1\n" + value + b"\t1\n", "fixture")
        with self.assertRaisesRegex(ValueError, "counts"):
            parse_dictionary(b"2\t2\n3H\t2\n", "fixture")


if __name__ == "__main__":
    unittest.main()
