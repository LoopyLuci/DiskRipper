//! Linux backend using SG_IO (SCSI generic I/O).
//!
//! This is the fully-implemented backend: it probes and reads via
//! `ioctl(SG_IO)` and issues START STOP UNIT / SET SPEED for control.
//! The SG_IO layout and command usage mirror the proven paths in
//! `diskripper_core::filesystem::linux_sg`.

use std::fs::File;
use std::io;
use std::os::unix::io::AsRawFd;
use std::path::Path;

use crate::backend::{Backend, io_error};
use crate::commands;
use crate::error::HardwareError;
use crate::types::{BackendKind, Capacity, DeviceInfo, Sense, StartStop, Toc};

#[cfg(target_os = "linux")]
mod imp {
    use super::*;

    const SG_IO: libc::c_ulong = 0x2285;
    const SG_DXFER_NONE: libc::c_int = -1;
    const SG_DXFER_FROM_DEV: libc::c_int = -3;
    const SG_IO_TIMEOUT_SECS: u32 = 30;

    /// `struct sg_io_hdr` from `linux/scsi/sg.h`. The layout is ABI-fixed;
    /// any change here breaks SG_IO on the host, so it is kept minimal and
    /// explicitly documented.
    #[repr(C)]
    struct SgIoHdr {
        interface_id: libc::c_int, // 'S'
        dxfer_direction: libc::c_int,
        cmd_len: u8,
        mx_sb_len: u8,
        iovec_count: u16,
        dxfer_len: u32,
        dxferp: *mut u8,
        cmdp: *mut u8,
        sbp: *mut u8,
        timeout: u32,
        flags: u32,
        pack_id: libc::c_int,
        usr_ptr: *mut u8,
        status: u8,
        masked_status: u8,
        msg_status: u8,
        sblen_wr: u8,
        host_status: u16,
        driver_status: u16,
        resid: libc::c_int,
        duration: u32,
        info: u32,
    }

    impl SgIoHdr {
        fn new(cmd: &[u8], data: &mut [u8], direction: libc::c_int, sense: &mut [u8; 32]) -> Self {
            Self {
                interface_id: b'S' as libc::c_int,
                dxfer_direction: direction,
                cmd_len: cmd.len() as u8,
                mx_sb_len: sense.len() as u8,
                iovec_count: 0,
                dxfer_len: data.len() as u32,
                dxferp: data.as_mut_ptr(),
                cmdp: cmd.as_ptr() as *mut u8,
                sbp: sense.as_mut_ptr(),
                timeout: SG_IO_TIMEOUT_SECS * 1000,
                flags: 0,
                pack_id: 0,
                usr_ptr: std::ptr::null_mut(),
                status: 0,
                masked_status: 0,
                msg_status: 0,
                sblen_wr: 0,
                host_status: 0,
                driver_status: 0,
                resid: 0,
                duration: 0,
                info: 0,
            }
        }
    }

    /// Send one SCSI command. Returns the OS error on failure; the caller
    /// can re-run REQUEST SENSE to get the driver's explanation.
    fn send(fd: i32, cmd: &[u8], data: &mut [u8], direction: libc::c_int) -> io::Result<()> {
        let mut sense = [0u8; 32];
        let mut hdr = SgIoHdr::new(cmd, data, direction, &mut sense);
        let rc = unsafe { libc::ioctl(fd, SG_IO, &mut hdr as *mut SgIoHdr) };
        if rc < 0 {
            return Err(io::Error::last_os_error());
        }
        if hdr.status != 0 || hdr.host_status != 0 || hdr.driver_status != 0 {
            return Err(io::Error::other(format!(
                "SCSI status={} host={} driver={} sense={:02x?}",
                hdr.status, hdr.host_status, hdr.driver_status, sense
            )));
        }
        Ok(())
    }

    fn sense_of(fd: i32) -> Option<Sense> {
        let mut buf = [0u8; 18];
        if send(
            fd,
            &commands::request_sense_cdb(),
            &mut buf,
            SG_DXFER_FROM_DEV,
        )
        .is_ok()
        {
            Some(commands::parse_sense(&buf))
        } else {
            None
        }
    }

    fn command_error(path: &Path, op: &str, fd: i32, err: io::Error) -> HardwareError {
        if let Some(sense) = sense_of(fd) {
            return HardwareError::from_sense(
                &path.display().to_string(),
                op,
                &sense,
                &err.to_string(),
            );
        }
        io_error(path, op, err)
    }

    /// Send a command, converting failures into context-rich errors that
    /// include REQUEST SENSE data when the device reports it.
    fn run(
        path: &Path,
        op: &str,
        fd: i32,
        cmd: &[u8],
        data: &mut [u8],
        direction: libc::c_int,
    ) -> Result<(), HardwareError> {
        match send(fd, cmd, data, direction) {
            Ok(()) => Ok(()),
            Err(err) => Err(command_error(path, op, fd, err)),
        }
    }

