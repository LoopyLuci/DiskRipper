use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;

use eframe::egui;

use diskripper_core::DiskRipperError;
use diskripper_core::audio::{AudioCdReader, TrackInfo, extract_audio_track};
use diskripper_core::disc::DiscInfo;
use diskripper_core::drive::DriveInfo;
use diskripper_core::hardware::{
    HardwareHandle, VerifyProgress, VerifyReport, VerifyRunOptions, verify_image_resumable,
};
use diskripper_core::job::{Job, JobId, JobStatus};
use diskripper_core::ml::pipeline::PipelineResult;
use diskripper_core::rip::RipEngine;
use diskripper_core::settings::{Settings, SettingsManager};
use diskripper_core::types::{CompressionLevel, ImageFormat, ImageOptions};
use diskripper_hardware::types::{Diagnostics, DriveInfo as HwDriveInfo};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Tab {
    Drives,
    Hardware,
    Jobs,
    Audio,
    Verify,
    ML,
    Settings,
}

enum UiEvent {
    DrivesLoaded(Vec<DriveInfo>),
    DiscAnalyzed(DiscInfo),
    JobStarted(String),
    TracksLoaded(Vec<TrackInfo>),
    TrackExtracted(String),
    VerificationDone {
        path: String,
        valid: bool,
        message: String,
    },
    HardwareReady {
        handle: HardwareHandle,
        drives: Vec<HwDriveInfo>,
        status: String,
    },
    HardwareDrives(Vec<HwDriveInfo>),
    HardwareDiagnostics(Diagnostics),
    HardwareVerify(VerifyReport),
    HardwareVerifyProgress(VerifyProgress),
    HardwareStatus(String),
    HardwareError(String),
    Identified(PipelineResult),
    Status(String),
    Error(String),
}

#[derive(Debug)]
enum UiCommand {
    RefreshDrives,
    AnalyzeDrive(String),
    StartRip {
        drive_id: String,
        output_path: String,
    },
    CancelJob(String),
    LoadTracks {
        drive_path: String,
    },
    ExtractTrack {
        drive_path: String,
        track: TrackInfo,
        output_path: String,
    },
    IdentifyAudio {
        file_path: String,
    },
    SubmitFeedback {
        result: PipelineResult,
        title: String,
        artist: String,
    },
    SeedMusic {
        file_path: String,
        title: String,
        artist: String,
        album: String,
    },
    VerifyFile {
        drive_path: String,
        file_path: String,
    },
    SetupHardware {
        mock: bool,
    },
    RefreshHardware,
    DiagnoseHardware,
    VerifyHardware {
        device: String,
        image: String,
        raw: bool,
        max_sectors: usize,
        checkpoint: String,
        resume: bool,
        cancel: Arc<AtomicBool>,
    },
    #[cfg(feature = "test-hooks")]
    TestLongJob(u64),
    HardwareControl {
        device: String,
        action: String,
    },
}

pub struct DiskRipperApp {
    engine: Arc<RipEngine>,
    settings_manager: Arc<SettingsManager>,
    settings: Settings,
    drives: Vec<DriveInfo>,
    selected_drive: Option<usize>,
    disc_info: Option<DiscInfo>,
    jobs: Vec<Job>,
    tracks: Vec<TrackInfo>,
    current_tab: Tab,
    status_message: String,
    quit_confirm: bool,
    #[cfg(feature = "test-hooks")]
    test_close_at: Option<std::time::Instant>,
    output_path: String,
    ml_file_path: String,
    ml_result: Option<PipelineResult>,
    ml_feedback_title: String,
    ml_feedback_artist: String,
    ml_seed_title: String,
    ml_seed_artist: String,
    ml_seed_album: String,
    verification_message: String,
    hardware: Option<HardwareHandle>,
    hw_drives: Vec<HwDriveInfo>,
    hw_selected: Option<usize>,
    hw_diagnostics: Option<Diagnostics>,
    hw_verify: Option<VerifyReport>,
    hw_verify_progress: Option<VerifyProgress>,
    hw_checkpoint: String,
    hw_resume: bool,
    hw_verify_cancel: Arc<AtomicBool>,
    hw_image_path: String,
    hw_raw: bool,
    hw_max_sectors: usize,
    hw_speed_choice: u16,
    hw_status: String,
    cmd_tx: mpsc::Sender<UiCommand>,
    event_rx: mpsc::Receiver<UiEvent>,
}

