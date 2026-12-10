//! Linux raw disc access using SG_IO (SCSI Generic I/O).
//!
//! Provides direct SCSI command pass-through for optical drives:
//! - READ CD (0xBE) for raw sector reads
//! - READ TOC (0x43) for track listing
//! - READ CAPACITY (0x25) for disc size
//! - TEST UNIT READY (0x00) for drive status
//! - START STOP UNIT (0x1B) for load/eject

/// TOC track entry
#[derive(Debug, Clone)]
pub struct TocTrack {
    pub track_number: u8,
    pub control: u8,
    pub start_lba: u32,
}

/// TOC data
#[derive(Debug, Clone)]
pub struct TocData {
    pub first_track: u8,
    pub last_track: u8,
    pub tracks: Vec<TocTrack>,
    /// Lead-out LBA (track 0xAA), if the drive reported one.
    pub lead_out_lba: Option<u32>,
}

#[cfg(target_os = "linux")]
pub mod linux {
    use std::fs::File;
    use std::io;
    use std::os::unix::io::AsRawFd;
    use std::path::Path;

    use super::{TocData, TocTrack};

    // SCSI CDB opcodes
    const SCSIOP_READ_CD: u8 = 0xBE;
    const SCSIOP_READ_TOC: u8 = 0x43;
    const SCSIOP_READ_CAPACITY: u8 = 0x25;
    const SCSIOP_TEST_UNIT_READY: u8 = 0x00;
    const SCSIOP_START_STOP_UNIT: u8 = 0x1B;

    // SG_IO transfer directions (linux/scsi_sg.h):
    // SG_DXFER_NONE = -1, SG_DXFER_TO_DEV = -2, SG_DXFER_FROM_DEV = -3
    const SG_DXFER_NONE: i32 = -1;
    const SG_DXFER_DEV_TO_HOST: i32 = -3; // SG_DXFER_FROM_DEV
    pub const SG_DXFER_HOST_TO_DEV: i32 = -2; // SG_DXFER_TO_DEV
    const SG_IO_TIMEOUT: u32 = 30000; // 30 seconds
    const SG_IO_REQUEST: libc::c_ulong = 0x2285; // SG_IO

    /// SCSI pass-through structure for Linux (struct sg_io_hdr)
    #[repr(C)]
    struct SgIoHdr {
        interface_id: i32, // 'S' for SCSI generic
        dxfer_direction: i32,
        cmd_len: u8,
        mx_sb_len: u8,
        iovec_count: u16,
        dxfer_len: u32,
        dxferp: *mut u8,
        cmdp: *mut u8,
        sbp: *mut u8,
        timeout: u32,
        flags: u32,
        pack_id: i32,
        usr_ptr: *mut u8,
        status: u8,
        masked_status: u8,
        msg_status: u8,
        sb_len_wr: u8,
        host_status: u16,
        driver_status: u16,
        resid: i32,
        duration: u32,
        info: u32,
    }

    impl SgIoHdr {
        fn new(cmd: &[u8], data: &mut [u8], direction: i32, sense: &mut [u8; 32]) -> Self {
            Self {
                interface_id: 'S' as i32,
                dxfer_direction: direction,
                cmd_len: cmd.len() as u8,
                mx_sb_len: sense.len() as u8,
                iovec_count: 0,
                dxfer_len: data.len() as u32,
                dxferp: data.as_mut_ptr(),
                cmdp: cmd.as_ptr() as *mut u8,
                sbp: sense.as_mut_ptr(),
                timeout: SG_IO_TIMEOUT,
                flags: 0,
                pack_id: 0,
                usr_ptr: std::ptr::null_mut(),
                status: 0,
                masked_status: 0,
                msg_status: 0,
                sb_len_wr: 0,
                host_status: 0,
                driver_status: 0,
                resid: 0,
                duration: 0,
                info: 0,
            }
        }
    }

    /// Send a SCSI command via SG_IO
    fn send_scsi_command(fd: i32, cmd: &[u8], data: &mut [u8], direction: i32) -> io::Result<()> {
        // The sense buffer must outlive the ioctl: it lives here, on the
        // caller's stack frame, for the whole call.
        let mut sense_buffer = [0u8; 32];
        let mut hdr = SgIoHdr::new(cmd, data, direction, &mut sense_buffer);

        let result = unsafe { libc::ioctl(fd, SG_IO_REQUEST, &mut hdr as *mut SgIoHdr) };

        if result < 0 {
            return Err(io::Error::last_os_error());
        }

        if hdr.status != 0 {
            return Err(io::Error::other(format!(
                "SCSI command failed: status={} host={} driver={} sense={:02x?}",
                hdr.status, hdr.host_status, hdr.driver_status, sense_buffer
            )));
        }

        Ok(())
    }

