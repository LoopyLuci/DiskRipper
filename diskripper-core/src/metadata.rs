//! CD-Text extraction and MusicBrainz/freedb metadata lookup.
//!
//! CD-Text is a storage format for album/track metadata stored in the R-W subchannels
//! of a compact disc. This module extracts CD-Text data and provides metadata lookup
//! from online databases.

use std::collections::HashMap;

use tracing::info;

use crate::error::DiskRipperError;

/// CD-Text pack types
pub const CDTEXT_PACK_TITLE: u8 = 0x80;
pub const CDTEXT_PACK_PERFORMER: u8 = 0x81;
pub const CDTEXT_PACK_SONGWRITER: u8 = 0x82;
pub const CDTEXT_PACK_COMPOSER: u8 = 0x83;
pub const CDTEXT_PACK_ARRANGER: u8 = 0x84;
pub const CDTEXT_PACK_MESSAGE: u8 = 0x85;
pub const CDTEXT_PACK_DISC_ID: u8 = 0x86;
pub const CDTEXT_PACK_GENRE: u8 = 0x87;
pub const CDTEXT_PACK_TOC_INFO: u8 = 0x88;
pub const CDTEXT_PACK_TOC_INFO2: u8 = 0x89;
pub const CDTEXT_PACK_RESERVED1: u8 = 0x8A;
pub const CDTEXT_PACK_RESERVED2: u8 = 0x8B;
pub const CDTEXT_PACK_RESERVED3: u8 = 0x8C;
pub const CDTEXT_PACK_RESERVED4: u8 = 0x8D;
pub const CDTEXT_PACK_UPC_EAN: u8 = 0x8E;
pub const CDTEXT_PACK_SIZE_INFO: u8 = 0x8F;

/// CD-Text information for a disc
#[derive(Debug, Clone, Default)]
pub struct CdTextInfo {
    pub title: Option<String>,
    pub performer: Option<String>,
    pub songwriter: Option<String>,
    pub composer: Option<String>,
    pub arranger: Option<String>,
    pub message: Option<String>,
    pub disc_id: Option<String>,
    pub genre: Option<String>,
    pub upc_ean: Option<String>,
    /// Per-track titles (track_number -> title)
    pub track_titles: HashMap<u8, String>,
    /// Per-track performers
    pub track_performers: HashMap<u8, String>,
}

impl CdTextInfo {
    /// Get title for a specific track, falling back to disc title
    pub fn get_track_title(&self, track_number: u8) -> Option<&str> {
        self.track_titles
            .get(&track_number)
            .map(|s| s.as_str())
            .or(self.title.as_deref())
    }

    /// Get performer for a specific track, falling back to disc performer
    pub fn get_track_performer(&self, track_number: u8) -> Option<&str> {
        self.track_performers
            .get(&track_number)
            .map(|s| s.as_str())
            .or(self.performer.as_deref())
    }
}

/// CD-Text parser
pub struct CdTextParser;

