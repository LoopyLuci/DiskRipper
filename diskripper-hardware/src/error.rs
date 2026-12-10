//! Hardware errors with actionable remediation.
//!
//! Optical drives fail in predictable ways (permissions, tray, disc
//! surface, unsupported command). Every variant carries a `hint` that is
//! safe to show to an end user and specific enough to be useful.

use std::io;

use crate::types::Sense;

/// A failure while probing, reading, or controlling hardware.
#[derive(Debug, thiserror::Error)]
pub enum HardwareError {
    #[error("no hardware backend is available on this platform")]
    NoBackend,

    #[error("device '{path}' does not exist")]
    DeviceNotFound { path: String },

    #[error("device '{path}' is not a block/optical device: {detail}")]
    NotABlockDevice { path: String, detail: String },

    #[error("permission denied accessing '{path}': {detail}")]
    PermissionDenied {
        path: String,
        detail: String,
        hint: String,
    },

    #[error("I/O error on '{path}': {detail}")]
    Io {
        path: String,
        detail: String,
        hint: String,
    },

    #[error("SCSI command {operation:?} failed on '{path}': {detail}")]
    Command {
        path: String,
        operation: String,
        detail: String,
        hint: String,
    },

    #[error("operation '{operation}' is not supported by this backend")]
    Unsupported { operation: String },

    #[error("timed out waiting for '{path}' after {seconds}s")]
    Timeout { path: String, seconds: u64 },

    #[error("disc media error: {0}")]
    Sense(Sense),

    #[error(transparent)]
    Other(#[from] io::Error),
}

impl HardwareError {
    /// True when the problem is likely fixed by fixing permissions.
    pub fn is_permission_error(&self) -> bool {
        match self {
            HardwareError::PermissionDenied { .. } => true,
            HardwareError::Io { hint, .. } => hint.contains("permission"),
            _ => false,
        }
    }

    /// A short, user-facing summary suitable for a banner.
    pub fn user_message(&self) -> String {
        match self {
            HardwareError::PermissionDenied { .. } => {
                "Permission denied. Your user may not access the optical drive.".into()
            }
            HardwareError::DeviceNotFound { .. } => "The optical drive is not available.".into(),
            HardwareError::Unsupported { .. } => {
                "This operation is not supported on your platform.".into()
            }
            HardwareError::NoBackend => "No hardware backend is available.".into(),
            HardwareError::Sense(sense) => sense.description(),
            other => other.to_string(),
        }
    }

    /// Remediation for the most common Linux permission problem.
    pub fn linux_permission_hint(path: &str) -> String {
        let _ = path;
        "Add your user to the cdrom group (sudo usermod -aG cdrom \"$USER\"), \
         log out and back in, or run with sudo (not recommended)."
            .to_string()
    }

    /// Platform-appropriate remediation for a permission error.
    fn permission_hint(path: &str) -> String {
        if cfg!(windows) {
            "Check that your account has permission to access the drive (drive security/permissions or an administrator prompt), then retry.".to_string()
        } else if cfg!(target_os = "macos") {
            "Check the drive/disk permissions (Finder Get Info or the disk's privacy settings), then retry.".to_string()
        } else {
            Self::linux_permission_hint(path)
        }
    }

    /// Build a device-scoped error from an `io::Error`, adding the right hint.
    pub fn from_io(path: &str, err: io::Error) -> Self {
        match err.kind() {
            io::ErrorKind::PermissionDenied => HardwareError::PermissionDenied {
                path: path.to_string(),
                detail: err.to_string(),
                hint: Self::permission_hint(path),
            },
            io::ErrorKind::NotFound => HardwareError::DeviceNotFound {
                path: path.to_string(),
            },
            io::ErrorKind::InvalidInput => HardwareError::NotABlockDevice {
                path: path.to_string(),
                detail: err.to_string(),
            },
            _ => {
                let hint = match err.raw_os_error() {
                    Some(5) => Self::permission_hint(path),
                    Some(6) | Some(19) => {
                        "Device is not ready. Close any disc utility and try again; if the tray is open, load a disc.".into()
                    }
                    Some(110) => "The drive did not respond in time. Try refreshing the drive list.".into(),
                    _ => "Try a lower read speed, reseat the disc, or test with another drive."
                        .to_string(),
                };
                HardwareError::Io {
                    path: path.to_string(),
                    detail: err.to_string(),
                    hint,
                }
            }
        }
    }

    /// Build a command failure with a sense-derived hint when available.
    pub fn from_sense(path: &str, operation: &str, sense: &Sense, fallback: &str) -> Self {
        let hint = match (sense.key, sense.asc) {
            (0x05, 0x3A) => "No disc is present or the tray is open. Load a disc and retry.",
            (0x04, 0x3A) => {
                "The disc is blank. Use a pre-recorded disc or a writable disc you have data on."
            }
            (0x06, 0x3C) | (0x06, 0x29) => {
                "The drive reported an unreadable sector. Try a lower read speed, clean the disc, or test another drive."
            }
            (0x02, 0x04) => {
                "The drive mechanism is not ready. Eject and reload the disc, then retry."
            }
            _ => fallback,
        };
        HardwareError::Command {
            path: path.to_string(),
            operation: operation.to_string(),
            detail: sense.description(),
            hint: hint.to_string(),
        }
    }
}
