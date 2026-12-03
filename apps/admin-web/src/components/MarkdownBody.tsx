import type { JSX } from "@solidjs/web";
import { createMemo, createSignal, Errored, For, Match, Show, Switch } from "solid-js";
import { ChevronRightIcon, CopyIcon } from "../icons";

interface MarkdownBodyProps {
  text: string;
  class?: string;
  compact?: boolean;
  depth?: number;
}

type InlineNode =
  | { type: "text"; value: string }
  | { type: "code"; value: string }
  | { type: "strong"; children: InlineNode[] }
  | { type: "em"; children: InlineNode[] }
  | { type: "del"; children: InlineNode[] }
  | { type: "link"; children: InlineNode[]; href: string }
  | { type: "mention"; value: string };

type BlockNode =
  | { type: "heading"; level: number; text: string }
  | { type: "paragraph"; text: string }
  | { type: "code"; lang: string; code: string }
  | { type: "hr" }
  | { type: "blockquote"; lines: string[]; alert?: string }
  | { type: "list"; ordered: boolean; items: { text: string; checked?: boolean }[] }
  | { type: "table"; headers: string[]; rows: string[][] }
  | { type: "details"; summary: string; body: string };

function sanitizeHref(raw: string): string | null {
  const trimmed = raw.trim();
  if (/^https?:\/\//i.test(trimmed) || /^mailto:/i.test(trimmed)) {
    return trimmed;
  }
  return null;
}

