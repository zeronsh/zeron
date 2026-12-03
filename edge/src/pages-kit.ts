/**
 * Zeron Pages Kit v1 — standardized editorial stylesheet, lightweight
 * interactive enhancer (precision tick-nav, light/dark toggle, copyable agent
 * context), starter HTML template, and authoring guide.
 *
 * Served directly on `pages.zeron.sh/kit/v1/*` (and mirrored on
 * `admin.zeron.sh/pages-kit/v1/*`) so every page published via MCP or admin
 * inherits crisp, cohesive typography and zero-specificity layout primitives
 * without repeating hundreds of lines of CSS.
 */

export const PAGES_KIT_VERSION = "v1";

export const ZERON_PAGE_CSS = `/* Zeron Pages Kit v1 — Editorial Design System */
:root {
  --bg: #09090b;
  --surface: #111114;
  --surface-2: #17171c;
  --surface-3: #1f1f26;
  --border: rgba(255, 255, 255, 0.085);
  --border-strong: rgba(255, 255, 255, 0.16);
  --ink: #f4f4f6;
  --ink-2: rgba(244, 244, 246, 0.72);
  --ink-3: rgba(244, 244, 246, 0.46);
  --ink-4: rgba(244, 244, 246, 0.30);
  --accent: #a88ed4;
  --accent-soft: rgba(168, 142, 212, 0.12);
  --accent-border: rgba(168, 142, 212, 0.32);
  --ok: #34d399;
  --ok-soft: rgba(52, 211, 153, 0.12);
  --ok-border: rgba(52, 211, 153, 0.28);
  --warn: #f59e0b;
  --warn-soft: rgba(245, 158, 11, 0.12);
  --warn-border: rgba(245, 158, 11, 0.28);
  --bad: #f87171;
  --bad-soft: rgba(248, 113, 113, 0.12);
  --bad-border: rgba(248, 113, 113, 0.28);
  --font-sans: "Inter", -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif;
  --font-mono: "JetBrains Mono", "SFMono-Regular", ui-monospace, Menlo, Consolas, monospace;
  --measure: 760px;
  --wide: 1040px;
  --radius-sm: 6px;
  --radius-md: 10px;
  --radius-lg: 14px;
  color-scheme: dark;
}

:root[data-theme="light"] {
  --bg: #fafaf9;
  --surface: #ffffff;
  --surface-2: #f4f4f5;
  --surface-3: #e9e9ec;
  --border: rgba(17, 17, 20, 0.09);
  --border-strong: rgba(17, 17, 20, 0.18);
  --ink: #111114;
  --ink-2: rgba(17, 17, 20, 0.70);
  --ink-3: rgba(17, 17, 20, 0.48);
  --ink-4: rgba(17, 17, 20, 0.32);
  --accent: #6d4fa3;
  --accent-soft: rgba(109, 79, 163, 0.09);
  --accent-border: rgba(109, 79, 163, 0.26);
  --ok: #059669;
  --ok-soft: rgba(5, 150, 105, 0.10);
  --ok-border: rgba(5, 150, 105, 0.26);
  --warn: #b45309;
  --warn-soft: rgba(180, 83, 9, 0.10);
  --warn-border: rgba(180, 83, 9, 0.24);
  --bad: #dc2626;
  --bad-soft: rgba(220, 38, 38, 0.09);
  --bad-border: rgba(220, 38, 38, 0.24);
  color-scheme: light;
}

/* Zero-specificity reset so page-level overrides never fight the kit */
:where(*, *::before, *::after) {
  box-sizing: border-box;
}

:where(html) {
  scroll-behavior: smooth;
  -webkit-text-size-adjust: 100%;
}

:where(body) {
  margin: 0;
  background: var(--bg);
  color: var(--ink);
  font-family: var(--font-sans);
  font-size: 15px;
  line-height: 1.65;
  letter-spacing: -0.008em;
  font-feature-settings: "cv02", "cv03", "cv04", "cv11", "calt" 0;
  -webkit-font-smoothing: antialiased;
  -moz-osx-font-smoothing: grayscale;
}

:where(img, svg, video, canvas) {
  max-width: 100%;
  height: auto;
}

:where(a) {
  color: var(--accent);
  text-decoration: none;
  text-underline-offset: 3px;
}

:where(a:hover) {
  text-decoration: underline;
}

:where(code, pre, kbd, samp) {
  font-family: var(--font-mono);
}

:where(code) {
  font-size: 0.875em;
  padding: 1px 5px;
  border-radius: 4px;
  background: var(--surface-2);
  border: 1px solid var(--border);
}

:where(pre) {
  margin: 18px 0;
  padding: 14px 16px;
  border-radius: var(--radius-md);
  background: var(--surface);
  border: 1px solid var(--border);
  overflow-x: auto;
  font-size: 12.5px;
  line-height: 1.55;
}

:where(pre code) {
  padding: 0;
  border: 0;
  background: transparent;
  font-size: inherit;
}

:where(hr) {
  border: 0;
  border-top: 1px solid var(--border);
  margin: 36px 0;
}

/* Tabular numerals strictly scoped to numbers, tables, metrics, dates */
.tabular,
table,
.stat-value,
.delta,
.meta-value,
.bar-value {
  font-variant-numeric: tabular-nums;
}

/* Page layout with optional precision left tick-nav */
.page {
  max-width: var(--wide);
  margin: 0 auto;
  padding: 40px 24px 88px;
}

.layout {
  position: relative;
  max-width: var(--wide);
  margin: 0 auto;
  padding: 40px 24px 88px;
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 32px;
}

.article {
  min-width: 0;
  max-width: var(--measure);
  width: 100%;
  margin: 0 auto;
}

.article-wide {
  max-width: var(--wide);
}

/* Floating precision left tick navigation (desktop) */
.tick-nav {
  display: none;
}

@media (min-width: 1120px) {
  .layout.has-ticks {
    grid-template-columns: 164px minmax(0, var(--measure)) 1fr;
    align-items: start;
    gap: 28px;
  }
  .layout.has-ticks .article {
    margin: 0;
  }
  .tick-nav {
    display: flex;
    flex-direction: column;
    gap: 6px;
    position: sticky;
    top: 32px;
    padding-top: 8px;
  }
}

.tick-item {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 4px 0;
  color: var(--ink-3);
  font-size: 12px;
  line-height: 1.3;
  text-decoration: none;
  transition: color 140ms ease;
}

.tick-item:hover {
  color: var(--ink);
  text-decoration: none;
}

.tick-line {
  width: 10px;
  height: 1.5px;
  background: var(--border-strong);
  border-radius: 2px;
  flex-shrink: 0;
  transition: width 160ms ease, background-color 160ms ease;
}

.tick-item.active {
  color: var(--ink);
  font-weight: 500;
}

.tick-item.active .tick-line {
  width: 22px;
  background: var(--accent);
}

.tick-label {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

/* Optional utility bar (theme toggle is controlled by the viewer header when embedded) */
.page-controls {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  margin-bottom: 24px;
}

:root[data-host-theme="1"] .page-controls,
:root[data-host-theme="1"] [data-theme-toggle] {
  display: none !important;
}

.theme-toggle {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  height: 28px;
  padding: 0 10px;
  border-radius: 999px;
  border: 1px solid var(--border);
  background: var(--surface);
  color: var(--ink-2);
  font-family: var(--font-sans);
  font-size: 12px;
  font-weight: 500;
  cursor: pointer;
  transition: border-color 120ms ease, color 120ms ease, background-color 120ms ease;
}

.theme-toggle:hover {
  border-color: var(--border-strong);
  color: var(--ink);
}

/* Editorial typography — 7 clear roles */
.eyebrow {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  font-family: var(--font-mono);
  font-size: 11px;
  font-weight: 500;
  letter-spacing: 0.06em;
  text-transform: uppercase;
  color: var(--ink-3);
  margin: 0 0 12px;
}

.hero {
  position: relative;
  padding: 8px 0 28px;
  margin-bottom: 28px;
  border-bottom: 1px solid var(--border);
}

:where(h1) {
  margin: 0 0 12px;
  font-size: clamp(26px, 4vw, 34px);
  font-weight: 600;
  line-height: 1.16;
  letter-spacing: -0.03em;
  color: var(--ink);
}

.lede {
  margin: 0;
  font-size: 16.5px;
  line-height: 1.55;
  color: var(--ink-2);
  max-width: 64ch;
}

:where(section) {
  margin: 40px 0;
  scroll-margin-top: 28px;
}

:where(h2) {
  margin: 0 0 14px;
  font-size: 19px;
  font-weight: 590;
  line-height: 1.28;
  letter-spacing: -0.02em;
  color: var(--ink);
}

:where(h3) {
  margin: 24px 0 8px;
  font-size: 15px;
  font-weight: 580;
  line-height: 1.35;
  letter-spacing: -0.01em;
  color: var(--ink);
}

:where(p) {
  margin: 0 0 14px;
  color: var(--ink-2);
}

:where(p:last-child) {
  margin-bottom: 0;
}

:where(strong) {
  color: var(--ink);
  font-weight: 580;
}

:where(ul, ol) {
  margin: 0 0 16px;
  padding-left: 20px;
  color: var(--ink-2);
}

:where(li) {
  margin: 6px 0;
}

.caption {
  margin-top: 10px;
  font-size: 12.5px;
  line-height: 1.5;
  color: var(--ink-3);
}

/* Verdict / key takeaway callout */
.verdict {
  margin: 22px 0;
  padding: 16px 18px;
  border-radius: var(--radius-md);
  border: 1px solid var(--border);
  border-left: 3px solid var(--accent);
  background: var(--surface);
}

.verdict.ok {
  border-left-color: var(--ok);
}

.verdict.warn {
  border-left-color: var(--warn);
}

.verdict.bad {
  border-left-color: var(--bad);
}

.verdict-label {
  font-family: var(--font-mono);
  font-size: 11px;
  font-weight: 500;
  text-transform: uppercase;
  letter-spacing: 0.06em;
  color: var(--ink-3);
  margin-bottom: 6px;
}

.verdict p {
  color: var(--ink);
  font-size: 14.5px;
}

/* Metadata strip */
.meta {
  display: flex;
  flex-wrap: wrap;
  gap: 8px 20px;
  margin-top: 18px;
  font-size: 12.5px;
  color: var(--ink-3);
}

.meta-item {
  display: inline-flex;
  align-items: baseline;
  gap: 6px;
}

.meta-key {
  color: var(--ink-4);
}

.meta-value {
  color: var(--ink-2);
  font-family: var(--font-mono);
  font-size: 12px;
}

/* Open typographic stats row */
.stats {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(150px, 1fr));
  gap: 12px;
  margin: 22px 0;
}

.stat {
  padding: 14px 16px;
  border-radius: var(--radius-md);
  border: 1px solid var(--border);
  background: var(--surface);
}

.stat-label {
  font-size: 12px;
  color: var(--ink-3);
  margin-bottom: 6px;
}

.stat-value {
  font-size: 24px;
  font-weight: 600;
  line-height: 1.1;
  letter-spacing: -0.03em;
  color: var(--ink);
}

.stat-note {
  margin-top: 6px;
  font-size: 12px;
  color: var(--ink-3);
}

/* Delta badges */
.delta {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  padding: 1px 6px;
  border-radius: 999px;
  font-family: var(--font-mono);
  font-size: 11.5px;
  font-weight: 500;
  border: 1px solid var(--border);
  background: var(--surface-2);
  color: var(--ink-2);
}

.delta.up,
.delta.ok {
  color: var(--ok);
  background: var(--ok-soft);
  border-color: var(--ok-border);
}

.delta.down,
.delta.bad {
  color: var(--bad);
  background: var(--bad-soft);
  border-color: var(--bad-border);
}

.delta.warn {
  color: var(--warn);
  background: var(--warn-soft);
  border-color: var(--warn-border);
}

/* Single-container figure stage (for diagrams, charts, screenshots) */
.figure-out {
  margin: 24px 0;
  padding: 18px;
  border-radius: var(--radius-lg);
  border: 1px solid var(--border);
  background: var(--surface);
}

.figure-out img {
  display: block;
  border-radius: var(--radius-sm);
}

/* Two-column comparison */
.compare {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(260px, 1fr));
  gap: 14px;
  margin: 22px 0;
}

.compare-card {
  padding: 16px 18px;
  border-radius: var(--radius-md);
  border: 1px solid var(--border);
  background: var(--surface);
}

.compare-card h3 {
  margin-top: 0;
}

/* Tables */
.table-wrap {
  margin: 20px 0;
  border: 1px solid var(--border);
  border-radius: var(--radius-md);
  background: var(--surface);
  overflow-x: auto;
}

:where(table) {
  width: 100%;
  border-collapse: collapse;
  font-size: 13.5px;
}

:where(th) {
  text-align: left;
  padding: 10px 14px;
  font-size: 11.5px;
  font-weight: 560;
  text-transform: uppercase;
  letter-spacing: 0.04em;
  color: var(--ink-3);
  border-bottom: 1px solid var(--border);
  background: var(--surface-2);
  white-space: nowrap;
}

:where(td) {
  padding: 10px 14px;
  color: var(--ink-2);
  border-bottom: 1px solid var(--border);
  vertical-align: top;
}

:where(tr:last-child td) {
  border-bottom: 0;
}

:where(td.num, th.num) {
  text-align: right;
  font-family: var(--font-mono);
}

/* Horizontal bars */
.bars {
  display: flex;
  flex-direction: column;
  gap: 10px;
  margin: 20px 0;
}

.bar-row {
  display: grid;
  grid-template-columns: minmax(110px, 180px) minmax(0, 1fr) auto;
  align-items: center;
  gap: 12px;
  font-size: 13px;
}

.bar-label {
  color: var(--ink-2);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.bar-track {
  height: 8px;
  border-radius: 999px;
  background: var(--surface-2);
  overflow: hidden;
}

.bar-fill {
  height: 100%;
  border-radius: 999px;
  background: var(--accent);
  transition: width 320ms cubic-bezier(0.22, 1, 0.36, 1);
}

.bar-value {
  font-family: var(--font-mono);
  font-size: 12px;
  color: var(--ink-3);
}

/* Flow / pipeline steps */
.flow {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(160px, 1fr));
  gap: 10px;
  margin: 20px 0;
}

.flow-step {
  padding: 14px;
  border-radius: var(--radius-md);
  border: 1px solid var(--border);
  background: var(--surface);
}

.flow-num {
  font-family: var(--font-mono);
  font-size: 11px;
  color: var(--accent);
  margin-bottom: 6px;
}

.flow-title {
  font-size: 13.5px;
  font-weight: 560;
  color: var(--ink);
  margin-bottom: 4px;
}

.flow-desc {
  font-size: 12.5px;
  color: var(--ink-3);
  line-height: 1.45;
}

/* Diff block */
.diff {
  margin: 18px 0;
  border-radius: var(--radius-md);
  border: 1px solid var(--border);
  background: var(--surface);
  font-family: var(--font-mono);
  font-size: 12.5px;
  line-height: 1.55;
  overflow-x: auto;
}

.diff-line {
  padding: 2px 14px;
  white-space: pre;
}

.diff-line.add {
  background: var(--ok-soft);
  color: var(--ok);
}

.diff-line.del {
  background: var(--bad-soft);
  color: var(--bad);
}

/* Checklists */
.checks {
  list-style: none;
  padding: 0;
  margin: 18px 0;
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.checks li {
  margin: 0;
  padding: 10px 14px;
  border-radius: var(--radius-sm);
  border: 1px solid var(--border);
  background: var(--surface);
  display: flex;
  align-items: baseline;
  gap: 10px;
  color: var(--ink-2);
}

.check-mark {
  font-family: var(--font-mono);
  font-size: 12px;
  font-weight: 600;
  flex-shrink: 0;
}

.check-mark.ok { color: var(--ok); }
.check-mark.warn { color: var(--warn); }
.check-mark.bad { color: var(--bad); }

/* Aside & quote */
.aside {
  margin: 20px 0;
  padding: 14px 16px;
  border-radius: var(--radius-md);
  border: 1px solid var(--border);
  background: var(--surface-2);
  font-size: 13.5px;
  color: var(--ink-2);
}

.quote {
  margin: 22px 0;
  padding: 4px 0 4px 18px;
  border-left: 2px solid var(--border-strong);
  font-size: 15.5px;
  color: var(--ink);
}

.quote cite {
  display: block;
  margin-top: 8px;
  font-style: normal;
  font-size: 12.5px;
  color: var(--ink-3);
}

/* Machine-readable agent handoff block */
details.agent-context {
  margin-top: 44px;
  border: 1px solid var(--border);
  border-radius: var(--radius-md);
  background: var(--surface);
}

details.agent-context summary {
  padding: 10px 14px;
  cursor: pointer;
  font-family: var(--font-mono);
  font-size: 12px;
  color: var(--ink-3);
  list-style: none;
  display: flex;
  align-items: center;
  justify-content: space-between;
}

details.agent-context summary::-webkit-details-marker {
  display: none;
}

details.agent-context .agent-context-body {
  padding: 0 14px 14px;
  border-top: 1px solid var(--border);
}

@media (prefers-reduced-motion: reduce) {
  :where(html) { scroll-behavior: auto; }
  .bar-fill, .tick-line, .tick-item, .theme-toggle { transition: none; }
}

@media print {
  :root {
    --bg: #ffffff;
    --surface: #ffffff;
    --surface-2: #f4f4f5;
    --border: rgba(0, 0, 0, 0.14);
    --ink: #111114;
    --ink-2: #333338;
    --ink-3: #55555c;
  }
  .tick-nav, .page-controls, details.agent-context {
    display: none !important;
  }
  .layout, .page {
    padding: 0;
    display: block;
  }
  .article {
    max-width: 100%;
  }
}
`;

