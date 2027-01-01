import assert from 'node:assert/strict';
import { pathToFileURL } from 'node:url';

const { createExtension } = await import(pathToFileURL(process.argv[2]));
function load(history) {
  const sent = [];
  const handlers = [];
  createExtension(history)({
    on: (event, handler) => { assert.equal(event, 'session_start'); handlers.push(handler); },
    sendMessage: (message, options) => sent.push({ message, options }),
  });
  return { sent, start: () => handlers.forEach(handler => handler({ type: 'session_start' })) };
}

const loaded = load({ id: 'h1', text: 'Remember PINEAPPLE' });
assert.equal(loaded.sent.length, 0, 'nothing before the session starts');
loaded.start();
loaded.start();
assert.deepEqual(loaded.sent, [{
  message: { customType: 'zeron-history', content: 'Remember PINEAPPLE', display: false, details: { id: 'h1' } },
  options: { triggerTurn: false },
}], 'added once, with no model turn, and not to a session started later');

const empty = load(null);
empty.start();
assert.equal(empty.sent.length, 0);
