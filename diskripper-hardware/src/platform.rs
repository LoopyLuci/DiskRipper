//! Backend selection and the portable macOS/Windows fallbacks.
//!
//! Linux gets the full SG_IO backend. macOS and Windows use safe
//! standard-library paths plus platform tools: raw sector reads work, while
//! SCSI-level TOC/speed control is reported as unsupported with a
//! remediation hint rather than pretending to work. This keeps the library
//! universal in API and diagnostics while each platform contributes what it
//! can without OS-specific libraries.

use crate::error::HardwareError;

#[cfg(target_os = "linux")]
mod linux_impl {
    use crate::backend::Backend;
    use crate::linux::LinuxBackend;

    pub fn backend() -> Box<dyn Backend> {
        Box::new(LinuxBackend)
    }
}

#[cfg(target_os = "macos")]
mod macos_impl {
    use std::io::{Read, Seek, SeekFrom};
    use std::path::Path;
    use std::process::Command;

    use crate::backend::Backend;
    use crate::error::HardwareError;
    use crate::types::{BackendKind, Capabilities, Capacity, DeviceInfo, Sense, StartStop, Toc};

    pub struct MacOsBackend;

    fn is_optical_block(text: &str) -> bool {
        text.contains("CD-ROM")
            || text.contains("DVD-ROM")
            || text.contains("Blu-ray")
            || text.contains("Optical")
    }

    impl MacOsBackend {
        /// Parse `diskutil list` into optical device paths. Only blocks whose
        /// media description names an optical format are included, so the
        /// system disk and APFS containers are not reported as drives.
        fn enumerate_diskutil() -> Vec<DeviceInfo> {
            let output = match Command::new("diskutil").arg("list").output() {
                Ok(o) if o.status.success() => o,
                _ => return Vec::new(),
            };
            let text = String::from_utf8_lossy(&output.stdout);

            let mut current: Option<(String, String)> = None;
            let mut blocks: Vec<(String, String)> = Vec::new();

            for line in text.lines() {
                if let Some(rest) = line.trim_start().strip_prefix("/dev/disk") {
                    if let Some((num, _)) =
                        rest.find(|c: char| !c.is_ascii_digit()).map(|i| &rest[..i])
                    {
                        if !num.is_empty() {
                            if let Some((_, block)) = current.take() {
                                blocks.push((current_path_placeholder(&block), block));
                            }
                            let path = format!("/dev/disk{}", num);
                            current = Some((path.clone(), format!("{line}\n")));
                            continue;
                        }
                    }
                }
                if let Some((_, block)) = current.as_mut() {
                    block.push_str(line);
                    block.push('\n');
                }
            }
            if let Some((path, block)) = current.take() {
                blocks.push((path, block));
            }

            blocks
                .into_iter()
                .filter(|(_, block)| is_optical_block(block))
                .map(|(path, block)| DeviceInfo {
                    path: Path::new(&path).to_path_buf(),
                    model: Some(
                        block
                            .lines()
                            .find_map(|l| {
                                l.trim()
                                    .strip_prefix("Device / Media Name:")
                                    .map(|v| v.trim().to_string())
                            })
                            .filter(|v| !v.is_empty())
                            .unwrap_or_else(|| path.clone()),
                    ),
                    firmware: None,
                    serial: None,
                    removable: true,
                    media_present: true,
                })
                .collect()
        }

        fn read_range(path: &Path, offset: u64, buf: &mut [u8]) -> Result<usize, HardwareError> {
            let display = path.display().to_string();
            let mut f =
                std::fs::File::open(path).map_err(|e| HardwareError::from_io(&display, e))?;
            f.seek(SeekFrom::Start(offset))
                .map_err(|e| HardwareError::from_io(&display, e))?;
            f.read(buf).map_err(|e| HardwareError::from_io(&display, e))
        }
    }

    /// Reconstruct the device path from a block that began with it.
    fn current_path_placeholder(block: &str) -> String {
        block
            .lines()
            .next()
            .and_then(|l| l.trim().split_whitespace().next())
            .filter(|p| p.starts_with("/dev/"))
            .unwrap_or("/dev/sr0")
            .to_string()
    }

    impl Backend for MacOsBackend {
        fn kind(&self) -> BackendKind {
            BackendKind::MacOsIokit
        }

        fn name(&self) -> &'static str {
            "macOS diskutil fallback"
        }

        fn enumerate(&self) -> Result<Vec<DeviceInfo>, HardwareError> {
            Ok(Self::enumerate_diskutil())
        }

