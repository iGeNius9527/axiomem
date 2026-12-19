//! Pluggable embedding trait, hybrid sparse/dense vector math, and zero-LLM embedders.
//!
//! Axiomem v0.2.1 supports three native retrieval vector backends via [`EmbedderMode`]:
//! - **`TfIdf` ([`TfIdfCharWordEmbedder`])**: deterministic sparse sublinear TF × smooth IDF
//!   over English words, CJK character bigrams/trigrams, compound identifiers (`backport_314`,
//!   `statement/174`), and hashes.
//! - **`Dense` ([`SemanticHashDenseEmbedder`])**: zero-LLM contiguous `f32` signed
//!   Johnson-Lindenstrauss multi-hash projection over morphological stems, boundary-padded
//!   char 3/4-grams, CJK n-grams, and local word bigrams.
//! - **`Hybrid` ([`HybridEmbedder`])**: fuses sparse lexical precision with dense
//!   morphological/subword recall via [`SparseVec::from_hybrid`].
//!
//! External neural encoders can plug in via [`FnDenseEmbedder`],
//! [`PrecomputedDenseEmbedder`], or a custom [`Embedder`] returning [`SparseVec::from_dense`].

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::io;
use std::path::Path;
use std::str::FromStr;
use std::sync::Arc;

use axiomem_ontology::sha256_hex_bytes;
use serde::{Deserialize, Serialize};

/// Default dimensionality for [`SemanticHashDenseEmbedder`].
pub const DEFAULT_DENSE_DIMS: usize = 256;

/// Default blending weight applied to the dense channel in [`HybridEmbedder`].
pub const DEFAULT_HYBRID_DENSE_WEIGHT: f32 = 0.35;

/// Backward-compatible alias emphasizing dual sparse + contiguous dense storage.
pub type EmbeddingVec = SparseVec;

/// L2-normalized embedding vector supporting sparse lexical terms, contiguous
/// dense floats (zero-allocation per dimension), or a hybrid of both channels.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SparseVec {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub entries: BTreeMap<String, f32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dense: Vec<f32>,
}

impl SparseVec {
    /// Creates an empty vector with neither sparse entries nor dense dimensions.
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a sparse vector from `(term, weight)` pairs and L2-normalizes it.
    pub fn from_entries(entries: BTreeMap<String, f32>) -> Self {
        let mut vec = Self {
            entries,
            dense: Vec::new(),
        };
        vec.entries.retain(|_, v| v.is_finite() && *v != 0.0);
        vec.normalize();
        vec
    }

    /// Stores a dense vector directly in contiguous `Vec<f32>` storage and L2-normalizes it.
    ///
    /// Performs zero per-dimension string or `BTreeMap` allocations.
    pub fn from_dense(values: &[f32]) -> Self {
        let mut dense: Vec<f32> = values
            .iter()
            .map(|&v| if v.is_finite() { v } else { 0.0 })
            .collect();
        let norm_sq: f32 = dense.iter().map(|v| v * v).sum();
        if norm_sq <= 0.0 {
            return Self::new();
        }
        let inv = 1.0 / norm_sq.sqrt();
        for v in &mut dense {
            *v *= inv;
        }
        Self {
            entries: BTreeMap::new(),
            dense,
        }
    }

    /// Fuses sparse and dense channels using `sqrt(1 - w)` and `sqrt(w)` scaling,
    /// then L2-normalizes the combined representation.
    pub fn from_hybrid(
        mut entries: BTreeMap<String, f32>,
        dense: &[f32],
        dense_weight: f32,
    ) -> Self {
        let w = dense_weight.clamp(0.0, 1.0);
        let s_scale = (1.0 - w).sqrt();
        let d_scale = w.sqrt();

        entries.retain(|_, v| v.is_finite() && *v != 0.0);
        let s_norm = entries.values().map(|v| v * v).sum::<f32>().sqrt();
        let mut scaled_entries = BTreeMap::new();
        if s_norm > 0.0 && s_scale > 0.0 {
            let factor = s_scale / s_norm;
            for (k, v) in entries {
                scaled_entries.insert(k, v * factor);
            }
        }

        let mut scaled_dense = Vec::new();
        if d_scale > 0.0 && !dense.is_empty() {
            let clean: Vec<f32> = dense
                .iter()
                .map(|&v| if v.is_finite() { v } else { 0.0 })
                .collect();
            let d_norm = clean.iter().map(|v| v * v).sum::<f32>().sqrt();
            if d_norm > 0.0 {
                let factor = d_scale / d_norm;
                scaled_dense = clean.into_iter().map(|v| v * factor).collect();
            }
        }

        let mut out = Self {
            entries: scaled_entries,
            dense: scaled_dense,
        };
        out.normalize();
        out
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.dense.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len() + self.dense.len()
    }

