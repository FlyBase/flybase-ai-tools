//! Release-local binned RNA-seq matrices used by the website's profile searches.
use anyhow::{Context, Result, ensure};
use regex::Regex;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::LazyLock,
};

const MAX_ASSET_BYTES: u64 = 32 * 1024 * 1024;
const MAX_GENES_PER_DATASET: usize = 25_000;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq, Hash)]
pub enum DatasetId {
    #[serde(rename = "modENCODE_Stages")]
    Stages,
    #[serde(rename = "modENCODE_Tissues")]
    Tissues,
    #[serde(rename = "modENCODE_Treatments")]
    Treatments,
    #[serde(rename = "modENCODE_Cells")]
    Cells,
}

impl DatasetId {
    pub const ALL: [Self; 4] = [Self::Stages, Self::Tissues, Self::Treatments, Self::Cells];

    pub fn name(self) -> &'static str {
        match self {
            Self::Stages => "modENCODE_Stages",
            Self::Tissues => "modENCODE_Tissues",
            Self::Treatments => "modENCODE_Treatments",
            Self::Cells => "modENCODE_Cells",
        }
    }

    fn width(self) -> usize {
        match self {
            Self::Stages => 30,
            Self::Tissues => 29,
            Self::Treatments => 25,
            Self::Cells => 24,
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|id| id.name() == name)
    }
}

#[derive(Deserialize, Serialize)]
pub(crate) struct SampleGroup {
    first_sample: usize,
    last_sample: usize,
    label: String,
}

#[derive(Deserialize)]
struct Source {
    sha256: String,
    rows: usize,
}

#[derive(Deserialize)]
struct DatasetOptions {
    labels: Vec<String>,
    groups: Vec<SampleGroup>,
    gene_count: usize,
}

pub(crate) struct BinProfile {
    pub(crate) id: String,
    pub(crate) bins: Vec<u8>,
}

pub(crate) struct Dataset {
    options: DatasetOptions,
    pub(crate) profiles: Vec<BinProfile>,
}

impl Dataset {
    pub(crate) fn labels(&self) -> &[String] {
        &self.options.labels
    }

    pub(crate) fn groups(&self) -> &[SampleGroup] {
        &self.options.groups
    }

    pub(crate) fn find(&self, id: &str) -> Option<&BinProfile> {
        self.profiles
            .binary_search_by(|profile| profile.id.as_str().cmp(id))
            .ok()
            .map(|index| &self.profiles[index])
    }
}

pub(crate) struct RnaSeqProfiles {
    datasets: HashMap<DatasetId, Dataset>,
    symbols: HashMap<String, String>,
    aliases: HashMap<String, String>,
}

impl RnaSeqProfiles {
    #[cfg(test)]
    pub(crate) fn single_dataset_fixture(id: DatasetId, rows: &[(&str, &[u8])]) -> Self {
        let dataset = Dataset {
            options: DatasetOptions {
                labels: vec!["first".into(), "second".into()],
                groups: vec![],
                gene_count: rows.len(),
            },
            profiles: rows
                .iter()
                .map(|(id, bins)| BinProfile {
                    id: (*id).to_owned(),
                    bins: bins.to_vec(),
                })
                .collect(),
        };
        Self {
            datasets: HashMap::from([(id, dataset)]),
            symbols: HashMap::new(),
            aliases: HashMap::new(),
        }
    }