export const ZERON_PAGE_JS = `/* Zeron Pages Kit v1 — Lightweight Runtime */
(() => {
  const root = document.documentElement;
  const savedTheme = (() => {
    try { return localStorage.getItem("zeron-page-theme"); } catch { return null; }
  })();
  if (savedTheme === "light" || savedTheme === "dark") {
    root.dataset.theme = savedTheme;
  }

  document.addEventListener("click", (e) => {
    const toggle = e.target instanceof Element ? e.target.closest("[data-theme-toggle]") : null;
    if (toggle) {
      const next = root.dataset.theme === "light" ? "dark" : "light";
      root.dataset.theme = next;
      try { localStorage.setItem("zeron-page-theme", next); } catch {}
      toggle.textContent = next === "light" ? "Dark mode" : "Light mode";
      return;
    }

    const copyBtn = e.target instanceof Element ? e.target.closest("[data-copy-target]") : null;
    if (copyBtn) {
      const targetId = copyBtn.getAttribute("data-copy-target");
      const el = targetId ? document.getElementById(targetId) : null;
      if (el && navigator.clipboard) {
        navigator.clipboard.writeText(el.textContent || "").then(() => {
          const prev = copyBtn.textContent;
          copyBtn.textContent = "Copied";
          setTimeout(() => { copyBtn.textContent = prev; }, 1400);
        }).catch(() => {});
      }
    }
  });

  // Auto-populate precision left tick navigation from section[id] elements.
  const nav = document.querySelector(".tick-nav");
  if (nav) {
    const sections = Array.from(document.querySelectorAll("section[id]"));
    if (sections.length > 0 && nav.children.length === 0) {
      const layout = nav.closest(".layout");
      if (layout) layout.classList.add("has-ticks");
      for (const sec of sections) {
        const heading = sec.querySelector("h2, h3");
        const label = sec.getAttribute("data-nav") || (heading ? heading.textContent.trim() : sec.id);
        const a = document.createElement("a");
        a.className = "tick-item";
        a.href = "#" + sec.id;
        a.innerHTML = '<span class="tick-line" aria-hidden="true"></span><span class="tick-label"></span>';
        a.querySelector(".tick-label").textContent = label;
        nav.appendChild(a);
      }
    }
    const items = Array.from(nav.querySelectorAll(".tick-item"));
    const byId = new Map(items.map((el) => [el.getAttribute("href")?.slice(1), el]));
    if ("IntersectionObserver" in window && sections.length > 0) {
      const setActive = (id) => {
        for (const el of items) el.classList.toggle("active", el.getAttribute("href") === "#" + id);
      };
      setActive(sections[0].id);
      const observer = new IntersectionObserver(
        (entries) => {
          const visible = entries
            .filter((entry) => entry.isIntersecting)
            .sort((a, b) => a.boundingClientRect.top - b.boundingClientRect.top);
          if (visible[0]?.target?.id && byId.has(visible[0].target.id)) {
            setActive(visible[0].target.id);
          }
        },
        { rootMargin: "-15% 0px -65% 0px", threshold: 0 }
      );
      for (const sec of sections) observer.observe(sec);
    }
  }
})();
`;