    pub fn has_dense(&self) -> bool {
        !self.dense.is_empty()
    }

    pub fn norm(&self) -> f32 {
        let s_sq: f32 = self.entries.values().map(|v| v * v).sum();
        let d_sq: f32 = self.dense.iter().map(|v| v * v).sum();
        (s_sq + d_sq).sqrt()
    }

    pub fn normalize(&mut self) {
        let n = self.norm();
        if n > 0.0 {
            let inv = 1.0 / n;
            for val in self.entries.values_mut() {
                *val *= inv;
            }
            for val in &mut self.dense {
                *val *= inv;
            }
        }
    }

    pub fn normalized(&self) -> Self {
        let mut out = self.clone();
        out.normalize();
        out
    }

    /// Inner product across both sparse entries and contiguous dense dimensions.
    pub fn dot(&self, other: &SparseVec) -> f32 {
        let (small, large) = if self.entries.len() <= other.entries.len() {
            (&self.entries, &other.entries)
        } else {
            (&other.entries, &self.entries)
        };
        let sparse_dot: f32 = small
            .iter()
            .filter_map(|(k, v)| large.get(k).map(|ov| v * ov))
            .sum();
        let dense_dot: f32 = self
            .dense
            .iter()
            .zip(other.dense.iter())
            .map(|(a, b)| a * b)
            .sum();
        sparse_dot + dense_dot
    }

    /// Cosine similarity in `[-1.0, 1.0]` (`0.0` if either vector is empty).
    pub fn cosine(&self, other: &SparseVec) -> f32 {
        let n1 = self.norm();
        let n2 = other.norm();
        if n1 == 0.0 || n2 == 0.0 {
            return 0.0;
        }
        (self.dot(other) / (n1 * n2)).clamp(-1.0, 1.0)
    }

    /// Computes the L2-normalized centroid across sparse and/or dense channels.
    pub fn centroid<'a>(vectors: impl IntoIterator<Item = &'a SparseVec>) -> Self {
        let mut acc_sparse: BTreeMap<String, f32> = BTreeMap::new();
        let mut acc_dense: Vec<f32> = Vec::new();
        let mut count = 0usize;

        for vec in vectors {
            count += 1;
            for (k, &v) in &vec.entries {
                *acc_sparse.entry(k.clone()).or_insert(0.0) += v;
            }
            if !vec.dense.is_empty() {
                if acc_dense.len() < vec.dense.len() {
                    acc_dense.resize(vec.dense.len(), 0.0);
                }
                for (dst, &src) in acc_dense.iter_mut().zip(vec.dense.iter()) {
                    *dst += src;
                }
            }
        }

        if count == 0 {
            return Self::new();
        }
        let inv = 1.0 / (count as f32);
        for v in acc_sparse.values_mut() {
            *v *= inv;
        }
        for v in &mut acc_dense {
            *v *= inv;
        }
        acc_sparse.retain(|_, v| v.is_finite() && *v != 0.0);
        if acc_dense.iter().all(|&v| v == 0.0) {
            acc_dense.clear();
        }

        let mut out = Self {
            entries: acc_sparse,
            dense: acc_dense,
        };
        out.normalize();
        out
    }
}

/// Built-in zero-LLM embedding backend selection.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EmbedderMode {
    #[default]
    TfIdf,
    Dense,
    Hybrid,
}

impl EmbedderMode {
    pub fn as_str(self) -> &'static str {
        match self {
            EmbedderMode::TfIdf => "tfidf",
            EmbedderMode::Dense => "dense",
            EmbedderMode::Hybrid => "hybrid",
        }
    }
}

