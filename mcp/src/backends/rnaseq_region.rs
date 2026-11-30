//! Read the release's indexed RNA-seq signal catalogs.
use crate::error::{ToolError, ToolResult};
use anyhow::{Context, ensure};
use rusqlite::{Connection, OptionalExtension};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    fs::File,
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::Semaphore;

pub(crate) const TOOL: &str = "rnaseq_by_region";
const READ_LIMIT: usize = 16 * 1024 * 1024;
const LINE_LIMIT: usize = 1024 * 1024;
const BUFFER_BYTES: usize = 8 * 1024;
const SCAN_TIME: Duration = Duration::from_secs(5);
const MILLION: i64 = 1_000_000;
const SELECT_OFFSET: &str = "SELECT value FROM maps WHERE source = ?1 AND id = ?2";

#[derive(
    Clone, Copy, Default, Debug, Eq, PartialEq, Ord, PartialOrd, Deserialize, Serialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SignalDataset {
    /// 30 modENCODE developmental stages.
    #[default]
    CelnikerWiggle,
    /// 58 strand-specific modENCODE tissue samples.
    TissuesStranded,
    /// Strand-specific modENCODE cell lines.
    CellLinesStranded,
    /// Strand-specific modENCODE treatments and conditions.
    TreatmentsStranded,
    /// Strand-specific developmental RAMPAGE capped transcript 5′ ends.
    RampageTss,
    /// Strand-specific MachiBase CAGE capped transcript 5′ ends.
    MachibaseTss,
}

impl SignalDataset {
    fn key(self) -> &'static str {
        match self {
            Self::CelnikerWiggle => "celniker_wiggle",
            Self::TissuesStranded => "tissues_stranded",
            Self::CellLinesStranded => "cell_lines_stranded",
            Self::TreatmentsStranded => "treatments_stranded",
            Self::RampageTss => "rampage_tss",
            Self::MachibaseTss => "machibase_tss",
        }
    }

    pub fn units(self) -> &'static str {
        match self {
            Self::RampageTss => "FlyBase linear RAMPAGE 5′-end signal (integer track units)",
            Self::MachibaseTss => {
                "FlyBase linear MachiBase CAGE 5′-end signal (integer track units)"
            }
            _ => "modENCODE linear RNA-seq signal (FlyBase mapper integer scale)",
        }
    }

    /// The two start-site catalogs encode each peak one base left of its genomic base.
    fn coordinate_shift(self) -> i64 {
        i64::from(matches!(self, Self::RampageTss | Self::MachibaseTss))
    }

    pub fn strand(self, sample: &str) -> &'static str {
        let (plus, minus) = match self {
            Self::RampageTss => ("_+", "_-"),
            Self::MachibaseTss => ("_plus", "_minus"),
            _ => (".+", ".-"),
        };
        if sample.ends_with(plus) {
            "+"
        } else if sample.ends_with(minus) {
            "-"
        } else {
            "unstranded"
        }
    }
}

#[derive(Deserialize)]
struct Settings {
    subsets: Vec<String>,
    report: String,
    catalog_bytes: Option<u64>,
}

struct Catalog {
    db: Arc<Mutex<Connection>>,
    settings: Settings,
    path: PathBuf,
    size: u64,
}