export const ZERON_PAGE_BASE_HTML = `<!doctype html>
<html lang="en" data-theme="dark">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>Page Title</title>
  <link rel="preconnect" href="https://fonts.googleapis.com">
  <link rel="preconnect" href="https://fonts.gstatic.com" crossorigin>
  <link rel="stylesheet" href="https://fonts.googleapis.com/css2?family=Inter:opsz,wght@14..32,300..650&family=JetBrains+Mono:wght@400;500&display=swap">
  <link rel="stylesheet" href="https://pages.zeron.sh/kit/v1/zeron-page.css">
</head>
<body>
  <div class="layout has-ticks">
    <nav class="tick-nav" aria-label="On this page"></nav>
    <article class="article">
      <header class="hero">
        <h1>Clear, specific title stating the finding</h1>
        <p class="lede">One or two concise sentences giving the core takeaway before the reader scrolls.</p>
        <div class="meta">
          <span class="meta-item"><span class="meta-key">Date</span><span class="meta-value">2026-12-02</span></span>
          <span class="meta-item"><span class="meta-key">Scope</span><span class="meta-value">edge · desktop</span></span>
        </div>
      </header>

      <div class="verdict">
        <div class="verdict-label">Summary</div>
        <p>Lead with the conclusion, decision, or root cause directly.</p>
      </div>

      <section id="metrics" data-nav="Key metrics">
        <h2>Key metrics</h2>
        <div class="stats">
          <div class="stat">
            <div class="stat-label">Metric A</div>
            <div class="stat-value">42ms</div>
            <div class="stat-note"><span class="delta ok">-18%</span> vs last week</div>
          </div>
          <div class="stat">
            <div class="stat-label">Metric B</div>
            <div class="stat-value">99.94%</div>
            <div class="stat-note">7-day rolling</div>
          </div>
        </div>
      </section>

      <section id="details" data-nav="Findings">
        <h2>Findings</h2>
        <p>Keep sections crisp and scannable. Use tables, bar strips, diffs, or single-container <code>.figure-out</code> stages rather than walls of prose.</p>
      </section>
    </article>
  </div>
  <script src="https://pages.zeron.sh/kit/v1/zeron-page.js"></script>
</body>
</html>
`;

