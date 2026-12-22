// Static, offline HTML import. No JS from the document, disk URLs or network.
'use strict';
const {spawnSync} = require('node:child_process');
const {createHash} = require('node:crypto');
const path = require('node:path');
const {findChromium,loadPlaywright,browserEnv} = require('./lib/browser.cjs');
const origin = 'https://artifact.invalid';
const types = {html:'text/html',htm:'text/html',css:'text/css',svg:'image/svg+xml',
  jpg:'image/jpeg',jpeg:'image/jpeg',png:'image/png',webp:'image/webp',gif:'image/gif',avif:'image/avif',
  woff:'font/woff',woff2:'font/woff2',ttf:'font/ttf',otf:'font/otf'};
const policy = "default-src 'none'; script-src 'none'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self' data:; base-uri 'none'; form-action 'none'; frame-src 'none'; object-src 'none'";

function filesFor(raw,zip) {
  if (!zip) return new Map([['index.html',raw]]);
  const proc = spawnSync('python3',['-I',path.join(__dirname,'artifact_zip.py')],
    {input:raw,maxBuffer:36*1024*1024,timeout:3500});
  if (proc.status !== 0) throw Error('Invalid or oversized ZIP');
  return new Map(Object.entries(JSON.parse(proc.stdout)).map(([k,v])=>[k,Buffer.from(v,'base64')]));
}

// Match engine/images.luau's content id over canonical base64.
function imageKey(bytes) {
  const s = Buffer.from(bytes.toString('base64'));
  for (let i=s.length-1; i>=0 && s[i]===61; i--) s[i]=0; // omit '=' padding
  let a=1,b=7;
  for (let i=0;i<s.length;i+=4) {
    const w=s.readUInt32LE(i);
    a=(a*1000003+w)%2147483647;
    b=(b*999983+w)%2147483629;
  }
  return 'p1-'+[a,b].map(n=>n.toString(16).padStart(8,'0')).join('')+bytes.length.toString(16);
}

