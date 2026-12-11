import { DurableObject } from "cloudflare:workers";
import { CARD_SCENES, HOLOS, cardFirstName, deriveCard, type CardFace, type Holo } from "./card";
import { forgetCard } from "./card-cache";
import { EARNED_BADGES, V3_BETA, earnsV3Beta, isEarnedBadge } from "./earned-badges";
import type { Env } from "./env";
import { CloudflareInternalDurableObjectError, TransientDurableObjectError } from "./errors";
import { callDurableObjectRpc } from "./forward";
import { json, jsonError } from "./http";
import { adminAuthorized } from "./cloud/billing";
import { foldUsername } from "./username";
import { deleteUserBlobs } from "./user-images";
import { ensureAccountPurge } from "./account-purge";
import { orgRoomStub } from "./org-room";

export const USER_DIRECTORY_NAME = "users1";

const LEADING_BADGE = "maintainer";

const NEXT_USER_NUMBER = "(SELECT COALESCE(MAX(user_number), 0) + 1 FROM users)";

export const ORG_CLAIM_STALE_MS = 5 * 60_000;
export const MAX_CREATED_ORGS_PER_USER = 10;

export const INVITES_PER_HOUR = 20;
export const INVITES_PER_DAY = 50;
export const MAX_ONBOARDING_PAGES = 500;
export const PLUGIN_KEYS_PER_DAY = 20;
export const MAX_IMAGES_PER_USER = 100;
export const MAX_IMAGE_BYTES_PER_USER = 20_000_000;
export const IMAGE_UPLOADS_PER_DAY = 200;
export const ORG_LOCK_MS = 30_000;

const USERNAME_ATTEMPTS_PER_MINUTE = 60;
const MAX_TRACKED_ATTEMPTS = 10_000;

export interface WorkOsUser {
  readonly id: string;
  readonly email: string;
  readonly first_name: string | null;
  readonly last_name: string | null;
  readonly profile_picture_url: string | null;
  readonly created_at: string;
  readonly updated_at: string;
}

export interface DirectoryUser {
  readonly userId: string;
  readonly userNumber: number;
  readonly email: string | null;
  readonly name: string | null;
  readonly firstName: string | null;
  readonly lastName: string | null;
  readonly profilePictureUrl: string | null;
  readonly joinedAt: string;
  readonly updatedAt: string;
  readonly deletedAt: string | null;
  readonly username: string | null;
  readonly firstClaimedAt: string | null;
  readonly badges: readonly UserBadge[];
  readonly onboardingDone: readonly string[];
  readonly createdOrgId: string | null;
}

export interface PublicCard extends CardFace {
  readonly username: string;
  readonly firstName: string;
  readonly userNumber: number;
  readonly joinedOn: string;
  readonly badges: readonly { readonly id: string; readonly name: string; readonly icon: string | null }[];
}

export type UsernameError =
  | "rate_limited"
  | "unknown_user"
  | "deleted_user"
  | "already_claimed"
  | "username_taken"
  | "username_retired";

export type UsernameResult = { readonly error?: undefined; readonly card: PublicCard } | { readonly error: UsernameError };

export interface Badge {
  readonly id: string;
  readonly name: string;
  readonly description: string | null;
  readonly icon: string | null;
  readonly createdAt: number;
  readonly holders: number;
}

export interface UserBadge {
  readonly id: string;
  readonly grantedAt: number;
  readonly note: string | null;
}

export interface WorkOsOrganization {
  readonly id: string;
  readonly name: string;
  readonly external_id: string | null;
  readonly domains: readonly string[];
  readonly created_at: string;
  readonly updated_at: string;
}

export interface WorkOsMembership {
  readonly id: string;
  readonly organization_id: string;
  readonly user_id: string;
  readonly role: string | null;
  readonly status: string;
  readonly created_at: string;
  readonly updated_at: string;
}

export type OrgCreationClaim =
  | { readonly claimId: string }
  | { readonly error: "org_limit"; readonly limit: number }
  | { readonly error: "busy" };

export interface OrgMembershipStatus {
  readonly orgKnown: boolean;
  readonly orgDeleted: boolean;
  readonly memberRole: string | null;
  readonly memberStatus: string | null;
  readonly memberDeleted: boolean;
  readonly anyMembersRecorded: boolean;
}

export interface OrganizationMember {
  readonly membershipId: string;
  readonly userId: string;
  readonly userNumber: number | null;
  readonly email: string | null;
  readonly name: string | null;
  readonly profilePictureUrl: string | null;
  readonly role: string | null;
  readonly status: string;
  readonly joinedAt: string;
}

export interface DirectoryOrganization {
  readonly orgId: string;
  readonly name: string | null;
  readonly externalId: string | null;
  readonly domains: readonly string[];
  readonly createdAt: string;
  readonly updatedAt: string;
  readonly deletedAt: string | null;
  readonly createdBy: string | null;
  readonly memberCount: number;
  readonly members: readonly OrganizationMember[];
}

export interface MemberProfile {
  readonly email: string | null;
  readonly firstName: string | null;
  readonly lastName: string | null;
  readonly profilePictureUrl: string | null;
  readonly username: string | null;
  readonly title: string | null;
  readonly photoKey: string | null;
}

export type PluginKeyRegistration =
  | "registered"
  | "key_taken"
  | "key_revoked"
  | "deleted_user"
  | "rate_limited"
  | "step_up_required";

export interface PluginKeyLookup {
  readonly key: string;
  readonly username: string | null;
  readonly mine: boolean;
  readonly revoked: boolean;
  readonly verified: boolean;
  readonly fingerprint: string;
  readonly firstSeen: number;
  readonly revokedAt: number | null;
}

export interface PluginKeyRow {
  readonly key: string;
  readonly fingerprint: string;
  readonly deviceId: string | null;
  readonly createdAt: number;
  readonly revokedAt: number | null;
}

export const pluginKeyFingerprint = async (key: string): Promise<string> => {
  const raw = Uint8Array.from(atob(key.replaceAll("-", "+").replaceAll("_", "/")), (c) => c.charCodeAt(0));
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", raw)).subarray(0, 16);
  const hex = [...digest].map((b) => b.toString(16).padStart(2, "0")).join("");
  return hex.match(/.{4}/g)!.join(" ");
};

export type ImageReservation = "ok" | "too_many" | "too_large" | "rate_limited" | "deleted_user";

const fullName = (first: string | null, last: string | null): string | null =>
  [first, last].filter(Boolean).join(" ") || null;

export type AccountDeletionSource = "self" | "admin" | "workos";

export interface AccountDeletion {
  readonly id: string;
  readonly userId: string;
  readonly source: AccountDeletionSource;
  readonly requestedBy: string;
  readonly requestedAt: number;
  readonly status: "running" | "done" | "failed";
  readonly finishedAt: number | null;
  readonly report: Readonly<Record<string, number>> | null;
  readonly error: string | null;
}