export const ZERON_PAGE_GUIDE_MD = `# Zeron Pages — Authoring & Design Guide

Zeron Pages are self-contained HTML artifacts published through the Zeron Admin MCP (\`publish_page\`) and viewed inside \`admin.zeron.sh/pages/<slug>\` — or shared publicly on \`pages.zeron.sh/<slug>\` when visibility is switched to \`public\`.

## Workflow
1. Call \`get_pages_guide\` once per session (you have it now).
2. If embedding screenshots, diagrams, or videos, upload them first with \`upload_page_asset\` — it returns a \`https://pages.zeron.sh/a/<assetId>\` URL that inherits the referencing page's visibility (private on \`admin.zeron.sh\` and publicly served on \`pages.zeron.sh\` only while referenced by an active public page).
3. Build a clean, editorial HTML document using the hosted Zeron Pages Kit:
   - CSS: \`https://pages.zeron.sh/kit/v1/zeron-page.css\`
   - JS: \`https://pages.zeron.sh/kit/v1/zeron-page.js\`
4. Call \`publish_page\` with \`title\`, \`html\`, optional \`slug\`, \`description\`, \`note\` (revision changelog), and \`visibility\` (defaults to \`"private"\`).
5. To update an existing page, pass \`pageId\` (or its \`slug\`) to \`publish_page\` — every distinct HTML revision is automatically versioned with attribution and full rollback support.

## Visual Craft & Anti-Slop Rules
- **Editorial restraint**: monochrome neutral surfaces (\`--bg\`, \`--surface\`, \`--surface-2\`), hairline \`1px\` borders, zero dark-mode drop shadows, and a single subtle accent (\`--accent\`).
- **Lead with the verdict**: open directly with a crisp \`<h1>\`, a 1–2 sentence \`.lede\`, and a \`.verdict\` callout before diving into supporting evidence.
- **No duplicate chrome or branding hairlines**: **never** add a \`"Zeron Admin"\` or \`"Zeron"\` eyebrow/kicker/top-bar hairline, and **never** add an in-page light/dark mode toggle button. Both the admin and public viewer headers already provide shell chrome and a light/dark mode switch that automatically syncs \`html[data-theme="dark" | "light"]\` into your page.
- **Typography**: Inter variable font (\`opsz,wght@14..32,300..650\`) + JetBrains Mono. Never put \`tabular-nums\` on \`body\` — keep it on \`.tabular\`, tables, stats, and dates.
- **Structure**: use \`.layout.has-ticks\` + \`<nav class="tick-nav">\` + \`<section id="..." data-nav="...">\` for automatic precision scroll-spy navigation.
- **Primitives included in \`zeron-page.css\`**: \`.hero\`, \`.eyebrow\`, \`.lede\`, \`.meta\`, \`.verdict\` (\`.ok\`/\`.warn\`/\`.bad\`), \`.stats\`/\`.stat\`, \`.delta\` (\`.up\`/\`.down\`/\`.warn\`), \`.figure-out\`, \`.compare\`/\`.compare-card\`, \`.table-wrap\`, \`.bars\`/\`.bar-row\`, \`.flow\`/\`.flow-step\`, \`.diff\`/\`.diff-line\`, \`.checks\`, \`.aside\`, \`.quote\`, and \`details.agent-context\`.
- **Zero fluff**: no decorative emojis in headings, no em-dash overuse, no generic hero gradients or glowing cards, and never embed \`admin.zeron.sh\` URLs inside a page that might later be shared publicly.

## Sandbox & CSP Constraints
Pages render inside a strictly sandboxed iframe (\`sandbox="allow-scripts allow-popups allow-popups-to-escape-sandbox"\`) with:
- \`connect-src 'none'\` — no runtime \`fetch()\`, XHR, or WebSockets; inline all data in the HTML.
- Allowed script/style/font CDNs: \`https://pages.zeron.sh\`, \`https://cdnjs.cloudflare.com\`, \`https://unpkg.com\`, \`https://cdn.jsdelivr.net\`, \`https://fonts.googleapis.com\`, \`https://fonts.gstatic.com\`.
- External links automatically open in a new tab with \`noopener noreferrer\`.
`;

