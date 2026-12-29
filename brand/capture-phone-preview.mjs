/* Private capture helper: source renderer only, deterministic fictional JSON, no engine or pairing. */
import {readFileSync, mkdirSync, writeFileSync} from 'node:fs'
import {join, resolve} from 'node:path'
import {createRequire} from 'node:module'
import {execFileSync} from 'node:child_process'
import assert from 'node:assert/strict'
const root=resolve(process.argv[2]??'.'), out=resolve(process.argv[3]??'phone-capture')
const revision=execFileSync('git',['rev-parse','HEAD'],{cwd:root,encoding:'utf8'}).trim()
const base='b4591b337dbd4cebbf1cf5f04d5cc2644d610962'
assert.equal(execFileSync('git',['diff','--name-only',base,'--','src/remote/page','desktop/src/markdown.mjs','desktop/public/brands','brand/spool-mark.svg','brand/spool-app-icon.png'],{cwd:root,encoding:'utf8'}),'','Use the pinned phone renderer')
const read=name=>readFileSync(join(root,name))
const at=Date.parse('2026-12-28T09:41:45Z')/1000
const call=(id,worker,start,role='writer')=>({run:id,job:id,marks:[],calls:[{worker,outcome:'working',role,step:1,start:at-start,end:null}]})
const active = [
  ['filter-rows', 'codex', 94], ['check-time-zones', 'claude', 248, 'reader'],
  ['chart-labels', 'gemini', 321], ['invoice-layout', 'devin', 377],
  ['undo-edit', 'codex-studio', 487], ['keyboard-search', 'claude-local', 594],
]
const waiting = ['publish-notes','review-draft','check-index']
const allowance = (left, hours) => ({
  kind:'observed', observed_at:at-30, observed_remaining_bps:left*100, valid_until:at+3600, reset_at:at+hours*3600,
})
const fixture={
 version:1, as_of:at, name:'Example factory', elsewhere:null,
 queue:{counts:{verified:24,running:active.length,queued:waiting.length},consumer_active:true,paused:false,stopping:false,storage:{}},
 still:[],inbox:{entries:[{id:'fixture-decision',kind:'question',ask:'Review the sample export?',why:'The export passed its checks. Is it ready to share?',from:'codex',answers:[{id:'yes',away:true,label:'Accept result',then:'Record the verified change.'},{id:'no',away:true,label:'Request another pass',then:'Send the example back for another check.'}]}],done:[],always:[]},
 jobs:[
   ...waiting.map((id,i)=>({id,status:'queued',writer:i===1?'claude':'codex',updated_at:at-60-i*10})),
   {id:'sample-export',status:'verified',writer:'codex',updated_at:at-900},
   ...active.map(([id,writer,elapsed])=>({id,status:'running',writer,updated_at:at-elapsed})),
 ],
 runs:active.map(row=>call(...row)),
 allowances:{'claude-week':allowance(73,103),'codex-week':allowance(86,134),'gemini-week':allowance(64,51),'devin-week':allowance(42,68)},
 groups:{},workers:Object.fromEntries(active.map(([,id],i)=>[id,{peer:[1,3,4].includes(i)?'studio':'local',windows:[id.split('-')[0]+'-week']}])),
 computers:{local:{observed_at:at-30,cpu_busy_bps:1200,ram_available_bytes:42949672960},studio:{observed_at:at-30,cpu_busy_bps:2200,ram_available_bytes:17179869184}},
 improve:null,teammates:{},can:{leader:true,start:null},
}
const html=read('src/remote/page/index.html').toString()
const source=read('src/remote/page/app.js').toString()
const sentinel='const code = /^#pair='
const bottom=source.indexOf(sentinel)
assert.ok(bottom>0&&source.slice(bottom).includes('if (device) start()'))
// Replace the transport entrypoint only. All renderer functions, CSS and asset bytes are unchanged.
// No synthetic device token, localStorage auth, session/pairing, engine, or actual fetch.
const preview=source.slice(0,bottom)+`
Date.now=()=>${at*1000}
device=null
data=${JSON.stringify(fixture)}
skew=0
app.replaceChildren(head,view,h('div.foot',dock,bar))
show('now')
`
const assets=new Map([
 ['/',['text/html',html]],['/app.js',['text/javascript',preview]],
 ['/app.css',['text/css',read('src/remote/page/app.css')]],
 ['/markdown.mjs',['text/javascript',read('desktop/src/markdown.mjs')]],
 ['/spool.svg',['image/svg+xml',read('brand/spool-mark.svg')]],
 ['/icon.png',['image/png',read('brand/spool-app-icon.png')]],
 ['/app.webmanifest',['application/manifest+json',read('src/remote/page/app.webmanifest')]],
 ['/api/cost',['application/json',JSON.stringify({words:'Example: 24 verified changes in the last day.'})]],
 ['/api/leader',['application/json',JSON.stringify({turns:[{id:'example-turn',message:'What should run next?',status:'map',at:at-45,answer:'Six agents are working. Three jobs are waiting. Review the sample export in your inbox, then check the release notes.'}]})]],
 ['/brands/anthropic.svg',['image/svg+xml',read('desktop/public/brands/anthropic.svg')]],
 ['/brands/openai.svg',['image/svg+xml',read('desktop/public/brands/openai.svg')]],
 ['/brands/claude.svg',['image/svg+xml',read('desktop/public/brands/claude.svg')]],
 ['/brands/codex.svg',['image/svg+xml',read('desktop/public/brands/codex.svg')]],
])
for (const name of ['gemini','xai','devin','zai']) assets.set('/brands/'+name+'.svg',['image/svg+xml',read('desktop/public/brands/'+name+'.svg')])
mkdirSync(out,{recursive:true})
if(process.argv.includes('--emit-fixture')){
 for(const [path,[mime,body]] of assets){
  const file=join(out,path==='/'?'index.html':path.slice(1))
  mkdirSync(resolve(file,'..'),{recursive:true})
  writeFileSync(file,body)
 }
 writeFileSync(join(out,'fixture.json'),JSON.stringify({revision,fixture,rendering:'Exact phone renderer; fictional state injected instead of bootstrap; no engine/pairing/account'},null,2)+'\n')
 process.exit(0)
}
const require=createRequire(join(root,'desktop/package.json'))
const {chromium}=require('@playwright/test')
const browser=await chromium.launch({executablePath:process.env.SPOOL_TEST_CHROME})
let captured
try {
 for(const scheme of ['light','dark']){
  const context=await browser.newContext({viewport:{width:390,height:844},deviceScaleFactor:2,isMobile:true,hasTouch:true,
    colorScheme:scheme,reducedMotion:'reduce',serviceWorkers:'block',offline:true,permissions:[],locale:'en-US',timezoneId:'UTC'})
  const denied=[],errors=[]
  await context.route('**/*',route=>{
   const url=new URL(route.request().url()),asset=url.origin==='https://phone.example.test'&&assets.get(url.pathname)
   if(!asset||route.request().method()!=='GET'){denied.push(route.request().url());return route.abort()}
   return route.fulfill({contentType:asset[0],body:asset[1]})
  })
  const page=await context.newPage()
  page.on('pageerror',e=>errors.push(e.message))
  await page.goto('https://phone.example.test/')
  await page.getByRole('heading',{name:'6 agents working'}).waitFor()
  for (const name of ['Pause','Stop','1 item waiting for you. Open inbox']) {
    assert.equal(await page.getByRole('button',{name,exact:true}).isVisible(),true)
  }
  const nav=page.getByRole('navigation',{name:'Views'})
  const home=page.locator('.home-thread')
  assert.equal(await page.getByRole('region',{name:'Working now'}).locator('article').count(),6)
  assert.deepEqual(await home.locator('text').allTextContents(),['2','2','1','1'])
  assert.deepEqual(await home.locator('image').evaluateAll(items=>items.map(el=>el.getAttribute('href'))),
    ['codex','claude','gemini','devin'].map(id=>'/brands/'+id+'.svg'))
  // Use the app's artwork with local site paths. Apply the site's existing
  // monochrome filter to a group, as WebKit can ignore it on SVG images.
  const drawing={
    loop:await home.evaluate(el=>{
      const clone=el.cloneNode(true)
      const devin=clone.querySelector('image.devin'),ink=document.createElementNS(el.namespaceURI,'g')
      ink.setAttribute('filter','url(#factory-ink)')
      devin.replaceWith(ink)
      ink.append(devin)
      return clone.outerHTML.replaceAll('/brands/','/marks/').replaceAll('class="mark ','class="')
    }),
    tabs:await nav.innerHTML().then(html=>html.replace(' aria-current="page"','')),
  }
  const css=read('src/remote/page/app.css').toString()
  const orbit=css.match(/@keyframes home-orbit\{[\s\S]+?\n\}/)[0]
  const example={...drawing,orbit}
  if(captured) assert.deepEqual(captured,example)
  captured=example
  const bounds=async selector=>{
    const {x,y,width,height}=await page.locator(selector).boundingBox()
    return [x,y,width,height].map(Math.round)
  }
  assert.deepEqual(await bounds('.home-inbox'),[18,136,354,72])
  assert.deepEqual(await bounds('.home-thread'),[50,243,290,152])
  for (const [tab,words] of [['Home','6 agents working'],['Inbox','Review the sample export?'],['Jobs','filter-rows'],['Usage','42%'],['Leader','Six agents are working.']]){
   if(tab!=='Home') await nav.getByRole('button',{name:tab,exact:tab!=='Inbox'}).click()
   await page.locator('main').getByText(words,{exact:false}).first().waitFor()
   await page.evaluate(async()=>{
     await document.fonts.ready
     await Promise.all([...document.images].map(i=>i.decode()))
     await new Promise(requestAnimationFrame)
   })
   if(tab==='Leader') assert.deepEqual(await bounds('.leader-inbox button'),[230,172,129,44])
   assert.deepEqual(await bounds('nav'),[0,778,390,66])
   assert.equal(await nav.locator('[aria-current] span').innerText(),tab)
   assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true)
   const file='phone'+(tab==='Home'?'':'-'+tab.toLowerCase())+(scheme==='dark'?'-dark':'')+'.webp'
   await page.screenshot({path:join(out,file),type:'webp',quality:90,animations:'disabled'})
   console.log(file,await page.locator('main').innerText().then(text=>text.slice(0,46).replaceAll('\n',' ')))
  }
  assert.deepEqual(denied,[]);assert.deepEqual(errors,[])
  await context.close()
 }
 writeFileSync(join(out,'phone-example.json'),JSON.stringify(captured,null,2)+'\n')
 writeFileSync(join(out,'fixture.json'),JSON.stringify({revision,fixture,rendering:'Phone renderer with fictional state. No pairing or engine.'},null,2)+'\n')
}finally{await browser.close()}
