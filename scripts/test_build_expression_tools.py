import gzip
from pathlib import Path
import sqlite3
import tempfile
from types import SimpleNamespace
import unittest

from build_expression_tools import populate, source_rows


class BuildExpressionToolsTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name)
        self.args = SimpleNamespace(release="FB_TEST", **{key: root / key for key in
            ["native", "maps", "offsets", "catalog", "flymart", "combinations"]})
        for key, sql in [
            ("native", """create table terms(statement,position,term); create table members(statement,id);
               insert into terms values(1,3,'FBbt:00001778'),(1,3,'FBbt:00001778'),(1,4,'FBcv:0000059');
               insert into members values(1,'FBti0003140');"""),
            ("maps", """create table maps(source,id,value);
               insert into maps values('decoder','wing disc','FBbt:00001778'),('decoder','dorsal','FBcv:0000059');"""),
            ("offsets", """create table offsets(source,id,position);
               insert into offsets values('general','FBti0003140',0);"""),
        ]:
            db = sqlite3.connect(getattr(self.args, key))
            db.executescript("create table metadata(key,value);" + sql)
            db.executemany("insert into metadata values(?,?)",
                [("release","FB_TEST"),("schema","1"),("scope","full-release"),("complete","true")])
            db.commit()
            db.close()
        self.args.catalog.write_bytes(b"FBti0003140\tFBal9999999\tother\n\tassociated_with:FBal0034609\n")
        with gzip.open(self.args.combinations, "wt") as f:
            f.write("#FB_id\tSymbol\tComponent_Alleles\nFBco0000001\tpair\tFBal0034609;a|FBal0000002;b\n")
        self.row = "('FBti0003140','FBex0004950','reporter',NULL,NULL,NULL,'wing disc',NULL,'dorsal',NULL,NULL,0,'FBrf0076041')"
        self.write_rows(self.row + "," + self.row.replace("FBrf0076041", "FBrf0221556"))

    def write_rows(self, text):
        with gzip.open(self.args.flymart, "wt") as f:
            f.write("INSERT INTO `expression__all__main` VALUES " + text + ";\nUNLOCK TABLES;\n")

    def test_duplicates_in_anatomy_closure_keep_both_citations_and_only_typed_edges(self):
        db = sqlite3.connect(":memory:")
        self.addCleanup(db.close)
        populate(db, self.args)
        self.assertEqual(db.execute("select count(*) from observations").fetchone()[0], 2)
        self.assertEqual(db.execute("select * from alleles").fetchall(), [("FBti0003140","FBal0034609")])
        self.assertEqual(db.execute("select count(*) from coordinates").fetchone()[0], 2)

    def test_source_without_same_pattern_is_rejected(self):
        self.write_rows(self.row.replace("'dorsal'", "'ventral'"))
        db = sqlite3.connect(":memory:")
        self.addCleanup(db.close)
        with self.assertRaisesRegex(ValueError, "no matching owner"):
            populate(db, self.args)

    def test_malformed_dump_is_rejected(self):
        self.write_rows(self.row + ",broken")
        with self.assertRaisesRegex(ValueError, "malformed"):
            list(source_rows(self.args.flymart))


if __name__ == "__main__":
    unittest.main()
