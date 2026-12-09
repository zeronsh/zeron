import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { isAdminAllowed, isSuperadmin, signCookiePayload, verifyCookiePayload } from "./admin-auth";
import {
  buildFtsQuery,
  CloudflareInternalDurableObjectError,
  computeFingerprint,
  isCloudflareInternalDurableObjectError,
  isOverloadedDurableObjectError,
  isPureDurableObjectOpaqueIssue,
  isTransientDurableObjectError,
  normalizeEvent,
  normalizeLocationForFingerprint,
  normalizeMessageForFingerprint,
  OverloadedDurableObjectError,
  primaryLocationFromStack,
  RECLASSIFY_CF_DO_INTERNAL_SQL,
  scrubText,
  TransientDurableObjectError
} from "./errors";
import { callDurableObjectRpc, fetchDurableObject, forward } from "./forward";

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

  it("normalizes volatile values including Cloudflare internal error references", () => {
    const a = normalizeMessageForFingerprint(
      "panic in chat 550e8400-e29b-41d4-a716-446655440000 at 0x7ff612345678\nsecond line"
    );
    const b = normalizeMessageForFingerprint(
      "panic in chat 11111111-2222-3333-4444-555555555555 at 0x104000abc\nother line"
    );
    expect(a).toBe(b);
    expect(a).toBe("panic in chat <uuid> at <hex>");

    const refA = normalizeMessageForFingerprint("Error: internal error; reference = 9f8e7d6c5b4a3210");
    const refB = normalizeMessageForFingerprint("Error: internal error; reference = 1122334455667788");
    const refBase36A = normalizeMessageForFingerprint("Error: internal error; reference = 5gv4ugs0g21fothdr04lt3ll");
    const refBase36B = normalizeMessageForFingerprint("Error: internal error; reference = lur0uquc26t47jp96fnqec4j");
    const refBase36C = normalizeMessageForFingerprint("Error: internal error; reference = fsm4902qo7ine53f5pq3kg4t");
    expect(refA).toBe(refB);
    expect(refA).toBe(refBase36A);
    expect(refA).toBe(refBase36B);
    expect(refA).toBe(refBase36C);
    expect(refA).toBe("Error: internal error; reference = <ref>");

    // Subagent composite chat IDs (<uuid>--sub--<toolCallId>) collapse with root UUIDs in messages:
    const subA = normalizeMessageForFingerprint(
      "chat2: durable outbox write failed (chat=c0efd061-f914-4c73-a10d-fcdda477f1d5--sub--toolu_01VrpPLgNfXkppgphT1Q3Ffp, err=sqlite: database is locked)"
    );
    const subB = normalizeMessageForFingerprint(
      "chat2: durable outbox write failed (chat=b28c8740-aa09-48c1-b506-3a602cc3bdda--sub--toolu_012NRN7xLg97Kj9CYMRNGbm6, err=sqlite: database is locked)"
    );
    const subRoot = normalizeMessageForFingerprint(
      "chat2: durable outbox write failed (chat=4478a633-c924-478f-8629-17254dc659d6, err=sqlite: database is locked)"
    );
    expect(subA).toBe(subB);
    expect(subA).toBe(subRoot);
    expect(subA).toBe("chat2: durable outbox write failed (chat=<uuid>, err=sqlite: database is locked)");

    // 64-pass layout oscillation node ID lists collapse into ONE issue while distinct causes remain separate:
    const layoutA = normalizeMessageForFingerprint(
      "layout allocation did not settle after 64 passes; check size-dependent view mutations (still moving: @163 @256 @298 @433 @441 @575 @859 @968); the layout stays as it is until something changes it"
    );
    const layoutB = normalizeMessageForFingerprint(
      "layout allocation did not settle after 64 passes; check size-dependent view mutations (still moving: @340 @1765 @3855 @3869 @3876 @4574); the layout stays as it is until something changes it"
    );
    const layoutOther = normalizeMessageForFingerprint(
      "layout allocation did not settle after 64 passes; check size-dependent view mutations (layout callbacks kept asking for more layout); the layout stays as it is until something changes it"
    );
    expect(layoutA).toBe(layoutB);
    expect(layoutA).toBe(
      "layout allocation did not settle after 64 passes; check size-dependent view mutations (still moving: <nodes>); the layout stays as it is until something changes it"
    );
    expect(layoutOther).not.toBe(layoutA);

    // Malformed unterminated "(still moving: ..." diagnostic stays bounded in linear time (no ReDoS backtracking):
    const malformedStillMoving = `layout allocation did not settle after 64 passes (still moving:${" ".repeat(3500)}@123 @456`;
    const started = performance.now();
    const malformedNorm = normalizeMessageForFingerprint(malformedStillMoving);
    expect(performance.now() - started).toBeLessThan(100);
    expect(malformedNorm).toContain("(still moving:");

    // Plugin .loaded/<plugin>/<hex-hash>/ paths normalize across Unix and Windows (including all-digit hex hashes):
    const pluginUnixA = normalizeMessageForFingerprint(
      "/home/<redacted>/.zeron/plugins/.loaded/greenlight/9c46d4d7adcf05ba/init.luau: No such file or directory (os error 2)"
    );
    const pluginUnixB = normalizeMessageForFingerprint(
      "/home/<redacted>/.zeron/plugins/.loaded/greenlight/1234567890123456/init.luau: No such file or directory (os error 2)"
    );
    const pluginOther = normalizeMessageForFingerprint(
      "/home/<redacted>/.zeron/plugins/.loaded/other-plugin/9c46d4d7adcf05ba/init.luau: No such file or directory (os error 2)"
    );
    expect(pluginUnixA).toBe(pluginUnixB);
    expect(pluginUnixA).toBe(
      "/home/<redacted>/.zeron/plugins/.loaded/greenlight/<hash>/init.luau: No such file or directory (os error 2)"
    );
    expect(pluginOther).not.toBe(pluginUnixA);

    const pluginWinA = normalizeMessageForFingerprint(
      "C:\\Users\\<redacted>\\AppData\\Local\\Zeron\\plugins\\.loaded\\git\\c93beb96069425cf\\init.luau: os error 3"
    );
    const pluginWinB = normalizeMessageForFingerprint(
      "C:\\Users\\<redacted>\\AppData\\Local\\Zeron\\plugins\\.loaded\\git\\abcdef0123456789\\init.luau: os error 3"
    );
    expect(pluginWinA).toBe(pluginWinB);
    expect(pluginWinA).toBe(
      "C:\\Users\\<redacted>\\AppData\\Local\\Zeron\\plugins\\.loaded\\git\\<hash>\\init.luau: os error 3"
    );

    const doResetA = normalizeMessageForFingerprint(
      "Error: Internal error in Durable Object storage caused object to be reset; reference = 9aejfa3bhph00pk3qjlgp587"
    );
    const doResetB = normalizeMessageForFingerprint(
      "Error: Internal error in Durable Object storage caused object to be reset; reference = fil2jka9dgiie71t7n45sgib"
    );
    expect(doResetA).toBe(doResetB);
    expect(doResetA).toBe(
      "Error: Internal error in Durable Object storage caused object to be reset; reference = <ref>"
    );

    const doStartupA = normalizeMessageForFingerprint(
      "Error: Internal error while starting up Durable Object storage caused object to be reset; reference = vlb8kqpmf3jtli9l8bt577gc"
    );
    const doStartupB = normalizeMessageForFingerprint(
      "Error: Internal error while starting up Durable Object storage caused object to be reset; reference = 7qs9unvsmvrjl1pbu46uqojc"
    );
    expect(doStartupA).toBe(doStartupB);
    expect(doStartupA).toBe(
      "Error: Internal error while starting up Durable Object storage caused object to be reset; reference = <ref>"
    );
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

    // Windows and Unix plugin snapshot stacks preserve `.loaded/<plugin>/<hash>/...`
    const winPlugin = `stack traceback:\n\tC:\\Users\\alice\\.zeron\\plugins\\.loaded\\greenlight\\0123456789abcdef\\ui\\init.luau:11: in function 'render'`;
    const unixPlugin = `stack traceback:\n\t/Users/bob/.zeron/plugins/.loaded/greenlight/fedcba9876543210/ui/init.luau:11: in function 'render'`;
    const otherWinPlugin = `stack traceback:\n\tC:\\Users\\bob\\.zeron\\plugins\\.loaded\\other-plugin\\fedcba9876543210\\ui\\init.luau:11: in function 'render'`;
    expect(primaryLocationFromStack(winPlugin)).toBe(".loaded\\greenlight\\0123456789abcdef\\ui\\init.luau:11");
    expect(primaryLocationFromStack(unixPlugin)).toBe(".loaded/greenlight/fedcba9876543210/ui/init.luau:11");
    expect(primaryLocationFromStack(otherWinPlugin)).toBe(".loaded\\other-plugin\\fedcba9876543210\\ui\\init.luau:11");
  });

  it("preserves plugin identity across Windows and Unix stack-only Luau error events", async () => {
    const emptyId = { userId: null, userEmail: null, orgId: null, runnerDeviceId: null };
    const now = Date.now();
    const evWinA = await normalizeEvent(
      {
        kind: "luau_error",
        source: "desktop",
        message: "attempt to index nil",
        stack: "stack traceback:\n\tC:\\Users\\alice\\.zeron\\plugins\\.loaded\\greenlight\\0123456789abcdef\\ui\\init.luau:11: in function 'render'"
      },
      emptyId,
      now
    );
    const evUnixA = await normalizeEvent(
      {
        kind: "luau_error",
        source: "desktop",
        message: "attempt to index nil",
        stack: "stack traceback:\n\t/Users/bob/.zeron/plugins/.loaded/greenlight/fedcba9876543210/ui/init.luau:11: in function 'render'"
      },
      emptyId,
      now
    );
    const evWinB = await normalizeEvent(
      {
        kind: "luau_error",
        source: "desktop",
        message: "attempt to index nil",
        stack: "stack traceback:\n\tC:\\Users\\bob\\.zeron\\plugins\\.loaded\\other-plugin\\fedcba9876543210\\ui\\init.luau:11: in function 'render'"
      },
      emptyId,
      now
    );
    expect(evWinA?.fingerprint).toBe("luau_error|desktop|.loaded/greenlight/<hash>/ui/init.luau:11|attempt to index nil");
    expect(evUnixA?.fingerprint).toBe(evWinA?.fingerprint);
    expect(evUnixA?.issueId).toBe(evWinA?.issueId);
    expect(evWinB?.fingerprint).toBe("luau_error|desktop|.loaded/other-plugin/<hash>/ui/init.luau:11|attempt to index nil");
    expect(evWinB?.issueId).not.toBe(evWinA?.issueId);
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
    expect(
      normalizeLocationForFingerprint(
        "GET /chat2/c0efd061-f914-4c73-a10d-fcdda477f1d5--sub--toolu_01WqKXj6NKLMR5twWDMqBbEH/rows"
      )
    ).toBe("GET /chat2/:id/rows");
    expect(
      normalizeLocationForFingerprint(
        "GET /chat2/c0efd061-f914-4c73-a10d-fcdda477f1d5--sub--toolu_01WqKXj6NKLMR5twWDMqBbEH/rows?after=42&device=mac"
      )
    ).toBe("GET /chat2/:id/rows");
    expect(
      normalizeLocationForFingerprint(
        "PUT /blob/b28c8740-aa09-48c1-b506-3a602cc3bdda/b28c8740-aa09-48c1-b506-3a602cc3bdda--sub--toolu_01Y8iZVMqAxRTZEpeDgV1e9X"
      )
    ).toBe("PUT /blob/:id/:partId");
    expect(
      normalizeLocationForFingerprint(
        "GET /custom/c0efd061-f914-4c73-a10d-fcdda477f1d5--sub--toolu_01WqKXj6NKLMR5twWDMqBbEH/items"
      )
    ).toBe("GET /custom/<uuid>/items");
    expect(
      normalizeLocationForFingerprint(
        "/Users/<redacted>/.zeron/plugins/.loaded/working-accordion/689007b5412ca272/screens/chat/working/accordion.luau:11:4"
      )
    ).toBe(".loaded/working-accordion/<hash>/screens/chat/working/accordion.luau:11");
    expect(
      normalizeLocationForFingerprint(
        "/home/<redacted>/.zeron/plugins/.loaded/greenlight/9c46d4d7adcf05ba/init.luau"
      )
    ).toBe(".loaded/greenlight/<hash>/init.luau");
    // Distinct plugins sharing repo-like directories (ui/, apps/, crates/, edge/) MUST preserve plugin identity:
    expect(
      normalizeLocationForFingerprint(
        "/Users/<redacted>/.zeron/plugins/.loaded/greenlight/0123456789abcdef/ui/init.luau:11:4"
      )
    ).toBe(".loaded/greenlight/<hash>/ui/init.luau:11");
    expect(
      normalizeLocationForFingerprint(
        "/Users/<redacted>/.zeron/plugins/.loaded/other-plugin/fedcba9876543210/ui/init.luau:11:4"
      )
    ).toBe(".loaded/other-plugin/<hash>/ui/init.luau:11");
    expect(
      normalizeLocationForFingerprint(
        "C:\\Users\\<redacted>\\.zeron\\plugins\\.loaded\\greenlight\\fedcba9876543210\\ui\\init.luau:11"
      )
    ).toBe(".loaded/greenlight/<hash>/ui/init.luau:11");
    expect(
      computeFingerprint(
        "luau_error",
        "desktop",
        "attempt to index nil",
        "/Users/<redacted>/.zeron/plugins/.loaded/greenlight/0123456789abcdef/ui/init.luau:11"
      )
    ).not.toBe(
      computeFingerprint(
        "luau_error",
        "desktop",
        "attempt to index nil",
        "/Users/<redacted>/.zeron/plugins/.loaded/other-plugin/fedcba9876543210/ui/init.luau:11"
      )
    );
    expect(
      computeFingerprint(
        "luau_error",
        "desktop",
        "attempt to index nil",
        "/Users/<redacted>/.zeron/plugins/.loaded/greenlight/0123456789abcdef/ui/init.luau:11"
      )
    ).toBe(
      computeFingerprint(
        "luau_error",
        "desktop",
        "attempt to index nil",
        "C:\\Users\\<redacted>\\.zeron\\plugins\\.loaded\\greenlight\\fedcba9876543210\\ui\\init.luau:11"
      )
    );
    expect(
      computeFingerprint(
        "worker_error",
        "edge",
        "Error: internal error; reference = 5gv4ugs0g21fothdr04lt3ll",
        "GET /chat2/4478a633-c924-478f-8629-17254dc659d6/rows"
      )
    ).toBe(
      computeFingerprint(
        "worker_error",
        "edge",
        "Error: internal error; reference = lur0uquc26t47jp96fnqec4j",
        "GET /chat2/c0efd061-f914-4c73-a10d-fcdda477f1d5--sub--toolu_01WqKXj6NKLMR5twWDMqBbEH/rows"
      )
    );
    expect(normalizeLocationForFingerprint("GET /registry/org_abc/rows")).toBe("GET /registry/:orgId/rows");
    expect(normalizeLocationForFingerprint("GET /vault/org_abc/devices/cloud-1/token")).toBe(
      "GET /vault/:orgId/devices/:id/token"
    );
    expect(normalizeLocationForFingerprint("GET /preview/org_01ABC/ws")).toBe("GET /preview/:orgId/ws");
    expect(normalizeLocationForFingerprint("GET /plugin-keys")).toBe("GET /plugin-keys");
    expect(normalizeLocationForFingerprint("GET /plugin-keys/")).toBe("GET /plugin-keys");
    expect(normalizeLocationForFingerprint("GET /plugin-keys/ayNNZUYQn4LtbMdGVWjawrHHLQmdpnafFUKiMfEZ7xg")).toBe(
      "GET /plugin-keys/:key"
    );
    expect(normalizeLocationForFingerprint("GET /plugin-keys/AbCdEf123456/")).toBe("GET /plugin-keys/:key");
    expect(
      normalizeLocationForFingerprint("DELETE /auth/me/images/0123456789abcdef0123456789abcdef")
    ).toBe("DELETE /auth/me/images/:key");
    expect(
      normalizeLocationForFingerprint("GET /auth/avatars/fedcba9876543210fedcba9876543210")
    ).toBe("GET /auth/avatars/:key");
    expect(normalizeLocationForFingerprint("GET /%40alice/card.png")).toBe("GET /@:username/card.png");
    expect(
      computeFingerprint(
        "worker_error",
        "edge",
        "Error: Network connection lost.",
        "DELETE /auth/me/images/0123456789abcdef0123456789abcdef"
      )
    ).toBe(
      computeFingerprint(
        "worker_error",
        "edge",
        "Error: Network connection lost.",
        "DELETE /auth/me/images/fedcba9876543210fedcba9876543210"
      )
    );
    expect(normalizeLocationForFingerprint("PUT /blob/chat_1/attachments/up_99")).toBe(
      "PUT /blob/:id/attachments/:uploadId"
    );
    expect(normalizeLocationForFingerprint("GET /blob/chat-a/attachments/upload-a/")).toBe(
      "GET /blob/:id/attachments/:uploadId"
    );
    expect(normalizeLocationForFingerprint("GET //blob//chat-b/attachments/upload-b/")).toBe(
      "GET /blob/:id/attachments/:uploadId"
    );
    expect(
      computeFingerprint(
        "worker_error",
        "edge",
        "Error: R2 get failed",
        "GET /blob/chat-a/attachments/upload-a/"
      )
    ).toBe(
      computeFingerprint(
        "worker_error",
        "edge",
        "Error: R2 get failed",
        "GET /blob/chat-b/attachments/upload-b"
      )
    );
    expect(
      computeFingerprint(
        "worker_error",
        "edge",
        "Error: R2 get failed",
        "GET /blob/chat-a/attachments/upload-a/"
      )
    ).toBe(
      computeFingerprint(
        "worker_error",
        "edge",
        "Error: R2 get failed",
        "GET /blob/chat-c/attachments/upload-c/"
      )
    );
    expect(normalizeLocationForFingerprint("GET /blob/chat_1/tool-part-7")).toBe("GET /blob/:id/:partId");
    expect(normalizeLocationForFingerprint("GET /blob/chat_1/tool-part-7/")).toBe("GET /blob/:id/:partId");
    expect(
      normalizeLocationForFingerprint("GET /custom/550e8400-e29b-41d4-a716-446655440000/items")
    ).toBe("GET /custom/<uuid>/items");

    const previewFp1 = computeFingerprint(
      "worker_error",
      "edge",
      "Error: internal error; reference = aaaa1111bbbb2222",
      "GET /preview/org_01AAA/ws"
    );
    const previewFp2 = computeFingerprint(
      "worker_error",
      "edge",
      "Error: internal error; reference = cccc3333dddd4444",
      "GET /preview/org_01BBB/ws"
    );
    expect(previewFp1).toBe(previewFp2);
    expect(previewFp1).toBe("worker_error|edge|GET /preview/:orgId/ws|Error: internal error; reference = <ref>");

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

  it("classifies ONLY known Cloudflare DO disconnects/resets and rejects non-DO or generic errors", () => {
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
      isTransientDurableObjectError(new Error("Cannot resolve Durable Object due to transient issue."))
    ).toBe(true);
    expect(
      isTransientDurableObjectError(
        new Error(
          "Internal error in Durable Object storage caused object to be reset; reference = 9aejfa3bhph00pk3qjlgp587"
        )
      )
    ).toBe(true);
    expect(
      isTransientDurableObjectError(
        new Error(
          "Internal error while starting up Durable Object storage caused object to be reset; reference = vlb8kqpmf3jtli9l8bt577gc"
        )
      )
    ).toBe(true);
    expect(
      isTransientDurableObjectError(
        new Error("Connection closed: this Durable Object instance is no longer active. Reconnect or retry the request.")
      )
    ).toBe(true);
    // Genuine errors and overload errors (which Cloudflare documents must NOT be retried):
    expect(isTransientDurableObjectError(new Error("Durable Object is overloaded. Requests queued for too long."))).toBe(false);
    expect(
      isTransientDurableObjectError(Object.assign(new Error("Network connection lost."), { overloaded: true }))
    ).toBe(false);
    expect(
      isTransientDurableObjectError(
        Object.assign(
          new Error(
            "Internal error in Durable Object storage caused object to be reset; reference = 9aejfa3bhph00pk3qjlgp587"
          ),
          { overloaded: true }
        )
      )
    ).toBe(false);
    expect(isTransientDurableObjectError(new Error("internal error; reference = kkq31m69kpt8cqtu254t4qv7"))).toBe(false);
    expect(isTransientDurableObjectError(new Error("The Durable Object metadata was not updated"))).toBe(false);
    expect(isTransientDurableObjectError(new Error("Network connection lost while reading R2"))).toBe(false);
    expect(
      isTransientDurableObjectError(Object.assign(new Error("Internal error"), { retryable: true }))
    ).toBe(false);
    expect(isTransientDurableObjectError(new TypeError("Cannot read properties of undefined"))).toBe(false);
    expect(isTransientDurableObjectError(new Error("D1_ERROR: no such table"))).toBe(false);
    expect(
      isOverloadedDurableObjectError(new Error("Durable Object is overloaded. Requests queued for too long."))
    ).toBe(true);
    expect(
      isOverloadedDurableObjectError(
        new Error("Your account is generating too much load on Durable Objects. Please back off and try again later.")
      )
    ).toBe(true);
    expect(
      isTransientDurableObjectError(
        new Error("Your account is generating too much load on Durable Objects. Please back off and try again later.")
      )
    ).toBe(false);
    expect(
      isCloudflareInternalDurableObjectError(
        new Error("Your account is generating too much load on Durable Objects. Please back off and try again later.")
      )
    ).toBe(false);
    expect(
      isOverloadedDurableObjectError(Object.assign(new Error("Network connection lost."), { overloaded: true }))
    ).toBe(true);
    expect(isOverloadedDurableObjectError(new Error("Network connection lost."))).toBe(false);
    expect(isOverloadedDurableObjectError(new Error("internal error; reference = kkq31m69kpt8cqtu254t4qv7"))).toBe(
      false
    );

    // Cloudflare opaque DO internal platform errors: strict match only, never overloaded or generic JS errors.
    expect(
      isCloudflareInternalDurableObjectError(new Error("internal error; reference = lur0uquc26t47jp96fnqec4j"))
    ).toBe(true);
    expect(
      isCloudflareInternalDurableObjectError(new Error("internal error; reference = fsm4902qo7ine53f5pq3kg4t"))
    ).toBe(true);
    expect(
      isCloudflareInternalDurableObjectError(
        Object.assign(new Error("internal error; reference = lur0uquc26t47jp96fnqec4j"), { overloaded: true })
      )
    ).toBe(false);
    expect(isCloudflareInternalDurableObjectError(new Error("Internal error"))).toBe(false);
    expect(
      isCloudflareInternalDurableObjectError(Object.assign(new Error("Internal error"), { retryable: true }))
    ).toBe(false);
    expect(isCloudflareInternalDurableObjectError(new Error("internal error; reference = short"))).toBe(false);
    expect(isCloudflareInternalDurableObjectError(new TypeError("Cannot read properties of undefined"))).toBe(false);
    expect(isCloudflareInternalDurableObjectError(new Error("D1_ERROR: no such table"))).toBe(false);
    expect(isCloudflareInternalDurableObjectError(new Error("Network connection lost."))).toBe(false);
  });

  it("retries safe idempotent GET DO forwards once, tags exhausted retries, and marks failed POST non-retryable", async () => {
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

    // Prolonged outage: both GET attempts fail -> TransientDurableObjectError with safeToRetry=true, afterRetry=true
    let outageCalls = 0;
    const outageNs = {
      idFromName: (name: string) => name as unknown as DurableObjectId,
      get: () =>
        ({
          fetch: async () => {
            outageCalls += 1;
            throw new Error("Network connection lost.");
          }
        }) as unknown as DurableObjectStub
    } as unknown as DurableObjectNamespace;
    let outageErr: unknown;
    try {
      await forward(
        outageNs,
        "d2/cloud-1",
        new Request("https://edge.zeron.sh/device/cloud-1/status", { method: "GET" }),
        auth,
        "/status",
        ""
      );
    } catch (e) {
      outageErr = e;
    }
    expect(outageCalls).toBe(2);
    expect(outageErr).toBeInstanceOf(TransientDurableObjectError);
    expect((outageErr as TransientDurableObjectError).safeToRetry).toBe(true);
    expect((outageErr as TransientDurableObjectError).afterRetry).toBe(true);

    // POST write: attempted once, never retried, safeToRetry=false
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
    let postErr: unknown;
    try {
      await forward(
        postNs,
        "d2/cloud-1",
        new Request("https://edge.zeron.sh/device/cloud-1/nudge", { method: "POST" }),
        auth,
        "/nudge",
        ""
      );
    } catch (e) {
      postErr = e;
    }
    expect(postCalls).toBe(1);
    expect(postErr).toBeInstanceOf(TransientDurableObjectError);
    expect((postErr as TransientDurableObjectError).safeToRetry).toBe(false);
    expect((postErr as TransientDurableObjectError).afterRetry).toBe(false);
  });

  it("applies fresh-stub read retry and non-retryable write tagging to direct DO RPC calls", async () => {
    let stubCount = 0;
    let calls = 0;
    const ok = await callDurableObjectRpc(
      () => {
        stubCount += 1;
        return {
          read: async () => {
            calls += 1;
            if (calls === 1) throw new Error("Network connection lost.");
            return "recovered";
          }
        };
      },
      (stub) => stub.read(),
      { safeToRetry: true }
    );
    expect(ok).toBe("recovered");
    expect(stubCount).toBe(2);
    expect(calls).toBe(2);

    // Non-idempotent write RPC runs once and marks safeToRetry=false
    let writeCalls = 0;
    let writeErr: unknown;
    try {
      await callDurableObjectRpc(
        () => ({
          write: async () => {
            writeCalls += 1;
            throw new Error("Network connection lost.");
          }
        }),
        (stub) => stub.write(),
        { safeToRetry: false }
      );
    } catch (e) {
      writeErr = e;
    }
    expect(writeCalls).toBe(1);
    expect(writeErr).toBeInstanceOf(TransientDurableObjectError);
    expect((writeErr as TransientDurableObjectError).safeToRetry).toBe(false);
    expect((writeErr as TransientDurableObjectError).afterRetry).toBe(false);

    // Overloaded DO RPC is NOT retried and NOT tagged transient
    let overloadedCalls = 0;
    let overloadedErr: unknown;
    try {
      await callDurableObjectRpc(
        () => ({
          read: async () => {
            overloadedCalls += 1;
            throw Object.assign(new Error("Durable Object is overloaded."), { retryable: true, overloaded: true });
          }
        }),
        (stub) => stub.read(),
        { safeToRetry: true }
      );
    } catch (e) {
      overloadedErr = e;
    }
    expect(overloadedCalls).toBe(1);
    expect(overloadedErr).toBeInstanceOf(OverloadedDurableObjectError);
    expect(overloadedErr).not.toBeInstanceOf(TransientDurableObjectError);
    expect((overloadedErr as Error).message).toBe("Durable Object is overloaded.");

    let overloadedForwardCalls = 0;
    const overloadedNs = {
      idFromName: (name: string) => name as unknown as DurableObjectId,
      get: () =>
        ({
          fetch: async () => {
            overloadedForwardCalls += 1;
            throw new Error("Durable Object is overloaded. Requests queued for too long.");
          }
        }) as unknown as DurableObjectStub
    } as unknown as DurableObjectNamespace;
    let overloadedForwardErr: unknown;
    try {
      await forward(
        overloadedNs,
        "d2/cloud-1",
        new Request("https://edge.zeron.sh/device/cloud-1/status", { method: "GET" }),
        { userId: "user_1", orgId: "org_1", kind: "user" as const },
        "/status",
        ""
      );
    } catch (e) {
      overloadedForwardErr = e;
    }
    expect(overloadedForwardCalls).toBe(1);
    expect(overloadedForwardErr).toBeInstanceOf(OverloadedDurableObjectError);

    // Account-level DO load-shedding error is also NEVER retried even without `.overloaded = true`
    let acctOverloadCalls = 0;
    let acctOverloadErr: unknown;
    try {
      await callDurableObjectRpc(
        () => ({
          read: async () => {
            acctOverloadCalls += 1;
            throw new Error(
              "Your account is generating too much load on Durable Objects. Please back off and try again later."
            );
          }
        }),
        (stub) => stub.read(),
        { safeToRetry: true }
      );
    } catch (e) {
      acctOverloadErr = e;
    }
    expect(acctOverloadCalls).toBe(1);
    expect(acctOverloadErr).toBeInstanceOf(OverloadedDurableObjectError);

    // Cloudflare internal DO error on safe read retries ONCE with a fresh stub and bounded delay
    let cfInternalReadCalls = 0;
    let cfInternalStubs = 0;
    const cfRecovered = await callDurableObjectRpc(
      () => {
        cfInternalStubs += 1;
        return {
          read: async () => {
            cfInternalReadCalls += 1;
            if (cfInternalReadCalls === 1) throw new Error("internal error; reference = lur0uquc26t47jp96fnqec4j");
            return "ok-after-internal";
          }
        };
      },
      (stub) => stub.read(),
      { safeToRetry: true, internalRetryDelayMs: 1 }
    );
    expect(cfRecovered).toBe("ok-after-internal");
    expect(cfInternalReadCalls).toBe(2);
    expect(cfInternalStubs).toBe(2);

    // Prolonged Cloudflare internal DO error on safe read tags afterRetry=true
    let cfExhaustedCalls = 0;
    let cfExhaustedErr: unknown;
    try {
      await callDurableObjectRpc(
        () => ({
          read: async () => {
            cfExhaustedCalls += 1;
            throw new Error("internal error; reference = lur0uquc26t47jp96fnqec4j");
          }
        }),
        (stub) => stub.read(),
        { safeToRetry: true, internalRetryDelayMs: 1 }
      );
    } catch (e) {
      cfExhaustedErr = e;
    }
    expect(cfExhaustedCalls).toBe(2);
    expect(cfExhaustedErr).toBeInstanceOf(CloudflareInternalDurableObjectError);
    expect((cfExhaustedErr as CloudflareInternalDurableObjectError).safeToRetry).toBe(true);
    expect((cfExhaustedErr as CloudflareInternalDurableObjectError).afterRetry).toBe(true);

    // Explicitly non-retryable (retryable: false) known transient DO error is NOT retried and carries safeToRetry=false
    let transientNonRetryRpcCalls = 0;
    let transientNonRetryRpcErr: unknown;
    try {
      await callDurableObjectRpc(
        () => ({
          read: async () => {
            transientNonRetryRpcCalls += 1;
            throw Object.assign(new Error("Network connection lost."), { retryable: false });
          }
        }),
        (stub) => stub.read(),
        { safeToRetry: true }
      );
    } catch (e) {
      transientNonRetryRpcErr = e;
    }
    expect(transientNonRetryRpcCalls).toBe(1);
    expect(transientNonRetryRpcErr).toBeInstanceOf(TransientDurableObjectError);
    expect((transientNonRetryRpcErr as TransientDurableObjectError).safeToRetry).toBe(false);
    expect((transientNonRetryRpcErr as TransientDurableObjectError).afterRetry).toBe(false);

    let transientNonRetryForwardCalls = 0;
    let transientNonRetryForwardErr: unknown;
    try {
      await forward(
        {
          idFromName: (name: string) => name as unknown as DurableObjectId,
          get: () =>
            ({
              fetch: async () => {
                transientNonRetryForwardCalls += 1;
                throw Object.assign(new Error("Network connection lost."), { retryable: false });
              }
            }) as unknown as DurableObjectStub
        } as unknown as DurableObjectNamespace,
        "d2/cloud-1",
        new Request("https://edge.zeron.sh/device/cloud-1/status", { method: "GET" }),
        { userId: "user_1", orgId: "org_1", kind: "user" as const },
        "/status",
        ""
      );
    } catch (e) {
      transientNonRetryForwardErr = e;
    }
    expect(transientNonRetryForwardCalls).toBe(1);
    expect(transientNonRetryForwardErr).toBeInstanceOf(TransientDurableObjectError);
    expect((transientNonRetryForwardErr as TransientDurableObjectError).safeToRetry).toBe(false);
    expect((transientNonRetryForwardErr as TransientDurableObjectError).afterRetry).toBe(false);

    // Retry attempt failing with transient retryable: false suppresses client retry advice (safeToRetry=false, afterRetry=true)
    let transientRetryOptOutCalls = 0;
    let transientRetryOptOutErr: unknown;
    try {
      await callDurableObjectRpc(
        () => ({
          read: async () => {
            transientRetryOptOutCalls += 1;
            if (transientRetryOptOutCalls === 1) throw new Error("Network connection lost.");
            throw Object.assign(new Error("Network connection lost."), { retryable: false });
          }
        }),
        (stub) => stub.read(),
        { safeToRetry: true }
      );
    } catch (e) {
      transientRetryOptOutErr = e;
    }
    expect(transientRetryOptOutCalls).toBe(2);
    expect(transientRetryOptOutErr).toBeInstanceOf(TransientDurableObjectError);
    expect((transientRetryOptOutErr as TransientDurableObjectError).safeToRetry).toBe(false);
    expect((transientRetryOptOutErr as TransientDurableObjectError).afterRetry).toBe(true);

    // Explicitly non-retryable (retryable: false) Cloudflare internal DO error is NOT retried
    let cfNonRetryCalls = 0;
    let cfNonRetryErr: unknown;
    try {
      await callDurableObjectRpc(
        () => ({
          read: async () => {
            cfNonRetryCalls += 1;
            throw Object.assign(new Error("internal error; reference = lur0uquc26t47jp96fnqec4j"), {
              retryable: false
            });
          }
        }),
        (stub) => stub.read(),
        { safeToRetry: true, internalRetryDelayMs: 1 }
      );
    } catch (e) {
      cfNonRetryErr = e;
    }
    expect(cfNonRetryCalls).toBe(1);
    expect(cfNonRetryErr).toBeInstanceOf(CloudflareInternalDurableObjectError);
    expect((cfNonRetryErr as CloudflareInternalDurableObjectError).safeToRetry).toBe(false);
    expect((cfNonRetryErr as CloudflareInternalDurableObjectError).afterRetry).toBe(false);

    // Overloaded Cloudflare internal DO error is classified as OverloadedDurableObjectError and never retried
    let cfOverloadCalls = 0;
    let cfOverloadErr: unknown;
    try {
      await callDurableObjectRpc(
        () => ({
          read: async () => {
            cfOverloadCalls += 1;
            throw Object.assign(new Error("internal error; reference = s6mhe3s9t5sa97svnejd4a88"), {
              overloaded: true
            });
          }
        }),
        (stub) => stub.read(),
        { safeToRetry: true, internalRetryDelayMs: 1 }
      );
    } catch (e) {
      cfOverloadErr = e;
    }
    expect(cfOverloadCalls).toBe(1);
    expect(cfOverloadErr).toBeInstanceOf(OverloadedDurableObjectError);

    // Genuine non-CF JS Error is never retried and never wrapped
    let genericCalls = 0;
    let genericErr: unknown;
    try {
      await callDurableObjectRpc(
        () => ({
          read: async () => {
            genericCalls += 1;
            throw new Error("Internal error");
          }
        }),
        (stub) => stub.read(),
        { safeToRetry: true, internalRetryDelayMs: 1 }
      );
    } catch (e) {
      genericErr = e;
    }
    expect(genericCalls).toBe(1);
    expect(genericErr).toBeInstanceOf(Error);
    expect(genericErr).not.toBeInstanceOf(CloudflareInternalDurableObjectError);
    expect(genericErr).not.toBeInstanceOf(TransientDurableObjectError);
    expect(genericErr).not.toBeInstanceOf(OverloadedDurableObjectError);

    // WebSocket upgrade and non-GET/HEAD requests NEVER retry even if caller passes safeToRetry: true
    let wsExplicitCalls = 0;
    const wsNs = {
      idFromName: (name: string) => name as unknown as DurableObjectId,
      get: () => ({
        fetch: async () => {
          wsExplicitCalls += 1;
          throw new Error("internal error; reference = wsu9grade0001234567890ab");
        }
      })
    } as unknown as DurableObjectNamespace;
    let wsExplicitErr: unknown;
    try {
      const wsReq = new Request("https://edge.test/registry/org_1/rows", {
        headers: { upgrade: "websocket" }
      });
      await fetchDurableObject(wsNs, "reg-1", wsReq, () => wsReq, {
        safeToRetry: true,
        internalRetryDelayMs: 1
      });
    } catch (e) {
      wsExplicitErr = e;
    }
    expect(wsExplicitCalls).toBe(1);
    expect(wsExplicitErr).toBeInstanceOf(CloudflareInternalDurableObjectError);
    expect((wsExplicitErr as CloudflareInternalDurableObjectError).safeToRetry).toBe(false);
    expect((wsExplicitErr as CloudflareInternalDurableObjectError).afterRetry).toBe(false);

    let postExplicitCalls = 0;
    const postNs = {
      idFromName: (name: string) => name as unknown as DurableObjectId,
      get: () => ({
        fetch: async () => {
          postExplicitCalls += 1;
          throw new Error("internal error; reference = pst9write0001234567890ab");
        }
      })
    } as unknown as DurableObjectNamespace;
    let postExplicitErr: unknown;
    try {
      const postReq = new Request("https://edge.test/device/d1/nudge", { method: "POST" });
      await fetchDurableObject(postNs, "d-1", postReq, () => postReq, {
        safeToRetry: true,
        internalRetryDelayMs: 1
      });
    } catch (e) {
      postExplicitErr = e;
    }
    expect(postExplicitCalls).toBe(1);
    expect(postExplicitErr).toBeInstanceOf(CloudflareInternalDurableObjectError);
    expect((postExplicitErr as CloudflareInternalDurableObjectError).safeToRetry).toBe(false);
    expect((postExplicitErr as CloudflareInternalDurableObjectError).afterRetry).toBe(false);
  });

  it("builds safe FTS5 queries from punctuation-heavy input", () => {
    expect(buildFtsQuery("")).toBeNull();
    expect(buildFtsQuery("   ")).toBeNull();
    expect(buildFtsQuery("duplicate virtual list")).toBe('"duplicate"* AND "virtual"* AND "list"*');
    expect(buildFtsQuery('compose.rs:4715 "alice@zeron.sh"')).toBe('"compose.rs:4715"* AND "alice@zeron.sh"*');
  });

  it("keeps migration 0011 in sync with RECLASSIFY_CF_DO_INTERNAL_SQL and matches only pure-DO opaque issues", () => {
    const migrationPath = join(
      dirname(fileURLToPath(import.meta.url)),
      "../migrations/0011_reclassify_cf_do_internal_warnings.sql"
    );
    const migration = readFileSync(migrationPath, "utf8");
    const sqlOnly = migration
      .split(/\r?\n/)
      .filter((line) => !line.trimStart().startsWith("--"))
      .join("\n")
      .trim();
    expect(sqlOnly).toBe(RECLASSIFY_CF_DO_INTERNAL_SQL.trim());

    const row = (loc: string) => ({
      kind: "worker_error",
      source: "edge",
      severity: "error",
      fingerprint: `worker_error|edge|${loc}|Error: internal error; reference = <ref>`
    });
    expect(isPureDurableObjectOpaqueIssue(row("GET /chat2/:id/rows"))).toBe(true);
    expect(isPureDurableObjectOpaqueIssue(row("GET /device/:id/ws"))).toBe(true);
    expect(isPureDurableObjectOpaqueIssue(row("GET /admin/badges"))).toBe(true);
    expect(isPureDurableObjectOpaqueIssue(row("POST /stripe/webhook"))).toBe(true);
    // Vault service-binding routes, mixed-binding routes, and non-DO routes MUST be excluded:
    expect(isPureDurableObjectOpaqueIssue(row("GET /vault/:orgId"))).toBe(false);
    expect(isPureDurableObjectOpaqueIssue(row("POST /vault/:orgId/grant"))).toBe(false);
    expect(isPureDurableObjectOpaqueIssue(row("PUT /auth/me/photo"))).toBe(false);
    expect(isPureDurableObjectOpaqueIssue(row("GET /cards/:username"))).toBe(false);
    expect(isPureDurableObjectOpaqueIssue(row("GET /releases/manifest.json"))).toBe(false);
    expect(isPureDurableObjectOpaqueIssue(row("GET /admin/errors/issues"))).toBe(false);
  });

  it("parses long malformed Windows .loaded stack lines in bounded linear time", () => {
    const repeatedNoExt = ".loaded\\".repeat(2000) + "a\\b\\c\\no_extension_here";
    const startNoExt = performance.now();
    expect(primaryLocationFromStack(repeatedNoExt)).toBeNull();
    expect(performance.now() - startNoExt).toBeLessThan(50);

    const repeatedWithExt = ".loaded\\".repeat(2000) + "greenlight\\0123456789abcdef\\init.luau:42";
    const startWithExt = performance.now();
    expect(primaryLocationFromStack(repeatedWithExt)).toBe(".loaded\\greenlight\\0123456789abcdef\\init.luau:42");
    expect(performance.now() - startWithExt).toBeLessThan(50);

    const repeatedLuauNoExt = "a\\b\\c\\".repeat(2000) + "tail_without_ext";
    const startLuau = performance.now();
    expect(primaryLocationFromStack(repeatedLuauNoExt)).toBeNull();
    expect(performance.now() - startLuau).toBeLessThan(50);
  });
});

