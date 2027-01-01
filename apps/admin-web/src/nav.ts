/**
 * Expandable navigation registry for `admin.zeron.sh`.
 *
 * Adding a new admin surface (e.g. Users, Organizations, Cloud Usage, Releases)
 * requires registering a page id here, adding its route matcher, and rendering
 * the page component inside `<AppShell>` in `App.tsx`.
 */

export type AdminPageId = "errors" | "prs" | "contributors" | "pages" | "settings" | "users" | "credits";
export type SettingsTabId = "general" | "reviewer" | "connections" | "access";

export interface PrRouteTarget {
  owner: string;
  repo: string;
  prNumber: number;
}

export interface AdminNavItem {
  id: AdminPageId;
  label: string;
  path: string;
  keywords: string[];
  /** Shown only to ZERON_SUPERADMIN members (the edge enforces it too). */
  superadminOnly?: boolean;
}

export interface AdminNavGroup {
  id: string;
  label: string;
  items: AdminNavItem[];
}

export const ADMIN_NAV_GROUPS: readonly AdminNavGroup[] = [
  {
    id: "monitor",
    label: "Monitor",
    items: [
      {
        id: "errors",
        label: "Errors",
        path: "/errors",
        keywords: ["crashes", "panics", "issues", "telemetry", "exceptions"],
      },
      {
        id: "prs",
        label: "Pull Requests",
        path: "/prs",
        keywords: ["pr", "review", "github", "diff", "bot", "boat", "vm", "harness"],
      },
      {
        id: "contributors",
        label: "Contributors",
        path: "/contributors",
        keywords: [
          "people",
          "authors",
          "profiles",
          "leaderboard",
          "grades",
          "scores",
          "merged",
          "contributors",
        ],
      },
    ],
  },
  {
    id: "accounts",
    label: "Accounts",
    items: [
      {
        id: "credits",
        label: "Cloud credits",
        path: "/credits",
        keywords: ["billing", "grant", "email", "add credits"],
        superadminOnly: true,
      },
      {
        id: "users",
        label: "Users",
        path: "/users",
        keywords: ["delete user", "account deletion", "privacy", "gdpr", "erase"],
        superadminOnly: true,
      },
    ],
  },
  {
    id: "workspace",
    label: "Workspace",
    items: [
      {
        id: "pages",
        label: "Pages",
        path: "/pages",
        keywords: ["docs", "reports", "briefs", "html", "share", "published", "artifacts"],
      },
      {
        id: "settings",
        label: "Settings",
        path: "/settings",
        keywords: [
          "config",
          "repos",
          "github",
          "chatgpt",
          "openai",
          "oauth",
          "codex",
          "boat",
          "vm",
          "mcp",
          "preferences",
          "admin",
        ],
      },
    ],
  },
];

export function navGroupsFor(superadmin: boolean): AdminNavGroup[] {
  return ADMIN_NAV_GROUPS.map((group) => ({
    ...group,
    items: group.items.filter((item) => superadmin || !item.superadminOnly),
  })).filter((group) => group.items.length > 0);
}

export function resolveAdminPage(pathname: string): AdminPageId {
  const clean = pathname.replace(/\/+$/, "") || "/";
  if (clean === "/credits") return "credits";
  if (clean === "/users") return "users";
  if (clean === "/prs" || clean.startsWith("/prs/")) {
    return "prs";
  }
  if (clean === "/contributors" || clean.startsWith("/contributors/")) {
    return "contributors";
  }
  if (clean === "/pages" || clean.startsWith("/pages/")) {
    return "pages";
  }
  if (
    clean === "/settings" ||
    clean.startsWith("/settings/") ||
    clean === "/connections/chatgpt" ||
    clean.startsWith("/connections/chatgpt/") ||
    clean === "/connections/github" ||
    clean.startsWith("/connections/github/")
  ) {
    return "settings";
  }
  return "errors";
}

export function resolveContributorLogin(pathname: string): string | null {
  const clean = pathname.replace(/\/+$/, "") || "/";
  if (!clean.startsWith("/contributors/")) return null;
  const raw = clean.slice("/contributors/".length).split("/")[0] ?? "";
  if (!raw) return null;
  try {
    return decodeURIComponent(raw);
  } catch {
    return raw;
  }
}

export function resolvePageSlug(pathname: string): string | null {
  const clean = pathname.replace(/\/+$/, "") || "/";
  if (!clean.startsWith("/pages/")) return null;
  const raw = clean.slice("/pages/".length).split("/")[0] ?? "";
  if (!raw) return null;
  try {
    return decodeURIComponent(raw);
  } catch {
    return raw;
  }
}

export function resolvePrRoute(pathname: string): PrRouteTarget | null {
  const clean = pathname.replace(/\/+$/, "") || "/";
  const match = /^\/prs\/([^/]+)\/([^/]+)\/(\d+)$/.exec(clean);
  if (!match) return null;
  const prNumber = Number(match[3]);
  if (!Number.isInteger(prNumber) || prNumber <= 0) return null;
  try {
    return {
      owner: decodeURIComponent(match[1]!),
      repo: decodeURIComponent(match[2]!),
      prNumber,
    };
  } catch {
    return {
      owner: match[1]!,
      repo: match[2]!,
      prNumber,
    };
  }
}

export function resolveSettingsTab(pathname: string): SettingsTabId {
  const clean = pathname.replace(/\/+$/, "") || "/";
  if (
    clean === "/connections/chatgpt" ||
    clean.startsWith("/connections/chatgpt/") ||
    clean === "/connections/github" ||
    clean.startsWith("/connections/github/") ||
    clean === "/settings/connections"
  ) {
    return "connections";
  }
  if (clean === "/settings/reviewer") return "reviewer";
  if (clean === "/settings/access") return "access";
  return "general";
}

