#!/usr/bin/env python3
"""Build the immutable native QuickSearch RNA-seq profile index from FlyBase release files."""

from argparse import ArgumentParser
from contextlib import closing
from hashlib import file_digest, sha256
import html
import json
from pathlib import Path
import re
import shutil
import sqlite3
import subprocess
from tempfile import TemporaryDirectory


DATASETS = {"Stages": 30, "Tissues": 29, "Treatments": 25, "Cells": 24}
GENE = re.compile(r"FBgn[0-9]{7}\Z")
BDB = r'''
use strict;
use warnings;
use DB_File;
use Fcntl qw(O_RDONLY);
my ($path, $kind) = @ARGV;
tie my %table, 'DB_File', $path, O_RDONLY, 0, $DB_HASH or die "open $path: $!";
my %ids;
while (<STDIN>) { chomp; $ids{$_} = 1; }
if ($kind eq 'symbol') {
    for my $id (sort keys %ids) {
        next unless exists $table{$id};
        my ($value) = split /\t/, $table{$id}, 2;
        print unpack('H*', $id), "\t", unpack('H*', $value), "\n";
    }
} else {
    while (my ($key, $value) = each %table) {
        my ($id) = split /\t/, $value, 2;
        next unless defined $id && exists $ids{$id};
        print unpack('H*', $key), "\t", unpack('H*', $id), "\n";
    }
}
'''


def read_profiles(path, width):
    raw = path.read_bytes()
    labels, groups, rows = [], [], []
    lines = iter(raw.decode().splitlines())
    for line in lines:
        if line.startswith('#'):
            break
        key, label = line.split('\t', 1)
        label = html.unescape(label)
        if len(key) == 2 and int(key) == len(labels) + 1:
            labels.append(label)
        elif re.fullmatch(r'[0-9]{4}', key):
            first, last = int(key[:2]), int(key[2:])
            if not 1 <= first < last <= width:
                raise ValueError(f"{path}: invalid sample group {key}")
            groups.append(dict(first_sample=first, last_sample=last, label=label))
        else:
            raise ValueError(f"{path}: invalid sample label {key}")
    if len(labels) != width or not all(labels):
        raise ValueError(f"{path}: expected {width} sample labels")
    for line in lines:
        if line.startswith('#'):
            break
        if not re.fullmatch(r'[0-9]+\t[0-9]+', line):
            raise ValueError(f"{path}: malformed profile header")
    seen = set()
    for line in lines:
        gene, *raw_bins = line.split()
        bins = bytes(map(int, raw_bins))
        if not GENE.fullmatch(gene) or gene in seen or len(bins) != width or any(b < 1 or b > 8 for b in bins):
            raise ValueError(f"{path}: invalid profile row for {gene}")
        seen.add(gene)
        rows.append((gene, bins))
    if not rows:
        raise ValueError(f"{path}: no gene profiles")
    return rows, {'labels': labels, 'groups': groups, 'gene_count': len(rows)}, sha256(raw).hexdigest()


def read_resolver(path, kind, ids, folder, expected):
    # Hash and read the same private snapshot even if the release path is replaced.
    with TemporaryDirectory(dir=folder) as input_dir:
        snapshot = Path(input_dir) / path.name
        shutil.copyfile(path, snapshot)
        with snapshot.open('rb') as raw:
            source_hash = file_digest(raw, 'sha256').hexdigest()
        verify_digest(path.name, source_hash, expected)
        output = subprocess.run(['perl', '-e', BDB, str(snapshot), kind], check=True,
                                input=ids, stdout=subprocess.PIPE).stdout
    entries = []
    for line in output.decode('ascii').splitlines():
        key, value = (bytes.fromhex(part).decode('utf-8') for part in line.split('\t'))
        if not key or not value or '\x00' in key or '\x00' in value:
            raise ValueError(f"{path}: malformed {kind} resolver entry")
        entries.append((key, value))
    if not entries:
        raise ValueError(f"{path}: no {kind} entries")
    return sorted(entries), source_hash


def verify_digest(name, digest, expected):
    if digest != expected:
        raise ValueError(f'{name}: digest does not match the release source manifest')


def build(root, release, output, expected):
    sources, datasets = {}, {}
    with TemporaryDirectory(dir=output.parent) as folder:
        temporary = Path(folder) / 'profiles.sqlite'
        with closing(sqlite3.connect(temporary)) as db:
            db.executescript('''
                CREATE TABLE metadata(key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
                CREATE TABLE profile(dataset TEXT, gene TEXT, bins BLOB NOT NULL,
                    PRIMARY KEY(dataset, gene)) WITHOUT ROWID;
                CREATE TABLE symbol(gene TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
                CREATE TABLE alias(value TEXT PRIMARY KEY, gene TEXT NOT NULL) WITHOUT ROWID;
            ''')
            genes = set()
            for name, width in DATASETS.items():
                dataset = f'modENCODE_{name}'
                path = root / 'indices/arrays' / f'expr_gensearch_{name.lower()}2.cat'
                rows, options, digest = read_profiles(path, width)
                relative = str(path.relative_to(root))
                verify_digest(relative, digest, expected.get(relative))
                db.executemany('INSERT INTO profile VALUES(?,?,?)', ((dataset, gene, bins) for gene, bins in sorted(rows)))
                genes.update(gene for gene, _ in rows)
                datasets[dataset] = options
                sources[relative] = {'sha256': digest, 'rows': len(rows)}
            ids = ('\n'.join(sorted(genes)) + '\n').encode('ascii')
            for filename, table in (('id_resolver', 'symbol'), ('sym_resolver', 'alias')):
                path = root / 'indices/crossrefs' / f'{filename}.bdbhash'
                relative = str(path.relative_to(root))
                rows, digest = read_resolver(path, table, ids, folder, expected.get(relative))
                sql = {'symbol': 'INSERT INTO symbol VALUES(?,?)', 'alias': 'INSERT INTO alias VALUES(?,?)'}
                db.executemany(sql[table], rows)
                sources[relative] = {'sha256': digest, 'rows': len(rows)}
            metadata = dict(schema='1', scope='full-release', complete='true', release=release,
                            datasets=json.dumps(datasets, sort_keys=True), sources=json.dumps(sources, sort_keys=True))
            db.executemany('INSERT INTO metadata VALUES(?,?)', sorted(metadata.items()))
            db.commit()
            if db.execute('PRAGMA integrity_check').fetchone() != ('ok',):
                raise ValueError('RNA-seq profile index failed integrity_check')
        output.hardlink_to(temporary)
    return sources


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument('--flybase-root', required=True, type=Path)
    parser.add_argument('--release', required=True)
    parser.add_argument('--source-manifest', required=True, type=Path)
    parser.add_argument('--output', required=True, type=Path)
    args = parser.parse_args()
    if not re.fullmatch(r'FB[0-9]{4}_[0-9]{2}', args.release):
        parser.error('use a FlyBase release identifier such as FB2026_03')
    if args.output.exists():
        parser.error('choose a new output path')
    manifest = json.loads(args.source_manifest.read_bytes())
    if manifest.get('release') != args.release or not isinstance(manifest.get('sha256'), dict):
        parser.error('use a checksum manifest for the selected FlyBase data release')
    metadata = build(args.flybase_root, args.release, args.output, manifest['sha256'])
    print(json.dumps({'release': args.release, 'sources': metadata}, indent=2, sort_keys=True))


if __name__ == '__main__':
    main()
