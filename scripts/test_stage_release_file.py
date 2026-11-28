import fcntl
import hashlib
import io
import subprocess
import sys
import tempfile
import time
import os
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
        with tempfile.TemporaryDirectory() as folder, patch.object(Path, "is_mount", return_value=True), \
                patch.object(upload.os, "statvfs", return_value=fs):
            volume = Path(folder)
            destination = volume / "index.sqlite"

            def run(stream, *, size=len(data), digest=sha, check=False):
                upload.stage(volume, destination, size, digest, stream, check)

            for invalid in ("", ".", "/", "..", f"{volume}/new/", f"{volume}/new/.", f"{volume}/.."):
                with self.assertRaisesRegex(ValueError, "destination must name"):
                    upload.stage(volume, invalid, 1, sha, None, True)
            for ending in ("/", "/."):
                proc = subprocess.run(
                    [sys.executable, upload.__file__, folder, str(destination) + ending,
                     "1", sha, "--check-only"], capture_output=True, check=False,
                )
                self.assertEqual(proc.returncode, 1)
                self.assertIn(b"destination must name a new file", proc.stderr)
            run(None, check=True)
            self.assertEqual(list(volume.iterdir()), [])
            with patch.object(upload, "check_space", side_effect=ValueError("85%")):
                with self.assertRaisesRegex(ValueError, "85%"):
                    run(None)
            stream = io.BytesIO(data)
            with self.assertRaisesRegex(ValueError, "exceeds declared size"):
                run(stream, size=1, digest=hashlib.sha256(data[:1]).hexdigest())
            self.assertEqual(stream.tell(), 2)
            for stream, digest, message in [(data, "0" * 64, "SHA-256 mismatch"),
                                            (data[:-3], sha, "shorter than declared size")]:
                with self.assertRaisesRegex(ValueError, message):
                    run(io.BytesIO(stream), digest=digest)
                self.assertEqual(list(volume.iterdir()), [])
            link = os.link

            def other_writer(source, name, **kwargs):
                destination.write_bytes(b"another file")
                return link(source, name, **kwargs)

            with patch.object(upload.os, "link", side_effect=other_writer):
                with self.assertRaises(FileExistsError):
                    run(io.BytesIO(data))
            self.assertEqual(destination.read_bytes(), b"another file")
            destination.unlink()
            run(io.BytesIO(data))
            self.assertEqual(destination.read_bytes(), data)
            self.assertEqual(destination.stat().st_mode & 0o777, 0o444)
            with self.assertRaises(FileExistsError):
                run(None)


    @unittest.skipUnless(Path("/dev/shm").is_mount(), "requires a Linux tmpfs")
    def test_interrupted_pipe_reclaims_space_and_volume_lock(self):
        with tempfile.TemporaryDirectory(dir="/dev/shm") as folder:
            path = Path(folder) / "release"
            data = b"x" * (2 * 1024 * 1024)
            args = [sys.executable, upload.__file__, "/dev/shm", str(path), str(len(data)),
                    hashlib.sha256(data).hexdigest()]
            with subprocess.Popen(args, stdin=subprocess.PIPE, stderr=subprocess.PIPE) as child:
                try:
                    self.assertIn(b"projected use", child.stderr.readline())
                    child.stdin.write(data[:1024 * 1024 + 8192])
                    child.stdin.flush()
                    # Confirm allocated blocks exist before killing the receiver.
                    limit = time.monotonic() + 4
                    while time.monotonic() < limit:
                        paths = Path(f"/proc/{child.pid}/fd").iterdir()
                        if any(st.st_dev == path.parent.stat().st_dev and st.st_nlink == 0
                               and st.st_blocks >= 2048 for st in (item.stat() for item in paths)):
                            break
                        time.sleep(0.01)
                    else:
                        self.fail("receiver did not allocate the first MiB")
                    with upload.directory_fd("/dev/shm") as fd:
                        with self.assertRaises(BlockingIOError):
                            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    self.assertEqual(list(path.parent.iterdir()), [])
                finally:
                    child.kill()
                    child.wait(timeout=5)
            self.assertEqual(list(path.parent.iterdir()), [])
            subprocess.run(args, input=data, check=True, timeout=5)
            self.assertEqual(path.read_bytes(), data)


if __name__ == "__main__":
    unittest.main()