const KIT_FILES: Record<string, { contentType: string; body: string }> = {
  "zeron-page.css": {
    contentType: "text/css; charset=utf-8",
    body: ZERON_PAGE_CSS
  },
  "zeron-page.js": {
    contentType: "application/javascript; charset=utf-8",
    body: ZERON_PAGE_JS
  },
  "base.html": {
    contentType: "text/html; charset=utf-8",
    body: ZERON_PAGE_BASE_HTML
  },
  "guide.md": {
    contentType: "text/markdown; charset=utf-8",
    body: ZERON_PAGE_GUIDE_MD
  }
};

/** Serve `/kit/v1/<file>` (public pages host) or `/pages-kit/v1/<file>` (admin host). */
export const servePagesKit = (pathname: string, method: string): Response | undefined => {
  let rel: string | undefined;
  if (pathname.startsWith("/kit/v1/")) {
    rel = pathname.slice("/kit/v1/".length);
  } else if (pathname.startsWith("/pages-kit/v1/")) {
    rel = pathname.slice("/pages-kit/v1/".length);
  } else {
    return undefined;
  }

  if (method !== "GET" && method !== "HEAD") {
    return new Response("Method Not Allowed", { status: 405, headers: { allow: "GET, HEAD" } });
  }

  const asset = KIT_FILES[rel];
  if (!asset) {
    return new Response("Not Found", { status: 404, headers: { "content-type": "text/plain; charset=utf-8" } });
  }

  return new Response(method === "HEAD" ? null : asset.body, {
    status: 200,
    headers: {
      "content-type": asset.contentType,
      "cache-control": "public, max-age=300",
      "access-control-allow-origin": "*",
      "x-content-type-options": "nosniff"
    }
  });
};
