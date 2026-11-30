import gzip
from pathlib import Path
import sqlite3
import tempfile
import unittest

from build_variant_consequences import build


class ConsequenceIndex(unittest.TestCase):
    def test_pairing_and_missing_predictions(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "fly.vcf.gz"
            index = Path(temp) / "index.sqlite"
            info = 'allele_ids="FB:FBal0161914";allele_of_gene_ids="FB:FBgn0031209"'
            calls = (';allele_of_transcript_gff3_ids="FBtr0309810,FBtr0113008"'
                     ';allele_of_transcript_gff3_names="asRNA:CR43609-RA,Ir21a-RB"'
                     ';transcriptLevelConsequence="non_coding_transcript_exon_variant,splice_region_variant|intron_variant"'
                     ';transcriptImpact="MODIFIER,LOW"')
            with gzip.open(path, "wt") as f:
                f.write(f"2L\t22044\tid1\tA\tT\t.\t.\t{info}{calls}\n")
                f.write(f"2L\t25359\tid2\tA\tT\t.\t.\t{info}\n")
            receipt = build(path, "FB2026_03", index)
            self.assertEqual(receipt["variants"], 2)
            self.assertEqual(len(receipt["output_sha256"]), 64)
            with sqlite3.connect(index) as db:
                self.assertEqual(db.execute("select slot,transcript,consequences,impact from effects order by slot").fetchall(), [
                    (0, "FBtr0309810", "non_coding_transcript_exon_variant", "MODIFIER"),
                    (1, "FBtr0113008", "splice_region_variant|intron_variant", "LOW")])
                self.assertEqual(db.execute("select count(*) from owners").fetchone()[0], 4)
                self.assertEqual(db.execute("select count(*) from effects where ordinal=2").fetchone()[0], 0)
            for broken in (calls[:-1], calls.replace("MODIFIER,LOW", "LOW"),
                           calls.replace("MODIFIER,LOW", ",LOW"), calls.replace("|intron_variant", "|")):
                with self.subTest(info=broken), gzip.open(path, "wt") as f:
                    f.write(f"2L\t22044\tid1\tA\tT\t.\t.\t{info}{broken}\n")
                with self.assertRaises(ValueError):
                    build(path, "FB2026_03", index)
            with sqlite3.connect(index) as db:
                self.assertEqual(db.execute("select count(*) from variants").fetchone()[0], 2)


if __name__ == "__main__":
    unittest.main()
