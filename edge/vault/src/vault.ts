import {
  LEGACY_VAULT_PROVIDERS,
  VAULT_PROVIDERS,
  type AdminGithubAppInfo,
  type AdminGithubAppInstallation,
  type AdminGithubBotToken,
  type AdminGithubBotTokenRequest,
  type AdminGithubDevicePoll,
  type AdminGithubDeviceStart,
  type AdminGithubUserTokens,
  type ConnectionGrant,
  type ConnectionGrantManyReply,
  type ConnectionGrantManyRequest,
  type ConnectionGrantRequest,
  type EnrollDeviceRequest,
  type GithubDevicePoll,
  type GithubDeviceStart,
  type GithubListingView,
  type GithubRepoView,
  type Grant,
  type GrantManyReply,
  type GrantManyRequest,
  type GrantRequest,
  type PutConnectionRequest,
  type PutCredentialRequest,
  type UpdateConnectionRequest,
  type VaultAccountView,
  type VaultCaller,
  type VaultConnectionKind,
  type VaultConnectionsView,
  type VaultConnectionView,
  type VaultProviderConnectionView,
  type VaultProviderId,
  type VaultResult,
  type VaultRpc,
  type VaultStatusView,
  type VaultUsageView
} from "./api";
import type { AuditEntry } from "./devices";
import type { Env } from "./env";
import { accountStub, connectionsStub, devicesStub } from "./names";
import { parseGithubToken, pollDeviceFlow, refreshGithub, startDeviceFlow } from "./providers/github";
import {
  appJwt,
  installUrl,
  isRepoFullName,
  listAppInstallations,
  listInstallationRepos,
  mintBotInstallationToken
} from "./providers/github-app";
import { fail, ok, type VaultFailure } from "./result";
import {
  isCaller,
  isConnectionGrantManyRequest,
  isConnectionGrantRequest,
  isConnectionId,
  isConnectionKind,
  isFlowId,
  isGrantManyRequest,
  isGrantRequest,
  isId,
  isProvider,
  parseDeviceList
} from "./validate";

const ACCOUNT_NAME_MAX = 200;

export class Vault implements VaultRpc {
  constructor(private readonly env: Env) {}

  status(caller: VaultCaller): Promise<VaultResult<VaultStatusView>> {
    return this.run(caller, {}, async (userId) => {
      const disabled = await this.userDisabled(userId);
      if (disabled) return disabled;
      return this.view(userId);
    });
  }

  putCredential(
    caller: VaultCaller,
    provider: VaultProviderId,
    request: PutCredentialRequest
  ): Promise<VaultResult<VaultStatusView>> {
    return this.run(caller, {}, async (userId) => {
      if (!isProvider(provider)) return fail("bad_request", "unknown provider");
      if (provider === "github") return fail("bad_request", "github connects through the device flow");
      const material = (request as Partial<PutCredentialRequest> | null)?.material;
      if (typeof material !== "object" || material === null) return fail("bad_request", "material is required");
      const devices = parseDeviceList(request.authorizedDevices);
      if (!devices) return fail("bad_request", "authorizedDevices must be a list of device ids");
      const disabled = await this.userDisabled(userId);
      if (disabled) return disabled;
      const profile = (request as Partial<PutCredentialRequest>).profile;
      if (profile !== undefined && (typeof profile !== "object" || profile === null)) {
        return fail("bad_request", "profile must be an object");
      }
      const put = await accountStub(this.env, userId, provider).put(userId, provider, material, devices, profile);
      if (!put.ok) return put;
      await this.audit(userId, { event: "upload", orgId: caller.orgId, provider, detail: `devices=${devices.length}` });
      return this.view(userId);
    });
  }

  authorize(
    caller: VaultCaller,
    provider: VaultProviderId,
    authorizedDevices: readonly string[]
  ): Promise<VaultResult<VaultStatusView>> {
    return this.run(caller, {}, async (userId) => {
      if (!isProvider(provider)) return fail("bad_request", "unknown provider");
      const devices = parseDeviceList(authorizedDevices);
      if (!devices) return fail("bad_request", "authorizedDevices must be a list of device ids");
      const disabled = await this.userDisabled(userId);
      if (disabled) return disabled;
      const result = await accountStub(this.env, userId, provider).authorize(userId, provider, devices);
      if (!result.ok) return result;
      await this.audit(userId, { event: "authorize", orgId: caller.orgId, provider, detail: devices.join(",") });
      return this.view(userId);
    });
  }

  disconnect(caller: VaultCaller, provider: VaultProviderId): Promise<VaultResult<VaultStatusView>> {
    return this.run(caller, {}, async (userId) => {
      if (!isProvider(provider)) return fail("bad_request", "unknown provider");
      const result = await accountStub(this.env, userId, provider).disconnect(userId, provider);
      if (!result.ok) return result;
      if (result.value.removed) await this.audit(userId, { event: "disconnect", orgId: caller.orgId, provider });
      return this.view(userId);
    });
  }

