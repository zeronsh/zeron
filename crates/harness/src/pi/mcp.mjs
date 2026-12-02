// Per-run Zeron delegation bridge. No global settings or packages are modified.
import { spawn } from "node:child_process";
import { createInterface } from "node:readline";

export default function (pi) {
  const config = JSON.parse(process.env.ZERON_PI_MCP);
  let child, lines, nextId = 0;
  const pending = new Map();
  function fail(error) {
    for (const request of [...pending.values()]) request.reject(error);
  }
  function close() {
    fail(new Error("Zeron MCP connection closed"));
    lines?.close();
    child?.kill();
    child = undefined;
  }
  function rpc(method, params, signal) {
    if (!child?.stdin.writable) return Promise.reject(new Error("Zeron MCP is not connected"));
    if (signal?.aborted) return Promise.reject(new Error("Zeron MCP request cancelled"));
    return new Promise((resolve, reject) => {
      const id = ++nextId;
      const cleanup = () => {
        clearTimeout(timer);
        signal?.removeEventListener("abort", abort);
        pending.delete(id);
      };
      const abort = () => {
        child?.stdin.write(JSON.stringify({jsonrpc: "2.0", method: "notifications/cancelled", params: {requestId: id}}) + "\n");
        cleanup();
        reject(new Error("Zeron MCP request cancelled"));
      };
      // wait_for_turn can legitimately wait several minutes.
      const timer = setTimeout(() => {
        cleanup();
        reject(new Error(`Zeron MCP ${method} timed out`));
      }, method === "tools/call" ? 660_000 : 30_000);
      pending.set(id, {
        resolve: value => { cleanup(); resolve(value); },
        reject: error => { cleanup(); reject(error); },
      });
      signal?.addEventListener("abort", abort, {once: true});
      child.stdin.write(JSON.stringify({jsonrpc: "2.0", id, method, params}) + "\n", error => {
        if (error) pending.get(id)?.reject(error);
      });
    });
  }
  const registeredTools = new Set();
  const activeCatalog = new Map();
  const retiredTools = new Set();
  let syncInFlight = null;
  let syncPending = false;
  let syncRevision = 0;

  async function fetchToolsList() {
    const tools = [];
    const seenCursors = new Set();
    let cursor;
    for (let page = 0; page < 50; page++) {
      const result = await rpc("tools/list", cursor ? {cursor} : {});
      if (Array.isArray(result?.tools)) tools.push(...result.tools);
      const next = typeof result?.nextCursor === "string" && result.nextCursor ? result.nextCursor : undefined;
      if (!next) {
        cursor = undefined;
        break;
      }
      if (seenCursors.has(next)) {
        throw new Error("Zeron MCP tools/list returned a repeated pagination cursor");
      }
      seenCursors.add(next);
      cursor = next;
    }
    if (cursor) {
      throw new Error("Zeron MCP tools/list exceeded 50 pagination pages");
    }
    return tools;
  }

  function applyTools(tools) {
    const nextNames = new Set();
    const nextCatalog = new Map();
    for (const tool of tools) {
      if (!tool || typeof tool.name !== "string" || !tool.name) continue;
      const fullName = `${config.name}_${tool.name}`;
      nextNames.add(fullName);
      nextCatalog.set(fullName, tool.name);
      pi.registerTool({
        name: fullName, label: `${config.name === "zeron" ? "Zeron" : config.name}: ${tool.name}`,
        description: tool.description, parameters: tool.inputSchema,
        async execute(_id, args, signal) {
          if (!activeCatalog.has(fullName)) {
            throw new Error(`Zeron tool "${tool.name}" is no longer available`);
          }
          const result = await rpc("tools/call", {name: tool.name, arguments: args}, signal);
          if (result.isError) throw new Error(result.content?.filter(c => c.type === "text").map(c => c.text).join("\n") || "Zeron tool failed");
          return {content: result.content, details: result.structuredContent ?? {}};
        },
      });
    }
    activeCatalog.clear();
    for (const [k, v] of nextCatalog) activeCatalog.set(k, v);

    // Reconcile removals against the previously registered set without silently
    // forgetting tools we could not remove.
    const toDeactivate = new Set();
    const toReactivate = new Set();
    for (const name of nextNames) {
      if (retiredTools.has(name)) {
        toReactivate.add(name);
      }
    }
    for (const prev of [...registeredTools]) {
      if (!nextNames.has(prev)) {
        if (typeof pi.unregisterTool === "function") {
          pi.unregisterTool(prev);
          registeredTools.delete(prev);
          retiredTools.delete(prev);
        } else {
          toDeactivate.add(prev);
          retiredTools.add(prev);
        }
      }
    }
    if (
      (toDeactivate.size > 0 || toReactivate.size > 0) &&
      typeof pi.getActiveTools === "function" &&
      typeof pi.setActiveTools === "function"
    ) {
      const current = pi.getActiveTools();
      if (Array.isArray(current)) {
        const nextActive = current.filter(name => !toDeactivate.has(name));
        for (const name of toReactivate) {
          if (!nextActive.includes(name)) nextActive.push(name);
        }
        pi.setActiveTools(nextActive);
        for (const name of toReactivate) retiredTools.delete(name);
      }
    }
    for (const name of nextNames) registeredTools.add(name);
  }

  function syncTools() {
    syncPending = true;
    if (syncInFlight) return syncInFlight;
    syncInFlight = (async () => {
      try {
        while (syncPending) {
          syncPending = false;
          const rev = ++syncRevision;
          const tools = await fetchToolsList();
          // Only publish if no newer invalidation superseded this fetch.
          if (rev === syncRevision && !syncPending) {
            applyTools(tools);
          }
        }
      } finally {
        syncInFlight = null;
      }
    })();
    return syncInFlight;
  }
  pi.on("session_start", async () => {
    close();
    child = spawn(config.command, config.args, {
      env: {...process.env, ...config.env}, stdio: ["pipe", "pipe", "inherit"],
    });
    const owned = child;
    const failed = error => { if (child === owned) fail(error); };
    child.on("error", failed);
    child.on("exit", () => failed(new Error("Zeron MCP server exited")));
    child.stdin.on("error", failed);
    lines = createInterface({input: child.stdout});
    lines.on("line", line => {
      let message;
      try { message = JSON.parse(line); } catch { return; }
      if (message.method === "notifications/tools/list_changed" && message.id === undefined) {
        syncRevision++;
        syncTools().catch(err => {
          console.error(`[zeron-pi-mcp] tools refresh failed: ${err?.message || err}`);
        });
        return;
      }
      const request = pending.get(message.id);
      if (!request) return;
      if (message.error) request.reject(new Error(message.error.message));
      else request.resolve(message.result);
    });
    try {
      await rpc("initialize", {protocolVersion: "2024-11-05", capabilities: {}, clientInfo: {name: "zeron-pi", version: "1"}});
      child.stdin.write(JSON.stringify({jsonrpc: "2.0", method: "notifications/initialized"}) + "\n");
      await syncTools();
    } catch (error) {
      close();
      throw error;
    }
  });
  pi.on("session_shutdown", close);
  process.once("exit", close);
}
