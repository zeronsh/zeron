// Configured generation providers for the design-lab worker: raster models,
// SVG generators and approved stock photo sources, each set up by the person
// on this machine. Nothing here downloads models, reads credentials or opens
// a network connection itself.
//
// DESIGN_LAB_GENERATORS names an absolute JSON file the person controls
// (not world-writable):
//
//   { "providers": [
//     { "id": "flux-schnell", "label": "FLUX schnell", "kind": "image", "hint": "fast",
//       "bin": "/abs/path/to/exe", "references": true },
//     { "id": "starvector", "label": "StarVector", "kind": "svg", "bin": "/abs/exe" },
//     { "id": "studio", "label": "Studio library", "kind": "stock", "dir": "/abs/photos" },
//     { "id": "unsplash", "label": "Unsplash", "kind": "stock", "bin": "/abs/exe" } ] }
//
// DESIGN_LAB_IMAGE_BIN (the older single-model setting) adds
// { id: "local", label: "Local model", kind: "image" }.
//
// Executables get one JSON object on stdin and no arguments:
//   image: {kind, prompt, width, height, seed?, references?: [base64]} -> one PNG of that size
//   svg:   {kind, prompt, width, height, seed?, references?}            -> one SVG document (UTF-8)
//   stock: {kind, query}                                                -> JSON {base64, attribution}
// A stock directory holds index.json, {"photos": [{file, keywords, title, photographer,
// photographer_url, source, source_url, license, license_url}]}, beside the files.
// Only the ids, labels, kinds and hints in list() ever reach the plugin.
"use strict";
const fs = require("node:fs");
const path = require("node:path");
const P = require("./image-provider.cjs");

const { ImageProviderError } = P;
const fail = (message) => { throw new ImageProviderError(message); };

const LIMITS = Object.freeze({
  providers: 16,
  configMax: 64 * 1024,
  svgMax: 2 * 1024 * 1024,
  references: 4,
  referenceMax: 4 * 1024 * 1024, // base64 characters each
  queryMax: 100,
  stockMax: 15 * 1024 * 1024,
  stockIndexMax: 2 * 1024 * 1024,
  svgTimeoutMs: 300000, // vector generation can take minutes
  stockTimeoutMs: 30000,
});
const KINDS = new Set(["image", "svg", "stock"]);
const HINTS = new Set(["fast", "detailed"]);
const ID = /^[a-z0-9][a-z0-9_.-]{0,47}$/;
const JOB_KEYS = new Set(["ticket", "kind", "provider", "prompt", "width", "height", "seed", "references"]);
const ATTRIBUTION_KEYS = ["title", "photographer", "photographer_url", "source", "source_url", "license", "license_url"];

function cleanLabel(value, fallback) {
  if (typeof value !== "string") return fallback;
  const text = value.replace(/[\u0000-\u001f\u007f]/g, " ").replace(/\s+/g, " ").trim();
  return text ? [...text].slice(0, 48).join("") : fallback;
}

// Reads and validates the configuration. Invalid entries are skipped, never
// guessed at; the list is recomputed on each call so edits apply live.
function readConfig(env) {
  const out = [];
  const seen = new Set();
  const add = (entry) => {
    if (out.length >= LIMITS.providers || seen.has(entry.id)) return;
    seen.add(entry.id);
    out.push(entry);
  };
  const file = P.trustedFile(env.DESIGN_LAB_GENERATORS, false);
  if (file) {
    let config = null;
    try {
      if (fs.statSync(file).size <= LIMITS.configMax) config = JSON.parse(fs.readFileSync(file, "utf8"));
    } catch { config = null; }
    const list = config && Array.isArray(config.providers) ? config.providers : [];
    for (const raw of list) {
      if (!raw || typeof raw !== "object" || typeof raw.id !== "string" || !ID.test(raw.id)) continue;
      if (!KINDS.has(raw.kind)) continue;
      const entry = {
        id: raw.id, kind: raw.kind, label: cleanLabel(raw.label, raw.id),
        hint: HINTS.has(raw.hint) ? raw.hint : undefined,
        references: raw.references === true && raw.kind !== "stock",
      };
      if (raw.kind === "stock" && typeof raw.dir === "string") {
        const dir = trustedDir(raw.dir);
        if (!dir) continue;
        entry.dir = dir;
      } else {
        const bin = P.trustedFile(raw.bin, true);
        if (!bin) continue;
        entry.bin = bin;
      }
      add(entry);
    }
  }
  const legacy = P.resolveBin(env);
  if (legacy) add({ id: "local", kind: "image", label: "Local model", bin: legacy, references: false });
  return out;
}

