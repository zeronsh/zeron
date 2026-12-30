import { describe, expect, it } from "vitest";
import { parseInline } from "../../../apps/admin-web/src/components/markdown-inline";
import {
  MAX_MARKDOWN_PARSE_CHARS,
  normalizeHtmlLineLinear,
  parseMarkdownDocument,
  stripHtmlCommentsLinear
} from "../../../apps/admin-web/src/components/markdown-blocks";

describe("admin-web MarkdownBody linear inline and block parsers", () => {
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

  it("handles pathological unmatched inline delimiters in bounded linear time (no quadratic blowup)", () => {
    const pathological = "[".repeat(25_000) + "`".repeat(5_000) + "*".repeat(5_000) + "~".repeat(5_000);
    const t0 = performance.now();
    const nodes = parseInline(pathological);
    const elapsedMs = performance.now() - t0;
    expect(nodes.length).toBeGreaterThan(0);
    expect(elapsedMs).toBeLessThan(250);
  });

  it("parses GitHub HTML constructs, details/summary, badges, comments, and fenced code accurately", () => {
    const md = [
      "<!-- hidden comment -->",
      "# Title ###",
      "",
      '<a href="https://ci.example.com"><picture><img alt="Build OK"></picture></a>',
      "",
      "<details><summary><strong>Logs</strong></summary>Inside body</details>",
      "",
      "```html",
      "<!-- keep comment inside code -->",
      "```"
    ].join("\n");

    const doc = parseMarkdownDocument(md);
    expect(doc.truncated).toBe(false);
    expect(doc.blocks).toEqual([
      { type: "heading", level: 1, text: "Title" },
      { type: "paragraph", text: "[Build OK](https://ci.example.com)" },
      { type: "details", summary: "Logs", body: "Inside body" },
      { type: "code", lang: "html", code: "<!-- keep comment inside code -->" }
    ]);
  });

  it("handles pathological malformed HTML comments, unclosed HTML tags, and oversized bodies in linear time", () => {
    const unclosedComments = "<!-- ".repeat(20_000);
    const t0 = performance.now();
    expect(stripHtmlCommentsLinear(unclosedComments)).toBe(unclosedComments);
    expect(performance.now() - t0).toBeLessThan(100);

    const malformedHtml =
      '<img alt="x" '.repeat(5_000) +
      '<a href="https://example.com">'.repeat(5_000) +
      "<picture ".repeat(5_000) +
      "<span ".repeat(5_000);
    const t1 = performance.now();
    const norm = normalizeHtmlLineLinear(malformedHtml);
    expect(norm.length).toBeGreaterThan(0);
    expect(performance.now() - t1).toBeLessThan(200);

    const headingBacktrack = "# " + " ".repeat(40_000) + "a" + " ".repeat(10_000) + "###";
    const t2 = performance.now();
    const headingDoc = parseMarkdownDocument(headingBacktrack);
    expect(headingDoc.blocks[0]).toEqual({ type: "heading", level: 1, text: "a" });
    expect(performance.now() - t2).toBeLessThan(150);

    const oversized = ("<!-- unclosed <img <a href='x'> line\n").repeat(8_000);
    expect(oversized.length).toBeGreaterThan(MAX_MARKDOWN_PARSE_CHARS);
    const t3 = performance.now();
    const bigDoc = parseMarkdownDocument(oversized);
    expect(bigDoc.truncated).toBe(true);
    expect(bigDoc.remainingText.length).toBeGreaterThan(0);
    expect(performance.now() - t3).toBeLessThan(250);
  });
});
