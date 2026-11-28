//! Read-only FASTA records and chromosome blocks from the sequence release files.

use crate::{
    error::{ToolError, ToolResult},
    limits::MAX_JSON_BYTES,
};
use anyhow::{Context, Result, ensure};
use flate2::read::ZlibDecoder;
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use std::{io::Read, path::Path, sync::Mutex};

const BLOCK_SIZE: u64 = 64 * 1024;
const FASTA_BUDGET: usize = MAX_JSON_BYTES - 8 * 1024;
pub(crate) const TOOL: &str = "get_sequence";

const ID_FASTA: &str = "SELECT bytes, CASE WHEN bytes <= ?2 THEN fasta END
    FROM records WHERE id = ?1";
const CHROMOSOME_LENGTH: &str = "SELECT length FROM chromosomes WHERE name = ?1";
const CHROMOSOME_BLOCKS: &str = "SELECT block, residues FROM genome
    WHERE name = ?1 AND block BETWEEN ?2 AND ?3 ORDER BY block";

pub(crate) struct BulkSequence {
    db: Mutex<Connection>,
}

pub(crate) struct BulkRegion {
    pub chromosome: String,
    pub start: u64,
    pub end: u64,
    pub strand: i8,
}

#[derive(Default)]
pub(crate) struct FastaBatch {
    pub fasta: String,
    pub records: usize,
    pub missing: usize,
}

fn backend_error(error: impl std::fmt::Display) -> ToolError {
    tracing::error!(tool = TOOL, %error, "bulk sequence index error");
    ToolError::BackendUnavailable {
        tool: TOOL,
        message: "bulk sequence data could not be read".into(),
    }
}

pub(crate) fn too_many_bytes() -> ToolError {
    ToolError::LimitExceeded {
        tool: TOOL,
        message: "bulk FASTA exceeds the response size limit; request fewer or smaller items"
            .into(),
    }
}

fn decode(data: &[u8], expected: usize) -> Result<Vec<u8>> {
    let mut decoded = Vec::new();
    ZlibDecoder::new(data)
        .take(expected as u64 + 1)
        .read_to_end(&mut decoded)?;
    ensure!(
        decoded.len() == expected,
        "incorrect indexed sequence length"
    );
    Ok(decoded)
}

impl FastaBatch {
    fn remaining(&self) -> usize {
        FASTA_BUDGET - self.fasta.len()
    }

    fn append(&mut self, fasta: &str, found: bool) -> ToolResult<()> {
        if fasta.len() > self.remaining() {
            return Err(too_many_bytes());
        }
        self.fasta.push_str(fasta);
        if found {
            self.records += 1;
        } else {
            self.missing += 1;
        }
        Ok(())
    }
}

impl BulkSequence {
    pub(crate) fn load(path: &Path, release: &str) -> Result<Self> {
        let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .with_context(|| format!("open bulk sequence index {}", path.display()))?;
        for (key, expected) in [("schema", "1"), ("release", release), ("complete", "true")] {
            let actual: String =
                db.query_row("SELECT value FROM metadata WHERE key = ?1", [key], |row| {
                    row.get(0)
                })?;
            ensure!(actual == expected, "incompatible bulk sequence {key}");
        }
        db.prepare_cached(ID_FASTA)?;
        db.prepare_cached(CHROMOSOME_LENGTH)?;
        db.prepare_cached(CHROMOSOME_BLOCKS)?;
        Ok(Self { db: Mutex::new(db) })
    }

    pub(crate) fn ids(&self, ids: Vec<String>) -> ToolResult<FastaBatch> {
        let db = self.db.lock().map_err(backend_error)?;
        let mut stmt = db.prepare_cached(ID_FASTA).map_err(backend_error)?;
        let mut batch = FastaBatch::default();
        let mut missing = Vec::new();
        for id in ids {
            let record: Option<(i64, Option<Vec<u8>>)> = stmt
                .query_row(rusqlite::params![id, batch.remaining() as i64], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })
                .optional()
                .map_err(backend_error)?;
            match record {
                Some((size, Some(data))) => {
                    let size = usize::try_from(size).map_err(backend_error)?;
                    let fasta = decode(&data, size).map_err(backend_error)?;
                    batch.append(std::str::from_utf8(&fasta).map_err(backend_error)?, true)?;
                }
                Some((_, None)) => return Err(too_many_bytes()),
                None => missing.push(id),
            }
        }
        for id in missing {
            batch.append(&format!(">{id} not found\n\n"), false)?;
        }
        Ok(batch)
    }

    pub(crate) fn regions(&self, regions: Vec<BulkRegion>) -> ToolResult<FastaBatch> {
        let db = self.db.lock().map_err(backend_error)?;
        let mut sizes = db
            .prepare_cached(CHROMOSOME_LENGTH)
            .map_err(backend_error)?;
        let mut blocks = db
            .prepare_cached(CHROMOSOME_BLOCKS)
            .map_err(backend_error)?;
        let mut batch = FastaBatch::default();
        for region in regions {
            let strand = if region.strand < 0 { '-' } else { '+' };
            let chromosome = region.chromosome;
            let start = region.start;
            let end = region.end;
            let header = format!(">{chromosome}:{start}-{end}({strand})");
            let length: Option<i64> = sizes
                .query_row([&chromosome], |row| row.get(0))
                .optional()
                .map_err(backend_error)?;
            let length = length
                .map(u64::try_from)
                .transpose()
                .map_err(backend_error)?;
            let Some(length) = length.filter(|length| start <= end && start <= *length) else {
                batch.append(
                    &format!("{header} not found: Failed to retrieve sequence.\n"),
                    false,
                )?;
                continue;
            };
            let start = start - 1;
            let end = end.min(length);
            if end - start > batch.remaining() as u64 {
                return Err(too_many_bytes());
            }
            let first = start / BLOCK_SIZE;
            let last = (end - 1) / BLOCK_SIZE;
            let mut rows = blocks
                .query(rusqlite::params![chromosome, first as i64, last as i64])
                .map_err(backend_error)?;
            let mut residues = Vec::with_capacity((end - start) as usize);
            for block in first..=last {
                let row = rows.next().map_err(backend_error)?;
                let row = row.ok_or_else(|| backend_error("missing chromosome block"))?;
                let number = row.get::<_, i64>(0).map_err(backend_error)?;
                if block as i64 != number {
                    return Err(backend_error("unexpected chromosome block"));
                }
                let data: Vec<u8> = row.get(1).map_err(backend_error)?;
                let offset = block * BLOCK_SIZE;
                let block_len = (length - offset).min(BLOCK_SIZE) as usize;
                let part = decode(&data, block_len).map_err(backend_error)?;
                let from = start.saturating_sub(offset) as usize;
                let to = (end - offset).min(BLOCK_SIZE) as usize;
                residues.extend_from_slice(&part[from..to]);
            }
            if region.strand < 0 {
                residues.reverse();
                residues.iter_mut().for_each(|b| *b = complement(*b));
            }
            let mut fasta = format!("{header}\n");
            for line in residues.chunks(80) {
                fasta.push_str(std::str::from_utf8(line).map_err(backend_error)?);
                fasta.push('\n');
            }
            batch.append(&fasta, true)?;
        }
        Ok(batch)
    }
}

