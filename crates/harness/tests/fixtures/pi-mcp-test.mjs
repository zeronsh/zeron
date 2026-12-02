import assert from 'node:assert/strict';
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createInterface } from 'node:readline';
import { pathToFileURL } from 'node:url';

if (process.argv[2] === 'server') {
  createInterface({input: process.stdin}).on('line', line => {
    const msg = JSON.parse(line);
    let result;
    if (msg.method === 'initialize') result = {protocolVersion: '2024-11-05', capabilities: {tools:{}}, serverInfo: {name:'test',version:'1'}};
    else if (msg.method === 'tools/list') result = {tools:['whoami','create_chat','create_chats','read_chat','send_message','wait_for_turn','env_check'].map(name => ({name,description:'Zeron delegation',inputSchema:{type:'object',properties:{mode:{type:'string'}}}}))};
    else if (msg.method === 'tools/call') {
      if (msg.params.arguments.mode === 'hang') return;
      if (msg.params.arguments.mode === 'crash') process.exit(1);
      if (msg.params.name === 'env_check') {
        result = {
          content: [{
            type: 'text',
            text: JSON.stringify({
              own: process.env.ZERON_CHAT_ID ?? null,
              leakedSibling: process.env.SIBLING_GATEWAY_TOKEN ?? null,
              leakedApiKey: process.env.ANTHROPIC_API_KEY ?? null,
              leakedRunFile: process.env.ZERON_MCP_RUN_FILE ?? null,
              hasPath: Boolean(process.env.PATH || process.env.Path),
            }),
          }],
          isError: false,
        };
      } else {
        result = {content:[{type:'text',text:process.env.ZERON_CHAT_ID}], isError:msg.params.arguments.mode === 'error'};
      }
    } else return;
    process.stdout.write(JSON.stringify({jsonrpc:'2.0', id:msg.id, result})+'\n');
  });
} else {
  // Pollute the host process env with unrelated secrets & sibling credentials
  // to prove the bridge child environment allowlist strips all of them.
  process.env.SIBLING_GATEWAY_TOKEN = 'secret-sibling-token';
  process.env.ANTHROPIC_API_KEY = 'sk-ant-secret';
  process.env.ZERON_MCP_RUN_FILE = '/tmp/should-not-leak';

  const template = readFileSync(process.argv[2], 'utf8');
  const dir = mkdtempSync(join(tmpdir(), 'zeron-pi-mcp-test-'));
  try {
    let idx = 0;
    for (const chat of ['first', 'second']) {
      idx++;
      const cfgPath = join(dir, `zeron-mcp-${idx}.json`);
      const extPath = join(dir, `zeron-mcp-${idx}.mjs`);
      writeFileSync(
        cfgPath,
        JSON.stringify({
          name: 'zeron',
          command: process.execPath,
          args: [process.argv[1], 'server'],
          env: { ZERON_CHAT_ID: chat },
        }),
        { mode: 0o600 },
      );
      const source = template.replace(
        'const CONFIG_FILE = null;',
        `const CONFIG_FILE = ${JSON.stringify(cfgPath)};`,
      );
      writeFileSync(extPath, source, { mode: 0o600 });

      const { default: extension, loadPrivateConfig } = await import(pathToFileURL(extPath).href);
      // Config file must be unlinked immediately on extension import before any turn runs.
      assert.equal(existsSync(cfgPath), false, 'private config file must be unlinked on module load');

      // Finding #3 (Round 4): non-ENOENT unlink failure MUST fail attachment load
      // rather than continuing with credentials left on disk; ENOENT is tolerated.
      if (idx === 1) {
        const stuckPath = join(dir, 'stuck-config.json');
        writeFileSync(stuckPath, JSON.stringify({ name: 'zeron', command: 'echo', args: [], env: {} }), { mode: 0o600 });
        assert.throws(
          () => loadPrivateConfig(stuckPath, () => {
            const err = new Error('permission denied');
            err.code = 'EACCES';
            throw err;
          }),
          /failed to unlink private configuration file/,
        );
        const alreadyGone = loadPrivateConfig(stuckPath, () => {
          const err = new Error('already gone');
          err.code = 'ENOENT';
          throw err;
        });
        assert.equal(alreadyGone.name, 'zeron');
        rmSync(stuckPath, { force: true });
      }

      const handlers = {}, tools = {};
      extension({on:(event,fn)=>handlers[event]=fn,registerTool:tool=>tools[tool.name]=tool});
      try {
        await handlers.session_start();
        for (const name of ['create_chat','create_chats','read_chat','send_message','wait_for_turn']) {
          assert.equal((await tools[`zeron_${name}`].execute('delegation',{})).content[0].text, chat);
        }
        const envCheck = JSON.parse((await tools.zeron_env_check.execute('env', {})).content[0].text);
        assert.deepEqual(envCheck, {
          own: chat,
          leakedSibling: null,
          leakedApiKey: null,
          leakedRunFile: null,
          hasPath: true,
        });
        const tool = tools.zeron_whoami;
        assert.equal(tool.parameters.type,'object');
        const result = await tool.execute('call',{});
        assert.equal(result.content[0].text,chat);
        await assert.rejects(tool.execute('call',{mode:'error'}), new RegExp(chat));
        const controller = new AbortController();
        const waiting = tool.execute('call',{mode:'hang'},controller.signal);
        controller.abort();
        await assert.rejects(waiting,/cancelled/);
        await assert.rejects(tool.execute('call',{mode:'crash'}),/exited/);
        assert.equal(handlers.message_end, undefined, "native RPC reports provider failures directly");
        // Restarting the session must reuse in-memory config even though cfgPath is already unlinked.
        await handlers.session_start();
        assert.equal((await tools.zeron_whoami.execute('call',{})).content[0].text,chat);
      } finally { handlers.session_shutdown(); }
      await assert.rejects(tools.zeron_whoami.execute('call',{}),/not connected/);
    }
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}
