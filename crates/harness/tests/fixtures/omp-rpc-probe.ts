import { appendFileSync, existsSync } from "node:fs";
import { AssistantMessageEventStream } from "@oh-my-pi/pi-ai";
export default function(pi) {
  pi.on('input', event => {
    if (/^(burst-|late-)/.test(event.text)) {
      setTimeout(() => appendFileSync('probe-inputs.jsonl', JSON.stringify(event.text)+'\n'), 0);
    }
    return { action: 'continue' };
  });
  pi.registerCommand('probe-new', {description:'New native session', handler: async (_args, ctx) => { await ctx.newSession(); }});
  pi.registerCommand('probe-noop', {description:'No model run', handler: async () => {}});
  pi.registerCommand('probe-input', {description:'Input dialog', handler: async (_args, ctx) => { const value = await ctx.ui.input('Probe input'); ctx.ui.notify(`answer:${value}`, 'info'); }});
  pi.registerProvider('zeron-probe', {
    baseUrl:'http://127.0.0.1:1', apiKey:'local-fake-key', api:'zeron-probe-api',
    models:[
      {id:'mock', name:'Local mock', reasoning:true, input:['text','image'], cost:{input:0,output:0,cacheRead:0,cacheWrite:0}, contextWindow:128000,maxTokens:4096},
      ...(existsSync('probe-model-gone') ? [] : [{id:'old', name:'Removed later', reasoning:true, input:['text'], cost:{input:0,output:0,cacheRead:0,cacheWrite:0}, contextWindow:128000,maxTokens:4096}]),
    ],
    streamSimple(model, context, options) {
      const stream = new AssistantMessageEventStream();
      const plain = content => (typeof content === 'string' ? content : (content || []).filter(c=>c.type==='text').map(c=>c.text).join(''))
        .replace(/<system-(reminder|notice)>[\s\S]*?<\/system-\1>\s*/g, '');
      const last = [...context.messages].reverse().find(m => m.role === 'user' && plain(m.content));
      const text = plain(last?.content);
      if (text === 'tools') appendFileSync('probe-tools.jsonl', JSON.stringify((context.tools || []).map(t => t.name))+'\n');
      const system = text === 'system' ? 'system:'+[context.systemPrompt ?? []].flat().join('\n').includes('ZERON-PROBE-INSTRUCTIONS') : undefined;
      const tail = context.messages[context.messages.length - 1];
      const asked = tail?.role === 'toolResult' && tail.toolName === 'ask' ? 'ask-result:'+plain(tail.content) : undefined;
      const echo = text === 'which-model' ? 'model:'+model.id
        : text === 'images' ? 'images:'+(Array.isArray(last?.content) ? last.content.filter(c => c.type === 'image').length : 0)
        : undefined;
      const batch = [];
      for (let i = context.messages.length - 1; i >= 0 && context.messages[i].role === 'user'; i--) {
        const content = plain(context.messages[i].content);
        if (content) batch.unshift(content);
      }
      const gate = text === 'burst hold' ? 'initial' : text.startsWith('burst-') ? 'burst' : text.startsWith('late-') ? 'late' : undefined;
      if (gate) appendFileSync('probe-model-calls.jsonl', JSON.stringify(batch)+'\n');
      const msg = {role:'assistant',content:[], api:model.api, provider:model.provider, model:model.id, usage:{input:10,output:2,cacheRead:0,cacheWrite:0,totalTokens:12,cost:{input:0,output:0,cacheRead:0,cacheWrite:0,total:0}},stopReason:'stop',timestamp:Date.now()};
      (async () => {
        stream.push({type:'start',partial:msg});
        while (gate && !existsSync('probe-release-'+gate) && !options?.signal?.aborted) {
          await new Promise(resolve => setTimeout(resolve, 5));
        }
        await new Promise(resolve => {const t=setTimeout(resolve, text.includes('slow')?500:20);options?.signal?.addEventListener('abort',()=>{clearTimeout(t);resolve();},{once:true});});
        if (options?.signal?.aborted || text === 'error') {
          msg.stopReason = options?.signal?.aborted ? 'aborted' : 'error';msg.errorMessage = 'local mock failure';
          stream.push({type:'error',reason:msg.stopReason,error:msg});stream.end();return;
        }
        if(text === 'trigger-real-worker' && !context.messages.some(m=>Array.isArray(m.content)&&m.content.some(x=>x.type==='toolCall'&&x.id==='role-probe-1'))){
          const call = {type:'toolCall',id:'role-probe-1',name:'task',arguments:{name:'DemoReader',agent:'task',task:'Reply exactly ROLE-PROBE-OK, without using tools.',solutionSpace:'one literal answer'}};
          msg.content.push(call);msg.stopReason='toolUse';
          stream.push({type:'toolcall_start',contentIndex:0,partial:msg});
          stream.push({type:'toolcall_end',contentIndex:0,toolCall:call,partial:msg});
          stream.push({type:'done',reason:'toolUse',message:msg});stream.end();return;
        }
        if (text === 'ask' && !asked) {
          const call = {type:'toolCall', id:'ask-1', name:'ask', arguments:{html:'<form><p>Pick one</p><label><input type="radio" name="pick" value="first" checked>First</label><label><input type="radio" name="pick" value="second">Second</label></form>'}};
          msg.content.push(call);msg.stopReason = 'toolUse';
          stream.push({type:'toolcall_start',contentIndex:0,partial:msg});
          stream.push({type:'toolcall_end',contentIndex:0,toolCall:call,partial:msg});
          stream.push({type:'done',reason:'toolUse',message:msg});stream.end();return;
        }
        msg.content.push({type:'text',text:''});
        stream.push({type:'text_start',contentIndex:0,partial:msg});
        msg.content[0].text = 'MOCK:'+(asked ?? system ?? echo ?? (gate ? batch.join('|') : text));
        stream.push({type:'text_delta',contentIndex:0,delta:msg.content[0].text,partial:msg});
        stream.push({type:'text_end',contentIndex:0,content:msg.content[0].text,partial:msg});
        stream.push({type:'done',reason:'stop',message:msg});stream.end();
      })();
      return stream;
    }
  });
}
