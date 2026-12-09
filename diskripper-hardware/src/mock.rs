//! Deterministic mock backend.
//!
//! Used for tests, demos, headless servers, and the GUI's "demo drives"
//! mode. It synthesizes plausible optical media (TOC, capacity, sector
//! reads) so the full UI and control flows can be exercised without a
//! disc or OS privileges. Nothing here reads real hardware.

use std::path::{Path, PathBuf};

use crate::backend::Backend;
use crate::error::HardwareError;
use crate::types::{
    BackendKind, Capabilities, Capacity, DeviceInfo, MediaKind, Sense, StartStop, Toc, TocTrack,
};

#[derive(Debug, Clone)]
pub struct MockDisc {
    id: &'static str,
    name: &'static str,
    /// Media kind, retained for demo metadata and tests.
    #[allow(dead_code)]
    kind: MediaKind,
    label: &'static str,
    last_lba: u32,
    sector_size: u32,
    tracks: Vec<(u8, u8, u32)>, // number, control, start LBA
}

fn audio_cd() -> MockDisc {
    let mut tracks = Vec::new();
    let mut start = 150u32;
    for i in 0..12u8 {
        tracks.push((i + 1, 0x10, start));
        start += 13_500; // ~3 minutes per track
    }
    MockDisc {
        id: "/dev/sr0",
        name: "Mock CD-ROM",
        kind: MediaKind::CdRom,
        label: "DEMO AUDIO CD",
        last_lba: 333_149, // 74 minutes
        sector_size: 2352,
        tracks,
    }
}

fn data_dvd() -> MockDisc {
    MockDisc {
        id: "/dev/sr1",
        name: "Mock DVD-ROM",
        kind: MediaKind::DvdRom,
        label: "DEMO DATA DVD",
        last_lba: 2_294_921, // ~4.7 GB at 2048
        sector_size: 2048,
        tracks: vec![(1, 0x04, 150)],
    }
}

fn bd_rom() -> MockDisc {
    MockDisc {
        id: "/dev/sr2",
        name: "Mock Blu-ray Drive",
        kind: MediaKind::BdRom,
        label: "DEMO BD-ROM",
        last_lba: 12_207_584, // ~25 GB at 2048
        sector_size: 2048,
        tracks: vec![(1, 0x04, 150)],
    }
}

impl MockDisc {
    /// Build a small synthetic disc for tests and demos.
    ///
    /// `tracks` entries are `(number, control, start_lba)`, matching the
    /// convention used by the audio CD (control 0x10) and data tracks
    /// (control 0x04).
    pub fn synthetic(
        id: &'static str,
        name: &'static str,
        label: &'static str,
        last_lba: u32,
        sector_size: u32,
        tracks: Vec<(u8, u8, u32)>,
    ) -> Self {
        let kind = if sector_size == 2352 {
            MediaKind::CdRom
        } else {
            MediaKind::DvdRom
        };
        Self {
            id,
            name,
            kind,
            label,
            last_lba,
            sector_size,
            tracks,
        }
    }
}

#[derive(Debug, Clone)]
pub struct MockBackend {
    discs: Vec<MockDisc>,
}

impl MockBackend {
    pub fn new() -> Self {
        Self {
            discs: vec![audio_cd(), data_dvd(), bd_rom()],
        }
    }

    pub fn with_discs(discs: Vec<MockDisc>) -> Self {
        Self { discs }
    }

    pub fn audio_cd() -> MockDisc {
        audio_cd()
    }

    pub fn data_dvd() -> MockDisc {
        data_dvd()
    }

    pub fn bd_rom() -> MockDisc {
        bd_rom()
    }

    fn disc(&self, path: &Path) -> Option<&MockDisc> {
        self.discs
            .iter()
            .find(|d| d.id == path.display().to_string())
    }

    fn capacity(disc: &MockDisc) -> Capacity {
        Capacity {
            last_lba: disc.last_lba as u64,
            block_size: disc.sector_size,
        }
    }

    fn toc(disc: &MockDisc) -> Toc {
        Toc {
            first_track: disc.tracks.first().map(|(n, _, _)| *n).unwrap_or(0),
            last_track: disc.tracks.last().map(|(n, _, _)| *n).unwrap_or(0),
            tracks: disc
                .tracks
                .iter()
                .map(|(number, control, lba)| TocTrack {
                    number: *number,
                    control: *control,
                    start_lba: *lba,
                    duration_frames: None,
                })
                .collect(),
            lead_out_lba: Some(disc.last_lba + 1),
        }
    }

    /// Minimal ISO 9660 primary volume descriptor at LBA 16, so the GUI can
    /// show a plausible filesystem label instead of an empty disc.
    fn pvd(disc: &MockDisc) -> Vec<u8> {
        let mut sector = vec![0u8; 2048];
        sector[0] = 1; // type: primary
        sector[1..6].copy_from_slice(b"CD001");
        sector[6] = 1; // version
        let label = disc.label.as_bytes();
        let len = label.len().min(32);
        sector[40..40 + len].copy_from_slice(&label[..len]);
        for b in &mut sector[40 + len..72] {
            *b = b' ';
        }
        let volume_sectors = disc.last_lba + 1;
        sector[80..84].copy_from_slice(&volume_sectors.to_le_bytes());
        sector[84..88].copy_from_slice(&volume_sectors.to_be_bytes());
        sector[128..130].copy_from_slice(&2048u16.to_be_bytes());
        sector[128..130].copy_from_slice(&2048u16.to_le_bytes());
        sector
    }
}

