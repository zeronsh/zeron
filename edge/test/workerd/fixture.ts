import { handleAttachmentBlob, handleToolSidecarBlob } from "../../src/attachment-blobs";
import { chatRoute } from "../../src/chat-route";
import { DurableObject, WorkerEntrypoint } from "cloudflare:workers";
import { authenticate } from "../../src/auth";
import { handlePublicCardRoute, handleUsernameRoute } from "../../src/card-routes";
import { publicCardGate } from "../../src/card-gate";
import { handleAdminRoute } from "../../src/cloud/billing";
import {
  autoWakeCloudDevice,
  handleBillingPublicRoute,
  handleCloudRoute,
  handleRunnerPublicRoute
} from "../../src/cloud/routes";
import type { Env } from "../../src/env";
import { dialDeviceRoom } from "../../src/device-link";
import { deviceParam, forward, isRegistryRowsSafeToRetry } from "../../src/forward";
import { runnerChatGate, runnerDeviceGate } from "../../src/runner-access";
import type { RunnerDrop } from "../../src/runner-revocation";
import { previewRoute } from "../../src/preview-route";
import { releaseRoute } from "../../src/releases";
import { modelListRoute } from "../../src/model-list";
import { runnerRefusal } from "../../src/runner-policy";
import { handleVaultRoute } from "../../src/vault-routes";
import { handleUserDirectoryRoute } from "../../src/user-directory";
import { handleOnboardingRoute } from "../../src/onboarding-routes";
import { handlePluginKeyRoute } from "../../src/plugin-keys";
import { handleAdminDashboard, isAdminHost } from "../../src/admin-ui";
import { handleAuthRoute } from "../../src/auth-routes";
import { handleErrorIngest, withEdgeFetchErrorHandling } from "../../src/errors";
export { DeviceRoom } from "../../src/device-room";
export { ChatRoom } from "../../src/chat-room";
export { PreviewRoom } from "../../src/preview-room";
export { RegistryRoom } from "../../src/registry-room";
export { CloudAccount } from "../../src/cloud/cloud-account";
export { CloudIndex } from "../../src/cloud/cloud-index";
export { UserDirectory } from "../../src/user-directory";
export { PrReviewer } from "../../src/pr-reviewer-do";
export { DeleteWorkflow, ProvisionWorkflow, SleepWorkflow, WakeWorkflow } from "../../src/cloud/workflows";
export { AccountPurgeWorkflow } from "../../src/account-purge";

export class TestLogRoom extends DurableObject {}

type Caller = { userId: string; orgId: string; kind: string; deviceId?: string };
const vaultCalls: { method: string; args: unknown[] }[] = [];
const STATUS = { connections: [], devices: [], available: true };
const rebindConnections = new Map<string, Map<string, string[]>>();
const ACCOUNTS = [{ slot: "a1", status: "connected", active: true, kind: "oauth", account: "me@example.com", authorizedDevices: ["cloud-1"], createdAt: 1, updatedAt: 1 }];