    pub(crate) fn load(path: &Path, release: &str) -> Result<Self> {
        let bytes = path.metadata()?.len();
        ensure!(
            bytes <= MAX_ASSET_BYTES,
            "RNA-seq profile index is too large"
        );
        let db = super::sealed_sqlite::open(path)?;
        let metadata = |key: &str| -> rusqlite::Result<String> {
            db.query_row("SELECT value FROM metadata WHERE key=?1", [key], |row| {
                row.get(0)
            })
        };
        for (key, expected) in [
            ("schema", "1"),
            ("scope", "full-release"),
            ("complete", "true"),
            ("release", release),
        ] {
            ensure!(
                metadata(key)? == expected,
                "incompatible RNA-seq profile {key}"
            );
        }
        let sources: HashMap<String, Source> = serde_json::from_str(&metadata("sources")?)?;
        ensure!(
            sources.len() == 6
                && sources.values().all(|source| {
                    source.rows > 0
                        && source.sha256.len() == 64
                        && source.sha256.bytes().all(|b| b.is_ascii_hexdigit())
                }),
            "invalid RNA-seq profile provenance"
        );
        let mut catalog: HashMap<String, DatasetOptions> =
            serde_json::from_str(&metadata("datasets")?)?;
        ensure!(
            catalog.len() == DatasetId::ALL.len(),
            "invalid RNA-seq dataset catalog"
        );
        let mut datasets = HashMap::with_capacity(catalog.len());
        let mut query =
            db.prepare("SELECT gene,bins FROM profile WHERE dataset=?1 ORDER BY gene")?;
        for id in DatasetId::ALL {
            let name = id.name();
            let source_name = format!(
                "indices/arrays/expr_gensearch_{}2.cat",
                name.trim_start_matches("modENCODE_").to_ascii_lowercase()
            );
            let options = catalog
                .remove(name)
                .with_context(|| format!("missing RNA-seq dataset {name}"))?;
            ensure!(
                options.labels.len() == id.width()
                    && options
                        .labels
                        .iter()
                        .all(|label| !label.is_empty() && label.len() <= 256)
                    && sources
                        .get(&source_name)
                        .is_some_and(|source| source.rows == options.gene_count)
                    && (1..=MAX_GENES_PER_DATASET).contains(&options.gene_count)
                    && options.groups.len() <= 64,
                "invalid RNA-seq dataset options for {name}"
            );
            let mut groups = HashSet::new();
            ensure!(
                options.groups.iter().all(|group| {
                    (1..group.last_sample).contains(&group.first_sample)
                        && group.last_sample <= id.width()
                        && !group.label.is_empty()
                        && group.label.len() <= 256
                        && groups.insert((group.first_sample, group.last_sample))
                }),
                "invalid RNA-seq sample groups for {name}"
            );
            let mut rows = query.query([name])?;
            let mut profiles: Vec<BinProfile> = Vec::with_capacity(options.gene_count);
            while let Some(row) = rows.next()? {
                let gene: String = row.get(0)?;
                let bins: Vec<u8> = row.get(1)?;
                ensure!(
                    profiles.len() < options.gene_count
                        && is_gene(&gene)
                        && bins.len() == id.width()
                        && bins.iter().all(|bin| (1..=8).contains(bin))
                        && profiles.last().is_none_or(|old| old.id < gene),
                    "invalid RNA-seq profile for {name}"
                );
                profiles.push(BinProfile { id: gene, bins });
            }
            ensure!(
                profiles.len() == options.gene_count,
                "incomplete RNA-seq profiles for {name}"
            );
            datasets.insert(id, Dataset { options, profiles });
        }
        let total: i64 = db.query_row("SELECT count(*) FROM profile", [], |row| row.get(0))?;
        ensure!(
            usize::try_from(total).ok() == Some(datasets.values().map(|d| d.profiles.len()).sum()),
            "unexpected RNA-seq profile datasets"
        );
        let genes: HashSet<_> = datasets
            .values()
            .flat_map(|d| d.profiles.iter().map(|p| p.id.as_str()))
            .collect();
        let symbols = resolver(&db, "SELECT gene,value FROM symbol", &genes, true)?;
        let aliases = resolver(&db, "SELECT value,gene FROM alias", &genes, false)?;
        for (file, count) in [
            ("id_resolver", symbols.len()),
            ("sym_resolver", aliases.len()),
        ] {
            let path = format!("indices/crossrefs/{file}.bdbhash");
            ensure!(
                sources
                    .get(&path)
                    .is_some_and(|source| source.rows == count),
                "incomplete RNA-seq resolver projection for {file}"
            );
        }
        Ok(Self {
            datasets,
            symbols,
            aliases,
        })
    }

    pub(crate) fn dataset(&self, id: DatasetId) -> &Dataset {
        &self.datasets[&id]
    }

    pub(crate) fn symbol<'a>(&'a self, id: &'a str) -> &'a str {
        self.symbols.get(id).map(String::as_str).unwrap_or(id)
    }

