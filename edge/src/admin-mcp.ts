/**
 * Remote Streamable HTTP MCP server hosted at `https://admin.zeron.sh/mcp`
 * (and `admin-staging.zeron.sh/mcp`, `admin.localhost/mcp`).
 *
 * Authenticates via OAuth 2.1 + WorkOS AuthKit (`admin-oauth.ts`) or
 * `ADMIN_TOKEN` bearer (never browser cookies). Exposes read + triage tools
 * backed by the exact same `admin-errors.ts` queries/mutations as the web UI.
 */
import type { AdminActor } from "./admin-auth";
import {
  deleteErrorIssue,
  getErrorEvent,
  getErrorIssueDetail,
  getErrorStats,
  listErrorIssues,
  updateErrorIssue
} from "./admin-errors";
import { mcpWwwAuthenticate, resolveAdminMcpAuth } from "./admin-oauth";
import {
  deletePage,
  getPageDetail,
  listPages,
  publicPagesOrigin,
  publishPage,
  rollbackPage,
  updatePageSettings,
  uploadPageAsset
} from "./admin-pages";
import type { Env } from "./env";
import { PAGES_KIT_VERSION, ZERON_PAGE_BASE_HTML, ZERON_PAGE_GUIDE_MD } from "./pages-kit";

const SERVER_INFO = {
  name: "zeron-admin",
  version: "1.1.0"
} as const;

const SUPPORTED_PROTOCOL_VERSIONS = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"] as const;
const DEFAULT_PROTOCOL_VERSION = "2025-06-18";

const MAX_BODY_BYTES = 5 * 1024 * 1024; // 5 MiB (supports up to 3.5 MB HTML pages & 3 MB base64 assets)

const MCP_INSTRUCTIONS = [
  "Zeron Admin MCP server for admin.zeron.sh: (1) querying and triaging production/staging errors and crashes, and (2) authoring, versioning, and sharing Zeron Pages.",
  "For errors: start with get_error_stats or list_error_issues, inspect details with get_error_issue / get_error_event, and triage with update_error_issue.",
  "For pages: ALWAYS call get_pages_guide first before building HTML so your page uses the standardized Zeron Pages Kit (zeron-page.css / zeron-page.js) and editorial craft.",
  "Publish private-by-default pages with publish_page (re-publishing with pageId creates a new immutable revision), upload images/video with upload_page_asset, toggle public sharing on pages.zeron.sh with update_page, inspect history with get_page, and restore earlier versions with rollback_page."
].join(" ");

const CORS_HEADERS: Record<string, string> = {
  "access-control-allow-origin": "*",
  "access-control-allow-methods": "GET, POST, DELETE, OPTIONS",
  "access-control-allow-headers": "authorization, content-type, accept, mcp-protocol-version, mcp-session-id",
  "access-control-expose-headers": "mcp-protocol-version, www-authenticate",
  "access-control-max-age": "86400"
};

interface JsonRpcRequest {
  readonly jsonrpc?: unknown;
  readonly id?: string | number | null;
  readonly method?: unknown;
  readonly params?: unknown;
}

interface JsonRpcResponse {
  readonly jsonrpc: "2.0";
  readonly id: string | number | null;
  readonly result?: unknown;
  readonly error?: {
    readonly code: number;
    readonly message: string;
    readonly data?: unknown;
  };
}

interface McpToolDefinition {
  readonly name: string;
  readonly description: string;
  readonly inputSchema: Record<string, unknown>;
  readonly annotations: {
    readonly readOnlyHint: boolean;
    readonly destructiveHint: boolean;
    readonly idempotentHint: boolean;
    readonly openWorldHint: boolean;
  };
}

