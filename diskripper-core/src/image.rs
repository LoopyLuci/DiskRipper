use std::path::Path;
use std::sync::Arc;
use tokio::fs;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tracing::{debug, error, info};

use crate::error::DiskRipperError;
use crate::filesystem::reader::{read_raw_cdda, read_raw_sectors};
use crate::job::{JobManager, JobStatus};
use crate::progress::ProgressTracker;
use crate::types::*;

const BUFFER_SIZE: usize = 8 * 1024 * 1024; // 8MB

/// Hardware resource manager for parallel I/O operations
pub struct HardwareResources {
    pub num_cpus: usize,
    pub io_threads: usize,
    pub chunk_workers: usize,
    pub max_concurrent_reads: usize,
}

impl HardwareResources {
    pub fn discover() -> Self {
        let num_cpus = num_cpus::get();
        let chunk_workers = num_cpus;
        let max_concurrent_reads = 1; // Single drive, single read head

        Self {
            num_cpus,
            io_threads: num_cpus * 2,
            chunk_workers,
            max_concurrent_reads,
        }
    }
}

pub struct Imager {
    job_manager: Arc<JobManager>,
    job_id: JobId,
    source_path: String,
    output_path: std::path::PathBuf,
    total_size: u64,
    options: ImageOptions,
    resources: HardwareResources,
}

impl Imager {
    pub fn new(
        job_manager: Arc<JobManager>,
        job_id: JobId,
        source_path: String,
        output_path: std::path::PathBuf,
        total_size: u64,
        options: ImageOptions,
    ) -> Self {
        Self {
            job_manager,
            job_id,
            source_path,
            output_path,
            total_size,
            options,
            resources: HardwareResources::discover(),
        }
    }

    pub async fn run(&self) -> Result<(), DiskRipperError> {
        info!(job_id = %self.job_id, "Starting disc imaging");
        debug!(
            job_id = %self.job_id,
            num_cpus = self.resources.num_cpus,
            "Hardware resources detected"
        );

        let source = Path::new(&self.source_path);
        if !Self::is_drive_path(&self.source_path) && !source.exists() {
            return Err(DiskRipperError::InvalidPath(self.source_path.clone()));
        }

        let tracker = ProgressTracker::new(self.job_id.clone(), self.total_size, 1);

        if let Some(parent) = self.output_path.parent() {
            fs::create_dir_all(parent).await?;
        }

        if Self::is_drive_path(&self.source_path) {
            self.stream_drive_to_disk(&tracker).await?;
        } else {
            self.stream_file_to_disk(source, &tracker).await?;
        }

        let meta_path = self.output_path.with_extension("json");
        let meta = serde_json::json!({
            "source": self.source_path,
            "size": self.total_size,
            "format": self.options.format.to_string(),
            "created_at": chrono::Utc::now().to_rfc3339(),
        });
        fs::write(&meta_path, meta.to_string()).await?;

        let mut final_snapshot = tracker.snapshot();
        final_snapshot.phase = Phase::Complete;
        let _ = self
            .job_manager
            .update_progress(&self.job_id, final_snapshot);
        let _ = self
            .job_manager
            .set_status(&self.job_id, JobStatus::Completed);

        info!(job_id = %self.job_id, "Imaging complete");
        Ok(())
    }

    fn is_drive_path(path: &str) -> bool {
        crate::filesystem::reader::is_raw_device_path(path)
    }

