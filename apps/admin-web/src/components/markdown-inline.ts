export type InlineNode =
  | { type: "text"; value: string }
  | { type: "code"; value: string }
  | { type: "strong"; children: InlineNode[] }
  | { type: "em"; children: InlineNode[] }
  | { type: "del"; children: InlineNode[] }
  | { type: "link"; children: InlineNode[]; href: string }
  | { type: "mention"; value: string };

export function sanitizeHref(raw: string): string | null {
  const trimmed = raw.trim();
  if (/^https?:\/\//i.test(trimmed) || /^mailto:/i.test(trimmed)) {
    return trimmed;
  }
  return null;
}

/**
 * Precompute matching delimiter positions in a single linear O(N) pass, respecting backslash escapes.
 * Prevents quadratic rescanning on untrusted Markdown containing many unmatched openers (e.g. `[[[[...`).
 */
export function buildDelimiterMatchMap(input: string, openChar: string, closeChar: string): Map<number, number> {
  const matches = new Map<number, number>();
  const stack: number[] = [];
  for (let i = 0; i < input.length; i++) {
    const ch = input[i];
    if (ch === "\\" && i + 1 < input.length) {
      i++;
      continue;
    }
    if (ch === openChar) {
      stack.push(i);
    } else if (ch === closeChar && stack.length > 0) {
      const openIdx = stack.pop()!;
      matches.set(openIdx, i);
    }
  }
  return matches;
}

export function parseInline(input: string, depth = 0, allowLinks = true): InlineNode[] {
  if (!input) return [];
  if (depth > 4) return [{ type: "text", value: input }];

  const bracketMatches = allowLinks ? buildDelimiterMatchMap(input, "[", "]") : null;
  const parenMatches = allowLinks ? buildDelimiterMatchMap(input, "(", ")") : null;
  const exhaustedMarkers = new Set<string>();
  const findNextMarker = (marker: string, fromIdx: number): number => {
    if (exhaustedMarkers.has(marker)) return -1;
    const idx = input.indexOf(marker, fromIdx);
    if (idx === -1) exhaustedMarkers.add(marker);
    return idx;
  };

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
      const end = findNextMarker("`", i + 1);
      if (end > i + 1) {
        nodes.push({ type: "code", value: input.slice(i + 1, end) });
        i = end + 1;
        continue;
      }
    }

    // Markdown link: [label](href) — supports nested brackets like [Open in [code]smith](url)
    if (allowLinks && input[i] === "[") {
      const closeBracket = bracketMatches?.get(i) ?? -1;
      if (closeBracket > i + 1 && input[closeBracket + 1] === "(") {
        const closeParen = parenMatches?.get(closeBracket + 1) ?? -1;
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
      const end = findNextMarker(marker, i + 2);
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
      const end = findNextMarker("~~", i + 2);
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
      const end = findNextMarker(marker, i + 1);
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
