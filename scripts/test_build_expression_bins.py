import json
import unittest

from build_expression_bins import dataset, published_groups


class BinnedProfiles(unittest.TestCase):
    def test_validates_full_profiles(self):
        header = b"01\tfirst\n02\tsecond\n########\n1\t2\n########\n"
        row = b"FBgn0000001 8 1\n"
        self.assertEqual(dataset(header + row, 2), {
            "samples": ["first", "second"], "groups": {}, "profiles": {"FBgn0000001": [8, 1]}})
        for invalid in (b"", row + row, b"FBgn0000001 0 2", b"FBgn0000001 1"):
            with self.assertRaises(ValueError):
                dataset(header + invalid, 2)

    def test_release_groups_are_contiguous_one_based_ranges(self):
        names = {"tissues":"tissues", "treatments":"treatments", "cell.B":"cell_lines"}
        series = {"modENCODE_mRNA-Seq_" + k: [{"group1": "first pair"}, {"group1": "first pair"}, {}] for k in names}
        sets = {"modENCODE_" + v: {"samples": ["a","b","c"], "groups": {}} for v in names.values()}
        def source():
            return ("var modENCODE_categories_data = " + json.dumps(series) + ";").encode()
        published_groups(source(), sets)
        self.assertTrue(all(ds["groups"] == {"first pair":[1,2]} for ds in sets.values()))
        series["modENCODE_mRNA-Seq_tissues"] = [{"group1":"g"},{},{"group1":"g"}]
        with self.assertRaises(ValueError):
            published_groups(source(), sets)


if __name__ == "__main__":
    unittest.main()
