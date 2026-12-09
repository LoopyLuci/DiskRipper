use std::io;
use std::path::Path;

use crate::error::DiskRipperError;
use crate::filesystem::reader::read_raw_sectors;

/// CD-DA (Digital Audio) sector size: 2352 bytes per sector
pub const CD_DA_SECTOR_SIZE: u32 = 2352;
/// CD-DA sectors per second: 75
pub const CD_DA_SECTORS_PER_SECOND: u32 = 75;
/// CD-DA bytes per sample: 2 (16-bit)
pub const CD_DA_BYTES_PER_SAMPLE: u32 = 2;
/// CD-DA channels: 2 (stereo)
pub const CD_DA_CHANNELS: u32 = 2;
/// CD-DA sample rate: 44100 Hz
pub const CD_DA_SAMPLE_RATE: u32 = 44100;

/// Track information from TOC
#[derive(Debug, Clone)]
pub struct TrackInfo {
    pub track_number: u8,
    pub start_sector: u64,
    pub end_sector: u64,
    pub duration_seconds: f64,
    pub is_audio: bool,
}

impl TrackInfo {
    pub fn sector_count(&self) -> u64 {
        self.end_sector - self.start_sector + 1
    }
}

/// Audio CD reader with jitter correction and TOC support
pub struct AudioCdReader {
    drive_path: String,
    total_sectors: u64,
    jitter_correction: bool,
    toc: Option<Vec<TrackInfo>>,
}

impl AudioCdReader {
    pub fn new(drive_path: String, total_sectors: u64) -> Self {
        Self {
            drive_path,
            total_sectors,
            jitter_correction: true,
            toc: None,
        }
    }

    pub fn with_jitter_correction(mut self, enabled: bool) -> Self {
        self.jitter_correction = enabled;
        self
    }

    /// Read a single audio sector (2352 bytes of raw PCM)
    pub fn read_audio_sector(&self, sector: u64) -> io::Result<Vec<u8>> {
        let data = read_raw_sectors(&self.drive_path, sector, 1, CD_DA_SECTOR_SIZE)?;
        Ok(data)
    }

    /// Read multiple audio sectors
    pub fn read_audio_sectors(&self, start_sector: u64, num_sectors: u32) -> io::Result<Vec<u8>> {
        read_raw_sectors(
            &self.drive_path,
            start_sector,
            num_sectors,
            CD_DA_SECTOR_SIZE,
        )
    }

    /// Read and verify a sector with jitter correction
    pub fn read_sector_verified(&self, sector: u64, max_retries: u32) -> io::Result<Vec<u8>> {
        if !self.jitter_correction {
            return self.read_audio_sector(sector);
        }

        let mut last_data = Vec::new();
        let mut last_error = None;

        for _attempt in 0..max_retries {
            match self.read_audio_sector(sector) {
                Ok(data) => {
                    if Self::verify_audio_sector(&data) {
                        return Ok(data);
                    }
                    last_data = data;
                }
                Err(e) => {
                    last_error = Some(e);
                }
            }
        }

        if !last_data.is_empty() {
            Ok(last_data)
        } else {
            Err(last_error.unwrap_or_else(|| io::Error::other("All retries failed")))
        }
    }

    /// Verify that a sector contains valid audio data
    fn verify_audio_sector(data: &[u8]) -> bool {
        if data.len() < CD_DA_SECTOR_SIZE as usize {
            return false;
        }

        let first = data[0];
        let mut all_same = true;
        let mut non_zero_count = 0;

        for &byte in data.iter().take(100) {
            if byte != first {
                all_same = false;
            }
            if byte != 0 {
                non_zero_count += 1;
            }
        }

        !all_same && non_zero_count > 10
    }

    /// Parse the Table of Contents from the drive
    /// Returns track information for all tracks on the disc
    pub fn parse_toc(&mut self) -> io::Result<Vec<TrackInfo>> {
        // Try to read TOC using platform-specific methods
        #[cfg(target_os = "windows")]
        let toc = self.parse_toc_windows()?;
        #[cfg(target_os = "linux")]
        let toc = self.parse_toc_linux()?;
        #[cfg(target_os = "macos")]
        let toc = self.parse_toc_macos()?;
        #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
        return Err(io::Error::other("TOC parsing unsupported on this platform"));

        self.toc = Some(toc.clone());
        Ok(toc)
    }