impl fmt::Display for EmbedderMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for EmbedderMode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "tfidf" | "tf_idf" | "tf-idf" => Ok(EmbedderMode::TfIdf),
            "dense" => Ok(EmbedderMode::Dense),
            "hybrid" => Ok(EmbedderMode::Hybrid),
            other => Err(format!(
                "unknown embedder mode '{other}'; expected one of: tfidf, dense, hybrid"
            )),
        }
    }
}

/// Pluggable text embedder returning L2-normalized [`SparseVec`] representations.
///
/// External dense encoders (ONNX, BGE, OpenAI, etc.) can implement this trait
/// in a few lines by delegating to [`SparseVec::from_dense`], or use
/// [`FnDenseEmbedder`] / [`PrecomputedDenseEmbedder`] directly.
pub trait Embedder: Send + Sync {
    fn embed(&self, text: &str) -> SparseVec;

    fn embed_corpus(&self, texts: &[&str]) -> Vec<SparseVec> {
        texts.iter().map(|t| self.embed(t)).collect()
    }
}

/// Builds a smooth IDF map `ln((N + 1) / (df + 1)) + 1` over a corpus.
pub fn build_idf(texts: &[&str]) -> BTreeMap<String, f32> {
    let n = texts.len() as f32;
    let mut df: BTreeMap<String, usize> = BTreeMap::new();
    for text in texts {
        let unique: BTreeSet<String> = tokenize(text).into_iter().collect();
        for term in unique {
            *df.entry(term).or_insert(0) += 1;
        }
    }
    df.into_iter()
        .map(|(term, count)| {
            let idf = ((n + 1.0) / (count as f32 + 1.0)).ln() + 1.0;
            (term, idf)
        })
        .collect()
}

/// Zero-LLM deterministic TF-IDF embedder for English, CJK, identifiers, and hashes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TfIdfCharWordEmbedder {
    idf: BTreeMap<String, f32>,
    default_idf: f32,
}

impl Default for TfIdfCharWordEmbedder {
    fn default() -> Self {
        Self::new()
    }
}

impl TfIdfCharWordEmbedder {
    /// Creates an unfitted embedder using uniform IDF (`1.0`).
    pub fn new() -> Self {
        Self {
            idf: BTreeMap::new(),
            default_idf: 1.0,
        }
    }

    /// Fits smooth IDF weights over `texts`.
    pub fn fit(texts: &[&str]) -> Self {
        if texts.is_empty() {
            return Self::new();
        }
        let idf = build_idf(texts);
        let default_idf = (texts.len() as f32 + 1.0).ln() + 1.0;
        Self { idf, default_idf }
    }

    /// Constructs an embedder from a precomputed IDF table and corpus size.
    pub fn from_idf(idf: BTreeMap<String, f32>, doc_count: usize) -> Self {
        let default_idf = if doc_count == 0 {
            1.0
        } else {
            (doc_count as f32 + 1.0).ln() + 1.0
        };
        Self { idf, default_idf }
    }

    /// Fits IDF on `texts` and returns the normalized embedding for each document.
    pub fn fit_transform(&mut self, texts: &[&str]) -> Vec<SparseVec> {
        *self = Self::fit(texts);
        self.embed_corpus(texts)
    }

    pub fn idf(&self) -> &BTreeMap<String, f32> {
        &self.idf
    }

    pub fn default_idf(&self) -> f32 {
        self.default_idf
    }

    pub fn term_idf(&self, term: &str) -> f32 {
        self.idf.get(term).copied().unwrap_or(self.default_idf)
    }

    /// Computes a sublinear TF (`1 + ln(tf)`) × IDF, L2-normalized sparse vector.
    pub fn embed_text(&self, text: &str) -> SparseVec {
        let tokens = tokenize(text);
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for tok in tokens {
            *counts.entry(tok).or_insert(0) += 1;
        }
        let entries = counts
            .into_iter()
            .map(|(term, tf)| {
                let weight = (1.0 + (tf as f32).ln()) * self.term_idf(&term);
                (term, weight)
            })
            .collect();
        SparseVec::from_entries(entries)
    }