impl CdTextParser {
    /// Parse CD-Text data from raw subchannel data
    ///
    /// CD-Text data is stored in packs of 18 bytes each.
    /// Each pack contains:
    /// - Pack type (1 byte)
    /// - Track number (1 byte)
    /// - Sequential number (1 byte)
    /// - Character position (1 byte)
    /// - Data (12 bytes)
    /// - CRC (2 bytes)
    pub fn parse(raw_data: &[u8]) -> Result<CdTextInfo, DiskRipperError> {
        if raw_data.len() < 18 {
            return Err(DiskRipperError::InvalidPath(
                "CD-Text data too short".to_string(),
            ));
        }

        let mut info = CdTextInfo::default();
        let num_packs = raw_data.len() / 18;

        for i in 0..num_packs {
            let offset = i * 18;
            let pack = &raw_data[offset..offset + 18];

            let pack_type = pack[0];
            let track_number = pack[1];
            let _sequential = pack[2];
            let _char_position = pack[3];
            let data = &pack[4..16];
            let _crc = &pack[16..18];

            // Decode text (ASCII or null-terminated)
            let text = String::from_utf8_lossy(data)
                .trim_end_matches('\0')
                .trim()
                .to_string();

            if text.is_empty() {
                continue;
            }

            match pack_type {
                CDTEXT_PACK_TITLE => {
                    if track_number == 0 {
                        info.title = Some(text);
                    } else {
                        info.track_titles.insert(track_number, text);
                    }
                }
                CDTEXT_PACK_PERFORMER => {
                    if track_number == 0 {
                        info.performer = Some(text);
                    } else {
                        info.track_performers.insert(track_number, text);
                    }
                }
                CDTEXT_PACK_SONGWRITER => {
                    if track_number == 0 {
                        info.songwriter = Some(text);
                    }
                }
                CDTEXT_PACK_COMPOSER => {
                    if track_number == 0 {
                        info.composer = Some(text);
                    }
                }
                CDTEXT_PACK_ARRANGER => {
                    if track_number == 0 {
                        info.arranger = Some(text);
                    }
                }
                CDTEXT_PACK_MESSAGE => {
                    if track_number == 0 {
                        info.message = Some(text);
                    }
                }
                CDTEXT_PACK_DISC_ID => {
                    if track_number == 0 {
                        info.disc_id = Some(text);
                    }
                }
                CDTEXT_PACK_GENRE => {
                    if track_number == 0 {
                        info.genre = Some(text);
                    }
                }
                CDTEXT_PACK_UPC_EAN if track_number == 0 => {
                    info.upc_ean = Some(text);
                }
                _ => {} // Unknown or reserved pack type
            }
        }

        info!(
            title = ?info.title,
            performer = ?info.performer,
            tracks = info.track_titles.len(),
            "Parsed CD-Text"
        );

        Ok(info)
    }

    /// Extract CD-Text from a CD using SCSI READ CD with subchannel data.
    ///
    /// NOT IMPLEMENTED: the READ CD subchannel transfer (sub-channel type
    /// 0x04 = CD-Text, interleaved pack layout) is not implemented in the
    /// platform disc layers. Returns an error rather than empty metadata
    /// so callers do not mistake "could not read" for "disc has no
    /// CD-Text". Use `parse()` on pack data obtained from a drive/tool
    /// that does support subchannel reads.
    pub fn extract_from_drive(_drive_path: &str) -> Result<CdTextInfo, DiskRipperError> {
        Err(DiskRipperError::UnsupportedDisc(
            "CD-Text subchannel reading is not implemented in the disc layer;              use CdTextParser::parse on pack data from a subchannel-capable reader"
                .to_string(),
        ))
    }
}

/// MusicBrainz metadata lookup
pub struct MusicBrainzLookup;

impl MusicBrainzLookup {
    /// Look up disc metadata by disc ID
    ///
    /// MusicBrainz uses a calculated disc ID to query their database.
    /// The disc ID is based on the number of tracks and their frame offsets.
    pub async fn lookup_disc(_disc_id: &str) -> Result<MusicBrainzRelease, DiskRipperError> {
        // MusicBrainz requires HTTPS; no TLS HTTP client is bundled in
        // this build, so this lookup is de-scoped rather than faked.
        // `calculate_disc_id` is implemented and produces the ID such a
        // client would query at /ws/2/discid/{id}?fmt=json.
        Err(DiskRipperError::UnsupportedDisc(
            "MusicBrainz lookup requires an HTTPS client, which is not bundled;              use CD-Text or the FreeDB/gnudb lookup instead"
                .to_string(),
        ))
    }

