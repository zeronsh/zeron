#!/usr/bin/env node
// A manually started companion. The plugin cannot start processes or pass
// file paths, executables, gallery code or browser options to this worker.
"use strict";
const fs = require("node:fs");
const path = require("node:path");
const os = require("node:os");
const readline = require("node:readline");
const { spawn, execFile } = require("node:child_process");
const run = require("node:util").promisify(execFile);

async function render(job) {
  if (job.kind === 'artifact') {
    try {
      if (typeof job.data !== 'string' || job.data.length>11200000) throw Error();
      const raw=Buffer.from(job.data,'base64');
      const result=await require('./artifact.cjs').convert(raw,job.zip===true);
      return {ticket:job.ticket,artifact:result.text,warnings:result.warnings};
    } catch (error) {
      const safe=/^(Choose an artifact|Invalid or oversized ZIP|Export a standalone|This artifact needs JavaScript|Artifact is too large|Too many layers)/;
      return {ticket:job.ticket,error:safe.test(error.message)?error.message.slice(0,160):
        'Could not read this artifact offline. Try a standalone HTML export with embedded assets.'};
    }
  }
  const id = job.id;
  if (typeof id !== "string" || !/^[a-z0-9_-]{1,96}$/.test(id)) throw Error("Invalid shader ID");
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "zeron-render-"));
  try {
    const args = [path.join(__dirname, "render.cjs"), "--quiet", "--id", id, "--out", dir,
      "--width", job.gif ? "480" : "960", "--height", job.gif ? "270" : "540"];
    for (const key of ["text","time","uniforms","preset"]) {
      if (job[key] != null && job[key] !== "") {
        const value = String(job[key]);
        if (value.length > 4096) throw Error("Option too long");
        args.push("--" + key + "=" + value);
      }
    }
    if (job.gif) args.push("--gif", "--duration", "1.6", "--fps", "12");
    await run(process.execPath, args, {timeout: 21000});
    const output = fs.readFileSync(path.join(dir, id + (job.gif ? ".gif" : ".png")));
    return {ticket:job.ticket, base64:output.toString("base64")};
  } finally {
    fs.rmSync(dir,{recursive:true,force:true});
  }
}

async function renderReply(job, renderer) {
  try {
    return await renderer(job);
  } catch (err) {
    const message = String(err.stderr || "Could not render this shader").slice(0,320);
    return {ticket:job.ticket,error:message};
  }
}

// Optional generation. Only the person can turn it on, by configuring
// providers (generators.cjs) on this machine; a missing or broken setup just
// means generation is off. Prompts and provider details never reach a log,
// and failures carry only the adapters' own fixed messages.
const IMAGE_KEYS = ["ticket", "kind", "provider", "prompt", "width", "height", "seed", "references"];
const GEN_KINDS = new Set(["image", "svg", "stock"]);
const IMAGE_OFF = "Image generation is not set up";
const IMAGE_FAILED = "Could not generate this image";

function loadImageProvider() {
  try {
    const provider = require("./image-provider.cjs");
    if (typeof provider.available === "function" && typeof provider.generate === "function") return provider;
  } catch { /* not installed */ }
  return null;
}

// The configured providers, or an older single-model adapter as "local".
function loadGenerators(provider) {
  if (provider !== undefined) {
    if (!provider) return null;
    return {
      list: () => imagesOn(provider) ? [{id: "local", label: "Local model", kind: "image"}] : [],
      generate: (job) => {
        if (job.kind && job.kind !== "image") throw Object.assign(Error("Image generator is not configured"), {name: "ImageProviderError"});
        const request = {};
        for (const key of ["ticket", "kind", "prompt", "width", "height", "seed"]) if (job[key] != null) request[key] = job[key];
        request.kind = "image";
        return provider.generate(request);
      },
    };
  }
  try {
    return require("./generators.cjs").createGenerators();
  } catch {
    return loadImageProvider() ? loadGenerators(loadImageProvider()) : null;
  }
}

function imagesOn(provider) {
  try { return !!provider && provider.available() === true; } catch { return false; }
}

function providersOf(gens) {
  try { return gens ? gens.list() : []; } catch { return []; }
}

function imageError(err, prompt) {
  if (!err || err.name !== "ImageProviderError" || typeof err.message !== "string") return IMAGE_FAILED;
  const message = err.message.replace(/[\u0000-\u001f\u007f]/g, " ").trim().slice(0, 200);
  if (!message) return IMAGE_FAILED;
  if (typeof prompt === "string" && prompt.trim().length >= 4 && message.includes(prompt.trim().slice(0, 32))) return IMAGE_FAILED;
  return message;
}

async function imageReply(job, gens, signal) {
  const ticket = job.ticket;
  if (!gens || providersOf(gens).length === 0) return {ticket, error:IMAGE_OFF};
  const request = {};
  for (const key of IMAGE_KEYS) if (job[key] != null) request[key] = job[key];
  try {
    const out = await gens.generate(request, signal);
    if (out && typeof out.svg === "string" && out.svg !== "") return {ticket, svg:out.svg};
    if (!out || typeof out.base64 !== "string" || out.base64 === "") return {ticket, error:IMAGE_FAILED};
    const reply = {ticket, base64:out.base64};
    if (out.attribution && typeof out.attribution === "object") reply.attribution = out.attribution;
    return reply;
  } catch (err) {
    return {ticket, error:imageError(err, job.prompt)};
  }
}

