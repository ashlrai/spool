/* Private capture helper: source renderer only, deterministic fictional JSON, no engine or pairing. */
import {readFileSync, mkdirSync, writeFileSync} from 'node:fs'
import {join, resolve} from 'node:path'
import {createRequire} from 'node:module'
import {execFileSync} from 'node:child_process'
import assert from 'node:assert/strict'
const root=resolve(process.argv[2]??'.'), out=resolve(process.argv[3]??'phone-capture')
const revision=execFileSync('git',['rev-parse','HEAD'],{cwd:root,encoding:'utf8'}).trim()
assert.equal(revision,'e87ed621e24a2e2729f0724cb1bc44bebac14bd2')
const read=name=>readFileSync(join(root,name))
const at=1798500000
const call=(id,worker,start,role='writer')=>({run:id,job:id,marks:[],calls:[{worker,outcome:'working',role,step:1,start:at-start,end:null}]})
const fixture={
 version:1,as_of:at,name:'Example factory',elsewhere:null,
 queue:{counts:{verified:24,running:2,queued:3},consumer_active:true,paused:false,stopping:false,storage:{}},
 still:[],inbox:{entries:[{id:'fixture-decision',kind:'question',ask:'Review the sample export?',why:'The sample export passed its checks. Ready to review the result?',from:'codex',answers:[{id:'yes',away:true,label:'Accept result',then:'Record the verified change.'},{id:'no',away:true,label:'Request another pass',then:'Send the example back for another check.'}]}],done:[],always:[]},
 jobs:[{id:'publish-notes',status:'queued',writer:'codex',updated_at:at-60},{id:'review-draft',status:'queued',writer:'claude',updated_at:at-70},{id:'check-index',status:'queued',writer:'codex',updated_at:at-80},{id:'validate-inputs',status:'verified',writer:'claude',updated_at:at-900},{id:'sample-export',status:'running',writer:'codex',updated_at:at-94},{id:'sample-report',status:'running',writer:'claude',updated_at:at-248}],
 runs:[call('sample-export','codex',94),call('sample-report','claude',248,'reader')],
 allowances:{'claude-week':{kind:'observed',observed_at:at-30,observed_remaining_bps:7300,valid_until:at+3600,reset_at:at+372000},'codex-week':{kind:'observed',observed_at:at-30,observed_remaining_bps:8600,valid_until:at+3600,reset_at:at+484000}},groups:{},workers:{codex:{peer:'local',windows:['codex-week']},claude:{peer:'studio',windows:['claude-week']}},computers:{local:{observed_at:at-30,cpu_busy_bps:1200,ram_available_bytes:42949672960},studio:{observed_at:at-30,cpu_busy_bps:2200,ram_available_bytes:17179869184}},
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
 ['/api/leader',['application/json',JSON.stringify({turns:[{id:'example-turn',message:'What should run next?',status:'map',at:at-45,answer:'Two agents are working. Three jobs are ready. Review the sample export in your inbox; then check the published notes.'}]})]],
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
const browser=await chromium.launch()

try{
 for(const scheme of ['light','dark']){
  const context=await browser.newContext({viewport:{width:390,height:844},deviceScaleFactor:2,isMobile:true,hasTouch:true,colorScheme:scheme,reducedMotion:'reduce',serviceWorkers:'block'})
  const denied=[],errors=[]
  await context.route('**/*',route=>{
   const url=new URL(route.request().url()),asset=url.origin==='https://phone.example.test'&&assets.get(url.pathname)
   if(!asset||route.request().method()!=='GET'){denied.push(route.request().url());return route.abort()}
   return route.fulfill({contentType:asset[0],body:asset[1]})
  })
  const page=await context.newPage();page.on('pageerror',e=>errors.push(e.message))
  await page.goto('https://phone.example.test/')
  await page.getByRole('heading',{name:'2 agents working'}).waitFor()
  assert.equal(await page.getByRole('button',{name:'Pause',exact:true}).isVisible(),true)
  assert.equal(await page.getByRole('button',{name:'Stop',exact:true}).isVisible(),true)
  assert.equal(await page.getByRole('button',{name:'1 item waiting for you. Open inbox'}).isVisible(),true)
  assert.equal(await page.getByRole('region',{name:'Working now'}).locator('article').count(),2)
  assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true)
  await page.screenshot({path:join(out,'phone-home-'+scheme+'.png'),animations:'disabled'})
  for (const tab of ['Inbox','Jobs','Usage','Leader']) {
   await page.getByRole('navigation',{name:'Views'}).getByRole('button',{name:tab,exact:tab!=='Inbox'}).click()
   await page.waitForTimeout(150)
   await page.screenshot({path:join(out,'phone-'+tab.toLowerCase()+'-'+scheme+'.png'),animations:'disabled'})
   console.log(scheme,tab,await page.locator('main').innerText(),await page.locator('nav').boundingBox())
 }
 assert.deepEqual(denied,[]);assert.deepEqual(errors,[])
  await context.close()
 }
 writeFileSync(join(out,'fixture.json'),JSON.stringify({revision,fixture,rendering:'Exact phone renderer; fictional state injected instead of bootstrap; all HTTP requests fulfilled locally; no engine/pairing/account'},null,2)+'\n')
}finally{await browser.close()}
