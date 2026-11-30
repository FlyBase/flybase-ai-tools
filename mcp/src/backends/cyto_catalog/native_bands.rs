//! Polytene bands from the release map used by the website's CytoSearch.
use super::{ARMS, MAX_BYTES, Manifest, read_member};
use anyhow::{Context, ensure};
use std::{collections::BTreeMap, fs::File, path::Path};

const MAP: &str = "genome-cyto-seq.txt";
const MANIFEST: &str = "query-gbrowse.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BandWindow {
    pub arm: &'static str,
    pub start: i64,
    pub end: i64,
    pub level: &'static str,
    first: BandKey,
    last: BandKey,
}

impl BandWindow {
    /// A forward range must advance both the opening and closing band.
    pub fn precedes(self, other: Self) -> bool {
        self.arm == other.arm && self.first <= other.first && self.last <= other.last
    }
}

type BandKey = (u16, u8, u16);

pub struct NativeBands(BTreeMap<BandKey, (i64, i64)>);

impl NativeBands {
    pub(super) fn load(
        root: &Path,
        release: &str,
        regions: &Manifest,
    ) -> anyhow::Result<Option<Self>> {
        let (path, data) = (root.join(MANIFEST), root.join(MAP));
        if !path.try_exists()? && !data.try_exists()? {
            return Ok(None);
        }
        let manifest: Manifest = serde_json::from_reader(File::open(&path)?)
            .with_context(|| format!("read {}", path.display()))?;
        ensure!(
            manifest.schema == 1
                && manifest.release == release
                && manifest.scope == "full-six-chromosome-catalogs"
                && regions
                    .files
                    .iter()
                    .all(|(name, entry)| manifest.files.get(name) == Some(entry)),
            "website cytology map manifest does not match the {release} CytoSearch catalog"
        );
        let entry = manifest
            .files
            .get(MAP)
            .context("missing website cytology map manifest entry")?;
        let index = Self::parse(&String::from_utf8(read_member(
            root, MAP, entry, MAX_BYTES,
        )?)?)?;
        ensure!(
            ARMS.iter()
                .all(|&arm| index.0.keys().any(|k| band_arm(k.0) == arm)),
            "incomplete website cytology map"
        );
        Ok(Some(index))
    }

    fn parse(text: &str) -> anyhow::Result<Self> {
        let mut bands = BTreeMap::<BandKey, (i64, i64)>::new();
        for line in text
            .lines()
            .filter(|line| line.as_bytes().first().is_some_and(u8::is_ascii_digit))
        {
            let mut data = line.split_ascii_whitespace();
            let label = data.next().context("missing website cytology band name")?;
            let (division, Some(letter), Some(band)) = name_parts(label)
                .with_context(|| format!("invalid website cytology band {label}"))?
            else {
                anyhow::bail!("invalid polytene band in website cytology map: {label}");
            };
            ensure!(
                (1..=102).contains(&division)
                    && (b'A'..=b'F').contains(&letter)
                    && (1..=99).contains(&band),
                "invalid website cytology band: {label}"
            );
            let start: i64 = data.next().context("missing band start")?.parse()?;
            let end: i64 = data.next().context("missing band end")?.parse()?;
            let key = (division, letter, band);
            ensure!(
                start > 0
                    && end >= start
                    && bands
                        .last_key_value()
                        .is_none_or(|(previous, &(left, right))| {
                            *previous < key
                                && (band_arm(previous.0) != band_arm(division)
                                    || (left <= start && right <= end))
                        }),
                "unordered website cytology band: {label}"
            );
            bands.insert(key, (start, end));
        }
        Ok(Self(bands))
    }

    pub fn lookup(&self, label: &str) -> Option<BandWindow> {
        let (division, letter, band) = name_parts(label)?;
        let first = (division, letter.unwrap_or(b'A'), band.unwrap_or(1));
        let last = (division, letter.unwrap_or(b'F'), band.unwrap_or(99));
        let mut spans = self.0.range(first..=last);
        let (&first, &(start, first_end)) = spans.next()?;
        let (last, end) = spans
            .next_back()
            .map_or((first, first_end), |(&key, &(_, end))| (key, end));
        let level = match (letter, band) {
            (None, _) => "division",
            (Some(_), None) => "subdivision",
            (_, Some(_)) => "band",
        };
        Some(BandWindow {
            arm: band_arm(division),
            start,
            end,
            level,
            first,
            last,
        })
    }
}

fn name_parts(name: &str) -> Option<(u16, Option<u8>, Option<u16>)> {
    let digits = name.bytes().take_while(u8::is_ascii_digit).count();
    let division = name[..digits].parse().ok()?;
    let rest = &name[digits..];
    let Some(letter) = rest.as_bytes().first().copied() else {
        return Some((division, None, None));
    };
    if !letter.is_ascii_uppercase() {
        return None;
    }
    let band = match &rest[1..] {
        "" => None,
        value => Some(value.parse().ok()?),
    };
    Some((division, Some(letter), band))
}

fn band_arm(division: u16) -> &'static str {
    match division {
        1..=20 => "X",
        21..=40 => "2L",
        41..=60 => "2R",
        61..=80 => "3L",
        81..=100 => "3R",
        _ => "4",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_only_present_website_bands_and_keeps_inclusive_endpoints() {
        let lookup = NativeBands::parse(concat!(
            "h9\t1\t30\n",
            "21A1\t7525\t10000\n",
            "21A3\t10001\t22221\n",
            "21B1\t22222\t25000\n",
            "21B2\t22222\t25000\n",
            "102F1\t897803\t940405\n",
            "102F8\t1063366\t1271759\n",
        ))
        .unwrap();
        let subdivision = lookup.lookup("21A").unwrap();
        assert_eq!(
            (
                subdivision.arm,
                subdivision.start,
                subdivision.end,
                subdivision.level
            ),
            ("2L", 7525, 22221, "subdivision")
        );
        let first = lookup.lookup("21A1").unwrap();
        assert!(first.precedes(subdivision));
        assert!(!subdivision.precedes(first));
        assert!(!lookup.lookup("21A3").unwrap().precedes(subdivision));
        assert_eq!(lookup.lookup("21").unwrap().end, 25000);
        assert_eq!(lookup.lookup("21A3").unwrap().start, 10001);
        assert!(lookup.lookup("21A2").is_none());
        let (before, after) = (
            lookup.lookup("21B1").unwrap(),
            lookup.lookup("21B2").unwrap(),
        );
        assert!(before.precedes(after));
        assert!(!after.precedes(before));
        assert_eq!(lookup.lookup("102F").unwrap().end, 1271759);
        assert!(lookup.lookup("103").is_none());
    }
}
