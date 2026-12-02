import { render } from "@solidjs/web";
import "./styles/tokens.css";
import "./styles/app.css";
import { App } from "./App";

const root = document.getElementById("root");
if (root) {
  render(() => <App />, root);
}