// Evaluated by the importer. Preserve measured positions without applying a
// second layout algorithm. Complex paint is kept in the reference screen.
function layout() {
  const children=[], crops=[];
  const scripts=!!document.querySelector('script');
  const width=innerWidth,height=Math.min(8192,Math.max(innerHeight,document.documentElement.scrollHeight));
  let count=0, omitted=0;
  const ctx=document.createElement('canvas').getContext('2d',{willReadFrequently:true});
  function color(value) {
    ctx.clearRect(0,0,1,1);
    ctx.fillStyle=value;
    ctx.fillRect(0,0,1,1);
    const a=ctx.getImageData(0,0,1,1).data;
    if (a[3]) return '#'+Array.from(a,n=>n.toString(16).padStart(2,'0')).join('');
  }
  function box(r) {return {x:r.x,y:r.y,width:r.width,height:r.height};}
  function visit(el,opacity,depth) {
    if (++count>4500 || depth>64 || children.length>4500) throw Error('Too many layers');
    const style=getComputedStyle(el),r=el.getBoundingClientRect();
    opacity*=Number(style.opacity);
    if (style.display==='none' || !opacity || style.visibility==='hidden') return;
    const tag=el.localName;
    const name=(el.getAttribute('aria-label')||el.id||tag).slice(0,100);
    const visible=r.width>0 && r.height>0 && r.right>0 && r.bottom>0 && r.x<width && r.y<height;
    if (visible && ['img','svg','picture'].includes(tag)) {
      if (crops.length<40) {
        crops.push({index:children.length,x:Math.max(0,r.x),y:Math.max(0,r.y),
          width:Math.min(width,r.right)-Math.max(0,r.x),height:Math.min(height,r.bottom)-Math.max(0,r.y)});
        children.push({type:'rectangle',name,...box(r)});
      } else omitted++;
      return;
    }
    if (visible) {
      const fill=color(style.backgroundColor);
      const border=parseFloat(style.borderTopWidth), stroke=color(style.borderTopColor);
      if (fill || (border && stroke)) {
        const item={type:'rectangle',name,...box(r),fill,opacity,cornerRadius:parseFloat(style.borderTopLeftRadius)||0};
        if (border && stroke) item.stroke={thickness:border,fill:stroke,align:'inside'};
        children.push(item);
      }
      if (style.backgroundImage!=='none'||style.transform!=='none'||style.filter!=='none') omitted++;
    }
    for (const n of el.childNodes) {
      if (n.nodeType===1) visit(n,opacity,depth+1);
      if (n.nodeType!==3 || !n.data.trim() || tag==='script'||tag==='style') continue;
      const range=document.createRange();
      range.selectNodeContents(n);
      const t=range.getBoundingClientRect();
      if (t.width<=0 || t.height<=0 || t.top>=height || t.left>=width) continue;
      const content=n.data.trim().replace(/\s+/g,' ');
      const fill=color(style.color);
      if (!fill) continue;
      children.push({type:'text',name:content.slice(0,64),content,...box(t),opacity,fill,
        fontFamily:style.fontFamily.split(',')[0].trim().replace(/["']/g,''),fontWeight:parseInt(style.fontWeight)||400,
        fontSize:parseFloat(style.fontSize),letterSpacing:parseFloat(style.letterSpacing)||0,
        textGrowth:range.getClientRects().length>1?'fixed_width':'auto'});
    }
  }
  visit(document.documentElement,1,0);
  const background=color(getComputedStyle(document.documentElement).backgroundColor)
    || color(getComputedStyle(document.body).backgroundColor) || '#ffffff';
  return {children,crops,scripts,width,height,background,omitted,truncated:document.documentElement.scrollHeight>height};
}

async function convert(raw,zip=false) {
  if (!raw.length || raw.length>8*1024*1024) throw Error('Choose an artifact up to 8 MiB');
  const files=filesFor(raw,zip);
  const candidates=[...files.keys()].filter(n=>/\.html?$/i.test(n));
  const entry=candidates.find(n=>n==='index.html')||candidates.find(n=>/(^|\/)index\.html?$/i.test(n))||
    (candidates.length===1 && candidates[0]);
  if (!entry) throw Error('Export a standalone HTML file or a ZIP with index.html');
  const browser=await loadPlaywright().chromium.launch({executablePath:findChromium(),headless:true,env:browserEnv(),
    chromiumSandbox:true,args:['--host-resolver-rules=MAP * ~NOTFOUND','--no-proxy-server','--disable-background-networking','--disable-sync','--disable-component-update']});
  let timeout;
  try {
    const ctx=await browser.newContext({javaScriptEnabled:false,serviceWorkers:'block',acceptDownloads:false,
      offline:true,viewport:{width:1440,height:900},reducedMotion:'reduce'});
    let blocked=0,loaded=false;
    await ctx.route('**/*',async route=>{
      const req=route.request(),url=new URL(req.url());
      let key;
      try {key=decodeURIComponent(url.pathname.slice(1));} catch {}
      const main=req.isNavigationRequest();
      if (url.origin!==origin || !files.has(key) || (main && (loaded || key!==entry))) {
        blocked++;
        return route.abort();
      }
      if (main) loaded=true;
      const mime=types[path.extname(key).slice(1).toLowerCase()];
      return route.fulfill({body:files.get(key),contentType:mime+(mime.startsWith('text/')?'; charset=utf-8':''),
        headers:{'Content-Security-Policy':policy,'X-Content-Type-Options':'nosniff','X-DNS-Prefetch-Control':'off'}});
    });
    const page=await ctx.newPage();
    page.on("console", msg => { if (/Content Security Policy|Content-Security-Policy/i.test(msg.text())) blocked++; });
    page.setDefaultTimeout(6000);
    timeout=setTimeout(()=>browser.close().catch(()=>{}),18000);
    timeout.unref();
    await page.goto(origin+'/'+entry.split('/').map(encodeURIComponent).join('/'));
    await page.evaluate(()=>document.fonts.ready.then(()=>true));
    const data=await page.evaluate(layout);
    const {children,crops,width,height}=data;
    if (data.scripts && !children.some(n=>n.type==='text') && !crops.length) throw Error('This artifact needs JavaScript. Export a rendered HTML snapshot instead.');
    const assets=new Map();
    async function picture(clip) {
      const bytes=await page.screenshot({type:'png',clip,animations:'disabled'});
      const key=imageKey(bytes);
      assets.set(key,{key,base64:bytes.toString('base64')});
      return {type:'image',url:'media:'+key,mode:'cover'};
    }
    const ref=await picture({x:0,y:0,width,height});
    for (const {index,...clip} of crops) {
      Object.assign(children[index],clip,{fill:await picture(clip)});
    }
    children.forEach((n,i)=>{n.id='layer'+i;});
    const frame={type:'frame',width,height,y:0,layout:'none',clip:true};
    const doc={version:'1.0',children:[
      {...frame,id:'editable',name:'Editable layout',x:0,fill:data.background,children},
      {...frame,id:'reference',name:'HTML reference',x:width+100,fill:ref}]};
    const warnings=[];
    if (data.scripts) warnings.push('Static HTML only. Artifact scripts were left off.');
    if (blocked) warnings.push('Some resources were missing or blocked.');
    if (data.omitted) warnings.push('Some styles appear only in the reference.');
    if (data.truncated) warnings.push('Page limited to 8192 px.');
    const bundle={format:'zeron-review/1',document:{id:'artifact-'+createHash('sha256').update(raw).digest('hex').slice(0,24),name:'Artifact',version:1},
      snapshot:{text:JSON.stringify(doc)},assets:[...assets.values()],links:[...assets.keys()].map(key=>({key,url:'media:'+key})),comments:[]};
    const text=JSON.stringify(bundle);
    if (Buffer.byteLength(text)>14*1024*1024) throw Error('Artifact is too large for one design');
    return {text,warnings};
  } finally {clearTimeout(timeout); await browser.close();}
}
module.exports={convert};