    /// Embeds a query using an explicit external IDF table.
    pub fn embed_query(&self, query: &str, corpus_idf: &BTreeMap<String, f32>) -> SparseVec {
        let fallback = corpus_idf
            .values()
            .copied()
            .fold(self.default_idf, f32::max);
        let tokens = tokenize(query);
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for tok in tokens {
            *counts.entry(tok).or_insert(0) += 1;
        }
        let entries = counts
            .into_iter()
            .map(|(term, tf)| {
                let idf = corpus_idf.get(&term).copied().unwrap_or(fallback);
                let weight = (1.0 + (tf as f32).ln()) * idf;
                (term, weight)
            })
            .collect();
        SparseVec::from_entries(entries)
    }
}

impl Embedder for TfIdfCharWordEmbedder {
    fn embed(&self, text: &str) -> SparseVec {
        self.embed_text(text)
    }
}

/// Deterministic zero-LLM dense embedder using signed Johnson-Lindenstrauss
/// multi-hash projection into a contiguous `Vec<f32>`.
///
/// Captures English morphological stems, boundary-padded character 3/4-grams,
/// CJK n-grams, and local stem bigrams weighted by smooth corpus IDF when fit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SemanticHashDenseEmbedder {
    dims: usize,
    idf: BTreeMap<String, f32>,
    default_idf: f32,
}

impl Default for SemanticHashDenseEmbedder {
    fn default() -> Self {
        Self::new(DEFAULT_DENSE_DIMS)
    }
}

impl SemanticHashDenseEmbedder {
    /// Creates an unfitted dense semantic-hash embedder with uniform IDF (`1.0`).
    pub fn new(dims: usize) -> Self {
        Self {
            dims,
            idf: BTreeMap::new(),
            default_idf: 1.0,
        }
    }

    /// Fits smooth IDF weights over `texts` and builds a `dims`-dimensional projector.
    pub fn fit(texts: &[&str], dims: usize) -> Self {
        if texts.is_empty() {
            return Self::new(dims);
        }
        let idf = build_idf(texts);
        let default_idf = (texts.len() as f32 + 1.0).ln() + 1.0;
        Self {
            dims,
            idf,
            default_idf,
        }
    }

    /// Constructs a dense semantic-hash embedder reusing a precomputed IDF table.
    pub fn from_idf(idf: BTreeMap<String, f32>, doc_count: usize, dims: usize) -> Self {
        let default_idf = if doc_count == 0 {
            1.0
        } else {
            (doc_count as f32 + 1.0).ln() + 1.0
        };
        Self {
            dims,
            idf,
            default_idf,
        }
    }

    pub fn dims(&self) -> usize {
        self.dims
    }

    pub fn idf(&self) -> &BTreeMap<String, f32> {
        &self.idf
    }

    pub fn default_idf(&self) -> f32 {
        self.default_idf
    }

    fn term_idf(&self, term: &str) -> f32 {
        self.idf.get(term).copied().unwrap_or(self.default_idf)
    }

    fn project_feature(buf: &mut [f32], feature: &str, weight: f32) {
        let dims = buf.len() as u64;
        if dims == 0 || weight == 0.0 {
            return;
        }
        let inv_sqrt2 = std::f32::consts::FRAC_1_SQRT_2;
        for seed in [0x9e37_79b9_7f4a_7c15u64, 0xbf58_476d_1ce4_e5b9u64] {
            let h = hash_feature(feature, seed);
            let idx = (h % dims) as usize;
            let sign = if (h >> 63) == 0 { 1.0f32 } else { -1.0f32 };
            buf[idx] += sign * weight * inv_sqrt2;
        }
    }
}

