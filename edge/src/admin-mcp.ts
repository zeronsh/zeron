/**
 * Remote Streamable HTTP MCP server hosted at `https://admin.zeron.sh/mcp`
 * (and `admin-staging.zeron.sh/mcp`, `admin.localhost/mcp`).
 *
 * Authenticates via OAuth 2.1 + WorkOS AuthKit (`admin-oauth.ts`) or
 * `ADMIN_TOKEN` bearer (never browser cookies). Exposes read + triage tools
 * backed by the exact same `admin-errors.ts` queries/mutations as the web UI.
 */
import { adminCredits, canGrantCredits } from "./admin-credits";
import type { AdminActor } from "./admin-auth";
import { getContributorProfileService, listContributorsService } from "./admin-contributors";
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
import {
  getPrReviewService,
  getPullRequestDetailService,
  listPullRequestsService,
  postPrCommentService,
  submitPrReviewService,
  syncPullRequestsService,
  triggerPrReviewService,
  tryCarryReviewAcrossRebaseService
} from "./admin-prs";
import {
  AdminRepoVerificationError,
  loadAdminSettings,
  saveAdminSettings,
  type BoatMachineClass,
  type ReasoningEffort
} from "./admin-settings";
import type { Env } from "./env";
import {
  lintPageHtml,
  PAGES_KIT_VERSION,
  ZERON_PAGE_BASE_HTML,
  ZERON_PAGE_GUIDE_MD
} from "./pages-kit";
import type { ReviewDepth } from "./pr-review-grade";

const SERVER_INFO = {
  name: "zeron-admin",
  version: "1.2.0"
} as const;

const SUPPORTED_PROTOCOL_VERSIONS = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"] as const;
const DEFAULT_PROTOCOL_VERSION = "2025-06-18";

const MAX_BODY_BYTES = 5 * 1024 * 1024; // 5 MiB (supports up to 3.5 MB HTML pages & 3 MB base64 assets)

