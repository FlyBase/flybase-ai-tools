import tempfile
import unittest
from hashlib import sha256
from pathlib import Path
from subprocess import CompletedProcess
from unittest.mock import patch

from build_rnaseq_profiles import read_profiles, read_resolver, verify_digest


class ProfileSourceTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.source = Path(self.directory.name) / 'test.cat'
        self.header = '01\tfirst\n02\tsecond\n0102\ttwo samples\n# separator\n0\t0\n# separator\n'

    def test_keep_labels_group_and_exact_bins(self):
        self.source.write_text(self.header + 'FBgn0000001\t1 8\n')
        rows, options, digest = read_profiles(self.source, 2)
        self.assertEqual(rows, [('FBgn0000001', b'\x01\x08')])
        self.assertEqual(options, {'labels': ['first', 'second'], 'gene_count': 1,
                                  'groups': [{'first_sample': 1, 'last_sample': 2, 'label': 'two samples'}]})
        self.assertEqual(len(digest), 64)

    def test_reject_row_boundary_truncation_with_a_release_checksum(self):
        self.source.write_text(self.header + 'FBgn0000001\t1 8\nFBgn0000002\t2 7\n')
        _, _, expected = read_profiles(self.source, 2)
        self.source.write_text(self.header + 'FBgn0000001\t1 8\n')
        _, _, truncated = read_profiles(self.source, 2)
        with self.assertRaises(ValueError):
            verify_digest('test.cat', truncated, expected)

    def test_resolver_extracts_from_the_same_bytes_it_verified(self):
        original = b'expected release resolver'
        self.source.write_bytes(original)

        def resolve(command, **kwargs):
            snapshot = Path(command[-2])
            self.assertNotEqual(snapshot, self.source)
            self.source.write_bytes(b'replaced release resolver')
            self.assertEqual(snapshot.read_bytes(), original)
            entry = ('FBgn0000001'.encode().hex() + '\t' + 'gene'.encode().hex() + '\n').encode()
            return CompletedProcess(command, 0, stdout=entry)

        with patch('build_rnaseq_profiles.subprocess.run', side_effect=resolve):
            entries, digest = read_resolver(self.source, 'symbol', b'FBgn0000001\n',
                                            self.directory.name, sha256(original).hexdigest())
        self.assertEqual(entries, [('FBgn0000001', 'gene')])
        self.assertEqual(digest, sha256(original).hexdigest())

    def test_fail_on_missing_duplicate_or_out_of_range_bins(self):
        for rows in ('', 'FBgn0000001\t1 8\nFBgn0000001\t2 8\n', 'FBgn0000001\t1 9\n', 'FBgn0000001\t1\n'):
            with self.subTest(rows=rows), self.assertRaises(ValueError):
                self.source.write_text(self.header + rows)
                read_profiles(self.source, 2)


if __name__ == '__main__':
    unittest.main()