impl Embedder for SemanticHashDenseEmbedder {
    fn embed(&self, text: &str) -> SparseVec {
        if self.dims == 0 {
            return SparseVec::new();
        }
        let tokens = tokenize(text);
        if tokens.is_empty() {
            return SparseVec::new();
        }
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for tok in &tokens {
            *counts.entry(tok.clone()).or_insert(0) += 1;
        }

        let mut buf = vec![0.0f32; self.dims];
        let mut stems = Vec::with_capacity(tokens.len());

        for (tok, tf) in counts {
            let idf = self.term_idf(&tok);
            let tf_weight = 1.0 + (tf as f32).ln();
            let base = tf_weight * idf;
            if tok.chars().any(is_cjk) {
                Self::project_feature(&mut buf, &format!("c:{tok}"), base * 1.1);
                continue;
            }
            let stem = stem_token(&tok);
            Self::project_feature(&mut buf, &format!("w:{tok}"), base);
            Self::project_feature(&mut buf, &format!("s:{stem}"), base * 1.3);

            if tok.is_ascii() && tok.len() >= 3 && tok.len() <= 24 {
                let padded = format!("^{stem}$");
                let bytes = padded.as_bytes();
                for win in bytes.windows(3) {
                    if let Ok(ng) = std::str::from_utf8(win) {
                        Self::project_feature(&mut buf, &format!("3:{ng}"), base * 0.35);
                    }
                }
                for win in bytes.windows(4) {
                    if let Ok(ng) = std::str::from_utf8(win) {
                        Self::project_feature(&mut buf, &format!("4:{ng}"), base * 0.45);
                    }
                }
            }
        }

        for tok in &tokens {
            stems.push((stem_token(tok), self.term_idf(tok)));
        }
        for pair in stems.windows(2) {
            let w = 0.65 * 0.5 * (pair[0].1 + pair[1].1);
            let bg = format!("b:{}_{}", pair[0].0, pair[1].0);
            Self::project_feature(&mut buf, &bg, w);
        }

        SparseVec::from_dense(&buf)
    }
}

/// Hybrid sparse + dense embedder combining exact lexical matching with dense
/// morphological/semantic recall via [`SparseVec::from_hybrid`].
#[derive(Debug, Clone)]
pub struct HybridEmbedder<S = TfIdfCharWordEmbedder, D = SemanticHashDenseEmbedder> {
    pub sparse: S,
    pub dense: D,
    pub dense_weight: f32,
}

impl<S, D> HybridEmbedder<S, D> {
    pub fn new(sparse: S, dense: D, dense_weight: f32) -> Self {
        Self {
            sparse,
            dense,
            dense_weight: dense_weight.clamp(0.0, 1.0),
        }
    }
}

impl HybridEmbedder<TfIdfCharWordEmbedder, SemanticHashDenseEmbedder> {
    /// Fits both default TF-IDF sparse and semantic-hash dense channels over `texts`.
    pub fn fit_default(texts: &[&str], dims: usize, dense_weight: f32) -> Self {
        let sparse = TfIdfCharWordEmbedder::fit(texts);
        let dense = SemanticHashDenseEmbedder::from_idf(sparse.idf().clone(), texts.len(), dims);
        Self::new(sparse, dense, dense_weight)
    }
}

impl<S: Embedder, D: Embedder> Embedder for HybridEmbedder<S, D> {
    fn embed(&self, text: &str) -> SparseVec {
        let s = self.sparse.embed(text);
        let d = self.dense.embed(text);
        if !d.dense.is_empty() {
            SparseVec::from_hybrid(s.entries, &d.dense, self.dense_weight)
        } else {
            // Graceful fallback when a custom dense plug-in returns sparse entries.
            let mut merged = s.entries;
            let w = self.dense_weight.clamp(0.0, 1.0);
            let s_scale = (1.0 - w).sqrt();
            let d_scale = w.sqrt();
            for v in merged.values_mut() {
                *v *= s_scale;
            }
            for (k, v) in d.entries {
                *merged.entry(k).or_insert(0.0) += v * d_scale;
            }
            SparseVec::from_entries(merged)
        }
    }
}

/// Closure adapter turning any `Fn(&str) -> Vec<f32> + Send + Sync` into an [`Embedder`].
pub struct FnDenseEmbedder<F> {
    f: F,
}

impl<F> FnDenseEmbedder<F>
where
    F: Fn(&str) -> Vec<f32> + Send + Sync,
{
    pub fn new(f: F) -> Self {
        Self { f }
    }
}

impl<F> fmt::Debug for FnDenseEmbedder<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FnDenseEmbedder").finish_non_exhaustive()
    }
}

impl<F> Embedder for FnDenseEmbedder<F>
where
    F: Fn(&str) -> Vec<f32> + Send + Sync,
{
    fn embed(&self, text: &str) -> SparseVec {
        SparseVec::from_dense(&(self.f)(text))
    }
}