export class UserDirectory extends DurableObject<Env> {
  private readonly usernameAttempts = new Map<string, { windowStart: number; count: number }>();

  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);
    this.ctx.storage.sql.exec(`CREATE TABLE IF NOT EXISTS users (
      user_id TEXT PRIMARY KEY, email TEXT, first_name TEXT, last_name TEXT,
      profile_picture_url TEXT, created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
      deleted_at TEXT, recorded_at INTEGER NOT NULL, user_number INTEGER)`);
    const columns = [...this.ctx.storage.sql.exec("SELECT name FROM pragma_table_info('users')")].map((row) => row.name);
    if (!columns.includes("user_number")) this.ctx.storage.sql.exec("ALTER TABLE users ADD COLUMN user_number INTEGER");
    this.ctx.storage.sql.exec("CREATE UNIQUE INDEX IF NOT EXISTS users_by_number ON users (user_number)");
    this.numberUsers();
    if (!columns.includes("card_scenes")) this.ctx.storage.sql.exec("ALTER TABLE users ADD COLUMN card_scenes INTEGER");
    if (!columns.includes("card_scene")) this.ctx.storage.sql.exec("ALTER TABLE users ADD COLUMN card_scene INTEGER");
    if (!columns.includes("card_holo")) this.ctx.storage.sql.exec("ALTER TABLE users ADD COLUMN card_holo TEXT");
    if (!columns.includes("title")) this.ctx.storage.sql.exec("ALTER TABLE users ADD COLUMN title TEXT");
    if (!columns.includes("photo_key")) this.ctx.storage.sql.exec("ALTER TABLE users ADD COLUMN photo_key TEXT");
    if (!columns.includes("first_claimed_at")) this.ctx.storage.sql.exec("ALTER TABLE users ADD COLUMN first_claimed_at INTEGER");
    this.ctx.storage.sql.exec(`CREATE TABLE IF NOT EXISTS usernames (
      username TEXT PRIMARY KEY, user_id TEXT NOT NULL, claimed_at INTEGER NOT NULL, retired_at INTEGER,
      CHECK (length(username) BETWEEN 3 AND 20 AND username GLOB '[a-z0-9]*' AND username NOT GLOB '*[^a-z0-9_-]*'))`);
    this.ctx.storage.sql.exec(
      "CREATE UNIQUE INDEX IF NOT EXISTS usernames_live_by_user ON usernames (user_id) WHERE retired_at IS NULL"
    );
    this.ctx.storage.sql.exec(`CREATE TABLE IF NOT EXISTS badges (
      badge_id TEXT PRIMARY KEY, name TEXT NOT NULL, description TEXT, icon TEXT,
      created_at INTEGER NOT NULL)`);
    this.ctx.storage.sql.exec(`CREATE TABLE IF NOT EXISTS user_badges (
      user_id TEXT NOT NULL, badge_id TEXT NOT NULL, granted_at INTEGER NOT NULL, note TEXT,
      PRIMARY KEY (user_id, badge_id))`);
    this.ctx.storage.sql.exec("CREATE INDEX IF NOT EXISTS user_badges_by_badge ON user_badges (badge_id)");
    this.ctx.storage.sql.exec(`CREATE TABLE IF NOT EXISTS earned_badge_waivers (
      user_id TEXT NOT NULL, badge_id TEXT NOT NULL, waived_at INTEGER NOT NULL, PRIMARY KEY (user_id, badge_id))`);
    this.ctx.storage.sql.exec(`CREATE TABLE IF NOT EXISTS organizations (
      org_id TEXT PRIMARY KEY, name TEXT, external_id TEXT, domains TEXT NOT NULL DEFAULT '[]',
      created_at TEXT NOT NULL, updated_at TEXT NOT NULL, deleted_at TEXT, recorded_at INTEGER NOT NULL)`);
    this.ctx.storage.sql.exec(`CREATE TABLE IF NOT EXISTS organization_memberships (
      membership_id TEXT PRIMARY KEY, org_id TEXT NOT NULL, user_id TEXT NOT NULL, role TEXT, status TEXT NOT NULL,
      created_at TEXT NOT NULL, updated_at TEXT NOT NULL, deleted_at TEXT, recorded_at INTEGER NOT NULL)`);
    this.ctx.storage.sql.exec(
      "CREATE INDEX IF NOT EXISTS org_memberships_org_user ON organization_memberships(org_id, user_id)"
    );
    this.ctx.storage.sql.exec(`CREATE TABLE IF NOT EXISTS org_creation_claims (
      user_id TEXT PRIMARY KEY, claim_id TEXT NOT NULL, claimed_at INTEGER NOT NULL)`);
    const orgCreationsCols = [...this.ctx.storage.sql.exec("SELECT name, pk FROM pragma_table_info('org_creations')")];
    if (orgCreationsCols.length === 0) {
      this.ctx.storage.sql.exec(`CREATE TABLE org_creations (
        org_id TEXT PRIMARY KEY, user_id TEXT NOT NULL, claim_id TEXT NOT NULL, created_at INTEGER NOT NULL)`);
      this.ctx.storage.sql.exec("CREATE INDEX IF NOT EXISTS org_creations_user ON org_creations(user_id, created_at)");
    } else if (orgCreationsCols.some((c) => c.name === "user_id" && c.pk === 1)) {
      this.ctx.storage.transactionSync(() => {
        this.ctx.storage.sql.exec(
          `INSERT OR IGNORE INTO org_creation_claims (user_id, claim_id, claimed_at)
           SELECT user_id, claim_id, claimed_at FROM org_creations WHERE org_id IS NULL`
        );
        this.ctx.storage.sql.exec(`CREATE TABLE org_creations_v2 (
          org_id TEXT PRIMARY KEY, user_id TEXT NOT NULL, claim_id TEXT NOT NULL, created_at INTEGER NOT NULL)`);
        this.ctx.storage.sql.exec(
          `INSERT OR IGNORE INTO org_creations_v2 (org_id, user_id, claim_id, created_at)
           SELECT org_id, user_id, claim_id, COALESCE(created_at, claimed_at) FROM org_creations WHERE org_id IS NOT NULL`
        );
        this.ctx.storage.sql.exec("DROP TABLE org_creations");
        this.ctx.storage.sql.exec("ALTER TABLE org_creations_v2 RENAME TO org_creations");
        this.ctx.storage.sql.exec("CREATE INDEX IF NOT EXISTS org_creations_user ON org_creations(user_id, created_at)");
      });
    } else {
      this.ctx.storage.sql.exec("CREATE INDEX IF NOT EXISTS org_creations_user ON org_creations(user_id, created_at)");
    }
    this.ctx.storage.sql.exec(`CREATE TABLE IF NOT EXISTS invite_quota (
      user_id TEXT PRIMARY KEY, window_start INTEGER NOT NULL, sent INTEGER NOT NULL)`);
    this.ctx.storage.sql.exec(`CREATE TABLE IF NOT EXISTS onboarding_done (
      user_id TEXT NOT NULL, page_id TEXT NOT NULL, done_at INTEGER NOT NULL,
      PRIMARY KEY (user_id, page_id))`);
    this.ctx.storage.sql.exec(`CREATE TABLE IF NOT EXISTS plugin_keys (
      key TEXT PRIMARY KEY, user_id TEXT NOT NULL, device_id TEXT,
      created_at INTEGER NOT NULL, revoked_at INTEGER)`);
    this.ctx.storage.sql.exec("CREATE INDEX IF NOT EXISTS plugin_keys_user ON plugin_keys(user_id)");
    this.ctx.storage.sql.exec(`CREATE TABLE IF NOT EXISTS step_ups (
      token_hash TEXT PRIMARY KEY, user_id TEXT NOT NULL, created_at INTEGER NOT NULL, expires_at INTEGER NOT NULL)`);
    this.ctx.storage.sql.exec("CREATE INDEX IF NOT EXISTS step_ups_user ON step_ups(user_id)");
    this.ctx.storage.sql.exec(`CREATE TABLE IF NOT EXISTS user_images (
      image_key TEXT PRIMARY KEY, user_id TEXT NOT NULL, bytes INTEGER NOT NULL,
      created_at INTEGER NOT NULL, deleted_at INTEGER)`);
    this.ctx.storage.sql.exec("CREATE INDEX IF NOT EXISTS user_images_user ON user_images(user_id)");
    this.ctx.storage.sql.exec(`CREATE TABLE IF NOT EXISTS org_locks (
      org_id TEXT PRIMARY KEY, holder TEXT NOT NULL, expires_at INTEGER NOT NULL)`);
    this.ctx.storage.sql.exec(`CREATE TABLE IF NOT EXISTS invite_quota_day (
      user_id TEXT PRIMARY KEY, window_start INTEGER NOT NULL, sent INTEGER NOT NULL)`);
    this.ctx.storage.sql.exec(`CREATE TABLE IF NOT EXISTS account_deletions (
      id TEXT PRIMARY KEY, user_id TEXT NOT NULL, source TEXT NOT NULL, requested_by TEXT NOT NULL,
      requested_at INTEGER NOT NULL, status TEXT NOT NULL, finished_at INTEGER, report TEXT, error TEXT)`);
    this.ctx.storage.sql.exec("CREATE INDEX IF NOT EXISTS account_deletions_user ON account_deletions(user_id)");
    this.backfillEarnedBadges();
  }

  /** Every username this user has held, live or retired (public card images are filed under them). */
  usernamesOf(userId: string): string[] {
    return [...this.ctx.storage.sql.exec("SELECT username FROM usernames WHERE user_id = ?", userId)].map(
      (row) => row.username as string
    );
  }

  /** Every organization the directory has seen this user in, live or since removed. */
  knownOrgIds(userId: string): string[] {
    return [
      ...this.ctx.storage.sql.exec("SELECT DISTINCT org_id FROM organization_memberships WHERE user_id = ?", userId)
    ].map((row) => row.org_id as string);
  }

  // The account deletion log keeps only the pseudonymous user ID, who asked
  // (the user themselves, or the admin's email), and what was removed — never
  // the deleted user's email or name.
  recordDeletion(entry: { id: string; userId: string; source: AccountDeletionSource; requestedBy: string }): void {
    this.ctx.storage.sql.exec(
      `INSERT INTO account_deletions (id, user_id, source, requested_by, requested_at, status)
       VALUES (?, ?, ?, ?, ?, 'running') ON CONFLICT (id) DO NOTHING`,
      entry.id,
      entry.userId,
      entry.source,
      entry.requestedBy,
      Date.now()
    );
  }

  finishDeletion(id: string, status: "done" | "failed", report: Readonly<Record<string, number>> | null, error?: string): void {
    this.ctx.storage.sql.exec(
      "UPDATE account_deletions SET status = ?, finished_at = ?, report = ?, error = ? WHERE id = ?",
      status,
      Date.now(),
      JSON.stringify(report ?? null),
      error ?? null,
      id
    );
  }

  deletions(limit = 50, userId?: string): AccountDeletion[] {
    const capped = Math.max(1, Math.min(limit, 500));
    const rows = userId
      ? this.ctx.storage.sql.exec("SELECT * FROM account_deletions WHERE user_id = ? ORDER BY requested_at DESC LIMIT ?", userId, capped)
      : this.ctx.storage.sql.exec("SELECT * FROM account_deletions ORDER BY requested_at DESC LIMIT ?", capped);
    return [...rows].map((row) => ({
      id: row.id as string,
      userId: row.user_id as string,
      source: row.source as AccountDeletionSource,
      requestedBy: row.requested_by as string,
      requestedAt: row.requested_at as number,
      status: row.status as AccountDeletion["status"],
      finishedAt: (row.finished_at as number | null) ?? null,
      report: typeof row.report === "string" ? (JSON.parse(row.report) as Record<string, number> | null) : null,
      error: (row.error as string | null) ?? null
    }));
  }

  private backfillEarnedBadges(): void {
    this.ctx.storage.transactionSync(() => {
      for (const b of EARNED_BADGES) {
        this.ctx.storage.sql.exec(
          `INSERT INTO badges (badge_id, name, description, icon, created_at) VALUES (?, ?, ?, ?, ?)
           ON CONFLICT (badge_id) DO UPDATE SET
             name = excluded.name, description = excluded.description, icon = excluded.icon`,
          b.id,
          b.name,
          b.description,
          b.icon,
          Date.now()
        );
      }
      this.ctx.storage.sql.exec(
        `UPDATE users SET first_claimed_at = COALESCE((SELECT MIN(n.claimed_at) FROM usernames n WHERE n.user_id = users.user_id), ?)
         WHERE first_claimed_at IS NULL AND (card_scenes IS NOT NULL OR user_id IN (SELECT user_id FROM usernames))`,
        Date.now()
      );
      const unawarded = this.ctx.storage.sql
        .exec(
          `SELECT user_id FROM users u WHERE u.deleted_at IS NULL AND u.first_claimed_at IS NOT NULL
             AND NOT EXISTS (SELECT 1 FROM user_badges ub WHERE ub.user_id = u.user_id AND ub.badge_id = ?)
             AND NOT EXISTS (SELECT 1 FROM earned_badge_waivers w WHERE w.user_id = u.user_id AND w.badge_id = ?)`,
          V3_BETA.id,
          V3_BETA.id
        )
        .toArray();
      for (const row of unawarded) this.awardEarnedBadges(row.user_id as string);
    });
  }

  private awardEarnedBadges(userId: string): void {
    const [row] = this.ctx.storage.sql.exec("SELECT first_claimed_at, deleted_at FROM users WHERE user_id = ?", userId).toArray();
    if (!row || row.deleted_at !== null) return;
    const firstClaimedAt = row.first_claimed_at as number | null;
    if (!earnsV3Beta(firstClaimedAt)) return;
    if (this.ctx.storage.sql.exec("SELECT 1 FROM earned_badge_waivers WHERE user_id = ? AND badge_id = ?", userId, V3_BETA.id).toArray().length) {
      return;
    }
    this.ctx.storage.sql.exec(
      "INSERT OR IGNORE INTO user_badges (user_id, badge_id, granted_at, note) VALUES (?, ?, ?, NULL)",
      userId,
      V3_BETA.id,
      firstClaimedAt
    );
  }

  private numberUsers(): void {
    this.ctx.storage.transactionSync(() => {
      let next = (this.ctx.storage.sql.exec("SELECT COALESCE(MAX(user_number), 0) AS n FROM users").one().n as number) + 1;
      const unnumbered = [
        ...this.ctx.storage.sql.exec("SELECT user_id FROM users WHERE user_number IS NULL ORDER BY created_at, user_id")
      ];
      for (const row of unnumbered) {
        this.ctx.storage.sql.exec("UPDATE users SET user_number = ? WHERE user_id = ?", next++, row.user_id);
      }
    });
  }

  defineBadge(badge: { readonly id: string; readonly name: string; readonly description: string | null; readonly icon: string | null }): Badge {
    this.ctx.storage.sql.exec(
      `INSERT INTO badges (badge_id, name, description, icon, created_at) VALUES (?, ?, ?, ?, ?)
       ON CONFLICT (badge_id) DO UPDATE SET
         name = excluded.name, description = excluded.description, icon = excluded.icon`,
      badge.id,
      badge.name,
      badge.description,
      badge.icon,
      Date.now()
    );
    return this.listBadges().find((b) => b.id === badge.id)!;
  }

  listBadges(): Badge[] {
    return [
      ...this.ctx.storage.sql.exec(
        `SELECT b.*, (SELECT COUNT(*) FROM user_badges ub WHERE ub.badge_id = b.badge_id) AS holders
         FROM badges b ORDER BY b.created_at`
      )
    ].map((row) => ({
      id: row.badge_id as string,
      name: row.name as string,
      description: row.description as string | null,
      icon: row.icon as string | null,
      createdAt: row.created_at as number,
      holders: row.holders as number
    }));
  }

  grantBadge(badgeId: string, userIds: readonly string[] | "all", note: string | null): number | undefined {
    if (!this.badgeExists(badgeId)) return undefined;
    const now = Date.now();
    if (userIds === "all") {
      return [
        ...this.ctx.storage.sql.exec(
          `INSERT OR IGNORE INTO user_badges (user_id, badge_id, granted_at, note)
           SELECT user_id, ?, ?, ? FROM users WHERE deleted_at IS NULL RETURNING user_id`,
          badgeId,
          now,
          note
        )
      ].length;
    }
    let granted = 0;
    this.ctx.storage.transactionSync(() => {
      for (const userId of userIds) {
        granted += [
          ...this.ctx.storage.sql.exec(
            "INSERT OR IGNORE INTO user_badges (user_id, badge_id, granted_at, note) VALUES (?, ?, ?, ?) RETURNING user_id",
            userId,
            badgeId,
            now,
            note
          )
        ].length;
      }
    });
    return granted;
  }

  revokeBadge(badgeId: string, userIds: readonly string[]): number {
    let revoked = 0;
    const earned = isEarnedBadge(badgeId);
    this.ctx.storage.transactionSync(() => {
      for (const userId of userIds) {
        if (earned) {
          this.ctx.storage.sql.exec(
            "INSERT OR IGNORE INTO earned_badge_waivers (user_id, badge_id, waived_at) VALUES (?, ?, ?)",
            userId,
            badgeId,
            Date.now()
          );
        }
        revoked += [
          ...this.ctx.storage.sql.exec(
            "DELETE FROM user_badges WHERE user_id = ? AND badge_id = ? RETURNING user_id",
            userId,
            badgeId
          )
        ].length;
      }
    });
    return revoked;
  }

  restoreEarnedBadge(badgeId: string, userIds: readonly string[]): number {
    let restored = 0;
    this.ctx.storage.transactionSync(() => {
      for (const userId of userIds) {
        this.ctx.storage.sql.exec("DELETE FROM earned_badge_waivers WHERE user_id = ? AND badge_id = ?", userId, badgeId);
        const held = () =>
          this.ctx.storage.sql.exec("SELECT 1 FROM user_badges WHERE user_id = ? AND badge_id = ?", userId, badgeId).toArray().length > 0;
        if (held()) continue;
        this.awardEarnedBadges(userId);
        if (held()) restored += 1;
      }
    });
    return restored;
  }

  private badgeExists(badgeId: string): boolean {
    return [...this.ctx.storage.sql.exec("SELECT 1 FROM badges WHERE badge_id = ?", badgeId)].length > 0;
  }

  upsert(user: WorkOsUser): boolean {
    const cursor = this.ctx.storage.sql.exec(
      `INSERT INTO users (user_id, email, first_name, last_name, profile_picture_url, created_at, updated_at, recorded_at, user_number)
       VALUES (?, ?, ?, ?, ?, ?, ?, ?, ${NEXT_USER_NUMBER})
       ON CONFLICT (user_id) DO UPDATE SET
         email = excluded.email, first_name = excluded.first_name, last_name = excluded.last_name,
         profile_picture_url = excluded.profile_picture_url, created_at = excluded.created_at,
         updated_at = excluded.updated_at, recorded_at = excluded.recorded_at
       WHERE users.deleted_at IS NULL AND excluded.updated_at >= users.updated_at`,
      user.id,
      user.email,
      user.first_name,
      user.last_name,
      user.profile_picture_url,
      user.created_at,
      user.updated_at,
      Date.now()
    );
    return cursor.rowsWritten > 0;
  }

  remove(user: WorkOsUser, deletedAt: string): string | null {
    const username = this.username(user.id);
    this.retireUsername(user.id);
    this.ctx.storage.sql.exec("DELETE FROM user_badges WHERE user_id = ?", user.id);
    this.ctx.storage.sql.exec("DELETE FROM earned_badge_waivers WHERE user_id = ?", user.id);
    this.ctx.storage.sql.exec("DELETE FROM onboarding_done WHERE user_id = ?", user.id);
    this.ctx.storage.sql.exec("UPDATE plugin_keys SET revoked_at = ? WHERE user_id = ? AND revoked_at IS NULL", Date.now(), user.id);
    this.ctx.storage.sql.exec("DELETE FROM step_ups WHERE user_id = ?", user.id);
    this.ctx.storage.sql.exec(
      `INSERT INTO users (user_id, created_at, updated_at, deleted_at, recorded_at, user_number)
       VALUES (?, ?, ?, ?, ?, ${NEXT_USER_NUMBER})
       ON CONFLICT (user_id) DO UPDATE SET
         email = NULL, first_name = NULL, last_name = NULL, profile_picture_url = NULL,
         title = NULL, photo_key = NULL,
         deleted_at = excluded.deleted_at, recorded_at = excluded.recorded_at`,
      user.id,
      user.created_at,
      user.updated_at,
      deletedAt,
      Date.now()
    );
    return username;
  }

  photoKey(userId: string): string | null {
    const [row] = this.ctx.storage.sql.exec("SELECT photo_key FROM users WHERE user_id = ?", userId).toArray();
    return (row?.photo_key as string | null | undefined) ?? null;
  }

  username(userId: string): string | null {
    const [row] = this.ctx.storage.sql
      .exec("SELECT username FROM usernames WHERE user_id = ? AND retired_at IS NULL", userId)
      .toArray();
    return (row?.username as string | undefined) ?? null;
  }

  profiles(userIds: readonly string[]): Record<string, MemberProfile> {
    const found: Record<string, MemberProfile> = {};
    for (const userId of new Set(userIds)) {
      const [row] = this.ctx.storage.sql
        .exec(
          `SELECT u.email, u.first_name, u.last_name, u.profile_picture_url, u.title, u.photo_key, n.username FROM users u
           LEFT JOIN usernames n ON n.user_id = u.user_id AND n.retired_at IS NULL
           WHERE u.user_id = ? AND u.deleted_at IS NULL`,
          userId
        )
        .toArray();
      if (!row) continue;
      found[userId] = {
        email: row.email as string | null,
        firstName: row.first_name as string | null,
        lastName: row.last_name as string | null,
        profilePictureUrl: row.profile_picture_url as string | null,
        username: row.username as string | null,
        title: row.title as string | null,
        photoKey: row.photo_key as string | null
      };
    }
    return found;
  }

  setTitle(userId: string, title: string | null): boolean {
    return (
      [...this.ctx.storage.sql.exec("UPDATE users SET title = ? WHERE user_id = ? AND deleted_at IS NULL RETURNING user_id", title, userId)]
        .length > 0
    );
  }

  setPhoto(userId: string, key: string | null): { readonly replaced: string | null } | undefined {
    let answer: { readonly replaced: string | null } | undefined;
    this.ctx.storage.transactionSync(() => {
      const [row] = this.ctx.storage.sql.exec("SELECT photo_key FROM users WHERE user_id = ? AND deleted_at IS NULL", userId).toArray();
      if (!row) return;
      this.ctx.storage.sql.exec("UPDATE users SET photo_key = ? WHERE user_id = ?", key, userId);
      answer = { replaced: (row.photo_key as string | null) ?? null };
    });
    return answer;
  }

  private retireUsername(userId: string): void {
    this.ctx.storage.sql.exec("UPDATE usernames SET retired_at = ? WHERE user_id = ? AND retired_at IS NULL", Date.now(), userId);
  }

  private overAttemptLimit(userId: string): boolean {
    const now = Date.now();
    const seen = this.usernameAttempts.get(userId);
    if (seen && now - seen.windowStart < 60_000) return ++seen.count > USERNAME_ATTEMPTS_PER_MINUTE;
    if (this.usernameAttempts.size >= MAX_TRACKED_ATTEMPTS) this.usernameAttempts.clear();
    this.usernameAttempts.set(userId, { windowStart: now, count: 1 });
    return false;
  }

  private userRefusal(userId: string): "unknown_user" | "deleted_user" | undefined {
    const [row] = this.ctx.storage.sql.exec("SELECT deleted_at FROM users WHERE user_id = ?", userId).toArray();
    if (!row) return "unknown_user";
    return row.deleted_at === null ? undefined : "deleted_user";
  }

  private recordName(userId: string, scenes: number, now: number): void {
    this.ctx.storage.sql.exec(
      "UPDATE users SET card_scenes = COALESCE(card_scenes, ?), first_claimed_at = COALESCE(first_claimed_at, ?) WHERE user_id = ?",
      scenes,
      now,
      userId
    );
    this.awardEarnedBadges(userId);
  }

  checkUsername(userId: string, username: string): boolean | undefined {
    if (this.overAttemptLimit(userId)) return undefined;
    return this.ctx.storage.sql.exec("SELECT 1 FROM usernames WHERE username = ?", username).toArray().length === 0;
  }

  claimUsername(userId: string, username: string, scenes: number): UsernameResult {
    if (this.overAttemptLimit(userId)) return { error: "rate_limited" };
    return this.ctx.storage.transactionSync((): UsernameResult => {
      const refusal = this.userRefusal(userId);
      if (refusal) return { error: refusal };
      const held = this.username(userId);
      if (held) return held === username ? { card: this.card(username)! } : { error: "already_claimed" };
      const now = Date.now();
      const taken =
        this.ctx.storage.sql
          .exec(
            "INSERT INTO usernames (username, user_id, claimed_at) VALUES (?, ?, ?) ON CONFLICT DO NOTHING RETURNING username",
            username,
            userId,
            now
          )
          .toArray().length === 0;
      if (taken) return { error: "username_taken" };
      this.recordName(userId, scenes, now);
      return { card: this.card(username)! };
    });
  }

  setUsername(userId: string, username: string, scenes: number): UsernameResult {
    return this.ctx.storage.transactionSync((): UsernameResult => {
      const refusal = this.userRefusal(userId);
      if (refusal) return { error: refusal };
      const [row] = this.ctx.storage.sql.exec("SELECT user_id, retired_at FROM usernames WHERE username = ?", username).toArray();
      if (row && row.user_id !== userId) return { error: row.retired_at === null ? "username_taken" : "username_retired" };
      this.retireUsername(userId);
      const now = Date.now();
      this.ctx.storage.sql.exec(
        `INSERT INTO usernames (username, user_id, claimed_at) VALUES (?, ?, ?)
         ON CONFLICT (username) DO UPDATE SET retired_at = NULL`,
        username,
        userId,
        now
      );
      this.recordName(userId, scenes, now);
      return { card: this.card(username)! };
    });
  }

  setCardFace(userId: string, scene: number | null, holo: Holo | null): string | null | undefined {
    if (this.userRefusal(userId)) return undefined;
    this.ctx.storage.sql.exec("UPDATE users SET card_scene = ?, card_holo = ? WHERE user_id = ?", scene, holo, userId);
    return this.username(userId);
  }

  clearUsername(userId: string, release: boolean): string | null {
    const username = this.username(userId);
    if (!username) return null;
    if (release) this.ctx.storage.sql.exec("DELETE FROM usernames WHERE username = ?", username);
    else this.retireUsername(userId);
    return username;
  }

  card(username: string): PublicCard | undefined {
    const [row] = this.ctx.storage.sql
      .exec(
        `SELECT u.user_id, u.user_number, u.first_name, u.created_at, u.card_scenes, u.card_scene, u.card_holo
         FROM usernames n JOIN users u ON u.user_id = n.user_id
         WHERE n.username = ? AND n.retired_at IS NULL AND u.deleted_at IS NULL`,
        username
      )
      .toArray();
    if (!row) return undefined;
    const badges = this.ctx.storage.sql
      .exec(
        `SELECT b.badge_id, b.name, b.icon FROM user_badges ub JOIN badges b ON b.badge_id = ub.badge_id
         WHERE ub.user_id = ? ORDER BY b.badge_id = ? DESC, b.created_at, b.rowid`,
        row.user_id,
        LEADING_BADGE
      )
      .toArray();
    const seeded = deriveCard(row.user_id as string, row.card_scenes as number);
    const scene = row.card_scene === null ? seeded.scene : (row.card_scene as number);
    const holo = row.card_holo === null ? seeded.holo : (row.card_holo as Holo);
    const sky = seeded.sky;
    return {
      username,
      firstName: cardFirstName(row.first_name as string | null, username),
      userNumber: row.user_number as number,
      joinedOn: new Date(row.created_at as string).toISOString().slice(0, 10),
      badges: badges.map((b) => ({ id: b.badge_id as string, name: b.name as string, icon: b.icon as string | null })),
      scene,
      holo,
      sky
    };
  }

  claimOrgCreation(userId: string): OrgCreationClaim {
    return this.ctx.storage.transactionSync((): OrgCreationClaim => {
      const now = Date.now();
      const [inFlight] = this.ctx.storage.sql
        .exec("SELECT claim_id, claimed_at FROM org_creation_claims WHERE user_id = ?", userId)
        .toArray();
      if (inFlight && now - (inFlight.claimed_at as number) < ORG_CLAIM_STALE_MS) {
        return { error: "busy" };
      }
      const createdCount = this.ctx.storage.sql
        .exec(
          `SELECT COUNT(*) AS n
           FROM org_creations c
           LEFT JOIN organizations o ON o.org_id = c.org_id
           WHERE c.user_id = ?
             AND o.deleted_at IS NULL
             AND NOT EXISTS (
               SELECT 1 FROM organization_memberships m
               WHERE m.org_id = c.org_id AND m.user_id = c.user_id AND m.deleted_at IS NOT NULL
                 AND NOT EXISTS (
                   SELECT 1 FROM organization_memberships m2
                   WHERE m2.org_id = c.org_id AND m2.user_id = c.user_id AND m2.deleted_at IS NULL
                 )
             )`,
          userId
        )
        .one().n as number;
      if (createdCount >= MAX_CREATED_ORGS_PER_USER) {
        return { error: "org_limit", limit: MAX_CREATED_ORGS_PER_USER };
      }
      const claimId = crypto.randomUUID();
      this.ctx.storage.sql.exec(
        `INSERT INTO org_creation_claims (user_id, claim_id, claimed_at) VALUES (?, ?, ?)
         ON CONFLICT (user_id) DO UPDATE SET claim_id = excluded.claim_id, claimed_at = excluded.claimed_at`,
        userId,
        claimId,
        now
      );
      return { claimId };
    });
  }

  finishOrgCreation(userId: string, claimId: string, orgId: string): void {
    this.ctx.storage.transactionSync(() => {
      const released = this.ctx.storage.sql
        .exec(
          "DELETE FROM org_creation_claims WHERE user_id = ? AND claim_id = ? RETURNING claim_id",
          userId,
          claimId
        )
        .toArray();
      if (released.length === 0) return;
      this.ctx.storage.sql.exec(
        "INSERT OR IGNORE INTO org_creations (org_id, user_id, claim_id, created_at) VALUES (?, ?, ?, ?)",
        orgId,
        userId,
        claimId,
        Date.now()
      );
    });
  }

  releaseOrgCreation(userId: string, claimId: string): void {
    this.ctx.storage.sql.exec("DELETE FROM org_creation_claims WHERE user_id = ? AND claim_id = ?", userId, claimId);
  }

  takeInviteQuota(userId: string, count: number): boolean {
    return this.ctx.storage.transactionSync(() => {
      const now = Date.now();
      const windows = [
        { table: "invite_quota", span: 3_600_000, cap: INVITES_PER_HOUR },
        { table: "invite_quota_day", span: 86_400_000, cap: INVITES_PER_DAY }
      ].map(({ table, span, cap }) => {
        const [row] = this.ctx.storage.sql.exec(`SELECT window_start, sent FROM ${table} WHERE user_id = ?`, userId).toArray();
        const fresh = !row || now - (row.window_start as number) >= span;
        return { table, cap, start: fresh ? now : (row.window_start as number), sent: fresh ? 0 : (row.sent as number) };
      });
      if (windows.some((w) => w.sent + count > w.cap)) return false;
      for (const w of windows) {
        this.ctx.storage.sql.exec(
          `INSERT INTO ${w.table} (user_id, window_start, sent) VALUES (?, ?, ?)
           ON CONFLICT (user_id) DO UPDATE SET window_start = excluded.window_start, sent = excluded.sent`,
          userId,
          w.start,
          w.sent + count
        );
      }
      return true;
    });
  }

  issueStepUp(userId: string, tokenHash: string, ttlMs: number, max: number): number {
    const now = Date.now();
    const expiresAt = now + ttlMs;
    this.ctx.storage.transactionSync(() => {
      this.ctx.storage.sql.exec("DELETE FROM step_ups WHERE expires_at <= ?", now);
      this.ctx.storage.sql.exec(
        "INSERT INTO step_ups (token_hash, user_id, created_at, expires_at) VALUES (?, ?, ?, ?)",
        tokenHash,
        userId,
        now,
        expiresAt
      );
      this.ctx.storage.sql.exec(
        `DELETE FROM step_ups WHERE user_id = ? AND token_hash NOT IN
           (SELECT token_hash FROM step_ups WHERE user_id = ? ORDER BY created_at DESC, token_hash LIMIT ?)`,
        userId,
        userId,
        max
      );
    });
    return expiresAt;
  }

  hasStepUp(userId: string, tokenHash: string | undefined): boolean {
    if (!tokenHash) return false;
    return (
      this.ctx.storage.sql
        .exec("SELECT 1 FROM step_ups WHERE token_hash = ? AND user_id = ? AND expires_at > ?", tokenHash, userId, Date.now())
        .toArray().length > 0
    );
  }

  useStepUp(userId: string, tokenHash: string | undefined): boolean {
    if (!tokenHash) return false;
    return (
      this.ctx.storage.sql
        .exec(
          "DELETE FROM step_ups WHERE token_hash = ? AND user_id = ? AND expires_at > ? RETURNING token_hash",
          tokenHash,
          userId,
          Date.now()
        )
        .toArray().length > 0
    );
  }

  reserveImage(userId: string, imageKey: string, bytes: number): ImageReservation {
    return this.ctx.storage.transactionSync((): ImageReservation => {
      if (this.userRefusal(userId) === "deleted_user") return "deleted_user";
      const now = Date.now();
      this.ctx.storage.sql.exec("DELETE FROM user_images WHERE deleted_at IS NOT NULL AND deleted_at <= ?", now - 86_400_000);
      const held = this.ctx.storage.sql
        .exec("SELECT COUNT(*) AS n, COALESCE(SUM(bytes), 0) AS b FROM user_images WHERE user_id = ? AND deleted_at IS NULL", userId)
        .one();
      const today = this.ctx.storage.sql
        .exec("SELECT COUNT(*) AS n FROM user_images WHERE user_id = ? AND created_at > ?", userId, now - 86_400_000)
        .one().n as number;
      if (today >= IMAGE_UPLOADS_PER_DAY) return "rate_limited";
      if ((held.n as number) >= MAX_IMAGES_PER_USER) return "too_many";
      if ((held.b as number) + bytes > MAX_IMAGE_BYTES_PER_USER) return "too_large";
      this.ctx.storage.sql.exec(
        "INSERT INTO user_images (image_key, user_id, bytes, created_at) VALUES (?, ?, ?, ?)",
        imageKey,
        userId,
        bytes,
        now
      );
      return "ok";
    });
  }

  dropImage(userId: string, imageKey: string): boolean {
    const rows = this.ctx.storage.sql
      .exec(
        "UPDATE user_images SET deleted_at = ? WHERE image_key = ? AND user_id = ? AND deleted_at IS NULL RETURNING image_key",
        Date.now(),
        imageKey,
        userId
      )
      .toArray();
    return rows.length > 0;
  }

  takeImages(userId: string): string[] {
    return this.ctx.storage.sql
      .exec("UPDATE user_images SET deleted_at = ? WHERE user_id = ? AND deleted_at IS NULL RETURNING image_key", Date.now(), userId)
      .toArray()
      .map((row) => row.image_key as string);
  }

  lockOrg(orgId: string, holder: string): boolean {
    const now = Date.now();
    return (
      this.ctx.storage.sql
        .exec(
          `INSERT INTO org_locks (org_id, holder, expires_at) VALUES (?, ?, ?)
           ON CONFLICT (org_id) DO UPDATE SET holder = excluded.holder, expires_at = excluded.expires_at
           WHERE org_locks.expires_at <= ? OR org_locks.holder = excluded.holder
           RETURNING org_id`,
          orgId,
          holder,
          now + ORG_LOCK_MS,
          now
        )
        .toArray().length > 0
    );
  }

  unlockOrg(orgId: string, holder: string): void {
    this.ctx.storage.sql.exec("DELETE FROM org_locks WHERE org_id = ? AND holder = ?", orgId, holder);
  }

  onboarding(userId: string): Record<string, string> {
    const done: Record<string, string> = {};
    for (const row of this.ctx.storage.sql.exec(
      "SELECT page_id, done_at FROM onboarding_done WHERE user_id = ? ORDER BY done_at, page_id",
      userId
    )) {
      done[row.page_id as string] = new Date(row.done_at as number).toISOString();
    }
    return done;
  }

  markOnboarding(userId: string, pageIds: readonly string[]): Record<string, string> | undefined {
    const recorded = this.ctx.storage.transactionSync(() => {
      const held = new Set(
        this.ctx.storage.sql.exec("SELECT page_id FROM onboarding_done WHERE user_id = ?", userId).toArray().map((r) => r.page_id as string)
      );
      const fresh = [...new Set(pageIds)].filter((id) => !held.has(id));
      if (held.size + fresh.length > MAX_ONBOARDING_PAGES) return false;
      const now = Date.now();
      for (const pageId of fresh) {
        this.ctx.storage.sql.exec("INSERT INTO onboarding_done (user_id, page_id, done_at) VALUES (?, ?, ?)", userId, pageId, now);
      }
      return true;
    });
    return recorded ? this.onboarding(userId) : undefined;
  }

  registerPluginKey(userId: string, key: string, deviceId: string | null, stepUpHash?: string): PluginKeyRegistration {
    return this.ctx.storage.transactionSync((): PluginKeyRegistration => {
      const [row] = this.ctx.storage.sql.exec("SELECT user_id, revoked_at FROM plugin_keys WHERE key = ?", key).toArray();
      if (row) {
        if (row.user_id !== userId) return "key_taken";
        return row.revoked_at === null ? "registered" : "key_revoked";
      }
      if (this.userRefusal(userId) === "deleted_user") return "deleted_user";
      const now = Date.now();
      const today = this.ctx.storage.sql
        .exec("SELECT COUNT(*) AS n FROM plugin_keys WHERE user_id = ? AND created_at > ?", userId, now - 86_400_000)
        .one().n as number;
      if (today >= PLUGIN_KEYS_PER_DAY) return "rate_limited";
      if (!this.useStepUp(userId, stepUpHash)) return "step_up_required";
      this.ctx.storage.sql.exec(
        "INSERT INTO plugin_keys (key, user_id, device_id, created_at) VALUES (?, ?, ?, ?)",
        key,
        userId,
        deviceId,
        now
      );
      return "registered";
    });
  }

  async pluginKey(key: string, viewerId: string): Promise<PluginKeyLookup | undefined> {
    const [row] = this.ctx.storage.sql.exec("SELECT user_id, created_at, revoked_at FROM plugin_keys WHERE key = ?", key).toArray();
    if (!row) return undefined;
    const username = this.username(row.user_id as string);
    const mine = row.user_id === viewerId;
    const revoked = row.revoked_at !== null;
    if (!mine && !revoked && username === null) return undefined;
    return {
      key,
      username,
      mine,
      revoked,
      verified: !revoked && username !== null,
      fingerprint: await pluginKeyFingerprint(key),
      firstSeen: row.created_at as number,
      revokedAt: row.revoked_at as number | null
    };
  }

  pluginKeyDevice(key: string, userId: string): string | null {
    const [row] = this.ctx.storage.sql
      .exec("SELECT device_id FROM plugin_keys WHERE key = ? AND user_id = ? AND revoked_at IS NULL", key, userId)
      .toArray();
    return (row?.device_id as string | null | undefined) ?? null;
  }

  async pluginKeys(userId: string, since?: number): Promise<PluginKeyRow[]> {
    const rows = this.ctx.storage.sql
      .exec(
        `SELECT key, device_id, created_at, revoked_at FROM plugin_keys WHERE user_id = ?
           AND (? IS NULL OR created_at > ? OR revoked_at > ?) ORDER BY created_at, key`,
        userId,
        since ?? null,
        since ?? null,
        since ?? null
      )
      .toArray();
    return Promise.all(
      rows.map(async (row) => ({
        key: row.key as string,
        fingerprint: await pluginKeyFingerprint(row.key as string),
        deviceId: row.device_id as string | null,
        createdAt: row.created_at as number,
        revokedAt: row.revoked_at as number | null
      }))
    );
  }

  revokePluginKey(userId: string, key: string): boolean {
    const [row] = this.ctx.storage.sql.exec("SELECT user_id FROM plugin_keys WHERE key = ?", key).toArray();
    if (row?.user_id !== userId) return false;
    this.ctx.storage.sql.exec("UPDATE plugin_keys SET revoked_at = COALESCE(revoked_at, ?) WHERE key = ?", Date.now(), key);
    return true;
  }

  list(): DirectoryUser[] {
    const onboarding = new Map<string, string[]>();
    for (const row of this.ctx.storage.sql.exec("SELECT user_id, page_id FROM onboarding_done ORDER BY done_at, page_id")) {
      const done = onboarding.get(row.user_id as string) ?? [];
      done.push(row.page_id as string);
      onboarding.set(row.user_id as string, done);
    }
    const badges = new Map<string, UserBadge[]>();
    for (const row of this.ctx.storage.sql.exec("SELECT * FROM user_badges ORDER BY granted_at, badge_id")) {
      const userId = row.user_id as string;
      const held = badges.get(userId) ?? [];
      held.push({ id: row.badge_id as string, grantedAt: row.granted_at as number, note: row.note as string | null });
      badges.set(userId, held);
    }
    return [
      ...this.ctx.storage.sql.exec(
        `SELECT u.*, n.username,
          (SELECT c.org_id FROM org_creations c
           LEFT JOIN organizations o ON o.org_id = c.org_id
           WHERE c.user_id = u.user_id AND o.deleted_at IS NULL
           ORDER BY c.created_at ASC, c.org_id ASC LIMIT 1) AS created_org_id
         FROM users u
         LEFT JOIN usernames n ON n.user_id = u.user_id AND n.retired_at IS NULL
         ORDER BY u.created_at`
      )
    ].map((row) => {
      const first = row.first_name as string | null;
      const last = row.last_name as string | null;
      return {
        userId: row.user_id as string,
        userNumber: row.user_number as number,
        email: row.email as string | null,
        name: fullName(first, last),
        firstName: first,
        lastName: last,
        profilePictureUrl: row.profile_picture_url as string | null,
        joinedAt: row.created_at as string,
        updatedAt: row.updated_at as string,
        deletedAt: row.deleted_at as string | null,
        username: row.username as string | null,
        firstClaimedAt: row.first_claimed_at === null ? null : new Date(row.first_claimed_at as number).toISOString(),
        badges: badges.get(row.user_id as string) ?? [],
        onboardingDone: onboarding.get(row.user_id as string) ?? [],
        createdOrgId: row.created_org_id as string | null
      };
    });
  }

  upsertOrganization(org: WorkOsOrganization): boolean {
    const cursor = this.ctx.storage.sql.exec(
      `INSERT INTO organizations (org_id, name, external_id, domains, created_at, updated_at, recorded_at)
       VALUES (?, ?, ?, ?, ?, ?, ?)
       ON CONFLICT (org_id) DO UPDATE SET
         name = excluded.name, external_id = excluded.external_id, domains = excluded.domains,
         created_at = excluded.created_at, updated_at = excluded.updated_at, recorded_at = excluded.recorded_at
       WHERE organizations.deleted_at IS NULL AND excluded.updated_at >= organizations.updated_at`,
      org.id,
      org.name,
      org.external_id,
      JSON.stringify(org.domains),
      org.created_at,
      org.updated_at,
      Date.now()
    );
    return cursor.rowsWritten > 0;
  }

  removeOrganization(org: WorkOsOrganization, deletedAt: string): void {
    this.ctx.storage.sql.exec(
      `INSERT INTO organizations (org_id, created_at, updated_at, deleted_at, recorded_at)
       VALUES (?, ?, ?, ?, ?)
       ON CONFLICT (org_id) DO UPDATE SET
         name = NULL, external_id = NULL, domains = '[]',
         deleted_at = excluded.deleted_at, recorded_at = excluded.recorded_at`,
      org.id,
      org.created_at,
      org.updated_at,
      deletedAt,
      Date.now()
    );
  }

  upsertMembership(membership: WorkOsMembership): boolean {
    const cursor = this.ctx.storage.sql.exec(
      `INSERT INTO organization_memberships (membership_id, org_id, user_id, role, status, created_at, updated_at, recorded_at)
       VALUES (?, ?, ?, ?, ?, ?, ?, ?)
       ON CONFLICT (membership_id) DO UPDATE SET
         role = excluded.role, status = excluded.status, created_at = excluded.created_at,
         updated_at = excluded.updated_at, recorded_at = excluded.recorded_at
       WHERE organization_memberships.deleted_at IS NULL AND excluded.updated_at >= organization_memberships.updated_at`,
      membership.id,
      membership.organization_id,
      membership.user_id,
      membership.role,
      membership.status,
      membership.created_at,
      membership.updated_at,
      Date.now()
    );
    return cursor.rowsWritten > 0;
  }

  removeMembership(membership: WorkOsMembership, deletedAt: string): void {
    this.ctx.storage.sql.exec(
      `INSERT INTO organization_memberships (membership_id, org_id, user_id, role, status, created_at, updated_at, deleted_at, recorded_at)
       VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
       ON CONFLICT (membership_id) DO UPDATE SET
         deleted_at = excluded.deleted_at, recorded_at = excluded.recorded_at`,
      membership.id,
      membership.organization_id,
      membership.user_id,
      membership.role,
      membership.status,
      membership.created_at,
      membership.updated_at,
      deletedAt,
      Date.now()
    );
  }

  listOrganizations(): DirectoryOrganization[] {
    const members = new Map<string, OrganizationMember[]>();
    for (const row of this.ctx.storage.sql.exec(
      `SELECT m.*, u.user_number, u.email, u.first_name, u.last_name, u.profile_picture_url
       FROM organization_memberships m LEFT JOIN users u ON u.user_id = m.user_id
       WHERE m.deleted_at IS NULL AND u.deleted_at IS NULL
       ORDER BY m.created_at, m.membership_id`
    )) {
      const orgId = row.org_id as string;
      const held = members.get(orgId) ?? [];
      held.push({
        membershipId: row.membership_id as string,
        userId: row.user_id as string,
        userNumber: row.user_number as number | null,
        email: row.email as string | null,
        name: fullName(row.first_name as string | null, row.last_name as string | null),
        profilePictureUrl: row.profile_picture_url as string | null,
        role: row.role as string | null,
        status: row.status as string,
        joinedAt: row.created_at as string
      });
      members.set(orgId, held);
    }
    return [
      ...this.ctx.storage.sql.exec(
        `SELECT o.*, c.user_id AS created_by FROM organizations o
         LEFT JOIN org_creations c ON c.org_id = o.org_id
         ORDER BY o.created_at, o.org_id`
      )
    ].map((row) => {
      const held = row.deleted_at === null ? (members.get(row.org_id as string) ?? []) : [];
      return {
        orgId: row.org_id as string,
        name: row.name as string | null,
        externalId: row.external_id as string | null,
        domains: JSON.parse(row.domains as string) as string[],
        createdAt: row.created_at as string,
        updatedAt: row.updated_at as string,
        deletedAt: row.deleted_at as string | null,
        createdBy: row.created_by as string | null,
        memberCount: held.filter((m) => m.status === "active").length,
        members: held
      };
    });
  }

  orgMembershipStatus(orgId: string, userId: string): OrgMembershipStatus {
    const [org] = this.ctx.storage.sql
      .exec("SELECT deleted_at FROM organizations WHERE org_id = ?", orgId)
      .toArray();
    const [anyMember] = this.ctx.storage.sql
      .exec("SELECT 1 AS ok FROM organization_memberships WHERE org_id = ? LIMIT 1", orgId)
      .toArray();
    const [member] = this.ctx.storage.sql
      .exec(
        `SELECT role, status, deleted_at FROM organization_memberships
         WHERE org_id = ? AND user_id = ?
         ORDER BY (deleted_at IS NOT NULL) ASC, updated_at DESC, recorded_at DESC
         LIMIT 1`,
        orgId,
        userId
      )
      .toArray();
    return {
      orgKnown: org !== undefined,
      orgDeleted: org !== undefined && org.deleted_at !== null,
      memberRole: (member?.role as string | null | undefined) ?? null,
      memberStatus: (member?.status as string | null | undefined) ?? null,
      memberDeleted: member !== undefined && member.deleted_at !== null,
      anyMembersRecorded: anyMember !== undefined
    };
  }

  orgNames(orgIds: readonly string[]): Record<string, string> {
    const names: Record<string, string> = {};
    for (const orgId of new Set(orgIds)) {
      const [row] = this.ctx.storage.sql
        .exec("SELECT name FROM organizations WHERE org_id = ? AND deleted_at IS NULL AND name IS NOT NULL", orgId)
        .toArray();
      if (row?.name) names[orgId] = row.name as string;
    }
    return names;
  }

  orgMemberIds(orgId: string): string[] {
    return [
      ...this.ctx.storage.sql.exec("SELECT DISTINCT user_id FROM organization_memberships WHERE org_id = ?", orgId)
    ].map((row) => row.user_id as string);
  }
}

