export type AdminPageId = "errors" | "users";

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
        superadminOnly: true,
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
  if (clean === "/" || clean === "/errors" || clean === "/admin") {
    return "errors";
  }
  if (clean === "/users") return "users";
  return "errors";
}
