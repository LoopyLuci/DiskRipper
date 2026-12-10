#!/usr/bin/env node
// Cross-platform smoke test for the `diskripper mcp` stdio wrapper.
// Sends initialize + hardware_demo and checks the MCP handshake and a real
// tool result, without relying on POSIX shell pipelines.
'use strict';

const { spawn } = require('child_process');

const bin = process.env.DISKRIPPER_BIN || './target/debug/diskripper';
const child = spawn(bin, ['mcp'], { stdio: ['pipe', 'pipe', 'inherit'] });

let out = '';
child.stdout.on('data', (chunk) => {
  out += chunk;
});

const send = (obj) => {
  child.stdin.write(JSON.stringify(obj) + '\n');
};

send({
  jsonrpc: '2.0',
  id: 1,
  method: 'initialize',
  params: {
    protocolVersion: '2024-11-05',
    capabilities: {},
    clientInfo: { name: 'ci', version: '1' },
  },
});

send({
  jsonrpc: '2.0',
  id: 2,
  method: 'tools/call',
  params: { name: 'hardware_demo', arguments: {} },
});

const timer = setTimeout(() => {
  child.kill();
  console.error('MCP wrapper smoke timed out');
  process.exit(1);
}, 20000);

const ok = () =>
  out.includes('"name":"diskripper"') && out.includes('"passed":true');

const poll = setInterval(() => {
  if (ok()) {
    clearInterval(poll);
    clearTimeout(timer);
    child.kill();
    console.log('MCP wrapper smoke OK (initialize + hardware_demo)');
    process.exit(0);
  }
}, 100);

child.on('close', (code) => {
  clearInterval(poll);
  clearTimeout(timer);
  if (!ok()) {
    console.error('MCP wrapper smoke failed');
    console.error(out);
    process.exit(1);
  }
  console.log('MCP wrapper smoke OK (initialize + hardware_demo)');
});