export const userDirectoryStub = (env: Pick<Env, "USER_DIRECTORY">) =>
  env.USER_DIRECTORY ? env.USER_DIRECTORY.get(env.USER_DIRECTORY.idFromName(USER_DIRECTORY_NAME)) : undefined;

/** Invoke a `UserDirectory` DO RPC with DO-boundary transient disconnect
 * handling and explicit replay safety (fresh stub retry on safe reads,
 * single-attempt 503 + grouped warning on writes). */
export const callUserDirectory = <R>(
  env: Pick<Env, "USER_DIRECTORY">,
  call: (directory: DurableObjectStub<UserDirectory>) => R,
  options: { readonly safeToRetry: boolean }
): Promise<Awaited<R>> =>
  callDurableObjectRpc(
    () => {
      const stub = userDirectoryStub(env);
      if (!stub) throw new Error("USER_DIRECTORY binding unavailable");
      return stub;
    },
    call,
    options
  );

// ── webhook signature ───────────────────────────────────────────────────────

/** How far a webhook's signed timestamp may drift (the WorkOS SDK default). */
export const WORKOS_SIGNATURE_TOLERANCE_MS = 180_000;

const hex = (bytes: ArrayBuffer): string =>
  [...new Uint8Array(bytes)].map((b) => b.toString(16).padStart(2, "0")).join("");