  enrollDevice(caller: VaultCaller, request: EnrollDeviceRequest): Promise<VaultResult<VaultStatusView>> {
    return this.run(caller, {}, async (userId) => {
      const body = request as Partial<EnrollDeviceRequest> | null;
      if (!body || !isId(body.deviceId) || (body.kind !== "laptop" && body.kind !== "cloud") || typeof body.publicKey !== "string") {
        return fail("bad_request", "expected {deviceId, kind: laptop|cloud, publicKey, parentId?}");
      }
      if (body.parentId !== undefined && !isId(body.parentId)) return fail("bad_request", "malformed parentId");
      const result = await devicesStub(this.env, userId).enroll(userId, caller.orgId, {
        deviceId: body.deviceId,
        kind: body.kind,
        publicKey: body.publicKey,
        ...(body.parentId !== undefined ? { parentId: body.parentId } : {})
      });
      if (!result.ok) return result;
      return this.view(userId);
    });
  }

  revokeDevice(caller: VaultCaller, deviceId: string): Promise<VaultResult<VaultStatusView>> {
    return this.run(caller, {}, async (userId) => {
      if (!isId(deviceId)) return fail("bad_request", "malformed deviceId");
      const result = await devicesStub(this.env, userId).revoke(userId, caller.orgId, deviceId);
      if (!result.ok) return result;
      return this.view(userId);
    });
  }

  setDisabled(caller: VaultCaller, disabled: boolean): Promise<VaultResult<VaultStatusView>> {
    return this.run(caller, {}, async (userId) => {
      if (typeof disabled !== "boolean") return fail("bad_request", "disabled must be a boolean");
      const result = await devicesStub(this.env, userId).setDisabled(userId, caller.orgId, disabled);
      if (!result.ok) return result;
      return this.view(userId);
    });
  }

  grant(caller: VaultCaller, request: GrantRequest): Promise<VaultResult<Grant>> {
    return this.run(caller, { runner: true }, async (userId) => {
      if (!isGrantRequest(request)) return fail("bad_request", "expected {provider, deviceId, ts, sig, repo?}");
      if (request.provider === "github" && request.repo === undefined) {
        return fail("bad_request", "github grants need the repository (owner/name) they are for");
      }
      if (caller.kind === "runner" && caller.deviceId !== request.deviceId) {
        return fail("forbidden", "runners may only request grants for their own device");
      }
      const devices = devicesStub(this.env, userId);
      const subject = request.forceRefresh
        ? request.slot !== undefined
          ? `${request.provider}:refresh:${request.slot}`
          : `${request.provider}:refresh`
        : request.slot !== undefined
          ? `${request.provider}:slot:${request.slot}`
          : undefined;
      const verified = await devices.verifyGrant(userId, caller.orgId, {
        provider: request.provider,
        ...(subject !== undefined ? { subject } : {}),
        deviceId: request.deviceId,
        ts: request.ts,
        sig: request.sig
      });
      if (!verified.ok) return verified;
      const grant = await accountStub(this.env, userId, request.provider).grant(
        userId,
        request.provider,
        request.deviceId,
        verified.value.parentId,
        request.repo,
        caller.kind === "runner" ? request.inheritFrom : undefined,
        request.supportsClaudeBaseUrl === true,
        request.forceRefresh,
        request.slot
      );
      await this.audit(userId, {
        event: grant.ok ? "grant" : "grant_denied",
        orgId: caller.orgId,
        deviceId: request.deviceId,
        provider: request.provider,
        detail: [grant.ok ? `generation ${grant.value.generation}` : grant.error, request.repo]
          .filter(Boolean)
          .join(" ")
      });
      return grant;
    });
  }

