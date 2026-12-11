# Multiplayer and Organizations

Status: Proposed design specification and phased implementation roadmap (2026-12-11).

## Summary

Today, Zeron has a WorkOS organization **identity shell** on top of a **strictly single-user** data and compute plane:

- **What already exists:** WorkOS authentication, JWT `org_id` scoping (`edge/src/auth.ts`), org creation (currently capped at 1 created org per user via `claimOrgCreation` in `edge/src/auth-routes.ts` / `edge/src/user-directory.ts`), `admin` / `member` roles, org rename, email invitations (`edge/src/workos.ts`), onboarding (`apps/zgx/ui/screens/onboarding/org.luau`), `Settings → Members` (`apps/zgx/ui/screens/settings/members.luau`), and org-partitioned local disk roots (`{data_dir}/orgs/{org_id}/{user_id}/` in `crates/engine/src/profile.rs`).
- **What is single-user today:** Every real-time room, sandbox, vault, and storage key isolates by `userId`:
  - `RegistryRoom` (`reg1/{orgId}/{userId}` in `edge/src/registry-room.ts`) is strictly per-user.
  - `ChatRoom` (`chat2/{chatId}` in `edge/src/chat-room.ts`) stores a single `owner` and rejects all other `userId`s with `403`.
  - `DeviceRoom` (`d2/{deviceId}` in `edge/src/device-room.ts`) stores a single `owner` and closes superseded host sockets.
  - `PreviewRoom` (`preview1/{orgId}/{userId}` in `edge/src/preview-room.ts` / `edge/src/preview-route.ts`) isolates previews per user.
  - `CloudAccount` (`cloud1/{orgId}/{userId}` in `edge/src/cloud/cloud-account.ts`) and `zeron-vault` (`edge/vault/src/`, `edge/src/vault-routes.ts`) are per-user.
  - R2 attachments (`attachments/{userId}/{chatId}/{uploadId}`) and tool sidecars (`blob/{userId}/{chatId}/{partId}` in `edge/src/attachment-blobs.ts`) prefix keys by `userId`.
  - Session commands (`crates/doc/src/commands.rs`) and messages (`crates/doc/src/schema.rs`) track `device_id`, not `author_user_id`.
  - There is no multi-org switcher in `apps/zgx`, and `EngineCore` binds one immutable `EngineProfile` per process.

This document specifies how to add **multi-org switching**, **opt-in multiplayer sessions**, and **shared organization resources** (Org Cloud & billing, Org Vault & GitHub connections, and Org Catalog for plugins/templates/themes/MCPs) without compromising Zeron's local-first privacy guarantees.

---

## 1. Product Shape & Core Principles

1. **Opt-in multiplayer + private-by-default personal workspaces:** Each member's local devices, folders, and personal sessions stay completely private by default. Nothing leaves a user's workspace until they explicitly share a session (or launch one in Org Cloud and share it).
2. **Scoped organization and session roles:**
   - **Organization roles** stay aligned with WorkOS: `admin` (org settings, policies, invites, Org Cloud billing, Org Vault, Org Catalog, member removal) and `member` (participate in org, create/share sessions, use Org Cloud and catalog).
   - **Session roles** are per-share: `owner` (creator / org-admin custodian for Org Cloud), `driver` (active participant), and `viewer` (read-only observer + human-only comments).
3. **Explicit intra-org sharing scopes:** Sessions can be shared with **specific org members** and/or **the whole org** (at `viewer` or `driver` level). Org admins can disable whole-org sharing or local-host `driver` sharing via org policy. Public / unauthenticated external links are **out of scope for v1**.
4. **Separate Personal Cloud vs. Org Cloud accounts:** Existing personal `CloudAccount` subscriptions, credit balances, and sandboxes (`cloud1/{orgId}/{userId}`) remain untouched. Organizations gain a parallel `OrgCloudAccount` (`org-cloud1/{orgId}`) so teams pool billing, credits, and org-owned sandboxes while individuals can still run personal Cloud sessions.
5. **Tiered host security boundary:** Both **local machines** and **Cloud sandboxes** support multiplayer, with explicit separation of privileges:
   - `viewer` never dials `DeviceRoom` (gets transcript, diff sidecars, attachments, comments, presence, and read-only session previews).
   - `driver` on an **Org Cloud sandbox** gets full companion parity (files, diffs, terminals, previews, agent control).
   - `driver` on a **local machine** gets agent prompting/steering + read-only checkout files/diffs by default (no `.env`/ignored-file exposure, no other projects, no host settings/credentials). Interactive terminals and file/git writes on a local host require explicit per-session owner opt-in.
6. **Multi-org without killing running local agents:** Zeron preserves `WorkspaceScope` / `EngineProfile` immutability per `zeron-engine` process, while ZGX runs and switches between **one detached `zeron-engine` daemon per active org**.

### Explicit Non-Goals (v1)

- **Org-owned shared headless VPS `DeviceRoom`s** (shared team build servers outside Org Cloud sandboxes).
- **Public / external unauthenticated share links** (`zeron.sh/c/...` style external live sessions).
- **Silent MDM-style auto-install** of plugins, templates, or MCPs onto members' personal laptops without local user consent.
- **Native iOS / Android UI** for org management and multiplayer controls (`crates/client` and `crates/mobile` remain wire-compatible via additive serde defaults and capability gates; mobile UI follows in Milestone 6).

---

## 2. Multi-Org Lifecycle & Per-Org Detached Engines

### 2.1 Edge Org Lifecycle (`edge/src/auth-routes.ts`, `edge/src/workos.ts`, `edge/src/user-directory.ts`)

1. **Lift the 1-org creation cap:**
   - Replace `claimOrgCreation`'s hard 1-org limit in `edge/src/auth-routes.ts` and `edge/src/user-directory.ts` with a bounded rate/quota check (e.g., max `10` active `admin`-created organizations per user, preserving `lockOrgs` / claim idempotence for concurrent requests).
2. **Leave & Delete Organization:**
   - `POST /auth/orgs/:orgId/leave`: Acquires `lockOrgs(env, [orgId])`, verifies membership, enforces the `last_admin` guard if other members remain (409 `last_admin`), removes the WorkOS membership (`removeMembership`), and invokes the offboarding flow (§6.2). If the caller is the sole remaining member, directs them to `DELETE /auth/orgs/:orgId` or cascades org deletion.
   - `DELETE /auth/orgs/:orgId`: Requires `admin` role, fresh step-up ticket (`step-up.ts`), and `lockOrgs`. Triggers an asynchronous org purge workflow (extending `AccountPurgeWorkflow` / adding `OrgPurgeWorkflow`) to delete `OrgRoom`, `OrgCloudAccount` (canceling active Stripe subscription and deleting sandboxes), org vault keys/connections, org catalog R2 blobs, and the WorkOS organization (`deleteOrg`).
