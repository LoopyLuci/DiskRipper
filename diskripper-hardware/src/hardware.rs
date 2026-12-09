//! The universal hardware facade: probe, refresh, control, and diagnose.
//!
//! Applications (GUI, CLI, MCP) talk to [`Hardware`] and never to a
//! platform API. Refresh re-probes all devices; control operations go
//! through the discovered drive so capability checks happen in one place.

use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use chrono::Utc;

use crate::backend::Backend;
use crate::error::HardwareError;
use crate::platform;
use crate::types::{
    BackendKind, Capabilities, Capacity, Check, CheckStatus, DeviceInfo, Diagnostics, DriveInfo,
    DriveKind, DriveStatus, MediaInfo, MediaKind, SectorRead, Sense, StartStop, Toc,
};

fn default_drives() -> Mutex<Vec<DriveInfo>> {
    Mutex::new(Vec::new())
}

/// A probed, shareable view of the host's optical hardware.
#[derive(Clone)]
pub struct Hardware {
    backend: Arc<dyn Backend>,
    drives: Arc<Mutex<Vec<DriveInfo>>>,
    probed_at: Arc<Mutex<chrono::DateTime<Utc>>>,
}

impl Hardware {
    /// Probe the current platform and all optical devices.
    pub fn probe() -> Result<Self, HardwareError> {
        let backend = platform::default_backend()?;
        Self::with_backend(backend)
    }

    /// Build a facade around a specific backend (mock/tests).
    pub fn with_backend(backend: Box<dyn Backend>) -> Result<Self, HardwareError> {
        let hardware = Self {
            backend: Arc::from(backend),
            drives: Arc::new(default_drives()),
            probed_at: Arc::new(Mutex::new(Utc::now())),
        };
        hardware.refresh()?;
        Ok(hardware)
    }

    /// A fully working mock facade (no hardware required).
    pub fn mock() -> Self {
        let hardware = Self {
            backend: Arc::new(crate::mock::MockBackend::new()),
            drives: Arc::new(default_drives()),
            probed_at: Arc::new(Mutex::new(Utc::now())),
        };
        // Mock enumeration/probing cannot fail; do not panic in a GUI.
        let _ = hardware.refresh();
        hardware
    }

    /// Re-enumerate and re-probe all devices. Existing drive ids are
    /// preserved; media changes are reflected on the next refresh.
    pub fn refresh(&self) -> Result<(), HardwareError> {
        let devices = self.backend.enumerate()?;
        let mut drives = Vec::with_capacity(devices.len());

        for device in devices {
            if let Some(info) = self.probe_device(&device) {
                drives.push(info);
            }
        }

        *self.drives.lock().expect("hardware drives mutex") = drives;
        *self.probed_at.lock().expect("hardware probed_at mutex") = Utc::now();
        Ok(())
    }

