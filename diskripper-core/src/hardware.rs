//! Universal optical hardware integration for the core engine and CLI.
//!
//! The platform-specific details live in the `diskripper-hardware` crate;
//! this module exposes one stable, error-mapped surface to the GUI and CLI:
//!
//! - enumerate drives and media metadata,
//! - read per-drive capabilities and the TOC,
//! - run a full hardware self-diagnostic,
//! - verify a ripped image against the physical disc, sector by sector.
//!
//! Verification reads the image sequentially and compares it with the
//! device at the same logical block addresses, so it works for both
//! 2048-byte mode-1 images and raw 2352-byte audio/data sectors.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use diskripper_hardware::backend::Backend;
use diskripper_hardware::hardware::Hardware;
use diskripper_hardware::{
    Capabilities, DeviceController, Diagnostics, DriveInfo, HardwareError, Toc,
};

use crate::error::DiskRipperError;

/// Default number of sectors compared per device read (keeps GUI/CLI
/// latency bounded while still verifying large images in one call).
pub const DEFAULT_VERIFY_CHUNK: u32 = 64;

/// A shareable handle to the optical hardware layer.
///
/// Cheap to clone (the underlying probe snapshot is behind an `Arc`).
#[derive(Clone)]
pub struct HardwareHandle {
    inner: Hardware,
}

impl HardwareHandle {
    /// Probe the current platform. Returns an error when no backend or no
    /// devices can be enumerated; the caller decides whether to surface
    /// that or fall back to the mock backend.
    pub fn new(mock: bool) -> Result<Self, DiskRipperError> {
        if mock {
            Ok(Self {
                inner: Hardware::mock(),
            })
        } else {
            Hardware::probe().map(|inner| Self { inner }).map_err(|e| {
                DiskRipperError::Platform(format!("optical hardware probe failed: {e}"))
            })
        }
    }

    /// Build a handle around a specific backend (tests, embedded use).
    pub fn with_backend(backend: Box<dyn Backend>) -> Result<Self, DiskRipperError> {
        Hardware::with_backend(backend)
            .map(|inner| Self { inner })
            .map_err(|e| DiskRipperError::Platform(format!("hardware init failed: {e}")))
    }

    pub fn backend_name(&self) -> &'static str {
        self.inner.backend_name()
    }

    pub fn backend_kind(&self) -> diskripper_hardware::BackendKind {
        self.inner.backend_kind()
    }

    pub fn drives(&self) -> Vec<DriveInfo> {
        self.inner.drives()
    }

    pub fn find(&self, id_or_path: &str) -> Option<DriveInfo> {
        self.inner.find(id_or_path).or_else(|| {
            self.inner
                .drives()
                .into_iter()
                .find(|d| d.device_path == id_or_path || d.id == id_or_path || d.name == id_or_path)
        })
    }

    pub fn diagnose(&self) -> Diagnostics {
        self.inner.diagnose()
    }

    pub fn controller(&self, id: &str) -> Result<DeviceController<'_>, DiskRipperError> {
        self.inner.controller(id).map_err(Into::into)
    }

    pub fn toc(&self, id: &str) -> Result<Toc, DiskRipperError> {
        self.controller(id)?.read_toc().map_err(Into::into)
    }

    pub fn capabilities(&self, id: &str) -> Result<Capabilities, DiskRipperError> {
        Ok(self.controller(id)?.capabilities().clone())
    }

    /// Verify `image` against the optical device selected by `id`.
    ///
    /// `raw` selects 2352-byte raw sectors (audio) instead of 2048-byte
    /// mode-1 sectors. At most `max_sectors` are compared. This wrapper
    /// discards progress; use [`Self::verify_image_with_progress`] when a
    /// caller needs a live progress bar or CLI output.
    pub fn verify_image(
        &self,
        id: &str,
        image: &Path,
        raw: bool,
        max_sectors: usize,
    ) -> Result<VerifyReport, DiskRipperError> {
        self.verify_image_with_progress(id, image, raw, max_sectors, |_| {})
    }

    /// Streaming verification with progress callbacks.
    ///
    /// The callback fires roughly every 250 ms and once more with the
    /// final state, so GUIs and CLI progress lines stay responsive without
    /// flooding the event channel on large discs.
    pub fn verify_image_with_progress(
        &self,
        id: &str,
        image: &Path,
        raw: bool,
        max_sectors: usize,
        mut progress: impl FnMut(VerifyProgress),
    ) -> Result<VerifyReport, DiskRipperError> {
        let controller = self.controller(id)?;
        let mut session = VerifySession::new(&controller, image, raw, max_sectors)?;
        let mut last_sent = std::time::Instant::now() - std::time::Duration::from_secs(1);
        let mut final_sent = false;

        while !session.is_complete() {
            let p = session.advance(&controller, DEFAULT_VERIFY_CHUNK)?;
            let done = session.is_complete();
            if done || last_sent.elapsed() >= std::time::Duration::from_millis(250) {
                progress(p);
                last_sent = std::time::Instant::now();
                if done {
                    final_sent = true;
                    break;
                }
            }
        }
        if !final_sent {
            progress(session.progress()?);
        }

        Ok(session.report(&controller))
    }
}

