import { render } from "@solidjs/web";
import { configureClientErrors } from "solid-js";
import "./styles/tokens.css";
import "./styles/app.css";
import { App } from "./App";
import { AppErrorBoundary } from "./components/RouteErrorBoundary";

configureClientErrors({
  onError: (error, context) => {
    console.error("[admin-web] Caught boundary error:", error, context);
  },
});

const root = document.getElementById("root");
if (root) {
  render(
    () => (
      <AppErrorBoundary>
        <App />
      </AppErrorBoundary>
    ),
    root,
  );
}