const TOOLS: readonly McpToolDefinition[] = [
  {
    name: "whoami",
    description: "Return the authenticated WorkOS admin identity and whether the error telemetry database is configured.",
    inputSchema: {
      type: "object",
      properties: {},
      additionalProperties: false
    },
    annotations: {
      readOnlyHint: true,
      destructiveHint: false,
      idempotentHint: true,
      openWorldHint: false
    }
  },
  {
    name: "get_error_stats",
    description:
      "Get overview metrics for the Zeron Admin errors dashboard: total/open/fatal issue counts, event count and affected users in the time range, time-bucketed trend, and top platforms, versions, and kinds.",
    inputSchema: {
      type: "object",
      properties: {
        range: {
          type: "string",
          enum: ["1h", "24h", "7d", "30d", "90d", "all"],
          description: "Time window for event counts, affected users, trend, and breakdowns. Defaults to '7d'."
        }
      },
      additionalProperties: false
    },
    annotations: {
      readOnlyHint: true,
      destructiveHint: false,
      idempotentHint: true,
      openWorldHint: false
    }
  },
  {
    name: "list_error_issues",
    description:
      "List and search error/crash issues on admin.zeron.sh. Supports FTS5 full-text search across issue IDs, titles, locations, messages, and stack traces, plus status/severity/kind/source/platform/version/user/range filters and available facet values.",
    inputSchema: {
      type: "object",
      properties: {
        q: {
          type: "string",
          description: "Full-text search query matching issue IDs, titles, locations, error messages, or stack trace frames."
        },
        status: {
          type: "string",
          enum: ["open", "resolved", "ignored", "all"],
          description: "Filter by issue status. Defaults to 'open'."
        },
        severity: {
          type: "string",
          enum: ["fatal", "error", "warning"],
          description: "Filter by severity."
        },
        kind: {
          type: "string",
          description: "Filter by error kind (e.g. panic, native_crash, luau_error, worker_error, renderer_error, other)."
        },
        source: {
          type: "string",
          description: "Filter by telemetry source (e.g. desktop, engine, edge, web, cli)."
        },
        platform: {
          type: "string",
          description: "Filter by OS platform (e.g. macos, windows, linux)."
        },
        version: {
          type: "string",
          description: "Filter by app version (e.g. '0.3.23')."
        },
        user: {
          type: "string",
          description: "Filter to issues affecting a specific WorkOS user ID (user_…) or email substring."
        },
        range: {
          type: "string",
          enum: ["1h", "24h", "7d", "30d", "90d", "all"],
          description: "Only include issues last seen within this time range."
        },
        sort: {
          type: "string",
          enum: ["last_seen", "events", "users", "first_seen"],
          description: "Sort order. Defaults to 'last_seen'."
        },
        limit: {
          type: "integer",
          minimum: 1,
          maximum: 100,
          description: "Maximum number of issues to return (1-100). Defaults to 25."
        },
        offset: {
          type: "integer",
          minimum: 0,
          description: "Pagination offset. Defaults to 0."
        }
      },
      additionalProperties: false
    },
    annotations: {
      readOnlyHint: true,
      destructiveHint: false,
      idempotentHint: true,
      openWorldHint: false
    }
  },
  {
    name: "get_error_issue",
    description:
      "Get full details for a single error issue: metadata, recent events (with scrubbed stack traces, breadcrumbs, and context), version/platform/screen breakdowns, and affected users.",
    inputSchema: {
      type: "object",
      properties: {
        issueId: {
          type: "string",
          description: "The issue ID (e.g. 'err_...')."
        },
        eventsLimit: {
          type: "integer",
          minimum: 1,
          maximum: 50,
          description: "Number of most recent events to include (1-50). Defaults to 10."
        }
      },
      required: ["issueId"],
      additionalProperties: false
    },
    annotations: {
      readOnlyHint: true,
      destructiveHint: false,
      idempotentHint: true,
      openWorldHint: false
    }
  },
  {
    name: "get_error_event",
    description: "Fetch a single raw error event by event ID, including its full stack trace, breadcrumbs, and context.",
    inputSchema: {
      type: "object",
      properties: {
        eventId: {
          type: "string",
          description: "The event ID."
        }
      },
      required: ["eventId"],
      additionalProperties: false
    },
    annotations: {
      readOnlyHint: true,
      destructiveHint: false,
      idempotentHint: true,
      openWorldHint: false
    }
  },
  {
    name: "update_error_issue",
    description:
      "Triage an error issue by updating its status ('open', 'resolved', 'ignored'), resolvedVersion, and/or triage notes. When resolving, records the authenticated admin's email as resolvedBy and defaults resolvedVersion to the issue's latest version (newer versions will auto-reopen on regression).",
    inputSchema: {
      type: "object",
      properties: {
        issueId: {
          type: "string",
          description: "The issue ID to update."
        },
        status: {
          type: "string",
          enum: ["open", "resolved", "ignored"],
          description: "New status for the issue."
        },
        resolvedVersion: {
          type: "string",
          description: "App version where the fix shipped (used when status is 'resolved')."
        },
        notes: {
          type: "string",
          description: "Triage notes (up to 4000 chars). Pass an empty string to clear existing notes."
        }
      },
      required: ["issueId"],
      additionalProperties: false
    },
    annotations: {
      readOnlyHint: false,
      destructiveHint: false,
      idempotentHint: true,
      openWorldHint: false
    }
  },
  {
    name: "delete_error_issue",
    description: "Permanently delete an error issue and all of its associated events and affected-user records.",
    inputSchema: {
      type: "object",
      properties: {
        issueId: {
          type: "string",
          description: "The issue ID to permanently delete."
        }
      },
      required: ["issueId"],
      additionalProperties: false
    },
    annotations: {
      readOnlyHint: false,
      destructiveHint: true,
      idempotentHint: false,
      openWorldHint: false
    }
  },
  {
    name: "get_pages_guide",
    description:
      "Return the Zeron Pages authoring & design guide, hosted Zeron Pages Kit URLs (CSS + JS), and starter base.html template. Always call this before building HTML for publish_page so pages follow standardized Zeron editorial styling.",
    inputSchema: {
      type: "object",
      properties: {},
      additionalProperties: false
    },
    annotations: {
      readOnlyHint: true,
      destructiveHint: false,
      idempotentHint: true,
      openWorldHint: false
    }
  },
  {
    name: "publish_page",
    description:
      "Publish a new Zeron Page or publish a new immutable revision of an existing page. Pages default to 'private' (admin-only on admin.zeron.sh/pages/<slug>) and can be shared on pages.zeron.sh/<slug> when visibility is 'public'. Pass pageId (or slug) to update an existing page; identical HTML bytes are an idempotent no-op.",
    inputSchema: {
      type: "object",
      properties: {
        pageId: {
          type: ["string", "null"],
          description: "Existing page ID, slug, or URL to update with a new revision. Omit or pass null to create a new page."
        },
        slug: {
          type: "string",
          description: "Optional URL-safe slug (lowercase letters, digits, hyphens). Auto-derived from title when omitted."
        },
        title: {
          type: "string",
          description: "Page title (1-200 characters)."
        },
        description: {
          type: "string",
          description: "Optional 1-2 sentence summary shown in the pages directory and OpenGraph preview."
        },
        html: {
          type: "string",
          description: "Complete standalone HTML document (up to 3.5 MB). Call get_pages_guide first for the standardized kit and template."
        },
        note: {
          type: "string",
          description: "Optional short revision note describing what changed in this version."
        },
        visibility: {
          type: "string",
          enum: ["private", "public"],
          description: "Visibility setting. Defaults to 'private' on new pages (admin-only); 'public' publishes a clean standalone link on pages.zeron.sh/<slug>."
        }
      },
      required: ["title", "html"],
      additionalProperties: false
    },
    annotations: {
      readOnlyHint: false,
      destructiveHint: false,
      idempotentHint: true,
      openWorldHint: false
    }
  },
  {
    name: "list_pages",
    description:
      "List and search Zeron Pages with visibility counts, authors, current versions, and admin/public URLs.",
    inputSchema: {
      type: "object",
      properties: {
        q: {
          type: "string",
          description: "Search across page title, slug, description, and author."
        },
        visibility: {
          type: "string",
          enum: ["private", "public"],
          description: "Filter by visibility."
        },
        author: {
          type: "string",
          description: "Filter by creator email."
        },
        sort: {
          type: "string",
          enum: ["updated", "created", "title", "versions"],
          description: "Sort order. Defaults to 'updated'."
        },
        limit: {
          type: "integer",
          minimum: 1,
          maximum: 100,
          description: "Maximum pages to return (1-100). Defaults to 25."
        },
        offset: {
          type: "integer",
          minimum: 0,
          description: "Pagination offset. Defaults to 0."
        }
      },
      additionalProperties: false
    },
    annotations: {
      readOnlyHint: true,
      destructiveHint: false,
      idempotentHint: true,
      openWorldHint: false
    }
  },
  {
    name: "get_page",
    description:
      "Fetch full metadata, author attribution, version history, audit activity, and optionally the HTML source (latest or any historical version) for a Zeron Page.",
    inputSchema: {
      type: "object",
      properties: {
        pageId: {
          type: "string",
          description: "Page ID (pg_...), slug, or full URL."
        },
        version: {
          type: "integer",
          minimum: 1,
          description: "Specific version number to read HTML for (defaults to current live version)."
        },
        includeHtml: {
          type: "boolean",
          description: "Whether to include the HTML source in the response. Defaults to false."
        },
        maxHtmlBytes: {
          type: "integer",
          minimum: 1024,
          maximum: 3500000,
          description: "Maximum UTF-8 bytes of HTML to return when includeHtml is true (defaults to 200000)."
        }
      },
      required: ["pageId"],
      additionalProperties: false
    },
    annotations: {
      readOnlyHint: true,
      destructiveHint: false,
      idempotentHint: true,
      openWorldHint: false
    }
  },
  {
    name: "update_page",
    description:
      "Update a Zeron Page's visibility ('private' <-> 'public'), title, description, or slug without publishing a new HTML version.",
    inputSchema: {
      type: "object",
      properties: {
        pageId: {
          type: "string",
          description: "Page ID, slug, or full URL."
        },
        visibility: {
          type: "string",
          enum: ["private", "public"],
          description: "Set to 'public' to enable sharing at pages.zeron.sh/<slug>, or 'private' to restrict to admin.zeron.sh."
        },
        title: {
          type: "string",
          description: "Updated page title."
        },
        description: {
          type: ["string", "null"],
          description: "Updated short summary, or null to clear."
        },
        slug: {
          type: "string",
          description: "Updated URL-safe slug."
        }
      },
      required: ["pageId"],
      additionalProperties: false
    },
    annotations: {
      readOnlyHint: false,
      destructiveHint: false,
      idempotentHint: true,
      openWorldHint: false
    }
  },
  {
    name: "rollback_page",
    description:
      "Restore a Zeron Page to an earlier immutable version from its history without losing newer versions.",
    inputSchema: {
      type: "object",
      properties: {
        pageId: {
          type: "string",
          description: "Page ID, slug, or full URL."
        },
        version: {
          type: "integer",
          minimum: 1,
          description: "The version number to restore as the live version."
        }
      },
      required: ["pageId", "version"],
      additionalProperties: false
    },
    annotations: {
      readOnlyHint: false,
      destructiveHint: false,
      idempotentHint: true,
      openWorldHint: false
    }
  },
  {
    name: "delete_page",
    description:
      "Unpublish and soft-delete a Zeron Page, immediately removing it from admin.zeron.sh and pages.zeron.sh and freeing its slug.",
    inputSchema: {
      type: "object",
      properties: {
        pageId: {
          type: "string",
          description: "Page ID, slug, or full URL to delete."
        }
      },
      required: ["pageId"],
      additionalProperties: false
    },
    annotations: {
      readOnlyHint: false,
      destructiveHint: true,
      idempotentHint: false,
      openWorldHint: false
    }
  },
  {
    name: "upload_page_asset",
    description:
      "Upload an image or video asset (up to 3 MB) for embedding inside Zeron Pages. Returns an immutable https://pages.zeron.sh/a/<assetId> URL that works on both private and public pages without leaking admin URLs.",
    inputSchema: {
      type: "object",
      properties: {
        contentType: {
          type: "string",
          enum: [
            "image/png",
            "image/jpeg",
            "image/gif",
            "image/webp",
            "image/avif",
            "image/svg+xml",
            "video/mp4",
            "video/webm"
          ],
          description: "MIME type of the uploaded media."
        },
        dataBase64: {
          type: "string",
          description: "Base64-encoded file bytes (optional data: URI prefix accepted)."
        }
      },
      required: ["contentType", "dataBase64"],
      additionalProperties: false
    },
    annotations: {
      readOnlyHint: false,
      destructiveHint: false,
      idempotentHint: false,
      openWorldHint: false
    }
  }
];

