/**
 * Zeron Pages Kit — standardized editorial stylesheets, lightweight
 * interactive enhancers, starter HTML templates, authoring guides, and
 * advisory HTML linting.
 *
 * Served directly on `pages.zeron.sh/kit/<version>/*` (and mirrored on
 * `admin.zeron.sh/pages-kit/<version>/*`).
 *
 * - `v1`: Legacy editorial stylesheet (frozen for existing pages).
 * - `v2`: Air x Metal design system (single font Inter, neutral dark/light
 *   surface steps with zero dark-mode drop shadows, 620px prose + 780px
 *   breakout `.figure-out` stages, precision hover-reveal tick nav, Metal
 *   controls, theme-sync runtime, and mandatory visual QA guide).
 */

export const PAGES_KIT_VERSION = "v2";

export const ZERON_PAGE_V1_CSS = `/* Zeron Pages Kit v1 — Editorial Design System */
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

export const ZERON_PAGE_V1_JS = `/* Zeron Pages Kit v1 — Lightweight Runtime */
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

export const ZERON_PAGE_V1_BASE_HTML = `<!doctype html>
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

export const ZERON_PAGE_V1_GUIDE_MD = `# Zeron Pages — Authoring & Design Guide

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

export const ZERON_PAGE_CSS = `/* Zeron Pages Kit v2 - Air x Metal Editorial System */
:root,
[data-theme="light"] {
  color-scheme: light;
  --metal-neutral-0: #ffffff;
  --metal-neutral-1: #ffffff;
  --metal-neutral-2: #fcfcfc;
  --metal-neutral-3: #f5f5f5;
  --metal-neutral-4: #363636;
  --metal-neutral-5: #1c1c1c;
  --metal-neutral-6: #525252;

  --metal-blue-0: #1e86fc;
  --metal-blue-1: #1680f3;
  --metal-blue-2: #126fd4;
  --metal-blue-3: #0b6dd3;

  --metal-green-0: #14c16f;
  --metal-green-1: #10ab61;
  --metal-green-3: #00854a;

  --metal-bg-canvas: var(--metal-neutral-3);
  --metal-bg-surface: var(--metal-neutral-2);
  --metal-bg-raised: var(--metal-neutral-1);
  --metal-bg-elevated: var(--metal-neutral-0);
  --metal-bg-primary: var(--metal-neutral-5);
  --metal-bg-primary-hover: var(--metal-neutral-4);
  --metal-bg-hover: color-mix(in srgb, var(--metal-neutral-5) 5.75%, transparent);
  --metal-bg-active: color-mix(in srgb, var(--metal-neutral-5) 7%, transparent);
  --metal-fill-well: color-mix(in oklab, var(--metal-neutral-5) 3.5%, var(--metal-bg-surface));
  --metal-fill-field: color-mix(in oklab, var(--metal-neutral-5) 5%, var(--metal-bg-surface));
  --metal-switcher-thumb: var(--metal-neutral-0);

  --metal-text-primary: var(--metal-neutral-5);
  --metal-text-secondary: color-mix(in srgb, var(--metal-neutral-5) 68%, transparent);
  --metal-text-tertiary: color-mix(in srgb, var(--metal-neutral-5) 56%, transparent);
  --metal-text-quaternary: color-mix(in srgb, var(--metal-neutral-5) 40%, transparent);
  --metal-text-inverted: var(--metal-neutral-2);
  --metal-text-accent-primary: var(--metal-blue-3);
  --metal-text-success-primary: var(--metal-green-3);
  --metal-bg-accent-secondary: color-mix(in srgb, var(--metal-blue-0) 9%, transparent);
  --metal-bg-success-secondary: color-mix(in srgb, var(--metal-green-0) 9%, transparent);

  --metal-border-primary: color-mix(in srgb, var(--metal-neutral-5) 24%, var(--metal-bg-surface));
  --metal-border-secondary: color-mix(in srgb, var(--metal-neutral-5) 12%, var(--metal-bg-surface));
  --metal-border-tertiary: color-mix(in srgb, var(--metal-neutral-5) 8%, var(--metal-bg-surface));
  --metal-border-focus: var(--metal-blue-0);

  --page-bg: var(--metal-bg-surface);
  --stage-bg: var(--metal-bg-raised);
  --node-bg: var(--metal-bg-surface);
  --anno-line: color-mix(in srgb, var(--metal-neutral-5) 28%, var(--stage-bg));
  --wire-stroke: color-mix(in srgb, var(--metal-neutral-5) 18%, var(--stage-bg));
  --bar-track: color-mix(in srgb, var(--metal-neutral-5) 6%, var(--stage-bg));
  --bar-fill: color-mix(in srgb, var(--metal-neutral-5) 20%, var(--stage-bg));

  --metal-hero-wash: linear-gradient(180deg, var(--metal-bg-canvas) 0%, var(--metal-bg-surface) 100%);
  --metal-prod-bg: #fafafa;
  --metal-shadow-card: 0 1px 3px 0 #1c1c1c09;
  --metal-shadow-tab: 0 0.5px 1.5px color-mix(in srgb, #000000 9%, transparent);

  --metal-radius-sm: 6px;
  --metal-radius-md: 8px;
  --metal-radius-lg: 12px;
  --metal-radius-xl: 16px;
  --metal-corner-shape: superellipse(1.5);
  --metal-ease-out: cubic-bezier(0.16, 1, 0.3, 1);
  --metal-ease-in-out: cubic-bezier(0.65, 0, 0.35, 1);
  --metal-duration-fast: 100ms;
  --metal-duration-normal: 150ms;
  --metal-duration-slow: 200ms;
  --metal-duration-slower: 300ms;

  --font: "Inter", -apple-system, BlinkMacSystemFont, sans-serif;
}

[data-theme="dark"] {
  color-scheme: dark;
  --metal-neutral-0: #1f1f1f;
  --metal-neutral-1: #181818;
  --metal-neutral-2: #141414;
  --metal-neutral-3: #0e0e0e;
  --metal-neutral-4: #dbdbdb;
  --metal-neutral-5: #f5f5f5;
  --metal-neutral-6: #c1c1c1;

  --metal-blue-0: #1884fc;
  --metal-blue-1: #116dd2;
  --metal-blue-2: #1784fb;
  --metal-blue-3: #4d9bff;

  --metal-green-0: #14c370;
  --metal-green-1: #0e9f5a;
  --metal-green-3: #00ba69;

  --metal-bg-canvas: var(--metal-neutral-3);
  --metal-bg-surface: var(--metal-neutral-2);
  --metal-bg-raised: var(--metal-neutral-1);
  --metal-bg-elevated: var(--metal-neutral-0);
  --metal-bg-primary: var(--metal-neutral-5);
  --metal-bg-primary-hover: var(--metal-neutral-4);
  --metal-bg-hover: color-mix(in srgb, var(--metal-neutral-5) 6%, transparent);
  --metal-bg-active: color-mix(in srgb, var(--metal-neutral-5) 8%, transparent);
  --metal-fill-well: color-mix(in oklab, var(--metal-neutral-5) 6%, var(--metal-bg-raised));
  --metal-fill-field: color-mix(in oklab, var(--metal-neutral-5) 7%, var(--metal-bg-raised));
  --metal-switcher-thumb: var(--metal-bg-elevated);

  --metal-text-primary: var(--metal-neutral-5);
  --metal-text-secondary: color-mix(in srgb, var(--metal-neutral-5) 66%, transparent);
  --metal-text-tertiary: color-mix(in srgb, var(--metal-neutral-5) 54%, transparent);
  --metal-text-quaternary: color-mix(in srgb, var(--metal-neutral-5) 38%, transparent);
  --metal-text-inverted: var(--metal-neutral-2);
  --metal-text-accent-primary: var(--metal-blue-3);
  --metal-text-success-primary: var(--metal-green-3);
  --metal-bg-accent-secondary: color-mix(in srgb, var(--metal-blue-0) 11%, transparent);
  --metal-bg-success-secondary: color-mix(in srgb, var(--metal-green-0) 11%, transparent);

  --metal-border-primary: color-mix(in srgb, var(--metal-neutral-5) 18%, var(--metal-bg-raised));
  --metal-border-secondary: color-mix(in srgb, var(--metal-neutral-5) 10%, var(--metal-bg-raised));
  --metal-border-tertiary: color-mix(in srgb, var(--metal-neutral-5) 6%, var(--metal-bg-raised));
  --metal-border-focus: var(--metal-blue-0);

  --page-bg: var(--metal-bg-canvas);
  --stage-bg: var(--metal-bg-raised);
  --node-bg: var(--metal-bg-surface);
  --anno-line: color-mix(in srgb, var(--metal-neutral-5) 26%, var(--stage-bg));
  --wire-stroke: color-mix(in srgb, var(--metal-neutral-5) 16%, var(--stage-bg));
  --bar-track: color-mix(in srgb, var(--metal-neutral-5) 6%, var(--stage-bg));
  --bar-fill: color-mix(in srgb, var(--metal-neutral-5) 22%, var(--stage-bg));

  --metal-hero-wash: linear-gradient(180deg, #090909 0%, var(--metal-bg-canvas) 100%);
  --metal-prod-bg: #080808;
  --metal-shadow-card: none;
  --metal-shadow-tab: none;
}

:where(*, *::before, *::after) {
  box-sizing: border-box;
}

:where(html) {
  scroll-behavior: smooth;
  -webkit-text-size-adjust: 100%;
}

:where(body) {
  margin: 0;
  background: var(--page-bg);
  color: var(--metal-text-primary);
  font-family: var(--font);
  font-size: 17px;
  line-height: 1.68;
  letter-spacing: -0.011em;
  font-feature-settings: "calt" 0;
  font-optical-sizing: auto;
  -webkit-font-smoothing: antialiased;
  -moz-osx-font-smoothing: grayscale;
}

:where(img, svg, video, canvas) {
  max-width: 100%;
  height: auto;
}

:where(a) {
  color: var(--metal-text-primary);
  text-decoration: underline;
  text-decoration-color: var(--metal-border-primary);
  text-underline-offset: 3px;
  transition: text-decoration-color var(--metal-duration-fast) ease;
}

:where(a:hover) {
  text-decoration-color: var(--metal-text-primary);
}

:where(code) {
  font-family: var(--font);
  font-size: 0.92em;
  font-weight: 500;
  padding: 1px 6px;
  border-radius: 5px;
  background: var(--metal-fill-field);
  color: var(--metal-text-primary);
}

:where(pre) {
  margin: 18px 0;
  padding: 14px 16px;
  border-radius: var(--metal-radius-lg);
  background: var(--stage-bg);
  border: 1px solid var(--metal-border-tertiary);
  overflow-x: auto;
  font-family: var(--font);
  font-size: 12.5px;
  line-height: 1.55;
  color: var(--metal-text-secondary);
}

:where(pre code) {
  padding: 0;
  background: transparent;
  font-size: inherit;
  font-weight: 400;
}

/* Tabular numerals strictly scoped to counters, dates, and table cells */
.tabular,
table,
.read-time,
.fig-step,
.stat-value {
  font-variant-numeric: tabular-nums;
}

/* Hide any standalone fallback theme toggle when hosted in Zeron Admin or Public Pages */
:root[data-host-theme="1"] [data-theme-toggle],
:root[data-host-theme="1"] .theme-btn {
  display: none !important;
}

/* Far-left precision tick navigation */
.tick-nav {
  display: none;
}

@media (min-width: 1120px) {
  .tick-nav {
    position: fixed;
    left: 28px;
    top: 50%;
    transform: translateY(-50%);
    z-index: 20;
    display: flex;
    flex-direction: column;
    gap: 9px;
    padding: 8px 4px;
  }
}

.tick-item {
  display: inline-flex;
  align-items: center;
  gap: 10px;
  text-decoration: none;
  color: var(--metal-text-tertiary);
  font-size: 12px;
  font-weight: 450;
  line-height: 1;
  padding: 2px 0;
}

.tick-item:hover {
  color: var(--metal-text-primary);
  text-decoration: none;
}

.tick-line {
  width: 12px;
  height: 1.75px;
  border-radius: 2px;
  background: var(--metal-text-tertiary);
  opacity: 0.45;
  flex-shrink: 0;
  transition: width var(--metal-duration-slower) var(--metal-ease-out),
    opacity var(--metal-duration-normal) ease,
    background-color var(--metal-duration-normal) ease;
}

.tick-item.here .tick-line,
.tick-item.active .tick-line {
  width: 26px;
  opacity: 1;
  background: var(--metal-text-primary);
}

.tick-item.here,
.tick-item.active {
  color: var(--metal-text-primary);
}

.tick-minor {
  display: block;
  width: 5px;
  height: 1.5px;
  border-radius: 2px;
  background: var(--metal-text-quaternary);
  opacity: 0.45;
}

.tick-label {
  opacity: 0;
  transform: translateX(-6px);
  white-space: nowrap;
  transition: opacity 220ms var(--metal-ease-out), transform 220ms var(--metal-ease-out);
  pointer-events: none;
}

.tick-nav:hover .tick-label,
.tick-nav:focus-within .tick-label {
  opacity: 1;
  transform: translateX(0);
}

.tick-nav:hover .tick-item:nth-of-type(2) .tick-label { transition-delay: 25ms; }
.tick-nav:hover .tick-item:nth-of-type(3) .tick-label { transition-delay: 50ms; }
.tick-nav:hover .tick-item:nth-of-type(4) .tick-label { transition-delay: 75ms; }
.tick-nav:hover .tick-item:nth-of-type(5) .tick-label { transition-delay: 100ms; }

/* Hero band - subtle wash fading into canvas with NO bottom border */
.hero-band {
  background: var(--metal-hero-wash);
  padding: 72px 24px 36px;
}

.col-measure {
  max-width: 620px;
  margin: 0 auto;
}

.hero-band h1 {
  margin: 0 0 18px;
  font-size: clamp(32px, 5vw, 40px);
  font-weight: 620;
  line-height: 1.12;
  letter-spacing: -0.032em;
  color: var(--metal-text-primary);
}

.hero-lede {
  margin: 0 0 20px;
  font-size: 19px;
  line-height: 1.56;
  letter-spacing: -0.015em;
  color: var(--metal-text-secondary);
}

.read-time {
  margin: 0;
  font-size: 13.5px;
  font-weight: 420;
  color: var(--metal-text-tertiary);
}

/* Main article sections */
:where(main) {
  padding: 12px 24px 64px;
}

:where(section) {
  max-width: 620px;
  margin: 0 auto 64px;
  scroll-margin-top: 36px;
}

:where(section:last-of-type) {
  margin-bottom: 48px;
}

:where(h2) {
  margin: 0 0 12px;
  font-size: 22px;
  font-weight: 590;
  line-height: 1.26;
  letter-spacing: -0.022em;
  color: var(--metal-text-primary);
}

:where(h3) {
  margin: 24px 0 8px;
  font-size: 16px;
  font-weight: 570;
  line-height: 1.35;
  letter-spacing: -0.012em;
  color: var(--metal-text-primary);
}

:where(p) {
  margin: 0 0 16px;
  color: var(--metal-text-secondary);
}

:where(p:last-child) {
  margin-bottom: 0;
}

:where(strong) {
  color: var(--metal-text-primary);
  font-weight: 560;
}

/* Breakout visual stage (.figure-out) - max 1 container depth */
.figure-out {
  margin: 34px -80px 0;
  padding: 24px 28px 26px;
  border-radius: var(--metal-radius-xl);
  corner-shape: var(--metal-corner-shape);
  background: var(--stage-bg);
  border: 1px solid var(--metal-border-tertiary);
  box-shadow: var(--metal-shadow-card);
  user-select: none;
  -webkit-user-select: none;
}

.figure-out.product-stage {
  background: var(--metal-prod-bg);
}

.figure-out.product-stage img,
.figure-out.product-stage video {
  display: block;
  width: 100%;
  border-radius: 10px;
  background: var(--metal-prod-bg);
}

@media (max-width: 820px) {
  .figure-out {
    margin: 28px 0 0;
    padding: 18px 16px 20px;
  }
}

.fig-head {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  margin-bottom: 18px;
}

.fig-title {
  font-size: 13.5px;
  font-weight: 530;
  color: var(--metal-text-primary);
  letter-spacing: -0.01em;
}

.fig-controls {
  display: inline-flex;
  align-items: center;
  gap: 8px;
}

/* Metal track switcher */
.metal-switcher {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  padding: 2px;
  border-radius: 9px;
  background: var(--metal-fill-well);
}

.metal-switcher button {
  appearance: none;
  border: 0;
  background: transparent;
  color: var(--metal-text-tertiary);
  font-family: var(--font);
  font-size: 12.5px;
  font-weight: 480;
  line-height: 1;
  height: 26px;
  padding: 0 11px;
  border-radius: 7px;
  cursor: pointer;
  transition: color var(--metal-duration-fast) ease, background-color var(--metal-duration-fast) ease;
}

.metal-switcher button:hover {
  color: var(--metal-text-primary);
}

.metal-switcher button[aria-pressed="true"] {
  background: var(--metal-switcher-thumb);
  color: var(--metal-text-primary);
  box-shadow: 0 0 0 1px var(--metal-border-tertiary), var(--metal-shadow-tab);
}

/* Ghost icon-only replay button */
.redo-btn {
  appearance: none;
  border: 0;
  background: transparent;
  color: var(--metal-text-tertiary);
  width: 28px;
  height: 28px;
  border-radius: var(--metal-radius-sm);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  transition: color var(--metal-duration-fast) ease, background-color var(--metal-duration-fast) ease;
}

.redo-btn:hover {
  color: var(--metal-text-primary);
  background: var(--metal-bg-hover);
}

.redo-btn svg {
  display: block;
}

.redo-btn.spinning svg {
  animation: zeronSpinOnce 420ms var(--metal-ease-out);
}

@keyframes zeronSpinOnce {
  from { transform: rotate(0deg); }
  to { transform: rotate(360deg); }
}

.stage-svg {
  display: block;
  width: 100%;
  height: auto;
  overflow: visible;
}

.svg-node {
  transition: stroke 260ms var(--metal-ease-out), fill 260ms var(--metal-ease-out);
}

.svg-bar {
  transition: width 460ms var(--metal-ease-out), fill 260ms var(--metal-ease-out);
}

.fig-foot {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 10px 18px;
  margin-top: 16px;
  padding-top: 14px;
  border-top: 1px solid var(--metal-border-tertiary);
  font-size: 13px;
  line-height: 1.45;
  color: var(--metal-text-secondary);
}

.fig-status {
  min-height: 19px;
}

.fig-step {
  font-size: 12.5px;
  color: var(--metal-text-tertiary);
  white-space: nowrap;
}

/* Direct-child hairline columns inside a stage (never nested cards) */
.scope-strip {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(180px, 1fr));
  gap: 0;
  margin-top: 18px;
  padding-top: 16px;
  border-top: 1px solid var(--metal-border-tertiary);
}

.scope-strip > .scope-col {
  padding: 0 16px;
}

.scope-strip > .scope-col:first-child {
  padding-left: 0;
}

.scope-strip > .scope-col:last-child {
  padding-right: 0;
}

.scope-strip > .scope-col + .scope-col {
  border-left: 1px solid var(--metal-border-tertiary);
}

.scope-k {
  font-size: 12px;
  font-weight: 520;
  color: var(--metal-text-primary);
  margin-bottom: 4px;
}

.scope-v {
  font-size: 12.5px;
  line-height: 1.5;
  color: var(--metal-text-tertiary);
}

@media (max-width: 640px) {
  .scope-strip {
    grid-template-columns: 1fr;
    gap: 12px;
  }
  .scope-strip > .scope-col {
    padding: 0;
  }
  .scope-strip > .scope-col + .scope-col {
    border-left: 0;
    border-top: 1px solid var(--metal-border-tertiary);
    padding-top: 12px;
  }
}

/* Monochrome Metal primary button */
.metal-button {
  appearance: none;
  border: 0;
  background: var(--metal-bg-primary);
  color: var(--metal-text-inverted);
  font-family: var(--font);
  font-size: 13px;
  font-weight: 500;
  height: 32px;
  padding: 0 12px;
  border-radius: var(--metal-radius-md);
  corner-shape: var(--metal-corner-shape);
  cursor: pointer;
  transition: background-color var(--metal-duration-fast) ease, transform var(--metal-duration-fast) ease;
}

.metal-button:hover {
  background: var(--metal-bg-primary-hover);
}

.metal-button:active {
  transform: scale(0.97);
}

/* Quiet footer with generous bottom breathing room + collapsed agent payload */
:where(footer) {
  max-width: 620px;
  margin: 0 auto;
  padding: 24px 24px 72px;
  border-top: 1px solid var(--metal-border-tertiary);
  font-size: 13.5px;
  color: var(--metal-text-tertiary);
}

@media (min-width: 668px) {
  :where(footer) {
    padding: 24px 0 72px;
  }
}

.footer-meta {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 8px 18px;
  margin-bottom: 18px;
}

.footer-links {
  display: inline-flex;
  flex-wrap: wrap;
  gap: 14px;
}

.footer-links a {
  color: var(--metal-text-tertiary);
  text-decoration-color: var(--metal-border-secondary);
}

.footer-links a:hover {
  color: var(--metal-text-primary);
  text-decoration-color: var(--metal-text-primary);
}

details.agent-box {
  border: 1px solid var(--metal-border-tertiary);
  border-radius: var(--metal-radius-lg);
  corner-shape: var(--metal-corner-shape);
  background: var(--stage-bg);
  overflow: hidden;
}

details.agent-box summary {
  padding: 11px 14px;
  cursor: pointer;
  list-style: none;
  display: flex;
  align-items: center;
  justify-content: space-between;
  font-size: 13px;
  font-weight: 480;
  color: var(--metal-text-secondary);
}

details.agent-box summary::-webkit-details-marker {
  display: none;
}

.agent-body {
  padding: 12px 14px 14px;
  border-top: 1px solid var(--metal-border-tertiary);
}

.agent-bar {
  display: flex;
  justify-content: flex-end;
  margin-bottom: 10px;
}

.agent-json {
  margin: 0;
  padding: 0;
  border: 0;
  background: transparent;
  overflow-x: auto;
  font-family: var(--font);
  font-size: 12px;
  line-height: 1.55;
  color: var(--metal-text-secondary);
  white-space: pre;
}

/* Tables */
.table-wrap {
  margin: 22px 0;
  border: 1px solid var(--metal-border-tertiary);
  border-radius: var(--metal-radius-lg);
  background: var(--stage-bg);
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
  font-size: 12px;
  font-weight: 540;
  color: var(--metal-text-tertiary);
  border-bottom: 1px solid var(--metal-border-tertiary);
  white-space: nowrap;
}

:where(td) {
  padding: 10px 14px;
  color: var(--metal-text-secondary);
  border-bottom: 1px solid var(--metal-border-tertiary);
  vertical-align: top;
}

:where(tr:last-child td) {
  border-bottom: 0;
}

:where(td.num, th.num) {
  text-align: right;
}

@media (prefers-reduced-motion: reduce) {
  :where(html) { scroll-behavior: auto; }
  *, *::before, *::after {
    transition-duration: 0.01ms !important;
    animation-duration: 0.01ms !important;
  }
}

@media print {
  .tick-nav, details.agent-box, .redo-btn {
    display: none !important;
  }
  .figure-out {
    margin: 20px 0 0;
    box-shadow: none;
  }
}
`;