    /// Calculate MusicBrainz disc ID from track offsets
    ///
    /// The disc ID is a hash of:
    /// - First track number
    /// - Last track number
    /// - Lead-out offset
    /// - Each track's offset
    pub fn calculate_disc_id(
        first_track: u8,
        last_track: u8,
        lead_out_offset: u32,
        track_offsets: &[u32],
    ) -> String {
        // MusicBrainz disc ID calculation
        // See: https://musicbrainz.org/doc/Disc_ID_Calculation

        let mut input = String::new();
        input.push_str(&format!("{:02}", first_track));
        input.push_str(&format!("{:02}", last_track));
        input.push_str(&format!("{:08X}", lead_out_offset));

        for offset in track_offsets {
            input.push_str(&format!("{:08X}", offset));
        }

        // SHA-1 hash, then base64 encode
        use sha1::{Digest, Sha1};
        let mut hasher = Sha1::new();
        hasher.update(input.as_bytes());
        let hash = hasher.finalize();

        // Convert to base64 and replace special characters
        use base64::Engine as _;
        let base64 = base64::engine::general_purpose::STANDARD.encode(hash);
        base64.replace('+', ".").replace('/', "_").replace('=', "-")
    }
}

/// FreeDB metadata lookup
pub struct FreedbLookup;

impl FreedbLookup {
    /// Look up disc metadata by disc ID.
    ///
    /// A bare disc ID is not enough to query CDDB (the query needs every
    /// track offset and the total time), so this entry point is retained
    /// only for API compatibility and reports that. Use
    /// `lookup_by_offsets`.
    pub async fn lookup_disc(
        _disc_id: &str,
        _category: Option<&str>,
    ) -> Result<FreedbEntry, DiskRipperError> {
        Err(DiskRipperError::UnsupportedDisc(
            "FreeDB lookup needs track offsets; use FreedbLookup::lookup_by_offsets".to_string(),
        ))
    }

    /// Look up an entry on a CDDB/gnudb server over plain HTTP.
    ///
    /// Performs the CDDB protocol: `cddb query` to find the category for
    /// this disc ID, then `cddb read` to fetch the entry (title/artist,
    /// year, genre, track titles). `host`/`port` are parameters so tests
    /// can point this at a local fake server; production callers use
    /// `gnudb.org:80`.
    pub fn lookup_by_offsets(
        host: &str,
        port: u16,
        disc_id: &str,
        track_offsets: &[u32],
        total_seconds: u32,
        category: Option<&str>,
    ) -> Result<FreedbEntry, DiskRipperError> {
        if track_offsets.is_empty() {
            return Err(DiskRipperError::UnsupportedDisc(
                "FreeDB lookup needs at least one track offset".to_string(),
            ));
        }
        let offsets = track_offsets
            .iter()
            .map(|o| o.to_string())
            .collect::<Vec<_>>()
            .join("+");
        let query_path = format!(
            "/~cddb/cddb.cgi?cmd=cddb+query+{}+{}+{}+{}&hello=diskripper+localhost+1.0&proto=1",
            disc_id,
            track_offsets.len(),
            offsets,
            total_seconds
        );
        let query_response = http_get(host, port, &query_path)?;
        let found_category = parse_cddb_query_response(&query_response, category)?;

        let read_path = format!(
            "/~cddb/cddb.cgi?cmd=cddb+read+{}+{}&hello=diskripper+localhost+1.0&proto=1",
            found_category, disc_id
        );
        let read_response = http_get(host, port, &read_path)?;
        parse_cddb_read_response(&read_response)
    }

    /// Calculate FreeDB disc ID
    ///
    /// FreeDB disc ID is a hash of the track offsets and total length.
    pub fn calculate_disc_id(track_offsets: &[u32], total_length_seconds: u32) -> String {
        // FreeDB disc ID calculation
        // See: https://ftp.freedb.org/pub/freedb/latest/CDDBPROTO

        let mut sum: u32 = 0;
        for offset in track_offsets {
            let mut n = *offset;
            while n > 0 {
                sum += n % 10;
                n /= 10;
            }
        }

        // CDDB disc ID layout: (checksum << 24) | (total_seconds << 8) | ntracks
        let disc_id =
            ((sum % 0xFF) << 24) | (total_length_seconds << 8) | (track_offsets.len() as u32);

        format!("{:08x}", disc_id)
    }
}

