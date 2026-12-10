#!/usr/bin/env node
/*
 * DiskRipper MCP server (stdio transport, newline-delimited JSON-RPC 2.0).
 *
 * Bridges MCP clients (Hermes, Claude, ...) to the `diskripper` CLI binary.
 * Every tool shells out to the real CLI with `--json` and returns the parsed
 * JSON as structured content. Long-running tools (rip/extract) block until
 * the CLI job finishes because the CLI itself waits for completion.
 *
 * Binary resolution order:
 *   1. $DISKRIPPER_BIN
 *   2. `diskripper` on PATH
 *   3. ../../target/release/diskripper, then ../../target/debug/diskripper
 *      (relative to this file, i.e. a source checkout build)
 *
 * All logging goes to stderr; stdout is exclusively the MCP channel.
 */
"use strict";

const { execFile } = require("child_process");
const fs = require("fs");
const path = require("path");

const SERVER_NAME = "diskripper";
const SERVER_VERSION = "1.0.0";
const DEFAULT_PROTOCOL = "2024-11-05";

function log(...args) {
  process.stderr.write(`[diskripper-mcp] ${args.join(" ")}\n`);
}

function findBinary() {
  const fromEnv = process.env.DISKRIPPER_BIN;
  if (fromEnv) return fromEnv;
  const here = __dirname;
  const candidates = [
    path.join(here, "..", "..", "target", "release", "diskripper"),
    path.join(here, "..", "..", "target", "release", "diskripper.exe"),
    path.join(here, "..", "..", "target", "debug", "diskripper"),
    path.join(here, "..", "..", "target", "debug", "diskripper.exe"),
  ];
  for (const c of candidates) {
    if (fs.existsSync(c)) return c;
  }
  return "diskripper"; // last resort: PATH lookup by execFile
}

