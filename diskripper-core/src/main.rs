use clap::{Parser, Subcommand};
use std::path::{Path, PathBuf};

use diskripper_core::hardware::{
    HardwareHandle, VerifyReport, VerifyRunOptions, dump_range, run_hardware_demo,
    verify_image_resumable,
};
use diskripper_core::{DiskRipperError, job::JobStatus, rip::RipEngine};

#[derive(Parser)]
#[command(name = "diskripper")]
#[command(about = "DiskRipper - Next generation media backup software")]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Commands,

    /// Output in JSON format (for automation). Logs go to stderr so
    /// stdout carries only the JSON result.
    #[arg(short, long, global = true)]
    json: bool,

    /// Enable verbose output
    #[arg(short, long, global = true)]
    verbose: bool,

    /// Set log level
    #[arg(short, long, global = true, default_value = "info")]
    log_level: String,

    /// Use the deterministic mock optical backend (no real drive needed)
    #[arg(long, global = true)]
    mock_hardware: bool,
}

#[derive(Subcommand)]
enum HardwareCommands {
    /// List detected optical drives and media
    List,
    /// Run a full hardware self-diagnostic
    Diagnose,
    /// Show details for a drive (id, path, or mount point)
    Info { device: String },
    /// Self-test the verification pipeline using a synthetic disc (no disc needed)
    Demo,
    /// Copy a range of sectors from a device to a file
    Dump {
        #[arg(short, long)]
        device: String,
        #[arg(short, long)]
        image: PathBuf,
        /// Number of sectors to copy (0 = whole device)
        #[arg(long, default_value_t = 256)]
        sectors: u64,
        /// Copy raw 2352-byte sectors instead of 2048-byte mode 1
        #[arg(long)]
        raw: bool,
    },
    /// Verify an image against the physical disc, sector by sector
    Verify {
        #[arg(short, long)]
        device: String,
        #[arg(short, long)]
        image: PathBuf,
        /// Compare raw 2352-byte sectors instead of 2048-byte mode 1
        #[arg(long)]
        raw: bool,
        /// Maximum sectors to compare (0 = whole disc)
        #[arg(long, default_value_t = 0)]
        max_sectors: usize,
        /// Write a resumable checkpoint to this path (updated every ~2s)
        #[arg(long)]
        state: Option<PathBuf>,
        /// Resume from a checkpoint written by --state
        #[arg(long)]
        resume: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum Commands {
    ListDrives,
    DriveInfo {
        drive_id: String,
    },
    Rip {
        #[arg(short, long)]
        drive: String,
        #[arg(short, long)]
        output: PathBuf,
        /// Verify the image against the disc after ripping (exit 1 on mismatch)
        #[arg(long)]
        verify: bool,
        #[arg(long)]
        auto_organize: bool,
    },
    Extract {
        #[arg(short, long)]
        drive: String,
        #[arg(short, long)]
        output: PathBuf,
    },
    Verify {
        #[arg(short, long)]
        drive: String,
        #[arg(short, long)]
        image: PathBuf,
    },
    Info {
        drive_id: String,
    },
    ListJobs,
    JobStatus {
        job_id: String,
    },
    CancelJob {
        job_id: String,
    },
    BatchRip {
        #[arg(short, long, value_delimiter = ',')]
        drives: Vec<String>,
        #[arg(short, long)]
        output_dir: PathBuf,
    },
    /// Identify a WAV file with the local ML pipeline
    Identify {
        #[arg(short, long)]
        file: PathBuf,
    },
    /// Universal optical hardware: list, diagnose, inspect, verify
    Hardware {
        #[command(subcommand)]
        command: HardwareCommands,
    },
    /// Run the MCP server over stdio (JSON-RPC), using the bundled Node script.
    Mcp,
    /// Run the HTTP API server (loopback by default; --token for non-loopback).
    Api {
        #[arg(long, default_value = "127.0.0.1")]
        addr: String,
        #[arg(long, default_value_t = 47831)]
        port: u16,
        #[arg(long)]
        token: Option<String>,
    },
    /// Seed the local music database with a known WAV file
    MlAdd {
        #[arg(short, long)]
        file: PathBuf,
        #[arg(long)]
        title: String,
        #[arg(long)]
        artist: String,
        #[arg(long)]
        album: Option<String>,
        #[arg(long)]
        genre: Option<String>,
        #[arg(long)]
        year: Option<u32>,
        #[arg(long)]
        track: Option<u8>,
    },
}

fn main() {
    let cli = Cli::parse();
    let json = cli.json;
    let is_mcp = matches!(cli.command, Commands::Mcp);
    let log_level = if cli.verbose {
        "debug".to_string()
    } else {
        cli.log_level.clone()
    };
    // MCP speaks JSON-RPC on stdout: logs must never go there.
    tracing_subscriber::fmt()
        .with_env_filter(log_level)
        .with_writer(move || -> Box<dyn std::io::Write + Send + Sync> {
            if is_mcp || json {
                Box::new(std::io::stderr())
            } else {
                Box::new(std::io::stdout())
            }
        })
        .init();

    if is_mcp {
        std::process::exit(run_mcp());
    }

    let rt = tokio::runtime::Runtime::new().expect("Failed to create runtime");
    let engine = RipEngine::new();

    match cli.command {
        Commands::ListDrives => cmd_list_drives(&engine, json),
        Commands::Hardware { command } => cmd_hardware(command, json, cli.mock_hardware),
        Commands::DriveInfo { drive_id } => cmd_drive_info(&engine, &drive_id, json),
        Commands::Rip {
            drive,
            output,
            verify,
            auto_organize,
        } => {
            rt.block_on(cmd_rip(
                &engine,
                &drive,
                &output,
                verify,
                auto_organize,
                json,
            ));
        }
        Commands::Extract { drive, output } => {
            rt.block_on(cmd_extract(&engine, &drive, &output, json))
        }
        Commands::Verify { drive, image } => cmd_verify(&engine, &drive, &image, json),
        Commands::Info { drive_id } => cmd_drive_info(&engine, &drive_id, json),
        Commands::ListJobs => cmd_list_jobs(&engine, json),
        Commands::JobStatus { job_id } => cmd_job_status(&engine, &job_id, json),
        Commands::CancelJob { job_id } => rt.block_on(cmd_cancel_job(&engine, &job_id, json)),
        Commands::BatchRip { drives, output_dir } => {
            rt.block_on(cmd_batch_rip(&engine, &drives, &output_dir, json))
        }
        Commands::Identify { file } => cmd_identify(&engine, &file, json),
        Commands::Mcp => std::process::exit(run_mcp()),
        Commands::Api { addr, port, token } => {
            rt.block_on(cmd_api(engine, addr, port, token, cli.mock_hardware))
        }
        Commands::MlAdd {
            file,
            title,
            artist,
            album,
            genre,
            year,
            track,
        } => cmd_ml_add(
            &engine,
            &file,
            &title,
            &artist,
            album.as_deref().unwrap_or(""),
            genre.as_deref(),
            year,
            track,
            json,
        ),
    }
}

fn resolve_device(
    handle: &HardwareHandle,
    device: &str,
) -> Result<diskripper_hardware::DriveInfo, String> {
    handle
        .find(device)
        .ok_or_else(|| format!("device '{device}' not found; run 'diskripper hardware list'"))
}

fn cmd_hardware(command: HardwareCommands, json: bool, mock: bool) {
    let handle = match HardwareHandle::new(mock) {
        Ok(h) => h,
        Err(e) => {
            eprintln!("hardware unavailable: {e}");
            std::process::exit(2);
        }
    };

    match command {
        HardwareCommands::List => {
            let drives = handle.drives();
            if json {
                println!("{}", serde_json::to_string_pretty(&drives).unwrap());
            } else if drives.is_empty() {
                println!("No optical drives detected.");
                println!("(Use --mock-hardware to demo with synthetic drives.)");
            } else {
                println!(
                    "{} drive(s) detected [{}]:",
                    drives.len(),
                    handle.backend_name()
                );
                for d in &drives {
                    let media = d.media.as_ref();
                    println!(
                        "  {}  {:?}  {}  {} sectors  {}",
                        d.id,
                        d.name,
                        media.map(|m| m.kind.as_str()).unwrap_or("no media"),
                        d.last_lba.map(|l| l + 1).unwrap_or(0),
                        d.device_path
                    );
                }
            }
        }
        HardwareCommands::Diagnose => {
            let diag = handle.diagnose();
            if json {
                println!("{}", serde_json::to_string_pretty(&diag).unwrap());
            } else {
                println!("Hardware diagnostics [{}]:", handle.backend_name());
                for check in &diag.checks {
                    println!(
                        "  [{:?}] {}{}",
                        check.status,
                        check.name,
                        check
                            .suggestion
                            .as_ref()
                            .map(|s| format!("\n         -> {s}"))
                            .unwrap_or_default()
                    );
                }
            }
        }
        HardwareCommands::Info { device } => {
            let info = match resolve_device(&handle, &device) {
                Ok(d) => d,
                Err(e) => {
                    eprintln!("error: {e}");
                    std::process::exit(1);
                }
            };
            if json {
                println!("{}", serde_json::to_string_pretty(&info).unwrap());
            } else {
                println!("Device:  {}", info.id);
                println!("Name:    {}", info.name);
                println!("Path:    {}", info.device_path);
                println!("Model:   {}", info.model.as_deref().unwrap_or("-"));
                println!(
                    "Media:   {}",
                    info.media
                        .as_ref()
                        .map(|m| m.kind.as_str())
                        .unwrap_or("none")
                );
                println!(
                    "Label:   {}",
                    info.media
                        .as_ref()
                        .and_then(|m| m.label.as_deref())
                        .unwrap_or("-")
                );
                println!("Sectors: {}", info.last_lba.map(|l| l + 1).unwrap_or(0));
                println!("Status:  {:?}", info.status);
                println!("Bus:     {:?}", info.bus);
                let caps = &info.capabilities;
                println!(
                    "Caps:    TOC={} raw2048={} CDDA={} sense={} speed={} eject={} load={}",
                    caps.read_toc,
                    caps.read_raw_sectors,
                    caps.read_cdda,
                    caps.request_sense,
                    caps.set_speed,
                    caps.eject,
                    caps.load
                );
                if let Ok(toc) = handle.toc(&info.id) {
                    println!("Tracks:  {}", toc.tracks.len());
                }
            }
        }
        HardwareCommands::Demo => {
            let report = run_hardware_demo();
            if json {
                println!("{}", serde_json::to_string_pretty(&report).unwrap());
            } else {
                println!("DiskRipper hardware self-test (synthetic mock disc)");
                println!("  image: {} sectors", report.image_sectors);
                for check in &report.checks {
                    println!(
                        "  [{}] {}{}",
                        if check.passed { "PASS" } else { "FAIL" },
                        check.name,
                        if check.detail.is_empty() {
                            String::new()
                        } else {
                            format!(" \u{2014} {}", check.detail)
                        }
                    );
                }
                println!("Result: {}", if report.passed { "PASS" } else { "FAIL" });
            }
            if !report.passed {
                std::process::exit(1);
            }
        }
        HardwareCommands::Dump {
            device,
            image,
            sectors,
            raw,
        } => {
            let handle = match HardwareHandle::new(mock) {
                Ok(h) => h,
                Err(e) => {
                    eprintln!("hardware unavailable: {e}");
                    std::process::exit(2);
                }
            };
            match dump_range(&handle, &device, &image, sectors, raw) {
                Ok(report) => {
                    if json {
                        println!("{}", serde_json::to_string_pretty(&report).unwrap());
                    } else {
                        println!(
                            "Dumped {} sectors ({} bytes) to {} ({} ms, {}-byte sectors, raw={})",
                            report.sectors,
                            report.bytes,
                            report.image,
                            report.duration_ms,
                            report.sector_size,
                            report.raw
                        );
                    }
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    std::process::exit(1);
                }
            }
        }
        HardwareCommands::Verify {
            device,
            image,
            raw,
            max_sectors,
            state,
            resume,
        } => {
            let info = match resolve_device(&handle, &device) {
                Ok(d) => d,
                Err(e) => {
                    eprintln!("error: {e}");
                    std::process::exit(1);
                }
            };
            if resume.is_some() && state.is_none() {
                eprintln!("--resume requires --state <checkpoint>");
                std::process::exit(2);
            }

            let max_sectors = if max_sectors == 0 {
                usize::MAX
            } else {
                max_sectors
            };
            let mut last_print = std::time::Instant::now() - std::time::Duration::from_secs(1);
            let options = VerifyRunOptions::new(state.as_deref()).resume(resume.is_some());
            let result = verify_image_resumable(
                &handle,
                &info.id,
                &image,
                raw,
                max_sectors,
                &options,
                |p| {
                    if !json && last_print.elapsed() >= std::time::Duration::from_millis(250) {
                        eprint!(
                            "\rverifying {:5.1}%  ({}/{})  eta {:>5.1}s   ",
                            p.percent(),
                            p.sectors_compared,
                            p.sectors_total,
                            p.eta_secs.unwrap_or(0.0)
                        );
                        last_print = std::time::Instant::now();
                    }
                },
            );

            match result {
                Ok(report) => {
                    if !json {
                        eprint!("\r");
                        println!();
                    }
                    if json {
                        println!("{}", serde_json::to_string_pretty(&report).unwrap());
                    } else {
                        print_verify_report(&report);
                    }
                    if !report.valid {
                        std::process::exit(1);
                    }
                }
                Err(DiskRipperError::VerificationCancelled) => {
                    eprintln!("verification cancelled");
                    std::process::exit(130);
                }
                Err(e) => {
                    if resume.is_some() {
                        eprintln!("checkpoint error: {e}");
                        std::process::exit(2);
                    }
                    eprintln!("verification error: {e}");
                    std::process::exit(1);
                }
            }
        }
    }
}

fn print_verify_report(r: &VerifyReport) {
    println!("Device:   {}", r.device);
    println!("Image:    {}", r.image);
    println!(
        "Sectors:  {} compared, {} matched, {} mismatched",
        r.sectors_compared, r.sectors_matched, r.mismatched_sectors
    );
    if let Some(lba) = r.first_mismatch {
        println!("First mismatch: LBA {lba}");
    }
    println!("Result:   {}", if r.valid { "PASS" } else { "FAIL" });
    println!("{}", r.message);
}

/// Human progress line: stdout normally, stderr in JSON mode.
fn say(json: bool, msg: &str) {
    if json {
        eprintln!("{}", msg);
    } else {
        println!("{}", msg);
    }
}

fn print_json(value: serde_json::Value) {
    println!("{}", value);
}

fn cmd_list_drives(engine: &RipEngine, json: bool) {
    let drives = engine.drives();
    if json {
        print_json(serde_json::json!({
            "drives": serde_json::to_value(&drives).unwrap_or(serde_json::Value::Null)
        }));
        return;
    }
    if drives.is_empty() {
        println!("No optical drives detected.");
        return;
    }
    for drive in &drives {
        println!(
            "  {} - {} ({}){}",
            drive.id,
            drive.raw_path(),
            drive.drive_type,
            drive
                .mounted_path()
                .map(|m| format!(" mounted at {}", m))
                .unwrap_or_default()
        );
    }
}

fn cmd_drive_info(engine: &RipEngine, drive_id: &str, json: bool) {
    match engine.analyze_drive(drive_id) {
        Ok(info) => {
            if json {
                print_json(serde_json::json!({
                    "drive_id": drive_id,
                    "disc_type": info.disc_type.to_string(),
                    "label": info.label,
                    "total_size": info.total_size,
                    "used_size": info.used_size,
                    "free_size": info.free_size,
                    "filesystem": info.file_system.to_string(),
                    "sessions": info.sessions,
                    "tracks": info.tracks,
                }));
            } else {
                println!("Disc Type:  {}", info.disc_type);
                println!("Size:       {} bytes", info.total_size);
                println!("Used:       {} bytes", info.used_size);
                println!("Filesystem: {}", info.file_system);
                println!("Tracks:     {}", info.tracks);
                if let Some(label) = &info.label {
                    println!("Label:      {}", label);
                }
            }
        }
        Err(e) => {
            eprintln!("Error: {}", e);
            std::process::exit(1);
        }
    }
}

async fn cmd_rip(
    engine: &RipEngine,
    drive_id: &str,
    output: &Path,
    verify: bool,
    auto_organize: bool,
    json: bool,
) {
    say(
        json,
        &format!("Ripping drive {} to {}", drive_id, output.display()),
    );
    let options = diskripper_core::types::ImageOptions::default();
    let job_id = match engine.start_image_rip(drive_id, output, options).await {
        Ok(id) => id,
        Err(e) => {
            eprintln!("Error: {}", e);
            std::process::exit(1);
        }
    };
    say(json, &format!("Job started: {}", job_id));

    let status = wait_for_job(engine, &job_id.0, json).await;
    if status != JobStatus::Completed {
        if json {
            print_json(serde_json::json!({
                "job_id": job_id.0, "status": status.to_string().to_lowercase(),
                "output": output.display().to_string(),
            }));
        }
        std::process::exit(1);
    }

    let mut verified: Option<bool> = None;
    if verify {
        say(json, "Verifying rip against disc...");
        match run_verify(engine, drive_id, output) {
            Ok((passed, total)) => {
                let ok = total > 0 && passed == total;
                verified = Some(ok);
                say(
                    json,
                    &format!("Verify: {}/{} sector batches passed", passed, total),
                );
                if !ok {
                    if json {
                        print_json(serde_json::json!({
                            "job_id": job_id.0, "status": "verify_failed",
                            "output": output.display().to_string(),
                            "passed": passed, "total": total,
                        }));
                    }
                    std::process::exit(1);
                }
            }
            Err(e) => {
                eprintln!("Verify failed: {}", e);
                std::process::exit(1);
            }
        }
    }

    let mut identification: Option<serde_json::Value> = None;
    if auto_organize && output.is_file() {
        match read_wav_file(output) {
            Ok((audio_data, sample_rate)) => {
                if let Ok(result) = engine.identify_audio(&audio_data, sample_rate) {
                    say(
                        json,
                        &format!(
                            "Identified: {} (confidence: {:.1}%)",
                            result.title.as_deref().unwrap_or("Unknown"),
                            result.confidence * 100.0
                        ),
                    );
                    let mut organized_path: Option<String> = None;
                    if let Ok(org) = engine.organize_file(output, &result) {
                        organized_path = Some(org.organized_path.clone());
                        say(json, &format!("Organized to: {}", org.organized_path));
                    }
                    identification = Some(serde_json::json!({
                        "title": result.title,
                        "artist": result.artist,
                        "album": result.album,
                        "genre": result.genre,
                        "confidence": result.confidence,
                        "source": format!("{:?}", result.source),
                        "organized_path": organized_path,
                    }));
                }
            }
            Err(e) => {
                say(
                    json,
                    &format!("Auto-organize skipped (not a readable WAV image): {}", e),
                );
            }
        }
    }

    if json {
        print_json(serde_json::json!({
            "job_id": job_id.0,
            "status": "completed",
            "output": output.display().to_string(),
            "verified": verified,
            "identify": identification,
        }));
    }
}

async fn cmd_extract(engine: &RipEngine, drive_id: &str, output: &Path, json: bool) {
    say(
        json,
        &format!("Extracting from drive {} to {}", drive_id, output.display()),
    );
    let options = diskripper_core::types::ExtractOptions {
        preserve_timestamps: true,
        preserve_permissions: true,
        overwrite_existing: false,
        extract_path: Some(output.to_path_buf()),
    };
    let job_id = match engine.start_extraction(drive_id, output, options).await {
        Ok(id) => id,
        Err(e) => {
            eprintln!("Error: {}", e);
            std::process::exit(1);
        }
    };
    say(json, &format!("Job started: {}", job_id));
    let status = wait_for_job(engine, &job_id.0, json).await;
    if json {
        print_json(serde_json::json!({
            "job_id": job_id.0,
            "status": status.to_string().to_lowercase(),
            "output": output.display().to_string(),
        }));
    }
    if status != JobStatus::Completed {
        std::process::exit(1);
    }
}

/// Verify an image against its source drive. Returns (passed_batches, total_batches).
fn run_verify(engine: &RipEngine, drive_id: &str, image: &Path) -> Result<(usize, usize), String> {
    let drives = engine.drives();
    let drive = drives
        .iter()
        .find(|d| d.id == drive_id)
        .ok_or_else(|| format!("Drive not found: {}", drive_id))?;
    let total_size = std::fs::metadata(image)
        .map_err(|e| format!("Cannot read image {}: {}", image.display(), e))?
        .len();
    let job_id = engine.job_manager().create_job("CLI Verify".to_string());
    let _ = engine.job_manager().set_status(&job_id, JobStatus::Running);
    let results = diskripper_core::filesystem::verify::verify_disc_image(
        engine.job_manager(),
        job_id.clone(),
        Path::new(drive.raw_path()),
        image,
        total_size,
    )
    .map_err(|e| e.to_string())?;
    let passed = results.iter().filter(|r| r.valid).count();
    let total = results.len();
    let final_status = if total > 0 && passed == total {
        JobStatus::Completed
    } else {
        JobStatus::Failed
    };
    let _ = engine.job_manager().set_status(&job_id, final_status);
    Ok((passed, total))
}

fn cmd_verify(engine: &RipEngine, drive_id: &str, image: &Path, json: bool) {
    say(
        json,
        &format!("Verifying {} against drive {}", image.display(), drive_id),
    );
    match run_verify(engine, drive_id, image) {
        Ok((passed, total)) => {
            let valid = total > 0 && passed == total;
            if json {
                print_json(serde_json::json!({
                    "drive": drive_id, "image": image.display().to_string(),
                    "passed": passed, "total": total, "valid": valid,
                }));
            } else {
                println!("Passed: {}/{}", passed, total);
            }
            if !valid {
                std::process::exit(1);
            }
        }
        Err(e) => {
            eprintln!("Error: {}", e);
            std::process::exit(1);
        }
    }
}

fn cmd_list_jobs(engine: &RipEngine, json: bool) {
    let jobs = engine.job_manager().list_jobs();
    if json {
        print_json(serde_json::json!({
            "jobs": jobs.iter().map(|job| serde_json::json!({
                "id": job.id.0,
                "name": job.name,
                "status": job.status.to_string(),
                "progress_percent": job.progress.percent(),
                "error": job.error,
                "created_at": job.created_at,
                "updated_at": job.updated_at,
            })).collect::<Vec<_>>()
        }));
        return;
    }
    if jobs.is_empty() {
        println!("No jobs found.");
        return;
    }
    for job in &jobs {
        println!(
            "  {} | {} | {} | {:.1}%",
            job.id,
            job.name,
            job.status,
            job.progress.percent()
        );
    }
}

fn cmd_job_status(engine: &RipEngine, job_id: &str, json: bool) {
    let id = diskripper_core::job::JobId(job_id.to_string());
    match engine.job_manager().get_job(&id) {
        Some(job) => {
            if json {
                print_json(serde_json::json!({
                    "id": job.id.0,
                    "name": job.name,
                    "status": job.status.to_string(),
                    "progress_percent": job.progress.percent(),
                    "bytes_processed": job.progress.bytes_processed,
                    "bytes_total": job.progress.bytes_total,
                    "error": job.error,
                    "created_at": job.created_at,
                    "updated_at": job.updated_at,
                }));
            } else {
                println!("Status: {}", job.status);
                println!("Progress: {:.1}%", job.progress.percent());
                if let Some(err) = &job.error {
                    println!("Error: {}", err);
                }
            }
        }
        None => {
            eprintln!("Job not found");
            std::process::exit(1);
        }
    }
}

async fn cmd_cancel_job(engine: &RipEngine, job_id: &str, json: bool) {
    let id = diskripper_core::job::JobId(job_id.to_string());
    match engine.cancel_job(&id).await {
        Ok(_) => {
            if json {
                print_json(serde_json::json!({"job_id": job_id, "status": "cancelled"}));
            } else {
                println!("Job cancelled");
            }
        }
        Err(e) => {
            eprintln!("Error: {}", e);
            std::process::exit(1);
        }
    }
}

async fn cmd_batch_rip(engine: &RipEngine, drives: &[String], output_dir: &Path, json: bool) {
    say(
        json,
        &format!(
            "Batch ripping {} drives to {}",
            drives.len(),
            output_dir.display()
        ),
    );

    let mut results: Vec<serde_json::Value> = Vec::new();
    let mut any_failed = false;

    for (i, drive_id) in drives.iter().enumerate() {
        say(json, &format!("\n[{}] Ripping drive {}", i + 1, drive_id));
        let output = output_dir.join(format!("disc_{}.iso", i + 1));
        let options = diskripper_core::types::ImageOptions::default();

        match engine.start_image_rip(drive_id, &output, options).await {
            Ok(job_id) => {
                say(json, &format!("Job started: {}", job_id));
                let status = wait_for_job(engine, &job_id.0, json).await;
                if status != JobStatus::Completed {
                    any_failed = true;
                }
                results.push(serde_json::json!({
                    "drive": drive_id,
                    "job_id": job_id.0,
                    "status": status.to_string().to_lowercase(),
                    "output": output.display().to_string(),
                }));
            }
            Err(e) => {
                any_failed = true;
                eprintln!("Error ripping drive {}: {}", drive_id, e);
                results.push(serde_json::json!({
                    "drive": drive_id,
                    "status": "failed",
                    "error": e.to_string(),
                }));
            }
        }
    }

    if json {
        print_json(serde_json::json!({"results": results}));
    } else {
        println!("\nBatch rip complete!");
    }
    if any_failed {
        std::process::exit(1);
    }
}

fn cmd_identify(engine: &RipEngine, file: &Path, json: bool) {
    let (audio_data, sample_rate) = match read_wav_file(file) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("Error reading WAV {}: {}", file.display(), e);
            std::process::exit(1);
        }
    };
    match engine.identify_audio(&audio_data, sample_rate) {
        Ok(result) => {
            if json {
                print_json(serde_json::to_value(&result).unwrap_or(serde_json::Value::Null));
            } else {
                println!("Content type: {:?}", result.content_type);
                println!("Confidence:   {:.1}%", result.confidence * 100.0);
                println!(
                    "Title:        {}",
                    result.title.as_deref().unwrap_or("Unknown")
                );
                println!(
                    "Artist:       {}",
                    result.artist.as_deref().unwrap_or("Unknown")
                );
                println!(
                    "Album:        {}",
                    result.album.as_deref().unwrap_or("Unknown")
                );
                println!(
                    "Genre:        {}",
                    result.genre.as_deref().unwrap_or("Unknown")
                );
                println!("Source:       {:?}", result.source);
            }
        }
        Err(e) => {
            eprintln!("Identification failed: {}", e);
            std::process::exit(1);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn cmd_ml_add(
    engine: &RipEngine,
    file: &Path,
    title: &str,
    artist: &str,
    album: &str,
    genre: Option<&str>,
    year: Option<u32>,
    track: Option<u8>,
    json: bool,
) {
    let (audio_data, sample_rate) = match read_wav_file(file) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("Error reading WAV {}: {}", file.display(), e);
            std::process::exit(1);
        }
    };
    match engine.add_music_entry(
        &audio_data,
        sample_rate,
        title,
        artist,
        album,
        genre,
        year,
        track,
    ) {
        Ok(hash) => {
            if json {
                print_json(serde_json::json!({
                    "fingerprint_hash": hash,
                    "title": title, "artist": artist, "album": album,
                    "local_entries": engine.local_music_entry_count(),
                }));
            } else {
                println!(
                    "Seeded local music database: {} - {} (hash {}, {} entries total)",
                    artist,
                    title,
                    hash,
                    engine.local_music_entry_count()
                );
            }
        }
        Err(e) => {
            eprintln!("Failed to seed music database: {}", e);
            std::process::exit(1);
        }
    }
}

/// Read a WAV file into mono i16 samples plus its sample rate.
/// Walks RIFF chunks properly (fmt/data), instead of assuming a 44-byte header.
fn read_wav_file(path: &Path) -> Result<(Vec<i16>, u32), Box<dyn std::error::Error>> {
    let data = std::fs::read(path)?;
    if data.len() < 12 || &data[0..4] != b"RIFF" || &data[8..12] != b"WAVE" {
        return Err("not a RIFF/WAVE file".into());
    }
    let mut sample_rate: u32 = 44100;
    let mut samples: Option<Vec<i16>> = None;
    let mut pos = 12usize;
    while pos + 8 <= data.len() {
        let chunk_id = &data[pos..pos + 4];
        let chunk_size =
            u32::from_le_bytes([data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7]])
                as usize;
        let start = pos + 8;
        let end = (start + chunk_size).min(data.len());
        let chunk = &data[start..end];
        match chunk_id {
            b"fmt " if chunk.len() >= 8 => {
                sample_rate = u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
                if sample_rate == 0 {
                    sample_rate = 44100;
                }
            }
            b"data" => {
                samples = Some(
                    chunk
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|c| i16::from_le_bytes([c[0], c[1]]))
                        .collect(),
                );
            }
            _ => {}
        }
        // Chunks are word-aligned: odd sizes carry one pad byte.
        pos = start + chunk_size + (chunk_size % 2);
    }
    samples
        .filter(|s| !s.is_empty())
        .map(|s| (s, sample_rate))
        .ok_or_else(|| "no data chunk in WAV file".into())
}

