//! Shared, platform-neutral types for the universal hardware library.
//!
//! Everything here is serializable so the same view can be rendered by the
//! GUI, printed by the CLI as JSON, or consumed by the MCP server.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Which transport a device was discovered through.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BackendKind {
    LinuxSgIo,
    MacOsIokit,
    WindowsStorage,
    Mock,
    /// No backend could be initialized (e.g. missing privileges on Linux).
    None,
}

impl BackendKind {
    pub fn as_str(self) -> &'static str {
        match self {
            BackendKind::LinuxSgIo => "linux-sgio",
            BackendKind::MacOsIokit => "macos-iokit",
            BackendKind::WindowsStorage => "windows-storage",
            BackendKind::Mock => "mock",
            BackendKind::None => "none",
        }
    }
}

impl std::fmt::Display for BackendKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Device bus/interface. Best-effort; unknown when the driver does not report it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Bus {
    Scsi,
    Atapi,
    Ide,
    Uas,
    Usb,
    Sata,
    #[default]
    Unknown,
}

impl Bus {
    pub fn as_str(self) -> &'static str {
        match self {
            Bus::Scsi => "SCSI",
            Bus::Atapi => "ATAPI",
            Bus::Ide => "IDE",
            Bus::Uas => "UAS",
            Bus::Usb => "USB",
            Bus::Sata => "SATA",
            Bus::Unknown => "Unknown",
        }
    }
}

/// What kind of device this is. Optical drives are the primary target; the
/// same trait covers removable and fixed storage so the GUI can show them
/// without special cases.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DriveKind {
    Optical,
    Removable,
    Fixed,
    Unknown,
}

impl DriveKind {
    pub fn is_optical(self) -> bool {
        matches!(self, DriveKind::Optical)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            DriveKind::Optical => "Optical",
            DriveKind::Removable => "Removable",
            DriveKind::Fixed => "Fixed",
            DriveKind::Unknown => "Unknown",
        }
    }
}

/// Media family. Kept deliberately coarse; the precise disc type (CD-R, DVD+R,
/// BD-RE, ...) is reported by the platform layer where available.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MediaKind {
    CdRom,
    Cdr,
    Cdrw,
    DvdRom,
    Dvdr,
    DvdRw,
    BdRom,
    BdR,
    BdRe,
    HdMedia,
    Unknown,
}

impl MediaKind {
    pub fn is_read_only(self) -> bool {
        matches!(
            self,
            MediaKind::CdRom | MediaKind::DvdRom | MediaKind::BdRom
        )
    }

    pub fn as_str(self) -> &'static str {
        match self {
            MediaKind::CdRom => "CD-ROM",
            MediaKind::Cdr => "CD-R",
            MediaKind::Cdrw => "CD-RW",
            MediaKind::DvdRom => "DVD-ROM",
            MediaKind::Dvdr => "DVD-R",
            MediaKind::DvdRw => "DVD-RW",
            MediaKind::BdRom => "BD-ROM",
            MediaKind::BdR => "BD-R",
            MediaKind::BdRe => "BD-RE",
            MediaKind::HdMedia => "HD Media",
            MediaKind::Unknown => "Unknown",
        }
    }
}

/// Operational state of the drive, independent of whether media is inserted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum DriveStatus {
    Ready,
    /// No media present (tray empty, or disc not yet readable).
    NoMedia,
    /// Drive is present but not responding / not ready.
    NotReady,
    /// A command failed with an error; carry the message for display.
    Error(String),
    Unknown,
}

impl DriveStatus {
    pub fn is_usable(&self) -> bool {
        matches!(self, DriveStatus::Ready)
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            DriveStatus::Ready => "Ready",
            DriveStatus::NoMedia => "No media",
            DriveStatus::NotReady => "Not ready",
            DriveStatus::Error(_) => "Error",
            DriveStatus::Unknown => "Unknown",
        }
    }
}

/// SCSI START STOP UNIT action. Kept separate from `DriveInfo` so control
/// code never has to reinterpret status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartStop {
    /// Spin up / load (START bit set, LOAD bit set).
    Load,
    /// Spin up / load without waiting (immediate).
    LoadImmediate,
    /// Start (spin up) only.
    Start,
    /// Stop / eject (START bit clear, LOAD bit set).
    Eject,
    /// Stop (spin down) only.
    Stop,
}

impl StartStop {
    /// Byte 4 of a START STOP UNIT CDB, following the convention used by
    /// the rest of DiskRipper (`drive_control.rs`).
    pub fn cdb_byte4(self) -> u8 {
        match self {
            StartStop::Load => 0x03,
            StartStop::LoadImmediate => 0x03,
            StartStop::Start => 0x01,
            StartStop::Eject => 0x02,
            StartStop::Stop => 0x00,
        }
    }

    /// Whether the "immediate" flag should be set in byte 1.
    pub fn immediate(self) -> bool {
        matches!(self, StartStop::LoadImmediate)
    }
}