    /// Get cached TOC or parse if not available
    pub fn get_toc(&mut self) -> io::Result<Vec<TrackInfo>> {
        if let Some(toc) = &self.toc {
            Ok(toc.clone())
        } else {
            self.parse_toc()
        }
    }

    /// Parse TOC on Windows using WMI
    #[cfg(target_os = "windows")]
    fn parse_toc_windows(&self) -> io::Result<Vec<TrackInfo>> {
        use std::process::Command;

        let output = Command::new("powershell")
            .args([
                "-Command",
                &format!(
                    "Get-WmiObject Win32_CDROMDrive | Where-Object {{$_.ID -eq '{}'}} | Select-Object NumberOfTracks, Tracks | ConvertTo-Json",
                    self.drive_path.trim_end_matches('\\')
                ),
            ])
            .output()?;

        if output.status.success() {
            let json = String::from_utf8_lossy(&output.stdout);
            self.parse_windows_toc_json(&json)
        } else {
            Err(io::Error::other(format!(
                "Windows TOC lookup failed for {}: {}",
                self.drive_path,
                String::from_utf8_lossy(&output.stderr)
            )))
        }
    }

    #[cfg(target_os = "windows")]
    fn parse_windows_toc_json(&self, json: &str) -> io::Result<Vec<TrackInfo>> {
        // Parse Windows WMI JSON output for track info
        // This is a simplified parser - real implementation would use serde_json
        let mut tracks = Vec::new();

        // Extract track count from JSON
        if let Some(tracks_idx) = json.find("\"Tracks\"") {
            if let Some(colon_idx) = json[tracks_idx..].find(':') {
                let start = tracks_idx + colon_idx + 1;
                if let Some(end) = json[start..].find(']') {
                    let tracks_str = &json[start..start + end];
                    // Parse track sectors
                    let mut current_sector = 0u64;
                    for (i, track_str) in tracks_str.split(',').enumerate() {
                        if let Ok(sector) = track_str.trim().parse::<u64>() {
                            let start = current_sector;
                            let end = sector;
                            tracks.push(TrackInfo {
                                track_number: (i + 1) as u8,
                                start_sector: start,
                                end_sector: end,
                                duration_seconds: (end - start + 1) as f64
                                    / CD_DA_SECTORS_PER_SECOND as f64,
                                is_audio: true,
                            });
                            current_sector = end + 1;
                        }
                    }
                }
            }
        }

        if tracks.is_empty() {
            Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("no tracks parsed from Windows TOC for {}", self.drive_path),
            ))
        } else {
            Ok(tracks)
        }
    }

    /// Parse TOC on Linux using the CDROMREADTOC ioctl.
    ///
    /// The `libc` crate does not expose the cdrom ioctl structs/constants on
    /// Linux, so they are defined locally here (linux/cdrom.h):
    /// - CDROMREADTOCHDR = 0x5301, CDROMREADTOCENTRY = 0x5303
    /// - CDROM_LBA = 0x01 (address format), CDROM_DATA_TRACK = 0x04 (ctrl bit)
    /// - CDROM_LEADOUT = 0xAA
    #[cfg(target_os = "linux")]
    fn parse_toc_linux(&self) -> io::Result<Vec<TrackInfo>> {
        use std::fs::File;
        use std::os::unix::io::AsRawFd;

        const CDROMREADTOCHDR: libc::c_ulong = 0x5301;
        const CDROMREADTOCENTRY: libc::c_ulong = 0x5303;
        const CDROM_LBA: u8 = 0x01;
        const CDROM_DATA_TRACK: u8 = 0x04;
        const CDROM_LEADOUT: u8 = 0xAA;

        #[repr(C)]
        #[derive(Clone, Copy)]
        struct CdromMsf {
            cdmsf_min: u8,
            cdmsf_sec: u8,
            cdmsf_frame: u8,
        }

        #[repr(C)]
        #[derive(Clone, Copy)]
        union CdromAddr {
            msf: CdromMsf,
            lba: i32,
        }

        #[repr(C)]
        struct CdromTochdr {
            cdth_trk0: u8,
            cdth_trk1: u8,
        }

        #[repr(C)]
        struct CdromTocentry {
            cdte_track: u8,
            cdte_adr: u8,
            cdte_ctrl: u8,
            cdte_format: u8,
            cdte_addr: CdromAddr,
            cdte_datamode: u8,
        }

        fn lba_of(entry: &CdromTocentry) -> u64 {
            // SAFETY: in LBA format the union holds an i32 LBA.
            unsafe { entry.cdte_addr.lba as u32 as u64 }
        }

        fn ioctl_entry(fd: i32, track: u8) -> io::Result<CdromTocentry> {
            let mut entry = CdromTocentry {
                cdte_track: track,
                cdte_adr: 0,
                cdte_ctrl: 0,
                cdte_format: CDROM_LBA,
                cdte_addr: CdromAddr { lba: 0 },
                cdte_datamode: 0,
            };
            let result = unsafe { libc::ioctl(fd, CDROMREADTOCENTRY, &mut entry) };
            if result < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(entry)
        }

        let file = File::open(&self.drive_path)?;
        let fd = file.as_raw_fd();

        let mut toc_hdr = CdromTochdr {
            cdth_trk0: 0,
            cdth_trk1: 0,
        };
        let result = unsafe { libc::ioctl(fd, CDROMREADTOCHDR, &mut toc_hdr) };
        if result < 0 {
            return Err(io::Error::other(format!(
                "CDROMREADTOCHDR failed for {}: {}",
                self.drive_path,
                io::Error::last_os_error()
            )));
        }

        let first_track = toc_hdr.cdth_trk0;
        let last_track = toc_hdr.cdth_trk1;
        if first_track == 0 || last_track < first_track {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "invalid TOC header for {}: first={first_track} last={last_track}",
                    self.drive_path
                ),
            ));
        }

        // Collect (track_number, start_lba, is_audio) for each track, then
        // the lead-out, then derive end sectors from successive starts.
        let mut starts: Vec<(u8, u64, bool)> = Vec::new();
        for track_num in first_track..=last_track {
            let entry = ioctl_entry(fd, track_num)?;
            let is_audio = (entry.cdte_ctrl & CDROM_DATA_TRACK) == 0;
            starts.push((track_num, lba_of(&entry), is_audio));
        }
        let leadout_lba = ioctl_entry(fd, CDROM_LEADOUT).map(|e| lba_of(&e)).ok();
        if let Some(leadout) = leadout_lba {
            starts.push((CDROM_LEADOUT, leadout, true));
        }

        Ok(Self::build_tracks(&starts))
    }

    /// Build TrackInfo entries from (track_number, start_lba, is_audio)
    /// triples in ascending LBA order. Each track's end sector is the next
    /// track's start minus one; the final entry uses its start as the end
    /// sentinel and is dropped when it is the lead-out (0xAA).
    #[allow(dead_code)]
    fn build_tracks(starts: &[(u8, u64, bool)]) -> Vec<TrackInfo> {
        let mut tracks: Vec<TrackInfo> = Vec::new();
        for (i, &(track_number, start, is_audio)) in starts.iter().enumerate() {
            if track_number == 0xAA {
                // Lead-out only terminates the previous track.
                if let Some(prev) = tracks.last_mut()
                    && start > prev.start_sector
                {
                    prev.end_sector = start - 1;
                    prev.duration_seconds = (prev.end_sector - prev.start_sector + 1) as f64
                        / CD_DA_SECTORS_PER_SECOND as f64;
                }
                continue;
            }
            let end = if i + 1 < starts.len() {
                starts[i + 1].1.saturating_sub(1)
            } else {
                start
            };
            let count = end + 1 - start;
            tracks.push(TrackInfo {
                track_number,
                start_sector: start,
                end_sector: end,
                duration_seconds: count as f64 / CD_DA_SECTORS_PER_SECOND as f64,
                is_audio,
            });
        }
        tracks
    }

    /// Parse TOC on macOS using IOKit
    #[cfg(target_os = "macos")]
    fn parse_toc_macos(&self) -> io::Result<Vec<TrackInfo>> {
        use std::process::Command;

        let output = Command::new("diskutil")
            .args(["info", &self.drive_path])
            .output()?;

        if output.status.success() {
            let info = String::from_utf8_lossy(&output.stdout);
            self.parse_macos_toc(&info)
        } else {
            Err(io::Error::other(format!(
                "diskutil info failed for {}: {}",
                self.drive_path,
                String::from_utf8_lossy(&output.stderr)
            )))
        }
    }

    #[cfg(target_os = "macos")]
    fn parse_macos_toc(&self, info: &str) -> io::Result<Vec<TrackInfo>> {
        // Parse diskutil output for track info
        let mut tracks = Vec::new();
        let mut in_tracks = false;
        let mut current_sector = 0u64;

        for line in info.lines() {
            if line.contains("Tracks:") {
                in_tracks = true;
                continue;
            }
            if in_tracks {
                if line.trim().is_empty() {
                    break;
                }
                // Parse track line: "Track 1: 0 -> 12345"
                if line.contains("Track") {
                    let parts: Vec<&str> = line.split_whitespace().collect();
                    if parts.len() >= 5 {
                        if let (Ok(track_num), Ok(end_sector)) = (
                            parts[1].trim_end_matches(':').parse::<u8>(),
                            parts[4].parse::<u64>(),
                        ) {
                            tracks.push(TrackInfo {
                                track_number: track_num,
                                start_sector: current_sector,
                                end_sector,
                                duration_seconds: (end_sector - current_sector) as f64
                                    / CD_DA_SECTORS_PER_SECOND as f64,
                                is_audio: true,
                            });
                            current_sector = end_sector + 1;
                        }
                    }
                }
            }
        }

        if tracks.is_empty() {
            Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "no tracks parsed from diskutil output for {}",
                    self.drive_path
                ),
            ))
        } else {
            Ok(tracks)
        }
    }

    /// Explicit fallback - creates a single track for the whole disc.
    /// `parse_toc` no longer calls this silently; it is retained for
    /// callers/tests that knowingly want a whole-disc approximation.
    #[allow(dead_code)]
    fn parse_toc_fallback(&self) -> Vec<TrackInfo> {
        vec![TrackInfo {
            track_number: 1,
            start_sector: 0,
            end_sector: self.total_sectors - 1,
            duration_seconds: self.total_sectors as f64 / CD_DA_SECTORS_PER_SECOND as f64,
            is_audio: true,
        }]
    }

    /// Calculate audio duration from sector count
    pub fn sectors_to_duration(sectors: u64) -> (u32, u32, u32) {
        let total_seconds = sectors / CD_DA_SECTORS_PER_SECOND as u64;
        let hours = (total_seconds / 3600) as u32;
        let minutes = ((total_seconds % 3600) / 60) as u32;
        let seconds = (total_seconds % 60) as u32;
        (hours, minutes, seconds)
    }

    /// Convert sector count to byte offset for WAV file
    pub fn sectors_to_bytes(sectors: u64) -> u64 {
        sectors * CD_DA_SECTOR_SIZE as u64
    }

    /// Get total sectors
    pub fn total_sectors(&self) -> u64 {
        self.total_sectors
    }

    /// Get total duration as (hours, minutes, seconds)
    pub fn total_duration(&self) -> (u32, u32, u32) {
        Self::sectors_to_duration(self.total_sectors)
    }
}