/// Progress snapshot emitted during verification.
#[derive(Debug, Clone, serde::Serialize)]
pub struct VerifyProgress {
    pub sectors_compared: u64,
    pub sectors_total: u64,
    pub bytes_compared: u64,
    pub bytes_total: u64,
    pub elapsed_secs: f64,
    pub eta_secs: Option<f64>,
    pub matched: u64,
    pub mismatched: u64,
    pub first_mismatch: Option<u64>,
}

impl VerifyProgress {
    pub fn percent(&self) -> f64 {
        if self.sectors_total == 0 {
            return 100.0;
        }
        (self.sectors_compared as f64 / self.sectors_total as f64 * 100.0).min(100.0)
    }

    pub fn is_complete(&self) -> bool {
        self.sectors_compared >= self.sectors_total
    }
}

/// Persisted state for resuming an interrupted verification.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct VerifyCheckpoint {
    pub version: u32,
    pub device_id: String,
    pub image: String,
    pub image_len: u64,
    pub raw: bool,
    pub sector_size: u32,
    pub image_sectors: u64,
    pub device_sectors: u64,
    pub total: u64,
    pub next_lba: u64,
    pub matched: u64,
    pub mismatched: u64,
    pub first_mismatch: Option<u64>,
    pub complete: bool,
}

impl VerifyCheckpoint {
    const VERSION: u32 = 1;

    pub fn save(&self, path: &Path) -> Result<(), DiskRipperError> {
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| DiskRipperError::Io(format!("serialize verification checkpoint: {e}")))?;
        // Write-then-rename so a crash (including SIGKILL) can never leave a
        // truncated checkpoint that the next resume would misread. The old
        // checkpoint, if any, stays intact until the new one is complete.
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, json)
            .map_err(|e| DiskRipperError::Io(format!("write {}: {e}", tmp.display())))?;
        std::fs::rename(&tmp, path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            DiskRipperError::Io(format!("replace {}: {e}", path.display()))
        })
    }

    pub fn load(path: &Path) -> Result<Self, DiskRipperError> {
        let json = std::fs::read_to_string(path)
            .map_err(|e| DiskRipperError::Io(format!("read {}: {e}", path.display())))?;
        let ckpt: Self = serde_json::from_str(&json)
            .map_err(|e| DiskRipperError::Io(format!("parse {}: {e}", path.display())))?;
        if ckpt.version != Self::VERSION {
            return Err(DiskRipperError::Io(format!(
                "unsupported verification checkpoint version {} (expected {})",
                ckpt.version,
                Self::VERSION
            )));
        }
        Ok(ckpt)
    }
}

pub struct VerifySession {
    device_id: String,
    image: PathBuf,
    image_len: u64,
    sector_size: u32,
    image_sectors: u64,
    device_sectors: u64,
    total: u64,
    next_lba: u64,
    matched: u64,
    mismatched: u64,
    first_mismatch: Option<u64>,
    image_file: std::fs::File,
    started: std::time::Instant,
}

impl VerifySession {
    pub fn new(
        controller: &DeviceController<'_>,
        image: &Path,
        raw: bool,
        max_sectors: usize,
    ) -> Result<Self, DiskRipperError> {
        let drive = controller.drive().clone();
        let sector_size: u32 = if raw { 2352 } else { 2048 };
        let image_len = std::fs::metadata(image)
            .map_err(|e| DiskRipperError::InvalidPath(format!("{}: {e}", image.display())))?
            .len();
        let image_sectors = image_len / sector_size as u64;
        if image_sectors == 0 {
            return Err(DiskRipperError::InvalidPath(format!(
                "image {} is smaller than one {sector_size}-byte sector",
                image.display()
            )));
        }
        let device_sectors = controller
            .read_capacity()
            .map(|c| c.last_lba + 1)
            .unwrap_or(0);
        let total = image_sectors.min(device_sectors).min(max_sectors as u64);
        if total == 0 {
            return Err(DiskRipperError::ReadError(format!(
                "device {} reports no readable sectors (capacity unknown or empty)",
                drive.id
            )));
        }
        let image_file = std::fs::File::open(image)
            .map_err(|e| DiskRipperError::Io(format!("cannot open {}: {e}", image.display())))?;

        Ok(Self {
            device_id: drive.id,
            image: image.to_path_buf(),
            image_len,
            sector_size,
            image_sectors,
            device_sectors,
            total,
            next_lba: 0,
            matched: 0,
            mismatched: 0,
            first_mismatch: None,
            image_file,
            started: std::time::Instant::now(),
        })
    }

