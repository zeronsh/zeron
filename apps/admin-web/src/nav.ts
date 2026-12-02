/**
 * Expandable navigation registry for `admin.zeron.sh`.
 *
 * Adding a new admin surface (e.g. Users, Organizations, Cloud Usage, Releases)
 * requires registering a page id here, adding its route matcher, and rendering
 * the page component inside `<AppShell>` in `App.tsx`.
 */

export type AdminPageId = "errors" | "pages";

export interface AdminNavItem {
  id: AdminPageId;
  label: string;
  path: string;
  keywords: string[];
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
    ],
  },
];

export function resolveAdminPage(pathname: string): AdminPageId {
  const clean = pathname.replace(/\/+$/, "") || "/";
  if (clean === "/pages" || clean.startsWith("/pages/")) {
    return "pages";
  }
  return "errors";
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
