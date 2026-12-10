# DiskRipper HTTP API

The API is built into the CLI (`diskripper api`) and uses the same engine,
job manager, and optical hardware backend as the GUI, CLI, and MCP server.
There is no separate service to install: start it in a terminal or as a
background service, and drive it with HTTP/JSON.

## Start

```bash
# Loopback only (default) — safe for a local desktop
diskripper api

# Mock hardware (for CI/demos, no optical drive needed)
diskripper --mock-hardware api --addr 127.0.0.1 --port 47831

# Non-loopback requires a bearer token
diskripper api --addr 0.0.0.0 --port 47831 --token "$DISKRIPPER_API_TOKEN"

# Ephemeral port; the actual address is printed as
# "DiskRipper API listening on http://127.0.0.1:PORT"
diskripper api --port 0
```

Defaults: `127.0.0.1:47831`. Binding a non-loopback address without
`--token` exits with an error instead of exposing the engine.

### Authentication

When `--token` is set, every route except `/health` and `/openapi.json`
requires:

```http
Authorization: Bearer <token>
```

Requests without a valid token get `401 {"error":"unauthorized"}`.
`/health` and `/openapi.json` stay public so clients can discover the API.

### Transport and browser access

The API is plain HTTP. Keep it on loopback (the default). If you bind a
non-loopback address, pass `--token` and put the API behind a TLS-terminating
reverse proxy or SSH tunnel; the CLI prints a warning in that case. The API
sends no CORS headers: use it from the CLI, MCP, curl, or another local
client. A browser-based client should use a localhost proxy or an explicitly
reviewed CORS policy; permissive cross-origin access is not enabled by default.

## Endpoints

| Method | Path | Description |
|--------|------|-------------|
| GET | `/health` | Liveness and version (public) |
| GET | `/openapi.json` | OpenAPI 3.1 description (public) |
| GET | `/v1/drives` | Drives from the rip engine (real hardware) |
| GET | `/v1/drives/{id}` | Disc analysis for a drive |
| GET | `/v1/hardware/drives` | Drives from the universal hardware backend (mock-aware) |
| GET | `/v1/hardware/drives/{id}` | Hardware details for one drive |
| GET | `/v1/hardware/diagnose` | Hardware self-diagnostic with remediation hints |
| POST | `/v1/hardware/demo` | Synthetic verification self-test (no drive) |
| POST | `/v1/hardware/dump` | Copy sectors to an image (`sectors: 0` = whole device) |
| POST | `/v1/hardware/verify` | Synchronous sector-by-sector verification |
| POST | `/v1/jobs/rip` | Start a rip; optional verify/auto-organize follow-up |
| POST | `/v1/jobs/extract` | Start a filesystem extraction |
| POST | `/v1/jobs/verify` | Start an async verification job (checkpoint/resume) |
| POST | `/v1/jobs/batch` | Rip several drives sequentially into an output directory |
| GET | `/v1/jobs` | List jobs (persisted across processes) |
| GET | `/v1/jobs/{id}` | Job status, live progress, and terminal result |
| POST | `/v1/jobs/{id}/cancel` | Cancel a running job (cooperative) |
| POST | `/v1/identify` | ML-identify a WAV file |
| POST | `/v1/ml/add` | Seed the local music database with a WAV |

Job-creation endpoints return `200` with `{"job_id": "...", "status":"queued"}`.
Poll `GET /v1/jobs/{id}`; the job carries `status`, `progress`, `error`, and,
when finished, `result`. Verify jobs store the full
`diskripper_core::hardware::VerifyReport` in `result`, including `valid`,
`complete`, `sectors_compared`, and `first_mismatch`.

### Request examples

Start a verification job (whole disc, checkpoint/resume enabled):

```bash
curl -X POST http://127.0.0.1:47831/v1/jobs/verify \
  -H 'Authorization: Bearer '"$TOKEN" -H 'content-type: application/json' \
  -d '{"device":"/dev/sr0","image":"/rips/disc.iso","state":"/tmp/disc.verify.state"}'
```

Sync hardware verify (returns the report directly):

```bash
curl -X POST http://127.0.0.1:47831/v1/hardware/verify \
  -H 'Authorization: Bearer '"$TOKEN" -H 'content-type: application/json' \
  -d '{"device":"/dev/sr0","image":"/rips/disc.iso"}'
```

Dump 8 sectors (useful for smoke tests; `sectors: 0` dumps the whole device):

```bash
curl -X POST http://127.0.0.1:47831/v1/hardware/dump \
  -H 'Authorization: Bearer '"$TOKEN" -H 'content-type: application/json' \
  -d '{"device":"/dev/sr1","image":"/tmp/chunk.bin","sectors":8}'
```

Rip with verification and auto-organization:

```bash
curl -X POST http://127.0.0.1:47831/v1/jobs/rip \
  -H 'Authorization: Bearer '"$TOKEN" -H 'content-type: application/json' \
  -d '{"drive_id":"/dev/sr0","output":"/rips/disc.iso","verify":true,"auto_organize":true}'
```

Identify a WAV:

```bash
curl -X POST http://127.0.0.1:47831/v1/identify \
  -H 'Authorization: Bearer '"$TOKEN" -H 'content-type: application/json' \
  -d '{"file":"/music/track.wav"}'
```

## Semantics worth knowing

- **Partial images fail verification.** A verify run that covers only part
  of the disc returns `valid:false` and `complete:false` even if every
  compared sector matches. This prevents a truncated rip from being
  reported as a good copy. The `POST /v1/hardware/verify` response and the
  job `result` both carry this report.
- **Resume** requires the checkpoint from the original run: pass the same
  `state` path with `"resume": true`. The job returns `400` if resume is
  requested without a state path.
- **Cancellation** is cooperative: verification checks between 64-sector
  chunks, and the job manager cancels at the next checkpoint. `POST
  /v1/jobs/{id}/cancel` returns the updated job.
- **Follow-ups**: `/v1/jobs/rip` with `verify:true` runs the same
  engine-level verification as `diskripper rip --verify` and marks the job
  `Failed` if the disc does not match; `auto_organize:true` runs ML
  identification and organization for WAV outputs.
- **Batch** rims drives sequentially (one image per drive named
  `<drive>.iso` in the output directory) and stores a per-drive result list.
- **Mock vs real**: `/v1/hardware/*` uses the `HardwareHandle` built from
  the CLI's `--mock-hardware` flag. `/v1/drives` and `/v1/jobs/rip` use the
  engine's real drive scanner. For end-to-end automated tests, start the
  API with `--mock-hardware` (the smoke test does this).

## Testing

```bash
cargo build -p diskripper-core --bin diskripper
python3 scripts/api_smoke.py target/debug/diskripper
```

The smoke test starts the API with mock hardware and checks health, OpenAPI
discovery, token auth, hardware enumeration, demo, dump, synchronous and
async verify (including the partial-image guard), job listing, 404s, and
resume validation. It exits non-zero on any failure and is wired into CI.

## Client surfaces

The API, CLI, and MCP server share the same core functions:

- `diskripper <command> --json` — CLI automation
- `diskripper api` — this HTTP surface
- `diskripper mcp` — MCP over stdio (forwards to the bundled Node server)
- `packages/mcp-server/cli.js` — the MCP tool bridge

See `README.md` and `packages/mcp-server/README.md` for the other surfaces.