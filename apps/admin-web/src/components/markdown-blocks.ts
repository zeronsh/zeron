/**
 * Linear-time, render-budgeted GitHub Markdown block parser for the admin dashboard.
 *
 * All HTML comment stripping, inline HTML normalization, heading/HR parsing, and
 * block scanning run in strictly O(N) time with bounded memory and a hard character,
 * line, and block budget so malformed or huge GitHub bodies can never stall the UI.
 */

export const MAX_MARKDOWN_PARSE_CHARS = 60_000;
export const MAX_MARKDOWN_PARSE_LINES = 1_500;
export const MAX_MARKDOWN_BLOCKS = 400;

export type BlockNode =
  | { type: "heading"; level: number; text: string }
  | { type: "paragraph"; text: string }
  | { type: "code"; lang: string; code: string }
  | { type: "hr" }
  | { type: "blockquote"; lines: string[]; alert?: string }
  | { type: "list"; ordered: boolean; items: { text: string; checked?: boolean }[] }
  | { type: "table"; headers: string[]; rows: string[][] }
  | { type: "details"; summary: string; body: string }
  | { type: "plain"; text: string };

export interface ParsedMarkdownDocument {
  readonly blocks: BlockNode[];
  readonly truncated: boolean;
  readonly totalChars: number;
  readonly remainingText: string;
}

const VOID_DROP_TAGS = new Set(["sup", "sub", "span", "div", "p"]);
const PAIRED_INLINE_TAGS = new Set(["picture", "a", "code", "strong", "b", "em", "i"]);

