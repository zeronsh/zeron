import { fileURLToPath } from "node:url"
import solid from "@solidjs/vite-plugin"
import { defineConfig } from "vite"

const board = "http://localhost:3001"

export default defineConfig({
  plugins: [solid()],
  resolve: {
    // zsp's TypeScript client, from the zsp the root odin.lock pins. Its worker and node come from build.sh, in public/zsp.
    alias: { zsp: fileURLToPath(new URL("../../../.opm/pkg/github.com/zeronsh/zeron-state-protocol/web/src/browser.ts", import.meta.url)) },
  },
  optimizeDeps: { exclude: ["@ui-sdk/core"] },
  server: { proxy: { "/space": board, "/admit": board, "/relay": board } },
  build: { target: "es2022" },
})
