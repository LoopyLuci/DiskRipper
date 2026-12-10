//! Core ML Pipeline.
//!
//! Provides the main interface for training and inference across all ML models.

use std::path::Path;

use serde::{Deserialize, Serialize};
use tracing::info;

use crate::error::DiskRipperError;

/// ML Pipeline configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PipelineConfig {
    /// Directory for model storage
    pub model_dir: std::path::PathBuf,
    /// Directory for training data
    pub data_dir: std::path::PathBuf,
    /// Directory for user feedback
    pub feedback_dir: std::path::PathBuf,
    /// Enable self-learning from user feedback
    pub enable_self_learning: bool,
    /// Minimum confidence threshold for predictions
    pub confidence_threshold: f64,
    /// Maximum batch size for inference
    pub max_batch_size: usize,
    /// Enable GPU acceleration if available
    pub enable_gpu: bool,
}

impl Default for PipelineConfig {
    fn default() -> Self {
        Self {
            model_dir: std::path::PathBuf::from("./models"),
            data_dir: std::path::PathBuf::from("./data"),
            feedback_dir: std::path::PathBuf::from("./feedback"),
            enable_self_learning: true,
            confidence_threshold: 0.7,
            max_batch_size: 32,
            enable_gpu: false,
        }
    }
}

/// Main ML Pipeline
pub struct MlPipeline {
    pub config: PipelineConfig,
    // Sub-models
    pub audio_fingerprinter: crate::ml::audio_fingerprint::AudioFingerprinter,
    pub music_identifier: crate::ml::music_identification::MusicIdentifier,
    pub video_fingerprinter: crate::ml::video_fingerprint::VideoFingerprinter,
    pub content_classifier: crate::ml::content_classifier::ContentClassifier,
    pub hybrid_identifier: crate::ml::hybrid_identifier::HybridIdentifier,
}

/// Result from ML pipeline inference
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PipelineResult {
    /// Identified content type
    pub content_type: ContentType,
    /// Confidence score (0.0 - 1.0)
    pub confidence: f64,
    /// Identified title
    pub title: Option<String>,
    /// Identified artist/creator
    pub artist: Option<String>,
    /// Identified album/series
    pub album: Option<String>,
    /// Genre classification
    pub genre: Option<String>,
    /// Year of release
    pub year: Option<u32>,
    /// Additional metadata
    pub metadata: std::collections::HashMap<String, String>,
    /// Source of identification (which model)
    pub source: IdentificationSource,
}

/// Content type classification
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum ContentType {
    Music,
    Movie,
    TvShow,
    Software,
    Game,
    Data,
    Unknown,
}

/// Source of identification
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum IdentificationSource {
    AudioFingerprint,
    /// Matched against the user-seeded local music database.
    LocalDatabase,
    MusicBrainz,
    VideoFingerprint,
    Tmdb,
    ContentClassifier,
    Hybrid,
    UserProvided,
}

impl MlPipeline {
    /// Initialize the ML pipeline
    pub fn new(config: PipelineConfig) -> Result<Self, DiskRipperError> {
        info!("Initializing ML pipeline");

        // Create directories
        std::fs::create_dir_all(&config.model_dir)
            .map_err(|e| DiskRipperError::Io(format!("Failed to create model dir: {}", e)))?;
        std::fs::create_dir_all(&config.data_dir)
            .map_err(|e| DiskRipperError::Io(format!("Failed to create data dir: {}", e)))?;
        std::fs::create_dir_all(&config.feedback_dir)
            .map_err(|e| DiskRipperError::Io(format!("Failed to create feedback dir: {}", e)))?;

        Ok(Self {
            config: config.clone(),
            audio_fingerprinter: crate::ml::audio_fingerprint::AudioFingerprinter::new(
                &config.model_dir,
            )?,
            music_identifier: crate::ml::music_identification::MusicIdentifier::new(
                &config.model_dir,
            )?,
            video_fingerprinter: crate::ml::video_fingerprint::VideoFingerprinter::new(
                &config.model_dir,
            )?,
            content_classifier: crate::ml::content_classifier::ContentClassifier::new(
                &config.model_dir,
            )?,
            hybrid_identifier: crate::ml::hybrid_identifier::HybridIdentifier::new(
                &config.model_dir,
            )?,
        })
    }

