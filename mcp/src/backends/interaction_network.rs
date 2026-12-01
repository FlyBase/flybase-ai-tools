//! Release-backed edges from the FlyBase Interaction Browser sources.
use super::sealed_sqlite;
use crate::error::{ToolError, ToolResult};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::Path,
    sync::Mutex,
    time::{Duration, Instant},
};

pub(crate) const TOOL: &str = "interaction_network";
const MAX_COMPUTE_TIME: Duration = Duration::from_secs(12);
const MAX_VISITS: usize = 250_000;
const MAX_GRAPH_EDGES: usize = 50_000;
// Leave room for 500 edges, at most 1,000 endpoint roles and other page fields.
const MAX_FEATURE_JSON_BYTES: usize = 64 * 1024;

#[derive(Deserialize, Serialize, JsonSchema, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NetworkMode {
    Physical,
    Enhancement,
    Suppression,
    EnhancementSuppression,
}

impl NetworkMode {
    pub(crate) const OPTIONS: [Self; 4] = [
        Self::Physical,
        Self::Enhancement,
        Self::Suppression,
        Self::EnhancementSuppression,
    ];

    fn kinds(self) -> &'static [&'static str] {
        match self {
            Self::Physical => &["ppi"],
            Self::Enhancement => &["enh+", "enh-"],
            Self::Suppression => &["sup+", "sup-"],
            Self::EnhancementSuppression => &["enh+", "enh-", "sup+", "sup-"],
        }
    }
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub(crate) struct NetworkEdge {
    pub from: String,
    pub to: String,
    pub effect: &'static str,
}

#[derive(Default)]
pub(crate) struct Graph {
    pub depth: u8,
    pub nodes: BTreeSet<String>,
    pub query: BTreeSet<String>,
    pub nearest: BTreeSet<String>,
    pub edges: BTreeSet<NetworkEdge>,
    pub features: BTreeMap<String, usize>,
}

pub(crate) struct InteractionIndex {
    db: Mutex<Connection>,
    pub(crate) feature_filter_available: bool,
}

fn limit() -> ToolError {
    ToolError::LimitExceeded {
        tool: TOOL,
        message: "the interaction network exceeds the computation limit; choose fewer inputs or use depth zero".into(),
    }
}

fn index_error(error: anyhow::Error) -> ToolError {
    tracing::warn!(tool = TOOL, %error, "read interaction network index");
    ToolError::BackendUnavailable {
        tool: TOOL,
        message: "the FlyBase interaction network index could not be read".into(),
    }
}

const INDEX_TABLES: [(&str, &str); 4] = [
    ("associations", "SELECT count(*) FROM associations"),
    ("neighbors", "SELECT count(*) FROM neighbors"),
    ("features", "SELECT count(*) FROM features"),
    ("allowed", "SELECT count(*) FROM allowed"),
];

