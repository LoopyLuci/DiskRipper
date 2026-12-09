//! DiskRipper HTTP API.
//!
//! A small, loopback-first REST surface that exposes the same engine and
//! hardware code paths as the CLI and GUI:
//!
//! - [`router`] builds the axum router (health, drives, jobs, hardware).
//! - [`serve`] binds an address and serves it.
//! - [`AppState`] owns the shareable engine, hardware handle, and cancel map.
//!
//! Jobs are asynchronous: `POST /v1/jobs/rip|extract|verify` returns a job
//! id, and `GET /v1/jobs/{id}` reports live progress/result. Verify jobs
//! store the full [`crate::hardware::VerifyReport`] in
//! `result` when they finish.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::DiskRipperError;
use crate::hardware::{
    DemoReport, DumpReport, HardwareHandle, VerifyReport, VerifyRunOptions, dump_range,
    run_hardware_demo, verify_image_resumable,
};
use crate::job::{JobId, JobManager, JobStatus};
use crate::rip::RipEngine;
use crate::types::{ExtractOptions, Phase, ProgressInfo};
use axum::extract::{Path as AxPath, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Utc;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Mutex as StdMutex;

/// Shared application state. Cheap to clone because the engine and hardware
/// handles are behind `Arc`s and the cancel map is behind a mutex.
#[derive(Clone)]
pub struct AppState {
    pub engine: Arc<RipEngine>,
    pub hardware: Arc<HardwareHandle>,
    pub token: Option<String>,
    pub started: chrono::DateTime<Utc>,
    pub cancels: Arc<StdMutex<HashMap<JobId, Arc<AtomicBool>>>>,
}

impl AppState {
    pub fn new(engine: RipEngine, hardware: HardwareHandle, token: Option<String>) -> Self {
        Self {
            engine: Arc::new(engine),
            hardware: Arc::new(hardware),
            token,
            started: Utc::now(),
            cancels: Arc::new(StdMutex::new(HashMap::new())),
        }
    }

    fn job_manager(&self) -> Arc<JobManager> {
        self.engine.job_manager()
    }
}

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }
    fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, message)
    }
    fn not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, message)
    }
    fn internal(message: impl Into<String>) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, message)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (
            self.status,
            Json(json!({ "error": self.message, "status": self.status.as_u16() })),
        )
            .into_response()
    }
}

impl From<DiskRipperError> for ApiError {
    fn from(e: DiskRipperError) -> Self {
        match e {
            DiskRipperError::JobNotFound(id) => Self::not_found(format!("job not found: {id}")),
            DiskRipperError::DriveNotFound(id) => Self::not_found(format!("drive not found: {id}")),
            DiskRipperError::VerificationCancelled => {
                Self::new(StatusCode::CONFLICT, "verification cancelled")
            }
            other => Self::bad_request(other.to_string()),
        }
    }
}

type ApiResult<T> = Result<Json<T>, ApiError>;

// ---------------------------------------------------------------------------
// Requests
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct RipRequest {
    pub drive_id: String,
    pub output: PathBuf,
    #[serde(default)]
    pub verify: bool,
    #[serde(default)]
    pub auto_organize: bool,
}

#[derive(Debug, Deserialize)]
pub struct ExtractRequest {
    pub drive_id: String,
    pub output: PathBuf,
}

#[derive(Debug, Deserialize)]
pub struct VerifyRequest {
    pub device: String,
    pub image: PathBuf,
    #[serde(default)]
    pub raw: bool,
    #[serde(default)]
    pub max_sectors: Option<u64>,
    #[serde(default)]
    pub state: Option<PathBuf>,
    #[serde(default)]
    pub resume: bool,
}

#[derive(Debug, Deserialize)]
pub struct DumpRequest {
    pub device: String,
    pub image: PathBuf,
    #[serde(default)]
    pub sectors: Option<u64>,
    #[serde(default)]
    pub raw: bool,
}

