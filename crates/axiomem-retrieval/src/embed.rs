//! Pluggable embedding trait, sparse vector math, and multilingual TF-IDF embedder.
//!
//! The default [`TfIdfCharWordEmbedder`] is zero-LLM and fully deterministic. It
//! handles:
//! - English words (lowercased, stopword-filtered)
//! - Chinese / Japanese / Korean (CJK) text via character bigrams and trigrams
//! - Compound identifiers (`backport_314`, `statement/174`, `task:claim`) plus
//!   their split sub-tokens
//! - Hashes and numeric tokens (`#18`, SHA-256 hex digests)
//!
//! Vectors use sublinear term frequency (`1 + ln(tf)`) weighted by smooth IDF
//! (`ln((N + 1) / (df + 1)) + 1`) and are L2-normalized.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

/// L2-normalized sparse embedding vector stored in sorted order for determinism.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SparseVec {
    pub entries: BTreeMap<String, f32>,
}

impl SparseVec {
    /// Creates an empty sparse vector.
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a sparse vector from `(term, weight)` pairs and L2-normalizes it.
    pub fn from_entries(entries: BTreeMap<String, f32>) -> Self {
        let mut vec = Self { entries };
        vec.entries.retain(|_, v| v.is_finite() && *v != 0.0);
        vec.normalize();
        vec
    }

    /// Converts a dense vector (e.g., from an external neural encoder) into an
    /// L2-normalized [`SparseVec`] keyed by dimension index (`"d0"`, `"d1"`, ...).
    pub fn from_dense(values: &[f32]) -> Self {
        let mut entries = BTreeMap::new();
        for (idx, &val) in values.iter().enumerate() {
            if val.is_finite() && val != 0.0 {
                entries.insert(format!("d{idx}"), val);
            }
        }
        Self::from_entries(entries)
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn norm(&self) -> f32 {
        self.entries.values().map(|v| v * v).sum::<f32>().sqrt()
    }

    pub fn normalize(&mut self) {
        let n = self.norm();
        if n > 0.0 {
            for val in self.entries.values_mut() {
                *val /= n;
            }
        }
    }

    pub fn normalized(&self) -> Self {
        let mut out = self.clone();
        out.normalize();
        out
    }

    /// Inner product between two sparse vectors.
    pub fn dot(&self, other: &SparseVec) -> f32 {
        let (small, large) = if self.entries.len() <= other.entries.len() {
            (&self.entries, &other.entries)
        } else {
            (&other.entries, &self.entries)
        };
        small
            .iter()
            .filter_map(|(k, v)| large.get(k).map(|ov| v * ov))
            .sum()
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

    /// Computes the L2-normalized centroid of a set of sparse vectors.
    pub fn centroid<'a>(vectors: impl IntoIterator<Item = &'a SparseVec>) -> Self {
        let mut acc: BTreeMap<String, f32> = BTreeMap::new();
        let mut count = 0usize;
        for vec in vectors {
            count += 1;
            for (k, &v) in &vec.entries {
                *acc.entry(k.clone()).or_insert(0.0) += v;
            }
        }
        if count == 0 {
            return Self::new();
        }
        let inv = 1.0 / (count as f32);
        for v in acc.values_mut() {
            *v *= inv;
        }
        Self::from_entries(acc)
    }
}

/// Pluggable text embedder returning L2-normalized [`SparseVec`] representations.
///
/// External dense encoders (ONNX, BGE, OpenAI, etc.) can implement this trait
/// in a few lines by delegating to [`SparseVec::from_dense`].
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

    /// Computes a sublinear TF (`1 + ln(tf)`) × IDF, L2-normalized vector.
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

fn is_cjk(ch: char) -> bool {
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
