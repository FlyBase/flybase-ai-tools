//! Release-matched regional catalogs used by the public FlyBase CytoSearch.
mod native_bands;

use anyhow::{Context, ensure};
pub use native_bands::BandWindow;
use native_bands::NativeBands;
use regex::Regex;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{collections::HashMap, fs::File, io::Read, path::Path, sync::LazyLock};

const ARMS: [&str; 6] = ["2L", "2R", "3L", "3R", "4", "X"];
const MAX_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Deserialize)]
struct Manifest {
    schema: u32,
    release: String,
    scope: String,
    files: HashMap<String, FileEntry>,
}

#[derive(Deserialize, PartialEq)]
struct FileEntry {
    bytes: u64,
    sha256: String,
}

pub struct CytoCatalog {
    arms: HashMap<&'static str, String>,
    native_bands: Option<NativeBands>,
}

pub struct CytoRow<'a> {
    pub native_type: &'a str,
    pub symbol: &'a str,
    pub cytology: &'a str,
    pub native_location: &'a str,
    pub id: &'a str,
    pub coordinates: Option<(i64, i64)>,
}

impl CytoCatalog {
    pub fn load(root: &Path, release: &str) -> anyhow::Result<Self> {
        let path = root.join("cytosearch-regions.json");
        let manifest: Manifest = serde_json::from_reader(File::open(&path)?)
            .with_context(|| format!("read {}", path.display()))?;
        ensure!(
            manifest.schema == 1
                && manifest.release == release
                && manifest.scope == "complete-six-chromosome-catalogs"
                && manifest.files.len() == ARMS.len(),
            "CytoSearch catalog manifest does not match {release}"
        );
        let mut remaining = MAX_BYTES;
        let mut arms = HashMap::new();
        for arm in ARMS {
            let name = format!("{arm}.tsv");
            let entry = manifest
                .files
                .get(&name)
                .context("missing CytoSearch arm")?;
            let bytes = read_member(root, &name, entry, remaining)?;
            remaining -= entry.bytes;
            arms.insert(arm, String::from_utf8(bytes)?);
        }
        let native_bands = NativeBands::load(root, release, &manifest)?;
        Ok(Self { arms, native_bands })
    }

    pub fn has_website_bands(&self) -> bool {
        self.native_bands.is_some()
    }

    pub fn website_band(&self, name: &str) -> Option<BandWindow> {
        self.native_bands.as_ref()?.lookup(name)
    }

    pub fn supports(&self, arm: &str) -> bool {
        self.arms.contains_key(arm)
    }

    /// Match the website's filter order and inclusive endpoints. A reversed native pair
    /// can match a wide query, but has no valid sequence interval to return to callers.
    pub fn scan<'a>(
        &'a self,
        arm: &str,
        query_start: i64,
        query_end: i64,
        selected: impl Fn(&str) -> bool,
    ) -> impl Iterator<Item = CytoRow<'a>> {
        let mut rows = self.arms.get(arm).into_iter().flat_map(|text| text.lines());
        std::iter::from_fn(move || {
            for line in rows.by_ref() {
                let mut fields = line.split('\t');
                let native_type = fields.next()?;
                if !selected(native_type) {
                    continue;
                }
                if let (Some(symbol), Some(cytology), Some(native_location)) =
                    (fields.next(), fields.next(), fields.next())
                {
                    let Some((start, end)) = native_bounds(native_location) else {
                        continue;
                    };
                    if end < query_start {
                        continue;
                    }
                    if start > query_end {
                        return None;
                    }
                    let id = fields.next().unwrap_or_default();
                    // The site omits natural insertions whose names have empty braces.
                    if id.starts_with("FBti") && symbol.contains("{}") {
                        continue;
                    }
                    return Some(CytoRow {
                        native_type,
                        symbol,
                        cytology,
                        native_location,
                        id,
                        coordinates: (1 <= start && start <= end).then_some((start, end)),
                    });
                }
            }
            None
        })
        .fuse()
    }
}

fn read_member(
    root: &Path,
    name: &str,
    entry: &FileEntry,
    maximum: u64,
) -> anyhow::Result<Vec<u8>> {
    ensure!(
        entry.bytes > 0 && entry.bytes <= maximum,
        "invalid CytoSearch catalog size for {name}"
    );
    let file = File::open(root.join(name)).with_context(|| format!("open {name}"))?;
    let info = file.metadata()?;
    ensure!(
        info.is_file() && info.len() == entry.bytes,
        "CytoSearch catalog size mismatch for {name}"
    );
    let mut bytes = Vec::new();
    file.take(entry.bytes + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 == entry.bytes
            && entry.sha256 == format!("{:x}", Sha256::digest(&bytes)),
        "CytoSearch catalog checksum mismatch for {name}"
    );
    Ok(bytes)
}

fn native_bounds(text: &str) -> Option<(i64, i64)> {
    static LOCATION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[0-9\-][.0-9,\-]+").unwrap());
    static RANGE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\A(-?[0-9]+)\..*\.(-?[0-9]+)\z").unwrap());

    let captures = RANGE.captures(LOCATION.find(text)?.as_str())?;
    Some((captures[1].parse().ok()?, captures[2].parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inclusive_overlap_preserves_reversed_unordered_native_span_instead_of_inventing_a_range() {
        let text = concat!(
            "cytogene\tIncomplete\t1A\t11..\tFBgn0000001\n",
            "cytogene\tBoundary\t1B\tcomplement(11..20)\tFBgn0000002\n",
            "cytobreakpoint_inv\tReversed\t1B;1A\t35..25\tFBab0000001\n",
            "gene\tUnselected\t1B\t99..100\tFBgn0000003\n",
            "cytoins\tNatural{}\t1B\t35..35\tFBti0000002\n",
            "cytoins\tPosition\t1B\t35..35\tFBti0000001\n",
        );
        let catalog = CytoCatalog {
            arms: HashMap::from([("X", text.into())]),
            native_bands: None,
        };
        let hits: Vec<_> = catalog
            .scan("X", 20, 35, |s| s.starts_with("cyto"))
            .collect();
        assert_eq!(hits.len(), 3);
        assert_eq!(hits[0].coordinates, Some((11, 20)));
        assert_eq!(hits[1].coordinates, None);
        assert_eq!(hits[1].native_location, "35..25");
        assert_eq!(hits[2].coordinates, Some((35, 35)));
    }
}