const MCP_INSTRUCTIONS = [
  "Zeron Admin MCP server for admin.zeron.sh: (1) querying and triaging production/staging errors and crashes, (2) authoring, versioning, and sharing Zeron Pages, and (3) syncing GitHub PRs via Zeron Bot, triggering Durable Object AI PR reviews with on-demand Boat.dev VM testing, posting PR comments/reviews, and managing admin settings.",
  "For errors: start with get_error_stats or list_error_issues, inspect details with get_error_issue / get_error_event, and triage with update_error_issue.",
  "For pages: ALWAYS call get_pages_guide first before building HTML so your page uses the standardized Zeron Pages Kit (zeron-page.css / zeron-page.js) and editorial craft.",
  "For PR reviews: sync_pull_requests pulls PRs via Zeron Bot into D1; list_pull_requests / get_pull_request inspect PRs and diffs; trigger_pr_review starts an async Durable Object review harness (with optional Boat.dev VM testing); get_pr_review polls live stage progress, findings, dropped false positives, and Boat VM logs; post_pr_comment and submit_pr_review post directly to GitHub."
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

const CREDIT_TOOLS: readonly McpToolDefinition[] = [
  {
    name: "lookup_cloud_account",
    description: "Superadmins only. Resolve a Zeron email to its WorkOS user ID and active Cloud workspaces before granting credits.",
    inputSchema: {
      type: "object", additionalProperties: false, required: ["email"],
      properties: { email: { type: "string", format: "email" } }
    },
    annotations: { readOnlyHint: true, destructiveHint: false, idempotentHint: true, openWorldHint: true }
  },
  {
    name: "grant_cloud_credits",
    description: "Superadmins only. Add non-expiring Cloud credits to a user by email. For multiple workspaces call lookup_cloud_account and specify orgId. Reuse the same requestId and recipient workspace on retries.",
    inputSchema: {
      type: "object", additionalProperties: false, required: ["email", "credits", "reason", "requestId"],
      properties: {
        email: { type: "string", format: "email" },
        orgId: { type: "string", description: "Active workspace ID. Required when there is more than one." },
        userId: { type: "string", description: "Optional expected user ID from lookup_cloud_account." },
        credits: { type: "integer", minimum: 1, maximum: 1000000 },
        reason: { type: "string", minLength: 1, maxLength: 120 },
        requestId: { type: "string", pattern: "^[a-zA-Z0-9_-]{8,80}$", description: "Unique per grant, e.g. a UUID. Deduplicated within the target Cloud account." }
      }
    },
    annotations: { readOnlyHint: false, destructiveHint: false, idempotentHint: true, openWorldHint: true }
  }
];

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
        },
        expectedVersion: {
          type: "integer",
          minimum: 1,
          description: "Optimistic version guard. Required when setting visibility='public' so a concurrently published version is not exposed inadvertently."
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
        },
        expectedVisibility: {
          type: "string",
          enum: ["private", "public"],
          description: "Optional visibility guard (fails with 409 if the page's visibility changed concurrently)."
        },
        expectedCurrentVersion: {
          type: "integer",
          minimum: 1,
          description: "Optional current version guard (fails with 409 if the live version changed concurrently)."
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
      "Upload an image or video asset (up to 3 MB) for embedding inside Zeron Pages. Assets inherit the visibility of the page(s) referencing them: private on admin.zeron.sh and served on pages.zeron.sh/a/<assetId> only while referenced by an active public page.",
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
        },
        pageId: {
          type: "string",
          description: "Optional page ID or slug to immediately link this asset to."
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
  },
  {
    name: "list_pull_requests",
    description:
      "List pull requests synced into Zeron Admin by Zeron Bot, with filters for repo, state, review status, author, search query, and aggregate review metrics.",
    inputSchema: {
      type: "object",
      properties: {
        repo: { type: "string", description: "Filter by repo (owner/name) or 'all'." },
        state: { type: "string", enum: ["open", "closed", "merged", "all"], description: "PR state filter (default 'open')." },
        reviewStatus: {
          type: "string",
          enum: ["all", "needs_review", "reviewed", "blocking"],
          description: "Filter by AI review coverage or blocking P0/P1 findings."
        },
        author: { type: "string", description: "Filter by GitHub author login." },
        q: { type: "string", description: "Substring search across title, repo, author, or PR number." },
        sort: { type: "string", enum: ["updated", "created", "score_asc"], description: "Sort order." },
        limit: { type: "integer", minimum: 1, maximum: 100, description: "Max rows to return (default 30)." },
        offset: { type: "integer", minimum: 0, description: "Pagination offset." }
      },
      additionalProperties: false
    },
    annotations: { readOnlyHint: true, destructiveHint: false, idempotentHint: true, openWorldHint: false }
  },
  {
    name: "sync_pull_requests",
    description:
      "Sync pull requests from GitHub into Zeron Admin's D1 database using Zeron Bot (the zeronsh GitHub App).",
    inputSchema: {
      type: "object",
      properties: {
        repos: {
          type: "array",
          items: { type: "string" },
          description: "List of owner/name repos to sync (defaults to configured syncedRepos in admin settings)."
        },
        state: { type: "string", enum: ["open", "closed", "all"], description: "GitHub PR states to sync (default 'all')." },
        prNumber: { type: "integer", minimum: 1, description: "Sync a single specific PR number (requires a single repo)." },
        limitPerRepo: { type: "integer", minimum: 1, maximum: 50, description: "Max PRs to fetch per repo (default 30)." }
      },
      additionalProperties: false
    },
    annotations: { readOnlyHint: false, destructiveHint: false, idempotentHint: true, openWorldHint: true }
  },
  {
    name: "get_pull_request",
    description:
      "Fetch full PR metadata, changed files/patches, AI review runs history, and GitHub/admin comments for a specific PR.",
    inputSchema: {
      type: "object",
      properties: {
        repo: { type: "string", description: "Repository full name (owner/name, e.g. 'zeronsh/zeron')." },
        prNumber: { type: "integer", minimum: 1, description: "Pull request number." },
        includeFiles: { type: "boolean", description: "Include changed files and diff patches (default true)." },
        refresh: { type: "boolean", description: "Refresh PR metadata and comments live from GitHub via Zeron Bot (default false)." }
      },
      required: ["repo", "prNumber"],
      additionalProperties: false
    },
    annotations: { readOnlyHint: true, destructiveHint: false, idempotentHint: true, openWorldHint: true }
  },
  {
    name: "trigger_pr_review",
    description:
      "Trigger a Durable Object PR review harness (Anara-style multi-stage review + auto-deep escalation for threading/atomics/security + adversarial verification + Boat.dev VM benchmark/repro execution). Automatically carries a prior completed review forward ($0.00) when the PR head moved via a patch-identical rebase unless force=true. Returns immediately with the queued (or carried) reviewId; poll progress with get_pr_review.",
    inputSchema: {
      type: "object",
      properties: {
        repo: { type: "string", description: "Repository full name (owner/name)." },
        prNumber: { type: "integer", minimum: 1, description: "Pull request number." },
        mode: { type: "string", enum: ["quick", "full", "deep"], description: "Review depth (defaults to admin settings; 'full' auto-escalates to 'deep' on atomics/threading/security diffs)." },
        focus: { type: "string", description: "Optional focus instruction for the reviewer." },
        model: { type: "string", description: "Optional model override (e.g. 'gpt-6.2-sol', 'gpt-6.2-astra')." },
        reasoningEffort: {
          type: "string",
          enum: ["low", "medium", "high", "xhigh", "max", "ultra"],
          description: "Reasoning effort override."
        },
        enableSpecialists: { type: "boolean", description: "Enable specialist passes (concurrency/security/performance/infra/cross-app)." },
        useBoatVm: { type: "boolean", description: "Allow the harness to spin up an isolated Boat.dev VM on demand for benchmark verification/testing/repro." },
        boatMachine: { type: "string", enum: ["small", "default", "large"], description: "Boat.dev VM machine class." },
        autoPostReviews: { type: "boolean", description: "Automatically post the finished review to GitHub via Zeron Bot." },
        force: { type: "boolean", description: "Bypass patch-identical rebase carry and run a brand-new LLM review (default false)." }
      },
      required: ["repo", "prNumber"],
      additionalProperties: false
    },
    annotations: { readOnlyHint: false, destructiveHint: false, idempotentHint: false, openWorldHint: true }
  },
  {
    name: "carry_pr_review",
    description:
      "Verify whether a PR's latest head commit is a patch-identical rebase of its previously completed review (checking every commit's canonical patch-ID and the aggregate diff patch-ID, fail-closed on any changed hunk or truncated patch). If identical, immediately carries the prior review and grade forward onto the new head commit without spending LLM tokens.",
    inputSchema: {
      type: "object",
      properties: {
        repo: { type: "string", description: "Repository full name (owner/name)." },
        prNumber: { type: "integer", minimum: 1, description: "Pull request number." },
        autoPostReviews: { type: "boolean", description: "Post the carried review summary to GitHub pinned to the new head SHA (defaults to admin settings)." }
      },
      required: ["repo", "prNumber"],
      additionalProperties: false
    },
    annotations: { readOnlyHint: false, destructiveHint: false, idempotentHint: true, openWorldHint: true }
  },
  {
    name: "get_pr_review",
    description:
      "Fetch live status, stage timeline, Boat.dev VM execution logs, verified findings, dropped false positives, and deterministic score/grade for a PR review run.",
    inputSchema: {
      type: "object",
      properties: {
        reviewId: { type: "string", description: "Review run ID (rev_...)." }
      },
      required: ["reviewId"],
      additionalProperties: false
    },
    annotations: { readOnlyHint: true, destructiveHint: false, idempotentHint: true, openWorldHint: false }
  },
  {
    name: "list_pr_reviews",
    description: "List recent AI PR review runs across all PRs or for a specific repo/PR.",
    inputSchema: {
      type: "object",
      properties: {
        repo: { type: "string", description: "Optional repo filter (owner/name)." },
        prNumber: { type: "integer", minimum: 1, description: "Optional PR number filter." },
        status: { type: "string", enum: ["queued", "running", "completed", "failed", "canceled"], description: "Optional status filter." },
        limit: { type: "integer", minimum: 1, maximum: 50, description: "Max runs to return (default 20)." }
      },
      additionalProperties: false
    },
    annotations: { readOnlyHint: true, destructiveHint: false, idempotentHint: true, openWorldHint: false }
  },
  {
    name: "post_pr_comment",
    description:
      "Post a top-level or inline diff comment on a GitHub pull request using the caller's connected GitHub account (or Zeron Bot when postAs='bot' or 'auto').",
    inputSchema: {
      type: "object",
      properties: {
        repo: { type: "string", description: "Repository full name (owner/name)." },
        prNumber: { type: "integer", minimum: 1, description: "Pull request number." },
        body: { type: "string", description: "Markdown comment body." },
        path: { type: "string", description: "Optional file path for an inline diff comment." },
        line: { type: "integer", minimum: 1, description: "Optional 1-indexed line number for an inline diff comment." },
        side: { type: "string", enum: ["LEFT", "RIGHT"], description: "Diff side for inline comments (default RIGHT)." },
        headSha: {
          type: "string",
          description: "Head commit SHA of the diff being commented on (required for inline comments to prevent stale-line misattachment)."
        },
        baseSha: {
          type: "string",
          description: "Optional base commit SHA of the diff being commented on; verified alongside headSha before posting inline."
        },
        postAs: {
          type: "string",
          enum: ["user", "bot", "auto"],
          description: "Post as connected GitHub user ('user'), Zeron Bot ('bot'), or user-with-bot-fallback ('auto', default)."
        },
        githubLogin: {
          type: "string",
          description: "Optional specific connected GitHub username to post as when multiple GitHub accounts are connected."
        }
      },
      required: ["repo", "prNumber", "body"],
      additionalProperties: false
    },
    annotations: { readOnlyHint: false, destructiveHint: false, idempotentHint: false, openWorldHint: true }
  },
  {
    name: "submit_pr_review",
    description:
      "Submit a GitHub pull request review (APPROVE, REQUEST_CHANGES, or COMMENT), optionally publishing findings from an AI review run as inline comments.",
    inputSchema: {
      type: "object",
      properties: {
        repo: { type: "string", description: "Repository full name (owner/name)." },
        prNumber: { type: "integer", minimum: 1, description: "Pull request number." },
        event: { type: "string", enum: ["APPROVE", "REQUEST_CHANGES", "COMMENT"], description: "GitHub review event." },
        body: { type: "string", description: "Optional review summary markdown (auto-formatted from reviewId if omitted)." },
        reviewId: { type: "string", description: "Optional AI review run ID whose findings should be attached." },
        includeFindingIds: {
          type: "array",
          items: { type: "string" },
          description: "Subset of finding IDs from reviewId to publish inline."
        },
        postAs: {
          type: "string",
          enum: ["user", "bot", "auto"],
          description: "Submit as connected GitHub user ('user'), Zeron Bot ('bot'), or 'auto' (default)."
        },
        githubLogin: {
          type: "string",
          description: "Optional specific connected GitHub username to submit as when multiple GitHub accounts are connected."
        }
      },
      required: ["repo", "prNumber", "event"],
      additionalProperties: false
    },
    annotations: { readOnlyHint: false, destructiveHint: false, idempotentHint: false, openWorldHint: true }
  },
  {
    name: "list_pr_contributors",
    description:
      "List PR contributors/authors tracked in Zeron Admin with merged PR counts, total PRs, merge rates, average review score/grade, clean review rates, findings breakdown, weekly trend, and AI review token/cost spend.",
    inputSchema: {
      type: "object",
      properties: {
        range: {
          type: "string",
          enum: ["7d", "30d", "90d", "all"],
          description: "Time window filter (default 'all')."
        },
        repo: { type: "string", description: "Optional repository filter (owner/name) or 'all'." },
        q: { type: "string", description: "Optional search query matching contributor login or repository." },
        sort: {
          type: "string",
          enum: ["merged", "total", "score", "reviewed", "cost", "recent"],
          description: "Sort order (default 'merged')."
        },
        includeBots: {
          type: "boolean",
          description: "Include automated bot accounts like dependabot (default false)."
        }
      },
      additionalProperties: false
    },
    annotations: { readOnlyHint: true, destructiveHint: false, idempotentHint: true, openWorldHint: false }
  },
  {
    name: "get_pr_contributor",
    description:
      "Get a single contributor's full PR profile: merged/open/closed PR stats, average score/grade, grade distribution, score trajectory, repo breakdown, recent review findings, and their pull requests.",
    inputSchema: {
      type: "object",
      properties: {
        login: { type: "string", description: "GitHub username (login) of the contributor." },
        range: {
          type: "string",
          enum: ["7d", "30d", "90d", "all"],
          description: "Time window filter (default 'all')."
        },
        repo: { type: "string", description: "Optional repository filter (owner/name)." }
      },
      required: ["login"],
      additionalProperties: false
    },
    annotations: { readOnlyHint: true, destructiveHint: false, idempotentHint: true, openWorldHint: false }
  },
  {
    name: "get_admin_settings",
    description: "Read current Zeron Admin settings (synced repos, PR review harness defaults, Boat.dev VM settings).",
    inputSchema: { type: "object", properties: {}, additionalProperties: false },
    annotations: { readOnlyHint: true, destructiveHint: false, idempotentHint: true, openWorldHint: false }
  },
  {
    name: "update_admin_settings",
    description: "Update Zeron Admin workspace settings (synced repos, reviewer model/depth, Boat.dev VM defaults, custom instructions).",
    inputSchema: {
      type: "object",
      properties: {
        syncedRepos: { type: "array", items: { type: "string" }, description: "Repositories synced by Zeron Bot (owner/name)." },
        autoSyncEnabled: { type: "boolean" },
        defaultModel: { type: "string" },
        defaultReasoningEffort: { type: "string", enum: ["low", "medium", "high", "xhigh", "max", "ultra"] },
        reviewDepth: { type: "string", enum: ["quick", "full", "deep"] },
        enableSpecialists: { type: "boolean" },
        enableBoatVm: { type: "boolean" },
        boatMachine: { type: "string", enum: ["small", "default", "large"] },
        autoPostReviews: { type: "boolean" },
        customInstructions: { type: "string" }
      },
      additionalProperties: false
    },
    annotations: { readOnlyHint: false, destructiveHint: false, idempotentHint: true, openWorldHint: false }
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
  if (name === "lookup_cloud_account" || name === "grant_cloud_credits") {
    const res = await adminCredits(env, actor, name === "lookup_cloud_account" ? "lookup" : "grant", args);
    return { result: res.ok ? toolOk(res.data) : toolError(res.error, res.message) };
  }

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
        cssUrl: `${pubOrigin}/kit/${PAGES_KIT_VERSION}/zeron-page.css`,
        jsUrl: `${pubOrigin}/kit/${PAGES_KIT_VERSION}/zeron-page.js`,
        guideUrl: `${pubOrigin}/kit/${PAGES_KIT_VERSION}/guide.md`,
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
    name === "upload_page_asset" ||
    name === "list_pull_requests" ||
    name === "sync_pull_requests" ||
    name === "get_pull_request" ||
    name === "trigger_pr_review" ||
    name === "carry_pr_review" ||
    name === "get_pr_review" ||
    name === "list_pr_reviews" ||
    name === "post_pr_comment" ||
    name === "submit_pr_review" ||
    name === "list_pr_contributors" ||
    name === "get_pr_contributor" ||
    name === "get_admin_settings" ||
    name === "update_admin_settings";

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
      const warnings = lintPageHtml(html);
      return {
        result: toolOk({
          ...(res as unknown as Record<string, unknown>),
          warnings
        })
      };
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
          slug: args.slug,
          expectedVersion: args.expectedVersion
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
      const res = await rollbackPage(env.ERRORS_DB, url, actor, pageId, version, nowMs, env.BLOBS, {
        expectedVisibility: args.expectedVisibility,
        expectedCurrentVersion: args.expectedCurrentVersion
      });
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
      const res = await uploadPageAsset(
        env.ERRORS_DB,
        env.BLOBS,
        url,
        actor,
        { contentType, dataBase64, pageId: strArg(args, "pageId") },
        nowMs
      );
      if (!res.ok) return { result: toolError(res.error, res.message) };
      return { result: toolOk(res as unknown as Record<string, unknown>) };
    }
    case "list_pull_requests": {
      const res = await listPullRequestsService(env, {
        repo: strArg(args, "repo"),
        state: (strArg(args, "state") as "open" | "closed" | "merged" | "all" | undefined) ?? "open",
        reviewFilter: (strArg(args, "reviewStatus") as "all" | "needs_review" | "reviewed" | "blocking" | undefined) ?? "all",
        author: strArg(args, "author"),
        q: strArg(args, "q"),
        sort: (strArg(args, "sort") as "updated" | "created" | "score_asc" | undefined) ?? "updated",
        limit: numArg(args, "limit") ?? 30,
        offset: numArg(args, "offset") ?? 0
      });
      return { result: toolOk(res as unknown as Record<string, unknown>) };
    }
    case "sync_pull_requests": {
      const repos = Array.isArray(args.repos)
        ? args.repos.filter((r): r is string => typeof r === "string")
        : undefined;
      const res = await syncPullRequestsService(
        env,
        {
          repos,
          state: (strArg(args, "state") as "open" | "closed" | "all" | undefined) ?? "all",
          prNumber: numArg(args, "prNumber"),
          limitPerRepo: numArg(args, "limitPerRepo") ?? 30,
          adminOrigin: url.origin
        },
        nowMs
      );
      return { result: toolOk(res as unknown as Record<string, unknown>) };
    }
    case "get_pull_request": {
      const repo = strArg(args, "repo")?.trim();
      const prNumber = numArg(args, "prNumber");
      if (!repo || !prNumber) {
        return { result: toolError("invalid_arguments", "Both repo and prNumber are required.") };
      }
      const detail = await getPullRequestDetailService(
        env,
        repo,
        prNumber,
        {
          includeFiles: boolArg(args, "includeFiles") ?? true,
          refreshFromGitHub: boolArg(args, "refresh") ?? false,
          userId: actor.userId
        },
        nowMs
      );
      if (!detail) return { result: toolError("not_found", `Pull request ${repo}#${prNumber} not found.`) };
      return { result: toolOk(detail as unknown as Record<string, unknown>) };
    }
    case "trigger_pr_review": {
      const repo = strArg(args, "repo")?.trim();
      const prNumber = numArg(args, "prNumber");
      if (!repo || !prNumber) {
        return { result: toolError("invalid_arguments", "Both repo and prNumber are required.") };
      }
      const started = await triggerPrReviewService(
        env,
        actor,
        url.origin,
        {
          repo,
          prNumber,
          mode: strArg(args, "mode") as ReviewDepth | undefined,
          focus: strArg(args, "focus"),
          model: strArg(args, "model"),
          reasoningEffort: strArg(args, "reasoningEffort") as ReasoningEffort | undefined,
          enableSpecialists: boolArg(args, "enableSpecialists"),
          useBoatVm: boolArg(args, "useBoatVm"),
          boatMachine: strArg(args, "boatMachine") as BoatMachineClass | undefined,
          autoPostReviews: boolArg(args, "autoPostReviews"),
          force: boolArg(args, "force")
        },
        nowMs
      );
      if (!started.ok) return { result: toolError("trigger_failed", started.error) };
      return { result: toolOk(started as unknown as Record<string, unknown>) };
    }
    case "carry_pr_review": {
      const repo = strArg(args, "repo")?.trim();
      const prNumber = numArg(args, "prNumber");
      if (!repo || !prNumber) {
        return { result: toolError("invalid_arguments", "Both repo and prNumber are required.") };
      }
      const res = await tryCarryReviewAcrossRebaseService(
        env,
        actor,
        url.origin,
        {
          repo,
          prNumber,
          autoPostReviews: boolArg(args, "autoPostReviews")
        },
        nowMs
      );
      return { result: toolOk(res as unknown as Record<string, unknown>) };
    }
    case "get_pr_review": {
      const reviewId = strArg(args, "reviewId")?.trim();
      if (!reviewId) return { result: toolError("invalid_arguments", "reviewId is required.") };
      const review = await getPrReviewService(env, reviewId);
      if (!review) return { result: toolError("not_found", `Review ${reviewId} not found.`) };
      return { result: toolOk({ review } as unknown as Record<string, unknown>) };
    }
    case "list_pr_reviews": {
      const repo = strArg(args, "repo")?.trim();
      const prNumber = numArg(args, "prNumber");
      const status = strArg(args, "status")?.trim();
      const limit = Math.min(50, Math.max(1, numArg(args, "limit") ?? 20));
      const where: string[] = [];
      const binds: unknown[] = [];
      if (repo) {
        where.push("repo = ?");
        binds.push(repo);
      }
      if (prNumber) {
        where.push("pr_number = ?");
        binds.push(prNumber);
      }
      if (status) {
        where.push("status = ?");
        binds.push(status);
      }
      const whereSql = where.length > 0 ? `WHERE ${where.join(" AND ")}` : "";
      const rows = await env.ERRORS_DB.prepare(
        `SELECT id, repo, pr_number, head_sha, status, stage, mode, model, risk_tier,
                specialists_json, coverage_json, carried_from_review_id, carried_from_head_sha,
                use_boat_vm, boat_vm_status, score, grade, penalty,
                input_tokens, cached_input_tokens, output_tokens, reasoning_tokens,
                total_tokens, llm_calls, estimated_cost_usd, error_message,
                triggered_by_email, posted_to_github_at, created_at, completed_at
         FROM admin_pr_reviews ${whereSql} ORDER BY created_at DESC LIMIT ?`
      )
        .bind(...binds, limit)
        .all();
      return { result: toolOk({ items: rows.results }) };
    }
    case "post_pr_comment": {
      const repo = strArg(args, "repo")?.trim();
      const prNumber = numArg(args, "prNumber");
      const body = strArg(args, "body");
      if (!repo || !prNumber || !body) {
        return { result: toolError("invalid_arguments", "repo, prNumber, and body are required.") };
      }
      const res = await postPrCommentService(
        env,
        actor,
        {
          repo,
          prNumber,
          body,
          path: strArg(args, "path"),
          line: numArg(args, "line"),
          side: strArg(args, "side") as "LEFT" | "RIGHT" | undefined,
          headSha: strArg(args, "headSha"),
          baseSha: strArg(args, "baseSha"),
          postAs: (strArg(args, "postAs") as "user" | "bot" | "auto" | undefined) ?? "auto",
          githubLogin: strArg(args, "githubLogin")
        },
        nowMs
      );
      if (!res.ok) return { result: toolError("comment_failed", res.error) };
      return { result: toolOk(res as unknown as Record<string, unknown>) };
    }
    case "submit_pr_review": {
      const repo = strArg(args, "repo")?.trim();
      const prNumber = numArg(args, "prNumber");
      const event = strArg(args, "event") as "APPROVE" | "REQUEST_CHANGES" | "COMMENT" | undefined;
      if (!repo || !prNumber || !event) {
        return { result: toolError("invalid_arguments", "repo, prNumber, and event are required.") };
      }
      const includeFindingIds = Array.isArray(args.includeFindingIds)
        ? args.includeFindingIds.filter((x): x is string => typeof x === "string")
        : undefined;
      const res = await submitPrReviewService(
        env,
        actor,
        url.origin,
        {
          repo,
          prNumber,
          event,
          body: strArg(args, "body"),
          reviewId: strArg(args, "reviewId"),
          includeFindingIds,
          postAs: (strArg(args, "postAs") as "user" | "bot" | "auto" | undefined) ?? "auto",
          githubLogin: strArg(args, "githubLogin")
        },
        nowMs
      );
      if (!res.ok) return { result: toolError("review_submit_failed", res.error) };
      return { result: toolOk(res as unknown as Record<string, unknown>) };
    }
    case "list_pr_contributors": {
      const res = await listContributorsService(
        env,
        {
          range: strArg(args, "range") ?? "all",
          repo: strArg(args, "repo"),
          q: strArg(args, "q"),
          sort: strArg(args, "sort") ?? "merged",
          includeBots: boolArg(args, "includeBots") ?? false
        },
        nowMs
      );
      return { result: toolOk(res as unknown as Record<string, unknown>) };
    }
    case "get_pr_contributor": {
      const login = strArg(args, "login")?.trim();
      if (!login) {
        return { result: toolError("invalid_arguments", "login is required.") };
      }
      const res = await getContributorProfileService(
        env,
        login,
        {
          range: strArg(args, "range") ?? "all",
          repo: strArg(args, "repo")
        },
        nowMs
      );
      if (!res) return { result: toolError("not_found", `Contributor @${login} was not found.`) };
      return { result: toolOk(res as unknown as Record<string, unknown>) };
    }
    case "get_admin_settings": {
      const settings = await loadAdminSettings(env);
      return { result: toolOk({ settings } as unknown as Record<string, unknown>) };
    }
    case "update_admin_settings": {
      const syncedRepos = Array.isArray(args.syncedRepos)
        ? args.syncedRepos.filter((r): r is string => typeof r === "string")
        : undefined;
      try {
        const settings = await saveAdminSettings(
          env,
          {
            syncedRepos,
            autoSyncEnabled: boolArg(args, "autoSyncEnabled"),
            defaultModel: strArg(args, "defaultModel"),
            defaultReasoningEffort: strArg(args, "defaultReasoningEffort") as ReasoningEffort | undefined,
            reviewDepth: strArg(args, "reviewDepth") as ReviewDepth | undefined,
            enableSpecialists: boolArg(args, "enableSpecialists"),
            enableBoatVm: boolArg(args, "enableBoatVm"),
            boatMachine: strArg(args, "boatMachine") as BoatMachineClass | undefined,
            autoPostReviews: boolArg(args, "autoPostReviews"),
            customInstructions: strArg(args, "customInstructions")
          },
          actor,
          nowMs
        );
        return { result: toolOk({ ok: true, settings } as unknown as Record<string, unknown>) };
      } catch (err) {
        if (err instanceof AdminRepoVerificationError) {
          return { result: toolError(err.code, err.message) };
        }
        throw err;
      }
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
      return rpcResult(id, { tools: canGrantCredits(actor) ? [...TOOLS, ...CREDIT_TOOLS] : TOOLS });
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
    if (auth.status === 503) {
      return jsonResponse(
        {
          error: auth.reason,
          message: "Could not verify token revocation or admin authorization."
        },
        503
      );
    }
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
