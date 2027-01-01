import { afterEach, describe, expect, it, vi } from "vitest";
import { fetchMe, fetchPageDetail, grantCloudCredits } from "../../../apps/admin-web/src/api";
import { navGroupsFor, resolveAdminPage } from "../../../apps/admin-web/src/nav";

afterEach(() => {
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

describe("Admin browser reads", () => {
  it("recovers from a transient page error and a dropped connection", async () => {
    vi.useFakeTimers();
    const fetch = vi.fn()
      .mockResolvedValueOnce(Response.json({ error: "internal_error" }, { status: 500 }))
      .mockRejectedValueOnce(new TypeError("Failed to fetch"))
      .mockResolvedValueOnce(Response.json({ page: { slug: "demo" } }));
    vi.stubGlobal("fetch", fetch);
    const page = fetchPageDetail("demo");
    await vi.runAllTimersAsync();
    expect(await page).toEqual({ page: { slug: "demo" } });
    expect(fetch).toHaveBeenCalledTimes(3);
  });

  it("does not send another request after navigating away", async () => {
    vi.useFakeTimers();
    const controller = new AbortController();
    const fetch = vi.fn(async () => new Response(null, { status: 503 }));
    vi.stubGlobal("fetch", fetch);
    const check = expect(fetchPageDetail("demo", controller.signal)).rejects.toMatchObject({ name: "AbortError" });
    await vi.advanceTimersByTimeAsync(100);
    controller.abort();
    await vi.runAllTimersAsync();
    await check;
    expect(fetch).toHaveBeenCalledTimes(1);
  });

  it("never retries a grant or treats a failed session check as a logout", async () => {
    vi.useFakeTimers();
    const fetch = vi.fn(async () => Response.json({ error: "internal_error" }, { status: 500 }));
    vi.stubGlobal("fetch", fetch);
    await expect(grantCloudCredits({
      userId: "user_one", email: "demo@example.net", orgId: "org_one", reason: "Test", credits: 10, requestId: "test-request"
    })).rejects.toMatchObject({ status: 500 });
    expect(fetch).toHaveBeenCalledTimes(1);
    const me = fetchMe();
    await vi.runAllTimersAsync();
    expect(await me).toMatchObject({ authenticated: false, reason: "upstream_unavailable" });
    expect(fetch).toHaveBeenCalledTimes(4);
  });

  it("does not retry forbidden or missing pages", async () => {
    const fetch = vi.fn()
      .mockResolvedValueOnce(Response.json({ error: "forbidden" }, { status: 403 }))
      .mockResolvedValueOnce(Response.json({ error: "not_found" }, { status: 404 }));
    vi.stubGlobal("fetch", fetch);
    await expect(fetchPageDetail("demo")).rejects.toMatchObject({ status: 403 });
    await expect(fetchPageDetail("demo")).rejects.toMatchObject({ status: 404 });
    expect(fetch).toHaveBeenCalledTimes(2);
  });

  it("only shows the credits page to superadmins", () => {
    const pages = (admin: boolean) => navGroupsFor(admin).flatMap(g => g.items.map(i => i.id));
    expect(resolveAdminPage("/credits")).toBe("credits");
    expect(pages(false)).not.toContain("credits");
    expect(pages(true)).toContain("credits");
  });
});
