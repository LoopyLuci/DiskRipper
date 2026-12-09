# Hardware verification acceptance

This is the checklist to run on the actual optical hardware you intend to
trust. It exercises the verify path end to end, including interruption,
resume, and mismatch detection, without needing a second copy of the disc.

## Preflight

- Record the tool version, drive model, firmware, OS, and disc:
  `diskripper --version`, `diskripper --mock-hardware hardware info`.
- Confirm the drive is visible and stable:
  `diskripper --mock-hardware hardware list` (without the flag for real
  devices). Insert, eject, and re-insert the disc once; the list should
  refresh without a restart.
- If no controller appears, run with the tool's debug output, check
  `dmesg | tail -n 50`, and ensure the user has read access to the device
  (root, or the usual optical-drive group/udev rule for your OS).
- Insert a disc you have both a physical copy of and, ideally, a
  reference image for. For a self-contained first pass, any bootable or
  data disc works.

## 1. Mock self-test (no disc required)

```bash
diskripper --mock-hardware hardware demo
```

Pass criteria: prints `Result: PASS` and exits 0. This proves the
verify/checkpoint/tamper logic without hardware.

## 2. Reference image vs disc

```bash
diskripper --mock-hardware hardware dump \
    --device /dev/sr0 --image /tmp/reference.bin --sectors 1000000
diskripper --mock-hardware hardware verify \
    --device /dev/sr0 --image /tmp/reference.bin --max-sectors 0
```

The dump is read from the same drive, so this is a self-consistency check
of the read/verify path, not an independent checksum. For independence,
compare against a second copy, a second drive, or a known-good image.

Pass criteria: `Result: PASS`, 0 mismatched, and the image covers the
full disc (unless `--max-sectors` was used intentionally).

## 3. Tamper detection

```bash
cp /tmp/reference.bin /tmp/tampered.bin
printf '\x00' | dd of=/tmp/tampered.bin bs=1 seek=1000 count=1 conv=notrunc status=none
diskripper --mock-hardware hardware verify \
    --device /dev/sr0 --image /tmp/tampered.bin --max-sectors 0
echo "exit=$?"
```

Pass criteria: `Result: FAIL`, at least one mismatch, a first-mismatch LBA
near offset 1000, and exit 1.

## 4. Interruption and resume

Start a full verification of a large disc (or a large reference image)
and stop it early:

```bash
diskripper --mock-hardware hardware verify \
    --device /dev/sr0 --image /tmp/reference.bin \
    --state /tmp/verify.state --resume
```

While it runs, stop it (Ctrl-C or close the terminal). Inspect the
checkpoint:

```bash
ls -l /tmp/verify.state
```

Pass criteria: the checkpoint exists, contains a device ID, image size,
sector mode, and an LBA beyond 0. Re-run the exact same command with
`--resume /tmp/verify.state` and let it finish. Pass criteria: it
completes with `Result: PASS` and the same counters as an uninterrupted
run (or reports the remaining window), and it does not re-verify from
sector 0.

Also test the failure path: with the same checkpoint, change the image or
use a different `--max-sectors`; resume must refuse with a clear message
that the checkpoint no longer matches.

## 5. Deterministic resume (CI, no hardware)

The mock acceptance defaults to a 1024-sector window, which finishes before
the default 2-second checkpoint, so its interrupt/resume branch is reported
as skipped. CI therefore runs a deterministic core test:

```bash
cargo test -p diskripper-core verify_cancel_and_resume_from_checkpoint -- --nocapture
```

It builds a 32 MiB mock disc, verifies with 20 ms checkpoints, cancels after
a checkpoint with progress, resumes from that checkpoint, and requires
`valid: true`, `complete: true`, and 0 mismatches. The CLI interrupt/resume
procedure in section 4 remains the manual/large-window check; use `--sectors
20000` or `--full` when running the acceptance harness interactively.

The CLI harness also runs a bounded window and kills it with SIGKILL after
a checkpoint. The CI debug gate uses 300000 sectors (the debug binary is slow
enough to cross the default 2-second checkpoint); the release/packaged binary
is faster, so its gate uses 1000000 sectors to guarantee a checkpoint before
the kill. Checkpoints are written atomically (temp file + rename), so the kill
cannot leave a truncated state; the resume compares every sector in the window
with 0 mismatches. The report is legitimately `partial` and the CLI exits 1
because the device is larger than the window (the partial-image guard); the
harness accepts the fully compared window. The core test above is the full-disc
(`complete: true`) resume proof.

## 6. Partial image behavior

Verify a dump that stops before the end of the disc:

```bash
diskripper --mock-hardware hardware dump \
    --device /dev/sr0 --image /tmp/partial.bin --sectors 100
diskripper --mock-hardware hardware verify \
    --device /dev/sr0 --image /tmp/partial.bin --max-sectors 0
```

Pass criteria: it reports the compared range as partial and refuses to
claim the full disc is verified (`Result: FAIL`, exit 1), rather than
silently treating the missing tail as matching.

## 7. GUI check

Open the Hardware tab, select the device and image, watch the progress
bar and ETA, and use **Cancel** partway. Confirm the run stops, the
status says cancelled, and the checkpoint (if enabled) keeps the last
completed LBA. Then restart the GUI or rerun the command with
**Resume** and confirm it continues instead of restarting.

## 8. Cleanup

- Remove test images/checkpoints (`/tmp/reference.bin`,
  `/tmp/tampered.bin`, `/tmp/partial.bin`, `/tmp/verify.state`).
- Remove any temporary demo files if the demo was run without cleanup.
- Confirm no backup job was left running; the app's job list should show
  the verification as finished or cancelled, not stuck.

## Acceptance record

| Check | Command/result | Pass | Notes |
| --- | --- | --- | --- |
| Mock self-test | `hardware demo` | exit 0 | |
| Reference verify | `hardware verify` | PASS, 0 mismatch | |
| Tamper detection | flipped byte | FAIL, exit 1 | |
| Interrupt/resume | killed then resumed | PASS, resumes | |
| Partial image | truncated dump | FAIL, not silent pass | |
| GUI progress/cancel | Hardware tab | stops/resumes | |

Record: date, drive model/firmware, disc, OS, tool version, and the
checkpoint's final LBA if the run was resumed.