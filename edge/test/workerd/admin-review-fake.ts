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
  let nextCommentId = 9001;
  let nextReviewId = 7001;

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

  const handleGitHub = async (request: Request, url: URL, body: unknown): Promise<Response> => {
    const p = url.pathname;
    if (p === "/__state") {
      return json({ calls, issueComments, inlineComments });
    }
    if (p === "/__reset") {
      calls.length = 0;
      issueComments.length = 0;
      inlineComments.length = 0;
      return json({ ok: true });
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
      return json({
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
      return json(samplePr42);
    }

    if (request.method === "GET" && p === "/repos/zeronsh/zeron/pulls/41") {
      return json(samplePr41);
    }

    if (request.method === "GET" && p === "/repos/zeronsh/zeron/pulls/42/files") {
      return json(sampleFiles42);
    }

    if (request.method === "GET" && p.startsWith("/repos/zeronsh/zeron/contents")) {
      const filePath = decodeURIComponent(p.slice("/repos/zeronsh/zeron/contents".length).replace(/^\/+/, ""));
      if (filePath === "" || filePath === "edge/src") {
        return json([
          { name: "auth.ts", path: "edge/src/auth.ts", type: "file", size: 140 },
          { name: "admin-prs.ts", path: "edge/src/admin-prs.ts", type: "file", size: 42000 }
        ]);
      }
      if (filePath === "AGENTS.md") {
        return json({
          encoding: "base64",
          content: b64("Always use constant-time comparisons for tokens.\n")
        });
      }
      if (filePath === "edge/src/auth.ts") {
        return json({
          encoding: "base64",
          content: b64(
            "export const verifyToken = (presented: string, expected: string) => {\n  if (!presented) return false;\n  return presented.startsWith(expected.slice(0, 8));\n};\n"
          )
        });
      }
      return json({ message: "Not Found" }, 404);
    }

    if (request.method === "GET" && p === "/search/code") {
      return json({
        items: [
          {
            path: "edge/src/auth.ts",
            text_matches: [{ fragment: "export const verifyToken = (presented: string, expected: string)" }]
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
      return json({
        id,
        html_url: `https://github.com/zeronsh/zeron/pull/42#pullrequestreview-${id}`,
        state: b.event ?? "COMMENTED",
        body: b.body ?? "",
        user: { login }
      });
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
