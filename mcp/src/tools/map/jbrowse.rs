//! Coordinate lookup on named release assets used by the JBrowse viewers.
use super::{MAX_COORD, MapParams};
use crate::{
    error::{ToolError, ToolResult},
    limits::clamp_limit,
    output::Envelope,
    server::FlyBaseServer,
    tools::{search::MAX_OFFSET, sequence::MAX_REGION},
};
use rmcp::model::CallToolResult;
use serde_json::json;

const TOOL: &str = "map_features";

pub(super) async fn run(server: &FlyBaseServer, params: MapParams) -> ToolResult<CallToolResult> {
    if params.id.is_some()
        || params.ids.is_some()
        || params.feature_mapper_types.is_some()
        || params.include_overlaps.is_some()
        || params.feature_types.is_some()
        || params.padding.is_some()
    {
        return Err(invalid(
            "source",
            "JBrowse lookup uses track and an explicit region without padding or feature type filters",
        ));
    }
    if params
        .species
        .as_deref()
        .is_some_and(|species| !species.eq_ignore_ascii_case("Dmel"))
    {
        return Err(invalid(
            "species",
            "JBrowse track lookup covers Dmel Release 6",
        ));
    }
    let source = server
        .jbrowse_features
        .as_ref()
        .ok_or_else(|| ToolError::BackendUnavailable {
            tool: TOOL,
            message: "JBrowse track data are unavailable for this release or server".into(),
        })?;
    if params.list_options.unwrap_or(false) {
        return Ok(Envelope::new(TOOL, &server.release)
            .summary("Use one of these track IDs for an interval query. The native track configuration lists other viewer tracks and their data sources.")
            .link("native_track_config", "https://flybase.org/jbrowse2/dmel/config.json".into())
            .link("track_guide", "https://wiki.flybase.org/wiki/FlyBase:JBrowse_Tracks".into())
            .field("source", json!("jbrowse"))
            .field("assembly", json!("Dmel Release 6"))
            .field("coordinate_system", json!("1-based inclusive"))
            .field("tracks", json!(source.tracks()))
            .finish());
    }

    let track_id = params.track.ok_or_else(|| {
        invalid(
            "track",
            "provide a track ID; use list_options=true to see tracks",
        )
    })?;
    let region = params
        .region
        .ok_or_else(|| invalid("region", "provide an explicit chromosome, start and end"))?;
    if region.strand.is_some()
        || region.start == 0
        || region.end < region.start
        || region.end > MAX_COORD
    {
        return Err(invalid(
            "region",
            "use a 1-based inclusive interval with start <= end and no strand selector",
        ));
    }
    let span = region.end - region.start + 1;
    if span > MAX_REGION {
        return Err(ToolError::LimitExceeded {
            tool: TOOL,
            message: format!("JBrowse track interval is {span} bp; max is {MAX_REGION} bp"),
        });
    }
    let limit = clamp_limit(params.limit);
    let offset = i64::from(params.offset.unwrap_or(0));
    if offset + limit > MAX_OFFSET {
        return Err(invalid(
            "offset",
            "offset + limit may not exceed 10,000; narrow the interval",
        ));
    }

    let track = source.track(&track_id)?;
    let reader = source.clone();
    let lookup = region.clone();
    let permit = server.limits.heavy(TOOL).await?;
    let page = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        reader.page(
            &track_id,
            &lookup.chromosome,
            lookup.start as i64,
            lookup.end as i64,
            limit,
            offset,
        )
    })
    .await
    .map_err(|error| {
        tracing::error!(tool = TOOL, %error, "JBrowse track lookup interrupted");
        ToolError::BackendUnavailable {
            tool: TOOL,
            message: "JBrowse track data temporarily unavailable".into(),
        }
    })??;

    let mut result = Envelope::new(TOOL, &server.release).summary(format!(
        "{} {} record(s) overlapping {}:{}..{}.",
        page.records.len(),
        track.id,
        region.chromosome,
        region.start,
        region.end
    ));
    if track.has_artifact_url() {
        result = result.link("artifact", track.url.clone());
    }
    if let Some(id) = track.state_dataset() {
        result = result
            .field("dataset_id", json!(id))
            .link("dataset_report", crate::output::report_link(id));
    }
    Ok(result
        .field("source", json!("jbrowse"))
        .field("track", json!(track))
        .field("assembly", json!("Dmel Release 6"))
        .field("coordinate_system", json!("1-based inclusive"))
        .field("region", json!({"species":"Dmel", "chromosome":region.chromosome, "start":region.start, "end":region.end}))
        .field("records", json!(page.records))
        .field("offset", json!(offset))
        .field("has_more", json!(page.next_offset.is_some()))
        .field("next_offset", json!(page.next_offset))
        .finish())
}

