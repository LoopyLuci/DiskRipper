#!/usr/bin/env bash
# End-to-end hardware verification acceptance for DiskRipper.
#
#   bash scripts/hardware-acceptance.sh --mock
#   bash scripts/hardware-acceptance.sh --device /dev/sr0 --sectors 4096
#   bash scripts/hardware-acceptance.sh --device /dev/sr0 --full
#
# Mock mode uses the deterministic mock backend (a small bounded window by
# default; --full is refused because the mock disc is 4.7 GB). Real mode
# requires --device. Exit 0 when every executed check passes; skipped
# checks are reported, not hidden.

set -uo pipefail

MOCK=0
DEVICE=/dev/sr0
SECTORS=0          # 0 = whole device
KEEP=0
BIN=${DISKRIPPER:-target/release/diskripper}
PASS=0
FAIL=0
SKIP=0

while [ $# -gt 0 ]; do
  case "$1" in
    --mock) MOCK=1; shift ;;
    --device) DEVICE=${2:?--device needs a value}; shift 2 ;;
    --sectors) SECTORS=${2:?--sectors needs a value}; shift 2 ;;
    --full) SECTORS=0; shift ;;
    --bin) BIN=${2:?--bin needs a value}; shift 2 ;;
    --keep) KEEP=1; shift ;;
    -h|--help) sed -n '2,14p' "$0"; exit 0 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done

if [ "$MOCK" = 1 ]; then
  # In the mock backend /dev/sr0 is CDDA-only (2352-byte raw); /dev/sr1 is
  # the 2048-byte data disc used by the self-tests.
  [ "$DEVICE" = /dev/sr0 ] && DEVICE=/dev/sr1
  MOCK_FLAG=--mock-hardware
  if [ "$SECTORS" = 0 ]; then
    echo "note: mock /dev/sr1 is 2,294,922 sectors; using a 1024-sector window" >&2
    SECTORS=1024
  fi
else
  MOCK_FLAG=
  if [ "$SECTORS" = 0 ]; then
    echo "note: full-device mode; make sure time and disk space are adequate" >&2
  fi
fi

case "$SECTORS" in
  ''|*[!0-9]*) echo "--sectors must be a non-negative integer" >&2; exit 2 ;;
esac

if [ ! -x "$BIN" ]; then
  echo "binary not found/executable: $BIN" >&2
  echo "build it: cargo build --release -p diskripper-core" >&2
  exit 2
fi
if ! command -v python3 >/dev/null 2>&1; then
  echo "python3 is required" >&2
  exit 2
fi

WORK=$(mktemp -d "${TMPDIR:-/tmp}/diskripper-acceptance.XXXXXX")
if [ "$KEEP" = 1 ]; then
  echo "workdir: $WORK"
else
  trap 'rm -rf "$WORK"' EXIT
fi

REF="$WORK/reference.bin"
TAMPER="$WORK/tampered.bin"
PARTIAL="$WORK/partial.bin"
STATE="$WORK/verify.state"

ok() { PASS=$((PASS + 1)); printf '  [PASS] %s\n' "$*"; }
bad() { FAIL=$((FAIL + 1)); printf '  [FAIL] %s\n' "$*"; }
skip() { SKIP=$((SKIP + 1)); printf '  [SKIP] %s\n' "$*"; }

json_get() { # key file
  python3 -c '
import json, sys
try:
    d = json.load(open(sys.argv[2]))
except Exception:
    print("")
    sys.exit(0)
v = d.get(sys.argv[1], "")
if isinstance(v, bool):
    print("true" if v else "false")
elif v is None:
    print("")
else:
    print(v)
' "$1" "$2"
}

bytes_of() { wc -c < "$1" | tr -d ' '; }

# --- preflight -------------------------------------------------------------
echo "DiskRipper hardware acceptance"
echo "  binary:  $BIN"
echo "  mode:    $([ "$MOCK" = 1 ] && echo mock || echo real)"
echo "  device:  $DEVICE"
if [ "$SECTORS" = 0 ]; then
  echo "  window:  whole device"
else
  echo "  window:  ${SECTORS} sectors"
fi
if ! "$BIN" $MOCK_FLAG --version >/dev/null 2>&1; then
  echo "error: cannot run $BIN --version" >&2
  exit 2
fi

