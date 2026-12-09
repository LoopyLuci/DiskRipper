//! Content Classification Models.
//!
//! No trained genre model is bundled, so classification here is an honest
//! signal-based heuristic rather than a fabricated neural prediction:
//! - Audio: RMS energy and zero-crossing rate decide between silence /
//!   non-silent audio; genre is reported as `None` (unknown) instead of
//!   inventing a label. Confidence reflects how far the signal is from
//!   the silence floor, capped well below fingerprint-match confidence.
//! - Video: file extension (and existence) only.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::DiskRipperError;
use crate::ml::pipeline::ContentType;

/// Content classifier
pub struct ContentClassifier {
    model_dir: std::path::PathBuf,
}

/// Classification result
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClassificationResult {
    pub content_type: ContentType,
    pub confidence: f64,
    pub genre: Option<String>,
    pub sub_genre: Option<String>,
}

impl ContentClassifier {
    pub fn new(model_dir: &Path) -> Result<Self, DiskRipperError> {
        Ok(Self {
            model_dir: model_dir.to_path_buf(),
        })
    }

    /// Directory this classifier's (future) model files live in.
    pub fn model_dir(&self) -> &Path {
        &self.model_dir
    }

    /// Classify audio content from signal statistics.
    ///
    /// Returns Music for non-silent audio with a confidence derived from
    /// the signal-to-silence margin, Unknown for silence/empty audio.
    /// Genre is always None: no trained genre model is bundled.
    pub fn classify_audio(
        &self,
        audio_data: &[i16],
        _sample_rate: u32,
    ) -> Result<ClassificationResult, DiskRipperError> {
        if audio_data.is_empty() {
            return Ok(ClassificationResult {
                content_type: ContentType::Unknown,
                confidence: 0.0,
                genre: None,
                sub_genre: None,
            });
        }

        let n = audio_data.len() as f64;
        let mean_sq = audio_data
            .iter()
            .map(|&s| (s as f64) * (s as f64))
            .sum::<f64>()
            / n;
        let rms = mean_sq.sqrt();
        let zero_crossings = audio_data
            .windows(2)
            .filter(|w| (w[0] < 0) != (w[1] < 0))
            .count() as f64;
        let zcr = zero_crossings / n;

        // i16 RMS floors: digital silence is ~0; quiet speech/music sits
        // in the hundreds. Margin above the floor drives confidence.
        const SILENCE_RMS: f64 = 3.0;
        if rms <= SILENCE_RMS {
            return Ok(ClassificationResult {
                content_type: ContentType::Unknown,
                confidence: 0.3,
                genre: None,
                sub_genre: None,
            });
        }

        // Logarithmic margin: reaches ~0.35 extra by RMS 1000, capped.
        let margin = ((rms / SILENCE_RMS).ln() / 10.0).min(0.35);
        // A very low zero-crossing rate suggests a pure tone/DC rather
        // than programme audio; trim confidence slightly for that.
        let zcr_factor = if zcr < 0.001 { 0.85 } else { 1.0 };
        let confidence = (0.4 + margin) * zcr_factor;

        Ok(ClassificationResult {
            content_type: ContentType::Music,
            confidence: confidence.clamp(0.0, 0.75),
            genre: None,
            sub_genre: None,
        })
    }

    /// Classify video content by path extension and existence.
    pub fn classify_video(
        &self,
        video_path: &Path,
    ) -> Result<ClassificationResult, DiskRipperError> {
        let ext = video_path
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let is_video = matches!(
            ext.as_str(),
            "mp4" | "mkv" | "avi" | "mov" | "webm" | "m4v" | "ts" | "mpg" | "mpeg" | "wmv"
        );
        if !is_video {
            return Ok(ClassificationResult {
                content_type: ContentType::Unknown,
                confidence: 0.2,
                genre: None,
                sub_genre: None,
            });
        }
        Ok(ClassificationResult {
            content_type: ContentType::Movie,
            confidence: if video_path.exists() { 0.6 } else { 0.4 },
            genre: None,
            sub_genre: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn classifier() -> ContentClassifier {
        ContentClassifier::new(Path::new(".")).unwrap()
    }

    #[test]
    fn silence_is_unknown() {
        let result = classifier().classify_audio(&[0i16; 44100], 44100).unwrap();
        assert_eq!(result.content_type, ContentType::Unknown);
        assert!(result.confidence < 0.5);
    }

    #[test]
    fn empty_audio_is_unknown_zero() {
        let result = classifier().classify_audio(&[], 44100).unwrap();
        assert_eq!(result.content_type, ContentType::Unknown);
        assert_eq!(result.confidence, 0.0);
    }

    #[test]
    fn tone_is_music_with_moderate_confidence_and_no_invented_genre() {
        let audio: Vec<i16> = (0..44100)
            .map(|i| {
                let t = i as f64 / 44100.0;
                ((t * 440.0 * 2.0 * std::f64::consts::PI).sin() * 8000.0) as i16
            })
            .collect();
        let result = classifier().classify_audio(&audio, 44100).unwrap();
        assert_eq!(result.content_type, ContentType::Music);
        assert!(result.genre.is_none());
        assert!(result.confidence > 0.45 && result.confidence <= 0.75);
    }

    #[test]
    fn video_extension_classification() {
        let c = classifier();
        let movie = c.classify_video(Path::new("does-not-exist.mp4")).unwrap();
        assert_eq!(movie.content_type, ContentType::Movie);
        let other = c.classify_video(Path::new("notes.txt")).unwrap();
        assert_eq!(other.content_type, ContentType::Unknown);
    }
}
