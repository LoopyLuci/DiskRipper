use std::io;
use std::path::Path;

use diskripper_hardware::backend::Backend;
use diskripper_hardware::error::HardwareError;
use diskripper_hardware::hardware::Hardware;
use diskripper_hardware::mock::MockBackend;
use diskripper_hardware::types::{
    BackendKind, Capacity, DeviceInfo, DriveStatus, MediaKind, Sense, StartStop, Toc,
};

fn mock_hardware() -> Hardware {
    Hardware::with_backend(Box::new(MockBackend::new())).expect("mock hardware probes")
}

#[test]
fn mock_hardware_enumerates_three_drives() {
    let hw = mock_hardware();
    let drives = hw.drives();
    assert_eq!(drives.len(), 3);
    assert!(hw.find("/dev/sr0").is_some());
    assert!(hw.find("/dev/sr2").is_some());
    assert!(hw.find("/dev/does-not-exist").is_none());
}

#[test]
fn mock_cd_has_audio_tracks_and_capacity() {
    let hw = mock_hardware();
    let drive = hw.find("/dev/sr0").unwrap();
    assert_eq!(drive.status, DriveStatus::Ready);
    assert_eq!(drive.media.as_ref().unwrap().kind, MediaKind::CdRom);
    assert_eq!(drive.media.as_ref().unwrap().tracks, 12);
    assert_eq!(drive.last_lba, Some(333_149));
    assert!(drive.capabilities.can_read());
    assert!(drive.capabilities.eject);
    assert!(drive.capabilities.set_speed);
}

#[test]
fn controller_reads_toc_and_pvd() {
    let hw = mock_hardware();
    let ctrl = hw.controller("/dev/sr0").unwrap();

    let toc = ctrl.read_toc().unwrap();
    assert_eq!(toc.tracks.len(), 12);
    assert_eq!(toc.tracks.first().unwrap().number, 1);
    assert_eq!(toc.tracks.last().unwrap().number, 12);
    assert_eq!(toc.lead_out_lba, Some(333_150));

    let data_ctrl = hw.controller("/dev/sr1").unwrap();
    let pvd = data_ctrl.read_sectors(16, 1, 2048, false).unwrap();
    assert_eq!(&pvd.data[1..6], b"CD001");
    assert_eq!(&pvd.data[40..53], b"DEMO DATA DVD");
}

#[test]
fn controller_control_operations_succeed_on_mock() {
    let hw = mock_hardware();
    let ctrl = hw.controller("/dev/sr1").unwrap();
    ctrl.set_speed(24).unwrap();
    ctrl.eject().unwrap();
    ctrl.load().unwrap();
    ctrl.start().unwrap();
    ctrl.stop().unwrap();
    assert!(ctrl.request_sense().unwrap().is_none());
}

#[test]
fn controller_rejects_unsupported_eject() {
    struct NoEject(MockBackend);

    impl Backend for NoEject {
        fn kind(&self) -> BackendKind {
            self.0.kind()
        }
        fn name(&self) -> &'static str {
            self.0.name()
        }
        fn enumerate(&self) -> Result<Vec<DeviceInfo>, HardwareError> {
            self.0.enumerate()
        }
        fn test_unit_ready(&self, path: &Path) -> Result<bool, HardwareError> {
            self.0.test_unit_ready(path)
        }
        fn read_capacity(&self, path: &Path) -> Result<Capacity, HardwareError> {
            self.0.read_capacity(path)
        }
        fn read_toc(&self, path: &Path) -> Result<Toc, HardwareError> {
            self.0.read_toc(path)
        }
        fn read_sectors(
            &self,
            path: &Path,
            lba: u64,
            count: u32,
            sector_size: u32,
            raw: bool,
        ) -> Result<Vec<u8>, HardwareError> {
            self.0.read_sectors(path, lba, count, sector_size, raw)
        }
        fn set_speed(&self, path: &Path, speed: u16) -> Result<(), HardwareError> {
            self.0.set_speed(path, speed)
        }
        fn start_stop(&self, path: &Path, action: StartStop) -> Result<(), HardwareError> {
            self.0.start_stop(path, action)
        }
        fn request_sense(&self, path: &Path) -> Result<Option<Sense>, HardwareError> {
            self.0.request_sense(path)
        }
        fn supports_eject(&self) -> bool {
            false
        }
    }

    let hw = Hardware::with_backend(Box::new(NoEject(MockBackend::new()))).unwrap();
    let drive = hw.find("/dev/sr0").unwrap();
    assert!(!drive.capabilities.eject, "capability must reflect backend");
    let ctrl = hw.controller("/dev/sr0").unwrap();
    match ctrl.eject() {
        Err(HardwareError::Unsupported { .. }) => {}
        other => panic!("expected unsupported eject, got {other:?}"),
    }
}