/// Precomputed dense-vector cache keyed by exact text or `"sha256:<hex>"`.
///
/// Loadable from a JSON object `{ "text or sha256:...": [0.1, -0.2, ...] }` with
/// an optional fallback [`Embedder`] for cache misses.
#[derive(Clone)]
pub struct PrecomputedDenseEmbedder {
    vectors: BTreeMap<String, Vec<f32>>,
    fallback: Option<Arc<dyn Embedder>>,
}

impl fmt::Debug for PrecomputedDenseEmbedder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PrecomputedDenseEmbedder")
            .field("vector_count", &self.vectors.len())
            .field("has_fallback", &self.fallback.is_some())
            .finish()
    }
}

impl PrecomputedDenseEmbedder {
    /// Creates an embedder backed by an in-memory map of precomputed dense vectors.
    pub fn new(vectors: BTreeMap<String, Vec<f32>>) -> Self {
        Self {
            vectors,
            fallback: None,
        }
    }

    /// Parses a JSON object `{ "key": [f32, ...] }` into a [`PrecomputedDenseEmbedder`].
    pub fn from_json_str(json: &str) -> Result<Self, serde_json::Error> {
        let vectors: BTreeMap<String, Vec<f32>> = serde_json::from_str(json)?;
        Ok(Self::new(vectors))
    }

    /// Loads a JSON embedding map from disk.
    pub fn from_json_file(path: impl AsRef<Path>) -> io::Result<Self> {
        let raw = fs::read_to_string(path)?;
        Self::from_json_str(&raw).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }

    /// Attaches a fallback embedder invoked when neither exact text nor SHA-256 key hits.
    pub fn with_fallback(mut self, fallback: Box<dyn Embedder>) -> Self {
        self.fallback = Some(Arc::from(fallback));
        self
    }

    pub fn len(&self) -> usize {
        self.vectors.len()
    }

    pub fn is_empty(&self) -> bool {
        self.vectors.is_empty()
    }
}

impl Embedder for PrecomputedDenseEmbedder {
    fn embed(&self, text: &str) -> SparseVec {
        if let Some(vec) = self.vectors.get(text) {
            return SparseVec::from_dense(vec);
        }
        let hash_key = format!("sha256:{}", sha256_hex_bytes(text.as_bytes()));
        if let Some(vec) = self.vectors.get(&hash_key) {
            return SparseVec::from_dense(vec);
        }
        if let Some(ref fb) = self.fallback {
            return fb.embed(text);
        }
        SparseVec::new()
    }
}

/// Cloneable, `Debug`-printable wrapper over Axiomem's built-in and precomputed embedders.
#[derive(Debug, Clone)]
pub enum ConfiguredEmbedder {
    TfIdf(TfIdfCharWordEmbedder),
    Dense(SemanticHashDenseEmbedder),
    Hybrid(HybridEmbedder<TfIdfCharWordEmbedder, SemanticHashDenseEmbedder>),
    Precomputed(PrecomputedDenseEmbedder),
}

impl ConfiguredEmbedder {
    /// Builds and fits a [`ConfiguredEmbedder`] matching `mode` on `corpus`.
    pub fn fit_mode(mode: EmbedderMode, corpus: &[&str]) -> Self {
        let tfidf = TfIdfCharWordEmbedder::fit(corpus);
        match mode {
            EmbedderMode::TfIdf => ConfiguredEmbedder::TfIdf(tfidf),
            EmbedderMode::Dense => ConfiguredEmbedder::Dense(SemanticHashDenseEmbedder::from_idf(
                tfidf.idf().clone(),
                corpus.len(),
                DEFAULT_DENSE_DIMS,
            )),
            EmbedderMode::Hybrid => {
                let dense = SemanticHashDenseEmbedder::from_idf(
                    tfidf.idf().clone(),
                    corpus.len(),
                    DEFAULT_DENSE_DIMS,
                );
                ConfiguredEmbedder::Hybrid(HybridEmbedder::new(
                    tfidf,
                    dense,
                    DEFAULT_HYBRID_DENSE_WEIGHT,
                ))
            }
        }
    }

    pub fn mode(&self) -> EmbedderMode {
        match self {
            ConfiguredEmbedder::TfIdf(_) => EmbedderMode::TfIdf,
            ConfiguredEmbedder::Dense(_) | ConfiguredEmbedder::Precomputed(_) => {
                EmbedderMode::Dense
            }
            ConfiguredEmbedder::Hybrid(_) => EmbedderMode::Hybrid,
        }
    }

