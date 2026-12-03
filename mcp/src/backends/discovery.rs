//! In-process capability discovery index: weighted BM25F + local ONNX embeddings (CLS pooling,
//! L2-normalized cosine similarity, relativeScoreFusion).
//!
//! Design boundaries:
//! - 100% local execution inside `flybase-mcp` (zero external embedding APIs, zero vector database
//!   containers, zero query text leaving FlyBase).
//! - Zero natural-language routing regexes, query rewrites, or exclusive phrase gates: retrieval
//!   stands strictly on curated catalog descriptions, BM25F, and vector similarity, returning up to
//!   5 concise capability cards for the calling client to inspect and invoke.
//! - Release-pinned and integrity-checked at startup via SHA-256 digests in `manifest.json`.

use anyhow::{Context, bail};
use ort::session::Session;
use ort::value::Tensor;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use tokenizers::Tokenizer;

const SCHEMA_VERSION: u32 = 1;
const MAX_TOKEN_LEN: usize = 512;
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
const MAX_CATALOG_BYTES: u64 = 64 * 1024 * 1024;
const MAX_TOKENIZER_BYTES: u64 = 32 * 1024 * 1024;
const MAX_ONNX_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_CARD_JSON_BYTES: usize = 16 * 1024;
const BM25_K1: f32 = 1.5;
const BM25_B: f32 = 0.75;
const BM25_FALLBACK_MIN_SCORE: f32 = 0.0;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CapabilityManifest {
    pub schema_version: u32,
    pub release: String,
    pub model: String,
    pub dim: usize,
    pub record_count: usize,
    pub alpha: f32,
    pub min_cosine_threshold: f32,
    pub catalog_sha256: String,
    #[serde(default)]
    pub vectors_sha256: Option<String>,
    #[serde(default)]
    pub onnx_sha256: Option<String>,
    #[serde(default)]
    pub tokenizer_sha256: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CapabilityCard {
    pub key: String,
    pub title: String,
    pub category: String,
    pub tool: String,
    pub selectors: serde_json::Value,
    pub input_scope: String,
    pub description: String,
    #[serde(default)]
    pub topics: Vec<String>,
    #[serde(default)]
    pub shape: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetrievalMode {
    Hybrid,
    Bm25Only,
    Bm25Fallback,
}

impl RetrievalMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hybrid => "hybrid",
            Self::Bm25Only => "bm25_only",
            Self::Bm25Fallback => "bm25_fallback",
        }
    }
}

#[derive(Debug, Clone)]
pub struct SearchHit {
    pub card: CapabilityCard,
    pub score: f32,
}

#[derive(Debug, Clone)]
pub struct SearchOutcome {
    pub status: &'static str,
    pub mode: RetrievalMode,
    pub matches: Vec<SearchHit>,
}

struct Bm25Index {
    doc_count: usize,
    avg_doc_len: f32,
    doc_lens: Vec<f32>,
    /// term -> (idf, postings of (doc_idx, weighted_tf))
    postings: HashMap<String, (f32, Vec<(usize, f32)>)>,
}

impl Bm25Index {
    fn build(cards: &[CapabilityCard]) -> Self {
        let doc_count = cards.len();
        let mut doc_lens = Vec::with_capacity(doc_count);
        let mut tf_maps: Vec<HashMap<String, f32>> = Vec::with_capacity(doc_count);
        let mut df: HashMap<String, usize> = HashMap::new();

        for card in cards {
            let mut tf: HashMap<String, f32> = HashMap::new();
            let mut add = |text: &str, weight: f32| {
                for tok in tokenize(text) {
                    *tf.entry(tok).or_insert(0.0) += weight;
                }
            };
            add(&card.title, 3.0);
            add(&card.key.replace('.', " "), 2.0);
            for topic in &card.topics {
                add(topic, 2.0);
            }
            add(&card.tool, 2.0);
            add(&card.description, 1.0);
            add(&card.input_scope, 1.0);
            add(&card.shape, 1.0);

            let len: f32 = tf.values().sum();
            doc_lens.push(len);
            for term in tf.keys() {
                *df.entry(term.clone()).or_insert(0) += 1;
            }
            tf_maps.push(tf);
        }

        let avg_doc_len = if doc_count == 0 {
            1.0
        } else {
            (doc_lens.iter().sum::<f32>() / doc_count as f32).max(1.0)
        };

        let mut postings: HashMap<String, (f32, Vec<(usize, f32)>)> =
            HashMap::with_capacity(df.len());
        let n = doc_count as f32;
        for (term, freq) in df {
            // Standard Okapi BM25 IDF (non-negative floor for ubiquitous terms).
            let df_f = freq as f32;
            let idf = ((n - df_f + 0.5) / (df_f + 0.5) + 1.0).ln().max(0.0);
            postings.insert(term, (idf, Vec::with_capacity(freq)));
        }
        for (doc_idx, tf) in tf_maps.into_iter().enumerate() {
            for (term, count) in tf {
                if let Some((_, list)) = postings.get_mut(&term) {
                    list.push((doc_idx, count));
                }
            }
        }

        Self {
            doc_count,
            avg_doc_len,
            doc_lens,
            postings,
        }
    }

    fn score_all(&self, query: &str) -> Vec<f32> {
        let mut scores = vec![0.0f32; self.doc_count];
        for tok in tokenize(query) {
            if let Some((idf, list)) = self.postings.get(&tok) {
                for &(doc_idx, tf) in list {
                    let dl = self.doc_lens[doc_idx];
                    let denom = tf + BM25_K1 * (1.0 - BM25_B + BM25_B * dl / self.avg_doc_len);
                    if denom > 0.0 {
                        scores[doc_idx] += idf * (tf * (BM25_K1 + 1.0) / denom);
                    }
                }
            }
        }
        scores
    }
}

