// Design Lab DOM bridge: runs in a web page (Zeron browser node, the opt-in
// extension or the capture CLI). Inspect, measure, capture to editable layers,
// screenshots, agent actions and a design overlay for comparison.
// Every call takes one JSON-able object and returns JSON-able data:
//   window.__zeronDom.call({ fn: "inspect", selector: "#hero" })
// Long calls (pick, capture with images, screenshot) return promises; their
// results and picker events are posted to window.zgx.postMessage when present
// and queued for take(nonce) polling.
// Page content is untrusted: values are bounded, secrets scrubbed, password
// and hidden fields never read, synthetic input never picks.
(() => {
  'use strict';
  const VERSION = 3;
  if (window.__zeronDom && window.__zeronDom.version >= VERSION) return;

  const FORMAT = 'zeron-dom-capture/1';
  const LIMITS = { nodes: 4000, maxNodes: 12000, text: 4000, svg: 262144, image: 4 << 20, images: 24 << 20, assets: 400, queue: 64, words: 1500 };
  const SKIP = new Set(['script', 'style', 'link', 'meta', 'head', 'noscript', 'template', 'title', 'base']);
  const RASTER = new Set(['canvas', 'video', 'iframe', 'object', 'embed']);
  const SECRET = /pass|secret|token|api[-_]?key|auth|session|csrf|nonce|signature|credential|otp|card|cvv|ssn/i;
  const SECRET_PARAM = /pass|secret|token|key|auth|session|csrf|sig|code|state|credential|jwt|ticket/i;
  const OPAQUE = /^(?:eyJ[\w-]+\.[\w-]+\.[\w-]*|[A-Za-z0-9+/_=-]{40,})$/;
  const COLORS = { margin: '#e7891866', border: '#f5c34266', padding: '#45a32766', content: '#3b82f655', gap: '#b03ddb55', measure: '#f43f5e' };

  // ── small helpers ────────────────────────────────────────────────────────
  const r2 = (n) => Math.round(n * 100) / 100;
  const px = (v) => parseFloat(v || '') || 0;
  const clip = (s, n) => (s.length > n ? s.slice(0, n - 1) + '…' : s);
  const squash = (s) => (s || '').replace(/\s+/g, ' ').trim();
  const esc = (s) => (window.CSS && CSS.escape ? CSS.escape(s) : String(s).replace(/[^\w-]/g, '\\$&'));
  const finite = (n) => typeof n === 'number' && isFinite(n);
  const scrubParams = (params) => {
    let changed = false;
    for (const key of [...params.keys()]) {
      if (SECRET_PARAM.test(key) || OPAQUE.test(params.get(key) || '')) { params.set(key, 'redacted'); changed = true; }
    }
    return changed;
  };
  const scrubUrl = (value) => {
    let url;
    try { url = new URL(value, location.href); } catch (e) { return ''; }
    if (url.protocol === 'data:' || url.protocol === 'blob:') return url.protocol;
    if (!/^(https?|wss?|file):$/.test(url.protocol)) return '';
    url.username = ''; url.password = '';
    scrubParams(url.searchParams);
    if (url.hash.includes('=')) {
      const params = new URLSearchParams(url.hash.slice(1));
      if (scrubParams(params)) url.hash = params.toString();
    }
    return clip(url.href, 2048);
  };

  // Stable refs for this page load: a WeakMap and weak references.
  const refs = new WeakMap();
  const byRef = new Map();
  let refSeq = 0;
  const refOf = (el) => {
    let id = refs.get(el);
    if (!id) {
      id = 'd' + (++refSeq).toString(36);
      refs.set(el, id);
      byRef.set(id, typeof WeakRef === 'function' ? new WeakRef(el) : { deref: () => el });
    }
    return id;
  };
  const unique = (sel) => { try { return document.querySelectorAll(sel).length === 1; } catch (e) { return false; } };
  const selectorOf = (el) => {
    if (!(el instanceof Element)) return '';
    if (el.id && !OPAQUE.test(el.id) && unique('#' + esc(el.id))) return '#' + esc(el.id);
    const parts = [];
    for (let node = el; node && node.nodeType === 1 && node !== document.documentElement; node = node.parentElement) {
      if (node !== el && node.id && !OPAQUE.test(node.id) && unique('#' + esc(node.id))) { parts.unshift('#' + esc(node.id)); break; }
      let part = node.tagName.toLowerCase();
      const parent = node.parentElement;
      if (parent) {
        const same = [...parent.children].filter((c) => c.tagName === node.tagName);
        if (same.length > 1) part += ':nth-of-type(' + (same.indexOf(node) + 1) + ')';
      }
      parts.unshift(part);
      if (parts.length > 12) break;
    }
    return parts.join(' > ');
  };
  const describe = (el) => {
    let out = el.tagName.toLowerCase();
    if (el.id && !OPAQUE.test(el.id)) out += '#' + el.id;
    for (const c of [...el.classList].slice(0, 3)) out += '.' + c;
    return clip(out, 120);
  };
  const resolve = (a) => {
    a = a || {};
    if (a.ref) {
      const w = byRef.get(String(a.ref));
      const el = w && w.deref();
      if (el && el.isConnected) return el;
    }
    if (a.selector) {
      try { const el = document.querySelector(String(a.selector)); if (el) return el; } catch (e) { throw new Error('Invalid selector'); }
    }
    if (a.text) {
      const want = squash(String(a.text)).toLowerCase();
      const walker = document.createTreeWalker(document.body || document.documentElement, NodeFilter.SHOW_ELEMENT);
      let best = null;
      for (let n = walker.currentNode; n; n = walker.nextNode()) {
        if (!visible(n)) continue;
        const t = squash(n.innerText || '').toLowerCase();
        if (t === want) best = n; // deepest exact match wins
      }
      if (best) return best;
    }
    if (finite(a.x) && finite(a.y)) {
      const el = document.elementFromPoint(a.x, a.y);
      if (el && !(host && host.contains(el))) return el;
    }
    return null;
  };
  const visible = (el) => {
    const cs = getComputedStyle(el);
    if (cs.display === 'none' || cs.visibility === 'hidden' || cs.visibility === 'collapse' || px(cs.opacity) === 0 && cs.opacity !== '') return false;
    const r = el.getBoundingClientRect();
    return r.width > 0 || r.height > 0;
  };

  // Any CSS colour to #RRGGBB or #RRGGBBAA; null when fully transparent.
  let colorCtx = null;
  const colorCache = new Map();
  const hex2 = (n) => Math.max(0, Math.min(255, Math.round(n))).toString(16).padStart(2, '0').toUpperCase();
  const color = (c) => {
    if (!c || c === 'transparent' || c === 'none' || c === 'currentcolor') return null;
    if (colorCache.has(c)) return colorCache.get(c);
    let r, g, b, a = 1;
    const m = /^rgba?\(\s*([\d.]+)[,\s]+([\d.]+)[,\s]+([\d.]+)(?:\s*[,/]\s*([\d.]+)(%?))?\s*\)$/.exec(c);
    if (m) {
      r = +m[1]; g = +m[2]; b = +m[3];
      if (m[4] !== undefined) a = m[5] ? +m[4] / 100 : +m[4];
    } else {
      if (window.CSS && CSS.supports && !CSS.supports('color', c)) { colorCache.set(c, null); return null; }
      try {
        if (!colorCtx) {
          const cv = document.createElement('canvas'); cv.width = cv.height = 1;
          colorCtx = cv.getContext('2d', { willReadFrequently: true });
        }
        colorCtx.clearRect(0, 0, 1, 1);
        colorCtx.fillStyle = '#000';
        colorCtx.fillStyle = c;
        colorCtx.fillRect(0, 0, 1, 1);
        const d = colorCtx.getImageData(0, 0, 1, 1).data;
        r = d[0]; g = d[1]; b = d[2]; a = d[3] / 255;
      } catch (e) { colorCache.set(c, null); return null; }
    }
    const out = a <= 0.002 ? null : '#' + hex2(r) + hex2(g) + hex2(b) + (a < 0.998 ? hex2(a * 255) : '');
    if (colorCache.size < 4096) colorCache.set(c, out);
    return out;
  };

  // Split at top-level commas (outside parentheses).
  const splitTop = (s, sep = ',') => {
    const out = []; let depth = 0, cur = '';
    for (const ch of s) {
      if (ch === '(') depth++;
      else if (ch === ')') depth--;
      if (ch === sep && depth === 0) { out.push(cur.trim()); cur = ''; } else cur += ch;
    }
    if (cur.trim()) out.push(cur.trim());
    return out;
  };
  const splitSpace = (s) => splitTop(s, ' ').filter(Boolean);
  const urlOf = (s) => { const m = /url\(\s*(['"]?)(.*?)\1\s*\)/.exec(s || ''); return m ? m[2] : null; };

  const SIDE_ANGLE = { 'to top': 0, 'to right': 90, 'to bottom': 180, 'to left': 270, 'to top right': 45, 'to right top': 45,
    'to bottom right': 135, 'to right bottom': 135, 'to bottom left': 225, 'to left bottom': 225, 'to top left': 315, 'to left top': 315 };
  const angleOf = (s) => {
    const m = /^(-?[\d.]+)(deg|rad|turn|grad)$/.exec(s);
    if (!m) return null;
    const v = +m[1];
    return m[2] === 'deg' ? v : m[2] === 'rad' ? v * 180 / Math.PI : m[2] === 'turn' ? v * 360 : v * 0.9;
  };
  // A CSS gradient to { type, gradientType, angle, colors: [{ color, position }] }.
  const gradient = (s) => {
    const m = /^(repeating-)?(linear|radial|conic)-gradient\((.*)\)$/s.exec(s.trim());
    if (!m) return null;
    const kind = m[2];
    const args = splitTop(m[3]);
    let angle = kind === 'linear' ? 180 : 0, center = { x: 0.5, y: 0.5 };
    const first = args[0] || '';
    const looksStop = color(splitSpace(first)[0]) !== null || /^(rgb|hsl|oklch|oklab|lab|lch|color|#)/.test(first);
    if (!looksStop) {
      args.shift();
      if (kind === 'linear') {
        angle = SIDE_ANGLE[first] ?? angleOf(first) ?? 180;
      } else {
        const fromM = /from\s+([^\s]+)/.exec(first);
        if (fromM) angle = angleOf(fromM[1]) ?? 0;
        const atM = /at\s+([\d.]+)%\s+([\d.]+)%/.exec(first);
        if (atM) center = { x: +atM[1] / 100, y: +atM[2] / 100 };
      }
    }
    const stops = [];
    for (const arg of args) {
      const parts = splitSpace(arg);
      const c = color(parts[0]);
      const positions = parts.slice(1).map((p) => (p.endsWith('%') ? px(p) / 100 : (angleOf(p) !== null ? angleOf(p) / 360 : null)));
      if (parts.length && (c !== null || parts[0] === 'transparent')) {
        const col = c || '#00000000';
        if (positions.length === 0) stops.push({ color: col, position: null });
        for (const p of positions) stops.push({ color: col, position: p });
      }
    }
    if (stops.length < 1) return null;
    // Even spacing for missing positions, as CSS does.
    if (stops[0].position === null) stops[0].position = 0;
    if (stops[stops.length - 1].position === null) stops[stops.length - 1].position = 1;
    for (let i = 1; i < stops.length; i++) {
      if (stops[i].position !== null) continue;
      let j = i; while (stops[j].position === null) j++;
      const a = stops[i - 1].position, b = stops[j].position;
      for (let k = i; k < j; k++) stops[k].position = r2(a + (b - a) * (k - i + 1) / (j - i + 1));
    }
    return { type: 'gradient', gradientType: kind === 'conic' ? 'angular' : kind, angle: r2(angle), center, colors: stops.map((s2) => ({ color: s2.color, position: r2(Math.max(0, Math.min(1, s2.position))) })) };
  };
  const shadows = (s, text) => {
    if (!s || s === 'none') return [];
    const out = [];
    for (const part of splitTop(s)) {
      const tokens = splitSpace(part);
      let inset = false, col = null; const nums = [];
      for (const t of tokens) {
        if (t === 'inset') inset = true;
        else if (/^-?[\d.]+(px)?$/.test(t)) nums.push(px(t));
        else col = color(t);
      }
      if (!col || nums.length < 2) continue;
      out.push({ x: nums[0], y: nums[1], blur: nums[2] || 0, spread: text ? 0 : (nums[3] || 0), color: col, inset });
    }
    return out;
  };
  const blurOf = (f) => { const m = /blur\(([\d.]+)px\)/.exec(f || ''); return m ? +m[1] : 0; };

  // Framework component names from dev builds (React fiber, Vue, Svelte).
  const isUserName = (n) => typeof n === 'string' && n.length > 1 && n[0] === n[0].toUpperCase() && n[0] !== n[0].toLowerCase()
    && !/(Provider|Context)$/.test(n) && !/^(Suspense|Fragment|StrictMode|Profiler|SuspenseList|Anonymous)$/.test(n);
  const fiberName = (t) => {
    if (typeof t === 'function') return isUserName(t.displayName) ? t.displayName : isUserName(t.name) ? t.name : null;
    if (t && typeof t === 'object') {
      if (isUserName(t.displayName)) return t.displayName;
      const inner = t.render || t.type;
      if (typeof inner === 'function') return fiberName(inner);
    }
    return null;
  };
  const componentCache = new WeakMap();
  const componentOf = (el) => {
    if (componentCache.has(el)) return componentCache.get(el);
    let name = null;
    try {
      const key = Object.keys(el).find((k) => k.startsWith('__reactFiber$') || k.startsWith('__reactInternalInstance$'));
      if (key) {
        let f = el[key];
        for (let d = 0; f && d < 60 && !name; d++) { name = fiberName(f.elementType || f.type); f = f.return; }
      }
      for (let e = el; e && !name; e = e.parentElement) {
        const comp = e.__vueParentComponent;
        if (comp) { for (let c = comp; c && !name; c = c.parent) { const n = c.type && (c.type.__name || c.type.name); if (isUserName(n)) name = n; } break; }
      }
      for (let e = el; e && !name; e = e.parentElement) {
        const meta = e.__svelte_meta;
        if (meta) { for (let m = meta.parent; m && !name; m = m.parent) if (isUserName(m.componentTag)) name = m.componentTag; break; }
      }
    } catch (e) { name = null; }
    componentCache.set(el, name);
    return name;
  };
  const componentBoundary = (el) => {
    const n = componentOf(el);
    if (!n) return null;
    return el.parentElement && componentOf(el.parentElement) === n ? null : n;
  };

  // ── inspect: what the inspector panel shows ──────────────────────────────
  // url(...) inside CSS values (background-image, mask, cursor) loses its secrets too.
  const scrubCss = (v) => String(v).replace(/url\((['"]?)(.*?)\1\)/g, (m, q, u) => `url("${scrubUrl(u)}")`);
  const COPY_KEYS = ['display', 'position', 'top', 'right', 'bottom', 'left', 'z-index', 'width', 'height', 'min-width', 'max-width',
    'margin', 'padding', 'box-sizing', 'flex-direction', 'flex-wrap', 'justify-content', 'align-items', 'align-self', 'gap', 'flex',
    'grid-template-columns', 'grid-template-rows', 'font-family', 'font-size', 'font-weight', 'font-style', 'line-height',
    'letter-spacing', 'text-align', 'text-transform', 'text-decoration-line', 'white-space', 'color', 'background-color',
    'background-image', 'border', 'border-top', 'border-right', 'border-bottom', 'border-left', 'border-radius', 'outline',
    'box-shadow', 'text-shadow', 'opacity', 'transform', 'filter', 'backdrop-filter', 'mix-blend-mode', 'overflow', 'object-fit', 'cursor'];
  const DEFAULTS = new Set(['none', 'normal', 'auto', '0px', '0px 0px', 'rgba(0, 0, 0, 0)', 'static', 'visible', '1', 'start',
    '0px none rgb(0, 0, 0)', 'content-box', 'nowrap', 'row', 'stretch', 'baseline', '0 1 auto', 'medium none', '0px 0px 0px 0px']);
  const sides = (cs, prop) => ['top', 'right', 'bottom', 'left'].map((s) => r2(px(cs.getPropertyValue(prop.replace('%', s)))));
  const inspect = (el) => {
    const cs = getComputedStyle(el);
    const r = el.getBoundingClientRect();
    const margin = sides(cs, 'margin-%'), padding = sides(cs, 'padding-%'), border = sides(cs, 'border-%-width');
    const content = { width: r2(r.width - padding[1] - padding[3] - border[1] - border[3]), height: r2(r.height - padding[0] - padding[2] - border[0] - border[2]) };
    const copied = [];
    for (const k of COPY_KEYS) {
      const v = cs.getPropertyValue(k);
      if (!v || DEFAULTS.has(v)) continue;
      if (k.startsWith('border-') && k !== 'border-radius' && cs.getPropertyValue('border') === v) continue;
      copied.push(k + ': ' + clip(scrubCss(v), 300) + ';');
    }
    const font = cs.fontFamily.split(',')[0].replace(/["']/g, '').trim();
    const info = {
      ref: refOf(el), selector: selectorOf(el), element: describe(el), tag: el.tagName.toLowerCase(),
      component: componentOf(el), id: el.id && !OPAQUE.test(el.id) ? clip(el.id, 120) : null,
      classes: [...el.classList].slice(0, 24).map((c) => clip(c, 80)),
      role: el.getAttribute('role') || null, text: clip(squash(el.innerText || el.textContent || ''), 200),
      box: { x: r2(r.left + scrollX), y: r2(r.top + scrollY), width: r2(r.width), height: r2(r.height), viewportX: r2(r.left), viewportY: r2(r.top), margin, padding, border, content },
      typography: { family: clip(cs.fontFamily, 200), primary: font, size: cs.fontSize, weight: cs.fontWeight, style: cs.fontStyle,
        lineHeight: cs.lineHeight, letterSpacing: cs.letterSpacing, color: color(cs.color), align: cs.textAlign, transform: cs.textTransform,
        decoration: cs.textDecorationLine },
      fill: { color: color(cs.backgroundColor), image: cs.backgroundImage !== 'none' ? clip(scrubCss(cs.backgroundImage), 400) : null },
      borders: { width: border, color: ['top', 'right', 'bottom', 'left'].map((s) => color(cs.getPropertyValue('border-' + s + '-color'))),
        style: ['top', 'right', 'bottom', 'left'].map((s) => cs.getPropertyValue('border-' + s + '-style')),
        radius: [cs.borderTopLeftRadius, cs.borderTopRightRadius, cs.borderBottomRightRadius, cs.borderBottomLeftRadius].map(px) },
      shadow: shadows(cs.boxShadow), opacity: r2(px(cs.opacity === '' ? '1' : cs.opacity)),
      layout: { display: cs.display, position: cs.position, direction: cs.flexDirection, wrap: cs.flexWrap, justify: cs.justifyContent,
        align: cs.alignItems, gap: cs.gap, columns: cs.gridTemplateColumns !== 'none' ? clip(cs.gridTemplateColumns, 200) : null, overflow: cs.overflow, zIndex: cs.zIndex },
      transform: cs.transform !== 'none' ? cs.transform : null,
      css: copied.join('\n'),
      url: scrubUrl(location.href),
    };
    return info;
  };

  // ── measure: distances between two elements (Figma's Alt hover) ─────────
  const measureRects = (a, b) => {
    const inside = b.left <= a.left && b.right >= a.right && b.top <= a.top && b.bottom >= a.bottom;
    const contains = a.left <= b.left && a.right >= b.right && a.top <= b.top && a.bottom >= b.bottom;
    const lines = [];
    const add = (x1, y1, x2, y2, value) => { if (value > 0.01) lines.push({ x1: r2(x1), y1: r2(y1), x2: r2(x2), y2: r2(y2), value: r2(value) }); };
    if (inside || contains) {
      const [o, i] = inside ? [b, a] : [a, b];
      const cx = (i.left + i.right) / 2, cy = (i.top + i.bottom) / 2;
      add(cx, o.top, cx, i.top, i.top - o.top);
      add(i.right, cy, o.right, cy, o.right - i.right);
      add(cx, i.bottom, cx, o.bottom, o.bottom - i.bottom);
      add(o.left, cy, i.left, cy, i.left - o.left);
      return { relation: inside ? 'inside' : 'contains', top: r2(i.top - o.top), right: r2(o.right - i.right), bottom: r2(o.bottom - i.bottom), left: r2(i.left - o.left), lines };
    }
    let h = 0, v = 0;
    const midY = (Math.max(a.top, b.top) + Math.min(a.bottom, b.bottom)) / 2;
    const midX = (Math.max(a.left, b.left) + Math.min(a.right, b.right)) / 2;
    const yOverlap = Math.min(a.bottom, b.bottom) > Math.max(a.top, b.top);
    const xOverlap = Math.min(a.right, b.right) > Math.max(a.left, b.left);
    if (b.left >= a.right) { h = b.left - a.right; add(a.right, yOverlap ? midY : (a.top + a.bottom) / 2, b.left, yOverlap ? midY : (a.top + a.bottom) / 2, h); }
    else if (a.left >= b.right) { h = a.left - b.right; add(b.right, yOverlap ? midY : (a.top + a.bottom) / 2, a.left, yOverlap ? midY : (a.top + a.bottom) / 2, h); }
    if (b.top >= a.bottom) { v = b.top - a.bottom; add(xOverlap ? midX : (a.left + a.right) / 2, a.bottom, xOverlap ? midX : (a.left + a.right) / 2, b.top, v); }
    else if (a.top >= b.bottom) { v = a.top - b.bottom; add(xOverlap ? midX : (a.left + a.right) / 2, b.bottom, xOverlap ? midX : (a.left + a.right) / 2, a.top, v); }
    return { relation: xOverlap || yOverlap ? 'beside' : 'apart', horizontal: r2(h), vertical: r2(v), lines };
  };
  const rectOf = (el) => { const r = el.getBoundingClientRect(); return { left: r.left, top: r.top, right: r.right, bottom: r.bottom }; };

  // ── capture: the DOM as a layer tree (zeron-dom-capture/1) ───────────────
  const isInline = (el, cs) => {
    if (cs.display !== 'inline' && cs.display !== 'contents') return false;
    if (['img', 'svg', 'input', 'textarea', 'select', 'button', 'video', 'canvas', 'iframe'].includes(el.tagName.toLowerCase())) return false;
    return !hasPaint(cs, el);
  };
  const hasPaint = (cs) => color(cs.backgroundColor) !== null || cs.backgroundImage !== 'none'
    || ['top', 'right', 'bottom', 'left'].some((s) => px(cs.getPropertyValue('border-' + s + '-width')) > 0 && cs.getPropertyValue('border-' + s + '-style') !== 'none' && color(cs.getPropertyValue('border-' + s + '-color')))
    || cs.boxShadow !== 'none' || (cs.outlineStyle !== 'none' && px(cs.outlineWidth) > 0);
  const fontOf = (cs) => {
    const lh = cs.lineHeight === 'normal' ? null : px(cs.lineHeight);
    const deco = cs.textDecorationLine || cs.textDecoration || '';
    return {
      family: clip(cs.fontFamily, 300), size: r2(px(cs.fontSize)), weight: parseInt(cs.fontWeight, 10) || 400,
      style: cs.fontStyle === 'normal' ? undefined : cs.fontStyle, lineHeight: lh ? r2(lh) : undefined,
      letterSpacing: cs.letterSpacing === 'normal' ? undefined : r2(px(cs.letterSpacing)),
      color: color(cs.webkitTextFillColor && cs.webkitTextFillColor !== cs.color && color(cs.webkitTextFillColor) ? cs.webkitTextFillColor : cs.color),
      align: cs.textAlign === 'start' ? 'left' : cs.textAlign === 'end' ? 'right' : cs.textAlign,
      underline: deco.includes('underline') || undefined, strike: deco.includes('line-through') || undefined,
      shadow: shadows(cs.textShadow, true)[0],
    };
  };
  const sameFont = (a, b) => a.family === b.family && a.size === b.size && a.weight === b.weight && a.color === b.color && a.style === b.style
    && a.letterSpacing === b.letterSpacing && !!a.underline === !!b.underline;
  const transformText = (s, t) => (t === 'uppercase' ? s.toUpperCase() : t === 'lowercase' ? s.toLowerCase()
    : t === 'capitalize' ? s.replace(/(^|\s)(\S)/g, (m, a, b) => a + b.toUpperCase()) : s);
  const collapse = (s, ws) => (/pre/.test(ws) ? s.replace(/\r\n?/g, '\n') : s.replace(/[ \t\n\r\f]+/g, ' '));

  const textRect = (node) => {
    const range = document.createRange();
    range.selectNodeContents(node);
    const rects = [...range.getClientRects()].filter((r) => r.width > 0 && r.height > 0);
    if (!rects.length) return null;
    let l = Infinity, t = Infinity, rr = -Infinity, b = -Infinity; const tops = new Set();
    for (const r of rects) { l = Math.min(l, r.left); t = Math.min(t, r.top); rr = Math.max(rr, r.right); b = Math.max(b, r.bottom); tops.add(Math.round(r.top)); }
    return { left: l, top: t, right: rr, bottom: b, lines: tops.size };
  };
  // A wrapped text node in a mixed-style paragraph, split by line.
  const lineSplit = (node) => {
    const text = node.data; const out = [];
    const range = document.createRange();
    const re = /\S+\s*/g; let m, cur = null, words = 0;
    while ((m = re.exec(text)) && words++ < LIMITS.words) {
      range.setStart(node, m.index); range.setEnd(node, m.index + m[0].length);
      const r = [...range.getClientRects()].filter((x) => x.width > 0)[0];
      if (!r) continue;
      if (cur && Math.abs(r.top - cur.top) < r.height / 2) { cur.text += m[0]; cur.right = Math.max(cur.right, r.right); cur.bottom = Math.max(cur.bottom, r.bottom); }
      else { if (cur) out.push(cur); cur = { text: m[0], left: r.left, top: r.top, right: r.right, bottom: r.bottom }; }
    }
    if (cur) out.push(cur);
    return out;
  };

  const fieldText = (el) => {
    const tag = el.tagName.toLowerCase();
    const type = (el.getAttribute('type') || 'text').toLowerCase();
    const named = (el.name || '') + ' ' + (el.id || '') + ' ' + (el.getAttribute('autocomplete') || '');
    if (tag === 'select') { const o = el.selectedOptions && el.selectedOptions[0]; return o ? clip(squash(o.textContent), 200) : ''; }
    if (tag === 'input' && ['submit', 'button', 'reset'].includes(type)) return clip(el.value || '', 200);
    if (type === 'password' || type === 'hidden' || SECRET.test(named)) return el.placeholder ? clip(el.placeholder, 200) : '';
    return el.placeholder ? clip(el.placeholder, 200) : '';
  };

  // Image bytes: from a loaded element via canvas, else fetched (same origin
  // or CORS). Only PNG/JPEG/GIF/WebP and SVG markup leave; others re-encode.
  const assets = new Map(); let assetBytes = 0; let assetSeq = 0;
  const blobToDataUrl = (blob) => new Promise((res, rej) => { const fr = new FileReader(); fr.onload = () => res(fr.result); fr.onerror = rej; fr.readAsDataURL(blob); });
  const reencode = (src, w, h) => new Promise((res) => {
    const img = new Image();
    img.onload = () => {
      try {
        const cw = Math.min(img.naturalWidth || w || 1, 4096), ch = Math.min(img.naturalHeight || h || 1, 4096);
        const cv = document.createElement('canvas'); cv.width = cw; cv.height = ch;
        cv.getContext('2d').drawImage(img, 0, 0, cw, ch);
        res(cv.toDataURL('image/png'));
      } catch (e) { res(null); }
    };
    img.onerror = () => res(null);
    img.src = src;
  });
  const assetFor = async (src, opts, warn) => {
    if (!src) return null;
    if (assets.has(src)) return assets.get(src).id;
    if (assets.size >= LIMITS.assets) { warn('image limit reached; later images are placeholders'); return null; }
    let data = null, svg = null;
    try {
      if (src.startsWith('data:image/svg+xml')) {
        const comma = src.indexOf(',');
        svg = /;base64,/.test(src.slice(0, comma + 1)) ? atob(src.slice(comma + 1)) : decodeURIComponent(src.slice(comma + 1));
      } else if (src.startsWith('data:')) {
        data = src;
      } else {
        const ctrl = typeof AbortController === 'function' ? new AbortController() : null;
        const timer = ctrl && setTimeout(() => ctrl.abort(), 8000);
        const resp = await fetch(src, { credentials: 'same-origin', signal: ctrl && ctrl.signal, cache: 'force-cache' });
        if (timer) clearTimeout(timer);
        if (!resp.ok) throw new Error('HTTP ' + resp.status);
        const blob = await resp.blob();
        if (blob.size > LIMITS.image) { warn('an image over 4 MB was left out'); return null; }
        if (/svg/.test(blob.type)) svg = await blob.text(); else data = await blobToDataUrl(blob);
      }
    } catch (e) {
      // Cross-origin without CORS: draw the loaded element instead.
      if (opts && opts.el && opts.el.complete !== false) {
        try {
          const el = opts.el; const cv = document.createElement('canvas');
          cv.width = Math.min(el.naturalWidth || el.width || 1, 4096); cv.height = Math.min(el.naturalHeight || el.height || 1, 4096);
          cv.getContext('2d').drawImage(el, 0, 0, cv.width, cv.height);
          data = cv.toDataURL('image/png');
        } catch (e2) { data = null; }
      }
      if (!data && !svg) { warn('an image from another site could not be read: ' + clip(scrubUrl(src), 120)); return null; }
    }
    if (svg !== null) {
      if (svg.length > LIMITS.svg) { warn('an SVG image over 256 KB was left out'); return null; }
      const id = 'a' + (++assetSeq);
      assets.set(src, { id, svg });
      return id;
    }
    if (data && !/^data:image\/(png|jpeg|gif|webp);base64,/.test(data)) data = await reencode(data);
    if (!data) { warn('an image in an unsupported format was left out'); return null; }
    const bytes = Math.ceil((data.length - data.indexOf(',') - 1) * 3 / 4);
    if (assetBytes + bytes > LIMITS.images) { warn('images over 24 MB in total were left out'); return null; }
    assetBytes += bytes;
    const id = 'a' + (++assetSeq);
    assets.set(src, { id, data });
    return id;
  };

  const SVG_PAINT = ['fill', 'fill-opacity', 'fill-rule', 'stroke', 'stroke-opacity', 'stroke-width', 'stroke-linecap', 'stroke-linejoin',
    'stroke-dasharray', 'stop-color', 'stop-opacity', 'opacity', 'font-family', 'font-size', 'font-weight'];
  const serializeSvg = (svg, r) => {
    const clone = svg.cloneNode(true);
    const src = [svg, ...svg.querySelectorAll('*')], dst = [clone, ...clone.querySelectorAll('*')];
    for (let i = 0; i < src.length && i < dst.length; i++) {
      const cs = getComputedStyle(src[i]);
      for (const p of SVG_PAINT) {
        const v = cs.getPropertyValue(p);
        if (!v || ((p === 'fill' || p === 'stroke') && v.includes('url('))) continue;
        dst[i].setAttribute(p, (p === 'fill' || p === 'stroke' || p === 'stop-color') && v !== 'none' ? (color(v) || 'none') : v);
      }
      for (const a of [...dst[i].attributes]) if (/^on/i.test(a.name)) dst[i].removeAttribute(a.name);
    }
    // <use href="#x"> becomes the referenced content, so the markup stands alone.
    for (const use of [...clone.querySelectorAll('use')]) {
      const ref = use.getAttribute('href') || use.getAttribute('xlink:href') || '';
      if (!ref.startsWith('#')) continue;
      const target = document.getElementById(ref.slice(1));
      if (!target) continue;
      const g = document.createElementNS('http://www.w3.org/2000/svg', 'g');
      const x = px(use.getAttribute('x')), y = px(use.getAttribute('y'));
      if (x || y) g.setAttribute('transform', `translate(${x} ${y})`);
      for (const a of ['fill', 'stroke', 'color', 'opacity']) if (use.getAttribute(a)) g.setAttribute(a, use.getAttribute(a));
      const body = target.tagName.toLowerCase() === 'symbol' ? [...target.childNodes].map((n) => n.cloneNode(true)) : [target.cloneNode(true)];
      for (const n of body) g.appendChild(n);
      if (target.tagName.toLowerCase() === 'symbol' && target.getAttribute('viewBox') && !clone.getAttribute('viewBox')) clone.setAttribute('viewBox', target.getAttribute('viewBox'));
      use.replaceWith(g);
    }
    clone.setAttribute('xmlns', 'http://www.w3.org/2000/svg');
    clone.setAttribute('width', String(r2(r.width)));
    clone.setAttribute('height', String(r2(r.height)));
    if (!clone.getAttribute('viewBox')) clone.setAttribute('viewBox', `0 0 ${r2(r.width)} ${r2(r.height)}`);
    const text = new XMLSerializer().serializeToString(clone);
    return text.length > LIMITS.svg ? null : text;
  };

  const rotationOf = (cs) => {
    const t = cs.transform;
    let deg = 0;
    if (t && t !== 'none') {
      try { const m = new DOMMatrixReadOnly(t); deg = Math.atan2(m.b, m.a) * 180 / Math.PI; } catch (e) { deg = 0; }
    }
    if (cs.rotate && cs.rotate !== 'none') deg += angleOf(cs.rotate.split(' ').pop()) || 0;
    return Math.abs(deg) < 0.01 ? 0 : r2(deg);
  };

  async function capture(a) {
    a = a || {};
    const scope = ['element', 'viewport', 'page'].includes(a.scope) ? a.scope : (a.ref || a.selector ? 'element' : 'viewport');
    const maxNodes = Math.max(10, Math.min(LIMITS.maxNodes, a.maxNodes | 0 || LIMITS.nodes));
    const withImages = a.images !== false;
    const warnings = new Set();
    const warn = (m) => { if (warnings.size < 40) warnings.add(m); };
    let count = 0, truncated = false;
    const sx = scrollX, sy = scrollY;
    const vw = document.documentElement.clientWidth || innerWidth, vh = document.documentElement.clientHeight || innerHeight;
    let rootEl = document.documentElement;
    if (scope === 'element') {
      rootEl = resolve(a);
      if (!rootEl) throw new Error('Element not found');
    }
    if (scope === 'page' && a.preScroll) await preScroll();
    const cut = scope === 'viewport' ? { left: sx, top: sy, right: sx + vw, bottom: sy + vh } : null;
    const pending = [];
    const pageRect = (r) => ({ x: r2(r.left + scrollX), y: r2(r.top + scrollY), width: r2(r.width ?? (r.right - r.left)), height: r2(r.height ?? (r.bottom - r.top)) });
    const outside = (r) => cut && (r.x + r.width < cut.left || r.x > cut.right || r.y + r.height < cut.top || r.y > cut.bottom);

    const textNode = (content, font, rect, extra) => {
      count++;
      return Object.assign({ kind: 'text', text: { content: clip(content, LIMITS.text), font, lines: rect.lines || 1 }, rect: pageRect(rect) }, extra || {});
    };

    // Text inside `el` laid out inline: one layer when it shares one style,
    // else one per run and line.
    const inlineText = (el, cs, out) => {
      const runs = [];
      const walk = (n, ncs) => {
        for (const c of n.childNodes) {
          if (c.nodeType === 3) { if (c.data.trim() || (runs.length && /\s/.test(c.data))) runs.push({ node: c, cs: ncs }); }
          else if (c.nodeType === 1) {
            const tag = c.tagName.toLowerCase();
            if (tag === 'br') runs.push({ br: true });
            else if (!SKIP.has(tag)) { const ccs = getComputedStyle(c); if (ccs.display !== 'none') walk(c, ccs); }
          }
        }
      };
      walk(el, cs);
      const visibleRuns = runs.filter((r) => r.br || r.node.data.trim());
      if (!visibleRuns.length) return;
      const fonts = visibleRuns.filter((r) => !r.br).map((r) => fontOf(r.cs));
      const uniform = fonts.every((f) => sameFont(f, fonts[0]));
      const ws = cs.whiteSpace;
      if (uniform) {
        let content = '';
        for (const r of runs) content += r.br ? '\n' : transformText(collapse(r.node.data, r.cs.whiteSpace), r.cs.textTransform);
        content = /pre/.test(ws) ? content : content.replace(/ *\n */g, '\n').trim();
        const range = document.createRange(); range.selectNodeContents(el);
        const rects = [...range.getClientRects()].filter((r) => r.width > 0 && r.height > 0);
        if (!rects.length || !content) return;
        let l = Infinity, t = Infinity, rr = -Infinity, b = -Infinity; const tops = new Set();
        for (const r of rects) { l = Math.min(l, r.left); t = Math.min(t, r.top); rr = Math.max(rr, r.right); b = Math.max(b, r.bottom); tops.add(Math.round(r.top)); }
        const font = fonts[0];
        const node = textNode(content, font, { left: l, top: t, right: rr, bottom: b, width: rr - l, height: b - t, lines: tops.size }, { tag: '#text' });
        node.text.nowrap = /nowrap|pre$/.test(ws) || undefined;
        if (!outside(node.rect)) out.push(node);
        return;
      }
      for (const r of runs) {
        if (r.br || !r.node.data.trim() || count >= maxNodes) continue;
        const font = fontOf(r.cs);
        const tr = textRect(r.node);
        if (!tr) continue;
        const pieces = tr.lines > 1 ? lineSplit(r.node) : [{ text: r.node.data, left: tr.left, top: tr.top, right: tr.right, bottom: tr.bottom }];
        for (const p of pieces) {
          const content = transformText(collapse(p.text, r.cs.whiteSpace), r.cs.textTransform).trim();
          if (!content) continue;
          const node = textNode(content, font, { left: p.left, top: p.top, width: p.right - p.left, height: p.bottom - p.top, lines: 1 }, { tag: '#text' });
          node.text.nowrap = true;
          if (!outside(node.rect)) out.push(node);
        }
      }
    };

    const visit = (el, depth, inFixed) => {
      if (count >= maxNodes) { truncated = true; return null; }
      const tag = el.tagName.toLowerCase();
      if (SKIP.has(tag) || el === host) return null;
      const cs = getComputedStyle(el);
      if (cs.display === 'none') return null;
      if (cs.opacity === '0') return null;
      const br = el.getBoundingClientRect();
      const rect = pageRect(br);
      const hiddenSelf = cs.visibility === 'hidden' || cs.visibility === 'collapse';
      const clipped = /hidden|clip|scroll|auto/.test(cs.overflowX + cs.overflowY) && el !== document.documentElement && el !== document.body;
      if (clipped && (rect.width < 0.5 || rect.height < 0.5)) return null;
      if (outside(rect) && clipped) return null;
      count++;
      const node = { ref: refOf(el), tag, selector: selectorOf(el), kind: 'box', rect };
      const comp = componentBoundary(el);
      if (comp) node.component = comp;
      if (el.id && !OPAQUE.test(el.id)) node.htmlId = clip(el.id, 120);
      if (el.classList.length) node.classes = [...el.classList].slice(0, 8).map((c) => clip(c, 60));
      const style = {};
      if (!hiddenSelf) {
        const bg = color(cs.backgroundColor);
        if (bg) style.background = bg;
        const layers = [];
        if (cs.backgroundImage && cs.backgroundImage !== 'none') {
          const sizes = splitTop(cs.backgroundSize || 'auto');
          splitTop(cs.backgroundImage).forEach((part, i) => {
            const g = gradient(part);
            if (g) layers.push(g);
            else {
              const u = urlOf(part);
              if (u) {
                const sz = sizes[i] || sizes[0] || 'auto';
                const abs = new URL(u, document.baseURI).href;
                const l = { type: 'image', src: scrubUrl(abs), fit: sz === 'contain' ? 'contain' : sz === 'cover' ? 'cover' : (sz === '100% 100%' ? 'stretch' : 'cover') };
                layers.push(l);
                if (withImages) pending.push(assetFor(abs, null, warn).then((id) => { l.asset = id || undefined; }));
              }
            }
          });
        }
        if (layers.length) style.layers = layers;
        const bw = sides(cs, 'border-%-width'), bc = ['top', 'right', 'bottom', 'left'].map((s) => color(cs.getPropertyValue('border-' + s + '-color')));
        const bs = ['top', 'right', 'bottom', 'left'].map((s) => cs.getPropertyValue('border-' + s + '-style'));
        const width = bw.map((w, i) => (bs[i] === 'none' || bs[i] === 'hidden' || !bc[i] ? 0 : w));
        if (width.some((w) => w > 0)) style.border = { width, color: bc, style: bs };
        const radius = [cs.borderTopLeftRadius, cs.borderTopRightRadius, cs.borderBottomRightRadius, cs.borderBottomLeftRadius].map((v) => {
          const n = v.endsWith('%') ? px(v) / 100 * Math.min(rect.width, rect.height) : px(v.split(' ')[0]);
          return r2(Math.min(n, Math.min(rect.width, rect.height) / 2));
        });
        if (radius.some((x) => x > 0)) style.radius = radius;
        const sh = shadows(cs.boxShadow);
        if (sh.length) style.shadow = sh;
        if (cs.outlineStyle !== 'none' && px(cs.outlineWidth) > 0 && color(cs.outlineColor)) style.outline = { width: r2(px(cs.outlineWidth)), color: color(cs.outlineColor), offset: r2(px(cs.outlineOffset)) };
        const blur = blurOf(cs.filter); if (blur) style.blur = blur;
        const bblur = blurOf(cs.backdropFilter || cs.webkitBackdropFilter); if (bblur) style.backdropBlur = bblur;
        if (cs.mixBlendMode && cs.mixBlendMode !== 'normal') style.blend = cs.mixBlendMode;
      }
      const op = px(cs.opacity);
      if (cs.opacity !== '' && op < 0.999) style.opacity = r2(op);
      if (clipped) style.clip = true;
      const rot = rotationOf(cs);
      if (rot) { node.rotation = rot; node.box = { width: el.offsetWidth || rect.width, height: el.offsetHeight || rect.height }; }
      const pos = cs.position;
      if (pos !== 'static') style.position = pos;
      if (/flex|grid/.test(cs.display)) {
        style.layout = { display: cs.display.replace('inline-', ''), direction: cs.flexDirection, wrap: cs.flexWrap, justify: cs.justifyContent,
          align: cs.alignItems, gap: r2(px(cs.columnGap)) || r2(px(cs.gap)), rowGap: r2(px(cs.rowGap)), padding: sides(cs, 'padding-%') };
      }
      if (Object.keys(style).length) node.style = style;

      // Replaced and special elements.
      if (tag === 'img' || (tag === 'input' && el.type === 'image')) {
        node.kind = 'image';
        const src = el.currentSrc || el.src;
        node.image = { src: scrubUrl(src), fit: cs.objectFit || 'fill', natural: { width: el.naturalWidth || 0, height: el.naturalHeight || 0 }, alt: clip(el.alt || '', 200) };
        if (withImages && src) pending.push(assetFor(src, { el }, warn).then((id) => { node.image.asset = id || undefined; }));
        return node;
      }
      if (tag === 'svg') {
        const markup = serializeSvg(el, br);
        if (markup) { node.kind = 'svg'; node.svg = markup; } else { node.kind = 'raster'; warn('an SVG over 256 KB became a placeholder'); }
        return node;
      }
      if (RASTER.has(tag)) {
        node.kind = 'raster';
        if (tag === 'canvas' || tag === 'video') {
          try {
            const cv = document.createElement('canvas');
            cv.width = Math.min(Math.max(1, Math.round(br.width)), 4096); cv.height = Math.min(Math.max(1, Math.round(br.height)), 4096);
            cv.getContext('2d').drawImage(el, 0, 0, cv.width, cv.height);
            const data = cv.toDataURL('image/png');
            const id = 'a' + (++assetSeq); assets.set('raster:' + node.ref + ':' + assetSeq, { id, data }); assetBytes += data.length * 0.75;
            node.image = { asset: id, fit: 'stretch' };
          } catch (e) { warn(`a ${tag} could not be read and became a placeholder`); }
        } else if (tag === 'iframe') {
          let doc = null;
          try { doc = el.contentDocument; } catch (e) { doc = null; }
          if (doc && doc.documentElement && depth < 6) {
            const inner = visit(doc.documentElement, depth + 1, inFixed);
            if (inner) { node.kind = 'box'; node.children = [inner]; }
          } else { node.embed = scrubUrl(el.src || ''); warn('an embedded page from another site became a placeholder'); }
        }
        return node;
      }
      if (tag === 'input' || tag === 'textarea' || tag === 'select') {
        const t = fieldText(el);
        if (t) {
          const pl = sides(cs, 'padding-%'), bw = sides(cs, 'border-%-width');
          const font = fontOf(cs);
          if (!el.value && el.placeholder) {
            const ph = getComputedStyle(el, '::placeholder');
            font.color = color(ph.color) || font.color;
          }
          const lh = font.lineHeight || font.size * 1.2;
          const innerH = br.height - pl[0] - pl[2] - bw[0] - bw[2];
          const top = br.top + bw[0] + pl[0] + (tag === 'textarea' ? 0 : Math.max(0, (innerH - lh) / 2));
          node.children = [textNode(t, font, { left: br.left + bw[3] + pl[3], top, width: Math.max(1, br.width - pl[1] - pl[3] - bw[1] - bw[3]), height: lh, lines: 1 }, { tag: '#text' })];
          node.children[0].text.nowrap = tag !== 'textarea' || undefined;
        }
        node.field = tag === 'input' ? (el.getAttribute('type') || 'text').toLowerCase() : tag;
        return node;
      }

      // Children: pseudo-elements, text and elements, in paint order.
      const kids = [];
      for (const pseudo of ['::before', '::after']) {
        const ps = getComputedStyle(el, pseudo);
        const content = ps.content;
        if (!content || content === 'none' || content === 'normal' || ps.display === 'none') continue;
        const str = /^["'](.*)["']$/s.exec(content);
        if (str && str[1].trim() && !hiddenSelf) {
          // Position is approximated from the element's content edge.
          const pl = sides(cs, 'padding-%');
          const f = fontOf(ps);
          const w = str[1].length * f.size * 0.55, h = f.lineHeight || f.size * 1.2;
          const x = pseudo === '::before' ? br.left + pl[3] : br.right - pl[1] - w;
          kids.push(textNode(transformText(str[1], ps.textTransform), f, { left: x, top: br.top + pl[0], width: w, height: h, lines: 1 }, { tag: pseudo }));
          kids[kids.length - 1].text.nowrap = true;
          kids[kids.length - 1].approximate = true;
        } else if (hasPaint(ps) && px(ps.width) > 0 && px(ps.height) > 0 && ps.position === 'absolute') {
          // A decorative absolutely positioned box.
          const left = ps.left !== 'auto' ? br.left + px(ps.left) : br.right - px(ps.right) - px(ps.width);
          const top = ps.top !== 'auto' ? br.top + px(ps.top) : br.bottom - px(ps.bottom) - px(ps.height);
          const pstyle = { background: color(ps.backgroundColor) || undefined };
          const g = ps.backgroundImage !== 'none' ? gradient(splitTop(ps.backgroundImage)[0]) : null;
          if (g) pstyle.layers = [g];
          const rad = px(ps.borderTopLeftRadius); if (rad) pstyle.radius = [rad, rad, rad, rad];
          count++;
          kids.push({ kind: 'box', tag: pseudo, rect: pageRect({ left, top, width: px(ps.width), height: px(ps.height) }), style: pstyle, approximate: true });
        }
      }
      const elementKids = [...el.children];
      const roots = el.shadowRoot ? [...el.shadowRoot.children] : [];
      const hasLooseText = [...el.childNodes].some((c) => c.nodeType === 3 && c.data.trim());
      const allInline = elementKids.every((c) => { const ccs = getComputedStyle(c); return c.tagName.toLowerCase() === 'br' || ccs.display === 'none' || isInline(c, ccs); });
      if (!roots.length && hasLooseText && allInline && !hiddenSelf) {
        inlineText(el, cs, kids);
      } else {
        const ordered = [];
        const source = roots.length ? roots : [...el.childNodes];
        for (const c of source) {
          if (c.nodeType === 3) {
            if (!c.data.trim() || hiddenSelf || count >= maxNodes) continue;
            const tr = textRect(c);
            if (!tr) continue;
            const f = fontOf(cs);
            const content = transformText(collapse(c.data, cs.whiteSpace), cs.textTransform).trim();
            const n = textNode(content, f, { left: tr.left, top: tr.top, width: tr.right - tr.left, height: tr.bottom - tr.top, lines: tr.lines }, { tag: '#text' });
            if (!outside(n.rect)) ordered.push({ z: 0, i: ordered.length, n });
          } else if (c.nodeType === 1) {
            const child = c.tagName.toLowerCase() === 'slot' ? null : visit(c, depth + 1, inFixed || pos === 'fixed');
            if (c.tagName.toLowerCase() === 'slot') {
              for (const s of c.assignedElements ? c.assignedElements() : []) { const sn = visit(s, depth + 1, inFixed); if (sn) ordered.push({ z: 0, i: ordered.length, n: sn }); }
            }
            if (child && !(outside(child.rect) && !child.children)) {
              const ccs = getComputedStyle(c);
              const z = ccs.position !== 'static' && ccs.zIndex !== 'auto' ? parseInt(ccs.zIndex, 10) || 0 : 0;
              const lift = ccs.position !== 'static' && ccs.zIndex === 'auto' ? 0.5 : 0;
              ordered.push({ z: z + lift, i: ordered.length, n: child });
            }
          }
        }
        ordered.sort((p, q) => p.z - q.z || p.i - q.i);
        for (const o of ordered) kids.push(o.n);
      }
      if (kids.length) node.children = kids;
      else if (!node.style || (Object.keys(node.style).length === 1 && node.style.position)) {
        if (hiddenSelf || rect.width < 0.5 || rect.height < 0.5) { count--; return null; }
      }
      return node;
    };

    const root = visit(rootEl, 0, false);
    if (!root) throw new Error('Nothing visible to capture');
    if (scope === 'page') {
      const de = document.documentElement;
      root.rect = { x: 0, y: 0, width: r2(Math.max(de.scrollWidth, document.body ? document.body.scrollWidth : 0)), height: r2(Math.max(de.scrollHeight, document.body ? document.body.scrollHeight : 0)) };
    } else if (scope === 'viewport') {
      root.rect = { x: r2(sx), y: r2(sy), width: r2(vw), height: r2(vh) };
      root.style = Object.assign({}, root.style, { clip: true });
    }
    if (scope !== 'element' && !(root.style && root.style.background)) {
      const bodyBg = document.body && color(getComputedStyle(document.body).backgroundColor);
      root.style = Object.assign({}, root.style, { background: bodyBg || '#FFFFFF' });
    }
    if (pending.length) await Promise.all(pending);
    const assetOut = {};
    for (const v of assets.values()) assetOut[v.id] = v.svg !== undefined ? { svg: v.svg } : { data: v.data };
    const fonts = [];
    try {
      for (const f of document.fonts) if (f.status === 'loaded' && fonts.length < 64) fonts.push({ family: f.family.replace(/["']/g, ''), weight: f.weight, style: f.style });
    } catch (e) { /* no FontFaceSet */ }
    if (truncated) warn(`only the first ${maxNodes} elements were captured`);
    return {
      format: FORMAT, version: VERSION, url: scrubUrl(location.href), title: clip(document.title || '', 200), scope,
      capturedAt: new Date().toISOString(), viewport: { width: vw, height: vh, dpr: devicePixelRatio || 1, scrollX: r2(sx), scrollY: r2(sy) },
      origin: { x: root.rect.x, y: root.rect.y }, nodes: count, truncated, fonts, assets: assetOut, warnings: [...warnings], root,
    };
  }

  async function preScroll() {
    const start = scrollY, step = Math.max(200, innerHeight * 0.8);
    const end = Math.min(document.documentElement.scrollHeight, 40000);
    for (let y = 0; y < end; y += step) { scrollTo(0, y); await new Promise((r) => setTimeout(r, 60)); }
    scrollTo(0, start);
    await new Promise((r) => setTimeout(r, 80));
  }

  // ── screenshots without native capture: SVG foreignObject raster ─────────
  // Cross-origin images may taint the canvas; then the bitmap omits them.
  async function screenshot(a) {
    a = a || {};
    const scope = ['element', 'viewport', 'page'].includes(a.scope) ? a.scope : (a.ref || a.selector ? 'element' : 'viewport');
    const el = scope === 'element' ? resolve(a) : document.documentElement;
    if (!el) throw new Error('Element not found');
    const br = el.getBoundingClientRect();
    let x = 0, y = 0, w, h;
    const de = document.documentElement;
    if (scope === 'element') { x = br.left + scrollX; y = br.top + scrollY; w = br.width; h = br.height; }
    else if (scope === 'viewport') { x = scrollX; y = scrollY; w = de.clientWidth; h = de.clientHeight; }
    else { w = de.scrollWidth; h = de.scrollHeight; }
    const scale = Math.min(a.scale || devicePixelRatio || 1, 2, 8192 / Math.max(w, h, 1));
    if (w < 1 || h < 1) throw new Error('Nothing to capture');
    // Clone the document with computed styles inlined. `rep` collects what
    // the picture cannot show (embedded pages, unreadable canvas, video or
    // images) and how many field values were left out.
    const rep = { area: { x, y, width: w, height: h }, unsupported: [], redacted: 0, redactions: [], rects: new Map(), editable: !!a.redactEditable };
    const clone = cloneStyled(document.documentElement, 0, rep);
    const inlineImages = async (root) => {
      for (const img of root.querySelectorAll('img')) {
        let done = false;
        try {
          const id = await assetFor(img.getAttribute('src'), null, () => {});
          const asset = id && [...assets.values()].find((v) => v.id === id);
          if (asset && asset.data) { img.setAttribute('src', asset.data); done = true; }
          else if (asset && asset.svg) { img.setAttribute('src', 'data:image/svg+xml;charset=utf-8,' + encodeURIComponent(asset.svg)); done = true; }
        } catch (e) { /* reported below */ }
        if (!done) { if (img.hasAttribute('src') && !/^data:/.test(img.getAttribute('src'))) unsupportedAt(rep, rep.rects.get(img), 'image', 'unreadable'); img.removeAttribute('src'); }
      }
    };
    await inlineImages(clone);
    const fullW = de.scrollWidth, fullH = de.scrollHeight;
    clone.style.margin = '0';
    const xml = new XMLSerializer().serializeToString(clone);
    const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="${w}" height="${h}" viewBox="${x} ${y} ${w} ${h}"><foreignObject x="0" y="0" width="${fullW}" height="${fullH}">${xml}</foreignObject></svg>`;
    const img = new Image();
    const url = 'data:image/svg+xml;charset=utf-8,' + encodeURIComponent(svg);
    await new Promise((res, rej) => { img.onload = res; img.onerror = () => rej(new Error('The page could not be rasterized')); img.src = url; });
    const cv = document.createElement('canvas');
    cv.width = Math.max(1, Math.round(w * scale)); cv.height = Math.max(1, Math.round(h * scale));
    const ctx = cv.getContext('2d');
    ctx.scale(scale, scale);
    ctx.drawImage(img, 0, 0, w, h);
    let dataUrl, tainted = false;
    try { dataUrl = cv.toDataURL('image/png'); } catch (e) { tainted = true; dataUrl = null; }
    if (!dataUrl) throw new Error('The browser blocked reading the picture');
    return { dataUrl, width: r2(w), height: r2(h), scale: r2(scale), scope, url: scrubUrl(location.href), title: clip(document.title || '', 200), rect: { x: r2(x), y: r2(y), width: r2(w), height: r2(h) },
      viewport: { width: de.clientWidth, height: de.clientHeight, dpr: devicePixelRatio || 1, scrollX: r2(scrollX), scrollY: r2(scrollY) }, tainted,
      unsupported: rep.unsupported, redacted: rep.redacted, redactions: rep.redactions, pixels: 'foreignObject' };
  }
  // Records a region the picture leaves blank, if it falls inside the shot.
  // A page rect relative to the shot, or null when it falls outside it.
  const inShot = (rep, rect) => {
    if (!rep || !rect || rect.width < 1 || rect.height < 1) return null;
    const a = rep.area;
    if (rect.x + rect.width <= a.x || rect.y + rect.height <= a.y || rect.x >= a.x + a.width || rect.y >= a.y + a.height) return null;
    return { x: r2(rect.x - a.x), y: r2(rect.y - a.y), width: r2(rect.width), height: r2(rect.height) };
  };
  const unsupportedAt = (rep, rect, kind, reason) => {
    const r = rep && rep.unsupported.length < 50 && inShot(rep, rect);
    if (r) rep.unsupported.push({ kind, reason, rect: r });
  };
  // A left-out value (field or editable region) and where it was.
  const redactedAt = (rep, el, kind) => {
    rep.redacted++;
    const r = rep.redactions.length < 100 && inShot(rep, pageRect(el));
    if (r) rep.redactions.push({ kind, rect: r });
  };
  const pageRect = (el) => { const r = el.getBoundingClientRect(); return { x: r.left + scrollX, y: r.top + scrollY, width: r.width, height: r.height }; };
  const EMBEDDED = new Set(['iframe', 'frame', 'embed', 'object', 'portal']);
  // A same-origin canvas or a playing same-origin video becomes a picture;
  // anything else is reported as blank.
  const frameOf = (el, tag) => {
    try {
      if (tag === 'canvas') return el.toDataURL('image/png');
      if (el.readyState < 2 || !el.videoWidth) return null;
      const cv = document.createElement('canvas'); cv.width = el.videoWidth; cv.height = el.videoHeight;
      cv.getContext('2d').drawImage(el, 0, 0);
      return cv.toDataURL('image/png');
    } catch (e) { return null; }
  };
  const cloneStyled = (el, depth, rep) => {
    if (el.nodeType === 3) return document.createTextNode(el.data);
    if (el.nodeType !== 1) return null;
    let tag = el.tagName.toLowerCase();
    if (SKIP.has(tag) || el === host || depth > 80) return null;
    let still = null;
    if (tag === 'canvas' || tag === 'video') {
      still = frameOf(el, tag);
      if (!still) unsupportedAt(rep, pageRect(el), tag, tag === 'video' ? 'not playing or cross-origin' : 'cross-origin');
    } else if (EMBEDDED.has(tag)) unsupportedAt(rep, pageRect(el), 'embedded', 'separate document');
    if (still) tag = 'img';
    const out = tag === 'svg' ? el.cloneNode(true) : document.createElementNS('http://www.w3.org/1999/xhtml', tag);
    const cs = getComputedStyle(el);
    if (tag !== 'svg') {
      let css = '';
      for (let i = 0; i < cs.length; i++) { const p = cs[i]; if (!p.startsWith('--')) css += `${p}:${cs.getPropertyValue(p)};`; }
      out.setAttribute('style', css);
      for (const at of ['src', 'alt', 'width', 'height', 'colspan', 'rowspan']) if (el.hasAttribute(at)) out.setAttribute(at, el.getAttribute(at));
      if (still) { out.setAttribute('src', still); return out; }
      if (tag === 'img') { if (el.currentSrc) out.setAttribute('src', el.currentSrc); if (rep) rep.rects.set(out, pageRect(el)); }
      if (tag === 'input' || tag === 'textarea') {
        const type = (el.getAttribute('type') || '').toLowerCase();
        if (rep && el.value && !['submit', 'button', 'reset', 'checkbox', 'radio', 'range', 'color', 'image'].includes(type)) redactedAt(rep, el, 'field');
        const t = fieldText(el); if (t) out.setAttribute('placeholder', t); out.setAttribute('value', '');
        return out;
      }
      // Typed text in an editable region is page content by default; with
      // redactEditable (frozen previews) the region keeps its box only.
      if (rep && rep.editable && el.isContentEditable && !(el.parentElement && el.parentElement.isContentEditable)) {
        if ((el.textContent || '').trim()) redactedAt(rep, el, 'editable');
        return out;
      }
      for (const c of el.shadowRoot ? el.shadowRoot.childNodes : el.childNodes) { const cc = cloneStyled(c, depth + 1, rep); if (cc) out.appendChild(cc); }
    }
    return out;
  };

  // ── agent actions ────────────────────────────────────────────────────────
  const describeResult = (el) => (el ? { ref: refOf(el), selector: selectorOf(el), element: describe(el), box: (() => { const r = el.getBoundingClientRect(); return { x: r2(r.left + scrollX), y: r2(r.top + scrollY), width: r2(r.width), height: r2(r.height) }; })() } : null);
  const query = (a) => {
    a = a || {};
    const limit = Math.max(1, Math.min(100, a.limit | 0 || 20));
    let list = [];
    if (a.selector) { try { list = [...document.querySelectorAll(String(a.selector))]; } catch (e) { throw new Error('Invalid selector'); } }
    else if (a.role) list = [...document.querySelectorAll(`[role="${esc(String(a.role))}"]`)].concat(a.role === 'button' ? [...document.querySelectorAll('button')] : a.role === 'link' ? [...document.querySelectorAll('a[href]')] : []);
    else if (a.text) { const el = resolve({ text: a.text }); if (el) list = [el]; }
    else throw new Error('query needs selector, role or text');
    return { total: list.length, items: list.filter(visible).slice(0, limit).map((el) => Object.assign(describeResult(el), { text: clip(squash(el.innerText || ''), 120) })) };
  };
  const nativeSetter = (el, value) => {
    const proto = el.tagName === 'TEXTAREA' ? HTMLTextAreaElement.prototype : el.tagName === 'SELECT' ? HTMLSelectElement.prototype : HTMLInputElement.prototype;
    const d = Object.getOwnPropertyDescriptor(proto, 'value');
    if (d && d.set) d.set.call(el, value); else el.value = value;
  };
  const pointerAt = (el, type) => {
    const r = el.getBoundingClientRect(); const x = r.left + r.width / 2, y = r.top + r.height / 2;
    const init = { bubbles: true, cancelable: true, composed: true, clientX: x, clientY: y, view: window, button: 0 };
    if (/^pointer/.test(type) && typeof PointerEvent === 'function') el.dispatchEvent(new PointerEvent(type, Object.assign({ pointerId: 1, pointerType: 'mouse', isPrimary: true }, init)));
    else el.dispatchEvent(new MouseEvent(type, init));
  };
  async function act(a) {
    a = a || {};
    const action = String(a.action || '');
    // The window allowed this action for one origin; refuse if the page has moved on.
    if (a.origin && location.origin !== a.origin) return { error: 'The page is no longer on ' + clip(String(a.origin), 120) };
    if (action === 'scroll' && !a.ref && !a.selector) {
      scrollBy(+a.dx || 0, +a.dy || 0);
      await frame();
      return { ok: true, scrollX: r2(scrollX), scrollY: r2(scrollY) };
    }
    const el = resolve(a);
    if (!el) throw new Error('Element not found');
    const before = location.href;
    if (action === 'click' || action === 'hover') {
      el.scrollIntoView({ block: 'center', inline: 'center' });
      await frame();
      for (const t of ['pointerover', 'pointerenter', 'mouseover', 'pointermove', 'mousemove']) pointerAt(el, t);
      if (action === 'click') {
        for (const t of ['pointerdown', 'mousedown']) pointerAt(el, t);
        if (el.focus) el.focus({ preventScroll: true });
        for (const t of ['pointerup', 'mouseup']) pointerAt(el, t);
        el.click();
      }
    } else if (action === 'focus') {
      el.focus && el.focus();
    } else if (action === 'type') {
      const type = (el.getAttribute('type') || '').toLowerCase();
      if (type === 'password' || type === 'file') throw new Error('Typing into password or file fields is not allowed');
      const text = String(a.text ?? '');
      if (text.length > 10000) throw new Error('Text is limited to 10,000 characters');
      el.focus && el.focus();
      if (el.isContentEditable) {
        if (a.replace !== false) el.textContent = '';
        document.execCommand ? document.execCommand('insertText', false, text) : (el.textContent += text);
      } else if ('value' in el) {
        nativeSetter(el, (a.replace === false ? el.value : '') + text);
        el.dispatchEvent(new InputEvent('input', { bubbles: true, composed: true, data: text, inputType: 'insertText' }));
        el.dispatchEvent(new Event('change', { bubbles: true }));
      } else throw new Error('That element does not take text');
    } else if (action === 'press') {
      const key = String(a.key || 'Enter');
      const init = { key, code: key.length === 1 ? 'Key' + key.toUpperCase() : key, bubbles: true, cancelable: true, composed: true };
      el.dispatchEvent(new KeyboardEvent('keydown', init));
      el.dispatchEvent(new KeyboardEvent('keyup', init));
      if (key === 'Enter' && el.form && typeof el.form.requestSubmit === 'function') el.form.requestSubmit();
    } else if (action === 'scroll') {
      el.scrollBy ? el.scrollBy(+a.dx || 0, +a.dy || 0) : null;
      if (!a.dx && !a.dy) el.scrollIntoView({ block: 'center' });
    } else if (action === 'select') {
      if (el.tagName !== 'SELECT') throw new Error('select needs a <select>');
      nativeSetter(el, String(a.value ?? a.text ?? ''));
      el.dispatchEvent(new Event('change', { bubbles: true }));
    } else throw new Error('Unknown action ' + clip(action, 40));
    await frame(); await frame();
    return { ok: true, action, target: describeResult(el.isConnected ? el : null), navigated: location.href !== before, url: scrubUrl(location.href) };
  }
  const frame = () => new Promise((r) => requestAnimationFrame(() => r()));
  const verify = (a) => {
    a = a || {};
    const el = resolve(a);
    const expect = a.expect || {};
    const checks = [];
    const check = (what, ok, got) => checks.push({ what, ok: !!ok, got });
    if (!el) { check('exists', false, null); return { ok: false, checks }; }
    const info = inspect(el);
    if (expect.visible !== undefined) check('visible', visible(el) === !!expect.visible, visible(el));
    if (expect.text !== undefined) { const t = squash(el.innerText || el.textContent || ''); check('text', t.includes(squash(String(expect.text))), clip(t, 200)); }
    if (expect.styles && typeof expect.styles === 'object') {
      const cs = getComputedStyle(el);
      for (const [k, v] of Object.entries(expect.styles).slice(0, 40)) {
        const prop = k.replace(/[A-Z]/g, (m) => '-' + m.toLowerCase());
        const got = cs.getPropertyValue(prop);
        const want = String(v);
        const ok = got === want || (color(got) && color(got) === color(want)) || (/px$/.test(got) && Math.abs(px(got) - px(want)) < 0.5);
        check('style ' + prop, ok, got);
      }
    }
    if (expect.box) {
      const b = info.box, e = expect.box, tol = +a.tolerance || 1;
      for (const k of ['x', 'y', 'width', 'height']) if (e[k] !== undefined) check('box ' + k, Math.abs(b[k] - e[k]) <= tol, b[k]);
    }
    return { ok: checks.every((c) => c.ok), checks, target: describeResult(el) };
  };

  // ── responsive checks in same-origin frames at several widths ────────────
  async function responsive(a) {
    a = a || {};
    const widths = (Array.isArray(a.widths) ? a.widths : [375, 768, 1280]).map((w) => Math.round(+w)).filter((w) => w >= 200 && w <= 3840).slice(0, 6);
    const height = Math.max(400, Math.min(2000, +a.height || 800));
    const out = [];
    for (const width of widths) {
      const frameEl = document.createElement('iframe');
      frameEl.setAttribute('aria-hidden', 'true');
      frameEl.style.cssText = `position:fixed;left:-100000px;top:0;width:${width}px;height:${height}px;border:0;visibility:hidden;pointer-events:none`;
      frameEl.src = location.href;
      document.documentElement.appendChild(frameEl);
      try {
        await new Promise((res, rej) => { const t = setTimeout(() => rej(new Error('timeout')), 15000); frameEl.onload = () => { clearTimeout(t); res(); }; });
        await new Promise((r) => setTimeout(r, 150));
        const doc = frameEl.contentDocument;
        if (!doc) throw new Error('cross-origin');
        const de = doc.documentElement;
        const issues = [];
        if (de.scrollWidth > width + 1) issues.push({ kind: 'horizontal-scroll', value: de.scrollWidth - width });
        let n = 0;
        for (const el of doc.body ? doc.body.querySelectorAll('*') : []) {
          if (++n > 3000 || issues.length > 30) break;
          const r = el.getBoundingClientRect();
          if (r.width === 0 || r.height === 0) continue;
          const fcs = frameEl.contentWindow.getComputedStyle(el);
          if (fcs.display === 'none' || fcs.visibility === 'hidden') continue;
          if (r.right > width + 1 && fcs.position !== 'fixed') issues.push({ kind: 'overflows-viewport', selector: selectorOfIn(el), right: r2(r.right) });
          if (el.scrollWidth > el.clientWidth + 1 && /hidden|clip/.test(fcs.overflowX) && el.children.length === 0 && (el.textContent || '').trim()) issues.push({ kind: 'clipped-text', selector: selectorOfIn(el) });
          const tag = el.tagName.toLowerCase();
          if ((tag === 'a' || tag === 'button' || el.getAttribute('role') === 'button') && width <= 480 && (r.width < 24 || r.height < 24)) issues.push({ kind: 'small-target', selector: selectorOfIn(el), width: r2(r.width), height: r2(r.height) });
          if (px(fcs.fontSize) > 0 && px(fcs.fontSize) < 12 && (el.childNodes[0] && el.childNodes[0].nodeType === 3 && el.childNodes[0].data.trim())) issues.push({ kind: 'small-text', selector: selectorOfIn(el), size: fcs.fontSize });
        }
        out.push({ width, height: r2(de.scrollHeight), ok: issues.length === 0, issues });
      } catch (e) {
        out.push({ width, ok: false, error: e.message === 'cross-origin' ? 'The page blocks being framed' : String(e.message || e) });
      } finally {
        frameEl.remove();
      }
    }
    return { url: scrubUrl(location.href), results: out };
  }
  const selectorOfIn = (el) => {
    const parts = [];
    for (let n = el; n && n.nodeType === 1 && n.tagName !== 'HTML'; n = n.parentElement) {
      if (n.id && !OPAQUE.test(n.id)) { parts.unshift('#' + esc(n.id)); break; }
      let p = n.tagName.toLowerCase();
      const parent = n.parentElement;
      if (parent) { const same = [...parent.children].filter((c) => c.tagName === n.tagName); if (same.length > 1) p += ':nth-of-type(' + (same.indexOf(n) + 1) + ')'; }
      parts.unshift(p);
      if (parts.length > 8) break;
    }
    return parts.join(' > ');
  };

  // ── overlay chrome: closed shadow root, never hit-tested ────────────────
  let host = null, shadow = null, layer = null, theme = {};
  const ensureHost = () => {
    if (host && host.isConnected) return;
    host = document.createElement('zeron-dom-overlay');
    host.style.cssText = 'position:fixed;inset:0;pointer-events:none;z-index:2147483647;contain:strict;';
    shadow = host.attachShadow({ mode: 'closed' });
    const accent = theme.accent || '#7c6cf2';
    const style = document.createElement('style');
    style.textContent = `:host{all:initial}*{box-sizing:border-box}
      .box{position:fixed;pointer-events:none}
      .label{position:fixed;font:500 11px/16px ${theme.font || 'system-ui, sans-serif'};color:#fff;background:${accent};padding:2px 6px;border-radius:4px;white-space:nowrap;max-width:420px;overflow:hidden;text-overflow:ellipsis}
      .sel{outline:1.5px solid ${accent};outline-offset:0}
      .hover{outline:1px dashed ${accent}}
      .tag{font-weight:600}.dim{opacity:.8;margin-left:6px}
      .mline{position:fixed;background:${COLORS.measure}}
      .mval{position:fixed;font:600 10px/14px ${theme.font || 'system-ui, sans-serif'};color:#fff;background:${COLORS.measure};padding:0 4px;border-radius:3px;transform:translate(-50%,-50%)}
      .hint{position:fixed;left:50%;bottom:16px;transform:translateX(-50%);font:500 12px/18px ${theme.font || 'system-ui, sans-serif'};color:${theme.text || '#e5e5e5'};background:${theme.surface || '#1f1f22'};border:1px solid ${theme.border || '#3a3a40'};padding:6px 12px;border-radius:999px;box-shadow:0 6px 24px #0006}
      .compare{position:fixed;pointer-events:none;image-rendering:auto}
      .split{position:fixed;top:0;bottom:0;width:2px;background:${accent}}
      @media (prefers-reduced-motion: no-preference){.box{transition:all .06s ease-out}}`;
    shadow.appendChild(style);
    layer = document.createElement('div');
    shadow.appendChild(layer);
    document.documentElement.appendChild(host);
  };
  const div = (cls, css, text) => { const d = document.createElement('div'); d.className = cls; if (css) d.style.cssText = css; if (text !== undefined) d.textContent = text; layer.appendChild(d); return d; };
  const boxModel = (el, strong) => {
    const cs = getComputedStyle(el); const r = el.getBoundingClientRect();
    const m = sides(cs, 'margin-%'), b = sides(cs, 'border-%-width'), p = sides(cs, 'padding-%');
    const at = (l, t, w, h, bg) => div('box', `left:${l}px;top:${t}px;width:${Math.max(0, w)}px;height:${Math.max(0, h)}px;background:${bg}`);
    if (!strong) return;
    // margin, border, padding and content bands as in DevTools
    at(r.left - m[3], r.top - m[0], r.width + m[1] + m[3], m[0], COLORS.margin);
    at(r.left - m[3], r.bottom, r.width + m[1] + m[3], m[2], COLORS.margin);
    at(r.left - m[3], r.top, m[3], r.height, COLORS.margin);
    at(r.right, r.top, m[1], r.height, COLORS.margin);
    at(r.left + b[3], r.top + b[0], r.width - b[1] - b[3], p[0], COLORS.padding);
    at(r.left + b[3], r.bottom - b[2] - p[2], r.width - b[1] - b[3], p[2], COLORS.padding);
    at(r.left + b[3], r.top + b[0] + p[0], p[3], r.height - b[0] - b[2] - p[0] - p[2], COLORS.padding);
    at(r.right - b[1] - p[1], r.top + b[0] + p[0], p[1], r.height - b[0] - b[2] - p[0] - p[2], COLORS.padding);
    at(r.left + b[3] + p[3], r.top + b[0] + p[0], r.width - b[1] - b[3] - p[1] - p[3], r.height - b[0] - b[2] - p[0] - p[2], COLORS.content);
    if (/flex|grid/.test(cs.display) && px(cs.columnGap || cs.gap) > 0) {
      const kids = [...el.children].filter((k) => getComputedStyle(k).position !== 'absolute').map((k) => k.getBoundingClientRect());
      const row = cs.display.includes('flex') ? !cs.flexDirection.startsWith('column') : true;
      for (let i = 1; i < kids.length && i < 40; i++) {
        const a = kids[i - 1], c = kids[i];
        if (row && c.left >= a.right) at(a.right, Math.min(a.top, c.top), c.left - a.right, Math.max(a.bottom, c.bottom) - Math.min(a.top, c.top), COLORS.gap);
        else if (!row && c.top >= a.bottom) at(Math.min(a.left, c.left), a.bottom, Math.max(a.right, c.right) - Math.min(a.left, c.left), c.top - a.bottom, COLORS.gap);
      }
    }
  };
  const flag = (el, numbered) => {
    const r = el.getBoundingClientRect();
    const name = componentOf(el);
    const lab = div('label', `left:${Math.max(0, r.left)}px;top:${r.top > 22 ? r.top - 20 : r.bottom + 4}px`);
    const t = document.createElement('span'); t.className = 'tag'; t.textContent = (numbered ? numbered + '  ' : '') + (name || describe(el)); lab.appendChild(t);
    const d = document.createElement('span'); d.className = 'dim'; d.textContent = `${Math.round(r.width)} × ${Math.round(r.height)}`; lab.appendChild(d);
  };
  const drawMeasure = (from, to) => {
    const m = measureRects(rectOf(from), rectOf(to));
    for (const l of m.lines) {
      const horizontal = Math.abs(l.y1 - l.y2) < 0.5;
      div('mline', horizontal ? `left:${Math.min(l.x1, l.x2)}px;top:${l.y1 - 0.5}px;width:${Math.abs(l.x2 - l.x1)}px;height:1px` : `left:${l.x1 - 0.5}px;top:${Math.min(l.y1, l.y2)}px;width:1px;height:${Math.abs(l.y2 - l.y1)}px`);
      div('mval', `left:${(l.x1 + l.x2) / 2}px;top:${(l.y1 + l.y2) / 2}px`, String(Math.round(l.value * 10) / 10));
    }
    return m;
  };

  // Picker state.
  const queue = [];
  let nonce = 0, picking = null, hovered = null, selected = [], altDown = false, raf = 0, compare = null;
  const post = (msg) => {
    const m = Object.assign({ kind: 'zeron.dom', nonce }, msg);
    if (queue.length >= LIMITS.queue) queue.shift();
    queue.push(m);
    try { if (window.zgx && window.zgx.postMessage) window.zgx.postMessage(m); } catch (e) { /* host gone */ }
    try { window.dispatchEvent(new CustomEvent('zeron-dom', { detail: m })); } catch (e) { /* no-op */ }
  };
  const paint = () => {
    raf = 0;
    if (!layer) return;
    layer.textContent = '';
    if (compare) drawCompare();
    selected = selected.filter((e) => e.isConnected);
    selected.forEach((el, i) => {
      const r = el.getBoundingClientRect();
      div('box sel', `left:${r.left}px;top:${r.top}px;width:${r.width}px;height:${r.height}px`);
      flag(el, selected.length > 1 ? i + 1 : 0);
    });
    if (picking && hovered && !selected.includes(hovered)) {
      const r = hovered.getBoundingClientRect();
      boxModel(hovered, true);
      div('box hover', `left:${r.left}px;top:${r.top}px;width:${r.width}px;height:${r.height}px`);
      flag(hovered, 0);
    }
    if (picking && hovered && selected[0] && hovered !== selected[0] && (altDown || picking.mode === 'measure')) {
      const m = drawMeasure(selected[0], hovered);
      post({ type: 'measure', measure: m, a: refOf(selected[0]), b: refOf(hovered) });
    }
    if (picking) div('hint', '', picking.mode === 'measure' ? (theme.hintMeasure || 'Click to select, hover to measure, Esc to finish') : (theme.hintInspect || 'Click to inspect, Shift-click to add, Alt to measure, Esc to finish'));
  };
  const schedule = () => { if (!raf) raf = requestAnimationFrame(paint); };
  const targetOf = (e) => {
    const path = e.composedPath ? e.composedPath() : [e.target];
    for (const n of path) if (n instanceof Element && n !== host && !(host && host.contains(n))) return n;
    return null;
  };
  const onMove = (e) => { if (!e.isTrusted) return; const t = targetOf(e); altDown = e.altKey; if (t !== hovered) { hovered = t; schedule(); } else if (altDown) schedule(); };
  const swallow = (e) => { if (!picking || !e.isTrusted) return; e.preventDefault(); e.stopPropagation(); e.stopImmediatePropagation(); };
  const onClick = (e) => {
    if (!picking || !e.isTrusted) return;
    swallow(e);
    const t = targetOf(e);
    if (!t) return;
    if (e.shiftKey) { const i = selected.indexOf(t); if (i >= 0) selected.splice(i, 1); else if (selected.length < 24) selected.push(t); }
    else selected = [t];
    post({ type: 'select', items: selected.map(inspect) });
    schedule();
  };
  const onKey = (e) => {
    if (!picking || !e.isTrusted) return;
    altDown = e.altKey;
    if (e.type !== 'keydown') { schedule(); return; }
    if (e.key === 'Escape') { swallow(e); stop(); return; }
    const cur = selected[0];
    if (cur && (e.key === 'ArrowUp' || e.key === 'ArrowDown' || e.key === 'ArrowLeft' || e.key === 'ArrowRight')) {
      swallow(e);
      const next = e.key === 'ArrowUp' ? cur.parentElement : e.key === 'ArrowDown' ? cur.firstElementChild : e.key === 'ArrowLeft' ? cur.previousElementSibling : cur.nextElementSibling;
      if (next && next !== document.documentElement.parentElement) { selected = [next]; post({ type: 'select', items: [inspect(next)] }); }
    }
    schedule();
  };
  const onScroll = () => schedule();
  function start(a) {
    a = a || {};
    theme = a.theme && typeof a.theme === 'object' ? a.theme : theme;
    nonce = a.nonce | 0;
    if (picking) stop(true);
    ensureHost();
    picking = { mode: a.mode === 'measure' ? 'measure' : 'inspect' };
    for (const t of ['pointerdown', 'pointerup', 'mousedown', 'mouseup', 'dblclick', 'contextmenu', 'auxclick']) addEventListener(t, swallow, true);
    addEventListener('click', onClick, true);
    addEventListener('pointermove', onMove, true);
    addEventListener('keydown', onKey, true);
    addEventListener('keyup', onKey, true);
    addEventListener('scroll', onScroll, true);
    addEventListener('resize', onScroll, true);
    post({ type: 'start', mode: picking.mode });
    schedule();
    return { ok: true, mode: picking.mode, nonce };
  }
  function stop(quiet) {
    if (!picking) return { ok: true };
    for (const t of ['pointerdown', 'pointerup', 'mousedown', 'mouseup', 'dblclick', 'contextmenu', 'auxclick']) removeEventListener(t, swallow, true);
    removeEventListener('click', onClick, true);
    removeEventListener('pointermove', onMove, true);
    removeEventListener('keydown', onKey, true);
    removeEventListener('keyup', onKey, true);
    picking = null; hovered = null;
    if (!compare) { removeEventListener('scroll', onScroll, true); removeEventListener('resize', onScroll, true); }
    if (!quiet) post({ type: 'stop', items: selected.filter((e) => e.isConnected).map(inspect) });
    schedule();
    return { ok: true };
  }
  function select(a) {
    const el = resolve(a);
    if (!el) throw new Error('Element not found');
    ensureHost();
    selected = [el];
    if (a && a.reveal !== false) el.scrollIntoView({ block: 'nearest', inline: 'nearest' });
    schedule();
    return inspect(el);
  }
  function clear() { selected = []; compare = null; schedule(); return { ok: true }; }

  // ── compare: a design picture over the live page ─────────────────────────
  // modes: onion (opacity), split (left design, right page), diff (pixel
  // difference against a rasterized page; stats returned).
  function drawCompare() {
    const c = compare;
    const left = c.rect.x - scrollX, top = c.rect.y - scrollY;
    if (c.mode === 'diff' && c.diffUrl) {
      div('compare', `left:${left}px;top:${top}px;width:${c.rect.width}px;height:${c.rect.height}px;background:url("${c.diffUrl}") 0 0/100% 100% no-repeat;opacity:${c.opacity}`);
      return;
    }
    const clipCss = c.mode === 'split' ? `clip-path:inset(0 ${100 - c.split * 100}% 0 0);` : '';
    div('compare', `left:${left}px;top:${top}px;width:${c.rect.width}px;height:${c.rect.height}px;background:url("${c.dataUrl}") 0 0/100% 100% no-repeat;opacity:${c.mode === 'split' ? 1 : c.opacity};${clipCss}`);
    if (c.mode === 'split') div('split', `left:${left + c.rect.width * c.split - 1}px`);
  }
  const loadImage = (src) => new Promise((res, rej) => { const i = new Image(); i.onload = () => res(i); i.onerror = () => rej(new Error('The design picture could not be read')); i.src = src; });
  async function pixelDiff(designUrl, pageUrl, w, h, threshold) {
    const [a, b] = await Promise.all([loadImage(designUrl), loadImage(pageUrl)]);
    const W = Math.max(1, Math.min(2048, Math.round(w))), H = Math.max(1, Math.min(2048, Math.round(h)));
    const ca = document.createElement('canvas'); ca.width = W; ca.height = H;
    const xa = ca.getContext('2d', { willReadFrequently: true }); xa.drawImage(a, 0, 0, W, H);
    const cb = document.createElement('canvas'); cb.width = W; cb.height = H;
    const xb = cb.getContext('2d', { willReadFrequently: true }); xb.drawImage(b, 0, 0, W, H);
    const da = xa.getImageData(0, 0, W, H).data, db = xb.getImageData(0, 0, W, H).data;
    const out = xa.createImageData(W, H); const o = out.data;
    let diff = 0; const t = (threshold ?? 0.1) * 255 * 3;
    let minX = W, minY = H, maxX = -1, maxY = -1;
    for (let i = 0, p = 0; i < da.length; i += 4, p++) {
      const d = Math.abs(da[i] - db[i]) + Math.abs(da[i + 1] - db[i + 1]) + Math.abs(da[i + 2] - db[i + 2]) + Math.abs(da[i + 3] - db[i + 3]);
      if (d > t) {
        diff++; o[i] = 244; o[i + 1] = 63; o[i + 2] = 94; o[i + 3] = 200;
        const x = p % W, y = (p / W) | 0;
        if (x < minX) minX = x; if (y < minY) minY = y; if (x > maxX) maxX = x; if (y > maxY) maxY = y;
      } else { const g = (db[i] + db[i + 1] + db[i + 2]) / 3; o[i] = o[i + 1] = o[i + 2] = g; o[i + 3] = 40; }
    }
    xa.putImageData(out, 0, 0);
    return { diffUrl: ca.toDataURL('image/png'), different: diff, total: W * H, ratio: r2(diff / (W * H) * 10000) / 10000,
      bounds: maxX >= 0 ? { x: r2(minX * w / W), y: r2(minY * h / H), width: r2((maxX - minX + 1) * w / W), height: r2((maxY - minY + 1) * h / H) } : null };
  }
  async function overlay(a) {
    a = a || {};
    if (a.off || !a.dataUrl) { compare = null; schedule(); return { ok: true, off: true }; }
    if (!/^data:image\/(png|jpeg|webp|gif);base64,/.test(String(a.dataUrl))) throw new Error('Expected a PNG, JPEG, WebP or GIF data URL');
    let rect = a.rect;
    if (!rect && (a.ref || a.selector)) { const el = resolve(a); if (!el) throw new Error('Element not found'); const r = el.getBoundingClientRect(); rect = { x: r.left + scrollX, y: r.top + scrollY, width: r.width, height: r.height }; }
    if (!rect) { const img = await loadImage(a.dataUrl); rect = { x: 0, y: 0, width: img.naturalWidth, height: img.naturalHeight }; }
    const mode = ['onion', 'split', 'diff'].includes(a.mode) ? a.mode : 'onion';
    ensureHost();
    compare = { dataUrl: a.dataUrl, rect, mode, opacity: Math.max(0, Math.min(1, a.opacity ?? 0.5)), split: Math.max(0, Math.min(1, a.split ?? 0.5)) };
    addEventListener('scroll', onScroll, true); addEventListener('resize', onScroll, true);
    let stats = null;
    if (mode === 'diff') {
      const hidden = host.style.display; host.style.display = 'none';
      try {
        const shot = a.pageDataUrl ? { dataUrl: a.pageDataUrl } : await screenshotRect(rect);
        stats = await pixelDiff(a.dataUrl, shot.dataUrl, rect.width, rect.height, a.threshold);
        compare.diffUrl = stats.diffUrl;
      } finally { host.style.display = hidden; }
    }
    schedule();
    return { ok: true, mode, rect, diff: stats && { different: stats.different, total: stats.total, ratio: stats.ratio, bounds: stats.bounds } };
  }
  async function screenshotRect(rect) {
    // Rasterize the page, then crop to the rect.
    const full = await screenshot({ scope: 'page', scale: 1 });
    const img = await loadImage(full.dataUrl);
    const cv = document.createElement('canvas'); cv.width = Math.max(1, Math.round(rect.width)); cv.height = Math.max(1, Math.round(rect.height));
    cv.getContext('2d').drawImage(img, rect.x, rect.y, rect.width, rect.height, 0, 0, cv.width, cv.height);
    return { dataUrl: cv.toDataURL('image/png') };
  }

  // ── the one entry point hosts call ──────────────────────────────────────
  const FNS = {
    inspect: (a) => { const el = resolve(a); if (!el) throw new Error('Element not found'); return inspect(el); },
    measure: (a) => {
      const A = resolve(a.a || {}), B = resolve(a.b || {});
      if (!A || !B) throw new Error('Element not found');
      const m = measureRects(rectOf(A), rectOf(B));
      if (a.show) { ensureHost(); selected = [A]; schedule(); requestAnimationFrame(() => drawMeasure(A, B)); }
      return Object.assign(m, { a: describeResult(A), b: describeResult(B) });
    },
    pick: start, start, stop: () => stop(false), select, clear, capture, screenshot, query, act, verify, overlay, responsive,
    take: (a) => { const n = a && a.nonce; const out = queue.filter((m) => n === undefined || m.nonce === n); queue.length = 0; return out; },
    ping: () => ({ ok: true, version: VERSION, url: scrubUrl(location.href), title: clip(document.title || '', 200), picking: !!picking }),
  };
  const call = (a) => {
    a = a || {};
    if (typeof a === 'string') { try { a = JSON.parse(a); } catch (e) { return { error: 'Expected JSON' }; } }
    const fn = FNS[a.fn];
    if (!fn) return { error: 'Unknown call ' + clip(String(a.fn), 40) };
    try {
      const res = fn(a);
      if (res && typeof res.then === 'function') {
        const id = a.id || null;
        return res.then((v) => { if (a.post !== false) post({ type: 'result', id, fn: a.fn, result: v }); return v; },
          (e) => { const err = { error: String(e && e.message || e) }; if (a.post !== false) post({ type: 'result', id, fn: a.fn, result: err }); return err; });
      }
      return res;
    } catch (e) {
      return { error: String(e && e.message || e) };
    }
  };
  const api = Object.freeze({ version: VERSION, format: FORMAT, call, take: FNS.take, _measureRects: measureRects, _gradient: gradient, _color: color, _scrubUrl: scrubUrl });
  try { Object.defineProperty(window, '__zeronDom', { value: api, configurable: true, writable: false }); } catch (e) { window.__zeronDom = api; }
})();