function trustedDir(dir) {
  if (typeof dir !== "string" || dir.includes("\0") || !path.isAbsolute(dir)) return null;
  try {
    const st = fs.lstatSync(dir);
    if (!st.isDirectory()) return null;
    if (process.platform !== "win32" && (st.mode & 0o002)) return null;
    return dir;
  } catch {
    return null;
  }
}

function imageMime(buf) {
  if (buf.length >= 8 && buf.subarray(0, 8).equals(Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]))) return "image/png";
  if (buf.length >= 3 && buf[0] === 0xff && buf[1] === 0xd8 && buf[2] === 0xff) return "image/jpeg";
  if (buf.length >= 12 && buf.toString("latin1", 0, 4) === "RIFF" && buf.toString("latin1", 8, 12) === "WEBP") return "image/webp";
  return null;
}

function validateReferences(list) {
  if (list == null) return [];
  if (!Array.isArray(list) || list.length > LIMITS.references) fail(`Use at most ${LIMITS.references} reference images`);
  return list.map((ref) => {
    if (typeof ref !== "string" || ref.length === 0 || ref.length > LIMITS.referenceMax || !/^[A-Za-z0-9+/=]+$/.test(ref)) {
      fail("Reference images must be PNG, JPEG or WebP up to 3 MiB");
    }
    if (!imageMime(Buffer.from(ref.slice(0, 64), "base64"))) fail("Reference images must be PNG, JPEG or WebP up to 3 MiB");
    return ref;
  });
}

function validateJob(job, entry) {
  if (job === null || typeof job !== "object" || Array.isArray(job)) fail("Invalid generation job");
  for (const key of Object.keys(job)) if (!JOB_KEYS.has(key)) fail("Unsupported generation option");
  if (entry.kind === "stock") {
    if (typeof job.prompt !== "string") fail("Search for something");
    const query = job.prompt.replace(/[\u0000-\u001f\u007f]/g, " ").replace(/\s+/g, " ").trim();
    if (!query) fail("Search for something");
    if ([...query].length > LIMITS.queryMax) fail(`Stock queries are limited to ${LIMITS.queryMax} characters`);
    return { kind: "stock", query };
  }
  const base = P.validateJob({ prompt: job.prompt, width: job.width, height: job.height, seed: job.seed });
  const request = { kind: entry.kind, ...base };
  const refs = validateReferences(job.references);
  if (refs.length && entry.references) request.references = refs;
  return request;
}

