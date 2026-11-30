//! Transcript-specific VEP calls from the FlyBase/Alliance VCF displayed by gene and allele reports.
use crate::error::{ToolError, ToolResult};
use anyhow::{Result, ensure};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::{path::Path, sync::Mutex};

const PAGE: &str = "
select v.chromosome,v.position,v.identifier,e.transcript,e.symbol,e.consequences,e.impact
from owners o join variants v on v.ordinal=o.ordinal
left join effects e on e.ordinal=o.ordinal
where o.id=?1 order by o.ordinal,e.slot limit ?2 offset ?3";
const SOURCE: &str =
    "https://flybase-jbrowse.s3.amazonaws.com/static/VCF/agr_variants/fly-latest.vcf.gz";

pub(crate) struct VariantConsequences {
    db: Mutex<Connection>,
    source_sha256: String,
    release: String,
}

impl VariantConsequences {
    pub(crate) fn load(path: &Path, release: &str) -> Result<Self> {
        let db = super::sealed_sqlite::open(path)?;
        let (version, source_release, digest): (i64, String, String) = db.query_row(
            "select schema_version,release,source_sha256 from metadata",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        ensure!(
            version == 1 && source_release == release,
            "incompatible variant consequence index"
        );
        ensure!(
            digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid variant source checksum"
        );
        db.prepare_cached(PAGE)?;
        Ok(Self {
            db: Mutex::new(db),
            source_sha256: digest,
            release: source_release,
        })
    }

    pub(crate) fn page(&self, owner: &str, limit: i64, offset: i64) -> ToolResult<Value> {
        let db = self.db.lock().map_err(backend)?;
        let mut stmt = db.prepare_cached(PAGE).map_err(backend)?;
        let rows = stmt.query_map(params![owner,limit+1,offset], |r| {
            let transcript: Option<String> = r.get(3)?;
            let calls: Option<String> = r.get(5)?;
            let consequences: Vec<_> = calls.as_deref().into_iter().flat_map(|s| s.split('|')).collect();
            Ok(json!({"chromosome":r.get::<_,String>(0)?, "position":r.get::<_,i64>(1)?, "variant":r.get::<_,String>(2)?,
                "transcript_id":transcript,"transcript_symbol":r.get::<_,Option<String>>(4)?,
                "consequences":consequences, "impact":r.get::<_,Option<String>>(6)?}))
        }).map_err(backend)?.collect::<rusqlite::Result<Vec<_>>>().map_err(backend)?;
        let mut page = crate::report::offset_page(rows, limit, offset);
        page["source"] = json!({"method":"VEP", "vcf":SOURCE, "sha256":self.source_sha256, "release":self.release});
        Ok(page)
    }
}

fn backend(e: impl std::fmt::Debug) -> ToolError {
    tracing::error!(?e, "variant consequence lookup failed");
    ToolError::BackendUnavailable {
        tool: "get_report",
        message: "variant consequence index unavailable".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_retain_source_pairing_empty_transcripts_and_distinct_owners() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("create table owners(id,ordinal);
          create table variants(ordinal,chromosome,position,identifier);
          create table effects(ordinal,slot,transcript,symbol,consequences,impact);
          insert into owners values('FBal0161914',1),('FBgn0031209',1),('FBal0366942',2);
          insert into variants values(1,'2L',22044,'variant-1'),(2,'2L',25359,'variant-2');
          insert into effects values(1,0,'FBtr0309810','CR43609-RA','non_coding_transcript_exon_variant','MODIFIER'),
                                    (1,1,'FBtr0113008','Ir21a-RB','splice_region_variant|intron_variant','LOW');").unwrap();
        let catalog = VariantConsequences {
            db: Mutex::new(db),
            source_sha256: "a".repeat(64),
            release: "FB2026_03".into(),
        };
        let first = catalog.page("FBal0161914", 1, 0).unwrap();
        assert_eq!(first["items"][0]["transcript_id"], "FBtr0309810");
        assert_eq!(first["next_offset"], 1);
        let next = catalog.page("FBal0161914", 1, 1).unwrap();
        assert_eq!(
            next["items"][0]["consequences"],
            json!(["splice_region_variant", "intron_variant"])
        );
        assert_eq!(next["next_offset"], Value::Null);
        assert_eq!(catalog.page("FBgn0031209", 1, 1).unwrap(), next);
        let missing = catalog.page("FBal0366942", 5, 0).unwrap();
        assert_eq!(missing["items"][0]["transcript_id"], Value::Null);
        assert_eq!(missing["items"][0]["consequences"], json!([]));
        assert_eq!(
            catalog.page("FBal9999999", 5, 0).unwrap()["items"],
            json!([])
        );
    }
}