impl DiskRipperApp {
    pub fn new(_cc: &eframe::CreationContext<'_>) -> Self {
        let engine = Arc::new(RipEngine::new());
        let drives = engine.drives();

        // Load settings from the platform config dir (same helper the
        // core logging module uses; APPDATA does not exist on Linux).
        let app_dir = diskripper_core::logging::get_config_dir();
        let settings_manager = Arc::new(SettingsManager::new(app_dir).unwrap_or_else(|_| {
            // Fallback: create with temp dir
            let tmp = std::env::temp_dir().join("diskripper");
            let _ = std::fs::create_dir_all(&tmp);
            SettingsManager::new(tmp).expect("Failed to create settings manager")
        }));
        let settings = settings_manager.get();

        #[cfg(feature = "test-hooks")]
        let test_close_at = std::env::var("DISKRIPPER_TEST_CLOSE_AFTER")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .map(|s| std::time::Instant::now() + std::time::Duration::from_secs(s));

        let (cmd_tx, cmd_rx) = mpsc::channel::<UiCommand>();
        let (event_tx, event_rx) = mpsc::channel::<UiEvent>();

        let engine_clone = engine.clone();
        let mut hardware_handle: Option<HardwareHandle> = None;
        thread::spawn(move || {
            while let Ok(cmd) = cmd_rx.recv() {
                match cmd {
                    UiCommand::RefreshDrives => {
                        let drives = engine_clone.drives();
                        let _ = event_tx.send(UiEvent::DrivesLoaded(drives));
                    }
                    UiCommand::AnalyzeDrive(drive_id) => {
                        let _ = event_tx.send(UiEvent::Status("Analyzing disc...".into()));
                        match engine_clone.analyze_drive(&drive_id) {
                            Ok(info) => {
                                let _ = event_tx.send(UiEvent::DiscAnalyzed(info));
                            }
                            Err(e) => {
                                let _ = event_tx.send(UiEvent::Error(e.to_string()));
                            }
                        }
                    }
                    UiCommand::StartRip {
                        drive_id,
                        output_path,
                    } => {
                        let _ = event_tx.send(UiEvent::Status("Starting rip...".into()));
                        let path = std::path::PathBuf::from(&output_path);
                        let options = ImageOptions {
                            format: ImageFormat::Iso,
                            compression: CompressionLevel::None,
                            split_size: None,
                        };
                        let engine = engine_clone.clone();
                        let tx = event_tx.clone();
                        thread::spawn(move || {
                            let rt = tokio::runtime::Runtime::new().unwrap();
                            rt.block_on(async move {
                                match engine.start_image_rip(&drive_id, &path, options).await {
                                    Ok(job_id) => {
                                        tracing::info!(
                                            "started rip job {} for {} -> {}",
                                            job_id,
                                            drive_id,
                                            path.display()
                                        );
                                        let _ = tx.send(UiEvent::JobStarted(job_id.to_string()));
                                    }
                                    Err(e) => {
                                        tracing::error!(
                                            "failed to start rip for {}: {}",
                                            drive_id,
                                            e
                                        );
                                        let _ = tx.send(UiEvent::Error(e.to_string()));
                                    }
                                }
                            });
                        });
                    }
                    UiCommand::CancelJob(job_id) => {
                        let id = JobId(job_id.clone());
                        match engine_clone.job_manager().cancel_job(&id) {
                            Ok(_) => {
                                let _ = event_tx
                                    .send(UiEvent::Status(format!("Job {} cancelled", job_id)));
                            }
                            Err(e) => {
                                let _ =
                                    event_tx.send(UiEvent::Error(format!("Cancel failed: {}", e)));
                            }
                        }
                    }
                    UiCommand::LoadTracks { drive_path } => {
                        let _ = event_tx.send(UiEvent::Status("Loading tracks...".into()));
                        let tx = event_tx.clone();
                        thread::spawn(move || {
                            let rt = tokio::runtime::Runtime::new().unwrap();
                            rt.block_on(async move {
                                // Get disc size first
                                let total_sectors =
                                    match diskripper_core::filesystem::reader::get_disc_size(
                                        &drive_path,
                                    ) {
                                        Ok(size) => size / 2352,
                                        Err(_) => 337500, // ~80 min CD default
                                    };
                                let mut reader = AudioCdReader::new(drive_path, total_sectors);
                                match reader.parse_toc() {
                                    Ok(tracks) => {
                                        let _ = tx.send(UiEvent::TracksLoaded(tracks));
                                    }
                                    Err(e) => {
                                        let _ = tx.send(UiEvent::Error(e.to_string()));
                                    }
                                }
                            });
                        });
                    }
                    UiCommand::ExtractTrack {
                        drive_path,
                        track,
                        output_path,
                    } => {
                        let _ = event_tx.send(UiEvent::Status(format!(
                            "Extracting track {}...",
                            track.track_number
                        )));
                        let tx = event_tx.clone();
                        thread::spawn(move || {
                            let rt = tokio::runtime::Runtime::new().unwrap();
                            rt.block_on(async move {
                                let path = std::path::PathBuf::from(&output_path);
                                let result = extract_audio_track(
                                    std::path::Path::new(&drive_path),
                                    track.start_sector,
                                    track.sector_count(),
                                    &path,
                                    true,
                                );
                                match result {
                                    Ok(_) => {
                                        let _ = tx.send(UiEvent::TrackExtracted(output_path));
                                    }
                                    Err(e) => {
                                        let _ = tx.send(UiEvent::Error(e.to_string()));
                                    }
                                }
                            });
                        });
                    }
                    UiCommand::IdentifyAudio { file_path } => {
                        let _ = event_tx.send(UiEvent::Status("Identifying audio...".into()));
                        let engine = engine_clone.clone();
                        let tx = event_tx.clone();
                        thread::spawn(move || {
                            let rt = tokio::runtime::Runtime::new().unwrap();
                            rt.block_on(async move {
                                match std::fs::read(&file_path) {
                                    Ok(data) => {
                                        // Parse WAV header to extract PCM samples
                                        let samples = parse_wav_samples(&data);
                                        if samples.is_empty() {
                                            let _ = tx.send(UiEvent::Error(
                                                "Could not parse WAV file or file is empty".into(),
                                            ));
                                            return;
                                        }
                                        match engine.identify_audio(&samples, 44100) {
                                            Ok(result) => {
                                                let _ = tx.send(UiEvent::Identified(result));
                                            }
                                            Err(e) => {
                                                let _ = tx.send(UiEvent::Error(e.to_string()));
                                            }
                                        }
                                    }
                                    Err(e) => {
                                        let _ = tx.send(UiEvent::Error(e.to_string()));
                                    }
                                }
                            });
                        });
                    }
                    UiCommand::SubmitFeedback {
                        result,
                        title,
                        artist,
                    } => {
                        let artist_opt = if artist.trim().is_empty() {
                            None
                        } else {
                            Some(artist.as_str())
                        };
                        match engine_clone
                            .ml_pipeline
                            .provide_feedback(&result, &title, artist_opt)
                        {
                            Ok(_) => {
                                let _ = event_tx.send(UiEvent::Status(
                                    "Feedback saved for future training".into(),
                                ));
                            }
                            Err(e) => {
                                let _ = event_tx
                                    .send(UiEvent::Error(format!("Feedback failed: {}", e)));
                            }
                        }
                    }
                    UiCommand::SeedMusic {
                        file_path,
                        title,
                        artist,
                        album,
                    } => {
                        let _ = event_tx
                            .send(UiEvent::Status("Seeding local music database...".into()));
                        let engine = engine_clone.clone();
                        let tx = event_tx.clone();
                        thread::spawn(move || {
                            let rt = tokio::runtime::Runtime::new().unwrap();
                            rt.block_on(async move {
                                match std::fs::read(&file_path) {
                                    Ok(data) => {
                                        let samples = parse_wav_samples(&data);
                                        if samples.is_empty() {
                                            let _ = tx.send(UiEvent::Error(
                                                "Could not parse WAV file or file is empty".into(),
                                            ));
                                            return;
                                        }
                                        match engine.add_music_entry(
                                            &samples, 44100, &title, &artist, &album, None, None,
                                            None,
                                        ) {
                                            Ok(hash) => {
                                                let _ = tx.send(UiEvent::Status(format!(
                                                    "Seeded local database (hash {}): {} - {}",
                                                    hash, artist, title
                                                )));
                                            }
                                            Err(e) => {
                                                let _ = tx.send(UiEvent::Error(format!(
                                                    "Seeding failed: {}",
                                                    e
                                                )));
                                            }
                                        }
                                    }
                                    Err(e) => {
                                        let _ = tx.send(UiEvent::Error(e.to_string()));
                                    }
                                }
                            });
                        });
                    }
                    UiCommand::SetupHardware { mock } => match HardwareHandle::new(mock) {
                        Ok(handle) => {
                            let drives = handle.drives();
                            let status = format!(
                                "{} drive(s) detected [{}]",
                                drives.len(),
                                handle.backend_name()
                            );
                            let sent = handle.clone();
                            hardware_handle = Some(handle);
                            let _ = event_tx.send(UiEvent::HardwareReady {
                                handle: sent,
                                drives,
                                status,
                            });
                        }
                        Err(e) => {
                            let _ = event_tx.send(UiEvent::HardwareError(e.to_string()));
                        }
                    },
                    UiCommand::RefreshHardware => {
                        if let Some(handle) = &hardware_handle {
                            let drives = handle.drives();
                            let _ = event_tx.send(UiEvent::HardwareDrives(drives));
                        } else {
                            let _ = event_tx
                                .send(UiEvent::HardwareError("Hardware is not initialized".into()));
                        }
                    }
                    UiCommand::DiagnoseHardware => {
                        if let Some(handle) = &hardware_handle {
                            let diag = handle.diagnose();
                            let _ = event_tx.send(UiEvent::HardwareDiagnostics(diag));
                        }
                    }
                    UiCommand::VerifyHardware {
                        device,
                        image,
                        raw,
                        max_sectors,
                        checkpoint,
                        resume,
                        cancel,
                    } => {
                        let handle = hardware_handle.clone();
                        let tx = event_tx.clone();
                        let device = device.clone();
                        let image = image.clone();
                        let checkpoint_buf = if checkpoint.is_empty() {
                            None
                        } else {
                            Some(std::path::PathBuf::from(checkpoint))
                        };
                        std::thread::spawn(move || {
                            let options = VerifyRunOptions::new(checkpoint_buf.as_deref())
                                .resume(resume)
                                .with_cancel(cancel);
                            let Some(handle) = handle else {
                                let _ = tx.send(UiEvent::HardwareError(
                                    "Hardware is not initialized".into(),
                                ));
                                return;
                            };
                            let _ =
                                tx.send(UiEvent::Status("Verifying image against disc...".into()));
                            let result = verify_image_resumable(
                                &handle,
                                &device,
                                std::path::Path::new(&image),
                                raw,
                                max_sectors,
                                &options,
                                |progress| {
                                    let _ = tx.send(UiEvent::HardwareVerifyProgress(progress));
                                },
                            );
                            match result {
                                Ok(report) => {
                                    let _ = tx.send(UiEvent::HardwareVerify(report));
                                }
                                Err(DiskRipperError::VerificationCancelled) => {
                                    let _ = tx.send(UiEvent::HardwareStatus(
                                        "Verification cancelled".into(),
                                    ));
                                }
                                Err(e) => {
                                    let _ = tx.send(UiEvent::HardwareError(e.to_string()));
                                }
                            }
                        });
                    }
                    #[cfg(feature = "test-hooks")]
                    UiCommand::TestLongJob(seconds) => {
                        let mgr = engine_clone.job_manager();
                        let id = mgr.create_job("TEST long-running job");
                        let _ = mgr.set_status(&id, JobStatus::Running);
                        tracing::info!("TEST long job started {}", id);
                        let tx = event_tx.clone();
                        thread::spawn(move || {
                            thread::sleep(std::time::Duration::from_secs(seconds));
                            let _ = mgr.set_status(&id, JobStatus::Completed);
                            let _ = tx.send(UiEvent::Status("TEST long job completed".into()));
                            tracing::info!("TEST long job completed {}", id);
                        });
                    }
                    UiCommand::HardwareControl { device, action } => {
                        let result: Result<String, String> = (|| {
                            let ctrl = hardware_handle
                                .as_ref()
                                .and_then(|h| h.controller(&device).ok())
                                .ok_or("Device not found")?;
                            match action.as_str() {
                                "eject" => ctrl
                                    .eject()
                                    .map_err(|e| e.to_string())
                                    .map(|_| "Ejected".to_string()),
                                "load" => ctrl
                                    .load()
                                    .map_err(|e| e.to_string())
                                    .map(|_| "Loaded".to_string()),
                                "start" => ctrl
                                    .start()
                                    .map_err(|e| e.to_string())
                                    .map(|_| "Started".to_string()),
                                "stop" => ctrl
                                    .stop()
                                    .map_err(|e| e.to_string())
                                    .map(|_| "Stopped".to_string()),
                                "set_speed" => {
                                    let speed = action
                                        .split(':')
                                        .nth(1)
                                        .and_then(|v| v.parse::<u16>().ok())
                                        .ok_or("Invalid speed")?;
                                    ctrl.set_speed(speed)
                                        .map_err(|e| e.to_string())
                                        .map(|_| format!("Set speed to {speed}x"))
                                }
                                other => Err(format!("Unknown control action: {other}")),
                            }
                        })();
                        let _ = event_tx.send(UiEvent::HardwareStatus(match result {
                            Ok(msg) => msg,
                            Err(e) => format!("Control failed: {e}"),
                        }));
                    }
                    UiCommand::VerifyFile {
                        drive_path,
                        file_path,
                    } => {
                        let _ = event_tx.send(UiEvent::Status("Verifying...".into()));
                        let engine = engine_clone.clone();
                        let tx = event_tx.clone();
                        thread::spawn(move || {
                            let rt = tokio::runtime::Runtime::new().unwrap();
                            rt.block_on(async move {
                                let drive = std::path::PathBuf::from(&drive_path);
                                let file = std::path::PathBuf::from(&file_path);
                                let total_size = std::fs::metadata(&file)
                                    .map(|m| m.len())
                                    .unwrap_or(0);
                                if total_size == 0 {
                                    let _ = tx.send(UiEvent::Error(format!(
                                        "Cannot verify {}: file missing or empty",
                                        file_path
                                    )));
                                    return;
                                }
                                let jm = engine.job_manager();
                                let job_id = jm.create_job("GUI Verify".to_string());
                                let _ = jm.set_status(&job_id, JobStatus::Running);
                                match diskripper_core::filesystem::verify::verify_disc_image(
                                    jm.clone(),
                                    job_id.clone(),
                                    &drive,
                                    &file,
                                    total_size,
                                ) {
                                    Ok(results) => {
                                        let passed =
                                            results.iter().filter(|r| r.valid).count();
                                        let total = results.len();
                                        let valid = total > 0 && passed == total;
                                        let _ = jm.set_status(
                                            &job_id,
                                            if valid {
                                                JobStatus::Completed
                                            } else {
                                                JobStatus::Failed
                                            },
                                        );
                                        let msg = if valid {
                                            format!(
                                                "Verification PASSED ({}/{} sector batches, {} bytes verified)",
                                                passed,
                                                total,
                                                results.iter().map(|r| r.bytes_verified).sum::<u64>()
                                            )
                                        } else {
                                            format!(
                                                "Verification FAILED ({}/{} sector batches passed)",
                                                passed, total
                                            )
                                        };
                                        let _ = tx.send(UiEvent::VerificationDone {
                                            path: file_path.clone(),
                                            valid,
                                            message: msg,
                                        });
                                    }
                                    Err(e) => {
                                        let _ = jm.set_error(&job_id, e.to_string());
                                        let _ = tx.send(UiEvent::Error(e.to_string()));
                                    }
                                }
                            });
                        });
                    }
                }
            }
        });

        let output_path = settings.default_output_dir.to_string_lossy().to_string();
        let mock_hardware = settings.hardware_mock;
        let verify_raw = settings.hardware_verify_raw;
        let max_sectors = settings.hardware_max_sectors;
        let cache_dir = diskripper_core::logging::get_cache_dir();
        let _ = std::fs::create_dir_all(&cache_dir);
        let default_checkpoint = cache_dir.join("verify.state").to_string_lossy().to_string();
        let _ = cmd_tx.send(UiCommand::SetupHardware {
            mock: mock_hardware,
        });

        #[cfg(feature = "test-hooks")]
        {
            for drive in engine.drives() {
                tracing::info!(
                    "engine drive: id={} path={} has_disc={}",
                    drive.id,
                    drive.path,
                    drive.has_disc
                );
            }
            let mock = std::env::var("DISKRIPPER_TEST_MOCK").is_ok();
            let drive_id = std::env::var("DISKRIPPER_TEST_RIP_DRIVE").ok();
            let output_path = std::env::var("DISKRIPPER_TEST_RIP_OUTPUT").ok();
            tracing::info!(
                "test hooks: mock={} drive={} output={}",
                mock,
                drive_id.as_deref().unwrap_or("<none>"),
                output_path.as_deref().unwrap_or("<none>")
            );
            if mock {
                let _ = cmd_tx.send(UiCommand::SetupHardware { mock: true });
            }
            if let Some(drive_id) = drive_id {
                let output_path =
                    output_path.unwrap_or_else(|| "/tmp/diskripper-gui-test.iso".to_string());
                let _ = cmd_tx.send(UiCommand::StartRip {
                    drive_id,
                    output_path,
                });
            }
            if let Ok(seconds) = std::env::var("DISKRIPPER_TEST_LONGJOB") {
                if let Ok(seconds) = seconds.parse::<u64>() {
                    let _ = cmd_tx.send(UiCommand::TestLongJob(seconds));
                }
            }
        }

        Self {
            engine,
            settings_manager,
            settings,
            drives,
            selected_drive: None,
            disc_info: None,
            jobs: Vec::new(),
            tracks: Vec::new(),
            current_tab: Tab::Drives,
            status_message: "Ready".into(),
            quit_confirm: false,
            #[cfg(feature = "test-hooks")]
            test_close_at,
            output_path,
            ml_file_path: String::new(),
            ml_result: None,
            ml_feedback_title: String::new(),
            ml_feedback_artist: String::new(),
            ml_seed_title: String::new(),
            ml_seed_artist: String::new(),
            ml_seed_album: String::new(),
            verification_message: String::new(),
            hardware: None,
            hw_drives: Vec::new(),
            hw_selected: None,
            hw_diagnostics: None,
            hw_verify: None,
            hw_verify_progress: None,
            hw_checkpoint: default_checkpoint,
            hw_resume: false,
            hw_verify_cancel: Arc::new(AtomicBool::new(false)),
            hw_image_path: String::new(),
            hw_raw: verify_raw,
            hw_max_sectors: max_sectors,
            hw_speed_choice: 0,
            hw_status: "Probing optical hardware…".into(),
            cmd_tx,
            event_rx,
        }
    }