    /// Get disc size via READ CAPACITY(10). Returns (last_lba, block_size).
    pub fn get_disc_capacity<P: AsRef<Path>>(device_path: P) -> io::Result<(u32, u32)> {
        let file = File::open(device_path)?;
        let fd = file.as_raw_fd();

        let mut cdb = [0u8; 10];
        cdb[0] = SCSIOP_READ_CAPACITY;

        let mut capacity_buffer = [0u8; 8];
        send_scsi_command(fd, &cdb, &mut capacity_buffer, SG_DXFER_DEV_TO_HOST)?;

        let last_lba = u32::from_be_bytes([
            capacity_buffer[0],
            capacity_buffer[1],
            capacity_buffer[2],
            capacity_buffer[3],
        ]);
        let block_size = u32::from_be_bytes([
            capacity_buffer[4],
            capacity_buffer[5],
            capacity_buffer[6],
            capacity_buffer[7],
        ]);

        Ok((last_lba, block_size))
    }

    /// Read CDDA sectors via READ CD (0xBE), 2352 bytes per sector.
    pub fn read_cdda_sectors<P: AsRef<Path>>(
        device_path: P,
        start_sector: u64,
        num_sectors: u32,
    ) -> io::Result<Vec<u8>> {
        // Chunk the transfer so a single CDB never asks for an absurd
        // amount and the transfer-length field (16-bit) cannot wrap to 0
        // (which some drives interpret as "unlimited").
        const MAX_SECTORS_PER_CMD: u32 = 1024;
        let mut out = Vec::with_capacity(num_sectors as usize * 2352);
        let device_path = device_path.as_ref();
        let mut done: u32 = 0;
        while done < num_sectors {
            let chunk = (num_sectors - done).min(MAX_SECTORS_PER_CMD);
            let mut buf = read_cdda_once(device_path, start_sector + done as u64, chunk)?;
            out.append(&mut buf);
            done += chunk;
        }
        Ok(out)
    }

    fn read_cdda_once<P: AsRef<Path>>(
        device_path: P,
        start_sector: u64,
        num_sectors: u32,
    ) -> io::Result<Vec<u8>> {
        let file = File::open(device_path)?;
        let fd = file.as_raw_fd();

        let lba = start_sector as u32;
        let transfer_length = num_sectors as u16;

        // READ CD (0xBE), 12-byte CDB
        let mut cdb = [0u8; 12];
        cdb[0] = SCSIOP_READ_CD;
        cdb[1] = 0x00; // expected sector type: 000 (any), no error flags
        cdb[2] = ((lba >> 24) & 0xFF) as u8;
        cdb[3] = ((lba >> 16) & 0xFF) as u8;
        cdb[4] = ((lba >> 8) & 0xFF) as u8;
        cdb[5] = (lba & 0xFF) as u8;
        cdb[6] = ((transfer_length >> 8) & 0xFF) as u8;
        cdb[7] = (transfer_length & 0xFF) as u8;
        // Expected sector size bits (byte 8, bits 2-4): 100 = 2352 bytes.
        cdb[8] = 0x10;
        cdb[9] = 0x00; // sub-channel: none
        // bytes 10-11: sub-channel data length = 0

        let mut buffer = vec![0u8; (num_sectors as usize) * 2352];
        send_scsi_command(fd, &cdb, &mut buffer, SG_DXFER_DEV_TO_HOST)?;
        Ok(buffer)
    }

    /// Read TOC via READ TOC (0x43) in LBA format (track format 0x00).
    ///
    /// Each track descriptor is 8 bytes:
    /// [reserved, control/ADR, track number, reserved, LBA (4 bytes BE)].
    /// The final descriptor, when present, is the lead-out (track 0xAA).
    pub fn read_toc<P: AsRef<Path>>(device_path: P) -> io::Result<TocData> {
        let file = File::open(device_path)?;
        let fd = file.as_raw_fd();

        // Allocation length: 4-byte header + up to 100 descriptors.
        let alloc_len: u16 = 4 + 100 * 8;
        let mut cdb = [0u8; 10];
        cdb[0] = SCSIOP_READ_TOC;
        cdb[1] = 0x00; // LBA format
        cdb[2] = 0x00; // starting track: first
        cdb[6] = 0x00; // reserved/control
        cdb[7] = ((alloc_len >> 8) & 0xFF) as u8;
        cdb[8] = (alloc_len & 0xFF) as u8;

        let mut toc_buffer = vec![0u8; alloc_len as usize];
        send_scsi_command(fd, &cdb, &mut toc_buffer, SG_DXFER_DEV_TO_HOST)?;

        parse_toc_buffer(&toc_buffer)
    }