struct OnnxEmbedder {
    dim: usize,
    tokenizer: Tokenizer,
    session: Mutex<Session>,
}

impl OnnxEmbedder {
    fn load(
        onnx_path: &Path,
        tokenizer_bytes: &[u8],
        dim: usize,
        ort_dylib: Option<&Path>,
    ) -> anyhow::Result<Self> {
        let env = init_ort_runtime(ort_dylib)?;
        let mut tokenizer = Tokenizer::from_bytes(tokenizer_bytes)
            .map_err(|e| anyhow::anyhow!("load tokenizer from verified bytes: {e}"))?;
        // Disable padding for single-query inference so fixed-length or left-padding
        // configs in tokenizer.json can never exceed MAX_TOKEN_LEN or shift [CLS] off index 0.
        tokenizer.with_padding(None);
        tokenizer
            .with_truncation(Some(tokenizers::TruncationParams {
                max_length: MAX_TOKEN_LEN,
                ..Default::default()
            }))
            .map_err(|e| anyhow::anyhow!("configure tokenizer truncation: {e}"))?;
        let mut builder = Session::builder(env)
            .map_err(|e| anyhow::anyhow!("create ONNX Runtime session builder: {e}"))?;
        builder = builder
            .with_intra_threads(2)
            .map_err(|e| anyhow::anyhow!("set ONNX Runtime intra threads: {e}"))?;
        builder = builder
            .with_memory_pattern(false)
            .map_err(|e| anyhow::anyhow!("disable ONNX Runtime memory pattern arena: {e}"))?;
        let session = builder
            .commit_from_file(onnx_path)
            .map_err(|e| anyhow::anyhow!("load ONNX model {}: {e}", onnx_path.display()))?;
        let embedder = Self {
            dim,
            tokenizer,
            session: Mutex::new(session),
        };
        // Validate input names, output shape, and embedding dimension at startup rather than
        // accepting a broken model and silently falling back to BM25 on every query.
        let _ = embedder
            .embed_query("flybase")
            .context("ONNX embedding startup self-check failed")?;
        Ok(embedder)
    }

    fn embed_query(&self, query: &str) -> anyhow::Result<Vec<f32>> {
        let enc = self
            .tokenizer
            .encode(query, true)
            .map_err(|e| anyhow::anyhow!("tokenize query: {e}"))?;
        let seq_len = enc.len();
        if seq_len == 0 || seq_len > MAX_TOKEN_LEN {
            bail!("unexpected token sequence length {seq_len} (expected 1..={MAX_TOKEN_LEN})");
        }
        let input_ids: Vec<i64> = enc.get_ids().iter().map(|&id| i64::from(id)).collect();
        let attention_mask: Vec<i64> = enc
            .get_attention_mask()
            .iter()
            .map(|&m| i64::from(m))
            .collect();
        let token_type_ids: Vec<i64> = enc.get_type_ids().iter().map(|&t| i64::from(t)).collect();

        let ids_tensor =
            Tensor::from_array(([1usize, seq_len], input_ids)).context("build input_ids tensor")?;
        let mask_tensor = Tensor::from_array(([1usize, seq_len], attention_mask))
            .context("build attention_mask tensor")?;
        let type_tensor = Tensor::from_array(([1usize, seq_len], token_type_ids))
            .context("build token_type_ids tensor")?;

        let mut session = self
            .session
            .lock()
            .map_err(|_| anyhow::anyhow!("ONNX session mutex poisoned"))?;
        let outputs = session
            .run(ort::inputs![
                "input_ids" => ids_tensor,
                "attention_mask" => mask_tensor,
                "token_type_ids" => type_tensor,
            ])
            .context("run ONNX inference")?;
        let output = if let Some(out) = outputs.get("last_hidden_state") {
            out
        } else if outputs.len() > 0 {
            &outputs[0]
        } else {
            bail!("ONNX model returned no output tensor");
        };
        let (shape, data) = output
            .try_extract_tensor::<f32>()
            .context("extract f32 output tensor")?;
        // Expect [1, seq_len, dim] and extract CLS token at index [0, 0, ..dim].
        let dims: &[i64] = shape;
        let expected_dim = i64::try_from(self.dim).context("embedding dim overflow")?;
        if dims.len() != 3
            || dims[0] != 1
            || dims[1] < 1
            || dims[2] != expected_dim
            || data.len() < self.dim
        {
            bail!(
                "unexpected ONNX output shape {dims:?}; expected [1, seq_len >= 1, {}]",
                self.dim
            );
        }
        let mut cls = data[..self.dim].to_vec();
        normalize_l2(&mut cls)?;
        Ok(cls)
    }
}

