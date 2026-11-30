//! Read the bounded interval rows of a release-pinned JBrowse track.
use crate::{
    error::{ToolError, ToolResult},
    limits::MAX_JSON_BYTES,
};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use std::{path::Path, sync::Mutex};

const CHROMOSOME: &str = "select bases from chromosomes where name=?1";
const RECORDS: &str = "
select start,end,strand,record from records
where track=?1 and chromosome=?2 and start between ?3 and ?4 and end>=?5
order by start,ordinal limit ?6 offset ?7";
const RECORD_BYTE_BUDGET: usize = MAX_JSON_BYTES - 4096;
const TOOL: &str = "map_features";

pub(crate) struct JbrowseFeatures {
    db: Mutex<Connection>,
    tracks: Vec<Track>,
}

#[derive(Serialize)]
pub(crate) struct Track {
    pub id: String,
    label: String,
    format: String,
    pub url: String,
    sha256: String,
    #[serde(skip)]
    maximum_span: i64,
}

#[derive(Serialize)]
pub(crate) struct TrackRecord {
    start: i64,
    end: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    strand: Option<String>,
    record: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    state: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    feature_id: Option<String>,
}

pub(crate) struct TrackPage {
    pub records: Vec<TrackRecord>,
    pub next_offset: Option<i64>,
}

impl Track {
    pub(crate) fn state_dataset(&self) -> Option<&'static str> {
        match self.id.as_str() {
            "chromatin_domains_kc" => Some("FBlc0000187"),
            "chromatin_domains_s2" => Some("FBlc0000199"),
            "chromatin_domains_bg3" => Some("FBlc0000200"),
            _ => None,
        }
    }
    pub(crate) fn has_artifact_url(&self) -> bool {
        self.format != "chado_tsv"
    }
}

fn valid_track_source(track: &Track) -> bool {
    match track.format.as_str() {
        "gff3" | "vcf" => track
            .url
            .starts_with("https://flybase-jbrowse.s3.amazonaws.com/"),
        "bed" => matches!(
            (track.id.as_str(), track.url.as_str()),
            (
                "chromatin_domains_s2",
                "https://s3ftp.flybase.org/flybase/associated_files/r6_liftedover_DataS5_Chromatin9state.S2.bed.gz"
            ) | (
                "chromatin_domains_bg3",
                "https://s3ftp.flybase.org/flybase/associated_files/r6_liftedover_DataS5_Chromatin9state.BG3.bed.gz"
            )
        ),
        "chado_tsv" => {
            track.id == "chromatin_domains_kc"
                && track.url == "https://flybase.org/reports/FBlc0000187"
        }
        _ => false,
    }
}

impl JbrowseFeatures {
    pub(crate) fn load(path: &Path, release: &str) -> Result<Self> {
        let db = super::sealed_sqlite::open(path)?;
        for (key, expected) in [("schema", "1"), ("release", release), ("complete", "true")] {
            let value: String =
                db.query_row("select value from metadata where key=?1", [key], |row| {
                    row.get(0)
                })?;
            ensure!(value == expected, "incompatible JBrowse track index {key}");
        }
        let tracks = db
            .prepare("select id,label,format,url,sha256,maximum_span from tracks order by id")?
            .query_map([], |row| {
                Ok(Track {
                    id: row.get(0)?,
                    label: row.get(1)?,
                    format: row.get(2)?,
                    url: row.get(3)?,
                    sha256: row.get(4)?,
                    maximum_span: row.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        ensure!(!tracks.is_empty(), "JBrowse track catalog is empty");
        for track in &tracks {
            ensure!(
                valid_track_source(track)
                    && track.sha256.len() == 64
                    && track.sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
                    && (1..=i64::from(i32::MAX)).contains(&track.maximum_span),
                "invalid JBrowse track metadata for {}",
                track.id
            );
        }
        db.prepare_cached(CHROMOSOME)?;
        db.prepare_cached(RECORDS)?;
        Ok(Self {
            db: Mutex::new(db),
            tracks,
        })
    }

    pub(crate) fn tracks(&self) -> &[Track] {
        &self.tracks
    }

    pub(crate) fn track(&self, id: &str) -> ToolResult<&Track> {
        self.tracks
            .iter()
            .find(|track| track.id == id)
            .ok_or_else(|| ToolError::InvalidInput {
                tool: TOOL,
                arg: "track",
                message: "unknown track; use source=jbrowse and list_options=true".into(),
            })
    }

    pub(crate) fn page(
        &self,
        track: &str,
        chromosome: &str,
        start: i64,
        end: i64,
        limit: i64,
        offset: i64,
    ) -> ToolResult<TrackPage> {
        let track = self.track(track)?;
        let db = self.db.lock().map_err(backend)?;
        let length: Option<i64> = db
            .prepare_cached(CHROMOSOME)
            .map_err(backend)?
            .query_row([chromosome], |row| row.get(0))
            .optional()
            .map_err(backend)?;
        let Some(length) = length else {
            return Err(ToolError::InvalidInput {
                tool: TOOL,
                arg: "region.chromosome",
                message: "unknown Dmel Release 6 chromosome or scaffold".into(),
            });
        };
        if end > length {
            return Err(ToolError::InvalidInput {
                tool: TOOL,
                arg: "region.end",
                message: format!("end exceeds the length of {chromosome} ({length} bp)"),
            });
        }

        // An overlapping record can start at most maximum_span - 1 bases earlier.
        let first_possible_start = (start - track.maximum_span + 1).max(1);
        let mut statement = db.prepare_cached(RECORDS).map_err(backend)?;
        let mut rows = statement
            .query(params![
                track.id,
                chromosome,
                first_possible_start,
                end,
                start,
                limit + 1,
                offset
            ])
            .map_err(backend)?;
        let mut records = Vec::new();
        let mut bytes = 0;
        while let Some(row) = rows.next().map_err(backend)? {
            if records.len() == limit as usize {
                return Ok(TrackPage {
                    records,
                    next_offset: Some(offset + limit),
                });
            }
            let raw: String = row.get(3).map_err(backend)?;
            let (state, feature_id) = if matches!(track.format.as_str(), "bed" | "chado_tsv") {
                let mut fields = raw.split('\t').skip(3);
                (
                    fields.next().map(str::to_owned),
                    fields.next().map(str::to_owned),
                )
            } else {
                (None, None)
            };
            let record = TrackRecord {
                start: row.get(0).map_err(backend)?,
                end: row.get(1).map_err(backend)?,
                strand: row.get(2).map_err(backend)?,
                record: raw,
                state,
                feature_id,
            };
            bytes += serde_json::to_vec(&record).map_err(backend)?.len() + 1;
            if bytes > RECORD_BYTE_BUDGET {
                if records.is_empty() {
                    return Err(ToolError::LimitExceeded {
                        tool: TOOL,
                        message: format!(
                            "one complete track row at offset {offset} exceeds the response size limit; use the source artifact"
                        ),
                    });
                }
                return Ok(TrackPage {
                    next_offset: Some(offset + records.len() as i64),
                    records,
                });
            }
            records.push(record);
        }
        Ok(TrackPage {
            records,
            next_offset: None,
        })
    }
}

fn backend(error: impl std::fmt::Debug) -> ToolError {
    tracing::error!(tool = TOOL, ?error, "JBrowse track read failed");
    ToolError::BackendUnavailable {
        tool: TOOL,
        message: "JBrowse track data temporarily unavailable".into(),
    }
}
