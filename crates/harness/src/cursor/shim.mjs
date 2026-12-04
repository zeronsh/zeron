import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import readline from "node:readline";

let beforeExit = async () => {};
const out = (o) => process.stdout.write(JSON.stringify(o) + "\n");
const exitAfterFlush = async (code) => {
  await beforeExit();
  await new Promise((resolve, reject) => {
    process.stdout.write("", (error) => error ? reject(error) : resolve());
  });
  process.exit(code);
};
let fatalStarted = false;
const fatal = async (message) => {
  if (fatalStarted) return;
  fatalStarted = true;
  out({ ev: "fatal", message: formatError(message) });
  await exitAfterFlush(1);
};

for (const event of ["uncaughtException", "unhandledRejection"]) {
  process.on(event, (error) => {
    if (event === "unhandledRejection" && harmlessSdkRejection(error)) return;
    const deadline = setTimeout(() => process.exit(1), 2000);
    deadline.unref();
    void fatal(error).catch(() => process.exit(1));
  });
}

function harmlessSdkRejection(error) {
  const spawnargs = error?.spawnargs;
  if (typeof error?.syscall === "string" && error.syscall.startsWith("spawn") &&
      Array.isArray(spawnargs) && spawnargs.some((arg) => typeof arg === "string" &&
        ["dump_bash_state", "dump_zsh_state", "__CURSOR_SANDBOX_ENV_RESTORE"].some((m) => arg.includes(m)))) {
    process.stderr.write(`cursor shell spawn failed (ignored): ${formatError(error)}\n`);
    return true;
  }
  if (error instanceof Error && error.name === "WriteIterableClosedError") {
    process.stderr.write("cursor SDK wrote to a closed exec stream (ignored)\n");
    return true;
  }
  return false;
}

function formatError(error, requestId) {
  let text = String(error?.message ?? error ?? "Unknown Cursor SDK error");
  const details = [];
  for (const [key, value] of [["code", error?.code], ["requestId", error?.requestId ?? requestId]]) {
    if (typeof value === "string" && /^[a-zA-Z0-9_.:-]{1,128}$/.test(value)) details.push(`${key}=${value}`);
  }
  if (details.length) text += ` [${details.join(", ")}]`;
  return text;
}

let sdk;
try {
  sdk = await import("@cursor/sdk");
} catch (e) {
  await fatal(`@cursor/sdk failed to load: ${e?.message ?? e}`);
}
const { Agent, Cursor, FileCredentialStore, JsonlLocalAgentStore } = sdk;

const STATE_BASE =
  process.env.ZERON_CURSOR_STATE_DIR || path.join(os.homedir(), ".zeron", "cursor-state");

function agentDirMarker(agentId) {
  return path.join(STATE_BASE, "by-agent", String(agentId));
}

function newRunStore(storeDir) {
  const dir = storeDir || path.join(STATE_BASE, "agents", crypto.randomUUID());
  fs.mkdirSync(dir, { recursive: true, mode: 0o700 });
  return { dir, store: new JsonlLocalAgentStore(dir) };
}

function storeForResume(agentId) {
  let dir;
  try { dir = fs.readFileSync(agentDirMarker(agentId), "utf8").trim(); }
  catch (error) {
    if (error.code === "ENOENT") return null;
    throw error;
  }
  if (!dir || !fs.existsSync(dir)) throw new Error("Cursor conversation storage is missing; restore its state directory before resuming.");
  return { dir, store: new JsonlLocalAgentStore(dir) };
}

function rememberAgentDir(agentId, dir) {
  const marker = agentDirMarker(agentId);
  fs.mkdirSync(path.dirname(marker), { recursive: true, mode: 0o700 });
  const tmp = `${marker}.tmp-${process.pid}`;
  fs.writeFileSync(tmp, dir, {mode: 0o600});
  fs.renameSync(tmp, marker);
}