export function decodeHtmlEntities(s: string): string {
  if (!s.includes("&")) return s;
  return s
    .replace(/&amp;/g, "&")
    .replace(/&lt;/g, "<")
    .replace(/&gt;/g, ">")
    .replace(/&quot;/g, '"')
    .replace(/&#39;/g, "'");
}

function isAsciiLetter(code: number): boolean {
  return (code >= 65 && code <= 90) || (code >= 97 && code <= 122);
}

function isWhitespaceCode(code: number): boolean {
  return code === 32 || code === 9 || code === 10 || code === 13 || code === 12;
}

/**
 * Linear O(N) HTML comment stripper. When an opening `<!--` has no matching `-->`
 * anywhere in the remainder of the string, stops immediately without rescanning.
 */
export function stripHtmlCommentsLinear(input: string): string {
  if (!input.includes("<!--")) return input;
  const out: string[] = [];
  let pos = 0;
  while (pos < input.length) {
    const open = input.indexOf("<!--", pos);
    if (open === -1) {
      out.push(input.slice(pos));
      break;
    }
    const close = input.indexOf("-->", open + 4);
    if (close === -1) {
      out.push(input.slice(pos));
      break;
    }
    if (open > pos) out.push(input.slice(pos, open));
    pos = close + 3;
  }
  return out.join("");
}

/**
 * Linear O(N) HTML tag stripper for short text fragments such as `<summary>` titles.
 */
export function stripHtmlTagsLinear(input: string): string {
  if (!input.includes("<")) return input;
  const out: string[] = [];
  let i = 0;
  let cachedGt = -2;
  let cachedNextLt = -2;
  while (i < input.length) {
    if (input.charCodeAt(i) !== 60) {
      const nextLt = input.indexOf("<", i);
      if (nextLt === -1) {
        out.push(input.slice(i));
        break;
      }
      out.push(input.slice(i, nextLt));
      i = nextLt;
      continue;
    }
    if (cachedGt !== -1 && cachedGt <= i) {
      cachedGt = input.indexOf(">", i + 1);
    }
    if (cachedGt === -1) {
      out.push(input.slice(i));
      break;
    }
    if (cachedNextLt !== -1 && cachedNextLt <= i) {
      cachedNextLt = input.indexOf("<", i + 1);
    }
    if (cachedNextLt !== -1 && cachedNextLt < cachedGt) {
      out.push(input.slice(i, cachedNextLt));
      i = cachedNextLt;
      continue;
    }
    // Skip `<...>` tag
    i = cachedGt + 1;
  }
  return out.join("");
}

/**
 * Extracts a quoted attribute value (e.g. `href="..."` or `alt='...'`) in O(tagLen).
 */
function extractAttrLinear(tagText: string, attrName: string): string | null {
  const lower = tagText.toLowerCase();
  const target = attrName.toLowerCase();
  let pos = 0;
  while (pos < lower.length) {
    const idx = lower.indexOf(target, pos);
    if (idx === -1) return null;
    // Must be preceded by whitespace (or '<' / quote boundary)
    if (idx > 0 && !isWhitespaceCode(lower.charCodeAt(idx - 1))) {
      pos = idx + target.length;
      continue;
    }
    let cur = idx + target.length;
    while (cur < lower.length && isWhitespaceCode(lower.charCodeAt(cur))) cur++;
    if (cur >= lower.length || lower.charCodeAt(cur) !== 61 /* '=' */) {
      pos = idx + target.length;
      continue;
    }
    cur++;
    while (cur < lower.length && isWhitespaceCode(lower.charCodeAt(cur))) cur++;
    if (cur >= lower.length) return null;
    const quote = tagText.charCodeAt(cur);
    if (quote !== 34 /* '"' */ && quote !== 39 /* "'" */) {
      pos = cur;
      continue;
    }
    const endQuote = tagText.indexOf(quote === 34 ? '"' : "'", cur + 1);
    if (endQuote === -1) return null;
    return tagText.slice(cur + 1, endQuote);
  }
  return null;
}

/**
 * Single-pass O(N) HTML-to-Markdown normalizer for a single non-fenced line.
 * Uses monotonic cursors for `>`, `<`, and each paired closing tag so malformed
 * unclosed tags fail fast in O(1) without rescanning suffixes.
 */
export function normalizeHtmlLineLinear(line: string, depth = 0): string {
  if (depth > 2 || !line.includes("<")) return line;
  const lower = line.toLowerCase();
  const out: string[] = [];
  let i = 0;
  let cachedGt = -2;
  let cachedNextLt = -2;
  const cachedClose = new Map<string, number>();
  const exhaustedClose = new Set<string>();

  const findClosingTag = (tagName: string, fromIdx: number): number => {
    if (exhaustedClose.has(tagName)) return -1;
    let closeIdx = cachedClose.get(tagName);
    if (closeIdx === undefined || closeIdx < fromIdx) {
      closeIdx = lower.indexOf(`</${tagName}>`, fromIdx);
      if (closeIdx === -1) {
        exhaustedClose.add(tagName);
      } else {
        cachedClose.set(tagName, closeIdx);
      }
    }
    return closeIdx;
  };

  while (i < line.length) {
    if (line.charCodeAt(i) !== 60 /* '<' */) {
      if (cachedNextLt !== -1 && cachedNextLt < i) {
        cachedNextLt = line.indexOf("<", i);
      }
      if (cachedNextLt === -1) {
        out.push(line.slice(i));
        break;
      }
      out.push(line.slice(i, cachedNextLt));
      i = cachedNextLt;
      continue;
    }

    if (cachedGt !== -1 && cachedGt <= i) {
      cachedGt = line.indexOf(">", i + 1);
    }
    if (cachedGt === -1) {
      out.push(line.slice(i));
      break;
    }

    if (cachedNextLt !== -1 && cachedNextLt <= i) {
      cachedNextLt = line.indexOf("<", i + 1);
    }
    if (cachedNextLt !== -1 && cachedNextLt < cachedGt) {
      out.push(line.slice(i, cachedNextLt));
      i = cachedNextLt;
      continue;
    }

    // Parse tag name cleanly within [i + 1, cachedGt)
    let cursor = i + 1;
    let isClosing = false;
    if (cursor < cachedGt && lower.charCodeAt(cursor) === 47 /* '/' */) {
      isClosing = true;
      cursor++;
    }
    const nameStart = cursor;
    while (cursor < cachedGt && isAsciiLetter(lower.charCodeAt(cursor))) {
      cursor++;
    }
    const tagName = lower.slice(nameStart, cursor);
    const afterNameCode = cursor < cachedGt ? lower.charCodeAt(cursor) : 62;
    const validBoundary =
      tagName.length > 0 &&
      (afterNameCode === 62 /* '>' */ || afterNameCode === 47 /* '/' */ || isWhitespaceCode(afterNameCode));

    if (!validBoundary) {
      out.push(line.slice(i, cachedGt + 1));
      i = cachedGt + 1;
      continue;
    }

    const tag = line.slice(i, cachedGt + 1);

    if (tagName === "details") {
      out.push(isClosing ? "\n</details>\n" : "<details>\n");
      i = cachedGt + 1;
      continue;
    }

    if (tagName === "summary") {
      if (isClosing) {
        out.push("</summary>\n");
        i = cachedGt + 1;
      } else {
        const closeIdx = findClosingTag("summary", cachedGt + 1);
        if (closeIdx !== -1) {
          const inner = line.slice(cachedGt + 1, closeIdx);
          out.push(`<summary>${stripHtmlTagsLinear(inner)}</summary>\n`);
          i = closeIdx + 10; // "</summary>".length
        } else {
          out.push("<summary>");
          i = cachedGt + 1;
        }
      }
      continue;
    }

    if (tagName === "br" && !isClosing) {
      out.push("  \n");
      i = cachedGt + 1;
      continue;
    }

    if (tagName === "img" && !isClosing) {
      const alt = extractAttrLinear(tag, "alt");
      if (alt) out.push(alt);
      i = cachedGt + 1;
      continue;
    }

    if (VOID_DROP_TAGS.has(tagName)) {
      i = cachedGt + 1;
      continue;
    }

    const isSelfClosing = cachedGt > i + 1 && line.charCodeAt(cachedGt - 1) === 47 /* '/' */;
    if (!isClosing && !isSelfClosing && PAIRED_INLINE_TAGS.has(tagName)) {
      const closeIdx = findClosingTag(tagName, cachedGt + 1);
      if (closeIdx !== -1) {
        const inner = line.slice(cachedGt + 1, closeIdx);
        const afterClose = closeIdx + tagName.length + 3;
        if (tagName === "picture") {
          // Drop standalone <picture>...</picture>
        } else if (tagName === "a") {
          const href = extractAttrLinear(tag, "href");
          if (href) {
            if (inner.toLowerCase().includes("<picture")) {
              const alt = extractAttrLinear(inner, "alt");
              if (alt) out.push(`[${alt}](${href})`);
            } else {
              const label = normalizeHtmlLineLinear(inner, depth + 1);
              out.push(`[${label}](${href})`);
            }
          } else {
            out.push(normalizeHtmlLineLinear(inner, depth + 1));
          }
        } else if (tagName === "code") {
          out.push(`\`${inner}\``);
        } else if (tagName === "strong" || tagName === "b") {
          out.push(`**${normalizeHtmlLineLinear(inner, depth + 1)}**`);
        } else if (tagName === "em" || tagName === "i") {
          out.push(`*${normalizeHtmlLineLinear(inner, depth + 1)}*`);
        }
        i = afterClose;
        continue;
      }
    }

    // Unknown or unclosed tag: keep literally and advance past '>'
    out.push(tag);
    i = cachedGt + 1;
  }

  return out.join("");
}

function parseFenceOpen(trimmed: string): { char: string; len: number; lang: string } | null {
  if (trimmed.length < 3) return null;
  const ch = trimmed[0];
  if (ch !== "`" && ch !== "~") return null;
  let len = 0;
  while (len < trimmed.length && trimmed[len] === ch) len++;
  if (len < 3) return null;
  const rest = trimmed.slice(len).trim();
  // Validate optional language identifier linearly without regex backtracking
  for (let k = 0; k < rest.length; k++) {
    const c = rest.charCodeAt(k);
    const ok =
      (c >= 65 && c <= 90) ||
      (c >= 97 && c <= 122) ||
      (c >= 48 && c <= 57) ||
      c === 95 || // _
      c === 43 || // +
      c === 45 || // -
      c === 46; // .
    if (!ok) return null;
  }
  return { char: ch, len, lang: rest };
}

function isFenceClose(trimmed: string, fenceChar: string, fenceLen: number): boolean {
  if (trimmed.length < fenceLen) return false;
  for (let k = 0; k < trimmed.length; k++) {
    if (trimmed[k] !== fenceChar) return false;
  }
  return true;
}

function isHorizontalRule(trimmed: string): boolean {
  if (trimmed.length < 3) return false;
  let marker = "";
  let count = 0;
  for (let k = 0; k < trimmed.length; k++) {
    const ch = trimmed[k]!;
    if (ch === " " || ch === "\t") continue;
    if (ch !== "-" && ch !== "*" && ch !== "_") return false;
    if (!marker) marker = ch;
    else if (ch !== marker) return false;
    count++;
  }
  return count >= 3;
}

function parseHeading(trimmed: string): { level: number; text: string } | null {
  if (!trimmed.startsWith("#")) return null;
  let level = 0;
  while (level < trimmed.length && level < 6 && trimmed[level] === "#") level++;
  if (level === 0 || level >= trimmed.length) return null;
  const sep = trimmed.charCodeAt(level);
  if (sep !== 32 && sep !== 9) return null;
  let start = level + 1;
  while (start < trimmed.length && (trimmed.charCodeAt(start) === 32 || trimmed.charCodeAt(start) === 9)) {
    start++;
  }
  let end = trimmed.length;
  while (end > start && (trimmed.charCodeAt(end - 1) === 32 || trimmed.charCodeAt(end - 1) === 9)) {
    end--;
  }
  while (end > start && trimmed[end - 1] === "#") {
    end--;
  }
  while (end > start && (trimmed.charCodeAt(end - 1) === 32 || trimmed.charCodeAt(end - 1) === 9)) {
    end--;
  }
  if (end <= start) return null;
  return { level, text: trimmed.slice(start, end) };
}

function splitTableRow(line: string): string[] {
  let trimmed = line.trim();
  if (trimmed.startsWith("|")) trimmed = trimmed.slice(1);
  if (trimmed.endsWith("|")) trimmed = trimmed.slice(0, -1);
  return trimmed.split("|").map((c) => c.trim());
}

function isTableSeparator(line: string): boolean {
  const trimmed = line.trim();
  if (!trimmed.includes("|") && !trimmed.includes("-")) return false;
  const cells = splitTableRow(trimmed);
  if (cells.length === 0) return false;
  for (const cell of cells) {
    if (cell.length < 3) return false;
    let s = 0;
    let e = cell.length;
    if (cell[s] === ":") s++;
    if (e > s && cell[e - 1] === ":") e--;
    if (e - s < 3) return false;
    for (let k = s; k < e; k++) {
      if (cell[k] !== "-") return false;
    }
  }
  return true;
}

function parseUnorderedListItem(line: string): string | null {
  let k = 0;
  while (k < line.length && (line[k] === " " || line[k] === "\t")) k++;
  if (k + 1 >= line.length) return null;
  const marker = line[k];
  if (marker !== "-" && marker !== "*" && marker !== "+") return null;
  const after = line[k + 1];
  if (after !== " " && after !== "\t") return null;
  k += 2;
  while (k < line.length && (line[k] === " " || line[k] === "\t")) k++;
  return line.slice(k);
}

function parseOrderedListItem(line: string): string | null {
  let k = 0;
  while (k < line.length && (line[k] === " " || line[k] === "\t")) k++;
  const digitStart = k;
  while (k < line.length && line.charCodeAt(k) >= 48 && line.charCodeAt(k) <= 57) k++;
  if (k === digitStart || k + 1 >= line.length) return null;
  if (line[k] !== "." && line[k] !== ")") return null;
  if (line[k + 1] !== " " && line[k + 1] !== "\t") return null;
  k += 2;
  while (k < line.length && (line[k] === " " || line[k] === "\t")) k++;
  return line.slice(k);
}

function isDetailsOpenTag(trimmed: string): boolean {
  const lower = trimmed.toLowerCase();
  return lower.startsWith("<details") && lower.endsWith(">") && !lower.includes("</details>");
}

function parseSummaryLine(trimmed: string): string | null {
  const lower = trimmed.toLowerCase();
  if (!lower.startsWith("<summary") || !lower.endsWith("</summary>")) return null;
  const gt = trimmed.indexOf(">");
  if (gt === -1 || gt >= trimmed.length - 10) return null;
  const inner = trimmed.slice(gt + 1, trimmed.length - 10);
  return decodeHtmlEntities(stripHtmlTagsLinear(inner).trim()) || "Details";
}

function preprocessMarkdownLinear(raw: string): string {
  const normalized = raw.includes("\r") ? raw.replace(/\r\n?/g, "\n") : raw;
  const lines = normalized.split("\n");
  const out: string[] = [];
  let nonFenceBuf: string[] = [];
  let inFence = false;
  let fenceChar = "";
  let fenceLen = 0;

  const flushNonFence = () => {
    if (nonFenceBuf.length === 0) return;
    const stripped = stripHtmlCommentsLinear(nonFenceBuf.join("\n"));
    for (const segLine of stripped.split("\n")) {
      out.push(normalizeHtmlLineLinear(segLine));
    }
    nonFenceBuf = [];
  };

  for (const line of lines) {
    const t = line.trim();
    if (!inFence) {
      const open = parseFenceOpen(t);
      if (open) {
        flushNonFence();
        inFence = true;
        fenceChar = open.char;
        fenceLen = open.len;
        out.push(line);
        continue;
      }
      nonFenceBuf.push(line);
    } else {
      out.push(line);
      if (isFenceClose(t, fenceChar, fenceLen)) {
        inFence = false;
      }
    }
  }
  flushNonFence();
  return out.join("\n");
}

function chooseSafeBudgetCut(raw: string, maxChars: number): number {
  let cut = Math.min(raw.length, maxChars);
  // Avoid splitting a UTF-16 surrogate pair
  if (cut > 0 && cut < raw.length) {
    const code = raw.charCodeAt(cut - 1);
    if (code >= 0xd800 && code <= 0xdbff) cut -= 1;
  }
  // Prefer cutting on a newline near the budget boundary for cleaner truncation
  const minSnap = Math.max(0, cut - 2_000);
  const lastNl = raw.lastIndexOf("\n", cut);
  if (lastNl > minSnap) return lastNl + 1;
  return cut;
}

export function parseMarkdownDocument(rawText: string): ParsedMarkdownDocument {
  const totalChars = rawText.length;
  if (!rawText) {
    return { blocks: [], truncated: false, totalChars: 0, remainingText: "" };
  }

  let input = rawText;
  let truncated = false;
  let remainingText = "";
  if (totalChars > MAX_MARKDOWN_PARSE_CHARS) {
    const cut = chooseSafeBudgetCut(rawText, MAX_MARKDOWN_PARSE_CHARS);
    input = rawText.slice(0, cut);
    remainingText = rawText.slice(cut);
    truncated = true;
  }

  const cleaned = preprocessMarkdownLinear(input).trim();
  if (!cleaned) {
    return { blocks: [], truncated, totalChars, remainingText };
  }

  const allLines = cleaned.split("\n");
  let lines = allLines;
  if (allLines.length > MAX_MARKDOWN_PARSE_LINES) {
    lines = allLines.slice(0, MAX_MARKDOWN_PARSE_LINES);
    const overflow = allLines.slice(MAX_MARKDOWN_PARSE_LINES).join("\n");
    remainingText = remainingText ? `${overflow}\n${remainingText}` : overflow;
    truncated = true;
  }

  const blocks: BlockNode[] = [];
  let i = 0;

  while (i < lines.length) {
    if (blocks.length >= MAX_MARKDOWN_BLOCKS) {
      const overflow = lines.slice(i).join("\n");
      remainingText = remainingText ? `${overflow}\n${remainingText}` : overflow;
      truncated = true;
      break;
    }

    const line = lines[i]!;
    const trimmed = line.trim();

    if (!trimmed) {
      i++;
      continue;
    }

    // Collapsible <details> block
    if (isDetailsOpenTag(trimmed)) {
      let summary = "Details";
      const bodyLines: string[] = [];
      i++;
      while (i < lines.length && lines[i]!.trim().toLowerCase() !== "</details>") {
        const cur = lines[i]!.trim();
        const parsedSummary = parseSummaryLine(cur);
        if (parsedSummary !== null) {
          summary = parsedSummary;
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
    const fenceOpen = parseFenceOpen(trimmed);
    if (fenceOpen) {
      const codeLines: string[] = [];
      i++;
      while (i < lines.length && !isFenceClose(lines[i]!.trim(), fenceOpen.char, fenceOpen.len)) {
        codeLines.push(lines[i]!);
        i++;
      }
      if (i < lines.length) i++;
      blocks.push({ type: "code", lang: fenceOpen.lang, code: codeLines.join("\n") });
      continue;
    }

    // Horizontal rule
    if (isHorizontalRule(trimmed)) {
      blocks.push({ type: "hr" });
      i++;
      continue;
    }

    // Heading (# .. ######)
    const heading = parseHeading(trimmed);
    if (heading) {
      blocks.push({ type: "heading", level: heading.level, text: heading.text });
      i++;
      continue;
    }

    // GFM Table
    if (line.includes("|") && i + 1 < lines.length && isTableSeparator(lines[i + 1]!)) {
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
        const qt = lines[i]!.trim();
        qLines.push(qt.startsWith("> ") ? qt.slice(2) : qt.slice(1));
        i++;
      }
      let alert: string | undefined;
      const firstLine = qLines[0]?.trim().toUpperCase() ?? "";
      if (
        firstLine === "[!NOTE]" ||
        firstLine === "[!TIP]" ||
        firstLine === "[!IMPORTANT]" ||
        firstLine === "[!WARNING]" ||
        firstLine === "[!CAUTION]"
      ) {
        alert = firstLine.slice(2, -1);
        qLines.shift();
      }
      blocks.push({ type: "blockquote", lines: qLines, alert });
      continue;
    }

    // Unordered or ordered list
    const ulText = parseUnorderedListItem(line);
    const olText = ulText === null ? parseOrderedListItem(line) : null;
    if (ulText !== null || olText !== null) {
      const ordered = olText !== null;
      const items: { text: string; checked?: boolean }[] = [];
      while (i < lines.length) {
        const cur = lines[i]!;
        const parsed = ordered ? parseOrderedListItem(cur) : parseUnorderedListItem(cur);
        if (parsed !== null) {
          let text = parsed;
          let checked: boolean | undefined;
          if (
            !ordered &&
            text.length >= 4 &&
            text[0] === "[" &&
            (text[1] === " " || text[1] === "x" || text[1] === "X") &&
            text[2] === "]" &&
            (text[3] === " " || text[3] === "\t")
          ) {
            checked = text[1]!.toLowerCase() === "x";
            text = text.slice(4).trimStart();
          }
          items.push({ text, ...(checked !== undefined ? { checked } : {}) });
          i++;
        } else if (cur.trim() && (cur.startsWith("  ") || cur.startsWith("\t")) && items.length > 0) {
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
        parseFenceOpen(nextTrim) !== null ||
        parseHeading(nextTrim) !== null ||
        nextTrim.startsWith(">") ||
        isHorizontalRule(nextTrim) ||
        parseUnorderedListItem(next) !== null ||
        parseOrderedListItem(next) !== null ||
        isDetailsOpenTag(nextTrim) ||
        (next.includes("|") && i + 1 < lines.length && isTableSeparator(lines[i + 1]!))
      ) {
        break;
      }
      pLines.push(nextTrim);
      i++;
    }
    blocks.push({ type: "paragraph", text: pLines.join(" ") });
  }

  return { blocks, truncated, totalChars, remainingText };
}