    /// Parse a READ TOC response buffer (also usable for recorded data).
    pub fn parse_toc_buffer(toc_buffer: &[u8]) -> io::Result<TocData> {
        if toc_buffer.len() < 4 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "TOC response too short",
            ));
        }
        // Bytes 0-1: length of the data that follows those two bytes.
        let toc_data_len = u16::from_be_bytes([toc_buffer[0], toc_buffer[1]]) as usize;
        let first_track = toc_buffer[2];
        let last_track = toc_buffer[3];

        let available = toc_data_len.saturating_sub(2);
        let descriptor_count = available / 8;

        let mut tracks = Vec::new();
        let mut lead_out_lba = None;
        for i in 0..descriptor_count {
            let offset = 4 + i * 8;
            if offset + 8 > toc_buffer.len() {
                break;
            }
            let control = toc_buffer[offset + 1];
            let track_number = toc_buffer[offset + 2];
            let lba = u32::from_be_bytes([
                toc_buffer[offset + 4],
                toc_buffer[offset + 5],
                toc_buffer[offset + 6],
                toc_buffer[offset + 7],
            ]);
            if track_number == 0xAA {
                lead_out_lba = Some(lba);
            } else {
                tracks.push(TocTrack {
                    track_number,
                    control,
                    start_lba: lba,
                });
            }
        }

        Ok(TocData {
            first_track,
            last_track,
            tracks,
            lead_out_lba,
        })
    }

    /// Send START STOP UNIT (0x1B). `command` byte 4 encodes
    /// bit0 = start/spin-up, bit1 = load/eject.
    pub fn start_stop_unit<P: AsRef<Path>>(device_path: P, command: u8) -> io::Result<()> {
        let file = File::open(device_path)?;
        let fd = file.as_raw_fd();

        let mut cdb = [0u8; 6];
        cdb[0] = SCSIOP_START_STOP_UNIT;
        cdb[4] = command;

        let mut buffer = [0u8; 0];
        send_scsi_command(fd, &cdb, &mut buffer, SG_DXFER_NONE)
    }

    /// Check if drive is ready via TEST UNIT READY
    pub fn test_unit_ready<P: AsRef<Path>>(device_path: P) -> io::Result<bool> {
        let file = File::open(device_path)?;
        let fd = file.as_raw_fd();

        let mut cdb = [0u8; 6];
        cdb[0] = SCSIOP_TEST_UNIT_READY;

        let mut buffer = [0u8; 0];
        // A failed TEST UNIT READY (e.g. no disc, tray open) means "not
        // ready", not "I/O error": report Ok(false) for ioctl failures.
        match send_scsi_command(fd, &cdb, &mut buffer, SG_DXFER_NONE) {
            Ok(()) => Ok(true),
            Err(_) => Ok(false),
        }
    }
}

#[cfg(target_os = "linux")]
pub use linux::*;

/// Check if SG_IO is available on this system
#[cfg(target_os = "linux")]
pub fn is_sg_io_available() -> bool {
    std::path::Path::new("/dev/sg0").exists() || std::path::Path::new("/dev/sr0").exists()
}

#[cfg(not(target_os = "linux"))]
pub fn is_sg_io_available() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_toc_buffer_tracks_and_leadout() {
        // Header: data length = 2 (first/last) + 3 descriptors * 8 = 26
        let mut buf = vec![0u8; 4 + 3 * 8];
        buf[0] = 0;
        buf[1] = 26;
        buf[2] = 1;
        buf[3] = 2;
        // Track 1 (audio), LBA 150
        buf[5] = 0x10;
        buf[6] = 1;
        buf[8..12].copy_from_slice(&150u32.to_be_bytes());
        // Track 2 (data), LBA 1000
        buf[13] = 0x14;
        buf[14] = 2;
        buf[16..20].copy_from_slice(&1000u32.to_be_bytes());
        // Lead-out, LBA 5000
        buf[21] = 0x10;
        buf[22] = 0xAA;
        buf[24..28].copy_from_slice(&5000u32.to_be_bytes());

        #[cfg(target_os = "linux")]
        {
            let toc = linux::parse_toc_buffer(&buf).unwrap();
            assert_eq!(toc.first_track, 1);
            assert_eq!(toc.last_track, 2);
            assert_eq!(toc.tracks.len(), 2);
            assert_eq!(toc.tracks[0].track_number, 1);
            assert_eq!(toc.tracks[0].control, 0x10);
            assert_eq!(toc.tracks[0].start_lba, 150);
            assert_eq!(toc.tracks[1].start_lba, 1000);
            assert_eq!(toc.lead_out_lba, Some(5000));
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = &buf;
        }
    }
}