/// Minimal HTTP/1.0 GET over TcpStream (CDDB services are plain HTTP).
/// Reads the full response and returns the body after the header block.
fn http_get(host: &str, port: u16, path: &str) -> Result<String, DiskRipperError> {
    use std::io::{Read, Write};
    use std::net::TcpStream;
    use std::time::Duration;

    let mut stream = TcpStream::connect((host, port))
        .map_err(|e| DiskRipperError::Io(format!("connect {}:{}: {}", host, port, e)))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .map_err(|e| DiskRipperError::Io(e.to_string()))?;
    stream
        .set_write_timeout(Some(Duration::from_secs(10)))
        .map_err(|e| DiskRipperError::Io(e.to_string()))?;

    let request = format!(
        "GET {} HTTP/1.0\r\nHost: {}:{}\r\nUser-Agent: DiskRipper/1.0\r\n\r\n",
        path, host, port
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|e| DiskRipperError::Io(format!("write request: {}", e)))?;

    let mut raw = String::new();
    stream
        .read_to_string(&mut raw)
        .map_err(|e| DiskRipperError::Io(format!("read response: {}", e)))?;

    Ok(match raw.find("\r\n\r\n") {
        Some(idx) => raw[idx + 4..].to_string(),
        None => raw,
    })
}

/// Parse a CDDB `cddb query` response and pick a category.
///
/// Handles: `200 <cat>...` (multiple categories, first or requested),
/// `210 <cat> <id> ...` (exact match), `211` (multiple exact matches,
/// category/discid on following lines) and `202` (no match).
fn parse_cddb_query_response(
    body: &str,
    requested: Option<&str>,
) -> Result<String, DiskRipperError> {
    let mut lines = body.lines();
    let first = lines.next().unwrap_or("").trim();
    let mut parts = first.split_whitespace();
    let status = parts.next().unwrap_or("");
    match status {
        "200" => {
            let categories: Vec<&str> = parts.collect();
            if let Some(req) = requested
                && categories.contains(&req)
            {
                return Ok(req.to_string());
            }
            categories
                .first()
                .map(|c| c.to_string())
                .ok_or_else(|| DiskRipperError::Io("empty CDDB query response".to_string()))
        }
        "210" => parts
            .next()
            .map(|c| c.to_string())
            .ok_or_else(|| DiskRipperError::Io("missing category in CDDB response".to_string())),
        "211" => {
            // Following lines are "<category> <discid> <title>".
            for line in lines {
                let mut p = line.split_whitespace();
                if let Some(cat) = p.next() {
                    return Ok(cat.to_string());
                }
            }
            Err(DiskRipperError::Io("empty CDDB 211 response".to_string()))
        }
        "202" => Err(DiskRipperError::UnsupportedDisc(
            "no gnudb/FreeDB entry for this disc".to_string(),
        )),
        other => Err(DiskRipperError::Io(format!(
            "unexpected CDDB query status '{}': {}",
            other, first
        ))),
    }
}

/// Parse a CDDB `cddb read` response into a FreedbEntry.
fn parse_cddb_read_response(body: &str) -> Result<FreedbEntry, DiskRipperError> {
    let dtitle = extract_cddb_field(body, "DTITLE").unwrap_or_default();
    let (artist, title) = match dtitle.split_once(" / ") {
        Some((artist, album)) => (artist.trim().to_string(), album.trim().to_string()),
        None => (String::new(), dtitle.trim().to_string()),
    };
    let year = extract_cddb_field(body, "DYEAR").and_then(|y| y.trim().parse::<u32>().ok());
    let genre = extract_cddb_field(body, "DGENRE").map(|g| g.trim().to_string());
    let track_count = body
        .lines()
        .filter(|l| {
            l.starts_with("TTITLE") && l[6..].chars().next().is_some_and(|c| c.is_ascii_digit())
        })
        .count() as u8;

    if title.is_empty() {
        return Err(DiskRipperError::Io("CDDB entry has no DTITLE".to_string()));
    }
    Ok(FreedbEntry {
        title,
        artist,
        genre,
        year,
        track_count,
    })
}

fn extract_cddb_field<'a>(body: &'a str, key: &str) -> Option<&'a str> {
    body.lines()
        .filter_map(|l| l.split_once('='))
        .find(|(k, _)| *k == key)
        .map(|(_, v)| v)
}