const jsonResponse = (body: unknown, status = 200, extraHeaders: HeadersInit = {}): Response => {
  const headers = new Headers({
    "content-type": "application/json; charset=utf-8",
    "cache-control": "no-store",
    ...CORS_HEADERS
  });
  for (const [k, v] of new Headers(extraHeaders).entries()) headers.set(k, v);
  return new Response(JSON.stringify(body), { status, headers });
};

const rpcResult = (id: string | number | null, result: unknown): JsonRpcResponse => ({
  jsonrpc: "2.0",
  id,
  result
});

const rpcError = (id: string | number | null, code: number, message: string, data?: unknown): JsonRpcResponse => ({
  jsonrpc: "2.0",
  id,
  error: data === undefined ? { code, message } : { code, message, data }
});

const toolOk = (data: Record<string, unknown>) => ({
  content: [{ type: "text", text: JSON.stringify(data, null, 2) }],
  structuredContent: data
});

const toolError = (error: string, message: string) => ({
  content: [{ type: "text", text: JSON.stringify({ error, message }, null, 2) }],
  isError: true
});

const strArg = (args: Record<string, unknown>, key: string): string | undefined => {
  const v = args[key];
  return typeof v === "string" ? v : undefined;
};

const numArg = (args: Record<string, unknown>, key: string): number | undefined => {
  const v = args[key];
  return typeof v === "number" && Number.isFinite(v) ? v : undefined;
};