    fn process_events(&mut self) {
        while let Ok(event) = self.event_rx.try_recv() {
            match event {
                UiEvent::DrivesLoaded(drives) => {
                    self.drives = drives;
                    self.status_message = "Drives refreshed".into();
                }
                UiEvent::DiscAnalyzed(info) => {
                    self.disc_info = Some(info);
                    self.status_message = "Disc analyzed".into();
                }
                UiEvent::JobStarted(job_id) => {
                    self.status_message = format!("Job {} started", job_id);
                    self.current_tab = Tab::Jobs;
                }
                UiEvent::TracksLoaded(tracks) => {
                    self.tracks = tracks;
                    self.status_message = format!("Loaded {} tracks", self.tracks.len());
                }
                UiEvent::TrackExtracted(path) => {
                    self.status_message = format!("Extracted to {}", path);
                }
                UiEvent::VerificationDone {
                    path,
                    valid,
                    message,
                } => {
                    self.verification_message = message;
                    self.status_message = if valid {
                        format!("Verification PASSED: {}", path)
                    } else {
                        format!("Verification FAILED: {}", path)
                    };
                }
                UiEvent::Identified(result) => {
                    self.ml_result = Some(result);
                    self.status_message = "Identification complete".into();
                }
                UiEvent::Status(msg) => {
                    self.status_message = msg;
                }
                UiEvent::Error(err) => {
                    self.status_message = format!("Error: {}", err);
                }
                UiEvent::HardwareReady {
                    handle,
                    drives,
                    status,
                } => {
                    self.hardware = Some(handle);
                    self.hw_drives = drives;
                    self.status_message = status.clone();
                    self.hw_status = status;
                }
                UiEvent::HardwareDrives(drives) => {
                    self.hw_drives = drives;
                    self.hw_status = "Drive list refreshed".into();
                }
                UiEvent::HardwareDiagnostics(diag) => {
                    self.hw_diagnostics = Some(diag);
                    self.hw_status = "Diagnostics complete".into();
                }
                UiEvent::HardwareVerifyProgress(progress) => {
                    self.hw_verify_progress = Some(progress);
                }
                UiEvent::HardwareVerify(report) => {
                    self.hw_verify_progress = None;
                    self.hw_verify = Some(report);
                    self.hw_status = if self.hw_verify.as_ref().map(|r| r.valid).unwrap_or(false) {
                        "Verification passed".into()
                    } else {
                        "Verification failed".into()
                    };
                }
                UiEvent::HardwareStatus(msg) => {
                    self.status_message = msg.clone();
                    self.hw_status = msg;
                }
                UiEvent::HardwareError(err) => {
                    self.hw_status = format!("Error: {err}");
                }
            }
        }
    }