3. **In-App Pending Invitations:**
   - `GET /auth/invitations`: Lists pending WorkOS invitations addressed to the signed-in user's verified email across organizations.
   - `POST /auth/invitations/:id/accept` & `POST /auth/invitations/:id/decline`: Accepts (calls WorkOS accept/membership creation and syncs `UserDirectory`) or revokes/declines an invitation directly inside ZGX without forcing an email-link round-trip.

### 2.2 Per-Org Detached `zeron-engine` Daemons (`apps/zgx/src/engine/manager.rs`, `crates/launch`, `crates/cli`)

Today, `apps/zgx/src/engine/manager.rs` assumes a single engine IPC port (`27654` release / `27871` staging) and stops the running engine when switching `WorkspaceScope`. To let local agents keep running in Org A while the user switches ZGX to Org B:

1. **Immutable profile per process:** Each detached `zeron-engine` instance binds one `EngineProfile` (`Local` under `{data_dir}/profiles/local/` or `Synced`/`Development` under `{data_dir}/orgs/{org_id}/{user_id}/`). No cross-org SQLite stores, Loro docs, auth tokens, or MCP pools ever share a process memory space.
2. **Per-org IPC registry (`engine.json`):**
   - Each profile root stores `{profile_root}/engine.json` (protected by `crates/engine/src/instance_lock.rs` / `flock`): `{ pid, port, buildId, orgId, userId, startedAt, ipcTokenPath }`.
   - The active "primary" or first-launched engine can still bind the default port (`27654` / `27871`), while additional org daemons bind an ephemeral `127.0.0.1:0` port (with `crates/rpc/src/ipc_auth.rs` per-daemon auth tokens) and publish it in `engine.json`.
   - `apps/zgx/src/engine/manager.rs` manages a map of `OrgId -> ManagedConnection` and retargets ZGX's active RPC client cleanly when the user selects another org in the Org Switcher.
   - `crates/cli` (`zeron --org <id> ...` / `zeron status`) reads `engine.json` across profiles to inspect or address any running org daemon.
3. **Idle reaping & coordinated updates:**
   - **Idle timeout:** Secondary org daemons (not currently focused by any ZGX viewport) automatically exit cleanly after e.g. `15 minutes` if they have `0` active agent turns, `0` open PTYs, `0` warm-started harnesses, and `0` active shared local sessions with connected remote teammates.
   - **Device-shared resources:** Machine-scoped directories under `{data_dir}` (`worktrees`, `agent_accounts`, plugin/theme/template assets) use file locks / SQLite WAL mode when accessed by concurrent org engines.
   - **Transactional updates (`crates/update/src/transaction.rs`):** Before swapping `Zeron.app` / `zeron-engine`, the updater checks `QuitCheck` across all live org daemons (`engine.json` registry) and applies `SupersededRestart` across active instances once runs settle.

### 2.3 Org-Scoped `DeviceRoom` Isolation (Critical Requirement)

Currently `edge/src/index.ts` and `edge/src/device-link.ts` key `DeviceRoom` globally as `d2/{deviceId}`, and `edge/src/device-room.ts` closes any previous `HOST_TAG` socket with `4409 "superseded by new host connection"`. Because a machine's `{data_dir}/device-id` is shared across profiles (`ARCHITECTURE.md` §1), running two org engines simultaneously on the same laptop would cause them to constantly evict each other's `DeviceRoom` host socket.

**Solution:**
- Introduce org-scoped `DeviceRoom` keys `d3/{orgId}/{deviceId}` whenever `auth.orgId` is present (and route `/org/{orgId}/device/{deviceId}/...` or infer `auth.orgId` on `/device/{deviceId}/...` when the caller advertises capability `multiplayer-v1` / header `x-zeron-device-v3: 1`).
- Keep `d2/{deviceId}` intact as a fallback for pre-cutover clients running a single org engine.

---

## 3. Edge Topology & Durable Object Architecture

```
                        ┌───────────────────────────────────────┐
                        │           Cloudflare Edge             │
                        │                                       │
  ZGX / Mobile ─────────┼──► UserDirectory DO (users1)          │◄── WorkOS Webhooks
  (WorkOS JWT + orgId)  │      └─ users, org memberships, keys  │
                        │                                       │
  Per-Org Engine A ─────┼──► OrgRoom DO (org1/{orgId})          │
  (orgs/orgA/user)      │      ├─ policies, shares, ACLs        │
                        │      ├─ revocations, notifications    │
                        │      └─ org catalog & signing keys    │
                        │                                       │
                        ├──► RegistryRoom DO (reg1/{org}/{user})│ (private spaces/chats)
                        │                                       │
                        ├──► ChatRoom DO (chat2/{chatId})       │
                        │      ├─ Loro chat2 log (Owner/Driver) │
                        │      ├─ human comments (All members)  │
                        │      ├─ verified command authors      │
                        │      └─ presence & cached ACLs        │
                        │                                       │
                        ├──► DeviceRoom DO (d3/{org}/{device})  │ (Owner + gated Drivers)
                        ├──► PreviewRoom DO (preview-chat1/{id})│ (session-scoped previews)
                        ├──► R2 BLOBS (chat-scoped attachments) │
                        │                                       │
                        ├──► CloudAccount DO (cloud1/{org}/{u}) │ (Personal Cloud)
                        ├──► OrgCloudAccount DO (org-cloud1/{o})│ (Org Cloud + Stripe)
                        └──► zeron-vault Worker (service bind)  │
                               ├─ VaultAccount (user + org)     │
                               └─ VaultDevices (user + org)     │
                        └───────────────────────────────────────┘
```

### 3.1 Wrangler Bindings & Migration (`edge/wrangler.jsonc`)

