#!/usr/bin/env python3
"""End-to-end GUI check: closing DiskRipper with a running job must minimize
it instead of exiting, and the job must keep running/complete in the
background process.

This requires a debug build of the GUI with the hidden `test-hooks` feature
(it starts a synthetic long job and asks the GUI to close itself after a few
seconds). Release builds do not include the hook. Run it on a machine with a
display, or under Xvfb in CI:

    cargo build -p diskripper-app --features test-hooks
    xvfb-run -a python3 scripts/gui_background_test.py \
        --bin target/debug/diskripper-app
"""
import argparse
import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "--bin",
        default=str(Path(__file__).resolve().parents[1] / "target/debug/diskripper-app"),
    )
    parser.add_argument("--job-seconds", type=int, default=45)
    parser.add_argument("--close-after", type=int, default=3)
    parser.add_argument("--keep", action="store_true", help="keep logs/temp dir")
    args = parser.parse_args()

    bin_path = Path(args.bin).resolve()
    if not bin_path.is_file():
        print(f"FAIL: GUI binary not found: {bin_path}")
        print("Build it with: cargo build -p diskripper-app --features test-hooks")
        return 1

    tmp = Path(tempfile.mkdtemp(prefix="diskripper-gui-bg-"))
    for sub in ("data", "config", "cache"):
        (tmp / sub).mkdir()
    log_out = tmp / "gui.out"
    log_err = tmp / "gui.err"

    env = os.environ.copy()
    env.update(
        {
            "XDG_DATA_HOME": str(tmp / "data"),
            "XDG_CONFIG_HOME": str(tmp / "config"),
            "XDG_CACHE_HOME": str(tmp / "cache"),
            "DISKRIPPER_TEST_LONGJOB": str(args.job_seconds),
            "DISKRIPPER_TEST_CLOSE_AFTER": str(args.close_after),
            "RUST_LOG": "info",
            "LIBGL_ALWAYS_SOFTWARE": "1",
        }
    )
    # Do not inherit a stale Wayland socket when run under Xvfb; the app
    # falls back to X11 (eframe's default features include x11).
    env.pop("WAYLAND_DISPLAY", None)

    log_out_f = open(log_out, "wb")
    log_err_f = open(log_err, "wb")
    proc = subprocess.Popen(
        [str(bin_path)],
        env=env,
        stdout=log_out_f,
        stderr=log_err_f,
        start_new_session=True,
    )

    def log_text() -> str:
        return log_out.read_text(errors="replace") + log_err.read_text(errors="replace")

    def wait_for(pattern: str, timeout: float) -> bool:
        deadline = time.time() + timeout
        while time.time() < deadline:
            if pattern in log_text():
                return True
            if proc.poll() is not None:
                return False
            time.sleep(0.5)
        return False

    try:
        if not wait_for("TEST long job started", 20):
            print("FAIL: test job did not start")
            print(log_text()[-4000:])
            return 1
        print("job is running; the GUI is requesting close")

        if not wait_for("TEST close requested", 10):
            print("FAIL: close hook did not fire")
            print(log_text()[-4000:])
            return 1

        time.sleep(3)
        if proc.poll() is not None:
            print(
                "FAIL: GUI exited when closed with a running job "
                f"(rc {proc.returncode})"
            )
            print(log_text()[-4000:])
            return 1
        print("PASS: GUI still alive after close with a running job")

        if not wait_for("TEST long job completed", 90):
            print("FAIL: job did not complete in the background process")
            print(log_text()[-4000:])
            return 1
        if proc.poll() is not None:
            print("FAIL: GUI exited before the job completed")
            return 1
        print("PASS: job completed while the GUI was minimized (process alive)")
        return 0
    finally:
        if proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()
        log_out_f.close()
        log_err_f.close()
        if args.keep:
            print(f"logs kept in {tmp}")
        else:
            import shutil

            shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())