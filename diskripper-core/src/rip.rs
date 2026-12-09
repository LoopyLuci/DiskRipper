use std::path::Path;
use std::sync::Arc;
use tokio::sync::Mutex;
use tracing::error;

use crate::disc::{DiscAnalyzer, DiscInfo, PlatformDiscAnalyzer};
use crate::drive::{DriveInfo, DriveScanner, PlatformDriveScanner};
use crate::error::DiskRipperError;
use crate::extract::Extractor;
use crate::image::Imager;
use crate::job::{JobManager, JobStatus};
use crate::ml;
use crate::types::*;

pub struct RipEngine {
    drive_scanner: PlatformDriveScanner,
    disc_analyzer: PlatformDiscAnalyzer,
    job_manager: Arc<JobManager>,
    active_jobs: Arc<Mutex<Vec<JobId>>>,
    pub ml_pipeline: Arc<ml::pipeline::MlPipeline>,
    pub organizer: Arc<ml::organizer::SmartOrganizer>,
}

impl RipEngine {
    pub fn new() -> Self {
        let dirs = directories::ProjectDirs::from("com", "diskripper", "DiskRipper")
            .expect("Failed to determine project dirs");
        let model_dir = dirs.data_dir().join("ml_models");
        let feedback_dir = dirs.data_dir().join("feedback");
        let output_dir = dirs.data_dir().join("organized");

        let pipeline = ml::pipeline::MlPipeline::new(ml::pipeline::PipelineConfig {
            model_dir: model_dir.clone(),
            data_dir: model_dir.join("data"),
            feedback_dir: feedback_dir.clone(),
            enable_self_learning: true,
            confidence_threshold: 0.7,
            max_batch_size: 32,
            enable_gpu: false,
        })
        .expect("Failed to create ML pipeline");
        let organizer = ml::organizer::SmartOrganizer::new(&output_dir);

        let job_manager = Arc::new(JobManager::new());
        // Persist jobs so other processes (CLI polling a GUI-started rip,
        // MCP server) can see status. Loading does not mutate statuses.
        job_manager.set_persist_path(dirs.data_dir().join("jobs.json"));

        Self {
            drive_scanner: PlatformDriveScanner::new(),
            disc_analyzer: PlatformDiscAnalyzer::new(),
            job_manager,
            active_jobs: Arc::new(Mutex::new(Vec::new())),
            ml_pipeline: Arc::new(pipeline),
            organizer: Arc::new(organizer),
        }
    }

    pub fn drives(&self) -> Vec<DriveInfo> {
        self.drive_scanner.scan_drives()
    }

    pub fn analyze_drive(&self, drive_id: &str) -> Result<DiscInfo, DiskRipperError> {
        let drive = self
            .drive_scanner
            .get_drive(drive_id)
            .ok_or_else(|| DiskRipperError::DriveNotFound(drive_id.to_string()))?;
        self.disc_analyzer.analyze(drive.raw_path())
    }

    pub fn job_manager(&self) -> Arc<JobManager> {
        self.job_manager.clone()
    }

    /// Identify audio content using ML
    pub fn identify_audio(
        &self,
        audio_data: &[i16],
        sample_rate: u32,
    ) -> Result<ml::pipeline::PipelineResult, DiskRipperError> {
        self.ml_pipeline.identify_audio(audio_data, sample_rate)
    }

