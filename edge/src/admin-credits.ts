import { checkAdminCsrf, resolveAdminAuth, type AdminActor } from "./admin-auth";
import { cloudAccountName } from "./cloud/policy";
import type { Env } from "./env";
import { findUserByEmail, listOrgs } from "./workos";

export const canGrantCredits = (actor: AdminActor) =>
  actor.via === "workos" && (actor.superadmin || actor.canGrantCredits === true);

const failure = (status: number, error: string, message: string) => ({ ok: false as const, status, error, message });

/** Both transports resolve the recipient afresh, even after an interactive lookup. */
export async function adminCredits(env: Env, actor: AdminActor, action: "lookup" | "grant", input: unknown) {
  if (!canGrantCredits(actor)) return failure(403, "superadmin_required", "Only superadmins can grant Cloud credits.");
  if (!env.WORKOS_API_KEY || !env.CLOUD_ACCOUNTS) return failure(503, "unavailable", "Cloud credit management is unavailable.");
  if (!input || typeof input !== "object" || Array.isArray(input)) return failure(400, "bad_request", "Expected an object.");
  const { email: raw, orgId, userId, credits, reason, requestId } = input as Record<string, unknown>;
  const email = typeof raw === "string" ? raw.trim().toLowerCase() : "";
  if (email.length > 254 || !/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(email)) {
    return failure(400, "invalid_email", "Enter the recipient’s full email address.");
  }

  try {
    const user = await findUserByEmail(env.WORKOS_API_KEY, email);
    if (!user || user.email.trim().toLowerCase() !== email) return failure(404, "not_found", "No account matches this email.");
    if (userId !== undefined && userId !== user.id) return failure(409, "recipient_changed", "The recipient changed. Look up the email again.");
    const orgs = (await listOrgs(env.WORKOS_API_KEY, user.id)).map(m => ({ id: m.organizationId, name: m.name }));
    if (!orgs.length) return failure(409, "no_workspace", "This user has no active workspace.");
    const recipient = { email, userId: user.id, orgs };
    if (action === "lookup") return { ok: true as const, data: recipient };
    const org = orgId === undefined && orgs.length === 1 ? orgs[0] : orgs.find(o => o.id === orgId);
    if (!org) return failure(409, "workspace_required", "Select an active workspace by orgId. Use lookup_cloud_account to list workspaces.");
    if (typeof credits !== "number" || !Number.isInteger(credits) || credits < 1 || credits > 1_000_000) {
      return failure(400, "invalid_credits", "Enter a whole number from 1 to 1,000,000.");
    }
    if (typeof reason !== "string" || !reason.trim() || reason.trim().length > 120) {
      return failure(400, "invalid_reason", "Provide a reason of up to 120 characters.");
    }
    if (typeof requestId !== "string" || !/^[a-zA-Z0-9_-]{8,80}$/.test(requestId)) {
      return failure(400, "invalid_request_id", "Provide a unique requestId of 8–80 letters, digits, underscores or hyphens.");
    }
    const ns = env.CLOUD_ACCOUNTS;
    const stub = ns.get(ns.idFromName(cloudAccountName(org.id, user.id)));
    const result = await stub.grantAdminCredits({ requestId, credits, reason: reason.trim(), actorId: actor.userId });
    if (!result) return failure(409, "request_conflict", "This request ID already identifies a different grant.");
    return { ok: true as const, data: { email, userId: user.id, orgId: org.id, credits, requestId, ...result } };
  } catch (err) {
    console.error("admin credits", action, err instanceof Error ? err.name : "upstream error");
    return failure(502, "upstream", action === "grant"
      ? "Could not confirm the grant. Retry with the same request ID and workspace."
      : "Could not look up the account. Please retry.");
  }
}

export async function handleAdminCreditsApi(request: Request, env: Env, url: URL, nowMs: number) {
  const action = url.pathname === "/api/credits/lookup" ? "lookup" : url.pathname === "/api/credits/grant" ? "grant" : null;
  if (!action) return undefined;
  const reply = (body: unknown, status = 200) => Response.json(body, { status, headers: { "cache-control": "no-store" } });
  if (request.method !== "POST") return reply({ error: "method_not_allowed" }, 405);
  const auth = await resolveAdminAuth(request, env, url, nowMs);
  if (!auth.ok) return reply({ error: auth.reason }, auth.status);
  if (!checkAdminCsrf(request, url, auth.actor)) return reply({ error: "csrf_rejected" }, 403);
  if (!canGrantCredits(auth.actor)) return reply({ error: "superadmin_required" }, 403);
  const result = await adminCredits(env, auth.actor, action, await request.json().catch(() => null));
  return result.ok ? reply(result.data) : reply({ error: result.error, message: result.message }, result.status);
}