    fn probe_device(&self, device: &DeviceInfo) -> Option<DriveInfo> {
        let path = device.path.clone();

        let ready = match self.backend.test_unit_ready(&path) {
            Ok(true) => true,
            Ok(false) => false,
            Err(err) => {
                // A device that cannot even be UNIT READY is still useful
                // to display (e.g. tray open), but mark it.
                let caps = Capabilities {
                    test_unit_ready: false,
                    ..Default::default()
                };
                return Some(DriveInfo {
                    id: device.path.display().to_string(),
                    device_path: path.display().to_string(),
                    name: device
                        .model
                        .clone()
                        .unwrap_or_else(|| device.path.display().to_string()),
                    model: device.model.clone(),
                    firmware: device.firmware.clone(),
                    serial: device.serial.clone(),
                    bus: crate::types::Bus::Unknown,
                    kind: DriveKind::Optical,
                    status: DriveStatus::Error(err.to_string()),
                    media: None,
                    capabilities: caps,
                    mount_path: detect_mount(&path),
                    sector_size: 0,
                    last_lba: None,
                    is_removable: device.removable,
                    discovered_at: Utc::now(),
                });
            }
        };

        if !ready {
            let caps = Capabilities {
                test_unit_ready: false,
                ..Default::default()
            };
            return Some(DriveInfo {
                id: path.display().to_string(),
                device_path: path.display().to_string(),
                name: device
                    .model
                    .clone()
                    .unwrap_or_else(|| path.display().to_string()),
                model: device.model.clone(),
                firmware: device.firmware.clone(),
                serial: device.serial.clone(),
                bus: crate::types::Bus::Unknown,
                kind: DriveKind::Optical,
                status: DriveStatus::NoMedia,
                media: None,
                capabilities: caps,
                mount_path: detect_mount(&path),
                sector_size: 0,
                last_lba: None,
                is_removable: device.removable,
                discovered_at: Utc::now(),
            });
        }

        let mut caps = self.backend.capabilities(&path);
        caps.test_unit_ready = true;

        let capacity = self.backend.read_capacity(&path).ok();
        let toc = self.backend.read_toc(&path).ok();
        let sector_size = capacity
            .map(|c| c.block_size)
            .filter(|s| *s == 2048 || *s == 2352)
            .unwrap_or(2048);
        let last_lba = capacity.map(|c| c.last_lba);

        // Label + filesystem from the primary volume descriptor, when the
        // device supports 2048-byte reads. Audio CDs have no PVD; the
        // attempt failing is expected and silently ignored.
        let (label, filesystem) = self.read_pvd(&path, sector_size);

        let (media_kind, sessions, tracks) = match &toc {
            Some(toc) => {
                let audio = toc.audio_tracks().count() > 0;
                let kind = if audio {
                    // A TOC with audio tracks means a CD (pressed or
                    // recordable); the library does not claim a media
                    // manufacturer-only detail without MODE SENSE/READ
                    // CAPACITY extensions.
                    MediaKind::CdRom
                } else if last_lba.map(|l| l > 10_000_000).unwrap_or(false) {
                    MediaKind::BdRom
                } else if last_lba.map(|l| l > 40_000).unwrap_or(false) {
                    MediaKind::DvdRom
                } else {
                    MediaKind::CdRom
                };
                (kind, 1, toc.tracks.len() as u32)
            }
            None => (MediaKind::Unknown, 1, 0),
        };

        let media = Some(MediaInfo {
            kind: media_kind,
            label: label.or(Some(format!("Device {}", path.display()))),
            sessions,
            tracks,
            last_lba: last_lba.unwrap_or(0),
            sector_size,
            filesystem,
        });

        let status = DriveStatus::Ready;

        Some(DriveInfo {
            id: path.display().to_string(),
            device_path: path.display().to_string(),
            name: device
                .model
                .clone()
                .unwrap_or_else(|| path.display().to_string()),
            model: device.model.clone(),
            firmware: device.firmware.clone(),
            serial: device.serial.clone(),
            bus: crate::types::Bus::Unknown,
            kind: DriveKind::Optical,
            status,
            media,
            capabilities: caps,
            mount_path: detect_mount(&path),
            sector_size,
            last_lba,
            is_removable: device.removable,
            discovered_at: Utc::now(),
        })
    }

    /// Read LBA 16 (PVD) and extract the volume identifier and filesystem
    /// family. Returns (label, filesystem). Best effort: (None, None).
    fn read_pvd(&self, path: &Path, sector_size: u32) -> (Option<String>, Option<String>) {
        if sector_size != 2048 && sector_size != 2352 {
            return (None, None);
        }
        // Only 2048-byte user-data reads reliably expose the PVD. Raw
        // 2352-byte reads place the user data at offset 24 (mode 1) or
        // 8 (mode 2), so guessing there would produce wrong labels.
        if sector_size != 2048 {
            return (None, None);
        }
        let data = match self.backend.read_sectors(path, 16, 1, 2048, false) {
            Ok(d) if d.len() >= 2048 => d,
            _ => return (None, None),
        };
        parse_pvd(&data)
    }

