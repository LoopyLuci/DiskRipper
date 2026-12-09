use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast;
use tracing::info;

use crate::error::DiskRipperError;
pub use crate::types::JobId;
use crate::types::*;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Job {
    pub id: JobId,
    pub name: String,
    pub status: JobStatus,
    pub progress: ProgressInfo,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
    pub error: Option<String>,
    /// Optional terminal result (verification report, organization info, ...).
    #[serde(default)]
    pub result: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum JobStatus {
    Queued,
    Running,
    Paused,
    Completed,
    Failed,
    Cancelled,
}

impl std::fmt::Display for JobStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            JobStatus::Queued => write!(f, "Queued"),
            JobStatus::Running => write!(f, "Running"),
            JobStatus::Paused => write!(f, "Paused"),
            JobStatus::Completed => write!(f, "Completed"),
            JobStatus::Failed => write!(f, "Failed"),
            JobStatus::Cancelled => write!(f, "Cancelled"),
        }
    }
}

pub type JobUpdateSender = broadcast::Sender<ProgressInfo>;
pub type JobUpdateReceiver = broadcast::Receiver<ProgressInfo>;

/// Event emitted when job status changes
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobEvent {
    pub job_id: String,
    pub event_type: JobEventType,
    pub progress: Option<ProgressInfo>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum JobEventType {
    Started,
    Progress,
    Completed,
    Failed,
    Cancelled,
}

pub struct JobManager {
    jobs: Arc<Mutex<HashMap<JobId, Job>>>,
    update_channels: Arc<Mutex<HashMap<JobId, JobUpdateSender>>>,
    cancellation_tokens: Arc<Mutex<HashMap<JobId, tokio_util::sync::CancellationToken>>>,
    event_sender: broadcast::Sender<JobEvent>,
    /// Optional on-disk snapshot (jobs.json). When set, every mutation is
    /// persisted so a job started in one process (GUI) is visible to
    /// another (CLI `list-jobs` / `job-status`). Last writer wins if two
    /// processes mutate concurrently.
    persist_path: Arc<Mutex<Option<std::path::PathBuf>>>,
}

impl JobManager {
    pub fn new() -> Self {
        let (event_sender, _) = broadcast::channel(256);
        Self {
            jobs: Arc::new(Mutex::new(HashMap::new())),
            update_channels: Arc::new(Mutex::new(HashMap::new())),
            cancellation_tokens: Arc::new(Mutex::new(HashMap::new())),
            event_sender,
            persist_path: Arc::new(Mutex::new(None)),
        }
    }

    /// Point persistence at `path` and load any existing snapshot there.
    /// Loading never alters job statuses: a bystander process (e.g. a
    /// read-only `list-jobs`) must not flip a job another process owns.
    pub fn set_persist_path(&self, path: std::path::PathBuf) {
        *self.persist_path.lock().unwrap() = Some(path.clone());
        if let Err(e) = self.load_persisted(&path) {
            tracing::warn!(path = %path.display(), error = %e, "failed to load persisted jobs");
        }
    }

    /// Load jobs from a JSON snapshot written by `persist`. Missing file
    /// is not an error. Loaded jobs get fresh update channels/tokens.
    pub fn load_persisted(&self, path: &std::path::Path) -> Result<(), DiskRipperError> {
        if !path.exists() {
            return Ok(());
        }
        let content = std::fs::read_to_string(path)
            .map_err(|e| DiskRipperError::Io(format!("read jobs snapshot: {}", e)))?;
        if content.trim().is_empty() {
            return Ok(());
        }
        let jobs: Vec<Job> = serde_json::from_str(&content)
            .map_err(|e| DiskRipperError::Io(format!("parse jobs snapshot: {}", e)))?;
        let mut map = self.jobs.lock().unwrap();
        let mut channels = self.update_channels.lock().unwrap();
        let mut tokens = self.cancellation_tokens.lock().unwrap();
        for job in jobs {
            let id = job.id.clone();
            if let std::collections::hash_map::Entry::Vacant(entry) = map.entry(id.clone()) {
                let cancelled = job.status == JobStatus::Cancelled;
                let token = tokio_util::sync::CancellationToken::new();
                if cancelled {
                    token.cancel();
                }
                tokens.insert(id.clone(), token);
                let (tx, _) = broadcast::channel(256);
                channels.insert(id.clone(), tx);
                entry.insert(job);
            }
        }
        Ok(())
    }

    /// Snapshot all jobs to the configured persist path, if any.
    /// Failures are logged, not propagated: progress reporting must never
    /// fail a rip just because the snapshot could not be written.
    fn persist(&self) {
        let path = self.persist_path.lock().unwrap().clone();
        let Some(path) = path else { return };
        let snapshot = {
            let map = self.jobs.lock().unwrap();
            let mut jobs: Vec<_> = map.values().cloned().collect();
            jobs.sort_by_key(|a| std::cmp::Reverse(a.created_at));
            jobs
        };
        match serde_json::to_string_pretty(&snapshot) {
            Ok(json) => {
                if let Some(parent) = path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                // Write via a temp file + rename so a crash mid-write
                // cannot leave a truncated snapshot.
                let tmp = path.with_extension("json.tmp");
                if std::fs::write(&tmp, json).is_ok() {
                    let _ = std::fs::rename(&tmp, &path);
                }
            }
            Err(e) => tracing::warn!(error = %e, "failed to serialize jobs snapshot"),
        }
    }

    pub fn create_job(&self, name: impl Into<String>) -> JobId {
        let id = JobId::new();
        let now = chrono::Utc::now();
        let job = Job {
            id: id.clone(),
            name: name.into(),
            status: JobStatus::Queued,
            progress: ProgressInfo {
                job_id: id.clone(),
                phase: Phase::Idle,
                bytes_processed: 0,
                bytes_total: 0,
                files_processed: 0,
                files_total: 0,
                speed_bytes_per_sec: 0.0,
                eta_seconds: None,
                started_at: now,
                updated_at: now,
            },
            created_at: now,
            updated_at: now,
            error: None,
            result: None,
        };

        let (tx, _) = broadcast::channel(256);
        let cancel_token = tokio_util::sync::CancellationToken::new();

        self.jobs.lock().unwrap().insert(id.clone(), job);
        self.update_channels.lock().unwrap().insert(id.clone(), tx);
        self.cancellation_tokens
            .lock()
            .unwrap()
            .insert(id.clone(), cancel_token);

        info!(job_id = %id, "Created job");
        self.persist();
        id
    }

    pub fn get_job(&self, id: &JobId) -> Option<Job> {
        self.jobs.lock().unwrap().get(id).cloned()
    }

    pub fn get_status(&self, id: &JobId) -> JobStatus {
        self.jobs
            .lock()
            .unwrap()
            .get(id)
            .map(|j| j.status.clone())
            .unwrap_or(JobStatus::Failed)
    }

    pub fn list_jobs(&self) -> Vec<Job> {
        let mut jobs: Vec<_> = self.jobs.lock().unwrap().values().cloned().collect();
        jobs.sort_by_key(|a| std::cmp::Reverse(a.created_at));
        jobs
    }

    pub fn update_progress(
        &self,
        id: &JobId,
        progress: ProgressInfo,
    ) -> Result<(), DiskRipperError> {
        {
            let mut jobs = self.jobs.lock().unwrap();
            let job = jobs
                .get_mut(id)
                .ok_or_else(|| DiskRipperError::JobNotFound(id.to_string()))?;
            job.progress = progress.clone();
            job.updated_at = chrono::Utc::now();
        }

        if let Some(tx) = self.update_channels.lock().unwrap().get(id) {
            let _ = tx.send(progress.clone());
        }

        let _ = self.event_sender.send(JobEvent {
            job_id: id.to_string(),
            event_type: JobEventType::Progress,
            progress: Some(progress),
            error: None,
        });

        self.persist();
        Ok(())
    }

    pub fn set_status(&self, id: &JobId, status: JobStatus) -> Result<(), DiskRipperError> {
        let (event_type, progress, error) = {
            let mut jobs = self.jobs.lock().unwrap();
            let job = jobs
                .get_mut(id)
                .ok_or_else(|| DiskRipperError::JobNotFound(id.to_string()))?;
            job.status = status.clone();
            job.updated_at = chrono::Utc::now();
            let event_type = match status {
                JobStatus::Running => Some(JobEventType::Started),
                JobStatus::Completed => Some(JobEventType::Completed),
                JobStatus::Failed => Some(JobEventType::Failed),
                JobStatus::Cancelled => Some(JobEventType::Cancelled),
                _ => None,
            };
            (event_type, job.progress.clone(), job.error.clone())
        };

        if let Some(event_type) = event_type {
            let _ = self.event_sender.send(JobEvent {
                job_id: id.to_string(),
                event_type,
                progress: Some(progress),
                error,
            });
        }

        self.persist();
        Ok(())
    }

    pub fn set_error(&self, id: &JobId, error: impl Into<String>) -> Result<(), DiskRipperError> {
        let (progress, err) = {
            let mut jobs = self.jobs.lock().unwrap();
            let job = jobs
                .get_mut(id)
                .ok_or_else(|| DiskRipperError::JobNotFound(id.to_string()))?;
            job.error = Some(error.into());
            job.status = JobStatus::Failed;
            job.updated_at = chrono::Utc::now();
            (job.progress.clone(), job.error.clone())
        };

        let _ = self.event_sender.send(JobEvent {
            job_id: id.to_string(),
            event_type: JobEventType::Failed,
            progress: Some(progress),
            error: err,
        });

        self.persist();
        Ok(())
    }

    pub fn subscribe(&self, id: &JobId) -> Option<JobUpdateReceiver> {
        self.update_channels
            .lock()
            .unwrap()
            .get(id)
            .map(|tx| tx.subscribe())
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<JobEvent> {
        self.event_sender.subscribe()
    }

    pub fn remove_job(&self, id: &JobId) -> Result<(), DiskRipperError> {
        self.jobs
            .lock()
            .unwrap()
            .remove(id)
            .ok_or_else(|| DiskRipperError::JobNotFound(id.to_string()))?;
        self.update_channels.lock().unwrap().remove(id);
        self.cancellation_tokens.lock().unwrap().remove(id);
        self.persist();
        Ok(())
    }

    pub fn set_result(&self, id: &JobId, result: serde_json::Value) -> Result<(), DiskRipperError> {
        {
            let mut jobs = self.jobs.lock().unwrap();
            let job = jobs
                .get_mut(id)
                .ok_or_else(|| DiskRipperError::JobNotFound(id.to_string()))?;
            job.result = Some(result);
            job.updated_at = chrono::Utc::now();
        }
        self.persist();
        Ok(())
    }

    pub fn cancel_job(&self, id: &JobId) -> Result<(), DiskRipperError> {
        if let Some(token) = self.cancellation_tokens.lock().unwrap().get(id) {
            token.cancel();
        }
        self.set_status(id, JobStatus::Cancelled)
    }

    pub fn get_cancellation_token(
        &self,
        id: &JobId,
    ) -> Option<tokio_util::sync::CancellationToken> {
        self.cancellation_tokens.lock().unwrap().get(id).cloned()
    }

    pub fn is_cancelled(&self, id: &JobId) -> bool {
        self.cancellation_tokens
            .lock()
            .unwrap()
            .get(id)
            .map(|t| t.is_cancelled())
            .unwrap_or(true)
    }
}

impl Default for JobManager {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod persistence_tests {
    use super::*;

    #[test]
    fn persisted_jobs_survive_round_trip() {
        let dir = std::env::temp_dir().join(format!("diskripper-jobs-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("jobs.json");

        let jm = JobManager::new();
        jm.set_persist_path(path.clone());
        let id = jm.create_job("round trip");
        jm.set_status(&id, JobStatus::Running).unwrap();
        jm.set_status(&id, JobStatus::Completed).unwrap();

        // A fresh manager (as in another process) sees the same job.
        let jm2 = JobManager::new();
        jm2.set_persist_path(path.clone());
        let loaded = jm2.get_job(&id).expect("job should persist");
        assert_eq!(loaded.name, "round trip");
        assert_eq!(loaded.status, JobStatus::Completed);
        assert_eq!(jm2.list_jobs().len(), 1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cancel_job_cancels_token_and_sets_status() {
        let jm = JobManager::new();
        let id = jm.create_job("cancellable");
        jm.cancel_job(&id).unwrap();
        assert_eq!(jm.get_status(&id), JobStatus::Cancelled);
        assert!(jm.is_cancelled(&id));
    }
}