  grantMany(caller: VaultCaller, request: GrantManyRequest): Promise<VaultResult<GrantManyReply>> {
    return this.run(caller, { runner: true }, async (userId) => {
      if (!isGrantManyRequest(request)) {
        return fail("bad_request", "expected {providers (sorted, distinct, no github), deviceId, ts, sig}");
      }
      if (caller.kind === "runner" && caller.deviceId !== request.deviceId) {
        return fail("forbidden", "runners may only request grants for their own device");
      }
      const verified = await devicesStub(this.env, userId).verifyGrant(userId, caller.orgId, {
        provider: request.providers[0]!,
        subject: request.providers.join(","),
        deviceId: request.deviceId,
        ts: request.ts,
        sig: request.sig
      });
      if (!verified.ok) return verified;
      const results = await Promise.all(
        request.providers.map(async (provider) => {
          try {
            return {
              provider,
              result: await accountStub(this.env, userId, provider).grant(
                userId,
                provider,
                request.deviceId,
                verified.value.parentId,
                undefined, undefined, request.supportsClaudeBaseUrl === true
              )
            };
          } catch (error) {
            console.error(
              JSON.stringify({ event: "vault.error", provider, message: error instanceof Error ? error.message : String(error) })
            );
            return { provider, result: fail("unavailable", "internal vault error", 500) };
          }
        })
      );
      const grants: Grant[] = [];
      const missing: { provider: VaultProviderId; error: VaultFailure["error"]; message: string }[] = [];
      for (const { provider, result } of results) {
        if (result.ok) grants.push(result.value);
        else missing.push({ provider, error: result.error, message: result.message });
      }
      await this.audit(userId, {
        event: grants.length > 0 ? "grant" : "grant_denied",
        orgId: caller.orgId,
        deviceId: request.deviceId,
        detail: [
          ...grants.map((grant) => `${grant.provider}@${grant.generation}`),
          ...missing.map((miss) => `${miss.provider}:${miss.error}`)
        ].join(" ")
      });
      return ok({ grants, missing });
    });
  }

  githubDeviceStart(caller: VaultCaller, authorizedDevices: readonly string[]): Promise<VaultResult<GithubDeviceStart>> {
    return this.run(caller, {}, async (userId) => {
      const devices = parseDeviceList(authorizedDevices);
      if (!devices) return fail("bad_request", "authorizedDevices must be a list of device ids");
      const disabled = await this.userDisabled(userId);
      if (disabled) return disabled;
      return accountStub(this.env, userId, "github").githubStart(userId, devices);
    });
  }

  githubDevicePoll(caller: VaultCaller, flowId: string): Promise<VaultResult<GithubDevicePoll>> {
    return this.run(caller, {}, async (userId) => {
      if (!isFlowId(flowId)) return fail("not_found", "no such GitHub device flow");
      const disabled = await this.userDisabled(userId);
      if (disabled) return disabled;
      const result = await accountStub(this.env, userId, "github").githubPoll(userId, flowId);
      if (result.ok && result.value.state === "connected") {
        await this.audit(userId, { event: "github_connect", orgId: caller.orgId, provider: "github" });
      }
      return result;
    });
  }

  githubRepos(caller: VaultCaller, query?: string): Promise<VaultResult<readonly GithubRepoView[]>> {
    return this.run(caller, {}, async (userId) => {
      const refused = await this.listingRefused(userId, query);
      if (refused) return refused;
      return accountStub(this.env, userId, "github").githubRepos(userId, query);
    });
  }

  githubListing(caller: VaultCaller, query?: string): Promise<VaultResult<GithubListingView>> {
    return this.run(caller, {}, async (userId) => {
      const refused = await this.listingRefused(userId, query);
      if (refused) return refused;
      return accountStub(this.env, userId, "github").githubListing(userId, query);
    });
  }

  private async listingRefused(userId: string, query: string | undefined): Promise<VaultFailure | undefined> {
    if (query !== undefined && (typeof query !== "string" || query.length > 200)) {
      return fail("bad_request", "query must be a string of at most 200 characters");
    }
    return this.userDisabled(userId);
  }

  githubBranches(caller: VaultCaller, repo: string): Promise<VaultResult<readonly string[]>> {
    return this.run(caller, {}, async (userId) => {
      if (!isRepoFullName(repo)) return fail("bad_request", "repo must be owner/name");
      const disabled = await this.userDisabled(userId);
      if (disabled) return disabled;
      return accountStub(this.env, userId, "github").githubBranches(userId, repo);
    });
  }

  accounts(caller: VaultCaller, provider: VaultProviderId): Promise<VaultResult<readonly VaultAccountView[]>> {
    return this.run(caller, {}, async (userId) => {
      if (!isProvider(provider)) return fail("bad_request", "unknown provider");
      const disabled = await this.userDisabled(userId);
      if (disabled) return disabled;
      return accountStub(this.env, userId, provider).accounts(userId, provider);
    });
  }

  activateAccount(
    caller: VaultCaller,
    provider: VaultProviderId,
    slot: string | null
  ): Promise<VaultResult<readonly VaultAccountView[]>> {
    return this.run(caller, {}, async (userId) => {
      if (!isProvider(provider)) return fail("bad_request", "unknown provider");
      if (slot !== null && !isId(slot)) return fail("bad_request", "malformed account id");
      const disabled = await this.userDisabled(userId);
      if (disabled) return disabled;
      const result = await accountStub(this.env, userId, provider).activate(userId, provider, slot);
      if (result.ok) {
        await this.audit(userId, { event: "activate", orgId: caller.orgId, provider, detail: slot ?? "none" });
      }
      return result;
    });
  }

