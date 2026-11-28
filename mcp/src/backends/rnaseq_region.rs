//! Read the release's indexed RNA-seq signal catalogs.
use crate::error::{ToolError, ToolResult};
use anyhow::{Context, ensure};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File},
    io::{BufRead, BufReader, ErrorKind, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::Semaphore;
use url::Url;

pub(crate) const TOOL: &str = "rnaseq_by_region";
const READ_LIMIT: usize = 16 * 1024 * 1024;
const LINE_LIMIT: usize = 1024 * 1024;
const BUFFER_BYTES: usize = 8 * 1024;
const SCAN_TIME: Duration = Duration::from_secs(5);
const MILLION: i64 = 1_000_000;
const SELECT_OFFSET: &str = "SELECT value FROM maps WHERE source = ?1 AND id = ?2";

#[derive(Clone, Copy, Default, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SignalDataset {
    /// 30 modENCODE developmental stages.
    #[default]
    CelnikerWiggle,
    /// 58 strand-specific modENCODE tissue samples.
    TissuesStranded,
}

impl SignalDataset {
    fn key(self) -> &'static str {
        match self {
            Self::CelnikerWiggle => "celniker_wiggle",
            Self::TissuesStranded => "tissues_stranded",
        }
    }
}

#[derive(Deserialize)]
struct Settings {
    subsets: Vec<String>,
    report: String,
}

struct Catalog {
    settings: Settings,
    path: PathBuf,
    size: u64,
}

#[derive(Debug)]
pub(crate) struct SignalResult {
    pub report: String,
    pub subsets: Vec<String>,
    pub signals: BTreeMap<String, f64>,
}

pub(crate) struct RegionSignals {
    db: Mutex<Connection>,
    stages: Catalog,
    tissues: Catalog,
    workers: Arc<Semaphore>,
}

impl RegionSignals {
    pub fn load(dir: &Path, release: &str) -> anyhow::Result<Self> {
        let configured_path = dir.join("rnaseq-expression.sqlite");
        let path = configured_path
            .canonicalize()
            .with_context(|| format!("locate RNA-seq region index in {}", dir.display()))?;
        require_no_sidecars(&configured_path)?;
        if path != configured_path {
            require_no_sidecars(&path)?;
        }
        let mut header = [0; 20];
        File::open(&path)?.read_exact(&mut header)?;
        // The SQLite header stores write/read format versions at bytes 18 and 19.
        // Immutable file binds require a sealed database with no WAL state.
        ensure!(
            &header[..16] == b"SQLite format 3\0" && header[18..20] == [1, 1],
            "RNA-seq region index must be a sealed rollback-mode SQLite file"
        );
        let mut uri = Url::from_file_path(&path)
            .map_err(|_| anyhow::anyhow!("invalid RNA-seq region index path"))?;
        uri.set_query(Some("immutable=1"));
        let db = Connection::open_with_flags(
            uri.as_str(),
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
        )
        .with_context(|| format!("open RNA-seq region index in {}", dir.display()))?;
        db.busy_timeout(Duration::ZERO)?;
        db.pragma_update(None, "cache_size", -2048)?;
        for (key, expected) in [
            ("schema", "1"),
            ("scope", "full-release"),
            ("complete", "true"),
            ("release", release),
        ] {
            let value: String =
                db.query_row("SELECT value FROM metadata WHERE key = ?1", [key], |row| {
                    row.get(0)
                })?;
            ensure!(value == expected, "incompatible RNA-seq region {key}");
        }
        db.prepare_cached(SELECT_OFFSET)?;

        let load = |dataset: SignalDataset| -> anyhow::Result<Catalog> {
            let key = dataset.key();
            let value: String =
                db.query_row("SELECT value FROM settings WHERE name = ?1", [key], |row| {
                    row.get(0)
                })?;
            let settings: Settings = serde_json::from_str(&value)?;
            ensure!(
                settings.report.strip_prefix("FBlc").is_some_and(|id| {
                    id.len() == 7 && id.bytes().all(|byte| byte.is_ascii_digit())
                }),
                "invalid RNA-seq region dataset report"
            );
            let unique: HashSet<_> = settings.subsets.iter().collect();
            ensure!(
                !unique.is_empty()
                    && unique.len() <= 100
                    && unique.len() == settings.subsets.len()
                    && unique.iter().all(|name| {
                        !name.is_empty()
                            && name.len() <= 128
                            && name
                                .bytes()
                                .all(|byte| byte.is_ascii_alphanumeric() || b"_+.-".contains(&byte))
                    }),
                "invalid RNA-seq region dataset subsets"
            );
            let path = dir.join(format!("rna-{key}.cat"));
            let metadata = File::open(&path)
                .with_context(|| format!("open RNA-seq signal catalog {}", path.display()))?
                .metadata()?;
            ensure!(
                metadata.is_file() && metadata.len() > 0,
                "invalid RNA-seq signal catalog"
            );
            Ok(Catalog {
                settings,
                path,
                size: metadata.len(),
            })
        };
        let stages = load(SignalDataset::CelnikerWiggle)?;
        let tissues = load(SignalDataset::TissuesStranded)?;
        Ok(Self {
            db: Mutex::new(db),
            stages,
            tissues,
            workers: Arc::new(Semaphore::new(2)),
        })
    }

