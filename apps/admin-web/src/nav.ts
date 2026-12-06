export type AdminPageId = "errors" | "users";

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
    id: "accounts",
    label: "Accounts",
    items: [
      {
        id: "users",
        label: "Users",
        path: "/users",
        keywords: ["delete user", "account deletion", "privacy", "gdpr", "erase"],
      },
    ],
  },
];

export function resolveAdminPage(pathname: string): AdminPageId {
  const clean = pathname.replace(/\/+$/, "") || "/";
  if (clean === "/" || clean === "/errors" || clean === "/admin") {
    return "errors";
  }
  if (clean === "/users") return "users";
  return "errors";
}