  async purgeUser(userId: string): Promise<VaultResult<{ readonly pendingRevocations: number }>> {
    if (this.env.VAULT_DISABLED === "1") return fail("disabled", "the vault is disabled", 503);
    if (!isId(userId)) return fail("bad_request", "malformed user id");
    try {
      let pendingRevocations = 0;
      for (const provider of new Set([...VAULT_PROVIDERS, ...LEGACY_VAULT_PROVIDERS])) {
        const result = await accountStub(this.env, userId, provider).purge(userId, provider);
        if (!result.ok) return result;
        pendingRevocations += result.value.pendingRevocations;
      }
      const connections = await connectionsStub(this.env, userId).purge(userId);
      if (!connections.ok) return connections;
      const devices = await devicesStub(this.env, userId).purge(userId);
      if (!devices.ok) return devices;
      console.log(JSON.stringify({ event: "vault.purge", pendingRevocations }));
      return ok({ pendingRevocations });
    } catch (error) {
      console.error(
        JSON.stringify({ event: "vault.purge.error", message: error instanceof Error ? error.message : String(error) })
      );
      return fail("unavailable", "internal vault error", 500);
    }
  }

  renameAccount(
    caller: VaultCaller,
    provider: VaultProviderId,
    slot: string,
    displayName: string | null
  ): Promise<VaultResult<readonly VaultAccountView[]>> {
    return this.run(caller, {}, async (userId) => {
      if (!isProvider(provider)) return fail("bad_request", "unknown provider");
      if (!isId(slot)) return fail("bad_request", "malformed account id");
      if (displayName !== null && (typeof displayName !== "string" || displayName.length > ACCOUNT_NAME_MAX)) {
        return fail("bad_request", `displayName must be a string of at most ${ACCOUNT_NAME_MAX} characters, or null`);
      }
      const disabled = await this.userDisabled(userId);
      if (disabled) return disabled;
      return accountStub(this.env, userId, provider).rename(userId, provider, slot, displayName);
    });
  }

  forgetAccount(caller: VaultCaller, provider: VaultProviderId, slot: string): Promise<VaultResult<readonly VaultAccountView[]>> {
    return this.run(caller, {}, async (userId) => {
      if (!isProvider(provider)) return fail("bad_request", "unknown provider");
      if (!isId(slot)) return fail("bad_request", "malformed account id");
      const result = await accountStub(this.env, userId, provider).forget(userId, provider, slot);
      if (!result.ok) return result;
      if (result.value.removed) await this.audit(userId, { event: "forget", orgId: caller.orgId, provider, detail: slot });
      return { ok: true as const, value: result.value.accounts };
    });
  }

  accountUsage(caller: VaultCaller, provider: VaultProviderId, slot: string): Promise<VaultResult<VaultUsageView>> {
    return this.run(caller, {}, async (userId) => {
      if (!isProvider(provider)) return fail("bad_request", "unknown provider");
      if (!isId(slot)) return fail("bad_request", "malformed account id");
      const disabled = await this.userDisabled(userId);
      if (disabled) return disabled;
      return accountStub(this.env, userId, provider).usage(userId, provider, slot);
    });
  }

  listConnections(caller: VaultCaller, kind?: VaultConnectionKind): Promise<VaultResult<VaultConnectionsView>> {
    return this.run(caller, { runner: true }, async (userId) => {
      if (kind !== undefined && !isConnectionKind(kind)) {
        return fail("bad_request", "kind must be 'mcp' or 'plugin'");
      }
      const snapshot = await devicesStub(this.env, userId).snapshot(userId);
      if (!snapshot.ok) return snapshot;

      if (caller.kind === "runner") {
        if (snapshot.value.disabled) {
          return fail("disabled", "the vault is disabled for this user", 403);
        }
        const device = snapshot.value.devices.find((d) => d.deviceId === caller.deviceId);
        if (!device) return fail("device_unknown", "device is not enrolled");
        if (device.revokedAt !== undefined) return fail("device_revoked", "device was revoked");
        if (device.parentId) {
          const parent = snapshot.value.devices.find((d) => d.deviceId === device.parentId);
          if (parent && parent.revokedAt !== undefined) {
            return fail("device_revoked", "parent device was revoked");
          }
        }
        const listed = await connectionsStub(this.env, userId).list(userId, {
          ...(kind !== undefined ? { kind } : {}),
          deviceId: device.deviceId,
          ...(device.parentId !== undefined ? { parentId: device.parentId } : {}),
          enabledOnly: true
        });
        if (!listed.ok) return listed;
        return ok({ disabled: false, connections: listed.value });
      }

      const listed = await connectionsStub(this.env, userId).list(userId, {
        ...(kind !== undefined ? { kind } : {})
      });
      if (!listed.ok) return listed;
      return ok({ disabled: snapshot.value.disabled, connections: listed.value });
    });
  }