const boolArg = (args: Record<string, unknown>, key: string): boolean | undefined => {
  const v = args[key];
  return typeof v === "boolean" ? v : undefined;
};

const executeTool = async (
  name: string,
  args: Record<string, unknown>,
  env: Env,
  url: URL,
  actor: AdminActor,
  nowMs: number
): Promise<{ readonly unknownTool?: boolean; readonly result?: unknown }> => {
  if (name === "whoami") {
    return {
      result: toolOk({
        user: actor,
        origin: url.origin,
        publicPagesOrigin: publicPagesOrigin(url),
        dbConfigured: Boolean(env.ERRORS_DB)
      })
    };
  }

  if (name === "get_pages_guide") {
    const pubOrigin = publicPagesOrigin(url);
    return {
      result: toolOk({
        kitVersion: PAGES_KIT_VERSION,
        cssUrl: `${pubOrigin}/kit/v1/zeron-page.css`,
        jsUrl: `${pubOrigin}/kit/v1/zeron-page.js`,
        guideUrl: `${pubOrigin}/kit/v1/guide.md`,
        publicPagesOrigin: pubOrigin,
        guide: ZERON_PAGE_GUIDE_MD,
        baseHtml: ZERON_PAGE_BASE_HTML
      })
    };
  }

  const requiresDb =
    name === "get_error_stats" ||
    name === "list_error_issues" ||
    name === "get_error_issue" ||
    name === "get_error_event" ||
    name === "update_error_issue" ||
    name === "delete_error_issue" ||
    name === "publish_page" ||
    name === "list_pages" ||
    name === "get_page" ||
    name === "update_page" ||
    name === "rollback_page" ||
    name === "delete_page" ||
    name === "upload_page_asset";

  if (!requiresDb) return { unknownTool: true };
  if (!env.ERRORS_DB) {
    return { result: toolError("errors_db_not_configured", "ERRORS_DB is not bound on this Worker.") };
  }

  switch (name) {
    case "get_error_stats": {
      const stats = await getErrorStats(env.ERRORS_DB, { range: strArg(args, "range") }, nowMs);
      return { result: toolOk(stats as unknown as Record<string, unknown>) };
    }
    case "list_error_issues": {
      const list = await listErrorIssues(
        env.ERRORS_DB,
        {
          q: strArg(args, "q"),
          status: strArg(args, "status"),
          severity: strArg(args, "severity"),
          kind: strArg(args, "kind"),
          source: strArg(args, "source"),
          platform: strArg(args, "platform"),
          version: strArg(args, "version"),
          user: strArg(args, "user"),
          range: strArg(args, "range"),
          sort: strArg(args, "sort"),
          limit: numArg(args, "limit") ?? 25,
          offset: numArg(args, "offset") ?? 0
        },
        nowMs
      );
      return { result: toolOk(list as unknown as Record<string, unknown>) };
    }
    case "get_error_issue": {
      const issueId = strArg(args, "issueId")?.trim();
      if (!issueId) return { result: toolError("invalid_arguments", "issueId is required.") };
      const detail = await getErrorIssueDetail(env, env.ERRORS_DB, issueId, {
        eventsLimit: numArg(args, "eventsLimit") ?? 10
      });
      if (!detail) return { result: toolError("not_found", `Issue '${issueId}' was not found.`) };
      return { result: toolOk(detail as unknown as Record<string, unknown>) };
    }
    case "get_error_event": {
      const eventId = strArg(args, "eventId")?.trim();
      if (!eventId) return { result: toolError("invalid_arguments", "eventId is required.") };
      const event = await getErrorEvent(env.ERRORS_DB, eventId);
      if (!event) return { result: toolError("not_found", `Event '${eventId}' was not found.`) };
      return { result: toolOk(event as unknown as Record<string, unknown>) };
    }
    case "update_error_issue": {
      const issueId = strArg(args, "issueId")?.trim();
      if (!issueId) return { result: toolError("invalid_arguments", "issueId is required.") };
      const res = await updateErrorIssue(
        env.ERRORS_DB,
        issueId,
        {
          status: args.status,
          resolvedVersion: args.resolvedVersion,
          notes: args.notes
        },
        actor.email,
        nowMs
      );
      if (!res.ok) {
        return {
          result: toolError(
            res.error,
            res.error === "not_found" ? `Issue '${issueId}' was not found.` : "status must be 'open', 'resolved', or 'ignored'."
          )
        };
      }
      return { result: toolOk({ issue: res.issue }) };
    }
    case "delete_error_issue": {
      const issueId = strArg(args, "issueId")?.trim();
      if (!issueId) return { result: toolError("invalid_arguments", "issueId is required.") };
      const res = await deleteErrorIssue(env.ERRORS_DB, issueId);
      if (!res.ok) return { result: toolError("not_found", `Issue '${issueId}' was not found.`) };
      return { result: toolOk(res as unknown as Record<string, unknown>) };
    }
    case "publish_page": {
      const title = strArg(args, "title");
      const html = strArg(args, "html");
      if (!title || !html) {
        return { result: toolError("invalid_arguments", "Both title and html are required.") };
      }
      const res = await publishPage(
        env.ERRORS_DB,
        env.BLOBS,
        url,
        actor,
        {
          pageId: args.pageId === null ? null : strArg(args, "pageId"),
          slug: strArg(args, "slug"),
          title,
          description: strArg(args, "description"),
          html,
          note: strArg(args, "note"),
          visibility: strArg(args, "visibility")
        },
        nowMs
      );
      if (!res.ok) return { result: toolError(res.error, res.message) };
      return { result: toolOk(res as unknown as Record<string, unknown>) };
    }
    case "list_pages": {
      const list = await listPages(env.ERRORS_DB, url, {
        q: strArg(args, "q"),
        visibility: strArg(args, "visibility"),
        author: strArg(args, "author"),
        sort: strArg(args, "sort"),
        limit: numArg(args, "limit") ?? 25,
        offset: numArg(args, "offset") ?? 0
      });
      return { result: toolOk(list as unknown as Record<string, unknown>) };
    }
    case "get_page": {
      const pageId = strArg(args, "pageId")?.trim();
      if (!pageId) return { result: toolError("invalid_arguments", "pageId is required.") };
      const detail = await getPageDetail(env.ERRORS_DB, env.BLOBS, url, pageId, {
        version: numArg(args, "version"),
        includeHtml: boolArg(args, "includeHtml") ?? false,
        maxHtmlBytes: numArg(args, "maxHtmlBytes")
      });
      if (!detail) return { result: toolError("not_found", `Page '${pageId}' was not found.`) };
      return { result: toolOk(detail as unknown as Record<string, unknown>) };
    }
    case "update_page": {
      const pageId = strArg(args, "pageId")?.trim();
      if (!pageId) return { result: toolError("invalid_arguments", "pageId is required.") };
      const res = await updatePageSettings(
        env.ERRORS_DB,
        url,
        actor,
        pageId,
        {
          visibility: args.visibility,
          title: args.title,
          description: args.description,
          slug: args.slug
        },
        nowMs
      );
      if (!res.ok) return { result: toolError(res.error, res.message) };
      return { result: toolOk(res as unknown as Record<string, unknown>) };
    }
    case "rollback_page": {
      const pageId = strArg(args, "pageId")?.trim();
      const version = numArg(args, "version");
      if (!pageId || version === undefined) {
        return { result: toolError("invalid_arguments", "Both pageId and version are required.") };
      }
      const res = await rollbackPage(env.ERRORS_DB, url, actor, pageId, version, nowMs);
      if (!res.ok) return { result: toolError(res.error, res.message) };
      return { result: toolOk(res as unknown as Record<string, unknown>) };
    }
    case "delete_page": {
      const pageId = strArg(args, "pageId")?.trim();
      if (!pageId) return { result: toolError("invalid_arguments", "pageId is required.") };
      const res = await deletePage(env.ERRORS_DB, actor, pageId, nowMs);
      if (!res.ok) return { result: toolError(res.error, res.message) };
      return { result: toolOk(res as unknown as Record<string, unknown>) };
    }
    case "upload_page_asset": {
      const contentType = strArg(args, "contentType");
      const dataBase64 = strArg(args, "dataBase64");
      if (!contentType || !dataBase64) {
        return { result: toolError("invalid_arguments", "Both contentType and dataBase64 are required.") };
      }
      const res = await uploadPageAsset(env.ERRORS_DB, env.BLOBS, url, actor, { contentType, dataBase64 }, nowMs);
      if (!res.ok) return { result: toolError(res.error, res.message) };
      return { result: toolOk(res as unknown as Record<string, unknown>) };
    }
    default:
      return { unknownTool: true };
  }
};

