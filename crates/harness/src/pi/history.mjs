import { readFileSync, unlinkSync } from "node:fs";

const HISTORY_FILE = null;

export function createExtension(history) {
  let pending = history;
  return function (pi) {
    pi.on("session_start", () => {
      if (!pending) return;
      const { id, text } = pending;
      pending = null;
      pi.sendMessage(
        { customType: "zeron-history", content: text, display: false, details: { id } },
        { triggerTurn: false },
      );
    });
  };
}

function load(path) {
  const history = JSON.parse(readFileSync(path, "utf8"));
  unlinkSync(path);
  return history;
}

export default createExtension(HISTORY_FILE ? load(HISTORY_FILE) : null);
