import { describe, expect, it } from "vitest";
import { DEFAULT_ORG_POLICIES, orgRoomName, parseOrgPolicyPatch } from "./org-policies";
import {
  HOST_KINDS,
  ORG_SHARE_ROLES,
  PRESENCE_STATES,
  SHARE_MEMBER_ROLES,
  isHostKind,
  isOrgShareRole,
  isPresenceState,
  isShareMemberRole
} from "./share-types";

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

describe("share type guards", () => {
  it("validates host kinds, org share roles, member roles, and presence states", () => {
    expect([...HOST_KINDS].sort()).toEqual(["local", "org_cloud", "personal_cloud"]);
    expect([...ORG_SHARE_ROLES].sort()).toEqual(["driver", "none", "viewer"]);
    expect([...SHARE_MEMBER_ROLES].sort()).toEqual(["driver", "viewer"]);
    expect([...PRESENCE_STATES].sort()).toEqual(["commenting", "left", "typing", "viewing"]);

    for (const kind of HOST_KINDS) expect(isHostKind(kind)).toBe(true);
    for (const invalid of ["cloud", "owner", "", null, 42]) expect(isHostKind(invalid)).toBe(false);

    for (const role of ORG_SHARE_ROLES) expect(isOrgShareRole(role)).toBe(true);
    for (const invalid of ["owner", "admin", "", null, 1]) expect(isOrgShareRole(invalid)).toBe(false);

    for (const role of SHARE_MEMBER_ROLES) expect(isShareMemberRole(role)).toBe(true);
    for (const invalid of ["none", "owner", "", undefined]) {
      expect(isShareMemberRole(invalid)).toBe(false);
    }

    for (const state of PRESENCE_STATES) expect(isPresenceState(state)).toBe(true);
    for (const invalid of ["idle", "offline", "", null, {}]) {
      expect(isPresenceState(invalid)).toBe(false);
    }
  });
});