  putConnection(
    caller: VaultCaller,
    id: string,
    request: PutConnectionRequest
  ): Promise<VaultResult<VaultConnectionView>> {
    return this.run(caller, {}, async (userId) => {
      if (!isConnectionId(id)) return fail("bad_request", "malformed connection id");
      if (typeof request !== "object" || request === null) return fail("bad_request", "request must be an object");
      const disabled = await this.userDisabled(userId);
      if (disabled) return disabled;
      const result = await connectionsStub(this.env, userId).put(userId, id, request);
      if (!result.ok) return result;
      await this.audit(userId, {
        event: "conn_put",
        orgId: caller.orgId,
        detail: `${id} auth=${result.value.authKind} status=${result.value.status}`
      });
      return result;
    });
  }

  updateConnection(
    caller: VaultCaller,
    id: string,
    patch: UpdateConnectionRequest
  ): Promise<VaultResult<VaultConnectionView>> {
    return this.run(caller, {}, async (userId) => {
      if (!isConnectionId(id)) return fail("bad_request", "malformed connection id");
      if (typeof patch !== "object" || patch === null) return fail("bad_request", "patch must be an object");
      const disabled = await this.userDisabled(userId);
      if (disabled) return disabled;
      const result = await connectionsStub(this.env, userId).update(userId, id, patch);
      if (!result.ok) return result;
      await this.audit(userId, { event: "conn_update", orgId: caller.orgId, detail: id });
      return result;
    });
  }

  deleteConnection(caller: VaultCaller, id: string): Promise<VaultResult<{ readonly deleted: boolean }>> {
    return this.run(caller, {}, async (userId) => {
      if (!isConnectionId(id)) return fail("bad_request", "malformed connection id");
      const result = await connectionsStub(this.env, userId).delete(userId, id);
      if (!result.ok) return result;
      if (result.value.deleted) await this.audit(userId, { event: "conn_delete", orgId: caller.orgId, detail: id });
      return result;
    });
  }

  disconnectConnectionAuth(caller: VaultCaller, id: string): Promise<VaultResult<VaultConnectionView>> {
    return this.run(caller, {}, async (userId) => {
      if (!isConnectionId(id)) return fail("bad_request", "malformed connection id");
      const result = await connectionsStub(this.env, userId).disconnectAuth(userId, id);
      if (!result.ok) return result;
      await this.audit(userId, { event: "conn_disconnect", orgId: caller.orgId, detail: id });
      return result;
    });
  }

  grantConnection(caller: VaultCaller, request: ConnectionGrantRequest): Promise<VaultResult<ConnectionGrant>> {
    return this.run(caller, { runner: true }, async (userId) => {
      if (!isConnectionGrantRequest(request)) {
        return fail("bad_request", "expected {id, deviceId, ts, sig, forceRefresh?}");
      }
      if (caller.kind === "runner" && caller.deviceId !== request.deviceId) {
        return fail("forbidden", "runners may only request grants for their own device");
      }
      const verified = await devicesStub(this.env, userId).verifyGrant(userId, caller.orgId, {
        subject: `conn:${request.id}`,
        deviceId: request.deviceId,
        ts: request.ts,
        sig: request.sig
      });
      if (!verified.ok) return verified;
      const grant = await connectionsStub(this.env, userId).grant(
        userId,
        request.id,
        request.deviceId,
        verified.value.parentId,
        request.forceRefresh,
        request.failedGeneration
      );
      await this.audit(userId, {
        event: grant.ok ? "conn_grant" : "conn_grant_denied",
        orgId: caller.orgId,
        deviceId: request.deviceId,
        detail: grant.ok ? `${request.id} generation ${grant.value.generation}` : `${request.id} ${grant.error}`
      });
      return grant;
    });
  }

  grantConnections(
    caller: VaultCaller,
    request: ConnectionGrantManyRequest
  ): Promise<VaultResult<ConnectionGrantManyReply>> {
    return this.run(caller, { runner: true }, async (userId) => {
      if (!isConnectionGrantManyRequest(request)) {
        return fail("bad_request", "expected {ids (distinct connection ids), deviceId, ts, sig}");
      }
      if (caller.kind === "runner" && caller.deviceId !== request.deviceId) {
        return fail("forbidden", "runners may only request grants for their own device");
      }
      const verified = await devicesStub(this.env, userId).verifyGrant(userId, caller.orgId, {
        subject: `conns:${request.ids.join(",")}`,
        deviceId: request.deviceId,
        ts: request.ts,
        sig: request.sig
      });
      if (!verified.ok) return verified;
      const reply = await connectionsStub(this.env, userId).grantMany(
        userId,
        request.ids,
        request.deviceId,
        verified.value.parentId
      );
      if (!reply.ok) return reply;
      await this.audit(userId, {
        event: reply.value.grants.length > 0 ? "conn_grant" : "conn_grant_denied",
        orgId: caller.orgId,
        deviceId: request.deviceId,
        detail: [
          ...reply.value.grants.map((grant) => `${grant.id}@${grant.generation}`),
          ...reply.value.missing.map((miss) => `${miss.id}:${miss.error}`)
        ].join(" ")
      });
      return reply;
    });
  }

