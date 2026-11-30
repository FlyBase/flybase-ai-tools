//! Release-matched modENCODE profiles on the release's eight-level scale.
use anyhow::{Result, ensure};
use serde::Deserialize;
use std::{collections::BTreeMap, fs::File, io::BufReader, path::Path};

#[derive(Deserialize)]
pub(crate) struct ExpressionBins {
    release: String,
    datasets: BTreeMap<String, BinDataset>,
}

#[derive(Deserialize)]
pub(crate) struct BinDataset {
    pub samples: Vec<String>,
    #[serde(default)]
    pub groups: BTreeMap<String, [usize; 2]>,
    pub(crate) profiles: BTreeMap<String, Vec<u8>>,
}

impl ExpressionBins {
    pub(crate) fn load(path: &Path, release: &str) -> Result<Self> {
        let file = File::open(path)?;
        ensure!(
            file.metadata()?.len() <= 64 * 1024 * 1024,
            "oversized expression bins index"
        );
        let index: Self = serde_json::from_reader(BufReader::new(file))?;
        ensure!(
            index.release == release && index.datasets.len() == 4,
            "incorrect release or incomplete expression bins index"
        );
        for (name, width) in [
            ("modENCODE_development", 30),
            ("modENCODE_tissues", 29),
            ("modENCODE_treatments", 25),
            ("modENCODE_cell_lines", 24),
        ] {
            let ds = index
                .datasets
                .get(name)
                .ok_or_else(|| anyhow::anyhow!("missing expression bins for {name}"))?;
            ensure!(
                ds.samples.len() == width
                    && ds.samples.iter().all(|s| !s.is_empty())
                    && ds
                        .groups
                        .iter()
                        .all(|(label, &[first, last])| !label.is_empty()
                            && first >= 1
                            && first <= last
                            && last <= width)
                    && !ds.profiles.is_empty()
                    && ds.profiles.iter().all(|(id, bins)| id
                        .strip_prefix("FBgn")
                        .is_some_and(|s| s.len() == 7 && s.bytes().all(|b| b.is_ascii_digit()))
                        && bins.len() == width
                        && bins.iter().all(|v| (1..=8).contains(v))),
                "invalid expression bins for {name}"
            );
        }
        Ok(index)
    }
    pub(crate) fn dataset(&self, name: &str) -> Option<&BinDataset> {
        self.datasets.get(name)
    }
}

impl BinDataset {
    pub(crate) fn count(&self) -> usize {
        self.profiles.len()
    }
    pub(crate) fn rank(
        &self,
        id: &str,
        minimum: f64,
        limit: usize,
        samples: &[usize],
    ) -> Option<Vec<(String, f64)>> {
        let query = self.profiles.get(id)?;
        let mut scores: Vec<_> = self
            .profiles
            .iter()
            .filter(|(gene, _)| gene.as_str() != id)
            .map(|(gene, bins)| {
                (
                    gene,
                    pearson_values(samples.iter().map(|&index| (query[index], bins[index]))),
                )
            })
            .filter(|(_, r)| *r >= minimum)
            .collect();
        scores.sort_unstable_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(b.0)));
        Some(
            scores
                .into_iter()
                .take(limit)
                .map(|(gene, r)| (gene.clone(), r))
                .collect(),
        )
    }
}

// Integer sums preserve exact ties before converting the normalized coefficient to f64.
#[cfg(test)]
fn pearson(a: &[u8], b: &[u8]) -> f64 {
    pearson_values(a.iter().copied().zip(b.iter().copied()))
}

fn pearson_values(values: impl ExactSizeIterator<Item = (u8, u8)>) -> f64 {
    let n = values.len() as i32;
    let (mut x, mut y, mut xx, mut yy, mut xy) = (0, 0, 0, 0, 0);
    for (u, v) in values {
        let (u, v) = (i32::from(u), i32::from(v));
        x += u;
        y += v;
        xx += u * u;
        yy += v * v;
        xy += u * v;
    }

    let denominator = f64::from(n * xx - x * x) * f64::from(n * yy - y * y);
    let covariance = f64::from(n * xy - x * y);
    if denominator == 0.0 {
        return 0.0;
    }
    // An exact integer root yields a rational coefficient. Divide once so inclusive
    // decimal cutoffs agree with their nearest representable f64.
    let root = denominator.sqrt();
    if root == root.trunc() {
        covariance / root
    } else {
        (covariance * covariance / denominator)
            .sqrt()
            .copysign(covariance)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // Two cell-line profiles tie for Notch although their variances differ.
    #[test]
    fn exact_ties_and_inclusive_cutoffs() {
        let query = &[
            4, 4, 2, 4, 2, 4, 3, 4, 4, 4, 4, 2, 3, 3, 3, 4, 1, 4, 3, 3, 1, 4, 4, 3,
        ];
        assert_eq!(
            pearson(
                query,
                &[
                    4, 5, 4, 4, 3, 4, 4, 4, 4, 4, 4, 3, 4, 3, 5, 4, 4, 4, 4, 3, 3, 5, 4, 3
                ]
            ),
            pearson(
                query,
                &[
                    4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 3, 3, 4, 4, 4, 3, 4, 4, 4, 4, 4, 5, 4
                ]
            )
        );
        assert_eq!(
            pearson(
                &[
                    5, 4, 6, 7, 6, 6, 5, 5, 5, 5, 5, 6, 6, 6, 5, 6, 5, 6, 6, 6, 6, 6, 6, 5, 6
                ],
                &[
                    3, 2, 4, 4, 4, 4, 3, 4, 3, 3, 3, 4, 4, 4, 3, 4, 2, 4, 4, 4, 4, 4, 4, 4, 4
                ]
            ),
            0.8
        );
        assert_eq!(
            pearson(
                &[
                    6, 5, 5, 5, 4, 4, 4, 3, 3, 3, 2, 2, 3, 3, 3, 3, 3, 4, 4, 4, 4, 4, 3, 3, 3, 3,
                    3, 4, 5, 5
                ],
                &[
                    6, 4, 5, 5, 5, 4, 4, 3, 3, 3, 2, 3, 3, 3, 3, 3, 3, 4, 4, 4, 4, 4, 3, 2, 3, 3,
                    3, 4, 5, 5
                ]
            ),
            0.925
        );
    }
    #[test]
    fn rank_uses_bins_excludes_seed_and_orders_ties() {
        let ds = BinDataset {
            samples: vec![],
            groups: BTreeMap::new(),
            profiles: BTreeMap::from_iter(
                [
                    ("seed", vec![1, 2, 3]),
                    ("b", vec![2, 4, 6]),
                    ("a", vec![2, 4, 6]),
                    ("flat", vec![1, 1, 1]),
                    ("rev", vec![3, 2, 1]),
                ]
                .map(|(id, bins)| (id.to_owned(), bins)),
            ),
        };
        assert_eq!(
            ds.rank("seed", 0.0, 3, &[0, 1, 2]).unwrap(),
            vec![("a".into(), 1.0), ("b".into(), 1.0), ("flat".into(), 0.0)]
        );
        assert_eq!(ds.rank("flat", 0.1, 10, &[0, 1, 2]).unwrap().len(), 0);
        assert_eq!(pearson(&[1, 2, 3], &[3, 2, 1]), -1.0);
        assert!(ds.rank("absent", -1.0, 5, &[0, 1, 2]).is_none());
    }
}