#[test]
fn diagnostics_are_clean_for_mock() {
    let hw = mock_hardware();
    let diag = hw.diagnose();
    assert_eq!(diag.backend, BackendKind::Mock);
    assert_eq!(diag.error_count(), 0, "checks: {:?}", diag.checks);
    assert!(!diag.has_blockers());
    assert!(!diag.lines().is_empty());
}

#[test]
fn diagnostics_report_missing_devices_without_panicking() {
    // Build a hardware with an empty backend instead.
    struct Empty;
    impl Backend for Empty {
        fn kind(&self) -> BackendKind {
            BackendKind::None
        }
        fn name(&self) -> &'static str {
            "empty"
        }
        fn enumerate(&self) -> Result<Vec<DeviceInfo>, HardwareError> {
            Ok(Vec::new())
        }
        fn test_unit_ready(&self, _p: &Path) -> Result<bool, HardwareError> {
            Ok(false)
        }
        fn read_capacity(&self, _p: &Path) -> Result<Capacity, HardwareError> {
            Err(HardwareError::DeviceNotFound {
                path: "/dev/sr0".into(),
            })
        }
        fn read_toc(&self, _p: &Path) -> Result<Toc, HardwareError> {
            Err(HardwareError::DeviceNotFound {
                path: "/dev/sr0".into(),
            })
        }
        fn read_sectors(
            &self,
            _p: &Path,
            _lba: u64,
            _c: u32,
            _s: u32,
            _raw: bool,
        ) -> Result<Vec<u8>, HardwareError> {
            Err(HardwareError::DeviceNotFound {
                path: "/dev/sr0".into(),
            })
        }
        fn set_speed(&self, _p: &Path, _s: u16) -> Result<(), HardwareError> {
            Ok(())
        }
        fn start_stop(&self, _p: &Path, _a: StartStop) -> Result<(), HardwareError> {
            Ok(())
        }
        fn request_sense(&self, _p: &Path) -> Result<Option<Sense>, HardwareError> {
            Ok(None)
        }
    }

    let hw = Hardware::with_backend(Box::new(Empty)).unwrap();
    let diag = hw.diagnose();
    assert!(diag.error_count() > 0);
    assert!(diag.has_blockers());
}

#[test]
fn permission_error_has_remediation_hint() {
    let permission_error = if cfg!(windows) {
        io::Error::from_raw_os_error(5) // ERROR_ACCESS_DENIED
    } else {
        io::Error::from_raw_os_error(13) // EACCES
    };
    let err = HardwareError::from_io("/dev/sr0", permission_error);
    assert!(err.is_permission_error());
    let text = err.to_string();
    assert!(text.contains("permission"), "{text}");
    assert!(err.user_message().to_lowercase().contains("permission"));
}

#[test]
fn sense_errors_are_actionable() {
    let err = HardwareError::from_sense(
        "/dev/sr0",
        "read toc",
        &Sense {
            valid: true,
            key: 0x06,
            asc: 0x3C,
            ascq: 0x02,
            info: 0,
        },
        "fallback",
    );
    match err {
        HardwareError::Command { hint, .. } => {
            assert!(hint.contains("unreadable sector"), "{hint}");
        }
        other => panic!("expected command error, got {other:?}"),
    }
}

#[test]
fn refresh_preserves_mock_state_and_reports_probe_time() {
    let hw = mock_hardware();
    let before = hw.probed_at();
    hw.refresh().unwrap();
    assert_eq!(hw.drives().len(), 3);
    assert!(hw.probed_at() >= before);
}