/// Combined metadata provider that tries multiple sources
pub struct MetadataProvider;

impl MetadataProvider {
    /// Look up metadata from all available sources
    ///
    /// Tries in order:
    /// 1. CD-Text (from disc)
    /// 2. MusicBrainz (online)
    /// 3. FreeDB (online)
    pub async fn lookup_metadata(
        cdtext: Option<&CdTextInfo>,
        disc_id: &str,
    ) -> Result<DiscMetadata, DiskRipperError> {
        // First try CD-Text
        if let Some(cdtext) = cdtext
            && (cdtext.title.is_some() || !cdtext.track_titles.is_empty())
        {
            return Ok(DiscMetadata {
                title: cdtext.title.clone(),
                artist: cdtext.performer.clone(),
                genre: cdtext.genre.clone(),
                year: None,
                track_count: cdtext.track_titles.len() as u8,
                source: "CD-Text".to_string(),
            });
        }

        // Try MusicBrainz
        if let Ok(release) = MusicBrainzLookup::lookup_disc(disc_id).await {
            return Ok(DiscMetadata {
                title: Some(release.title),
                artist: release.artist,
                genre: None,
                year: release.year,
                track_count: release.track_count,
                source: "MusicBrainz".to_string(),
            });
        }

        Err(DiskRipperError::Io("No metadata found".to_string()))
    }

    /// Like `lookup_metadata`, but with the track offsets/total time a
    /// CDDB query needs. Tries CD-Text, then MusicBrainz (by disc ID,
    /// when the caller computed one), then gnudb over HTTP.
    pub async fn lookup_metadata_with_offsets(
        cdtext: Option<&CdTextInfo>,
        musicbrainz_disc_id: Option<&str>,
        track_offsets: &[u32],
        total_seconds: u32,
    ) -> Result<DiscMetadata, DiskRipperError> {
        if let Some(cdtext) = cdtext
            && (cdtext.title.is_some() || !cdtext.track_titles.is_empty())
        {
            let track_count = if cdtext.track_titles.is_empty() {
                track_offsets.len() as u8
            } else {
                cdtext.track_titles.len() as u8
            };
            return Ok(DiscMetadata {
                title: cdtext.title.clone(),
                artist: cdtext.performer.clone(),
                genre: cdtext.genre.clone(),
                year: None,
                track_count,
                source: "CD-Text".to_string(),
            });
        }

        if let Some(disc_id) = musicbrainz_disc_id
            && let Ok(release) = MusicBrainzLookup::lookup_disc(disc_id).await
        {
            return Ok(DiscMetadata {
                title: Some(release.title),
                artist: release.artist,
                genre: None,
                year: release.year,
                track_count: release.track_count,
                source: "MusicBrainz".to_string(),
            });
        }

        if !track_offsets.is_empty() {
            let disc_id = FreedbLookup::calculate_disc_id(track_offsets, total_seconds);
            if let Ok(entry) = FreedbLookup::lookup_by_offsets(
                "gnudb.org",
                80,
                &disc_id,
                track_offsets,
                total_seconds,
                None,
            ) {
                return Ok(DiscMetadata {
                    title: Some(entry.title),
                    artist: Some(entry.artist),
                    genre: entry.genre,
                    year: entry.year,
                    track_count: entry.track_count,
                    source: "FreeDB".to_string(),
                });
            }
        }

        Err(DiskRipperError::Io("No metadata found".to_string()))
    }
}

/// Combined disc metadata
#[derive(Debug, Clone)]
pub struct DiscMetadata {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub genre: Option<String>,
    pub year: Option<u32>,
    pub track_count: u8,
    pub source: String,
}

/// MusicBrainz release information
#[derive(Debug, Clone)]
pub struct MusicBrainzRelease {
    pub title: String,
    pub artist: Option<String>,
    pub year: Option<u32>,
    pub track_count: u8,
}