impl Default for MockBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl Backend for MockBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Mock
    }

    fn name(&self) -> &'static str {
        "Mock hardware"
    }

    fn enumerate(&self) -> Result<Vec<DeviceInfo>, HardwareError> {
        Ok(self
            .discs
            .iter()
            .map(|d| DeviceInfo {
                path: PathBuf::from(d.id),
                model: Some(d.name.to_string()),
                firmware: Some("mock-1.0".into()),
                serial: Some(format!("MOCK-{}", d.id.trim_start_matches("/dev/sr"))),
                removable: true,
                media_present: true,
            })
            .collect())
    }

    fn test_unit_ready(&self, path: &Path) -> Result<bool, HardwareError> {
        Ok(self.disc(path).is_some())
    }

    fn read_capacity(&self, path: &Path) -> Result<Capacity, HardwareError> {
        self.disc(path)
            .map(Self::capacity)
            .ok_or_else(|| HardwareError::DeviceNotFound {
                path: path.display().to_string(),
            })
    }

    fn read_toc(&self, path: &Path) -> Result<Toc, HardwareError> {
        self.disc(path)
            .map(Self::toc)
            .ok_or_else(|| HardwareError::DeviceNotFound {
                path: path.display().to_string(),
            })
    }

    fn read_sectors(
        &self,
        path: &Path,
        lba: u64,
        count: u32,
        sector_size: u32,
        raw: bool,
    ) -> Result<Vec<u8>, HardwareError> {
        let disc = self
            .disc(path)
            .ok_or_else(|| HardwareError::DeviceNotFound {
                path: path.display().to_string(),
            })?;

        if lba > disc.last_lba as u64 {
            return Err(HardwareError::Sense(Sense {
                valid: true,
                key: 0x06,
                asc: 0x3C,
                ascq: 0x02,
                info: 0,
            }));
        }
        if sector_size != disc.sector_size && !(sector_size == 2352 && raw) {
            return Err(HardwareError::Unsupported {
                operation: format!("read {sector_size}-byte sectors"),
            });
        }

        let mut out = vec![0u8; count as usize * sector_size as usize];
        // The primary volume descriptor lives at LBA 16. Inject it whenever
        // the requested range covers that sector, so bulk and chunked reads
        // are byte-for-byte consistent (important for verification).
        if sector_size == 2048 && !raw && lba <= 16 && 16 < lba + count as u64 {
            let pvd = Self::pvd(disc);
            let start = 16u64 - lba;
            let start_byte = (start * sector_size as u64) as usize;
            let end = start_byte + 2048;
            out[start_byte..end].copy_from_slice(&pvd);
        }
        Ok(out)
    }

    fn set_speed(&self, _path: &Path, _speed_x: u16) -> Result<(), HardwareError> {
        Ok(())
    }

    fn start_stop(&self, _path: &Path, _action: StartStop) -> Result<(), HardwareError> {
        Ok(())
    }

    fn request_sense(&self, _path: &Path) -> Result<Option<Sense>, HardwareError> {
        Ok(None)
    }

    fn supports_control(&self) -> bool {
        true
    }

    fn capabilities(&self, path: &Path) -> Capabilities {
        let Some(disc) = self.disc(path) else {
            return Capabilities::default();
        };
        Capabilities {
            test_unit_ready: true,
            read_capacity: true,
            read_toc: true,
            read_raw_sectors: disc.sector_size == 2048,
            read_cdda: disc.sector_size == 2352,
            request_sense: true,
            set_speed: true,
            eject: true,
            load: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn mock_audio_cd_reports_tracks_and_capacity() {
        let backend = MockBackend::new();
        let toc = backend.read_toc(Path::new("/dev/sr0")).unwrap();
        assert_eq!(toc.tracks.len(), 12);
        assert!(toc.tracks.iter().all(|t| t.is_audio()));
        let cap = backend.read_capacity(Path::new("/dev/sr0")).unwrap();
        assert_eq!(cap.block_size, 2352);
        assert_eq!(cap.last_lba, 333_149);
        assert_eq!(
            backend.disc(Path::new("/dev/sr0")).unwrap().kind,
            MediaKind::CdRom
        );
    }

    #[test]
    fn mock_pvd_is_present_at_lba_16() {
        let backend = MockBackend::new();
        let data = backend
            .read_sectors(Path::new("/dev/sr1"), 16, 1, 2048, false)
            .unwrap();
        assert_eq!(&data[1..6], b"CD001");
        assert_eq!(&data[40..53], b"DEMO DATA DVD");
    }

    #[test]
    fn mock_rejects_lba_out_of_range() {
        let backend = MockBackend::new();
        let err = backend
            .read_sectors(Path::new("/dev/sr0"), 999_999, 1, 2048, false)
            .unwrap_err();
        assert!(matches!(err, HardwareError::Sense(_)));
    }
}