// The CLI answers each line we write with exactly one line, in order, so all
// writes go through one queue. That lets an image (up to ~90 s) run beside the
// polling loop, so shader renders keep flowing while it generates.
function exchanger(input, output) {
  const lines = readline.createInterface({input})[Symbol.asyncIterator]();
  let chain = Promise.resolve();
  return data => {
    const reply = chain.then(async () => {
      output.write(JSON.stringify(data) + "\n");
      const next = await lines.next();
      if (next.done) throw Error("The renderer bridge closed");
      return JSON.parse(next.value);
    });
    chain = reply.catch(() => {});
    return reply;
  };
}

async function loop(input, output, deps = {}) {
  const renderer = deps.render || render;
  const gens = deps.generators !== undefined ? deps.generators : loadGenerators(deps.provider);
  const idleMs = deps.idleMs == null ? 650 : deps.idleMs;
  const exchange = exchanger(input, output);
  const live = deps.live || require("./live.cjs").createLive();
  // Project GLSL runs in its own isolated page (custom.cjs), never the gallery's.
  const customs = require("./custom.cjs");
  const custom = deps.custom || customs.createCustom();
  let warmUntil = 0;
  // (the provider list is re-read at most every two seconds, so edits to the
  // configuration apply without a restart)
  let listed = [], listedAt = -Infinity;
  const poll = () => {
    if (Date.now() - listedAt > 2000) { listed = providersOf(gens); listedAt = Date.now(); }
    if (listed.length === 0) return {live:true};
    const out = {images:listed.some(p => p.kind === "image"), live:true, providers:listed};
    return out;
  };
  let imaging = null, imagingTicket = null, imagingAbort = null;
  const cancelled = (job) => {
    if (job && Array.isArray(job.cancel) && imagingAbort && job.cancel.includes(imagingTicket)) imagingAbort.abort();
  };
  let baking = null;
  try {
  let job = await exchange(poll());
  for (;;) {
    cancelled(job);
    if (typeof job.ticket === "string" && GEN_KINDS.has(job.kind)) {
      if (imaging) {
        job = await exchange({ticket:job.ticket, error:"An image is generating. Try again shortly."});
        continue;
      }
      const abort = new AbortController();
      imagingTicket = job.ticket;
      imagingAbort = abort;
      imaging = imageReply(job, gens, abort.signal)
        .then(reply => exchange(reply))
        .catch(() => {})
        .finally(() => { imaging = null; imagingTicket = null; imagingAbort = null; });
      job = await exchange(poll());
    } else if (typeof job.ticket === "string" && (job.kind === "live" || job.kind === "custom")) {
      const reply = job.kind === "custom" ? await customs.reply(job, custom) : await renderReply(job, live.frame);
      warmUntil = Date.now() + 350;
      const ready = await exchange({...reply,more:true});
      job = ready.kind === "live" || ready.kind === "custom" ? ready : await exchange(poll());
    } else if (typeof job.ticket === "string") {
      // A PNG or GIF can occupy the exporter for seconds. The live
      // browser is independent, so keep serving the board during export.
      if (baking) {
        job = await exchange({ticket:job.ticket, error:"A shader is already rendering."});
        continue;
      }
      baking = renderReply(job, renderer)
        .then(reply => exchange(reply))
        .catch(() => {})
        .finally(() => { baking = null; });
      job = await exchange(poll());
    } else {
      if (job.idle) await new Promise(r => setTimeout(r, Date.now() < warmUntil ? 12 : idleMs));
      job = await exchange(poll());
    }
  }
  } finally { await live.close(); await custom.close(); }
}

async function main() {
  const cli = spawn(process.env.ZERON_BIN || "zeron", ["plugin", "design-renderer"],
    {stdio:["pipe","pipe","inherit"]});
  cli.on("error", (e) => {console.error(e.message); process.exitCode = 1;});
  cli.on("exit", code => {if (code) process.exitCode = code;});
  try {
    await loop(cli.stdout, cli.stdin);
  } catch (e) {
    if (e.message !== "The renderer bridge closed") throw e;
  } finally {
    cli.stdin.end();
  }
  // Keep the CLI's exit code: wait (briefly) for it to finish closing.
  if (cli.exitCode === null && cli.signalCode === null) {
    await new Promise(r => { cli.once("close", r); setTimeout(r, 2000).unref(); });
  }
}

// Exit explicitly: an image still generating when the bridge closes is
// stopped by the provider's exit hook instead of keeping us alive.
if (require.main === module) {
  main().then(() => process.exit(process.exitCode || 0),
    e => {console.error(e.message); process.exit(1);});
}
module.exports = {render, imageReply, loop};
