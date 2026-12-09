//! Machine Learning System for Content Identification and Organization.

pub mod audio_fingerprint;
pub mod content_classifier;
pub mod data_management;
pub mod feature_extraction;
pub mod hybrid_identifier;
pub mod inference;
pub mod model_versioning;
pub mod music_identification;
pub mod organizer;
pub mod pipeline;
pub mod self_learning;
pub mod training;
pub mod video_fingerprint;

pub use audio_fingerprint::{AudioFingerprint, AudioFingerprinter, FingerprintMatch};
pub use content_classifier::{ClassificationResult, ContentClassifier};
pub use data_management::{DataManager, DatasetStats, TrainingSample};
pub use hybrid_identifier::{HybridIdentifier, IdentificationResult, SignalConfidence};
pub use inference::{
    EpochStats, Layer, NeuralNetwork, TrainingConfig, TrainingHistory, build_audio_cnn, build_mlp,
};
pub use model_versioning::{ModelVersion, ModelVersioning};
pub use music_identification::{MusicIdentifier, MusicResult};
pub use pipeline::{ContentType, IdentificationSource, MlPipeline, PipelineConfig, PipelineResult};
pub use self_learning::{AccuracyMetrics, FeedbackEntry, SelfLearning, TrainingBatch};
pub use video_fingerprint::{VideoFingerprint, VideoFingerprinter, VideoMatch};