Add migration `v8` in `edge/wrangler.jsonc`:
- `ORG_ROOMS` → `OrgRoom` (`new_sqlite_classes: ["OrgRoom", "OrgCloudAccount"]`).
- `ORG_CLOUD_ACCOUNTS` → `OrgCloudAccount` (shares `metering.ts`, `stripe.ts`, `policy.ts`, and workflow orchestration with `CloudAccount`, while isolating org-level billing, member spend caps, and org-owned sandboxes cleanly from per-user `CloudAccount`).
- Add `ORG_PURGE` workflow binding (`OrgPurgeWorkflow`) for cascading org deletion.

### 3.2 `OrgRoom` DO (`org1/{orgId}`)

One SQLite-backed Durable Object per organization acts as the authoritative real-time control plane for organization policies, session sharing, catalog distribution, and revocation epochs.

**SQLite Schema:**
- `policies (key TEXT PRIMARY KEY, value_json TEXT NOT NULL, updated_by TEXT, updated_at INTEGER)`:
  - `allowWholeOrgShare`: `boolean` (default `true`)
  - `allowLocalHostDrivers`: `boolean` (default `true`)
  - `allowLocalVaultLeases`: `boolean` (default `false`)
  - `defaultLocalApprovalOwnerOnly`: `boolean` (default `true`)
  - `orgCloudEnabled`: `boolean` (default `false`)
  - `orgCloudMemberMonthlyCreditCap`: `number | null` (default `null`)
- `shares (chat_id TEXT PRIMARY KEY, root_chat_id TEXT NOT NULL, owner_user_id TEXT NOT NULL, host_device_id TEXT NOT NULL, host_kind TEXT NOT NULL, space_id TEXT, repo_id TEXT, github_repo TEXT, branch TEXT, title TEXT, org_role TEXT NOT NULL, local_terminal_opt_in INTEGER NOT NULL, local_write_opt_in INTEGER NOT NULL, owner_only_approvals INTEGER NOT NULL, frozen INTEGER NOT NULL, acl_version INTEGER NOT NULL, updated_at INTEGER NOT NULL, deleted_at INTEGER)`:
  - `host_kind` ∈ `'local' | 'personal_cloud' | 'org_cloud'`.
  - `org_role` ∈ `'none' | 'viewer' | 'driver'`.
- `share_members (chat_id TEXT NOT NULL, user_id TEXT NOT NULL, role TEXT NOT NULL, invited_by TEXT NOT NULL, created_at INTEGER NOT NULL, PRIMARY KEY (chat_id, user_id))`:
  - `role` ∈ `'viewer' | 'driver'`.
- `share_children (child_chat_id TEXT PRIMARY KEY, parent_chat_id TEXT NOT NULL, root_chat_id TEXT NOT NULL, created_at INTEGER NOT NULL)`:
  - Maps delegated subagent chats (`parentChatId` / `--sub--`) to `root_chat_id` for transitive ACL resolution.
- `revocations (user_id TEXT PRIMARY KEY, revoked_at INTEGER NOT NULL, epoch INTEGER NOT NULL)`:
  - Immediately incremented when a user is removed or leaves.
- `org_signing_keys (key TEXT PRIMARY KEY, label TEXT NOT NULL, added_by TEXT NOT NULL, added_at INTEGER NOT NULL, revoked_at INTEGER)`:
  - Ed25519 public keys trusted to sign org plugins, templates, and themes.
- `catalog_items (kind TEXT NOT NULL, id TEXT NOT NULL, version TEXT NOT NULL, title TEXT NOT NULL, description TEXT, recommended INTEGER NOT NULL, auto_load_cloud INTEGER NOT NULL, r2_key TEXT NOT NULL, sha256 TEXT NOT NULL, signature TEXT NOT NULL, signer_key TEXT NOT NULL, published_by TEXT NOT NULL, updated_at INTEGER NOT NULL, removed_at INTEGER, PRIMARY KEY (kind, id))`:
  - `kind` ∈ `'plugin' | 'template' | 'theme' | 'mcp'`.
- `org_notifications (id TEXT PRIMARY KEY, recipient_user_id TEXT NOT NULL, kind TEXT NOT NULL, chat_id TEXT, actor_user_id TEXT NOT NULL, payload_json TEXT NOT NULL, created_at INTEGER NOT NULL, read_at INTEGER)`:
  - Tracks share invites, `@mentions`, and shared-session notifications.

**Endpoints & Hibernatable WebSocket (`/org/{orgId}/ws`):**
- On WebSocket connect (and periodically / on mutations), `OrgRoom` verifies active membership against `UserDirectory` (and checks `revocations`) — never trusting stale JWTs alone after a member is kicked.
- Streams delta events over WebSocket: `share_upsert`, `share_remove`, `policy_update`, `catalog_update`, `notification`, `member_revoked`.
- Exposes internal DO RPC methods used by Edge Worker routes (`resolveChatAccess(chatId, userId)`, `resolveDeviceAccess(deviceId, userId, chatId)`, `onMemberRevoked(userId)`).

### 3.3 Shared `ChatRoom` (`chat2/{chatId}`) ACLs, CRDT Guard & Comment/Command Lanes

Currently `edge/src/chat-room.ts` sets `owner` in SQLite `meta` on first connect and rejects any other `userId` with `403`.

**ACL Synchronization:**
- `ChatRoom` caches `{ ownerUserId, orgId, rootChatId, orgRole, members: Map<userId, role>, frozen, aclVersion, policyFlags }` in SQLite (`meta` + `acl_members`).
- When a non-owner org member connects to `/chat2/{chatId}/ws` or HTTP endpoints, `ChatRoom` ensures its cached ACL is fresh against `OrgRoom.resolveChatAccess(chatId, userId)` (including transitive lookup via `rootChatId` for delegated subagents). If `OrgRoom` revokes membership or downgrades a role, `OrgRoom` pushes an internal `/acl-sync` RPC to active `ChatRoom`s to immediately drop or downgrade affected sockets (`4403 "membership_revoked"` / `"access_revoked"`).

**Strict Read-Only CRDT Boundary for Viewers:**
- `ChatRoom` tracks `role: "owner" | "driver" | "viewer"` in `SocketState` (`serializeAttachment`).
- **Viewers are blocked at the edge from modifying Loro state:**
  - `FRAME.push` (`0x06`), `FRAME.enqueue` (`0x10`), `FRAME.queueReq` (`0x12`), `FRAME.queueDone` (`0x13`), `FRAME.delivered` (`0x14`), `POST /rows`, `POST /checkpoint`, `POST /checkpoint-upload-part`, `POST /checkpoint-upload-commit`, `POST /reset`, `PUT /tail`, and `PUT /diff` return `403` / `FRAME.error` if `state.role === "viewer"` or `frozen === true`.
  - Viewers may only receive `state`/`row`/`rowsDone`/`checkpoint`/`tail`/`diff` frames, send `presence`, and post human-only comments.