export class VaultStub extends WorkerEntrypoint {
  private answer(method: string, args: unknown[], value: unknown) {
    vaultCalls.push({ method, args });
    const caller = args[0] as Caller;
    if (caller.userId.startsWith("vault-throw")) throw new Error("vault exploded");
    if (caller.userId.startsWith("vault-fail")) {
      return { ok: false, error: "needs_reconnect", message: "Reconnect Codex.", status: 409 };
    }
    if (caller.userId.startsWith("vault-weird")) return { ok: false, error: "upstream", message: "odd", status: 200 };
    if (caller.userId.startsWith("vault-down")) return { ok: false, error: "unavailable", message: "KMS down", status: 503 };
    return { ok: true, value };
  }
  private connections(caller: Caller) {
    if (!caller.userId.startsWith("rebind")) return STATUS;
    const mine = rebindConnections.get(caller.userId) ?? new Map<string, string[]>();
    return {
      ...STATUS,
      connections: [...mine].map(([provider, authorizedDevices]) => ({ provider, status: "connected", authorizedDevices, updatedAt: 1 }))
    };
  }
  status(caller: Caller) { return this.answer("status", [caller], this.connections(caller)); }
  putCredential(caller: Caller, provider: string, req: unknown) { return this.answer("putCredential", [caller, provider, req], STATUS); }
  authorize(caller: Caller, provider: string, devices: string[]) {
    if (caller.userId.startsWith("rebind")) {
      const mine = rebindConnections.get(caller.userId) ?? new Map<string, string[]>();
      mine.set(provider, devices);
      rebindConnections.set(caller.userId, mine);
    }
    return this.answer("authorize", [caller, provider, devices], this.connections(caller));
  }
  disconnect(caller: Caller, provider: string) { return this.answer("disconnect", [caller, provider], STATUS); }
  purgeUser(userId: string) {
    vaultCalls.push({ method: "purgeUser", args: [userId] });
    return { ok: true, value: { pendingRevocations: 0 } };
  }
  enrollDevice(caller: Caller, req: unknown) { return this.answer("enrollDevice", [caller, req], STATUS); }
  revokeDevice(caller: Caller, deviceId: string) { return this.answer("revokeDevice", [caller, deviceId], STATUS); }
  setDisabled(caller: Caller, disabled: boolean) { return this.answer("setDisabled", [caller, disabled], STATUS); }
  grant(caller: Caller, req: { provider: string }) {
    return this.answer("grant", [caller, req], { provider: req.provider, accessToken: "tok", expiresAt: 1, generation: 1 });
  }
  grantMany(caller: Caller, req: { providers: string[] }) {
    return this.answer("grantMany", [caller, req], {
      grants: req.providers.map((provider) => ({ provider, accessToken: "tok", expiresAt: 1, generation: 1 })),
      missing: []
    });
  }
  githubDeviceStart(caller: Caller, devices: string[]) {
    return this.answer("githubDeviceStart", [caller, devices], { flowId: "f1", userCode: "ABCD-1234", verificationUri: "https://github.com/login/device", intervalSecs: 5, expiresAt: 1 });
  }
  githubDevicePoll(caller: Caller, flowId: string) { return this.answer("githubDevicePoll", [caller, flowId], { state: "pending" }); }
  githubRepos(caller: Caller, query?: string) {
    return this.answer("githubRepos", [caller, query], [
      { fullName: "acme/app", cloneUrl: "https://github.com/acme/app.git", defaultBranch: "main", private: true, pushedAt: 2 }
    ]);
  }
  githubListing(caller: Caller, query?: string) {
    return this.answer("githubListing", [caller, query], {
      repos: [
        { fullName: "acme/app", cloneUrl: "https://github.com/acme/app.git", defaultBranch: "main", private: true, pushedAt: 2, installationId: 7, account: "ada", accounts: ["ada"] }
      ],
      installations: [{ id: 7, target: "acme", targetType: "Organization", reachedBy: ["ada"] }]
    });
  }
  githubBranches(caller: Caller, repo: string) {
    return this.answer("githubBranches", [caller, repo], ["main", "dev"]);
  }
  accounts(caller: Caller, provider: string) { return this.answer("accounts", [caller, provider], ACCOUNTS); }
  activateAccount(caller: Caller, provider: string, slot: string | null) {
    return this.answer("activateAccount", [caller, provider, slot], ACCOUNTS);
  }
  forgetAccount(caller: Caller, provider: string, slot: string) { return this.answer("forgetAccount", [caller, provider, slot], []); }
  renameAccount(caller: Caller, provider: string, slot: string, displayName: string | null) {
    return this.answer("renameAccount", [caller, provider, slot, displayName], ACCOUNTS);
  }
  accountUsage(caller: Caller, provider: string, slot: string) {
    return this.answer("accountUsage", [caller, provider, slot], { body: { five_hour: { utilization: 10 } }, fetchedAt: 1 });
  }
  listConnections(caller: Caller, kind?: string) {
    return this.answer("listConnections", [caller, kind], { disabled: false, connections: [] });
  }
  putConnection(caller: Caller, id: string, req: Record<string, unknown>) {
    const kind = id.startsWith("plugin:") ? "plugin" : "mcp";
    return this.answer("putConnection", [caller, id, req], {
      id,
      kind,
      name: String(req.name ?? id),
      url: String(req.url ?? "https://example.com/mcp"),
      transport: req.transport === "sse" ? "sse" : "http",
      enabled: req.enabled !== false,
      authKind: req.authKind ?? "none",
      status: req.authKind === "none" || req.material ? "connected" : "needs_auth",
      headerKeys: [],
      scopes: Array.isArray(req.scopes) ? req.scopes : [],
      authorizedDevices: Array.isArray(req.authorizedDevices) ? req.authorizedDevices : ["*"],
      updatedAt: 1
    });
  }
  updateConnection(caller: Caller, id: string, patch: Record<string, unknown>) {
    const kind = id.startsWith("plugin:") ? "plugin" : "mcp";
    return this.answer("updateConnection", [caller, id, patch], {
      id,
      kind,
      name: String(patch.name ?? id),
      url: String(patch.url ?? "https://example.com/mcp"),
      transport: patch.transport === "sse" ? "sse" : "http",
      enabled: patch.enabled !== false,
      authKind: "none",
      status: "connected",
      headerKeys: [],
      scopes: [],
      authorizedDevices: Array.isArray(patch.authorizedDevices) ? patch.authorizedDevices : ["*"],
      updatedAt: 2
    });
  }
  deleteConnection(caller: Caller, id: string) {
    return this.answer("deleteConnection", [caller, id], { deleted: true });
  }
  disconnectConnectionAuth(caller: Caller, id: string) {
    const kind = id.startsWith("plugin:") ? "plugin" : "mcp";
    return this.answer("disconnectConnectionAuth", [caller, id], {
      id,
      kind,
      name: id,
      url: "https://example.com/mcp",
      transport: "http",
      enabled: true,
      authKind: "oauth",
      status: "needs_auth",
      headerKeys: [],
      scopes: [],
      authorizedDevices: ["*"],
      updatedAt: 3
    });
  }
  grantConnection(caller: Caller, req: { id: string }) {
    return this.answer("grantConnection", [caller, req], {
      id: req.id,
      url: "https://example.com/mcp",
      transport: "http",
      headers: { Authorization: "Bearer conn-tok" },
      generation: 1
    });
  }
  grantConnections(caller: Caller, req: { ids: string[] }) {
    return this.answer("grantConnections", [caller, req], {
      grants: req.ids.map((id) => ({
        id,
        url: "https://example.com/mcp",
        transport: "http",
        headers: { Authorization: "Bearer conn-tok" },
        generation: 1
      })),
      missing: []
    });
  }
  adminGithubAppInfo() {
    vaultCalls.push({ method: "adminGithubAppInfo", args: [] });
    return {
      ok: true,
      value: {
        configured: true,
        slug: "zeronsh",
        installUrl: "https://github.com/apps/zeronsh/installations/new",
        installations: [
          {
            id: 174087877,
            target: "zeronsh",
            targetType: "Organization",
            repos: [
              { fullName: "zeronsh/zeron", defaultBranch: "main", private: true, pushedAt: Date.now() }
            ]
          },
          {
            id: 999999999,
            target: "external-customer",
            targetType: "Organization",
            repos: [
              { fullName: "external-customer/private-app", defaultBranch: "main", private: true, pushedAt: Date.now() }
            ]
          }
        ]
      }
    };
  }
  adminGithubBotToken(request: {
    repo?: string;
    owner?: string;
    permissions?: "read" | "write";
    ownerProofToken?: string;
    expectedRepoId?: number;
  }) {
    vaultCalls.push({ method: "adminGithubBotToken", args: [request] });
    const owner = (request.owner ?? request.repo?.split("/")[0] ?? "zeronsh").toLowerCase();
    if (owner !== "zeronsh") {
      const hasValidRepoId =
        typeof request.expectedRepoId === "number" &&
        Number.isSafeInteger(request.expectedRepoId) &&
        request.expectedRepoId > 0;
      if (!hasValidRepoId) {
        return {
          ok: false,
          error: "forbidden",
          message: `External repo "${request.repo ?? owner}" requires expectedRepoId.`,
          status: 403
        };
      }
      if (request.ownerProofToken && owner === "alice-work" && request.repo && request.ownerProofToken.includes("alice_work")) {
        return {
          ok: false,
          error: "not_found",
          message: `Zeron GitHub App is not installed on "${owner}"`,
          status: 404
        };
      }
      if (request.ownerProofToken && owner === "alice-gh" && request.repo) {
        if (request.repo.toLowerCase() === "alice-gh/no-bot-app") {
          return {
            ok: false,
            error: "not_found",
            message: `Zeron GitHub App is not installed on "${owner}"`,
            status: 404
          };
        }
        if (request.repo.toLowerCase() === "alice-gh/personal-app" && request.expectedRepoId !== 5001) {
          return {
            ok: false,
            error: "forbidden",
            message: `Repository ID mismatch for "${request.repo}" (expected ${request.expectedRepoId}, live 5001).`,
            status: 403
          };
        }
        return {
          ok: true,
          value: {
            token: "ghs_alice_bot_token",
            expiresAt: Date.now() + 3600_000,
            installationId: 7030001,
            owner: "alice-gh",
            appSlug: "zeronsh"
          }
        };
      }
      return {
        ok: false,
        error: "forbidden",
        message: `Zeron Admin bot access is restricted to first-party Zeron organizations (blocked '${owner}').`,
        status: 403
      };
    }
    return {
      ok: true,
      value: {
        token: "ghs_test_bot_token",
        expiresAt: Date.now() + 3600_000,
        installationId: 174087877,
        owner: "zeronsh",
        appSlug: "zeronsh"
      }
    };
  }
  adminGithubDeviceStart() {
    vaultCalls.push({ method: "adminGithubDeviceStart", args: [] });
    return {
      ok: true,
      value: {
        deviceCode: "dev_code_123",
        userCode: "ZRN1-2345",
        verificationUri: "https://github.com/login/device",
        expiresInSecs: 900,
        intervalSecs: 5
      }
    };
  }
  adminGithubDevicePoll(deviceCode: string, intervalSecs: number) {
    vaultCalls.push({ method: "adminGithubDevicePoll", args: [deviceCode, intervalSecs] });
    if (deviceCode === "dev_code_done") {
      return {
        ok: true,
        value: {
          state: "connected",
          tokens: {
            accessToken: "ghu_test_admin_user",
            login: "admin-gh",
            avatarUrl: "https://avatars.githubusercontent.com/u/1?v=4"
          }
        }
      };
    }
    return { ok: true, value: { state: "pending" } };
  }
  adminGithubRefreshUserToken(refreshToken: string) {
    vaultCalls.push({ method: "adminGithubRefreshUserToken", args: [refreshToken] });
    return {
      ok: true,
      value: {
        accessToken: "ghu_refreshed_user",
        expiresAt: Date.now() + 8 * 3600_000,
        refreshToken: "ghr_new_refresh"
      }
    };
  }
  calls() { return vaultCalls; }
}