async fn wait_for_job(engine: &RipEngine, job_id: &str, json: bool) -> JobStatus {
    let id = diskripper_core::job::JobId(job_id.to_string());
    loop {
        if let Some(job) = engine.job_manager().get_job(&id) {
            match job.status {
                JobStatus::Completed => {
                    if !json {
                        println!("Completed!");
                    }
                    return JobStatus::Completed;
                }
                JobStatus::Failed => {
                    eprintln!("Failed: {}", job.error.as_deref().unwrap_or("Unknown"));
                    return JobStatus::Failed;
                }
                JobStatus::Cancelled => {
                    if !json {
                        println!("Cancelled");
                    }
                    return JobStatus::Cancelled;
                }
                _ => {
                    if !json {
                        print!("\rProgress: {:.1}%", job.progress.percent());
                        let _ = std::io::Write::flush(&mut std::io::stdout());
                    }
                }
            }
        }
        tokio::time::sleep(tokio::time::Duration::from_millis(500)).await;
    }
}

fn run_mcp() -> i32 {
    let exe = std::env::current_exe().ok();
    let exe_dir = exe.and_then(|p| p.parent().map(|p| p.to_path_buf()));
    let mut candidates: Vec<std::path::PathBuf> = Vec::new();
    if let Some(dir) = &exe_dir {
        candidates.push(dir.join("mcp-server/cli.js"));
        candidates.push(dir.join("packages/mcp-server/cli.js"));
        candidates.push(dir.join("../packages/mcp-server/cli.js"));
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("packages/mcp-server/cli.js"));
    }
    let script = std::env::var("DISKRIPPER_MCP")
        .map(std::path::PathBuf::from)
        .ok()
        .or_else(|| candidates.into_iter().find(|p| p.is_file()));
    let Some(script) = script else {
        eprintln!("diskripper mcp: MCP server script not found; set DISKRIPPER_MCP");
        return 2;
    };
    let node = if cfg!(windows) { "node.exe" } else { "node" };
    let mut cmd = std::process::Command::new(node);
    cmd.arg(&script)
        .stdin(std::process::Stdio::inherit())
        .stdout(std::process::Stdio::inherit())
        .stderr(std::process::Stdio::inherit());
    // Make the MCP tools use the same CLI binary that was invoked (important
    // for extracted archives where the sibling mcp-server/cli.js is used).
    if std::env::var_os("DISKRIPPER_BIN").is_none()
        && let Ok(exe) = std::env::current_exe()
    {
        cmd.env("DISKRIPPER_BIN", exe);
    }
    match cmd.status() {
        Ok(status) => status.code().unwrap_or(1),
        Err(e) => {
            eprintln!("diskripper mcp: failed to run node: {e}");
            2
        }
    }
}