const timingSafeEqual = (a: string, b: string): boolean => {
  if (a.length !== b.length) return false;
  let diff = 0;
  for (let i = 0; i < a.length; i++) diff |= a.charCodeAt(i) ^ b.charCodeAt(i);
  return diff === 0;
};

export const signWorkOsPayload = async (secret: string, timestampMs: number, payload: string): Promise<string> => {
  const key = await crypto.subtle.importKey(
    "raw",
    new TextEncoder().encode(secret),
    { name: "HMAC", hash: "SHA-256" },
    false,
    ["sign"]
  );
  return hex(await crypto.subtle.sign("HMAC", key, new TextEncoder().encode(`${timestampMs}.${payload}`)));
};

export const verifyWorkOsSignature = async (
  secret: string,
  header: string | null,
  payload: string,
  nowMs = Date.now()
): Promise<boolean> => {
  if (!header) return false;
  let timestamp: number | undefined;
  let signature: string | undefined;
  for (const part of header.split(",")) {
    const [key, value] = part.trim().split("=", 2);
    if (key === "t" && value) timestamp = Number(value);
    if (key === "v1" && value) signature = value;
  }
  if (!timestamp || !Number.isFinite(timestamp) || !signature) return false;
  if (Math.abs(nowMs - timestamp) > WORKOS_SIGNATURE_TOLERANCE_MS) return false;
  return timingSafeEqual(signature, await signWorkOsPayload(secret, timestamp, payload));
};

