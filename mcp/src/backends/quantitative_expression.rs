//! Per-gene RNA-seq profiles from the FlyBase website's release index.
use crate::{
    error::{ToolError, ToolResult},
    limits::POOL_WAIT,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, params};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::{collections::HashMap, path::Path, sync::Arc};
use tokio::sync::Mutex;

const TOOL: &str = "get_report";
const METADATA: &str = "SELECT value FROM metadata WHERE key = ?1";
const PROFILE: &str = "SELECT category, value, bin FROM expression INDEXED BY lookup
    WHERE id = ?1 AND library = ?2 ORDER BY ordinal";

struct Study {
    section: &'static str,
    dataset: &'static str,
    unit: &'static str,
    website_library: &'static str,
    stored_library: &'static str,
}

const STUDIES: [Study; 7] = [
    Study {
        section: "flyatlas_classic",
        dataset: "FlyAtlas",
        unit: "mean Affymetrix probe set signal",
        website_library: "FlyAtlas",
        stored_library: "FlyAtlas",
    },
    Study {
        section: "knoblich_neural_cells",
        dataset: "Knoblich_Neural_Cell_RNA-Seq",
        unit: "RPKM",
        website_library: "Knoblich_Neural_Cell_RNA-Seq",
        stored_library: "Knoblich_Neural_Cell_RNA-Seq",
    },
    Study {
        section: "flyatlas2",
        dataset: "FlyAtlas2",
        unit: "FPKM",
        website_library: "FlyAtlas2",
        stored_library: "FlyAtlas2",
    },
    Study {
        section: "modencode_development",
        dataset: "modENCODE_development",
        unit: "RPKM",
        website_library: "modENCODE_mRNA-Seq_development",
        stored_library: "modENCODE_mRNA-Seq_development",
    },
    Study {
        section: "modencode_tissues",
        dataset: "modENCODE_tissues",
        unit: "RPKM",
        website_library: "modENCODE_mRNA-Seq_tissues",
        stored_library: "modENCODE_mRNA-Seq_tissues",
    },
    Study {
        section: "modencode_cell_lines",
        dataset: "modENCODE_cell_lines",
        unit: "RPKM",
        website_library: "modENCODE_mRNA-Seq_cell_B",
        stored_library: "modENCODE_mRNA-Seq_cell.B",
    },
    Study {
        section: "modencode_treatments",
        dataset: "modENCODE_treatments",
        unit: "RPKM",
        website_library: "modENCODE_mRNA-Seq_treatments",
        stored_library: "modENCODE_mRNA-Seq_treatments",
    },
];

#[derive(Deserialize)]
struct ProfileMetadata {
    metadata: Map<String, Value>,
    bins: Vec<Map<String, Value>>,
    pairs: Option<Vec<[String; 3]>>,
}

struct Category {
    sample: String,
    label: Option<String>,
}

struct Catalog {
    study: &'static Study,
    info: ProfileMetadata,
    categories: Vec<Category>,
    category_slots: HashMap<String, usize>,
}

#[derive(Clone)]
pub(crate) struct QuantitativeExpression {
    db: Arc<Mutex<Connection>>,
    catalogs: Arc<HashMap<&'static str, Arc<Catalog>>>,
}

