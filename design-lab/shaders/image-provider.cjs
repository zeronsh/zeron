// Optional on-device image generation adapter for the design-lab worker.
//
// The person points DESIGN_LAB_IMAGE_BIN at the absolute path of their own
// trusted executable. That executable gets no arguments and one JSON object
// on stdin, {prompt,width,height,seed?}, and must write one raw PNG to stdout.
// Nothing here downloads models, reads credentials or talks to the network;
// prompts are never logged and the program's stderr is discarded.
"use strict";
const fs = require("node:fs");
const path = require("node:path");
const zlib = require("node:zlib");
const { spawn } = require("node:child_process");

const LIMITS = Object.freeze({
  promptMax: 1000,          // characters (code points), after trimming
  sizeMin: 256,
  sizeMax: 2048,
  sizeDefault: 1024,
  seedMax: 0xffffffff,
  stdoutMax: 15 * 1024 * 1024, // output must be smaller than this
  timeoutMs: 90000,
  killGraceMs: 2000,
});
const JOB_KEYS = new Set(["ticket", "kind", "prompt", "width", "height", "seed"]);
// Variables that may carry credentials or point at a session are not passed on.
const SECRET_ENV = /TOKEN|SECRET|PASSW|API_?KEY|CREDENTIAL|PRIVATE|AUTH|COOKIE|SESSION|^AWS_|^AZURE_|^GOOGLE_|^ZERON_/i;
const OFFLINE_ENV = Object.freeze({
  HF_HUB_OFFLINE: "1",
  TRANSFORMERS_OFFLINE: "1",
  HF_DATASETS_OFFLINE: "1",
  HF_HUB_DISABLE_TELEMETRY: "1",
  HF_HUB_DISABLE_IMPLICIT_TOKEN: "1",
  DISABLE_TELEMETRY: "1",
  DO_NOT_TRACK: "1",
});

class ImageProviderError extends Error {
  constructor(message) { super(message); this.name = "ImageProviderError"; }
}
const fail = (message) => { throw new ImageProviderError(message); };

function resolveBin(env) {
  return trustedFile(env.DESIGN_LAB_IMAGE_BIN, true);
}

// An absolute, regular, not world-writable file (executable when `exec`).
function trustedFile(bin, exec) {
  if (typeof bin !== "string" || bin === "" || bin.includes("\0") || !path.isAbsolute(bin)) return null;
  try {
    const st = fs.statSync(bin);
    if (!st.isFile()) return null;
    if (process.platform !== "win32" && (st.mode & 0o002)) return null; // world-writable: not trusted
    fs.accessSync(bin, exec === false ? fs.constants.R_OK : fs.constants.X_OK);
    return bin;
  } catch {
    return null;
  }
}

function sizeOf(value, name) {
  if (value == null) return LIMITS.sizeDefault;
  if (!Number.isInteger(value) || value < LIMITS.sizeMin || value > LIMITS.sizeMax) {
    fail(`${name} must be a whole number from ${LIMITS.sizeMin} to ${LIMITS.sizeMax}`);
  }
  return value;
}

function validateJob(job) {
  if (job === null || typeof job !== "object" || Array.isArray(job)) fail("Invalid image job");
  for (const key of Object.keys(job)) if (!JOB_KEYS.has(key)) fail("Unsupported image option");
  if (typeof job.prompt !== "string") fail("Prompt is required");
  const prompt = job.prompt.trim();
  const length = [...prompt].length;
  if (length === 0) fail("Prompt is required");
  if (length > LIMITS.promptMax) fail(`Prompt is longer than ${LIMITS.promptMax} characters`);
  if (/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f]/.test(prompt)) fail("Prompt contains control characters");
  const request = { prompt, width: sizeOf(job.width, "Width"), height: sizeOf(job.height, "Height") };
  if (job.seed != null) {
    if (!Number.isInteger(job.seed) || job.seed < 0 || job.seed > LIMITS.seedMax) fail("Seed must be a whole number from 0 to 4294967295");
    request.seed = job.seed;
  }
  return request;
}

