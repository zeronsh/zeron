import {
  VAULT_PROVIDERS,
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
import { installUrl, isRepoFullName } from "./providers/github-app";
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
