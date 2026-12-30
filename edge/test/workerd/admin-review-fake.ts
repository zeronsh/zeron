/**
 * Fake GitHub REST API + OpenAI/ChatGPT Responses API for workerd tests
 * covering PR syncing, PR commenting, GitHub review submission, ChatGPT
 * connection testing, and the `PrReviewer` Durable Object + Boat.dev VM loop.
 */
import { Response, type Request } from "miniflare";

interface RecordedCall {
  host: string;
  method: string;
  path: string;
  auth: string | null;
  body?: unknown;
}

const json = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" }
  });

const b64 = (text: string) => Buffer.from(text, "utf8").toString("base64");

export const createAdminReviewFake = () => {
  const calls: RecordedCall[] = [];
  const issueComments: Record<string, unknown>[] = [];
  const inlineComments: Record<string, unknown>[] = [];
  const submittedReviews: { prNumber: number; review: Record<string, unknown> }[] = [];
  let nextCommentId = 9001;
  let nextReviewId = 7001;
  let pr74Mode: "original" | "rebased_identical" | "rebased_modified" | "rebased_mode_changed" = "original";
  let pr42ShiftPending = false;
  let pr42FailPage2 = false;
  let pr42ReviewPages = 0;
  let noBotAppReadOnly = false;
  let noBotAppRepoId = 5002;
  let personalAppRepoId = 5001;
  let pr42ShiftBaseOn422 = false;
  let pr42BaseOverride: string | null = null;
  let pr42FailNextGet = false;
  const usedSingleUseRefreshTokens = new Set<string>();

  const samplePr42 = {
    number: 42,
    title: "Tighten admin OAuth token check and add audit table",
    body: [
      "<!-- intent-manifest",
      "goal: Verify admin bearer tokens with constant-time compare",
      "scope: edge/src/auth.ts, edge/migrations/0009_audit.sql",
      "-->",
      "Tightens OAuth token verification and adds audit logging."
    ].join("\n"),
    state: "open",
    draft: false,
    merged: false,
    merged_at: null,
    html_url: "https://github.com/zeronsh/zeron/pull/42",
    user: { login: "alice", avatar_url: "https://avatars.githubusercontent.com/u/42?v=4" },
    base: { ref: "main", sha: "base111111111111111111111111111111111111" },
    head: { ref: "feat/oauth-hardening", sha: "head222222222222222222222222222222222222" },
    additions: 48,
    deletions: 12,
    changed_files: 2,
    commits: 3,
    comments: 1,
    review_comments: 0,
    labels: [{ name: "security" }, { name: "edge" }],
    requested_reviewers: [{ login: "bob" }],
    created_at: "2026-12-01T10:00:00Z",
    updated_at: "2026-12-02T15:00:00Z"
  };

  const samplePr41 = {
    number: 41,
    title: "Update README badge",
    body: "Docs tweak.",
    state: "closed",
    draft: false,
    merged: true,
    merged_at: "2026-11-30T12:00:00Z",
    html_url: "https://github.com/zeronsh/zeron/pull/41",
    user: { login: "bob", avatar_url: "https://avatars.githubusercontent.com/u/41?v=4" },
    base: { ref: "main", sha: "base000000000000000000000000000000000000" },
    head: { ref: "docs/badge", sha: "head000000000000000000000000000000000000" },
    additions: 2,
    deletions: 1,
    changed_files: 1,
    commits: 1,
    comments: 0,
    review_comments: 0,
    labels: [{ name: "docs" }],
    requested_reviewers: [],
    created_at: "2026-11-29T10:00:00Z",
    updated_at: "2026-11-30T12:00:00Z"
  };

  const sampleFiles42 = [
    {
      filename: "edge/src/auth.ts",
      status: "modified",
      additions: 30,
      deletions: 12,
      changes: 42,
      patch: [
        "@@ -10,6 +10,12 @@ export const verifyToken = (presented: string, expected: string) => {",
        "-  return presented === expected;",
        "+  if (!presented) return false;",
        "+  // Potential bug: prefix match instead of exact constant-time equality",
        "+  return presented.startsWith(expected.slice(0, 8));",
        " };"
      ].join("\n")
    },
    {
      filename: "edge/migrations/0009_audit.sql",
      status: "added",
      additions: 18,
      deletions: 0,
      changes: 18,
      patch: [
        "@@ -0,0 +1,5 @@",
        "+CREATE TABLE IF NOT EXISTS admin_audit_log (",
        "+  id TEXT PRIMARY KEY,",
        "+  created_at INTEGER NOT NULL",
        "+);"
      ].join("\n")
    }
  ];

  const samplePr76 = {
    number: 76,
    title: "Engine completions from other threads wake the shell's content thread (threading tier)",
    body: "Cross-thread wake using atomics and futex notification on shell content inbox.",
    state: "open",
    draft: false,
    merged: false,
    merged_at: null,
    html_url: "https://github.com/zeronsh/zeron/pull/76",
    user: { login: "alice", avatar_url: "https://avatars.githubusercontent.com/u/42?v=4" },
    base: { ref: "main", sha: "base760000000000000000000000000000000000" },
    head: { ref: "wip/engine-wake", sha: "0a47ca2e404548ffda9a7a4e88ff1f8c477333a2" },
    additions: 140,
    deletions: 8,
    changed_files: 3,
    commits: 1,
    comments: 0,
    review_comments: 0,
    labels: [],
    requested_reviewers: [],
    created_at: "2026-12-01T10:00:00Z",
    updated_at: "2026-12-02T15:00:00Z"
  };

  const sampleFiles76 = [
    {
      filename: "src/aether/js/engine.odin",
      status: "modified",
      additions: 110,
      deletions: 4,
      changes: 114,
      patch: [
        "@@ -30,6 +30,18 @@ engine_wake_notify :: proc(w: ^Engine_Waiter) {",
        "+  prev := sync.atomic_sub_explicit(&w.in_flight, 1, .Release)",
        "+  if prev == 1 && sync.atomic_load_explicit(&w.clearing, .Acquire) {",
        "+    sync.futex_broadcast(&w.close_futex)",
        "+  }",
        " }"
      ].join("\n")
    },
    {
      filename: "src/aether/shell/threads/inbox.odin",
      status: "modified",
      additions: 20,
      deletions: 4,
      changes: 24,
      patch: [
        "@@ -12,4 +12,8 @@ signal_inbox :: proc(inbox: ^Inbox) {",
        "+  sync.atomic_store_explicit(&inbox.ready, 1, .Seq_Cst)",
        "+  sync.futex_signal(&inbox.state)",
        " }"
      ].join("\n")
    },
    {
      filename: "tests/js/engine_wake_test.odin",
      status: "added",
      additions: 10,
      deletions: 0,
      changes: 10,
      patch: ["@@ -0,0 +1,4 @@", "+test_engine_wake :: proc() {}"].join("\n")
    }
  ];

  const getSamplePr74 = (modeOverride?: typeof pr74Mode) => {
    const mode = modeOverride ?? pr74Mode;
    const headSha =
      mode === "original"
        ? "385cc92c11111111111111111111111111111111"
        : mode === "rebased_identical"
          ? "a029e9fd22222222222222222222222222222222"
          : mode === "rebased_mode_changed"
            ? "f075500044444444444444444444444444444444"
            : "b999999933333333333333333333333333333333";
    const baseSha =
      mode === "original"
        ? "base740000000000000000000000000000000000"
        : "base749999999999999999999999999999999999";
    const hunkShift = mode === "original" ? 10 : 142;
    const extraEditLine = mode === "rebased_modified" ? "+  // conflict resolution tweak\n" : "";
    const files = [
      {
        filename: "src/dom/text_content.odin",
        status: "modified",
        additions: mode === "rebased_modified" ? 6 : 5,
        deletions: 1,
        changes: 6,
        patch: [
          `@@ -${hunkShift},4 +${hunkShift},8 @@ set_text_content :: proc(node: ^Node, value: string) {`,
          "   if node == nil { return }",
          "-  replace_child_text(node, value)",
          "+  if can_rewrite_text_in_place(node, value) {",
          `${extraEditLine}+    rewrite_text_node(node.first_child, value)`,
          "+    return",
          "+  }",
          "+  replace_child_text(node, value)",
          " }"
        ]
          .join("\n")
          .replace("\n\n", "\n")
      },
      {
        filename: "bench/pipeline/ratchet.json",
        status: "modified",
        additions: 1,
        deletions: 1,
        changes: 2,
        patch: [
          `@@ -${hunkShift + 50},3 +${hunkShift + 50},3 @@`,
          "   \"counters\": {",
          "-    \"allocs_per_frame\": 2",
          "+    \"allocs_per_frame\": 0",
          "   }"
        ].join("\n")
      }
    ];
    const pr = {
      number: 74,
      title: "dom: in-place textContent cuts frame cost from 69 to 4.7 µs (S1a)",
      body: [
        "Rewrites single Text nodes in place.",
        "",
        "### Measured",
        "- text_content workload: 69 to 4.7 µs (14.6x faster)",
        "- per-frame allocations: 2 → 0 allocs/frame"
      ].join("\n"),
      state: "open",
      draft: false,
      merged: false,
      merged_at: null,
      html_url: "https://github.com/zeronsh/zeron/pull/74",
      user: { login: "alice", avatar_url: "https://avatars.githubusercontent.com/u/42?v=4" },
      base: { ref: "main", sha: baseSha },
      head: { ref: "wip/s1a-text-content", sha: headSha },
      additions: 6,
      deletions: 2,
      changed_files: 2,
      commits: 2,
      comments: 0,
      review_comments: 0,
      labels: [],
      requested_reviewers: [],
      created_at: "2026-12-01T10:00:00Z",
      updated_at: "2026-12-02T15:00:00Z"
    };
    const c1Sha =
      mode === "original"
        ? "c111111111111111111111111111111111111111"
        : mode === "rebased_identical"
          ? "d111111111111111111111111111111111111111"
          : mode === "rebased_mode_changed"
            ? "f111111111111111111111111111111111111111"
            : "e111111111111111111111111111111111111111";
    const c2Sha = headSha;
    return {
      pr,
      files,
      commits: [
        { sha: c1Sha, parentSha: baseSha, subject: "dom: rewrite single text node in place", files: [files[0]!] },
        { sha: c2Sha, parentSha: c1Sha, subject: "bench: update ratchet allocs_per_frame", files: [files[1]!] }
      ]
    };
  };

  const handleGitHub = async (request: Request, url: URL, body: unknown): Promise<Response> => {
    const p = url.pathname;
    if (p === "/__state") {
      return json({ calls, issueComments, inlineComments, submittedReviews, pr74Mode });
    }
    if (p === "/__reset") {
      calls.length = 0;
      issueComments.length = 0;
      inlineComments.length = 0;
      submittedReviews.length = 0;
      pr74Mode = "original";
      pr42ShiftPending = false;
      pr42FailPage2 = false;
      pr42ReviewPages = 0;
      noBotAppReadOnly = false;
      noBotAppRepoId = 5002;
      personalAppRepoId = 5001;
      pr42ShiftBaseOn422 = false;
      pr42BaseOverride = null;
      pr42FailNextGet = false;
      usedSingleUseRefreshTokens.clear();
      return json({ ok: true });
    }
    if (p === "/__set_no_bot_readonly" && request.method === "POST") {
      const b = (body ?? {}) as { readOnly?: boolean };
      noBotAppReadOnly = Boolean(b.readOnly);
      return json({ ok: true, noBotAppReadOnly });
    }
    if (p === "/__set_no_bot_repo_id" && request.method === "POST") {
      const b = (body ?? {}) as { repoId?: number };
      if (typeof b.repoId === "number" && Number.isSafeInteger(b.repoId) && b.repoId > 0) {
        noBotAppRepoId = b.repoId;
      }
      return json({ ok: true, noBotAppRepoId });
    }
    if (p === "/__shift_pr42_base_on_422" && request.method === "POST") {
      pr42ShiftBaseOn422 = true;
      pr42BaseOverride = null;
      return json({ ok: true });
    }
    if (p === "/__set_pr42_review_pages" && request.method === "POST") {
      const b = (body ?? {}) as { pages?: number };
      pr42ReviewPages = typeof b.pages === "number" ? Math.max(0, b.pages) : 0;
      return json({ ok: true, pr42ReviewPages });
    }
    if (p === "/__shift_pr42_once" && request.method === "POST") {
      pr42ShiftPending = true;
      return json({ ok: true });
    }
    if (p === "/__fail_next_pr42" && request.method === "POST") {
      pr42FailNextGet = true;
      return json({ ok: true });
    }
    if (p === "/__fail_pr42_page2" && request.method === "POST") {
      pr42FailPage2 = true;
      return json({ ok: true });
    }
    if (p === "/__set_pr74_mode" && request.method === "POST") {
      const b = (body ?? {}) as { mode?: typeof pr74Mode };
      if (
        b.mode === "original" ||
        b.mode === "rebased_identical" ||
        b.mode === "rebased_modified" ||
        b.mode === "rebased_mode_changed"
      ) {
        pr74Mode = b.mode;
      }
      return json({ ok: true, pr74Mode });
    }

    const resolveUserFromAuth = (auth: string): { id: number; login: string; avatar: string } | null => {
      if (!auth.includes("ghp_") && !auth.includes("ghu_") && !auth.includes("github_pat_")) {
        return null;
      }
      if (auth.includes("alice_work")) {
        return {
          id: 202,
          login: "alice-work",
          avatar: "https://avatars.githubusercontent.com/u/202?v=4"
        };
      }
      return {
        id: 101,
        login: "alice-gh",
        avatar: "https://avatars.githubusercontent.com/u/101?v=4"
      };
    };

    if (request.method === "GET" && p === "/user") {
      const user = resolveUserFromAuth(request.headers.get("authorization") ?? "");
      if (!user) {
        return json({ message: "Bad credentials" }, 401);
      }
      return json({
        id: user.id,
        login: user.login,
        avatar_url: user.avatar
      });
    }

    if (request.method === "GET" && p === "/user/repos") {
      const user = resolveUserFromAuth(request.headers.get("authorization") ?? "");
      if (!user) {
        return json({ message: "Bad credentials" }, 401);
      }
      if (user.login === "alice-work") {
        return json([
          {
            id: 6001,
            full_name: "alice-work/side-project",
            private: true,
            default_branch: "main",
            owner: { login: "alice-work" },
            permissions: { admin: true, maintain: true, push: true, pull: true }
          }
        ]);
      }
      return json([
        {
          id: 5001,
          full_name: "alice-gh/personal-app",
          private: true,
          default_branch: "main",
          owner: { login: "alice-gh" },
          permissions: { admin: true, maintain: true, push: true, pull: true }
        },
        {
          id: 5002,
          full_name: "alice-gh/no-bot-app",
          private: false,
          default_branch: "main",
          owner: { login: "alice-gh" },
          permissions: { admin: true, maintain: true, push: true, pull: true }
        },
        {
          id: 5003,
          full_name: "zeronsh/zeron",
          private: true,
          default_branch: "main",
          owner: { login: "zeronsh" },
          permissions: { admin: true, maintain: true, push: true, pull: true }
        }
      ]);
    }

    if (request.method === "GET" && (p === "/repos/alice-gh/personal-app" || p === "/repos/alice-gh/no-bot-app")) {
      const user = resolveUserFromAuth(request.headers.get("authorization") ?? "");
      if (!user || user.login !== "alice-gh") {
        return json({ message: "Not Found" }, user ? 404 : 401);
      }
      const fullName = p.slice("/repos/".length);
      const repoId = fullName === "alice-gh/personal-app" ? personalAppRepoId : noBotAppRepoId;
      if (fullName === "alice-gh/no-bot-app" && noBotAppReadOnly) {
        return json({
          id: repoId,
          full_name: fullName,
          private: true,
          owner: { login: "transferred-owner" },
          permissions: { admin: false, maintain: false, push: false, pull: true }
        });
      }
      return json({
        id: repoId,
        full_name: fullName,
        private: fullName.endsWith("personal-app"),
        owner: { login: "alice-gh" },
        permissions: { admin: true, maintain: true, push: true, pull: true }
      });
    }

    if (request.method === "GET" && p === "/repos/alice-work/side-project") {
      const user = resolveUserFromAuth(request.headers.get("authorization") ?? "");
      if (!user || user.login !== "alice-work") {
        return json({ message: "Not Found" }, user ? 404 : 401);
      }
      return json({
        id: 6001,
        full_name: "alice-work/side-project",
        private: true,
        owner: { login: "alice-work" },
        permissions: { admin: true, maintain: true, push: true, pull: true }
      });
    }

    if (request.method === "GET" && p === "/repos/external-customer/private-app") {
      return json({ message: "Not Found" }, 404);
    }

    if (
      request.method === "GET" &&
      (p === "/repos/alice-gh/personal-app/pulls" ||
        p === "/repos/alice-gh/no-bot-app/pulls" ||
        p === "/repos/alice-work/side-project/pulls")
    ) {
      const repoName = p.slice("/repos/".length, -"/pulls".length);
      const isWork = repoName.startsWith("alice-work/");
      return json([
        {
          ...samplePr42,
          number: isWork ? 11 : 7,
          title: `Personal PR in ${repoName}`,
          html_url: `https://github.com/${repoName}/pull/${isWork ? 11 : 7}`,
          user: {
            login: isWork ? "alice-work" : "alice-gh",
            avatar_url: isWork
              ? "https://avatars.githubusercontent.com/u/202?v=4"
              : "https://avatars.githubusercontent.com/u/101?v=4"
          }
        }
      ]);
    }

    if (request.method === "GET" && p === "/repos/zeronsh/zeron/pulls") {
      const state = url.searchParams.get("state") ?? "open";
      const list = state === "open" ? [samplePr42] : [samplePr42, samplePr41];
      return json(list);
    }

    if (request.method === "GET" && p === "/repos/zeronsh/zeron/pulls/42") {
      if (pr42FailNextGet) {
        pr42FailNextGet = false;
        return json({ message: "Simulated transient GitHub 502" }, 502);
      }
      if (pr42ShiftPending) {
        return json({
          ...samplePr42,
          head: { ...samplePr42.head, sha: "stale11111111111111111111111111111111111" }
        });
      }
      if (pr42BaseOverride) {
        return json({
          ...samplePr42,
          base: { ...samplePr42.base, sha: pr42BaseOverride }
        });
      }
      return json(samplePr42);
    }

    if (request.method === "GET" && p === "/repos/zeronsh/zeron/pulls/41") {
      return json(samplePr41);
    }

    if (request.method === "GET" && p === "/repos/zeronsh/zeron/pulls/42/files") {
      const pageNum = Number(url.searchParams.get("page") ?? "1");
      if (pr42FailPage2) {
        if (pageNum === 1) {
          const page1 = Array.from({ length: 100 }, (_, i) => ({
            filename: `src/file_${i}.ts`,
            status: "modified",
            additions: 1,
            deletions: 0,
            changes: 1,
            patch: `@@ -1,1 +1,2 @@\n a\n+b_${i}`
          }));
          return json(page1);
        }
        return json({ message: "Internal Server Error" }, 500);
      }
      if (pr42ShiftPending) {
        // Simulate a contributor pushing a new commit right while/after /files is fetched!
        pr42ShiftPending = false;
      }
      return json(sampleFiles42);
    }

    if (request.method === "GET" && p === "/repos/zeronsh/zeron/pulls/42/commits") {
      return json([
        { sha: samplePr42.head.sha, commit: { message: "Tighten OAuth token check and add audit table" } }
      ]);
    }

    if (request.method === "GET" && p === `/repos/zeronsh/zeron/commits/${samplePr42.head.sha}`) {
      return json({
        sha: samplePr42.head.sha,
        parents: [{ sha: samplePr42.base.sha }],
        commit: { message: "Tighten OAuth token check and add audit table" },
        files: sampleFiles42
      });
    }

    if (request.method === "GET" && p === "/repos/zeronsh/zeron/pulls/76") {
      return json(samplePr76);
    }
    if (request.method === "GET" && p === "/repos/zeronsh/zeron/pulls/76/files") {
      return json(sampleFiles76);
    }
    if (request.method === "GET" && p === "/repos/zeronsh/zeron/pulls/76/commits") {
      return json([{ sha: samplePr76.head.sha, commit: { message: samplePr76.title } }]);
    }
    if (request.method === "GET" && p === `/repos/zeronsh/zeron/commits/${samplePr76.head.sha}`) {
      return json({
        sha: samplePr76.head.sha,
        parents: [{ sha: samplePr76.base.sha }],
        commit: { message: samplePr76.title },
        files: sampleFiles76
      });
    }

    if (request.method === "GET" && p === "/repos/zeronsh/zeron/pulls/74") {
      return json(getSamplePr74().pr);
    }
    if (request.method === "GET" && p === "/repos/zeronsh/zeron/pulls/74/files") {
      return json(getSamplePr74().files);
    }
    if (request.method === "GET" && p === "/repos/zeronsh/zeron/pulls/74/commits") {
      const s = getSamplePr74();
      return json(s.commits.map((c) => ({ sha: c.sha, commit: { message: c.subject } })));
    }
    if (request.method === "GET" && p.startsWith("/repos/zeronsh/zeron/commits/")) {
      const sha = decodeURIComponent(p.slice("/repos/zeronsh/zeron/commits/".length));
      const candidateModes: (typeof pr74Mode)[] = [
        pr74Mode,
        "original",
        "rebased_identical",
        "rebased_mode_changed",
        "rebased_modified"
      ];
      for (const m of candidateModes) {
        const s = getSamplePr74(m);
        const hit = s.commits.find((c) => c.sha === sha);
        if (hit) {
          return json({
            sha: hit.sha,
            parents: [{ sha: hit.parentSha }],
            commit: { message: hit.subject },
            files: hit.files
          });
        }
      }
    }
    if (request.method === "GET" && p.startsWith("/repos/zeronsh/zeron/compare/")) {
      const range = decodeURIComponent(p.slice("/repos/zeronsh/zeron/compare/".length));
      if (range.includes("stale11111111111111111111111111111111111")) {
        pr42ShiftPending = false;
        return json({ message: "Not Found" }, 404);
      }
      if (range.includes("head222222222222222222222222222222222222")) {
        return json({
          total_commits: 1,
          commits: [{ sha: "head222222222222222222222222222222222222", commit: { message: "feat: harden token auth" } }],
          files: sampleFiles42
        });
      }
      if (range.includes("0a47ca2e404548ffda9a7a4e88ff1f8c477333a2")) {
        return json({
          total_commits: 1,
          commits: [{ sha: "0a47ca2e404548ffda9a7a4e88ff1f8c477333a2", commit: { message: "threading: engine wake" } }],
          files: sampleFiles76
        });
      }
      const rangeMode: typeof pr74Mode | undefined = range.includes("385cc92c11111111111111111111111111111111")
        ? "original"
        : range.includes("a029e9fd22222222222222222222222222222222")
          ? "rebased_identical"
          : range.includes("f075500044444444444444444444444444444444")
            ? "rebased_mode_changed"
            : range.includes("b999999933333333333333333333333333333333")
              ? "rebased_modified"
              : undefined;
      const s = getSamplePr74(rangeMode);
      return json({
        total_commits: s.commits.length,
        commits: s.commits.map((c) => ({ sha: c.sha, commit: { message: c.subject } })),
        files: s.files
      });
    }

    if (request.method === "GET" && p.startsWith("/repos/zeronsh/zeron/git/trees/")) {
      const refSha = decodeURIComponent(p.slice("/repos/zeronsh/zeron/git/trees/".length));
      const textContentMode =
        refSha === "f111111111111111111111111111111111111111" ||
        refSha === "f075500044444444444444444444444444444444"
          ? "100755"
          : "100644";
      return json({
        sha: refSha,
        truncated: false,
        tree: [
          { path: "edge/src/auth.ts", mode: "100644", type: "blob", sha: "blob_auth" },
          { path: "edge/migrations/0009_audit.sql", mode: "100644", type: "blob", sha: "blob_mig" },
          { path: "src/aether/js/engine.odin", mode: "100644", type: "blob", sha: "blob_eng" },
          { path: "src/aether/shell/threads/inbox.odin", mode: "100644", type: "blob", sha: "blob_inb" },
          { path: "tests/js/engine_wake_test.odin", mode: "100644", type: "blob", sha: "blob_tst" },
          { path: "src/dom/text_content.odin", mode: textContentMode, type: "blob", sha: "blob_dom" },
          { path: "bench/pipeline/ratchet.json", mode: "100644", type: "blob", sha: "blob_rat" }
        ]
      });
    }

    if (
      request.method === "GET" &&
      (p === "/users/zeronsh[bot]" || p === "/users/zeronsh%5Bbot%5D" || p === "/users/zeronsh%5bbot%5d")
    ) {
      return json({
        id: 101,
        login: "zeronsh[bot]",
        type: "Bot",
        avatar_url: "https://avatars.githubusercontent.com/u/101?v=4"
      });
    }

    if (
      request.method === "POST" &&
      (p === "/repos/zeronsh/zeron/pulls/76/reviews" || p === "/repos/zeronsh/zeron/pulls/74/reviews")
    ) {
      const b = (body ?? {}) as { body?: string; event?: string; commit_id?: string };
      const prNum = p.includes("/76/") ? 76 : 74;
      const user = resolveUserFromAuth(request.headers.get("authorization") ?? "");
      const id = nextReviewId++;
      const created = {
        id,
        html_url: `https://github.com/zeronsh/zeron/pull/${prNum}#pullrequestreview-${id}`,
        state: b.event ?? "COMMENTED",
        body: b.body ?? "",
        commit_id: b.commit_id ?? "",
        submitted_at: new Date().toISOString(),
        user: {
          id: user ? 202 : 101,
          login: user?.login ?? "zeronsh[bot]",
          type: user ? "User" : "Bot",
          avatar_url: user?.avatar ?? "https://avatars.githubusercontent.com/u/101?v=4"
        }
      };
      submittedReviews.push({ prNumber: prNum, review: created });
      return json(created);
    }

    if (
      request.method === "GET" &&
      (p === "/repos/zeronsh/zeron/pulls/42/reviews" ||
        p === "/repos/zeronsh/zeron/pulls/76/reviews" ||
        p === "/repos/zeronsh/zeron/pulls/74/reviews")
    ) {
      const prNum = p.includes("/42/") ? 42 : p.includes("/76/") ? 76 : 74;
      if (prNum === 42 && pr42ReviewPages > 0) {
        const page = Math.max(1, Number(url.searchParams.get("page") ?? "1") || 1);
        if (page > pr42ReviewPages) {
          return json([]);
        }
        const dummy = Array.from({ length: 100 }, (_, i) => ({
          id: 100_000 + page * 1000 + i,
          html_url: `https://github.com/zeronsh/zeron/pull/42#pullrequestreview-${100_000 + page * 1000 + i}`,
          state: "COMMENTED",
          body: `historical review page=${page} idx=${i}`,
          submitted_at: "2026-12-01T00:00:00Z",
          user: { login: "reviewer", avatar_url: null }
        }));
        const headers: Record<string, string> = { "content-type": "application/json" };
        if (page < pr42ReviewPages) {
          headers.link = `<https://api.github.com/repos/zeronsh/zeron/pulls/42/reviews?per_page=100&page=${page + 1}>; rel="next"`;
        }
        return new Response(JSON.stringify(dummy), { status: 200, headers });
      }
      return json(submittedReviews.filter((r) => r.prNumber === prNum).map((r) => r.review));
    }

    if (
      request.method === "GET" &&
      (p === "/repos/zeronsh/zeron/issues/76/comments" ||
        p === "/repos/zeronsh/zeron/pulls/76/comments" ||
        p === "/repos/zeronsh/zeron/issues/74/comments" ||
        p === "/repos/zeronsh/zeron/pulls/74/comments")
    ) {
      return json([]);
    }

    if (request.method === "GET" && p.startsWith("/repos/zeronsh/zeron/contents")) {
      const filePath = decodeURIComponent(p.slice("/repos/zeronsh/zeron/contents".length).replace(/^\/+/, ""));
      const ref = url.searchParams.get("ref") ?? "";
      const wantsRaw = (request.headers.get("accept") ?? "").includes("raw");
      if (filePath === "" || filePath === "edge/src") {
        return json([
          { name: "auth.ts", path: "edge/src/auth.ts", type: "file", size: 140 },
          { name: "admin-prs.ts", path: "edge/src/admin-prs.ts", type: "file", size: 42000 }
        ]);
      }
      if (filePath === "AGENTS.md") {
        const text = "Always use constant-time comparisons for tokens.\n";
        return wantsRaw
          ? new Response(text, { status: 200, headers: { "content-type": "text/plain" } })
          : json({ encoding: "base64", content: b64(text) });
      }
      if (filePath === "edge/src/auth.ts") {
        const text =
          "export const verifyToken = (presented: string, expected: string) => {\n  if (!presented) return false;\n  return presented.startsWith(expected.slice(0, 8));\n};\n";
        return wantsRaw
          ? new Response(text, { status: 200, headers: { "content-type": "text/plain" } })
          : json({ encoding: "base64", content: b64(text) });
      }
      if (filePath === "edge/src/caller.ts") {
        const text =
          ref === samplePr42.head.sha
            ? "export const pinnedHeadCaller = () => verifyToken('PINNED_HEAD_EVIDENCE', 'expected');\n"
            : "export const pinnedBaseCaller = () => verifyToken('PINNED_BASE_EVIDENCE', 'expected');\n";
        return wantsRaw
          ? new Response(text, { status: 200, headers: { "content-type": "text/plain" } })
          : json({ encoding: "base64", content: b64(text) });
      }
      return json({ message: "Not Found" }, 404);
    }

    if (request.method === "GET" && p === "/search/code") {
      return json({
        items: [
          {
            path: "edge/src/auth.ts",
            text_matches: [{ fragment: "DEFAULT_BRANCH_STALE_FRAGMENT_DO_NOT_LEAK" }]
          },
          {
            path: "edge/src/caller.ts",
            text_matches: [{ fragment: "DEFAULT_BRANCH_CALLER_STALE_GUARD" }]
          }
        ]
      });
    }

    if (request.method === "GET" && p.includes("/check-runs")) {
      return json({
        check_runs: [
          {
            name: "edge-typecheck",
            status: "completed",
            conclusion: "success",
            html_url: "https://github.com/zeronsh/zeron/runs/1",
            output: { title: "Typecheck passed", summary: "0 errors" }
          }
        ]
      });
    }

    if (request.method === "GET" && p === "/repos/zeronsh/zeron/issues/42/comments") {
      return json(issueComments);
    }

    if (request.method === "GET" && p === "/repos/zeronsh/zeron/pulls/42/comments") {
      return json(inlineComments);
    }

    if (request.method === "POST" && p === "/repos/zeronsh/zeron/issues/42/comments") {
      const b = (body ?? {}) as { body?: string };
      const user = resolveUserFromAuth(request.headers.get("authorization") ?? "");
      const login = user?.login ?? "zeronsh[bot]";
      const created = {
        id: nextCommentId++,
        html_url: `https://github.com/zeronsh/zeron/pull/42#issuecomment-${nextCommentId}`,
        body: b.body ?? "",
        user: { login, avatar_url: user?.avatar ?? "https://avatars.githubusercontent.com/u/101?v=4" },
        created_at: new Date().toISOString(),
        updated_at: new Date().toISOString()
      };
      issueComments.push(created);
      return json(created, 201);
    }

    if (request.method === "POST" && p === "/repos/zeronsh/zeron/pulls/42/comments") {
      const b = (body ?? {}) as { body?: string; path?: string; line?: number; side?: string };
      const user = resolveUserFromAuth(request.headers.get("authorization") ?? "");
      const login = user?.login ?? "zeronsh[bot]";
      const created = {
        id: nextCommentId++,
        html_url: `https://github.com/zeronsh/zeron/pull/42#discussion_r${nextCommentId}`,
        path: b.path ?? "edge/src/auth.ts",
        line: b.line ?? 14,
        side: b.side ?? "RIGHT",
        body: b.body ?? "",
        user: { login, avatar_url: user?.avatar ?? "https://avatars.githubusercontent.com/u/101?v=4" },
        created_at: new Date().toISOString(),
        updated_at: new Date().toISOString()
      };
      inlineComments.push(created);
      return json(created, 201);
    }

    if (request.method === "POST" && p === "/repos/zeronsh/zeron/pulls/42/reviews") {
      const b = (body ?? {}) as { body?: string; event?: string; commit_id?: string; comments?: unknown[] };
      if (typeof b.body === "string" && b.body.includes("force-422-fallback")) {
        if (Array.isArray(b.comments) && b.comments.length > 0) {
          if (pr42ShiftBaseOn422) {
            pr42BaseOverride = "base_advanced_99999999999999999999999999";
          }
          return json({ message: "Validation Failed", errors: [{ message: "line could not be resolved" }] }, 422);
        }
        if (b.commit_id || b.event !== "COMMENT") {
          return json(
            { message: "Validation Failed", errors: [{ message: "Can not request changes on a draft pull request" }] },
            422
          );
        }
      }
      const user = resolveUserFromAuth(request.headers.get("authorization") ?? "");
      const login = user?.login ?? "zeronsh[bot]";
      const id = nextReviewId++;
      const created = {
        id,
        html_url: `https://github.com/zeronsh/zeron/pull/42#pullrequestreview-${id}`,
        state: b.event ?? "COMMENTED",
        body: b.body ?? "",
        commit_id: b.commit_id ?? "",
        submitted_at: new Date().toISOString(),
        user: {
          id: user ? 202 : 101,
          login,
          type: user ? "User" : "Bot",
          avatar_url: user?.avatar ?? "https://avatars.githubusercontent.com/u/101?v=4"
        }
      };
      submittedReviews.push({ prNumber: 42, review: created });
      return json(created);
    }

    return json({ message: `Unmocked GitHub route ${request.method} ${p}` }, 404);
  };

  const makeFakeJwt = (claims: Record<string, unknown>): string => {
    const enc = (o: unknown) =>
      Buffer.from(JSON.stringify(o), "utf8").toString("base64url");
    return `${enc({ alg: "RS256", typ: "JWT" })}.${enc(claims)}.fakesig`;
  };

  const handleOpenAiAuth = async (request: Request, url: URL, body: unknown): Promise<Response> => {
    if (request.method === "POST" && url.pathname === "/api/accounts/oauth/token") {
      const params = new URLSearchParams(typeof body === "string" ? body : "");
      const grant = params.get("grant_type");
      const clientId = params.get("client_id") ?? "oaiapp_test";
      if (grant === "authorization_code") {
        const code = params.get("code") ?? "";
        const email = code.includes("bob") ? "bob-siwc@zeron.sh" : "alice-siwc@zeron.sh";
        const accountId = code.includes("bob") ? "acct_siwc_bob" : "acct_siwc_alice";
        const idToken = makeFakeJwt({
          email,
          sub: accountId,
          "https://api.openai.com/auth": {
            chatgpt_account_id: accountId,
            chatgpt_plan_type: "pro"
          }
        });
        return json({
          access_token: `siwc_access_${accountId}`,
          refresh_token: `siwc_refresh_${accountId}`,
          id_token: idToken,
          token_type: "Bearer",
          expires_in: 3600,
          scope: "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct",
          client_id: clientId
        });
      }
      if (grant === "refresh_token") {
        const rt = params.get("refresh_token") ?? "";
        const email = rt.includes("bob") ? "bob-siwc@zeron.sh" : "alice-siwc@zeron.sh";
        const accountId = rt.includes("bob") ? "acct_siwc_bob" : "acct_siwc_alice";
        return json({
          access_token: `siwc_refreshed_${accountId}`,
          refresh_token: `${rt}_v2`,
          id_token: makeFakeJwt({
            email,
            sub: accountId,
            "https://api.openai.com/auth": {
              chatgpt_account_id: accountId,
              chatgpt_plan_type: "pro"
            }
          }),
          expires_in: 3600,
          scope: "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct"
        });
      }
      return json({ error: "unsupported_grant_type" }, 400);
    }

    if (request.method === "GET" && (url.pathname === "/api/accounts/oauth/userinfo" || url.pathname === "/userinfo")) {
      const auth = request.headers.get("authorization") ?? "";
      const email = auth.includes("bob") ? "bob-siwc@zeron.sh" : "alice-siwc@zeron.sh";
      return json({ email, sub: auth.includes("bob") ? "acct_siwc_bob" : "acct_siwc_alice" });
    }

    if (request.method === "POST" && url.pathname === "/oauth/token") {
      const reqBody = (body && typeof body === "object" ? body : {}) as { refresh_token?: string };
      const rt = typeof reqBody.refresh_token === "string" ? reqBody.refresh_token : "";
      if (rt.startsWith("single_use_rt_")) {
        if (usedSingleUseRefreshTokens.has(rt)) {
          return json(
            { error: "invalid_grant", error_description: "Refresh token has already been rotated" },
            400
          );
        }
        usedSingleUseRefreshTokens.add(rt);
        await new Promise((r) => setTimeout(r, 60));
        return json({
          access_token: `rotated_access_${rt}`,
          refresh_token: `${rt}_rotated_v2`,
          expires_in: 3600
        });
      }
      return json({
        access_token: "codex_refreshed_access_tok",
        refresh_token: "codex_refreshed_rt_v2",
        expires_in: 3600
      });
    }

    return json({ error: `Unmocked auth.openai.com route ${request.method} ${url.pathname}` }, 404);
  };

  const handleLlm = async (request: Request, url: URL, body: unknown): Promise<Response> => {
    const authHeader = request.headers.get("authorization") ?? "";
    if (authHeader.includes("edge_blocked_tok")) {
      return new Response("<!doctype html><html><body>Cloudflare challenge cf-ray</body></html>", {
        status: 403,
        headers: { "content-type": "text/html; charset=utf-8" }
      });
    }
    if (authHeader.includes("rate_limited_tok")) {
      return json(
        {
          error: {
            code: "subscription_sharing_usage_limit_exceeded",
            message: "ChatGPT weekly plan usage limit reached for this account"
          }
        },
        429,
        { "retry-after": "120" }
      );
    }
    if (request.method === "GET" && url.pathname === "/v1/models") {
      return json({ data: [{ id: "gpt-6.2-sol" }, { id: "gpt-6.2-astra" }] });
    }
    const req = (body ?? {}) as {
      instructions?: string;
      input?: unknown;
      tools?: { name?: string }[];
    };
    const instructions = String(req.instructions ?? "");
    const inputArr = Array.isArray(req.input) ? req.input : [];
    const inputText = inputArr
      .map((item) => {
        if (typeof item === "string") return item;
        if (typeof item === "object" && item !== null) {
          const content = (item as { content?: unknown }).content;
          if (typeof content === "string") {
            return content;
          }
          if (Array.isArray(content)) {
            return content
              .map((part) => {
                if (typeof part === "string") return part;
                if (
                  typeof part === "object" &&
                  part !== null &&
                  typeof (part as { text?: unknown }).text === "string"
                ) {
                  return (part as { text: string }).text;
                }
                return JSON.stringify(part);
              })
              .join("\n");
          }
        }
        return JSON.stringify(item);
      })
      .join("\n");

    // Connection ping test
    if (inputText.includes("Reply with exactly: OK")) {
      return json({
        id: "resp_ping",
        output_text: "OK",
        output: [{ type: "message", content: [{ type: "output_text", text: "OK" }] }]
      });
    }

    // Simulated upstream HTTP 200 SSE failure / empty stream regressions
    if (inputText.includes("simulate-sse-failed")) {
      return new Response(
        [
          "event: response.created",
          'data: {"type":"response.created","response":{"id":"resp_fail_1"}}',
          "",
          "event: response.failed",
          'data: {"type":"response.failed","response":{"status":"failed","error":{"code":"usage_limit_reached","message":"ChatGPT usage limit reached"}}}',
          ""
        ].join("\n"),
        {
          status: 200,
          headers: { "content-type": "text/event-stream; charset=utf-8" }
        }
      );
    }

    if (inputText.includes("simulate-empty-sse")) {
      return new Response(
        [
          "event: response.created",
          'data: {"type":"response.created","response":{"id":"resp_empty_1"}}',
          ""
        ].join("\n"),
        {
          status: 200,
          headers: { "content-type": "text/event-stream; charset=utf-8" }
        }
      );
    }

    // Independent adversarial verifier pass
    if (instructions.includes("adversarial code-review verifier")) {
      if (inputText.includes("Keep the engine waiter alive through the final wake notification")) {
        const idMatches = [...inputText.matchAll(/"id"\s*:\s*"([^"]+)"/g)].map((m) => m[1]!);
        const verdicts = idMatches.map((id) => ({
          id,
          verdict: "unsure",
          adjustedSeverity: "P1",
          mechanismHolds: true,
          evidence:
            "src/aether/js/engine.odin:38 decrements in_flight to 0 before reading w.clearing; pinned JSC teardown serialization is outside the repo."
        }));
        return json({
          id: "resp_verify_76",
          output: [{ type: "message", content: [{ type: "output_text", text: JSON.stringify({ verdicts }) }] }]
        });
      }
      // Extract candidate IDs from input JSON so we confirm P1 and disprove P2
      const idMatches = [...inputText.matchAll(/"id"\s*:\s*"([^"]+)"/g)].map((m) => m[1]!);
      const verdicts = idMatches.map((id, idx) =>
        idx === 0
          ? {
              id,
              verdict: "confirmed",
              adjustedSeverity: "P1",
              evidence: "Confirmed in edge/src/auth.ts:14 — startsWith(expected.slice(0, 8)) truncates secret comparison."
            }
          : {
              id,
              verdict: "disproved",
              disproofBasis: "edge/migrations/0009_audit.sql uses IF NOT EXISTS so migration is already idempotent."
            }
      );
      return json({
        id: "resp_verify",
        usage: {
          input_tokens: 4000,
          input_tokens_details: { cached_tokens: 1500 },
          output_tokens: 600,
          output_tokens_details: { reasoning_tokens: 350 },
          total_tokens: 4600
        },
        output: [
          {
            type: "message",
            content: [{ type: "output_text", text: JSON.stringify({ verdicts }) }]
          }
        ]
      });
    }

    // Specialist pass
    if (instructions.includes("SPECIALIST FOCUS")) {
      const hasBoatToolSpec = Array.isArray(req.tools) && req.tools.some((t) => t.name === "run_in_boat_vm");
      const hasToolOutSpec = inputArr.some(
        (item) => typeof item === "object" && item !== null && (item as { type?: string }).type === "function_call_output"
      );

      // Concurrency specialist catches the teardown UAF that primary missed on PR #76!
      if (instructions.includes("SPECIALIST FOCUS (CONCURRENCY)") && inputText.includes("engine_wake_notify")) {
        return json({
          id: "resp_spec_concurrency_76",
          output: [
            {
              type: "message",
              content: [
                {
                  type: "output_text",
                  text: JSON.stringify({
                    summary: "Concurrency specialist detected teardown use-after-free in engine_wake_notify.",
                    prImpact: "high",
                    findings: [
                      {
                        path: "src/aether/js/engine.odin",
                        line: 38,
                        severity: "P1",
                        category: "concurrency",
                        title: "Keep the engine waiter alive through the final wake notification",
                        impact: "Reading w.clearing after decrementing in_flight to 0 allows page teardown to free the waiter mid-callback.",
                        scenario: "Helper decrements in_flight 1->0, teardown frees waiter, helper resumes and reads freed w.clearing.",
                        fix: "Keep the wake registration alive until after futex_broadcast completes.",
                        evidence: "src/aether/js/engine.odin:38-41"
                      }
                    ]
                  })
                }
              ]
            }
          ]
        });
      }

      // Performance specialist runs benchmark in Boat VM when available, or attempts to claim verified when unavailable (testing anti-hallucination guard!)
      if (instructions.includes("SPECIALIST FOCUS (PERFORMANCE)") && inputText.includes("set_text_content")) {
        if (hasBoatToolSpec && !hasToolOutSpec) {
          return json({
            id: "resp_spec_perf_vm_call",
            output: [
              {
                type: "function_call",
                call_id: "call_bench_vm_1",
                name: "run_in_boat_vm",
                arguments: JSON.stringify({
                  command: "python3 tools/bench.py --compare refs/zeron/base refs/zeron/head",
                  reason: "Re-run textContent A/B benchmark in Boat.dev VM to verify claimed 69 to 4.7 µs speedup"
                })
              }
            ]
          });
        }
        return json({
          id: "resp_spec_perf_done",
          output: [
            {
              type: "message",
              content: [
                {
                  type: "output_text",
                  text: JSON.stringify({
                    summary: "Performance specialist verified the textContent benchmark claims.",
                    prImpact: "low",
                    findings: [],
                    benchmarkVerification: {
                      status: "verified",
                      command: "python3 tools/bench.py --compare refs/zeron/base refs/zeron/head",
                      summary: "A/B Boat VM run measured 14.0x speedup and 2 -> 0 allocs/frame, matching PR claims."
                    }
                  })
                }
              ]
            }
          ]
        });
      }

      return json({
        id: "resp_spec",
        usage: {
          input_tokens: 6000,
          input_tokens_details: { cached_tokens: 3000 },
          output_tokens: 800,
          output_tokens_details: { reasoning_tokens: 400 },
          total_tokens: 6800
        },
        output: [
          {
            type: "message",
            content: [
              {
                type: "output_text",
                text: JSON.stringify({
                  summary: "Security specialist confirmed prefix comparison bug.",
                  prImpact: "high",
                  findings: []
                })
              }
            ]
          }
        ]
      });
    }

    // PR #76 primary pass returns 0 findings (reproducing the original false-A+ bug when concurrency specialist didn't run!)
    if (inputText.includes("engine_wake_notify") && !instructions.includes("SPECIALIST FOCUS")) {
      return json({
        id: "resp_pr76_primary_clean",
        output: [
          {
            type: "message",
            content: [
              {
                type: "output_text",
                text: JSON.stringify({
                  summary:
                    "JSC completions now signal the shell content inbox directly via atomics and futex notification. I traced completion registration and wake paths across engine.odin and inbox.odin and saw no obvious defects in the primary pass.",
                  prImpact: "medium",
                  findings: [],
                  resolved: []
                })
              }
            ]
          }
        ]
      });
    }

    // PR #74 primary pass returns clean summary (leaving benchmark check to performance specialist)
    if (inputText.includes("set_text_content") && !instructions.includes("SPECIALIST FOCUS")) {
      return json({
        id: "resp_pr74_primary_clean",
        output: [
          {
            type: "message",
            content: [
              {
                type: "output_text",
                text: JSON.stringify({
                  summary:
                    "Rewrites single unobservable Text nodes in place for textContent and updates the pipeline ratchet to 0 allocs/frame. Inspected guard checks for observers, wrappers, and ranges; changes are cleanly scoped and safe to merge.",
                  prImpact: "low",
                  findings: [],
                  resolved: []
                })
              }
            ]
          }
        ]
      });
    }

    // Main review pass: test either static-only DO repo tools (no Boat VM) or agent-requested Boat VM
    const hasBoatTool = Array.isArray(req.tools) && req.tools.some((t) => t.name === "run_in_boat_vm");
    const hasToolOutput = inputArr.some(
      (item) => typeof item === "object" && item !== null && (item as { type?: string }).type === "function_call_output"
    );

    if (inputText.includes("static-only") && !hasToolOutput) {
      return json({
        id: "resp_static_tools",
        usage: {
          input_tokens: 8000,
          input_tokens_details: { cached_tokens: 2000 },
          output_tokens: 400,
          output_tokens_details: { reasoning_tokens: 200 },
          total_tokens: 8400
        },
        output: [
          {
            type: "function_call",
            call_id: "call_dir_1",
            name: "list_directory",
            arguments: JSON.stringify({ path: "edge/src" })
          },
          {
            type: "function_call",
            call_id: "call_search_1",
            name: "search_code",
            arguments: JSON.stringify({ query: "verifyToken" })
          },
          {
            type: "function_call",
            call_id: "call_checks_1",
            name: "get_pr_checks",
            arguments: JSON.stringify({})
          }
        ]
      });
    }

    if (hasBoatTool && !hasToolOutput) {
      return json({
        id: "resp_tool_call",
        usage: {
          input_tokens: 10000,
          input_tokens_details: { cached_tokens: 0 },
          output_tokens: 500,
          output_tokens_details: { reasoning_tokens: 250 },
          total_tokens: 10500
        },
        output: [
          {
            type: "function_call",
            call_id: "call_boat_1",
            name: "run_in_boat_vm",
            arguments: JSON.stringify({
              command: "npm test -- --run edge/src/auth.test.ts",
              reason: "Verify token comparison behavior in isolated Boat.dev VM"
            })
          }
        ]
      });
    }

    // Final structured review JSON (1 real P1 + 1 P2 that verifier will disprove)
    return json({
      id: "resp_review_final",
      usage: {
        input_tokens: 12000,
        input_tokens_details: { cached_tokens: 8000 },
        output_tokens: 1500,
        output_tokens_details: { reasoning_tokens: 700 },
        total_tokens: 13500
      },
      output: [
        {
          type: "message",
          content: [
            {
              type: "output_text",
              text: JSON.stringify({
                summary:
                  "PR introduces an 8-character prefix match in verifyToken instead of full constant-time equality, allowing spoofed tokens.",
                prImpact: "high",
                findings: [
                  {
                    path: "edge/src/auth.ts",
                    line: 14,
                    severity: "P1",
                    category: "security",
                    title: "verifyToken only checks an 8-character prefix instead of full token",
                    impact: "Any token sharing the first 8 characters bypasses authentication.",
                    scenario: "Attacker supplies expected.slice(0, 8) + 'garbage' and passes verifyToken.",
                    fix: "Use constant-time comparison over the full SHA-256 digest of presented and expected.",
                    suggestion: "return timingSafeEqual(presented, expected);",
                    evidence: "edge/src/auth.ts:14 uses presented.startsWith(expected.slice(0, 8))"
                  },
                  {
                    path: "edge/migrations/0009_audit.sql",
                    line: 1,
                    severity: "P2",
                    category: "migration",
                    title: "Non-idempotent table creation",
                    impact: "Re-running migration could fail.",
                    scenario: "Applying SQL twice.",
                    fix: "Add IF NOT EXISTS.",
                    evidence: "edge/migrations/0009_audit.sql:1"
                  }
                ],
                resolved: []
              })
            }
          ]
        }
      ]
    });
  };

  return async (request: Request): Promise<Response> => {
    const url = new URL(request.url);
    const text = request.method === "GET" || request.method === "HEAD" ? "" : await request.text();
    let body: unknown;
    try {
      body = text ? JSON.parse(text) : undefined;
    } catch {
      body = text;
    }

    if (!url.pathname.startsWith("/__")) {
      calls.push({
        host: url.hostname,
        method: request.method,
        path: url.pathname + url.search,
        auth: request.headers.get("authorization"),
        ...(body === undefined ? {} : { body })
      });
    }

    if (url.hostname === "api.github.com") {
      return handleGitHub(request, url, body);
    }
    if (url.hostname === "auth.openai.com") {
      return handleOpenAiAuth(request, url, body);
    }
    if (url.hostname === "api.openai.com" || url.hostname === "chatgpt.com") {
      return handleLlm(request, url, body);
    }
    return json({ error: `unexpected host ${url.hostname}` }, 599);
  };
};