    pub(crate) fn resolve<'a>(&'a self, input: &'a str) -> Option<&'a str> {
        if is_gene(input) {
            return Some(input);
        }
        self.aliases.get(&script_symbol(input)).map(String::as_str)
    }
}

fn is_gene(value: &str) -> bool {
    value
        .strip_prefix("FBgn")
        .is_some_and(|n| n.len() == 7 && n.bytes().all(|b| b.is_ascii_digit()))
}

fn resolver(
    db: &rusqlite::Connection,
    sql: &str,
    genes: &HashSet<&str>,
    display: bool,
) -> Result<HashMap<String, String>> {
    let mut query = db.prepare(sql)?;
    let mut rows = query.query([])?;
    let mut map = HashMap::new();
    while let Some(row) = rows.next()? {
        let key: String = row.get(0)?;
        let value: String = row.get(1)?;
        let gene = if display { &key } else { &value };
        ensure!(
            genes.contains(gene.as_str())
                && !key.is_empty()
                && !value.is_empty()
                && key.len() <= 512
                && value.len() <= 512
                && map.len() < 250_000,
            "invalid RNA-seq symbol projection"
        );
        ensure!(
            map.insert(key, value).is_none(),
            "duplicate RNA-seq symbol projection key"
        );
    }
    ensure!(!map.is_empty(), "empty RNA-seq symbol projection");
    Ok(map)
}

// Website queries accept the printed <up>/<down> syntax and legacy Greek entities.
fn script_symbol(input: &str) -> String {
    static TAG: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)<\s*(/?)\s*(up|down)\s*>").unwrap());
    static GREEK: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"&([A-Za-z][A-Za-z]?gr);").unwrap());
    let mut text = TAG
        .replace_all(input, |c: &regex::Captures<'_>| {
            let bracket = if &c[1] == "/" { "]" } else { "[" };
            let count = if c[2].eq_ignore_ascii_case("down") {
                2
            } else {
                1
            };
            bracket.repeat(count)
        })
        .into_owned();
    if let Some(c) = GREEK.captures(&text) {
        let expanded = match &c[1] {
            "agr" => "alpha",
            "Agr" => "Alpha",
            "bgr" => "beta",
            "Bgr" => "Beta",
            "ggr" => "gamma",
            "Ggr" => "Gamma",
            "dgr" => "delta",
            "Dgr" => "Delta",
            "egr" => "epsilon",
            "Egr" => "Epsilon",
            "zgr" => "zeta",
            "Zgr" => "Zeta",
            "eegr" => "eta",
            "EEgr" => "Eta",
            "thgr" => "theta",
            "THgr" => "Theta",
            "igr" => "iota",
            "Igr" => "Iota",
            "kgr" => "kappa",
            "Kgr" => "Kappa",
            "lgr" => "lambda",
            "Lgr" => "Lambda",
            "mgr" => "mu",
            "Mgr" => "Mu",
            "ngr" => "nu",
            "Ngr" => "Nu",
            "xgr" => "xi",
            "Xgr" => "Xi",
            "ogr" => "omicron",
            "Ogr" => "Omicron",
            "pgr" => "pi",
            "Pgr" => "Pi",
            "rgr" => "rho",
            "Rgr" => "Rho",
            "sgr" => "sigma",
            "Sgr" => "Sigma",
            "sfgr" => "s",
            "tgr" => "tau",
            "Tgr" => "Tau",
            "ugr" => "upsilon",
            "Ugr" => "Upsilon",
            "phgr" => "phi",
            "PHgr" => "Phi",
            "khgr" => "chi",
            "KHgr" => "Chi",
            "psgr" => "psi",
            "PSgr" => "Psi",
            "ohgr" => "omega",
            "OHgr" => "Omega",
            _ => "",
        };
        if !expanded.is_empty() {
            text = text.replace(&c[0], expanded);
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::script_symbol;

    #[test]
    fn resolver_preserves_website_markup_order() {
        assert_eq!(script_symbol("N<up>nd</up>"), "N[nd]");
        assert_eq!(
            script_symbol("lncRNA:&agr;&ggr;-element"),
            "lncRNA:alpha&ggr;-element"
        );
        assert_eq!(script_symbol("&agr;:&agr;"), "alpha:alpha");
    }
}