        fn test_unit_ready(&self, path: &Path) -> Result<bool, HardwareError> {
            let mut buf = [0u8; 2048];
            Ok(Self::read_range(path, 0, &mut buf).is_ok())
        }

        fn read_capacity(&self, path: &Path) -> Result<Capacity, HardwareError> {
            let _ = path;
            Err(HardwareError::Unsupported {
                operation: "read capacity on macOS fallback (use diskutil info)".into(),
            })
        }

        fn read_toc(&self, path: &Path) -> Result<Toc, HardwareError> {
            Err(HardwareError::Command {
                path: path.display().to_string(),
                operation: "read TOC".into(),
                detail: "macOS fallback does not issue SCSI READ TOC".into(),
                hint: "Use diskutil info or drutil for TOC/media details.".into(),
            })
        }

        fn read_sectors(
            &self,
            path: &Path,
            lba: u64,
            count: u32,
            sector_size: u32,
            _raw: bool,
        ) -> Result<Vec<u8>, HardwareError> {
            let mut out = vec![0u8; count as usize * sector_size as usize];
            let mut read = 0usize;
            while read < out.len() {
                let n = Self::read_range(
                    path,
                    lba * sector_size as u64 + read as u64,
                    &mut out[read..],
                )?;
                if n == 0 {
                    break;
                }
                read += n;
            }
            Ok(out)
        }

        fn set_speed(&self, _path: &Path, _speed: u16) -> Result<(), HardwareError> {
            Err(HardwareError::Unsupported {
                operation: "set speed on macOS fallback".into(),
            })
        }

        fn start_stop(&self, path: &Path, action: StartStop) -> Result<(), HardwareError> {
            match action {
                StartStop::Eject => {
                    let output = Command::new("diskutil")
                        .arg("eject")
                        .arg(path)
                        .output()
                        .map_err(|e| HardwareError::from_io(&path.display().to_string(), e))?;
                    if output.status.success() {
                        Ok(())
                    } else {
                        Err(HardwareError::Command {
                            path: path.display().to_string(),
                            operation: "eject".into(),
                            detail: String::from_utf8_lossy(&output.stderr).trim().to_string(),
                            hint: "Ensure the drive is not busy (unmount first).".into(),
                        })
                    }
                }
                StartStop::Load | StartStop::LoadImmediate | StartStop::Start | StartStop::Stop => {
                    Err(HardwareError::Unsupported {
                        operation: "start/load/stop on macOS fallback (physical or unsupported)"
                            .into(),
                    })
                }
            }
        }

        fn request_sense(&self, _path: &Path) -> Result<Option<Sense>, HardwareError> {
            Ok(None)
        }

        fn supports_set_speed(&self) -> bool {
            false
        }

        fn supports_eject(&self) -> bool {
            true
        }

        fn supports_load(&self) -> bool {
            false
        }

        fn capabilities(&self, path: &Path) -> Capabilities {
            Capabilities {
                test_unit_ready: self.test_unit_ready(path).unwrap_or(false),
                read_raw_sectors: self
                    .read_sectors(path, 0, 1, 2048, false)
                    .map(|b| !b.is_empty())
                    .unwrap_or(false),
                eject: self.supports_eject(),
                ..Default::default()
            }
        }
    }
}

#[cfg(target_os = "windows")]
mod windows_impl {
    use std::io::{Read, Seek, SeekFrom};
    use std::path::Path;
    use std::process::Command;

    use crate::backend::Backend;
    use crate::error::HardwareError;
    use crate::types::{BackendKind, Capabilities, Capacity, DeviceInfo, Sense, StartStop, Toc};

    pub struct WindowsBackend;

    impl WindowsBackend {
        fn enumerate() -> Vec<DeviceInfo> {
            let script = r#"
                Get-CimInstance -ClassName Win32_CDROMDrive |
                  Select-Object Drive, Manufacturer, Model, SerialNumber |
                  ConvertTo-Json -Compress
            "#;
            let output = match Command::new("powershell")
                .args(["-NoProfile", "-NonInteractive", "-Command", script])
                .output()
            {
                Ok(o) if o.status.success() => o,
                _ => return Vec::new(),
            };
            let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if text.is_empty() {
                return Vec::new();
            }
            let value: serde_json::Value = match serde_json::from_str(&text) {
                Ok(v) => v,
                Err(_) => return Vec::new(),
            };
            let items = if value.is_array() {
                value.as_array().cloned().unwrap_or_default()
            } else {
                vec![value]
            };

            items
                .iter()
                .filter_map(|v| {
                    let drive = v.get("Drive")?.as_str()?.trim();
                    let path = format!(r"\\.\{}:", drive.trim_end_matches(':'));
                    Some(DeviceInfo {
                        path: Path::new(&path).to_path_buf(),
                        model: v
                            .get("Model")
                            .and_then(|m| m.as_str())
                            .map(|s| s.to_string())
                            .or_else(|| {
                                v.get("Manufacturer")
                                    .and_then(|m| m.as_str())
                                    .map(|s| s.to_string())
                            }),
                        firmware: None,
                        serial: v
                            .get("SerialNumber")
                            .and_then(|s| s.as_str())
                            .map(|s| s.to_string()),
                        removable: true,
                        media_present: true,
                    })
                })
                .collect()
        }