    pub async fn signals(
        self: &Arc<Self>,
        dataset: SignalDataset,
        chromosome: String,
        start: i64,
        end: i64,
    ) -> ToolResult<SignalResult> {
        let permit = self.workers.clone().try_acquire_owned().map_err(|_| {
            ToolError::BackendUnavailable {
                tool: TOOL,
                message: "RNA-seq signal readers busy; try again shortly".into(),
            }
        })?;
        let source = self.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            source.read_signals(dataset, &chromosome, start, end)
        })
        .await
        .map_err(backend)?
    }

    fn read_signals(
        &self,
        dataset: SignalDataset,
        chromosome: &str,
        start: i64,
        end: i64,
    ) -> ToolResult<SignalResult> {
        let mut budget = Budget::new();
        let catalog = match dataset {
            SignalDataset::CelnikerWiggle => &self.stages,
            SignalDataset::TissuesStranded => &self.tissues,
        };
        let indices = {
            let db = self.db.lock().map_err(backend)?;
            let mut query = db.prepare_cached(SELECT_OFFSET).map_err(backend)?;
            let mut offset = |key: &str| -> ToolResult<Option<u64>> {
                query
                    .query_row([dataset.key(), key], |row| row.get::<_, String>(0))
                    .optional()
                    .map_err(backend)?
                    .map(|value| value.parse().map_err(backend))
                    .transpose()
            };
            let mut indices = Vec::with_capacity(catalog.settings.subsets.len());
            for subset in &catalog.settings.subsets {
                budget.check()?;
                let key = format!("{subset}:{chromosome}:offsets");
                let Some(mut pos) = offset(&key)? else {
                    continue;
                };
                if start >= MILLION
                    && let Some(jump) = offset(&format!("{key}:{}", start / MILLION))?
                {
                    pos = jump;
                }
                indices.push((subset, pos));
            }
            indices
        };
        // Each of at most two seeks per sample can discard one partially read buffer.
        let mut reader =
            BufReader::with_capacity(BUFFER_BYTES, File::open(&catalog.path).map_err(backend)?);
        let mut signals = BTreeMap::new();
        for (subset, pos) in indices {
            seek(&mut reader, pos, catalog.size)?;
            let mut previous = 0;
            let mut signal_offset = 0;
            while let Some((coordinate, offset)) = budget.next_pair(&mut reader)? {
                if coordinate > start {
                    signal_offset = previous;
                    break;
                }
                previous = offset;
            }
            let average = if signal_offset == 0 {
                0.
            } else {
                seek(&mut reader, signal_offset, catalog.size)?;
                average_signal(&mut reader, &mut budget, start, end)?
            };
            signals.insert(subset.clone(), average);
        }
        Ok(SignalResult {
            report: catalog.settings.report.clone(),
            subsets: catalog.settings.subsets.clone(),
            signals,
        })
    }
}

fn require_no_sidecars(path: &Path) -> anyhow::Result<()> {
    for suffix in ["-journal", "-wal", "-shm"] {
        let mut sidecar = path.as_os_str().to_os_string();
        sidecar.push(suffix);
        match fs::symlink_metadata(&sidecar) {
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error).context("inspect RNA-seq SQLite sidecar"),
            Ok(_) => anyhow::bail!(
                "RNA-seq region index has SQLite sidecar {}",
                Path::new(&sidecar).display()
            ),
        }
    }
    Ok(())
}