    /// Seed the local music database with a known WAV's samples so future
    /// identification can recognise that track. Returns the fingerprint hash.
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
        self.ml_pipeline.add_music_entry(
            audio_data,
            sample_rate,
            title,
            artist,
            album,
            genre,
            year,
            track_number,
        )
    }

    /// Number of tracks in the user-seeded local music database.
    pub fn local_music_entry_count(&self) -> usize {
        self.ml_pipeline.local_music_entry_count()
    }

    /// Organize a ripped file using ML identification
    pub fn organize_file(
        &self,
        file_path: &Path,
        identification: &ml::pipeline::PipelineResult,
    ) -> Result<ml::organizer::OrganizationResult, DiskRipperError> {
        self.organizer.organize(file_path, identification)
    }

    /// Extract features from audio for ML training
    pub fn extract_audio_features(
        &self,
        audio_data: &[i16],
        sample_rate: u32,
    ) -> Result<ml::feature_extraction::Features, DiskRipperError> {
        ml::feature_extraction::AudioFeatureExtractor::extract(audio_data, sample_rate)
    }

    /// Submit feedback for ML training
    pub fn submit_feedback(
        &self,
        feedback: ml::self_learning::FeedbackEntry,
    ) -> Result<(), DiskRipperError> {
        let feedback_dir = self.ml_pipeline.config.feedback_dir.clone();
        std::fs::create_dir_all(&feedback_dir)
            .map_err(|e| DiskRipperError::Io(format!("Failed to create feedback dir: {}", e)))?;

        let path = feedback_dir.join(format!("feedback_{}.json", feedback.id));
        let json = serde_json::to_string_pretty(&feedback)
            .map_err(|e| DiskRipperError::Io(format!("Failed to serialize feedback: {}", e)))?;
        std::fs::write(&path, json)
            .map_err(|e| DiskRipperError::Io(format!("Failed to write feedback: {}", e)))?;

        Ok(())
    }

    pub async fn start_image_rip(
        &self,
        drive_id: &str,
        output_path: &Path,
        options: ImageOptions,
    ) -> Result<JobId, DiskRipperError> {
        let drive = self
            .drive_scanner
            .get_drive(drive_id)
            .ok_or_else(|| DiskRipperError::DriveNotFound(drive_id.to_string()))?;
        let mut disc_info = self.disc_analyzer.analyze(drive.raw_path())?;

        if let Some(actual_size) = self.disc_analyzer.get_disc_size(drive.raw_path())
            && actual_size > 0
        {
            disc_info.total_size = actual_size;
            disc_info.free_size = actual_size;
        }

        let job_id =
            self.job_manager
                .create_job(format!("Rip {} to {}", drive_id, output_path.display()));
        self.job_manager.set_status(&job_id, JobStatus::Running)?;

        let jm = self.job_manager.clone();
        let jid = job_id.clone();
        let active = self.active_jobs.clone();
        let drive_path = drive.raw_path().to_string();
        let out = output_path.to_path_buf();
        let total = disc_info.total_size;
        let cancel_token = jm.get_cancellation_token(&job_id).unwrap_or_default();

        tokio::spawn(async move {
            active.lock().await.push(jid.clone());

            if cancel_token.is_cancelled() {
                let _ = jm.set_status(&jid, JobStatus::Cancelled);
                active.lock().await.retain(|id| id != &jid);
                return;
            }

            let engine = Imager::new(jm.clone(), jid.clone(), drive_path, out, total, options);
            if let Err(e) = engine.run().await {
                error!(job_id = %jid, error = %e, "Image rip failed");
                let _ = jm.set_error(&jid, e.to_string());
            }
            active.lock().await.retain(|id| id != &jid);
        });

        Ok(job_id)
    }

    pub async fn start_extraction(
        &self,
        drive_id: &str,
        output_path: &Path,
        options: ExtractOptions,
    ) -> Result<JobId, DiskRipperError> {
        let drive = self
            .drive_scanner
            .get_drive(drive_id)
            .ok_or_else(|| DiskRipperError::DriveNotFound(drive_id.to_string()))?;

        let job_id = self.job_manager.create_job(format!(
            "Extract {} to {}",
            drive_id,
            output_path.display()
        ));
        self.job_manager.set_status(&job_id, JobStatus::Running)?;

        let jm = self.job_manager.clone();
        let jid = job_id.clone();
        let active = self.active_jobs.clone();
        let drive_path = drive.raw_path().to_string();
        let mount_path = drive.mounted_path().map(std::path::PathBuf::from);
        let out = output_path.to_path_buf();

        tokio::spawn(async move {
            active.lock().await.push(jid.clone());

            let extractor = Extractor::new_with_mount(
                jm.clone(),
                jid.clone(),
                drive_path,
                out,
                options,
                mount_path,
            );
            if let Err(e) = extractor.run().await {
                error!(job_id = %jid, error = %e, "Extraction failed");
                let _ = jm.set_error(&jid, e.to_string());
            }
            active.lock().await.retain(|id| id != &jid);
        });

        Ok(job_id)
    }

    pub async fn cancel_job(&self, job_id: &JobId) -> Result<(), DiskRipperError> {
        // Cancels the token as well as setting the status, so cooperative
        // loops (Imager) actually stop.
        self.job_manager.cancel_job(job_id)
    }
}

impl Default for RipEngine {
    fn default() -> Self {
        Self::new()
    }
}
