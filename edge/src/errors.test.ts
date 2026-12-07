import { describe, expect, it } from "vitest";
import { isAdminAllowed, isSuperadmin, signCookiePayload, verifyCookiePayload } from "./admin-auth";
import {
  buildFtsQuery,
  computeFingerprint,
  normalizeMessageForFingerprint,
  primaryLocationFromStack,
  scrubText
} from "./errors";

describe("error scrubbing & fingerprinting", () => {
  it("scrubs home directory usernames and bearer/api tokens", () => {
    const raw =
      "failed at /Users/alice/dev/zeron/file.rs and /home/bob/.zeron/db and C:\\Users\\carol\\AppData with Bearer eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.abc1234567890 and ghp_secret1234567890";
    const scrubbed = scrubText(raw);
    expect(scrubbed).not.toContain("alice");
    expect(scrubbed).not.toContain("bob");
    expect(scrubbed).not.toContain("carol");
    expect(scrubbed).not.toContain("eyJhbGci");
    expect(scrubbed).not.toContain("ghp_secret");
    expect(scrubbed).toContain("/Users/<redacted>/dev/zeron/file.rs");
    expect(scrubbed).toContain("/home/<redacted>/.zeron/db");
    expect(scrubbed).toContain("C:\\Users\\<redacted>\\AppData");
    expect(scrubbed).toContain("Bearer <redacted>");
  });

  it("normalizes volatile values so identical crashes group together", () => {
    const a = normalizeMessageForFingerprint(
      "panic in chat 550e8400-e29b-41d4-a716-446655440000 at 0x7ff612345678\nsecond line"
    );
    const b = normalizeMessageForFingerprint(
      "panic in chat 11111111-2222-3333-4444-555555555555 at 0x104000abc\nother line"
    );
    expect(a).toBe(b);
    expect(a).toBe("panic in chat <uuid> at <hex>");
  });

  it("extracts primary app frame from Rust and Luau stacks", () => {
    const rust = `
   0: std::backtrace_rs::backtrace::trace
   1: zgx::compose::virtual_list
             at /Users/dev/.cargo/git/checkouts/zgx-123/e9055ac/crates/zgx/src/compose.rs:4715:29
`;
    expect(primaryLocationFromStack(rust)).toBe("crates/zgx/src/compose.rs:4715");

    const luau = `ui/screens/chat/transcript.luau:412: attempt to index nil with 'id'`;
    expect(primaryLocationFromStack(luau)).toBe("ui/screens/chat/transcript.luau:412");
  });

  it("groups same panic across column variations and checkout prefixes", () => {
    const fp1 = computeFingerprint(
      "panic",
      "desktop",
      "duplicate virtual list child key",
      "/Users/a/.cargo/git/checkouts/zgx/abc/crates/zgx/src/compose.rs:4715:29"
    );
    const fp2 = computeFingerprint(
      "panic",
      "desktop",
      "duplicate virtual list child key",
      "/home/b/.cargo/git/checkouts/zgx/def/crates/zgx/src/compose.rs:4715:30"
    );
    expect(fp1).toBe(fp2);
  });

  it("builds safe FTS5 queries from punctuation-heavy input", () => {
    expect(buildFtsQuery("")).toBeNull();
    expect(buildFtsQuery("   ")).toBeNull();
    expect(buildFtsQuery("duplicate virtual list")).toBe('"duplicate"* AND "virtual"* AND "list"*');
    expect(buildFtsQuery('compose.rs:4715 "alice@zeron.sh"')).toBe('"compose.rs:4715"* AND "alice@zeron.sh"*');
  });
});

describe("admin WorkOS authorization (ADMIN_ACCESS)", () => {
  it("fails closed in production when ADMIN_ACCESS is unset, allows in dev", () => {
    expect(isAdminAllowed({ AUTH_MODE: "workos" }, { userId: "user_1", email: "a@zeron.sh" })).toBe(false);
    expect(isAdminAllowed({ AUTH_MODE: "workos", ADMIN_ACCESS: "   " }, { userId: "user_1", email: "a@zeron.sh" })).toBe(false);
    expect(isAdminAllowed({ AUTH_MODE: "dev" }, { userId: "user_1", email: "a@zeron.sh" })).toBe(true);
  });

  it("matches by WorkOS user id, exact email, @domain, and org id", () => {
    const env = {
      AUTH_MODE: "workos",
      ADMIN_ACCESS: "user_founder, Alice@Example.com, @zeron.sh, org_staff"
    };
    expect(isAdminAllowed(env, { userId: "user_founder", email: "other@gmail.com" })).toBe(true);
    expect(isAdminAllowed(env, { userId: "user_2", email: "alice@example.com" })).toBe(true);
    expect(isAdminAllowed(env, { userId: "user_3", email: "bob@ZERON.SH" })).toBe(true);
    expect(isAdminAllowed(env, { userId: "user_4", email: "contractor@ext.io", orgIds: ["org_staff"] })).toBe(true);
    expect(isAdminAllowed(env, { userId: "user_5", email: "evil@notzeron.sh", orgIds: ["org_other"] })).toBe(false);
    expect(isAdminAllowed(env, { userId: "user_6", email: "@zeron.sh" })).toBe(false);
  });

  it("admits ZERON_SUPERADMIN members as admins, and only them as superadmins", () => {
    const env = { AUTH_MODE: "workos", ADMIN_ACCESS: "@zeron.sh", ZERON_SUPERADMIN: "founder@zeron.sh, user_wing" };
    const founder = { userId: "user_1", email: "Founder@zeron.sh" };
    const wing = { userId: "user_wing", email: "wing@elsewhere.io" };
    const maintainer = { userId: "user_2", email: "maintainer@zeron.sh" };
    expect(isSuperadmin(env, founder)).toBe(true);
    expect(isSuperadmin(env, wing)).toBe(true);
    expect(isAdminAllowed(env, wing)).toBe(true);
    expect(isSuperadmin(env, maintainer)).toBe(false);
    expect(isAdminAllowed(env, maintainer)).toBe(true);
    expect(isSuperadmin({ AUTH_MODE: "workos", ADMIN_ACCESS: "@zeron.sh" }, founder)).toBe(false);
    expect(isSuperadmin({ AUTH_MODE: "dev" }, maintainer)).toBe(true);
  });

  it("signs and verifies session cookies with tamper detection", async () => {
    const signed = await signCookiePayload("secret-1", { userId: "user_1", exp: 123 });
    expect(await verifyCookiePayload("secret-1", signed)).toEqual({ userId: "user_1", exp: 123 });
    expect(await verifyCookiePayload("secret-2", signed)).toBeUndefined();
    expect(await verifyCookiePayload("secret-1", `${signed}x`)).toBeUndefined();
    expect(await verifyCookiePayload("secret-1", "malformed")).toBeUndefined();
  });
});
