'use strict';
const {test} = require('node:test');
const assert = require('node:assert/strict');
const {execFileSync} = require('node:child_process');
const {convert} = require('../artifact.cjs');

function zip(files) {
  return execFileSync('python3',['-I','-c',`
import sys, io, zipfile, json
buffer=io.BytesIO()
with zipfile.ZipFile(buffer,'w') as archive:
    for k,v in json.load(sys.stdin).items():
        archive.writestr(k,v)
sys.stdout.buffer.write(buffer.getvalue())`],{input:JSON.stringify(files)});
}
test('rejects unsafe paths, missing entry and oversized files',async()=>{
  await assert.rejects(convert(zip({'../index.html':'ignored'}),true),/ZIP/);
  await assert.rejects(convert(zip({'app.jsx':'ignored'}),true),/standalone/);
  await assert.rejects(convert(Buffer.alloc(8388609)),/8 MiB/);
});
const skip=!!process.env.SHADER_SKIP_BROWSER;
test('nested ZIP resolves only local assets, creates editable layers and reference',{skip},async()=>{
  const files={'app/index.html':`<!doctype html><link rel="stylesheet" href="./style.css">
    <h1>Local test</h1><script>document.body.textContent='executed'</script>
    <img src="local.svg"><link rel="stylesheet" href="https://example.invalid/no.css">`,
    'app/style.css':'body{background:#223344}h1{font-size:72px}',
    'app/local.svg':'<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><circle cx="4" cy="4" r="4" fill="red"/></svg>'};
  const result=await convert(zip(files),true);
  const b=JSON.parse(result.text);
  const [edit,ref]=JSON.parse(b.snapshot.text).children;
  assert.equal(edit.fill,'#223344ff');
  assert.equal(edit.children.find(l=>l.content==='Local test').fontSize,72);
  assert.equal(b.assets.length,2);
  assert.ok(ref.x>edit.width);
  assert.ok(b.links.some(l=>l.url===ref.fill.url));
  assert.ok(!result.text.includes('executed'));
  assert.match(result.warnings.join(' '),/scripts/);
  assert.match(result.warnings.join(' '),/blocked/);
});
test('script-only app reports why no screen can be captured',{skip},async()=>{
  await assert.rejects(convert(Buffer.from('<div id="root"></div><script>run()</script>')),/JavaScript/);
});
