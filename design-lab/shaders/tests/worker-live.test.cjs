const test = require('node:test');
const assert = require('node:assert/strict');
const {PassThrough} = require('node:stream');
const {loop} = require('../worker.cjs');

test('live frames keep flowing during a slow export', {timeout:3000}, async () => {
  const input = new PassThrough(), output = new PassThrough();
  let complete;
  const replies = [];
  const jobs = [{ticket:"export"}, {kind:"live",ticket:"live"}];
  output.on('data', chunk => {
    if (input.writableEnded) return;
    const req = JSON.parse(chunk);
    if (req.ticket) {
      replies.push(req.ticket);
      input.write('{"accepted":true}\n');
      if (req.ticket === "live") complete({ticket:"export"});
      else input.end();
    } else {
      input.write(JSON.stringify(jobs.shift() || {idle:true})+"\n");
    }
  });
  await assert.rejects(loop(input, output, {
    live:{frame:async job=>({ticket:job.ticket}), close:async()=>{}},
    render:()=>new Promise(resolve=>{complete=resolve}), provider:null, idleMs:1
  }), /bridge closed/);
  assert.deepEqual(replies, ["live","export"]);
});
