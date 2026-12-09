//! SCSI command descriptor blocks and response parsers.
//!
//! These are pure functions so the command wire format and the response
//! parsing are unit-testable without a device. The Linux backend (and the
//! portable fallbacks) build commands from here.

use crate::error::HardwareError;
use crate::types::{Capacity, Sense, Toc, TocTrack};

/// SCSI operation codes used by DiskRipper's optical paths.
pub mod opcode {
    pub const TEST_UNIT_READY: u8 = 0x00;
    pub const REQUEST_SENSE: u8 = 0x03;
    pub const READ_CAPACITY_10: u8 = 0x25;
    pub const READ_CAPACITY_16: u8 = 0x28;
    pub const READ_TOC: u8 = 0x43;
    pub const START_STOP_UNIT: u8 = 0x1B;
    pub const SET_SPEED: u8 = 0xB1;
    pub const READ_CD: u8 = 0xBE;
    /// SCSI READ(10) — 2048-byte user data.
    pub const READ_10: u8 = 0x28;
    pub const MODE_SENSE_10: u8 = 0x5A;
}

/// CDB for TEST UNIT READY.
pub fn test_unit_ready_cdb() -> [u8; 6] {
    [opcode::TEST_UNIT_READY, 0, 0, 0, 0, 0]
}

/// CDB for READ CAPACITY(10). Returns (last LBA, block size) in the response.
pub fn read_capacity_10_cdb() -> [u8; 10] {
    let mut cdb = [0u8; 10];
    cdb[0] = opcode::READ_CAPACITY_10;
    // Allocation length 8 bytes: last LBA (4) + block size (4), big-endian.
    cdb[7] = 0x00;
    cdb[8] = 0x08;
    cdb
}

/// CDB for READ CAPACITY(16) (needed for Blu-ray and large media).
pub fn read_capacity_16_cdb() -> [u8; 16] {
    let mut cdb = [0u8; 16];
    cdb[0] = opcode::READ_CAPACITY_16;
    // Byte 8: allocation length MSB, byte 9: LSB. 8 bytes is 2048 bytes,
    // more than enough for the 7-byte response.
    cdb[9] = 0x08;
    cdb
}

/// CDB for READ TOC.
///
/// The format selector is byte 2 bits 0-1 (0 = first/last, 1 = TOC,
/// 2 = all content); byte 6 is the starting track; bytes 7-8 are the
/// allocation length. Using format 0 (as some minimal drivers do) returns
/// only the first and last track, which is why this is explicit.
pub fn read_toc_cdb(alloc_len: u16, format: u8, start_track: u8) -> [u8; 10] {
    let mut cdb = [0u8; 10];
    cdb[0] = opcode::READ_TOC;
    cdb[2] = format & 0x03;
    cdb[6] = start_track;
    cdb[7] = ((alloc_len >> 8) & 0xFF) as u8;
    cdb[8] = (alloc_len & 0xFF) as u8;
    cdb
}

/// CDB for SCSI READ(10), 2048-byte user-data sectors.
pub fn read_10_cdb(lba: u32, length: u32) -> [u8; 10] {
    let mut cdb = [0u8; 10];
    cdb[0] = opcode::READ_10;
    cdb[2] = ((lba >> 24) & 0xFF) as u8;
    cdb[3] = ((lba >> 16) & 0xFF) as u8;
    cdb[4] = ((lba >> 8) & 0xFF) as u8;
    cdb[5] = (lba & 0xFF) as u8;
    cdb[7] = ((length >> 8) & 0xFF) as u8;
    cdb[8] = (length & 0xFF) as u8;
    cdb
}