describe("admin WorkOS authorization (ADMIN_ACCESS)", () => {
  it("fails closed in production when ADMIN_ACCESS is unset, allows in dev", () => {
    expect(isAdminAllowed({ AUTH_MODE: "workos" }, { userId: "user_1", email: "a@zeron.sh" })).toBe(false);
    expect(isAdminAllowed({ AUTH_MODE: "workos", ADMIN_ACCESS: "   " }, { userId: "user_1", email: "a@zeron.sh" })).toBe(false);
    expect(isAdminAllowed({ AUTH_MODE: "dev" }, { userId: "user_1", email: "a@zeron.sh" })).toBe(true);
  });

  it("matches by WorkOS user id, exact email, @domain, and org id (requiring emailVerified for email/domain rules)", () => {
    const env = {
      AUTH_MODE: "workos",
      ADMIN_ACCESS: "user_founder, Alice@Example.com, @zeron.sh, org_staff"
    };
    // user_ and org_ rules remain independent of emailVerified
    expect(isAdminAllowed(env, { userId: "user_founder", email: "other@gmail.com", emailVerified: false })).toBe(true);
    expect(
      isAdminAllowed(env, { userId: "user_4", email: "contractor@ext.io", emailVerified: false, orgIds: ["org_staff"] })
    ).toBe(true);
    // Exact email and @domain rules REQUIRE emailVerified === true
    expect(isAdminAllowed(env, { userId: "user_2", email: "alice@example.com", emailVerified: true })).toBe(true);
    expect(isAdminAllowed(env, { userId: "user_3", email: "bob@ZERON.SH", emailVerified: true })).toBe(true);
    expect(isAdminAllowed(env, { userId: "user_2", email: "alice@example.com", emailVerified: false })).toBe(false);
    expect(isAdminAllowed(env, { userId: "user_3", email: "bob@ZERON.SH" })).toBe(false);
    expect(isAdminAllowed(env, { userId: "user_5", email: "evil@notzeron.sh", emailVerified: true, orgIds: ["org_other"] })).toBe(false);
    expect(isAdminAllowed(env, { userId: "user_6", email: "@zeron.sh", emailVerified: true })).toBe(false);
  });

  it("admits ZERON_SUPERADMIN members as admins, and only them as superadmins", () => {
    const env = { AUTH_MODE: "workos", ADMIN_ACCESS: "@zeron.sh", ZERON_SUPERADMIN: "founder@zeron.sh, user_wing" };
    const founder = { userId: "user_1", email: "Founder@zeron.sh", emailVerified: true };
    const wing = { userId: "user_wing", email: "wing@elsewhere.io" };
    const maintainer = { userId: "user_2", email: "maintainer@zeron.sh", emailVerified: true };
    expect(isSuperadmin(env, founder)).toBe(true);
    expect(isSuperadmin(env, wing)).toBe(true);
    expect(isAdminAllowed(env, wing)).toBe(true);
    expect(isSuperadmin(env, maintainer)).toBe(false);
    expect(isAdminAllowed(env, maintainer)).toBe(true);
    expect(isSuperadmin({ AUTH_MODE: "workos", ADMIN_ACCESS: "@zeron.sh" }, founder)).toBe(false);
    expect(isSuperadmin({ AUTH_MODE: "dev" }, maintainer)).toBe(true);
    // An unverified email never matches an email rule, as for ADMIN_ACCESS.
    expect(isSuperadmin(env, { ...founder, emailVerified: false })).toBe(false);
  });

  it("signs and verifies session cookies with tamper detection and domain separation", async () => {
    const signed = await signCookiePayload("secret-1", { userId: "user_1", exp: 123 }, "admin_session");
    expect(await verifyCookiePayload("secret-1", signed, "admin_session")).toEqual({ userId: "user_1", exp: 123 });
    expect(await verifyCookiePayload("secret-1", signed, "mcp_access")).toBeUndefined();
    expect(await verifyCookiePayload("secret-2", signed, "admin_session")).toBeUndefined();
    expect(await verifyCookiePayload("secret-1", `${signed}x`, "admin_session")).toBeUndefined();
    expect(await verifyCookiePayload("secret-1", "malformed", "admin_session")).toBeUndefined();
  });
});