// SVG output: one standalone document, no scripts, event handlers, external
// references or entity declarations. The plugin's own converter reads it.
function verifySvg(buf) {
  if (buf.length === 0 || buf.length > LIMITS.svgMax) fail("SVG generator returned no usable SVG");
  const text = buf.toString("utf8");
  if (Buffer.byteLength(text, "utf8") !== buf.length || text.includes("�")) fail("SVG generator returned invalid text");
  const body = text.replace(/^﻿/, "").trim();
  if (!/^(<\?xml[^>]*\?>\s*)?(<!--[\s\S]*?-->\s*)*<svg[\s>]/i.test(body) || !/<\/svg>\s*$/i.test(body)) {
    fail("SVG generator returned no usable SVG");
  }
  if (/<!ENTITY|<!DOCTYPE|<script|<foreignObject|<iframe|<object|<embed/i.test(body)) fail("SVG contains unsupported elements");
  if (/\son[a-z]+\s*=/i.test(body)) fail("SVG contains event handlers");
  if (/(?:href|src)\s*=\s*["']\s*(?:https?:|\/\/|file:|javascript:)/i.test(body) || /url\(\s*["']?\s*(?:https?:|\/\/|file:)/i.test(body)) {
    fail("SVG references external resources");
  }
  return body;
}

function cleanAttribution(raw) {
  if (!raw || typeof raw !== "object") fail("Stock photo has no licence details");
  const out = {};
  for (const key of ATTRIBUTION_KEYS) {
    const v = raw[key];
    if (typeof v !== "string") continue;
    const text = v.replace(/[\u0000-\u001f\u007f]/g, " ").trim().slice(0, key.endsWith("_url") ? 512 : 160);
    if (!text) continue;
    if (key.endsWith("_url") && !/^https:\/\/[^\s"'<>]+$/.test(text)) continue;
    out[key] = text;
  }
  if (!out.license || !(out.photographer || out.source)) fail("Stock photo has no licence details");
  return out;
}

function words(text) {
  return String(text).toLowerCase().split(/[^\p{L}\p{N}]+/u).filter((w) => w.length > 1);
}

function searchDir(entry, query) {
  const indexFile = path.join(entry.dir, "index.json");
  let index;
  try {
    const st = fs.lstatSync(indexFile);
    if (!st.isFile() || st.size > LIMITS.stockIndexMax) throw Error();
    index = JSON.parse(fs.readFileSync(indexFile, "utf8"));
  } catch {
    fail("Stock library index is missing or invalid");
  }
  const photos = Array.isArray(index && index.photos) ? index.photos : [];
  const want = words(query);
  let best = null, bestScore = 0;
  for (const photo of photos) {
    if (!photo || typeof photo.file !== "string" || photo.file !== path.basename(photo.file) || photo.file.startsWith(".")) continue;
    const have = new Set([...words(photo.title || ""), ...(Array.isArray(photo.keywords) ? photo.keywords.flatMap(words) : [])]);
    let score = 0;
    for (const w of want) if (have.has(w)) score += 1;
    if (score > bestScore) { best = photo; bestScore = score; }
  }
  if (!best) fail("No stock photo matches this search");
  const attribution = cleanAttribution(best);
  const file = path.join(entry.dir, best.file);
  let bytes;
  try {
    const st = fs.lstatSync(file);
    if (!st.isFile() || st.size > LIMITS.stockMax) throw Error();
    bytes = fs.readFileSync(file);
  } catch {
    fail("Stock photo file is missing");
  }
  if (!imageMime(bytes)) fail("Stock photo must be PNG, JPEG or WebP");
  return { base64: bytes.toString("base64"), attribution };
}

function verifyStockReply(buf) {
  let reply;
  try { reply = JSON.parse(buf.toString("utf8")); } catch { fail("Stock source returned an invalid reply"); }
  if (!reply || typeof reply.base64 !== "string" || reply.base64.length > LIMITS.stockMax * 4 / 3 + 4) {
    fail(reply && typeof reply.error === "string" && /^No /.test(reply.error) ? "No stock photo matches this search" : "Stock source returned no photo");
  }
  const bytes = Buffer.from(reply.base64, "base64");
  if (!imageMime(bytes)) fail("Stock photo must be PNG, JPEG or WebP");
  return { base64: bytes.toString("base64"), attribution: cleanAttribution(reply.attribution) };
}

function createGenerators(options = {}) {
  const env = options.env || process.env;
  const base = {
    env,
    killGraceMs: options.killGraceMs || P.LIMITS.killGraceMs,
    stdoutMax: P.LIMITS.stdoutMax,
  };
  let queue = Promise.resolve(); // one model at a time: they are memory-heavy

  function list() {
    return readConfig(env).map((e) => {
      const row = { id: e.id, label: e.label, kind: e.kind };
      if (e.hint) row.hint = e.hint;
      if (e.references) row.references = true;
      return row;
    });
  }

  function find(job) {
    const all = readConfig(env);
    const kind = job && job.kind;
    const id = job && job.provider;
    const entry = all.find((e) => e.id === id && e.kind === kind)
      || (id == null ? all.find((e) => e.kind === kind) : null);
    if (!entry) fail(kind === "svg" ? "SVG generator is not configured" : kind === "stock" ? "Stock source is not configured" : "Image generator is not configured");
    return entry;
  }

  // -> {ticket, base64} | {ticket, svg} | {ticket, base64, attribution}
  async function generate(job, signal) {
    const entry = find(job);
    const request = validateJob(job, entry);
    const ticket = job.ticket;
    const opts = { ...base, signal };
    let run;
    if (entry.kind === "image") {
      run = () => P.runProcess(entry.bin, request, { ...opts, timeoutMs: options.timeoutMs || P.LIMITS.timeoutMs }, (png) => {
        P.verifyPng(png, request.width, request.height);
        return { base64: png.toString("base64") };
      });
    } else if (entry.kind === "svg") {
      run = () => P.runProcess(entry.bin, request, { ...opts, timeoutMs: options.svgTimeoutMs || LIMITS.svgTimeoutMs,
        timeoutMessage: "SVG generator timed out", failMessage: "SVG generator failed" }, (buf) => ({ svg: verifySvg(buf) }));
    } else if (entry.dir) {
      run = async () => searchDir(entry, request.query);
    } else {
      run = () => P.runProcess(entry.bin, request, { ...opts, timeoutMs: options.stockTimeoutMs || LIMITS.stockTimeoutMs,
        timeoutMessage: "Stock source timed out", failMessage: "Stock source failed" }, verifyStockReply);
    }
    const result = queue.then(() => {
      if (signal && signal.aborted) fail("Generation was cancelled");
      return run();
    });
    queue = result.catch(() => {});
    return { ticket, ...(await result) };
  }

  return { list, generate };
}

module.exports = { createGenerators, verifySvg, validateJob, cleanAttribution, imageMime, readConfig, LIMITS };