function decodeHtmlEntities(s: string): string {
  return s
    .replace(/&amp;/g, "&")
    .replace(/&lt;/g, "<")
    .replace(/&gt;/g, ">")
    .replace(/&quot;/g, '"')
    .replace(/&#39;/g, "'");
}

function findMatchingDelim(input: string, openIdx: number, openChar: string, closeChar: string): number {
  let depth = 0;
  for (let i = openIdx; i < input.length; i++) {
    const ch = input[i];
    if (ch === "\\" && i + 1 < input.length) {
      i++;
      continue;
    }
    if (ch === openChar) depth++;
    else if (ch === closeChar) {
      depth--;
      if (depth === 0) return i;
    }
  }
  return -1;
}

function parseInline(input: string, depth = 0, allowLinks = true): InlineNode[] {
  if (!input) return [];
  if (depth > 4) return [{ type: "text", value: input }];

  const nodes: InlineNode[] = [];
  let i = 0;

  const pushText = (val: string) => {
    if (!val) return;
    const prev = nodes[nodes.length - 1];
    if (prev && prev.type === "text") {
      prev.value += val;
    } else {
      nodes.push({ type: "text", value: val });
    }
  };

  while (i < input.length) {
    // Inline code: `...`
    if (input[i] === "`") {
      const end = input.indexOf("`", i + 1);
      if (end > i + 1) {
        nodes.push({ type: "code", value: input.slice(i + 1, end) });
        i = end + 1;
        continue;
      }
    }

    // Markdown link: [label](href) — supports nested brackets like [Open in [code]smith](url)
    if (allowLinks && input[i] === "[") {
      const closeBracket = findMatchingDelim(input, i, "[", "]");
      if (closeBracket > i + 1 && input[closeBracket + 1] === "(") {
        const closeParen = findMatchingDelim(input, closeBracket + 1, "(", ")");
        if (closeParen > closeBracket + 2) {
          const label = input.slice(i + 1, closeBracket);
          const rawHref = input.slice(closeBracket + 2, closeParen);
          const safe = sanitizeHref(rawHref);
          if (safe) {
            const parsedChildren = parseInline(label, depth + 1, false);
            nodes.push({
              type: "link",
              children: parsedChildren.length > 0 ? parsedChildren : [{ type: "text", value: label }],
              href: safe,
            });
            i = closeParen + 1;
            continue;
          }
        }
      }
    }

    // Bold: **...** or __...__
    if (
      (input[i] === "*" && input[i + 1] === "*") ||
      (input[i] === "_" && input[i + 1] === "_")
    ) {
      const marker = input.slice(i, i + 2);
      const end = input.indexOf(marker, i + 2);
      if (end > i + 2) {
        nodes.push({
          type: "strong",
          children: parseInline(input.slice(i + 2, end), depth + 1, allowLinks),
        });
        i = end + 2;
        continue;
      }
    }

    // Strikethrough: ~~...~~
    if (input[i] === "~" && input[i + 1] === "~") {
      const end = input.indexOf("~~", i + 2);
      if (end > i + 2) {
        nodes.push({
          type: "del",
          children: parseInline(input.slice(i + 2, end), depth + 1, allowLinks),
        });
        i = end + 2;
        continue;
      }
    }

    // Italic: *...* or _..._ (avoid snake_case inside words)
    if (input[i] === "*" || (input[i] === "_" && (i === 0 || !/[A-Za-z0-9]/.test(input[i - 1]!)))) {
      const marker = input[i]!;
      const end = input.indexOf(marker, i + 1);
      if (
        end > i + 1 &&
        input[i + 1] !== " " &&
        input[end - 1] !== " " &&
        (marker === "*" || end + 1 >= input.length || !/[A-Za-z0-9]/.test(input[end + 1]!))
      ) {
        nodes.push({
          type: "em",
          children: parseInline(input.slice(i + 1, end), depth + 1, allowLinks),
        });
        i = end + 1;
        continue;
      }
    }

    // Auto-link bare https:// URLs
    if (allowLinks && (input.startsWith("https://", i) || input.startsWith("http://", i))) {
      const rest = input.slice(i);
      const match = /^https?:\/\/[^\s<>()]+[^\s<>().,;:!?'"]/.exec(rest);
      if (match) {
        const href = sanitizeHref(match[0]);
        if (href) {
          nodes.push({
            type: "link",
            children: [{ type: "text", value: match[0] }],
            href,
          });
          i += match[0].length;
          continue;
        }
      }
    }

    // @mention
    if (input[i] === "@" && (i === 0 || /[\s([{-]/.test(input[i - 1]!))) {
      const match = /^@([A-Za-z0-9][A-Za-z0-9-]{0,38}(?:\[bot\])?)/.exec(input.slice(i));
      if (match) {
        nodes.push({ type: "mention", value: match[0] });
        i += match[0].length;
        continue;
      }
    }

    pushText(input[i]!);
    i++;
  }

  return nodes;
}

function renderInlineNodes(nodes: InlineNode[]): JSX.Element {
  return (
    <For each={nodes}>
      {(node) => (
        <Switch>
          <Match when={node.type === "text"}>
            {(node as Extract<InlineNode, { type: "text" }>).value}
          </Match>
          <Match when={node.type === "code"}>
            <code class="md-inline-code mono">
              {(node as Extract<InlineNode, { type: "code" }>).value}
            </code>
          </Match>
          <Match when={node.type === "strong"}>
            <strong>
              {renderInlineNodes((node as Extract<InlineNode, { type: "strong" }>).children)}
            </strong>
          </Match>
          <Match when={node.type === "em"}>
            <em>
              {renderInlineNodes((node as Extract<InlineNode, { type: "em" }>).children)}
            </em>
          </Match>
          <Match when={node.type === "del"}>
            <del>
              {renderInlineNodes((node as Extract<InlineNode, { type: "del" }>).children)}
            </del>
          </Match>
          <Match when={node.type === "link"}>
            {(() => {
              const link = node as Extract<InlineNode, { type: "link" }>;
              return (
                <a
                  href={link.href}
                  target="_blank"
                  rel="noopener noreferrer"
                  class="md-link"
                >
                  {renderInlineNodes(link.children)}
                </a>
              );
            })()}
          </Match>
          <Match when={node.type === "mention"}>
            <span class="md-mention">
              {(node as Extract<InlineNode, { type: "mention" }>).value}
            </span>
          </Match>
        </Switch>
      )}
    </For>
  );
}

function splitTableRow(line: string): string[] {
  const trimmed = line.trim().replace(/^\|/, "").replace(/\|$/, "");
  return trimmed.split("|").map((c) => c.trim());
}

function isTableSeparator(line: string): boolean {
  const trimmed = line.trim();
  if (!trimmed.includes("|") && !trimmed.includes("-")) return false;
  const cells = splitTableRow(trimmed);
  return cells.length > 0 && cells.every((c) => /^:?-{3,}:?$/.test(c));
}

function normalizeNonCodeHtml(raw: string): string {
  // Process line-by-line while preserving fenced code blocks untouched
  const lines = raw.replace(/\r\n/g, "\n").split("\n");
  const out: string[] = [];
  let inFence = false;
  let fenceChar = "";
  let fenceLen = 0;

  for (const line of lines) {
    const t = line.trim();
    const fenceMatch = /^(`{3,}|~{3,})/.exec(t);
    if (fenceMatch) {
      const f = fenceMatch[1]!;
      if (!inFence) {
        inFence = true;
        fenceChar = f[0]!;
        fenceLen = f.length;
      } else if (f[0] === fenceChar && f.length >= fenceLen && /^(`+|~+)$/.test(t)) {
        inFence = false;
      }
      out.push(line);
      continue;
    }
    if (inFence) {
      out.push(line);
      continue;
    }

    // Split <details><summary>...</summary> onto separate lines so block parser matches cleanly
    let s = line
      .replace(/<details\b[^>]*>\s*<summary\b[^>]*>/gi, "<details>\n<summary>")
      .replace(/<\/summary>\s*(?=[^\s])/gi, "</summary>\n")
      .replace(/<br\s*\/?>/gi, "  \n")
      // Convert <a href="..."><picture>...</picture></a> badge links to clean [alt](href) or drop empty ones
      .replace(
        /<a\b[^>]*href=["']([^"']+)["'][^>]*>\s*<picture\b[\s\S]*?alt=["']([^"']+)["'][\s\S]*?<\/picture>\s*<\/a>/gi,
        "[$2]($1)",
      )
      .replace(/<picture\b[\s\S]*?<\/picture>/gi, "")
      .replace(/<img\b[^>]*alt=["']([^"']+)["'][^>]*>/gi, "$1")
      .replace(/<img\b[^>]*>/gi, "")
      // Convert common inline HTML tags to markdown equivalents
      .replace(/<a\b[^>]*href=["']([^"']+)["'][^>]*>([\s\S]*?)<\/a>/gi, "[$2]($1)")
      .replace(/<code\b[^>]*>([\s\S]*?)<\/code>/gi, "`$1`")
      .replace(/<(?:strong|b)\b[^>]*>([\s\S]*?)<\/(?:strong|b)>/gi, "**$1**")
      .replace(/<(?:em|i)\b[^>]*>([\s\S]*?)<\/(?:em|i)>/gi, "*$1*")
      .replace(/<\/?(?:sup|sub|span|div|p)\b[^>]*>/gi, "");

    out.push(s);
  }
  return out.join("\n");
}

function parseBlocks(rawText: string): BlockNode[] {
  // Strip HTML comments (e.g. <!-- zeron-intent ... -->) and normalize GitHub HTML snippets
  const cleaned = normalizeNonCodeHtml(rawText.replace(/<!--[\s\S]*?-->/g, "")).trim();
  if (!cleaned) return [];

  const lines = cleaned.split("\n");
  const blocks: BlockNode[] = [];
  let i = 0;

  while (i < lines.length) {
    const line = lines[i]!;
    const trimmed = line.trim();

    if (!trimmed) {
      i++;
      continue;
    }

    // Collapsible <details> block
    if (/^<details\b[^>]*>$/i.test(trimmed)) {
      let summary = "Details";
      const bodyLines: string[] = [];
      i++;
      while (i < lines.length && !/^<\/details>$/i.test(lines[i]!.trim())) {
        const cur = lines[i]!.trim();
        const sumMatch = /^<summary\b[^>]*>([\s\S]*?)<\/summary>$/i.exec(cur);
        if (sumMatch) {
          summary = decodeHtmlEntities(sumMatch[1]!.replace(/<[^>]+>/g, "").trim()) || "Details";
        } else {
          bodyLines.push(lines[i]!);
        }
        i++;
      }
      if (i < lines.length) i++; // consume </details>
      blocks.push({ type: "details", summary, body: bodyLines.join("\n").trim() });
      continue;
    }

    // Fenced code block ```lang
    const fenceMatch = /^(`{3,}|~{3,})\s*([A-Za-z0-9_+-]*)\s*$/.exec(trimmed);
    if (fenceMatch) {
      const fence = fenceMatch[1]!;
      const lang = fenceMatch[2] ?? "";
      const codeLines: string[] = [];
      i++;
      while (i < lines.length && !lines[i]!.trim().startsWith(fence)) {
        codeLines.push(lines[i]!);
        i++;
      }
      if (i < lines.length) i++;
      blocks.push({ type: "code", lang, code: codeLines.join("\n") });
      continue;
    }

    // Horizontal rule
    if (/^(?:[-*_]\s*){3,}$/.test(trimmed)) {
      blocks.push({ type: "hr" });
      i++;
      continue;
    }

    // Heading (# .. ######)
    const headingMatch = /^(#{1,6})\s+(.+?)\s*#*$/.exec(trimmed);
    if (headingMatch) {
      blocks.push({
        type: "heading",
        level: headingMatch[1]!.length,
        text: headingMatch[2]!,
      });
      i++;
      continue;
    }

    // GFM Table
    if (
      line.includes("|") &&
      i + 1 < lines.length &&
      isTableSeparator(lines[i + 1]!)
    ) {
      const headers = splitTableRow(line);
      i += 2;
      const rows: string[][] = [];
      while (i < lines.length && lines[i]!.trim() && lines[i]!.includes("|")) {
        rows.push(splitTableRow(lines[i]!));
        i++;
      }
      blocks.push({ type: "table", headers, rows });
      continue;
    }

    // Blockquote / GitHub Callout
    if (trimmed.startsWith(">")) {
      const qLines: string[] = [];
      while (i < lines.length && lines[i]!.trim().startsWith(">")) {
        qLines.push(lines[i]!.trim().replace(/^>\s?/, ""));
        i++;
      }
      let alert: string | undefined;
      const alertMatch = /^\[!(NOTE|TIP|IMPORTANT|WARNING|CAUTION)\]$/i.exec(qLines[0]?.trim() ?? "");
      if (alertMatch) {
        alert = alertMatch[1]!.toUpperCase();
        qLines.shift();
      }
      blocks.push({ type: "blockquote", lines: qLines, alert });
      continue;
    }

    // Unordered or ordered list
    const ulMatch = /^\s*[-*+]\s+(.*)$/.exec(line);
    const olMatch = /^\s*\d+[.)]\s+(.*)$/.exec(line);
    if (ulMatch || olMatch) {
      const ordered = Boolean(olMatch);
      const items: { text: string; checked?: boolean }[] = [];
      const itemRe = ordered ? /^\s*\d+[.)]\s+(.*)$/ : /^\s*[-*+]\s+(.*)$/;
      while (i < lines.length) {
        const cur = lines[i]!;
        const m = itemRe.exec(cur);
        if (m) {
          let text = m[1]!;
          let checked: boolean | undefined;
          const task = /^\[( |x|X)\]\s+(.*)$/.exec(text);
          if (task && !ordered) {
            checked = task[1]!.toLowerCase() === "x";
            text = task[2]!;
          }
          items.push({ text, ...(checked !== undefined ? { checked } : {}) });
          i++;
        } else if (cur.trim() && /^\s{2,}/.test(cur) && items.length > 0) {
          items[items.length - 1]!.text += ` ${cur.trim()}`;
          i++;
        } else {
          break;
        }
      }
      blocks.push({ type: "list", ordered, items });
      continue;
    }

    // Paragraph (accumulate consecutive plain lines until blank line or another block start)
    const pLines: string[] = [trimmed];
    i++;
    while (i < lines.length) {
      const next = lines[i]!;
      const nextTrim = next.trim();
      if (
        !nextTrim ||
        /^(`{3,}|~{3,})/.test(nextTrim) ||
        /^#{1,6}\s+/.test(nextTrim) ||
        /^>/.test(nextTrim) ||
        /^(?:[-*_]\s*){3,}$/.test(nextTrim) ||
        /^\s*[-*+]\s+/.test(next) ||
        /^\s*\d+[.)]\s+/.test(next) ||
        /^<details\b/i.test(nextTrim) ||
        (next.includes("|") && i + 1 < lines.length && isTableSeparator(lines[i + 1]!))
      ) {
        break;
      }
      pLines.push(nextTrim);
      i++;
    }
    blocks.push({ type: "paragraph", text: pLines.join(" ") });
  }

  return blocks;
}

