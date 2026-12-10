//! Image format detection and sidecar parsers (NRG, MDF/MDS, BIN/CUE, CCD/IMG).
//!
//! Detection is by header magic where a format has one (NRG `"NER0"`,
//! ISO9660 `CD001` at sector 16, CCD `[CloneCD]` INI, CUE `FILE ...`) and by
//! extension otherwise. Full sector-level reading of NRG/MDF track data is
//! out of scope here; the CUE and CCD sidecar parsers are real and tested.

use std::path::Path;

use crate::error::DiskRipperError;

/// Supported image formats
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageFormat {
    Iso,
    BinCue,
    NrG,
    MdfMds,
    CcdImgSub,
}

impl ImageFormat {
    pub fn extension(&self) -> &'static str {
        match self {
            ImageFormat::Iso => "iso",
            ImageFormat::BinCue => "bin",
            ImageFormat::NrG => "nrg",
            ImageFormat::MdfMds => "mdf",
            ImageFormat::CcdImgSub => "ccd",
        }
    }
}

impl std::fmt::Display for ImageFormat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = match self {
            ImageFormat::Iso => "ISO",
            ImageFormat::BinCue => "BIN/CUE",
            ImageFormat::NrG => "NRG",
            ImageFormat::MdfMds => "MDF/MDS",
            ImageFormat::CcdImgSub => "CCD/IMG/SUB",
        };
        write!(f, "{}", name)
    }
}

/// One track entry from a CUE sheet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CueTrack {
    pub number: u8,
    pub mode: String,
    /// INDEX 01 time as written in the sheet (`mm:ss:ff`), if present.
    pub index01: Option<String>,
}

/// Parsed CUE sheet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CueSheet {
    /// Data file named by the (first) FILE line, as written.
    pub file: String,
    /// Type token from the FILE line (BIN, WAVE, ...), as written.
    pub file_type: String,
    pub tracks: Vec<CueTrack>,
}

/// Summary parsed from a CloneCD CCD (INI-like) sidecar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CcdInfo {
    pub track_count: usize,
    /// `Mode=` value of each `[Track N]` section, in order.
    pub track_modes: Vec<String>,
}

#[derive(Debug)]
pub struct ImageFormatReader;

impl ImageFormatReader {
    pub fn new() -> Self {
        Self
    }

    /// Detect a format from a byte header (start of file). Returns None
    /// when the header carries no recognisable signature.
    pub fn detect_from_bytes(header: &[u8]) -> Option<ImageFormat> {
        if Self::is_nrg_header(header) {
            return Some(ImageFormat::NrG);
        }
        // ISO9660 primary volume descriptor at sector 16 (offset 0x8001).
        if header.len() > 0x8006 && &header[0x8001..0x8006] == b"CD001" {
            return Some(ImageFormat::Iso);
        }
        let text = String::from_utf8_lossy(&header[..header.len().min(4096)]);
        let first = text.lines().next().unwrap_or("").trim();
        if first.starts_with("[CloneCD]") {
            return Some(ImageFormat::CcdImgSub);
        }
        if first.starts_with("FILE ") || first.starts_with("FILE\t") {
            return Some(ImageFormat::BinCue);
        }
        None
    }

    /// Detect a format by file extension.
    pub fn detect_from_extension(path: &Path) -> Option<ImageFormat> {
        match path
            .extension()?
            .to_string_lossy()
            .to_ascii_lowercase()
            .as_str()
        {
            "iso" => Some(ImageFormat::Iso),
            "bin" | "cue" => Some(ImageFormat::BinCue),
            "nrg" => Some(ImageFormat::NrG),
            "mdf" | "mds" => Some(ImageFormat::MdfMds),
            "ccd" | "sub" => Some(ImageFormat::CcdImgSub),
            "img" => Some(ImageFormat::BinCue),
            _ => None,
        }
    }

    /// Detect a file's format: header magic first, extension as fallback.
    pub fn detect_path(path: &Path) -> Option<ImageFormat> {
        if let Ok(mut file) = std::fs::File::open(path) {
            use std::io::Read;
            let mut header = vec![0u8; 0x9000];
            if let Ok(n) = file.read(&mut header) {
                header.truncate(n);
                if let Some(fmt) = Self::detect_from_bytes(&header) {
                    return Some(fmt);
                }
            }
        }
        Self::detect_from_extension(path)
    }

    /// Nero NRG signature at offset 0.
    pub fn is_nrg_header(data: &[u8]) -> bool {
        data.len() >= 4 && &data[0..4] == b"NER0"
    }

    /// Parse a CUE sheet file.
    pub fn parse_cue_file(path: &Path) -> Result<CueSheet, DiskRipperError> {
        let text = std::fs::read_to_string(path).map_err(|e| {
            DiskRipperError::Io(format!("read cue sheet {}: {}", path.display(), e))
        })?;
        Self::parse_cue_text(&text)
    }