export const ZERON_PAGE_JS = `/* Zeron Pages Kit v2 - Air x Metal Runtime */
(() => {
  const root = document.documentElement;
  const reducedMotion = Boolean(
    window.matchMedia && window.matchMedia("(prefers-reduced-motion: reduce)").matches
  );
  const themeListeners = new Set();

  const swapThemeMedia = (theme) => {
    const attr = theme === "light" ? "data-theme-src-light" : "data-theme-src-dark";
    document.querySelectorAll("img[data-theme-src-dark][data-theme-src-light]").forEach((img) => {
      const next = img.getAttribute(attr);
      if (next && img.getAttribute("src") !== next) img.setAttribute("src", next);
    });
    document.querySelectorAll("video[data-theme-src-dark][data-theme-src-light]").forEach((vid) => {
      const nextSrc = vid.getAttribute(attr);
      const posterAttr = theme === "light" ? "data-theme-poster-light" : "data-theme-poster-dark";
      const nextPoster = vid.getAttribute(posterAttr);
      if (nextPoster) vid.setAttribute("poster", nextPoster);
      const source = vid.querySelector("source");
      if (source && nextSrc && source.getAttribute("src") !== nextSrc) {
        const t = vid.currentTime;
        const wasPlaying = !vid.paused;
        source.setAttribute("src", nextSrc);
        vid.load();
        vid.addEventListener(
          "loadedmetadata",
          () => {
            try { vid.currentTime = t; } catch {}
            if (wasPlaying) vid.play().catch(() => {});
          },
          { once: true }
        );
      }
    });
  };

  const applyTheme = (theme) => {
    const next = theme === "light" ? "light" : "dark";
    root.dataset.theme = next;
    swapThemeMedia(next);
    for (const fn of themeListeners) {
      try { fn(next); } catch {}
    }
  };

  if (window.self !== window.top) {
    root.dataset.hostTheme = "1";
  }

  window.addEventListener("message", (event) => {
    const msg = event && event.data;
    if (msg && msg.type === "zeron-page-theme" && (msg.theme === "light" || msg.theme === "dark")) {
      if (msg.hostToggle) root.dataset.hostTheme = "1";
      applyTheme(msg.theme);
    }
  });

  swapThemeMedia(root.dataset.theme || "dark");

  // Single-spin replay button and copy-target handlers
  document.addEventListener("click", (e) => {
    const redo = e.target instanceof Element ? e.target.closest(".redo-btn") : null;
    if (redo) {
      redo.classList.remove("spinning");
      void redo.offsetWidth;
      redo.classList.add("spinning");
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

  // Far-left precision tick navigation (auto-populate if empty + scroll-spy)
  const nav = document.querySelector(".tick-nav");
  if (nav) {
    const targets = Array.from(document.querySelectorAll("header[id], section[id]"));
    if (targets.length > 0 && nav.children.length === 0) {
      targets.forEach((sec, idx) => {
        if (idx > 0) {
          const minor = document.createElement("span");
          minor.className = "tick-minor";
          minor.setAttribute("aria-hidden", "true");
          nav.appendChild(minor);
        }
        const heading = sec.querySelector("h2, h3");
        const label =
          sec.getAttribute("data-nav") ||
          (sec.tagName === "HEADER" ? "Overview" : heading ? heading.textContent.trim() : sec.id);
        const a = document.createElement("a");
        a.className = idx === 0 ? "tick-item here" : "tick-item";
        a.href = "#" + sec.id;
        a.dataset.sec = sec.id;
        a.innerHTML = '<span class="tick-line" aria-hidden="true"></span><span class="tick-label"></span>';
        a.querySelector(".tick-label").textContent = label;
        nav.appendChild(a);
      });
    }
    const items = Array.from(nav.querySelectorAll(".tick-item"));
    const observed = items
      .map((el) => document.getElementById(el.dataset.sec || (el.getAttribute("href") || "").slice(1)))
      .filter(Boolean);

    if ("IntersectionObserver" in window && observed.length > 0) {
      const setHere = (id) => {
        for (const el of items) {
          const targetId = el.dataset.sec || (el.getAttribute("href") || "").slice(1);
          el.classList.toggle("here", targetId === id);
        }
      };
      const obs = new IntersectionObserver(
        (entries) => {
          const visible = entries
            .filter((entry) => entry.isIntersecting)
            .sort((a, b) => a.boundingClientRect.top - b.boundingClientRect.top);
          if (visible[0]) setHere(visible[0].target.id);
        },
        { rootMargin: "-18% 0px -60% 0px", threshold: 0 }
      );
      for (const el of observed) obs.observe(el);
    }
  }

  window.ZeronPage = {
    reducedMotion,
    onThemeChange(fn) {
      themeListeners.add(fn);
      return () => themeListeners.delete(fn);
    },
    observeStage(el, fn) {
      if (!el || typeof fn !== "function") return;
      if (reducedMotion || !("IntersectionObserver" in window)) {
        fn();
        return;
      }
      const obs = new IntersectionObserver(
        (entries) => {
          for (const entry of entries) {
            if (entry.isIntersecting) {
              fn();
              obs.unobserve(el);
            }
          }
        },
        { threshold: 0.45 }
      );
      obs.observe(el);
    }
  };
})();
`;

