import { Show } from "solid-js";
import { isStagingOrLocalHost } from "../format";
import { ZeronMark } from "../icons";
import type { AuthMeResponse } from "../types";

interface AuthGateProps {
  auth: Extract<AuthMeResponse, { authenticated: false }>;
}

export function AuthGate(props: AuthGateProps) {
  const envLabel = isStagingOrLocalHost();

  return (
    <div class="auth-shell">
      <div class="auth-panel">
        <div class="auth-brand">
          <ZeronMark height={14} class="auth-brand-mark" />
          <span class="auth-brand-wordmark">Zeron</span>
          <Show
            when={envLabel}
            fallback={<span class="auth-brand-scope">Admin</span>}
          >
            {(label) => <span class="env-badge">{label()}</span>}
          </Show>
        </div>

        <Show when={props.auth.reason !== "upstream_unavailable"} fallback={
          <>
            <h1 class="auth-title">Couldn’t check your session</h1>
            <p class="auth-desc">The admin service is temporarily unavailable.</p>
            <button class="btn auth-cta" onClick={() => window.location.reload()}>Try again</button>
          </>
        }>
          <Show
            when={props.auth.reason === "forbidden"}
            fallback={
              <>
                <h1 class="auth-title">Sign in to Zeron Admin</h1>
                <p class="auth-desc">
                  Authenticate with your WorkOS account. Access is verified on Cloudflare against
                  the <span class="mono">ADMIN_ACCESS</span> allowlist.
                </p>
                <a class="btn btn-primary auth-cta" href="/auth/login">
                  Continue with WorkOS
                </a>
                <p class="auth-foot">
                  Isolated on <span class="mono">{window.location.host}</span>. Sessions expire after
                  12 hours and are checked live on every request.
                </p>
              </>
            }
          >
            <h1 class="auth-title">Access not granted</h1>
            <p class="auth-desc">
              This WorkOS account is signed in, but is not listed in Cloudflare{" "}
              <span class="mono">ADMIN_ACCESS</span> for this environment.
            </p>

            <div class="auth-meta">
              <Show when={props.auth.email}>
                {(email) => (
                  <div class="auth-meta-row">
                    <span class="auth-meta-key">Email</span>
                    <span class="auth-meta-val">{email()}</span>
                  </div>
                )}
              </Show>
              <Show when={props.auth.userId}>
                {(userId) => (
                  <div class="auth-meta-row">
                    <span class="auth-meta-key">WorkOS ID</span>
                    <span class="auth-meta-val">{userId()}</span>
                  </div>
                )}
              </Show>
            </div>

            <pre class="auth-cmd">{`npx wrangler secret put ADMIN_ACCESS`}</pre>

            <a class="btn auth-cta" href="/auth/logout">
              Sign out and switch account
            </a>
          </Show>
        </Show>
      </div>
    </div>
  );
}
