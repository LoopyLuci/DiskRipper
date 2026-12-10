use std::io;
use std::path::Path;

/// Returns true if `path` names a raw optical block device rather than a
/// mounted filesystem path or a regular file.
///
/// This is the single source of truth used by the ripper, extractor and disc
/// analyzer so the three never disagree about what a drive path means:
/// - Windows: a drive letter (`D:`, `D:\`) or a raw device path (`\\.\D:`)
/// - Linux: `/dev/sr*`, `/dev/cdrom*`, `/dev/dvd*`
/// - macOS: `/dev/disk*`, `/dev/rdisk*`
pub fn is_raw_device_path(path: &str) -> bool {
    let trimmed = path.trim();
    // Windows raw device path: \\.\D:
    if trimmed.starts_with(r"\\.\") || trimmed.starts_with(r"\\?\") {
        return true;
    }
    // Windows drive letter: "D", "D:" or "D:\"
    let stripped = trimmed.trim_end_matches('\\').trim_end_matches('/');
    if stripped.len() == 1
        && stripped
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic())
    {
        return true;
    }
    if stripped.len() == 2
        && stripped.ends_with(':')
        && stripped
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic())
    {
        return true;
    }
    trimmed.starts_with("/dev/sr")
        || trimmed.starts_with("/dev/cdrom")
        || trimmed.starts_with("/dev/dvd")
        || trimmed.starts_with("/dev/disk")
        || trimmed.starts_with("/dev/rdisk")
}

#[cfg(target_os = "windows")]
fn raw_script_path() -> io::Result<std::path::PathBuf> {
    // 1. Explicit override.
    if let Ok(override_path) = std::env::var("DISKRIPPER_RAW_HELPER") {
        let p = std::path::PathBuf::from(&override_path);
        if p.exists() {
            return Ok(p);
        }
        return Err(io::Error::other(format!(
            "DISKRIPPER_RAW_HELPER points to missing file: {}",
            override_path
        )));
    }
    // 2. Search ancestors of the executable, then of the working directory,
    //    for scripts/raw.ps1 (installed layout) or raw.ps1 next to the exe.
    let mut candidates: Vec<std::path::PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        let mut dir = exe.parent().map(|p| p.to_path_buf());
        for _ in 0..6 {
            match dir {
                Some(d) => {
                    candidates.push(d.join("scripts").join("raw.ps1"));
                    candidates.push(d.join("raw.ps1"));
                    dir = d.parent().map(|p| p.to_path_buf());
                }
                None => break,
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        let mut dir = Some(cwd);
        for _ in 0..6 {
            match dir {
                Some(d) => {
                    candidates.push(d.join("scripts").join("raw.ps1"));
                    candidates.push(d.join("raw.ps1"));
                    dir = d.parent().map(|p| p.to_path_buf());
                }
                None => break,
            }
        }
    }
    for c in &candidates {
        if c.exists() {
            return Ok(c.clone());
        }
    }
    Err(io::Error::other(
        "Windows raw-disc helper raw.ps1 not found next to the executable or in scripts/. \
         Set DISKRIPPER_RAW_HELPER to its full path.",
    ))
}

#[cfg(target_os = "windows")]
fn run_raw_helper(args: &[String]) -> io::Result<std::process::Output> {
    use std::process::Command;
    let script = raw_script_path()?;
    let script_str = script.to_string_lossy().to_string();
    Command::new("powershell")
        .args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
            &script_str,
        ])
        .args(args.iter().map(|s| s.as_str()))
        .output()
        .map_err(|e| io::Error::other(format!("Failed to run PowerShell: {}", e)))
}

#[cfg(target_os = "windows")]
fn decode_helper_output(output: &std::process::Output, what: &str) -> io::Result<Vec<u8>> {
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(io::Error::other(format!("{} failed: {}", what, stderr)));
    }
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if stdout.is_empty() {
        return Ok(Vec::new());
    }
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD
        .decode(&stdout)
        .map_err(|e| io::Error::other(format!("Base64 decode failed: {}", e)))
}

#[cfg(target_os = "windows")]
fn drive_letter(path: &Path) -> String {
    path.to_string_lossy()
        .trim_end_matches('\\')
        .trim_start_matches(r"\\.\")
        .trim_start_matches(r"\\?\")
        .trim_end_matches(':')
        .to_string()
}

#[cfg(target_os = "windows")]
pub fn read_raw_sectors<P: AsRef<Path>>(
    drive_path: P,
    start_sector: u64,
    num_sectors: u32,
    sector_size: u32,
) -> io::Result<Vec<u8>> {
    let path = drive_path.as_ref();
    if !is_raw_device_path(&path.to_string_lossy()) {
        // Regular file: the Windows helper expects a drive/device path, but
        // the API/CLI and tests also verify against regular files. Read them
        // like the Unix implementations instead of treating the path as a drive.
        use std::io::{Read, Seek, SeekFrom};
        let mut file = std::io::BufReader::new(std::fs::File::open(path)?);
        file.seek(SeekFrom::Start(start_sector * sector_size as u64))?;
        let mut buf = vec![0u8; (num_sectors * sector_size) as usize];
        file.read_exact(&mut buf)?;
        return Ok(buf);
    }
    let letter = drive_letter(path);
    let total_bytes = (num_sectors * sector_size) as u64;
    let offset = start_sector * sector_size as u64;
    let args = vec![
        "read".to_string(),
        letter,
        offset.to_string(),
        total_bytes.to_string(),
    ];
    let output = run_raw_helper(&args)?;
    decode_helper_output(&output, "Raw read")
}

#[cfg(target_os = "windows")]
pub fn read_raw_cdda<P: AsRef<Path>>(
    drive_path: P,
    start_sector: u64,
    num_sectors: u32,
) -> io::Result<Vec<u8>> {
    let path = drive_path.as_ref();
    if !is_raw_device_path(&path.to_string_lossy()) {
        return read_raw_sectors(path, start_sector, num_sectors, 2352);
    }
    let letter = drive_letter(path);
    let offset = start_sector * 2352;
    let args = vec![
        "readcdda".to_string(),
        letter,
        offset.to_string(),
        num_sectors.to_string(),
    ];
    let output = run_raw_helper(&args)?;
    decode_helper_output(&output, "CDDA read")
}

#[cfg(target_os = "linux")]
pub fn read_raw_sectors<P: AsRef<Path>>(
    drive_path: P,
    start_sector: u64,
    num_sectors: u32,
    sector_size: u32,
) -> io::Result<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    use std::os::unix::fs::OpenOptionsExt;

    let mut file = std::io::BufReader::new(
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_RDONLY)
            .open(drive_path)?,
    );
    file.seek(SeekFrom::Start(start_sector * sector_size as u64))?;
    let mut buf = vec![0u8; (num_sectors * sector_size) as usize];
    file.read_exact(&mut buf)?;
    Ok(buf)
}