export const ZERON_PAGE_BASE_HTML = `<!doctype html>
<html lang="en" data-theme="dark">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>Outcome-focused statement title</title>
  <link rel="preconnect" href="https://fonts.googleapis.com">
  <link rel="preconnect" href="https://fonts.gstatic.com" crossorigin>
  <link rel="stylesheet" href="https://fonts.googleapis.com/css2?family=Inter:opsz,wght@14..32,300..650&display=swap">
  <link rel="stylesheet" href="https://pages.zeron.sh/kit/v2/zeron-page.css">
</head>
<body>
  <nav class="tick-nav" aria-label="Page sections"></nav>

  <header class="hero-band" id="sec-top" data-nav="Overview">
    <div class="col-measure">
      <h1>Clear statement title naming the outcome</h1>
      <p class="hero-lede">Two concise sentences explaining what changed, why it matters, and what is ready now.</p>
      <p class="read-time">30 sec read</p>
    </div>
  </header>

  <main>
    <section id="sec-flow" data-nav="How it works">
      <h2>How the change works</h2>
      <p>Keep each section to two or three crisp sentences. Let the interactive stage carry the visual proof rather than repeating it in prose.</p>

      <figure class="figure-out" id="figFlow">
        <div class="fig-head">
          <div class="fig-title">Request path</div>
          <div class="fig-controls">
            <div class="metal-switcher" role="group" aria-label="Comparison view">
              <button type="button" data-mode="after" aria-pressed="true">After</button>
              <button type="button" data-mode="before" aria-pressed="false">Before</button>
            </div>
            <button type="button" class="redo-btn" id="redoFlow" aria-label="Replay animation" title="Replay">
              <svg width="15" height="15" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round">
                <path d="M13.5 8a5.5 5.5 0 1 1-1.35-3.62" />
                <path d="M13.5 2.5v2.75h-2.75" />
              </svg>
            </button>
          </div>
        </div>

        <svg class="stage-svg" viewBox="0 0 724 180" role="img" aria-label="Spatial state machine diagram">
          <line x1="184" y1="90" x2="540" y2="90" stroke="var(--wire-stroke)" stroke-width="1.5" />
          <rect x="14" y="58" width="170" height="64" rx="10" fill="var(--node-bg)" stroke="var(--metal-border-secondary)" stroke-width="1" />
          <text x="28" y="85" fill="var(--metal-text-primary)" font-size="13" font-weight="560">Client</text>
          <text x="28" y="104" fill="var(--metal-text-tertiary)" font-size="11.5">Initiates request</text>
          <rect x="540" y="58" width="170" height="64" rx="10" fill="var(--metal-bg-accent-secondary)" stroke="var(--metal-blue-0)" stroke-width="1" />
          <text x="554" y="85" fill="var(--metal-text-primary)" font-size="13" font-weight="560">Target state</text>
          <text x="554" y="104" fill="var(--metal-text-tertiary)" font-size="11.5">Settled outcome</text>
        </svg>

        <div class="fig-foot">
          <span class="fig-status">Summary of the active state</span>
          <span class="fig-step">1 of 1</span>
        </div>
      </figure>
    </section>
  </main>

  <footer>
    <div class="footer-meta">
      <span class="tabular">11 December 2026</span>
      <span class="footer-links">
        <a href="https://github.com/zeronsh/zeron" target="_blank" rel="noopener noreferrer">zeronsh/zeron</a>
      </span>
    </div>

    <details class="agent-box">
      <summary>
        <span>Raw data and agent context</span>
        <span>Expand</span>
      </summary>
      <div class="agent-body">
        <div class="agent-bar">
          <button type="button" class="metal-button" data-copy-target="agentJson">Copy JSON</button>
        </div>
        <pre class="agent-json" id="agentJson">{
  "title": "Outcome-focused statement title",
  "date": "2026-12-11"
}</pre>
      </div>
    </details>
  </footer>

  <script src="https://pages.zeron.sh/kit/v2/zeron-page.js"></script>
</body>
</html>
`;