function CodeBlockView(props: { lang: string; code: string }) {
  const [copied, setCopied] = createSignal(false);
  const isSuggestion = () => props.lang.toLowerCase() === "suggestion";

  const copyCode = () => {
    if (typeof navigator !== "undefined" && navigator.clipboard) {
      void navigator.clipboard.writeText(props.code).then(() => {
        setCopied(true);
        setTimeout(() => setCopied(false), 1500);
      });
    }
  };

  return (
    <div class={{ "md-code-wrap": true, "md-code-suggestion": isSuggestion() }}>
      <div class="md-code-bar">
        <span class="md-code-lang mono">
          {isSuggestion() ? "Suggested change" : props.lang || "code"}
        </span>
        <button type="button" class="btn btn-ghost btn-xs" onClick={copyCode}>
          <CopyIcon size={11} />
          <span>{copied() ? "Copied" : "Copy"}</span>
        </button>
      </div>
      <pre class="md-code-pre mono">
        <code>{props.code}</code>
      </pre>
    </div>
  );
}

function DetailsBlockView(props: { summary: string; body: string; depth: number }) {
  const [open, setOpen] = createSignal(false);
  return (
    <div class="md-details">
      <button
        type="button"
        class="md-details-trigger"
        aria-expanded={open() ? "true" : "false"}
        onClick={() => setOpen((v) => !v)}
      >
        <ChevronRightIcon size={12} class={open() ? "rot-90" : undefined} />
        <span>{props.summary}</span>
      </button>
      <Show when={open()}>
        <div class="md-details-body">
          <Show
            when={props.depth < 6}
            fallback={<p class="md-p">{props.body}</p>}
          >
            <MarkdownBody text={props.body} compact depth={props.depth + 1} />
          </Show>
        </div>
      </Show>
    </div>
  );
}

