//! The backend trait: everything the universal facade needs from a platform.
//!
//! Backends are deliberately small and side-effect scoped. They translate
//! OS-specific details (SG_IO ioctls, IOKit, Win32 IOCTLs) into the neutral
//! operations here, and return `io::Error` values that the facade turns
//! into [`crate::error::HardwareError`] with platform-specific hints.

use std::io;
use std::path::Path;

use crate::error::HardwareError;
use crate::types::{BackendKind, Capabilities, Capacity, DeviceInfo, Sense, StartStop, Toc};

/// A platform transport that can enumerate and control optical devices.
pub trait Backend: Send + Sync {
    /// Transport identifier, e.g. `BackendKind::LinuxSgIo`.
    fn kind(&self) -> BackendKind;

    /// Human-readable backend name for diagnostics and the GUI.
    fn name(&self) -> &'static str;

    /// Enumerate candidate optical devices. Returns an empty list when the
    /// platform has none; it must not fail just because no media is present.
    fn enumerate(&self) -> Result<Vec<DeviceInfo>, HardwareError>;

    /// TEST UNIT READY. `Ok(false)` means "device present, not ready"
    /// (e.g. no media or tray open) rather than an I/O failure.
    fn test_unit_ready(&self, path: &Path) -> Result<bool, HardwareError>;

    /// READ CAPACITY(10), falling back to (16) for large devices.
    fn read_capacity(&self, path: &Path) -> Result<Capacity, HardwareError>;

    /// READ TOC(01h), returning tracks in ascending order.
    fn read_toc(&self, path: &Path) -> Result<Toc, HardwareError>;

    /// Read `count` sectors of `sector_size` starting at `lba`.
    /// `raw` selects 2352-byte raw mode; false selects 2048-byte user data.
    fn read_sectors(
        &self,
        path: &Path,
        lba: u64,
        count: u32,
        sector_size: u32,
        raw: bool,
    ) -> Result<Vec<u8>, HardwareError>;

    /// SET SPEED in 1x units (1-48 for CD; DVD/BD use their own tables,
    /// which the caller handles by passing a sensible value).
    fn set_speed(&self, path: &Path, speed_x: u16) -> Result<(), HardwareError>;

    /// START STOP UNIT (load/eject/start/stop).
    fn start_stop(&self, path: &Path, action: StartStop) -> Result<(), HardwareError>;

    /// REQUEST SENSE, returning `Ok(None)` when the device does not report
    /// a sense (e.g. a successful read leaves nothing meaningful).
    fn request_sense(&self, path: &Path) -> Result<Option<Sense>, HardwareError>;

    /// Whether the transport can issue control commands at all. When false,
    /// set_speed/eject/load are reported as unsupported.
    fn supports_control(&self) -> bool {
        true
    }

    /// Per-operation control support. Defaults to `supports_control`; the
    /// macOS/Windows fallbacks use these to be precise about what they can
    /// do without OS-specific libraries.
    fn supports_set_speed(&self) -> bool {
        self.supports_control()
    }

    fn supports_eject(&self) -> bool {
        self.supports_control()
    }

    fn supports_load(&self) -> bool {
        self.supports_control()
    }

    /// Probe read capabilities without changing device state. Control
    /// capabilities come from `supports_control`.
    fn capabilities(&self, path: &Path) -> Capabilities {
        Capabilities {
            test_unit_ready: self.test_unit_ready(path).unwrap_or(false),
            read_capacity: self.read_capacity(path).is_ok(),
            read_toc: self.read_toc(path).is_ok(),
            read_raw_sectors: self
                .read_sectors(path, 0, 1, 2048, false)
                .map(|b| !b.is_empty())
                .unwrap_or(false),
            read_cdda: self
                .read_sectors(path, 0, 1, 2352, true)
                .map(|b| !b.is_empty())
                .unwrap_or(false),
            request_sense: self.request_sense(path).is_ok(),
            set_speed: self.supports_set_speed(),
            eject: self.supports_eject(),
            load: self.supports_load(),
        }
    }
}

/// Build a path-scoped error from an `io::Error`, choosing a useful hint.
pub fn io_error(path: &Path, op: &str, err: io::Error) -> HardwareError {
    let path = path.display().to_string();
    match err.kind() {
        io::ErrorKind::PermissionDenied => {
            let hint = HardwareError::linux_permission_hint(&path);
            HardwareError::PermissionDenied {
                path,
                detail: err.to_string(),
                hint,
            }
        }
        io::ErrorKind::NotFound => HardwareError::DeviceNotFound { path },
        io::ErrorKind::InvalidInput => HardwareError::NotABlockDevice {
            path,
            detail: err.to_string(),
        },
        _ => {
            let hint = match err.raw_os_error() {
                Some(5) => HardwareError::linux_permission_hint(&path),
                Some(6) | Some(19) => "Device is not ready. Load a disc and try again.".into(),
                Some(110) => "The drive did not respond in time. Refresh the drive list.".into(),
                _ => "Try a lower read speed, reseat the disc, or test another drive.".to_string(),
            };
            HardwareError::Command {
                path,
                operation: op.to_string(),
                detail: err.to_string(),
                hint,
            }
        }
    }
}

/// Wrap a successful/failed SCSI command in context.
pub fn command_error(path: &Path, operation: &str, err: io::Error) -> HardwareError {
    io_error(path, operation, err)
}
