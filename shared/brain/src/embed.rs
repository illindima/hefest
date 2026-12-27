//! Text to vectors, for similarity beyond exact words.
//!
//! [`HashEmbedder`] (the default) hashes stemmed words and word pairs into a fixed-size
//! vector: no model, instant, and good at "same words in another order or form". With the
//! `fastembed` feature, [`FastEmbedder`] runs a small sentence-embedding model locally
//! (all-MiniLM-L6-v2, ONNX), which also matches different words with the same meaning.

pub trait Embedder: Send + Sync + std::fmt::Debug {
    fn name(&self) -> &str;
    fn dims(&self) -> usize;
    /// One unit-length vector per text.
    fn embed(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>, String>;
}

/// Feature hashing of words and word pairs.
#[derive(Debug, Clone)]
pub struct HashEmbedder {
    dims: usize,
}

impl Default for HashEmbedder {
    fn default() -> Self {
        Self { dims: 512 }
    }
}

const STOP: &[&str] = &[
    "a", "an", "and", "are", "as", "at", "be", "by", "do", "for", "from", "has", "have", "how",
    "i", "if", "in", "is", "it", "its", "of", "on", "or", "so", "that", "the", "this", "to", "was",
    "we", "what", "when", "where", "which", "why", "will", "with", "you", "not", "use", "can",
    "should", "does", "our", "my", "me",
];

/// Lowercase words without stop words, crudely stemmed.
pub fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() >= 2)
        .map(str::to_lowercase)
        .filter(|w| !STOP.contains(&w.as_str()))
        .map(|w| stem(&w))
        .collect()
}

fn stem(w: &str) -> String {
    for suffix in [
        "ations", "ation", "ings", "ing", "ies", "ers", "ed", "es", "er", "ly", "s",
    ] {
        if let Some(base) = w.strip_suffix(suffix)
            && base.len() >= 3
        {
            return if suffix == "ies" {
                format!("{base}y")
            } else {
                base.to_string()
            };
        }
    }
    w.to_string()
}

fn fnv(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

impl HashEmbedder {
    pub fn new(dims: usize) -> Self {
        Self { dims: dims.max(16) }
    }

    fn one(&self, text: &str) -> Vec<f32> {
        let mut v = vec![0f32; self.dims];
        let ws = words(text);
        let mut add = |key: &str, weight: f32| {
            let h = fnv(key);
            let i = (h % self.dims as u64) as usize;
            let sign = if (h >> 63) == 0 { 1.0 } else { -1.0 };
            v[i] += sign * weight;
        };
        for w in &ws {
            add(w, 1.0);
        }
        for pair in ws.windows(2) {
            add(&format!("{} {}", pair[0], pair[1]), 0.5);
        }
        normalize(&mut v);
        v
    }
}

impl Embedder for HashEmbedder {
    fn name(&self) -> &str {
        "hash"
    }
    fn dims(&self) -> usize {
        self.dims
    }
    fn embed(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>, String> {
        Ok(texts.iter().map(|t| self.one(t)).collect())
    }
}

pub fn normalize(v: &mut [f32]) {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if n > 0.0 {
        for x in v.iter_mut() {
            *x /= n;
        }
    }
}

/// Cosine similarity of unit vectors.
pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

#[cfg(feature = "fastembed")]
pub use fast::FastEmbedder;

#[cfg(feature = "fastembed")]
mod fast {
    use std::path::Path;
    use std::sync::Mutex;

    use fastembed::{EmbeddingModel, TextEmbedding, TextInitOptions};

    use super::Embedder;

    /// all-MiniLM-L6-v2 through ONNX Runtime; the model is downloaded to `cache` once.
    pub struct FastEmbedder {
        model: Mutex<TextEmbedding>,
    }

    impl std::fmt::Debug for FastEmbedder {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("FastEmbedder")
        }
    }

    impl FastEmbedder {
        pub fn new(cache: &Path) -> Result<Self, String> {
            let opts = TextInitOptions::new(EmbeddingModel::AllMiniLML6V2)
                .with_cache_dir(cache.to_path_buf())
                .with_show_download_progress(false);
            let model = TextEmbedding::try_new(opts).map_err(|e| e.to_string())?;
            Ok(Self {
                model: Mutex::new(model),
            })
        }
    }

    impl Embedder for FastEmbedder {
        fn name(&self) -> &str {
            "all-MiniLM-L6-v2"
        }
        fn dims(&self) -> usize {
            384
        }
        fn embed(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>, String> {
            let mut model = self.model.lock().map_err(|e| e.to_string())?;
            let mut out = model
                .embed(texts.to_vec(), Some(64))
                .map_err(|e| e.to_string())?;
            for v in &mut out {
                super::normalize(v);
            }
            Ok(out)
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn similar_texts_score_higher() {
        let e = HashEmbedder::default();
        let v = e
            .embed(&[
                "Retry flaky network requests with backoff",
                "network request retries use exponential backoff",
                "The release checklist for mobile apps",
            ])
            .unwrap();
        let near = cosine(&v[0], &v[1]);
        let far = cosine(&v[0], &v[2]);
        assert!(near > 0.4, "{near}");
        assert!(far < 0.15, "{far}");
        assert!((cosine(&v[0], &v[0]) - 1.0).abs() < 1e-5);
        assert_eq!(words("The Parsers are parsing"), ["pars", "pars"]);
    }
}