    pub fn open_read(path: &Path) -> io::Result<File> {
        File::open(path)
    }

    pub fn open_read_write(path: &Path) -> io::Result<File> {
        // Open read-write when possible; fall back to read-only for devices
        // that allow reads but not writes (control ops will then report a
        // clear error instead of silently succeeding).
        match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
        {
            Ok(rw) => Ok(rw),
            Err(_) => File::open(path),
        }
    }

    pub fn read_capacity_impl(path: &Path) -> Result<Capacity, HardwareError> {
        let file = open_read(path)?;
        let fd = file.as_raw_fd();

        let mut buf = [0u8; 8];
        let cdb10 = commands::read_capacity_10_cdb();
        match run(
            path,
            "read capacity",
            fd,
            &cdb10,
            &mut buf,
            SG_DXFER_FROM_DEV,
        ) {
            Ok(()) => commands::parse_read_capacity_10(&buf),
            Err(_) => {
                // Some drives only implement READ CAPACITY(16).
                let cdb16 = commands::read_capacity_16_cdb();
                let mut buf16 = [0u8; 16];
                run(
                    path,
                    "read capacity(16)",
                    fd,
                    &cdb16,
                    &mut buf16,
                    SG_DXFER_FROM_DEV,
                )?;
                commands::parse_read_capacity_16(&buf16)
            }
        }
    }

    pub fn read_toc_impl(path: &Path) -> Result<Toc, HardwareError> {
        let file = open_read(path)?;
        let fd = file.as_raw_fd();

        // 4-byte header + up to 100 descriptors.
        let alloc_len: u16 = 4 + 100 * 8;
        let cdb = commands::read_toc_cdb(alloc_len, 1, 0);
        let mut buf = vec![0u8; alloc_len as usize];
        run(path, "read toc", fd, &cdb, &mut buf, SG_DXFER_FROM_DEV)?;
        commands::parse_toc(&buf)
    }

    pub fn read_sectors_impl(
        path: &Path,
        lba: u64,
        count: u32,
        sector_size: u32,
        raw: bool,
    ) -> Result<Vec<u8>, HardwareError> {
        const CHUNK: u32 = 512;

        let mut out = Vec::new();
        let mut done = 0u32;
        while done < count {
            let n = (count - done).min(CHUNK);
            let file = open_read(path)?;
            let fd = file.as_raw_fd();
            let mut buf = vec![0u8; n as usize * sector_size as usize];

            match (sector_size, raw) {
                (2048, _) => {
                    let cdb = commands::read_10_cdb(lba as u32 + done, n);
                    run(path, "read sectors", fd, &cdb, &mut buf, SG_DXFER_FROM_DEV)?;
                }
                (2352, true) => {
                    let mut cdb = commands::read_cd_cdb(lba as u32 + done, n as u16, true);
                    // READ CD takes a 16-bit transfer length; chunk at 1024.
                    if n > 1024 {
                        return Err(HardwareError::Unsupported {
                            operation: "read sectors (chunk exceeded for READ CD)".into(),
                        });
                    }
                    cdb[6] = ((n as u16 >> 8) & 0xFF) as u8;
                    cdb[7] = (n as u16 & 0xFF) as u8;
                    run(path, "read sectors", fd, &cdb, &mut buf, SG_DXFER_FROM_DEV)?;
                }
                (2352, false) => {
                    // Raw 2352 read in mode 1 is not meaningful; use 0x28
                    // which returns 2048 user bytes, so reject to avoid
                    // silently returning the wrong size.
                    return Err(HardwareError::Unsupported {
                        operation: "2352-byte reads in non-raw mode".into(),
                    });
                }
                _ => {
                    return Err(HardwareError::Unsupported {
                        operation: format!("read {sector_size}-byte sectors"),
                    });
                }
            }
            out.extend_from_slice(&buf);
            done += n;
        }
        Ok(out)
    }

    pub fn set_speed_impl(path: &Path, speed_x: u16) -> Result<(), HardwareError> {
        let file = open_read_write(path)?;
        let fd = file.as_raw_fd();
        let cdb = commands::set_speed_cdb(speed_x);
        let mut buf: [u8; 0] = [];
        run(path, "set speed", fd, &cdb, &mut buf, SG_DXFER_NONE)
    }

    pub fn start_stop_impl(path: &Path, action: StartStop) -> Result<(), HardwareError> {
        let file = open_read_write(path)?;
        let fd = file.as_raw_fd();
        let cdb = commands::start_stop_unit_cdb(action);
        let mut buf: [u8; 0] = [];
        run(path, "start/stop unit", fd, &cdb, &mut buf, SG_DXFER_NONE)
    }

    pub fn request_sense_impl(path: &Path) -> io::Result<Option<Sense>> {
        let file = open_read(path)?;
        let fd = file.as_raw_fd();
        let mut buf = [0u8; 18];
        match send(
            fd,
            &commands::request_sense_cdb(),
            &mut buf,
            SG_DXFER_FROM_DEV,
        ) {
            Ok(()) => Ok(Some(commands::parse_sense(&buf))),
            Err(_) => Ok(None),
        }
    }