impl InteractionIndex {
    pub(crate) fn load(path: &Path, release: &str) -> Result<Self> {
        let db = sealed_sqlite::open(path)?;
        let meta = |key: &str| -> Result<String> {
            db.query_row("SELECT value FROM metadata WHERE key=?1", [key], |r| {
                r.get(0)
            })
            .with_context(|| format!("read interaction index metadata key {key}"))
        };
        let schema = meta("schema")?;
        ensure!(
            matches!(schema.as_str(), "1" | "2"),
            "incompatible interaction index schema"
        );
        let feature_filter_available = schema == "2";
        for (key, expected) in [
            ("scope", "full-release"),
            ("complete", "true"),
            ("release", release),
        ] {
            ensure!(
                meta(key)? == expected,
                "incompatible interaction index {key}"
            );
        }
        let pins = serde_json::from_str::<BTreeMap<String, String>>(&meta("sources")?)?;
        let counts = serde_json::from_str::<BTreeMap<String, u64>>(&meta("counts")?)?;
        for key in ["statements", "allowed", "relationships", "symbols"] {
            ensure!(
                pins.get(key).is_some_and(
                    |sha| sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit())
                ),
                "missing or invalid interaction source SHA-256 for {key}"
            );
        }
        let qualified = (
            "qualified_neighbors",
            "SELECT count(*) FROM qualified_neighbors",
        );
        for (table, sql) in INDEX_TABLES
            .into_iter()
            .chain(feature_filter_available.then_some(qualified))
        {
            let count: i64 = db.query_row(sql, [], |r| r.get(0))?;
            ensure!(
                count > 0 && counts.get(table) == Some(&u64::try_from(count)?),
                "incomplete interaction index {table}"
            );
        }
        check_feature_budget(&db)?;
        db.pragma_update(None, "cache_size", -4096)?;
        Ok(Self {
            db: Mutex::new(db),
            feature_filter_available,
        })
    }

    pub(crate) fn graph(
        &self,
        ids: &[String],
        mode: NetworkMode,
        depth: Option<u8>,
        feature: Option<&str>,
    ) -> ToolResult<Graph> {
        if feature.is_some() && !self.feature_filter_available {
            return Err(ToolError::BackendUnavailable {
                tool: TOOL,
                message: "the interaction network index for this release does not support phenotype feature filtering".into(),
            });
        }
        let db = self
            .db
            .lock()
            .map_err(|_| index_error(anyhow::anyhow!("lock interaction index")))?;
        Compute {
            db: &db,
            genes: HashMap::new(),
            started: Instant::now(),
            visits: 0,
        }
        .graph(ids, mode, depth, feature)
    }
}

fn check_feature_budget(db: &Connection) -> Result<()> {
    let mut stmt = db.prepare("SELECT label,sum(count),min(count) FROM features GROUP BY label")?;
    let mut rows = stmt.query([])?;
    let mut bytes = 2;
    while let Some(row) = rows.next()? {
        let label: String = row.get(0)?;
        let total: i64 = row.get(1)?;
        let minimum: i64 = row.get(2)?;
        ensure!(minimum > 0, "invalid interaction feature count");
        // All release counts bound any one graph. The JSON tuple adds at least
        // as much overhead as the key and value of a feature map entry.
        bytes += serde_json::to_vec(&(label, total))?.len();
        ensure!(
            bytes <= MAX_FEATURE_JSON_BYTES,
            "interaction features exceed the response budget"
        );
    }
    Ok(())
}

struct Compute<'a> {
    db: &'a Connection,
    genes: HashMap<String, Option<String>>,
    started: Instant,
    visits: usize,
}

