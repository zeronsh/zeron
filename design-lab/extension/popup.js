// Zeron Design capture: the toolbar popup.
//
// Everything starts from the person's click on the extension (activeTab): the
// page script (bridge.js, the same one Design Lab's browser uses) runs in the
// page, measures it and hands back a zeron-dom-capture/1 document, saved to
// Downloads as .zcapture.json. Design Lab imports it from the palette ("Import
// web capture") or by dropping the file. Nothing reads cookies or storage, and
// nothing is sent anywhere but the person's Downloads folder.
'use strict';

const $ = (id) => document.getElementById(id);
const say = (text, bad) => { const s = $('capture-status'); s.textContent = text || ''; s.classList.toggle('bad', !!bad); };
const busy = (on) => { for (const b of document.querySelectorAll('button')) b.disabled = on; };

async function targetTab() {
  // ?tab=<id> when the popup is opened as a page (keyboard users, tests)
  const id = Number(new URLSearchParams(location.search).get('tab'));
  if (id) return chrome.tabs.get(id);
  const [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
  return tab;
}

function hostOf(url) {
  try { const u = new URL(url); return u.host || (u.protocol === 'file:' ? decodeURIComponent(u.pathname.split('/').pop() || 'file') : u.protocol.replace(':', '')); } catch (e) { return 'page'; }
}

function fileName(host, kind) {
  const d = new Date();
  const p = (n) => String(n).padStart(2, '0');
  const stamp = `${d.getFullYear()}${p(d.getMonth() + 1)}${p(d.getDate())}-${p(d.getHours())}${p(d.getMinutes())}${p(d.getSeconds())}`;
  const safe = String(host).replace(/[^a-z0-9.-]+/gi, '-').replace(/^-+|-+$/g, '').slice(0, 60) || 'page';
  return `${safe} ${kind} ${stamp}.zcapture.json`;
}

// Design Lab imports captures up to 48 MB (engine dom_import).
const MAX_CAPTURE = 48 * 1024 * 1024;

async function save(json, name) {
  if (json.length > MAX_CAPTURE) throw new Error('The capture is larger than 48 MB: capture a smaller part of the page');
  const url = URL.createObjectURL(new Blob([json], { type: 'application/json' }));
  try {
    await chrome.downloads.download({ url, filename: name, saveAs: false, conflictAction: 'uniquify' });
  } finally {
    setTimeout(() => URL.revokeObjectURL(url), 60000);
  }
}

async function inject(tabId) {
  await chrome.scripting.executeScript({ target: { tabId }, files: ['bridge.js'], world: 'MAIN' });
}

// Runs in the page (MAIN world): one capture, as a JSON string.
async function pageCapture(scope, preScroll) {
  const d = window.__zeronDom;
  if (!d) return JSON.stringify({ error: 'The page script did not start' });
  const r = await d.call({ fn: 'capture', scope, preScroll, post: false });
  return JSON.stringify(r);
}

// Runs in the page (MAIN world): the picker; the first element clicked is
// captured and handed to the relay below with window.postMessage.
function pagePick(nonce, hint) {
  const d = window.__zeronDom;
  if (!d) return 'The page script did not start';
  const done = () => window.removeEventListener('zeron-dom', on);
  const on = async (e) => {
    const m = e.detail;
    if (!m || m.kind !== 'zeron.dom') return;
    if (m.type === 'stop') { done(); return; }
    if (m.type !== 'select' || !m.items || !m.items[0]) return;
    done();
    const item = m.items[0];
    d.call({ fn: 'stop' });
    const cap = await d.call({ fn: 'capture', ref: item.ref, scope: 'element', post: false });
    window.postMessage({ __zeronCapture: nonce, json: JSON.stringify(cap), name: item.component || item.tag || 'element' }, '*');
  };
  window.addEventListener('zeron-dom', on);
  const r = d.call({ fn: 'pick', mode: 'inspect', theme: { hintInspect: hint } });
  return r && r.error ? r.error : '';
}

// Runs in the page (ISOLATED world, where chrome.runtime exists): passes the
// picked capture to the service worker, once, for this nonce only.
function pageRelay(nonce) {
  const on = (e) => {
    if (e.source !== window || !e.data || e.data.__zeronCapture !== nonce || typeof e.data.json !== 'string') return;
    window.removeEventListener('message', on);
    chrome.runtime.sendMessage({ type: 'zeron-capture', json: e.data.json, name: String(e.data.name || 'element') });
  };
  window.addEventListener('message', on);
  setTimeout(() => window.removeEventListener('message', on), 10 * 60 * 1000);
}

// Runs in the page: where the picture was taken.
function pageMeta() {
  const d = window.__zeronDom;
  const url = d && d._scrubUrl ? d._scrubUrl(location.href) : location.origin + location.pathname;
  return { url, title: document.title, viewport: { width: innerWidth, height: innerHeight, dpr: devicePixelRatio, scrollX, scrollY } };
}

function pictureCapture(dataUrl, meta) {
  const vw = meta.viewport.width, vh = meta.viewport.height;
  return {
    format: 'zeron-dom-capture/1', version: 3, url: meta.url, title: meta.title, scope: 'viewport',
    capturedAt: new Date().toISOString(), viewport: meta.viewport,
    origin: { x: meta.viewport.scrollX, y: meta.viewport.scrollY }, nodes: 1, truncated: false,
    fonts: [], warnings: [], assets: { a1: { data: dataUrl } },
    root: { tag: 'img', selector: '', kind: 'raster', rect: { x: 0, y: 0, width: vw, height: vh }, image: { asset: 'a1', fit: 'stretch' } },
  };
}

function readable(e) {
  const m = String(e && e.message || e);
  if (/Cannot access|cannot be scripted|chrome:\/\/|extensions gallery|Missing host permission/i.test(m)) return 'This page can’t be captured';
  return m.length > 140 ? m.slice(0, 140) : m;
}

async function run(kind) {
  const tab = await targetTab();
  if (!tab || tab.id == null) { say('No page to capture', true); return; }
  const host = hostOf(tab.url || '');
  busy(true);
  say(kind === 'element' ? '' : 'Capturing');
  try {
    await inject(tab.id);
    if (kind === 'page' || kind === 'viewport') {
      const [res] = await chrome.scripting.executeScript({ target: { tabId: tab.id }, world: 'MAIN', func: pageCapture,
        args: [kind, kind === 'page' && $('opt-scroll').checked] });
      const json = res && res.result;
      const parsed = JSON.parse(json || '{}');
      if (parsed.error) throw new Error(parsed.error);
      await save(json, fileName(host, kind === 'page' ? 'page' : 'view'));
      say(`Saved ${parsed.nodes || 0} elements to Downloads`);
    } else if (kind === 'element') {
      const nonce = crypto.randomUUID();
      await chrome.scripting.executeScript({ target: { tabId: tab.id }, world: 'ISOLATED', func: pageRelay, args: [nonce] });
      const [res] = await chrome.scripting.executeScript({ target: { tabId: tab.id }, world: 'MAIN', func: pagePick,
        args: [nonce, 'Click an element to capture it, Esc to cancel'] });
      if (res && res.result) throw new Error(res.result);
      if (!new URLSearchParams(location.search).get('tab')) window.close();
      say('Click an element on the page');
    } else if (kind === 'picture') {
      const [res] = await chrome.scripting.executeScript({ target: { tabId: tab.id }, world: 'MAIN', func: pageMeta });
      const dataUrl = await chrome.tabs.captureVisibleTab(tab.windowId, { format: 'png' });
      await save(JSON.stringify(pictureCapture(dataUrl, res.result)), fileName(host, 'picture'));
      say('Saved a picture to Downloads');
    }
  } catch (e) {
    say(readable(e), true);
  } finally {
    busy(false);
  }
}

document.addEventListener('DOMContentLoaded', async () => {
  const buttons = [...document.querySelectorAll('button[data-kind]')];
  for (const b of buttons) b.addEventListener('click', () => run(b.dataset.kind));
  const keys = { p: 'page', v: 'viewport', e: 'element', i: 'picture' };
  document.addEventListener('keydown', (e) => {
    if (e.target && e.target.tagName === 'INPUT' && e.key === ' ') return;
    const k = keys[e.key.toLowerCase()];
    if (k && !e.ctrlKey && !e.metaKey && !e.altKey) { e.preventDefault(); run(k); return; }
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      const i = buttons.indexOf(document.activeElement);
      const n = (i + (e.key === 'ArrowDown' ? 1 : -1) + buttons.length) % buttons.length;
      buttons[i < 0 ? 0 : n].focus();
    }
  });
  buttons[0].focus();
  try { const tab = await targetTab(); $('capture-host').textContent = tab ? hostOf(tab.url || '') : ''; } catch (e) { /* no tab */ }
});