# 1. self-test
if "$BIN" $MOCK_FLAG hardware demo >"$WORK/demo.out" 2>&1; then
  ok "self-test (synthetic disc)"
else
  bad "self-test (synthetic disc)"
  tail -n 5 "$WORK/demo.out" 2>/dev/null
fi

# 2. reference dump
if "$BIN" $MOCK_FLAG hardware dump --device "$DEVICE" --image "$REF" --sectors "$SECTORS" \
    >"$WORK/dump.out" 2>&1; then
  bytes=$(bytes_of "$REF")
  if [ "$bytes" -gt 0 ]; then
    ok "reference dump ($((bytes / 1024 / 1024)) MiB)"
  else
    bad "reference dump produced an empty file"
  fi
else
  bad "reference dump"
  tail -n 3 "$WORK/dump.out" 2>/dev/null
fi

# 3. verify the reference over the same window
"$BIN" $MOCK_FLAG hardware verify --device "$DEVICE" --image "$REF" \
  --max-sectors "$SECTORS" --json >"$WORK/ref.json" 2>"$WORK/ref.err"
rc=$?
complete=$(json_get complete "$WORK/ref.json")
valid=$(json_get valid "$WORK/ref.json")
mismatch=$(json_get mismatched_sectors "$WORK/ref.json")
compared=$(json_get sectors_compared "$WORK/ref.json")
image_sectors=$(json_get image_sectors "$WORK/ref.json")
msg=$(json_get message "$WORK/ref.json")

if [ -z "$complete$valid$mismatch$compared" ]; then
  bad "reference verify produced no JSON report (rc=$rc)"
  tail -n 3 "$WORK/ref.err" 2>/dev/null
else
  if [ "${mismatch:-1}" != "0" ]; then
    bad "reference verify reports ${mismatch} mismatch(es)"
  elif [ "$complete" = "true" ]; then
    if [ "$valid" = "true" ] && [ "$rc" -eq 0 ]; then
      ok "reference verify: full window, 0 mismatches"
    else
      bad "full-window verify is not valid/successful (rc=$rc valid=$valid)"
    fi
  elif [ "$complete" = "false" ] && printf '%s' "$msg" | grep -qi 'partial'; then
    ok "reference verify: bounded window, 0 mismatches (partial as expected)"
  else
    bad "reference verify has an unexpected verdict (complete=$complete valid=$valid rc=$rc): $msg"
  fi
  if [ -n "$compared" ] && [ -n "$image_sectors" ] && [ "$compared" != "$image_sectors" ]; then
    bad "reference verify compared ${compared} of ${image_sectors} image sectors"
  fi
fi

# 4. tamper detection
if [ -s "$REF" ]; then
  cp "$REF" "$TAMPER"
  if python3 - "$TAMPER" <<'PY'
import sys
path = sys.argv[1]
with open(path, "r+b") as f:
    f.seek(1000)
    b = f.read(1)
    if not b:
        sys.exit(2)
    f.seek(1000)
    f.write(bytes([b[0] ^ 0xFF]))
PY
  then
    "$BIN" $MOCK_FLAG hardware verify --device "$DEVICE" --image "$TAMPER" \
      --max-sectors "$SECTORS" --json >"$WORK/tamper.json" 2>"$WORK/tamper.err"
    trc=$?
    tmis=$(json_get mismatched_sectors "$WORK/tamper.json")
    tfirst=$(json_get first_mismatch "$WORK/tamper.json")
    if [ "$trc" -ne 0 ] && [ "${tmis:-0}" != "0" ] && [ -n "$tfirst" ]; then
      ok "tamper detected (first mismatch LBA ${tfirst})"
    else
      bad "tamper not detected (rc=$trc mismatches=${tmis:-?} first=${tfirst:-?})"
    fi
  else
    bad "tamper: could not flip a byte"
  fi
fi

# 5. partial-image guard
if [ -s "$REF" ]; then
  half=$(( $(bytes_of "$REF") / 2 ))
  head -c "$half" "$REF" >"$PARTIAL"
  "$BIN" $MOCK_FLAG hardware verify --device "$DEVICE" --image "$PARTIAL" \
    --max-sectors 0 --json >"$WORK/partial.json" 2>"$WORK/partial.err"
  prc=$?
  pcomplete=$(json_get complete "$WORK/partial.json")
  pmsg=$(json_get message "$WORK/partial.json")
  if [ "$prc" -ne 0 ] && [ "$pcomplete" = "false" ] && printf '%s' "$pmsg" | grep -qi 'partial'; then
    ok "partial image refused (not reported as valid)"
  else
    bad "partial image not rejected correctly (rc=$prc complete=$pcomplete): $pmsg"
  fi