export const ZERON_PAGE_GUIDE_MD = `# Zeron Pages Authoring and Design Guide (Kit v2)

Build Zeron Admin Pages (\`publish_page\`) a teammate can understand in **5 seconds on glance** and finish in **under 30 seconds**. Pages view inside \`admin.zeron.sh/pages/<slug>\` (private by default) and can be shared on \`pages.zeron.sh/<slug>\` when switched to \`public\`.

## Workflow
1. Call \`get_pages_guide\` once per session (you have it now).
2. Load the hosted Kit v2 assets:
   - CSS: \`https://pages.zeron.sh/kit/v2/zeron-page.css\`
   - JS: \`https://pages.zeron.sh/kit/v2/zeron-page.js\`
3. For real product screenshots or clips, capture at **2x to 3x Retina lossless PNG** (never blurry 1x screenshots or lossy JPEG/WebP), upload both dark and light variants via \`upload_page_asset\`, and embed flush in \`.figure-out.product-stage\` with \`data-theme-src-dark\` and \`data-theme-src-light\`.
4. Before publishing, run the QA checklist below (JS syntax, hygiene, and dark/light rendered screenshots).
5. Call \`publish_page\` with \`title\`, \`html\`, optional \`slug\`, \`description\`, \`note\`, and \`visibility\` (defaults to \`"private"\`). Check the returned \`warnings\` array and fix any reported issues.

## 1. Story structure (top to bottom)
1. **Hero (\`620px\` column on \`.hero-band\`, NO bottom border line):**
   - **H1 statement title** (sentence case, no \`?\`): state the outcome or proposal directly.
   - **2-sentence lede** (\`.hero-lede\`): what changed, why it matters, and what is ready.
   - **Reading time only** (\`.read-time\`, e.g. \`30 sec read\`). **Zero metadata slop above or inside the hero** (no dates, tags, eyebrows, "Zeron Admin" kickers, or pill bars). Dates and repo/PR links live quietly in \`<footer>\`.
2. **2 to 3 tight sections (\`620px\` prose + \`780px\` breakout \`.figure-out\` stages):**
   - **Tight prose budget (<=450 words total across the whole page):** each section gets one short sentence-case \`<h2>\` plus 2 to 3 crisp sentences. Let the visual stage carry the details.
   - Every \`.figure-out\` must be a real visual or interactive stage (animated SVG spatial state machine, proportional chart, or Retina product capture), never a static grid of text cards.
3. **Quiet \`<footer>\` + collapsed \`details.agent-box\`:**
   - One-line \`.footer-meta\` row: date formatted \`11 December 2026\` + relevant links. Keep generous bottom padding (Kit v2 sets \`72px\` on \`footer\`).
   - One collapsed \`<details class="agent-box">\` (\`Raw data and agent context\`) with a \`Copy JSON\` button (\`data-copy-target="agentJson"\`) holding exact metrics, symbols, and repo links for downstream agents.

## 2. Visual system (Air x Metal)
- **Single font everywhere:** Load \`Inter\` variable (\`opsz,wght@14..32,300..650\`) once and use it across prose, headings, controls, SVG \`<text>\`, code, and footer. **Never put \`tabular-nums\` on \`body\` or prose** (it spaces out hyphens in Inter); restrict it to \`.tabular\`, tables, counters, and dates.
- **True Metal neutral surfaces:** Light mode uses \`#fcfcfc / #ffffff / #f5f5f5\` with \`#1c1c1c\` ink; dark mode uses \`#0e0e0e / #141414 / #181818 / #1f1f1f\` with \`#f5f5f5\` ink and **zero drop shadows**.
- **Color restraint:** Neutral borders/fills on every resting node. Highlight **at most one active or final outcome node** with \`--metal-blue-0\` or \`--metal-green-1\`. Never light up a chain of 3+ boxes in green at rest, and never use resting red borders.
- **No duplicate chrome or theme toggle:** Both \`admin.zeron.sh\` and \`pages.zeron.sh\` provide shell chrome and a theme switch that syncs \`html[data-theme]\` via \`zeron-page-theme\` postMessage (handled automatically by \`kit/v2/zeron-page.js\`). Never add a "Zeron Admin" header or an in-page light/dark toggle button.
- **Far-left precision tick nav:** Include \`<nav class="tick-nav" aria-label="Page sections"></nav>\`; Kit v2 JS populates ticks with \`5px\` minor hairlines from \`header[id], section[id]\` and reveals labels on hover only.

## 3. Hard anti-slop rules
- **Max 1 container depth (no card-in-card):** \`.figure-out\` is the only outer stage. Inside it, separate areas with space, tonal contrast, and single hairlines (\`1px solid var(--metal-border-tertiary)\`). Use direct child selectors (\`>\`) for column dividers (\`.scope-strip > .scope-col + .scope-col\`).
- **Spatial state machines over dead diagrams:** Explain systems, caching, protocols, and handoffs with animated packets travelling strictly along orthogonal wire tracks (never colliding with text labels). Explain metrics with proportional or explicitly log-scaled bars where every bar in a chart shares one unit.
- **Animation and Stageshow annotations:**
  - Trigger stage animations once on scroll via \`window.ZeronPage.observeStage(el, fn)\` (\`IntersectionObserver\`, \`threshold: 0.45\`).
  - Include an icon-only Replay button (\`.redo-btn\` with \`15x15\` clockwise arrow SVG) on every animated figure, and cancel in-flight timers when the user toggles a \`.metal-switcher\`.
  - Stageshow callouts use a \`1px\` \`--anno-line\` hairline + \`r="2.5"\` endpoint dot with >=12px clearance from surrounding elements and zero glow.
  - Honor \`prefers-reduced-motion: reduce\` by landing immediately in the final readable state.
- **Copy rules:** Sentence case everywhere (no all caps). **Zero em dashes**, **zero emojis**, **no \`?\` in titles**, no trailing periods on short labels, and zero meta/tutorial filler ("Click to explore", "Hover to inspect"). Never embed \`admin.zeron.sh\` URLs inside a page that might later be made public.

## 4. Sandbox, CSP, and pre-publish QA
Pages render inside a sandboxed iframe (\`sandbox="allow-scripts allow-popups allow-popups-to-escape-sandbox"\`) with \`connect-src 'none'\` (inline all data; no runtime \`fetch\`, XHR, or WebSockets). Allowed CDNs: \`https://pages.zeron.sh\`, \`https://cdnjs.cloudflare.com\`, \`https://unpkg.com\`, \`https://cdn.jsdelivr.net\`, \`https://fonts.googleapis.com\`, \`https://fonts.gstatic.com\`.

Before calling \`publish_page\`:
1. Validate any inline \`<script>\` with \`node\` and confirm valid JSON inside \`#agentJson\`, prose <=450 words, and zero em dashes.
2. When a headless browser or Playwright is available, capture and visually inspect both **Dark** and **Light** screenshots after scrolling through every figure so animations settle. Check for clipped footers, overlapping SVG labels/dots, spaced hyphens, wrapped headers, and contrast in both themes.
`;