const handleRpcMessage = async (
  msg: JsonRpcRequest,
  env: Env,
  url: URL,
  actor: AdminActor,
  nowMs: number
): Promise<JsonRpcResponse | null> => {
  const hasId = msg.id !== undefined && msg.id !== null;
  const id = typeof msg.id === "string" || typeof msg.id === "number" ? msg.id : null;

  if (msg.jsonrpc !== "2.0" || typeof msg.method !== "string") {
    return rpcError(id, -32600, "Invalid JSON-RPC 2.0 request.");
  }

  // Notifications carry no id and receive no JSON-RPC response body.
  if (!hasId) {
    return null;
  }

  const params =
    msg.params && typeof msg.params === "object" && !Array.isArray(msg.params)
      ? (msg.params as Record<string, unknown>)
      : {};

  switch (msg.method) {
    case "initialize": {
      const requested = typeof params.protocolVersion === "string" ? params.protocolVersion : "";
      const protocolVersion = (SUPPORTED_PROTOCOL_VERSIONS as readonly string[]).includes(requested)
        ? requested
        : DEFAULT_PROTOCOL_VERSION;
      return rpcResult(id, {
        protocolVersion,
        capabilities: {
          tools: { listChanged: false }
        },
        serverInfo: SERVER_INFO,
        instructions: MCP_INSTRUCTIONS
      });
    }
    case "ping":
      return rpcResult(id, {});
    case "tools/list":
      return rpcResult(id, { tools: TOOLS });
    case "resources/list":
      return rpcResult(id, { resources: [] });
    case "prompts/list":
      return rpcResult(id, { prompts: [] });
    case "tools/call": {
      const toolName = typeof params.name === "string" ? params.name : "";
      const toolArgs =
        params.arguments && typeof params.arguments === "object" && !Array.isArray(params.arguments)
          ? (params.arguments as Record<string, unknown>)
          : {};
      if (!toolName) return rpcError(id, -32602, "tools/call requires a string 'name' parameter.");
      const outcome = await executeTool(toolName, toolArgs, env, url, actor, nowMs);
      if (outcome.unknownTool) return rpcError(id, -32602, `Unknown tool: ${toolName}`);
      return rpcResult(id, outcome.result);
    }
    default:
      return rpcError(id, -32601, `Method not found: ${msg.method}`);
  }
};

