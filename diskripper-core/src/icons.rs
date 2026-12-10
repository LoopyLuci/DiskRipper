//! Professional application icons module.
//!
//! Generates and manages application icons in all required formats:
//! - Windows: ICO (16x16, 32x32, 48x48, 256x256)
//! - macOS: ICNS (16x16, 32x32, 64x64, 128x128, 256x256, 512x512, 1024x1024)
//! - Linux: PNG (16x16, 32x32, 48x48, 128x128, 256x256, 512x512)

use std::path::Path;

use tracing::info;

use crate::error::DiskRipperError;

/// Icon sizes for different platforms
pub const ICON_SIZES: &[u32] = &[16, 32, 48, 128, 256, 512];

/// Icon manager
pub struct IconManager;

impl IconManager {
    /// Generate all required icon formats
    ///
    /// Creates icons in all sizes and formats for the current platform.
    pub fn generate_icons(output_dir: &Path) -> Result<(), DiskRipperError> {
        std::fs::create_dir_all(output_dir).map_err(|e| DiskRipperError::Io(e.to_string()))?;

        info!("Generating application icons...");

        // Generate PNG icons for all sizes
        for &size in ICON_SIZES {
            let png_path = output_dir.join(format!("icon_{}x{}.png", size, size));
            Self::generate_png_icon(&png_path, size)?;
        }

        // Generate platform-specific formats
        #[cfg(target_os = "windows")]
        {
            Self::generate_ico(output_dir)?;
        }

        #[cfg(target_os = "macos")]
        {
            Self::generate_icns(output_dir)?;
        }

        info!("Icon generation complete");
        Ok(())
    }

    /// Generate a PNG icon at the specified size
    ///
    /// Creates a simple but professional-looking icon:
    /// - Blue gradient background
    /// - White disc shape in center
    /// - Transparent background option
    fn generate_png_icon(path: &Path, size: u32) -> Result<(), DiskRipperError> {
        // Create a simple BMP-like structure and convert to PNG
        // For now, we'll create a minimal valid PNG

        let width = size;
        let height = size;
        let mut png_data = Vec::new();

        // PNG signature
        png_data.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);

        // IHDR chunk
        let ihdr_data = Self::create_ihdr(width, height);
        Self::write_png_chunk(&mut png_data, b"IHDR", &ihdr_data);

        // IDAT chunk (image data)
        let image_data = Self::create_image_data(width, height);
        let compressed = Self::compress_data(&image_data);
        Self::write_png_chunk(&mut png_data, b"IDAT", &compressed);

        // IEND chunk
        Self::write_png_chunk(&mut png_data, b"IEND", &[]);

        std::fs::write(path, png_data).map_err(|e| DiskRipperError::Io(e.to_string()))?;

