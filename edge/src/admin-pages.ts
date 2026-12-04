/**
 * Zeron Admin Pages domain layer and HTTP API (`/api/pages/*`, `/pages-kit/v1/*`)
 * served exclusively on `admin.zeron.sh` (and `admin-staging.zeron.sh`, `admin.localhost`).
 *
 * Metadata, version history, and audit trail live in D1 (`ERRORS_DB`,
 * `migrations/0002_pages.sql`). Content-addressed HTML blobs and uploaded
 * assets live in R2 (`BLOBS`) under `admin-pages/blobs/<sha256>.html` and
 * `admin-pages/assets/<assetId>`.
 *
 * All queries and mutations are exported so `admin-mcp.ts` uses the exact same
 * logic as the web dashboard.
 */
import {
  checkAdminCsrf,
  resolveAdminAuth,
  signCookiePayload,
  signingSecret,
  verifyCookiePayload,
  type AdminActor
} from "./admin-auth";
import { AdminSchemaNotReadyError, assertAdminHardeningSchemaReady } from "./admin-schema";
import type { Env } from "./env";
import { servePagesKit } from "./pages-kit";

export const MAX_PAGE_HTML_BYTES = 3_500_000;
export const MAX_ASSET_BYTES = 3_000_000;
export const DEFAULT_MAX_GET_HTML_BYTES = 200_000;

export const ALLOWED_ASSET_MIME_TYPES = new Set([
  "image/png",
  "image/jpeg",
  "image/gif",
  "image/webp",
  "image/avif",
  "image/svg+xml",
  "video/mp4",
  "video/webm"
]);

const RESERVED_SLUGS = new Set([
  "kit",
  "a",
  "r",
  "api",
  "health",
  "robots.txt",
  "favicon.ico",
  "sitemap.xml",
  "pages",
  "pages-kit",
  "errors",
  "admin",
  "auth",
  "mcp"
]);

export type PageVisibility = "private" | "public";
export type PageSort = "updated" | "created" | "title" | "versions";

export interface PageAuthorRef {
  readonly userId: string;
  readonly email: string;
  readonly name: string | null;
}

export interface AdminPageSummary {
  readonly id: string;
  readonly slug: string;
  readonly title: string;
  readonly description: string | null;
  readonly visibility: PageVisibility;
  readonly createdBy: PageAuthorRef;
  readonly updatedBy: PageAuthorRef;
  readonly currentVersion: number;
  readonly currentHash: string;
  readonly currentSizeBytes: number;
  readonly createdAt: number;
  readonly updatedAt: number;
  readonly adminUrl: string;
  readonly publicUrl: string | null;
}

export interface AdminPageVersion {
  readonly pageId: string;
  readonly version: number;
  readonly title: string;
  readonly description: string | null;
  readonly note: string | null;
  readonly contentHash: string;
  readonly sizeBytes: number;
  readonly createdBy: PageAuthorRef;
  readonly createdAt: number;
  readonly isCurrent: boolean;
}

export interface AdminPageAuditEntry {
  readonly id: string;
  readonly pageId: string;
  readonly version: number | null;
  readonly action: string;
  readonly actor: PageAuthorRef;
  readonly detail: Record<string, unknown> | null;
  readonly createdAt: number;
}

export interface PagesListResponse {
  readonly pages: readonly AdminPageSummary[];
  readonly total: number;
  readonly publicCount: number;
  readonly privateCount: number;
  readonly totalVersions: number;
  readonly limit: number;
  readonly offset: number;
  readonly authors: readonly { readonly email: string; readonly name: string | null; readonly count: number }[];
}

export interface PageDetailResponse {
  readonly page: AdminPageSummary;
  readonly versions: readonly AdminPageVersion[];
  readonly audit: readonly AdminPageAuditEntry[];
  readonly html?: string;
  readonly htmlVersion?: number;
  readonly htmlTruncated?: boolean;
  readonly htmlTotalBytes?: number;
}

interface PageRow {
  id: string;
  slug: string;
  title: string;
  description: string | null;
  visibility: string;
  created_by_id: string;
  created_by_email: string;
  created_by_name: string | null;
  updated_by_id: string;
  updated_by_email: string;
  updated_by_name: string | null;
  current_version: number;
  current_hash: string;
  current_size_bytes: number;
  created_at: number;
  updated_at: number;
  deleted_at: number | null;
}

interface VersionRow {
  page_id: string;
  version: number;
  title: string;
  description: string | null;
  note: string | null;
  content_hash: string;
  size_bytes: number;
  created_by_id: string;
  created_by_email: string;
  created_by_name: string | null;
  created_at: number;
}

interface AuditRow {
  id: string;
  page_id: string;
  version: number | null;
  action: string;
  actor_id: string;
  actor_email: string;
  actor_name: string | null;
  detail_json: string | null;
  created_at: number;
}

const json = (value: unknown, status = 200): Response =>
  new Response(JSON.stringify(value), {
    status,
    headers: { "content-type": "application/json; charset=utf-8", "cache-control": "no-store" }
  });

/** Map the current admin or public URL to its paired public pages origin. */
export const publicPagesOrigin = (url: URL): string => {
  const host = url.hostname.toLowerCase();
  const portSuffix = url.port ? `:${url.port}` : "";
  if (host === "admin.zeron.sh" || host === "pages.zeron.sh") return "https://pages.zeron.sh";
  if (host === "admin-staging.zeron.sh" || host === "pages-staging.zeron.sh") {
    return "https://pages-staging.zeron.sh";
  }
  if (host === "admin.localhost" || host === "pages.localhost") {
    return `${url.protocol}//pages.localhost${portSuffix}`;
  }
  if (host.startsWith("admin.") && host.endsWith(".localhost")) {
    return `${url.protocol}//pages.${host.slice("admin.".length)}${portSuffix}`;
  }
  if (host.startsWith("pages.") && host.endsWith(".localhost")) {
    return `${url.protocol}//${host}${portSuffix}`;
  }
  return "https://pages.zeron.sh";
};

const randomHex = (bytes: number): string => {
  const buf = new Uint8Array(bytes);
  crypto.getRandomValues(buf);
  return Array.from(buf, (b) => b.toString(16).padStart(2, "0")).join("");
};

const sha256Hex = async (bytes: Uint8Array): Promise<string> => {
  const copy = new Uint8Array(bytes.byteLength);
  copy.set(bytes);
  const digest = await crypto.subtle.digest("SHA-256", copy);
  return Array.from(new Uint8Array(digest), (b) => b.toString(16).padStart(2, "0")).join("");
};

export const pageBlobKey = (hash: string): string => `admin-pages/blobs/${hash}.html`;
export const pageAssetKey = (assetId: string): string => `admin-pages/assets/${assetId}`;

/** Normalize a caller-provided slug or derive one from a title. */
export const normalizeSlug = (raw: string): string => {
  const cleaned = raw
    .normalize("NFKD")
    .replace(/[\u0300-\u036f]/g, "")
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 64)
    .replace(/-+$/g, "");
  return cleaned;
};