fn init_ort_runtime(
    ort_dylib: Option<&Path>,
) -> anyhow::Result<&'static ort::environment::Environment> {
    static INIT: OnceLock<Result<ort::environment::Environment, String>> = OnceLock::new();
    let res = INIT.get_or_init(|| {
        let explicit = ort_dylib.map(|p| p.to_path_buf()).or_else(|| {
            std::env::var_os("ORT_DYLIB_PATH")
                .filter(|v| !v.is_empty())
                .map(std::path::PathBuf::from)
        });
        let builder = if let Some(path) = explicit {
            ort::init_from(&path)
                .map_err(|e| format!("load ONNX Runtime library {}: {e}", path.display()))?
        } else {
            let candidates = ["libonnxruntime.so", "libonnxruntime.so.1.21"];
            let mut last_err = String::new();
            let mut found = None;
            for name in candidates {
                match ort::init_from(name) {
                    Ok(b) => {
                        found = Some(b);
                        break;
                    }
                    Err(e) => {
                        last_err = format!("load ONNX Runtime library {name}: {e}");
                    }
                }
            }
            match found {
                Some(b) => b,
                None => return Err(last_err),
            }
        };
        builder
            .with_telemetry(false)
            .build()
            .map_err(|e| format!("initialize ONNX Runtime environment: {e}"))
    });
    match res {
        Ok(env) => Ok(env),
        Err(msg) => bail!("{msg}"),
    }
}

pub struct DiscoveryIndex {
    manifest: CapabilityManifest,
    cards: Vec<CapabilityCard>,
    categories: Vec<String>,
    bm25: Bm25Index,
    /// Flattened row-major L2-normalized document vectors: `cards.len() * manifest.dim`.
    vectors: Option<Vec<f32>>,
    embedder: Option<OnnxEmbedder>,
}

impl DiscoveryIndex {
    /// Load and verify a sealed release capability index directory.
    /// Verifies schema version, release match, SHA-256 digests, unique keys, registered tool
    /// coverage, and prohibition of self-recommendations (`tool == "find_capabilities"`).
    pub fn load(
        dir: &Path,
        expected_release: &str,
        registered_tools: &HashSet<String>,
        ort_dylib: Option<&Path>,
    ) -> anyhow::Result<Self> {
        let manifest_path = dir.join("manifest.json");
        let manifest_bytes = read_bounded_file(&manifest_path, MAX_MANIFEST_BYTES)?;
        let manifest: CapabilityManifest = serde_json::from_slice(&manifest_bytes)
            .with_context(|| format!("parse {}", manifest_path.display()))?;

        if manifest.schema_version != SCHEMA_VERSION {
            bail!(
                "unsupported capability manifest schema_version {} (expected {SCHEMA_VERSION})",
                manifest.schema_version
            );
        }
        if manifest.release != expected_release {
            bail!(
                "capability index release {:?} does not match FLYBASE_RELEASE {:?}",
                manifest.release,
                expected_release
            );
        }
        if !manifest.alpha.is_finite() || !(0.0..=1.0).contains(&manifest.alpha) {
            bail!("invalid capability manifest alpha {}", manifest.alpha);
        }
        if !manifest.min_cosine_threshold.is_finite()
            || !(-1.0..=1.0).contains(&manifest.min_cosine_threshold)
        {
            bail!(
                "invalid capability manifest min_cosine_threshold {} (expected -1.0..=1.0)",
                manifest.min_cosine_threshold
            );
        }
        if manifest.record_count == 0 {
            bail!("capability manifest record_count must be > 0");
        }

        let catalog_path = dir.join("catalog.json");
        let catalog_bytes = read_and_verify_sha256_bounded(
            &catalog_path,
            &manifest.catalog_sha256,
            MAX_CATALOG_BYTES,
        )?;
        let mut cards: Vec<CapabilityCard> = serde_json::from_slice(&catalog_bytes)
            .with_context(|| format!("parse {}", catalog_path.display()))?;
        if cards.len() != manifest.record_count {
            bail!(
                "catalog record count {} does not match manifest record_count {}",
                cards.len(),
                manifest.record_count
            );
        }

        let mut seen_keys = HashSet::with_capacity(cards.len());
        let mut covered_tools = HashSet::new();
        let mut category_set = BTreeSet::new();
        for card in &mut cards {
            card.key = card.key.trim().to_string();
            card.title = card.title.trim().to_string();
            card.category = card.category.trim().to_string();
            card.tool = card.tool.trim().to_string();
            card.description = card.description.trim().to_string();
            card.input_scope = card.input_scope.trim().to_string();
            if card.key.is_empty() {
                bail!("capability card has empty key");
            }
            if card.title.is_empty() || card.description.is_empty() {
                bail!(
                    "capability card {:?} has empty title or description",
                    card.key
                );
            }
            if !card.selectors.is_object() {
                bail!(
                    "capability card {:?} selectors must be a JSON object",
                    card.key
                );
            }
            if !seen_keys.insert(card.key.clone()) {
                bail!("duplicate capability key {:?}", card.key);
            }
            if card.tool == "find_capabilities" {
                bail!(
                    "capability card {:?} must not recommend find_capabilities",
                    card.key
                );
            }
            if !registered_tools.contains(&card.tool) {
                bail!(
                    "capability card {:?} references unregistered tool {:?}",
                    card.key,
                    card.tool
                );
            }
            let card_bytes = serde_json::to_vec(card)
                .with_context(|| format!("measure capability card {:?}", card.key))?
                .len();
            if card_bytes > MAX_CARD_JSON_BYTES {
                bail!(
                    "capability card {:?} serialized size {card_bytes} exceeds limit {MAX_CARD_JSON_BYTES}",
                    card.key
                );
            }
            covered_tools.insert(card.tool.clone());
            if !card.category.is_empty() {
                category_set.insert(card.category.clone());
            }
        }
        let missing_tools: Vec<&str> = registered_tools
            .iter()
            .map(String::as_str)
            .filter(|t| {
                !matches!(*t, "find_capabilities" | "get_help") && !covered_tools.contains(*t)
            })
            .collect();
        if !missing_tools.is_empty() {
            let mut sorted = missing_tools;
            sorted.sort_unstable();
            bail!(
                "capability catalog missing coverage for registered tool(s): {}",
                sorted.join(", ")
            );
        }

        let bm25 = Bm25Index::build(&cards);
        let categories: Vec<String> = category_set.into_iter().collect();

        // Load precomputed document vectors + local ONNX model if configured in manifest.
        let (vectors, embedder) = match (
            manifest.vectors_sha256.as_deref().filter(|s| !s.is_empty()),
            manifest.onnx_sha256.as_deref().filter(|s| !s.is_empty()),
            manifest
                .tokenizer_sha256
                .as_deref()
                .filter(|s| !s.is_empty()),
        ) {
            (Some(vec_sha), Some(onnx_sha), Some(tok_sha)) => {
                if manifest.dim == 0 {
                    bail!("capability manifest dim must be > 0 when vectors are present");
                }
                let expected_vec_bytes = expected_vector_bytes(cards.len(), manifest.dim)?;
                let vec_path = dir.join("vectors.f32");
                let vec_meta = fs::metadata(&vec_path)
                    .with_context(|| format!("stat {}", vec_path.display()))?;
                if vec_meta.len() != expected_vec_bytes as u64 {
                    bail!(
                        "vectors.f32 has {} bytes; expected {} ({} x {} f32)",
                        vec_meta.len(),
                        expected_vec_bytes,
                        cards.len(),
                        manifest.dim
                    );
                }
                let vec_bytes =
                    read_and_verify_sha256_bounded(&vec_path, vec_sha, expected_vec_bytes as u64)?;
                let vectors = decode_and_normalize_vectors(&vec_bytes, cards.len(), manifest.dim)?;

                let onnx_path = dir.join("model").join("model_optimized.onnx");
                verify_file_sha256_streaming(&onnx_path, onnx_sha, MAX_ONNX_BYTES)?;
                let tok_path = dir.join("model").join("tokenizer.json");
                let tok_bytes =
                    read_and_verify_sha256_bounded(&tok_path, tok_sha, MAX_TOKENIZER_BYTES)?;

                let embedder = OnnxEmbedder::load(&onnx_path, &tok_bytes, manifest.dim, ort_dylib)?;
                (Some(vectors), Some(embedder))
            }
            (None, None, None) => (None, None),
            _ => bail!(
                "capability manifest must set all three of vectors_sha256, onnx_sha256, and tokenizer_sha256 (or none for lexical-only mode)"
            ),
        };

        Ok(Self {
            manifest,
            cards,
            categories,
            bm25,
            vectors,
            embedder,
        })
    }

