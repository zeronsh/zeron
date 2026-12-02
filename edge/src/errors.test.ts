import { describe, expect, it } from "vitest";
import { isAdminAllowed, signCookiePayload, verifyCookiePayload } from "./admin-auth";
import {
  buildFtsQuery,
  computeFingerprint,
  isTransientDurableObjectError,
  normalizeLocationForFingerprint,
  normalizeMessageForFingerprint,
  primaryLocationFromStack,
  scrubText
} from "./errors";
import { forward } from "./forward";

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

  it("normalizes dynamic HTTP route locations so per-device/org worker errors group together", () => {
    expect(
      normalizeLocationForFingerprint("GET /device/cloud-550e8400-e29b-41d4-a716-446655440000/status")
    ).toBe("GET /device/cloud-:id/status");
    expect(
      normalizeLocationForFingerprint("GET /device/cloud-11111111-2222-3333-4444-555555555555/status")
    ).toBe("GET /device/cloud-:id/status");
    expect(normalizeLocationForFingerprint("GET /device/dev_abc123/status")).toBe("GET /device/:id/status");
    expect(normalizeLocationForFingerprint("POST /cloud/org_123/wake")).toBe("POST /cloud/:orgId/wake");
    expect(normalizeLocationForFingerprint("POST /cloud/org_456/sessions/chat-99/sleep")).toBe(
      "POST /cloud/:orgId/sessions/:id/sleep"
    );
    expect(normalizeLocationForFingerprint("GET /chat2/abc123/tail")).toBe("GET /chat2/:id/tail");
    expect(normalizeLocationForFingerprint("GET /registry/org_abc/rows")).toBe("GET /registry/:orgId/rows");
    expect(normalizeLocationForFingerprint("GET /vault/org_abc/devices/cloud-1/token")).toBe(
      "GET /vault/:orgId/devices/:id/token"
    );
    expect(
      normalizeLocationForFingerprint("GET /custom/550e8400-e29b-41d4-a716-446655440000/items")
    ).toBe("GET /custom/<uuid>/items");

    const fp1 = computeFingerprint(
      "worker_error",
      "edge",
      "Error: boom",
      "GET /device/cloud-550e8400-e29b-41d4-a716-446655440000/status"
    );
    const fp2 = computeFingerprint(
      "worker_error",
      "edge",
      "Error: boom",
      "GET /device/cloud-11111111-2222-3333-4444-555555555555/status"
    );
    expect(fp1).toBe(fp2);
    expect(fp1).toBe("worker_error|edge|GET /device/cloud-:id/status|Error: boom");
  });

  it("classifies transient Cloudflare Durable Object disconnects and deploy resets", () => {
    expect(isTransientDurableObjectError(new Error("Network connection lost."))).toBe(true);
    expect(
      isTransientDurableObjectError(new Error("Durable Object reset because its code was updated."))
    ).toBe(true);
    expect(
      isTransientDurableObjectError(
        new Error("The Durable Object's code has been updated, this version can no longer access storage.")
      )
    ).toBe(true);
    expect(
      isTransientDurableObjectError(Object.assign(new Error("Internal error"), { retryable: true }))
    ).toBe(true);
    expect(isTransientDurableObjectError(new TypeError("Cannot read properties of undefined"))).toBe(false);
    expect(isTransientDurableObjectError(new Error("D1_ERROR: no such table"))).toBe(false);
  });

  it("retries safe idempotent GET DO forwards once on transient disconnect and does not retry POST", async () => {
    let getCalls = 0;
    let stubCalls = 0;
    const ns = {
      idFromName: (name: string) => name as unknown as DurableObjectId,
      get: () => {
        stubCalls += 1;
        return {
          fetch: async () => {
            getCalls += 1;
            if (getCalls === 1) throw new Error("Network connection lost.");
            return new Response(JSON.stringify({ online: true }), { status: 200 });
          }
        } as unknown as DurableObjectStub;
      }
    } as unknown as DurableObjectNamespace;

    const auth = { userId: "user_1", orgId: "org_1", kind: "user" as const };
    const res = await forward(
      ns,
      "d2/cloud-1",
      new Request("https://edge.zeron.sh/device/cloud-1/status", { method: "GET" }),
      auth,
      "/status",
      ""
    );
    expect(res.status).toBe(200);
    expect(getCalls).toBe(2);
    expect(stubCalls).toBe(2);

    let postCalls = 0;
    const postNs = {
      idFromName: (name: string) => name as unknown as DurableObjectId,
      get: () =>
        ({
          fetch: async () => {
            postCalls += 1;
            throw new Error("Network connection lost.");
          }
        }) as unknown as DurableObjectStub
    } as unknown as DurableObjectNamespace;
    await expect(
      forward(
        postNs,
        "d2/cloud-1",
        new Request("https://edge.zeron.sh/device/cloud-1/nudge", { method: "POST" }),
        auth,
        "/nudge",
        ""
      )
    ).rejects.toThrow("Network connection lost.");
    expect(postCalls).toBe(1);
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

  it("signs and verifies session cookies with tamper detection", async () => {
    const signed = await signCookiePayload("secret-1", { userId: "user_1", exp: 123 });
    expect(await verifyCookiePayload("secret-1", signed)).toEqual({ userId: "user_1", exp: 123 });
    expect(await verifyCookiePayload("secret-2", signed)).toBeUndefined();
    expect(await verifyCookiePayload("secret-1", `${signed}x`)).toBeUndefined();
    expect(await verifyCookiePayload("secret-1", "malformed")).toBeUndefined();
  });
});
