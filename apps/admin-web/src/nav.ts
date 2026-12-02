/**
 * Expandable navigation registry for `admin.zeron.sh`.
 *
 * Adding a new admin surface (e.g. Users, Organizations, Cloud Usage, Releases)
 * requires registering a page id here, adding its route matcher, and rendering
 * the page component inside `<AppShell>` in `App.tsx`.
 */

export type AdminPageId = "errors";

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
];

export function resolveAdminPage(pathname: string): AdminPageId {
  const clean = pathname.replace(/\/+$/, "") || "/";
  if (clean === "/" || clean === "/errors" || clean === "/admin") {
    return "errors";
  }
  return "errors";
}