const MAX_WEBHOOK_BODY = 256 * 1024;

const isObject = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

const optionalString = (value: unknown): string | null => (typeof value === "string" && value ? value : null);

const parseUser = (data: unknown): WorkOsUser | undefined => {
  if (!isObject(data)) return undefined;
  const { id, email, created_at, updated_at } = data;
  if (typeof id !== "string" || !id.startsWith("user_")) return undefined;
  if (typeof email !== "string" || typeof created_at !== "string" || typeof updated_at !== "string") return undefined;
  return {
    id,
    email,
    first_name: optionalString(data.first_name),
    last_name: optionalString(data.last_name),
    profile_picture_url: optionalString(data.profile_picture_url),
    created_at,
    updated_at
  };
};

const parseOrganization = (data: unknown): WorkOsOrganization | undefined => {
  if (!isObject(data)) return undefined;
  const { id, name, domains, created_at, updated_at } = data;
  if (typeof id !== "string" || !id.startsWith("org_")) return undefined;
  if (typeof name !== "string" || typeof created_at !== "string" || typeof updated_at !== "string") return undefined;
  return {
    id,
    name,
    external_id: optionalString(data.external_id),
    domains: Array.isArray(domains)
      ? domains.flatMap((d: unknown) => (isObject(d) && typeof d.domain === "string" ? [d.domain] : []))
      : [],
    created_at,
    updated_at
  };
};