/// FreeDB entry information
#[derive(Debug, Clone)]
pub struct FreedbEntry {
    pub title: String,
    pub artist: String,
    pub genre: Option<String>,
    pub year: Option<u32>,
    pub track_count: u8,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cdtext_parse() {
        // Create a minimal CD-Text pack for title
        let mut data = vec![0u8; 18];
        data[0] = CDTEXT_PACK_TITLE;
        data[1] = 0; // Track 0 = disc title
        let title = b"Test Album";
        data[4..4 + title.len()].copy_from_slice(title);

        let info = CdTextParser::parse(&data).unwrap();
        assert_eq!(info.title, Some("Test Album".to_string()));
    }

    #[test]
    fn test_cdtext_track_title() {
        let mut data = vec![0u8; 36]; // Two packs
        // Disc title
        data[0] = CDTEXT_PACK_TITLE;
        data[1] = 0;
        let title = b"Album Name";
        data[4..4 + title.len()].copy_from_slice(title);
        // Track 1 title
        data[18] = CDTEXT_PACK_TITLE;
        data[19] = 1; // Track 1
        let track_title = b"Track One";
        data[22..22 + track_title.len()].copy_from_slice(track_title);

        let info = CdTextParser::parse(&data).unwrap();
        assert_eq!(info.title, Some("Album Name".to_string()));
        assert_eq!(info.track_titles.get(&1), Some(&"Track One".to_string()));
        assert_eq!(info.get_track_title(1), Some("Track One"));
        assert_eq!(info.get_track_title(2), Some("Album Name")); // Fallback
    }

    #[test]
    fn test_freedb_disc_id() {
        // Digit sums: 150->6, 2000->2, 4000->4 = 12 (0x0c);
        // layout (checksum<<24)|(seconds<<8)|ntracks = 0c007803.
        let offsets = vec![150, 2000, 4000];
        let disc_id = FreedbLookup::calculate_disc_id(&offsets, 120);
        assert_eq!(disc_id, "0c007803");
    }

    #[test]
    fn test_parse_cddb_query_200() {
        assert_eq!(
            parse_cddb_query_response("200 rock pop\n", None).unwrap(),
            "rock"
        );
        assert_eq!(
            parse_cddb_query_response("200 rock pop\n", Some("pop")).unwrap(),
            "pop"
        );
    }

    #[test]
    fn test_parse_cddb_query_210_and_202() {
        assert_eq!(
            parse_cddb_query_response("210 jazz 0c007803 Artist / Album\n", None).unwrap(),
            "jazz"
        );
        assert!(parse_cddb_query_response("202 no match\n", None).is_err());
    }

    #[test]
    fn test_parse_cddb_read_response() {
        let body = "200 OK\nDTITLE=The Artist / The Album\nDYEAR=1999\nDGENRE=Rock\nTTITLE0=One\nTTITLE1=Two\n.\n";
        let entry = parse_cddb_read_response(body).unwrap();
        assert_eq!(entry.artist, "The Artist");
        assert_eq!(entry.title, "The Album");
        assert_eq!(entry.genre.as_deref(), Some("Rock"));
        assert_eq!(entry.year, Some(1999));
        assert_eq!(entry.track_count, 2);
    }

    #[test]
    fn test_freedb_lookup_over_local_http() {
        use std::io::{Read as _, Write as _};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake gnudb");
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().expect("accept");
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let body = if req.contains("cddb+query") {
                    "200 rock\n"
                } else if req.contains("cddb+read") {
                    "200 OK\nDTITLE=Local Artist / Local Album\nDYEAR=2001\nTTITLE0=First\n.\n"
                } else {
                    "400 bad request\n"
                };
                let resp = format!(
                    "HTTP/1.0 200 OK\r\nContent-Type: text/plain\r\n\r\n{}",
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });

        let entry = FreedbLookup::lookup_by_offsets(
            "127.0.0.1",
            port,
            "0c007803",
            &[150, 2000, 4000],
            120,
            None,
        )
        .expect("local gnudb lookup");
        assert_eq!(entry.artist, "Local Artist");
        assert_eq!(entry.title, "Local Album");
        server.join().expect("server thread");
    }
}