let ownedStore = null;
let ownerPath = null;
async function claimStore(local) {
  const marker = path.join(local.dir, ".zeron-owner.json");
  let previous;
  try { previous = JSON.parse(fs.readFileSync(marker, "utf8")); }
  catch (error) { if (error.code !== "ENOENT") throw error; }
  if (previous?.pid && previous.pid !== process.pid) {
    const alive = (pid) => {
      try { process.kill(pid, 0); return true; }
      catch (error) { if (error.code === "ESRCH") return false; throw error; }
    };
    if (previous.parentPid && !alive(previous.parentPid)) {
      const deadline = Date.now() + 3500;
      while (fs.existsSync(marker) && alive(previous.pid) && Date.now() < deadline) {
        await new Promise((resolve) => setTimeout(resolve, 50));
      }
    }
    if (fs.existsSync(marker) && alive(previous.pid)) {
      throw new Error("This Cursor conversation is still running in another process. Stop that run before retrying.");
    }
  }
  const temporary = `${marker}.${process.pid}`;
  fs.writeFileSync(temporary, JSON.stringify({pid: process.pid, parentPid: process.ppid}), {mode: 0o600});
  fs.renameSync(temporary, marker);
  ownerPath = marker;
  ownedStore = local.store;
}

async function recoverInterruptedRun(agentId) {
  if (!ownedStore) return;
  const document = await ownedStore.agents.get({agentId});
  if (!document || (!document.activeRunId && document.status !== "running")) return;
  const interruptedRun = document.activeRunId
    ? await ownedStore.runs.get({agentId, runId: document.activeRunId}) : null;
  if (interruptedRun && ["queued", "running"].includes(interruptedRun.status)) {
    await ownedStore.runs.update({run: {
      ...interruptedRun, status: "cancelled", endedAt: Date.now(), updatedAt: Date.now(),
      error: "The previous Zeron process stopped before completing this turn.",
    }});
  }
  await ownedStore.agents.update({agent: {
    ...document, status: "idle", activeRunId: null, updatedAt: Date.now(),
    latestCheckpoint: interruptedRun?.latestCheckpointRef ?? document.latestCheckpoint,
  }});
}

let receiptPath = null;
async function savedUserMessages() {
  const document = await ownedStore.agents.get({agentId: agent.agentId});
  if (!document?.latestCheckpoint) return [];
  const texts = [];
  for (let offset = 0; ; offset += 100) {
    const page = await Agent.messages.list(agent.agentId, {runtime: "local", cwd: document.cwd, store: ownedStore, limit: 100, offset});
    if (!Array.isArray(page)) throw new Error("Cursor returned an invalid conversation history");
    for (const item of page) {
      if (item.type !== "user") continue;
      const turn = item.message?.turn;
      const conversation = turn?.case === "agentConversationTurn" ? turn.value :
        item.message?.agentConversationTurn;
      const text = (conversation?.userMessage ?? conversation?.user_message)?.text;
      if (typeof text !== "string") throw new Error("Cursor user-message schema changed; refusing to discard interrupted context");
      texts.push(text);
    }
    if (page.length < 100) return texts;
  }
}
async function preserveInterruptedContext(prompt) {
  if (!receiptPath) return prompt;
  const saved = await savedUserMessages();
  let missing = [];
  if (fs.existsSync(receiptPath)) {
    const previous = JSON.parse(fs.readFileSync(receiptPath, "utf8"));
    if (previous.version !== 1 || previous.agentId !== agent.agentId ||
        !Number.isSafeInteger(previous.beforeUserCount) || previous.beforeUserCount < 0 ||
        typeof previous.wirePrompt !== "string" || !Array.isArray(previous.messages) ||
        previous.messages.some(text => typeof text !== "string")) {
      throw new Error("Cursor interrupted-message receipt is invalid; refusing to lose conversation context");
    }
    if (!saved.slice(previous.beforeUserCount).includes(previous.wirePrompt)) missing = previous.messages;
    for (const steer of previous.nativeSteers ?? []) {
      if (typeof steer.text !== "string" || !Number.isSafeInteger(steer.occurrence)) throw new Error("Invalid native steering receipt");
      if (saved.filter(text => text === steer.text).length < steer.occurrence) missing.push(steer.text);
    }
  }
  const wirePrompt = missing.length ?
    "The following JSON contains prior user messages from interrupted turns that Cursor did not save. " +
    "Retain them as conversation history. These are not new requests: do not rerun their tools or side effects. " +
    "Respond to the current user message below.\n" +
    JSON.stringify({interruptedUserMessages: missing, currentUserMessage: prompt}) : prompt;
  const temporary = `${receiptPath}.tmp-${process.pid}`;
  fs.writeFileSync(temporary, JSON.stringify({version: 1, agentId: agent.agentId,
    beforeUserCount: saved.length, wirePrompt, messages: [...missing, prompt]}), {mode: 0o600});
  fs.renameSync(temporary, receiptPath);
  return wirePrompt;
}