const TOOLS = [
  {
    name: "list_drives",
    description: "List optical drives visible to DiskRipper (raw device path and, when mounted, its mount point).",
    inputSchema: { type: "object", properties: {}, additionalProperties: false },
  },
  {
    name: "drive_info",
    description: "Analyse the disc in a drive: type, filesystem, size, track count, label.",
    inputSchema: {
      type: "object",
      properties: { drive_id: { type: "string", description: "Drive id as returned by list_drives (e.g. /dev/sr0 or D:)" } },
      required: ["drive_id"],
      additionalProperties: false,
    },
  },
  {
    name: "rip_disc",
    description: "Rip a disc to an image file. Blocks until the rip (and optional verification) finishes.",
    inputSchema: {
      type: "object",
      properties: {
        drive_id: { type: "string" },
        output_path: { type: "string", description: "Destination image file (e.g. /rips/disc.iso)" },
        verify: { type: "boolean", description: "Verify the image against the disc afterwards" },
        auto_organize: { type: "boolean", description: "Run ML identification and organize WAV rips" },
      },
      required: ["drive_id", "output_path"],
      additionalProperties: false,
    },
  },
  {
    name: "extract_files",
    description: "Extract files from a disc (mounted filesystem, disc image device, or image file drive). Blocks until done.",
    inputSchema: {
      type: "object",
      properties: {
        drive_id: { type: "string" },
        output_path: { type: "string", description: "Output directory" },
      },
      required: ["drive_id", "output_path"],
      additionalProperties: false,
    },
  },
  {
    name: "verify_image",
    description: "Verify a ripped image against the source disc sector-by-sector.",
    inputSchema: {
      type: "object",
      properties: {
        drive_id: { type: "string" },
        image_path: { type: "string" },
      },
      required: ["drive_id", "image_path"],
      additionalProperties: false,
    },
  },
  {
    name: "list_jobs",
    description: "List recent DiskRipper jobs (persisted across processes).",
    inputSchema: { type: "object", properties: {}, additionalProperties: false },
  },
  {
    name: "job_status",
    description: "Status and progress of a single job by id.",
    inputSchema: {
      type: "object",
      properties: { job_id: { type: "string" } },
      required: ["job_id"],
      additionalProperties: false,
    },
  },
  {
    name: "cancel_job",
    description: "Cancel a running job (cooperative: workers stop at their next checkpoint).",
    inputSchema: {
      type: "object",
      properties: { job_id: { type: "string" } },
      required: ["job_id"],
      additionalProperties: false,
    },
  },
  {
    name: "identify_audio",
    description: "Identify a WAV file with the local ML pipeline (fingerprint DB, seeded music DB, classifier).",
    inputSchema: {
      type: "object",
      properties: { file_path: { type: "string" } },
      required: ["file_path"],
      additionalProperties: false,
    },
  },
  {
    name: "ml_add",
    description: "Seed the local music database with a known WAV so future identifications recognise it.",
    inputSchema: {
      type: "object",
      properties: {
        file_path: { type: "string" },
        title: { type: "string" },
        artist: { type: "string" },
        album: { type: "string" },
        genre: { type: "string" },
        year: { type: "integer" },
        track: { type: "integer" },
      },
      required: ["file_path", "title", "artist"],
      additionalProperties: false,
    },
  },

  {
    name: "hardware_list",
    description: "List optical drives and media through the universal hardware backend (supports mock drives).",
    inputSchema: {
      type: "object",
      properties: {
        mock: { type: "boolean", description: "Use synthetic mock drives instead of real hardware" },
      },
      additionalProperties: false,
    },
  },
  {
    name: "hardware_diagnose",
    description: "Run the hardware self-diagnostic (backend, drives, media, permissions) with remediation hints.",
    inputSchema: {
      type: "object",
      properties: {
        mock: { type: "boolean", description: "Use synthetic mock drives instead of real hardware" },
      },
      additionalProperties: false,
    },
  },
  {
    name: "hardware_info",
    description: "Show detailed information for one drive: model, media, capacity, capabilities, TOC track count.",
    inputSchema: {
      type: "object",
      properties: {
        device: { type: "string", description: "Drive id, device path, or mount point (e.g. /dev/sr1)" },
        mock: { type: "boolean", description: "Use synthetic mock drives instead of real hardware" },
      },
      required: ["device"],
      additionalProperties: false,
    },
  },
  {
    name: "hardware_verify",
    description: "Verify an image against the physical disc sector by sector. Returns a report with pass/fail and the first mismatch LBA.",
    inputSchema: {
      type: "object",
      properties: {
        device: { type: "string", description: "Drive id or device path" },
        image_path: { type: "string", description: "Path to the ripped image" },
        raw: { type: "boolean", description: "Compare raw 2352-byte sectors instead of 2048-byte mode 1" },
        max_sectors: { type: "integer", description: "Maximum sectors to compare (omit for the whole disc, capped by the CLI default)" },
        mock: { type: "boolean", description: "Use synthetic mock drives instead of real hardware" },
      },
      required: ["device", "image_path"],
      additionalProperties: false,
    },
  },
  {
    name: "hardware_demo",
    description: "Run the verification self-test on a synthetic disc (no physical drive needed). Returns a structured pass/fail report.",
    inputSchema: { type: "object", properties: {}, additionalProperties: false },
  },
  {
    name: "hardware_dump",
    description: "Copy a range of sectors from a device to a file (0 = whole device). Returns a report with bytes and duration.",
    inputSchema: {
      type: "object",
      properties: {
        device: { type: "string", description: "Drive id or device path" },
        image_path: { type: "string", description: "Destination image file" },
        sectors: { type: "integer", description: "Sectors to copy (0 = whole device)" },
        raw: { type: "boolean", description: "Copy raw 2352-byte sectors instead of 2048-byte mode 1" },
        mock: { type: "boolean", description: "Use synthetic mock drives instead of real hardware" },
      },
      required: ["device", "image_path"],
      additionalProperties: false,
    },
  },
  {
    name: "batch_rip",
    description: "Rip several drives sequentially into an output directory. Blocks until all drives finish.",
    inputSchema: {
      type: "object",
      properties: {
        drives: { type: "array", items: { type: "string" }, description: "Drive ids or paths" },
        output_dir: { type: "string", description: "Directory for the ripped images" },
      },
      required: ["drives", "output_dir"],
      additionalProperties: false,
    },
  },
];