    /// Parse CUE sheet text: `FILE "name" TYPE`, `TRACK n MODE`,
    /// `INDEX 01 mm:ss:ff` lines (the subset every real cue sheet uses).
    pub fn parse_cue_text(text: &str) -> Result<CueSheet, DiskRipperError> {
        let mut file_name = String::new();
        let mut file_type = String::new();
        let mut tracks: Vec<CueTrack> = Vec::new();

        for raw_line in text.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with("//") {
                continue;
            }
            let upper = line.to_ascii_uppercase();
            if upper.starts_with("FILE ") {
                file_name = parse_cue_file_name(line);
                file_type = line
                    .split_whitespace()
                    .last()
                    .unwrap_or("")
                    .trim_matches('"')
                    .to_string();
            } else if upper.starts_with("TRACK ") {
                let mut parts = line.split_whitespace();
                let _ = parts.next();
                let number: u8 = parts.next().and_then(|n| n.parse().ok()).ok_or_else(|| {
                    DiskRipperError::InvalidData(format!("bad TRACK line: {}", line))
                })?;
                let mode = parts.next().unwrap_or("").to_string();
                tracks.push(CueTrack {
                    number,
                    mode,
                    index01: None,
                });
            } else if (upper.starts_with("INDEX 01")
                || upper.starts_with("INDEX 1\t")
                || upper.starts_with("INDEX 01\t"))
                && let Some(track) = tracks.last_mut()
                && let Some(t) = line.split_whitespace().last()
                && t.contains(':')
            {
                track.index01 = Some(t.to_string());
            }
        }

        if tracks.is_empty() {
            return Err(DiskRipperError::InvalidData(
                "cue sheet contains no TRACK entries".to_string(),
            ));
        }

        Ok(CueSheet {
            file: file_name,
            file_type,
            tracks,
        })
    }

    /// Parse a CloneCD CCD sidecar's text: count `[Track N]` sections and
    /// collect their `Mode=` values.
    pub fn parse_ccd_text(text: &str) -> Result<CcdInfo, DiskRipperError> {
        let mut modes: Vec<String> = Vec::new();
        let mut in_track = false;
        for raw_line in text.lines() {
            let line = raw_line.trim();
            if line.starts_with('[') && line.ends_with(']') {
                in_track = line[1..line.len() - 1]
                    .trim()
                    .to_ascii_lowercase()
                    .starts_with("track");
                continue;
            }
            if in_track
                && let Some((key, value)) = line.split_once('=')
                && key.trim().eq_ignore_ascii_case("Mode")
            {
                modes.push(value.trim().to_string());
                in_track = false;
            }
        }
        Ok(CcdInfo {
            track_count: modes.len(),
            track_modes: modes,
        })
    }
}

impl Default for ImageFormatReader {
    fn default() -> Self {
        Self::new()
    }
}

fn parse_cue_file_name(line: &str) -> String {
    // FILE "name with spaces.bin" BIN  |  FILE name.bin BIN
    let rest = line[4..].trim_start();
    if let Some(stripped) = rest.strip_prefix('"')
        && let Some(end) = stripped.find('"')
    {
        return stripped[..end].to_string();
    }
    rest.split_whitespace().next().unwrap_or("").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_nrg_magic() {
        assert_eq!(
            ImageFormatReader::detect_from_bytes(b"NER0\x00\x01\x02\x03"),
            Some(ImageFormat::NrG)
        );
        assert!(ImageFormatReader::is_nrg_header(b"NER0xxxx"));
        assert!(!ImageFormatReader::is_nrg_header(b"ISOxxxx"));
    }

    #[test]
    fn detect_iso_signature() {
        let mut header = vec![0u8; 0x9000];
        header[0x8001..0x8006].copy_from_slice(b"CD001");
        assert_eq!(
            ImageFormatReader::detect_from_bytes(&header),
            Some(ImageFormat::Iso)
        );
    }

    #[test]
    fn detect_by_extension() {
        assert_eq!(
            ImageFormatReader::detect_from_extension(Path::new("game.mds")),
            Some(ImageFormat::MdfMds)
        );
        assert_eq!(
            ImageFormatReader::detect_from_extension(Path::new("rip.ccd")),
            Some(ImageFormat::CcdImgSub)
        );
        assert_eq!(
            ImageFormatReader::detect_from_extension(Path::new("disc.cue")),
            Some(ImageFormat::BinCue)
        );
        assert_eq!(
            ImageFormatReader::detect_from_extension(Path::new("notes.txt")),
            None
        );
    }

    #[test]
    fn detect_ccd_and_cue_headers() {
        assert_eq!(
            ImageFormatReader::detect_from_bytes(b"[CloneCD]\nVersion=1\n"),
            Some(ImageFormat::CcdImgSub)
        );
        assert_eq!(
            ImageFormatReader::detect_from_bytes(b"FILE \"disc.bin\" BINARY\n"),
            Some(ImageFormat::BinCue)
        );
    }

    #[test]
    fn parse_cue_sheet() {
        let cue = "FILE \"game disc.bin\" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:00:00\n  TRACK 02 AUDIO\n    INDEX 01 10:20:30\n";
        let sheet = ImageFormatReader::parse_cue_text(cue).unwrap();
        assert_eq!(sheet.file, "game disc.bin");
        assert_eq!(sheet.file_type, "BINARY");
        assert_eq!(sheet.tracks.len(), 2);
        assert_eq!(sheet.tracks[0].number, 1);
        assert_eq!(sheet.tracks[0].mode, "MODE2/2352");
        assert_eq!(sheet.tracks[0].index01.as_deref(), Some("00:00:00"));
        assert_eq!(sheet.tracks[1].index01.as_deref(), Some("10:20:30"));
    }

    #[test]
    fn parse_cue_without_tracks_errors() {
        assert!(ImageFormatReader::parse_cue_text("FILE \"x.bin\" BINARY\n").is_err());
    }

    #[test]
    fn parse_ccd_sections() {
        let ccd = "[CloneCD]\nVersion=1\n[Disc]\nTocEntries=2\n[Track 1]\nMode=1\nLength=100\n[Track 2]\nMode=2\n";
        let info = ImageFormatReader::parse_ccd_text(ccd).unwrap();
        assert_eq!(info.track_count, 2);
        assert_eq!(info.track_modes, vec!["1".to_string(), "2".to_string()]);
    }
}