        Ok(())
    }

    /// Create IHDR chunk data
    fn create_ihdr(width: u32, height: u32) -> Vec<u8> {
        let mut data = Vec::new();
        data.extend_from_slice(&width.to_be_bytes());
        data.extend_from_slice(&height.to_be_bytes());
        data.push(8); // Bit depth
        data.push(2); // Color type: RGB
        data.push(0); // Compression method
        data.push(0); // Filter method
        data.push(0); // Interlace method
        data
    }

    /// Create RGB image data for the icon
    fn create_image_data(width: u32, height: u32) -> Vec<u8> {
        let mut data = Vec::new();
        let center_x = width as f64 / 2.0;
        let center_y = height as f64 / 2.0;
        let radius = (width.min(height) as f64 / 2.0) * 0.8;

        for y in 0..height {
            data.push(0); // Filter type: None
            for x in 0..width {
                let dx = x as f64 - center_x;
                let dy = y as f64 - center_y;
                let dist = (dx * dx + dy * dy).sqrt();

                if dist <= radius {
                    // Inside the disc - blue gradient
                    let intensity = 1.0 - (dist / radius) * 0.3;
                    let r = (30.0 * intensity) as u8;
                    let g = (100.0 * intensity) as u8;
                    let b = (200.0 * intensity) as u8;
                    data.push(r);
                    data.push(g);
                    data.push(b);
                } else {
                    // Outside - transparent (white for now)
                    data.push(255);
                    data.push(255);
                    data.push(255);
                }
            }
        }

        data
    }

    /// Compress data as a zlib stream (PNG IDAT payload) via flate2.
    fn compress_data(data: &[u8]) -> Vec<u8> {
        use std::io::Write as _;
        let mut encoder =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        if encoder.write_all(data).is_err() {
            return data.to_vec();
        }
        encoder.finish().unwrap_or_else(|_| data.to_vec())
    }

    /// Write a PNG chunk with CRC
    fn write_png_chunk(data: &mut Vec<u8>, chunk_type: &[u8], chunk_data: &[u8]) {
        let length = chunk_data.len() as u32;
        data.extend_from_slice(&length.to_be_bytes());
        data.extend_from_slice(chunk_type);
        data.extend_from_slice(chunk_data);

        // Calculate CRC32
        let mut crc = crc32fast::Hasher::new();
        crc.update(chunk_type);
        crc.update(chunk_data);
        let crc_value = crc.finalize();
        data.extend_from_slice(&crc_value.to_be_bytes());
    }

    /// Generate Windows ICO file (PNG-compressed entries, Vista+ style).
    #[cfg(target_os = "windows")]
    fn generate_ico(output_dir: &Path) -> Result<(), DiskRipperError> {
        let ico_path = output_dir.join("icon.ico");
        let sizes = [16u32, 32, 48, 128, 256];

        let mut pngs: Vec<Vec<u8>> = Vec::new();
        for &size in &sizes {
            pngs.push(Self::create_png_bytes(size, size)?);
        }

        let mut ico_data = Vec::new();
        // ICONDIR header
        ico_data.extend_from_slice(&0u16.to_le_bytes()); // Reserved
        ico_data.extend_from_slice(&1u16.to_le_bytes()); // Type: ICO
        ico_data.extend_from_slice(&(sizes.len() as u16).to_le_bytes());

        // ICONDIRENTRY records: width, height, palette, reserved, planes,
        // bit count, bytesInRes, imageOffset.
        let mut offset = (6 + 16 * sizes.len()) as u32;
        for (size, png) in sizes.iter().zip(pngs.iter()) {
            ico_data.push(*size as u8); // Width (0 means 256)
            ico_data.push(*size as u8); // Height
            ico_data.push(0); // Color palette
            ico_data.push(0); // Reserved
            ico_data.extend_from_slice(&1u16.to_le_bytes()); // Color planes
            ico_data.extend_from_slice(&32u16.to_le_bytes()); // Bits per pixel
            ico_data.extend_from_slice(&(png.len() as u32).to_le_bytes()); // Bytes in resource
            ico_data.extend_from_slice(&offset.to_le_bytes()); // Image offset
            offset += png.len() as u32;
        }

        for png in &pngs {
            ico_data.extend_from_slice(png);
        }

        std::fs::write(&ico_path, ico_data).map_err(|e| DiskRipperError::Io(e.to_string()))?;

        info!("Generated Windows ICO: {}", ico_path.display());
        Ok(())
    }

    /// Generate macOS ICNS file (PNG-based entries only).
    #[cfg(target_os = "macos")]
    fn generate_icns(output_dir: &Path) -> Result<(), DiskRipperError> {
        let icns_path = output_dir.join("icon.icns");

        // (OSType, pixel size); all of these carry PNG data.
        let icon_types: [(u32, u32); 4] = [
            (0x69633037, 128),  // ic07
            (0x69633038, 256),  // ic08
            (0x69633039, 512),  // ic09
            (0x69633130, 1024), // ic10
        ];

        let mut icns_data = Vec::new();
        icns_data.extend_from_slice(b"icns");
        icns_data.extend_from_slice(&0u32.to_be_bytes()); // total length, patched below

        let mut total_length = 8u32; // header size
        for (icon_type, size) in &icon_types {
            let png_data = Self::create_png_bytes(*size, *size)?;
            let chunk_length = png_data.len() as u32 + 8;
            icns_data.extend_from_slice(&icon_type.to_be_bytes());
            icns_data.extend_from_slice(&chunk_length.to_be_bytes());
            icns_data.extend_from_slice(&png_data);
            total_length += chunk_length;
        }

        icns_data[4..8].copy_from_slice(&total_length.to_be_bytes());

        std::fs::write(&icns_path, icns_data).map_err(|e| DiskRipperError::Io(e.to_string()))?;

        info!("Generated macOS ICNS: {}", icns_path.display());
        Ok(())
    }

    /// Create PNG bytes for a given size
    pub fn create_png_bytes(width: u32, height: u32) -> Result<Vec<u8>, DiskRipperError> {
        let mut png_data = Vec::new();

        // PNG signature
        png_data.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);

        // IHDR
        let ihdr_data = Self::create_ihdr(width, height);
        Self::write_png_chunk(&mut png_data, b"IHDR", &ihdr_data);

        // IDAT
        let image_data = Self::create_image_data(width, height);
        let compressed = Self::compress_data(&image_data);
        Self::write_png_chunk(&mut png_data, b"IDAT", &compressed);

        // IEND
        Self::write_png_chunk(&mut png_data, b"IEND", &[]);

        Ok(png_data)
    }
}

/// Generate placeholder icons for development
///
/// Creates simple placeholder icons when the full icon generator is not available.
pub fn generate_placeholder_icons(output_dir: &Path) -> Result<(), DiskRipperError> {
    std::fs::create_dir_all(output_dir).map_err(|e| DiskRipperError::Io(e.to_string()))?;

    for &size in &[32u32, 128, 256, 512] {
        let png_data = IconManager::create_png_bytes(size, size)?;
        let path = output_dir.join(format!("icon_{}x{}.png", size, size));
        std::fs::write(&path, png_data).map_err(|e| DiskRipperError::Io(e.to_string()))?;
    }

    let main_icon = IconManager::create_png_bytes(512, 512)?;
    std::fs::write(output_dir.join("icon.png"), main_icon)
        .map_err(|e| DiskRipperError::Io(e.to_string()))?;

    info!("Generated placeholder icons in {}", output_dir.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read as _;

    #[test]
    fn generated_png_has_valid_zlib_idat() {
        let png = IconManager::create_png_bytes(4, 4).unwrap();
        assert_eq!(&png[0..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
        // Find the IDAT chunk and inflate it.
        let mut pos = 8usize;
        let mut inflated = Vec::new();
        while pos + 8 <= png.len() {
            let len =
                u32::from_be_bytes([png[pos], png[pos + 1], png[pos + 2], png[pos + 3]]) as usize;
            let kind = &png[pos + 4..pos + 8];
            if kind == b"IDAT" {
                let mut dec = flate2::read::ZlibDecoder::new(&png[pos + 8..pos + 8 + len]);
                dec.read_to_end(&mut inflated).unwrap();
            }
            pos += 8 + len + 4;
            if kind == b"IEND" {
                break;
            }
        }
        // 4 rows of (filter byte + 4 RGB pixels).
        assert_eq!(inflated.len(), 4 * (1 + 4 * 3));
    }
}
