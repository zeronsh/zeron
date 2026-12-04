import { describe, expect, it } from "vitest";
import { parseInline } from "../../../apps/admin-web/src/components/markdown-inline";

describe("admin-web MarkdownBody linear inline parser", () => {
  it("parses nested brackets, escaped delimiters, and safe links accurately", () => {
    const nested = parseInline("See [Open in [code]smith](https://example.com/a(b)) now");
    expect(nested).toEqual([
      { type: "text", value: "See " },
      {
        type: "link",
        href: "https://example.com/a(b)",
        children: [{ type: "text", value: "Open in [code]smith" }]
      },
      { type: "text", value: " now" }
    ]);

    const escaped = parseInline("Keep [literal \\] bracket](https://example.com/ok)");
    expect(escaped).toEqual([
      { type: "text", value: "Keep " },
      {
        type: "link",
        href: "https://example.com/ok",
        children: [{ type: "text", value: "literal \\] bracket" }]
      }
    ]);

    const unsafe = parseInline("[click](javascript:alert(1))");
    expect(unsafe).toEqual([{ type: "text", value: "[click](javascript:alert(1))" }]);
  });

  it("handles pathological unmatched delimiters in bounded linear time (no quadratic blowup)", () => {
    const pathological = "[".repeat(25_000) + "`".repeat(5_000) + "*".repeat(5_000) + "~".repeat(5_000);
    const t0 = performance.now();
    const nodes = parseInline(pathological);
    const elapsedMs = performance.now() - t0;
    expect(nodes.length).toBeGreaterThan(0);
    expect(elapsedMs).toBeLessThan(250);
  });
});