    /// Snapshot of all drives. Returns a clone so callers never hold a lock
    /// across an I/O operation.
    pub fn drives(&self) -> Vec<DriveInfo> {
        self.drives.lock().expect("hardware drives mutex").clone()
    }

    pub fn find(&self, id: &str) -> Option<DriveInfo> {
        self.drives
            .lock()
            .expect("hardware drives mutex")
            .iter()
            .find(|d| d.id == id || d.device_path == id)
            .cloned()
    }

    pub fn backend_kind(&self) -> BackendKind {
        self.backend.kind()
    }

    pub fn backend_name(&self) -> &'static str {
        self.backend.name()
    }

    pub fn probed_at(&self) -> chrono::DateTime<Utc> {
        *self.probed_at.lock().expect("hardware probed_at mutex")
    }

    /// A controller for one drive, or an error naming the drive.
    pub fn controller(&self, id: &str) -> Result<DeviceController<'_>, HardwareError> {
        let drive = self.find(id).ok_or_else(|| HardwareError::DeviceNotFound {
            path: id.to_string(),
        })?;
        Ok(DeviceController {
            hardware: self,
            drive,
        })
    }

    /// Refresh and return the diagnostics snapshot.
    pub fn diagnose(&self) -> Diagnostics {
        let drives = self.drives();
        let mut checks = Vec::new();

        checks.push(Check {
            name: "Backend".into(),
            status: CheckStatus::Pass,
            message: format!("{} ({})", self.backend_name(), self.backend_kind().as_str()),
            suggestion: None,
        });

        if drives.is_empty() {
            checks.push(Check {
                name: "Optical drives".into(),
                status: CheckStatus::Error,
                message: "No optical drives were detected.".into(),
                suggestion: Some(if cfg!(target_os = "linux") {
                    "Connect a drive, then run: ls /dev/sr* (install or load the cdrom module if missing)."
                        .into()
                } else if cfg!(target_os = "macos") {
                    "Connect a drive and check System Information > SATA/SATA Express or USB.".into()
                } else {
                    "Check the drive is detected by the OS and not disabled in BIOS.".into()
                }),
            });
        } else {
            checks.push(Check {
                name: "Optical drives".into(),
                status: CheckStatus::Pass,
                message: format!("{} drive(s) detected", drives.len()),
                suggestion: None,
            });
        }

        for drive in &drives {
            let path = drive.device_path.clone();

            if drive.status != DriveStatus::Ready {
                checks.push(Check {
                    name: format!("{} status", drive.name),
                    status: CheckStatus::Warning,
                    message: format!("{} is {}", drive.name, drive.status.as_str()),
                    suggestion: Some(
                        "Load a disc, close other disc utilities, and refresh.".into(),
                    ),
                });
                continue;
            }

            // Permission probe: a read-only open plus one sector is the
            // cheapest reliable test of whether the user can use the drive.
            match self.probe_backend_read(&path) {
                Ok(()) => checks.push(Check {
                    name: format!("{} access", drive.name),
                    status: CheckStatus::Pass,
                    message: "Device is readable by the current user.".into(),
                    suggestion: None,
                }),
                Err(err) => checks.push(Check {
                    name: format!("{} access", drive.name),
                    status: CheckStatus::Error,
                    message: err.user_message(),
                    suggestion: Some(err.to_string()),
                }),
            }

            if let Some(media) = &drive.media {
                checks.push(Check {
                    name: format!("{} media", drive.name),
                    status: CheckStatus::Pass,
                    message: format!(
                        "{} — {} — {} sectors",
                        media.kind.as_str(),
                        media.label.clone().unwrap_or_else(|| "no label".into()),
                        media.last_lba
                    ),
                    suggestion: None,
                });

                if media.tracks == 0 && drive.capabilities.read_toc {
                    checks.push(Check {
                        name: format!("{} TOC", drive.name),
                        status: CheckStatus::Warning,
                        message: "Media is present but the TOC could not be read.".into(),
                        suggestion: Some(
                            "Try a lower read speed or check the disc with another device.".into(),
                        ),
                    });
                }
            } else if drive.status == DriveStatus::Ready {
                checks.push(Check {
                    name: format!("{} media", drive.name),
                    status: CheckStatus::Warning,
                    message: "Drive is ready but reports no usable media.".into(),
                    suggestion: Some("Insert a disc and refresh.".into()),
                });
            }
        }

        Diagnostics {
            backend: self.backend_kind(),
            checks,
            probed_at: Utc::now(),
        }
    }
}