const PNG_SIGNATURE = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
const CRC_TABLE = (() => {
  const t = new Uint32Array(256);
  for (let n = 0; n < 256; n++) {
    let c = n;
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    t[n] = c >>> 0;
  }
  return t;
})();
function crc32(buf) {
  if (typeof zlib.crc32 === "function") return zlib.crc32(buf) >>> 0;
  let c = 0xffffffff;
  for (let i = 0; i < buf.length; i++) c = CRC_TABLE[(c ^ buf[i]) & 0xff] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}
const VALID_DEPTHS = { 0: [1, 2, 4, 8, 16], 2: [8, 16], 3: [1, 2, 4, 8], 4: [8, 16], 6: [8, 16] };

// Walks the whole chunk stream: signature, IHDR first with sane fields and the
// expected size, every CRC, at least one IDAT, IEND last with nothing after it.
function verifyPng(buf, width, height) {
  const bad = () => fail("Image generator returned an invalid PNG");
  if (buf.length < 8 + 25 + 12 + 12 || !buf.subarray(0, 8).equals(PNG_SIGNATURE)) bad();
  let off = 8, index = 0, sawIdat = false, sawEnd = false, colorType = -1;
  while (off < buf.length) {
    if (sawEnd || off + 12 > buf.length) bad();
    const len = buf.readUInt32BE(off);
    if (len > 0x7fffffff || off + 12 + len > buf.length) bad();
    const type = buf.toString("latin1", off + 4, off + 8);
    if (!/^[A-Za-z]{4}$/.test(type)) bad();
    if (buf.readUInt32BE(off + 8 + len) !== crc32(buf.subarray(off + 4, off + 8 + len))) bad();
    const data = buf.subarray(off + 8, off + 8 + len);
    if (index === 0) {
      if (type !== "IHDR" || len !== 13) bad();
      const w = data.readUInt32BE(0), h = data.readUInt32BE(4);
      const depth = data[8]; colorType = data[9];
      if (!(VALID_DEPTHS[colorType] || []).includes(depth) || data[10] !== 0 || data[11] !== 0 || data[12] > 1) bad();
      if (w !== width || h !== height) fail("Image generator returned the wrong image size");
    } else if (type === "IHDR") {
      bad();
    } else if (type === "PLTE" && sawIdat) {
      bad();
    } else if (type === "IDAT") {
      sawIdat = true;
    } else if (type === "IEND") {
      if (len !== 0) bad();
      sawEnd = true;
    }
    off += 12 + len;
    index++;
  }
  if (!sawIdat || !sawEnd) bad();
}

function childEnv(parent, bin) {
  const env = {};
  for (const [key, value] of Object.entries(parent)) {
    if (value != null && !SECRET_ENV.test(key)) env[key] = value;
  }
  env.DESIGN_LAB_IMAGE_BIN = bin;
  return Object.assign(env, OFFLINE_ENV);
}

// Process groups still running, killed if this process exits first.
const running = new Set();
function killGroup(child, signal) {
  try {
    if (process.platform !== "win32" && child.pid) process.kill(-child.pid, signal);
    else child.kill(signal);
  } catch { /* already gone */ }
}
let exitHookInstalled = false;
function installExitHook() {
  if (exitHookInstalled) return;
  exitHookInstalled = true;
  process.on("exit", () => { for (const child of running) killGroup(child, "SIGKILL"); });
}

