#!/usr/bin/env python3
import gzip
from pathlib import Path
import sqlite3
import tempfile
import unittest
from unittest.mock import patch

from build_query_records import (
    CLASSES, RELEASE, check_source_mapping, insert_unique_selector, numeric_cell, parse_dictionary,
    records, row_values, rows, scoped_insert,
)


class QueryRecordSourceTests(unittest.TestCase):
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
        for mode in ("line_label", "symbol_list", "id_list", "word_list"):
            specs = {"value": ("value", "VALUE", mode, "extra", "")}
            for value in (b"'first\\r\\nsecond'", b"'first\\n\\nsecond'"):
                with self.subTest(mode=mode, value=value), self.assertRaisesRegex(ValueError, "line entries"):
                    row_values("gene", "fbgn", (b"'FBgn0000055'", b"'Dmel'", b"'Adh'", value), layout, specs)

    def test_blank_base_text_is_invalid(self):
        layout = dict(fbid_key=0, species_abbreviation=1, symbol=2, name=3)
        specs = {"name": ("name", "NAME", "word", "base", "")}
        with self.assertRaisesRegex(ValueError, "invalid text cell"):
            row_values("gene", "fbgn", (b"'FBgn0000055'", b"'Dmel'", b"'Adh'", b"'  '"), layout, specs)

    def test_dictionary_values_fit_the_input_contract(self):
        self.assertEqual(parse_dictionary(b"1\t4\n3H\t2\n", "fixture"), (1, 4, {"3H": 2}))
        for value in (b"3H ", b"3H\x7f", "É".encode(), b"A" * 201):
            with self.subTest(value=value), self.assertRaises(ValueError):
                parse_dictionary(b"1\t1\n" + value + b"\t1\n", "fixture")
        with self.assertRaisesRegex(ValueError, "counts"):
            parse_dictionary(b"2\t2\n3H\t2\n", "fixture")


if __name__ == "__main__":
    unittest.main()