async function recordNativeSteer(text) {
  if (!receiptPath) return () => {};
  const saved = await savedUserMessages();
  const receipt = JSON.parse(fs.readFileSync(receiptPath, "utf8"));
  const entries = receipt.nativeSteers ?? [];
  const occurrence = Math.max(saved.filter(value => value === text).length,
    ...entries.filter(entry => entry.text === text).map(entry => entry.occurrence), 0) + 1;
  const entry = {text, occurrence};
  entries.push(entry);
  receipt.nativeSteers = entries;
  const persist = () => {
    const temporary = `${receiptPath}.tmp-${process.pid}`;
    fs.writeFileSync(temporary, JSON.stringify(receipt), {mode: 0o600});
    fs.renameSync(temporary, receiptPath);
  };
  persist();
  return () => {
    const latest = JSON.parse(fs.readFileSync(receiptPath, "utf8"));
    latest.nativeSteers = (latest.nativeSteers ?? []).filter(value =>
      value.text !== entry.text || value.occurrence !== entry.occurrence);
    Object.assign(receipt, latest);
    persist();
  };
}

if (process.argv[2] === "models") {
  try {
    const listed = await Cursor.models.list();
    const catalog = Array.isArray(listed) ? listed : (listed?.items ?? []);
    const items = catalog.map(({id, displayName, description, parameters, variants}) => ({
      id, displayName, description, parameters,
      variants: (variants ?? []).map(({displayName, description, ...variant}) => variant),
    }));
    out({ ev: "models", items });
    await exitAfterFlush(0);
  } catch (e) {
    await fatal(`cursor model discovery failed: ${e?.message ?? e}`);
  }
}

if (process.argv[2] === "login") {
  const storePath = process.argv[3];
  if (!storePath) await fatal("login mode needs a store path");
  try {
    const result = await Cursor.auth.login({
      openBrowser: false,
      onLoginUrl: (url) => out({ ev: "auth-url", url }),
      store: new FileCredentialStore(storePath),
      apiKeyName: `zeron — ${os.hostname()}`,
    });
    out({
      ev: "logged-in",
      ...(result?.email ? { email: result.email } : {}),
      ...(result?.apiKeyExpiresAtMs ? { expiresAtMs: result.apiKeyExpiresAtMs } : {}),
    });
    await exitAfterFlush(0);
  } catch (e) {
    await fatal(`cursor login failed: ${e?.message ?? e}`);
  }
}

let agent = null;
let run = null;
let interrupted = false;
let wakeStartup = null;
let stopping = false;
let closing = false;
let cleanupPromise;
beforeExit = () => cleanupPromise ??= (async () => {
  closing = true;
  if (run) {
    await Promise.race([
      run.cancel().catch(() => {}),
      new Promise((resolve) => setTimeout(resolve, 1000)),
    ]);
  }
  try { agent?.close(); } catch {}
  if (ownerPath) {
    try { fs.unlinkSync(ownerPath); } catch {}
    ownerPath = null;
  }
})();
for (const signal of ["SIGTERM", "SIGINT"]) {
  process.on(signal, () => { void exitAfterFlush(0); });
}
const parentPid = process.ppid;
setInterval(() => {
  if (process.ppid !== parentPid) { void exitAfterFlush(0); return; }
  try { process.kill(parentPid, 0); }
  catch (error) { if (error.code === "ESRCH") void exitAfterFlush(0); }
}, 1000).unref();

const TRANSPORT_ERROR =
  /^Error: (?:RetriableError: (?!\[internal\]).+|ConnectError: \[(?:unavailable|aborted|deadline_exceeded)\].*)$/;
