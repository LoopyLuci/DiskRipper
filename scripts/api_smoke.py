#!/usr/bin/env python3
"""End-to-end smoke test for the DiskRipper HTTP API.

Starts `diskripper --mock-hardware api` on a loopback port, exercises the
health/openapi/drives/hardware/job endpoints, verifies the async verify job
stores its report in `result`, and checks bearer-token auth. Exits non-zero
on any failure.

Usage: python3 scripts/api_smoke.py [path/to/diskripper]
"""
import json
import os
import signal
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request

BIN = sys.argv[1] if len(sys.argv) > 1 else "./target/debug/diskripper"
PORT = int(os.environ.get("API_SMOKE_PORT", "18791"))
TOKEN = "smoke-token"
BASE = f"http://127.0.0.1:{PORT}"
TEMP_DIR = tempfile.gettempdir()
DUMP = os.path.join(TEMP_DIR, "diskripper-api-smoke.bin")


def request(method, path, body=None, token=None, timeout=30):
    data = json.dumps(body).encode() if body is not None else None
    headers = {"content-type": "application/json"}
    if token:
        headers["authorization"] = f"Bearer {token}"
    req = urllib.request.Request(BASE + path, data=data, method=method, headers=headers)
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            return resp.status, json.loads(resp.read() or b"{}")
    except urllib.error.HTTPError as exc:
        raw = exc.read() or b"{}"
        try:
            return exc.code, json.loads(raw)
        except json.JSONDecodeError:
            return exc.code, {"raw": raw.decode(errors="replace")}


def request_headers(method, path, headers=None):
    req = urllib.request.Request(BASE + path, headers=headers or {})
    try:
        with urllib.request.urlopen(req, timeout=5) as resp:
            return resp.status, {k.lower(): v for k, v in resp.headers.items()}
    except urllib.error.HTTPError as exc:
        return exc.code, {k.lower(): v for k, v in exc.headers.items()}


def main():
    if os.path.exists(DUMP):
        os.unlink(DUMP)
    log = open(os.path.join(TEMP_DIR, "diskripper-api-smoke.log"), "wb")
    proc = subprocess.Popen(
        [BIN, "--mock-hardware", "api", "--addr", "127.0.0.1", "--port", str(PORT), "--token", TOKEN],
        stdout=log,
        stderr=subprocess.STDOUT,
    )
    failures = []

    def check(name, condition, detail=""):
        if condition:
            print(f"PASS {name}")
        else:
            print(f"FAIL {name}: {detail}")
            failures.append(name)

    try:
        ready = False
        for _ in range(200):
            try:
                if request("GET", "/health", timeout=2)[0] == 200:
                    ready = True
                    break
            except Exception:
                time.sleep(0.1)
        check("api starts", ready, open(os.path.join(TEMP_DIR, "diskripper-api-smoke.log"), errors="replace").read()[-1000:])
        if not ready:
            return 1

        status, health = request("GET", "/health")
        check("health is public", status == 200 and health.get("status") == "ok", health)
        status, spec = request("GET", "/openapi.json")
        check("openapi lists job routes", status == 200 and "/v1/jobs/rip" in spec.get("paths", {}), len(spec.get("paths", {})))
        status, headers = request_headers("GET", "/health", {"origin": "https://example.com"})
        check("CORS not permissive", "access-control-allow-origin" not in headers, headers)

        status, drives = request("GET", "/v1/drives")
        check("drives requires token", status == 401, status)
        status, drives = request("GET", "/v1/drives", token=TOKEN)
        check("drives with token", status == 200 and isinstance(drives.get("drives"), list), drives)

        status, hw = request("GET", "/v1/hardware/drives", token=TOKEN)
        check(
            "mock hardware drives",
            status == 200 and len(hw.get("drives", [])) == 3,
            [(d.get("id"), d.get("last_lba")) for d in hw.get("drives", [])],
        )

        status, demo = request("POST", "/v1/hardware/demo", token=TOKEN)
        check("hardware demo passes", status == 200 and demo.get("passed") is True, demo.get("message"))

        status, dump = request(
            "POST",
            "/v1/hardware/dump",
            {"device": "/dev/sr1", "image": DUMP, "sectors": 8},
            token=TOKEN,
        )
        size = os.path.getsize(DUMP) if os.path.exists(DUMP) else 0
        check(
            "hardware dump 8 sectors",
            status == 200 and dump.get("sectors") == 8 and dump.get("bytes") == 8 * 2048 and size == 8 * 2048,
            dump,
        )

        status, sync = request(
            "POST",
            "/v1/hardware/verify",
            {"device": "/dev/sr1", "image": DUMP, "max_sectors": 8},
            token=TOKEN,
        )
        check(
            "sync verify reports partial image",
            status == 200 and sync.get("complete") is False and sync.get("valid") is False,
            sync,
        )

        status, job = request(
            "POST",
            "/v1/jobs/verify",
            {"device": "/dev/sr1", "image": DUMP, "max_sectors": 8},
            token=TOKEN,
        )
        check("verify job queued", status == 202 or status == 200 and "job_id" in job, job)
        jid = job.get("job_id")
        final = None
        for _ in range(300):
            status, current = request("GET", f"/v1/jobs/{jid}", token=TOKEN)
            if current.get("status") in ("Completed", "Failed", "Cancelled"):
                final = current
                break
            time.sleep(0.05)
        check(
            "verify job completes with report",
            final is not None
            and final.get("status") == "Completed"
            and isinstance(final.get("result"), dict)
            and final["result"].get("complete") is False
            and final["result"].get("valid") is False,
            final,
        )
        if final and final.get("result"):
            print(f"     partial verify: {final['result'].get('message')}")

        status, jobs = request("GET", "/v1/jobs", token=TOKEN)
        check("job list includes job", status == 200 and any(j.get("id") == jid for j in jobs.get("jobs", [])))

        status, missing = request("GET", "/v1/jobs/does-not-exist", token=TOKEN)
        check("missing job is 404", status == 404, missing)

        status, bad_resume = request(
            "POST",
            "/v1/jobs/verify",
            {"device": "/dev/sr1", "image": DUMP, "resume": True},
            token=TOKEN,
        )
        check("resume without state is 400", status == 400, bad_resume)
    finally:
        proc.send_signal(signal.SIGTERM)
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()
        log.close()
        if os.path.exists(DUMP):
            os.unlink(DUMP)

    if failures:
        print(f"\n{len(failures)} API smoke check(s) failed")
        return 1
    print("\nAPI smoke OK")
    return 0


if __name__ == "__main__":
    sys.exit(main())