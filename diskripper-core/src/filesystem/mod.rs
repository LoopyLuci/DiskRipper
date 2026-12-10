pub mod iso9660;
pub mod raw_io;
pub mod reader;
pub mod recovery;
pub mod udf;
pub mod verify;

#[cfg(target_os = "windows")]
pub mod native_win;

#[cfg(target_os = "linux")]
pub mod linux_sg;

#[cfg(target_os = "macos")]
pub mod macos_iokit;

pub use iso9660::Iso9660Reader;
pub use raw_io::{RawDiscError, RawDiscReader};
pub use recovery::{
    ReadConfig, ReadResult, calculate_checksum, read_large_range, read_sectors_with_retry,
    verify_checksum,
};
pub use udf::UdfReader;
pub use verify::{VerificationResult, verify_audio_accuracy, verify_disc_image, verify_file_rip};

#[cfg(target_os = "windows")]
pub use native_win::{
    BadSectorConfig, DiscFilesystem, DiscTypeInfo, NativeDriveHandle, ThreadSafeDriveHandle,
    TocTrack, detect_disc_type, read_sectors_with_recovery,
};

#[cfg(target_os = "linux")]
pub use linux_sg::{TocData as LinuxTocData, TocTrack as LinuxTocTrack, is_sg_io_available};

#[cfg(target_os = "macos")]
pub use macos_iokit::{TocData as MacTocData, TocTrack as MacTocTrack, is_iokit_available};

use crate::error::DiskRipperError;
use crate::types::FileEntry;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilesystemType {
    Iso9660,
    Joliet,
    Udf,
    Hfs,
    Hybrid,
    Unknown,
}

pub trait FilesystemReader {
    fn read_volume(&mut self) -> Result<VolumeInfo, DiskRipperError>;
    fn read_directory(&mut self, path: &str) -> Result<Vec<FileEntry>, DiskRipperError>;
    fn read_file(
        &mut self,
        entry: &FileEntry,
        output_path: &std::path::Path,
    ) -> Result<(), DiskRipperError>;
    fn list_files(&mut self) -> Result<Vec<FileEntry>, DiskRipperError>;
}

#[derive(Debug, Clone)]
pub struct VolumeInfo {
    pub volume_id: String,
    pub system_id: String,
    pub volume_size: u64,
    pub block_size: u32,
    pub files_used: u64,
    pub fs_type: FilesystemType,
}

pub fn detect_filesystem(data: &[u8]) -> FilesystemType {
    // ISO 9660 primary volume descriptor at sector 16 (LBA 16)
    if data.len() > 0x8010 {
        let sig = &data[0x8001..0x8006];
        if sig == b"CD001" {
            // Check for Joliet (supplementary volume descriptor at sector 17)
            if data.len() > 0x8810 && &data[0x8801..0x8806] == b"CD001" {
                // Escape sequences field is at offset 0x58 within the SVD (absolute 0x8858)
                if data.len() > 0x885B {
                    let escape = &data[0x8858..0x885B];
                    if escape.starts_with(&[0x25, 0x2F]) {
                        return FilesystemType::Joliet;
                    }
                }
            }
            // Check for HFS hybrid
            if data.len() > 0x438 && &data[0x400..0x402] == b"HX" {
                return FilesystemType::Hybrid;
            }
            return FilesystemType::Iso9660;
        }

        // UDF signature at sector 16 (NSR02/NSR03)
        if sig == b"NSR02" || sig == b"NSR03" {
            return FilesystemType::Udf;
        }
    }

    // HFS signature at sector 1 (offset 0x400) or sector 2 (Apple partition map)
    if data.len() > 0x438 && (&data[0x400..0x402] == b"HX" || &data[0x400..0x402] == b"HO") {
        return FilesystemType::Hfs;
    }
    if data.len() > 0x200 && &data[0x200..0x202] == b"PM" {
        return FilesystemType::Hfs;
    }

    FilesystemType::Unknown
}
