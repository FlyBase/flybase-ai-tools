"""Check release popup order, eligibility and unsupported transformations."""
import unittest

from build_query_field_values import parse_popup, popup_filename


class WebsitePopupsTest(unittest.TestCase):
    def test_popup_contains_exact_case_distinct_and_unicode_choices(self):
        blob = "6\t9\nzeta\t4\nÄhr\t3\nAlpha\t2\nalpha\t1\nA & B\t2\näHR\t6\n"
        self.assertEqual(parse_popup(blob.encode(), "fbgn-SYMBOL.dict"), (9, [
            ("A & B", 2), ("Alpha", 2), ("alpha", 1), ("zeta", 4), ("Ähr", 3), ("äHR", 6),
        ]))

    def test_only_original_ordinary_text_editors_offer_this_popup(self):
        self.assertEqual(popup_filename("fbgn", {"field":"fbgn-SYMBOL", "type":"symbol"}), "fbgn-SYMBOL.dict")
        self.assertIsNone(popup_filename("fbgn", {"field":"fbgn-CLOC","type":"cloc"}))
        self.assertIsNone(popup_filename("expression", {"field":"expression-id","type":"cv"}))
        with self.assertRaisesRegex(ValueError, "invalid QueryBuilder popup field"):
            popup_filename("fbgn", {"field":"fbgn-../SYMBOL","type":"symbol"})

    def test_rejects_damaged_rows_and_unhandled_renderer_inputs(self):
        for blob in [
            b"2\t2\nalpha\t1\n",
            b"2\t2\nalpha\t1\nalpha\t2\n",
            b"1\t2\nalpha\t1\t3\n",
            b"1\t2\nalpha ; GO:0000001\t1\n",
            b"1\t2\n<cvterm>GO:0000001 == binding</cvterm>\t1\n",
        ]:
            with self.subTest(blob=blob), self.assertRaises(ValueError):
                parse_popup(blob, "fbgn-SYMBOL.dict")


if __name__ == "__main__":
    unittest.main()