// Runs a trusted executable with one JSON object on stdin and collects its
// stdout. `verify(buffer)` returns the value to resolve with or throws an
// ImageProviderError. `opts.signal` (AbortSignal) stops the process group.
function runProcess(bin, input, opts, verify) {
  return new Promise((resolve, reject) => {
    if (opts.signal && opts.signal.aborted) {
      reject(new ImageProviderError("Generation was cancelled"));
      return;
    }
    installExitHook();
    let child;
    try {
      child = spawn(bin, [], {
        stdio: ["pipe", "pipe", "ignore"],
        env: childEnv(opts.env, bin),
        cwd: path.dirname(bin),
        detached: process.platform !== "win32", // own process group, so cleanup reaches grandchildren
        windowsHide: true,
        shell: false,
      });
    } catch {
      reject(new ImageProviderError("Image generator could not start"));
      return;
    }
    running.add(child);
    const chunks = [];
    let size = 0, settled = false, killTimer = null;
    const finish = (err, value) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      if (opts.signal) opts.signal.removeEventListener("abort", onAbort);
      if (err) {
        killGroup(child, "SIGTERM");
        killTimer = setTimeout(() => killGroup(child, "SIGKILL"), opts.killGraceMs);
        killTimer.unref();
        reject(err);
      } else {
        resolve(value);
      }
    };
    const timer = setTimeout(() => finish(new ImageProviderError(opts.timeoutMessage || "Image generator timed out")), opts.timeoutMs);
    const onAbort = () => finish(new ImageProviderError("Generation was cancelled"));
    if (opts.signal) opts.signal.addEventListener("abort", onAbort, { once: true });
    child.on("error", () => finish(new ImageProviderError("Image generator could not start")));
    child.stdout.on("data", (chunk) => {
      if (settled) return;
      size += chunk.length;
      if (size >= opts.stdoutMax) {
        chunks.length = 0;
        finish(new ImageProviderError("Image generator output is too large"));
        return;
      }
      chunks.push(chunk);
    });
    child.stdout.on("error", () => {});
    child.on("exit", () => {
      // Anything the program left behind in its group goes with it; this also
      // closes pipes a leftover process would otherwise hold open.
      if (killTimer) clearTimeout(killTimer);
      killGroup(child, "SIGKILL");
    });
    child.on("close", (code, signal) => {
      running.delete(child);
      if (settled) return;
      if (code !== 0 || signal) { finish(new ImageProviderError(opts.failMessage || "Image generator failed")); return; }
      let value;
      try {
        value = verify(Buffer.concat(chunks, size));
      } catch (err) {
        finish(err instanceof ImageProviderError ? err : new ImageProviderError(opts.failMessage || "Image generator failed"));
        return;
      }
      finish(null, value);
    });
    child.stdin.on("error", () => {}); // the program may exit without reading
    child.stdin.end(JSON.stringify(input));
  });
}

function runProvider(bin, request, opts) {
  return runProcess(bin, request, opts, (png) => {
    verifyPng(png, request.width, request.height);
    return png;
  });
}

function createProvider(options = {}) {
  const opts = {
    env: options.env || process.env,
    timeoutMs: options.timeoutMs || LIMITS.timeoutMs,
    killGraceMs: options.killGraceMs || LIMITS.killGraceMs,
    stdoutMax: Math.min(options.stdoutMax || LIMITS.stdoutMax, LIMITS.stdoutMax),
  };
  let queue = Promise.resolve(); // one generation at a time: models are memory-heavy

  function available() {
    return resolveBin(opts.env) !== null;
  }

  async function generate(job) {
    const request = validateJob(job);
    const bin = resolveBin(opts.env);
    if (!bin) fail("Image generator is not configured");
    const ticket = job.ticket;
    const result = queue.then(() => runProvider(bin, request, opts));
    queue = result.catch(() => {});
    const png = await result;
    return { ticket, base64: png.toString("base64") };
  }

  return { available, generate };
}

const shared = createProvider();
module.exports = {
  available: shared.available,
  generate: shared.generate,
  createProvider,
  runProcess,
  resolveBin,
  trustedFile,
  childEnv,
  validateJob,
  verifyPng,
  ImageProviderError,
  LIMITS,
};