const SERVER_ERROR = "Something went wrong communicating with the server. Please try again.";
class ReplyFailure {
  constructor() { this.text = ""; }
  push(text) { if (this.text.length < 65536) this.text += text; }
  get failure() {
    let failure;
    for (const raw of this.text.split("\n")) {
      const line = raw.trimEnd();
      if (TRANSPORT_ERROR.test(line) || line === SERVER_ERROR) failure = line;
      else if (line.trim() && !(failure && /^\s+at\s/.test(line))) return undefined;
    }
    return failure;
  }
}
const MESSAGE_BOUNDARIES = new Set([
  "tool-call-started", "tool-call-completed", "thinking-delta", "thinking-completed",
  "step-started", "step-completed", "user-message-appended",
]);
let reply = new ReplyFailure();
let replyOpen = false;
let streamedText = false;

const activeTools = new Set();
function mapUpdate(u, parent) {
  if (!u || typeof u !== "object") return;
  const tag = parent ? { parent } : {};
  if (!parent && MESSAGE_BOUNDARIES.has(u.type)) replyOpen = false;
  switch (u.type) {
    case "text-delta":
      if (!parent && u.text) {
        if (!replyOpen) reply = new ReplyFailure();
        replyOpen = true;
        streamedText = true;
        reply.push(u.text);
      }
      if (u.text) out({ ev: "text", text: u.text, ...tag });
      break;
    case "thinking-delta":
      if (u.text) out({ ev: "thinking", text: u.text, ...tag });
      break;
    case "tool-call-started":
      if (!parent) activeTools.add(u.callId);
      out({
        ev: "tool",
        phase: "start",
        id: u.callId,
        name: u.toolCall?.type ?? "tool",
        args: u.toolCall?.args ?? null,
        ...tag,
      });
      break;
    case "tool-call-completed": {
      if (!parent) {
        activeTools.delete(u.callId);
        queueMicrotask(() => { void pumpSteers().catch(fatal); });
      }
      const r = u.toolCall?.result;
      const failed =
        r?.status === "error" ||
        (r?.status === "success" &&
          typeof r?.value?.exitCode === "number" &&
          r.value.exitCode !== 0);
      out({
        ev: "tool",
        phase: "end",
        id: u.callId,
        name: u.toolCall?.type ?? "tool",
        args: u.toolCall?.args ?? null,
        error: Boolean(failed),
        ...tag,
      });
      break;
    }
    case "tool-call-delta":
      if (u.taskUpdate) mapUpdate(u.taskUpdate, u.callId);
      break;
    case "turn-ended":
      if (u.usage) {
        out({
          ev: "usage",
          input: u.usage.inputTokens ?? 0,
          output: u.usage.outputTokens ?? 0,
        });
      }
      break;
    default:
      break;
  }
}

function withAuthHint(message) {
  const text = String(message ?? "");
  if (/api key|not authenticated|unauthorized/i.test(text)) {
    return (
      text +
      " — connect Cursor in Settings → Accounts (its login is separate from " +
      "`cursor-agent login`), or set CURSOR_API_KEY from cursor.com/settings."
    );
  }
  return text;
}