  private allowedAdminGithubOwners(): Set<string> {
    return new Set(["zeronsh"]);
  }

  async adminGithubAppInfo(): Promise<VaultResult<AdminGithubAppInfo>> {
    if (this.env.VAULT_DISABLED === "1") return fail("disabled", "the vault is disabled", 503);
    const clientId = this.env.GITHUB_APP_CLIENT_ID;
    const pem = this.env.GITHUB_APP_PRIVATE_KEY;
    const slug = this.env.GITHUB_APP_SLUG;
    if (!clientId || !pem) {
      return ok({
        configured: false,
        ...(slug ? { slug, installUrl: installUrl(slug) } : {}),
        installations: []
      });
    }
    try {
      const jwt = await appJwt(clientId, pem, Date.now());
      const listed = await listAppInstallations(jwt, fetch);
      if (!listed.ok) return fail("upstream", listed.reason, 502);
      const allowedOwners = this.allowedAdminGithubOwners();
      const firstPartyInstallations = listed.installations.filter((inst) =>
        allowedOwners.has(inst.target.toLowerCase())
      );
      const installations: AdminGithubAppInstallation[] = await Promise.all(
        firstPartyInstallations.map(async (inst) => {
          const tok = await mintBotInstallationToken(jwt, inst.id, { readOnly: true }, fetch);
          const repos = tok.kind === "ok" ? await listInstallationRepos(tok.token, fetch) : [];
          return {
            id: inst.id,
            target: inst.target,
            targetType: inst.targetType,
            repos
          };
        })
      );
      return ok({
        configured: true,
        ...(slug ? { slug, installUrl: installUrl(slug) } : {}),
        installations
      });
    } catch (error) {
      return fail("upstream", error instanceof Error ? error.message : String(error), 502);
    }
  }

  private async verifyGithubRepoOwnership(
    ownerProofToken: string,
    repo: string,
    expectedRepoId: number
  ): Promise<{ readonly ok: true; readonly repoId: number } | { readonly ok: false; readonly reason: string }> {
    const ghHeaders = {
      accept: "application/vnd.github+json",
      authorization: `Bearer ${ownerProofToken}`,
      "user-agent": "zeron-vault",
      "x-github-api-version": "2022-11-28"
    };
    const resp = await fetch(`https://api.github.com/repos/${repo}`, {
      headers: ghHeaders
    }).catch(() => null);
    if (!resp || !resp.ok) {
      return { ok: false, reason: `Connected GitHub account does not own or have write access to "${repo}"` };
    }
    const body = (await resp.json().catch(() => null)) as {
      id?: unknown;
      full_name?: unknown;
      owner?: { login?: unknown };
      permissions?: { admin?: unknown; maintain?: unknown; push?: unknown };
    } | null;
    const repoId =
      typeof body?.id === "number" && Number.isSafeInteger(body.id) && body.id > 0 ? body.id : null;
    if (!body || repoId === null) {
      return { ok: false, reason: `GitHub did not return a valid repository ID for "${repo}"` };
    }
    if (repoId !== expectedRepoId) {
      return {
        ok: false,
        reason: `GitHub repository "${repo}" (id ${repoId}) does not match expected approved repository ID ${expectedRepoId}`
      };
    }
    if (
      body.permissions?.admin === true ||
      body.permissions?.maintain === true ||
      body.permissions?.push === true
    ) {
      return { ok: true, repoId };
    }
    const repoOwner = typeof body.owner?.login === "string" ? body.owner.login.toLowerCase() : "";
    if (!repoOwner) {
      return { ok: false, reason: `Connected GitHub account does not own or have write access to "${repo}"` };
    }
    const userResp = await fetch("https://api.github.com/user", { headers: ghHeaders }).catch(() => null);
    if (!userResp || !userResp.ok) {
      return { ok: false, reason: `Connected GitHub account does not own or have write access to "${repo}"` };
    }
    const user = (await userResp.json().catch(() => null)) as { login?: unknown } | null;
    if (typeof user?.login === "string" && user.login.toLowerCase() === repoOwner) {
      return { ok: true, repoId };
    }
    return { ok: false, reason: `Connected GitHub account does not own or have write access to "${repo}"` };
  }