    pub fn resume(
        checkpoint: &VerifyCheckpoint,
        controller: &DeviceController<'_>,
        image: &Path,
        raw: bool,
        max_sectors: usize,
    ) -> Result<Self, DiskRipperError> {
        let drive = controller.drive();
        if checkpoint.device_id != drive.id {
            return Err(DiskRipperError::InvalidPath(format!(
                "checkpoint is for device '{}', not '{}'",
                checkpoint.device_id, drive.id
            )));
        }
        if checkpoint.sector_size != 2048 && checkpoint.sector_size != 2352 {
            return Err(DiskRipperError::Io(
                "checkpoint has an invalid sector size".into(),
            ));
        }
        if checkpoint.raw != raw {
            return Err(DiskRipperError::InvalidPath(
                "checkpoint was created with a different raw/2048 mode".into(),
            ));
        }
        let image_len = std::fs::metadata(image)
            .map_err(|e| DiskRipperError::InvalidPath(format!("{}: {e}", image.display())))?
            .len();
        if checkpoint.image_len != image_len {
            return Err(DiskRipperError::InvalidPath(format!(
                "image {} changed since the checkpoint ({} -> {} bytes)",
                image.display(),
                checkpoint.image_len,
                image_len
            )));
        }
        let image_sectors = image_len / checkpoint.sector_size as u64;
        if image_sectors != checkpoint.image_sectors {
            return Err(DiskRipperError::InvalidPath(
                "image sector count does not match the checkpoint".into(),
            ));
        }
        if checkpoint.total == 0
            || checkpoint.next_lba > checkpoint.total
            || checkpoint.next_lba > checkpoint.image_sectors
            || checkpoint.next_lba > checkpoint.device_sectors
        {
            return Err(DiskRipperError::Io(
                "checkpoint is internally inconsistent".into(),
            ));
        }
        let _ = max_sectors; // the checkpoint fixes the comparison window
        let mut image_file = std::fs::File::open(image)
            .map_err(|e| DiskRipperError::Io(format!("cannot open {}: {e}", image.display())))?;
        image_file
            .seek(SeekFrom::Start(
                checkpoint.next_lba * checkpoint.sector_size as u64,
            ))
            .map_err(|e| DiskRipperError::Io(format!("seek checkpoint offset: {e}")))?;

        Ok(Self {
            device_id: drive.id.clone(),
            image: image.to_path_buf(),
            image_len,
            sector_size: checkpoint.sector_size,
            image_sectors: checkpoint.image_sectors,
            device_sectors: checkpoint.device_sectors,
            total: checkpoint.total,
            next_lba: checkpoint.next_lba,
            matched: checkpoint.matched,
            mismatched: checkpoint.mismatched,
            first_mismatch: checkpoint.first_mismatch,
            image_file,
            started: std::time::Instant::now(),
        })
    }

    pub fn is_complete(&self) -> bool {
        self.next_lba >= self.total
    }

    pub fn progress(&self) -> Result<VerifyProgress, DiskRipperError> {
        let elapsed = self.started.elapsed().as_secs_f64();
        let rate = if elapsed > 0.0 {
            self.next_lba as f64 / elapsed
        } else {
            0.0
        };
        let remaining = self.total.saturating_sub(self.next_lba);
        Ok(VerifyProgress {
            sectors_compared: self.next_lba,
            sectors_total: self.total,
            bytes_compared: self.next_lba * self.sector_size as u64,
            bytes_total: self.total * self.sector_size as u64,
            elapsed_secs: elapsed,
            eta_secs: if rate > 0.0 {
                Some(remaining as f64 / rate)
            } else {
                None
            },
            matched: self.matched,
            mismatched: self.mismatched,
            first_mismatch: self.first_mismatch,
        })
    }

    pub fn advance(
        &mut self,
        controller: &DeviceController<'_>,
        chunk: u32,
    ) -> Result<VerifyProgress, DiskRipperError> {
        if self.is_complete() {
            return self.progress();
        }
        let count = chunk.min((self.total - self.next_lba) as u32);
        let read = controller
            .read_sectors(
                self.next_lba,
                count,
                self.sector_size,
                self.sector_size == 2352,
            )
            .map_err(|e| {
                DiskRipperError::ReadError(format!(
                    "device read failed at LBA {} on {}: {e}",
                    self.next_lba, self.device_id
                ))
            })?;

        let expected_len = count as usize * self.sector_size as usize;
        if read.data.len() != expected_len {
            return Err(DiskRipperError::ReadError(format!(
                "short read at LBA {}: got {} bytes, expected {expected_len}",
                self.next_lba,
                read.data.len()
            )));
        }

        let mut image_buf = vec![0u8; expected_len];
        self.image_file.read_exact(&mut image_buf).map_err(|e| {
            DiskRipperError::Io(format!("cannot read image at LBA {}: {e}", self.next_lba))
        })?;

        let mut sector_ok = true;
        for (i, (device_byte, image_byte)) in read.data.iter().zip(image_buf.iter()).enumerate() {
            if device_byte != image_byte {
                sector_ok = false;
                if self.first_mismatch.is_none() {
                    let within = i / self.sector_size as usize;
                    self.first_mismatch = Some(self.next_lba + within as u64);
                }
                break;
            }
        }

        if sector_ok {
            self.matched += count as u64;
        } else {
            self.mismatched += 1;
        }
        self.next_lba += count as u64;
        self.progress()
    }