fn seek(reader: &mut BufReader<File>, pos: u64, size: u64) -> ToolResult<()> {
    if pos >= size {
        return Err(backend("signal offset outside catalog"));
    }
    reader.seek(SeekFrom::Start(pos)).map_err(backend)?;
    Ok(())
}

fn backend(error: impl std::fmt::Debug) -> ToolError {
    tracing::error!(tool = TOOL, ?error, "RNA-seq signal read error");
    ToolError::BackendUnavailable {
        tool: TOOL,
        message: "RNA-seq signal data temporarily unavailable".into(),
    }
}

struct Budget {
    bytes: usize,
    start: Instant,
    line: Vec<u8>,
}

impl Budget {
    fn new() -> Self {
        Self {
            bytes: 0,
            start: Instant::now(),
            line: Vec::with_capacity(128),
        }
    }

    fn check(&self) -> ToolResult<()> {
        if self.bytes > READ_LIMIT || self.start.elapsed() >= SCAN_TIME {
            return Err(ToolError::LimitExceeded {
                tool: TOOL,
                message: "RNA-seq scan limit reached; narrow the interval".into(),
            });
        }
        Ok(())
    }

    fn next_pair(&mut self, reader: &mut impl BufRead) -> ToolResult<Option<(i64, u64)>> {
        self.check()?;
        self.line.clear();
        let max_read = (READ_LIMIT - self.bytes + 1).min(LINE_LIMIT + 1);
        self.bytes += reader
            .take(max_read as u64)
            .read_until(b'\n', &mut self.line)
            .map_err(backend)?;
        self.check()?;
        if self.line.len() > LINE_LIMIT {
            return Err(backend("invalid RNA-seq signal line length"));
        }
        let line = std::str::from_utf8(&self.line).map_err(backend)?;
        Ok(pair(line))
    }
}

// All non-pair lines delimit sections in the source mapper. The second field
// may contain decimal text, of which the mapper reads only the integer prefix.
fn pair(line: &str) -> Option<(i64, u64)> {
    let mut fields = line.split_whitespace();
    let coordinate = fields.next()?.parse().ok()?;
    let value = fields
        .next()?
        .split(|c: char| !c.is_ascii_digit())
        .next()?
        .parse()
        .ok()?;
    Some((coordinate, value))
}