    /// Identify audio content.
    ///
    /// Order: (1) fingerprint match against the local fingerprint DB,
    /// (2) exact hash hit in the user-seeded music database,
    /// (3) hybrid combination when both weak signals exist,
    /// (4) signal-based content classification (no title/artist claimed).
    pub fn identify_audio(
        &self,
        audio_data: &[i16],
        sample_rate: u32,
    ) -> Result<PipelineResult, DiskRipperError> {
        let fingerprint = self.audio_fingerprinter.generate(audio_data, sample_rate)?;
        let fp_match = self.audio_fingerprinter.match_fingerprint(&fingerprint);
        let db_match = self.music_identifier.identify(fingerprint.hash);
        let threshold = self.config.confidence_threshold;

        if let Some(m) = &fp_match
            && m.confidence >= threshold
        {
            return Ok(PipelineResult {
                content_type: ContentType::Music,
                confidence: m.confidence,
                title: m.title.clone(),
                artist: m.artist.clone(),
                album: m.album.clone(),
                genre: None,
                year: None,
                metadata: std::collections::HashMap::new(),
                source: IdentificationSource::AudioFingerprint,
            });
        }

        if let Some(m) = &db_match
            && m.confidence >= threshold
        {
            return Ok(PipelineResult {
                content_type: ContentType::Music,
                confidence: m.confidence,
                title: Some(m.title.clone()),
                artist: Some(m.artist.clone()),
                album: Some(m.album.clone()),
                genre: m.genre.clone(),
                year: m.year,
                metadata: std::collections::HashMap::new(),
                source: IdentificationSource::LocalDatabase,
            });
        }

        // Both weak signals present: combine them before falling back.
        let mut signals: Vec<crate::ml::hybrid_identifier::SignalConfidence> = Vec::new();
        if let Some(m) = &fp_match {
            signals.push(crate::ml::hybrid_identifier::SignalConfidence {
                source: IdentificationSource::AudioFingerprint,
                confidence: m.confidence,
                title: m.title.clone(),
                artist: m.artist.clone(),
                album: m.album.clone(),
                genre: None,
                year: None,
            });
        }
        if let Some(m) = &db_match {
            signals.push(crate::ml::hybrid_identifier::SignalConfidence {
                source: IdentificationSource::LocalDatabase,
                confidence: m.confidence,
                title: Some(m.title.clone()),
                artist: Some(m.artist.clone()),
                album: Some(m.album.clone()),
                genre: m.genre.clone(),
                year: m.year,
            });
        }
        if signals.len() >= 2
            && let Some(combined) = self.hybrid_identifier.combine_signals(signals)
            && combined.confidence >= threshold
        {
            return Ok(PipelineResult {
                content_type: ContentType::Music,
                confidence: combined.confidence,
                title: combined.title,
                artist: combined.artist,
                album: combined.album,
                genre: combined.genre,
                year: combined.year,
                metadata: std::collections::HashMap::new(),
                source: IdentificationSource::Hybrid,
            });
        }

        let classification = self
            .content_classifier
            .classify_audio(audio_data, sample_rate)?;

        Ok(PipelineResult {
            content_type: classification.content_type,
            confidence: classification.confidence,
            title: None,
            artist: None,
            album: None,
            genre: classification.genre,
            year: None,
            metadata: std::collections::HashMap::new(),
            source: IdentificationSource::ContentClassifier,
        })
    }

    /// Seed the local music database with a known track. The fingerprint
    /// is generated from `audio_data` and stored by hash. Returns the
    /// fingerprint hash. This is the supported way to teach the local
    /// identifier new music (CLI `ml-add`, GUI, MCP `ml_add`).
    #[allow(clippy::too_many_arguments)]
    pub fn add_music_entry(
        &self,
        audio_data: &[i16],
        sample_rate: u32,
        title: &str,
        artist: &str,
        album: &str,
        genre: Option<&str>,
        year: Option<u32>,
        track_number: Option<u8>,
    ) -> Result<u64, DiskRipperError> {
        let fingerprint = self.audio_fingerprinter.generate(audio_data, sample_rate)?;
        self.music_identifier.add_entry(
            fingerprint.hash,
            title,
            artist,
            album,
            genre,
            year,
            track_number,
            fingerprint.duration,
        )?;
        info!(
            hash = fingerprint.hash,
            title = title,
            artist = artist,
            "Added seeded music entry"
        );
        Ok(fingerprint.hash)
    }

    /// Number of tracks in the user-seeded local music database.
    pub fn local_music_entry_count(&self) -> usize {
        self.music_identifier.entry_count()
    }

    /// Identify video content
    pub fn identify_video(&self, video_path: &Path) -> Result<PipelineResult, DiskRipperError> {
        // Step 1: Generate video fingerprint
        let fingerprint = self.video_fingerprinter.generate(video_path)?;

        // Step 2: Try to match against known fingerprints
        if let Some(match_result) = self.video_fingerprinter.match_fingerprint(&fingerprint)
            && match_result.confidence >= self.config.confidence_threshold
        {
            return Ok(PipelineResult {
                content_type: ContentType::Movie,
                confidence: match_result.confidence,
                title: match_result.title,
                artist: None,
                album: None,
                genre: None,
                year: None,
                metadata: std::collections::HashMap::new(),
                source: IdentificationSource::VideoFingerprint,
            });
        }

        // Step 3: Fall back to content classifier
        let classification = self.content_classifier.classify_video(video_path)?;

        Ok(PipelineResult {
            content_type: classification.content_type,
            confidence: classification.confidence,
            title: None,
            artist: None,
            album: None,
            genre: classification.genre,
            year: None,
            metadata: std::collections::HashMap::new(),
            source: IdentificationSource::ContentClassifier,
        })
    }

    /// Provide user feedback to improve models
    pub fn provide_feedback(
        &self,
        result: &PipelineResult,
        correct_title: &str,
        correct_artist: Option<&str>,
    ) -> Result<(), DiskRipperError> {
        if !self.config.enable_self_learning {
            return Ok(());
        }

        let feedback = UserFeedback {
            original_result: result.clone(),
            correct_title: correct_title.to_string(),
            correct_artist: correct_artist.map(|s| s.to_string()),
            timestamp: chrono::Utc::now(),
        };

        // Save feedback for future training
        let feedback_path = self
            .config
            .feedback_dir
            .join(format!("feedback_{}.json", chrono::Utc::now().timestamp()));

        let json = serde_json::to_string_pretty(&feedback)
            .map_err(|e| DiskRipperError::Io(format!("Failed to serialize feedback: {}", e)))?;

        std::fs::write(&feedback_path, json)
            .map_err(|e| DiskRipperError::Io(format!("Failed to save feedback: {}", e)))?;

        info!("Saved user feedback to {:?}", feedback_path);
        Ok(())
    }
}

/// User feedback for self-learning
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserFeedback {
    pub original_result: PipelineResult,
    pub correct_title: String,
    pub correct_artist: Option<String>,
    pub timestamp: chrono::DateTime<chrono::Utc>,
}