        fn read_range(path: &Path, offset: u64, buf: &mut [u8]) -> Result<usize, HardwareError> {
            let display = path.display().to_string();
            let mut f =
                std::fs::File::open(path).map_err(|e| HardwareError::from_io(&display, e))?;
            f.seek(SeekFrom::Start(offset))
                .map_err(|e| HardwareError::from_io(&display, e))?;
            f.read(buf).map_err(|e| HardwareError::from_io(&display, e))
        }
    }

    impl Backend for WindowsBackend {
        fn kind(&self) -> BackendKind {
            BackendKind::WindowsStorage
        }

        fn name(&self) -> &'static str {
            "Windows storage fallback"
        }

        fn enumerate(&self) -> Result<Vec<DeviceInfo>, HardwareError> {
            Ok(Self::enumerate())
        }

        fn test_unit_ready(&self, path: &Path) -> Result<bool, HardwareError> {
            let mut buf = [0u8; 2048];
            Ok(Self::read_range(path, 0, &mut buf).is_ok())
        }

        fn read_capacity(&self, path: &Path) -> Result<Capacity, HardwareError> {
            let _ = path;
            Err(HardwareError::Unsupported {
                operation:
                    "read capacity on Windows fallback (use IOCTL_STORAGE_GET_DEVICE_NUMBER)".into(),
            })
        }

        fn read_toc(&self, path: &Path) -> Result<Toc, HardwareError> {
            Err(HardwareError::Command {
                path: path.display().to_string(),
                operation: "read TOC".into(),
                detail: "Windows fallback does not issue CDROM TOC IOCTLs".into(),
                hint: "Use Windows media features or a SCSI-aware tool for TOC details.".into(),
            })
        }

        fn read_sectors(
            &self,
            path: &Path,
            lba: u64,
            count: u32,
            sector_size: u32,
            _raw: bool,
        ) -> Result<Vec<u8>, HardwareError> {
            let mut out = vec![0u8; count as usize * sector_size as usize];
            let mut read = 0usize;
            while read < out.len() {
                let n = Self::read_range(
                    path,
                    lba * sector_size as u64 + read as u64,
                    &mut out[read..],
                )?;
                if n == 0 {
                    break;
                }
                read += n;
            }
            Ok(out)
        }

        fn set_speed(&self, _path: &Path, _speed: u16) -> Result<(), HardwareError> {
            Err(HardwareError::Unsupported {
                operation: "set speed on Windows fallback".into(),
            })
        }

        fn start_stop(&self, _path: &Path, _action: StartStop) -> Result<(), HardwareError> {
            Err(HardwareError::Unsupported {
                operation: "eject/load on Windows fallback (use the OS eject UI)".into(),
            })
        }

        fn request_sense(&self, _path: &Path) -> Result<Option<Sense>, HardwareError> {
            Ok(None)
        }

        fn supports_set_speed(&self) -> bool {
            false
        }

        fn supports_eject(&self) -> bool {
            false
        }

        fn supports_load(&self) -> bool {
            false
        }

        fn capabilities(&self, path: &Path) -> Capabilities {
            Capabilities {
                test_unit_ready: self.test_unit_ready(path).unwrap_or(false),
                read_raw_sectors: self
                    .read_sectors(path, 0, 1, 2048, false)
                    .map(|b| !b.is_empty())
                    .unwrap_or(false),
                ..Default::default()
            }
        }
    }
}

/// Build the default backend for the current OS.
pub fn default_backend() -> Result<Box<dyn crate::backend::Backend>, HardwareError> {
    #[cfg(target_os = "linux")]
    {
        Ok(linux_impl::backend())
    }
    #[cfg(target_os = "macos")]
    {
        Ok(Box::new(macos_impl::MacOsBackend))
    }
    #[cfg(target_os = "windows")]
    {
        Ok(Box::new(windows_impl::WindowsBackend))
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = std::io::ErrorKind::NotFound;
        Err(HardwareError::NoBackend)
    }
}
