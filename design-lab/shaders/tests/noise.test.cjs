'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const stabilize = require('../lib/noise.cjs').createNoisePass();

const scalar = 'float ramp(float p){float i=floor(p);return mix(hash(i), hash(i+1.), fract(p));}';
const hash = 'float hash(float x){return fract(sin(x)*50.0);}';

function field(dim, fn, count = 2 ** dim) {
  const type = 'vec' + dim;
  const samples = Array.from({length: count}, (_, i) => {
    const bits = i.toString(2).padStart(dim,'0').split('').join('.0, ') + '.0';
    return fn + '(base' + (i ? ' + ' + type + '(' + bits + ')' : '') + ')';
  });
  return 'float field(' + type + ' p){' + type + ' base=floor(p);' +
    'return mix(' + samples[0] + ', ' + samples.slice(1).join('+') + ', fract(p).x);}';
}

test('canonicalize both ends before hashing, preserve scalar seeds and unrelated grain', () => {
  const seed = scalar.replace('hash(i)', 'hash(vec2(i, seed))').replace('hash(i+1.)', 'hash(vec2(i + 1, seed))');
  const grain = 'float grain(vec2 p){return hash21(floor(p));}';
  const result = stabilize(hash + scalar + grain);
  assert.ok(result.includes('clamp(hash(float(int(i) + 1)), 0.0, 1.0)'));
  assert.ok(result.includes('clamp(hash(float(int(i))), 0.0, 1.0)'));
  assert.ok(result.endsWith(grain));
  assert.ok(stabilize(seed).includes('hash(vec2(float(int(i) + 1), seed))'));
  assert.equal(stabilize(result), result);
});

test('canonicalize complete two- and three-dimensional grids without clipping signed gradients', () => {
  for (const dim of [2,3]) {
    const result = stabilize(field(dim, 'grad2'));
    assert.equal(result.split('ivec' + dim + '(base)').length - 1, 2 ** dim);
    assert.ok(!result.includes('clamp'));
    assert.equal(stabilize(result), result);
  }
  const signed = hash.replace('fract(sin(x)*50.0)', 'fract(x) - sin(x)');
  assert.ok(!stabilize(signed + scalar).includes('clamp'));
});

test('ignore incomplete or non-unit grids, mismatched inputs, comments and already integral noise', () => {
  for (const input of [
    field(2, 'hash', 3), field(3, 'hash3', 7), scalar.replace('1.', '1.5'),
    scalar.replace('fract(p)', 'fract(q)'), scalar.replace('hash(i)', 'hash11(i)'),
    '/* ' + scalar + ' */', '// ' + scalar, scalar.replace('float i=floor(p)', 'int i=int(floor(p))'),
  ]) assert.equal(stabilize(input), input);
});