#[derive(Debug, Deserialize)]
pub struct BatchRequest {
    pub drives: Vec<String>,
    pub output_dir: PathBuf,
}

#[derive(Debug, Deserialize)]
pub struct IdentifyRequest {
    pub file: PathBuf,
}

#[derive(Debug, Deserialize)]
pub struct MlAddRequest {
    pub file: PathBuf,
    pub title: String,
    pub artist: String,
    #[serde(default)]
    pub album: String,
    #[serde(default)]
    pub genre: Option<String>,
    #[serde(default)]
    pub year: Option<u32>,
    #[serde(default)]
    pub track: Option<u8>,
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

async fn health() -> Json<Value> {
    Json(json!({
        "status": "ok",
        "version": env!("CARGO_PKG_VERSION"),
        "time": Utc::now(),
    }))
}

async fn openapi() -> Json<Value> {
    Json(openapi_spec())
}

async fn list_drives(State(state): State<AppState>) -> ApiResult<Value> {
    let drives = state.engine.drives();
    Ok(Json(json!({ "drives": drives })))
}

async fn drive_info(State(state): State<AppState>, AxPath(id): AxPath<String>) -> ApiResult<Value> {
    let info = state.engine.analyze_drive(&id).map_err(ApiError::from)?;
    Ok(Json(json!({ "drive_id": id, "disc": info })))
}

async fn hardware_drives(State(state): State<AppState>) -> ApiResult<Value> {
    Ok(Json(json!({ "drives": state.hardware.drives() })))
}

async fn hardware_info(
    State(state): State<AppState>,
    AxPath(id): AxPath<String>,
) -> ApiResult<Value> {
    let drive = state
        .hardware
        .find(&id)
        .ok_or_else(|| ApiError::not_found(format!("drive not found: {id}")))?;
    Ok(Json(json!({ "drive": drive })))
}

async fn hardware_diagnose(State(state): State<AppState>) -> ApiResult<Value> {
    Ok(Json(json!({ "diagnostics": state.hardware.diagnose() })))
}

async fn hardware_demo() -> ApiResult<DemoReport> {
    Ok(Json(run_hardware_demo()))
}

async fn hardware_dump(
    State(state): State<AppState>,
    Json(req): Json<DumpRequest>,
) -> ApiResult<DumpReport> {
    let report = dump_range(
        &state.hardware,
        &req.device,
        &req.image,
        req.sectors.unwrap_or(0),
        req.raw,
    )
    .map_err(ApiError::from)?;
    Ok(Json(report))
}

async fn hardware_verify(
    State(state): State<AppState>,
    Json(req): Json<VerifyRequest>,
) -> ApiResult<VerifyReport> {
    let handle = state.hardware.clone();
    let device = req.device.clone();
    let image = req.image.clone();
    let max = if req.max_sectors.unwrap_or(0) == 0 {
        usize::MAX
    } else {
        req.max_sectors.unwrap() as usize
    };
    let checkpoint = req.state.clone();
    let resume = req.resume;
    if resume && checkpoint.is_none() {
        return Err(ApiError::bad_request("resume requires a state checkpoint"));
    }
    let raw = req.raw;
    let report = tokio::task::spawn_blocking(move || {
        let options = VerifyRunOptions::new(checkpoint.as_deref()).resume(resume);
        verify_image_resumable(&handle, &device, &image, raw, max, &options, |_| {})
    })
    .await
    .map_err(|_| ApiError::internal("verification task panicked"))??;
    Ok(Json(report))
}

fn run_engine_verify(
    engine: &RipEngine,
    drive_id: &str,
    image: &Path,
) -> Result<(JobId, usize, usize, bool), String> {
    let drive = engine
        .drives()
        .into_iter()
        .find(|d| d.id == drive_id)
        .ok_or_else(|| format!("drive not found: {drive_id}"))?;
    let total_size = std::fs::metadata(image)
        .map_err(|e| format!("stat {}: {e}", image.display()))?
        .len();
    let jm = engine.job_manager();
    let verify_job = jm.create_job(format!("Verify {}", image.display()));
    let _ = jm.set_status(&verify_job, JobStatus::Running);
    let results = crate::filesystem::verify::verify_disc_image(
        jm.clone(),
        verify_job.clone(),
        Path::new(drive.raw_path()),
        image,
        total_size,
    )
    .map_err(|e| e.to_string())?;
    let passed = results.iter().filter(|r| r.valid).count();
    let total = results.len();
    let ok = total > 0 && passed == total;
    let _ = if ok {
        jm.set_status(&verify_job, JobStatus::Completed)
    } else {
        jm.set_error(
            &verify_job,
            format!("verification failed: {passed}/{total}"),
        )
    };
    let _ = jm.set_result(
        &verify_job,
        json!({ "passed": passed, "total": total, "valid": ok }),
    );
    Ok((verify_job, passed, total, ok))
}

async fn post_rip(
    engine: Arc<RipEngine>,
    job_id: JobId,
    drive_id: String,
    output: PathBuf,
    verify: bool,
    auto_organize: bool,
) {
    let jm = engine.job_manager();
    loop {
        match jm.get_status(&job_id) {
            JobStatus::Completed | JobStatus::Failed | JobStatus::Cancelled => break,
            _ => tokio::time::sleep(Duration::from_millis(250)).await,
        }
    }
    if jm.get_status(&job_id) != JobStatus::Completed {
        return;
    }
    let mut result = json!({
        "job_id": job_id.to_string(),
        "status": "completed",
        "output": output.display().to_string(),
    });
    if verify {
        match run_engine_verify(&engine, &drive_id, &output) {
            Ok((verify_job, passed, total, ok)) => {
                if let Some(obj) = result.as_object_mut() {
                    obj.insert("verified".into(), json!(ok));
                    obj.insert("verify_job_id".into(), json!(verify_job.to_string()));
                    obj.insert("sectors_verified".into(), json!(total));
                    obj.insert("sectors_matched".into(), json!(passed));
                }
                if !ok {
                    let _ = jm.set_status(&job_id, JobStatus::Failed);
                    let _ = jm.set_error(&job_id, format!("verification failed: {passed}/{total}"));
                    return;
                }
            }
            Err(e) => {
                let _ = jm.set_status(&job_id, JobStatus::Failed);
                let _ = jm.set_error(&job_id, e);
                return;
            }
        }
    }
    if auto_organize
        && output.is_file()
        && let Ok((samples, rate)) = crate::wav::read_wav(&output)
        && let Ok(identification) = engine.identify_audio(&samples, rate)
    {
        let organize = engine.organize_file(&output, &identification).ok();
        if let Some(obj) = result.as_object_mut() {
            obj.insert(
                "identify".into(),
                serde_json::to_value(&identification).unwrap_or(Value::Null),
            );
            if let Some(org) = organize {
                obj.insert("organized_path".into(), json!(org.organized_path));
            }
        }
    }
    let _ = jm.set_result(&job_id, result);
}

async fn start_rip(State(state): State<AppState>, Json(req): Json<RipRequest>) -> ApiResult<Value> {
    let job_id = state
        .engine
        .start_image_rip(&req.drive_id, &req.output, Default::default())
        .await
        .map_err(ApiError::from)?;
    let response_job_id = job_id.clone();
    let engine = state.engine.clone();
    let drive_id = req.drive_id.clone();
    let output = req.output.clone();
    tokio::spawn(async move {
        post_rip(
            engine,
            job_id,
            drive_id,
            output,
            req.verify,
            req.auto_organize,
        )
        .await;
    });
    Ok(Json(
        json!({ "job_id": response_job_id.to_string(), "status": "queued" }),
    ))
}

async fn start_extract(
    State(state): State<AppState>,
    Json(req): Json<ExtractRequest>,
) -> ApiResult<Value> {
    let job_id = state
        .engine
        .start_extraction(&req.drive_id, &req.output, ExtractOptions::default())
        .await
        .map_err(ApiError::from)?;
    Ok(Json(
        json!({ "job_id": job_id.to_string(), "status": "queued" }),
    ))
}

async fn start_verify(
    State(state): State<AppState>,
    Json(req): Json<VerifyRequest>,
) -> ApiResult<Value> {
    let jm = state.job_manager();
    if req.resume && req.state.is_none() {
        return Err(ApiError::bad_request("resume requires a state checkpoint"));
    }
    let job_id = jm.create_job(format!(
        "Verify {} against {}",
        req.image.display(),
        req.device
    ));
    let _ = jm.set_status(&job_id, JobStatus::Running);
    let cancel = Arc::new(AtomicBool::new(false));
    state
        .cancels
        .lock()
        .unwrap()
        .insert(job_id.clone(), cancel.clone());
    let handle = state.hardware.clone();
    let device = req.device.clone();
    let image = req.image.clone();
    let checkpoint = req.state.clone();
    let resume = req.resume;
    let max = if req.max_sectors.unwrap_or(0) == 0 {
        usize::MAX
    } else {
        req.max_sectors.unwrap() as usize
    };
    let progress_jm = jm.clone();
    let progress_id = job_id.clone();
    let cancels = state.cancels.clone();
    tokio::task::spawn_blocking(move || {
        let started = Utc::now();
        let options = VerifyRunOptions::new(checkpoint.as_deref())
            .resume(resume)
            .with_cancel(cancel.clone());
        let result = verify_image_resumable(&handle, &device, &image, false, max, &options, |p| {
            let _ = progress_jm.update_progress(
                &progress_id,
                ProgressInfo {
                    job_id: progress_id.clone(),
                    phase: Phase::Verifying,
                    bytes_processed: p.bytes_compared,
                    bytes_total: p.bytes_total,
                    files_processed: 0,
                    files_total: 0,
                    speed_bytes_per_sec: 0.0,
                    eta_seconds: p.eta_secs.map(|e| e.max(0.0) as u64),
                    started_at: started,
                    updated_at: Utc::now(),
                },
            );
        });
        match result {
            Ok(report) => {
                let _ = progress_jm.update_progress(
                    &progress_id,
                    ProgressInfo {
                        job_id: progress_id.clone(),
                        phase: Phase::Verifying,
                        bytes_processed: report.sectors_compared,
                        bytes_total: report.sectors_compared,
                        files_processed: 0,
                        files_total: 0,
                        speed_bytes_per_sec: 0.0,
                        eta_seconds: Some(0),
                        started_at: started,
                        updated_at: Utc::now(),
                    },
                );
                let _ = progress_jm.set_result(
                    &progress_id,
                    serde_json::to_value(&report).unwrap_or(Value::Null),
                );
                let _ = progress_jm.set_status(&progress_id, JobStatus::Completed);
            }
            Err(DiskRipperError::VerificationCancelled) => {
                let _ = progress_jm.set_status(&progress_id, JobStatus::Cancelled);
            }
            Err(e) => {
                let _ = progress_jm.set_error(&progress_id, e.to_string());
            }
        }
        cancels.lock().unwrap().remove(&progress_id);
    });
    Ok(Json(
        json!({ "job_id": job_id.to_string(), "status": "queued" }),
    ))
}

async fn list_jobs(State(state): State<AppState>) -> ApiResult<Value> {
    Ok(Json(json!({ "jobs": state.job_manager().list_jobs() })))
}

async fn job_status(
    State(state): State<AppState>,
    AxPath(id): AxPath<String>,
) -> ApiResult<crate::job::Job> {
    let job_id = JobId(id.clone());
    state
        .job_manager()
        .get_job(&job_id)
        .map(Json)
        .ok_or_else(|| ApiError::not_found(format!("job not found: {id}")))
}

async fn cancel_job(
    State(state): State<AppState>,
    AxPath(id): AxPath<String>,
) -> ApiResult<crate::job::Job> {
    let job_id = JobId(id.clone());
    if let Some(cancel) = state.cancels.lock().unwrap().get(&job_id) {
        cancel.store(true, Ordering::Relaxed);
    }
    state
        .job_manager()
        .cancel_job(&job_id)
        .map_err(ApiError::from)?;
    state
        .job_manager()
        .get_job(&job_id)
        .map(Json)
        .ok_or_else(|| ApiError::not_found(format!("job not found: {id}")))
}

async fn start_batch(
    State(state): State<AppState>,
    Json(req): Json<BatchRequest>,
) -> ApiResult<Value> {
    if req.drives.is_empty() {
        return Err(ApiError::bad_request("drives must not be empty"));
    }
    let jm = state.job_manager();
    let batch_id = jm.create_job(format!("Batch rip ({} drives)", req.drives.len()));
    let _ = jm.set_status(&batch_id, JobStatus::Running);
    let response_job_id = batch_id.clone();
    let engine = state.engine.clone();
    let drives = req.drives.clone();
    let output_dir = req.output_dir.clone();
    tokio::spawn(async move {
        let mut results = Vec::new();
        for (index, drive) in drives.iter().enumerate() {
            let safe = drive.replace(['/', '\\'], "-");
            let output = output_dir.join(format!("{safe}.iso"));
            match engine
                .start_image_rip(drive, &output, Default::default())
                .await
            {
                Ok(id) => {
                    loop {
                        match engine.job_manager().get_status(&id) {
                            JobStatus::Completed | JobStatus::Failed | JobStatus::Cancelled => {
                                break;
                            }
                            _ => tokio::time::sleep(Duration::from_millis(250)).await,
                        }
                    }
                    let status = engine
                        .job_manager()
                        .get_status(&id)
                        .to_string()
                        .to_lowercase();
                    results.push(
                        json!({ "drive": drive, "job_id": id.to_string(), "status": status }),
                    );
                }
                Err(e) => results.push(json!({ "drive": drive, "error": e.to_string() })),
            }
            let _ = jm.update_progress(
                &batch_id,
                ProgressInfo {
                    job_id: batch_id.clone(),
                    phase: Phase::Imaging,
                    bytes_processed: 0,
                    bytes_total: 0,
                    files_processed: index as u64 + 1,
                    files_total: drives.len() as u64,
                    speed_bytes_per_sec: 0.0,
                    eta_seconds: None,
                    started_at: Utc::now(),
                    updated_at: Utc::now(),
                },
            );
        }
        let ok = results
            .iter()
            .all(|r| r.get("status").and_then(Value::as_str) == Some("completed"));
        let _ = jm.set_result(&batch_id, json!({ "drives": results }));
        let _ = if ok {
            jm.set_status(&batch_id, JobStatus::Completed)
        } else {
            jm.set_status(&batch_id, JobStatus::Failed)
        };
    });
    Ok(Json(
        json!({ "job_id": response_job_id.to_string(), "status": "queued" }),
    ))
}

async fn identify(
    State(state): State<AppState>,
    Json(req): Json<IdentifyRequest>,
) -> ApiResult<Value> {
    let (samples, rate) = crate::wav::read_wav(&req.file).map_err(ApiError::bad_request)?;
    let result = state
        .engine
        .identify_audio(&samples, rate)
        .map_err(ApiError::from)?;
    Ok(Json(
        json!({ "file": req.file.display().to_string(), "result": result }),
    ))
}

async fn ml_add(State(state): State<AppState>, Json(req): Json<MlAddRequest>) -> ApiResult<Value> {
    let (samples, rate) = crate::wav::read_wav(&req.file).map_err(ApiError::bad_request)?;
    let hash = state
        .engine
        .add_music_entry(
            &samples,
            rate,
            &req.title,
            &req.artist,
            &req.album,
            req.genre.as_deref(),
            req.year,
            req.track,
        )
        .map_err(ApiError::from)?;
    Ok(Json(json!({
        "fingerprint_hash": hash,
        "local_entries": state.engine.local_music_entry_count(),
    })))
}

// ---------------------------------------------------------------------------
// OpenAPI (minimal but useful for generated clients)
// ---------------------------------------------------------------------------

fn openapi_spec() -> Value {
    json!({
        "openapi": "3.1.0",
        "info": {
            "title": "DiskRipper API",
            "version": env!("CARGO_PKG_VERSION"),
            "description": "Optical disc ripping, extraction, verification, and hardware control for DiskRipper."
        },
        "paths": {
            "/health": { "get": { "responses": { "200": { "description": "Healthy" } } } },
            "/v1/drives": { "get": { "responses": { "200": { "description": "Detected drives" } } } },
            "/v1/drives/{id}": { "get": { "responses": { "200": { "description": "Disc information" } } } },
            "/v1/hardware/drives": { "get": { "responses": { "200": { "description": "Optical hardware drives" } } } },
            "/v1/hardware/drives/{id}": { "get": { "responses": { "200": { "description": "Hardware drive details" } } } },
            "/v1/hardware/diagnose": { "get": { "responses": { "200": { "description": "Hardware diagnostics" } } } },
            "/v1/hardware/demo": { "post": { "responses": { "200": { "description": "Synthetic verification demo" } } } },
            "/v1/hardware/dump": { "post": { "requestBody": { "required": true, "content": { "application/json": { "schema": { "$ref": "#/components/schemas/DumpRequest" } } } } }, "responses": { "200": { "description": "Dump report" } } },
            "/v1/hardware/verify": { "post": { "requestBody": { "required": true, "content": { "application/json": { "schema": { "$ref": "#/components/schemas/VerifyRequest" } } } } }, "responses": { "200": { "description": "Verify report" } } },
            "/v1/jobs/rip": { "post": { "requestBody": { "required": true, "content": { "application/json": { "schema": { "$ref": "#/components/schemas/RipRequest" } } } } }, "responses": { "202": { "description": "Job queued" } } },
            "/v1/jobs/extract": { "post": { "requestBody": { "required": true, "content": { "application/json": { "schema": { "$ref": "#/components/schemas/ExtractRequest" } } } } }, "responses": { "202": { "description": "Job queued" } } },
            "/v1/jobs/verify": { "post": { "requestBody": { "required": true, "content": { "application/json": { "schema": { "$ref": "#/components/schemas/VerifyRequest" } } } } }, "responses": { "202": { "description": "Job queued" } } },
            "/v1/jobs/batch": { "post": { "requestBody": { "required": true, "content": { "application/json": { "schema": { "$ref": "#/components/schemas/BatchRequest" } } } } }, "responses": { "202": { "description": "Batch queued" } } },
            "/v1/jobs": { "get": { "responses": { "200": { "description": "List jobs" } } } },
            "/v1/jobs/{id}": { "get": { "responses": { "200": { "description": "Job status and result" } } } },
            "/v1/jobs/{id}/cancel": { "post": { "responses": { "200": { "description": "Job cancelled" } } } },
            "/v1/identify": { "post": { "requestBody": { "required": true, "content": { "application/json": { "schema": { "$ref": "#/components/schemas/IdentifyRequest" } } } } }, "responses": { "200": { "description": "Audio identification" } } },
            "/v1/ml/add": { "post": { "requestBody": { "required": true, "content": { "application/json": { "schema": { "$ref": "#/components/schemas/MlAddRequest" } } } } }, "responses": { "200": { "description": "Music entry added" } } }
        },
        "components": {
            "schemas": {
                "RipRequest": { "type": "object", "required": ["drive_id", "output"], "properties": { "drive_id": { "type": "string" }, "output": { "type": "string" }, "verify": { "type": "boolean" }, "auto_organize": { "type": "boolean" } } },
                "ExtractRequest": { "type": "object", "required": ["drive_id", "output"], "properties": { "drive_id": { "type": "string" }, "output": { "type": "string" } } },
                "VerifyRequest": { "type": "object", "required": ["device", "image"], "properties": { "device": { "type": "string" }, "image": { "type": "string" }, "raw": { "type": "boolean" }, "max_sectors": { "type": "integer" }, "state": { "type": ["string", "null"] }, "resume": { "type": "boolean" } } },
                "DumpRequest": { "type": "object", "required": ["device", "image"], "properties": { "device": { "type": "string" }, "image": { "type": "string" }, "sectors": { "type": "integer" }, "raw": { "type": "boolean" } } },
                "BatchRequest": { "type": "object", "required": ["drives", "output_dir"], "properties": { "drives": { "type": "array", "items": { "type": "string" } }, "output_dir": { "type": "string" } } },
                "IdentifyRequest": { "type": "object", "required": ["file"], "properties": { "file": { "type": "string" } } },
                "MlAddRequest": { "type": "object", "required": ["file", "title", "artist"], "properties": { "file": { "type": "string" }, "title": { "type": "string" }, "artist": { "type": "string" }, "album": { "type": "string" }, "genre": { "type": "string" }, "year": { "type": "integer" }, "track": { "type": "integer" } } }
            }
        }
    })
}

// ---------------------------------------------------------------------------
// Router + server
// ---------------------------------------------------------------------------

/// Authentication middleware: `/health` and `/openapi.json` stay public so
/// clients can discover the API; everything else requires the configured
/// bearer token when one is set.
async fn auth(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let path = req.uri().path();
    if path == "/health" || path == "/openapi.json" {
        return next.run(req).await;
    }
    if let Some(token) = &state.token {
        let authorized = req
            .headers()
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|value| value == format!("Bearer {token}"));
        if !authorized {
            return (
                StatusCode::UNAUTHORIZED,
                Json(json!({ "error": "unauthorized" })),
            )
                .into_response();
        }
    }
    next.run(req).await
}

