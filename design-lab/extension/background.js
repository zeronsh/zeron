// Zeron Design capture: saves an element picked on the page (the popup has
// closed by then) to Downloads. Only messages from this extension's own relay
// in a tab are accepted; nothing leaves the machine.
'use strict';

function base64(text) {
  const bytes = new TextEncoder().encode(text);
  let out = '';
  for (let i = 0; i < bytes.length; i += 0x8000) out += String.fromCharCode.apply(null, bytes.subarray(i, i + 0x8000));
  return btoa(out);
}

function fileName(url, name) {
  let host = 'page';
  try { host = new URL(url).host || 'page'; } catch (e) { /* keep */ }
  const d = new Date();
  const p = (n) => String(n).padStart(2, '0');
  const stamp = `${d.getFullYear()}${p(d.getMonth() + 1)}${p(d.getDate())}-${p(d.getHours())}${p(d.getMinutes())}${p(d.getSeconds())}`;
  const clean = (s) => String(s).replace(/[^a-z0-9.-]+/gi, '-').replace(/^-+|-+$/g, '').slice(0, 40);
  return `${clean(host) || 'page'} ${clean(name) || 'element'} ${stamp}.zcapture.json`;
}

chrome.runtime.onMessage.addListener((msg, sender, reply) => {
  if (sender.id !== chrome.runtime.id || !sender.tab || !msg || msg.type !== 'zeron-capture' || typeof msg.json !== 'string') return false;
  // Design Lab imports captures up to 48 MB (engine dom_import)
  if (msg.json.length > 48 * 1024 * 1024) { reply({ error: 'The capture is larger than 48 MB: capture a smaller part of the page' }); return false; }
  try {
    const parsed = JSON.parse(msg.json);
    if (!parsed || parsed.format !== 'zeron-dom-capture/1') { reply({ error: 'not a capture' }); return false; }
  } catch (e) { reply({ error: 'not JSON' }); return false; }
  chrome.downloads.download({ url: 'data:application/json;base64,' + base64(msg.json), filename: fileName(sender.tab.url || '', msg.name), saveAs: false, conflictAction: 'uniquify' })
    .then((id) => reply({ id }), (e) => reply({ error: String(e && e.message || e) }));
  return true;
});