    /// Stream a raw device to disk.
    ///
    /// The sector size is probed once (CDDA 2352 first, then data 2048) and
    /// held constant for the whole rip: mixing sector sizes mid-image would
    /// produce a corrupt file. A rip that stops early due to read errors is
    /// reported as an error, never as success.
    async fn stream_drive_to_disk(&self, tracker: &ProgressTracker) -> Result<(), DiskRipperError> {
        let mut writer = fs::File::create(&self.output_path).await?;
        let batch_size = 200u32;
        let mut current_sector: u64 = 0;
        let mut bytes_written: u64 = 0;
        let mut consecutive_errors = 0u32;
        const MAX_CONSECUTIVE_ERRORS: u32 = 50;
        let mut sector_size: Option<u64> = None;

        loop {
            if self.total_size > 0 && bytes_written >= self.total_size {
                break;
            }
            if let Some(sz) = sector_size {
                if self.total_size > 0 && current_sector >= self.total_size.div_ceil(sz) {
                    break;
                }
                // Safety limit: 50GB
                if current_sector * sz > 50_000_000_000 {
                    break;
                }
            }

            // Check cancellation
            let status = self.job_manager.get_status(&self.job_id);
            if matches!(status, JobStatus::Cancelled | JobStatus::Failed) {
                return Err(DiskRipperError::Io("Job cancelled".to_string()));
            }

            let batch_result = match sector_size {
                Some(2352) => read_raw_cdda(&self.source_path, current_sector, batch_size),
                Some(2048) => read_raw_sectors(&self.source_path, current_sector, batch_size, 2048),
                _ => read_raw_cdda(&self.source_path, current_sector, batch_size).or_else(|_| {
                    read_raw_sectors(&self.source_path, current_sector, batch_size, 2048)
                }),
            };

            match batch_result {
                Ok(data) if !data.is_empty() => {
                    if sector_size.is_none() {
                        // CDDA (2352) is attempted first, so a full 2048-byte
                        // batch can only have come from the fallback path;
                        // anything else is a CDDA batch (possibly short at EOF).
                        sector_size = Some(if data.len() == batch_size as usize * 2048 {
                            2048
                        } else {
                            2352
                        });
                    }
                    writer.write_all(&data).await?;
                    tracker.add_bytes(data.len() as u64);
                    bytes_written += data.len() as u64;
                    consecutive_errors = 0;
                    current_sector += batch_size as u64;

                    if tracker.should_update(50) {
                        let snapshot = tracker.snapshot();
                        let _ = self.job_manager.update_progress(&self.job_id, snapshot);
                    }
                }
                Ok(_) => break, // EOF
                Err(e) => {
                    error!("Failed to read sectors at {}: {}", current_sector, e);
                    consecutive_errors += 1;
                    if consecutive_errors >= MAX_CONSECUTIVE_ERRORS {
                        return Err(DiskRipperError::Io(format!(
                            "rip stopped at sector {} after {} consecutive read errors: {}",
                            current_sector, MAX_CONSECUTIVE_ERRORS, e
                        )));
                    }
                    // Fill the failed batch with zeros so offsets stay true
                    // to the source layout, using the locked-in sector size
                    // (2352 until probed).
                    let sz = sector_size.unwrap_or(2352);
                    let zeros = vec![0u8; (batch_size as usize) * (sz as usize)];
                    writer.write_all(&zeros).await?;
                    bytes_written += zeros.len() as u64;
                    tracker.add_bytes(zeros.len() as u64);
                    current_sector += batch_size as u64;
                }
            }
        }

        writer.flush().await?;
        Ok(())
    }

    async fn stream_file_to_disk(
        &self,
        source: &Path,
        _tracker: &ProgressTracker,
    ) -> Result<(), DiskRipperError> {
        let metadata = fs::metadata(source).await?;
        let tracker = ProgressTracker::new(self.job_id.clone(), metadata.len(), 1);
        let tracker = &tracker;

        let mut reader = fs::File::open(source).await?;
        let mut writer = fs::File::create(&self.output_path).await?;
        let mut buffer = vec![0u8; BUFFER_SIZE];
        let mut total_read = 0u64;

        loop {
            let n = reader.read(&mut buffer).await?;
            if n == 0 {
                break;
            }
            writer.write_all(&buffer[..n]).await?;
            total_read += n as u64;
            tracker.add_bytes(n as u64);

            if tracker.should_update(100) {
                let snapshot = tracker.snapshot();
                let _ = self.job_manager.update_progress(&self.job_id, snapshot);
            }
        }

        writer.flush().await?;
        info!(job_id = %self.job_id, "Streamed {} bytes from file", total_read);
        Ok(())
    }
}