**Edge-Validated Human-Only Comments Lane (New Frames + HTTP):**
- Add new frame types in `edge/src/chat-frames.ts`:
  - `0x16` `commentPost` (client → room: `{ clientId, body, replyToMessageId?, mentions? }`)
  - `0x17` `commentEvent` (room → clients: `{ op: "add" | "edit" | "delete", comment }`)
  - `0x18` `commentsSync` (room ↔ client: cursor/backfill of comments since `seq`)
- Plus REST endpoints `/chat2/{chatId}/comments` (`GET`, `POST`, `PATCH`, `DELETE`).
- Stored in `ChatRoom` SQLite table `comments (seq INTEGER PRIMARY KEY AUTOINCREMENT, id TEXT UNIQUE NOT NULL, author_user_id TEXT NOT NULL, body TEXT NOT NULL, reply_to_message_id TEXT, mentions_json TEXT NOT NULL, created_at INTEGER NOT NULL, edited_at INTEGER, deleted_at INTEGER)`.
- **Security invariant:** `ChatRoom` ignores any client-supplied author field and stamps `author_user_id = state.userId` (from `AUTH_USER_HEADER`). Comments are never pushed to the Loro session doc and never sent to coding agent harnesses. Mentioned `@userId`s trigger notifications via `OrgRoom` + APNs (`edge/src/push-notify.ts`).

**Edge-Authenticated Driver Command Attribution:**
- Add frame `0x19` `driverCmd` (client → room) / `0x1a` `driverCmdBroadcast` (or verified author envelope) alongside an authoritative SQLite table `command_authors (command_id TEXT PRIMARY KEY, author_user_id TEXT NOT NULL, role TEXT NOT NULL, created_at INTEGER NOT NULL)`.
- When a `driver` or `owner` submits a command (`Run`, `Steer`, `Interrupt`, `RespondInput`) or pushes a Loro command entry:
  1. `ChatRoom` checks `state.role === "owner" || state.role === "driver"` and `!frozen`.
  2. For `driverCmd` (preferred path for `multiplayer-v1`), `ChatRoom` verifies the caller is authenticated, stamps `authorUserId = state.userId` and `authorRole = state.role`, stores `(commandId, authorUserId, role)` in `command_authors`, and relays/appends it with edge-verified metadata.
  3. On the host engine (`crates/engine/src/doc_host.rs`), before executing any `SessionCommandEntry` whose `author_user_id != host_owner_user_id` (or if `author_user_id` is missing on a shared chat), `doc_host` verifies the command against `command_authors` / edge verification AND checks host policy (`owner_only_approvals` rejects `RespondInput` / optionally `Interrupt` from non-owners with `SessionCommandStatus::Rejected`).
  4. If a Driver attempts to spoof `author_user_id` inside raw Loro updates without a matching `command_authors` record from `ChatRoom`, the host rejects execution.

**Extended Ephemeral Presence (`FRAME.presence` `0x08`):**
- `ChatRoom` accepts client presence `{ state: "viewing" | "typing" | "commenting", deviceId }`, overwrites `userId = state.userId` from `AUTH_USER_HEADER` (never trusted from client), and broadcasts active participant states with a `30s` TTL (`PRESENCE_TTL_MS`).

### 3.4 Tiered `DeviceRoom` (`d3/{orgId}/{deviceId}`) & Host Engine Jailing

When a teammate (`driver`) needs companion features (workspace file tree/reads, git diffs, terminals, previews) on a shared session hosted by another user's `DeviceRoom`:

1. **Edge Admission (`edge/src/index.ts`, `edge/src/device-link.ts`, `edge/src/device-room.ts`):**
   - Requests to `/device/{deviceId}/ws?chatId={chatId}` from a user where `auth.userId !== deviceOwner`:
     - Edge calls `OrgRoom.resolveDeviceAccess(auth.orgId, deviceId, auth.userId, chatId)`.
     - **Refused (`403`):** `viewer`, unshared user, non-member, or `chatId` omitted.
     - **Admitted (`driver` or Org Cloud):** Edge passes a trusted internal header `x-zeron-peer-grant` (stripped from external client requests in `edge/src/forward.ts` just like `AUTH_USER_HEADER` and `CALLER_DEVICE_HEADER`) containing `{ userId, orgId, chatId, rootChatId, spaceId, role: "driver", hostKind, allowFileWrite, allowTerminal, ownerOnlyApprovals }`.
   - `DeviceRoom` records `peerGrant` in `SocketState` and injects it onto every `DeviceFrameHeader` forwarded from that client connection to the host socket (`{ s, k, from, fromDevice, peerUserId, peerGrant }`).
   - Direct P2P terminal links (`crates/term-link`) only issue WebRTC ICE/SDP handshakes after `DeviceRoom` confirms `allowTerminal === true`.

2. **Host Engine Policy Gate (`crates/rpc/src/caller.rs`, `crates/rpc/src/device_room.rs`, `crates/engine/src/rpc.rs`):**
   - Extend `crates/rpc/src/caller.rs` `Caller` enum:
     ```rust
     pub enum Caller {
         Local,
         Agent { chat: Option<String> },
         Peer { device: Option<String>, grant: Option<SharedPeerGrant> },
     }
     ```
     populated in `crates/rpc/src/device_room.rs` (`make_virtual_conn`) from the edge-stamped `DeviceFrameHeader` grant.
   - When `grant.is_some()` (non-owner Driver):
     - **Allowed RPCs (strictly scoped to `grant.chat_id` / `grant.space_id` / `grant.checkout_root`):**
       - `WorkspaceFiles` read/list/search (`crates/engine/src/workspace_files.rs`, `crates/engine/src/workspace_search.rs`): strictly jailed inside `checkout_root` via canonical path resolution; `.git` always denied; **`includeIgnored` forced `false`** for non-owners on `host_kind == Local` (prevents reading `.env` or untracked secrets unless running in an Org Cloud sandbox).
       - `SourceControl` read-only diff/status (`crates/engine/src/source_control.rs`).
       - `WatchPreviews` filtered strictly to services matching `grant.chat_id`.
     - **Opt-in gated RPCs (on `host_kind == Local`; enabled by default on `OrgCloud`):**
       - File writes / git checkout mutations: require `grant.allow_file_write == true`.
       - PTY terminal attach/create (`crates/engine/src/terminals.rs`, `crates/engine/src/remote_terminals.rs`): require `grant.allow_terminal == true`, and new PTYs are locked to `checkout_root`.
     - **Always denied for non-owner Peers:**
       - Accessing any other `spaceId` or `chatId`, `AuthStatus` / `AccessToken`, `agent_accounts` / credentials, `plugins` install/sign/revoke, `Settings` mutations, `ApplyUpdate` / `StopEngine`, `LocalImport`, or other users' notifications.