/// Build the API router. Pass a `None` token for a loopback-only service;
/// non-loopback binds are rejected by the CLI unless a token is configured.
pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/openapi.json", get(openapi))
        .route("/v1/drives", get(list_drives))
        .route("/v1/drives/{id}", get(drive_info))
        .route("/v1/hardware/drives", get(hardware_drives))
        .route("/v1/hardware/drives/{id}", get(hardware_info))
        .route("/v1/hardware/diagnose", get(hardware_diagnose))
        .route("/v1/hardware/demo", post(hardware_demo))
        .route("/v1/hardware/dump", post(hardware_dump))
        .route("/v1/hardware/verify", post(hardware_verify))
        .route("/v1/jobs/rip", post(start_rip))
        .route("/v1/jobs/extract", post(start_extract))
        .route("/v1/jobs/verify", post(start_verify))
        .route("/v1/jobs/batch", post(start_batch))
        .route("/v1/jobs", get(list_jobs))
        .route("/v1/jobs/{id}", get(job_status))
        .route("/v1/jobs/{id}/cancel", post(cancel_job))
        .route("/v1/identify", post(identify))
        .route("/v1/ml/add", post(ml_add))
        .layer(middleware::from_fn_with_state(state.clone(), auth))
        // No CORS layer: this API is for local CLI/MCP/curl clients. Browser
        // clients should use a localhost proxy; permissive cross-origin access
        // is intentionally not enabled.
        .with_state(state)
}

/// Bind `addr` and serve. Returns the actual local address (important for
/// `--port 0`) and prints the listening URL.
pub async fn serve(state: AppState, addr: SocketAddr) -> std::io::Result<SocketAddr> {
    let listener = tokio::net::TcpListener::bind(addr).await?;
    let actual = listener.local_addr()?;
    println!("DiskRipper API listening on http://{actual}");
    axum::serve(listener, router(state)).await?;
    Ok(actual)
}