    pub fn idf_and_default(&self) -> (BTreeMap<String, f32>, f32) {
        match self {
            ConfiguredEmbedder::TfIdf(e) => (e.idf().clone(), e.default_idf()),
            ConfiguredEmbedder::Dense(e) => (e.idf().clone(), e.default_idf()),
            ConfiguredEmbedder::Hybrid(e) => (e.sparse.idf().clone(), e.sparse.default_idf()),
            ConfiguredEmbedder::Precomputed(_) => (BTreeMap::new(), 1.0),
        }
    }
}

impl Embedder for ConfiguredEmbedder {
    fn embed(&self, text: &str) -> SparseVec {
        match self {
            ConfiguredEmbedder::TfIdf(e) => e.embed(text),
            ConfiguredEmbedder::Dense(e) => e.embed(text),
            ConfiguredEmbedder::Hybrid(e) => e.embed(text),
            ConfiguredEmbedder::Precomputed(e) => e.embed(text),
        }
    }
}

/// Lightweight deterministic English morphological stemmer used by both
/// [`SemanticHashDenseEmbedder`] and specificity-aware coverage matching.
pub fn stem_token(term: &str) -> String {
    let lower = term.to_ascii_lowercase();
    if lower.len() < 4 || !lower.bytes().all(|b| b.is_ascii_lowercase()) {
        return lower;
    }

    let mut s = lower.clone();
    if s.len() >= 8 && s.ends_with("iation") {
        s.truncate(s.len() - 6);
    } else if (s.len() >= 8 && s.ends_with("ation")) || (s.len() >= 7 && s.ends_with("tion")) {
        s.truncate(s.len() - 3);
    } else if s.len() >= 7 && s.ends_with("ment") {
        s.truncate(s.len() - 4);
    } else if s.len() >= 6 && s.ends_with("ity") {
        s.truncate(s.len() - 3);
    } else if s.len() >= 5 && s.ends_with("ing") {
        s.truncate(s.len() - 3);
        collapse_double_consonant(&mut s);
    } else if s.len() >= 5 && (s.ends_with("ies") || s.ends_with("ied")) {
        s.truncate(s.len() - 3);
        s.push('y');
    } else if s.len() >= 4 && s.ends_with("ed") {
        s.truncate(s.len() - 2);
        collapse_double_consonant(&mut s);
    } else if s.len() >= 5
        && (s.ends_with("ly")
            || s.ends_with("oes")
            || s.ends_with("ches")
            || s.ends_with("shes")
            || s.ends_with("xes")
            || s.ends_with("zes"))
    {
        s.truncate(s.len() - 2);
    } else if s.len() >= 4
        && s.ends_with('s')
        && !s.ends_with("ss")
        && !s.ends_with("us")
        && !s.ends_with("is")
    {
        s.pop();
    }

    if s.len() >= 4 && s.ends_with('e') && !s.ends_with("ee") {
        s.pop();
    }
    if s.len() < 3 {
        lower
    } else {
        s
    }
}

fn collapse_double_consonant(s: &mut String) {
    let bytes = s.as_bytes();
    if bytes.len() >= 4 {
        let last = bytes[bytes.len() - 1];
        let prev = bytes[bytes.len() - 2];
        if last == prev
            && last.is_ascii_lowercase()
            && !matches!(last, b'a' | b'e' | b'i' | b'o' | b'u' | b's' | b'l' | b'z')
        {
            s.pop();
        }
    }
}

