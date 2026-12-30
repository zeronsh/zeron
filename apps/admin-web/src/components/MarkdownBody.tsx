import type { JSX } from "@solidjs/web";
import { createMemo, createSignal, Errored, For, Match, Show, Switch } from "solid-js";
import { ChevronRightIcon, CopyIcon } from "../icons";
import { parseInline, type InlineNode } from "./markdown-inline";
import { parseMarkdownDocument, type BlockNode } from "./markdown-blocks";

interface MarkdownBodyProps {
  text: string;
  class?: string;
  compact?: boolean;
  depth?: number;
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
  const doc = createMemo(() => parseMarkdownDocument(typeof props.text === "string" ? props.text : ""));
  const [showPlainTail, setShowPlainTail] = createSignal(false);
  const depth = () => props.depth ?? 0;

  return (
    <div
      class={{
        "md-body": true,
        "md-body-compact": Boolean(props.compact),
        [props.class ?? ""]: Boolean(props.class),
      }}
    >
      <For each={doc().blocks}>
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

            <Match when={block.type === "plain"}>
              <pre class="md-fallback-pre">{(block as Extract<BlockNode, { type: "plain" }>).text}</pre>
            </Match>
          </Switch>
        )}
      </For>
      <Show when={doc().truncated}>
        <div class="md-details" style={{ "margin-top": "8px" }}>
          <button
            type="button"
            class="md-details-trigger"
            aria-expanded={showPlainTail() ? "true" : "false"}
            onClick={() => setShowPlainTail((v) => !v)}
          >
            <ChevronRightIcon size={12} class={showPlainTail() ? "rot-90" : undefined} />
            <span>
              {showPlainTail()
                ? "Hide remaining plain text"
                : `Content truncated for responsiveness (${doc().remainingText.length.toLocaleString()} more chars) — show plain text`}
            </span>
          </button>
          <Show when={showPlainTail()}>
            <pre class="md-fallback-pre">{doc().remainingText}</pre>
          </Show>
        </div>
      </Show>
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