  async adminGithubBotToken(request: AdminGithubBotTokenRequest): Promise<VaultResult<AdminGithubBotToken>> {
    if (this.env.VAULT_DISABLED === "1") return fail("disabled", "the vault is disabled", 503);
    const clientId = this.env.GITHUB_APP_CLIENT_ID;
    const pem = this.env.GITHUB_APP_PRIVATE_KEY;
    if (!clientId || !pem) {
      return fail("unavailable", "GitHub App credentials are not configured on vault", 503);
    }
    const repo = request?.repo?.trim();
    if (repo && !isRepoFullName(repo)) {
      return fail("bad_request", "repo must be owner/name");
    }
    const owner = (repo ? repo.split("/")[0]! : request?.owner?.trim() || "zeronsh").toLowerCase();
    const allowedOwners = this.allowedAdminGithubOwners();
    let verifiedExternalRepoId: number | undefined;
    if (!allowedOwners.has(owner)) {
      const proofToken = request?.ownerProofToken?.trim();
      const expectedRepoId =
        typeof request?.expectedRepoId === "number" &&
        Number.isSafeInteger(request.expectedRepoId) &&
        request.expectedRepoId > 0
          ? request.expectedRepoId
          : null;
      if (!repo || !proofToken || expectedRepoId === null) {
        return fail(
          "forbidden",
          `Zeron Admin is restricted to first-party GitHub organizations unless repository ownership and immutable repository ID are verified; "${owner}" is not permitted`,
          403
        );
      }
      const owned = await this.verifyGithubRepoOwnership(proofToken, repo, expectedRepoId);
      if (!owned.ok) {
        return fail("forbidden", owned.reason, 403);
      }
      verifiedExternalRepoId = owned.repoId;
    }
    const repoName = repo ? repo.split("/")[1]! : undefined;
    try {
      const jwt = await appJwt(clientId, pem, Date.now());
      const listed = await listAppInstallations(jwt, fetch);
      if (!listed.ok) return fail("upstream", listed.reason, 502);
      const match = listed.installations.find((i) => i.target.toLowerCase() === owner);
      if (!match) {
        return fail("not_found", `Zeron GitHub App is not installed on "${owner}"`, 404);
      }
      const minted = await mintBotInstallationToken(
        jwt,
        match.id,
        {
          ...(verifiedExternalRepoId !== undefined
            ? { repositoryId: verifiedExternalRepoId }
            : repoName
              ? { repository: repoName }
              : {}),
          readOnly: request?.permissions === "read"
        },
        fetch
      );
      if (minted.kind === "gone") return fail("not_found", "GitHub App installation was removed", 404);
      if (minted.kind !== "ok") return fail("upstream", minted.reason, 502);
      return ok({
        token: minted.token,
        expiresAt: minted.expiresAt,
        installationId: match.id,
        owner: match.target,
        ...(this.env.GITHUB_APP_SLUG ? { appSlug: this.env.GITHUB_APP_SLUG } : {})
      });
    } catch (error) {
      return fail("upstream", error instanceof Error ? error.message : String(error), 502);
    }
  }

  async adminGithubDeviceStart(): Promise<VaultResult<AdminGithubDeviceStart>> {
    if (this.env.VAULT_DISABLED === "1") return fail("disabled", "the vault is disabled", 503);
    const clientId = this.env.GITHUB_APP_CLIENT_ID;
    if (!clientId) return fail("unavailable", "GitHub App client ID is not configured", 503);
    const started = await startDeviceFlow(clientId, fetch);
    if (!started.ok) return fail("upstream", started.reason, 502);
    return ok(started.start);
  }

  async adminGithubDevicePoll(
    deviceCode: string,
    intervalSecs: number
  ): Promise<VaultResult<AdminGithubDevicePoll>> {
    if (this.env.VAULT_DISABLED === "1") return fail("disabled", "the vault is disabled", 503);
    const clientId = this.env.GITHUB_APP_CLIENT_ID;
    if (!clientId) return fail("unavailable", "GitHub App client ID is not configured", 503);
    if (!deviceCode || typeof deviceCode !== "string") return fail("bad_request", "deviceCode is required");
    const polled = await pollDeviceFlow(clientId, deviceCode, Math.max(1, intervalSecs || 5), fetch);
    switch (polled.kind) {
      case "pending":
        return ok({ state: "pending" });
      case "slow_down":
        return ok({ state: "pending", intervalSecs: polled.intervalSecs });
      case "expired":
        return ok({ state: "failed", error: "Device code expired. Start sign-in again." });
      case "denied":
        return ok({ state: "failed", error: "Authorization was cancelled on GitHub." });
      case "failed":
        return ok({ state: "failed", error: polled.error });
      case "transient":
        return ok({ state: "pending" });
      case "token": {
        const parsed = parseGithubToken(polled.body, Date.now(), undefined);
        if (!parsed) return ok({ state: "failed", error: "GitHub returned an invalid token response." });
        const profile = await fetchGithubUserProfile(parsed.accessToken);
        return ok({
          state: "connected",
          tokens: {
            accessToken: parsed.accessToken,
            ...(parsed.expiresAt !== undefined ? { expiresAt: parsed.expiresAt } : {}),
            ...(parsed.refreshToken ? { refreshToken: parsed.refreshToken } : {}),
            ...(parsed.refreshTokenExpiresAt !== undefined ? { refreshTokenExpiresAt: parsed.refreshTokenExpiresAt } : {}),
            ...(profile?.login ? { login: profile.login } : {}),
            ...(profile?.avatarUrl ? { avatarUrl: profile.avatarUrl } : {})
          }
        });
      }
    }
  }

