'use strict';

// One GLSL pass for the native translator and the local gallery (serialized
// by Playwright). Only touch interpolated noise with a complete unit cell.
// Random film grain, cell IDs, palette indices and simplex noise stay intact.
function createNoisePass() {
  const cell = /\b(float|vec[23])\s+(\w+)\s*=\s*floor\s*\(\s*(\w+)\s*\)([^{}]*)/g;
  const unitHash = /\b(?:float|vec[23])\s+(\w+)\s*\([^{};]*\)\s*\{[^{}]*?\breturn\s+fract\s*(\([^;]*\))\s*;\s*\}/g;
  const hash = '(hash(?:11|12|21|22|3)?|h12|grad2)';
  const one = '1(?:\\.0*)?';

  function rewrite(normalized, whole, type, index, point, body) {
    if (!/\bmix\s*\(/.test(body) || !new RegExp('\\bfract\\s*\\(\\s*' + point + '\\s*\\)').test(body)) return whole;
    const dim = type === 'float' ? 1 : Number(type[3]);
    const intType = dim === 1 ? 'int' : 'i' + type;
    const unit = dim === 1 ? one : type + '\\s*\\(\\s*' +
      Array(dim).fill('[01](?:\\.0*)?').join('\\s*,\\s*') + '\\s*\\)';
    const position = index + '\\b(?:\\s*\\+\\s*(' + unit + '))?';
    // A 1D field can also pass a separate, fractional seed as its second component.
    const arg = dim === 1 ? '(vec2\\s*\\(\\s*)?' + position + '(\\s*,\\s*\\w+\\s*\\))?' : '()' + position + '()';
    const calls = new RegExp('\\b' + hash + '\\s*\\(\\s*' + arg + '\\s*\\)', 'g');
    const corners = new Set();
    let sampler;
    const result = body.replace(calls, (original, fn, prefix, offset, suffix) => {
      const key = fn + (suffix || '');
      if (!!prefix !== !!suffix || (sampler && key !== sampler)) return original;
      sampler = key;
      const delta = offset ? offset.replace(/\.0*/g, '').replace(/\s/g, '') : '';
      corners.add(delta ? delta.replace(type, '').replace(/[(),]/g, '') : '0'.repeat(dim));
      // Keep the addition integral through the shared corner, then convert
      // once. Otherwise a GPU can contract (cell + 1) * seed differently
      // from the same point evaluated as the next cell's base.
      const step = delta ? ' + ' + delta.replace(type, intType) : '';
      const p = type + '(' + intType + '(' + index + ')' + step + ')';
      const sample = fn + '(' + (prefix || '') + p + (suffix || '') + ')';
      // Only the unit interval hashes return fract(). Keep that range
      // explicit before mix to avoid reassociation with the interpolation.
      // grad2 returns signed gradients and must keep both signs.
      return normalized.has(fn) ? 'clamp(' + sample + ', 0.0, 1.0)' : sample;
    });
    if (corners.size !== 2 ** dim) return whole;
    return whole.slice(0, whole.length - body.length) + result;
  }
  return function stabilize(source) {
    // Keep comments out of pattern matching and preserve source locations.
    const clean = source.replace(/\/\*[\s\S]*?\*\/|\/\/[^\n]*/g, s => s.replace(/[^\n]/g, ' '));
    const normalized = new Set();
    for (const [, name, expr] of clean.matchAll(unitHash)) {
      // Reject expressions like fract(x) - sin(y) with a signed result.
      let depth = 0;
      for (let i = 0; i < expr.length; i++) {
        if (expr[i] === '(') depth++;
        if (expr[i] === ')' && --depth === 0) {
          if (i === expr.length - 1) normalized.add(name);
          break;
        }
      }
    }
    let output = '', cursor = 0;
    for (const match of clean.matchAll(cell)) {
      const [whole, type, index, point, body] = match;
      const start = match.index;
      const original = source.slice(start, start + whole.length);
      if (original !== whole) continue;
      output += source.slice(cursor, start) + rewrite(normalized, whole, type, index, point, body);
      cursor = start + whole.length;
    }
    return output + source.slice(cursor);
  };
}

module.exports = { createNoisePass };

// Batch native assembly in one Node process, without a temporary source tree.
if (require.main === module) {
  const sources = JSON.parse(require('node:fs').readFileSync(0, 'utf8'));
  process.stdout.write(JSON.stringify(sources.map(createNoisePass())));
}
