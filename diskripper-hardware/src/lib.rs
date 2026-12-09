//! Universal optical hardware library for DiskRipper.
//!
//! The library gives GUI, CLI, and MCP callers one API for enumerating
//! optical drives, reading media metadata (TOC, capacity, volume labels),
//! and controlling a drive (set speed, eject, load, start/stop) without
//! caring which OS or transport is underneath.
//!
//! # Design
//!
//! - [`backend::Backend`] is the platform boundary. Linux implements it
//!   with SG_IO; macOS/Windows ship safe standard-library fallbacks that
//!   report exactly what they support.
//! - [`types::Capabilities`] is probed per device, so an application can
//!   offer only controls that will actually work.
//! - [`Hardware`] is a shareable, refreshable snapshot. Operations go
//!   through a [`hardware::DeviceController`] that validates capabilities
//!   and produces actionable errors.
//! - [`mock::MockBackend`] provides deterministic synthetic media for
//!   tests, demos, and headless environments.
//!
//! # Example
//!
//! ```ignore
//! let hw = diskripper_hardware::Hardware::probe()?;
//! for drive in hw.drives() {
//!     println!("{}: {:?}", drive.name, drive.media.as_ref().map(|m| m.kind));
//! }
//! ```

pub mod backend;
pub mod commands;
pub mod error;
pub mod hardware;
#[cfg(target_os = "linux")]
pub mod linux;
pub mod mock;
pub mod platform;
pub mod types;

pub use error::HardwareError;
pub use hardware::{DeviceController, Hardware, mock_hardware, probe_or_mock};
pub use types::{
    BackendKind, Bus, Capabilities, Capacity, Check, CheckStatus, DeviceInfo, Diagnostics,
    DriveInfo, DriveKind, DriveStatus, MediaInfo, MediaKind, SectorRead, Sense, StartStop, Toc,
    TocTrack,
};
