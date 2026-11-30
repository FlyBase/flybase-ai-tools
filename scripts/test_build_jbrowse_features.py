import gzip
from pathlib import Path
import tempfile
import unittest

from build_jbrowse_features import read_records


class ChromatinIntervals(unittest.TestCase):
    def test_adjacent_bed_states_and_chado_gap(self):
        with tempfile.TemporaryDirectory() as tmp:
            bed = Path(tmp) / "S2.bed.gz"
            with gzip.open(bed, "wt") as out:
                out.write("2L\t162\t5162\t7\n2L\t5162\t9962\t6\n")
            sizes = {"2L": 10000}
            rows = list(read_records(bed, "chromatin_domains_s2", "bed", sizes))
            self.assertEqual([(r[2], r[4], r[6]) for r in rows],
                             [(163, 5162, "2L\t162\t5162\t7"), (5163, 9962, "2L\t5162\t9962\t6")])
            export = Path(tmp) / "Kc.tsv"
            export.write_text("2L\t10\t22\tBLACK\tFBsf0000577755\n2L\t23\t24\tBLUE\tFBsf0000577756\n")
            rows = list(read_records(export, "chromatin_domains_kc", "chado_tsv", sizes))
            self.assertEqual([(r[2], r[4]) for r in rows], [(11, 22), (24, 24)])
            export.write_text("2L\t10\t22\tINVALID\tFBsf0000577755\n")
            with self.assertRaisesRegex(ValueError, "invalid Kc167"):
                list(read_records(export, "chromatin_domains_kc", "chado_tsv", sizes))


if __name__ == "__main__":
    unittest.main()