impl QuantitativeExpression {
    pub(crate) fn load(path: &Path, release: &str) -> Result<Self> {
        let db = super::sealed_sqlite::open(path)?;
        for (key, expected) in [
            ("schema", "1"),
            ("scope", "full-release"),
            ("complete", "true"),
            ("release", release),
        ] {
            let actual: String = db.query_row(METADATA, [key], |row| row.get(0))?;
            ensure!(
                actual == expected,
                "incompatible quantitative expression {key}"
            );
        }
        let counts: HashMap<String, u64> = read_metadata(&db, "counts")?;
        ensure!(
            counts
                .get("HT_Expression_BinData")
                .is_some_and(|&count| count > 0),
            "quantitative expression index has no recorded expression rows"
        );
        let has_rows: bool =
            db.query_row("SELECT EXISTS(SELECT 1 FROM expression)", [], |row| {
                row.get(0)
            })?;
        ensure!(has_rows, "quantitative expression table is empty");
        let mut libraries: HashMap<String, Value> = read_metadata(&db, "libraries")?;
        let labels: HashMap<String, String> = read_metadata(&db, "labels")?;
        let mut ordered: HashMap<String, Vec<String>> = read_metadata(&db, "ordered")?;
        let mut catalogs = HashMap::new();
        for study in &STUDIES {
            let library = study.website_library;
            // Older release indexes may predate either additional optional profile.
            if matches!(study.section, "flyatlas_classic" | "knoblich_neural_cells")
                && !libraries.contains_key(library)
                && !ordered.contains_key(library)
            {
                continue;
            }
            let raw_info = libraries
                .remove(library)
                .with_context(|| format!("missing metadata for {library}"))?;
            let info: ProfileMetadata = serde_json::from_value(raw_info)
                .with_context(|| format!("invalid metadata for {library}"))?;
            let codes = ordered
                .remove(library)
                .with_context(|| format!("missing categories for {library}"))?;
            ensure!(
                !codes.is_empty() && !info.metadata.is_empty() && !info.bins.is_empty(),
                "incomplete metadata for {library}"
            );
            let mut categories = Vec::with_capacity(codes.len());
            let mut category_slots = HashMap::with_capacity(codes.len());
            for code in codes {
                // Classic FlyAtlas includes a display slot without a label in the release.
                let label = labels.get(&code).filter(|label| !label.is_empty()).cloned();
                ensure!(
                    label.is_some() || (library == "FlyAtlas" && code == "Larval_Garland_Organ"),
                    "missing label for {code}"
                );
                let sample = code
                    .strip_prefix("RNA-Seq_Profile_FlyAtlas2_")
                    .or_else(|| code.strip_prefix("mE_mRNA_"))
                    .unwrap_or(&code)
                    .to_owned();
                ensure!(
                    !sample.is_empty(),
                    "empty sample for {library} category {code}"
                );
                ensure!(
                    category_slots
                        .insert(code.clone(), categories.len())
                        .is_none(),
                    "duplicate category {code} for {library}"
                );
                categories.push(Category { sample, label });
            }
            catalogs.insert(
                study.section,
                Arc::new(Catalog {
                    study,
                    info,
                    categories,
                    category_slots,
                }),
            );
        }
        db.prepare_cached(PROFILE)?;
        Ok(Self {
            db: Arc::new(Mutex::new(db)),
            catalogs: Arc::new(catalogs),
        })
    }

    pub(crate) async fn page(
        &self,
        id: String,
        section: &str,
        limit: i64,
        offset: i64,
    ) -> ToolResult<Value> {
        let catalog = self.catalogs.get(section).cloned().ok_or_else(|| {
            backend_error(format!("unknown quantitative expression section {section}"))
        })?;
        if limit <= 0 {
            return Err(ToolError::InvalidInput {
                tool: TOOL,
                arg: "limit_per_section",
                message: "a quantitative expression page must allow at least one row".into(),
            });
        }
        let limit = usize::try_from(limit).map_err(backend_error)?;
        let offset = usize::try_from(offset).map_err(backend_error)?;
        let db = tokio::time::timeout(POOL_WAIT, self.db.clone().lock_owned())
            .await
            .map_err(|_| ToolError::BackendUnavailable {
                tool: TOOL,
                message: "quantitative expression reader busy; try again shortly".into(),
            })?;
        tokio::task::spawn_blocking(move || read_page(&db, &catalog, &id, limit, offset))
            .await
            .map_err(backend_error)?
            .map_err(backend_error)
    }
}

fn read_metadata<T: serde::de::DeserializeOwned>(db: &Connection, key: &str) -> Result<T> {
    let raw: String = db.query_row(METADATA, [key], |row| row.get(0))?;
    serde_json::from_str(&raw).with_context(|| format!("invalid quantitative expression {key}"))
}

fn read_page(
    db: &Connection,
    catalog: &Catalog,
    id: &str,
    limit: usize,
    offset: usize,
) -> Result<Value> {
    let study = catalog.study;
    let mut stmt = db.prepare_cached(PROFILE)?;
    let mut rows = stmt.query(params![id, study.stored_library])?;
    let mut first = vec![None; catalog.categories.len()];
    while let Some(row) = rows.next()? {
        let code = row.get_ref(0)?.as_str()?;
        let Some(&index) = catalog.category_slots.get(code) else {
            continue;
        };
        // The expression plot uses the first release row for each listed category.
        if first[index].is_none() {
            let value = row.get::<_, Option<f64>>(1)?.unwrap_or(0.0);
            ensure!(value.is_finite(), "non-finite expression value for {code}");
            let bin = row.get::<_, Option<i64>>(2)?.unwrap_or(0);
            first[index] = Some((value, bin));
        }
    }

    let count = first.iter().flatten().count();
    let items: Vec<_> = catalog
        .categories
        .iter()
        .zip(first)
        .filter_map(|(category, observation)| observation.map(|datum| (category, datum)))
        .skip(offset)
        .take(limit)
        .map(|(category, (value, bin))| {
            json!({"sample": category.sample, "label": category.label, "value": value, "bin_id": bin})
        })
        .collect();
    let count_shown = items.len();
    let next_offset = offset + count_shown;
    let has_more = next_offset < count;
    Ok(json!({
        "dataset": study.dataset,
        "value_type": study.unit,
        "metadata": catalog.info.metadata,
        "bins": catalog.info.bins,
        "pairs": catalog.info.pairs,
        "items": items,
        "count_shown": count_shown,
        "has_more": has_more,
        "next_offset": has_more.then_some(next_offset),
        "source_url": format!("https://flybase.org/expression/ht_data/{id}/{}", study.website_library),
    }))
}