### 3.5 Shared R2 Attachments & Tool Sidecars (`edge/src/attachment-blobs.ts`)

Currently R2 stores blobs at `attachments/{userId}/{chatId}/{uploadId}` and `blob/{userId}/{chatId}/{partId}`, which prevents a teammate from downloading attachments or oversized tool outputs in a shared chat.

- **New chat-scoped R2 keys:** `attachments/chat/{chatId}/{uploadId}` and `blob/chat/{chatId}/{partId}`.
- **Authorization:** `handleAttachmentBlob` and `handleToolSidecarBlob` resolve caller role via `ChatRoom` / `OrgRoom` (using `gatedChat(chatId)` so `--sub--` subagents inherit parent access):
  - `GET` / `HEAD`: allowed for `owner`, `driver`, and `viewer`.
  - `PUT`: allowed for `owner` and `driver` (when not `frozen`); quota checked against uploader (or org pool for Org Cloud).
  - `DELETE`: allowed only for `owner` (or org `admin` for Org Cloud).
- **Backwards compatibility:** On `GET`/`HEAD` miss under `chat/{chatId}/...`, fall back to reading legacy `{ownerUserId}/{chatId}/...` if `ChatRoom` reports an `ownerUserId`.

### 3.6 Shared Live Dev Previews (`edge/src/preview-room.ts`, `edge/src/preview-route.ts`)