    pub fn health_status(&self) -> &'static str {
        if self.embedder.is_some() && self.vectors.is_some() {
            "ok"
        } else {
            "bm25_only"
        }
    }

    pub fn categories(&self) -> &[String] {
        &self.categories
    }

    pub fn record_count(&self) -> usize {
        self.cards.len()
    }

    pub fn model_name(&self) -> &str {
        &self.manifest.model
    }

    /// Run regex-free hybrid (or BM25 fallback) search over the loaded catalog.
    pub fn search(&self, query: &str, category: Option<&str>, limit: usize) -> SearchOutcome {
        let limit = limit.clamp(1, 5);
        let bm25_scores = self.bm25.score_all(query);

        let (query_vec, mode) = match (&self.embedder, &self.vectors) {
            (Some(emb), Some(_)) => match emb.embed_query(query) {
                Ok(v) => (Some(v), RetrievalMode::Hybrid),
                Err(error) => {
                    tracing::error!(%error, "capability query embedding failed; falling back to BM25");
                    crate::telemetry::capture_backend_error(
                        "find_capabilities",
                        "discovery",
                        "backend_unavailable",
                        "capability embedding inference error",
                        None,
                        None,
                    );
                    (None, RetrievalMode::Bm25Fallback)
                }
            },
            _ => (None, RetrievalMode::Bm25Only),
        };

        self.rank_with_scores(&bm25_scores, query_vec.as_deref(), mode, category, limit)
    }

    fn rank_with_scores(
        &self,
        bm25_scores: &[f32],
        query_vec: Option<&[f32]>,
        mode: RetrievalMode,
        category: Option<&str>,
        limit: usize,
    ) -> SearchOutcome {
        let eligible: Vec<usize> = self
            .cards
            .iter()
            .enumerate()
            .filter(|(_, c)| match category {
                Some(cat) => c.category.eq_ignore_ascii_case(cat),
                None => true,
            })
            .map(|(i, _)| i)
            .collect();

        if eligible.is_empty() {
            return SearchOutcome {
                status: "no_match",
                mode,
                matches: Vec::new(),
            };
        }

        let cos_scores: Option<Vec<f32>> = match (query_vec, &self.vectors) {
            (Some(qv), Some(doc_vecs)) => {
                let dim = self.manifest.dim;
                let mut scores = vec![0.0f32; self.cards.len()];
                for &idx in &eligible {
                    let row = &doc_vecs[idx * dim..(idx + 1) * dim];
                    let mut dot = 0.0f32;
                    for (a, b) in qv.iter().zip(row.iter()) {
                        dot += a * b;
                    }
                    scores[idx] = dot;
                }
                Some(scores)
            }
            _ => None,
        };

        // Abstention check (zero regexes): purely score-based.
        let max_bm25 = eligible
            .iter()
            .map(|&i| bm25_scores[i])
            .fold(0.0f32, f32::max);
        if let Some(ref cos) = cos_scores {
            let max_cos = eligible
                .iter()
                .map(|&i| cos[i])
                .fold(f32::NEG_INFINITY, f32::max);
            if max_cos < self.manifest.min_cosine_threshold
                || (self.manifest.alpha == 0.0 && max_bm25 <= BM25_FALLBACK_MIN_SCORE)
            {
                return SearchOutcome {
                    status: "no_match",
                    mode,
                    matches: Vec::new(),
                };
            }
        } else if max_bm25 <= BM25_FALLBACK_MIN_SCORE {
            return SearchOutcome {
                status: "no_match",
                mode,
                matches: Vec::new(),
            };
        }

        // relativeScoreFusion over eligible cards.
        let (b_min, b_max) = min_max_over(&eligible, bm25_scores);
        let scored: Vec<(usize, f32)> = if let Some(ref cos) = cos_scores {
            let (c_min, c_max) = min_max_over(&eligible, cos);
            let alpha = self.manifest.alpha;
            eligible
                .iter()
                .filter(|&&i| alpha > 0.0 || bm25_scores[i] > BM25_FALLBACK_MIN_SCORE)
                .map(|&i| {
                    let b_norm = if b_max > b_min {
                        (bm25_scores[i] - b_min) / (b_max - b_min)
                    } else {
                        0.0
                    };
                    let c_norm = if c_max > c_min {
                        (cos[i] - c_min) / (c_max - c_min)
                    } else {
                        0.0
                    };
                    (i, alpha * c_norm + (1.0 - alpha) * b_norm)
                })
                .collect()
        } else {
            eligible
                .iter()
                .filter(|&&i| bm25_scores[i] > 0.0)
                .map(|&i| (i, bm25_scores[i]))
                .collect()
        };

        let mut ranked = scored;
        ranked.sort_by(|a, b| {
            b.1.total_cmp(&a.1)
                .then_with(|| self.cards[a.0].key.cmp(&self.cards[b.0].key))
        });
        // Diversify top-k: cap at most 2 cards per tool when other matching tools exist,
        // then backfill if needed so `limit` is still honored.
        let mut selected: Vec<(usize, f32)> = Vec::with_capacity(limit);
        let mut overflow: Vec<(usize, f32)> = Vec::new();
        let mut per_tool: HashMap<&str, usize> = HashMap::new();
        for (i, score) in ranked {
            let cnt = per_tool.entry(self.cards[i].tool.as_str()).or_insert(0);
            if *cnt < 2 && selected.len() < limit {
                *cnt += 1;
                selected.push((i, score));
            } else {
                overflow.push((i, score));
            }
        }
        for item in overflow {
            if selected.len() >= limit {
                break;
            }
            selected.push(item);
        }

        let matches = selected
            .into_iter()
            .map(|(i, score)| SearchHit {
                card: self.cards[i].clone(),
                score,
            })
            .collect();

        SearchOutcome {
            status: "matched",
            mode,
            matches,
        }
    }
}