    fn render_side_panel(&mut self, ctx: &egui::Context) {
        egui::SidePanel::left("side_panel")
            .max_width(180.0)
            .show(ctx, |ui| {
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new("💿 DiskRipper").size(18.0).strong());
                    ui.label(
                        egui::RichText::new("Optical backup toolkit")
                            .size(11.0)
                            .weak(),
                    );
                    ui.add_space(6.0);
                    ui.separator();

                    let tabs = [
                        (Tab::Drives, "💾 Drives"),
                        (Tab::Hardware, "🖥 Hardware"),
                        (Tab::Jobs, "Jobs"),
                        (Tab::Audio, "Audio CD"),
                        (Tab::Verify, "Verify"),
                        (Tab::ML, "ML Identify"),
                        (Tab::Settings, "Settings"),
                    ];

                    for (tab, label) in &tabs {
                        let active = self.current_tab == *tab;
                        let response = ui.selectable_label(active, *label);
                        if response.clicked() {
                            self.current_tab = *tab;
                        }
                    }
                    ui.add_space(6.0);
                    ui.separator();
                    let backend = self
                        .hardware
                        .as_ref()
                        .map(|h| h.backend_name())
                        .unwrap_or("starting…");
                    ui.label(
                        egui::RichText::new(format!("v{} • {backend}", env!("CARGO_PKG_VERSION")))
                            .size(10.0)
                            .weak(),
                    );
                });
            });
    }

    fn render_top_panel(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("top_panel")
            .min_height(40.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let color = if self.status_message.starts_with("Error") {
                        egui::Color32::from_rgb(230, 110, 110)
                    } else {
                        egui::Color32::from_rgb(80, 200, 120)
                    };
                    ui.label(egui::RichText::new("●").color(color).size(14.0));
                    ui.label(&self.status_message);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("⏸ Background").clicked() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                            self.status_message = "Moved to background — jobs keep running.".into();
                        }
                        let quit_label = if self.jobs_running() {
                            "⏻ Quit (stops jobs)"
                        } else {
                            "Quit"
                        };
                        if ui.button(quit_label).clicked() {
                            if self.jobs_running() {
                                self.quit_confirm = true;
                            } else {
                                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                            }
                        }
                        let label = if self.settings.theme == "light" {
                            "🌙 Dark"
                        } else {
                            "☀️ Light"
                        };
                        if ui.button(label).clicked() {
                            self.settings.theme = if self.settings.theme == "light" {
                                "dark".into()
                            } else {
                                "light".into()
                            };
                        }
                    });
                });
            });
    }

    fn render_drives_tab(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("Optical Drives");
            ui.separator();

            if ui.button("Refresh Drives").clicked() {
                let _ = self.cmd_tx.send(UiCommand::RefreshDrives);
            }

            ui.separator();

            if self.drives.is_empty() {
                ui.label(
                    egui::RichText::new("No optical drives detected.")
                        .size(16.0)
                        .color(egui::Color32::YELLOW),
                );
                return;
            }

            egui::ScrollArea::vertical().show(ui, |ui| {
                for (i, drive) in self.drives.iter().enumerate() {
                    let selected = self.selected_drive == Some(i);
                    let frame = egui::Frame::window(ui.style()).fill(if selected {
                        ui.visuals().extreme_bg_color
                    } else {
                        ui.visuals().faint_bg_color
                    });

                    frame.show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new("💾").size(24.0));
                            ui.vertical(|ui| {
                                ui.label(egui::RichText::new(&drive.path).size(16.0).strong());
                                ui.label(
                                    egui::RichText::new(format!("{}", drive.drive_type))
                                        .size(12.0)
                                        .color(egui::Color32::GRAY),
                                );
                                if let Some(label) = &drive.label {
                                    ui.label(egui::RichText::new(label).size(12.0));
                                }
                            });
                        });
                        ui.separator();
                        ui.horizontal(|ui| {
                            if ui.button("Select").clicked() {
                                self.selected_drive = Some(i);
                            }
                            if ui.button("Analyze").clicked() {
                                let _ = self.cmd_tx.send(UiCommand::AnalyzeDrive(drive.id.clone()));
                            }
                            if ui.button("Rip").clicked() {
                                let safe_id: String = drive
                                    .id
                                    .chars()
                                    .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                                    .collect();
                                let output = format!(
                                    "{}/{}.iso",
                                    self.output_path.trim_end_matches('/'),
                                    safe_id
                                );
                                let _ = self.cmd_tx.send(UiCommand::StartRip {
                                    drive_id: drive.id.clone(),
                                    output_path: output,
                                });
                            }
                        });
                    });
                }
            });

            if let Some(info) = &self.disc_info {
                ui.separator();
                ui.heading("Disc Information");
                ui.label(format!("Type: {:?}", info.disc_type));
                ui.label(format!("Label: {}", info.label.as_deref().unwrap_or("N/A")));
                ui.label(format!("Total: {} MB", info.total_size / 1_000_000));
                ui.label(format!("Used: {} MB", info.used_size / 1_000_000));
                ui.label(format!("Sessions: {}", info.sessions));
                ui.label(format!("Tracks: {}", info.tracks));
            }
        });
    }

    fn render_hardware_tab(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.heading("Optical Hardware");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Diagnose").clicked() {
                        let _ = self.cmd_tx.send(UiCommand::DiagnoseHardware);
                    }
                    if ui.button("Refresh").clicked() {
                        let _ = self.cmd_tx.send(UiCommand::RefreshHardware);
                    }
                });
            });

            ui.horizontal(|ui| {
                let backend = self
                    .hardware
                    .as_ref()
                    .map(|h| h.backend_name())
                    .unwrap_or("uninitialized");
                ui.label(egui::RichText::new(format!("Backend: {backend}")).weak());
                ui.separator();
                ui.label(egui::RichText::new(&self.hw_status).weak());
                if self.hardware.is_none() && ui.small_button("Retry probe").clicked() {
                    let mock = self.settings.hardware_mock;
                    let _ = self.cmd_tx.send(UiCommand::SetupHardware { mock });
                }
            });
            ui.separator();

            if self.hw_drives.is_empty() {
                ui.add_space(24.0);
                ui.vertical_centered(|ui| {
                    ui.label(egui::RichText::new("No optical drives shown").size(18.0).strong());
                    ui.add_space(4.0);
                    ui.label(
                        "Plug in a disc, or enable mock hardware in Settings to explore the full feature set without a drive.",
                    );
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        if ui.button("Refresh drives").clicked() {
                            let _ = self.cmd_tx.send(UiCommand::RefreshHardware);
                        }
                        if ui.button("Enable mock hardware").clicked() {
                            self.settings.hardware_mock = true;
                            let _ = self.cmd_tx.send(UiCommand::SetupHardware { mock: true });
                        }
                    });
                });
                return;
            }

            // Drive selector as a row of cards.
            egui::ScrollArea::horizontal().show(ui, |ui| {
                ui.horizontal(|ui| {
                    for (i, drive) in self.hw_drives.iter().enumerate() {
                        let selected = self.hw_selected == Some(i);
                        let fill = if selected {
                            ui.visuals().selection.bg_fill
                        } else {
                            ui.visuals().faint_bg_color
                        };
                        let card = egui::Frame::group(ui.style())
                            .fill(fill)
                            .show(ui, |ui| {
                                ui.set_min_width(230.0);
                                ui.vertical(|ui| {
                                    ui.label(egui::RichText::new(&drive.name).strong());
                                    ui.label(
                                        egui::RichText::new(drive.label().unwrap_or("no media"))
                                            .weak(),
                                    );
                                    if let Some(media) = &drive.media {
                                        ui.label(format!(
                                            "{} • {} sectors",
                                            media.kind.as_str(),
                                            media.last_lba + 1
                                        ));
                                    } else {
                                        ui.label("no media");
                                    }
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "{:?} • {}",
                                            drive.bus,
                                            drive.status.as_str()
                                        ))
                                        .size(11.0)
                                        .weak(),
                                    );
                                });
                            });
                        if card.response.clicked() {
                            self.hw_selected = Some(i);
                        }
                    }
                });
            });
            ui.add_space(6.0);

            let Some(idx) = self.hw_selected.filter(|i| *i < self.hw_drives.len()) else {
                ui.label("Select a drive to inspect it.");
                return;
            };
            let drive = self.hw_drives[idx].clone();
            let toc = self
                .hardware
                .as_ref()
                .and_then(|h| h.toc(&drive.id).ok());

            ui.horizontal(|ui| {
                ui.heading(&drive.name);
                ui.separator();
                ui.label(
                    egui::RichText::new(format!(
                        "{} • {:?} • {}",
                        drive.model.as_deref().unwrap_or("unknown model"),
                        drive.kind,
                        drive.status.as_str()
                    ))
                    .weak(),
                );
            });

            ui.horizontal_wrapped(|ui| {
                ui.label(egui::RichText::new("Media").strong());
                if let Some(media) = &drive.media {
                    ui.label(
                        egui::RichText::new(format!(
                            "{} • label: {} • {} sessions • {} tracks • {} byte/sector",
                            media.kind.as_str(),
                            media.label.clone().unwrap_or_else(|| "none".into()),
                            media.sessions,
                            media.tracks,
                            media.sector_size
                        )),
                    );
                    if let Some(fs) = &media.filesystem {
                        ui.label(egui::RichText::new(format!("Filesystem: {fs}")).weak());
                    }
                } else {
                    ui.label(egui::RichText::new("No media in the drive").color(egui::Color32::YELLOW));
                }
            });

            ui.separator();
            ui.label(egui::RichText::new("Device information").strong());
            let info_rows: Vec<(String, String)> = vec![
                ("ID".into(), drive.id.clone()),
                ("Device path".into(), drive.device_path.clone()),
                ("Firmware".into(), drive.firmware.clone().unwrap_or_else(|| "-".into())),
                ("Serial".into(), drive.serial.clone().unwrap_or_else(|| "-".into())),
                (
                    "Capacity".into(),
                    match drive.last_lba {
                        Some(lba) => format!(
                            "{} sectors ({} bytes)",
                            lba + 1,
                            (lba + 1) * drive.sector_size as u64
                        ),
                        None => "unknown".into(),
                    },
                ),
                (
                    "Mount".into(),
                    drive.mount_path.clone().unwrap_or_else(|| "-".into()),
                ),
                (
                    "Discovered".into(),
                    drive.discovered_at.to_rfc3339(),
                ),
            ];
            egui::Grid::new("hw_device_info")
                .num_columns(2)
                .spacing([12.0, 4.0])
                .show(ui, |ui| {
                    for (key, value) in info_rows {
                        ui.label(egui::RichText::new(key).weak());
                        ui.label(value);
                        ui.end_row();
                    }
                });

            ui.separator();
            ui.label(egui::RichText::new("Capabilities").strong());
            ui.horizontal_wrapped(|ui| {
                for (feature, supported) in drive.capabilities.all_features() {
                    let (icon, color) = if supported {
                        ("✓", egui::Color32::from_rgb(80, 200, 120))
                    } else {
                        ("•", egui::Color32::GRAY)
                    };
                    ui.label(
                        egui::RichText::new(format!("{icon} {feature}"))
                            .color(color)
                            .size(12.0),
                    );
                }
            });

            if let Some(toc) = &toc {
                ui.separator();
                ui.label(
                    egui::RichText::new(format!(
                        "Table of contents — {} tracks (first {}, last {})",
                        toc.tracks.len(),
                        toc.first_track,
                        toc.last_track
                    ))
                    .strong(),
                );
                egui::Grid::new("hw_toc")
                    .num_columns(4)
                    .spacing([10.0, 3.0])
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new("Trk").weak());
                        ui.label(egui::RichText::new("Control").weak());
                        ui.label(egui::RichText::new("Start LBA").weak());
                        ui.label(egui::RichText::new("Duration").weak());
                        ui.end_row();
                        for track in &toc.tracks {
                            ui.label(track.number.to_string());
                            ui.label(format!("0x{:02X}", track.control));
                            ui.label(track.start_lba.to_string());
                            let duration = track
                                .duration_frames
                                .map(|f| format!("{:02}:{:02}:{:02}", f / 75 / 60, (f / 75) % 60, f % 75))
                                .unwrap_or_else(|| "-".into());
                            ui.label(duration);
                            ui.end_row();
                        }
                    });
                        } else if drive.capabilities.read_toc {
                ui.label(egui::RichText::new("TOC is available but could not be read.").weak());
            }

            ui.separator();
            ui.label(egui::RichText::new("Drive controls").strong());
            ui.horizontal(|ui| {
                if ui.button("Eject").clicked() {
                    let _ = self.cmd_tx.send(UiCommand::HardwareControl {
                        device: drive.id.clone(),
                        action: "eject".into(),
                    });
                }
                if ui.button("Load").clicked() {
                    let _ = self.cmd_tx.send(UiCommand::HardwareControl {
                        device: drive.id.clone(),
                        action: "load".into(),
                    });
                }
                ui.label("Speed:");
                egui::ComboBox::from_id_source("hw_speed_combo")
                    .selected_text("change…")
                    .show_ui(ui, |ui| {
                        for speed in [1u16, 2, 4, 8, 16, 24, 32, 48, 52] {
                            ui.selectable_value(
                                &mut self.hw_speed_choice,
                                speed,
                                format!("{speed}x"),
                            );
                        }
                    });
                if self.hw_speed_choice != 0
                    && ui
                        .button(format!("Apply {}x", self.hw_speed_choice))
                        .clicked()
                    {
                        let speed = self.hw_speed_choice;
                        let _ = self.cmd_tx.send(UiCommand::HardwareControl {
                            device: drive.id.clone(),
                            action: format!("set_speed:{speed}"),
                        });
                        self.hw_speed_choice = 0;
                    }
            });

            ui.separator();
            ui.label(egui::RichText::new("Verify image against disc").strong());
            ui.horizontal(|ui| {
                ui.label("Image:");
                ui.text_edit_singleline(&mut self.hw_image_path);
            });
            ui.horizontal(|ui| {
                ui.label("Checkpoint:");
                ui.text_edit_singleline(&mut self.hw_checkpoint);
                ui.checkbox(&mut self.hw_resume, "Resume");
            });
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.hw_raw, "Raw 2352 (audio/data)");
                ui.label("Sectors:");
                ui.add(
                    egui::DragValue::new(&mut self.hw_max_sectors)
                        .range(0..=20_000_000)
                        .suffix(" (0 = all)"),
                );
                if ui.button("Cancel").clicked() {
                    self.hw_verify_cancel.store(true, Ordering::Relaxed);
                }
                if ui.button("Verify").clicked() {
                    let max = if self.hw_max_sectors == 0 {
                        usize::MAX
                    } else {
                        self.hw_max_sectors
                    };
                    self.hw_verify = None;
                    self.hw_verify_progress = None;
                    self.hw_verify_cancel = Arc::new(AtomicBool::new(false));
                    let cancel = self.hw_verify_cancel.clone();
                    let _ = self.cmd_tx.send(UiCommand::VerifyHardware {
                        device: drive.id.clone(),
                        image: self.hw_image_path.clone(),
                        raw: self.hw_raw,
                        max_sectors: max,
                        checkpoint: self.hw_checkpoint.clone(),
                        resume: self.hw_resume,
                        cancel,
                    });
                }
                ui.label(egui::RichText::new("Verification compares the image to the disc sector by sector.").weak());
            });

            if let Some(progress) = &self.hw_verify_progress {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.add(
                        egui::ProgressBar::new((progress.percent() / 100.0) as f32)
                            .show_percentage()
                            .desired_width(280.0),
                    );
                    ui.label(format!(
                        "{} / {} sectors • eta {}",
                        progress.sectors_compared,
                        progress.sectors_total,
                        format_eta(progress.eta_secs.unwrap_or(0.0))
                    ));
                });
            }

            if let Some(report) = &self.hw_verify {
                ui.add_space(4.0);
                let color = if report.valid {
                    egui::Color32::from_rgb(80, 200, 120)
                } else {
                    egui::Color32::from_rgb(230, 110, 110)
                };
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    ui.label(
                        egui::RichText::new(if report.valid {
                            "✓ Verification passed"
                        } else {
                            "✗ Verification failed"
                        })
                        .color(color)
                        .strong(),
                    );
                    ui.label(&report.message);
                    ui.label(format!(
                        "Compared {} of {} sectors; matched {}; mismatched {}",
                        report.sectors_compared, report.image_sectors, report.sectors_matched, report.mismatched_sectors
                    ));
                    if let Some(lba) = report.first_mismatch {
                        ui.label(
                            egui::RichText::new(format!("First mismatch at LBA {lba}"))
                                .color(egui::Color32::YELLOW),
                        );
                    }
                });
            }

            ui.separator();
            ui.collapsing("Diagnostics", |ui| {
                match &self.hw_diagnostics {
                    None => {
                        ui.label("Run diagnostics to check the backend, drives, and media.");
                    }
                    Some(diag) => {
                        ui.label(format!(
                            "Backend: {} • probed {}",
                            diag.backend.as_str(),
                            diag.probed_at
                        ));
                        ui.add_space(4.0);
                        for check in &diag.checks {
                            let color = match check.status {
                                diskripper_hardware::types::CheckStatus::Pass => {
                                    egui::Color32::from_rgb(80, 200, 120)
                                }
                                diskripper_hardware::types::CheckStatus::Warning => {
                                    egui::Color32::from_rgb(230, 200, 90)
                                }
                                diskripper_hardware::types::CheckStatus::Error => {
                                    egui::Color32::from_rgb(230, 110, 110)
                                }
                                diskripper_hardware::types::CheckStatus::Skipped => {
                                    egui::Color32::GRAY
                                }
                            };
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new(format!("[{}]", check.status.as_str()))
                                        .color(color)
                                        .strong(),
                                );
                                ui.vertical(|ui| {
                                    ui.label(&check.name);
                                    ui.label(&check.message);
                                    if let Some(suggestion) = &check.suggestion {
                                        ui.label(
                                            egui::RichText::new(format!("→ {suggestion}"))
                                                .color(egui::Color32::YELLOW)
                                                .size(12.0),
                                        );
                                    }
                                });
                            });
                            ui.separator();
                        }
                    }
                }
            });
        });
    }

    fn render_jobs_tab(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("Jobs");
            ui.separator();

            if self.jobs.is_empty() {
                ui.label(
                    egui::RichText::new("No jobs yet. Start a rip from the Drives tab.")
                        .size(14.0)
                        .color(egui::Color32::GRAY),
                );
                return;
            }

            let mut cancel_requested: Option<String> = None;
            egui::ScrollArea::vertical().show(ui, |ui| {
                for job in &self.jobs {
                    let status_color = match job.status {
                        JobStatus::Completed => egui::Color32::GREEN,
                        JobStatus::Failed => egui::Color32::RED,
                        JobStatus::Running => egui::Color32::BLUE,
                        JobStatus::Cancelled => egui::Color32::YELLOW,
                        _ => egui::Color32::WHITE,
                    };

                    egui::Frame::window(ui.style()).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(job.id.to_string())
                                    .size(12.0)
                                    .monospace(),
                            );
                            ui.label(egui::RichText::new(job.name.clone()).size(14.0));
                            ui.label(
                                egui::RichText::new(format!("{}", job.status))
                                    .size(14.0)
                                    .color(status_color),
                            );
                        });
                        ui.separator();
                        ui.horizontal(|ui| {
                            ui.label(format!("{:.1}%", job.progress.percent()));
                            ui.add(
                                egui::ProgressBar::new(job.progress.percent() as f32 / 100.0)
                                    .show_percentage(),
                            );
                        });
                        if let Some(err) = &job.error {
                            ui.label(egui::RichText::new(err).color(egui::Color32::RED));
                        }
                        if matches!(job.status, JobStatus::Running | JobStatus::Queued)
                            && ui.button("Cancel job").clicked()
                        {
                            cancel_requested = Some(job.id.to_string());
                        }
                    });
                    ui.separator();
                }
            });
            if let Some(job_id) = cancel_requested {
                self.status_message = format!("Cancelling job {}...", job_id);
                let _ = self.cmd_tx.send(UiCommand::CancelJob(job_id));
            }
        });
    }

    fn render_audio_tab(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("Audio CD Extraction");
            ui.separator();

            if let Some(idx) = self.selected_drive {
                let drive = self.drives[idx].clone();
                ui.label(format!("Drive: {}", drive.path));
                ui.separator();

                ui.horizontal(|ui| {
                    if ui.button("Load Tracks").clicked() {
                        let _ = self.cmd_tx.send(UiCommand::LoadTracks {
                            drive_path: drive.raw_path().to_string(),
                        });
                    }
                });

                ui.separator();

                if !self.tracks.is_empty() {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        for track in &self.tracks {
                            egui::Frame::window(ui.style()).show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(format!("Track {:02}", track.track_number));
                                    let mins = (track.duration_seconds / 60.0) as u32;
                                    let secs = (track.duration_seconds % 60.0) as u32;
                                    ui.label(format!("{}:{:02}", mins, secs));
                                    if !track.is_audio {
                                        ui.label(
                                            egui::RichText::new("(data)")
                                                .color(egui::Color32::GRAY),
                                        );
                                    }
                                    if track.is_audio && ui.button("Extract").clicked() {
                                        let out = format!(
                                            "{}/track{:02}.wav",
                                            self.output_path, track.track_number
                                        );
                                        let _ = self.cmd_tx.send(UiCommand::ExtractTrack {
                                            drive_path: drive.raw_path().to_string(),
                                            track: track.clone(),
                                            output_path: out,
                                        });
                                    }
                                });
                            });
                        }
                    });
                } else {
                    ui.label("Click 'Load Tracks' to read the TOC from the disc.");
                }

                ui.separator();
                ui.horizontal(|ui| {
                    ui.label("Output:");
                    ui.text_edit_singleline(&mut self.output_path);
                });
            } else {
                ui.label(egui::RichText::new("Select a drive first.").color(egui::Color32::YELLOW));
            }
        });
    }

    fn render_verify_tab(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("Verify Image");
            ui.separator();

            if let Some(idx) = self.selected_drive {
                let drive = self.drives[idx].clone();
                ui.label(format!("Drive: {}", drive.path));
                ui.separator();

                ui.horizontal(|ui| {
                    ui.label("Image file:");
                    ui.text_edit_singleline(&mut self.output_path);
                });

                ui.separator();

                if ui.button("Verify").clicked() {
                    let _ = self.cmd_tx.send(UiCommand::VerifyFile {
                        drive_path: drive.raw_path().to_string(),
                        file_path: self.output_path.clone(),
                    });
                }

                if !self.verification_message.is_empty() {
                    ui.separator();
                    let color = if self.verification_message.contains("PASSED") {
                        egui::Color32::GREEN
                    } else {
                        egui::Color32::RED
                    };
                    ui.label(egui::RichText::new(&self.verification_message).color(color));
                }
            } else {
                ui.label(egui::RichText::new("Select a drive first.").color(egui::Color32::YELLOW));
            }
        });
    }

    fn render_ml_tab(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("ML Content Identification");
            ui.separator();

            ui.label("Identify content using machine learning.");
            ui.label("All processing is local — no external API dependencies.");
            ui.separator();

            ui.horizontal(|ui| {
                ui.label("Audio file (WAV):");
                ui.text_edit_singleline(&mut self.ml_file_path);
            });

            ui.separator();

            if ui.button("Identify Content").clicked() && !self.ml_file_path.is_empty() {
                let _ = self.cmd_tx.send(UiCommand::IdentifyAudio {
                    file_path: self.ml_file_path.clone(),
                });
            }

            if let Some(result) = &self.ml_result {
                ui.separator();
                ui.heading("Results");
                ui.label(format!("Content type: {:?}", result.content_type));
                ui.label(format!("Confidence: {:.1}%", result.confidence * 100.0));
                if let Some(title) = &result.title {
                    ui.label(format!("Title: {}", title));
                }
                if let Some(artist) = &result.artist {
                    ui.label(format!("Artist: {}", artist));
                }
                if let Some(album) = &result.album {
                    ui.label(format!("Album: {}", album));
                }
                if let Some(genre) = &result.genre {
                    ui.label(format!("Genre: {}", genre));
                }
                if let Some(year) = &result.year {
                    ui.label(format!("Year: {}", year));
                }
                ui.label(format!("Source: {:?}", result.source));

                ui.separator();
                ui.label("Correction (feeds future training):");
                ui.horizontal(|ui| {
                    ui.label("Title:");
                    ui.text_edit_singleline(&mut self.ml_feedback_title);
                });
                ui.horizontal(|ui| {
                    ui.label("Artist:");
                    ui.text_edit_singleline(&mut self.ml_feedback_artist);
                });
                let result_clone = result.clone();
                if ui.button("Submit correction").clicked()
                    && !self.ml_feedback_title.trim().is_empty()
                {
                    let _ = self.cmd_tx.send(UiCommand::SubmitFeedback {
                        result: result_clone,
                        title: self.ml_feedback_title.clone(),
                        artist: self.ml_feedback_artist.clone(),
                    });
                }
            }

            ui.separator();
            ui.heading("Seed local database");
            ui.label(
                "Teach the local identifier a known track from the WAV above.                  Future identifications of the same audio will match it locally.",
            );
            ui.horizontal(|ui| {
                ui.label("Title:");
                ui.text_edit_singleline(&mut self.ml_seed_title);
            });
            ui.horizontal(|ui| {
                ui.label("Artist:");
                ui.text_edit_singleline(&mut self.ml_seed_artist);
            });
            ui.horizontal(|ui| {
                ui.label("Album:");
                ui.text_edit_singleline(&mut self.ml_seed_album);
            });
            if ui.button("Seed database from WAV").clicked()
                && !self.ml_file_path.is_empty()
                && !self.ml_seed_title.trim().is_empty()
            {
                let _ = self.cmd_tx.send(UiCommand::SeedMusic {
                    file_path: self.ml_file_path.clone(),
                    title: self.ml_seed_title.clone(),
                    artist: self.ml_seed_artist.clone(),
                    album: self.ml_seed_album.clone(),
                });
            }

            ui.separator();

            ui.collapsing("How It Works", |ui| {
                ui.label("• Custom audio fingerprinting identifies music from actual audio");
                ui.label("• Hybrid ML combines fingerprinting + classification + metadata");
                ui.label("• Self-learning pipeline improves from your feedback");
            });
        });
    }

    fn render_settings_tab(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("Settings");
            ui.separator();

            ui.collapsing("Output", |ui| {
                ui.horizontal(|ui| {
                    ui.label("Output directory:");
                    ui.text_edit_singleline(&mut self.output_path);
                });
            });

            ui.collapsing("Reading", |ui| {
                ui.horizontal(|ui| {
                    ui.label("Read retries:");
                    ui.add(egui::DragValue::new(&mut self.settings.read_retries).range(0..=10));
                });
                ui.horizontal(|ui| {
                    ui.label("Buffer size (MB):");
                    ui.add(egui::DragValue::new(&mut self.settings.buffer_size_mb).range(1..=64));
                });
            });

            ui.collapsing("Options", |ui| {
                ui.horizontal(|ui| {
                    ui.label("Theme:");
                    egui::ComboBox::from_id_source("theme_selector")
                        .selected_text(self.settings.theme.clone())
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut self.settings.theme,
                                "dark".to_string(),
                                "Dark",
                            );
                            ui.selectable_value(
                                &mut self.settings.theme,
                                "light".to_string(),
                                "Light",
                            );
                        });
                });
                ui.checkbox(&mut self.settings.verify_checksums, "Verify checksums");
                ui.checkbox(&mut self.settings.jitter_correction, "Jitter correction");
                ui.checkbox(&mut self.settings.eject_after_rip, "Eject after rip");
            });

            ui.collapsing("Processing", |ui| {
                ui.horizontal(|ui| {
                    ui.label("Max concurrent jobs:");
                    ui.add(
                        egui::DragValue::new(&mut self.settings.max_concurrent_jobs).range(1..=8),
                    );
                });
                ui.checkbox(
                    &mut self.settings.enable_parallel,
                    "Enable parallel processing",
                );
            });

            ui.collapsing("Hardware", |ui| {
                ui.checkbox(
                    &mut self.settings.hardware_mock,
                    "Use mock hardware (synthetic drives)",
                );
                ui.label(
                    "Mock drives are deterministic, need no privileges, and are ideal for demos and tests. Apply to switch backends without restarting.",
                );
                ui.checkbox(
                    &mut self.settings.hardware_verify_raw,
                    "Verify in raw 2352-byte mode",
                );
                ui.horizontal(|ui| {
                    ui.label("Max sectors to verify (0 = all):");
                    ui.add(
                        egui::DragValue::new(&mut self.settings.hardware_max_sectors)
                            .range(0..=20_000_000),
                    );
                });
                ui.label("These defaults apply when you click Save Settings.");
                ui.add_space(4.0);
                if ui.button("Apply & refresh hardware").clicked() {
                    let _ = self.cmd_tx.send(UiCommand::SetupHardware {
                        mock: self.settings.hardware_mock,
                    });
                    self.status_message = "Probing hardware…".into();
                }
            });

            ui.collapsing("Behaviour", |ui| {
                if ui
                    .checkbox(
                        &mut self.settings.close_to_background,
                        "Close window to background when jobs are running",
                    )
                    .changed()
                {
                    let _ = self.settings_manager.update(self.settings.clone());
                    self.status_message = "Settings saved".into();
                }
                ui.label("Closing the window while a job runs minimizes DiskRipper instead of quitting; jobs keep running and the window can be restored from the taskbar. Quit stops jobs.");
            });

            ui.separator();
            if ui.button("Save Settings").clicked() {
                self.settings.default_output_dir = std::path::PathBuf::from(&self.output_path);
                self.hw_raw = self.settings.hardware_verify_raw;
                self.hw_max_sectors = self.settings.hardware_max_sectors;
                match self.settings_manager.update(self.settings.clone()) {
                    Ok(_) => {
                        self.status_message = "Settings saved".into();
                    }
                    Err(e) => {
                        self.status_message = format!("Failed to save settings: {}", e);
                    }
                }
            }
        });
    }
}