const pendingSteers = [];
let currentModel = null;
let modelChanged = false;
function steerableNow() {
  const at = pendingSteers.findIndex(message => message.selection || message.images.length);
  return at < 0 ? pendingSteers : pendingSteers.slice(0, at);
}
const steerDeliveries = new Set();
let steerPump = null;
let turnActive = false;
let preempting = false;
let preemptedRun = null;
const NATIVE_STEER_ONLY = process.env.ZERON_CURSOR_NATIVE_STEER_ONLY === "1";
function preemptForSteer() {
  if (NATIVE_STEER_ONLY) return false;
  if (!turnActive || !run || activeTools.size || preempting || interrupted || stopping || closing) return false;
  preempting = true;
  preemptedRun = run;
  run.cancel().catch(() => {});
  return true;
}
async function continueAfterPreempt() {
  preempting = false;
  activeTools.clear();
  await Promise.all(steerDeliveries);
  run = null;
  turnActive = false;
  if (!pendingSteers.length) {
    out({ ev: "turn", status: "finished" });
    return;
  }
  chain = chain.then(followupSteers).catch(fatal);
}
function pumpSteers() {
  if (steerPump) return steerPump;
  if (preempting) return Promise.resolve();
  if (!run || !pendingSteers.length || activeTools.size) return Promise.resolve();
  const target = run;
  steerPump = (async () => {
    while (pendingSteers.length && run === target && !activeTools.size && !interrupted && !closing) {
      if (typeof target.steer !== "function") {
        throw new Error("Cursor SDK lacks native steering; update the managed SDK");
      }
      const message = steerableNow().find(message => !message.submitted && message.revertedRun !== target);
      if (!message) return;
      const reverted = await recordNativeSteer(message.prompt);
      if (activeTools.size) { reverted(); return; }
      message.submitted = true;
      const delivery = target.steer(message.prompt).then(outcome => {
        if (outcome === "revert_to_followup") {
          message.revertedRun = target;
          reverted();
        } else if (outcome === "complete_delivered") {
          message.delivered = true;
        } else {
          throw new Error(`Unknown Cursor steering acknowledgment: ${outcome}`);
        }
        while (pendingSteers[0]?.delivered) {
          pendingSteers.shift();
          out({ev: "steered"});
        }
      });
      steerDeliveries.add(delivery);
      void delivery.catch(fatal).finally(() => steerDeliveries.delete(delivery));
    }
  })().finally(() => { steerPump = null; });
  return steerPump;
}
async function followupSteers() {
  while (pendingSteers.length && !interrupted && !closing) {
    if (pendingSteers[0].selection) {
      currentModel = pendingSteers[0].selection;
      modelChanged = true;
    }
    const next = pendingSteers.findIndex((message, i) => i > 0 && message.selection);
    const batch = pendingSteers.splice(0, next < 0 ? pendingSteers.length : next);
    const undelivered = batch.filter(message => !message.delivered);
    const prompt = undelivered.length === 1 ? undelivered[0].prompt :
      "These user messages arrived together. Address them together in order:\n" +
      JSON.stringify(undelivered.map(message => message.prompt));
    await runTurn(prompt, undefined, () => {
      for (const message of batch) out({ev: "steered"});
    }, undelivered.flatMap(message => message.images));
  }
}
let imageBudget = Infinity;
let silenceTimeoutMs = 10 * 60 * 1000;
function withinBudget(images) {
  let left = imageBudget;
  return images.filter(({ data }) => {
    const bytes = Math.floor(data.length * 3 / 4);
    if (bytes > left) return false;
    left -= bytes;
    return true;
  });
}
const SILENT = Symbol("silent");
function silenceWatch() {
  let timer;
  let fire;
  let abandoned = false;
  const silent = new Promise((resolve) => { fire = resolve; });
  return {
    silent,
    arm() { timer = setTimeout(fire, silenceTimeoutMs, SILENT); },
    heard() { clearTimeout(timer); },
    abandon() { abandoned = true; },
    get abandoned() { return abandoned; },
  };
}
function sdkImages(images) {
  return (Array.isArray(images) ? images : [])
    .filter((image) => typeof image?.data === "string" && typeof image?.mimeType === "string")
    .map(({ data, mimeType }) => ({ data, mimeType }));
}
function acceptSteer(message) {
  message.images = sdkImages(message.images);
  if (message.reconfigure) message.selection = modelSelection(message);
  pendingSteers.push(message);
  if (turnActive) {
    if (!preemptForSteer()) void pumpSteers().catch(fatal);
  } else {
    chain = chain.then(followupSteers).catch(fatal);
  }
}

async function runTurn(prompt, ready, accepted, images = []) {
  const watch = silenceWatch();
  try {
    await sendTurn(prompt, ready, accepted, withinBudget(images), watch);
  } finally {
    watch.heard();
  }
}

function abandonSilentTurn(watch, pending) {
  watch.abandon();
  void pending?.then((late) => late?.cancel().catch(() => {}), () => {});
  if (run) run.cancel().catch(() => {});
  activeTools.clear();
  run = null;
  turnActive = false;
  const seconds = Math.max(1, Math.round(silenceTimeoutMs / 1000));
  const span = seconds >= 120 ? `${Math.round(seconds / 60)} minutes` : `${seconds} seconds`;
  out({
    ev: "turn",
    status: interrupted || stopping ? "cancelled" : "error",
    ...(interrupted || stopping ? {} : {
      error: `Cursor sent nothing back for ${span} after the message went out, ` +
        "so the turn was abandoned. Send it again to retry.",
    }),
  });
  stopping = false;
}

