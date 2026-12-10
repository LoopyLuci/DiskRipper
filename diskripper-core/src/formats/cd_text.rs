//! CD-Text pack reader.
//!
//! CD-Text is stored in 18-byte packs (pack type, track number, sequence
//! number, block number, 12 bytes of text, 2-byte CRC). This reader parses
//! pack-aligned streams (e.g. decoded subchannel captures) by delegating to
//! [`crate::metadata::CdTextParser`]. Reading CD-Text directly from a drive
//! requires a READ CD subchannel transfer in the disc layer, which is not
//! implemented; `extract_from_drive` reports that honestly.

use crate::error::DiskRipperError;
use crate::metadata::{CdTextInfo, CdTextParser};

/// CD-Text/ISRC/MCN extraction via subchannel packs
#[derive(Debug)]
pub struct CdTextReader;

impl CdTextReader {
    pub fn new() -> Self {
        Self
    }

    /// Parse a pack-aligned CD-Text stream (concatenated 18-byte packs).
    pub fn parse_packs(&self, data: &[u8]) -> Result<CdTextInfo, DiskRipperError> {
        CdTextParser::parse(data)
    }

    /// Parse CD-Text packs out of a longer subchannel capture.
    ///
    /// Scans the capture in 18-byte pack units and keeps only packs whose
    /// type falls in the CD-Text range (0x80..=0x8F), then parses the
    /// concatenated packs. Returns an error when no packs are found.
    pub fn from_subchannel_stream(&self, data: &[u8]) -> Result<CdTextInfo, DiskRipperError> {
        let mut packs = Vec::new();
        for chunk in data.as_chunks::<18>().0 {
            if (0x80..=0x8F).contains(&chunk[0]) {
                packs.extend_from_slice(chunk);
            }
        }
        if packs.is_empty() {
            return Err(DiskRipperError::InvalidData(
                "no CD-Text packs found in subchannel data".to_string(),
            ));
        }
        CdTextParser::parse(&packs)
    }

    /// Extract CD-Text directly from a drive.
    ///
    /// Not implemented in the disc layer (no READ CD subchannel transfer);
    /// see `CdTextParser::extract_from_drive`.
    pub fn extract_from_drive(&self, drive_path: &str) -> Result<CdTextInfo, DiskRipperError> {
        CdTextParser::extract_from_drive(drive_path)
    }
}

impl Default for CdTextReader {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pack(pack_type: u8, track: u8, text: &str) -> Vec<u8> {
        let mut data = vec![0u8; 18];
        data[0] = pack_type;
        data[1] = track;
        data[4..4 + text.len()].copy_from_slice(text.as_bytes());
        data
    }

    #[test]
    fn parse_packs_title_and_track() {
        let mut data = pack(0x80, 0, "Album");
        data.extend(pack(0x80, 1, "Song One"));
        data.extend(pack(0x81, 1, "Performer"));

        let info = CdTextReader::new().parse_packs(&data).unwrap();
        assert_eq!(info.title.as_deref(), Some("Album"));
        assert_eq!(
            info.track_titles.get(&1).map(|s| s.as_str()),
            Some("Song One")
        );
        assert_eq!(
            info.track_performers.get(&1).map(|s| s.as_str()),
            Some("Performer")
        );
    }

    #[test]
    fn subchannel_stream_skips_non_cdtext_packs() {
        let mut data = vec![0u8; 18]; // pack type 0x00: not CD-Text
        data.extend(pack(0x80, 0, "Streamed"));

        let info = CdTextReader::new().from_subchannel_stream(&data).unwrap();
        assert_eq!(info.title.as_deref(), Some("Streamed"));
    }

    #[test]
    fn subchannel_stream_without_packs_errors() {
        let result = CdTextReader::new().from_subchannel_stream(&[0u8; 36]);
        assert!(result.is_err());
    }

    #[test]
    fn extract_from_drive_is_honest_unsupported() {
        assert!(CdTextReader::new().extract_from_drive("/dev/sr0").is_err());
    }
}