/** Extract a page ID or slug from a raw ID, slug, `/pages/<slug>` path, or full URL. */
export const parsePageRef = (raw: string): string => {
  const trimmed = raw.trim();
  if (!trimmed) return "";
  if (trimmed.startsWith("http://") || trimmed.startsWith("https://")) {
    try {
      const u = new URL(trimmed);
      const parts = u.pathname.split("/").filter(Boolean);
      if (parts[0] === "pages" && parts[1]) return decodeURIComponent(parts[1]);
      if (parts[0] === "r" && parts[1]) return decodeURIComponent(parts[1]);
      if (parts[0]) return decodeURIComponent(parts[0]);
    } catch {
      return trimmed;
    }
  }
  if (trimmed.startsWith("/pages/")) {
    return trimmed.slice("/pages/".length).split(/[/?#]/)[0] ?? "";
  }
  return trimmed.replace(/^\/+|\/+$/g, "");
};

const toSummary = (row: PageRow, url: URL): AdminPageSummary => {
  const visibility: PageVisibility = row.visibility === "public" ? "public" : "private";
  const pubOrigin = publicPagesOrigin(url);
  return {
    id: row.id,
    slug: row.slug,
    title: row.title,
    description: row.description,
    visibility,
    createdBy: {
      userId: row.created_by_id,
      email: row.created_by_email,
      name: row.created_by_name
    },
    updatedBy: {
      userId: row.updated_by_id,
      email: row.updated_by_email,
      name: row.updated_by_name
    },
    currentVersion: row.current_version,
    currentHash: row.current_hash,
    currentSizeBytes: row.current_size_bytes,
    createdAt: row.created_at,
    updatedAt: row.updated_at,
    adminUrl: `${url.origin}/pages/${encodeURIComponent(row.slug)}`,
    publicUrl: visibility === "public" ? `${pubOrigin}/${encodeURIComponent(row.slug)}` : null
  };
};

const toVersion = (row: VersionRow, currentVersion: number): AdminPageVersion => ({
  pageId: row.page_id,
  version: row.version,
  title: row.title,
  description: row.description,
  note: row.note,
  contentHash: row.content_hash,
  sizeBytes: row.size_bytes,
  createdBy: {
    userId: row.created_by_id,
    email: row.created_by_email,
    name: row.created_by_name
  },
  createdAt: row.created_at,
  isCurrent: row.version === currentVersion
});

const toAudit = (row: AuditRow): AdminPageAuditEntry => {
  let detail: Record<string, unknown> | null = null;
  if (row.detail_json) {
    try {
      const parsed = JSON.parse(row.detail_json);
      if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
        detail = parsed as Record<string, unknown>;
      }
    } catch {
      detail = null;
    }
  }
  return {
    id: row.id,
    pageId: row.page_id,
    version: row.version,
    action: row.action,
    actor: {
      userId: row.actor_id,
      email: row.actor_email,
      name: row.actor_name
    },
    detail,
    createdAt: row.created_at
  };
};

const findActivePageRow = async (db: D1Database, idOrSlug: string): Promise<PageRow | null> => {
  const ref = parsePageRef(idOrSlug);
  if (!ref) return null;
  return db
    .prepare("SELECT * FROM admin_pages WHERE deleted_at IS NULL AND (id = ?1 OR slug = ?1) LIMIT 1")
    .bind(ref)
    .first<PageRow>();
};

const isSlugTaken = async (db: D1Database, slug: string, excludeId?: string): Promise<boolean> => {
  const row = excludeId
    ? await db
        .prepare("SELECT id FROM admin_pages WHERE deleted_at IS NULL AND slug = ?1 AND id != ?2 LIMIT 1")
        .bind(slug, excludeId)
        .first<{ id: string }>()
    : await db
        .prepare("SELECT id FROM admin_pages WHERE deleted_at IS NULL AND slug = ?1 LIMIT 1")
        .bind(slug)
        .first<{ id: string }>();
  return Boolean(row);
};

const allocateDerivedSlug = async (db: D1Database, title: string): Promise<string> => {
  let base = normalizeSlug(title);
  if (!base || RESERVED_SLUGS.has(base)) {
    base = `page-${randomHex(3)}`;
  }
  if (!(await isSlugTaken(db, base))) return base;
  for (let i = 0; i < 6; i++) {
    const candidate = `${base.slice(0, 56)}-${randomHex(2)}`;
    if (!RESERVED_SLUGS.has(candidate) && !(await isSlugTaken(db, candidate))) {
      return candidate;
    }
  }
  return `page-${randomHex(5)}`;
};

interface AuditEntryInput {
  readonly pageId: string;
  readonly version: number | null;
  readonly useLivePageVersion?: boolean;
  readonly action: string;
  readonly actor: AdminActor;
  readonly detail: Record<string, unknown> | null;
  readonly nowMs: number;
}

const buildAuditStmt = (db: D1Database, entry: AuditEntryInput): D1PreparedStatement =>
  db
    .prepare(
      `INSERT INTO admin_page_audit (id, page_id, version, action, actor_id, actor_email, actor_name, detail_json, created_at)
       VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)`
    )
    .bind(
      `aud_${randomHex(8)}`,
      entry.pageId,
      entry.version,
      entry.action,
      entry.actor.userId,
      entry.actor.email,
      entry.actor.name,
      entry.detail ? JSON.stringify(entry.detail) : null,
      entry.nowMs
    );

/**
 * Inserts one or more audit rows in ONE SQL statement gated on `changes() > 0` from the
 * immediately preceding guarded UPDATE statement in the same `db.batch(...)` transaction,
 * so a page mutation and its audit record commit atomically and a version/CAS conflict
 * never leaves a phantom audit entry.
 */
const buildConditionalAuditsStmt = (
  db: D1Database,
  entries: readonly AuditEntryInput[]
): D1PreparedStatement => {
  const selects: string[] = [];
  const binds: unknown[] = [];
  for (const entry of entries) {
    const base = binds.length;
    if (entry.useLivePageVersion) {
      binds.push(
        `aud_${randomHex(8)}`,
        entry.pageId,
        entry.action,
        entry.actor.userId,
        entry.actor.email,
        entry.actor.name,
        entry.detail ? JSON.stringify(entry.detail) : null,
        entry.nowMs
      );
      selects.push(
        `SELECT ?${base + 1}, ?${base + 2}, (SELECT current_version FROM admin_pages WHERE id = ?${base + 2}), ?${base + 3}, ?${base + 4}, ?${base + 5}, ?${base + 6}, ?${base + 7}, ?${base + 8} WHERE changes() > 0`
      );
    } else {
      binds.push(
        `aud_${randomHex(8)}`,
        entry.pageId,
        entry.version,
        entry.action,
        entry.actor.userId,
        entry.actor.email,
        entry.actor.name,
        entry.detail ? JSON.stringify(entry.detail) : null,
        entry.nowMs
      );
      selects.push(
        `SELECT ?${base + 1}, ?${base + 2}, ?${base + 3}, ?${base + 4}, ?${base + 5}, ?${base + 6}, ?${base + 7}, ?${base + 8}, ?${base + 9} WHERE changes() > 0`
      );
    }
  }
  return db
    .prepare(
      `INSERT INTO admin_page_audit (id, page_id, version, action, actor_id, actor_email, actor_name, detail_json, created_at)
       ${selects.join(" UNION ALL ")}`
    )
    .bind(...binds);
};

const truncateUtf8 = (input: string, maxBytes: number): { text: string; truncated: boolean; totalBytes: number } => {
  const enc = new TextEncoder();
  const bytes = enc.encode(input);
  if (bytes.byteLength <= maxBytes) {
    return { text: input, truncated: false, totalBytes: bytes.byteLength };
  }
  // Walk back from maxBytes so we never split a multibyte UTF-8 sequence.
  let end = Math.max(0, maxBytes);
  while (end > 0 && (bytes[end]! & 0xc0) === 0x80) end--;
  return {
    text: new TextDecoder("utf-8").decode(bytes.subarray(0, end)),
    truncated: true,
    totalBytes: bytes.byteLength
  };
};

/** List active pages with search, visibility/author filters, sorting, and aggregate counts. */
export const listPages = async (
  db: D1Database,
  url: URL,
  params: {
    readonly q?: string;
    readonly visibility?: string;
    readonly author?: string;
    readonly sort?: string;
    readonly limit?: number;
    readonly offset?: number;
  } = {}
): Promise<PagesListResponse> => {
  const limit = Math.min(100, Math.max(1, Math.floor(params.limit ?? 50)));
  const offset = Math.max(0, Math.floor(params.offset ?? 0));

  const where: string[] = ["deleted_at IS NULL"];
  const binds: unknown[] = [];

  const q = params.q?.trim();
  if (q) {
    const like = `%${q.toLowerCase()}%`;
    binds.push(like);
    const idx = binds.length;
    where.push(
      `(LOWER(title) LIKE ?${idx} OR LOWER(slug) LIKE ?${idx} OR LOWER(COALESCE(description, '')) LIKE ?${idx} OR LOWER(created_by_email) LIKE ?${idx} OR LOWER(COALESCE(created_by_name, '')) LIKE ?${idx})`
    );
  }

  if (params.visibility === "public" || params.visibility === "private") {
    binds.push(params.visibility);
    where.push(`visibility = ?${binds.length}`);
  }

  const author = params.author?.trim();
  if (author) {
    binds.push(author.toLowerCase());
    where.push(`LOWER(created_by_email) = ?${binds.length}`);
  }

  const orderBy = (() => {
    switch (params.sort) {
      case "created":
        return "created_at DESC, id DESC";
      case "title":
        return "LOWER(title) ASC, updated_at DESC";
      case "versions":
        return "current_version DESC, updated_at DESC";
      case "updated":
      default:
        return "updated_at DESC, id DESC";
    }
  })();

  const whereSql = where.join(" AND ");

  const [rowsRes, countRes, statsRes, authorsRes] = await Promise.all([
    db
      .prepare(`SELECT * FROM admin_pages WHERE ${whereSql} ORDER BY ${orderBy} LIMIT ?${binds.length + 1} OFFSET ?${binds.length + 2}`)
      .bind(...binds, limit, offset)
      .all<PageRow>(),
    db
      .prepare(`SELECT COUNT(*) AS cnt FROM admin_pages WHERE ${whereSql}`)
      .bind(...binds)
      .first<{ cnt: number }>(),
    db
      .prepare(
        `SELECT
           SUM(CASE WHEN visibility = 'public' THEN 1 ELSE 0 END) AS pub_cnt,
           SUM(CASE WHEN visibility != 'public' THEN 1 ELSE 0 END) AS priv_cnt,
           (SELECT COUNT(*) FROM admin_page_versions v JOIN admin_pages p ON p.id = v.page_id WHERE p.deleted_at IS NULL) AS ver_cnt
         FROM admin_pages
         WHERE deleted_at IS NULL`
      )
      .first<{ pub_cnt: number | null; priv_cnt: number | null; ver_cnt: number | null }>(),
    db
      .prepare(
        `SELECT created_by_email AS email, MAX(created_by_name) AS name, COUNT(*) AS count
         FROM admin_pages
         WHERE deleted_at IS NULL
         GROUP BY created_by_email
         ORDER BY count DESC, email ASC
         LIMIT 50`
      )
      .all<{ email: string; name: string | null; count: number }>()
  ]);

  return {
    pages: (rowsRes.results ?? []).map((row) => toSummary(row, url)),
    total: Number(countRes?.cnt ?? 0),
    publicCount: Number(statsRes?.pub_cnt ?? 0),
    privateCount: Number(statsRes?.priv_cnt ?? 0),
    totalVersions: Number(statsRes?.ver_cnt ?? 0),
    limit,
    offset,
    authors: (authorsRes.results ?? []).map((a) => ({
      email: a.email,
      name: a.name ?? null,
      count: Number(a.count)
    }))
  };
};

/** Fetch page metadata, full version history, audit trail, and optionally HTML source. */
export const getPageDetail = async (
  db: D1Database,
  blobs: R2Bucket,
  url: URL,
  idOrSlug: string,
  opts: { readonly version?: number; readonly includeHtml?: boolean; readonly maxHtmlBytes?: number } = {}
): Promise<PageDetailResponse | null> => {
  const row = await findActivePageRow(db, idOrSlug);
  if (!row) return null;

  const [versionsRes, auditRes] = await Promise.all([
    db
      .prepare("SELECT * FROM admin_page_versions WHERE page_id = ?1 ORDER BY version DESC LIMIT 100")
      .bind(row.id)
      .all<VersionRow>(),
    db
      .prepare("SELECT * FROM admin_page_audit WHERE page_id = ?1 ORDER BY created_at DESC LIMIT 50")
      .bind(row.id)
      .all<AuditRow>()
  ]);

  const versions = (versionsRes.results ?? []).map((v) => toVersion(v, row.current_version));
  const audit = (auditRes.results ?? []).map(toAudit);
  const base: PageDetailResponse = {
    page: toSummary(row, url),
    versions,
    audit
  };

  if (!opts.includeHtml) return base;

  const targetVersion = opts.version ?? row.current_version;
  const targetVerRow =
    targetVersion === row.current_version
      ? { content_hash: row.current_hash, version: row.current_version }
      : await db
          .prepare("SELECT content_hash, version FROM admin_page_versions WHERE page_id = ?1 AND version = ?2 LIMIT 1")
          .bind(row.id, targetVersion)
          .first<{ content_hash: string; version: number }>();

  if (!targetVerRow) return base;

  const blob = await blobs.get(pageBlobKey(targetVerRow.content_hash));
  if (!blob) return base;

  const rawHtml = await blob.text();
  const maxBytes = Math.min(MAX_PAGE_HTML_BYTES, Math.max(1024, opts.maxHtmlBytes ?? DEFAULT_MAX_GET_HTML_BYTES));
  const { text, truncated, totalBytes } = truncateUtf8(rawHtml, maxBytes);

  return {
    ...base,
    html: text,
    htmlVersion: targetVerRow.version,
    htmlTruncated: truncated,
    htmlTotalBytes: totalBytes
  };
};

const ASSET_URL_PATTERN =
  /(?:https?:\/\/[a-z0-9.-]+(?::\d+)?)?(?:\/a\/|\/api\/pages\/assets\/)(as_[a-f0-9]{12,32})\b/gi;

export const extractReferencedAssetIds = (html: string): string[] => {
  const found = new Set<string>();
  ASSET_URL_PATTERN.lastIndex = 0;
  let match: RegExpExecArray | null;
  while ((match = ASSET_URL_PATTERN.exec(html)) !== null) {
    if (match[1]) found.add(match[1].toLowerCase());
  }
  return Array.from(found);
};

const buildVersionAssetLinkStmts = (
  db: D1Database,
  pageId: string,
  version: number,
  html: string,
  nowMs: number,
  options?: { readonly expectedContentHash?: string; readonly expectedVisibility?: string }
): D1PreparedStatement[] => {
  const assetIds = extractReferencedAssetIds(html);
  return assetIds.map((assetId) => {
    const binds: unknown[] = [pageId, version, assetId, nowMs];
    let extraPredicates = "";
    if (options?.expectedContentHash) {
      binds.push(options.expectedContentHash);
      extraPredicates += ` AND v.content_hash = ?${binds.length}`;
    }
    if (options?.expectedVisibility) {
      binds.push(options.expectedVisibility);
      extraPredicates += ` AND p.visibility = ?${binds.length}`;
    }
    return db
      .prepare(
        `INSERT OR IGNORE INTO admin_page_version_assets (page_id, version, asset_id, created_at)
         SELECT ?1, ?2, ?3, ?4
         WHERE EXISTS (
           SELECT 1 FROM admin_page_versions v
           JOIN admin_pages p ON p.id = v.page_id
           WHERE v.page_id = ?1
             AND v.version = ?2
             AND p.deleted_at IS NULL${extraPredicates}
         )`
      )
      .bind(...binds);
  });
};

interface AdminAssetPreviewPayload {
  readonly v: 1;
  readonly typ: "admin_asset_preview";
  readonly assetId: string;
  readonly pageId: string;
  readonly exp: number;
}

const ASSET_PREVIEW_TTL_SECONDS = 5 * 60;

const rewriteAdminPreviewAssetUrls = async (
  html: string,
  pageId: string,
  url: URL,
  secret: string | undefined,
  nowMs: number
): Promise<string> => {
  if (!secret) return html;
  const assetIds = extractReferencedAssetIds(html);
  if (assetIds.length === 0) return html;

  const tokens = new Map<string, string>();
  await Promise.all(
    assetIds.map(async (assetId) => {
      const payload: AdminAssetPreviewPayload = {
        v: 1,
        typ: "admin_asset_preview",
        assetId,
        pageId,
        exp: nowMs + ASSET_PREVIEW_TTL_SECONDS * 1000
      };
      tokens.set(assetId, await signCookiePayload(secret, payload, "admin_asset_preview"));
    })
  );

  const publicOrigins = new Set([publicPagesOrigin(url).toLowerCase(), "https://pages.zeron.sh"]);
  const rewritePattern =
    /(https?:\/\/[a-z0-9.-]+(?::\d+)?)?(\/a\/|\/api\/pages\/assets\/)(as_[a-f0-9]{12,32})\b/gi;
  return html.replace(rewritePattern, (full, origin: string | undefined, pathPrefix: string, rawId: string) => {
    const lowerOrigin = origin?.toLowerCase();
    if (
      lowerOrigin &&
      !publicOrigins.has(lowerOrigin) &&
      lowerOrigin !== url.origin.toLowerCase()
    ) {
      return full;
    }
    const assetId = rawId.toLowerCase();
    const token = tokens.get(assetId);
    if (!token) return full;
    void pathPrefix;
    return `${url.origin}/api/pages/assets/${assetId}?token=${encodeURIComponent(token)}`;
  });
};

/** Create a new page or publish a new immutable version of an existing page. */
export const publishPage = async (
  db: D1Database,
  blobs: R2Bucket,
  url: URL,
  actor: AdminActor,
  input: {
    readonly pageId?: string | null;
    readonly slug?: string | null;
    readonly title: string;
    readonly description?: string | null;
    readonly html: string;
    readonly note?: string | null;
    readonly visibility?: string | null;
  },
  nowMs = Date.now()
): Promise<
  | { readonly ok: true; readonly page: AdminPageSummary; readonly version: number; readonly unchanged: boolean; readonly created: boolean }
  | { readonly ok: false; readonly error: string; readonly message: string; readonly status: number }
> => {
  const title = input.title.trim();
  if (!title) {
    return { ok: false, error: "invalid_title", message: "title is required.", status: 400 };
  }
  if (title.length > 200) {
    return { ok: false, error: "invalid_title", message: "title must be 200 characters or fewer.", status: 400 };
  }

  const description = input.description !== undefined && input.description !== null ? input.description.trim().slice(0, 500) || null : undefined;
  const note = input.note !== undefined && input.note !== null ? input.note.trim().slice(0, 500) || null : null;

  if (input.visibility !== undefined && input.visibility !== null && input.visibility !== "private" && input.visibility !== "public") {
    return { ok: false, error: "invalid_visibility", message: "visibility must be 'private' or 'public'.", status: 400 };
  }
  const requestedVisibility: PageVisibility | undefined =
    input.visibility === "public" || input.visibility === "private" ? input.visibility : undefined;

  if (typeof input.html !== "string" || input.html.trim().length === 0) {
    return { ok: false, error: "invalid_html", message: "html must be a non-empty HTML string.", status: 400 };
  }

  const htmlBytes = new TextEncoder().encode(input.html);
  if (htmlBytes.byteLength > MAX_PAGE_HTML_BYTES) {
    return {
      ok: false,
      error: "html_too_large",
      message: `HTML exceeds the ${MAX_PAGE_HTML_BYTES.toLocaleString()} byte limit (got ${htmlBytes.byteLength.toLocaleString()} bytes).`,
      status: 413
    };
  }

  const hash = await sha256Hex(htmlBytes);
  try {
    await assertAdminHardeningSchemaReady(db);
  } catch (err) {
    return {
      ok: false,
      error: "schema_not_ready",
      message: err instanceof AdminSchemaNotReadyError ? err.message : "Database schema is not ready.",
      status: 503
    };
  }

  // Update existing page
  const existingRef = input.pageId?.trim();
  if (existingRef) {
    const existing = await findActivePageRow(db, existingRef);
    if (!existing) {
      return { ok: false, error: "not_found", message: `Page '${existingRef}' was not found.`, status: 404 };
    }

    const hasRequestedSlug = input.slug !== undefined && input.slug !== null && input.slug.trim().length > 0;
    let requestedSlug: string | undefined;
    if (hasRequestedSlug) {
      const normalized = normalizeSlug(input.slug!);
      if (!normalized || RESERVED_SLUGS.has(normalized)) {
        return { ok: false, error: "invalid_slug", message: "slug must contain URL-safe letters/numbers and cannot be a reserved path.", status: 400 };
      }
      if (normalized !== existing.slug && (await isSlugTaken(db, normalized, existing.id))) {
        return { ok: false, error: "slug_taken", message: `Slug '${normalized}' is already used by another page.`, status: 409 };
      }
      requestedSlug = normalized;
    }

    const hasRequestedDescription = input.description !== undefined;
    const requestedDescription = hasRequestedDescription ? (description ?? null) : undefined;

    // Idempotent no-op if HTML bytes are identical.
    // Only write explicitly supplied metadata columns so concurrent slug/description/visibility
    // PATCHes are never overwritten by stale values from the initial read.
    if (hash === existing.current_hash) {
      const visibilityChanged = requestedVisibility !== undefined && requestedVisibility !== existing.visibility;
      const titleChanged = title !== existing.title;
      const descriptionChanged = hasRequestedDescription && requestedDescription !== existing.description;
      const slugChanged = hasRequestedSlug && requestedSlug !== existing.slug;
      const metaChanged = titleChanged || descriptionChanged || slugChanged || visibilityChanged;

      if (metaChanged) {
        const setClauses: string[] = [];
        const bindValues: unknown[] = [];
        const addSet = (col: string, val: unknown) => {
          bindValues.push(val);
          setClauses.push(`${col} = ?${bindValues.length}`);
        };
        addSet("title", title);
        if (hasRequestedDescription) addSet("description", requestedDescription);
        if (hasRequestedSlug) addSet("slug", requestedSlug);
        if (requestedVisibility !== undefined) addSet("visibility", requestedVisibility);
        addSet("updated_by_id", actor.userId);
        addSet("updated_by_email", actor.email);
        addSet("updated_by_name", actor.name);
        addSet("updated_at", nowMs);
        bindValues.push(existing.id, existing.current_version, existing.current_hash);
        const idIdx = bindValues.length - 2;
        const verIdx = bindValues.length - 1;
        const hashIdx = bindValues.length;
        let casGuardSql = "";
        // CAS all supplied metadata columns against the observed row using SQLite null-safe IS
        // so concurrent metadata/visibility edits are never overwritten without an accurate audit.
        bindValues.push(existing.title);
        casGuardSql += `\n               AND title IS ?${bindValues.length}`;
        if (hasRequestedDescription) {
          bindValues.push(existing.description);
          casGuardSql += `\n               AND description IS ?${bindValues.length}`;
        }
        if (hasRequestedSlug) {
          bindValues.push(existing.slug);
          casGuardSql += `\n               AND slug IS ?${bindValues.length}`;
        }
        if (requestedVisibility !== undefined) {
          bindValues.push(existing.visibility);
          casGuardSql += `\n               AND visibility = ?${bindValues.length}`;
        }

        const auditEntries: AuditEntryInput[] = [];
        if (visibilityChanged && requestedVisibility) {
          auditEntries.push({
            pageId: existing.id,
            version: existing.current_version,
            action: "set_visibility",
            actor,
            detail: { from: existing.visibility, to: requestedVisibility },
            nowMs
          });
        }
        if (titleChanged || descriptionChanged || slugChanged) {
          auditEntries.push({
            pageId: existing.id,
            version: existing.current_version,
            action: "update_meta",
            actor,
            detail: {
              ...(titleChanged ? { title } : {}),
              ...(descriptionChanged ? { description: requestedDescription } : {}),
              ...(slugChanged ? { slug: requestedSlug } : {})
            },
            nowMs
          });
        }

        // Bind unchanged-content metadata/visibility updates strictly to the observed version,
        // content hash, and metadata/visibility values, returning the exact updated row atomically
        // alongside its conditional audit entries so a subsequent publish cannot mix versions in the response.
        const updateStmt = db
          .prepare(
            `UPDATE admin_pages
             SET ${setClauses.join(", ")}
             WHERE id = ?${idIdx}
               AND deleted_at IS NULL
               AND current_version = ?${verIdx}
               AND current_hash = ?${hashIdx}${casGuardSql}
             RETURNING *`
          )
          .bind(...bindValues);
        let batchResults: D1Result[];
        try {
          batchResults = await db.batch([
            updateStmt,
            ...(auditEntries.length > 0 ? [buildConditionalAuditsStmt(db, auditEntries)] : [])
          ]);
        } catch (err) {
          const errMsg = err instanceof Error ? err.message : String(err);
          if (/UNIQUE constraint failed:.*admin_pages\.slug/i.test(errMsg)) {
            return {
              ok: false,
              error: "slug_taken",
              message: `Slug '${requestedSlug ?? existing.slug}' is already used by another page.`,
              status: 409
            };
          }
          throw err;
        }
        const updatedRow = (batchResults[0]?.results?.[0] as PageRow | undefined) ?? null;

        if (!updatedRow) {
          const live = await findActivePageRow(db, existing.id);
          if (!live) {
            return { ok: false, error: "not_found", message: `Page '${existingRef}' was deleted.`, status: 404 };
          }
          return {
            ok: false,
            error: "version_conflict",
            message:
              "Page content or visibility changed concurrently during publish; metadata/visibility update was not applied to the newer state. Please retry.",
            status: 409
          };
        }

        return {
          ok: true,
          page: toSummary(updatedRow, url),
          version: updatedRow.current_version,
          unchanged: true,
          created: false
        };
      }

      // True no-op (unchanged content & metadata): verify the live row still matches the
      // version and content hash used for the unchanged decision so a concurrent replacement
      // is never reported as `unchanged: true`.
      const refreshed = await findActivePageRow(db, existing.id);
      if (!refreshed) {
        return { ok: false, error: "not_found", message: `Page '${existingRef}' was deleted.`, status: 404 };
      }
      if (refreshed.current_version !== existing.current_version || refreshed.current_hash !== hash) {
        return {
          ok: false,
          error: "version_conflict",
          message: "Page content changed concurrently during publish; please retry.",
          status: 409
        };
      }
      return { ok: true, page: toSummary(refreshed, url), version: refreshed.current_version, unchanged: true, created: false };
    }

    // Store new content-addressed HTML blob in R2 before updating D1
    await blobs.put(pageBlobKey(hash), htmlBytes, {
      httpMetadata: { contentType: "text/html; charset=utf-8" }
    });

    // If this content-changing publish initially observed a private page and did NOT request
    // public visibility, require the page to remain private through commit so a concurrent
    // version-pinned promotion of the prior version never exposes replacement draft HTML.
    const mustStayPrivate = requestedVisibility === undefined && existing.visibility === "private";

    // Allocate the next version and commit the version row, asset links, and live pointer
    // atomically in one D1 batch, retrying with a fresh MAX(version) allocation or observed
    // visibility if a concurrent publish/PATCH races before the batch commits.
    const MAX_VERSION_ALLOC_ATTEMPTS = 5;
    let committedVersion: number | null = null;
    for (let attempt = 0; attempt < MAX_VERSION_ALLOC_ATTEMPTS; attempt++) {
      const [maxRow, livePage] = await Promise.all([
        db
          .prepare("SELECT COALESCE(MAX(version), 0) AS max_ver FROM admin_page_versions WHERE page_id = ?1")
          .bind(existing.id)
          .first<{ max_ver: number }>(),
        findActivePageRow(db, existing.id)
      ]);
      if (!livePage) {
        return { ok: false, error: "not_found", message: `Page '${existingRef}' was deleted.`, status: 404 };
      }
      if (mustStayPrivate && livePage.visibility !== "private") {
        return {
          ok: false,
          error: "visibility_conflict",
          message:
            "Page became public concurrently during publish; review and retry with explicit visibility to avoid unintentionally exposing draft HTML.",
          status: 409
        };
      }
      const nextVersion = Number(maxRow?.max_ver ?? livePage.current_version) + 1;
      const guardedVisibility: string | undefined =
        requestedVisibility !== undefined ? livePage.visibility : mustStayPrivate ? "private" : undefined;

      // Only write `slug`, `description`, and `visibility` when explicitly supplied so concurrent
      // PATCH edits (e.g. renames, description edits, or unpublishes) during the R2 upload are preserved.
      const updateSet: string[] = [];
      const updateBinds: unknown[] = [];
      const addUpdate = (col: string, val: unknown) => {
        updateBinds.push(val);
        updateSet.push(`${col} = ?${updateBinds.length}`);
      };
      if (hasRequestedSlug) addUpdate("slug", requestedSlug);
      addUpdate("title", title);
      if (hasRequestedDescription) addUpdate("description", requestedDescription);
      if (requestedVisibility !== undefined) addUpdate("visibility", requestedVisibility);
      addUpdate("updated_by_id", actor.userId);
      addUpdate("updated_by_email", actor.email);
      addUpdate("updated_by_name", actor.name);
      addUpdate("current_version", nextVersion);
      addUpdate("current_hash", hash);
      addUpdate("current_size_bytes", htmlBytes.byteLength);
      addUpdate("updated_at", nowMs);
      updateBinds.push(existing.id);
      const updateIdIdx = updateBinds.length;
      let updateVisGuardSql = "";
      if (guardedVisibility !== undefined) {
        updateBinds.push(guardedVisibility);
        updateVisGuardSql = ` AND visibility = ?${updateBinds.length}`;
      }

      const updatePageStmt = db
        .prepare(
          `UPDATE admin_pages
           SET ${updateSet.join(", ")}
           WHERE id = ?${updateIdIdx} AND deleted_at IS NULL${updateVisGuardSql}`
        )
        .bind(...updateBinds);

      // Gate version insertion AND asset-link insertion on the exact same active-page and
      // observed-visibility predicates (plus content_hash on asset links) so a skipped publish
      // leaves both `admin_page_versions` and `admin_page_version_assets` completely untouched.
      const insertVersionBinds: unknown[] = hasRequestedDescription
        ? [
            existing.id,
            nextVersion,
            title,
            requestedDescription,
            note,
            hash,
            htmlBytes.byteLength,
            actor.userId,
            actor.email,
            actor.name,
            nowMs
          ]
        : [
            existing.id,
            nextVersion,
            title,
            note,
            hash,
            htmlBytes.byteLength,
            actor.userId,
            actor.email,
            actor.name,
            nowMs
          ];
      let insertVisGuardSql = "";
      if (guardedVisibility !== undefined) {
        insertVersionBinds.push(guardedVisibility);
        insertVisGuardSql = ` AND visibility = ?${insertVersionBinds.length}`;
      }
      const insertVersionStmt = hasRequestedDescription
        ? db
            .prepare(
              `INSERT INTO admin_page_versions
                 (page_id, version, title, description, note, content_hash, size_bytes, created_by_id, created_by_email, created_by_name, created_at)
               SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11
               FROM admin_pages
               WHERE id = ?1 AND deleted_at IS NULL${insertVisGuardSql}`
            )
            .bind(...insertVersionBinds)
        : db
            .prepare(
              `INSERT INTO admin_page_versions
                 (page_id, version, title, description, note, content_hash, size_bytes, created_by_id, created_by_email, created_by_name, created_at)
               SELECT ?1, ?2, ?3, description, ?4, ?5, ?6, ?7, ?8, ?9, ?10
               FROM admin_pages
               WHERE id = ?1 AND deleted_at IS NULL${insertVisGuardSql}`
            )
            .bind(...insertVersionBinds);

      const publishAuditStmt = buildConditionalAuditsStmt(db, [
        {
          pageId: existing.id,
          version: nextVersion,
          action: "publish",
          actor,
          detail: {
            note,
            sizeBytes: htmlBytes.byteLength,
            ...(requestedVisibility !== undefined && requestedVisibility !== livePage.visibility
              ? { visibility: requestedVisibility, fromVisibility: livePage.visibility }
              : {})
          },
          nowMs
        }
      ]);

      try {
        const publishBatch = await db.batch([
          insertVersionStmt,
          ...buildVersionAssetLinkStmts(db, existing.id, nextVersion, input.html, nowMs, {
            expectedContentHash: hash,
            ...(guardedVisibility !== undefined ? { expectedVisibility: guardedVisibility } : {})
          }),
          updatePageStmt,
          publishAuditStmt
        ]);
        const pageUpdateRes = publishBatch[publishBatch.length - 2];
        if ((pageUpdateRes?.meta?.changes ?? 0) === 0) {
          const liveAfter = await findActivePageRow(db, existing.id);
          if (!liveAfter) {
            return { ok: false, error: "not_found", message: `Page '${existingRef}' was deleted.`, status: 404 };
          }
          if (mustStayPrivate && liveAfter.visibility !== "private") {
            return {
              ok: false,
              error: "visibility_conflict",
              message:
                "Page became public concurrently during publish; review and retry with explicit visibility to avoid unintentionally exposing draft HTML.",
              status: 409
            };
          }
          if (
            requestedVisibility !== undefined &&
            liveAfter.visibility !== livePage.visibility &&
            attempt + 1 < MAX_VERSION_ALLOC_ATTEMPTS
          ) {
            continue;
          }
          return {
            ok: false,
            error: "version_conflict",
            message: "Page visibility changed concurrently during publish; please retry.",
            status: 409
          };
        }
        committedVersion = nextVersion;
        break;
      } catch (err) {
        const errMsg = err instanceof Error ? err.message : String(err);
        const isSlugConflict = /UNIQUE constraint failed:.*admin_pages\.slug/i.test(errMsg);
        if (isSlugConflict) {
          return {
            ok: false,
            error: "slug_conflict",
            message: `Another page already uses slug '${requestedSlug ?? existing.slug}'.`,
            status: 409
          };
        }
        const isVersionKeyCollision =
          /(UNIQUE|PRIMARY KEY) constraint failed/i.test(errMsg) &&
          /admin_page_versions|version|page_id/i.test(errMsg);
        if (isVersionKeyCollision && attempt + 1 < MAX_VERSION_ALLOC_ATTEMPTS) {
          continue;
        }
        if (isVersionKeyCollision) {
          return {
            ok: false,
            error: "version_conflict",
            message: "Concurrent publishes conflicted while allocating a version number; please retry.",
            status: 409
          };
        }
        throw err;
      }
    }

    if (committedVersion === null) {
      return {
        ok: false,
        error: "version_conflict",
        message: "Concurrent publishes conflicted while allocating a version number; please retry.",
        status: 409
      };
    }
    const nextVersion = committedVersion;

    const refreshed = await findActivePageRow(db, existing.id);
    if (!refreshed) {
      return { ok: false, error: "not_found", message: `Page '${existingRef}' was deleted.`, status: 404 };
    }
    return { ok: true, page: toSummary(refreshed, url), version: nextVersion, unchanged: false, created: false };
  }

  // Create new page
  let slug: string;
  if (input.slug !== undefined && input.slug !== null && input.slug.trim()) {
    const normalized = normalizeSlug(input.slug);
    if (!normalized || RESERVED_SLUGS.has(normalized)) {
      return { ok: false, error: "invalid_slug", message: "slug must contain URL-safe letters/numbers and cannot be a reserved path.", status: 400 };
    }
    if (await isSlugTaken(db, normalized)) {
      return { ok: false, error: "slug_taken", message: `Slug '${normalized}' is already used by another page.`, status: 409 };
    }
    slug = normalized;
  } else {
    slug = await allocateDerivedSlug(db, title);
  }

  const pageId = `pg_${randomHex(8)}`;
  const visibility: PageVisibility = requestedVisibility ?? "private";
  const finalDescription = description ?? null;

  await blobs.put(pageBlobKey(hash), htmlBytes, {
    httpMetadata: { contentType: "text/html; charset=utf-8" }
  });

  await db.batch([
    db
      .prepare(
        `INSERT INTO admin_pages
           (id, slug, title, description, visibility,
            created_by_id, created_by_email, created_by_name,
            updated_by_id, updated_by_email, updated_by_name,
            current_version, current_hash, current_size_bytes,
            created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 1, ?12, ?13, ?14, ?15)`
      )
      .bind(
        pageId,
        slug,
        title,
        finalDescription,
        visibility,
        actor.userId,
        actor.email,
        actor.name,
        actor.userId,
        actor.email,
        actor.name,
        hash,
        htmlBytes.byteLength,
        nowMs,
        nowMs
      ),
    db
      .prepare(
        `INSERT INTO admin_page_versions
           (page_id, version, title, description, note, content_hash, size_bytes, created_by_id, created_by_email, created_by_name, created_at)
         VALUES (?1, 1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)`
      )
      .bind(
        pageId,
        title,
        finalDescription,
        note,
        hash,
        htmlBytes.byteLength,
        actor.userId,
        actor.email,
        actor.name,
        nowMs
      ),
    ...buildVersionAssetLinkStmts(db, pageId, 1, input.html, nowMs),
    buildAuditStmt(db, {
      pageId,
      version: 1,
      action: "publish",
      actor,
      detail: { note, visibility, sizeBytes: htmlBytes.byteLength },
      nowMs
    })
  ]);

  const created = (await findActivePageRow(db, pageId))!;
  return { ok: true, page: toSummary(created, url), version: 1, unchanged: false, created: true };
};

/** Update page visibility (`private` ↔ `public`), title, description, or slug. */
export const updatePageSettings = async (
  db: D1Database,
  url: URL,
  actor: AdminActor,
  idOrSlug: string,
  patch: {
    readonly visibility?: unknown;
    readonly title?: unknown;
    readonly description?: unknown;
    readonly slug?: unknown;
    readonly expectedVersion?: unknown;
  },
  nowMs = Date.now()
): Promise<
  | { readonly ok: true; readonly page: AdminPageSummary }
  | { readonly ok: false; readonly error: string; readonly message: string; readonly status: number }
> => {
  const existing = await findActivePageRow(db, idOrSlug);
  if (!existing) {
    return { ok: false, error: "not_found", message: `Page '${idOrSlug}' was not found.`, status: 404 };
  }

  let expectedVersion: number | undefined;
  if (patch.expectedVersion !== undefined) {
    if (
      typeof patch.expectedVersion !== "number" ||
      !Number.isInteger(patch.expectedVersion) ||
      patch.expectedVersion < 1
    ) {
      return {
        ok: false,
        error: "invalid_expected_version",
        message: "expectedVersion must be a positive integer.",
        status: 400
      };
    }
    expectedVersion = patch.expectedVersion;
  }

  let requestedVisibility: PageVisibility | undefined;
  if (patch.visibility !== undefined) {
    if (patch.visibility !== "private" && patch.visibility !== "public") {
      return { ok: false, error: "invalid_visibility", message: "visibility must be 'private' or 'public'.", status: 400 };
    }
    requestedVisibility = patch.visibility;
  }

  // Require an explicit expectedVersion whenever making a page public so callers cannot
  // accidentally expose a newer unreviewed version by omitting the version pin.
  if (requestedVisibility === "public" && expectedVersion === undefined) {
    return {
      ok: false,
      error: "expected_version_required",
      message: "expectedVersion is required when setting page visibility to 'public'.",
      status: 400
    };
  }

  // Bind visibility/metadata updates strictly to the version the caller reviewed when supplied.
  if (expectedVersion !== undefined && existing.current_version !== expectedVersion) {
    return {
      ok: false,
      error: "version_conflict",
      message: `Page version changed (expected v${expectedVersion}, live is v${existing.current_version}). Review the latest version before making it public.`,
      status: 409
    };
  }

  let requestedTitle: string | undefined;
  if (patch.title !== undefined) {
    if (typeof patch.title !== "string" || !patch.title.trim() || patch.title.trim().length > 200) {
      return { ok: false, error: "invalid_title", message: "title must be a non-empty string (<= 200 chars).", status: 400 };
    }
    requestedTitle = patch.title.trim();
  }

  let hasRequestedDescription = false;
  let requestedDescription: string | null = null;
  if (patch.description !== undefined) {
    hasRequestedDescription = true;
    if (patch.description === null) {
      requestedDescription = null;
    } else if (typeof patch.description === "string") {
      requestedDescription = patch.description.trim().slice(0, 500) || null;
    } else {
      return { ok: false, error: "invalid_description", message: "description must be a string or null.", status: 400 };
    }
  }

  let requestedSlug: string | undefined;
  if (patch.slug !== undefined) {
    if (typeof patch.slug !== "string") {
      return { ok: false, error: "invalid_slug", message: "slug must be a string.", status: 400 };
    }
    const normalized = normalizeSlug(patch.slug);
    if (!normalized || RESERVED_SLUGS.has(normalized)) {
      return { ok: false, error: "invalid_slug", message: "slug must contain URL-safe letters/numbers and cannot be a reserved path.", status: 400 };
    }
    if (normalized !== existing.slug && (await isSlugTaken(db, normalized, existing.id))) {
      return { ok: false, error: "slug_taken", message: `Slug '${normalized}' is already used by another page.`, status: 409 };
    }
    requestedSlug = normalized;
  }

  // Compare-and-swap on observed visibility (and expectedVersion when supplied) with bounded
  // retry so an interleaved visibility flip can never be silently overwritten without an audit entry.
  let current = existing;
  for (let attempt = 0; attempt < 3; attempt++) {
    if (expectedVersion !== undefined && current.current_version !== expectedVersion) {
      return {
        ok: false,
        error: "version_conflict",
        message: `Page version changed (expected v${expectedVersion}, live is v${current.current_version}). Review the latest version before making it public.`,
        status: 409
      };
    }

    // Only include explicitly supplied fields in SET so concurrent PATCHes on disjoint fields
    // (e.g. visibility-only vs description-only) never overwrite each other from stale snapshots.
    const setClauses: string[] = [];
    const bindValues: unknown[] = [];
    const addAssignment = (col: string, val: unknown) => {
      bindValues.push(val);
      setClauses.push(`${col} = ?${bindValues.length}`);
    };

    const visibilityChanged = requestedVisibility !== undefined && requestedVisibility !== current.visibility;
    const titleChanged = requestedTitle !== undefined && requestedTitle !== current.title;
    const descriptionChanged = hasRequestedDescription && requestedDescription !== current.description;
    const slugChanged = requestedSlug !== undefined && requestedSlug !== current.slug;

    if (requestedVisibility !== undefined) addAssignment("visibility", requestedVisibility);
    if (requestedTitle !== undefined) addAssignment("title", requestedTitle);
    if (hasRequestedDescription) addAssignment("description", requestedDescription);
    if (requestedSlug !== undefined) addAssignment("slug", requestedSlug);

    if (setClauses.length === 0 || !(visibilityChanged || titleChanged || descriptionChanged || slugChanged)) {
      break;
    }

    addAssignment("updated_by_id", actor.userId);
    addAssignment("updated_by_email", actor.email);
    addAssignment("updated_by_name", actor.name);
    addAssignment("updated_at", nowMs);
    bindValues.push(current.id);
    const idParamIdx = bindValues.length;

    let extraGuardsSql = "";
    // Require current_version to match whenever promoting to public or when expectedVersion is supplied
    // so a concurrently published private replacement version can never become public inadvertently.
    const guardVersion =
      expectedVersion !== undefined
        ? expectedVersion
        : requestedVisibility === "public"
          ? current.current_version
          : undefined;
    if (guardVersion !== undefined) {
      bindValues.push(guardVersion);
      extraGuardsSql += ` AND current_version = ?${bindValues.length}`;
    }
    // CAS every supplied field (visibility, title, description, slug) against the observed row
    // using null-safe comparisons so concurrent edits are detected and accurately audited on retry.
    if (requestedVisibility !== undefined) {
      bindValues.push(current.visibility);
      extraGuardsSql += ` AND visibility = ?${bindValues.length}`;
    }
    if (requestedTitle !== undefined) {
      bindValues.push(current.title);
      extraGuardsSql += ` AND title IS ?${bindValues.length}`;
    }
    if (hasRequestedDescription) {
      bindValues.push(current.description);
      extraGuardsSql += ` AND description IS ?${bindValues.length}`;
    }
    if (requestedSlug !== undefined) {
      bindValues.push(current.slug);
      extraGuardsSql += ` AND slug IS ?${bindValues.length}`;
    }

    const auditEntries: AuditEntryInput[] = [];
    if (visibilityChanged && requestedVisibility) {
      auditEntries.push({
        pageId: current.id,
        version: current.current_version,
        useLivePageVersion: true,
        action: "set_visibility",
        actor,
        detail: { from: current.visibility, to: requestedVisibility },
        nowMs
      });
    }
    if (titleChanged || descriptionChanged || slugChanged) {
      auditEntries.push({
        pageId: current.id,
        version: current.current_version,
        useLivePageVersion: true,
        action: "update_meta",
        actor,
        detail: {
          ...(titleChanged ? { title: requestedTitle } : {}),
          ...(descriptionChanged ? { description: requestedDescription } : {}),
          ...(slugChanged ? { slug: requestedSlug } : {})
        },
        nowMs
      });
    }

    const updateStmt = db
      .prepare(
        `UPDATE admin_pages
         SET ${setClauses.join(", ")}
         WHERE id = ?${idParamIdx} AND deleted_at IS NULL${extraGuardsSql}`
      )
      .bind(...bindValues);
    let settingsBatch: D1Result[];
    try {
      settingsBatch = await db.batch([
        updateStmt,
        ...(auditEntries.length > 0 ? [buildConditionalAuditsStmt(db, auditEntries)] : [])
      ]);
    } catch (err) {
      const errMsg = err instanceof Error ? err.message : String(err);
      if (/UNIQUE constraint failed:.*admin_pages\.slug/i.test(errMsg)) {
        return {
          ok: false,
          error: "slug_taken",
          message: `Slug '${requestedSlug ?? current.slug}' is already used by another page.`,
          status: 409
        };
      }
      throw err;
    }
    const updateRes = settingsBatch[0];

    if ((updateRes?.meta?.changes ?? 0) === 0) {
      const live = await findActivePageRow(db, current.id);
      if (!live) {
        return { ok: false, error: "not_found", message: `Page '${idOrSlug}' was deleted.`, status: 404 };
      }
      if (guardVersion !== undefined && live.current_version !== guardVersion) {
        return {
          ok: false,
          error: "version_conflict",
          message: `Page version changed concurrently (expected v${guardVersion}, live is v${live.current_version}). Review the latest version before making it public.`,
          status: 409
        };
      }
      const suppliedFieldChanged =
        (requestedVisibility !== undefined && live.visibility !== current.visibility) ||
        (requestedTitle !== undefined && live.title !== current.title) ||
        (hasRequestedDescription && live.description !== current.description) ||
        (requestedSlug !== undefined && live.slug !== current.slug);
      if (suppliedFieldChanged && attempt < 2) {
        current = live;
        continue;
      }
      return {
        ok: false,
        error: "version_conflict",
        message: `Page changed concurrently while updating settings. Retry with fresh page metadata.`,
        status: 409
      };
    }
    break;
  }

  const refreshed = await findActivePageRow(db, existing.id);
  if (!refreshed) {
    return { ok: false, error: "not_found", message: `Page '${idOrSlug}' was deleted.`, status: 404 };
  }
  return { ok: true, page: toSummary(refreshed, url) };
};

/** Roll a page back to an earlier immutable version without losing history. */
export const rollbackPage = async (
  db: D1Database,
  url: URL,
  actor: AdminActor,
  idOrSlug: string,
  version: number,
  nowMs = Date.now(),
  blobs?: R2Bucket,
  options?: {
    readonly expectedVisibility?: unknown;
    readonly expectedCurrentVersion?: unknown;
  }
): Promise<
  | { readonly ok: true; readonly page: AdminPageSummary; readonly restoredVersion: number }
  | { readonly ok: false; readonly error: string; readonly message: string; readonly status: number }
> => {
  const existing = await findActivePageRow(db, idOrSlug);
  if (!existing) {
    return { ok: false, error: "not_found", message: `Page '${idOrSlug}' was not found.`, status: 404 };
  }
  if (!Number.isInteger(version) || version < 1) {
    return { ok: false, error: "invalid_version", message: "version must be a positive integer.", status: 400 };
  }

  let expectedVisibility: PageVisibility | undefined;
  if (options?.expectedVisibility !== undefined) {
    if (options.expectedVisibility !== "private" && options.expectedVisibility !== "public") {
      return {
        ok: false,
        error: "invalid_visibility",
        message: "expectedVisibility must be 'private' or 'public'.",
        status: 400
      };
    }
    expectedVisibility = options.expectedVisibility;
  }

  let expectedCurrentVersion: number | undefined;
  if (options?.expectedCurrentVersion !== undefined) {
    if (
      typeof options.expectedCurrentVersion !== "number" ||
      !Number.isInteger(options.expectedCurrentVersion) ||
      options.expectedCurrentVersion < 1
    ) {
      return {
        ok: false,
        error: "invalid_expected_version",
        message: "expectedCurrentVersion must be a positive integer.",
        status: 400
      };
    }
    expectedCurrentVersion = options.expectedCurrentVersion;
  }

  const target = await db
    .prepare("SELECT * FROM admin_page_versions WHERE page_id = ?1 AND version = ?2 LIMIT 1")
    .bind(existing.id, version)
    .first<VersionRow>();

  if (!target) {
    return { ok: false, error: "version_not_found", message: `Version v${version} was not found for this page.`, status: 404 };
  }

  try {
    await assertAdminHardeningSchemaReady(db);
  } catch (err) {
    return {
      ok: false,
      error: "schema_not_ready",
      message: err instanceof AdminSchemaNotReadyError ? err.message : "Database schema is not ready.",
      status: 503
    };
  }

  if (!blobs) {
    return {
      ok: false,
      error: "blobs_unavailable",
      message: "Page content storage (BLOBS) is not configured on this Worker.",
      status: 503
    };
  }

  // Always verify that the historical HTML object actually exists in R2 BEFORE switching the
  // live page version so a missing blob can never break a working page.
  const targetBlob = await blobs.get(pageBlobKey(target.content_hash));
  if (!targetBlob) {
    return {
      ok: false,
      error: "content_missing",
      message: `Version v${target.version} HTML content is missing from storage and cannot be restored.`,
      status: 404
    };
  }

  // Ensure legacy pre-migration versions have immutable versioned asset links populated
  // in the same atomic transaction that switches `current_version`, reusing the fetched R2 object.
  const assetLinkStmts: D1PreparedStatement[] = [];
  const existingVerAsset = await db
    .prepare("SELECT 1 AS found FROM admin_page_version_assets WHERE page_id = ?1 AND version = ?2 LIMIT 1")
    .bind(existing.id, target.version)
    .first<{ found: number }>();
  if (!existingVerAsset) {
    assetLinkStmts.push(...buildVersionAssetLinkStmts(db, existing.id, target.version, await targetBlob.text(), nowMs));
  }

  // Guard rollback by BOTH visibility (rejecting if the page was shared/made public after
  // rollback began) AND observed current_version (so concurrent rollbacks always audit the exact
  // version they replaced).
  let current = existing;
  for (let attempt = 0; attempt < 3; attempt++) {
    if (expectedVisibility !== undefined && current.visibility !== expectedVisibility) {
      return {
        ok: false,
        error: "visibility_conflict",
        message: `Page visibility changed (expected '${expectedVisibility}', live is '${current.visibility}'). Refresh and confirm before restoring v${target.version}.`,
        status: 409
      };
    }
    if (expectedCurrentVersion !== undefined && current.current_version !== expectedCurrentVersion) {
      return {
        ok: false,
        error: "version_conflict",
        message: `Page version changed (expected v${expectedCurrentVersion}, live is v${current.current_version}). Refresh before restoring v${target.version}.`,
        status: 409
      };
    }

    const rollbackStmts: D1PreparedStatement[] = [
      ...assetLinkStmts,
      db
        .prepare(
          `UPDATE admin_pages
           SET current_version = ?1, current_hash = ?2, current_size_bytes = ?3,
               title = ?4, description = ?5,
               updated_by_id = ?6, updated_by_email = ?7, updated_by_name = ?8, updated_at = ?9
           WHERE id = ?10 AND deleted_at IS NULL AND visibility = ?11 AND current_version = ?12`
        )
        .bind(
          target.version,
          target.content_hash,
          target.size_bytes,
          target.title,
          target.description,
          actor.userId,
          actor.email,
          actor.name,
          nowMs,
          current.id,
          current.visibility,
          current.current_version
        ),
      buildConditionalAuditsStmt(db, [
        {
          pageId: current.id,
          version: target.version,
          action: "rollback",
          actor,
          detail: { fromVersion: current.current_version, toVersion: target.version },
          nowMs
        }
      ])
    ];
    const results = await db.batch(rollbackStmts);
    const updateRes = results[rollbackStmts.length - 2];

    if ((updateRes?.meta?.changes ?? 0) === 1) {
      const refreshed = await findActivePageRow(db, current.id);
      if (!refreshed) {
        return { ok: false, error: "not_found", message: `Page '${idOrSlug}' was deleted.`, status: 404 };
      }
      return { ok: true, page: toSummary(refreshed, url), restoredVersion: target.version };
    }

    const live = await findActivePageRow(db, current.id);
    if (!live) {
      return { ok: false, error: "not_found", message: `Page '${idOrSlug}' was deleted.`, status: 404 };
    }
    if (live.visibility !== current.visibility || (expectedVisibility !== undefined && live.visibility !== expectedVisibility)) {
      return {
        ok: false,
        error: "visibility_conflict",
        message: `Page visibility changed concurrently to '${live.visibility}'. Refresh and confirm before restoring v${target.version}.`,
        status: 409
      };
    }
    if (expectedCurrentVersion !== undefined && live.current_version !== expectedCurrentVersion) {
      return {
        ok: false,
        error: "version_conflict",
        message: `Page version changed concurrently (expected v${expectedCurrentVersion}, live is v${live.current_version}). Refresh before restoring v${target.version}.`,
        status: 409
      };
    }
    if (live.current_version !== current.current_version && attempt < 2) {
      current = live;
      continue;
    }
    return {
      ok: false,
      error: "version_conflict",
      message: "Page changed concurrently while restoring version. Retry with fresh page metadata.",
      status: 409
    };
  }

  return {
    ok: false,
    error: "version_conflict",
    message: "Page changed concurrently while restoring version. Retry with fresh page metadata.",
    status: 409
  };
};

/** Soft-delete (unpublish) a page. Frees its slug immediately for reuse. */
export const deletePage = async (
  db: D1Database,
  actor: AdminActor,
  idOrSlug: string,
  nowMs = Date.now()
): Promise<
  | { readonly ok: true; readonly deletedId: string; readonly slug: string }
  | { readonly ok: false; readonly error: string; readonly message: string; readonly status: number }
> => {
  const existing = await findActivePageRow(db, idOrSlug);
  if (!existing) {
    return { ok: false, error: "not_found", message: `Page '${idOrSlug}' was not found.`, status: 404 };
  }

  const deleteBatch = await db.batch([
    db
      .prepare(
        `UPDATE admin_pages
         SET deleted_at = ?1, visibility = 'private',
             updated_by_id = ?2, updated_by_email = ?3, updated_by_name = ?4, updated_at = ?1
         WHERE id = ?5 AND deleted_at IS NULL`
      )
      .bind(nowMs, actor.userId, actor.email, actor.name, existing.id),
    buildConditionalAuditsStmt(db, [
      {
        pageId: existing.id,
        version: existing.current_version,
        action: "delete",
        actor,
        detail: { slug: existing.slug },
        nowMs
      }
    ])
  ]);
  if ((deleteBatch[0]?.meta?.changes ?? 0) === 0) {
    return { ok: false, error: "not_found", message: `Page '${idOrSlug}' was already deleted.`, status: 404 };
  }
  return { ok: true, deletedId: existing.id, slug: existing.slug };
};

const decodeBase64 = (b64: string): Uint8Array | undefined => {
  try {
    const cleaned = b64.replace(/^data:[^;]+;base64,/, "").replace(/\s+/g, "");
    const binary = atob(cleaned);
    const bytes = new Uint8Array(binary.length);
    for (let i = 0; i < binary.length; i++) bytes[i] = binary.charCodeAt(i);
    return bytes;
  } catch {
    return undefined;
  }
};

/** Upload a static image/video asset to R2, returning visibility-gated `pages.zeron.sh/a/<id>` and admin URLs. */
export const uploadPageAsset = async (
  db: D1Database,
  blobs: R2Bucket,
  url: URL,
  actor: AdminActor,
  input: { readonly contentType: string; readonly dataBase64: string; readonly pageId?: string | null },
  nowMs = Date.now()
): Promise<
  | {
      readonly ok: true;
      readonly assetId: string;
      readonly url: string;
      readonly adminUrl: string;
      readonly contentType: string;
      readonly sizeBytes: number;
    }
  | { readonly ok: false; readonly error: string; readonly message: string; readonly status: number }
> => {
  const ct = input.contentType.trim().toLowerCase().split(";")[0] ?? "";
  if (!ALLOWED_ASSET_MIME_TYPES.has(ct)) {
    return {
      ok: false,
      error: "unsupported_media_type",
      message: `Unsupported contentType '${ct}'. Allowed: ${Array.from(ALLOWED_ASSET_MIME_TYPES).join(", ")}.`,
      status: 400
    };
  }

  const bytes = decodeBase64(input.dataBase64);
  if (!bytes || bytes.byteLength === 0) {
    return { ok: false, error: "invalid_base64", message: "dataBase64 must be valid non-empty base64.", status: 400 };
  }
  if (bytes.byteLength > MAX_ASSET_BYTES) {
    return {
      ok: false,
      error: "asset_too_large",
      message: `Asset exceeds the ${MAX_ASSET_BYTES.toLocaleString()} byte limit (got ${bytes.byteLength.toLocaleString()} bytes).`,
      status: 413
    };
  }

  let linkedPageId: string | null = null;
  if (input.pageId && input.pageId.trim()) {
    const page = await findActivePageRow(db, input.pageId.trim());
    if (!page) {
      return { ok: false, error: "not_found", message: `Page '${input.pageId.trim()}' was not found.`, status: 404 };
    }
    linkedPageId = page.id;
  }

  try {
    await assertAdminHardeningSchemaReady(db);
  } catch (err) {
    return {
      ok: false,
      error: "schema_not_ready",
      message: err instanceof AdminSchemaNotReadyError ? err.message : "Database schema is not ready.",
      status: 503
    };
  }
  const assetId = `as_${randomHex(10)}`;
  const key = pageAssetKey(assetId);
  await blobs.put(key, bytes, { httpMetadata: { contentType: ct } });

  // Stage uploaded assets privately in admin_page_assets ONLY; never attach them to a live
  // page version at upload time. Public serving grants in admin_page_version_assets are created
  // exclusively by publishPage/rollbackPage when a published version actually references the asset.
  void linkedPageId;
  await db
    .prepare(
      `INSERT INTO admin_page_assets (id, content_type, size_bytes, r2_key, uploaded_by_id, uploaded_by_email, created_at)
       VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)`
    )
    .bind(assetId, ct, bytes.byteLength, key, actor.userId, actor.email, nowMs)
    .run();

  return {
    ok: true,
    assetId,
    url: `${publicPagesOrigin(url)}/a/${assetId}`,
    adminUrl: `${url.origin}/api/pages/assets/${assetId}`,
    contentType: ct,
    sizeBytes: bytes.byteLength
  };
};

/** Small snippet appended ONLY to HTTP 200 sandboxed HTML for safe external links, theme sync, and verified preview readiness. */
const buildSandboxBridgeSnippet = (previewMeta?: {
  readonly pageId: string;
  readonly version: number;
  readonly nonce?: string;
}): string => {
  const readyPayload = JSON.stringify({
    type: "zeron-page-ready",
    ...(previewMeta
      ? {
          pageId: previewMeta.pageId,
          version: previewMeta.version,
          ...(previewMeta.nonce ? { nonce: previewMeta.nonce } : {})
        }
      : {})
  }).replace(/</g, "\\u003c");
  return `<script>(function(){document.addEventListener("click",function(e){var a=e.target&&e.target.closest?e.target.closest("a[href]"):null;if(!a)return;var h=a.getAttribute("href")||"";if(h.startsWith("#"))return;if(/^https?:\\/\\//i.test(h)){a.setAttribute("target","_blank");a.setAttribute("rel","noopener noreferrer");}},true);window.addEventListener("message",function(e){var d=e&&e.data;if(!d||typeof d!=="object"||d.type!=="zeron-page-theme")return;if(d.theme!=="light"&&d.theme!=="dark")return;var r=document.documentElement;r.dataset.theme=d.theme;r.style.colorScheme=d.theme;if(d.hostToggle)r.dataset.hostTheme="1";try{window.dispatchEvent(new CustomEvent("zeron-theme-change",{detail:{theme:d.theme}}));}catch(_){}});try{if(window.parent&&window.parent!==window){window.parent.postMessage(${readyPayload},"*");}}catch(_){}})();</script>`;
};

/**
 * Serve raw page HTML with structural sandbox isolation:
 * - Opaque origin (`sandbox` without `allow-same-origin`) so page JS cannot
 *   access cookies, storage, or parent DOM on `admin.zeron.sh` or `pages.zeron.sh`.
 * - `connect-src 'none'`, `form-action 'none'`, `base-uri 'none'`.
 * - `frame-ancestors 'self'` so only the host's own viewer shell can embed it.
 */
export const serveSandboxedPageHtml = (
  html: string,
  status: number,
  publicOrigin: string,
  cacheControl: string,
  method: string,
  options?: {
    readonly etag?: string;
    readonly extraMediaOrigins?: readonly string[];
    readonly previewMeta?: {
      readonly pageId: string;
      readonly version: number;
      readonly nonce?: string;
    };
  }
): Response => {
  const pubSources = Array.from(new Set([publicOrigin, "https://pages.zeron.sh"])).join(" ");
  const mediaSources = Array.from(
    new Set([publicOrigin, "https://pages.zeron.sh", ...(options?.extraMediaOrigins ?? [])])
  ).join(" ");
  const csp = [
    "sandbox allow-scripts allow-popups allow-popups-to-escape-sandbox",
    "default-src 'none'",
    `script-src 'unsafe-inline' ${pubSources} https://cdnjs.cloudflare.com https://unpkg.com https://cdn.jsdelivr.net`,
    `style-src 'unsafe-inline' ${pubSources} https://fonts.googleapis.com https://cdnjs.cloudflare.com https://unpkg.com https://cdn.jsdelivr.net`,
    `img-src ${mediaSources} https: data: blob:`,
    `media-src ${mediaSources} https: data: blob:`,
    `font-src ${pubSources} https://fonts.gstatic.com https://cdnjs.cloudflare.com https://cdn.jsdelivr.net data:`,
    "connect-src 'none'",
    "form-action 'none'",
    "base-uri 'none'",
    "frame-ancestors 'self'"
  ].join("; ");

  const headers: Record<string, string> = {
    "content-type": "text/html; charset=utf-8",
    "cache-control": cacheControl,
    "content-security-policy": csp,
    "x-content-type-options": "nosniff",
    "referrer-policy": "no-referrer",
    "cross-origin-opener-policy": "same-origin"
  };
  if (options?.etag) headers.etag = options.etag;

  const body = status === 200 ? `${html}\n${buildSandboxBridgeSnippet(options?.previewMeta)}` : html;
  return new Response(method === "HEAD" ? null : body, { status, headers });
};

/** Handle `/pages-kit/v1/*` and `/api/pages/*` on `admin.zeron.sh`. */
export const handleAdminPagesApi = async (
  request: Request,
  env: Env,
  url: URL,
  nowMs = Date.now()
): Promise<Response | undefined> => {
  const kit = servePagesKit(url.pathname, request.method);
  if (kit) return kit;

  if (!url.pathname.startsWith("/api/pages")) return undefined;

  const parts = url.pathname.split("/").filter(Boolean); // ["api", "pages", ...]

  // GET /api/pages/assets/:assetId — private admin asset endpoint (accepts admin auth or short-lived signed preview token)
  if (
    parts.length === 4 &&
    parts[2] === "assets" &&
    parts[3] &&
    /^as_[a-f0-9]{12,32}$/.test(parts[3]) &&
    (request.method === "GET" || request.method === "HEAD")
  ) {
    if (!env.ERRORS_DB) {
      return new Response("Not Found", { status: 404, headers: { "cache-control": "no-store" } });
    }
    const assetId = parts[3];
    const previewToken = url.searchParams.get("token")?.trim();
    let authorized = false;

    if (previewToken) {
      const secret = signingSecret(env);
      const payload = secret
        ? await verifyCookiePayload<AdminAssetPreviewPayload>(secret, previewToken, "admin_asset_preview")
        : undefined;
      if (
        payload &&
        payload.v === 1 &&
        payload.typ === "admin_asset_preview" &&
        payload.assetId === assetId &&
        typeof payload.exp === "number" &&
        payload.exp > nowMs
      ) {
        const activePage = await env.ERRORS_DB.prepare(
          `SELECT 1 AS ok FROM admin_pages WHERE id = ?1 AND deleted_at IS NULL LIMIT 1`
        )
          .bind(payload.pageId)
          .first<{ ok: number }>();
        if (activePage) authorized = true;
      }
    }

    if (!authorized) {
      const auth = await resolveAdminAuth(request, env, url, nowMs);
      if (!auth.ok) {
        return json({ error: auth.reason, ...(auth.email ? { email: auth.email } : {}) }, auth.status);
      }
    }

    const assetRow = await env.ERRORS_DB.prepare(
      `SELECT content_type, r2_key FROM admin_page_assets WHERE id = ?1 LIMIT 1`
    )
      .bind(assetId)
      .first<{ content_type: string; r2_key: string }>();
    if (!assetRow) {
      return new Response("Not Found", {
        status: 404,
        headers: { "content-type": "text/plain; charset=utf-8", "cache-control": "no-store" }
      });
    }
    const obj = await env.BLOBS.get(assetRow.r2_key || pageAssetKey(assetId));
    if (!obj) {
      return new Response("Not Found", {
        status: 404,
        headers: { "content-type": "text/plain; charset=utf-8", "cache-control": "no-store" }
      });
    }
    const contentType = obj.httpMetadata?.contentType || assetRow.content_type || "application/octet-stream";
    const headers: Record<string, string> = {
      "content-type": contentType,
      "cache-control": "private, no-store",
      "x-content-type-options": "nosniff",
      "access-control-allow-origin": "*"
    };
    if (contentType === "image/svg+xml") {
      headers["content-security-policy"] = "default-src 'none'; sandbox";
    }
    return new Response(request.method === "HEAD" ? null : obj.body, { status: 200, headers });
  }

  const auth = await resolveAdminAuth(request, env, url, nowMs);
  if (!auth.ok) {
    return json({ error: auth.reason, ...(auth.email ? { email: auth.email } : {}) }, auth.status);
  }
  if (!checkAdminCsrf(request, url, auth.actor)) {
    return json({ error: "csrf_rejected" }, 403);
  }
  if (!env.ERRORS_DB) {
    return json({ error: "db_not_configured" }, 503);
  }

  // GET /api/pages
  if (parts.length === 2 && request.method === "GET") {
    const limitRaw = Number(url.searchParams.get("limit") ?? "50");
    const offsetRaw = Number(url.searchParams.get("offset") ?? "0");
    const list = await listPages(env.ERRORS_DB, url, {
      q: url.searchParams.get("q") ?? undefined,
      visibility: url.searchParams.get("visibility") ?? undefined,
      author: url.searchParams.get("author") ?? undefined,
      sort: url.searchParams.get("sort") ?? undefined,
      limit: Number.isFinite(limitRaw) ? limitRaw : 50,
      offset: Number.isFinite(offsetRaw) ? offsetRaw : 0
    });
    return json(list);
  }

  // POST /api/pages (optional direct publish endpoint)
  if (parts.length === 2 && request.method === "POST") {
    let body: Record<string, unknown>;
    try {
      body = (await request.json()) as Record<string, unknown>;
    } catch {
      return json({ error: "invalid_json" }, 400);
    }
    const res = await publishPage(
      env.ERRORS_DB,
      env.BLOBS,
      url,
      auth.actor,
      {
        pageId: typeof body.pageId === "string" ? body.pageId : null,
        slug: typeof body.slug === "string" ? body.slug : null,
        title: typeof body.title === "string" ? body.title : "",
        description: typeof body.description === "string" ? body.description : undefined,
        html: typeof body.html === "string" ? body.html : "",
        note: typeof body.note === "string" ? body.note : undefined,
        visibility: typeof body.visibility === "string" ? body.visibility : undefined
      },
      nowMs
    );
    if (!res.ok) return json({ error: res.error, message: res.message }, res.status);
    return json(res, res.created ? 201 : 200);
  }

  if (parts.length < 3 || !parts[2]) return json({ error: "not_found" }, 404);
  let idOrSlug: string;
  try {
    idOrSlug = decodeURIComponent(parts[2]);
  } catch {
    return json({ error: "invalid_slug" }, 400);
  }

  // GET /api/pages/:idOrSlug/raw[?v=N]
  if (parts.length === 4 && parts[3] === "raw" && (request.method === "GET" || request.method === "HEAD")) {
    const row = await findActivePageRow(env.ERRORS_DB, idOrSlug);
    if (!row) {
      return serveSandboxedPageHtml("<!doctype html><title>Not Found</title><p>Page not found.</p>", 404, publicPagesOrigin(url), "no-store", request.method);
    }

    const vParam = url.searchParams.get("v");
    const rawNonce = url.searchParams.get("_n")?.trim() ?? "";
    const previewNonce = /^[a-f0-9]{16,40}$/i.test(rawNonce) ? rawNonce : undefined;
    let contentHash = row.current_hash;
    let resolvedVersion = row.current_version;
    if (vParam !== null && vParam !== "") {
      const vNum = Number(vParam);
      if (!Number.isInteger(vNum) || vNum < 1) {
        return serveSandboxedPageHtml("<!doctype html><title>Invalid Version</title><p>Invalid version.</p>", 400, publicPagesOrigin(url), "no-store", request.method);
      }
      const ver = await env.ERRORS_DB
        .prepare("SELECT content_hash FROM admin_page_versions WHERE page_id = ?1 AND version = ?2 LIMIT 1")
        .bind(row.id, vNum)
        .first<{ content_hash: string }>();
      if (!ver) {
        return serveSandboxedPageHtml("<!doctype html><title>Not Found</title><p>Version not found.</p>", 404, publicPagesOrigin(url), "no-store", request.method);
      }
      contentHash = ver.content_hash;
      resolvedVersion = vNum;
    }

    const blob = await env.BLOBS.get(pageBlobKey(contentHash));
    if (!blob) {
      return serveSandboxedPageHtml("<!doctype html><title>Not Found</title><p>Page content missing.</p>", 404, publicPagesOrigin(url), "no-store", request.method);
    }

    const rawHtml = await blob.text();
    const previewHtml = await rewriteAdminPreviewAssetUrls(rawHtml, row.id, url, signingSecret(env), nowMs);
    return serveSandboxedPageHtml(previewHtml, 200, publicPagesOrigin(url), "no-store", request.method, {
      extraMediaOrigins: [url.origin],
      previewMeta: {
        pageId: row.id,
        version: resolvedVersion,
        ...(previewNonce ? { nonce: previewNonce } : {})
      }
    });
  }

  // POST /api/pages/:idOrSlug/rollback
  if (parts.length === 4 && parts[3] === "rollback" && request.method === "POST") {
    let body: { version?: unknown; expectedVisibility?: unknown; expectedCurrentVersion?: unknown };
    try {
      body = (await request.json()) as {
        version?: unknown;
        expectedVisibility?: unknown;
        expectedCurrentVersion?: unknown;
      };
    } catch {
      return json({ error: "invalid_json" }, 400);
    }
    const ver = typeof body.version === "number" ? body.version : Number(body.version);
    const res = await rollbackPage(env.ERRORS_DB, url, auth.actor, idOrSlug, ver, nowMs, env.BLOBS, {
      expectedVisibility: body.expectedVisibility,
      expectedCurrentVersion: body.expectedCurrentVersion
    });
    if (!res.ok) return json({ error: res.error, message: res.message }, res.status);
    return json(res);
  }

  // GET /api/pages/:idOrSlug
  if (parts.length === 3 && request.method === "GET") {
    const includeHtml = url.searchParams.get("includeHtml") === "1" || url.searchParams.get("includeHtml") === "true";
    const vRaw = url.searchParams.get("version");
    const version = vRaw ? Number(vRaw) : undefined;
    const detail = await getPageDetail(env.ERRORS_DB, env.BLOBS, url, idOrSlug, {
      includeHtml,
      version: version && Number.isInteger(version) ? version : undefined
    });
    if (!detail) return json({ error: "not_found" }, 404);
    return json(detail);
  }

  // PATCH /api/pages/:idOrSlug
  if (parts.length === 3 && request.method === "PATCH") {
    let body: Record<string, unknown>;
    try {
      body = (await request.json()) as Record<string, unknown>;
    } catch {
      return json({ error: "invalid_json" }, 400);
    }
    const res = await updatePageSettings(
      env.ERRORS_DB,
      url,
      auth.actor,
      idOrSlug,
      {
        visibility: body.visibility,
        title: body.title,
        description: body.description,
        slug: body.slug,
        expectedVersion: body.expectedVersion
      },
      nowMs
    );
    if (!res.ok) return json({ error: res.error, message: res.message }, res.status);
    return json(res);
  }

  // DELETE /api/pages/:idOrSlug
  if (parts.length === 3 && request.method === "DELETE") {
    const res = await deletePage(env.ERRORS_DB, auth.actor, idOrSlug, nowMs);
    if (!res.ok) return json({ error: res.error, message: res.message }, res.status);
    return json(res);
  }

  return json({ error: "not_found" }, 404);
};
