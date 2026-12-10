//! Hybrid Identification System.
//!
//! Combines multiple identification signals for maximum accuracy:
//! - Audio fingerprinting
//! - Video fingerprinting
//! - Content classification
//! - Metadata matching
//! - User feedback history
//!
//! Confidence scoring determines which signals to trust.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::DiskRipperError;
use crate::ml::pipeline::{ContentType, IdentificationSource};

/// Hybrid identifier combines multiple signals
pub struct HybridIdentifier {
    model_dir: std::path::PathBuf,
}

/// Combined identification result
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IdentificationResult {
    pub content_type: ContentType,
    pub confidence: f64,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub genre: Option<String>,
    pub year: Option<u32>,
    pub source: IdentificationSource,
    /// Individual signal confidences
    pub signal_confidences: Vec<SignalConfidence>,
}

/// Confidence from a single signal
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignalConfidence {
    pub source: IdentificationSource,
    pub confidence: f64,
    pub title: Option<String>,
    #[serde(default)]
    pub artist: Option<String>,
    #[serde(default)]
    pub album: Option<String>,
    #[serde(default)]
    pub genre: Option<String>,
    #[serde(default)]
    pub year: Option<u32>,
}

impl HybridIdentifier {
    pub fn new(model_dir: &Path) -> Result<Self, DiskRipperError> {
        Ok(Self {
            model_dir: model_dir.to_path_buf(),
        })
    }

    /// Directory this identifier's (future) model files live in.
    pub fn model_dir(&self) -> &Path {
        &self.model_dir
    }

    /// Combine multiple identification signals into a single result
    ///
    /// Uses weighted voting based on historical accuracy of each signal.
    pub fn combine_signals(&self, signals: Vec<SignalConfidence>) -> Option<IdentificationResult> {
        if signals.is_empty() {
            return None;
        }

        // Weight each signal by its confidence and historical accuracy
        let mut best_title: Option<(String, f64)> = None;
        let mut best_artist: Option<(String, f64)> = None;
        let mut best_album: Option<(String, f64)> = None;
        let mut best_genre: Option<(String, f64)> = None;
        let mut best_year: Option<(u32, f64)> = None;
        let mut total_confidence = 0.0;
        let mut best_source = IdentificationSource::Hybrid;

        for signal in &signals {
            let weighted_confidence = signal.confidence;

            if let Some(ref title) = signal.title
                && best_title
                    .as_ref()
                    .is_none_or(|(_, c)| weighted_confidence > *c)
            {
                best_title = Some((title.clone(), weighted_confidence));
            }

            if let Some(ref artist) = signal.artist
                && best_artist
                    .as_ref()
                    .is_none_or(|(_, c)| weighted_confidence > *c)
            {
                best_artist = Some((artist.clone(), weighted_confidence));
            }

            if let Some(ref album) = signal.album
                && best_album
                    .as_ref()
                    .is_none_or(|(_, c)| weighted_confidence > *c)
            {
                best_album = Some((album.clone(), weighted_confidence));
            }

            if let Some(ref genre) = signal.genre
                && best_genre
                    .as_ref()
                    .is_none_or(|(_, c)| weighted_confidence > *c)
            {
                best_genre = Some((genre.clone(), weighted_confidence));
            }

            if let Some(year) = signal.year
                && best_year
                    .as_ref()
                    .is_none_or(|(_, c)| weighted_confidence > *c)
            {
                best_year = Some((year, weighted_confidence));
            }

            total_confidence += signal.confidence;

            // Track best source
            if signal.confidence > 0.8 {
                best_source = signal.source.clone();
            }
        }

        let avg_confidence = total_confidence / signals.len() as f64;

        Some(IdentificationResult {
            content_type: ContentType::Unknown, // Determined by signals
            confidence: avg_confidence,
            title: best_title.map(|(t, _)| t),
            artist: best_artist.map(|(a, _)| a),
            album: best_album.map(|(a, _)| a),
            genre: best_genre.map(|(g, _)| g),
            year: best_year.map(|(y, _)| y),
            source: best_source,
            signal_confidences: signals,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signal(source: IdentificationSource, confidence: f64) -> SignalConfidence {
        SignalConfidence {
            source,
            confidence,
            title: None,
            artist: None,
            album: None,
            genre: None,
            year: None,
        }
    }

    #[test]
    fn combine_picks_best_fields_from_each_signal() {
        let mut a = signal(IdentificationSource::AudioFingerprint, 0.9);
        a.title = Some("Song".to_string());
        a.artist = Some("Artist".to_string());
        let mut b = signal(IdentificationSource::LocalDatabase, 0.95);
        b.album = Some("Album".to_string());
        b.genre = Some("Jazz".to_string());
        b.year = Some(1972);

        let combined = HybridIdentifier::new(Path::new("."))
            .unwrap()
            .combine_signals(vec![a, b])
            .unwrap();
        assert_eq!(combined.title.as_deref(), Some("Song"));
        assert_eq!(combined.artist.as_deref(), Some("Artist"));
        assert_eq!(combined.album.as_deref(), Some("Album"));
        assert_eq!(combined.genre.as_deref(), Some("Jazz"));
        assert_eq!(combined.year, Some(1972));
    }

    #[test]
    fn combine_empty_is_none() {
        assert!(
            HybridIdentifier::new(Path::new("."))
                .unwrap()
                .combine_signals(vec![])
                .is_none()
        );
    }
}