fn parse_pvd(data: &[u8]) -> (Option<String>, Option<String>) {
    if data.len() < 2048 || &data[1..6] != b"CD001" {
        return (None, None);
    }
    let raw = &data[40..72.min(data.len())];
    let label = String::from_utf8_lossy(raw)
        .trim()
        .trim_end_matches('\0')
        .trim()
        .to_string();
    let label = if label.is_empty() { None } else { Some(label) };

    // Joliet supplementary descriptor at sector 17 (checked by caller via
    // the sector after the PVD when available); here we report the base FS.
    let fs = if data[0] == 1 {
        Some("ISO 9660".to_string())
    } else {
        None
    };
    (label, fs)
}

/// Best-effort mount point for a device path (Linux /proc/mounts; empty
/// elsewhere). The GUI uses this to show "mounted" state.
pub fn detect_mount(device_path: &Path) -> Option<String> {
    let device = device_path.display().to_string();
    #[cfg(target_os = "linux")]
    {
        if let Ok(mounts) = std::fs::read_to_string("/proc/mounts") {
            for line in mounts.lines() {
                let parts: Vec<&str> = line.split_whitespace().collect();
                if parts.len() >= 2 && parts[0] == device {
                    return Some(unescape_mount(parts[1]));
                }
            }
        }
    }
    let _ = device;
    None
}

#[cfg(target_os = "linux")]
fn unescape_mount(path: &str) -> String {
    // /proc/mounts escapes spaces as \\040 and similar octal sequences.
    let mut out = String::new();
    let bytes = path.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 3 < bytes.len() {
            if let (Some(a), Some(b), Some(c)) = (
                (bytes[i + 1] as char).to_digit(8),
                (bytes[i + 2] as char).to_digit(8),
                (bytes[i + 3] as char).to_digit(8),
            ) {
                out.push((a * 64 + b * 8 + c) as u8 as char);
                i += 4;
                continue;
            }
        }
        out.push(bytes[i] as char);
        i += 1;
    }
    out
}

#[cfg(not(target_os = "linux"))]
fn unescape_mount(path: String) -> String {
    path
}

/// Probe one sector through the backend, falling back to an OS-level open
/// for backends that do not expose a read capability.
impl Hardware {
    fn probe_backend_read(&self, path: &str) -> Result<(), HardwareError> {
        let p = Path::new(path);
        for (size, raw) in [(2048u32, false), (2352u32, true)] {
            match self.backend.read_sectors(p, 0, 1, size, raw) {
                Ok(data) if !data.is_empty() => return Ok(()),
                Ok(_) => continue,
                Err(HardwareError::Unsupported { .. }) => continue,
                Err(err) => return Err(err),
            }
        }
        probe_device_read(p)
    }
}

fn probe_device_read(path: &Path) -> Result<(), HardwareError> {
    let display = path.display().to_string();
    let mut file = std::fs::File::open(path).map_err(|e| HardwareError::from_io(&display, e))?;
    use std::io::Read;
    let mut buf = [0u8; 512];
    file.read_exact(&mut buf)
        .map_err(|e| HardwareError::from_io(&display, e))?;
    Ok(())
}

