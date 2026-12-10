# DiskRipper MCP Server

A stdio [Model Context Protocol](https://modelcontextprotocol.io) server that
bridges AI agents to the DiskRipper CLI. Plain Node.js (>=18), no dependencies.

## Run

```bash
# from a build of DiskRipper (cargo build --release), or point DISKRIPPER_BIN at it
node packages/mcp-server/cli.js
```

Binary resolution: `$DISKRIPPER_BIN`, then `diskripper` on PATH, then
`target/release/diskripper` (or `target/debug/diskripper`) relative to the repo.

### Run via the CLI

The CLI bundles the MCP server and forwards stdio to it, so the packaged
archive works without Node path juggling:

```bash
./diskripper mcp
```

The CLI looks for `mcp-server/cli.js` next to the executable, then in the
source checkout (`packages/mcp-server/cli.js`), and honors
`DISKRIPPER_MCP` if the script is elsewhere. Logs go to stderr; stdout is
exclusively the JSON-RPC channel.

You can also configure the CLI binary directly as the MCP server:

```json
{
  "mcpServers": {
    "diskripper": {
      "command": "/path/to/diskripper",
      "args": ["mcp"]
    }
  }
}
```
## Client config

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

With a specific binary:

```json
{
  "mcpServers": {
    "diskripper": {
      "command": "node",
      "args": ["/path/to/DiskRipper/packages/mcp-server/cli.js"],
      "env": { "DISKRIPPER_BIN": "/path/to/diskripper" }
    }
  }
}
```

## Tools

| Tool | CLI command | Description |
|------|-------------|-------------|
| `list_drives` | `list-drives --json` | List optical drives (raw device + mount point) |
| `drive_info` | `drive-info <id> --json` | Disc type/filesystem/size/tracks for a drive |
| `rip_disc` | `rip --verify --auto-organize` | Rip a disc image (blocks until done) |
| `extract_files` | `extract` | Extract files from a disc |
| `verify_image` | `verify` | Verify an image against its source disc |
| `list_jobs` | `list-jobs` | Recent jobs (persisted across processes) |
| `job_status` | `job-status <id>` | One job's status/progress |
| `cancel_job` | `cancel-job <id>` | Cancel a running job |
| `identify_audio` | `identify --file` | ML identification of a WAV file |
| `ml_add` | `ml-add --file --title --artist ...` | Seed the local music database |
| `hardware_list` | `hardware list [--mock-hardware]` | Drives and media via the universal backend |
| `hardware_diagnose` | `hardware diagnose [--mock-hardware]` | Full hardware self-check with remediation |
| `hardware_info` | `hardware info <device> [--mock-hardware]` | Drive details, capabilities, TOC count |
| `hardware_verify` | `hardware verify --device --image [--raw] [--max-sectors] [--state --resume]` | Sector-by-sector verification report |
| `hardware_demo` | `hardware demo` | No-drive verification self-test |
| `hardware_dump` | `hardware dump --device --image [--sectors] [--raw]` | Copy sectors to an image file |
| `batch_rip` | `batch-rip --drives a,b --output-dir` | Rip several drives sequentially |

Every tool runs the CLI with `--json`; the parsed JSON is returned both as
text content and as `structuredContent`. A `hardware_verify` mismatch is a
successful tool call with `structuredContent.valid === false` and a
`Verification FAILED` message, not a transport error. Other tool failures
(missing binary, non-zero CLI exit without JSON) come back as MCP tool
errors (`isError: true`),
not protocol errors.

## Test

```bash
node packages/mcp-server/test.js
# or: npm test   (inside packages/mcp-server)
```

The smoke test speaks JSON-RPC over stdio: initialize, tools/list,
`list_drives`, mock `hardware_list`/`hardware_info`, `hardware_demo`, and
`hardware_dump`. Set `DISKRIPPER_BIN` to a current build (or build release)
so the tools exercise the real CLI:

```bash
cargo build --release
DISKRIPPER_BIN="$PWD/target/release/diskripper" node packages/mcp-server/test.js
```

It passes with or without a built `diskripper` binary (missing binary yields
a well-formed tool error).