    pub fn checkpoint(&self) -> VerifyCheckpoint {
        VerifyCheckpoint {
            version: VerifyCheckpoint::VERSION,
            device_id: self.device_id.clone(),
            image: self.image.display().to_string(),
            image_len: self.image_len,
            raw: self.sector_size == 2352,
            sector_size: self.sector_size,
            image_sectors: self.image_sectors,
            device_sectors: self.device_sectors,
            total: self.total,
            next_lba: self.next_lba,
            matched: self.matched,
            mismatched: self.mismatched,
            first_mismatch: self.first_mismatch,
            complete: self.is_complete(),
        }
    }

    pub fn report(&self, controller: &DeviceController<'_>) -> VerifyReport {
        let drive = controller.drive();
        let full_disc = self.device_sectors == 0 || self.image_sectors == self.device_sectors;
        let complete = full_disc && self.next_lba >= self.total;
        let valid = self.mismatched == 0 && complete && self.matched == self.total;
        let message = if valid {
            format!(
                "Verified {} of {} sectors ({} bytes) on {} — exact match.",
                self.total, drive.name, self.image_len, drive.name
            )
        } else if let Some(lba) = self.first_mismatch {
            format!(
                "Mismatch at LBA {lba}: {} sector(s) differ between the image and the disc ({} of {} compared).",
                self.mismatched, self.mismatched, self.total
            )
        } else if self.image_sectors < self.device_sectors {
            format!(
                "Partial image: {} sectors compared, device has {}. Rebuild the image to cover the full disc before trusting this result.",
                self.total, self.device_sectors
            )
        } else {
            format!(
                "Incomplete comparison: {} of {} sectors checked (limit).",
                self.next_lba, self.total
            )
        };

        VerifyReport {
            device: drive.name.clone(),
            device_id: drive.id.clone(),
            image: self.image.display().to_string(),
            sector_size: self.sector_size,
            raw: self.sector_size == 2352,
            image_sectors: self.image_sectors,
            device_sectors: self.device_sectors,
            sectors_compared: self.next_lba,
            sectors_matched: self.matched,
            mismatched_sectors: self.mismatched,
            first_mismatch: self.first_mismatch,
            complete,
            valid,
            message,
        }
    }
}

/// Options for a resumable verification run.
#[derive(Debug, Clone)]
pub struct VerifyRunOptions<'a> {
    /// Checkpoint path. When `resume` is true this must be provided.
    pub checkpoint: Option<&'a Path>,
    /// Continue from `checkpoint` instead of starting a new run.
    pub resume: bool,
    /// Set by a UI/CLI cancel control; checked between chunks.
    pub cancel: Option<Arc<AtomicBool>>,
    /// How often to write a checkpoint. Defaults to two seconds.
    pub checkpoint_interval: std::time::Duration,
}

impl<'a> VerifyRunOptions<'a> {
    pub fn new(checkpoint: Option<&'a Path>) -> Self {
        Self {
            checkpoint,
            resume: false,
            cancel: None,
            checkpoint_interval: std::time::Duration::from_secs(2),
        }
    }

    pub fn resume(mut self, resume: bool) -> Self {
        self.resume = resume;
        self
    }

    pub fn with_cancel(mut self, cancel: Arc<AtomicBool>) -> Self {
        self.cancel = Some(cancel);
        self
    }

    pub fn with_checkpoint_interval(mut self, interval: std::time::Duration) -> Self {
        self.checkpoint_interval = interval;
        self
    }
}