fn min_max_over(indices: &[usize], values: &[f32]) -> (f32, f32) {
    let mut min_v = f32::INFINITY;
    let mut max_v = f32::NEG_INFINITY;
    for &i in indices {
        let v = values[i];
        if v < min_v {
            min_v = v;
        }
        if v > max_v {
            max_v = v;
        }
    }
    (min_v, max_v)
}

fn tokenize(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            cur.push(ch.to_ascii_lowercase());
        } else if !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn normalize_l2(v: &mut [f32]) -> anyhow::Result<()> {
    let mut sum_sq = 0.0f64;
    for &x in v.iter() {
        if !x.is_finite() {
            bail!("non-finite float in embedding vector");
        }
        sum_sq += f64::from(x) * f64::from(x);
    }
    let norm = sum_sq.sqrt();
    if !norm.is_finite() || norm == 0.0 {
        bail!("zero-norm embedding vector");
    }
    for x in v.iter_mut() {
        let normalized = (f64::from(*x) / norm) as f32;
        if !normalized.is_finite() {
            bail!("non-finite normalized embedding component");
        }
        *x = normalized;
    }
    Ok(())
}

fn expected_vector_bytes(record_count: usize, dim: usize) -> anyhow::Result<usize> {
    record_count
        .checked_mul(dim)
        .and_then(|floats| floats.checked_mul(4))
        .context("vector byte length overflow")
}

fn decode_and_normalize_vectors(
    bytes: &[u8],
    record_count: usize,
    dim: usize,
) -> anyhow::Result<Vec<f32>> {
    let expected_floats = record_count
        .checked_mul(dim)
        .context("vector size overflow")?;
    let expected_bytes = expected_vector_bytes(record_count, dim)?;
    if bytes.len() != expected_bytes {
        bail!(
            "vectors.f32 has {} bytes; expected {} ({record_count} x {dim} f32)",
            bytes.len(),
            expected_bytes
        );
    }
    let mut out = Vec::with_capacity(expected_floats);
    for chunk in bytes.as_chunks::<4>().0 {
        out.push(f32::from_le_bytes(*chunk));
    }
    for row in out.chunks_exact_mut(dim) {
        normalize_l2(row)?;
    }
    Ok(out)
}

