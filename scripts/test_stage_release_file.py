import gzip
import hashlib
import io
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

import stage_release_file as upload


class ReleaseSpace(unittest.TestCase):
    def test_threshold_counts_existing_rollback_and_rounds_to_blocks(self):
        fs = SimpleNamespace(f_frsize=4096, f_blocks=102, f_bfree=22, f_bavail=20)
        with patch.object(upload.os, "statvfs", return_value=fs):
            upload.check_space("/", 4 * 4096)
            with self.assertRaisesRegex(ValueError, "85%"):
                upload.check_space("/", 4 * 4096 + 1)

    def test_transfer_and_failure_cleanup(self):
        data = b"new release"
        sha = hashlib.sha256(data).hexdigest()
        fs = SimpleNamespace(f_frsize=4096, f_blocks=100, f_bfree=60, f_bavail=60)
        with (tempfile.TemporaryDirectory() as folder, patch.object(Path, "is_mount", return_value=True),
              patch.object(upload.os, "statvfs", return_value=fs)):
            volume = Path(folder)
            destination = volume / "index.sqlite"

            def run(stream, *, size=len(data), digest=sha, check=False):
                upload.stage(volume, destination, size, digest, stream, check)

            run(None, check=True)
            self.assertEqual(list(volume.iterdir()), [])
            with patch.object(upload, "check_space", side_effect=ValueError("85%")):
                with self.assertRaisesRegex(ValueError, "85%"):
                    run(None)
            for stream, size, digest in [(gzip.compress(data), 1, sha), (gzip.compress(data), len(data), "0" * 64),
                                         (gzip.compress(data)[:-3], len(data), sha)]:
                with self.assertRaises((ValueError, EOFError)):
                    run(io.BytesIO(stream), size=size, digest=digest)
                self.assertEqual(list(volume.iterdir()), [])
            run(io.BytesIO(gzip.compress(data)))
            self.assertEqual(destination.read_bytes(), data)
            self.assertEqual(destination.stat().st_mode & 0o777, 0o444)
            with self.assertRaises(FileExistsError):
                run(None)


if __name__ == "__main__":
    unittest.main()