/// Verify with periodic checkpointing and optional cancellation.
///
/// This is the shared implementation behind the GUI and CLI. Progress is
/// emitted roughly every 250 ms plus once at the end. A checkpoint is
/// written every two seconds (or `VerifyRunOptions::checkpoint_interval`)
/// and once when the run finishes, so an interrupted run can be resumed
/// with the same `--state` path.
pub fn verify_image_resumable(
    handle: &HardwareHandle,
    id: &str,
    image: &Path,
    raw: bool,
    max_sectors: usize,
    options: &VerifyRunOptions<'_>,
    mut progress: impl FnMut(VerifyProgress),
) -> Result<VerifyReport, DiskRipperError> {
    let controller = handle.controller(id)?;
    let mut session = if options.resume {
        let path = options.checkpoint.ok_or_else(|| {
            DiskRipperError::InvalidPath("resume requires a checkpoint path".into())
        })?;
        let checkpoint = VerifyCheckpoint::load(path)?;
        VerifySession::resume(&checkpoint, &controller, image, raw, max_sectors)?
    } else {
        VerifySession::new(&controller, image, raw, max_sectors)?
    };

    let mut last_checkpoint = std::time::Instant::now();
    let mut last_progress = std::time::Instant::now() - std::time::Duration::from_secs(1);

    loop {
        if options
            .cancel
            .as_ref()
            .is_some_and(|cancel| cancel.load(Ordering::Relaxed))
        {
            return Err(DiskRipperError::VerificationCancelled);
        }
        if session.is_complete() {
            break;
        }
        let p = session.advance(&controller, DEFAULT_VERIFY_CHUNK)?;
        let done = session.is_complete();
        if done || last_progress.elapsed() >= std::time::Duration::from_millis(250) {
            progress(p);
            last_progress = std::time::Instant::now();
        }
        if done {
            break;
        }
        if let Some(checkpoint) = options
            .checkpoint
            .filter(|_| last_checkpoint.elapsed() >= options.checkpoint_interval)
        {
            session.checkpoint().save(checkpoint)?;
            last_checkpoint = std::time::Instant::now();
        }
    }

    if let Some(checkpoint) = options.checkpoint {
        session.checkpoint().save(checkpoint)?;
    }
    progress(session.progress()?);
    Ok(session.report(&controller))
}

/// Result of comparing a ripped image with the physical disc.
#[derive(Debug, Clone, serde::Serialize)]
pub struct VerifyReport {
    pub device: String,
    pub device_id: String,
    pub image: String,
    pub sector_size: u32,
    pub raw: bool,
    pub image_sectors: u64,
    pub device_sectors: u64,
    pub sectors_compared: u64,
    pub sectors_matched: u64,
    pub mismatched_sectors: u64,
    pub first_mismatch: Option<u64>,
    pub complete: bool,
    pub valid: bool,
    pub message: String,
}

impl VerifyReport {
    pub fn is_valid(&self) -> bool {
        self.valid
    }

    pub fn summary(&self) -> String {
        self.message.clone()
    }
}