fn invalid(arg: &'static str, message: &str) -> ToolError {
    ToolError::InvalidInput {
        tool: TOOL,
        arg,
        message: message.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        backends::{cache::Caches, chado::Chado, jbrowse_features::JbrowseFeatures},
        config::Config,
        limits::{Limits, MAX_JSON_BYTES},
    };
    use rmcp::handler::server::wrapper::Parameters;
    use rusqlite::{Connection, params};
    use std::{fs, sync::Arc};

    #[tokio::test]
    async fn source_options_and_whole_records_across_pages() {
        let path = std::env::temp_dir().join(format!(
            "flybase-jbrowse-test-{}.sqlite",
            std::process::id()
        ));
        let mut db = Connection::open(&path).unwrap();
        let rows = db.transaction().unwrap();
        rows.execute_batch(
            "create table metadata(key text primary key,value text);
             insert into metadata values ('schema','1'),('release','FB2026_03'),('complete','true');
             create table tracks(id text,label text,format text,url text,sha256 text,maximum_span integer);
             create table chromosomes(name text,bases integer);
             insert into chromosomes values ('2L',10000);
             create table records(track text,chromosome text,start integer,ordinal integer,end integer,strand text,record text);"
        ).unwrap();
        rows.execute(
            "insert into tracks values ('repeat_region','Repeat region','gff3','https://flybase-jbrowse.s3.amazonaws.com/gff/repeat_region.gff.gz',?1,500)",
            ["0".repeat(64)],
        ).unwrap();
        rows.execute(
            "insert into tracks values ('chromatin_domains_kc','Kc167','chado_tsv','https://flybase.org/reports/FBlc0000187',?1,12)",
            ["1".repeat(64)],
        ).unwrap();
        rows.execute(
            "insert into records values ('chromatin_domains_kc','2L',11,1,22,null,?1)",
            ["2L\t10\t22\tBLACK\tFBsf0000577755"],
        )
        .unwrap();
        let native = format!(
            "2L\tRepeatMasker\tmatch\t10\t509\t.\t+\t.\tID={}",
            "r".repeat(180_000)
        );
        rows.execute(
            "insert into records values ('repeat_region','2L',10,1,509,'+',?1),('repeat_region','2L',509,2,510,'-',?2)",
            params![native, "2L\tRepeatMasker\tmatch\t509\t510\t.\t-\t.\tID=next".to_owned()+&"s".repeat(100_000)],
        ).unwrap();
        rows.commit().unwrap();
        db.close().unwrap();

        assert!(JbrowseFeatures::load(&path, "FB2026_04").is_err());
        let backend = JbrowseFeatures::load(&path, "FB2026_03").unwrap();
        fs::remove_file(path).unwrap();
        let config = Config::from_lookup(|key| match key {
            "FLYBASE_MCP_BIND" => Some("127.0.0.1:0".into()),
            "FLYBASE_MCP_PUBLIC_URL" => Some("https://mcp.flybase.org".into()),
            "FLYBASE_RELEASE" => Some("FB2026_03".into()),
            "CHADO_URL" => Some("postgres://127.0.0.1:5432/flybase".into()),
            _ => None,
        })
        .unwrap();
        let mut server = FlyBaseServer::new(
            Chado::connect(&config).await.unwrap(),
            Limits::new(),
            config.release,
            Arc::new(Caches::new(0)),
            None,
            None,
        );
        let options = json!({"source":"jbrowse","list_options":true});
        let call = |args| Parameters(serde_json::from_value(args).unwrap());
        let unavailable = server.map_features(call(options.clone())).await.unwrap();
        assert_eq!(
            unavailable.structured_content.unwrap()["error"],
            "backend_unavailable"
        );
        server.jbrowse_features = Some(Arc::new(backend));
        let catalog = server
            .map_features(call(options))
            .await
            .unwrap()
            .structured_content
            .unwrap();
        assert_eq!(catalog["tracks"][0]["id"], "chromatin_domains_kc");
        assert_eq!(catalog["tracks"][1]["id"], "repeat_region");
        assert_eq!(
            catalog["links"]["native_track_config"],
            "https://flybase.org/jbrowse2/dmel/config.json"
        );
        for (base, count) in [(10, 0), (11, 1), (22, 1), (23, 0)] {
            let result = server
                .map_features(call(json!({
                    "source":"jbrowse","track":"chromatin_domains_kc",
                    "region":{"chromosome":"2L","start":base,"end":base}
                })))
                .await
                .unwrap()
                .structured_content
                .unwrap();
            assert_eq!(result["records"].as_array().unwrap().len(), count);
            if count == 1 {
                assert_eq!(result["records"][0]["state"], "BLACK");
                assert_eq!(result["records"][0]["feature_id"], "FBsf0000577755");
                assert_eq!(
                    result["links"]["dataset_report"],
                    "https://flybase.org/reports/FBlc0000187"
                );
            }
        }
        let query = |start, offset| {
            json!({
                "source":"jbrowse","track":"repeat_region",
                "region":{"chromosome":"2L","start":start,"end":start},"offset":offset
            })
        };

        // The first record starts outside the request and ends exactly at the query base.
        // Both rows overlap, but the complete native lines together exceed the byte budget.
        let first = server
            .map_features(call(query(509, 0)))
            .await
            .unwrap()
            .structured_content
            .unwrap();
        assert!(serde_json::to_vec(&first).unwrap().len() <= MAX_JSON_BYTES);
        assert_eq!(
            first["records"][0],
            json!({"start":10,"end":509,"strand":"+","record":native})
        );
        assert_eq!(first["has_more"], true);
        assert_eq!(first["next_offset"], 1);
        let second = server
            .map_features(call(query(509, 1)))
            .await
            .unwrap()
            .structured_content
            .unwrap();
        assert_eq!(second["records"].as_array().unwrap().len(), 1);
        assert_eq!(second["records"][0]["start"], 509);
        assert!(second["next_offset"].is_null());
        let after = server
            .map_features(call(query(510, 0)))
            .await
            .unwrap()
            .structured_content
            .unwrap();
        assert_eq!(after["records"], second["records"]);
        let invalid = server
            .map_features(call(query(0, 0)))
            .await
            .unwrap()
            .structured_content
            .unwrap();
        assert_eq!(invalid["error"], "invalid_input");
    }
}