/// WAV file header for CD-DA audio
pub struct WavHeader;

impl WavHeader {
    /// Generate a WAV header for CD-DA audio
    pub fn new_cd_da(data_size: u32) -> Vec<u8> {
        let mut header = Vec::with_capacity(44);
        let byte_rate = CD_DA_SAMPLE_RATE * CD_DA_CHANNELS * CD_DA_BYTES_PER_SAMPLE;
        let block_align = CD_DA_CHANNELS as u16 * CD_DA_BYTES_PER_SAMPLE as u16;

        // RIFF chunk
        header.extend_from_slice(b"RIFF");
        header.extend_from_slice(&(36 + data_size).to_le_bytes());
        header.extend_from_slice(b"WAVE");

        // fmt sub-chunk
        header.extend_from_slice(b"fmt ");
        header.extend_from_slice(&16u32.to_le_bytes());
        header.extend_from_slice(&1u16.to_le_bytes());
        header.extend_from_slice(&(CD_DA_CHANNELS as u16).to_le_bytes());
        header.extend_from_slice(&CD_DA_SAMPLE_RATE.to_le_bytes());
        header.extend_from_slice(&byte_rate.to_le_bytes());
        header.extend_from_slice(&block_align.to_le_bytes());
        header.extend_from_slice(&16u16.to_le_bytes());

        // data sub-chunk
        header.extend_from_slice(b"data");
        header.extend_from_slice(&data_size.to_le_bytes());

        header
    }
}