/// CDB for READ CD (0xBE), used for 2352-byte raw sectors (CD-DA and raw
/// mode 2 data). `raw` selects 2352-byte sectors; otherwise mode 1 (2048).
pub fn read_cd_cdb(lba: u32, length: u16, raw: bool) -> [u8; 12] {
    let mut cdb = [0u8; 12];
    cdb[0] = opcode::READ_CD;
    cdb[1] = 0x00; // no error flags, format 0 (mode 1 / default)
    cdb[2] = ((lba >> 24) & 0xFF) as u8;
    cdb[3] = ((lba >> 16) & 0xFF) as u8;
    cdb[4] = ((lba >> 8) & 0xFF) as u8;
    cdb[5] = (lba & 0xFF) as u8;
    cdb[6] = ((length >> 8) & 0xFF) as u8;
    cdb[7] = (length & 0xFF) as u8;
    // Bits 2-4 of byte 8 encode the expected sector size: 100b = 2352.
    cdb[8] = if raw { 0x10 } else { 0x00 };
    cdb[9] = 0x00; // no sub-channel
    cdb
}

/// CDB for START STOP UNIT. `action` maps to the START/STOP/LOAD bits of
/// byte 4, matching the convention used in `drive_control.rs`.
pub fn start_stop_unit_cdb(action: crate::types::StartStop) -> [u8; 6] {
    let mut cdb = [0u8; 6];
    cdb[0] = opcode::START_STOP_UNIT;
    cdb[1] = if action.immediate() { 0x02 } else { 0x00 };
    cdb[4] = action.cdb_byte4();
    cdb
}

/// CDB for SET SPEED (1x encoded in bytes 4-5, big endian).
pub fn set_speed_cdb(speed_x: u16) -> [u8; 10] {
    let mut cdb = [0u8; 10];
    cdb[0] = opcode::SET_SPEED;
    cdb[4] = ((speed_x >> 8) & 0xFF) as u8;
    cdb[5] = (speed_x & 0xFF) as u8;
    cdb
}

/// CDB for REQUEST SENSE, 18 bytes of sense data.
pub fn request_sense_cdb() -> [u8; 6] {
    [opcode::REQUEST_SENSE, 0, 0, 0, 0, 18]
}

/// Parse a READ CAPACITY(10) response (8 bytes).
pub fn parse_read_capacity_10(buf: &[u8]) -> Result<Capacity, HardwareError> {
    if buf.len() < 8 {
        return Err(HardwareError::Unsupported {
            operation: "read_capacity_10: short response".into(),
        });
    }
    Ok(Capacity {
        last_lba: u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]) as u64,
        block_size: u32::from_be_bytes([buf[4], buf[5], buf[6], buf[7]]),
    })
}

/// Parse a READ CAPACITY(16) response (7 bytes: last LBA 8 bytes BE,
/// block size 4 bytes BE).
pub fn parse_read_capacity_16(buf: &[u8]) -> Result<Capacity, HardwareError> {
    if buf.len() < 12 {
        return Err(HardwareError::Unsupported {
            operation: "read_capacity_16: short response".into(),
        });
    }
    let mut last = [0u8; 8];
    last.copy_from_slice(&buf[0..8]);
    Ok(Capacity {
        last_lba: u64::from_be_bytes(last),
        block_size: u32::from_be_bytes([buf[8], buf[9], buf[10], buf[11]]),
    })
}