- Keep personal `preview1/{orgId}/{userId}` strictly single-user.
- Add session-scoped preview routing `/preview/chat/{chatId}/ws` → `PreviewRoom` DO `preview-chat1/{chatId}`.
- Only the host engine of `chatId` (verified via `ChatRoom` / `OrgRoom` ownership or runner admission) may connect with `PREVIEW_PUBLISHER_HEADER`, and it publishes **only** the `Service` entries whose `chatId` matches the room's `chatId`.
- `owner`, `driver`, and `viewer` connect as read-only preview viewers (receiving catalogs and proxied preview traffic for that session's explicit preview ports without exposing any other local ports on the host).

---

## 4. Data Model & Wire Protocol Extensions

All Rust protocol and CRDT changes stay strictly additive (`#[serde(default, skip_serializing_if = "Option::is_none")]`) and gated via `zeron_proto::workspace::capabilities`:

- New capability flags in `crates/proto/src/workspace.rs`:
  - `MULTIPLAYER_V1 = "multiplayer-v1"`
  - `SESSION_COMMENTS_V1 = "session-comments-v1"`
  - `SESSION_FORK_V1 = "session-fork-v1"`
  - `ORG_CLOUD_V1 = "org-cloud-v1"`

### 4.1 CRDT Session Doc & Command Extensions (`crates/doc`)

- `crates/doc/src/schema.rs` (`SessionMessageEntry`):
  - `author_user_id: Option<String>`
  - `author_name: Option<String>` (snapshot fallback if the member later leaves)
- `crates/doc/src/commands.rs` (`SessionCommandEntry`):
  - `author_user_id: Option<String>`
  - `verified_by_edge: Option<bool>`
- `meta` map in session doc:
  - `forked_from: Option<ForkOrigin>` (`{ chat_id, root_chat_id, at_message_id, owner_user_id, forked_at }`)
  - `root_chat_id: Option<String>`

### 4.2 Proto & Engine Entities (`crates/proto/src/entities.rs`)

- `ShareRole` (`Owner | Driver | Viewer`)
- `SessionHostKind` (`Local | PersonalCloud | OrgCloud`)
- `ShareSummary` & `SharedChatItem` (fields needed to render the Sidebar "Shared" section without waking remote hosts: `chatId`, `rootChatId`, `title`, `ownerUserId`, `ownerName`, `ownerAvatar`, `hostDeviceId`, `hostDeviceName`, `hostKind`, `role`, `orgRole`, `repoId`, `githubRepo`, `branch`, `status`, `frozen`, `localTerminalOptIn`, `localWriteOptIn`, `ownerOnlyApprovals`, `lastActivityAt`)
- `SessionComment` (`seq`, `id`, `chatId`, `authorUserId`, `body`, `replyToMessageId`, `mentions`, `createdAt`, `editedAt`, `deletedAt`)
- `PresenceMember` (`userId`, `deviceId`, `state`, `updatedAt`)
- `OrgPolicy`, `OrgCatalogItem`, `OrgSigningKey`, `CloudScope` (`Personal | Org`)

### 4.3 Agent Prompt Context Attribution (`crates/engine/src/sessions.rs`)

When a session has shared participants (`share_summary` active or >1 distinct `author_user_id` in recent messages), user prompts and steers dispatched to the harness include speaker attribution (e.g. `[From Alice]: <prompt>`) so the coding agent distinguishes requests from multiple teammates cleanly.

### 4.4 Delegated Subagent Inheritance (`crates/engine/src/delegation.rs`, `edge/src/runner-access.ts`)

Zeron supports background child subagent chats (`parentChatId` and `--sub--` IDs). When a shared session delegates to a subagent:
1. The host engine registers `(childChatId, parentChatId, rootChatId)` with `OrgRoom` (`POST /org/{orgId}/shares/children`) and `ChatRoom` meta.
2. Any user with `viewer` or `driver` access on `rootChatId` automatically inherits the same role on `childChatId` (bounded lookup depth, cycle-safe), and `runnerChatGate` (`edge/src/runner-access.ts`) checks `OrgRoom` for Org Cloud runners as well as `RegistryRoom`.
3. Subagent chats running on a local host respect the root share's `localTerminalOptIn` / `localWriteOptIn` / `ownerOnlyApprovals` policy.

### 4.5 Session Forking (`ForkChat` RPC)

Any `viewer` or `driver` can fork a shared session onto their own local space or into a new Personal/Org Cloud sandbox:
1. **RPC:** `ForkChat { sourceChatId, target: ForkTarget (LocalSpace { spaceId, deviceId, branch? } | Cloud { scope: Personal | Org, githubRepo, branch?, machine? }), atMessageId?: Option<String> }`.
2. **Checkout prep:**
   - Local target: creates a managed worktree or checks out `branch` / `headSha` (if reachable in local repo; falls back to user's selected branch).
   - Cloud target: provisions a new Cloud sandbox cloning `githubRepo` at `branch`.
3. **Transcript snapshot & handoff:** Copies messages up to `atMessageId` (plus referenced attachment blobs via chat-scoped R2 copy) into a fresh private session doc owned by the forking user, recording `forkedFrom` metadata. Because native provider thread IDs (Claude Code / Codex session IDs) are tied to the original host/credentials, the first turn in the forked session injects a compact structured handoff summary of the copied transcript so the new harness run continues seamlessly.

---

## 5. Shared Organization Resources

### 5.1 Org Cloud Accounts & Billing (`OrgCloudAccount` DO)

Personal Cloud (`cloud1/{orgId}/{userId}`) remains unchanged for individual subscriptions and credits. Organizations add `OrgCloudAccount` (`org-cloud1/{orgId}`):

- **Billing & Credits:** Org-level Stripe customer/subscription (`PLANS` + `CREDIT_PACK` in `edge/src/cloud/stripe.ts`), org credit ledger, and hourly reconciliation (`edge/src/cloud/billing.ts` / `CloudIndex`).
- **Member Attribution & Caps:** `OrgCloudAccount` tracks `created_by_user_id` on every sandbox and aggregates usage per member per billing period. Admins can set `orgCloudMemberMonthlyCreditCap` in `OrgRoom` policy; creation/wake checks remaining org balance and the caller's monthly cap.
- **Sandbox Ownership:** Sandboxes minted under `OrgCloudAccount` use `org-cloud-{uuid}` device IDs, enroll against `OrgCloudAccount` / Org Vault, and belong to the organization (`host_kind = "org_cloud"`), surviving member departures.
- **Composer Device Picker:** When signed into an org, the composer lists:
  1. Personal local devices
  2. Personal Cloud (if enabled by the user)
  3. `<Org Name> Cloud` (if enabled by an org admin and caller is within cap)

### 5.2 Org Vault & Org GitHub App (`edge/vault/` & `edge/src/vault-routes.ts`)

- **Namespace:** Add org-scoped vault DO keys (`vault-org/{orgId}/{provider}` and `vault-org-devices/{orgId}`), managed strictly by org `admin`s (verified via `UserDirectory` / WorkOS before calling `VAULT` service binding).
- **Org Provider Credentials:** Admins connect shared Anthropic / OpenAI / Codex / Gemini / etc. API keys or OAuth slots once for the org.
- **Org GitHub App:** Admins connect the Zeron GitHub App installation(s) at the org level so every member can browse org repositories and spin up Org Cloud sessions without individual re-linking.
- **Usage Policy (Security Default):**
  - By default (`allowLocalVaultLeases = false`), org vault credentials and GitHub tokens are **only** leased to enrolled `OrgCloudAccount` sandboxes (`org-cloud-{uuid}`), so raw org API keys never land on developer laptops and revoking a member severs credential access immediately.
  - Admins may optionally flip `allowLocalVaultLeases = true`, allowing verified local devices (enrolled via Ed25519 device key in `vault-org-devices/{orgId}`) to pull short-lived revocable grants. Local personal credentials remain available as fallback/choice.

### 5.3 Org Catalog: Plugins, Templates, Themes & MCP Configs

- **Trusted Signing Keys (`org_signing_keys`):** Org admins register org Ed25519 public keys in `OrgRoom` (protected by step-up auth).
- **Catalog Storage:** Admins publish signed bundles (`plugin`, `template`, `theme`) or signed MCP server definitions (`mcp`) to R2 (`org-catalog/{orgId}/{kind}/{id}/{version}`), verified for SHA-256 and Ed25519 signature on upload and indexed in `OrgRoom.catalog_items`.
- **Personal Devices (Consent Required):**
  - ZGX displays available items in `Settings → Org Catalog` (and surfaces org-recommended items inside Plugins / Templates / Themes / MCP settings) with **Org Verified** and **Recommended** badges.
  - Installing an org plugin, template, or MCP on a local laptop still triggers Zeron's local consent window (`apps/zgx/ui/consent.luau`, `apps/zgx/src/plugins/consent.rs`) and capability grants (`apps/zgx/src/plugins/grants.rs`), using the org's Ed25519 key for signature verification (`crates/engine/src/plugins/`).
- **Org Cloud Sandboxes:**
  - Items marked `auto_load_cloud = true` by an org admin are automatically fetched, signature-verified, and provisioned into newly created/woken Org Cloud sandboxes.

---

## 6. Security, Privacy, and Offboarding Guarantees

### 6.1 Threat Model Matrix

| Threat | Mitigation |
| --- | --- |
| **Viewer injects `QueueCommand` via raw Loro sync** | `ChatRoom` rejects `FRAME.push`, `FRAME.enqueue`, `POST /rows`, and `POST /checkpoint` from `viewer` sockets; human comments use a separate SQLite-backed lane (`0x16`–`0x18`). |
| **Driver spoofs another teammate's `authorUserId`** | `ChatRoom` and `OrgRoom` overwrite sender identity from `AUTH_USER_HEADER`; `command_authors` records edge-verified `(commandId, authorUserId)` which the host `doc_host` checks before dispatch. |
| **Teammate reads `.env`, other repos, or credentials on local laptop** | `DeviceRoom` strips client headers and injects trusted `x-zeron-peer-grant`; host `Caller::Peer { grant }` jails file reads/search strictly to `checkout_root`, forces `includeIgnored = false`, blocks `.git`, denies settings/credentials/other spaces, and gates writes/terminals behind explicit host opt-in. |
| **Compromised org admin pushes malicious code to laptops** | Personal laptops never auto-install/execute org plugins, templates, or MCPs silently; local consent + capability grants remain required on device. |
| **Removed member retains stale JWT access** | `UserDirectory` `/workos/webhook` (`organization_membership.deleted`) and `DELETE /members` / `leave` immediately notify `OrgRoom` → increments revocation epoch, revokes org vault leases, and pushes close `4403` to `OrgRoom`, `ChatRoom`, `DeviceRoom`, and `PreviewRoom`. |
| **Cross-org data or token leakage in local engine** | Each active org runs its own detached `zeron-engine` process bound to `{data_dir}/orgs/{org_id}/{user_id}/` and isolated `d3/{orgId}/{deviceId}` `DeviceRoom`. |

### 6.2 Member Offboarding Flow

Triggered by `DELETE /auth/orgs/:orgId/members/:id`, `POST /auth/orgs/:orgId/leave`, WorkOS `organization_membership.deleted` webhook (`edge/src/user-directory.ts`), or account self-deletion (`deleteMe`):

1. **Revoke & Evict:** `OrgRoom` records `revocations[userId]` (incrementing epoch), clears `share_members` entries for `userId`, revokes any `vault-org-devices` leases for `userId`, and pushes immediate `4403 "membership_revoked"` socket closures across `OrgRoom`, all active org `ChatRoom`s, org `DeviceRoom`s (`d3/{orgId}/...`), and session `PreviewRoom`s.
2. **Org Cloud Sessions:** Any shared session owned by the departed user with `host_kind == "org_cloud"` transfers ownership (`owner_user_id`) to org `admin`s (`owner` role resolved to current org admins), keeping the sandbox and history intact for the team.
3. **Personal-Host Sessions:** Any shared session owned by the departed user with `host_kind == "local"` or `"personal_cloud"` has `frozen` set to `1` (`true`) in `OrgRoom` and `ChatRoom`. Remaining teammates keep read-only access to the historical transcript/diffs (and can **Fork** it to their own device or Org Cloud), or org admins can archive/unshare it.

---

## 7. Desktop ZGX UI & UX Specification (`apps/zgx`)

1. **Org Switcher (`apps/zgx/ui/screens/shell/sidebar.luau` / `title_bar.luau`):**
   - Org pill at the top of the sidebar showing active org avatar/name, dropdown of joined orgs (plus pending invite badges and "Create Organization"), and smooth IPC switching between per-org detached engines via `apps/zgx/src/engine/manager.rs`.
2. **Sidebar "Shared" Section (`apps/zgx/ui/screens/shell/sidebar.luau`):**
   - Dedicated collapsible **Shared** section below/alongside personal spaces with quick filter (`All` | `Shared with me` | `Org-wide`) and optional repository sub-grouping.
   - Each row displays: title, owner avatar, host badge (`Org Cloud`, `Personal Cloud`, or `Alice's Mac`), your role pill (`Driver` / `Viewer`), live presence dots/avatars, and frozen badge if read-only.
   - Shared chats can be pinned into the user's personal sidebar pins/sections and opened side-by-side in multi-pane splits (`apps/zgx/ui/screens/shell/split.luau`).
3. **Session Header & Share Popover (`apps/zgx/ui/screens/chat/session.luau`):**
   - **Presence stack:** Live avatars showing who is currently viewing, typing, or commenting.
   - **Share popover** (Owner or Org Admin for Org Cloud):
     - Org-wide access selector (`Private` | `Org Viewers` | `Org Drivers`, gated by org policy).
     - Specific member list with `Viewer` / `Driver` / `Remove` controls.
     - Local-host safety toggles (visible only when `host_kind == "local"`): `Allow Driver file writes`, `Allow Driver terminals`, `Only Owner can approve tool permissions`.
   - **Fork button:** Opens modal to fork transcript + branch onto a local space or Personal/Org Cloud sandbox.
4. **Transcript & Team Notes (`apps/zgx/ui/screens/chat/comments.luau`, `apps/zgx/ui/screens/panel/init.luau`):**
   - Transcript messages and queued/steered prompts display the author's avatar and display name.
   - Companion panel gains a **Team Notes** tab (extending `apps/zgx/ui/screens/chat/comments.luau`) with `@member` autocomplete, message-anchor replies, and clear visual separation ("Not visible to coding agent") so human side-discussion never pollutes agent prompts.
   - Viewers see a read-only composer banner ("Viewing read-only — post a Team Note or Fork to run on your machine").
5. **Composer Device Picker (`apps/zgx/ui/screens/chat/composer.luau`):**
   - Groups target hosts clearly: `This Computer & Your Devices` → `Personal Cloud` → `<Org Name> Cloud`.
6. **Settings Screens (`apps/zgx/ui/screens/settings/`):**
   - `Settings → Organization`: Org name, security policy toggles (`allowWholeOrgShare`, `allowLocalHostDrivers`, `allowLocalVaultLeases`, `defaultLocalApprovalOwnerOnly`), Leave Org, Delete Org (with confirmation + step-up).
   - `Settings → Members` (`members.luau`): Existing member/invite UI + per-member Org Cloud monthly credit usage and spend cap editor.
   - `Settings → Cloud` (`cloud.luau`): Split into **Personal Cloud** and **Org Cloud** tabs (org plan/Stripe portal, credit balance, member usage breakdown, Org GitHub App repos).
   - `Settings → Providers` (`providers.luau`): Personal providers + **Org Vault** section (admin-editable org keys/OAuth + local-lease policy toggle).
   - `Settings → Org Catalog` (new screen + badges in Plugins / Templates / Themes / MCP): Manage org Ed25519 signing keys, publish/pin catalog artifacts, and install org-verified items locally with consent.

---

## 8. Phased Implementation Roadmap

Rollout is guarded by an edge environment toggle (`ORG_MULTIPLAYER`) and `zeron_proto::workspace::capabilities` flags (`multiplayer-v1`, `session-comments-v1`, `session-fork-v1`, `org-cloud-v1`).

### Milestone 1 — Multi-Org Foundation & Per-Org Detached Engines
- **Scope:**
  - Lift 1-created-org cap (`edge/src/auth-routes.ts`, `edge/src/user-directory.ts`), add `POST /auth/orgs/:orgId/leave`, `DELETE /auth/orgs/:orgId`, `GET /auth/invitations`, `POST /auth/invitations/:id/accept|decline`.
  - Add `OrgRoom` DO skeleton (`edge/src/org-room.ts`) and Wrangler `v8` migration (`edge/wrangler.jsonc`); wire `UserDirectory` WorkOS webhooks to notify `OrgRoom` on membership/role changes.
  - Implement org-scoped `DeviceRoom` routing (`d3/{orgId}/{deviceId}`) with fallback to `d2/{deviceId}` (`edge/src/index.ts`, `edge/src/device-link.ts`).
  - Implement `{profile_root}/engine.json` discovery, secondary port binding, idle auto-reaper, and multi-daemon management (`crates/launch/src/lib.rs`, `crates/cli/src/daemon.rs`, `apps/zgx/src/engine/manager.rs`).
  - Build ZGX Org Switcher, in-app pending invites flow, and `Settings → Organization` (`Leave` / `Delete`).
- **Verification:**
  - Vitest `workerd` tests for multi-org creation quota, leave/delete `last_admin` invariants, `OrgRoom` webhook revocation, and `d3/{orgId}/{deviceId}` isolation.
  - Rust integration tests for concurrent per-org `EngineProfile` daemons and `engine.json` lock/discovery.

### Milestone 2 — Multiplayer Session Core (Read-Only Viewing, Presence & Team Notes)
- **Scope:**
  - Build `OrgRoom` share index (`shares`, `share_members`, `share_children`) + `/org/{orgId}/ws` live sync into `crates/engine` and `crates/proto`.
  - Upgrade `ChatRoom` (`edge/src/chat-room.ts`, `edge/src/chat-frames.ts`) with cached ACL enforcement, **strict read-only guard for Viewers**, extended `FRAME.presence`, and the edge-authenticated human-only comments lane (`0x16`–`0x18`, `/comments`).
  - Migrate R2 attachments & tool sidecars (`edge/src/attachment-blobs.ts`) to chat-scoped keys with legacy owner fallback.
  - Add delegated subagent ACL inheritance (`crates/engine/src/delegation.rs`, `edge/src/runner-access.ts`).
  - Build ZGX Sidebar "Shared" section, Share popover (Viewer/Driver/Org-wide), live presence stack, and Team Notes companion tab.
- **Verification:**
  - Vitest `workerd` tests asserting Viewers get `403` / `FRAME.error` on `push`/`enqueue`/`POST /rows`/`POST /checkpoint` and `DeviceRoom`, while succeeding on transcript reads, attachments, presence, and comments; test delegated `--sub--` and `parentChatId` inheritance.
  - Rust `crates/doc` + `crates/engine` tests for shared session subscription and read-only enforcement.

### Milestone 3 — Live Co-Driving, Tiered Host Boundaries & Session Forking
- **Scope:**
  - Add `author_user_id` / `author_name` to `crates/doc/src/schema.rs` and `crates/doc/src/commands.rs`; implement edge-verified `command_authors` enforcement (`0x19`/`0x1a`) in `ChatRoom` and `doc_host.rs`.
  - Add speaker attribution in `crates/engine/src/sessions.rs` for shared runs.
  - Implement `x-zeron-peer-grant` in `edge/src/device-room.ts` / `edge/src/forward.ts`, extend `DeviceFrameHeader` and `Caller::Peer` (`crates/rpc/src/caller.rs`, `crates/rpc/src/device_room.rs`), and enforce checkout-root jailing + `includeIgnored=false` + write/terminal/approval policy checks in `crates/engine/src/rpc.rs`, `workspace_files.rs`, `workspace_search.rs`, `terminals.rs`.
  - Add session-scoped `PreviewRoom` (`preview-chat1/{chatId}`) in `edge/src/preview-room.ts` and `edge/src/preview-route.ts`.
  - Implement `ForkChat` RPC across `crates/engine` and ZGX UI, plus desktop (`crates/engine/src/desktop_notify.rs`) and APNs (`edge/src/push-notify.ts`) notifications for shares and `@mentions`.
- **Verification:**
  - Vitest `workerd` tests for `x-zeron-peer-grant` header stripping on untrusted client requests, Driver admission on `DeviceRoom`, and `preview-chat1/{chatId}` filtering.
  - Rust security integration tests verifying path-traversal refusal, `includeIgnored` suppression, un-opted-in terminal/write refusal, `owner_only_approvals` rejection, and `ForkChat` transcript handoff.

### Milestone 4 — Org Cloud, Billing, Org Vault & Offboarding
- **Scope:**
  - Add `OrgCloudAccount` DO (`org-cloud1/{orgId}`) reusing `metering.ts`, `stripe.ts`, and Cloud workflows with per-member usage tracking and spend caps (`edge/src/cloud/`).
  - Extend `zeron-vault` (`edge/vault/src/`) and `edge/src/vault-routes.ts` with admin-managed `vault-org/{orgId}` provider credentials, org GitHub App installations, and `allowLocalVaultLeases` policy enforcement.
  - Complete end-to-end member offboarding automation (socket eviction `4403`, Org Cloud owner reassignment, personal-host freeze).
  - Add ZGX composer Personal vs Org Cloud picker, `Settings → Cloud` (Personal/Org tabs), `Settings → Providers` Org Vault tab, and `Settings → Members` spend caps.
- **Verification:**
  - Vitest `workerd` tests for Org Cloud credit metering, member spend cap refusal, Org Vault local-lease denial by default, and full offboarding eviction + ownership transfer/freeze.

### Milestone 5 — Org Catalog (Plugins, Templates, Themes, MCPs & Signing Keys)
- **Scope:**
  - Add `org_signing_keys` and `catalog_items` management in `OrgRoom` + R2 artifact verification (`edge/src/org-room.ts`).
  - Integrate org signing keys into `crates/engine/src/plugins/` verification and ZGX local consent UI (`apps/zgx/ui/consent.luau`, `apps/zgx/src/plugins/grants.rs`).
  - Update Org Cloud sandbox bootstrap (`edge/src/cloud/`) to auto-load admin-approved org MCP configs and verified plugins.
  - Add `Settings → Org Catalog` and catalog badges across Plugins / Templates / Themes / MCP screens.
- **Verification:**
  - Rust and Vitest tests verifying tampered signature rejection, revoked signing key rejection, and mandatory local consent enforcement on desktop.

### Milestone 6 — Mobile & CLI/MCP Parity Follow-up
- **Scope:**
  - Add MCP tools (`crates/mcp/src/tools/`) for listing org shared sessions, reading Team Notes, and checking org policies (with strict read/policy scope boundaries).
  - Expose multiplayer projections (`SharedChatItem`, `SessionComment`, `PresenceMember`, `ForkChat`) cleanly through `crates/client` and `crates/mobile` UniFFI bindings, followed by native iOS (`apps/ios`) and Android (`apps/android`) UI screens.
- **Verification:**
  - Cross-version compatibility tests in `crates/proto` and `crates/client` confirming older clients ignore new additive fields gracefully.
