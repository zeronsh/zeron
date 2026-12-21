import type { JSX } from "@solidjs/web";
import { Errored, Show } from "solid-js";
import { AlertCircleIcon, MenuIcon, RefreshIcon } from "../icons";

function formatErrorMessage(err: unknown): string {
  if (err instanceof Error) {
    return err.message || err.name || "Unexpected render error";
  }
  if (typeof err === "string" && err.trim()) {
    return err.trim();
  }
  try {
    return JSON.stringify(err) || "Unexpected render error";
  } catch {
    return String(err);
  }
}

interface RouteErrorBoundaryProps {
  /** Changing this key cleanly disposes any errored view and renders the new route. */
  routeKey: string;
  onGoHome: () => void;
  onOpenMobileNav: () => void;
  children: JSX.Element;
}

/**
 * Isolates view-level render crashes inside `<AppShell>` so Solid 2.0 never halts
 * the reactive scheduler. Switching routes via the sidebar, topbar, or back/forward
 * changes `routeKey`, immediately unmounting the crashed boundary and rendering the
 * destination route without requiring a full page refresh.
 */
export function RouteErrorBoundary(props: RouteErrorBoundaryProps) {
  return (
    <Show when={props.routeKey} keyed>
      {(_key) => (
        <Errored
          fallback={(err, reset) => (
            <div class="page-view route-error-view" role="alert">
              <header class="page-header">
                <div class="page-header-left">
                  <button
                    type="button"
                    class="btn btn-ghost btn-icon mobile-nav-btn"
                    aria-label="Open navigation"
                    onClick={() => props.onOpenMobileNav()}
                  >
                    <MenuIcon size={15} />
                  </button>
                  <div class="page-breadcrumb">
                    <h1 class="page-title">View Error</h1>
                  </div>
                </div>
              </header>

              <div class="empty-state-block">
                <div class="empty-state-icon route-error-icon">
                  <AlertCircleIcon size={20} />
                </div>
                <div class="empty-state-title">Something went wrong loading this view</div>
                <p class="empty-state-desc">
                  Navigation is still active — you can retry this page or switch to another section
                  in the sidebar without refreshing.
                </p>
                <div class="inline-alert inline-alert-danger route-error-detail mono">
                  {formatErrorMessage(err())}
                </div>
                <div class="row-gap">
                  <button type="button" class="btn btn-primary" onClick={() => reset()}>
                    <RefreshIcon size={13} />
                    <span>Retry view</span>
                  </button>
                  <button type="button" class="btn" onClick={() => props.onGoHome()}>
                    <span>Back to Pull Requests</span>
                  </button>
                </div>
              </div>
            </div>
          )}
        >
          {props.children}
        </Errored>
      )}
    </Show>
  );
}

/**
 * Top-level safety net wrapping `<App />` so even an unexpected shell error displays
 * a recoverable UI instead of triggering Solid 2.0's global reactivity halt.
 */
export function AppErrorBoundary(props: { children: JSX.Element }) {
  return (
    <Errored
      fallback={(err, reset) => (
        <div class="app-crash-fallback" role="alert">
          <div class="app-crash-card">
            <div class="empty-state-icon route-error-icon">
              <AlertCircleIcon size={20} />
            </div>
            <h1 class="empty-state-title">Zeron Admin hit an unexpected error</h1>
            <p class="empty-state-desc">
              You can retry or navigate straight back to the dashboard without losing your session.
            </p>
            <div class="inline-alert inline-alert-danger route-error-detail mono">
              {formatErrorMessage(err())}
            </div>
            <div class="row-gap">
              <button type="button" class="btn btn-primary" onClick={() => reset()}>
                <RefreshIcon size={13} />
                <span>Retry</span>
              </button>
              <a href="/prs" class="btn">
                Go to Pull Requests
              </a>
            </div>
          </div>
        </div>
      )}
    >
      {props.children}
    </Errored>
  );
}
