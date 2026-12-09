import { createSignal, For, onSettled, Show } from "solid-js";
import { ApiError, deleteUserAccount, fetchDeletions, lookupUser } from "../api";
import { formatRelativeTime } from "../format";
import { MenuIcon, RefreshIcon, SearchIcon, TrashIcon } from "../icons";
import type { AccountDeletion, UserLookupResponse } from "../types";

interface UsersPageProps {
  onOpenMobileNav: () => void;
  onNotify: (kind: "default" | "success" | "error", title: string, description?: string) => void;
}

const errorText = (err: unknown): string =>
  err instanceof ApiError ? err.message || err.code : err instanceof Error ? err.message : String(err);

const statusTag = (d: AccountDeletion): string =>
  d.status === "done" ? "success" : d.status === "failed" ? "danger" : "warning";

const reportSummary = (r: Record<string, number> | null): string => {
  if (!r) return "";
  const parts = [
    `${r.chats ?? 0} chats`,
    `${r.devices ?? 0} devices`,
    `${r.orgs ?? 0} orgs`,
    `${r.blobs ?? 0} files`,
  ];
  if (r.chatsSkipped) parts.push(`${r.chatsSkipped} foreign chats skipped`);
  if (r.vaultPendingRevocations) parts.push(`${r.vaultPendingRevocations} GitHub revocations retrying`);
  if (r.cloudSessionsLeft) parts.push(`${r.cloudSessionsLeft} cloud machines still stopping`);
  return parts.join(" · ");
};