/// Parse a READ TOC response (header + 8-byte descriptors, or 12-byte
/// descriptors for some content-format tables).
///
/// Descriptor layout used here (format 1, LBA):
/// `[reserved][control/ADR][track number][reserved][LBA 4 bytes BE]`.
pub fn parse_toc(buf: &[u8]) -> Result<Toc, HardwareError> {
    if buf.len() < 4 {
        return Err(HardwareError::Unsupported {
            operation: "read_toc: response shorter than 4 bytes".into(),
        });
    }

    let toc_data_len = u16::from_be_bytes([buf[0], buf[1]]) as usize;
    let first_track = buf[2];
    let last_track = buf[3];

    // The reported length excludes the 4-byte header, but be tolerant of
    // buffers that include it or are larger than the drive advertised.
    let available = toc_data_len
        .saturating_sub(0)
        .min(buf.len().saturating_sub(4));
    let descriptor_count = available / 8;

    let mut tracks = Vec::with_capacity(descriptor_count);
    let mut lead_out_lba = None;

    for i in 0..descriptor_count {
        let off = 4 + i * 8;
        if off + 8 > buf.len() {
            break;
        }
        let control = buf[off + 1];
        let track_number = buf[off + 2];
        let lba = u32::from_be_bytes([buf[off + 4], buf[off + 5], buf[off + 6], buf[off + 7]]);

        if track_number == 0xAA {
            lead_out_lba = Some(lba);
            continue;
        }
        if track_number == 0 {
            continue;
        }
        tracks.push(TocTrack {
            number: track_number,
            control,
            start_lba: lba,
            duration_frames: None,
        });
    }

    tracks.sort_by_key(|t| t.number);

    Ok(Toc {
        first_track: if first_track == 0 {
            tracks.first().map(|t| t.number).unwrap_or(0)
        } else {
            first_track
        },
        last_track: if last_track == 0xFF {
            tracks.last().map(|t| t.number).unwrap_or(0xFF)
        } else {
            last_track
        },
        tracks,
        lead_out_lba,
    })
}

/// Parse a 18-byte REQUEST SENSE response into [`Sense`].
pub fn parse_sense(buf: &[u8]) -> Sense {
    if buf.len() < 8 {
        return Sense::default();
    }
    // Response codes 0x70/0x71/0x72 are the completed sense formats.
    let valid = buf.len() >= 8 && (buf[0] & 0xF0) == 0x70;
    let key = buf[2] & 0x0F;
    let asc = u16::from_be_bytes([buf[7] & 0x0F, buf[8]]);
    let ascq = u16::from_be_bytes([buf[9], buf[10]]);
    let info = u32::from_le_bytes([buf[3], buf[4], buf[5], buf[6]]);
    Sense {
        valid,
        key,
        asc,
        ascq,
        info,
    }
}

/// Convert an MSF address (minutes, seconds, frames) to an absolute LBA.
/// The pre-gap is 150 frames (2 seconds), so MSF 00:02:00 == LBA 0.
pub fn msf_to_lba(minutes: u8, seconds: u8, frames: u8) -> u32 {
    (minutes as u32 * 60 * 75)
        .saturating_add(seconds as u32 * 75)
        .saturating_add(frames as u32)
        .saturating_sub(150)
}