impl Compute<'_> {
    fn visit(&mut self) -> ToolResult<()> {
        self.visits += 1;
        if self.visits > MAX_VISITS || self.started.elapsed() > MAX_COMPUTE_TIME {
            return Err(limit());
        }
        Ok(())
    }

    fn associated(&mut self, prefix: &str, ids: &[String]) -> ToolResult<Vec<String>> {
        let mut stmt = self
            .db
            .prepare_cached("SELECT target FROM associations WHERE id=?1")
            .map_err(|e| index_error(e.into()))?;
        let mut result = BTreeSet::new();
        for id in ids {
            self.visit()?;
            if id.starts_with(prefix) {
                result.insert(id.clone());
                continue;
            }
            let sources = stmt
                .query_map([id], |r| r.get::<_, String>(0))
                .map_err(|e| index_error(e.into()))?;
            for target in sources {
                self.visit()?;
                result.insert(target.map_err(|e| index_error(e.into()))?);
            }
        }
        Ok(result.into_iter().collect())
    }

    fn gene(&mut self, id: &str) -> ToolResult<Option<String>> {
        if let Some(gene) = self.genes.get(id) {
            return Ok(gene.clone());
        }
        let result = self
            .db
            .prepare_cached("SELECT target FROM associations WHERE id=?1 ORDER BY target LIMIT 1")
            .and_then(|mut q| q.query_row([id], |r| r.get::<_, String>(0)).optional())
            .map_err(|e| index_error(e.into()))?;
        self.genes.insert(id.to_owned(), result.clone());
        Ok(result)
    }

    fn allowed(&self, source: &str, target: &str, effect: &str) -> ToolResult<bool> {
        let forward = format!("{source}{effect}{target}");
        let reverse = format!("{target}{effect}{source}");
        self.db
            .prepare_cached("SELECT EXISTS(SELECT 1 FROM allowed WHERE pair IN (?1,?2))")
            .and_then(|mut stmt| stmt.query_row([forward, reverse], |r| r.get(0)))
            .map_err(|e| index_error(e.into()))
    }

    fn collect_features(&mut self, graph: &mut Graph, id: &str, kind: &str) -> ToolResult<()> {
        let mut q = self
            .db
            .prepare_cached("SELECT label,count FROM features WHERE id=?1 AND kind=?2")
            .map_err(|e| index_error(e.into()))?;
        let rows = q
            .query_map([id, kind], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
            })
            .map_err(|e| index_error(e.into()))?;
        for row in rows {
            self.visit()?;
            let (label, count) = row.map_err(|e| index_error(e.into()))?;
            let count = usize::try_from(count).map_err(|e| index_error(e.into()))?;
            let total = graph.features.entry(label).or_default();
            *total = total.checked_add(count).ok_or_else(limit)?;
        }
        Ok(())
    }

    fn scan(
        &mut self,
        graph: &mut Graph,
        seeds: &[String],
        registered: &mut BTreeSet<String>,
        pass: ScanPass<'_>,
    ) -> ToolResult<Vec<String>> {
        let mut q = self
            .db
            .prepare_cached(if pass.feature.is_some() {
                "SELECT neighbor FROM qualified_neighbors WHERE id=?1 AND kind=?2 AND label=?3"
            } else {
                "SELECT neighbor FROM neighbors WHERE id=?1 AND kind=?2"
            })
            .map_err(|e| index_error(e.into()))?;
        let mut newly_seen = Vec::new();
        for id in seeds {
            self.visit()?;
            let source = if pass.gene_mode {
                self.gene(id)?
            } else {
                Some(id.clone())
            };
            for &kind in pass.mode.kinds() {
                if pass.take_features && graph.query.contains(id) {
                    self.collect_features(graph, id, kind)?;
                }
                let Some(source) = &source else {
                    continue;
                };
                let matches = q
                    .query_map(
                        rusqlite::params_from_iter(
                            [id.as_str(), kind].into_iter().chain(pass.feature),
                        ),
                        |r| r.get::<_, String>(0),
                    )
                    .map_err(|e| index_error(e.into()))?;
                for target in matches {
                    self.visit()?;
                    let target = target.map_err(|e| index_error(e.into()))?;
                    let target = if pass.gene_mode {
                        self.gene(&target)?
                    } else {
                        Some(target)
                    };
                    let Some(target) = target else {
                        continue;
                    };
                    let effect = &kind[..3];
                    if pass.gene_mode && !self.allowed(source, &target, effect)? {
                        continue;
                    }
                    if !registered.contains(&target) {
                        if !pass.add {
                            continue;
                        }
                        registered.insert(target.clone());
                        newly_seen.push(target.clone());
                    }
                    graph.nodes.extend([source.clone(), target.clone()]);
                    let (from, to) = if kind.ends_with('-') || (kind == "ppi" && *source > target) {
                        (target, source.clone())
                    } else {
                        (source.clone(), target)
                    };
                    graph.edges.insert(NetworkEdge { from, to, effect });
                    if graph.edges.len() > MAX_GRAPH_EDGES {
                        return Err(limit());
                    }
                }
            }
        }
        Ok(newly_seen)
    }

    fn graph(
        mut self,
        ids: &[String],
        mode: NetworkMode,
        requested_depth: Option<u8>,
        feature: Option<&str>,
    ) -> ToolResult<Graph> {
        let automatic = ids.len() == 1 && requested_depth.is_none();
        let physical = mode == NetworkMode::Physical;
        let gene_mode = ids[0].starts_with("FBgn") && !physical;
        let mut graph = Graph {
            depth: if ids.len() > 1 {
                0
            } else {
                requested_depth.unwrap_or(2)
            },
            query: ids.iter().cloned().collect(),
            ..Graph::default()
        };
        let (genes, seeds) = if physical {
            (ids.to_vec(), ids.to_vec())
        } else {
            (self.associated("FBgn", ids)?, self.associated("FBal", ids)?)
        };
        if !physical {
            graph.query.extend(seeds.iter().cloned());
        }
        let mut pass = ScanPass {
            mode,
            gene_mode,
            feature,
            add: ids.len() <= 20,
            take_features: ids.len() == 1,
        };
        let mut registered = genes.iter().chain(&seeds).cloned().collect();
        let first = self.scan(&mut graph, &seeds, &mut registered, pass)?;
        if graph.edges.is_empty() {
            return Ok(graph);
        }
        let (new_genes, new_alleles) = if physical {
            (first.clone(), first)
        } else {
            (
                self.associated("FBgn", &first)?,
                self.associated("FBal", &first)?,
            )
        };
        graph.nearest.extend(new_genes.iter().cloned());
        if !physical {
            graph.nearest.extend(new_alleles.iter().cloned());
        }
        if graph.depth == 0 {
            return Ok(graph);
        }
        let (initial, next, cap) = if physical || gene_mode {
            (&genes, &new_genes, 42)
        } else {
            (&seeds, &new_alleles, 62)
        };
        let mut registered = initial.iter().chain(next).cloned().collect();
        pass.take_features = false;
        if automatic {
            pass.add = graph.depth >= 2 && initial.len() + next.len() <= cap;
        }
        if !pass.add && graph.depth == 2 {
            graph.depth = 1;
        }
        let second = self.scan(&mut graph, &new_alleles, &mut registered, pass)?;
        if automatic && pass.add && graph.nodes.len() > 100 && graph.nodes.len() > initial.len() {
            graph.depth = graph.depth.saturating_sub(1);
            for id in second {
                graph.nodes.remove(&id);
            }
            graph
                .edges
                .retain(|edge| graph.nodes.contains(&edge.from) && graph.nodes.contains(&edge.to));
        }
        Ok(graph)
    }
}