fi

# 6. interrupt/resume, only when the run should outlast a checkpoint write
if { [ "$SECTORS" -ge 20000 ] && [ "$SECTORS" -gt 0 ]; } || { [ "$SECTORS" = 0 ] && [ "$MOCK" = 0 ]; }; then
  rm -f "$STATE"
  "$BIN" $MOCK_FLAG hardware verify --device "$DEVICE" --image "$REF" \
    --max-sectors "$SECTORS" --state "$STATE" --json \
    >"$WORK/resume1.json" 2>"$WORK/resume1.err" &
  pid=$!
  interrupted=0
  for _ in $(seq 1 150); do
    if [ -s "$STATE" ] && kill -0 "$pid" 2>/dev/null; then interrupted=1; break; fi
    if ! kill -0 "$pid" 2>/dev/null; then break; fi
    sleep 0.2
  done
  if [ "$interrupted" = 1 ]; then
    kill -9 "$pid" 2>/dev/null
    wait "$pid" 2>/dev/null
    if [ -s "$STATE" ]; then
      "$BIN" $MOCK_FLAG hardware verify --device "$DEVICE" --image "$REF" \
        --max-sectors "$SECTORS" --state "$STATE" --resume "$STATE" --json \
        >"$WORK/resume2.json" 2>"$WORK/resume2.err"
      rrc=$?
      rvalid=$(json_get valid "$WORK/resume2.json")
      rcomplete=$(json_get complete "$WORK/resume2.json")
      rmis=$(json_get mismatched_sectors "$WORK/resume2.json")
      rmsg=$(json_get message "$WORK/resume2.json")
      rcompared=$(json_get sectors_compared "$WORK/resume2.json")
      rimage_sectors=$(json_get image_sectors "$WORK/resume2.json")
      window_ok=false
      if [ "$SECTORS" = "0" ]; then
        # Full-device mode: the resume must cover the whole device.
        if [ "$rrc" -eq 0 ] && [ "$rvalid" = "true" ] && [ "$rcomplete" = "true" ] && [ "${rmis:-1}" = "0" ]; then
          window_ok=true
          ok "interrupt/resume completed the full device with 0 mismatches"
        fi
      elif [ "${rmis:-1}" = "0" ] && [ -n "$rcompared" ] && [ "$rcompared" = "$SECTORS" ]; then
        # Bounded window: the requested window must be fully compared. The
        # report is legitimately "partial" when the device is larger than
        # the window, and the CLI exits 1 via the partial-image guard; the
        # window itself is what the resume must reproduce.
        if [ "$rcomplete" = "true" ]; then
          window_ok=true
          ok "interrupt/resume completed the ${SECTORS}-sector window with 0 mismatches"
        elif [ "$rcomplete" = "false" ] && printf '%s' "$rmsg" | grep -qi 'partial' \
            && [ -n "$rimage_sectors" ] && [ "$rimage_sectors" = "$SECTORS" ]; then
          window_ok=true
          ok "interrupt/resume completed the requested ${SECTORS}-sector window with 0 mismatches (partial by design; exit 1 is the partial-image guard)"
        fi
      fi
      if [ "$window_ok" != "true" ]; then
        bad "resume did not produce a clean window result (rc=$rrc valid=$rvalid complete=$rcomplete compared=${rcompared:-?} image=${rimage_sectors:-?} mismatches=${rmis:-?}): $rmsg"
      fi
    else
      bad "interrupt: no checkpoint was written"
    fi
  else
    wait "$pid" 2>/dev/null
    skip "interrupt/resume (run finished before a checkpoint was written; use --full or a larger window)"
  fi
else
  skip "interrupt/resume (window too small to reliably interrupt; use --full or a larger --sectors)"
fi

# --- summary ---------------------------------------------------------------
echo
echo "Summary: $PASS passed, $FAIL failed, $SKIP skipped"
if [ "$FAIL" -ne 0 ]; then
  echo "RESULT: FAIL"
  exit 1
fi
echo "RESULT: PASS"
exit 0