/// Convert an absolute LBA to (minutes, seconds, frames) using MSF 00:02:00.
pub fn lba_to_msf(lba: u32) -> (u8, u8, u8) {
    let lba = lba.saturating_add(150);
    let minutes = (lba / (60 * 75)) as u8;
    let seconds = ((lba % (60 * 75)) / 75) as u8;
    let frames = (lba % 75) as u8;
    (minutes, seconds, frames)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::StartStop;

    #[test]
    fn test_unit_ready_cdb_is_correct() {
        assert_eq!(test_unit_ready_cdb(), [0x00, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn read_capacity_10_cdb_requests_eight_bytes() {
        let cdb = read_capacity_10_cdb();
        assert_eq!(cdb[0], 0x25);
        assert_eq!((cdb[7], cdb[8]), (0x00, 0x08));
    }

    #[test]
    fn read_capacity_16_cdb_uses_sixteen_byte_format() {
        let cdb = read_capacity_16_cdb();
        assert_eq!(cdb[0], 0x28);
        assert_eq!((cdb[8], cdb[9]), (0x00, 0x08));
    }

    #[test]
    fn read_toc_cdb_uses_format_byte_two() {
        let cdb = read_toc_cdb(4 + 100 * 8, 1, 0);
        assert_eq!(cdb[0], 0x43);
        // Format 1 must be in byte 2 bits 0-1, not byte 1.
        assert_eq!(cdb[2] & 0x03, 0x01);
        assert_eq!((cdb[7], cdb[8]), (0x03, 0x24)); // 804 = 0x0324
    }

    #[test]
    fn read_toc_cdb_allocation_length_is_correct() {
        let cdb = read_toc_cdb(804, 1, 0);
        assert_eq!(u16::from_be_bytes([cdb[7], cdb[8]]), 804);
    }

    #[test]
    fn read_10_cdb_encodes_lba_and_length_be() {
        let cdb = read_10_cdb(0x01020304, 10);
        assert_eq!(cdb[0], 0x28);
        assert_eq!(&cdb[2..6], &0x01020304u32.to_be_bytes());
        assert_eq!(&cdb[7..9], &0x000Au16.to_be_bytes());
    }

    #[test]
    fn read_cd_cdb_sets_raw_sector_size_bit() {
        let raw = read_cd_cdb(150, 4, true);
        assert_eq!(raw[0], 0xBE);
        assert_eq!(&raw[2..6], &150u32.to_be_bytes());
        assert_eq!(&raw[6..8], &4u16.to_be_bytes());
        // Bits 2-4 of byte 8 select the sector size; 100b == 2352.
        assert_eq!((raw[8] >> 2) & 0x07, 0b100, "2352-byte mode flag");

        let mode1 = read_cd_cdb(150, 4, false);
        assert_eq!((mode1[8] >> 2) & 0x07, 0b000, "mode 1 sector size");
    }

    #[test]
    fn start_stop_unit_cdb_maps_actions() {
        assert_eq!(start_stop_unit_cdb(StartStop::Eject)[4], 0x02);
        assert_eq!(start_stop_unit_cdb(StartStop::Load)[4], 0x03);
        assert_eq!(start_stop_unit_cdb(StartStop::Start)[4], 0x01);
        assert_eq!(start_stop_unit_cdb(StartStop::Stop)[4], 0x00);
        assert_eq!(
            start_stop_unit_cdb(StartStop::LoadImmediate)[1] & 0x02,
            0x02
        );
        assert_eq!(start_stop_unit_cdb(StartStop::Eject)[1] & 0x02, 0x00);
    }

    #[test]
    fn set_speed_cdb_encodes_1x_units() {
        let cdb = set_speed_cdb(24);
        assert_eq!(cdb[0], 0xB1);
        assert_eq!((cdb[4], cdb[5]), (0x00, 24));
        let cdb = set_speed_cdb(0x0118);
        assert_eq!((cdb[4], cdb[5]), (0x01, 0x18));
    }

    #[test]
    fn parse_read_capacity_10_big_endian() {
        let cap = parse_read_capacity_10(&[0, 0, 0, 150, 0, 0, 8, 0]).unwrap();
        assert_eq!(cap.last_lba, 150);
        assert_eq!(cap.block_size, 2048);
        assert_eq!(cap.total_bytes(), 151 * 2048);
    }

    #[test]
    fn parse_read_capacity_16_large() {
        let mut buf = [0u8; 12];
        buf[0..8].copy_from_slice(&0x0000_0100_0000u64.to_be_bytes());
        buf[8..12].copy_from_slice(&2048u32.to_be_bytes());
        let cap = parse_read_capacity_16(&buf).unwrap();
        assert_eq!(cap.last_lba, 0x100_0000);
        assert_eq!(cap.block_size, 2048);
    }

    fn toc_sample() -> Vec<u8> {
        // Header: 3 descriptors * 8 = 24 bytes of data
        let mut buf = vec![0u8; 4 + 3 * 8];
        buf[0..2].copy_from_slice(&24u16.to_be_bytes());
        buf[2] = 1; // first track
        buf[3] = 0xAA; // last reported as lead-out
        // Track 1 audio @ 150
        buf[4 + 1] = 0x10;
        buf[4 + 2] = 1;
        buf[8..12].copy_from_slice(&150u32.to_be_bytes());
        // Track 2 data @ 1000
        buf[4 + 8 + 1] = 0x04; // data track (bit 2 set)
        buf[4 + 8 + 2] = 2;
        buf[4 + 8 + 4..4 + 8 + 8].copy_from_slice(&1000u32.to_be_bytes());
        // Lead-out @ 5000
        buf[4 + 16 + 1] = 0x10;
        buf[4 + 16 + 2] = 0xAA;
        buf[4 + 16 + 4..4 + 16 + 8].copy_from_slice(&5000u32.to_be_bytes());
        buf
    }

    #[test]
    fn parse_toc_extracts_tracks_and_lead_out() {
        let toc = parse_toc(&toc_sample()).unwrap();
        assert_eq!(toc.first_track, 1);
        assert_eq!(toc.tracks.len(), 2);
        assert_eq!(toc.tracks[0].number, 1);
        assert_eq!(toc.tracks[0].start_lba, 150);
        assert!(toc.tracks[0].is_audio());
        assert!(!toc.tracks[1].is_audio());
        assert_eq!(toc.tracks[1].start_lba, 1000);
        assert_eq!(toc.lead_out_lba, Some(5000));
        assert_eq!(toc.total_duration_frames(), None); // durations are not in format 1
    }

    #[test]
    fn parse_toc_sorts_and_skips_zero() {
        let mut buf = vec![0u8; 4 + 16];
        buf[0..2].copy_from_slice(&16u16.to_be_bytes());
        buf[2] = 1;
        buf[3] = 2;
        // track 2 first, then track 1
        buf[4 + 2] = 2;
        buf[8..12].copy_from_slice(&1000u32.to_be_bytes());
        buf[4 + 8 + 2] = 1;
        buf[4 + 8 + 4..4 + 8 + 8].copy_from_slice(&150u32.to_be_bytes());

        let toc = parse_toc(&buf).unwrap();
        assert_eq!(
            toc.tracks.iter().map(|t| t.number).collect::<Vec<_>>(),
            vec![1, 2]
        );
        assert_eq!(toc.tracks[0].start_lba, 150);
    }

    #[test]
    fn parse_sense_extracts_key_asc_ascq() {
        let mut buf = [0u8; 18];
        buf[0] = 0x70; // valid
        buf[2] = 0x06; // key: device or media in error
        buf[7] = 0x00; // ASC MSB
        buf[8] = 0x3C; // ASC LSB: recovered read error
        buf[9] = 0x00; // ASCQ MSB
        buf[10] = 0x02; // ASCQ LSB
        let sense = parse_sense(&buf);
        assert!(sense.valid);
        assert_eq!(sense.key, 0x06);
        assert_eq!(sense.asc, 0x003C);
        assert_eq!(sense.ascq, 0x0002);
        assert!(sense.description().contains("suspected bad sector"));
    }

    #[test]
    fn sense_description_for_missing_media() {
        let sense = Sense {
            valid: true,
            key: 0x05,
            asc: 0x3A,
            ascq: 0x00,
            info: 0,
        };
        assert!(sense.description().contains("not present"));
    }

    #[test]
    fn msf_lba_round_trip() {
        for lba in [0, 1, 150, 45000, 300000, 0xFFFF] {
            let (m, s, f) = lba_to_msf(lba);
            assert_eq!(msf_to_lba(m, s, f), lba, "round trip failed for {lba}");
        }
    }

    #[test]
    fn msf_to_lba_accounts_for_150_frame_pregap() {
        assert_eq!(msf_to_lba(0, 2, 0), 0);
        assert_eq!(msf_to_lba(0, 2, 1), 1);
        assert_eq!(msf_to_lba(0, 3, 0), 75);
        // Addresses before the start of the disc saturate at zero.
        assert_eq!(msf_to_lba(0, 0, 0), 0);
    }
}
