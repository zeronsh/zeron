export interface OrgPolicies {
  allowWholeOrgShare: boolean;
  allowLocalHostDrivers: boolean;
  allowLocalVaultLeases: boolean;
  defaultLocalApprovalOwnerOnly: boolean;
  orgCloudEnabled: boolean;
  orgCloudMemberMonthlyCreditCap: number | null;
}

export const DEFAULT_ORG_POLICIES: OrgPolicies = {
  allowWholeOrgShare: true,
  allowLocalHostDrivers: true,
  allowLocalVaultLeases: false,
  defaultLocalApprovalOwnerOnly: true,
  orgCloudEnabled: false,
  orgCloudMemberMonthlyCreditCap: null
};

export const BOOLEAN_POLICY_KEYS = new Set<keyof OrgPolicies>([
  "allowWholeOrgShare",
  "allowLocalHostDrivers",
  "allowLocalVaultLeases",
  "defaultLocalApprovalOwnerOnly",
  "orgCloudEnabled"
]);

export const ALL_POLICY_KEYS = new Set<string>([
  ...BOOLEAN_POLICY_KEYS,
  "orgCloudMemberMonthlyCreditCap"
]);

const MAX_MONTHLY_CREDIT_CAP = 1_000_000_000;

export const orgRoomName = (orgId: string): string => `org1/${orgId}`;

/** Validate a partial `OrgPolicies` patch strictly without coercing types. */
export const parseOrgPolicyPatch = (raw: unknown): Partial<OrgPolicies> | undefined => {
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) return undefined;
  const entries = Object.entries(raw as Record<string, unknown>);
  if (entries.length === 0) return undefined;
  const patch: Partial<OrgPolicies> = {};
  for (const [key, value] of entries) {
    if (!ALL_POLICY_KEYS.has(key)) return undefined;
    if (key === "orgCloudMemberMonthlyCreditCap") {
      if (
        value !== null &&
        (typeof value !== "number" || !Number.isFinite(value) || value < 0 || value > MAX_MONTHLY_CREDIT_CAP)
      ) {
        return undefined;
      }
      patch.orgCloudMemberMonthlyCreditCap = value;
      continue;
    }
    if (typeof value !== "boolean") return undefined;
    (patch as Record<string, boolean>)[key] = value;
  }
  return patch;
};