fn average_signal(
    reader: &mut impl BufRead,
    budget: &mut Budget,
    start: i64,
    end: i64,
) -> ToolResult<f64> {
    let mut previous = None;
    let mut signal = 0u64;
    let mut sum = 0f64;
    let mut count = 0;
    while let Some((coordinate, value)) = budget.next_pair(reader)? {
        if let Some(last) = previous {
            if last > coordinate {
                break;
            }
            if coordinate >= start {
                let n = (end.min(coordinate - 1) - start.max(last) + 1).max(0);
                count += n;
                sum += n as f64 * signal as f64;
            }
        }
        previous = Some(coordinate);
        signal = value;
        if coordinate > end {
            break;
        }
    }
    let last = previous.ok_or_else(|| backend("RNA-seq region scan is empty"))?;
    // Match the release viewer's zero-filled tail beyond the final breakpoint.
    if last < end {
        count += end - last.max(start - 1);
    }
    if count == 0 {
        return Err(backend("RNA-seq region scan has no bases"));
    }
    Ok((sum / count as f64 * 10.).trunc() / 10.)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        backends::{cache::Caches, chado::Chado},
        config::Config,
        limits::Limits,
        server::FlyBaseServer,
    };
    use rmcp::handler::server::wrapper::Parameters;
    use serde_json::json;
    use std::io::Cursor;
    use tokio::sync::oneshot;

    struct TestDir(PathBuf);

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[tokio::test]
    async fn release_offsets_preserve_zero_missing_and_weighted_signal() {
        let dir = TestDir(std::env::temp_dir().join(format!(
            "flybase RNA region #{}-{}",
            std::process::id(),
            rand::random::<u64>()
        )));
        fs::create_dir(&dir.0).unwrap();
        let db = Connection::open(dir.0.join("rnaseq-expression.sqlite")).unwrap();
        db.execute_batch(
            "CREATE TABLE metadata(key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO metadata VALUES ('schema','1'),('scope','full-release'),
                 ('complete','true'),('release','FB2026_03');
             CREATE TABLE maps(source TEXT, id TEXT, value TEXT NOT NULL, PRIMARY KEY(source,id));
             CREATE TABLE settings(name TEXT PRIMARY KEY, value TEXT NOT NULL);",
        )
        .unwrap();

        for (dataset, peak) in [("celniker_wiggle", 5), ("tissues_stranded", 3)] {
            let mut cat = format!("# weighted\n2000001\t{peak}.2\n2000003\t1\n2000008\t0\n");
            let signal = "# weighted\n".len();
            let offset = cat.len();
            cat.push_str(&format!("0\t{signal}\n3000000\t{signal}\n# zero\n"));
            let zero_offset = cat.len();
            cat.push_str("0\t0\n3000000\t0\n");
            for (key, pos) in [
                ("weighted:2L:offsets", 0),
                ("fallback:2L:offsets", offset),
                ("weighted:2L:offsets:2", offset),
                ("zero:2L:offsets", zero_offset),
            ] {
                db.execute(
                    "INSERT INTO maps VALUES (?1,?2,?3)",
                    [dataset, key, &pos.to_string()],
                )
                .unwrap();
            }
            db.execute(
                "INSERT INTO settings VALUES (?1,?2)",
                [
                    dataset,
                    r#"{"subsets":["weighted", "fallback", "zero", "missing"], "report":"FBlc0000085"}"#,
                ],
            )
            .unwrap();
            fs::write(dir.0.join(format!("rna-{dataset}.cat")), cat).unwrap();
        }
        drop(db);

        assert!(RegionSignals::load(&dir.0, "FB2026_04").is_err());
        let source = Arc::new(RegionSignals::load(&dir.0, "FB2026_03").unwrap());
        for (dataset, expected) in [
            (SignalDataset::CelnikerWiggle, 3.6),
            (SignalDataset::TissuesStranded, 2.3),
        ] {
            let result = source
                .signals(dataset, "2L".into(), 2_000_001, 2_000_003)
                .await
                .unwrap();
            assert_eq!(result.subsets, ["weighted", "fallback", "zero", "missing"]);
            assert_eq!(result.signals.len(), 3);
            assert_eq!(result.signals["weighted"], expected);
            assert_eq!(result.signals["fallback"], expected);
            assert_eq!(result.signals["zero"], 0.);
        }

        let cfg = Config::from_lookup(|key| match key {
            "FLYBASE_MCP_BIND" => Some("127.0.0.1:0".into()),
            "FLYBASE_MCP_PUBLIC_URL" => Some("https://mcp.flybase.org".into()),
            "FLYBASE_RELEASE" => Some("FB2026_03".into()),
            "CHADO_URL" => Some("postgres://127.0.0.1:5432/flybase".into()),
            _ => None,
        })
        .unwrap();
        let mut server = FlyBaseServer::new(
            Chado::connect(&cfg).await.unwrap(),
            Limits::new(),
            cfg.release,
            Arc::new(Caches::new(1024 * 1024)),
            None,
            None,
        );
        let params = || {
            Parameters(
                serde_json::from_value(json!({
                    "chromosome":"2l", "start":2_000_001, "end":2_000_003
                }))
                .unwrap(),
            )
        };
        let unavailable = server.rnaseq_by_region(params()).await.unwrap();
        assert_eq!(
            unavailable.structured_content.unwrap()["error"],
            "backend_unavailable"
        );

        server.rnaseq_region = Some(source.clone());
        let result = server
            .rnaseq_by_region(params())
            .await
            .unwrap()
            .structured_content
            .unwrap();
        assert_eq!(result["dataset"], "celniker_wiggle");
        assert_eq!(result["species"], "Dmel");
        assert_eq!(result["release"], "FB2026_03");
        assert_eq!(
            result["region"],
            json!({"chromosome":"2L","start":2_000_001,"end":2_000_003})
        );
        assert_eq!(
            result["links"]["dataset_report"],
            "https://flybase.org/reports/FBlc0000085"
        );
        assert_eq!(
            result["subsets"],
            json!(["weighted", "fallback", "zero", "missing"])
        );
        assert_eq!(
            result["signals"],
            json!({"weighted":3.6,"fallback":3.6,"zero":0.})
        );

        // Hold the shared SQLite connection while two live workers enter.
        let (locked, locked_ack) = oneshot::channel();
        let (release_lock, wait_for_release) = oneshot::channel();
        let locked_source = source.clone();
        let blocker = tokio::task::spawn_blocking(move || {
            let _lock = locked_source.db.lock().unwrap();
            locked.send(()).unwrap();
            let _ = wait_for_release.blocking_recv();
        });
        locked_ack.await.unwrap();
        let first = tokio::spawn({
            let server = server.clone();
            async move { server.rnaseq_by_region(params()).await.unwrap() }
        });
        let second = tokio::spawn({
            let server = server.clone();
            async move { server.rnaseq_by_region(params()).await.unwrap() }
        });
        tokio::time::timeout(Duration::from_secs(2), async {
            while source.workers.available_permits() != 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let busy = server.rnaseq_by_region(params()).await.unwrap();
        assert_eq!(
            busy.structured_content.unwrap()["error"],
            "backend_unavailable"
        );
        assert!(
            busy.content[0]
                .as_text()
                .unwrap()
                .text
                .contains("readers busy")
        );

        release_lock.send(()).unwrap();
        blocker.await.unwrap();
        for response in [
            first.await.unwrap(),
            second.await.unwrap(),
            server.rnaseq_by_region(params()).await.unwrap(),
        ] {
            assert_eq!(response.structured_content.unwrap(), result);
        }
        assert_eq!(server.caches.response.stats().await, (0, 0));

        let file = File::open(dir.0.join("rna-celniker_wiggle.cat")).unwrap();
        let size = file.metadata().unwrap().len();
        let mut reader = BufReader::new(file);
        assert_eq!(
            seek(&mut reader, size, size).unwrap_err().code(),
            "backend_unavailable"
        );
    }

    #[test]
    fn wal_index_is_rejected_before_opening_immutable() {
        let dir = TestDir(std::env::temp_dir().join(format!(
            "flybase-rna-wal-{}-{}",
            std::process::id(),
            rand::random::<u64>()
        )));
        fs::create_dir(&dir.0).unwrap();
        let db = Connection::open(dir.0.join("rnaseq-expression.sqlite")).unwrap();
        let mode: String = db
            .query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))
            .unwrap();
        assert_eq!(mode, "wal");
        drop(db);
        let error = RegionSignals::load(&dir.0, "FB2026_03").err().unwrap();
        assert!(error.to_string().contains("sealed rollback-mode SQLite"));
    }

    #[test]
    fn sqlite_sidecars_prevent_immutable_startup() {
        let dir = TestDir(std::env::temp_dir().join(format!(
            "flybase-rna-sidecars-{}-{}",
            std::process::id(),
            rand::random::<u64>()
        )));
        fs::create_dir(&dir.0).unwrap();
        let db = Connection::open(dir.0.join("rnaseq-expression.sqlite")).unwrap();
        db.execute_batch("CREATE TABLE example(id INTEGER PRIMARY KEY)")
            .unwrap();
        drop(db);
        for suffix in ["journal", "wal", "shm"] {
            let path = dir.0.join(format!("rnaseq-expression.sqlite-{suffix}"));
            fs::write(&path, b"unsealed").unwrap();
            let error = RegionSignals::load(&dir.0, "FB2026_03").err().unwrap();
            assert!(error.to_string().contains(path.to_str().unwrap()));
            fs::remove_file(path).unwrap();
        }
    }

    #[test]
    fn scan_keeps_zero_filled_tail_and_checks_budget() {
        for barrier in [
            format!("track {}", "x".repeat(256)),
            "1 bad".into(),
            "2\t12".into(),
        ] {
            let data = format!("10\t5\n12\t3\n{barrier}\n20\t0\n");
            let mut reader = Cursor::new(data);
            let mut budget = Budget::new();
            assert_eq!(
                average_signal(&mut reader, &mut budget, 10, 15).unwrap(),
                2.
            );
        }
        let mut budget = Budget::new();
        let mut reader = Cursor::new(b"1\t2\n");
        budget.bytes = READ_LIMIT;
        assert_eq!(
            budget.next_pair(&mut reader).unwrap_err().code(),
            "limit_exceeded"
        );
        let mut reader = Cursor::new(vec![b'0'; LINE_LIMIT + 2]);
        let mut budget = Budget::new();
        assert_eq!(
            budget.next_pair(&mut reader).unwrap_err().code(),
            "backend_unavailable"
        );
        assert_eq!(reader.position(), (LINE_LIMIT + 1) as u64);
        budget.start = Instant::now() - SCAN_TIME;
        assert_eq!(
            budget.next_pair(&mut reader).unwrap_err().code(),
            "limit_exceeded"
        );
    }
}