function MarkdownBodyContent(props: MarkdownBodyProps) {
  const blocks = createMemo(() => parseBlocks(typeof props.text === "string" ? props.text : ""));
  const depth = () => props.depth ?? 0;

  return (
    <div
      class={{
        "md-body": true,
        "md-body-compact": Boolean(props.compact),
        [props.class ?? ""]: Boolean(props.class),
      }}
    >
      <For each={blocks()}>
        {(block) => (
          <Switch>
            <Match when={block.type === "heading"}>
              {(() => {
                const h = block as Extract<BlockNode, { type: "heading" }>;
                const cls = `md-h md-h${Math.min(6, Math.max(1, h.level))}`;
                return <div class={cls}>{renderInlineNodes(parseInline(h.text))}</div>;
              })()}
            </Match>

            <Match when={block.type === "paragraph"}>
              <p class="md-p">
                {renderInlineNodes(
                  parseInline((block as Extract<BlockNode, { type: "paragraph" }>).text),
                )}
              </p>
            </Match>

            <Match when={block.type === "code"}>
              {(() => {
                const c = block as Extract<BlockNode, { type: "code" }>;
                return <CodeBlockView lang={c.lang} code={c.code} />;
              })()}
            </Match>

            <Match when={block.type === "hr"}>
              <hr class="md-hr" />
            </Match>

            <Match when={block.type === "blockquote"}>
              {(() => {
                const q = block as Extract<BlockNode, { type: "blockquote" }>;
                const joined = q.lines.join("\n");
                return (
                  <blockquote
                    class={{
                      "md-quote": true,
                      [`md-quote-${q.alert?.toLowerCase() ?? "default"}`]: Boolean(q.alert),
                    }}
                  >
                    <Show when={q.alert}>
                      <div class="md-quote-label">{q.alert}</div>
                    </Show>
                    <Show
                      when={depth() < 6}
                      fallback={<p class="md-p">{joined}</p>}
                    >
                      <MarkdownBody text={joined} compact depth={depth() + 1} />
                    </Show>
                  </blockquote>
                );
              })()}
            </Match>

            <Match when={block.type === "list"}>
              {(() => {
                const l = block as Extract<BlockNode, { type: "list" }>;
                return (
                  <Show
                    when={l.ordered}
                    fallback={
                      <ul class="md-list md-ul">
                        <For each={l.items}>
                          {(item) => (
                            <li class={{ "md-task-item": item.checked !== undefined }}>
                              <Show when={item.checked !== undefined}>
                                <span
                                  class={{
                                    "md-task-box": true,
                                    checked: Boolean(item.checked),
                                  }}
                                  aria-hidden="true"
                                >
                                  {item.checked ? "✓" : ""}
                                </span>
                              </Show>
                              <span>{renderInlineNodes(parseInline(item.text))}</span>
                            </li>
                          )}
                        </For>
                      </ul>
                    }
                  >
                    <ol class="md-list md-ol">
                      <For each={l.items}>
                        {(item) => <li>{renderInlineNodes(parseInline(item.text))}</li>}
                      </For>
                    </ol>
                  </Show>
                );
              })()}
            </Match>

            <Match when={block.type === "table"}>
              {(() => {
                const t = block as Extract<BlockNode, { type: "table" }>;
                return (
                  <div class="md-table-wrap">
                    <table class="md-table">
                      <thead>
                        <tr>
                          <For each={t.headers}>
                            {(cell) => <th>{renderInlineNodes(parseInline(cell))}</th>}
                          </For>
                        </tr>
                      </thead>
                      <tbody>
                        <For each={t.rows}>
                          {(row) => (
                            <tr>
                              <For each={row}>
                                {(cell) => <td>{renderInlineNodes(parseInline(cell))}</td>}
                              </For>
                            </tr>
                          )}
                        </For>
                      </tbody>
                    </table>
                  </div>
                );
              })()}
            </Match>

            <Match when={block.type === "details"}>
              {(() => {
                const d = block as Extract<BlockNode, { type: "details" }>;
                return <DetailsBlockView summary={d.summary} body={d.body} depth={depth()} />;
              })()}
            </Match>
          </Switch>
        )}
      </For>
    </div>
  );
}

export function MarkdownBody(props: MarkdownBodyProps) {
  return (
    <Errored
      fallback={() => (
        <pre class="md-fallback-pre">{typeof props.text === "string" ? props.text : ""}</pre>
      )}
    >
      <MarkdownBodyContent
        text={props.text}
        class={props.class}
        compact={props.compact}
        depth={props.depth}
      />
    </Errored>
  );
}