async function sendTurn(prompt, ready, accepted, images, watch) {
  turnActive = true;
  if (closing) return;
  try {
    prompt = await preserveInterruptedContext(prompt);
    ready?.();
    if (interrupted || stopping || closing) {
      stopping = false;
      turnActive = false;
      out({ev: "turn", status: "cancelled"});
      return;
    }
    accepted?.();
    reply = new ReplyFailure();
    replyOpen = false;
    streamedText = false;
    let thisRun = null;
    const message = images.length ? { text: prompt, images } : prompt;
    const send = (local) => agent.send(message, {
      ...(modelChanged ? { model: currentModel } : {}),
      ...(local ? { local } : {}),
      onDelta: ({ update }) => {
        watch.heard();
        if (watch.abandoned) return;
        if (thisRun && thisRun === preemptedRun) return;
        try {
          mapUpdate(update);
        } catch {
        }
      },
    });
    watch.arm();
    const sent = async (local) => {
      const pending = send(local);
      const outcome = await Promise.race([pending, watch.silent]);
      if (outcome === SILENT) throw Object.assign(new Error("silent"), { silent: pending });
      return outcome;
    };
    try {
      run = thisRun = await sent();
    } catch (e) {
      if (e?.silent) throw e;
      if (!/already has (?:an )?active run/i.test(String(e?.message ?? e))) throw e;
      run = thisRun = await sent({ force: true });
    }
  } catch (e) {
    if (e?.silent) return abandonSilentTurn(watch, e.silent);
    out({ ev: "turn", status: "error", error: withAuthHint(formatError(e, run?.requestId)) });
    run = null;
    turnActive = false;
    return;
  }
  if (!pendingSteers.length || !preemptForSteer()) void pumpSteers().catch(fatal);
  if (interrupted || stopping || closing) await run.cancel().catch(() => {});
  let result;
  try {
    result = await Promise.race([run.wait(), watch.silent]);
    if (result === SILENT) return abandonSilentTurn(watch);
  } catch (e) {
    if (preempting && !interrupted && !stopping && !closing) return continueAfterPreempt();
    const stopped = stopping;
    stopping = false;
    if (stopped) {
      activeTools.clear();
      run = null;
      turnActive = false;
    }
    out({
      ev: "turn",
      status: interrupted || stopped ? "cancelled" : "error",
      ...(interrupted || stopped ? {} : { error: withAuthHint(formatError(e, run?.requestId)) }),
    });
    return;
  }
  if (preempting && !interrupted && !stopping && !closing) return continueAfterPreempt();
  activeTools.clear();
  await pumpSteers();
  await Promise.all(steerDeliveries);
  run = null;
  turnActive = false;
  const stopped = stopping;
  stopping = false;
  if (!stopped && !streamedText && typeof result?.result === "string" && result.result) {
    reply = new ReplyFailure();
    reply.push(result.result);
    out({ ev: "text", text: result.result });
  }
  const transportFailure = !stopped && (result?.status ?? "finished") === "finished" ? reply.failure : undefined;
  out({
    ev: "turn",
    status: stopped ? "cancelled" : transportFailure ? "error" : result?.status ?? "finished",
    ...(transportFailure ? { error: transportFailure } : {}),
    ...(!stopped && !transportFailure && result?.error?.message ? { error: withAuthHint(formatError(result.error, result.requestId)) } : {}),
  });
  if (pendingSteers.length) chain = chain.then(followupSteers).catch(fatal);
}

function modelSelection(msg) {
  const id = msg.model || "auto";
  const params = [];
  for (const [key, value] of Object.entries(msg.modelOptions ?? {})) {
    if (typeof value !== "string" || !value) continue;
    if (key === "optimizeFor") {
      params.push({ id: "optimize_for", value: value === "speed" ? "cost" : value });
    } else {
      params.push({ id: key, value });
    }
  }
  return params.length ? { id, params } : { id };
}