#[derive(Clone, Copy)]
struct ScanPass<'a> {
    mode: NetworkMode,
    gene_mode: bool,
    feature: Option<&'a str>,
    add: bool,
    take_features: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oversized_feature_catalog_cannot_make_graph_pages_unreadable() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE features(label TEXT,count INTEGER);
                          INSERT INTO features VALUES('viable',1)",
        )
        .unwrap();
        check_feature_budget(&db).unwrap();
        db.execute(
            "INSERT INTO features VALUES (?1,1)",
            ["x".repeat(MAX_FEATURE_JSON_BYTES)],
        )
        .unwrap();
        assert!(check_feature_budget(&db).is_err());
    }

    #[test]
    fn published_automatic_depth_keeps_the_physical_self_interaction() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE neighbors(id TEXT,kind TEXT,neighbor TEXT);
             CREATE TABLE features(id TEXT,kind TEXT,label TEXT,count INTEGER);
             INSERT INTO neighbors VALUES
             ('FBgn0000000','ppi','FBgn0000000'),
             ('FBgn0000001','ppi','FBgn0000000'),
             ('FBgn0000001','ppi','FBgn0000100');",
        )
        .unwrap();
        for i in 1..=42 {
            db.execute(
                "INSERT INTO neighbors VALUES ('FBgn0000000','ppi',?1)",
                [format!("FBgn{i:07}")],
            )
            .unwrap();
        }
        let graph = |depth| {
            Compute {
                db: &db,
                genes: HashMap::new(),
                started: Instant::now(),
                visits: 0,
            }
            .graph(&["FBgn0000000".into()], NetworkMode::Physical, depth, None)
            .unwrap()
        };
        let automatic = graph(None);
        assert_eq!(automatic.depth, 1);
        assert_eq!(automatic.edges.len(), 43);
        assert!(automatic.edges.iter().any(|e| e.from == e.to));
        assert!(!automatic.nodes.contains("FBgn0000100"));
        let explicit = graph(Some(1));
        assert_eq!(explicit.depth, 1);
        assert_eq!(explicit.edges.len(), 44);
        assert!(explicit.nodes.contains("FBgn0000100"));
    }

    #[test]
    fn graph_retains_directed_effects_while_collapsing_to_genes() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE associations(id TEXT,target TEXT);
             CREATE TABLE neighbors(id TEXT,kind TEXT,neighbor TEXT);
             CREATE TABLE allowed(pair TEXT);
             CREATE TABLE features(id TEXT,kind TEXT,label TEXT,count INTEGER);
             INSERT INTO associations VALUES
             ('FBgn0000001','FBal0000001'),('FBal0000001','FBgn0000001'),
             ('FBgn0000002','FBal0000002'),('FBal0000002','FBgn0000002');
             INSERT INTO neighbors VALUES
             ('FBal0000001','enh+','FBal0000002'),
             ('FBal0000001','sup-','FBal0000002'),
             ('FBal0000001','enh+','FBal0000003');
             INSERT INTO allowed VALUES('FBgn0000002enhFBgn0000001'),('FBgn0000001supFBgn0000002');
             INSERT INTO features VALUES('FBal0000001','enh+','dominant',2);",
        )
        .unwrap();
        let graph = Compute {
            db: &db,
            genes: HashMap::new(),
            started: Instant::now(),
            visits: 0,
        }
        .graph(
            &["FBgn0000001".into()],
            NetworkMode::EnhancementSuppression,
            Some(0),
            None,
        )
        .unwrap();
        assert_eq!(graph.features.get("dominant"), Some(&2));
        assert_eq!(
            graph.edges.into_iter().collect::<Vec<_>>(),
            vec![
                NetworkEdge {
                    from: "FBgn0000001".into(),
                    to: "FBgn0000002".into(),
                    effect: "enh"
                },
                NetworkEdge {
                    from: "FBgn0000002".into(),
                    to: "FBgn0000001".into(),
                    effect: "sup"
                },
            ]
        );
        assert_eq!(
            graph.nearest.iter().map(String::as_str).collect::<Vec<_>>(),
            ["FBal0000002", "FBgn0000002"]
        );
    }

    #[test]
    fn feature_restricts_the_initial_scan_and_expansion() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE associations(id TEXT,target TEXT);
             CREATE TABLE neighbors(id TEXT,kind TEXT,neighbor TEXT);
             CREATE TABLE qualified_neighbors(id TEXT,kind TEXT,label TEXT,neighbor TEXT);
             CREATE TABLE features(id TEXT,kind TEXT,label TEXT,count INTEGER);
             INSERT INTO neighbors VALUES
             ('FBal0000001','enh+','FBal0000002'),
             ('FBal0000001','enh+','FBal0000003'),
             ('FBal0000002','enh+','FBal0000004'),
             ('FBal0000002','enh+','FBal0000005'),
             ('FBal0000003','enh+','FBal0000006');
             INSERT INTO qualified_neighbors VALUES
             ('FBal0000001','enh+','wing','FBal0000002'),
             ('FBal0000001','enh+','wing disc','FBal0000002'),
             ('FBal0000001','enh+','wing disc','FBal0000003'),
             ('FBal0000002','enh+','wing','FBal0000004'),
             ('FBal0000002','enh+','eye','FBal0000005'),
             ('FBal0000003','enh+','wing','FBal0000006');
             INSERT INTO features VALUES
             ('FBal0000001','enh+','wing',1),
             ('FBal0000001','enh+','wing disc',2);",
        )
        .unwrap();
        let graph = |feature| {
            Compute {
                db: &db,
                genes: HashMap::new(),
                started: Instant::now(),
                visits: 0,
            }
            .graph(
                &["FBal0000001".into()],
                NetworkMode::Enhancement,
                Some(2),
                feature,
            )
            .unwrap()
        };
        let unfiltered = graph(None);
        let filtered = graph(Some("wing"));
        assert_eq!(unfiltered.edges.len(), 5);
        assert_eq!(filtered.features, unfiltered.features);
        assert_eq!(
            filtered
                .edges
                .iter()
                .map(|edge| (edge.from.as_str(), edge.to.as_str()))
                .collect::<Vec<_>>(),
            [
                ("FBal0000001", "FBal0000002"),
                ("FBal0000002", "FBal0000004")
            ]
        );
        assert_eq!(
            filtered.nearest.into_iter().collect::<Vec<_>>(),
            ["FBal0000002"]
        );
        assert!(graph(Some("disc")).edges.is_empty());
    }
}