export interface PageLintWarning {
  readonly code: string;
  readonly message: string;
}

/**
 * Fast, advisory HTML quality checks returned alongside `publish_page` results
 * so agents immediately catch common craft regressions without blocking publish.
 */
export const lintPageHtml = (html: string): PageLintWarning[] => {
  const warnings: PageLintWarning[] = [];
  const withoutStyleAndScript = html
    .replace(/<style\b[^>]*>[\s\S]*?<\/style>/gi, " ")
    .replace(/<script\b[^>]*>[\s\S]*?<\/script>/gi, " ");
  const withoutDetails = withoutStyleAndScript.replace(/<details\b[^>]*>[\s\S]*?<\/details>/gi, " ");

  // 1. Em dashes in rendered text
  if (/\u2014|&mdash;|&#8212;|&#x2014;/i.test(withoutDetails)) {
    warnings.push({
      code: "em-dash",
      message: "Found an em dash in rendered copy. Replace em dashes with colons, commas, parentheses, or periods."
    });
  }

  // 2. Prose word budget (h1, h2, p outside <details>)
  const proseChunks: string[] = [];
  for (const match of withoutDetails.matchAll(/<(h1|h2|p)\b[^>]*>([\s\S]*?)<\/\1>/gi)) {
    proseChunks.push(match[2].replace(/<[^>]+>/g, " ").replace(/\s+/g, " ").trim());
  }
  const proseWords = proseChunks.join(" ").split(/\s+/).filter(Boolean).length;
  if (proseWords > 500) {
    warnings.push({
      code: "prose-word-budget",
      message: `Prose word count is ${proseWords} (recommended <=450). Tighten prose and let visual stages carry details.`
    });
  }

  // 3. Question marks in H1/H2 headings
  for (const match of withoutDetails.matchAll(/<(h1|h2)\b[^>]*>([\s\S]*?)<\/\1>/gi)) {
    const text = match[2].replace(/<[^>]+>/g, " ").trim();
    if (text.includes("?")) {
      warnings.push({
        code: "question-in-heading",
        message: `Heading "${text.slice(0, 60)}" contains "?". State the outcome or finding directly.`
      });
      break;
    }
  }

  // 4. tabular-nums leaked onto body or :root
  for (const match of html.matchAll(/<style\b[^>]*>([\s\S]*?)<\/style>/gi)) {
    const css = match[1];
    if (/(?:^|[}\s,])(?:body|:root)\s*\{[^}]*tabular-nums/i.test(css)) {
      warnings.push({
        code: "tabular-nums-on-body",
        message: "Avoid font-variant-numeric: tabular-nums on body/:root (it spaces out hyphens in Inter prose); scope it to .tabular, counters, and tables."
      });
      break;
    }
  }

  // 5. Embedded admin.zeron.sh links
  if (/https?:\/\/admin\.zeron\.sh/i.test(withoutDetails)) {
    warnings.push({
      code: "admin-url-embedded",
      message: "Avoid embedding admin.zeron.sh URLs inside page HTML in case the page is later shared publicly."
    });
  }

  // 6. Legacy kit/v1 reference
  if (/\/kit\/v1\/zeron-page\.(?:css|js)/i.test(html)) {
    warnings.push({
      code: "legacy-kit-v1",
      message: "Page references /kit/v1/. Prefer /kit/v2/zeron-page.css and /kit/v2/zeron-page.js for Air x Metal styling and host theme sync."
    });
  }

  // 7. Missing collapsed agent context on non-trivial pages
  if (html.length > 1800 && !/<details\b/i.test(withoutStyleAndScript)) {
    warnings.push({
      code: "missing-agent-context",
      message: "Add a collapsed <details class=\"agent-box\"> footer block with structured JSON so downstream agents can read exact metrics."
    });
  }

  return warnings;
};

