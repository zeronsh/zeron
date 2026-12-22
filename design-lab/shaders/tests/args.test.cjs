'use strict';
const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const os = require('os');
const path = require('path');
const { parseArgs, validate, UsageError } = require('../lib/args.cjs');

const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'shader-args-'));
const gallery = path.join(dir, 'gallery.html');
fs.writeFileSync(gallery, '<!doctype html><title>stub</title>');
const pngFile = path.join(dir, 'in.png');
fs.writeFileSync(pngFile, Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 0]));
const textFile = path.join(dir, 'in.png.txt');
fs.writeFileSync(textFile, 'console.log(1)');
test.after(() => fs.rmSync(dir, { recursive: true, force: true }));

const v = (...a) => validate(parseArgs([...a, '--gallery', gallery]));
const bad = (re, ...a) => assert.throws(() => v(...a), (e) => e instanceof UsageError && re.test(e.message));

test('defaults for --all', () => {
  const o = v('--all', '--out', dir);
  assert.equal(o.all, true);
  assert.equal(o.width, 480); assert.equal(o.height, 270);
  assert.equal(o.maxBytes, 350000);
  assert.equal(o.fit, 'cover');
  assert.equal(o.shape, 'Type'); assert.equal(o.text, 'Aa');
});

test('single id options parse', () => {
  const o = v('--id', 'chrome', '--out', dir, '--width=800', '--height', '600', '--time', '2.5',
    '--uniforms', '{"u_depth":12,"u_tint":"#ff8800","u_v":[1,2]}', '--text', 'Hi', '--shape', 'circle',
    '--image', pngFile, '--gif', '--fps', '10', '--duration', '1', '--preset', '2');
  assert.equal(o.id, 'chrome');
  assert.equal(o.width, 800); assert.equal(o.time, 2.5);
  assert.deepEqual(o.uniforms, { u_depth: 12, u_tint: '#ff8800', u_v: [1, 2] });
  assert.equal(o.shape, 'Circle');
  assert.equal(o.preset, 2);
  assert.equal(o.gif, true);
  assert.equal(o.maxBytes, null);
  assert.equal(typeof o.image.b64, 'string');
});

test('rejects bad input', () => {
  bad(/exactly one/, '--out', dir);
  bad(/exactly one/, '--all', '--id', 'x', '--out', dir);
  bad(/unknown argument/, '--all', '--out', dir, '--eval', '1');
  bad(/--out/, '--all');
  bad(/shader id/, '--id', '../etc', '--out', dir);
  bad(/shader id/, '--id', 'a;b', '--out', dir);
  bad(/whole number/, '--id', 'a', '--out', dir, '--width', '1e3');
  bad(/16\.\.4096/, '--id', 'a', '--out', dir, '--width', '5');
  bad(/non-negative number/, '--id', 'a', '--out', dir, '--time', '-1');
  bad(/not valid JSON/, '--id', 'a', '--out', dir, '--uniforms', '{u_a:1}');
  bad(/JSON object/, '--id', 'a', '--out', dir, '--uniforms', '[1]');
  bad(/bad uniform name/, '--id', 'a', '--out', dir, '--uniforms', '{"__proto__":1}');
  bad(/must be a number/, '--id', 'a', '--out', dir, '--uniforms', '{"u_a":"alert(1)"}');
  bad(/must be a number/, '--id', 'a', '--out', dir, '--uniforms', '{"u_a":[1,2,3,4,5]}');
  bad(/single --id/, '--all', '--out', dir, '--uniforms', '{"u_a":1}');
  bad(/printable/, '--id', 'a', '--out', dir, '--text', 'a\u0007b');
  bad(/printable/, '--id', 'a', '--out', dir, '--text', 'x'.repeat(65));
  bad(/--shape/, '--id', 'a', '--out', dir, '--shape', 'star');
  bad(/PNG, JPEG/, '--id', 'a', '--out', dir, '--image', textFile);
  bad(/not found/, '--id', 'a', '--out', dir, '--image', path.join(dir, 'missing.png'));
  bad(/--fit/, '--id', 'a', '--out', dir, '--fit', 'stretch');
  bad(/--gpu/, '--id', 'a', '--out', dir, '--gpu', 'metal');
  bad(/too many frames/, '--id', 'a', '--out', dir, '--gif', '--duration', '20', '--fps', '50');
  assert.throws(() => validate(parseArgs(['--all', '--out', dir, '--gallery', path.join(dir, 'nope.html')])), /gallery not found/);
});