impl DiskRipperApp {
    fn jobs_running(&self) -> bool {
        self.jobs
            .iter()
            .any(|j| matches!(j.status, JobStatus::Running | JobStatus::Queued))
    }
}

impl eframe::App for DiskRipperApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.process_events();
        // Poll the (in-memory) job list every frame so progress and
        // completion appear live without background-thread events.
        // list_jobs is a cheap HashMap clone; drive scans stay on the
        // background thread as before.
        self.jobs = self.engine.job_manager().list_jobs();
        if self
            .jobs
            .iter()
            .any(|j| matches!(j.status, JobStatus::Running | JobStatus::Queued))
        {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }

        // A window close while jobs are running must not kill them. Send
        // CancelClose and minimize instead; the process (and jobs) stay
        // alive until the user explicitly quits.
        if close_should_background(
            ctx.input(|i| i.viewport().close_requested()),
            self.jobs_running(),
            self.settings.close_to_background,
        ) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
            self.status_message = "Jobs are still running — DiskRipper is in the background. \
                Restore the window to watch progress."
                .into();
        }

        #[cfg(feature = "test-hooks")]
        if let Some(at) = self.test_close_at {
            if std::time::Instant::now() >= at {
                tracing::info!("TEST close requested");
                self.test_close_at = None;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }

        if self.settings.theme == "light" {
            ctx.set_visuals(egui::Visuals::light());
        } else {
            ctx.set_visuals(egui::Visuals::dark());
        }

        // Keyboard shortcuts: Ctrl+R refresh drives, Ctrl+J jobs tab,
        // Ctrl+, settings tab.
        let (refresh, jobs_tab, settings_tab, hardware_tab) = ctx.input(|i| {
            let ctrl = i.modifiers.ctrl || i.modifiers.command;
            (
                ctrl && i.key_pressed(egui::Key::R),
                ctrl && i.key_pressed(egui::Key::J),
                ctrl && i.key_pressed(egui::Key::Comma),
                ctrl && i.key_pressed(egui::Key::H),
            )
        });
        if refresh {
            let _ = self.cmd_tx.send(UiCommand::RefreshDrives);
            let _ = self.cmd_tx.send(UiCommand::RefreshHardware);
        }
        if jobs_tab {
            self.current_tab = Tab::Jobs;
        }
        if settings_tab {
            self.current_tab = Tab::Settings;
        }
        if hardware_tab {
            self.current_tab = Tab::Hardware;
        }

        self.render_side_panel(ctx);
        self.render_top_panel(ctx);

        match self.current_tab {
            Tab::Drives => self.render_drives_tab(ctx),
            Tab::Hardware => self.render_hardware_tab(ctx),
            Tab::Jobs => self.render_jobs_tab(ctx),
            Tab::Audio => self.render_audio_tab(ctx),
            Tab::Verify => self.render_verify_tab(ctx),
            Tab::ML => self.render_ml_tab(ctx),
            Tab::Settings => self.render_settings_tab(ctx),
        }

        if self.quit_confirm {
            egui::Window::new("Quit DiskRipper?")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.label("Running jobs will be stopped and DiskRipper will exit.");
                    ui.label("Finish or cancel jobs first if you want them to complete.");
                    ui.horizontal(|ui| {
                        if ui.button("Quit and stop jobs").clicked() {
                            self.quit_confirm = false;
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        if ui.button("Keep running").clicked() {
                            self.quit_confirm = false;
                        }
                    });
                });
        }
    }
}

