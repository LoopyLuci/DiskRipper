#!/usr/bin/env node
/*
 * Smoke test for the DiskRipper MCP server.
 * Spawns cli.js, speaks newline-delimited JSON-RPC over stdio:
 *   initialize -> notifications/initialized -> tools/list -> tools/call
 * Exits non-zero on any protocol failure. If no diskripper binary is
 * available, tools/call must still return a well-formed MCP error result.
 */
"use strict";

const { spawn } = require("child_process");
const fs = require("fs");
const os = require("os");
const path = require("path");
const readline = require("readline");

const server = spawn(process.execPath, [path.join(__dirname, "cli.js")], {
  stdio: ["pipe", "pipe", "inherit"],
});

const pending = new Map();
const rl = readline.createInterface({ input: server.stdout });
rl.on("line", (line) => {
  const msg = JSON.parse(line);
  if (msg.id !== undefined && pending.has(msg.id)) {
    pending.get(msg.id)(msg);
    pending.delete(msg.id);
  }
});

let nextId = 1;
function request(method, params) {
  const id = nextId++;
  return new Promise((resolve) => {
    pending.set(id, resolve);
    server.stdin.write(JSON.stringify({ jsonrpc: "2.0", id, method, params }) + "\n");
  });
}
function notify(method, params) {
  server.stdin.write(JSON.stringify({ jsonrpc: "2.0", method, params }) + "\n");
}

function assert(cond, message) {
  if (!cond) {
    console.error(`FAIL: ${message}`);
    server.kill();
    process.exit(1);
  }
}

(async () => {
  const init = await request("initialize", {
    protocolVersion: "2024-11-05",
    capabilities: {},
    clientInfo: { name: "diskripper-mcp-test", version: "1.0.0" },
  });
  assert(init.result && init.result.serverInfo && init.result.serverInfo.name === "diskripper", "initialize response");
  assert(init.result.capabilities && init.result.capabilities.tools, "tools capability advertised");

  notify("notifications/initialized", {});

  const listed = await request("tools/list", {});
  const names = (listed.result.tools || []).map((t) => t.name);
  for (const expected of ["list_drives", "drive_info", "rip_disc", "extract_files", "verify_image", "list_jobs", "job_status", "cancel_job", "identify_audio", "ml_add", "hardware_list", "hardware_diagnose", "hardware_info", "hardware_verify", "hardware_demo", "hardware_dump", "batch_rip"]) {
    assert(names.includes(expected), `tools/list includes ${expected} (got: ${names.join(", ")})`);
  }
  console.log(`tools/list OK (${names.length} tools)`);

  const call = await request("tools/call", { name: "list_drives", arguments: {} });
  assert(call.result && Array.isArray(call.result.content) && call.result.content.length > 0, "tools/call returns content");
  // Either a JSON drives payload (binary present) or a well-formed error
  // result (binary missing) is acceptable for this protocol smoke test.
  if (call.result.isError) {
    console.log(`tools/call list_drives returned error result (binary may be absent): ${call.result.content[0].text.slice(0, 200)}`);
  } else {
    const parsed = JSON.parse(call.result.content[0].text);
    assert(Array.isArray(parsed.drives), "list_drives JSON has drives array");
    console.log(`tools/call list_drives OK (${parsed.drives.length} drive(s))`);
  }

  const hw = await request("tools/call", { name: "hardware_list", arguments: { mock: true } });
  if (hw.result && !hw.result.isError) {
    const drives = Array.isArray(hw.result.structuredContent)
      ? hw.result.structuredContent
      : JSON.parse(hw.result.content[0].text);
    assert(Array.isArray(drives) && drives.length === 3, "hardware_list mock returns 3 drives");
    console.log(`hardware_list OK (${drives.length} mock drive(s))`);
  } else {
    console.log("hardware_list skipped (binary unavailable or returned an error)");
  }

  const hi = await request("tools/call", { name: "hardware_info", arguments: { device: "/dev/sr1", mock: true } });
  if (hi.result && !hi.result.isError) {
    const info = Array.isArray(hi.result.structuredContent)
      ? hi.result.structuredContent
      : JSON.parse(hi.result.content[0].text);
    assert(info.id === "/dev/sr1", "hardware_info returns the requested drive");
    console.log(`hardware_info OK (${info.name})`);
  } else {
    console.log("hardware_info skipped (binary unavailable or returned an error)");
  }

  const demo = await request("tools/call", { name: "hardware_demo", arguments: {} });
  if (demo.result && !demo.result.isError) {
    const report = Array.isArray(demo.result.structuredContent)
      ? demo.result.structuredContent
      : JSON.parse(demo.result.content[0].text);
    assert(report.passed === true && report.message === "Result: PASS", "hardware_demo passes");
    console.log(`hardware_demo OK (${report.image_sectors} sectors)`);
  } else {
    console.log("hardware_demo skipped (binary unavailable or returned an error)");
  }

  const dumpPath = path.join(os.tmpdir(), `diskripper-mcp-dump-${process.pid}.bin`);
  const dump = await request("tools/call", {
    name: "hardware_dump",
    arguments: { device: "/dev/sr1", image_path: dumpPath, sectors: 8, mock: true },
  });
  if (dump.result && !dump.result.isError) {
    const report = Array.isArray(dump.result.structuredContent)
      ? dump.result.structuredContent
      : JSON.parse(dump.result.content[0].text);
    assert(report.sectors === 8 && report.bytes === 8 * 2048, "hardware_dump writes 8 sectors");
    assert(fs.existsSync(dumpPath) && fs.statSync(dumpPath).size === 8 * 2048, "hardware_dump file size");
    fs.unlinkSync(dumpPath);
    console.log(`hardware_dump OK (${report.bytes} bytes)`);
  } else {
    console.log("hardware_dump skipped (binary unavailable or returned an error)");
  }

  const unknown = await request("no/such/method", {});
  assert(unknown.error && unknown.error.code === -32601, "unknown method -> -32601");

  console.log("MCP smoke test passed");
  server.kill();
  process.exit(0);
})().catch((e) => {
  console.error(`FAIL: ${e && e.stack ? e.stack : e}`);
  server.kill();
  process.exit(1);
});