fn hash_feature(feature: &str, seed: u64) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64 ^ seed;
    for b in feature.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    // SplitMix64 finalizer for strong bit avalanche across buckets and sign bit.
    h = (h ^ (h >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    h = (h ^ (h >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    h ^ (h >> 31)
}

/// Tokenizes text into deterministic terms covering English words, CJK character
/// bigrams/trigrams, compound identifiers (`backport_314`, `statement/174`), and hashes.
pub fn tokenize(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut ascii_buf = String::new();
    let mut cjk_buf: Vec<char> = Vec::new();

    for ch in text.chars() {
        if is_cjk(ch) {
            flush_ascii(&mut ascii_buf, &mut out);
            cjk_buf.push(ch);
        } else if is_ascii_ident_char(ch) {
            flush_cjk(&mut cjk_buf, &mut out);
            ascii_buf.push(ch);
        } else {
            flush_ascii(&mut ascii_buf, &mut out);
            flush_cjk(&mut cjk_buf, &mut out);
        }
    }
    flush_ascii(&mut ascii_buf, &mut out);
    flush_cjk(&mut cjk_buf, &mut out);
    out
}

pub(crate) fn is_cjk(ch: char) -> bool {
    matches!(
        ch,
        '\u{3040}'..='\u{30ff}' // Hiragana & Katakana
            | '\u{3400}'..='\u{4dbf}' // CJK Extension A
            | '\u{4e00}'..='\u{9fff}' // CJK Unified Ideographs
            | '\u{ac00}'..='\u{d7af}' // Hangul Syllables
            | '\u{f900}'..='\u{faff}' // CJK Compatibility Ideographs
    )
}

fn is_ascii_ident_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '_' | '/' | '-' | '.' | ':' | '#')
}

fn flush_cjk(buf: &mut Vec<char>, out: &mut Vec<String>) {
    if buf.is_empty() {
        return;
    }
    if buf.len() == 1 {
        out.push(buf[0].to_string());
    } else {
        for win in buf.windows(2) {
            let s: String = win.iter().collect();
            out.push(s);
        }
        for win in buf.windows(3) {
            let s: String = win.iter().collect();
            out.push(s);
        }
    }
    buf.clear();
}

fn flush_ascii(buf: &mut String, out: &mut Vec<String>) {
    if buf.is_empty() {
        return;
    }
    let trimmed = buf.trim_matches(|c: char| matches!(c, '.' | ':' | '-' | '/'));
    if trimmed.is_empty() {
        buf.clear();
        return;
    }

    let has_seq_prefix = trimmed.starts_with('#')
        && trimmed.len() > 1
        && trimmed[1..].chars().all(|c| c.is_ascii_digit());
    let has_sep = trimmed
        .chars()
        .any(|c| matches!(c, '_' | '/' | '-' | '.' | ':' | '#'));
    let lower = trimmed.to_ascii_lowercase();

    if has_seq_prefix {
        out.push(lower.clone());
        out.push(lower[1..].to_string());
        buf.clear();
        return;
    }

    if has_sep {
        let stripped = lower.trim_matches('#');
        if !stripped.is_empty() && should_keep_word(trimmed, stripped) {
            out.push(stripped.to_string());
        }
        for part in trimmed.split(['_', '/', '-', '.', ':', '#']) {
            if !part.is_empty() {
                let lp = part.to_ascii_lowercase();
                if should_keep_word(part, &lp) {
                    out.push(lp);
                }
            }
        }
    } else if should_keep_word(trimmed, &lower) {
        out.push(lower);
    }

    buf.clear();
}

fn should_keep_word(raw: &str, lower: &str) -> bool {
    if lower.is_empty() {
        return false;
    }
    if lower.len() == 1 {
        let ch = lower.as_bytes()[0];
        if ch.is_ascii_digit() {
            return true;
        }
        // Keep uppercase single-letter labels (e.g., "cohort A", "variant B") while dropping article "a".
        return raw.bytes().next().is_some_and(|b| b.is_ascii_uppercase())
            || matches!(ch, b'b'..=b'h' | b'j'..=b'z');
    }
    !is_stopword(lower)
}

fn is_stopword(word: &str) -> bool {
    matches!(
        word,
        "am" | "an"
            | "and"
            | "are"
            | "as"
            | "at"
            | "be"
            | "but"
            | "by"
            | "can"
            | "did"
            | "do"
            | "does"
            | "for"
            | "from"
            | "had"
            | "has"
            | "have"
            | "how"
            | "in"
            | "into"
            | "is"
            | "it"
            | "its"
            | "of"
            | "on"
            | "or"
            | "that"
            | "the"
            | "this"
            | "to"
            | "was"
            | "were"
            | "what"
            | "when"
            | "where"
            | "which"
            | "who"
            | "why"
            | "with"
    )
}