export function UsersPage(props: UsersPageProps) {
  const [query, setQuery] = createSignal("");
  const [found, setFound] = createSignal<UserLookupResponse | null>(null);
  const [searching, setSearching] = createSignal(false);
  const [searchError, setSearchError] = createSignal<string | null>(null);
  const [confirm, setConfirm] = createSignal("");
  const [deleting, setDeleting] = createSignal(false);
  const [deletions, setDeletions] = createSignal<AccountDeletion[]>([]);

  const loadDeletions = () =>
    fetchDeletions()
      .then((res) => setDeletions(res.deletions))
      .catch(() => undefined);

  onSettled(() => {
    void loadDeletions();
  });

  const search = async (e?: Event) => {
    e?.preventDefault();
    const q = query().trim();
    if (!q) return;
    setSearching(true);
    setSearchError(null);
    setFound(null);
    setConfirm("");
    try {
      setFound(await lookupUser(q));
    } catch (err) {
      setSearchError(err instanceof ApiError && err.status === 404 ? "No user matches that email or ID." : errorText(err));
    } finally {
      setSearching(false);
    }
  };

  const expected = () => {
    const u = found()?.user;
    return (u?.email ?? u?.id ?? "").trim().toLowerCase();
  };
  const confirmed = () => expected() !== "" && confirm().trim().toLowerCase() === expected();

  const remove = async () => {
    const f = found();
    if (!f || !confirmed()) return;
    setDeleting(true);
    try {
      const res = await deleteUserAccount(f.user.id, confirm());
      props.onNotify(
        "success",
        res.alreadyRunning ? "Deletion already in progress" : "Account deleted",
        res.alreadyRunning
          ? "Their data is still being purged."
          : "Sign-in is revoked. Their data is being purged in the background.",
      );
      setConfirm("");
      setFound(await lookupUser(f.user.id).catch(() => null));
      void loadDeletions();
    } catch (err) {
      props.onNotify("error", "Could not delete account", errorText(err));
    } finally {
      setDeleting(false);
    }
  };

  return (
    <div class="users-page">
      <header class="page-header">
        <div class="page-header-left">
          <button
            type="button"
            class="btn btn-icon btn-ghost mobile-nav-btn"
            aria-label="Open navigation"
            onClick={() => props.onOpenMobileNav()}
          >
            <MenuIcon size={15} />
          </button>
          <div class="page-breadcrumb">
            <h1 class="page-title">Users</h1>
            <span class="page-crumb-sep" aria-hidden="true">
              /
            </span>
            <span class="page-crumb-sub">Account deletion</span>
          </div>
        </div>
      </header>

      <div class="users-body">
        <form class="users-search" onSubmit={search}>
          <label class="inline-search users-search-field">
            <SearchIcon size={13} class="inline-search-icon" />
            <input
              class="inline-search-input"
              type="search"
              placeholder="Email or WorkOS user ID (user_…)"
              value={query()}
              onInput={(e) => setQuery(e.currentTarget.value)}
              autocomplete="off"
              spellcheck={false}
            />
          </label>
          <button type="submit" class="btn btn-sm" disabled={searching() || !query().trim()}>
            {searching() ? "Looking up…" : "Look up"}
          </button>
        </form>

        <Show when={searchError()}>
          <p class="users-error">{searchError()}</p>
        </Show>

        <Show when={found()}>
          {(f) => {
            const latest = () => f().deletions[0];
            const live = () => f().inWorkOs;
            return (
              <section class="users-card">
                <div class="users-card-head">
                  <div>
                    <div class="users-name">{f().user.name ?? f().user.email ?? "Unnamed user"}</div>
                    <div class="users-sub">
                      <Show when={f().user.email}>
                        <span>{f().user.email}</span>
                        <span class="page-crumb-sep">·</span>
                      </Show>
                      <code>{f().user.id}</code>
                    </div>
                  </div>
                  <Show
                    when={live()}
                    fallback={<span class="meta-tag danger">Not in WorkOS (already deleted)</span>}
                  >
                    <span class="meta-tag success">Active account</span>
                  </Show>
                </div>

                <dl class="users-facts">
                  <div>
                    <dt>Chats</dt>
                    <dd>{f().inventory.chats}</dd>
                  </div>
                  <div>
                    <dt>Devices</dt>
                    <dd>{f().inventory.devices}</dd>
                  </div>
                  <div>
                    <dt>Workspaces</dt>
                    <dd>{f().inventory.orgs}</dd>
                  </div>
                  <div>
                    <dt>Username</dt>
                    <dd>{f().usernames.length ? `@${f().usernames.join(", @")}` : "—"}</dd>
                  </div>
                </dl>

                <Show when={f().orgs.length > 0}>
                  <div class="users-orgs">
                    <For each={f().orgs}>
                      {(org) => (
                        <div class="users-org">
                          <span class="users-org-name">{org.name}</span>
                          <span class="meta-tag">{org.role ?? "member"}</span>
                          <Show when={org.soleMember}>
                            <span class="meta-tag danger">Only member: org will be deleted</span>
                          </Show>
                          <Show when={org.lastAdmin}>
                            <span class="meta-tag warning">Only admin: org will be left without one</span>
                          </Show>
                        </div>
                      )}
                    </For>
                  </div>
                </Show>

                <div class="users-danger">
                  <h2>Delete account and all data</h2>
                  <p>
                    This follows the privacy policy. Their sign-in is revoked at once. Then
                    we purge their profile, username, avatar and organization memberships;
                    their chats, projects, devices, attachments, error reports and backups;
                    their connected agent, GitHub and MCP credentials (GitHub tokens are
                    revoked); and their Cloud machines. Billing records are kept as tax law
                    requires. This can't be undone.
                  </p>
                  <Show when={latest()}>
                    {(d) => (
                      <p class="users-latest">
                        Last deletion run: <span class={`meta-tag ${statusTag(d())}`}>{d().status}</span>{" "}
                        {formatRelativeTime(d().requestedAt)} by {d().requestedBy}
                        <Show when={d().error}>: {d().error}</Show>
                      </p>
                    )}
                  </Show>
                  <label class="users-confirm-label">
                    Type <code>{f().user.email ?? f().user.id}</code> to confirm
                    <input
                      class="users-confirm"
                      value={confirm()}
                      onInput={(e) => setConfirm(e.currentTarget.value)}
                      autocomplete="off"
                      spellcheck={false}
                    />
                  </label>
                  <button
                    type="button"
                    class="btn btn-sm btn-danger"
                    disabled={!confirmed() || deleting()}
                    onClick={() => void remove()}
                  >
                    <TrashIcon size={13} />
                    {deleting() ? "Deleting…" : "Delete account permanently"}
                  </button>
                </div>
              </section>
            );
          }}
        </Show>

        <section class="users-log">
          <div class="users-log-head">
            <h2>Recent deletions</h2>
            <button type="button" class="btn btn-xs btn-ghost" onClick={() => void loadDeletions()}>
              <RefreshIcon size={12} /> Refresh
            </button>
          </div>
          <Show when={deletions().length > 0} fallback={<p class="users-empty">No account deletions yet.</p>}>
            <div class="users-log-rows">
              <For each={deletions()}>
                {(d) => (
                  <div class="users-log-row">
                    <span class={`meta-tag ${statusTag(d)}`}>{d.status}</span>
                    <code class="users-log-id">{d.userId}</code>
                    <span class="users-log-meta">
                      {d.source === "admin" ? `by ${d.requestedBy}` : d.source === "self" ? "by the user" : "via WorkOS"}{" "}
                      · {formatRelativeTime(d.requestedAt)}
                    </span>
                    <span class="users-log-report">{d.error ?? reportSummary(d.report)}</span>
                  </div>
                )}
              </For>
            </div>
          </Show>
        </section>
      </div>
    </div>
  );
}