fn read_bounded_file(path: &Path, max_bytes: u64) -> anyhow::Result<Vec<u8>> {
    let meta = fs::metadata(path).with_context(|| format!("stat {}", path.display()))?;
    if meta.len() > max_bytes {
        bail!(
            "{} is {} bytes, exceeding maximum allowed {max_bytes} bytes",
            path.display(),
            meta.len()
        );
    }
    let file = fs::File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut out = Vec::with_capacity(meta.len() as usize);
    let mut limited = file.take(max_bytes.saturating_add(1));
    limited
        .read_to_end(&mut out)
        .with_context(|| format!("read {}", path.display()))?;
    if out.len() as u64 > max_bytes {
        bail!(
            "{} grew past maximum allowed {max_bytes} bytes while reading",
            path.display()
        );
    }
    Ok(out)
}

fn read_and_verify_sha256_bounded(
    path: &Path,
    expected_hex: &str,
    max_bytes: u64,
) -> anyhow::Result<Vec<u8>> {
    let bytes = read_bounded_file(path, max_bytes)?;
    let actual = format!("{:x}", Sha256::digest(&bytes));
    if !actual.eq_ignore_ascii_case(expected_hex.trim()) {
        bail!(
            "SHA-256 mismatch for {}: expected {}, got {}",
            path.display(),
            expected_hex.trim(),
            actual
        );
    }
    Ok(bytes)
}