const KIT_V1_FILES: Record<string, { contentType: string; body: string }> = {
  "zeron-page.css": {
    contentType: "text/css; charset=utf-8",
    body: ZERON_PAGE_V1_CSS
  },
  "zeron-page.js": {
    contentType: "application/javascript; charset=utf-8",
    body: ZERON_PAGE_V1_JS
  },
  "base.html": {
    contentType: "text/html; charset=utf-8",
    body: ZERON_PAGE_V1_BASE_HTML
  },
  "guide.md": {
    contentType: "text/markdown; charset=utf-8",
    body: ZERON_PAGE_V1_GUIDE_MD
  }
};

const KIT_V2_FILES: Record<string, { contentType: string; body: string }> = {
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

const KIT_VERSIONS: Record<string, Record<string, { contentType: string; body: string }>> = {
  v1: KIT_V1_FILES,
  v2: KIT_V2_FILES
};

/** Serve `/kit/<version>/<file>` (public pages host) or `/pages-kit/<version>/<file>` (admin host). */
export const servePagesKit = (pathname: string, method: string): Response | undefined => {
  const match = pathname.match(/^\/(?:kit|pages-kit)\/(v1|v2)\/([^/]+)$/);
  if (!match) return undefined;

  if (method !== "GET" && method !== "HEAD") {
    return new Response("Method Not Allowed", { status: 405, headers: { allow: "GET, HEAD" } });
  }

  const asset = KIT_VERSIONS[match[1]]?.[match[2]];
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
