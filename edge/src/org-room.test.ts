import { describe, expect, it } from "vitest";
import { DEFAULT_ORG_POLICIES, orgRoomName, parseOrgPolicyPatch } from "./org-policies";

describe("org-room helpers", () => {
  it("formats room names as org1/{orgId}", () => {
    expect(orgRoomName("org_123")).toBe("org1/org_123");
  });

  it("exposes expected policy defaults", () => {
    expect(DEFAULT_ORG_POLICIES).toEqual({
      allowWholeOrgShare: true,
      allowLocalHostDrivers: true,
      allowLocalVaultLeases: false,
      defaultLocalApprovalOwnerOnly: true,
      orgCloudEnabled: false,
      orgCloudMemberMonthlyCreditCap: null
    });
  });

  it("validates partial policy patches strictly", () => {
    expect(parseOrgPolicyPatch({ allowWholeOrgShare: false })).toEqual({ allowWholeOrgShare: false });
    expect(
      parseOrgPolicyPatch({
        allowLocalHostDrivers: false,
        allowLocalVaultLeases: true,
        defaultLocalApprovalOwnerOnly: false,
        orgCloudEnabled: true,
        orgCloudMemberMonthlyCreditCap: 500
      })
    ).toEqual({
      allowLocalHostDrivers: false,
      allowLocalVaultLeases: true,
      defaultLocalApprovalOwnerOnly: false,
      orgCloudEnabled: true,
      orgCloudMemberMonthlyCreditCap: 500
    });
    expect(parseOrgPolicyPatch({ orgCloudMemberMonthlyCreditCap: null })).toEqual({
      orgCloudMemberMonthlyCreditCap: null
    });
    expect(parseOrgPolicyPatch({ orgCloudMemberMonthlyCreditCap: 0 })).toEqual({
      orgCloudMemberMonthlyCreditCap: 0
    });

    for (const invalid of [
      null,
      undefined,
      "string",
      42,
      [],
      {},
      { unknownKey: true },
      { allowWholeOrgShare: "true" },
      { allowLocalHostDrivers: 1 },
      { allowLocalVaultLeases: null },
      { defaultLocalApprovalOwnerOnly: "false" },
      { orgCloudEnabled: 0 },
      { orgCloudMemberMonthlyCreditCap: "100" },
      { orgCloudMemberMonthlyCreditCap: -1 },
      { orgCloudMemberMonthlyCreditCap: Number.NaN },
      { orgCloudMemberMonthlyCreditCap: Number.POSITIVE_INFINITY },
      { allowWholeOrgShare: false, extra: 1 }
    ]) {
      expect(parseOrgPolicyPatch(invalid), JSON.stringify(invalid)).toBeUndefined();
    }
  });
});