async fn cmd_api(
    engine: RipEngine,
    addr: String,
    port: u16,
    token: Option<String>,
    mock: bool,
) -> ! {
    let socket: std::net::SocketAddr = match format!("{addr}:{port}").parse() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("diskripper api: invalid address: {e}");
            std::process::exit(2);
        }
    };
    if !socket.ip().is_loopback() && token.is_none() {
        eprintln!("diskripper api: refusing to bind non-loopback {socket} without --token");
        std::process::exit(2);
    }
    if !socket.ip().is_loopback() {
        eprintln!(
            "diskripper api: warning: plain HTTP bearer token on non-loopback {socket}; \
             use a TLS tunnel/reverse proxy or keep the API on loopback"
        );
    }
    let hardware = match HardwareHandle::new(mock) {
        Ok(h) => h,
        Err(e) => {
            eprintln!("diskripper api: hardware probe failed: {e}");
            std::process::exit(1);
        }
    };
    let state = diskripper_core::api::AppState::new(engine, hardware, token);
    eprintln!("starting DiskRipper API on {socket} (Ctrl-C to stop)");
    if let Err(e) = diskripper_core::api::serve(state, socket).await {
        eprintln!("diskripper api: server error: {e}");
        std::process::exit(1);
    }
    std::process::exit(0)
}