fn backend_error(error: impl std::fmt::Display) -> ToolError {
    tracing::error!(tool = TOOL, %error, "quantitative expression index error");
    ToolError::BackendUnavailable {
        tool: TOOL,
        message: "quantitative expression data could not be read".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::PathBuf};

    struct Fixture(PathBuf);

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    impl Fixture {
        fn create() -> Self {
            let fixture = Self(std::env::temp_dir().join(format!(
                "flybase-quantitative-expression-{}",
                rand::random::<u64>()
            )));
            fs::create_dir(&fixture.0).unwrap();
            let db = Connection::open(fixture.path()).unwrap();
            db.execute_batch(
                r#"CREATE TABLE metadata(key TEXT PRIMARY KEY, value TEXT);
                 CREATE TABLE expression(ordinal INTEGER PRIMARY KEY, id TEXT, library TEXT,
                     category TEXT, value REAL, bin INTEGER);
                 CREATE INDEX lookup ON expression(id, library, ordinal);
                 INSERT INTO metadata VALUES ('schema','1'),('scope','full-release'),
                     ('complete','true'),('release','FB2026_03'),
                     ('counts','{"HT_Expression_BinData":9}');
                 INSERT INTO expression(id,library,category,value,bin) VALUES
                     ('FBgn0000001','modENCODE_mRNA-Seq_cell.B','mE_mRNA_S3_cells',11,4),
                     ('FBgn0000001','modENCODE_mRNA-Seq_cell.B','mE_mRNA_S3_cells',26,5),
                     ('FBgn0000001','modENCODE_mRNA-Seq_cell.B','mE_mRNA_hidden',9e999,7),
                     ('FBgn0000001','modENCODE_mRNA-Seq_cell.B','mE_mRNA_S2R+_cells',0,1),
                     ('FBgn0000001','FlyAtlas2','RNA-Seq_Profile_FlyAtlas2_Adult_Female_Head',1.25,2),
                     ('FBgn0000001','FlyAtlas2','RNA-Seq_Profile_FlyAtlas2_Adult_Male_Head',NULL,NULL),
                     ('FBgn0000003','modENCODE_mRNA-Seq_cell.B','mE_mRNA_S3_cells',9e999,4),
                     ('FBgn0000004','modENCODE_mRNA-Seq_cell.B','mE_mRNA_S3_cells','invalid',4),
                     ('FBgn0000005','modENCODE_mRNA-Seq_cell.B','mE_mRNA_S3_cells',-9e999,4);"#,
            )
            .unwrap();
            let mut libraries = Map::new();
            let mut ordered = Map::new();
            for (library, sample) in [
                ("FlyAtlas", "Larval_Trachea"),
                ("Knoblich_Neural_Cell_RNA-Seq", "Knoblich_neuron"),
                ("modENCODE_mRNA-Seq_development", "mE_mRNA_em0-2hr"),
                ("modENCODE_mRNA-Seq_tissues", "mE_mRNA_L3_CNS"),
                ("modENCODE_mRNA-Seq_treatments", "mE_mRNA_A_4d_Cold1"),
                ("modENCODE_mRNA-Seq_cell_B", "mE_mRNA_S2R+_cells"),
            ] {
                libraries.insert(
                    library.into(),
                    json!({
                        "metadata": {"categoryHeading":"Sample"},
                        "bins":[{"binName":"no/extremely low expression","min":0,"max":0}],
                        "pairs":null
                    }),
                );
                ordered.insert(library.into(), json!([sample]));
            }
            ordered.insert(
                "modENCODE_mRNA-Seq_cell_B".into(),
                json!(["mE_mRNA_S2R+_cells", "mE_mRNA_S1_cells", "mE_mRNA_S3_cells"]),
            );
            libraries.insert(
                "FlyAtlas2".into(),
                json!({
                    "metadata":{
                        "categoryHeading":"Tissue",
                        "headingLinkList":[{"FBlc":"FBlc0003498","libraryName":"FlyAtlas2 project report"}]
                    },
                    "bins":[
                        {"binName":"no/extremely low expression","min":0,"max":0},
                        {"binName":"very low expression","min":1,"max":3}
                    ],
                    "pairs":[["","female","male"],["Head","Adult Female Head","Adult Male Head"]]
                }),
            );
            ordered.insert(
                "FlyAtlas2".into(),
                json!([
                    "RNA-Seq_Profile_FlyAtlas2_Adult_Female_Head",
                    "RNA-Seq_Profile_FlyAtlas2_Adult_Male_Head",
                    "RNA-Seq_Profile_FlyAtlas2_Adult_Female_Ovary"
                ]),
            );
            let labels = json!({
                "Larval_Trachea":"Larval Trachea",
                "Knoblich_neuron":"L3 CNS neuron",
                "mE_mRNA_em0-2hr":"embryo 00-02hr",
                "mE_mRNA_L3_CNS":"central nervous system, larvae L3",
                "mE_mRNA_A_4d_Cold1":"extended cold, 4-day adult",
                "mE_mRNA_S2R+_cells":"Schneider line 2 S2R+",
                "mE_mRNA_S1_cells":"Schneider line 1",
                "mE_mRNA_S3_cells":"Schneider line 3",
                "RNA-Seq_Profile_FlyAtlas2_Adult_Female_Head":"Adult Female Head",
                "RNA-Seq_Profile_FlyAtlas2_Adult_Male_Head":"Adult Male Head",
                "RNA-Seq_Profile_FlyAtlas2_Adult_Female_Ovary":"Adult Female Ovary"
            });
            for (key, value) in [
                ("libraries", Value::Object(libraries)),
                ("ordered", Value::Object(ordered)),
                ("labels", labels),
            ] {
                db.execute(
                    "INSERT INTO metadata VALUES (?1,?2)",
                    params![key, value.to_string()],
                )
                .unwrap();
            }
            fixture
        }

        fn path(&self) -> PathBuf {
            self.0.join("expression.sqlite")
        }

        fn load(&self) -> QuantitativeExpression {
            QuantitativeExpression::load(&self.path(), "FB2026_03").unwrap()
        }
    }

    #[tokio::test]
    async fn older_release_metadata_keeps_existing_profiles_available() {
        let fixture = Fixture::create();
        let db = Connection::open(fixture.path()).unwrap();
        db.execute_batch("UPDATE metadata SET value=json_remove(value,'$.FlyAtlas','$.Knoblich_Neural_Cell_RNA-Seq') WHERE key IN ('ordered','libraries')").unwrap();
        drop(db);
        let source = fixture.load();
        let existing = source
            .page("FBgn0000001".into(), "flyatlas2", 1, 0)
            .await
            .unwrap();
        assert_eq!(existing["items"][0]["value"], 1.25);
        let err = source
            .page("FBgn0000001".into(), "knoblich_neural_cells", 1, 0)
            .await
            .unwrap_err();
        assert_eq!(err.code(), "backend_unavailable");
    }

    #[tokio::test]
    async fn pages_observed_categories_in_website_order() {
        let fixture = Fixture::create();
        let source = fixture.load();
        let load_page =
            |id: &str, offset| source.page(id.to_owned(), "modencode_cell_lines", 1, offset);
        let first = load_page("FBgn0000001", 0).await.unwrap();
        assert_eq!(first["dataset"], "modENCODE_cell_lines");
        assert_eq!(first["value_type"], "RPKM");
        assert_eq!(
            first["items"],
            json!([
                {"sample":"S2R+_cells","label":"Schneider line 2 S2R+","value":0.0,"bin_id":1}
            ])
        );
        assert_eq!(first["count_shown"], 1);
        assert_eq!(first["has_more"], true);
        assert_eq!(first["next_offset"], 1);
        assert!(
            first["source_url"]
                .as_str()
                .unwrap()
                .ends_with("/FBgn0000001/modENCODE_mRNA-Seq_cell_B")
        );

        let second = load_page("FBgn0000001", 1).await.unwrap();
        assert_eq!(
            second["items"],
            json!([
                {"sample":"S3_cells","label":"Schneider line 3","value":11.0,"bin_id":4}
            ])
        );
        assert_eq!(second["has_more"], false);
        assert_eq!(second["next_offset"], Value::Null);

        for empty in [
            load_page("FBgn0000001", 2).await.unwrap(),
            load_page("FBgn0000002", 0).await.unwrap(),
        ] {
            assert_eq!(empty["items"], json!([]));
            assert_eq!(empty["count_shown"], 0);
            assert_eq!(empty["has_more"], false);
            assert_eq!(empty["next_offset"], Value::Null);
        }
    }

    #[tokio::test]
    async fn preserves_atlas_metadata_and_distinguishes_null_absent_and_corrupt_values() {
        let fixture = Fixture::create();
        let source = fixture.load();
        let (atlas, cells) = tokio::join!(
            source.page("FBgn0000001".into(), "flyatlas2", 10, 0),
            source.page("FBgn0000001".into(), "modencode_cell_lines", 10, 0),
        );
        let atlas = atlas.unwrap();
        let cells = cells.unwrap();
        assert_eq!(atlas["dataset"], "FlyAtlas2");
        assert_eq!(atlas["value_type"], "FPKM");
        assert_eq!(
            atlas["metadata"]["headingLinkList"][0]["FBlc"],
            "FBlc0003498"
        );
        assert_eq!(
            atlas["bins"][1],
            json!({"binName":"very low expression","min":1,"max":3})
        );
        assert_eq!(
            atlas["pairs"][1],
            json!(["Head", "Adult Female Head", "Adult Male Head"])
        );
        assert_eq!(
            atlas["items"],
            json!([
                {"sample":"Adult_Female_Head","label":"Adult Female Head","value":1.25,"bin_id":2},
                {"sample":"Adult_Male_Head","label":"Adult Male Head","value":0.0,"bin_id":0}
            ])
        );
        assert_eq!(atlas["has_more"], false);
        assert_eq!(cells["count_shown"], 2);
        assert_eq!(cells["pairs"], Value::Null);
        for (section, dataset, library) in [
            (
                "modencode_development",
                "modENCODE_development",
                "modENCODE_mRNA-Seq_development",
            ),
            (
                "modencode_tissues",
                "modENCODE_tissues",
                "modENCODE_mRNA-Seq_tissues",
            ),
            (
                "modencode_treatments",
                "modENCODE_treatments",
                "modENCODE_mRNA-Seq_treatments",
            ),
        ] {
            let page = source
                .page("FBgn0000001".into(), section, 10, 0)
                .await
                .unwrap();
            assert_eq!(page["dataset"], dataset);
            assert_eq!(page["value_type"], "RPKM");
            assert_eq!(page["metadata"]["categoryHeading"], "Sample");
            assert_eq!(page["pairs"], Value::Null);
            assert!(page["source_url"].as_str().unwrap().ends_with(library));
        }
        let zero_limit = source
            .page("FBgn0000001".into(), "flyatlas2", 0, 0)
            .await
            .unwrap_err();
        assert_eq!(zero_limit.code(), "invalid_input");
        for id in ["FBgn0000003", "FBgn0000004", "FBgn0000005"] {
            let error = source
                .page(id.into(), "modencode_cell_lines", 10, 0)
                .await
                .unwrap_err();
            assert_eq!(error.code(), "backend_unavailable");
        }
    }

    #[test]
    fn rejects_empty_tables_and_damaged_catalogs() {
        let fixture = Fixture::create();
        assert!(QuantitativeExpression::load(&fixture.path(), "FB2026_04").is_err());

        for (mutation, expected) in [
            (
                "DELETE FROM expression",
                "quantitative expression table is empty",
            ),
            ("DROP INDEX lookup", "no such index: lookup"),
            (
                r#"UPDATE metadata SET value=json_set(value, '$.FlyAtlas2',
                    json('["RNA-Seq_Profile_FlyAtlas2_Adult_Female_Head","RNA-Seq_Profile_FlyAtlas2_Adult_Female_Head"]'))
                    WHERE key='ordered'"#,
                "duplicate category",
            ),
            (
                r#"UPDATE metadata SET value=json_set(value, '$.FlyAtlas2',
                    json('["RNA-Seq_Profile_FlyAtlas2_"]')) WHERE key='ordered';
                    UPDATE metadata SET value=json_set(value, '$.RNA-Seq_Profile_FlyAtlas2_', 'label')
                    WHERE key='labels'"#,
                "empty sample",
            ),
        ] {
            let invalid = Fixture::create();
            let db = Connection::open(invalid.path()).unwrap();
            db.execute_batch(mutation).unwrap();
            drop(db);
            let error = QuantitativeExpression::load(&invalid.path(), "FB2026_03")
                .err()
                .expect("corrupt index must fail to load");
            assert!(error.to_string().contains(expected), "{error:#}");
        }
    }
}
