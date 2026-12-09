use std::path::Path;

/// Read a RIFF/WAVE file into mono i16 samples plus its sample rate.
/// Walks RIFF chunks properly (fmt/data), instead of assuming a 44-byte
/// header, so WAVE_FORMAT_EXTENSIBLE and odd chunk sizes work.
pub fn read_wav(path: &Path) -> Result<(Vec<i16>, u32), String> {
    let data = std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    if data.len() < 12 || &data[0..4] != b"RIFF" || &data[8..12] != b"WAVE" {
        return Err("not a RIFF/WAVE file".into());
    }
    let mut sample_rate: u32 = 44100;
    let mut samples: Option<Vec<i16>> = None;
    let mut pos = 12usize;
    while pos + 8 <= data.len() {
        let chunk_id = &data[pos..pos + 4];
        let chunk_size =
            u32::from_le_bytes([data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7]])
                as usize;
        let start = pos + 8;
        let end = (start + chunk_size).min(data.len());
        let chunk = &data[start..end];
        match chunk_id {
            b"fmt " if chunk.len() >= 8 => {
                sample_rate = u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
                if sample_rate == 0 {
                    sample_rate = 44100;
                }
            }
            b"data" => {
                samples = Some(
                    chunk
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|c| i16::from_le_bytes([c[0], c[1]]))
                        .collect(),
                );
            }
            _ => {}
        }
        // Chunks are word-aligned: odd sizes carry one pad byte.
        pos = start + chunk_size + (chunk_size % 2);
    }
    samples
        .filter(|s| !s.is_empty())
        .map(|s| (s, sample_rate))
        .ok_or_else(|| "no data chunk in WAV file".into())
}