const json = (value: unknown, status = 200) =>
  new Response(JSON.stringify(value), { status, headers: { "content-type": "application/json" } });

export default {
  async fetch(request: Request, env: Env, ctx: ExecutionContext): Promise<Response> {
    const url = new URL(request.url);
    return withEdgeFetchErrorHandling(request, env, ctx, url, () => routeFixture(request, env, ctx, url));
  }
};

const routeFixture = async (request: Request, env: Env, ctx: ExecutionContext, url: URL): Promise<Response> => {
    if (isAdminHost(url)) return handleAdminDashboard(request, env, url);
    const release = await releaseRoute(request, env, url);
    if (release) return release;
    const modelList = await modelListRoute(request, env, url);
    if (modelList) return modelList;
    const errorIngest = await handleErrorIngest(request, env, url);
    if (errorIngest) return errorIngest;
    const authRouted = await handleAuthRoute(request, env, url, ctx);
    if (authRouted) return authRouted;
    const admin = await handleAdminRoute(request, env, url);
    if (admin) return admin;
    const billing = await handleBillingPublicRoute(request, env, url);
    if (billing) return billing;
    const runner = await handleRunnerPublicRoute(request, env, url);
    if (runner) return runner;
    const users = await handleUserDirectoryRoute(request, env, url);
    if (users) return users;
    const card = await publicCardGate(request, env, url, () => handlePublicCardRoute(request, env, ctx, url));
    if (card) return card;
    const auth = await authenticate(env, request);
    if (!auth) return new Response("Unauthorized", { status: 401 });
    const refused = runnerRefusal(auth, request.method, url);
    if (refused) return json({ error: "forbidden", message: refused }, 403);
    const username = await handleUsernameRoute(request, env, auth, url);
    if (username) return username;
    const onboarding = await handleOnboardingRoute(request, env, auth, url);
    if (onboarding) return onboarding;
    const pluginKeys = await handlePluginKeyRoute(request, env, auth, url);
    if (pluginKeys) return pluginKeys;
    const cloud = await handleCloudRoute(request, env, auth, url);
    if (cloud) return cloud;
    const vault = await handleVaultRoute(request, env, auth, url);
    if (vault) return vault;
    const preview = previewRoute(request, env, auth);
    if (preview) return preview;
    const parts = url.pathname.split("/").filter(Boolean);
    const id = /^[A-Za-z0-9_-]{1,128}$/;
    if (parts[0] === "device" && parts[1] && id.test(parts[1])) {
      const deviceId = parts[1];
      const room = `d2/${deviceId}`;
      let runnerEpoch: number | undefined;
      if (parts[2] === "ws" || parts[2] === "nudge") {
        const admission = await runnerDeviceGate(env, auth, deviceId);
        if (admission.refused) return admission.refused;
        runnerEpoch = admission.epoch;
      }
      if (parts[2] === "ws") {
        return dialDeviceRoom(env, auth, request, url, deviceId, runnerEpoch);
      }
      if (parts[2] === "nudge" && request.method === "POST") {
        autoWakeCloudDevice(env, ctx, auth, deviceId, env.CLOUD_EDGE_URL ?? url.origin);
        return forward(env.DEVICE_ROOMS, room, request, auth, "/nudge", "");
      }
      if (parts[2] === "status") return forward(env.DEVICE_ROOMS, room, request, auth, "/status", "");
      if (parts[2] === "sidecar" && parts[3]) return forward(env.DEVICE_ROOMS, room, request, auth, `/sidecar/${parts[3]}`, "");
    }
    if (parts[0] === "registry" && parts[1] === auth.orgId) {
      const room = `reg1/${parts[1]}/${auth.userId}`;
      if (parts[2] === "ws") return forward(env.REGISTRY_ROOMS, room, request, auth, "/ws", `?${deviceParam(url).replace(/^&/, "")}`);
      if (parts[2] === "rows" || parts[2] === "push" || parts[2] === "stats") {
        return forward(
          env.REGISTRY_ROOMS,
          room,
          request,
          auth,
          `/${parts[2]}`,
          url.search,
          undefined,
          undefined,
          undefined,
          parts[2] === "rows" && request.method === "GET"
            ? { safeToRetry: isRegistryRowsSafeToRetry(url, auth) }
            : undefined
        );
      }
    }
    let chatRunner: RunnerDrop | undefined;
    if (parts[0] === "chat2" && parts[1] && id.test(parts[1])) {
      const admission = await runnerChatGate(env, auth, parts[1]);
      if (admission.refused) return admission.refused;
      if (admission.epoch !== undefined && auth.deviceId) chatRunner = { device: auth.deviceId, epoch: admission.epoch };
    }
    const chat = chatRoute(request, env, auth.userId, undefined, chatRunner);
    if (chat) return chat;
    if (parts[0] === "blob" && parts.length === 4 && parts[2] === "attachments" && id.test(parts[1]) && id.test(parts[3])) {
      return handleAttachmentBlob(request, env, auth, parts[1], parts[3]);
    }
    if (parts[0] === "blob" && parts[1] && parts[2] && parts.length === 3) {
      return handleToolSidecarBlob(request, env, auth, parts[1], parts[2], 1024 * 1024);
    }
    return new Response("test fixture", { status: 404 });
};