/// Read raw CD-DA (2352-byte) sectors on Linux.
#[cfg(target_os = "linux")]
pub fn read_raw_cdda<P: AsRef<Path>>(
    drive_path: P,
    start_sector: u64,
    num_sectors: u32,
) -> io::Result<Vec<u8>> {
    read_raw_sectors(drive_path, start_sector, num_sectors, 2352)
}

#[cfg(target_os = "macos")]
pub fn read_raw_sectors<P: AsRef<Path>>(
    drive_path: P,
    start_sector: u64,
    num_sectors: u32,
    sector_size: u32,
) -> io::Result<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::io::BufReader::new(std::fs::File::open(drive_path)?);
    file.seek(SeekFrom::Start(start_sector * sector_size as u64))?;
    let mut buf = vec![0u8; (num_sectors * sector_size) as usize];
    file.read_exact(&mut buf)?;
    Ok(buf)
}

/// Read raw CD-DA (2352-byte) sectors on macOS.
#[cfg(target_os = "macos")]
pub fn read_raw_cdda<P: AsRef<Path>>(
    drive_path: P,
    start_sector: u64,
    num_sectors: u32,
) -> io::Result<Vec<u8>> {
    read_raw_sectors(drive_path, start_sector, num_sectors, 2352)
}

#[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
pub fn read_raw_sectors<P: AsRef<Path>>(
    _drive_path: P,
    _start_sector: u64,
    _num_sectors: u32,
    _sector_size: u32,
) -> io::Result<Vec<u8>> {
    Err(io::Error::other(
        "raw sector reading unsupported on this platform",
    ))
}

#[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
pub fn read_raw_cdda<P: AsRef<Path>>(
    _drive_path: P,
    _start_sector: u64,
    _num_sectors: u32,
) -> io::Result<Vec<u8>> {
    Err(io::Error::other(
        "raw CDDA reading unsupported on this platform",
    ))
}

#[cfg(target_os = "windows")]
pub fn get_disc_size<P: AsRef<Path>>(drive_path: P) -> io::Result<u64> {
    let path = drive_path.as_ref();
    if !is_raw_device_path(&path.to_string_lossy()) {
        return std::fs::metadata(path).map(|m| m.len());
    }
    let letter = drive_letter(path);
    let args = vec!["size".to_string(), letter];
    let output = run_raw_helper(&args)?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "Size failed: {}",
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse::<u64>()
        .map_err(|e| io::Error::other(format!("Parse failed: {}", e)))
}

#[cfg(target_os = "linux")]
pub fn get_disc_size<P: AsRef<Path>>(drive_path: P) -> io::Result<u64> {
    use std::io::Seek;
    let mut f = std::io::BufReader::new(std::fs::File::open(drive_path)?);
    f.seek(std::io::SeekFrom::End(0))
}

#[cfg(target_os = "macos")]
pub fn get_disc_size<P: AsRef<Path>>(drive_path: P) -> io::Result<u64> {
    use std::io::Seek;
    let mut f = std::io::BufReader::new(std::fs::File::open(drive_path)?);
    f.seek(std::io::SeekFrom::End(0))
}

#[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
pub fn get_disc_size<P: AsRef<Path>>(_drive_path: P) -> io::Result<u64> {
    Err(io::Error::other("disc size unsupported on this platform"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_device_paths_linux() {
        assert!(is_raw_device_path("/dev/sr0"));
        assert!(is_raw_device_path("/dev/cdrom"));
        assert!(!is_raw_device_path("/media/user/DISC"));
        assert!(!is_raw_device_path("/home/user/disc.iso"));
    }

    #[test]
    fn raw_device_paths_macos() {
        assert!(is_raw_device_path("/dev/disk2"));
        assert!(is_raw_device_path("/dev/rdisk2"));
        assert!(!is_raw_device_path("/Volumes/MY_DISC"));
    }

    #[test]
    fn raw_device_paths_windows_letters() {
        assert!(is_raw_device_path("D:"));
        assert!(is_raw_device_path("D"));
        assert!(is_raw_device_path(r"\\.\D:"));
        assert!(!is_raw_device_path(r"C:\Users\disc.iso"));
    }
}