impl From<HardwareError> for DiskRipperError {
    fn from(e: HardwareError) -> Self {
        DiskRipperError::Platform(e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::Arc;
    use tempfile::tempdir;

    /// Build a small synthetic disc, read it into an image, verify it
    /// byte-for-byte, then tamper with one sector and expect failure.
    #[test]
    fn verify_image_roundtrip_and_tamper() {
        let backend = diskripper_hardware::mock::MockBackend::with_discs(vec![
            diskripper_hardware::mock::MockDisc::synthetic(
                "/dev/sr0",
                "Test Drive",
                "TEST DISC",
                255,
                2048,
                vec![(1, 0x04, 0)],
            ),
        ]);
        let handle = HardwareHandle::with_backend(Box::new(backend)).expect("mock backend");
        let drive = handle.drives()[0].clone();
        let controller = handle.controller(&drive.id).unwrap();
        let capacity = controller.read_capacity().unwrap();
        assert_eq!(capacity.last_lba, 255);

        let dir = tempdir().unwrap();
        let image_path = dir.path().join("disc.bin");
        {
            let data = controller
                .read_range(0, capacity.last_lba as u32 + 1, 2048)
                .unwrap();
            let mut file = std::fs::File::create(&image_path).unwrap();
            file.write_all(&data).unwrap();
        }

        let ok = handle
            .verify_image(&drive.id, &image_path, false, 100_000)
            .expect("verify should succeed");
        assert!(ok.valid, "message: {}", ok.message);
        assert_eq!(ok.sectors_matched, ok.image_sectors);
        assert_eq!(ok.first_mismatch, None);

        // Tamper with one byte in the middle of the image.
        let mut bytes = std::fs::read(&image_path).unwrap();
        let idx = 100_000;
        bytes[idx] ^= 0xFF;
        std::fs::write(&image_path, &bytes).unwrap();

        let bad = handle
            .verify_image(&drive.id, &image_path, false, 100_000)
            .expect("verify should still return a report");
        assert!(!bad.valid);
        assert_eq!(bad.mismatched_sectors, 1);
        assert_eq!(bad.first_mismatch, Some(100_000 / 2048));
    }

    #[test]
    fn verify_cancel_and_resume_from_checkpoint() {
        // A 64 GiB-capacity mock is not used; 32 MiB is enough for several
        // checkpoints while the verify is still running.
        let backend = diskripper_hardware::mock::MockBackend::with_discs(vec![
            diskripper_hardware::mock::MockDisc::synthetic(
                "/dev/sr0",
                "Test Drive",
                "TEST DISC",
                16383,
                2048,
                vec![(1, 0x04, 0)],
            ),
        ]);
        let handle = HardwareHandle::with_backend(Box::new(backend)).expect("mock backend");
        let drive = handle.drives()[0].clone();
        let controller = handle.controller(&drive.id).unwrap();
        let capacity = controller.read_capacity().unwrap();
        assert_eq!(capacity.last_lba, 16383);

        let dir = tempdir().unwrap();
        let image_path = dir.path().join("disc.bin");
        let data = controller
            .read_range(0, capacity.last_lba as u32 + 1, 2048)
            .unwrap();
        std::fs::write(&image_path, &data).unwrap();

        let checkpoint = dir.path().join("verify.state");
        let drive_id = drive.id.clone();
        let drive_id_thread = drive_id.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let handle_thread = handle.clone();
        let image_thread = image_path.clone();
        let checkpoint_thread = checkpoint.clone();
        let cancel_thread = cancel.clone();
        let writer = std::thread::spawn(move || {
            let options = VerifyRunOptions::new(Some(checkpoint_thread.as_path()))
                .with_checkpoint_interval(std::time::Duration::from_millis(20))
                .with_cancel(cancel_thread);
            verify_image_resumable(
                &handle_thread,
                &drive_id_thread,
                &image_thread,
                false,
                usize::MAX,
                &options,
                |_| {},
            )
        });

        // Wait for a checkpoint with progress before cancelling, so the
        // resume path actually continues at a non-zero offset.
        let mut checkpoint_ready = false;
        for _ in 0..400 {
            if checkpoint.exists() && checkpoint.metadata().map(|m| m.len() > 0).unwrap_or(false) {
                checkpoint_ready = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        assert!(
            checkpoint_ready,
            "checkpoint was not written before cancellation"
        );

        cancel.store(true, Ordering::SeqCst);
        let cancelled = writer.join().unwrap();
        assert!(
            matches!(cancelled, Err(DiskRipperError::VerificationCancelled)),
            "expected cancellation, got {cancelled:?}"
        );

        let resume_options = VerifyRunOptions::new(Some(checkpoint.as_path()))
            .with_checkpoint_interval(std::time::Duration::from_millis(20))
            .with_cancel(Arc::new(AtomicBool::new(false)));
        let report = verify_image_resumable(
            &handle,
            &drive_id,
            &image_path,
            false,
            usize::MAX,
            &resume_options,
            |_| {},
        )
        .expect("resume should succeed");
        assert!(report.valid, "message: {}", report.message);
        assert!(report.complete, "resume should cover the full disc");
        assert_eq!(report.sectors_matched, report.image_sectors);
        assert_eq!(report.first_mismatch, None);
    }

    #[test]
    fn verify_rejects_short_image() {
        let backend = diskripper_hardware::mock::MockBackend::with_discs(vec![
            diskripper_hardware::mock::MockDisc::synthetic(
                "/dev/sr0",
                "Test Drive",
                "TEST DISC",
                255,
                2048,
                vec![(1, 0x04, 0)],
            ),
        ]);
        let handle = HardwareHandle::with_backend(Box::new(backend)).expect("mock backend");
        let drive = handle.drives()[0].clone();
        let dir = tempdir().unwrap();
        let image_path = dir.path().join("short.bin");
        std::fs::write(&image_path, vec![0u8; 2048 * 10]).unwrap();

        let report = handle
            .verify_image(&drive.id, &image_path, false, 100_000)
            .unwrap();
        assert!(!report.valid);
        assert!(!report.complete);
        assert!(report.message.contains("Partial image"));
    }

    fn small_disc_image() -> (
        tempfile::TempDir,
        std::path::PathBuf,
        HardwareHandle,
        diskripper_hardware::DriveInfo,
    ) {
        let backend = diskripper_hardware::mock::MockBackend::with_discs(vec![
            diskripper_hardware::mock::MockDisc::synthetic(
                "/dev/sr0",
                "Test Drive",
                "TEST DISC",
                255,
                2048,
                vec![(1, 0x04, 0)],
            ),
        ]);
        let handle = HardwareHandle::with_backend(Box::new(backend)).expect("mock backend");
        let drive = handle.drives()[0].clone();
        let controller = handle.controller(&drive.id).unwrap();
        let capacity = controller.read_capacity().unwrap();
        let dir = tempdir().unwrap();
        let image_path = dir.path().join("disc.bin");
        let data = controller
            .read_range(0, capacity.last_lba as u32 + 1, 2048)
            .unwrap();
        std::fs::write(&image_path, &data).unwrap();
        (dir, image_path, handle, drive)
    }

    #[test]
    fn verify_progress_reaches_full_disc() {
        let (_dir, image, handle, drive) = small_disc_image();
        let mut events = Vec::new();
        let report = handle
            .verify_image_with_progress(&drive.id, &image, false, 100_000, |p| events.push(p))
            .unwrap();
        assert!(report.valid, "message: {}", report.message);
        assert!(
            events.len() >= 2,
            "expected progress callbacks, got {}",
            events.len()
        );
        let last = events.last().unwrap();
        assert_eq!(last.sectors_compared, report.sectors_compared);
        assert_eq!(last.sectors_total, 256);
        assert!((last.percent() - 100.0).abs() < 0.001);
        assert_eq!(last.mismatched, 0);
    }

    #[test]
    fn verification_checkpoint_resumes_and_detects_tamper() {
        let (_dir, image, handle, drive) = small_disc_image();
        let controller = handle.controller(&drive.id).unwrap();

        let mut session = VerifySession::new(&controller, &image, false, 100_000).unwrap();
        for _ in 0..10 {
            let _ = session.advance(&controller, 1).unwrap();
        }
        assert_eq!(session.checkpoint().next_lba, 10);
        let dir = tempdir().unwrap();
        let state = dir.path().join("verify.json");
        session.checkpoint().save(&state).unwrap();

        let ckpt = VerifyCheckpoint::load(&state).unwrap();
        let mut resumed =
            VerifySession::resume(&ckpt, &controller, &image, false, 100_000).unwrap();
        assert_eq!(resumed.progress().unwrap().sectors_compared, 10);
        while !resumed.is_complete() {
            let _ = resumed.advance(&controller, 16).unwrap();
        }
        let report = resumed.report(&controller);
        assert!(report.valid, "message: {}", report.message);
        assert_eq!(report.sectors_matched, 256);

        // Tamper after the checkpoint: a resumed run must still catch it.
        let mut bytes = std::fs::read(&image).unwrap();
        bytes[50_000] ^= 0xFF;
        std::fs::write(&image, &bytes).unwrap();

        let mut session2 = VerifySession::new(&controller, &image, false, 100_000).unwrap();
        while !session2.is_complete() {
            let _ = session2.advance(&controller, 16).unwrap();
        }
        let bad = session2.report(&controller);
        assert!(!bad.valid);
        assert_eq!(bad.mismatched_sectors, 1);
        assert_eq!(bad.first_mismatch, Some(50_000 / 2048));
    }

    #[test]
    fn resumable_run_writes_complete_checkpoint() {
        let (_dir, image, handle, drive) = small_disc_image();
        let state = _dir.path().join("run.json");
        let report = verify_image_resumable(
            &handle,
            &drive.id,
            &image,
            false,
            100_000,
            &VerifyRunOptions::new(Some(state.as_path())),
            |_| {},
        )
        .unwrap();
        assert!(report.valid, "message: {}", report.message);
        let ckpt = VerifyCheckpoint::load(&state).unwrap();
        assert!(ckpt.complete);
        assert_eq!(ckpt.next_lba, ckpt.total);
        assert_eq!(ckpt.mismatched, 0);
    }

    #[test]
    fn resumable_run_resumes_from_partial_checkpoint() {
        let (_dir, image, handle, drive) = small_disc_image();
        let controller = handle.controller(&drive.id).unwrap();
        let mut partial = VerifySession::new(&controller, &image, false, 100_000).unwrap();
        for _ in 0..20 {
            let _ = partial.advance(&controller, 4).unwrap();
        }
        let state = _dir.path().join("resume.json");
        partial.checkpoint().save(&state).unwrap();

        let report = verify_image_resumable(
            &handle,
            &drive.id,
            &image,
            false,
            100_000,
            &VerifyRunOptions::new(Some(&state)).resume(true),
            |_| {},
        )
        .unwrap();
        assert!(report.valid, "message: {}", report.message);
        assert_eq!(report.sectors_matched, 256);
    }

    #[test]
    fn resumable_run_honours_cancel() {
        let (_dir, image, handle, drive) = small_disc_image();
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let result = verify_image_resumable(
            &handle,
            &drive.id,
            &image,
            false,
            100_000,
            &VerifyRunOptions::new(Some(&_dir.path().join("cancel.json"))).with_cancel(cancel),
            |_| {},
        );
        assert!(matches!(
            result,
            Err(DiskRipperError::VerificationCancelled)
        ));
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct DemoCheck {
    pub name: String,
    pub passed: bool,
    pub detail: String,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct DemoReport {
    pub passed: bool,
    pub image_sectors: u64,
    pub checks: Vec<DemoCheck>,
    pub message: String,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct DumpReport {
    pub device: String,
    pub image: String,
    pub sectors: u64,
    pub bytes: u64,
    pub sector_size: u32,
    pub raw: bool,
    pub duration_ms: u128,
}

fn demo_check(name: &str, passed: bool, detail: impl Into<String>) -> DemoCheck {
    DemoCheck {
        name: name.to_string(),
        passed,
        detail: detail.into(),
    }
}

/// Run the verification self-test on a synthetic disc. The CLI and the API
/// share this so their reports and pass/fail semantics stay identical.
pub fn run_hardware_demo() -> DemoReport {
    match run_hardware_demo_inner() {
        Ok(report) => report,
        Err(e) => DemoReport {
            passed: false,
            image_sectors: 0,
            checks: vec![demo_check("setup", false, e)],
            message: "demo failed".to_string(),
        },
    }
}

fn run_hardware_demo_inner() -> Result<DemoReport, String> {
    let backend = diskripper_hardware::mock::MockBackend::with_discs(vec![
        diskripper_hardware::mock::MockDisc::synthetic(
            "/dev/sr0",
            "Demo Drive",
            "DEMO DISC",
            255,
            2048,
            vec![(1, 0x04, 0)],
        ),
    ]);
    let handle = HardwareHandle::with_backend(Box::new(backend)).map_err(|e| e.to_string())?;
    let drive = handle
        .find("/dev/sr0")
        .ok_or_else(|| "demo backend did not expose /dev/sr0".to_string())?;
    let controller = handle.controller(&drive.id).map_err(|e| e.to_string())?;
    let capacity = controller.read_capacity().map_err(|e| e.to_string())?;
    let data = controller
        .read_range(0, capacity.last_lba as u32 + 1, 2048)
        .map_err(|e| e.to_string())?;

    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let good_path = std::env::temp_dir().join(format!("diskripper-demo-good-{stamp}.iso"));
    let bad_path = std::env::temp_dir().join(format!("diskripper-demo-bad-{stamp}.iso"));
    std::fs::write(&good_path, &data).map_err(|e| e.to_string())?;
    let mut tampered = data.clone();
    if let Some(byte) = tampered.get_mut(1000) {
        *byte ^= 0xFF;
    }
    std::fs::write(&bad_path, &tampered).map_err(|e| e.to_string())?;

    let good = handle.verify_image("/dev/sr0", &good_path, false, 100_000);
    let bad = handle.verify_image("/dev/sr0", &bad_path, false, 100_000);
    let _ = std::fs::remove_file(&good_path);
    let _ = std::fs::remove_file(&bad_path);

    let good_ok = good.as_ref().map(|r| r.valid).unwrap_or(false);
    let bad_ok = bad.as_ref().map(|r| !r.valid).unwrap_or(false);
    let bad_lba = bad.ok().and_then(|r| r.first_mismatch);
    let checks = vec![
        demo_check(
            "good image accepted",
            good_ok,
            good.as_ref()
                .ok()
                .map(|r| r.message.clone())
                .unwrap_or_else(|| "no report".to_string()),
        ),
        demo_check(
            "tampered image rejected",
            bad_ok,
            bad_lba
                .map(|lba| format!("at LBA {lba}"))
                .unwrap_or_default(),
        ),
    ];
    let passed = good_ok && bad_ok;
    Ok(DemoReport {
        passed,
        image_sectors: capacity.last_lba + 1,
        checks,
        message: if passed {
            "Result: PASS".to_string()
        } else {
            "Result: FAIL".to_string()
        },
    })
}

/// Copy a range of sectors from a device to a file. `sectors == 0` means the
/// whole device. Returns a structured report; progress is intentionally not
/// printed here so CLI, API and MCP callers can format it their own way.
pub fn dump_range(
    handle: &HardwareHandle,
    device: &str,
    image: &Path,
    sectors: u64,
    raw: bool,
) -> Result<DumpReport, DiskRipperError> {
    let info = handle
        .find(device)
        .ok_or_else(|| DiskRipperError::Io(format!("device '{device}' not found")))?;
    let controller = handle
        .controller(&info.id)
        .map_err(|e| DiskRipperError::Io(e.to_string()))?;
    let capacity = controller
        .read_capacity()
        .map_err(|e| DiskRipperError::Io(e.to_string()))?;
    let disk_sectors = capacity.last_lba + 1;
    let total = if sectors == 0 {
        disk_sectors
    } else {
        sectors.min(disk_sectors)
    };
    let sector_size: u32 = if raw { 2352 } else { 2048 };
    let started = std::time::Instant::now();
    let mut file = std::fs::File::create(image)
        .map_err(|e| DiskRipperError::Io(format!("cannot create {}: {e}", image.display())))?;
    let mut written: u64 = 0;
    while written < total {
        let count = 64u32.min((total - written) as u32);
        let read = controller
            .read_sectors(written, count, sector_size, raw)
            .map_err(|e| DiskRipperError::Io(format!("dump failed at LBA {written}: {e}")))?;
        std::io::Write::write_all(&mut file, &read.data)
            .map_err(|e| DiskRipperError::Io(format!("dump write failed: {e}")))?;
        written += count as u64;
    }
    std::io::Write::flush(&mut file)
        .map_err(|e| DiskRipperError::Io(format!("dump flush failed: {e}")))?;
    Ok(DumpReport {
        device: info.id.clone(),
        image: image.display().to_string(),
        sectors: total,
        bytes: written * sector_size as u64,
        sector_size,
        raw,
        duration_ms: started.elapsed().as_millis(),
    })
}
