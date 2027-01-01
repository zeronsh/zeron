import { createSignal, For, Show } from "solid-js";
import { grantCloudCredits, lookupCloudAccount, type CreditGrant, type CreditRecipient } from "../api";
import { MenuIcon, SearchIcon } from "../icons";

export function CreditsPage(props: { onOpenMobileNav: () => void }) {
  const [email, setEmail] = createSignal("");
  const [recipient, setRecipient] = createSignal<CreditRecipient | null>(null);
  const [orgId, setOrgId] = createSignal("");
  const [amount, setAmount] = createSignal("");
  const [reason, setReason] = createSignal("");
  const [pending, setPending] = createSignal<CreditGrant | null>(null);
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal("");
  const [receipt, setReceipt] = createSignal("");

  function reset() {
    setRecipient(null);
    setAmount("");
    setReason("");
    setPending(null);
    setError("");
    setReceipt("");
  }

  async function lookup(e: Event) {
    e.preventDefault();
    if (busy()) return;
    reset();
    setBusy(true);
    try {
      const account = await lookupCloudAccount(email());
      setRecipient(account);
      setOrgId(account.orgs.length === 1 ? account.orgs[0]!.id : "");
    } catch (err) {
      setError(err instanceof Error ? err.message : "Account lookup failed.");
    } finally {
      setBusy(false);
    }
  }

  async function submit(e: Event) {
    e.preventDefault();
    const account = recipient();
    if (busy() || !account || !orgId() || !reason().trim() || receipt()) return;
    const grant = pending();
    setError("");
    if (!grant) {
      setPending({ email: account.email, userId: account.userId, orgId: orgId(), credits: Number(amount()),
        reason: reason().trim(), requestId: crypto.randomUUID() });
      return;
    }
    setBusy(true);
    try {
      const result = await grantCloudCredits(grant);
      setReceipt(`${result.replayed ? "Already added" : "Added"} ${grant.credits.toLocaleString()} credits to ${grant.email}. Balance is ${result.balance.toLocaleString()} credits.`);
    } catch (err) {
      // Keep the exact grant and ID for a safe retry after a lost response.
      setError(err instanceof Error ? err.message : "Could not confirm the grant. Retry this request.");
    } finally {
      setBusy(false);
    }
  }

  return (
    <div class="users-page">
      <header class="page-header">
        <div class="page-header-left">
          <button type="button" class="btn btn-icon btn-ghost mobile-nav-btn" aria-label="Open navigation" onClick={props.onOpenMobileNav}>
            <MenuIcon size={15} />
          </button>
          <h1 class="page-title">Cloud credits</h1>
        </div>
      </header>
      <div class="users-body credits-body">
        <form class="users-search" onSubmit={lookup}>
          <label class="inline-search users-search-field">
            <SearchIcon size={13} class="inline-search-icon" />
            <input class="inline-search-input" type="email" aria-label="Recipient email" placeholder="Recipient email"
              value={email()} required disabled={busy() || !!pending()} onInput={e => { reset(); setEmail(e.currentTarget.value); }} />
          </label>
          <button class="btn btn-sm" type="submit" disabled={busy() || !!pending() || !email().trim()}>Look up</button>
        </form>
        <Show when={recipient()}>
          {account => (
            <form class="users-card" onSubmit={submit}>
              <div>
                <div class="users-name">{account().email}</div>
                <div class="users-sub">{account().userId}</div>
              </div>
              <label class="users-confirm-label">Workspace
                <select class="users-confirm" required disabled={!!pending()} onChange={e => setOrgId(e.currentTarget.value)}>
                  <option value="" selected={!orgId()}>Select a workspace</option>
                  <For each={account().orgs}>{org => (
                    <option value={org.id} selected={org.id === orgId()}>{org.name === org.id ? org.id : org.name + " · " + org.id}</option>
                  )}</For>
                </select>
              </label>
              <label class="users-confirm-label">Credits to add
                <input class="users-confirm" type="number" required min="1" max="1000000" step="1" disabled={!!pending()}
                  value={amount()} onInput={e => setAmount(e.currentTarget.value)} />
              </label>
              <label class="users-confirm-label">Reason
                <input class="users-confirm" required maxlength={120} disabled={!!pending()}
                  value={reason()} onInput={e => setReason(e.currentTarget.value)} />
              </label>
              <Show when={pending()}>{grant => <div class="users-sub">Request {grant().requestId}</div>}</Show>
              <Show when={!receipt()} fallback={
                <>
                  <div role="status">{receipt()}</div>
                  <button class="btn btn-sm" type="button" onClick={reset}>New grant</button>
                </>
              }>
                <div class="users-sub">These credits never expire. The monthly plan stays unchanged.</div>
                <div class="users-search">
                  <button type="submit" class="btn btn-primary" disabled={busy() || !orgId() || !amount() || !reason().trim()}>
                    {busy() ? "Adding…" : pending() ? (error() ? "Retry same grant" : "Confirm +" + Number(amount()).toLocaleString() + " credits") : "Review grant"}
                  </button>
                  <Show when={pending()}>
                    <button class="btn btn-sm" type="button" disabled={busy()} onClick={() => { setPending(null); setError(""); }}>Edit</button>
                  </Show>
                </div>
              </Show>
            </form>
          )}
        </Show>
        <Show when={error()}><p role="alert" class="users-error">{error()}</p></Show>
      </div>
    </div>
  );
}
