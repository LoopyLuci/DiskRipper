# diskripper-hardware

Universal optical hardware abstraction for DiskRipper. One API for
enumerating drives, reading media metadata (TOC, capacity, volume labels),
controlling a drive (speed, eject, load, start/stop), and running
diagnostics — on Linux (SG_IO), with safe standard-library fallbacks on
macOS/Windows, and with a deterministic mock backend for demos and tests.

## Features

- **Backend trait** (`backend::Backend`) — the platform boundary.
- **Linux SG_IO backend** (`linux.rs`) — real raw SCSI commands via
  `/dev/sg*`/`/dev/sr*`, including READ CAPACITY(10/16), READ TOC(01h),
  READ SECTOR(08h/0Bh), REQUEST SENSE(03h), START STOP UNIT(1Bh) and
  SET SPEED(12h).
- **Platform fallbacks** (`platform.rs`) — safe enumeration and capability
  reporting where raw commands are not available.
- **Capabilities per device** — the app offers only controls that will
  actually work, with actionable `Unsupported` errors.
- **Diagnostics** (`hardware::diagnose`) — backend, device access, media,
  permissions, and remediation suggestions.
- **Mock backend** (`mock::MockBackend`) — synthetic CD/DVD/BD discs with
  TOCs, PVDs, capacities and sector data; deterministic and privilege-free.
- **TOC parsing** (`commands.rs`) — multi-session, audio/data tracks,
  lead-out, and SENSE key/ASC/ASCQ decoding with human-readable errors.

## Usage

```rust
use diskripper_hardware::Hardware;

let hardware = Hardware::probe()?;                 // real platform
// let hardware = Hardware::mock();                 // synthetic demo

for drive in hardware.drives() {
    println!("{} — {}", drive.name, drive.summary());
    if let Some(media) = &drive.media {
        println!("  {} — {} sectors", media.kind.as_str(), media.last_lba + 1);
    }
}

let controller = hardware.controller("/dev/sr0")?;
let toc = controller.read_toc()?;
for track in &toc.tracks {
    println!("track {} @ LBA {}", track.number, track.start_lba);
}
let sense = controller.request_sense()?;
controller.set_speed(16)?;
```

## Mock discs

```rust
use diskripper_hardware::mock::{MockBackend, MockDisc};

let backend = MockBackend::with_discs(vec![
    MockDisc::synthetic("/dev/sr0", "Test Drive", "TEST DISC", 255, 2048, vec![(1, 0x04, 0)]),
]);
let hardware = Hardware::with_backend(Box::new(backend))?;
```

`MockBackend::new()` provides the standard demo set: a 74-minute audio CD,
a 4.7 GB data DVD and a 25 GB BD-ROM.

## Testing

```bash
cargo test -p diskripper-hardware
```

The suite covers TOC/PVD parsing, lead-out, SENSE decoding, mock sector
reads, control-operation capability gates, and clean diagnostics with no
real hardware or privileges.

## Errors

`HardwareError` distinguishes unsupported operations, permission problems,
I/O failures and invalid media, each with a user-facing message and
remediation hint. `DeviceController` gates control operations behind the
probed capabilities and never sends a command the transport reported as
unsupported.