  async adminGithubRefreshUserToken(refreshToken: string): Promise<VaultResult<AdminGithubUserTokens>> {
    if (this.env.VAULT_DISABLED === "1") return fail("disabled", "the vault is disabled", 503);
    const clientId = this.env.GITHUB_APP_CLIENT_ID;
    const clientSecret = this.env.GITHUB_APP_CLIENT_SECRET;
    if (!clientId || !clientSecret) {
      return fail("unavailable", "GitHub App client credentials are not configured", 503);
    }
    if (!refreshToken || typeof refreshToken !== "string") return fail("bad_request", "refreshToken is required");
    const refreshed = await refreshGithub(
      { accessToken: "", refreshToken, lastRefresh: 0 },
      {
        fetch,
        now: Date.now(),
        githubClientId: clientId,
        githubClientSecret: clientSecret
      }
    );
    if (refreshed.kind === "reconnect") return fail("needs_reconnect", refreshed.reason, 409);
    if (refreshed.kind === "transient") return fail("upstream", refreshed.reason, 502);
    const s = refreshed.secret;
    return ok({
      accessToken: s.accessToken,
      ...(s.expiresAt !== undefined ? { expiresAt: s.expiresAt } : {}),
      ...(s.refreshToken ? { refreshToken: s.refreshToken } : {}),
      ...(s.refreshTokenExpiresAt !== undefined ? { refreshTokenExpiresAt: s.refreshTokenExpiresAt } : {})
    });
  }

  private async run<T>(
    caller: VaultCaller,
    options: { readonly runner?: boolean },
    body: (userId: string) => Promise<VaultResult<T>>
  ): Promise<VaultResult<T>> {
    if (this.env.VAULT_DISABLED === "1") return fail("disabled", "the vault is disabled", 503);
    if (!isCaller(caller)) return fail("bad_request", "malformed caller identity");
    if (caller.kind === "runner" && !options.runner) {
      return fail("forbidden", "runner tokens may only request grants");
    }
    try {
      return await body(caller.userId);
    } catch (error) {
      console.error(
        JSON.stringify({ event: "vault.error", message: error instanceof Error ? error.message : String(error) })
      );
      return fail("unavailable", "internal vault error", 500);
    }
  }

  private async userDisabled(userId: string): Promise<VaultFailure | undefined> {
    const result = await devicesStub(this.env, userId).isDisabled(userId);
    if (!result.ok) return result;
    return result.value ? fail("disabled", "the vault is disabled for this user", 403) : undefined;
  }

  private async view(userId: string): Promise<VaultResult<VaultStatusView>> {
    const [snapshot, ...views] = await Promise.all([
      devicesStub(this.env, userId).snapshot(userId),
      ...VAULT_PROVIDERS.map((provider) => accountStub(this.env, userId, provider).view(userId, provider))
    ]);
    if (!snapshot.ok) return snapshot;
    const connections: VaultProviderConnectionView[] = [];
    for (const view of views) {
      if (!view.ok) return view;
      if (view.value) connections.push(view.value);
    }
    const slug = this.env.GITHUB_APP_SLUG;
    return ok({
      connections,
      devices: snapshot.value.devices,
      available: true,
      ...(slug ? { githubInstallUrl: installUrl(slug) } : {})
    });
  }

  private async audit(userId: string, entry: AuditEntry): Promise<void> {
    try {
      await devicesStub(this.env, userId).audit(userId, entry);
    } catch (error) {
      console.error(
        JSON.stringify({ event: "vault.audit.error", message: error instanceof Error ? error.message : String(error) })
      );
    }
  }
}

const fetchGithubUserProfile = async (
  accessToken: string
): Promise<{ readonly login?: string; readonly avatarUrl?: string } | undefined> => {
  try {
    const response = await fetch("https://api.github.com/user", {
      headers: {
        accept: "application/vnd.github+json",
        authorization: `Bearer ${accessToken}`,
        "user-agent": "zeron-vault",
        "x-github-api-version": "2022-11-28"
      }
    });
    if (!response.ok) return undefined;
    const body = (await response.json().catch(() => undefined)) as Record<string, unknown> | undefined;
    if (!body) return undefined;
    return {
      ...(typeof body.login === "string" && body.login ? { login: body.login } : {}),
      ...(typeof body.avatar_url === "string" && body.avatar_url ? { avatarUrl: body.avatar_url } : {})
    };
  } catch {
    return undefined;
  }
};