/// Extract audio track to WAV file
pub fn extract_audio_track(
    drive_path: &Path,
    start_sector: u64,
    num_sectors: u64,
    output_path: &Path,
    jitter_correction: bool,
) -> Result<(), DiskRipperError> {
    use std::fs::File;
    use std::io::Write;

    let reader = AudioCdReader::new(drive_path.to_string_lossy().to_string(), num_sectors)
        .with_jitter_correction(jitter_correction);

    let data_size = (num_sectors as u32) * CD_DA_SECTOR_SIZE;
    let header = WavHeader::new_cd_da(data_size);

    let mut file = File::create(output_path)?;
    file.write_all(&header)?;

    let batch_size = 100u32;
    let mut current_sector = start_sector;
    let mut remaining = num_sectors;

    while remaining > 0 {
        let to_read = if remaining > batch_size as u64 {
            batch_size
        } else {
            remaining as u32
        };

        let data = reader.read_audio_sectors(current_sector, to_read)?;
        file.write_all(&data)?;

        current_sector += to_read as u64;
        remaining -= to_read as u64;
    }

    file.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sectors_to_duration() {
        let (h, m, s) = AudioCdReader::sectors_to_duration(75 * 60 * 3);
        assert_eq!(h, 0);
        assert_eq!(m, 3);
        assert_eq!(s, 0);
    }

    #[test]
    fn test_sectors_to_bytes() {
        assert_eq!(AudioCdReader::sectors_to_bytes(1), 2352);
        assert_eq!(AudioCdReader::sectors_to_bytes(75), 75 * 2352);
    }

    #[test]
    fn test_wav_header() {
        let header = WavHeader::new_cd_da(2352);
        assert_eq!(header.len(), 44);
        assert_eq!(&header[0..4], b"RIFF");
        assert_eq!(&header[8..12], b"WAVE");
        assert_eq!(&header[12..16], b"fmt ");
        assert_eq!(&header[36..40], b"data");
    }

    #[test]
    fn test_verify_audio_sector_valid() {
        let mut data = vec![0u8; 2352];
        for (i, byte) in data.iter_mut().take(100).enumerate() {
            *byte = (i % 256) as u8;
        }
        assert!(AudioCdReader::verify_audio_sector(&data));
    }

    #[test]
    fn test_verify_audio_sector_all_zeros() {
        let data = vec![0u8; 2352];
        assert!(!AudioCdReader::verify_audio_sector(&data));
    }

    #[test]
    fn test_verify_audio_sector_all_same() {
        let data = vec![0xFFu8; 2352];
        assert!(!AudioCdReader::verify_audio_sector(&data));
    }

    #[test]
    fn test_verify_audio_sector_too_small() {
        let data = vec![0u8; 100];
        assert!(!AudioCdReader::verify_audio_sector(&data));
    }

    #[test]
    fn test_track_info_sector_count() {
        let track = TrackInfo {
            track_number: 1,
            start_sector: 0,
            end_sector: 100,
            duration_seconds: 100.0 / 75.0,
            is_audio: true,
        };
        assert_eq!(track.sector_count(), 101);
    }

    #[test]
    fn test_parse_toc_fallback() {
        let reader = AudioCdReader::new("D:\\".to_string(), 337500);
        let toc = reader.parse_toc_fallback();
        assert_eq!(toc.len(), 1);
        assert_eq!(toc[0].track_number, 1);
        assert_eq!(toc[0].start_sector, 0);
    }

    #[test]
    fn test_build_tracks_with_leadout() {
        let starts = [
            (1u8, 0u64, true),
            (2u8, 7500u64, true),
            (3u8, 15000u64, false),
            (0xAAu8, 22500u64, true),
        ];
        let tracks = AudioCdReader::build_tracks(&starts);
        assert_eq!(tracks.len(), 3);
        assert_eq!((tracks[0].start_sector, tracks[0].end_sector), (0, 7499));
        assert_eq!(
            (tracks[1].start_sector, tracks[1].end_sector),
            (7500, 14_999)
        );
        assert_eq!(
            (tracks[2].start_sector, tracks[2].end_sector),
            (15_000, 22_499)
        );
        assert!(tracks[0].is_audio);
        assert!(!tracks[2].is_audio);
        assert_eq!(tracks[0].sector_count(), 7500);
    }

    #[test]
    fn test_build_tracks_without_leadout() {
        let starts = [(1u8, 0u64, true), (2u8, 100u64, true)];
        let tracks = AudioCdReader::build_tracks(&starts);
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0].end_sector, 99);
        assert_eq!(tracks[1].end_sector, 100);
    }
}
