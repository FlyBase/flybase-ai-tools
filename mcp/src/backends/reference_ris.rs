//! Citation Manager records built from a complete FlyMart release dump.
use crate::backends::sealed_sqlite;
use anyhow::{Context, Result, ensure};
use flate2::{Decompress, FlushDecompress, Status};
use rusqlite::{Connection, OptionalExtension};
use std::{path::Path, sync::Mutex};

const MAX_RECORD_BYTES: i64 = 2 * 1024 * 1024;
// zlib compressBound for the standard window and memory level.
const MAX_COMPRESSED_BYTES: i64 = MAX_RECORD_BYTES
    + (MAX_RECORD_BYTES >> 12)
    + (MAX_RECORD_BYTES >> 14)
    + (MAX_RECORD_BYTES >> 25)
    + 13;

pub(crate) struct ReferenceRis {
    db: Mutex<Connection>,
}

impl ReferenceRis {
    pub(crate) fn load(path: &Path, release: &str) -> Result<Self> {
        let db = sealed_sqlite::open(path)?;
        let meta = |key: &str| -> Result<String> {
            db.query_row("SELECT value FROM metadata WHERE key=?1", [key], |row| {
                row.get(0)
            })
            .with_context(|| format!("read reference RIS metadata key {key}"))
        };
        for (key, expected) in [
            ("schema", "1"),
            ("release", release),
            ("scope", "full-release"),
            ("complete", "true"),
        ] {
            ensure!(meta(key)? == expected, "incompatible reference RIS {key}");
        }
        let dump_hash = meta("dump_sha256")?;
        ensure!(
            dump_hash.len() == 64 && dump_hash.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid reference dump SHA-256"
        );
        let expected_count: i64 = meta("records")?.parse()?;
        let count: i64 = db.query_row("SELECT count(*) FROM ris", [], |row| row.get(0))?;
        ensure!(
            count > 0 && count == expected_count,
            "incomplete reference RIS index"
        );
        db.pragma_update(None, "cache_size", -2048)?;
        Ok(Self { db: Mutex::new(db) })
    }

    pub(crate) fn get(&self, id: &str) -> Result<Option<String>> {
        let row: Option<(Option<i64>, Option<Vec<u8>>)> = self
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("lock reference RIS index"))?
            .prepare_cached(
                "SELECT CASE WHEN typeof(bytes) = 'integer' THEN bytes END,
                        CASE WHEN typeof(bytes) = 'integer' AND typeof(body) = 'blob'
                             THEN CASE WHEN bytes BETWEEN 1 AND ?2
                                        AND length(body) BETWEEN 1 AND ?3 THEN body END
                        END
                 FROM ris WHERE id=?1",
            )?
            .query_row(
                rusqlite::params![id, MAX_RECORD_BYTES, MAX_COMPRESSED_BYTES],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((len, body)) = row else {
            return Ok(None);
        };
        let (len, body) = len
            .zip(body)
            .context("invalid or oversized reference RIS record")?;
        decode_record(id, usize::try_from(len)?, &body).map(Some)
    }
}

fn decode_record(id: &str, len: usize, body: &[u8]) -> Result<String> {
    let mut record = vec![0; len + 1];
    let mut decoder = Decompress::new(true);
    let status = decoder.decompress(body, &mut record, FlushDecompress::Finish)?;
    ensure!(
        status == Status::StreamEnd
            && decoder.total_in() == body.len() as u64
            && decoder.total_out() == len as u64,
        "incomplete or oversized reference RIS record"
    );
    record.truncate(len);
    let record = String::from_utf8(record).context("invalid reference RIS text")?;
    ensure!(
        record.starts_with("TY  - ")
            && record
                .lines()
                .nth(2)
                .and_then(|line| line.strip_prefix("ID  - "))
                == Some(id)
            && record.ends_with("ER  - \n\n"),
        "invalid reference RIS record structure"
    );
    Ok(record)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::ZlibEncoder};
    use std::{fs, io::Write};

    #[test]
    fn requires_complete_release_index_and_reads_an_exact_utf8_record() {
        let path = std::env::temp_dir().join(format!(
            "mcp-reference-ris-{}-{}.sqlite",
            std::process::id(),
            rand::random::<u64>(),
        ));
        let db = Connection::open(&path).unwrap();
        db.execute_batch(
            "CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL);
             CREATE TABLE ris(id TEXT PRIMARY KEY,bytes INTEGER,body BLOB);",
        )
        .unwrap();
        let hash = "0".repeat(64);
        for (key, value) in [
            ("release", "FB2026_03"),
            ("schema", "1"),
            ("scope", "full-release"),
            ("records", "3"),
            ("complete", "true"),
            ("dump_sha256", hash.as_str()),
        ] {
            db.execute("INSERT INTO metadata VALUES (?1,?2)", [key, value])
                .unwrap();
        }
        let text = "TY  - JOUR\nU1  - paper\nID  - FBrf0259457\nAU  - Öztürk-Çolak, A.\nER  - \n\n";
        let mut compressed = ZlibEncoder::new(Vec::new(), Compression::default());
        compressed.write_all(text.as_bytes()).unwrap();
        let blob = compressed.finish().unwrap();
        let mut extra = blob.clone();
        extra.push(0);
        assert!(decode_record("FBrf0259457", text.len(), &extra).is_err());
        assert!(decode_record("FBrf0259457", text.len() - 1, &blob).is_err());
        db.execute(
            "INSERT INTO ris VALUES (?1,?2,?3)",
            rusqlite::params!["FBrf0259457", i64::try_from(text.len()).unwrap(), blob],
        )
        .unwrap();
        db.execute_batch(
            "INSERT INTO ris VALUES('FBrf0000001', 20, CAST(zeroblob(2097153) AS TEXT));
             INSERT INTO ris VALUES('FBrf0000002', CAST(zeroblob(2097153) AS TEXT), X'01');",
        )
        .unwrap();
        drop(db);

        assert!(ReferenceRis::load(&path, "FB2026_04").is_err());
        let index = ReferenceRis::load(&path, "FB2026_03").unwrap();
        assert_eq!(index.get("FBrf0259457").unwrap().as_deref(), Some(text));
        assert!(index.get("FBrf9999999").unwrap().is_none());
        assert!(index.get("FBrf0000001").is_err());
        assert!(index.get("FBrf0000002").is_err());
        drop(index);
        fs::remove_file(path).unwrap();
    }
}