fn close_should_background(close_requested: bool, jobs_running: bool, enabled: bool) -> bool {
    close_requested && jobs_running && enabled
}

fn format_eta(secs: f64) -> String {
    if secs <= 0.0 || !secs.is_finite() {
        return "--:--".to_string();
    }
    let total = secs as u64;
    format!("{:02}:{:02}", total / 60, total % 60)
}

/// Parse a WAV file and extract PCM i16 samples
fn parse_wav_samples(data: &[u8]) -> Vec<i16> {
    if data.len() < 44 {
        return Vec::new();
    }
    // Check RIFF/WAVE headers
    if &data[0..4] != b"RIFF" || &data[8..12] != b"WAVE" {
        return Vec::new();
    }
    // Find the data chunk
    let mut pos = 12;
    while pos + 8 <= data.len() {
        let chunk_id = &data[pos..pos + 4];
        let chunk_size =
            u32::from_le_bytes([data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7]])
                as usize;
        if chunk_id == b"data" {
            let data_start = pos + 8;
            let data_end = std::cmp::min(data_start + chunk_size, data.len());
            let mut samples = Vec::new();
            let mut i = data_start;
            while i + 2 <= data_end {
                let sample = i16::from_le_bytes([data[i], data[i + 1]]);
                samples.push(sample);
                i += 2;
            }
            return samples;
        }
        pos += 8 + chunk_size;
    }
    Vec::new()
}

#[cfg(test)]
mod background_close_tests {
    use super::close_should_background;

    #[test]
    fn backgrounds_close_only_with_running_jobs_and_setting() {
        assert!(close_should_background(true, true, true));
        assert!(!close_should_background(true, false, true));
        assert!(!close_should_background(false, true, true));
        assert!(!close_should_background(true, true, false));
    }
}