/// Feature capability of a specific drive+transport pair. Read capabilities
/// are probed; control capabilities reflect what the backend can issue.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Capabilities {
    pub test_unit_ready: bool,
    pub read_capacity: bool,
    pub read_toc: bool,
    /// 2048-byte user-data sector reads (data discs).
    pub read_raw_sectors: bool,
    /// 2352-byte raw sector reads (CD-DA / raw data).
    pub read_cdda: bool,
    pub set_speed: bool,
    pub eject: bool,
    pub load: bool,
    pub request_sense: bool,
}

impl Capabilities {
    /// True if the transport can issue at least one read command.
    pub fn can_read(&self) -> bool {
        self.read_raw_sectors || self.read_cdda
    }

    /// Readable features as a stable list (for display and filtering).
    pub fn read_features(&self) -> Vec<&'static str> {
        let mut v = Vec::new();
        if self.read_toc {
            v.push("TOC");
        }
        if self.read_raw_sectors {
            v.push("raw sectors (2048)");
        }
        if self.read_cdda {
            v.push("raw sectors (2352)");
        }
        v
    }

    /// All features as a stable list, used by the GUI capability matrix.
    pub fn all_features(&self) -> Vec<(&'static str, bool)> {
        vec![
            ("Test unit ready", self.test_unit_ready),
            ("Read capacity", self.read_capacity),
            ("Read TOC", self.read_toc),
            ("Raw sectors (2048)", self.read_raw_sectors),
            ("Raw sectors (2352)", self.read_cdda),
            ("Set speed", self.set_speed),
            ("Eject", self.eject),
            ("Load", self.load),
            ("Request sense", self.request_sense),
        ]
    }
}

/// A block device discovered on the system, before media probing.
#[derive(Debug, Clone)]
pub struct DeviceInfo {
    pub path: std::path::PathBuf,
    pub model: Option<String>,
    pub firmware: Option<String>,
    pub serial: Option<String>,
    pub removable: bool,
    /// True when the device accepts a non-empty TEST UNIT READY.
    pub media_present: bool,
}

impl DeviceInfo {
    pub fn device_path(&self) -> &std::path::Path {
        &self.path
    }
}

/// A fully identified optical drive with media and capabilities.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DriveInfo {
    /// Stable identifier. Equal to the OS device path on every supported
    /// platform (`/dev/sr0`, `\\.\D:`, `/dev/rdisk2`), so it can be passed
    /// to the existing core ripping API unchanged.
    pub id: String,
    pub device_path: String,
    pub name: String,
    pub model: Option<String>,
    pub firmware: Option<String>,
    pub serial: Option<String>,
    pub bus: Bus,
    pub kind: DriveKind,
    pub status: DriveStatus,
    pub media: Option<MediaInfo>,
    pub capabilities: Capabilities,
    /// Mounted filesystem path, if the OS mounted the disc.
    pub mount_path: Option<String>,
    pub sector_size: u32,
    /// Last LBA reported by READ CAPACITY(10)/16.
    pub last_lba: Option<u64>,
    pub is_removable: bool,
    pub discovered_at: DateTime<Utc>,
}

impl DriveInfo {
    pub fn device_path(&self) -> &str {
        &self.device_path
    }

    pub fn has_media(&self) -> bool {
        self.media.is_some()
    }

    pub fn label(&self) -> Option<&str> {
        self.media.as_ref().and_then(|m| m.label.as_deref())
    }

    /// Short human summary for a compact table.
    pub fn summary(&self) -> String {
        let media = self
            .media
            .as_ref()
            .map(|m| {
                format!(
                    "{} ({})",
                    m.kind.as_str(),
                    m.label.clone().unwrap_or_else(|| "no label".into())
                )
            })
            .unwrap_or_else(|| "no media".into());
        format!("{} — {} — {}", self.name, media, self.status.as_str())
    }
}

/// Media currently in the drive.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaInfo {
    pub kind: MediaKind,
    pub label: Option<String>,
    pub sessions: u32,
    pub tracks: u32,
    pub last_lba: u64,
    pub sector_size: u32,
    /// Best-effort filesystem identifier (ISO 9660/UDF/...), if known.
    pub filesystem: Option<String>,
}

impl MediaInfo {
    pub fn capacity_bytes(&self) -> u64 {
        self.last_lba.saturating_add(1) * self.sector_size as u64
    }
}

/// A track as reported by READ TOC(01h).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TocTrack {
    pub number: u8,
    /// Control/ADR byte. Bit 2 indicates a data track (matching
    /// `diskripper_core::audio_cd`, which treats `(control & 0x04) == 0`
    /// as audio). Bits 0/1 carry pre-emphasis and copy-permit flags.
    pub control: u8,
    /// LBA of the first sector of the track.
    pub start_lba: u32,
    /// Duration in frames (75 frames/s), when the TOC reported it.
    pub duration_frames: Option<u32>,
}

impl TocTrack {
    pub fn is_audio(&self) -> bool {
        self.control & 0x04 == 0
    }

