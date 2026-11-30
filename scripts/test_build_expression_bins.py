import unittest

from build_expression_bins import dataset


class BinnedProfiles(unittest.TestCase):
    def test_validates_full_profiles(self):
        header = b"01\tfirst\n02\tsecond\n########\n1\t2\n########\n"
        row = b"FBgn0000001 8 1\n"
        self.assertEqual(dataset(header + row, 2), {
            "samples": ["first", "second"], "profiles": {"FBgn0000001": [8, 1]}})
        for invalid in (b"", row + row, b"FBgn0000001 0 2", b"FBgn0000001 1"):
            with self.assertRaises(ValueError):
                dataset(header + invalid, 2)


if __name__ == "__main__":
    unittest.main()
