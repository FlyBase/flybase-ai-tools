#!/usr/bin/env python3
"""Check release volume capacity and stage one streamed file on Linux."""

import argparse
from contextlib import contextmanager
import fcntl
import hashlib
import os
from pathlib import Path
import re
import sys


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


@contextmanager
def directory_fd(path):
    fd = os.open(path, os.O_RDONLY | os.O_DIRECTORY)
    try:
        yield fd
    finally:
        os.close(fd)


def stage(volume, destination, size, digest, stream, check_only):
    volume = Path(volume).resolve(strict=True)
    if os.path.basename(os.fspath(destination)) in ("", ".", ".."):
        raise ValueError("destination must name a new file")
    destination = Path(destination)
    parent = destination.parent.resolve(strict=True)
    if not volume.is_mount() or not parent.is_relative_to(volume) or parent.stat().st_dev != volume.stat().st_dev:
        raise ValueError("destination must be on the specified mounted volume")
    if size < 1 or not re.fullmatch(r"[0-9a-f]{64}", digest):
        raise ValueError("expected a positive byte count and SHA-256")
    with directory_fd(volume) as lock, directory_fd(parent) as directory:
        fcntl.flock(lock, fcntl.LOCK_EX)
        try:
            os.stat(destination.name, dir_fd=directory, follow_symlinks=False)
        except FileNotFoundError:
            pass
        else:
            raise FileExistsError(destination)
        check_space(volume, size)
        # An unnamed inode is reclaimed by the kernel even on SIGKILL or reboot.
        fd = os.open(".", os.O_TMPFILE | os.O_RDWR, 0o600, dir_fd=directory)
        with os.fdopen(fd, "wb") as out:
            if check_only:
                return
            actual = hashlib.sha256()
            remaining = size
            while remaining:
                chunk = stream.read(min(1024 * 1024, remaining))
                if not chunk:
                    raise ValueError("upload shorter than declared size")
                actual.update(chunk)
                out.write(chunk)
                remaining -= len(chunk)
            if stream.read(1):
                raise ValueError("upload exceeds declared size")
            if actual.hexdigest() != digest:
                raise ValueError("upload SHA-256 mismatch")
            out.flush()
            os.fchmod(out.fileno(), 0o444)
            os.fsync(out.fileno())
            read_fd = os.open(f"/proc/self/fd/{out.fileno()}", os.O_RDONLY)
        try:
            # dst_dir_fd selects linkat(2). Following the proc fd links the inode.
            os.link(f"/proc/self/fd/{read_fd}", destination.name, dst_dir_fd=directory, follow_symlinks=True)
            os.fsync(directory)
        finally:
            os.close(read_fd)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("volume", type=Path, help="existing filesystem mount point")
    parser.add_argument("destination", help="new file in an existing directory")
    parser.add_argument("size", type=int, help="uncompressed size in bytes")
    parser.add_argument("sha256", help="SHA-256 of the uncompressed file")
    parser.add_argument("--check-only", action="store_true", help="check capacity before starting the transfer")
    args = parser.parse_args()
    try:
        stage(args.volume, args.destination, args.size, args.sha256, sys.stdin.buffer, args.check_only)
    except (OSError, EOFError, ValueError) as error:
        parser.exit(1, f"{error}\n")