/// Controller for a single drive, borrowing the hardware snapshot.
pub struct DeviceController<'a> {
    hardware: &'a Hardware,
    drive: DriveInfo,
}

impl<'a> DeviceController<'a> {
    pub fn drive(&self) -> &DriveInfo {
        &self.drive
    }

    pub fn capabilities(&self) -> &Capabilities {
        &self.drive.capabilities
    }

    pub fn media(&self) -> Option<&MediaInfo> {
        self.drive.media.as_ref()
    }

    pub fn read_capacity(&self) -> Result<Capacity, HardwareError> {
        self.hardware
            .backend
            .read_capacity(Path::new(&self.drive.device_path))
    }

    pub fn read_toc(&self) -> Result<Toc, HardwareError> {
        self.hardware
            .backend
            .read_toc(Path::new(&self.drive.device_path))
    }

    pub fn read_sectors(
        &self,
        lba: u64,
        count: u32,
        sector_size: u32,
        raw: bool,
    ) -> Result<SectorRead, HardwareError> {
        let data = self.hardware.backend.read_sectors(
            Path::new(&self.drive.device_path),
            lba,
            count,
            sector_size,
            raw,
        )?;
        Ok(SectorRead {
            first_lba: lba,
            sector_size,
            data,
        })
    }

    pub fn set_speed(&self, speed_x: u16) -> Result<(), HardwareError> {
        ensure_control(self.drive.capabilities.set_speed, "set speed")?;
        self.hardware
            .backend
            .set_speed(Path::new(&self.drive.device_path), speed_x)
    }

    pub fn eject(&self) -> Result<(), HardwareError> {
        ensure_control(self.drive.capabilities.eject, "eject")?;
        self.hardware
            .backend
            .start_stop(Path::new(&self.drive.device_path), StartStop::Eject)
    }

    pub fn load(&self) -> Result<(), HardwareError> {
        ensure_control(self.drive.capabilities.load, "load")?;
        self.hardware
            .backend
            .start_stop(Path::new(&self.drive.device_path), StartStop::Load)
    }

    pub fn start(&self) -> Result<(), HardwareError> {
        ensure_control(self.drive.capabilities.eject, "start")?;
        self.hardware
            .backend
            .start_stop(Path::new(&self.drive.device_path), StartStop::Start)
    }

    pub fn stop(&self) -> Result<(), HardwareError> {
        ensure_control(self.drive.capabilities.eject, "stop")?;
        self.hardware
            .backend
            .start_stop(Path::new(&self.drive.device_path), StartStop::Stop)
    }

    pub fn request_sense(&self) -> Result<Option<Sense>, HardwareError> {
        self.hardware
            .backend
            .request_sense(Path::new(&self.drive.device_path))
    }

    /// Read a whole sector-by-sector range with a sane cap for UI/demo use.
    pub fn read_range(
        &self,
        lba: u64,
        sectors: u32,
        sector_size: u32,
    ) -> Result<Vec<u8>, HardwareError> {
        self.read_sectors(lba, sectors, sector_size, false)
            .map(|r| r.data)
    }
}

fn ensure_control(supported: bool, operation: &str) -> Result<(), HardwareError> {
    if supported {
        Ok(())
    } else {
        Err(HardwareError::Unsupported {
            operation: format!("{operation} (not supported by this backend)"),
        })
    }
}

// Re-export the TOC parser for callers that want to inspect raw responses.
pub use crate::commands::parse_toc as parse_toc_response;

/// Convenience: open the mock hardware and return it, for demos and tests.
pub fn mock_hardware() -> Hardware {
    Hardware::mock()
}

/// Convenience: probe with a timeout-free best effort; returns None when no
/// backend/devices are available (the GUI can fall back to mock).
pub fn probe_or_mock() -> Hardware {
    static ONCE: OnceLock<Hardware> = OnceLock::new();
    ONCE.get_or_init(|| Hardware::probe().unwrap_or_else(|_| Hardware::mock()))
        .clone()
}
