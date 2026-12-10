# DiskRipper User Guide

DiskRipper is a cross-platform desktop application for backing up optical media (CDs, DVDs, Blu-rays) with AI-powered content identification and smart organization.

## Table of Contents

1. [Installation](#installation)
2. [Quick Start](#quick-start)
3. [Features](#features)
4. [Using the GUI](#using-the-gui)
5. [Using the CLI](#using-the-cli)
6. [Using the HTTP API](#using-the-http-api)
7. [Optical Hardware](#optical-hardware)
8. [Using the MCP Server](#using-the-mcp-server)
9. [ML Content Identification](#ml-content-identification)
10. [Settings](#settings)
11. [Keyboard Shortcuts](#keyboard-shortcuts)
12. [Troubleshooting](#troubleshooting)
13. [FAQ](#faq)

---

## Installation

Release archives contain the GUI app (`DiskRipper`), the CLI
(`diskripper`), the Windows raw-disc helper (`raw.ps1`), LICENSE and the
README. Build your own with `scripts/package.sh` (Linux/macOS) or
`scripts/package.ps1` (Windows).

### Windows

1. Download the latest zip archive from [GitHub Releases](https://github.com/LoopyLuci/DiskRipper/releases) and unpack it
2. Run `DiskRipper.exe` (GUI) or `diskripper.exe` (CLI). Keep `raw.ps1` next to the executables (or in a `scripts/` folder beside them); set `DISKRIPPER_RAW_HELPER` to override its location

### macOS

1. Download the latest tar.gz (or .dmg, when published) from [GitHub Releases](https://github.com/LoopyLuci/DiskRipper/releases)
2. Unpack and run `./DiskRipper`, or copy it to Applications

### Linux

1. Download the latest tar.gz from [GitHub Releases](https://github.com/LoopyLuci/DiskRipper/releases)
2. Unpack and run `./DiskRipper` (GUI) or `./diskripper ...` (CLI)

---

## Quick Start

1. **Insert a disc** into your optical drive
2. **Open DiskRipper** — the app automatically detects drives
3. **Select your drive** from the Drives panel
4. **Choose output location** in Settings or use the default
5. **Click "Rip"** to create an ISO image, or **"Extract"** to copy files
6. **Wait for completion** — progress shows speed, ETA, and bytes processed

---

## Features

### Disc Support

| Media Type | Read | Verify | Extract |
|------------|------|--------|---------|
| CD-DA (Audio CD) | ✅ | ✅ | ✅ |
| CD-ROM (Data) | ✅ | ✅ | ✅ |
| CD-R / CD-RW | ✅ | ✅ | ✅ |
| DVD-ROM | ✅ | ✅ | ✅ |
| DVD±R / DVD±RW | ✅ | ✅ | ✅ |
| DVD-DL (Dual Layer) | ✅ | ✅ | ✅ |
| Blu-ray (data) | ✅ raw imaging | ✅ | via UDF/mounted files |
| Blu-ray DL | ✅ raw imaging | ✅ | via UDF/mounted files |
| Mixed Mode CD | ✅ (TOC parsing) | ✅ | ✅ |
| Enhanced CD | ✅ (TOC parsing) | ✅ | ✅ via mounted session |
| CD-i | ❌ (not distinguished by TOC alone) | ❌ | ❌ |

### Filesystems Supported

- **ISO 9660** (with Joliet detection and Rock Ridge fields)
- **UDF** (reader for descriptor/file-entry structures)
- **HFS / Hybrid** — detected, extraction not yet supported
- **DVD-Video** — IFO parser module (title/chapter listing); file extraction goes through the disc's ISO/UDF filesystem or the mounted filesystem
- **Blu-ray** — raw imaging and UDF/mounted-file extraction; no BDMV title parser and no decryption/AACS handling

### Audio Formats

- **WAV** (44.1kHz/16-bit/stereo, CD-quality)
- **FLAC** (lossless compression)
- **CUE sheets** (with track timestamps)

---

## Using the GUI

### Drives Panel

The Drives panel shows all detected optical drives and their status.

- **Drive icon** — optical drive detected
- **Disc indicator** — disc is loaded
- **Drive type** — CD, DVD, or Blu-ray
- **Disc info** — type, size, filesystem, tracks

**Actions:**
- Click a drive to select it
- Click "Refresh" to rescan drives
- Click "Analyze" to get detailed disc information

### Hardware Panel

The Hardware panel is the universal optical hardware console. It works with
real drives and with the built-in mock backend, and it exposes the same
information and controls as the library and CLI.

- **Backend** — the active transport (`Linux SG_IO`, mock, or a platform
  fallback). The sidebar shows the live backend name.
- **Drive cards** — model, media label, media type, capacity, bus and status.
- **Device information** — firmware, serial, last LBA, sector size, mount
  point and discovery time.
- **Capabilities** — a live matrix of what the transport supports: TEST UNIT
  READY, READ CAPACITY, TOC, 2048/2352 raw sectors, speed control, eject,
  load, and REQUEST SENSE.
- **Table of contents** — track number, control byte, start LBA and duration
  for every track on the disc.
- **Drive controls** — eject, load, and set speed (1x–52x).
- **Verify image against disc** — compares a ripped image with the physical
  disc sector by sector. Choose 2048-byte mode-1 or raw 2352-byte sectors,
  cap the number of sectors, and read the report (matched/mismatched counts,
  first mismatch LBA, and a pass/fail verdict). A live progress bar shows
  completed sectors and an ETA.
- **Checkpoint and resume** — set a checkpoint path (default:
  `~/.cache/diskripper/verify.state`), tick **Resume**, and the run continues
  from the last saved LBA instead of starting over. A **Cancel** button stops
  between chunks and leaves the last checkpoint intact.
- **Diagnostics** — backend, per-drive access/media checks, and concrete
  remediation suggestions for any errors.

Select a drive card to inspect it. Use **Refresh** to re-enumerate and
**Diagnose** to run the full check. If no drive is visible, enable **Use
mock hardware (synthetic drives)** in Settings and click **Apply & refresh
hardware**; this is useful for demos, CI, and machines without optical
hardware.

**Actions:**
- Click a drive card to select it
- Click **Refresh** to rescan drives
- Click **Diagnose** to run the full self-check
- Choose a speed from the dropdown and click **Apply** to set it
- Click **Verify** after entering an image path

### Jobs Panel

The Jobs panel shows all active and completed jobs.

**Job statuses:**
- 🟡 **Waiting** — queued to start
- 🔵 **Running** — in progress
- 🟢 **Completed** — finished successfully
- 🔴 **Failed** — error occurred
- ⚪ **Cancelled** — user cancelled

**Actions:**
- Filter jobs by status
- Cancel running jobs
- Remove completed jobs from list
- View error details for failed jobs

### Audio CD Panel

Extract individual tracks from audio CDs.

1. Select a drive with an audio CD
2. Click "Load Tracks" to read the TOC
3. Select a track
4. Choose output format (WAV or FLAC)
5. Click "Extract" to save the track

**Features:**
- Automatic track detection
- CD-Text reading (artist, album, track names)
- CUE sheet generation
- Jitter correction for accurate rips

### Verify Panel

Verify ripped images against the original disc.

1. Select a drive with the original disc
2. Browse for the image file to verify
3. Click "Verify" to start comparison

**Verification methods:**
- **CRC32 checksum** — fast, detects data corruption
- **SHA-256 checksum** — cryptographic, detects any changes
- **AccurateRip** — compares against database of known good rips

### ML Identify Panel

Identify content using machine learning.

1. Select an audio file (WAV format)
2. Click "Identify Content"
3. View results: title, artist, album, genre, confidence
4. Provide feedback to improve ML accuracy

**How it works:**
- Custom audio fingerprinting identifies music from actual audio
- Hybrid ML combines fingerprinting + classification + metadata
- Self-learning pipeline improves from your feedback
- All processing is local — no external API dependencies

### Settings Panel

Configure DiskRipper behavior.

**Output Settings:**
- Default output directory
- Auto-organize ripped files

**Reading Settings:**
- Read speed (1x to max)
- Retries on error (0-10)
- Buffer size (1-64 MB)

**Options:**
- Verify checksums after rip
- Eject disc after completion
- Enable audio CD extraction
- Jitter correction (audio CDs)

**Logging:**
- Log level (Trace, Debug, Info, Warn, Error)

**Hardware:**
- Use mock hardware (synthetic drives) — demos, CI, and machines without
  an optical drive; apply and refresh to switch backends
- Verify in raw 2352-byte mode and the default sector cap for GUI
  verification (0 = whole disc); the Hardware tab shows a live progress
  bar, sectors completed, and an ETA, and can checkpoint/resume from a
  file (default `~/.cache/diskripper/verify.state`)

**Behaviour:**
- Close window to background when jobs are running — closing the window
  while a job is running minimizes DiskRipper instead of quitting; jobs
  continue and the window can be restored from the taskbar. The Quit
  button asks for confirmation and stops running jobs when confirmed.

**Theme:**
- Dark or Light appearance

---

## Using the CLI

DiskRipper includes a command-line interface for automation and scripting.

### Commands

```bash
# List all optical drives
diskripper list-drives

# Get drive information
diskripper drive-info <drive_id>

# Rip disc to ISO image
diskripper rip --drive D: --output disc.iso

# Rip with auto-organization
diskripper rip --drive D: --output disc.iso --auto-organize

# Extract files from disc
diskripper extract --drive D: --output ./extracted/

# Verify image against disc
diskripper verify --drive D: --image disc.iso

# List all jobs
diskripper jobs

# Get job status
diskripper job-status <job_id>

# Cancel a job
diskripper cancel-job <job_id>

# Batch rip multiple drives
diskripper batch-rip --drives D:,E: --output-dir ./rips/

# Output as JSON (for automation)
diskripper --json list-drives
```

### Hardware Commands

The `hardware` command group exposes the universal hardware API:

```bash
# List drives and media (add --mock-hardware for synthetic drives)
diskripper --mock-hardware hardware list

# Run the full self-diagnostic
diskripper --mock-hardware hardware diagnose

# Show one drive (id, path, or mount point)
diskripper --mock-hardware hardware info /dev/sr1

# Verify an image against the disc; exits 0 on pass, 1 on mismatch
diskripper --mock-hardware hardware verify \
    --device /dev/sr1 --image dvd.iso \
    [--raw] [--max-sectors 100000] \
    [--state verify.state] [--resume verify.state]
```

`hardware verify` compares the image with the disc sequentially and reports
matched/mismatched sectors, the first mismatching LBA, and whether the image
covers the full disc. Use `--raw` for 2352-byte audio/raw sectors; the
default is 2048-byte mode-1 sectors. Add `--json` to any hardware command
for machine-readable output.

Verification streams progress (percentage, sectors done/total, and an ETA)
to stderr. To survive an interruption or a large-disc run, pass `--state
FILE`: the checkpoint is rewritten about every two seconds with the next LBA
and counters. Re-run the same command with `--resume FILE` to continue from
the checkpoint instead of starting over. The checkpoint records the device,
image size, sector mode, and comparison window, and refuses to resume if any
of those changed. A mismatch is detected after resume exactly as in a fresh
run.

### No-disc self-test and sector dumps

`hardware demo` builds a synthetic 256-sector disc, writes it to a temporary
image, verifies it, tampers with a copy, and verifies that too. It exits 0
only when both outcomes are correct, which makes it a good CI/install check
and works without any optical hardware:

```bash
diskripper --mock-hardware hardware demo
```

`hardware dump` copies a range of sectors from a device to a file for
inspection, forensics, or building a reference image. Use `--sectors 0` for
the whole device (mind the size) and `--raw` for 2352-byte sectors:

```bash
diskripper --mock-hardware hardware dump \
    --device /dev/sr1 --image /tmp/reference.bin --sectors 100
```

### Examples

```bash
# Rip a DVD and auto-organize
diskripper rip --drive E: --output "C:\Rips\movie.iso" --auto-organize

# Extract audio CD to WAV
diskripper extract --drive D: --output "C:\Music\Album/"

# Verify a rip
diskripper verify --drive D: --image "C:\Rips\disc.iso"

# Script: rip all discs
for drive in $(diskripper --json list-drives | jq -r '.[].id'); do
    diskripper rip --drive "$drive" --output "C:\Rips\${drive}.iso"
done
```

---

## Using the HTTP API

The API is built into the CLI (`diskripper api`) and shares the same engine,
job manager, and hardware backend as the GUI and CLI. It is useful for
automation, local services, and agents that prefer HTTP over stdio.

```bash
# Loopback by default; use --token for non-loopback binds
diskripper api --addr 127.0.0.1 --port 47831 --token "$TOKEN"

# Mock hardware for demos/CI (no optical drive needed)
diskripper --mock-hardware api --port 47831
```

`GET /health` and `/openapi.json` are public; all other routes require the
bearer token when one is configured. Start a verification job and poll it:

```bash
curl -X POST http://127.0.0.1:47831/v1/jobs/verify \
  -H "Authorization: Bearer $TOKEN" -H 'content-type: application/json' \
  -d '{"device":"/dev/sr0","image":"/rips/disc.iso","state":"/tmp/disc.state"}'
curl http://127.0.0.1:47831/v1/jobs/<job-id> -H "Authorization: Bearer $TOKEN"
```

Job creation returns a `job_id`; `GET /v1/jobs/{id}` reports live progress
and, on completion, a `result` (verification reports include `valid`,
`complete`, and `first_mismatch`). Partial images fail verification
(`complete:false`, `valid:false`) even when every compared sector matches.
`/v1/hardware/demo` is a no-drive self-test; `/v1/hardware/dump` copies
sectors to a file. `scripts/api_smoke.py` exercises the whole surface.

Full reference: [docs/API.md](API.md).

---

## Using the MCP Server

DiskRipper includes an MCP (Model Context Protocol) server for AI agent integration.

### Setup

The MCP server is automatically registered with Hermes Agent. For other agents, add to your MCP config:

```json
{
  "mcpServers": {
    "diskripper": {
      "command": "node",
      "args": ["/path/to/DiskRipper/packages/mcp-server/cli.js"]
    }
  }
}
```

### Available Tools

| Tool | Description |
|------|-------------|
| `list_drives` | List optical drives (raw device + mount point) |
| `drive_info` | Disc type/filesystem/size/tracks for a drive |
| `rip_disc` | Rip a disc to an image (`verify`, `auto_organize` options) |
| `extract_files` | Extract files from a disc |
| `verify_image` | Verify an image against its source disc |
| `list_jobs` | List recent jobs (persisted across processes) |
| `job_status` | Status/progress of one job |
| `cancel_job` | Cancel a running job |
| `identify_audio` | ML identification of a WAV file |
| `ml_add` | Seed the local music database with a known WAV |
| `hardware_list` | Drives/media through the universal backend (`--mock-hardware`) |
| `hardware_diagnose` | Hardware self-diagnostic with remediation hints |
| `hardware_info` | One drive: model, media, capacity, capabilities, TOC |
| `hardware_verify` | Sector-by-sector verify with `--state`/`--resume` |
| `hardware_demo` | No-drive verification self-test |
| `hardware_dump` | Copy sectors from a device to a file |
| `batch_rip` | Rip several drives sequentially into an output directory |

### Example Agent Usage

```
User: "Rip the disc in drive D:"
Agent: [Calls rip_disc tool]
Agent: "Disc ripped successfully. Job ID: abc-123"

User: "What's the status?"
Agent: [Calls job_status tool]
Agent: "Job abc-123 is 45% complete, running at 12 MB/s"
```

---

## ML Content Identification

### How It Works

1. **Audio Fingerprinting** — Generates compact fingerprints from audio using spectral peak analysis
2. **Hybrid Identification** — Combines fingerprinting + content classification + metadata lookup
3. **Confidence Scoring** — Each identification includes a confidence percentage
4. **Self-Learning** — User feedback improves model accuracy over time

### Supported Content Types

| Type | Identification | Organization |
|------|---------------|--------------|
Identification matches against the local fingerprint/seeded music
database (seed it with `diskripper ml-add` or the GUI's "Seed local
database" panel) and otherwise falls back to signal-based content
classification (type + confidence, no invented title/artist).

### Providing Feedback

When ML identification is incorrect:

1. Open the ML Identify panel
2. View the identification result
3. Enter the correct information
4. Click "Submit Feedback"

Your feedback is used to retrain models, improving accuracy for future identifications.

---

## Settings

### Output Settings

| Setting | Default | Description |
|---------|---------|-------------|
| Default output directory | `~/DiskRipper` | Where ripped files are saved |
| Verify checksums | Enabled | Verify after rip (see Options below) |

### Reading Settings

| Setting | Default | Description |
|---------|---------|-------------|
| Read speed | Maximum | Disc read speed (1x to max) |
| Retries on error | 3 | Number of retry attempts |
| Buffer size | 4 MB | Read buffer size |

### Options

| Setting | Default | Description |
|---------|---------|-------------|
| Verify checksums | Enabled | Verify after rip |
| Eject after rip | Disabled | Auto-eject on completion |
| Audio CD extraction | Enabled | Enable audio CD features |
| Jitter correction | Enabled | Correct audio CD read errors |

---

## Keyboard Shortcuts

| Shortcut | Action |
|----------|--------|
| `Ctrl+R` | Refresh drives |
| `Ctrl+J` | Go to Jobs panel |
| `Ctrl+,` | Go to Settings |

---

## Troubleshooting

### No Drives Detected

1. Ensure the drive is connected and powered on
2. Try refreshing drives (Ctrl+R)
3. Check Device Manager for driver issues
3. On Linux, ensure the user is in the `cdrom` group

### Rip Fails with Read Errors

1. Clean the disc surface
2. Reduce read speed in Settings
3. Increase retries in Settings
4. Enable jitter correction for audio CDs

### Verification Fails

1. The disc may be scratched or damaged
2. Try reducing read speed
3. Clean the disc and retry
4. Some copy-protected discs may not verify correctly

### ML Identification is Inaccurate

1. Provide feedback on incorrect identifications
2. More feedback = better accuracy over time
3. Short clips (< 5 seconds) may be harder to identify

### Application Won't Start

1. Ensure you have the latest version
2. Check the log directory in the app data folder (`logs/` next to the platform data dir)
3. Try running from CLI to see error output

---

## FAQ

**Q: Is DiskRipper free?**
A: Yes, DiskRipper is open source under the MIT license.

**Q: Can I rip copy-protected discs?**
A: DiskRipper can read the data sectors but cannot bypass copy protection. Some discs may not rip correctly.

**Q: Where are ripped files saved?**
A: By default to `~/DiskRipper`. You can change this in Settings.

**Q: How do I rip an audio CD to MP3?**
A: Rip to WAV first, then use a separate encoder (like LAME) to convert to MP3. FLAC output is built-in.

**Q: Can I rip a Blu-ray?**
A: Data Blu-rays can be imaged raw and extracted via UDF/mounted files. There is no BDMV title parser and no decryption/AACS handling, so commercial movie Blu-rays are not ripped as playable titles.

**Q: How does ML identification work offline?**
A: All ML models run locally on your machine. No data is sent to external servers.

**Q: Where is my feedback stored?**
A: Feedback is stored locally in the app data directory (`feedback/`). It is used to retrain models on your machine.

**Q: Can I use DiskRipper from a script?**
A: Yes, use the CLI (`diskripper.exe`) with the `--json` flag for machine-readable output.

---

## Support

- **GitHub Issues:** https://github.com/LoopyLuci/DiskRipper/issues
- **Documentation:** https://github.com/LoopyLuci/DiskRipper/wiki
- **Discord:** [Join our community](https://discord.gg/diskripper)

---

## License

DiskRipper is licensed under the MIT License. See [LICENSE](../LICENSE) for details.

---

*Last updated: September 2026*

For the release gate and packaging steps, see
[RELEASE_CHECKLIST.md](RELEASE_CHECKLIST.md).