fn verify_file_sha256_streaming(
    path: &Path,
    expected_hex: &str,
    max_bytes: u64,
) -> anyhow::Result<()> {
    let meta = fs::metadata(path).with_context(|| format!("stat {}", path.display()))?;
    if meta.len() > max_bytes {
        bail!(
            "{} is {} bytes, exceeding maximum allowed {max_bytes} bytes",
            path.display(),
            meta.len()
        );
    }
    let mut file = fs::File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total: u64 = 0;
    loop {
        let n = file
            .read(&mut buf)
            .with_context(|| format!("read {}", path.display()))?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        if total > max_bytes {
            bail!(
                "{} grew past maximum allowed {max_bytes} bytes while verifying",
                path.display()
            );
        }
        hasher.update(&buf[..n]);
    }
    let actual = format!("{:x}", hasher.finalize());
    if !actual.eq_ignore_ascii_case(expected_hex.trim()) {
        bail!(
            "SHA-256 mismatch for {}: expected {}, got {}",
            path.display(),
            expected_hex.trim(),
            actual
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn write_fixture_dir(
        cards: &[CapabilityCard],
        release: &str,
        override_catalog_sha: Option<&str>,
    ) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "flybase-mcp-discovery-test-{}-{}",
            std::process::id(),
            rand::random::<u64>()
        ));
        fs::create_dir_all(&dir).unwrap();
        let cat_bytes = serde_json::to_vec_pretty(cards).unwrap();
        let cat_sha = format!("{:x}", Sha256::digest(&cat_bytes));
        fs::write(dir.join("catalog.json"), &cat_bytes).unwrap();
        let manifest = CapabilityManifest {
            schema_version: 1,
            release: release.into(),
            model: "bm25-fixture".into(),
            dim: 0,
            record_count: cards.len(),
            alpha: 0.60,
            min_cosine_threshold: 0.56,
            catalog_sha256: override_catalog_sha.unwrap_or(&cat_sha).into(),
            vectors_sha256: None,
            onnx_sha256: None,
            tokenizer_sha256: None,
        };
        fs::write(
            dir.join("manifest.json"),
            serde_json::to_vec_pretty(&manifest).unwrap(),
        )
        .unwrap();
        dir
    }

    fn sample_cards() -> Vec<CapabilityCard> {
        vec![
            CapabilityCard {
                key: "file.gene_functional_complementation".into(),
                title: "Find curated human functional complementation rescue evidence".into(),
                category: "Reports and exports".into(),
                tool: "batch_download".into(),
                selectors: json!({"mode": "precomputed_files", "files": ["gene_functional_complementation"]}),
                input_scope: "gene (FBgn)".into(),
                description: "Retrieve cross-species rescue pairs linking a Drosophila gene to a complementing human ortholog and supporting FBrf publication.".into(),
                topics: vec!["complementation".into(), "cross-species rescue".into()],
                shape: "precomputed table".into(),
            },
            CapabilityCard {
                key: "tool.get_orthologs".into(),
                title: "Look up predicted orthologs and DIOPT scores".into(),
                category: "Gene relationships".into(),
                tool: "get_orthologs".into(),
                selectors: json!({}),
                input_scope: "gene (FBgn)".into(),
                description: "Return predicted human or fly orthologs ranked by DIOPT algorithm support.".into(),
                topics: vec!["orthology".into(), "DIOPT".into()],
                shape: "ortholog list".into(),
            },
        ]
    }

    #[test]
    fn loads_verified_index_and_ranks_matches_without_regexes() {
        let cards = sample_cards();
        let dir = write_fixture_dir(&cards, "FB_TEST", None);
        let tools: HashSet<String> = [
            "batch_download",
            "get_orthologs",
            "find_capabilities",
            "get_help",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let idx = DiscoveryIndex::load(&dir, "FB_TEST", &tools, None).unwrap();
        assert_eq!(idx.health_status(), "bm25_only");
        assert_eq!(idx.record_count(), 2);

        let res = idx.search(
            "which human gene rescues a fly mutant cross-species",
            None,
            5,
        );
        assert_eq!(res.status, "matched");
        assert_eq!(res.mode, RetrievalMode::Bm25Only);
        assert_eq!(
            res.matches[0].card.key,
            "file.gene_functional_complementation"
        );

        let filtered = idx.search("orthologs", Some("Gene relationships"), 5);
        assert_eq!(filtered.matches.len(), 1);
        assert_eq!(filtered.matches[0].card.tool, "get_orthologs");

        let off_topic = idx.search("weather forecast bloomington indiana", None, 5);
        assert_eq!(off_topic.status, "no_match");
        assert!(off_topic.matches.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_checksum_release_unregistered_and_self_recommendation() {
        let cards = sample_cards();
        let tools: HashSet<String> = [
            "batch_download",
            "get_orthologs",
            "find_capabilities",
            "get_help",
        ]
        .into_iter()
        .map(String::from)
        .collect();

        // Wrong checksum
        let bad_sha = write_fixture_dir(&cards, "FB_TEST", Some("deadbeef"));
        assert!(DiscoveryIndex::load(&bad_sha, "FB_TEST", &tools, None).is_err());
        let _ = fs::remove_dir_all(&bad_sha);

        // Release mismatch
        let wrong_rel = write_fixture_dir(&cards, "FB_OTHER", None);
        assert!(DiscoveryIndex::load(&wrong_rel, "FB_TEST", &tools, None).is_err());
        let _ = fs::remove_dir_all(&wrong_rel);

        // Missing tool coverage
        let extra_tools: HashSet<String> = ["batch_download", "get_orthologs", "resolve"]
            .into_iter()
            .map(String::from)
            .collect();
        let missing_cov = write_fixture_dir(&cards, "FB_TEST", None);
        let err = DiscoveryIndex::load(&missing_cov, "FB_TEST", &extra_tools, None)
            .err()
            .expect("must fail on missing tool coverage");
        assert!(err.to_string().contains("resolve"), "{err}");
        let _ = fs::remove_dir_all(&missing_cov);

        // Self-recommendation prohibited
        let mut self_cards = sample_cards();
        self_cards[0].tool = "find_capabilities".into();
        let self_dir = write_fixture_dir(&self_cards, "FB_TEST", None);
        let tools_with_self: HashSet<String> =
            ["find_capabilities", "get_orthologs", "batch_download"]
                .into_iter()
                .map(String::from)
                .collect();
        let err = DiscoveryIndex::load(&self_dir, "FB_TEST", &tools_with_self, None)
            .err()
            .expect("must reject find_capabilities card");
        assert!(err.to_string().contains("find_capabilities"), "{err}");
        let _ = fs::remove_dir_all(&self_dir);
    }

    #[test]
    fn hybrid_scoring_applies_cosine_abstention_floor() {
        let cards = sample_cards();
        let dir = write_fixture_dir(&cards, "FB_TEST", None);
        let tools: HashSet<String> = [
            "batch_download",
            "get_orthologs",
            "find_capabilities",
            "get_help",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let mut idx = DiscoveryIndex::load(&dir, "FB_TEST", &tools, None).unwrap();
        idx.manifest.dim = 2;
        idx.manifest.alpha = 0.60;
        idx.manifest.min_cosine_threshold = 0.56;
        idx.vectors = Some(vec![1.0, 0.0, 0.0, 1.0]);

        // Vector points strongly to card 1 even with zero lexical overlap:
        let bm25_zero = vec![0.0, 0.0];
        let hit = idx.rank_with_scores(
            &bm25_zero,
            Some(&[0.05, 0.9987]),
            RetrievalMode::Hybrid,
            None,
            5,
        );
        assert_eq!(hit.status, "matched");
        assert_eq!(hit.matches[0].card.key, "tool.get_orthologs");

        // Vector orthogonal / below threshold -> no_match:
        let miss = idx.rank_with_scores(
            &bm25_zero,
            Some(&[-0.5, -0.5]),
            RetrievalMode::Hybrid,
            None,
            5,
        );
        assert_eq!(miss.status, "no_match");
        assert!(miss.matches.is_empty());

        // alpha=0.0 with zero lexical overlap must abstain even when cosine clears the floor:
        idx.manifest.alpha = 0.0;
        let zero_alpha = idx.rank_with_scores(
            &bm25_zero,
            Some(&[0.05, 0.9987]),
            RetrievalMode::Hybrid,
            None,
            5,
        );
        assert_eq!(zero_alpha.status, "no_match");
        assert!(zero_alpha.matches.is_empty());

        // alpha=0.0 with 1 lexical hit must return only the card with positive BM25:
        let bm25_one = vec![5.0, 0.0];
        let one_hit = idx.rank_with_scores(
            &bm25_one,
            Some(&[0.05, 0.9987]),
            RetrievalMode::Hybrid,
            None,
            5,
        );
        assert_eq!(one_hit.status, "matched");
        assert_eq!(one_hit.matches.len(), 1);
        assert_eq!(
            one_hit.matches[0].card.key,
            "file.gene_functional_complementation"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn normalize_l2_handles_subnormals_without_overflow() {
        let tiny = f32::from_bits(1); // smallest positive subnormal (~1.4e-45)
        let mut v = vec![tiny, 0.0, 0.0];
        normalize_l2(&mut v).expect("subnormal vector must normalize cleanly");
        assert_eq!(v, vec![1.0, 0.0, 0.0]);
    }

    #[test]
    fn rejects_out_of_range_threshold_and_oversized_cards() {
        let mut cards = sample_cards();
        let tools: HashSet<String> = [
            "batch_download",
            "get_orthologs",
            "find_capabilities",
            "get_help",
        ]
        .into_iter()
        .map(String::from)
        .collect();

        // Out-of-range min_cosine_threshold (> 1.0)
        let bad_thresh = write_fixture_dir(&cards, "FB_TEST", None);
        let manifest_path = bad_thresh.join("manifest.json");
        let mut m: serde_json::Value =
            serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
        m["min_cosine_threshold"] = json!(2.0);
        fs::write(&manifest_path, serde_json::to_vec(&m).unwrap()).unwrap();
        assert!(DiscoveryIndex::load(&bad_thresh, "FB_TEST", &tools, None).is_err());
        let _ = fs::remove_dir_all(&bad_thresh);

        // Oversized card (> MAX_CARD_JSON_BYTES)
        cards[0].description = "x".repeat(MAX_CARD_JSON_BYTES + 128);
        let huge_dir = write_fixture_dir(&cards, "FB_TEST", None);
        let err = DiscoveryIndex::load(&huge_dir, "FB_TEST", &tools, None)
            .err()
            .expect("must reject oversized card");
        assert!(err.to_string().contains("exceeds limit"), "{err}");
        let _ = fs::remove_dir_all(&huge_dir);
    }

    #[test]
    #[ignore = "requires a built FLYBASE_MCP_CAPABILITY_INDEX_DIR and ONNX Runtime library"]
    fn real_onnx_index_smoke_and_optional_eval() {
        let dir = std::path::PathBuf::from(
            std::env::var("FLYBASE_MCP_CAPABILITY_INDEX_DIR")
                .expect("set FLYBASE_MCP_CAPABILITY_INDEX_DIR"),
        );
        let release = std::env::var("FLYBASE_RELEASE").unwrap_or_else(|_| "FB2026_03".into());
        let registered: HashSet<String> = crate::server::FlyBaseServer::all_tool_routers()
            .list_all()
            .into_iter()
            .map(|t| t.name.into_owned())
            .collect();
        let t0 = std::time::Instant::now();
        let idx = DiscoveryIndex::load(&dir, &release, &registered, None)
            .expect("load sealed capability index");
        let load_ms = t0.elapsed().as_secs_f64() * 1000.0;
        assert!(idx.embedder.is_some(), "expected hybrid ONNX embeddings");

        let sample_queries = [
            "Which human genes are orthologs of wingless?",
            "What is the FBbt anatomy ontology ID for the larval eye disc?",
            "List available regional RNA-seq datasets and sample keys",
            "How do I bake a sourdough loaf from scratch?",
        ];
        for q in sample_queries {
            let qs = std::time::Instant::now();
            let out = idx.search(q, None, 5);
            let ms = qs.elapsed().as_secs_f64() * 1000.0;
            assert_eq!(
                out.mode,
                RetrievalMode::Hybrid,
                "smoke query fell back out of Hybrid mode"
            );
            let top: Vec<&str> = out.matches.iter().map(|m| m.card.key.as_str()).collect();
            eprintln!(
                "smoke ({ms:.1} ms, mode={:?}, status={}): {q:?} -> {top:?}",
                out.mode, out.status
            );
        }

        if let Ok(eval_in) = std::env::var("FLYBASE_DISCOVERY_EVAL_IN") {
            let eval_out = std::env::var("FLYBASE_DISCOVERY_EVAL_OUT")
                .expect("set FLYBASE_DISCOVERY_EVAL_OUT");
            let queries: Vec<serde_json::Value> =
                serde_json::from_str(&fs::read_to_string(&eval_in).expect("read eval input"))
                    .expect("parse eval JSON");
            let mut results = Vec::with_capacity(queries.len());
            let mut latencies_ms = Vec::with_capacity(queries.len());
            for item in &queries {
                let q = item["query"].as_str().expect("query string");
                let qs = std::time::Instant::now();
                let out = idx.search(q, None, 5);
                latencies_ms.push(qs.elapsed().as_secs_f64() * 1000.0);
                let qvec = idx
                    .embedder
                    .as_ref()
                    .unwrap()
                    .embed_query(q)
                    .expect("embed query");
                let max_cos = idx
                    .vectors
                    .as_ref()
                    .unwrap()
                    .chunks_exact(idx.manifest.dim)
                    .map(|row| row.iter().zip(qvec.iter()).map(|(a, b)| a * b).sum::<f32>())
                    .fold(f32::NEG_INFINITY, f32::max);
                results.push(serde_json::json!({
                    "query": q,
                    "status": out.status,
                    "mode": format!("{:?}", out.mode),
                    "max_cosine": max_cos,
                    "keys": out.matches.iter().map(|m| &m.card.key).collect::<Vec<_>>(),
                    "tools": out.matches.iter().map(|m| &m.card.tool).collect::<Vec<_>>(),
                    "scores": out.matches.iter().map(|m| m.score).collect::<Vec<_>>(),
                }));
            }
            latencies_ms.sort_by(|a, b| a.total_cmp(b));
            let p50 = latencies_ms[latencies_ms.len() / 2];
            let p95 = latencies_ms[(latencies_ms.len() * 95) / 100];
            let rss = fs::read_to_string("/proc/self/status")
                .unwrap_or_default()
                .lines()
                .filter(|l| l.starts_with("VmRSS:") || l.starts_with("VmHWM:"))
                .collect::<Vec<_>>()
                .join(" | ");
            eprintln!(
                "eval summary: n={} load_ms={load_ms:.1} p50={p50:.1}ms p95={p95:.1}ms {rss}",
                results.len()
            );
            fs::write(eval_out, serde_json::to_string_pretty(&results).unwrap()).unwrap();
        }
    }
}