#[derive(Debug)]
pub(crate) struct SignalResult {
    pub report: String,
    pub subsets: Vec<String>,
    pub signals: BTreeMap<String, f64>,
    pub runs: Option<Vec<Run>>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct SignalWindow {
    /// Dmel chromosome arm, or an exact release FASTA reference for RAMPAGE and MachiBase start-site datasets.
    pub chromosome: String,
    /// First base, 1-based and inclusive.
    pub start: i64,
    /// Last base, inclusive.
    pub end: i64,
}

#[derive(Serialize)]
pub(crate) struct WindowMean {
    pub region: SignalWindow,
    pub signals: BTreeMap<String, f64>,
}

pub(crate) struct WindowMeans {
    pub report: String,
    pub subsets: Vec<String>,
    pub windows: Vec<WindowMean>,
}

#[derive(Debug, Serialize, PartialEq)]
pub(crate) struct Run {
    start: i64,
    end: i64,
    value: u64,
}

pub(crate) struct RegionSignals {
    catalogs: BTreeMap<SignalDataset, Catalog>,
    pub native_tracks: BTreeMap<String, serde_json::Value>,
    reference_lengths: BTreeMap<String, i64>,
    workers: Arc<Semaphore>,
}

impl RegionSignals {
    pub fn load(dir: &Path, release: &str) -> anyhow::Result<Self> {
        let mut catalogs = BTreeMap::new();
        let mut native_tracks = BTreeMap::new();
        let mut reference_lengths = BTreeMap::new();
        let mut load_index = |filename: &str, datasets: &[SignalDataset]| -> anyhow::Result<()> {
            let db = super::sealed_sqlite::open(&dir.join(filename))?;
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
            if filename == "rnaseq-region-starts.sqlite" {
                let text: String = db.query_row(
                    "SELECT value FROM settings WHERE name = 'native_tracks'",
                    [],
                    |row| row.get(0),
                )?;
                native_tracks = serde_json::from_str(&text)?;
                ensure!(
                    !native_tracks.is_empty(),
                    "empty native signal track catalog"
                );
                let text: String = db.query_row(
                    "SELECT value FROM settings WHERE name = 'reference_lengths'",
                    [],
                    |row| row.get(0),
                )?;
                reference_lengths = serde_json::from_str(&text)?;
                ensure!(
                    !reference_lengths.is_empty() && reference_lengths.values().all(|n| *n > 0),
                    "invalid start-site FASTA reference lengths"
                );
            }
            let db = Arc::new(Mutex::new(db));
            for &dataset in datasets {
                let key = dataset.key();
                let value: String = db.lock().unwrap().query_row(
                    "SELECT value FROM settings WHERE name = ?1",
                    [key],
                    |row| row.get(0),
                )?;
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
                                && name.bytes().all(|byte| {
                                    byte.is_ascii_alphanumeric() || b"_+.-%@".contains(&byte)
                                })
                        }),
                    "invalid RNA-seq region dataset subsets"
                );
                let path = dir.join(format!("rna-{key}.cat"));
                let metadata = File::open(&path)
                    .with_context(|| format!("open RNA-seq signal catalog {}", path.display()))?
                    .metadata()?;
                ensure!(
                    metadata.is_file()
                        && metadata.len() > 0
                        && settings
                            .catalog_bytes
                            .is_none_or(|bytes| bytes == metadata.len()),
                    "invalid RNA-seq signal catalog"
                );
                catalogs.insert(
                    dataset,
                    Catalog {
                        db: db.clone(),
                        settings,
                        path,
                        size: metadata.len(),
                    },
                );
            }
            Ok(())
        };
        load_index(
            "rnaseq-expression.sqlite",
            &[
                SignalDataset::CelnikerWiggle,
                SignalDataset::TissuesStranded,
            ],
        )?;
        if dir.join("rnaseq-region-extra.sqlite").try_exists()? {
            load_index(
                "rnaseq-region-extra.sqlite",
                &[
                    SignalDataset::CellLinesStranded,
                    SignalDataset::TreatmentsStranded,
                ],
            )?;
        }
        if dir.join("rnaseq-region-starts.sqlite").try_exists()? {
            load_index(
                "rnaseq-region-starts.sqlite",
                &[SignalDataset::RampageTss, SignalDataset::MachibaseTss],
            )?;
        }
        Ok(Self {
            catalogs,
            native_tracks,
            reference_lengths,
            workers: Arc::new(Semaphore::new(2)),
        })
    }

    pub fn options(&self, dataset: Option<SignalDataset>) -> ToolResult<Vec<serde_json::Value>> {
        if let Some(id) = dataset {
            self.catalog(id)?;
        }
        let mut options = Vec::new();
        for (id, catalog) in &self.catalogs {
            if dataset.is_some_and(|selected| selected != *id) {
                continue;
            }
            let mut option = serde_json::json!({
                "dataset": id, "subsets": catalog.settings.subsets, "dataset_report": catalog.settings.report,
                "units": id.units(), "stranded": *id != SignalDataset::CelnikerWiggle
            });
            if id.coordinate_shift() != 0 {
                option["reference_index"] = serde_json::json!(
                    "https://flybase-jbrowse.s3.amazonaws.com/fasta/dmel-all-chromosome.fa.gz.fai"
                );
                option["reference_count"] = serde_json::json!(self.reference_lengths.len());
            }
            options.push(option);
        }
        Ok(options)
    }

    pub fn references(&self, dataset: SignalDataset) -> ToolResult<Option<&BTreeMap<String, i64>>> {
        self.catalog(dataset)?;
        Ok((dataset.coordinate_shift() != 0).then_some(&self.reference_lengths))
    }

    fn catalog(&self, dataset: SignalDataset) -> ToolResult<&Catalog> {
        self.catalogs
            .get(&dataset)
            .ok_or_else(|| ToolError::BackendUnavailable {
                tool: TOOL,
                message: format!(
                    "{} signal data are unavailable for this release or server",
                    dataset.key()
                ),
            })
    }

    pub async fn signals(
        self: &Arc<Self>,
        dataset: SignalDataset,
        chromosome: String,
        start: i64,
        end: i64,
        sample: Option<String>,
    ) -> ToolResult<SignalResult> {
        let permit = self.worker()?;
        let source = self.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            source.read_signals(
                dataset,
                &chromosome,
                start,
                end,
                sample.as_deref(),
                &mut Budget::new(),
            )
        })
        .await
        .map_err(backend)?
    }

    pub async fn window_means(
        self: &Arc<Self>,
        dataset: SignalDataset,
        regions: Vec<SignalWindow>,
    ) -> ToolResult<WindowMeans> {
        let permit = self.worker()?;
        let source = self.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let catalog = source.catalog(dataset)?;
            let mut budget = Budget::new();
            let mut windows = Vec::with_capacity(regions.len());
            for region in regions {
                let result = source.read_signals(
                    dataset,
                    &region.chromosome,
                    region.start,
                    region.end,
                    None,
                    &mut budget,
                )?;
                windows.push(WindowMean {
                    region,
                    signals: result.signals,
                });
            }
            Ok(WindowMeans {
                report: catalog.settings.report.clone(),
                subsets: catalog.settings.subsets.clone(),
                windows,
            })
        })
        .await
        .map_err(backend)?
    }

    fn worker(&self) -> ToolResult<tokio::sync::OwnedSemaphorePermit> {
        self.workers
            .clone()
            .try_acquire_owned()
            .map_err(|_| ToolError::BackendUnavailable {
                tool: TOOL,
                message: "RNA-seq signal readers busy; try again shortly".into(),
            })
    }

    fn read_signals(
        &self,
        dataset: SignalDataset,
        chromosome: &str,
        start: i64,
        end: i64,
        sample: Option<&str>,
        budget: &mut Budget,
    ) -> ToolResult<SignalResult> {
        let catalog = self.catalog(dataset)?;
        if let Some(name) = sample
            && !catalog.settings.subsets.iter().any(|s| s == name)
        {
            return Err(ToolError::InvalidInput {
                tool: TOOL,
                arg: "sample",
                message: "choose an exact sample from list_options for this dataset".into(),
            });
        }
        let shift = dataset.coordinate_shift();
        let start = start - shift;
        let end = end - shift;
        let indices = {
            let db = catalog.db.lock().map_err(backend)?;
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
            for subset in catalog
                .settings
                .subsets
                .iter()
                .filter(|s| sample.is_none_or(|name| name == s.as_str()))
            {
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
        let mut runs = None;
        for (subset, pos) in indices {
            seek(&mut reader, pos, catalog.size)?;
            // The original region mapper requires a later sparse marker and
            // uses its own denominator at the signal tail. Retain that behavior
            // for the two datasets exposed by the original website mapper.
            let website_mean = sample.is_none()
                && matches!(
                    dataset,
                    SignalDataset::CelnikerWiggle | SignalDataset::TissuesStranded
                );
            let offset = signal_offset(&mut reader, budget, start, website_mean)?;
            if offset == 0 {
                if sample.is_some() {
                    runs = Some(vec![Run {
                        start,
                        end,
                        value: 0,
                    }]);
                } else {
                    signals.insert(subset.clone(), 0.);
                }
                continue;
            }
            seek(&mut reader, offset, catalog.size)?;
            if website_mean {
                signals.insert(
                    subset.clone(),
                    average_signal(&mut reader, budget, start, end)?,
                );
            } else {
                let (average, intervals) =
                    exact_profile(&mut reader, budget, start, end, sample.is_some())?;
                if sample.is_some() {
                    runs = Some(intervals);
                } else {
                    signals.insert(subset.clone(), average);
                }
            }
        }
        if shift != 0
            && let Some(items) = &mut runs
        {
            for run in items {
                run.start += shift;
                run.end += shift;
            }
        }
        Ok(SignalResult {
            report: catalog.settings.report.clone(),
            subsets: catalog.settings.subsets.clone(),
            signals,
            runs,
        })
    }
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

fn signal_offset(
    reader: &mut impl BufRead,
    budget: &mut Budget,
    start: i64,
    website_mean: bool,
) -> ToolResult<u64> {
    let mut previous = None;
    while let Some((position, offset)) = budget.next_pair(reader)? {
        if position > start {
            // A query can start before the first indexed position and continue
            // into the first populated block. Its leading bases are zero-filled.
            return Ok(previous.unwrap_or(if website_mean { 0 } else { offset }));
        }
        previous = Some(offset);
    }
    Ok(if website_mean {
        0
    } else {
        previous.unwrap_or(0)
    })
}

// Runs contain the integer signal read by the FlyBase mapper, with
// implicit gaps represented by zero. A missing chromosome index stays absent.
fn exact_profile(
    reader: &mut impl BufRead,
    budget: &mut Budget,
    start: i64,
    end: i64,
    save_runs: bool,
) -> ToolResult<(f64, Vec<Run>)> {
    let mut runs: Vec<Run> = Vec::new();
    let mut sum = 0u128;
    let mut cursor = start;
    let mut append = |stop: i64, value: u64| {
        let stop = end.min(stop);
        if cursor > stop {
            return;
        }
        sum += (stop - cursor + 1) as u128 * u128::from(value);
        if save_runs {
            if let Some(last) = runs.last_mut()
                && last.value == value
            {
                last.end = stop;
            } else {
                runs.push(Run {
                    start: cursor,
                    end: stop,
                    value,
                });
            }
        }
        cursor = stop + 1;
    };
    let (mut last, mut signal) = budget
        .next_pair(reader)?
        .ok_or_else(|| backend("empty indexed signal block"))?;
    append(last.saturating_sub(1), 0);
    while last <= end {
        let Some((next, value)) = budget.next_pair(reader)? else {
            break;
        };
        if next < last {
            break;
        }
        append(next.saturating_sub(1), signal);
        last = next;
        signal = value;
    }
    append(end, 0);
    let bases = (end - start + 1) as u128;
    Ok(((sum * 10 / bases) as f64 / 10., runs))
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
    use std::{fs, io::Cursor};
    use tokio::sync::oneshot;

    struct TestDir(PathBuf);

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[tokio::test]
    async fn start_site_runs_and_means_use_genomic_coordinates_on_both_strands() {
        let dir =
            TestDir(std::env::temp_dir().join(format!("flybase-starts-{}", rand::random::<u64>())));
        fs::create_dir(&dir.0).unwrap();
        let path = dir.0.join("linear.cat");
        let mut cat = String::from("# signal\n5 0\n9 20\n10 0\n499 30\n500 0\n# offsets\n");
        let table = cat.len();
        cat.push_str("5 9\n");
        fs::write(&path, &cat).unwrap();
        let mut catalogs = BTreeMap::new();
        for (dataset, sample, strand) in [
            (SignalDataset::RampageTss, "GSM123456_example_+", "+"),
            (SignalDataset::MachibaseTss, "embryo_minus", "-"),
        ] {
            assert_eq!(dataset.strand(sample), strand);
            let db = Connection::open_in_memory().unwrap();
            db.execute("CREATE TABLE maps(source TEXT,id TEXT,value TEXT)", [])
                .unwrap();
            db.execute(
                "INSERT INTO maps VALUES (?1,?2,?3)",
                [
                    dataset.key(),
                    &format!("{sample}:2L:offsets"),
                    &table.to_string(),
                ],
            )
            .unwrap();
            catalogs.insert(
                dataset,
                Catalog {
                    db: Arc::new(Mutex::new(db)),
                    settings: Settings {
                        report: "FBlc0000001".into(),
                        subsets: vec![sample.into()],
                        catalog_bytes: Some(cat.len() as u64),
                    },
                    size: cat.len() as u64,
                    path: path.clone(),
                },
            );
        }
        let source = Arc::new(RegionSignals {
            catalogs,
            native_tracks: BTreeMap::new(),
            reference_lengths: BTreeMap::new(),
            workers: Arc::new(Semaphore::new(2)),
        });
        for (dataset, sample) in [
            (SignalDataset::RampageTss, "GSM123456_example_+"),
            (SignalDataset::MachibaseTss, "embryo_minus"),
        ] {
            let result = source
                .signals(dataset, "2L".into(), 9, 11, Some(sample.into()))
                .await
                .unwrap();
            assert_eq!(
                serde_json::to_value(result.runs).unwrap(),
                json!([
                {"start":9,"end":9,"value":0}, {"start":10,"end":10,"value":20}, {"start":11,"end":11,"value":0}])
            );
            let mean = source
                .signals(dataset, "2L".into(), 10, 11, None)
                .await
                .unwrap();
            assert_eq!(mean.signals[sample], 10.);
            let first = source
                .signals(dataset, "2L".into(), 1, 1, Some(sample.into()))
                .await
                .unwrap();
            assert_eq!(
                first.runs.unwrap(),
                vec![Run {
                    start: 1,
                    end: 1,
                    value: 0
                }]
            );
            let windows = [1, 10, 500]
                .into_iter()
                .map(|base| SignalWindow {
                    chromosome: "2L".into(),
                    start: base,
                    end: base,
                })
                .collect();
            let averages = source.window_means(dataset, windows).await.unwrap();
            assert_eq!(
                averages
                    .windows
                    .iter()
                    .map(|window| window.signals[sample])
                    .collect::<Vec<_>>(),
                [0., 20., 30.]
            );
            let last = source
                .signals(dataset, "2L".into(), 500, 500, Some(sample.into()))
                .await
                .unwrap();
            assert_eq!(
                last.runs.unwrap(),
                vec![Run {
                    start: 500,
                    end: 500,
                    value: 30
                }]
            );
            let missing = source
                .signals(dataset, "X".into(), 1, 1, Some(sample.into()))
                .await
                .unwrap();
            assert!(missing.runs.is_none());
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
                .signals(dataset, "2L".into(), 2_000_001, 2_000_003, None)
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

        let call = async |arguments| {
            let params = Parameters(serde_json::from_value(arguments).unwrap());
            server
                .rnaseq_by_region(params)
                .await
                .unwrap()
                .structured_content
                .unwrap()
        };
        for extra in [
            json!({"mode":"mean"}),
            json!({"mode":"runs"}),
            json!({"sample":"weighted"}),
            json!({"chromosome":"2L"}),
            json!({"start":1}),
            json!({"end":1}),
            json!({"regions":[{"chromosome":"2L","start":1,"end":1}]}),
        ] {
            let mut arguments = extra;
            arguments["list_options"] = json!(true);
            assert_eq!(call(arguments).await["error"], "invalid_input");
        }
        let options = call(json!({"list_options": true})).await;
        assert_eq!(options["datasets"].as_array().unwrap().len(), 2);
        assert_eq!(
            call(json!({"list_options":true,"dataset":"treatments_stranded"})).await["error"],
            "backend_unavailable"
        );
        assert_eq!(options["maximum_regions"], 20);
        let batch = call(json!({
            "regions": [
                {"chromosome":"2L","start":2_000_003,"end":2_000_003},
                {"chromosome":"2l","start":2_000_001,"end":2_000_003},
                {"chromosome":"X","start":1,"end":1},
                {"chromosome":"2L","start":2_000_003,"end":2_000_003}
            ]
        }))
        .await;
        let windows = batch["regions"].as_array().unwrap();
        assert_eq!(batch["mode"], "mean");
        assert_eq!(batch["subsets"], result["subsets"]);
        assert_eq!(windows.len(), 4);
        assert_eq!(
            windows[0]["signals"],
            json!({"weighted":1.,"fallback":1.,"zero":0.})
        );
        assert_eq!(windows[1]["region"], result["region"]);
        assert_eq!(windows[1]["signals"], result["signals"]);
        assert_eq!(windows[2]["signals"], json!({}));
        assert_eq!(windows[0], windows[3]);
        let one_window = json!([{"chromosome":"2L","start":1,"end":1}]);
        for invalid in [
            json!({"regions":[]}),
            json!({"regions":one_window,"chromosome":"2L"}),
            json!({"regions":one_window,"start":1}),
            json!({"regions":one_window,"end":1}),
            json!({"regions":one_window,"sample":"weighted"}),
            json!({"regions":one_window,"mode":"runs"}),
            json!({"regions":[{"chromosome":"2L","start":2,"end":1}]}),
        ] {
            assert_eq!(call(invalid).await["error"], "invalid_input");
        }
        let over_count = vec![json!({"chromosome":"2L","start":1,"end":1}); 21];
        assert_eq!(
            call(json!({"regions":over_count})).await["error"],
            "limit_exceeded"
        );
        assert_eq!(
            call(json!({"regions":[
                {"chromosome":"2L","start":1,"end":50_000},
                {"chromosome":"2L","start":50_000,"end":100_000}
            ]}))
            .await["error"],
            "limit_exceeded"
        );

        let run = |sample| json!({"mode":"runs","sample":sample,"chromosome":"2L","start":2_000_001,"end":2_000_003});
        let result_runs = call(run("weighted")).await;
        assert_eq!(
            result_runs["runs"],
            json!([
            {"start":2_000_001,"end":2_000_002,"value":5},
            {"start":2_000_003,"end":2_000_003,"value":1}])
        );
        let indexed_zero = call(run("zero")).await;
        assert_eq!(indexed_zero["status"], "indexed");
        assert_eq!(
            indexed_zero["runs"],
            json!([{"start":2_000_001,"end":2_000_003,"value":0}])
        );
        let missing = call(run("missing")).await;
        assert_eq!(missing["status"], "no_catalog_entry");
        assert_eq!(missing["runs"], json!([]));
        assert_eq!(call(run("typo")).await["error"], "invalid_input");
        assert_eq!(
            call(json!({"mode":"runs","sample":"weighted","chromosome":"2L","start":1,"end":2049}))
                .await["error"],
            "limit_exceeded"
        );
        assert_eq!(
            call(json!({"mode":"runs","chromosome":"2L","start":1,"end":1})).await["error"],
            "invalid_input"
        );
        assert_eq!(
            call(json!({"sample":"weighted","chromosome":"2L","start":1,"end":1})).await["error"],
            "invalid_input"
        );

        // Hold the shared SQLite connection while two live workers enter.
        let (locked, locked_ack) = oneshot::channel();
        let (release_lock, wait_for_release) = oneshot::channel();
        let locked_source = source.clone();
        let blocker = tokio::task::spawn_blocking(move || {
            let _lock = locked_source
                .catalog(SignalDataset::CelnikerWiggle)
                .unwrap()
                .db
                .lock()
                .unwrap();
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
    fn source_sparse_edges_and_terminal_zero_are_measured() {
        let offsets = b"10 23\n20 42\n# end\n";
        for (start, exact, legacy) in [(9, 23, 0), (11, 23, 23), (20, 42, 0), (21, 42, 0)] {
            assert_eq!(
                signal_offset(&mut Cursor::new(offsets), &mut Budget::new(), start, false).unwrap(),
                exact
            );
            assert_eq!(
                signal_offset(&mut Cursor::new(offsets), &mut Budget::new(), start, true).unwrap(),
                legacy
            );
        }
        let block = b"10 1\n20 0\n# end\n";
        for (lo, hi, expected) in [
            (9, 10, 0.5),
            (11, 19, 1.0),
            (19, 20, 0.5),
            (20, 20, 0.0),
            (21, 21, 0.0),
        ] {
            let mut reader = Cursor::new(block);
            let (mean, rows) =
                exact_profile(&mut reader, &mut Budget::new(), lo, hi, true).unwrap();
            assert_eq!(mean, expected);
            assert_eq!(rows.first().unwrap().start, lo);
            assert_eq!(rows.last().unwrap().end, hi);
            assert_eq!(
                rows.iter()
                    .map(|r| (r.end - r.start + 1) as u64 * r.value)
                    .sum::<u64>() as f64
                    / (hi - lo + 1) as f64,
                expected
            );
        }
    }

    #[test]
    fn exact_runs_clip_merge_and_cover_inclusive_edges() {
        let mut reader = Cursor::new(b"1 0\n3 9\n4 9\n5 0\n6 0\n# end\n");
        let (_, rows) = exact_profile(&mut reader, &mut Budget::new(), 1, 8, true).unwrap();
        assert_eq!(
            rows,
            [
                Run {
                    start: 1,
                    end: 2,
                    value: 0
                },
                Run {
                    start: 3,
                    end: 4,
                    value: 9
                },
                Run {
                    start: 5,
                    end: 8,
                    value: 0
                }
            ]
        );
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