/** Handle `/mcp` on the admin host. Returns `undefined` for non-matching paths. */
export const handleAdminMcpRoute = async (
  request: Request,
  env: Env,
  url: URL,
  nowMs = Date.now()
): Promise<Response | undefined> => {
  if (url.pathname !== "/mcp") return undefined;

  if (request.method === "OPTIONS") {
    return new Response(null, { status: 204, headers: CORS_HEADERS });
  }

  // Authenticate BEFORE checking GET/DELETE/POST so unauthenticated OAuth discovery
  // probes on GET /mcp or POST /mcp always receive 401 + WWW-Authenticate.
  const auth = await resolveAdminMcpAuth(request, env, url, nowMs);
  if (!auth.ok) {
    const wwwAuth =
      auth.status === 403
        ? mcpWwwAuthenticate(url, "insufficient_scope", "Account is not authorized in ADMIN_ACCESS")
        : mcpWwwAuthenticate(url);
    return jsonResponse(
      {
        error: auth.reason,
        ...(auth.status === 403 ? { message: "Your WorkOS account is not authorized in ADMIN_ACCESS." } : {})
      },
      auth.status,
      { "www-authenticate": wwwAuth }
    );
  }

  if (request.method === "GET") {
    return jsonResponse(
      { error: "method_not_allowed", message: "Stateless Streamable HTTP server: send JSON-RPC requests via POST /mcp." },
      405,
      { allow: "POST, DELETE, OPTIONS" }
    );
  }

  if (request.method === "DELETE") {
    return new Response(null, { status: 204, headers: CORS_HEADERS });
  }

  if (request.method !== "POST") {
    return jsonResponse({ error: "method_not_allowed" }, 405, { allow: "POST, DELETE, OPTIONS" });
  }

  const contentLength = Number(request.headers.get("content-length") ?? "0");
  if (Number.isFinite(contentLength) && contentLength > MAX_BODY_BYTES) {
    return jsonResponse(rpcError(null, -32600, "Request body exceeds 5 MiB limit."), 413);
  }

  const rawText = await request.text();
  if (rawText.length > MAX_BODY_BYTES) {
    return jsonResponse(rpcError(null, -32600, "Request body exceeds 5 MiB limit."), 413);
  }

  let parsed: unknown;
  try {
    parsed = JSON.parse(rawText);
  } catch {
    return jsonResponse(rpcError(null, -32700, "Parse error: invalid JSON."), 400);
  }

  const headerVersion = request.headers.get("mcp-protocol-version")?.trim();
  const extraHeaders: Record<string, string> = {};
  if (headerVersion && (SUPPORTED_PROTOCOL_VERSIONS as readonly string[]).includes(headerVersion)) {
    extraHeaders["mcp-protocol-version"] = headerVersion;
  }

  if (Array.isArray(parsed)) {
    if (parsed.length === 0) {
      return jsonResponse(rpcError(null, -32600, "Invalid Request: empty batch."), 400);
    }
    const responses: JsonRpcResponse[] = [];
    for (const item of parsed) {
      if (!item || typeof item !== "object" || Array.isArray(item)) {
        responses.push(rpcError(null, -32600, "Invalid Request."));
        continue;
      }
      const res = await handleRpcMessage(item as JsonRpcRequest, env, url, auth.actor, nowMs);
      if (res) responses.push(res);
    }
    if (responses.length === 0) {
      return new Response(null, { status: 202, headers: { ...CORS_HEADERS, ...extraHeaders } });
    }
    return jsonResponse(responses, 200, extraHeaders);
  }

  if (!parsed || typeof parsed !== "object") {
    return jsonResponse(rpcError(null, -32600, "Invalid Request."), 400);
  }

  const res = await handleRpcMessage(parsed as JsonRpcRequest, env, url, auth.actor, nowMs);
  if (!res) {
    return new Response(null, { status: 202, headers: { ...CORS_HEADERS, ...extraHeaders } });
  }
  if (
    (parsed as JsonRpcRequest).method === "initialize" &&
    res.result &&
    typeof res.result === "object" &&
    "protocolVersion" in res.result &&
    typeof (res.result as { protocolVersion?: unknown }).protocolVersion === "string"
  ) {
    extraHeaders["mcp-protocol-version"] = (res.result as { protocolVersion: string }).protocolVersion;
  }
  return jsonResponse(res, 200, extraHeaders);
};
