#!/usr/bin/env python3
"""Check release volume capacity and stage one gzip-streamed file on Linux."""

import argparse
from contextlib import suppress
import fcntl
import gzip
import hashlib
import os
from pathlib import Path
import re
import sys
import tempfile


def check_space(volume, incoming):
    fs = os.statvfs(volume)
    block = fs.f_frsize
    if block <= 0 or fs.f_blocks <= 0 or not 0 <= fs.f_bavail <= fs.f_bfree <= fs.f_blocks:
        raise ValueError("invalid filesystem capacity")
    used = fs.f_blocks - fs.f_bfree
    usable = used + fs.f_bavail
    needed = (incoming + block - 1) // block
    # All existing release files and retained rollback copies are already in used.
    if not usable or needed > fs.f_bavail or (used + needed) * 100 >= usable * 85:
        raise ValueError(
            f"{volume}: staging {incoming} bytes would reach the 85% disk limit "
            f"({used * block} bytes used, {fs.f_bavail * block} available)"
        )
    print(f"{volume}: projected use {(used + needed) * 100 / usable:.2f}% "
          f"after adding {incoming} bytes", file=sys.stderr)


def stage(volume, destination, size, digest, stream, check_only):
    volume = Path(volume).resolve(strict=True)
    parent = Path(destination).parent.resolve(strict=True)
    destination = parent / Path(destination).name
    if not volume.is_mount() or not parent.is_relative_to(volume) or parent.stat().st_dev != volume.stat().st_dev:
        raise ValueError("destination must be on the specified mounted volume")
    if size < 1 or not re.fullmatch(r"[0-9a-f]{64}", digest):
        raise ValueError("expected a positive uncompressed byte count and SHA-256")
    # Uploader processes on the same volume take the same lock, including across release directories.
    fd = os.open(volume, os.O_RDONLY | os.O_DIRECTORY)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX)
        if os.path.lexists(destination):
            raise FileExistsError(destination)
        check_space(volume, size)
        if check_only:
            return
        with tempfile.NamedTemporaryFile(dir=parent, prefix=".release-", delete=False) as out:
            tmp = Path(out.name)
            try:
                actual = hashlib.sha256()
                count = 0
                with gzip.GzipFile(fileobj=stream, mode="rb") as src:
                    while chunk := src.read(min(1024 * 1024, size - count + 1)):
                        count += len(chunk)
                        if count > size:
                            raise ValueError("upload exceeds declared size")
                        actual.update(chunk)
                        out.write(chunk)
                if count != size or actual.hexdigest() != digest:
                    raise ValueError("upload size or SHA-256 mismatch")
                out.flush()
                os.fchmod(out.fileno(), 0o444)
                os.fsync(out.fileno())
                os.link(tmp, destination)
            finally:
                with suppress(FileNotFoundError):
                    tmp.unlink()
    finally:
        os.close(fd)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("volume", type=Path, help="existing filesystem mount point")
    parser.add_argument("destination", type=Path, help="new file in an existing directory")
    parser.add_argument("size", type=int, help="uncompressed size in bytes")
    parser.add_argument("sha256", help="SHA-256 of the uncompressed file")
    parser.add_argument("--check-only", action="store_true", help="check capacity before starting the transfer")
    args = parser.parse_args()
    try:
        stage(args.volume, args.destination, args.size, args.sha256, sys.stdin.buffer, args.check_only)
    except (OSError, EOFError, ValueError) as error:
        parser.exit(1, f"{error}\n")