    /// Duration in seconds, if the table reported one (track-based TOC only).
    pub fn duration_seconds(&self) -> Option<f64> {
        self.duration_frames.map(|f| f as f64 / 75.0)
    }
}

/// Table of Contents.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Toc {
    pub first_track: u8,
    pub last_track: u8,
    pub tracks: Vec<TocTrack>,
    pub lead_out_lba: Option<u32>,
}

impl Toc {
    pub fn track(&self, number: u8) -> Option<&TocTrack> {
        self.tracks.iter().find(|t| t.number == number)
    }

    pub fn audio_tracks(&self) -> impl Iterator<Item = &TocTrack> {
        self.tracks.iter().filter(|t| t.is_audio())
    }

    pub fn data_tracks(&self) -> impl Iterator<Item = &TocTrack> {
        self.tracks.iter().filter(|t| !t.is_audio())
    }

    pub fn total_duration_frames(&self) -> Option<u32> {
        self.tracks.last().and_then(|t| t.duration_frames)
    }
}

/// READ CAPACITY result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capacity {
    pub last_lba: u64,
    pub block_size: u32,
}

impl Capacity {
    pub fn total_bytes(&self) -> u64 {
        (self.last_lba + 1) * self.block_size as u64
    }
}

/// REQUEST SENSE data (key code, additional sense code, qualifier).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct Sense {
    pub valid: bool,
    pub key: u8,
    pub asc: u16,
    pub ascq: u16,
    pub info: u32,
}

impl Sense {
    /// Human-readable interpretation of the key/ASC/ASCQ, with the most
    /// common optical-drive conditions spelled out.
    pub fn description(&self) -> String {
        if !self.valid {
            return "Unknown sense".into();
        }
        let base = match self.key {
            0x00 => "No error",
            0x02 => "Operating error",
            0x03 => "Programmed media error",
            0x04 => "Blank media",
            0x05 => "Media not present",
            0x06 => "Device or media in error",
            0x0A => "Block not writable",
            0x11 => "Read error",
            0x13 => "Media error",
            0x1C => "State change",
            0x28 => "Medium not present",
            0x36 => "Device reset",
            0x44 => "Write fault",
            0x4E => "Abort command",
            _ => "Unknown",
        };
        let detail = match (self.key, self.asc) {
            (0x06, 0x3C) => "suspected bad sector (try a lower read speed / another disc)",
            (0x06, 0x29) => "unrecovered read error",
            (0x05, 0x3A) => "media not present or tray open",
            (0x04, 0x3A) => "blank media",
            (0x02, 0x04) => "logical unit not ready, possibly a mechanism problem",
            (0x02, 0x0C) => "power reset / mode not supported",
            _ => {
                if self.asc == 0 && self.ascq == 0 {
                    "command failed"
                } else {
                    "additional sense"
                }
            }
        };
        format!(
            "{} (key {:#04x}, ASC {:#06x}): {}",
            base, self.key, self.asc, detail
        )
    }
}

impl std::fmt::Display for Sense {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.description())
    }
}

/// Result of reading a range of sectors.
#[derive(Debug, Clone)]
pub struct SectorRead {
    /// Absolute LBA of the first returned byte.
    pub first_lba: u64,
    pub sector_size: u32,
    pub data: Vec<u8>,
}

impl SectorRead {
    pub fn len(&self) -> usize {
        self.data.len()
    }

    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }
}

/// A timestamped diagnostic result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CheckStatus {
    Pass,
    Warning,
    Error,
    Skipped,
}

impl CheckStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            CheckStatus::Pass => "pass",
            CheckStatus::Warning => "warning",
            CheckStatus::Error => "error",
            CheckStatus::Skipped => "skipped",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Check {
    pub name: String,
    pub status: CheckStatus,
    pub message: String,
    /// Concrete remediation for the user, when available.
    pub suggestion: Option<String>,
}

/// Aggregated diagnostics for a system or a single device.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Diagnostics {
    pub backend: BackendKind,
    pub checks: Vec<Check>,
    pub probed_at: DateTime<Utc>,
}

impl Diagnostics {
    pub fn error_count(&self) -> usize {
        self.checks
            .iter()
            .filter(|c| c.status == CheckStatus::Error)
            .count()
    }

    pub fn has_blockers(&self) -> bool {
        self.error_count() > 0
    }

    pub fn all_pass(&self) -> bool {
        !self.checks.is_empty() && !self.has_blockers()
    }

    /// Lines suitable for CLI output.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = vec![format!(
            "Backend: {} ({})",
            self.backend.as_str(),
            self.probed_at.to_rfc3339()
        )];
        for check in &self.checks {
            lines.push(format!(
                "  [{}] {}{}",
                check.status.as_str().to_uppercase(),
                check.name,
                check
                    .suggestion
                    .as_ref()
                    .map(|s| format!(" -> {}", s))
                    .unwrap_or_default()
            ));
        }
        lines
    }
}

impl Default for Diagnostics {
    fn default() -> Self {
        Self {
            backend: BackendKind::None,
            checks: Vec::new(),
            probed_at: Utc::now(),
        }
    }
}