    pub fn test_unit_ready_impl(path: &Path) -> io::Result<bool> {
        let file = open_read(path)?;
        let fd = file.as_raw_fd();
        let cdb = commands::test_unit_ready_cdb();
        let mut buf: [u8; 0] = [];
        match send(fd, &cdb, &mut buf, SG_DXFER_NONE) {
            Ok(()) => Ok(true),
            // No media/tray open is a normal "not ready", not an I/O error.
            Err(_) => Ok(false),
        }
    }

    pub fn is_available() -> bool {
        std::path::Path::new("/dev/sg0").exists() || std::path::Path::new("/dev/sr0").exists()
    }

    pub fn enumerate() -> io::Result<Vec<DeviceInfo>> {
        let mut devices = Vec::new();
        let mut names: Vec<String> = Vec::new();
        if let Ok(entries) = std::fs::read_dir("/dev") {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if name.starts_with("sr") {
                    names.push(name);
                }
            }
        }
        names.sort();

        for name in names {
            let path = std::path::PathBuf::from(format!("/dev/{}", name));
            if !path.is_file() {
                continue;
            }
            let media_present = test_unit_ready_impl(&path).unwrap_or(false);
            // Still report the drive so the GUI can show "no media".

            let sys = format!("/sys/class/block/{}/device", name);
            let read = |file: &str| std::fs::read_to_string(format!("{}/{}", sys, file)).ok();
            let vendor = read("vendor").map(|s| s.trim().to_string());
            let product = read("product").map(|s| s.trim().to_string());
            let firmware = read("rev").map(|s| s.trim().to_string());
            let serial = read("serial").map(|s| s.trim().to_string());
            let removable = std::fs::read_to_string(format!("/sys/class/block/{}/removable", name))
                .map(|s| s.trim() == "1")
                .unwrap_or(false);

            let model = [vendor, product, firmware.clone()]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" ");
            let model = if model.trim().is_empty() {
                name.clone()
            } else {
                model
            };

            devices.push(DeviceInfo {
                path,
                model: Some(model),
                firmware,
                serial,
                removable,
                media_present,
            });
        }
        Ok(devices)
    }
}

#[cfg(target_os = "linux")]
pub use imp::*;

/// Linux backend. Requires the device node to be accessible; reads use
/// read-only descriptors and control commands attempt read-write.
pub struct LinuxBackend;

impl Backend for LinuxBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::LinuxSgIo
    }

    fn name(&self) -> &'static str {
        "Linux SG_IO"
    }

    fn enumerate(&self) -> Result<Vec<DeviceInfo>, HardwareError> {
        imp::enumerate().map_err(|e| io_error(Path::new("/dev"), "enumerate", e))
    }

    fn test_unit_ready(&self, path: &Path) -> Result<bool, HardwareError> {
        imp::test_unit_ready_impl(path).map_err(|e| io_error(path, "test unit ready", e))
    }

    fn read_capacity(&self, path: &Path) -> Result<Capacity, HardwareError> {
        imp::read_capacity_impl(path)
    }

    fn read_toc(&self, path: &Path) -> Result<Toc, HardwareError> {
        imp::read_toc_impl(path)
    }

    fn read_sectors(
        &self,
        path: &Path,
        lba: u64,
        count: u32,
        sector_size: u32,
        raw: bool,
    ) -> Result<Vec<u8>, HardwareError> {
        imp::read_sectors_impl(path, lba, count, sector_size, raw)
    }

    fn set_speed(&self, path: &Path, speed_x: u16) -> Result<(), HardwareError> {
        imp::set_speed_impl(path, speed_x)
    }

    fn start_stop(&self, path: &Path, action: StartStop) -> Result<(), HardwareError> {
        imp::start_stop_impl(path, action)
    }

    fn request_sense(&self, path: &Path) -> Result<Option<Sense>, HardwareError> {
        imp::request_sense_impl(path).map_err(|e| io_error(path, "request sense", e))
    }

    fn supports_control(&self) -> bool {
        true
    }
}

/// Convenience for startup checks.
pub fn is_available() -> bool {
    imp::is_available()
}

/// Read up to `n` bytes from a file, seeking first. Used by the portable
/// macOS/Windows fallbacks that do not have SG_IO.
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub fn read_file_range(path: &Path, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path)?;
    f.seek(SeekFrom::Start(offset))?;
    f.read(buf)
}

/// Best-effort write of a small buffer, used by portable eject/load paths.
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub fn open_rw(path: &Path) -> io::Result<File> {
    use std::fs::OpenOptions;
    OpenOptions::new().read(true).write(true).open(path)
}

/// Write through a pre-opened handle (for portable raw writes).
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub fn write_all(file: &mut File, buf: &[u8]) -> io::Result<()> {
    file.write_all(buf)
}