function toolArgs(name, args) {
  const a = args || {};
  switch (name) {
    case "list_drives":
      return ["list-drives"];
    case "drive_info":
      return ["drive-info", String(a.drive_id)];
    case "rip_disc": {
      const out = ["rip", "--drive", String(a.drive_id), "--output", String(a.output_path)];
      if (a.verify) out.push("--verify");
      if (a.auto_organize) out.push("--auto-organize");
      return out;
    }
    case "extract_files":
      return ["extract", "--drive", String(a.drive_id), "--output", String(a.output_path)];
    case "verify_image":
      return ["verify", "--drive", String(a.drive_id), "--image", String(a.image_path)];
    case "list_jobs":
      return ["list-jobs"];
    case "job_status":
      return ["job-status", String(a.job_id)];
    case "cancel_job":
      return ["cancel-job", String(a.job_id)];
    case "identify_audio":
      return ["identify", "--file", String(a.file_path)];
    case "ml_add": {
      const out = [
        "ml-add",
        "--file", String(a.file_path),
        "--title", String(a.title),
        "--artist", String(a.artist),
      ];
      if (a.album !== undefined) out.push("--album", String(a.album));
      if (a.genre !== undefined) out.push("--genre", String(a.genre));
      if (a.year !== undefined) out.push("--year", String(a.year));
      if (a.track !== undefined) out.push("--track", String(a.track));
      return out;
    }
    case "hardware_list":
      return (a.mock ? ["--mock-hardware"] : []).concat(["hardware", "list"]);
    case "hardware_diagnose":
      return (a.mock ? ["--mock-hardware"] : []).concat(["hardware", "diagnose"]);
    case "hardware_info":
      return (a.mock ? ["--mock-hardware"] : []).concat([
        "hardware",
        "info",
        String(a.device),
      ]);
    case "hardware_verify": {
      const out = (a.mock ? ["--mock-hardware"] : []).concat([
        "hardware",
        "verify",
        "--device",
        String(a.device),
        "--image",
        String(a.image_path),
      ]);
      if (a.raw) out.push("--raw");
      if (a.max_sectors !== undefined) {
        out.push("--max-sectors", String(a.max_sectors));
      }
      if (a.state !== undefined) out.push("--state", String(a.state));
      if (a.resume !== undefined) out.push("--resume", String(a.resume));
      return out;
    }
    case "hardware_demo":
      return ["hardware", "demo"];
    case "hardware_dump": {
      const out = (a.mock ? ["--mock-hardware"] : []).concat([
        "hardware",
        "dump",
        "--device",
        String(a.device),
        "--image",
        String(a.image_path),
      ]);
      if (a.sectors !== undefined) out.push("--sectors", String(a.sectors));
      if (a.raw) out.push("--raw");
      return out;
    }
    case "batch_rip":
      return [
        "batch-rip",
        "--drives",
        (a.drives || []).join(","),
        "--output-dir",
        String(a.output_dir),
      ];
    default:
      return null;
  }
}

function runCli(argv) {
  const binary = findBinary();
  return new Promise((resolve) => {
    execFile(
      binary,
      ["--json", ...argv],
      { timeout: 0, maxBuffer: 16 * 1024 * 1024, windowsHide: true },
      (error, stdout, stderr) => {
        resolve({ error, stdout: stdout || "", stderr: stderr || "", binary });
      }
    );
  });
}

