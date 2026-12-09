# DiskRipper

<div align="center">

**Next generation media backup software with AI-powered content identification**

[![CI](https://github.com/LoopyLuci/DiskRipper/actions/workflows/ci.yml/badge.svg)](https://github.com/LoopyLuci/DiskRipper/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Release](https://img.shields.io/github/v/release/LoopyLuci/DiskRipper)](https://github.com/LoopyLuci/DiskRipper/releases)

[Features](#features) • [Installation](#installation) • [Quick Start](#quick-start) • [Documentation](docs/USER_GUIDE.md) • [MCP Server](packages/mcp-server/README.md)

</div>

---

## Features

### Optical Media Backup
- **CDs** — Audio, data, mixed-mode, Enhanced CD
- **DVDs** — Single/dual layer, DVD-Video
- **Blu-ray** — Single/dual layer, BDMV

### AI-Powered Identification
- **Custom audio fingerprinting** — Identifies music from actual audio (AcoustID replacement)
- **Hybrid ML pipeline** — Combines fingerprinting + classification + metadata
- **Self-learning** — Improves from user feedback
- **Smart organization** — Auto-sorts ripped content into folders

### Cross-Platform
- **Windows** (zip archive with GUI + CLI + MCP server)
- **macOS** (tar.gz archive, plus a .dmg when built with scripts/package.sh)
- **Linux** (tar.gz archive)

### Interfaces
- **GUI** — 100% native desktop app (egui/eframe, no browser engine)
- **CLI** — Full command-line automation with JSON output
- **HTTP API** — First-class REST surface for jobs, hardware, and identification (`diskripper api`)
- **MCP Server** — AI agent integration (Hermes, etc.)

---

## Installation

Release archives (built by `scripts/package.sh` / `scripts/package.ps1`) contain
the GUI app (`DiskRipper`), the CLI (`diskripper`), the MCP server
(`mcp-server/cli.js`), the Windows raw-disc helper (`raw.ps1`), LICENSE and
this README. Download the archive for your platform from
[Releases](https://github.com/LoopyLuci/DiskRipper/releases), unpack it,
and run `./DiskRipper` (GUI), `./diskripper ...` (CLI), or `./diskripper mcp`
(MCP over stdio).

---

## Quick Start

### GUI

1. Insert a disc
2. Open DiskRipper
3. Select your drive
4. Click "Rip"

### CLI

```bash
# List drives
diskripper list-drives

# Rip a disc
diskripper rip --drive D: --output disc.iso

# Extract audio CD
diskripper extract --drive D: --output ./music/

# Batch rip
diskripper batch-rip --drives D:,E: --output-dir ./rips/
```

### HTTP API

```bash
diskripper api --addr 127.0.0.1 --port 47831 --token "$TOKEN"
curl -s http://127.0.0.1:47831/health
curl -s -X POST http://127.0.0.1:47831/v1/hardware/demo -H 'content-type: application/json' -d '{}'
```

Full reference: [docs/API.md](docs/API.md). The API exposes jobs, hardware
control, verification, extraction, batch rips, and ML identification, with
bearer-token auth for non-loopback binds.

### MCP Server

```bash
# The CLI forwards stdio to the bundled MCP server
./diskripper mcp
```

Or run the Node bridge directly:

```json
{
  "mcpServers": {
    "diskripper": {
      "command": "node",
      "args": ["path/to/DiskRipper/packages/mcp-server/cli.js"]
    }
  }
}
```

---

## ML Identification

Identify content from actual audio — no metadata needed.

1. Open the **ML Identify** panel
2. Select a WAV file
3. Click **Identify Content**
4. View results with confidence scores
5. Provide feedback to improve accuracy

**All identification processing is local.** Seed the local database with
`diskripper ml-add --file track.wav --title ... --artist ...` (or the GUI's
"Seed local database" panel) so known tracks are recognised offline.

Not bundled: the online AccurateRip packed-binary database query and the
MusicBrainz HTTPS lookup (local CRC32/disc-ID calculation is implemented;
FreeDB/gnudb lookup over HTTP is implemented).

---

## Building from Source

### Prerequisites
- Rust 1.85+ (edition 2024)
- Node.js 18+ (only for the MCP server in `packages/mcp-server/`)
- PowerShell (only on Windows; the raw-disc helper `scripts/raw.ps1` runs there)
- Linux: X11/Wayland development libraries for the egui GUI

### Build

```bash
# Clone
git clone https://github.com/LoopyLuci/DiskRipper.git
cd DiskRipper

# Build release
cargo build --release -p diskripper-app

# Run
cargo run --release -p diskripper-app
```

---

## Project Structure

```
DiskRipper/
├── diskripper-core/          # Rust backend (50+ modules)
│   ├── src/
│   │   ├── ml/               # ML system (13 modules)
│   │   ├── filesystem/       # Parser modules (ISO 9660, UDF, etc.)
│   │   ├── audio_cd.rs       # Audio CD ripping
│   │   ├── drive.rs          # Drive detection
│   │   ├── rip.rs            # Rip engine
│   │   └── ...
│   └── Cargo.toml
├── diskripper-app/           # Native GUI (egui/eframe)
│   └── src/
│       ├── main.rs           # Entry point
│       └── ui.rs             # Native UI (6 tabs)
├── packages/mcp-server/      # MCP server (Node.js, stdio JSON-RPC)
│   ├── cli.js                # 10 tools bridging to the diskripper CLI
│   └── test.js               # protocol smoke test (npm test)
├── scripts/                  # Build/packaging
├── docs/                     # Documentation
└── .github/workflows/        # CI/CD
```

---

## Architecture

```
┌─────────────────┐     ┌─────────────────┐
│  GUI (egui)     │     │   CLI (clap)    │
└────────┬────────┘     └────────┬────────┘
         │                       │
         └───────────┬───────────┘
                     │
    ┌────────────────┼────────────────┐
    │                │                │
┌───▼───┐      ┌────▼────┐     ┌────▼────┐
│  Rip  │      │   ML    │     │  Drive  │
│Engine │      │Pipeline │     │ Scanner │
└───┬───┘      └────┬────┘     └────┬────┘
    │               │               │
    └───────────────┼───────────────┘
                    │
         ┌──────────▼──────────┐
         │  diskripper-core    │
         │  (50+ modules)      │
         └─────────────────────┘
```

---

## License

MIT License. See [LICENSE](LICENSE).

---

## Support

- **Issues:** https://github.com/LoopyLuci/DiskRipper/issues
- **Wiki:** https://github.com/LoopyLuci/DiskRipper/wiki
- **Documentation:** [docs/USER_GUIDE.md](docs/USER_GUIDE.md)