const parseMembership = (data: unknown): WorkOsMembership | undefined => {
  if (!isObject(data)) return undefined;
  const { id, organization_id, user_id, role, status, created_at, updated_at } = data;
  if (typeof id !== "string" || !id.startsWith("om_")) return undefined;
  if (typeof organization_id !== "string" || !organization_id.startsWith("org_")) return undefined;
  if (typeof user_id !== "string" || !user_id.startsWith("user_")) return undefined;
  if (typeof status !== "string" || typeof created_at !== "string" || typeof updated_at !== "string") return undefined;
  return {
    id,
    organization_id,
    user_id,
    role: isObject(role) ? optionalString(role.slug) : null,
    status,
    created_at,
    updated_at
  };
};

const csvField = (value: string | null): string =>
  value === null ? "" : /[",\n]/.test(value) ? `"${value.replace(/"/g, '""')}"` : value;

const csvResponse = (filename: string, header: string, rows: readonly (readonly (string | null)[])[]): Response =>
  new Response(`${[header, ...rows.map((row) => row.map(csvField).join(","))].join("\n")}\n`, {
    headers: {
      "content-type": "text/csv; charset=utf-8",
      "content-disposition": `attachment; filename="${filename}"`
    }
  });

const BADGE_ID_RE = /^[a-z0-9][a-z0-9-]{0,63}$/;
const USER_ID_RE = /^user_[A-Za-z0-9]{1,64}$/;
const MAX_BADGE_USERS = 5000;

const readJson = async (request: Request): Promise<Record<string, unknown> | undefined> => {
  try {
    const body: unknown = await request.json();
    return isObject(body) ? body : undefined;
  } catch {
    return undefined;
  }
};

const optionalText = (value: unknown, max: number): string | null | false =>
  value === undefined || value === null ? null : typeof value === "string" && value.length <= max ? value || null : false;

const earnedBadgeError = (id: string): Response =>
  jsonError(409, "earned_badge", `${id} is earned: never defined, nor granted to "all" (earned-badges.ts).`);

const handleBadgeRoute = async (
  request: Request,
  env: Env,
  action: string
): Promise<Response> => {
  if (action === "") {
    if (request.method === "GET") {
      return json({ badges: await callUserDirectory(env, (d) => d.listBadges(), { safeToRetry: true }) });
    }
    if (request.method !== "POST") return jsonError(405, "method_not_allowed", "GET or POST only.");
    const body = await readJson(request);
    const description = optionalText(body?.description, 500);
    const icon = optionalText(body?.icon, 64);
    if (
      !body ||
      typeof body.id !== "string" ||
      !BADGE_ID_RE.test(body.id) ||
      typeof body.name !== "string" ||
      !body.name.trim() ||
      body.name.length > 80 ||
      description === false ||
      icon === false
    ) {
      return jsonError(400, "bad_request", "Expected {id (a-z, 0-9, -), name, description?, icon?}.");
    }
    if (isEarnedBadge(body.id)) return earnedBadgeError(body.id);
    const badgeInput = { id: body.id, name: body.name.trim(), description, icon };
    return json(await callUserDirectory(env, (d) => d.defineBadge(badgeInput), { safeToRetry: false }));
  }
  if (action !== "grant" && action !== "revoke") return jsonError(404, "not_found", "Not found.");
  if (request.method !== "POST") return jsonError(405, "method_not_allowed", "POST only.");
  const body = await readJson(request);
  const note = optionalText(body?.note, 500);
  const userIds = body?.userIds;
  const validIds =
    Array.isArray(userIds) &&
    userIds.length > 0 &&
    userIds.length <= MAX_BADGE_USERS &&
    userIds.every((id) => typeof id === "string" && USER_ID_RE.test(id));
  if (
    !body ||
    typeof body.badgeId !== "string" ||
    !BADGE_ID_RE.test(body.badgeId) ||
    note === false ||
    !(validIds || (action === "grant" && userIds === "all"))
  ) {
    return jsonError(
      400,
      "bad_request",
      `Expected {badgeId, userIds (1–${MAX_BADGE_USERS} user ids${action === "grant" ? ' or "all"' : ""})${action === "grant" ? ", note?" : ""}}.`
    );
  }
  const badgeId = body.badgeId;
  const ids = userIds === "all" ? "all" : [...new Set(userIds as string[])];
  if (action === "revoke") {
    return json({
      revoked: await callUserDirectory(env, (d) => d.revokeBadge(badgeId, ids as string[]), { safeToRetry: false })
    });
  }
  if (isEarnedBadge(badgeId)) {
    if (ids === "all") return earnedBadgeError(badgeId);
    return json({
      granted: await callUserDirectory(env, (d) => d.restoreEarnedBadge(badgeId, ids), { safeToRetry: false })
    });
  }
  const granted = await callUserDirectory(env, (d) => d.grantBadge(badgeId, ids, note), { safeToRetry: false });
  if (granted === undefined) return jsonError(404, "unknown_badge", "Define the badge first (POST /admin/badges).");
  return json({ granted });
};

const handleUsernameAdminRoute = async (
  request: Request,
  env: Env,
  action: string
): Promise<Response> => {
  if (action !== "set" && action !== "clear" && action !== "face") return jsonError(404, "not_found", "Not found.");
  if (request.method !== "POST") return jsonError(405, "method_not_allowed", "POST only.");
  const body = await readJson(request);
  const userId = body?.userId;
  if (typeof userId !== "string" || !USER_ID_RE.test(userId)) return jsonError(400, "bad_request", "Expected {userId, …}.");
  if (action === "face") {
    const scene: unknown = body?.scene ?? null;
    const holo: unknown = body?.holo ?? null;
    if (scene !== null && !(typeof scene === "number" && Number.isInteger(scene) && scene >= 0 && scene < CARD_SCENES))
      return jsonError(400, "bad_request", `Expected scene: null or 0–${CARD_SCENES - 1}.`);
    if (holo !== null && !(HOLOS as readonly unknown[]).includes(holo))
      return jsonError(400, "bad_request", `Expected holo: null or one of ${HOLOS.join(", ")}.`);
    const username = await callUserDirectory(
      env,
      (d) => d.setCardFace(userId, scene as number | null, holo as Holo | null),
      { safeToRetry: false }
    );
    if (username === undefined) return jsonError(404, "unknown_user", "That user isn't in the directory.");
    if (!username) return json({ username: null });
    await forgetCard(username);
    try {
      return json(await callUserDirectory(env, (d) => d.card(username), { safeToRetry: true }));
    } catch (err) {
      if (err instanceof TransientDurableObjectError) {
        throw new TransientDurableObjectError(err.cause, { safeToRetry: false, afterRetry: err.afterRetry });
      }
      if (err instanceof CloudflareInternalDurableObjectError) {
        throw new CloudflareInternalDurableObjectError(err.cause, { safeToRetry: false, afterRetry: err.afterRetry });
      }
      throw err;
    }
  }
  if (action === "clear") {
    const release = body?.release === true;
    const cleared = await callUserDirectory(env, (d) => d.clearUsername(userId, release), { safeToRetry: false });
    if (cleared) await forgetCard(cleared);
    return json({ cleared });
  }
  const username = foldUsername(body?.username);
  if (!username) return jsonError(400, "bad_request", "Expected {userId, username (3–20 letters, digits, _ or -)}.");
  const previous = await callUserDirectory(env, (d) => d.username(userId), { safeToRetry: true });
  const result = await callUserDirectory(env, (d) => d.setUsername(userId, username, CARD_SCENES), {
    safeToRetry: false
  });
  if (result.error === "unknown_user") return jsonError(404, result.error, "That user isn't in the directory.");
  if (result.error) return jsonError(409, result.error, "That username can't go to this user.");
  await Promise.all([forgetCard(username), previous && forgetCard(previous)]);
  return json(result.card);
};

export const handleUserDirectoryRoute = async (
  request: Request,
  env: Env,
  url: URL
): Promise<Response | undefined> => {
  const badgeAction =
    url.pathname === "/admin/badges" ? "" : url.pathname.startsWith("/admin/badges/") ? url.pathname.slice(14) : undefined;
  const usernameAction = url.pathname.startsWith("/admin/usernames/") ? url.pathname.slice(17) : undefined;
  if (
    url.pathname === "/admin/users" ||
    url.pathname === "/admin/organizations" ||
    badgeAction !== undefined ||
    usernameAction !== undefined
  ) {
    if (!env.ADMIN_TOKEN) return json({ error: "not_found" }, 404);
    if (!(await adminAuthorized(request, env.ADMIN_TOKEN))) {
      return jsonError(401, "unauthenticated", "Admin token required.");
    }
    if (!env.USER_DIRECTORY) return jsonError(503, "unavailable", "The user directory isn't set up on this server.");
    if (badgeAction !== undefined) return handleBadgeRoute(request, env, badgeAction);
    if (usernameAction !== undefined) return handleUsernameAdminRoute(request, env, usernameAction);
    if (request.method !== "GET") return jsonError(405, "method_not_allowed", "GET only.");
    const csv = url.searchParams.get("format") === "csv";
    if (url.pathname === "/admin/organizations") {
      const organizations = await callUserDirectory(env, (d) => d.listOrganizations(), { safeToRetry: true });
      if (!csv) return json({ count: organizations.length, organizations });
      return csvResponse(
        "zeron-organizations.csv",
        "org_id,name,external_id,domains,member_count,members,created_at,updated_at,deleted_at,created_by",
        organizations.map((o) => [
          o.orgId,
          o.name,
          o.externalId,
          o.domains.join(";") || null,
          String(o.memberCount),
          o.members
            .filter((m) => m.status === "active")
            .map((m) => m.email ?? m.userId)
            .join(";") || null,
          o.createdAt,
          o.updatedAt,
          o.deletedAt,
          o.createdBy
        ])
      );
    }
    const users = await callUserDirectory(env, (d) => d.list(), { safeToRetry: true });
    if (!csv) return json({ count: users.length, users });
    return csvResponse(
      "zeron-users.csv",
      "user_number,user_id,email,name,first_name,last_name,profile_picture_url,joined_at,updated_at,deleted_at,badges,username,created_org_id,onboarding_done",
      users.map((u) => [
        String(u.userNumber),
        u.userId,
        u.email,
        u.name,
        u.firstName,
        u.lastName,
        u.profilePictureUrl,
        u.joinedAt,
        u.updatedAt,
        u.deletedAt,
        u.badges.map((b) => b.id).join(";") || null,
        u.username,
        u.createdOrgId,
        u.onboardingDone.join(";") || null
      ])
    );
  }

  if (url.pathname !== "/workos/webhook") return undefined;
  if (request.method !== "POST") return jsonError(405, "method_not_allowed", "POST only.");
  const directory = userDirectoryStub(env);
  if (!env.WORKOS_WEBHOOK_SECRET || !directory) {
    return jsonError(503, "unavailable", "WorkOS webhooks aren't set up on this server.");
  }
  const payload = await request.text();
  if (payload.length > MAX_WEBHOOK_BODY) return jsonError(413, "too_large", "Body too large.");
  if (!(await verifyWorkOsSignature(env.WORKOS_WEBHOOK_SECRET, request.headers.get("workos-signature"), payload))) {
    return jsonError(400, "bad_signature", "Signature check failed.");
  }
  let event: unknown;
  try {
    event = JSON.parse(payload);
  } catch {
    return jsonError(400, "bad_request", "Body must be JSON.");
  }
  if (!isObject(event) || typeof event.event !== "string") {
    return jsonError(400, "bad_request", "Body must be a WorkOS event.");
  }
  const eventId = event.id;
  const deletedAt = typeof event.created_at === "string" ? event.created_at : new Date().toISOString();
  const apply = async (write: () => Promise<boolean | void>): Promise<Response> => {
    try {
      return json({ received: true, applied: (await write()) ?? true });
    } catch (e) {
      console.error("users: applying a webhook failed", eventId, String(e));
      return jsonError(503, "unavailable", "Try again.");
    }
  };
  switch (event.event) {
    case "user.created":
    case "user.updated":
    case "user.deleted": {
      const user = parseUser(event.data);
      if (!user) return jsonError(400, "bad_request", "Event data must be a WorkOS user.");
      if (event.event !== "user.deleted") return apply(() => directory.upsert(user));
      return apply(async () => {
        const photoKey = await directory.photoKey(user.id);
        const images = await directory.takeImages(user.id);
        const username = await directory.remove(user, deletedAt);
        if (username) await forgetCard(username);
        await deleteUserBlobs(env, user.id, photoKey, images);
        // A user deleted straight from the WorkOS dashboard still gets their
        // chats, devices and credentials purged; for deletions we started this
        // finds the run already recorded and does nothing.
        await ensureAccountPurge(env, {
          userId: user.id,
          orgIds: [],
          source: "workos",
          requestedBy: "workos:user.deleted",
          email: user.email
        });
      });
    }
    case "organization.created":
    case "organization.updated":
    case "organization.deleted": {
      const org = parseOrganization(event.data);
      if (!org) return jsonError(400, "bad_request", "Event data must be a WorkOS organization.");
      return apply(async () => {
        if (event.event === "organization.deleted") {
          await directory.removeOrganization(org, deletedAt);
          await orgRoomStub(env, org.id)?.purgeOrg();
          return;
        }
        return directory.upsertOrganization(org);
      });
    }
    case "organization_membership.created":
    case "organization_membership.updated":
    case "organization_membership.deleted": {
      const membership = parseMembership(event.data);
      if (!membership) return jsonError(400, "bad_request", "Event data must be a WorkOS organization membership.");
      return apply(async () => {
        if (event.event === "organization_membership.deleted") {
          await directory.removeMembership(membership, deletedAt);
          await orgRoomStub(env, membership.organization_id)?.onMemberRevoked(membership.user_id);
          return;
        }
        const applied = await directory.upsertMembership(membership);
        if (applied) {
          if (membership.status === "active") {
            await orgRoomStub(env, membership.organization_id)?.clearRevocation(membership.user_id);
          } else {
            await orgRoomStub(env, membership.organization_id)?.onMemberRevoked(membership.user_id);
          }
        }
        return applied;
      });
    }
    default:
      return json({ received: true });
  }
};