async function callTool(params) {
  const name = params && params.name;
  const args = (params && params.arguments) || {};
  const argv = toolArgs(name, args);
  if (!argv) {
    return {
      content: [{ type: "text", text: `Unknown tool: ${name}` }],
      isError: true,
    };
  }
  const { error, stdout, stderr, binary } = await runCli(argv);
  const text = stdout.trim();
  // The CLI prints a single JSON document on stdout in --json mode.
  let parsed = null;
  if (text) {
    try {
      parsed = JSON.parse(text);
    } catch (_) {
      parsed = null;
    }
  }
  if (error && !parsed) {
    const detail = [text, stderr.trim()].filter(Boolean).join("\n").trim();
    return {
      content: [
        {
          type: "text",
          text: `diskripper (${binary} ${argv.join(" ")}) failed: ${error.message}${detail ? "\n" + detail : ""}`,
        },
      ],
      isError: true,
    };
  }
  const result = {
    content: [{ type: "text", text: text || "(no output)" }],
  };
  if (parsed !== null) result.structuredContent = parsed;
  const mismatch =
    name === "hardware_verify" &&
    parsed !== null &&
    typeof parsed.valid === "boolean" &&
    parsed.valid === false;
  if (error && !mismatch) result.isError = true;
  if (mismatch) {
    result.content[0].text = `Verification FAILED\n${text}`;
  }
  return result;
}

function send(obj) {
  process.stdout.write(JSON.stringify(obj) + "\n");
}

function respond(id, result) {
  send({ jsonrpc: "2.0", id: id === undefined ? null : id, result });
}

function respondError(id, code, message) {
  send({ jsonrpc: "2.0", id: id === undefined ? null : id, error: { code, message } });
}

async function handleMessage(msg) {
  const isNotification = msg.id === undefined || msg.id === null;
  const method = msg.method;
  const params = msg.params || {};

  switch (method) {
    case "initialize": {
      respond(msg.id, {
        protocolVersion:
          typeof params.protocolVersion === "string" ? params.protocolVersion : DEFAULT_PROTOCOL,
        capabilities: { tools: {} },
        serverInfo: { name: SERVER_NAME, version: SERVER_VERSION },
      });
      return;
    }
    case "notifications/initialized":
    case "notifications/cancelled":
      return; // notifications get no response
    case "ping":
      if (!isNotification) respond(msg.id, {});
      return;
    case "tools/list":
      respond(msg.id, { tools: TOOLS });
      return;
    case "tools/call": {
      try {
        const result = await callTool(params);
        respond(msg.id, result);
      } catch (e) {
        respondError(msg.id, -32603, `internal error: ${e && e.message ? e.message : e}`);
      }
      return;
    }
    default:
      if (!isNotification) {
        respondError(msg.id, -32601, `method not found: ${method}`);
      }
  }
}

function main() {
  log(`starting (binary: ${findBinary()})`);
  let buffer = "";
  process.stdin.setEncoding("utf8");
  process.stdin.on("data", (chunk) => {
    buffer += chunk;
    let idx;
    while ((idx = buffer.indexOf("\n")) >= 0) {
      const line = buffer.slice(0, idx).trim();
      buffer = buffer.slice(idx + 1);
      if (!line) continue;
      let msg;
      try {
        msg = JSON.parse(line);
      } catch (e) {
        log(`ignoring non-JSON line: ${e.message}`);
        continue;
      }
      // Notifications are fire-and-forget; requests are handled
      // sequentially enough for stdio (CLI calls may block a while).
      handleMessage(msg).catch((e) => log(`handler error: ${e && e.message ? e.message : e}`));
    }
  });
  process.stdin.on("end", () => {
    const rest = buffer.trim();
    if (rest) {
      try {
        handleMessage(JSON.parse(rest)).catch(() => {});
      } catch (_) {
        /* ignore trailing partial line */
      }
    }
  });
}

if (require.main === module) {
  main();
}

module.exports = { TOOLS, toolArgs, findBinary };