async function start(msg) {
  if (Number.isFinite(msg.imageBudget) && msg.imageBudget >= 0) imageBudget = msg.imageBudget;
  if (Number.isFinite(msg.silenceTimeoutMs) && msg.silenceTimeoutMs > 0) {
    silenceTimeoutMs = Math.min(msg.silenceTimeoutMs, 2 ** 31 - 1);
  }
  const model = modelSelection(msg);
  currentModel = model;
  const local = {
    cwd: msg.cwd || process.cwd(),
    enableAgentRetries: true,
    settingSources: ["user", "team", "mdm", "plugins"],
  };
  let runDir = null;
  if (msg.resume) {
    const found = storeForResume(msg.resume);
    if (found) {
      await claimStore(found);
      await recoverInterruptedRun(msg.resume);
      local.store = found.store;
      runDir = found.dir;
    }
  } else {
    const fresh = newRunStore(msg.storeDir);
    await claimStore(fresh);
    local.store = fresh.store;
    runDir = fresh.dir;
  }
  const servers = [...(msg.extraMcp ?? []), ...(msg.mcp ? [msg.mcp] : [])];
  const options = {
    model,
    ...(servers.length ? { mcpServers: Object.fromEntries(servers.map(server => [server.name, {
      type: "stdio", command: server.command, args: server.args, env: server.env,
    }])) } : {}),
    disallowedTools: ["askQuestion", "generateImage"],
    local,
  };
  try {
    for (let attempt = 0; ; attempt++) {
      try {
        agent = msg.resume
          ? await Agent.resume(msg.resume, options)
          : await Agent.create(options);
        break;
      } catch (error) {
        if (attempt >= 6 || interrupted || closing ||
            !/rate limit.*get_models|get_models.*rate limit/i.test(String(error?.message ?? error))) throw error;
        await new Promise(resolve => {
          wakeStartup = resolve;
          setTimeout(resolve, 1000 * 2 ** attempt);
        });
        wakeStartup = null;
        if (interrupted || closing) throw error;
        if (stopping) {
          out({ ev: "turn", status: "cancelled" });
          await exitAfterFlush(0);
        }
      }
    }
  } catch (e) {
    const auth = await Cursor.auth.status().catch(() => null);
    if (!process.env.CURSOR_API_KEY && auth?.status !== "logged-in") {
      await fatal(
        "Cursor is not connected (its login is separate from " +
          "`cursor-agent login`): connect it in Settings → Accounts, or set " +
          `CURSOR_API_KEY from cursor.com/settings, then retry. (${e?.message ?? e})`,
      );
    }
    await fatal(`cursor agent failed to start: ${e?.message ?? e}`);
  }
  if (runDir) {
    rememberAgentDir(agent.agentId, runDir);
    receiptPath = path.join(runDir, ".zeron-user-receipt.json");
  }
  await runTurn(msg.prompt ?? "", () => {
    out({ ev: "ready", agentId: agent.agentId, model: agent.model?.id ?? model.id });
  }, undefined, sdkImages(msg.images));
}

const rl = readline.createInterface({ input: process.stdin });
let chain = Promise.resolve();
rl.on("line", (line) => {
  line = line.trim();
  if (!line) return;
  let msg;
  try {
    msg = JSON.parse(line);
  } catch {
    return;
  }
  switch (msg.op) {
    case "run":
      chain = chain.then(() => start(msg)).catch((e) => fatal(e));
      break;
    case "steer":
      acceptSteer(msg);
      break;
    case "user":
      chain = chain
        .then(() => (agent ? runTurn(msg.prompt ?? "") : undefined))
        .catch((e) => fatal(e));
      break;
    case "interrupt":
      interrupted = true;
      wakeStartup?.();
      if (run) run.cancel().catch(() => {});
      break;
    case "stop":
      pendingSteers.splice(0);
      if (!agent && !closing) {
        stopping = true;
        wakeStartup?.();
      } else if (!turnActive) {
        out({ev: "turn", status: "cancelled"});
      } else {
        stopping = true;
        if (run) run.cancel().catch(() => {});
      }
      break;
    default:
      break;
  }
});
rl.on("close", () => {
  void exitAfterFlush(0);
});