// Use the same IUPAC complements as the reference FASTA reader, preserving case.
fn complement(base: u8) -> u8 {
    let mapped = match base.to_ascii_uppercase() {
        b'A' => b'T',
        b'T' | b'U' => b'A',
        b'C' => b'G',
        b'G' => b'C',
        b'M' => b'K',
        b'K' => b'M',
        b'R' => b'Y',
        b'Y' => b'R',
        b'V' => b'B',
        b'B' => b'V',
        b'H' => b'D',
        b'D' => b'H',
        other => other,
    };
    if base.is_ascii_lowercase() {
        mapped.to_ascii_lowercase()
    } else {
        mapped
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::ZlibEncoder};
    use std::io::Write;

    fn compressed(bytes: &[u8]) -> Vec<u8> {
        let mut zlib = ZlibEncoder::new(Vec::new(), Compression::default());
        zlib.write_all(bytes).unwrap();
        zlib.finish().unwrap()
    }

    fn fixture() -> BulkSequence {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE records (id TEXT PRIMARY KEY, bytes INTEGER, fasta BLOB);
             CREATE TABLE chromosomes (name TEXT PRIMARY KEY, length INTEGER);
             CREATE TABLE genome (name TEXT, block INTEGER, residues BLOB, PRIMARY KEY (name, block));",
        )
        .unwrap();
        let fasta = b">FBgn0000002 name=gene; species=Dmel; \nTGCA\n";
        db.execute(
            "INSERT INTO records VALUES ('FBgn0000002', ?1, ?2)",
            rusqlite::params![fasta.len() as i64, compressed(fasta)],
        )
        .unwrap();
        db.execute(
            "INSERT INTO records VALUES ('FBgn0000003', ?1, X'')",
            [MAX_JSON_BYTES as i64],
        )
        .unwrap();
        let mut first = vec![b'A'; BLOCK_SIZE as usize];
        first[BLOCK_SIZE as usize - 2..].copy_from_slice(b"aR");
        db.execute(
            "INSERT INTO chromosomes VALUES ('X', ?1)",
            [BLOCK_SIZE as i64 + 3],
        )
        .unwrap();
        db.execute(
            "INSERT INTO genome VALUES ('X', 0, ?1)",
            [compressed(&first)],
        )
        .unwrap();
        db.execute(
            "INSERT INTO genome VALUES ('X', 1, ?1)",
            [compressed(b"cmN")],
        )
        .unwrap();
        BulkSequence { db: Mutex::new(db) }
    }

    #[test]
    fn ids_put_missing_after_exact_records_and_bound_output() {
        let index = fixture();
        let result = index
            .ids(vec!["FBgn0000001".into(), "FBgn0000002".into()])
            .unwrap();
        assert_eq!(result.records, 1);
        assert_eq!(result.missing, 1);
        assert_eq!(
            result.fasta,
            ">FBgn0000002 name=gene; species=Dmel; \nTGCA\n>FBgn0000001 not found\n\n"
        );
        let err = index.ids(vec!["FBgn0000003".into()]).err().unwrap();
        assert_eq!(err.code(), "limit_exceeded");
    }

    #[test]
    fn regions_cross_blocks_clip_residues_and_keep_missing_and_duplicates_in_order() {
        let region = |chromosome: &str, start, end| BulkRegion {
            chromosome: chromosome.to_owned(),
            start,
            end,
            strand: -1,
        };
        let result = fixture()
            .regions(vec![
                region("X", BLOCK_SIZE - 1, BLOCK_SIZE + 5),
                region("unknown", 1, 10),
                region("X", BLOCK_SIZE - 1, BLOCK_SIZE + 5),
            ])
            .unwrap();
        assert_eq!(result.records, 2);
        assert_eq!(result.missing, 1);
        assert_eq!(
            result.fasta,
            concat!(
                ">X:65535-65541(-)\nNkgYt\n",
                ">unknown:1-10(-) not found: Failed to retrieve sequence.\n",
                ">X:65535-65541(-)\nNkgYt\n",
            )
        );
    }
}
