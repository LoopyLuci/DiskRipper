# Release checklist

Use this for every tagged release. All commands run from the repository root.

## 1. Quality gates

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo test -p diskripper-core verify_cancel_and_resume_from_checkpoint
cargo build --release
```

## 2. Acceptance (mock and real)

```bash
# Deterministic resume (core test; the mock 1024-sector window finishes
# before the default 2s checkpoint, so the harness reports that branch
# skipped rather than flaky)
cargo test -p diskripper-core verify_cancel_and_resume_from_checkpoint

# CLI interrupt/resume after SIGKILL on a bounded window (6/6 mock).
# Checkpoints are written atomically (temp+rename), so the kill cannot leave
# a truncated state. A bounded window exits 1 through the partial-image guard
# after fully comparing its sectors; the harness accepts that as a clean
# window result. The core test above covers a full-disc resume (complete:true).
# The debug CI gate uses 300000 sectors (the debug binary is slower and crosses
# the default 2s checkpoint); the release/packaged binary is faster, so its gate
# uses 1000000 sectors to ensure a checkpoint exists before the SIGKILL.
bash scripts/hardware-acceptance.sh --mock --sectors 1000000 --bin target/release/diskripper

# HTTP API: auth, jobs, hardware demo/dump, partial-image guard
python3 scripts/api_smoke.py target/release/diskripper

# MCP: tools/list and hardware_demo/hardware_dump through the stdio bridge
DISKRIPPER_BIN="$PWD/target/release/diskripper" node packages/mcp-server/test.js

# Real disc: bounded window (fast, partial verdict expected for the window)
bash scripts/hardware-acceptance.sh --device /dev/sr0 --sectors 4096

# Real disc: whole-device verify (slow, requires a complete image)
bash scripts/hardware-acceptance.sh --device /dev/sr0 --full
```

Record the drive model, firmware, OS, disc, and tool version. The full
procedure and pass criteria are in `docs/HARDWARE_ACCEPTANCE.md`.

## 3. Package

```bash
bash scripts/package.sh          # Linux/macOS
# Windows: .\scripts\package.ps1
```

`package.ps1` bundles `mcp-server/` and, after creating the zip, extracts it
to a temp directory and self-checks the packaged CLI, GUI, API smoke, and an
MCP `hardware_demo` tool call; it fails the build if MCP is missing or the
tool call does not pass. `package.sh` performs the equivalent Linux/macOS
self-check (including the MCP tool call).

Verify:

```bash
cd dist
sha256sum -c checksums.txt
tar -tzf DiskRipper-*-linux-x86_64.tar.gz | sort
```

Extract the archive to a clean directory and run both binaries:

```bash
tar -xzf DiskRipper-*-linux-x86_64.tar.gz -C /tmp/relcheck
/tmp/relcheck/DiskRipper-*/diskripper --version
/tmp/relcheck/DiskRipper-*/diskripper --mock-hardware hardware demo
/tmp/relcheck/DiskRipper-*/DiskRipper --help   # GUI launches the app

# From the extracted archive: API smoke + an MCP tool call (not just initialize)
python3 scripts/api_smoke.py /tmp/relcheck/DiskRipper-*/diskripper
printf '%s\n' '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"check","version":"1"}}}' '{"jsonrpc":"2.0","method":"notifications/initialized","params":{}}' '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"hardware_demo","arguments":{}}}' | /tmp/relcheck/DiskRipper-*/diskripper mcp | grep -q '"passed":true'
```

The package includes `mcp-server/cli.js`; `diskripper mcp` uses the sibling
CLI binary (pinned via `DISKRIPPER_BIN`) and the bundled MCP script.

The GUI must start on the target desktop and show the Hardware tab with a
working refresh/mock toggle. A visual check in the real session is still
required; CI cannot see the display.

## 4. Publish

- Push the tag matching the package version (`vX.Y.Z`).
- CI builds all three targets, runs the mock acceptance, and creates a
  draft release with the archives and checksums.
- Attach the artifacts to the release, verify the checksums on a clean
  machine, and publish the draft.
- Update `docs/USER_GUIDE.md` if the version changed any default or command.

## Known limitations and waivers

- **Real-hardware acceptance:** waived for this build because the build
  environment has no optical drive. The mock acceptance and the
  deterministic resume test pass; the real `--device ... --full` command
  must be run and recorded on the target hardware before shipping. Do not
  mark the real-hardware checkbox PASS until that command has been run.
- **GUI close-to-background:** implemented as minimize-on-close while jobs
  run, with a confirmation for explicit Quit. The decision is unit-tested;
  the packaged GUI must be smoke-tested on the target desktop (section 3).
- **Windows API/MCP CI:** API and MCP smokes run on all three OSes in CI;
  the Windows package self-check verifies the packaged MCP tool call.

## Sign-off

- [ ] fmt clean
- [ ] clippy `-D warnings` clean
- [ ] all tests pass
- [ ] deterministic resume test passes
- [ ] mock acceptance passes
- [ ] real-hardware acceptance recorded (or explicitly waived — waived
  for this build: no optical drive in the environment)
- [ ] packaged artifact checksums verified
- [ ] API smoke passes from the extracted archive
- [ ] MCP smoke + packaged `diskripper mcp` tool call pass (Linux and
  Windows package self-check)
- [ ] GUI smoke-tested on the target OS/desktop, including close-to-background
