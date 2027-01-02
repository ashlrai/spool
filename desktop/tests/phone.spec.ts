import { devices, expect, type Browser, type Page, type Route } from '@playwright/test'
import { execFileSync, spawn, type ChildProcess } from 'node:child_process'
import { once } from 'node:events'
import { createInterface } from 'node:readline'
import { appendFileSync, existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { createServer, type AddressInfo } from 'node:net'
import { runInNewContext } from 'node:vm'
import { soon } from './app'
import { createFleet, dieDuringCall, engine, nativeBridge, neighbour, test } from './native'
import { ask, hopeless, kinds, minute, older, several } from './waiting'
import type { Entry, Inbox } from '../src/types'

// The page a phone loads is served by the engine itself, so these run against
// the real server with no desktop app involved.
const shot=(page:Page,name:string)=>process.env.SPOOL_TEST_SHOTS?
  page.screenshot({path:join(process.env.SPOOL_TEST_SHOTS,name+'.png')}):Promise.resolve()

async function serve(root:string,...flags:string[]){
  const child:ChildProcess=spawn(engine,['remote','serve','--port','0','--attached',...flags],{cwd:root,stdio:['pipe','pipe','inherit'],
    env:{...process.env,XDG_CONFIG_HOME:join(root,'..','config')}})
  const line=await new Promise<string>((ok,no)=>{createInterface({input:child.stdout!}).once('line',ok);child.once('exit',()=>no(Error('server ended')))})
  return {address:JSON.parse(line).address as string,async stop(){const gone=new Promise(r=>child.once('exit',r));child.stdin!.end();await gone}}
}
// For a picture of WebKit, Playwright adds a style. The page's policy refuses it
// and says so. That happens on every close, so the errors are read before it.
/** Safari's private windows forget what a page keeps for its worker on a reload. `lasting` is not one. */
async function phone(browser:Browser,scheme:'light'|'dark'='light',lasting=false){
  const {defaultBrowserType:_,...iphone}=devices['iPhone 15']
  const options={...iphone,colorScheme:scheme,reducedMotion:'reduce',bypassCSP:!!process.env.SPOOL_TEST_SHOTS} as const
  const context=await(lasting?browser.browserType().launchPersistentContext('',options):browser.newContext(options))
  const page=await context.newPage()
  await page.clock.install()
  const errors:string[]=[]
  page.on('pageerror',e=>errors.push(String(e)))
  page.on('console',m=>{if(m.type()==='error'&&!/40[139]|ERR_FAILED/.test(m.text()))errors.push(m.text())})
  return {page,async close(){expect(errors).toEqual([]);await context.close()}}
}
// The desktop uses the default port. Here every test gets a free one, so none
// has to wait for another.
async function desktop(page:Page,root:string,extra:Record<string,string>){
  for(const verb of ['serve','pair','connect'])
    expect(execFileSync(engine,['remote',verb,'--help'],{encoding:'utf8'})).toContain('[default: 8470]')
  const free=createServer().listen(0,'127.0.0.1')
  await once(free,'listening')
  const {port}=free.address() as AddressInfo
  await new Promise(done=>free.close(done))
  const own=join(root,'..','spool')
  writeFileSync(own,`#!/bin/sh
case "$*" in *"remote serve"*|*"remote pair"*|*"remote connect"*) set -- "$@" --port ${port};; esac
exec "${engine}" "$@"
`,{mode:0o700})
  await page.clock.install()
  return {address:'http://127.0.0.1:'+port,desk:nativeBridge(root,{...extra,SPOOL_TEST_ENGINE:own})}
}
const code=(native:{cli:(...args:string[])=>{link:string;code:string}})=>native.cli('remote','pair','--url','https://phone.example.test')
async function paired(page:Page,address:string,native:Parameters<typeof code>[0]){
  await page.goto(address+'/'+new URL(code(native).link).hash)
  await page.getByRole('button',{name:'Pair this phone'}).click()
  await expect(page.getByRole('navigation')).toBeVisible()
}
const tab=(page:Page,name:string)=>page.getByRole('navigation').getByRole('button',{name}).click()
/** What waits in the inbox. */
const asks=(page:Page)=>page.getByRole('main',{name:'Inbox'}).getByRole('heading',{level:1})
/** Close the open sheet. The page hears of it a frame later in Chromium. */
async function shut(page:Page){
  await page.getByRole('dialog').getByRole('button',{name:'Close'}).click()
  await expect(page.locator('dialog')).toHaveCount(0)
}

/** A factory with every kind of plan: read, read long ago, never read, or held only by a limit of Spool's own. */
function everyPlan(root:string,cli:(...args:string[])=>unknown){
  createFleet(root)
  const file=join(root,'pool.json'),pool=JSON.parse(readFileSync(file,'utf8'))
  const worker=(group:string,more={})=>({...pool.resources.local,group,...more})
  const plan=(limit:number,windows:string[]=[])=>({billing:'subscription',limit,slots:1,windows})
  const save=()=>writeFileSync(file,JSON.stringify(pool))
  pool.windows['google-week'].max_age_seconds=2
  save()
  cli('status','--refresh','--all-in')
  pool.windows['glm-week']=pool.windows['openai-plan-of-the-whole-team-week']=pool.windows['claude-week']
  pool.collectors.later={command:['false'],windows:['openai-plan-of-the-whole-team-week']}
  Object.assign(pool.groups,{zai:plan(400,['glm-week']),team:plan(400,['openai-plan-of-the-whole-team-week']),xai:plan(400),'devin-pro':plan(2**32-1)})
  Object.assign(pool.resources,{glm:worker('zai'),'openai-team':worker('team'),grok:worker('xai'),'devin-air':worker('devin-pro'),
    'studio-in-the-back-room-qwen':worker('workstation',{host:'studio-in-the-back-room',command:['agent']})})
  save()
  // One call an hour ago, of a plan and of a key each.
  const at=Math.floor(Date.now()/1000)-3600,workers=['glm','grok'],id='q-paid',run=join(root,'.spool','runs',id),pool_sha256='0'.repeat(64)
  const used=[{model:'claude-haiku-4-5',input:2_000_000}],step={step:1,role:'reader'}
  mkdirSync(run,{recursive:true})
  writeFileSync(join(run,'record.json'),JSON.stringify({id,live:true,pool_sha256,status:'failed',units:2,candidate_sha256:null,events:[
    {event:'plan',detail:{pool_sha256}},
    {event:'dispatch',detail:{...step,workers,units:2,worker_units:{glm:1,grok:1},billing:{glm:'subscription',grok:'api'}}},
    ...workers.map(worker=>({event:'reply',detail:{...step,worker,used}})),{event:'joined',detail:step}].map((event,seq)=>({seq,run:id,at,...event}))}))
}

/** The improvement loop's own branch and record: one change went out, others wait. */
function improving(root:string,...waits:string[]){
  const home=join(root,'.spool','improve','main'),tree=join(home,'tree')
  mkdirSync(tree,{recursive:true})
  const git=(...args:string[])=>execFileSync('git',['-c','user.name=Op','-c','user.email=op@localhost','-c','commit.gpgsign=false',...args],{cwd:tree,encoding:'utf8'}).trim()
  const change=(title:string)=>git('commit','-q','--allow-empty','-m',title)
  git('init','-q')
  change('Start');change('Keep the last line of a file')
  const out=git('rev-parse','HEAD'),there='refs/remotes/origin/main'
  git('update-ref',there,out)
  waits.forEach(change)
  const delivery={stage:'checking',at:1,commit:out,number:7,merged:1,released:out,url:'https://github.com/acme/app/pull/7',last:[out,Math.floor(Date.now()/1000)-5460],there}
  const save=(more={})=>writeFileSync(join(home,'progress.json'),JSON.stringify({serial:2,granted:4,areas:{},log:[],delivery:{...delivery,...more}}))
  save()
  return {home,save}
}

/** What a job was given is no longer what it was, so the next shift holds the job. */
function hold(root:string,id:string){
  const given=join(root,'.spool','queue','jobs',id,'source')
  for(const file of readdirSync(given))writeFileSync(join(given,file),'changed\n')
}

/** The engine tells the time in whole seconds, and lists first what changed last. */
function nextSecond(){
  const second=()=>Math.floor(Date.now()/1000),now=second()
  return expect.poll(second,{intervals:[20]}).toBeGreaterThan(now)
}

/** What this screen cuts off or puts on top of each other, what is too small to read or tap, and what hardly differs from its background. */
const flaws=(page:Page)=>page.evaluate(()=>{
  const found:string[]=[],top=document.querySelector('dialog[open]')??document.body
  const note=(what:string,e:Element)=>found.push(what+': '+e.tagName.toLowerCase()+' '+(e.getAttribute('aria-label')??e.textContent!).slice(0,60))
  const parts=(color:string)=>color.match(/[\d.]+/g)!.map(Number)
  const light=(color:string)=>{const [r,g,b]=parts(color).map(v=>(v/=255)<=.03928?v/12.92:((v+.055)/1.055)**2.4);return .2126*r+.7152*g+.0722*b}
  const behind=(e:Element):string=>{const color=getComputedStyle(e).backgroundColor;return parts(color)[3]===0&&e.parentElement?behind(e.parentElement):color}
  // Text has to grow with the size the phone asks for.
  const unit=parseFloat(getComputedStyle(document.documentElement).fontSize)/16,lines:[Element,DOMRect][]=[]
  if(document.documentElement.scrollWidth>innerWidth)found.push('the page scrolls sideways')
  const tabs=[...document.querySelectorAll('nav button')].map(b=>b.getBoundingClientRect().top)
  if(tabs.some(top=>tabs.filter(other=>other===top).length===1))found.push('a tab has a row for itself')
  for(const e of top.querySelectorAll('*')){
    const style=getComputedStyle(e),box=e.getBoundingClientRect()
    // What is only heard covers nothing.
    if(!box.width||!box.height||e.closest('svg,.heard'))continue
    if(style.overflowX==='hidden'&&(e.scrollWidth>e.clientWidth||e.scrollHeight>e.clientHeight)||e.matches('input,textarea')&&(e.scrollWidth>e.clientWidth||e.scrollHeight>e.clientHeight))note('cut off',e)
    if(!e.closest('pre,.scroll')&&(box.left<0||box.right>innerWidth+.5))note('outside',e)
    if(e.matches('button,a,input,textarea')&&(box.height<44||box.width<44&&!e.closest('.prose')))note('hard to tap',e)
    if(![...e.childNodes].some(n=>n.nodeType===3&&n.textContent!.trim()))continue
    if(parseFloat(style.fontSize)<14.9*unit)note('small',e)
    const [a,b]=[light(style.color),light(behind(e))]
    if((Math.max(a,b)+.05)/(Math.min(a,b)+.05)<4.5)note('pale',e)
    for(const text of e.childNodes)if(text.nodeType===3){
      const range=document.createRange()
      range.selectNode(text)
      for(const line of range.getClientRects())lines.push([e,line])
    }
  }
  // The header and the tabs lie over what scrolls below them. Anything else has its own place.
  const layer=(e:Element)=>e.closest('header,.foot')
  const rect=(r:DOMRect)=>[r.x,r.y,r.width,r.height].map(v=>Math.round(v*10)/10).join(',')
  const detail=(e:Element,r:DOMRect)=>{
    const style=getComputedStyle(e)
    return `${e.tagName.toLowerCase()}.${e.getAttribute('class')??''} "${(e.textContent??'').slice(0,45)}" range=${rect(r)} box=${rect(e.getBoundingClientRect())} font=${style.fontSize}/${style.lineHeight} display=${style.display} adjust=${style.getPropertyValue('-webkit-text-size-adjust')}`
  }
  lines.forEach(([e,a],n)=>{
    const next=lines.slice(n+1).find(([other,b])=>layer(e)===layer(other)&&Math.min(a.right,b.right)-Math.max(a.left,b.left)>2&&
      Math.min(a.bottom,b.bottom)-Math.max(a.top,b.top)>.3*Math.min(a.height,b.height))
    if(next){
      const [other,b]=next
      found.push('under other text: '+detail(e,a)+' vs '+detail(other,b)+
        ` | viewport=${innerWidth}x${innerHeight} visual=${visualViewport?.width}x${visualViewport?.height} scale=${visualViewport?.scale} dpr=${devicePixelRatio} scrollY=${scrollY}`)
    }
  })
  return found
})
async function fits(page:Page,name:string,scheme:string){
  for(const [width,size] of [[320,100],[375,100],[430,100],[320,200],[390,200]]){
    await page.setViewportSize({width,height:width===430?932:667})
    // Stands in for the text size of the phone.
    await page.evaluate(size=>{
      document.documentElement.style.fontSize=size===100?'':size+'%'
      document.querySelectorAll('textarea').forEach(box=>{box.style.height='';box.dispatchEvent(new Event('input'))})
    },size)
    expect(await flaws(page),`${name} at ${width} in ${scheme} with text at ${size} percent`).toEqual([])
    // A picture shows the whole page, with the tabs below it.
    const all=await page.evaluate(()=>document.querySelector('dialog')?innerHeight:document.documentElement.scrollHeight)
    await page.setViewportSize({width,height:all})
    await shot(page,`phone-${name}-${width}-${scheme}`+(size===100?'':'-large'))
  }
  await page.evaluate(()=>{document.documentElement.style.fontSize=''})
}

/** Collects what a screen reader says by itself: what is added to a place that was there before, or all of it where the role asks for that. */
async function listen(page:Page){
  await page.evaluate(()=>{
    const said:string[]=[]
    Object.assign(window,{said})
    new MutationObserver(changes=>changes.forEach(({type,target,addedNodes})=>{
      const place=(target instanceof Element?target:target.parentElement!).closest('[role=log],[role=status],[role=alert],[aria-live]')
      if(!place||type==='childList'&&!addedNodes.length)return
      said.push(place.matches('[role=status],[role=alert]')?place.textContent!:[...addedNodes].map(n=>n.textContent).join('')||target.textContent!)
    })).observe(document,{childList:true,characterData:true,subtree:true})
  })
  return ()=>page.evaluate(()=>(window as unknown as {said:string[]}).said)
}
/** Whether what has the focus shows it with a whole ring, and nothing lies over it. */
const ring=(page:Page)=>page.evaluate(()=>{
  const e=document.activeElement!,style=getComputedStyle(e),box=e.getBoundingClientRect(),out=parseFloat(style.outlineOffset)+parseFloat(style.outlineWidth)
  const free=(x:number,y:number)=>e.contains(document.elementFromPoint(x,y))
  let whole=style.outlineStyle!=='none'
  for(let p=e.parentElement;p;p=p.parentElement){
    const edge=p.getBoundingClientRect()
    if(getComputedStyle(p).overflowX==='hidden'&&(box.left-out<edge.left||box.right+out>edge.right||box.top-out<edge.top||box.bottom+out>edge.bottom))whole=false
  }
  return whole&&free(box.left+9,box.top+9)&&free(box.right-9,box.bottom-9)
})

test('a phone pairs from a link, steers a running job and stops the shift',async({browser,native})=>{
  // The longest way through the phone. On a busy computer it takes a minute.
  test.slow()
  createFleet(native.root)
  native.cli('queue','add','mission.json','--id','first-job')
  native.cli('status','--refresh','--all-in')
  writeFileSync(join(native.root,'hold'),'')
  const server=await serve(native.root,'--start','--live','--leader','local')
  const {page,close}=await phone(browser)
  const {link}=code(native)
  await page.goto(server.address+'/'+new URL(link).hash)
  // The one-time code must not stay in the address bar or the history.
  await expect.poll(()=>page.url()).toBe(server.address+'/')
  await shot(page,'phone-pair')
  await page.getByRole('button',{name:'Pair this phone'}).click()
  await expect(page.getByRole('main',{name:'Home'})).toBeVisible()
  await expect(page.getByRole('heading',{name:'No work observed'})).toBeVisible()
  await expect(page.getByRole('button',{name:'1 item waiting for you. Open inbox'})).toBeVisible()
  await expect(page.locator('main')).toContainText('1 waiting')
  await expect(page.getByRole('button',{name:'Start work'})).toBeVisible()

  await page.getByRole('button',{name:'1 item waiting for you. Open inbox'}).click()
  await expect(page.getByRole('main',{name:'Inbox'})).toBeFocused()
  await expect(asks(page)).toHaveText('Start the agents?')
  await page.getByRole('button',{name:'Start them'}).click()
  await shot(page,'phone-start')
  await page.getByRole('button',{name:'Until the queue is empty'}).click()
  await soon(page,expect=>expect(page.getByRole('main')).toHaveText('Nothing needs you.'))
  await tab(page,'Home')
  await soon(page,expect=>expect(page.getByRole('heading',{name:'1 agent working'})).toBeVisible())
  await expect(page.getByLabel('Working now')).toContainText('first-job')
  await expect(page.getByRole('img',{name:'Factory loop, 1 agent observed working'})).toBeVisible()
  // What the bars of the last hour say with a color, they also say in words.
  await expect(page.getByRole('img',{name:'1 working'})).toBeVisible()
  // A disk that holds new jobs back is named here. Once only a person can make room, it is asked for.
  const left='The disk of this computer has 1.1 GB left'
  const disk=(status:string,words:string)=>writeFileSync(join(native.root,'.spool','queue','storage.json'),JSON.stringify({local:{status,words:left+words}}))
  disk('cleaning','. Spool is making room.')
  await soon(page,expect=>expect(page.locator('.notice')).toHaveText(left+'. Spool is making room.'))
  await shot(page,'phone-working')
  disk('full',', and cleaning did not help enough.')
  await soon(page,expect=>expect(page.locator('.notice')).toHaveCount(0))
  await tab(page,'Inbox')
  await expect(asks(page)).toHaveText('Make room on the disk of your computer.')
  await expect(page.getByRole('main')).toContainText('The disk of your computer has 1.1 GB left, and cleaning did not help enough.')
  await tab(page,'Home')
  await page.getByRole('button',{name:'Steer'}).click()
  const sheet=page.getByRole('dialog',{name:'first-job'})
  await expect(sheet).toContainText('Replace the placeholder value')
  await expect(sheet).toContainText('1 file in scope')
  // Nothing moves by itself for someone who asked for that.
  expect(await page.evaluate(()=>document.getAnimations().length)).toBe(0)
  const box=sheet.getByLabel('Note to this job’s agents')
  await box.fill('Keep the <b>newline</b>.')
  // What arrives in the meantime does not disturb the typing.
  native.cli('queue','note','first-job','Sent from the computer.')
  // Its try at work stands in such a list too, so a count would not say that the note is there.
  await soon(page,expect=>expect(sheet.locator('.notes li').last()).toContainText('Sent from the computer.'))
  await expect(box).toBeFocused()
  await expect(box).toHaveValue('Keep the <b>newline</b>.')
  let sent=0
  page.on('request',request=>{if(request.url().endsWith('/api/note'))sent++})
  await sheet.getByRole('button',{name:'Send note'}).dblclick()
  // Shown as typed. Nothing a person or an agent writes is ever markup.
  await expect(sheet.locator('.notes li').last()).toContainText('Keep the <b>newline</b>.')
  await expect(box).toHaveValue('')
  expect(sent).toBe(1)
  await shot(page,'phone-note')
  await sheet.getByRole('button',{name:'Close'}).click()

  // One tap in passing does not end a shift.
  await page.getByRole('button',{name:'Stop'}).click()
  await expect(page.getByRole('button',{name:'Tap again to stop'})).toBeVisible()
  expect(existsSync(join(native.root,'.spool','queue','stop'))).toBe(false)
  await page.getByRole('button',{name:'Tap again to stop'}).click()
  await expect(page.getByText('Finishing the current step, then stopping.')).toBeVisible()
  rmSync(join(native.root,'hold'))
  await soon(page,expect=>expect(page.getByRole('heading',{name:'No work observed'})).toBeVisible())
  await page.getByRole('button',{name:'Jobs',exact:true}).click()
  await expect(page.locator('main')).toContainText('first-job')

  await page.getByRole('button',{name:'Usage',exact:true}).click()
  await expect(page.locator('.spools li')).toHaveCount(6)
  await expect(page.locator('main')).toContainText('28% left')
  await shot(page,'phone-usage')

  await page.getByRole('button',{name:'Leader',exact:true}).click()
  await page.getByLabel('Message the leader').fill('What should run next?')
  await page.getByRole('button',{name:'Send',exact:true}).click()
  await expect(page.locator('.mine')).toHaveText('What should run next?')
  await soon(page,expect=>expect(page.locator('.reply')).toContainText('The local worker can take the next job.'))
  await shot(page,'phone-leader')
  expect(readFileSync(join(native.root,'goals'),'utf8')).toContain('answer request.json')
  expect(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth)).toBe(true)

  // Opening the page again needs no new code, until the phone is removed.
  await page.reload()
  await expect(page.getByRole('heading',{name:'No work observed'})).toBeVisible()
  native.cli('remote','revoke','--all')
  await soon(page,expect=>expect(page.getByRole('heading',{name:'Pair with Spool'})).toBeVisible())
  await expect(page.getByRole('alert')).toContainText('no longer paired')
  await close();await server.stop()
})

test('Home counts only observed working calls, not connected or configured workers',async({browser,native})=>{
  createFleet(native.root)
  const server=await serve(native.root),{page,close}=await phone(browser)
  let working=true
  const posts:string[]=[]
  await page.route('**/api/state',async route=>{
    const response=await route.fetch(),sample=await response.json()
    const run=(id:string,worker:string,outcome:string)=>({run:id,job:id,marks:[],calls:[{worker,outcome,role:'writer',step:1,start:sample.as_of-1,end:outcome==='working'?null:sample.as_of}]})
    const runs=working?[run('one','claude','working'),run('two','claude','working'),run('three','codex','working'),run('four','gemini','replied')]:[]
    const workers={claude:{peer:'local'},codex:{peer:'remote'},gemini:{peer:'remote'},extra:{peer:'unknown'}}
    const computers={local:{},remote:{},empty:{}}
    await route.fulfill({response,json:{...sample,runs,workers,computers}})
  })
  try{
    await paired(page,server.address,native)
    page.on('request',r=>{if(r.method()==='POST')posts.push(new URL(r.url()).pathname)})
    await expect(page.getByRole('main',{name:'Home'})).toBeVisible()
    await expect(page.getByRole('heading',{name:'2 agents working'})).toBeVisible()
    await expect(page.getByText('3 calls observed working.')).toBeVisible()
    await expect(page.getByRole('img',{name:'Factory loop, 2 agents observed working'})).toBeVisible()
    const marks=page.getByRole('list',{name:'Agents observed working'})
    await expect(marks.getByRole('listitem')).toHaveCount(2)
    expect(await page.locator('.home-bead image').evaluateAll(images=>images.map(image=>image.getAttribute('href')))).toEqual(['/brands/claude.svg','/brands/codex.svg'])
    await expect.poll(()=>marks.locator('img').evaluateAll(images=>images.every(image=>(image as HTMLImageElement).naturalWidth>0))).toBe(true)
    await expect(marks).toContainText('Claude1 agent, 2 calls')
    await expect(marks).toContainText('Codex1')
    await expect(marks).not.toContainText('Gemini')
    // Motion follows observed groups only, remains upright and can be paused locally.
    const bead=page.locator('.home-bead').first()
    await expect(page.getByRole('button',{name:'Pause loop animation'})).not.toBeVisible()
    expect(await bead.evaluate(el=>getComputedStyle(el).animationName)).toBe('none')
    await page.emulateMedia({reducedMotion:'no-preference'})
    const pauseMotion=page.getByRole('button',{name:'Pause loop animation'})
    await expect(pauseMotion).toBeVisible()
    await expect.poll(()=>bead.evaluate(el=>getComputedStyle(el).animationName)).toBe('home-orbit')
    const positions=await bead.evaluate(async el=>{
      const animation=el.getAnimations()[0]
      if(!animation)return []
      animation.pause()
      await animation.ready
      const values=[]
      for(const at of [0,3000]){
        animation.currentTime=at
        const {a,b,c,d,e,f}=new DOMMatrix(getComputedStyle(el).transform)
        values.push({a,b,c,d,e,f})
      }
      animation.play()
      return values
    })
    expect(positions).toHaveLength(2)
    expect(positions.map(({a,b,c,d})=>({a,b,c,d}))).toEqual([{a:1,b:0,c:0,d:1},{a:1,b:0,c:0,d:1}])
    expect(positions[0].e).not.toBe(positions[1].e)
    await pauseMotion.focus()
    await pauseMotion.press('Enter')
    const playMotion=page.getByRole('button',{name:'Play loop animation'})
    await expect(playMotion).toBeFocused()
    await expect(page.locator('.home-loop')).not.toHaveClass(/moving/)
    expect(await bead.evaluate(el=>getComputedStyle(el).animationName)).toBe('none')
    await playMotion.click()
    await expect(page.locator('.home-loop')).toHaveClass(/moving/)
    await page.emulateMedia({reducedMotion:'reduce'})
    await expect(page.getByRole('button',{name:'Pause loop animation'})).not.toBeVisible()
    expect(await bead.evaluate(el=>getComputedStyle(el).animationName)).toBe('none')
    await expect(page.getByLabel('Working now').locator('article')).toHaveCount(3)
    const hosts=page.getByRole('region',{name:'Configured host groups'})
    await expect(hosts).toContainText('Workers grouped by configured host, not where a call ran.')
    await expect(hosts.getByRole('listitem').filter({hasText:'Local configuration'})).toContainText('Observed: 1 agent on 2 calls.')
    await expect(hosts.getByRole('listitem').filter({hasText:'remote'})).toContainText('Observed: 1 agent on 1 call.')
    await expect(hosts.getByRole('listitem').filter({hasText:'empty'})).toContainText('No working call observed.')
    await expect(hosts.getByRole('listitem').filter({hasText:'Unmapped host'})).toContainText('1 configured worker')
    working=false
    await soon(page,expect=>expect(page.getByRole('heading',{name:'No work observed'})).toBeVisible())
    await expect(page.getByRole('img',{name:'Factory loop, 0 agents observed working'})).toBeVisible()
    await expect(page.getByRole('list',{name:'Agents observed working'})).toHaveCount(0)
    await expect(page.locator('.home-loop')).not.toHaveClass(/moving/)
    await expect(page.locator('.home-motion-toggle')).toHaveCount(0)
    await expect(hosts.getByRole('listitem').filter({hasText:'Local configuration'})).toContainText('No working call observed.')
    expect(posts).toEqual([])
  }finally{await close();await server.stop()}
})

test('a persistent agent that its owner reports is on Home, apart from observed work, and unknown once the line is gone',async({browser,native})=>{
  createFleet(native.root)
  const file=join(native.root,'pool.json'),pool=JSON.parse(readFileSync(file,'utf8')),left=join(native.root,'left.txt')
  pool.teammates={duet:{kind:'claude-duet',file:left},dot:{kind:'chatgpt-dot',file:left}}
  writeFileSync(file,JSON.stringify(pool))
  // What a dot left. Its words, titles and links stay on the computer.
  const at=Math.floor(Date.now()/1000)-7200,dot=/^OpenAI DotWork unconfirmed, last sign 2h \d+m ago$/
  mkdirSync(join(native.root,'.spool'),{recursive:true})
  writeFileSync(join(native.root,'.spool','teammates.json'),JSON.stringify({dot:{of:pool.teammates.dot,last:{at,what:'PRIVATE',url:'PRIVATE'},
    open:[{number:1,title:'PRIVATE',url:'PRIVATE'}],checked_at:at+60,failed:'PRIVATE'}}))
  const server=await serve(native.root),{page,close}=await phone(browser),sent:string[]=[]
  page.on('response',response=>{if(response.url().endsWith('/api/state'))void response.text().then(text=>sent.push(text),()=>{})})
  try{
    await paired(page,server.address,native)
    const mates=page.getByRole('region',{name:'Persistent agents'}),own=page.locator('.home-bead.reported')
    await expect(page.getByRole('heading',{name:'No work observed'})).toBeVisible()
    await expect(mates.getByRole('listitem')).toHaveText([dot,'Claude DuetNot looked for yet'])
    await expect(mates).toContainText('Known by a last sign or a report, not by a live connection.')
    await expect(own).toHaveCount(0)

    // The same command that moves a mark on the desktop.
    const scope=native.cli('status').pool_sha256
    native.cli('teammates','--active','duet','--expect-pool',scope)
    await soon(page,expect=>expect(page.getByRole('heading',{name:'Local activity'})).toBeVisible())
    await expect(page.getByText('Your computer reports 1 persistent agent working.')).toBeVisible()
    await expect(page.getByRole('img',{name:'Factory loop, 0 agents observed working, 1 persistent agent reported working'})).toBeVisible()
    await expect(page.getByText('Dashed marks: reports from your computer, not observed jobs.')).toBeVisible()
    await expect(mates.getByRole('listitem')).toHaveText([/^Claude DuetReported working (just now|1m ago), not confirmed by its provider$/,dot])
    await expect(own.locator('image')).toHaveAttribute('href','/brands/claude-duet.svg')
    await expect.poll(()=>mates.locator('img').evaluateAll(images=>images.every(image=>(image as HTMLImageElement).naturalWidth>0))).toBe(true)
    // It is no call, no agent of this factory and nothing that the queue does.
    await expect(page.locator('header .state')).toHaveText('Idle')
    await expect(page.getByLabel('Working now')).toHaveCount(0)
    await expect(page.getByRole('list',{name:'Agents observed working'})).toHaveCount(0)
    await page.emulateMedia({reducedMotion:'no-preference'})
    await expect(page.locator('.home-loop')).toHaveClass(/moving/)
    await expect.poll(()=>own.evaluate(el=>getComputedStyle(el).animationName)).toBe('home-orbit')

    // Without a line nobody knows what it does now, so nothing moves.
    await page.route('**/api/state',route=>route.abort())
    await soon(page,expect=>expect(page.locator('header')).toContainText('OfflineCan’t reach your computer. What you see is'))
    await expect(page.getByRole('heading',{name:'Last observed work'})).toBeVisible()
    await expect(page.getByText('Current work is unknown. Last seen: 0 agents on 0 calls. Last reported: 1 persistent agent.')).toBeVisible()
    await expect(mates).toContainText('From the last reading. What they do now is unknown.')
    await expect(mates.getByRole('listitem').first()).toHaveText(/^Claude DuetLast reported working at \d{1,2}:\d\d/)
    await expect(page.locator('.home-loop')).not.toHaveClass(/moving/)
    expect(await own.evaluate(el=>getComputedStyle(el).animationName)).toBe('none')

    // The line is back, and the owner has ended the report.
    native.cli('teammates','--inactive','duet','--expect-pool',scope)
    await page.unroute('**/api/state')
    await soon(page,expect=>expect(page.getByRole('heading',{name:'No work observed'})).toBeVisible())
    await expect(own).toHaveCount(0)
    await expect(mates.getByRole('listitem')).toHaveText([dot,'Claude DuetNot looked for yet'])
    expect(sent.at(-1)).toContain('"OpenAI Dot"')
    expect(sent.join()).not.toContain('PRIVATE')
  }finally{await close();await server.stop()}
})

test('a persistent agent whose own worker is observed at work is on the loop once',async({browser,native})=>{
  createFleet(native.root)
  const file=join(native.root,'pool.json'),pool=JSON.parse(readFileSync(file,'utf8')),left=join(native.root,'left.txt')
  pool.teammates={duet:{kind:'claude-duet',file:left},dot:{kind:'chatgpt-dot',file:left}}
  pool.groups['claude-duet']={billing:'subscription',limit:10000,slots:2,windows:[]}
  pool.resources.credit={...pool.resources.claude,group:'claude-duet'}
  writeFileSync(file,JSON.stringify(pool))
  const scope=native.cli('status').pool_sha256
  for(const name of ['duet','dot'])native.cli('teammates','--active',name,'--expect-pool',scope)
  const server=await serve(native.root),{page,close}=await phone(browser)
  // Only the call is made up. Which worker is whose comes from the engine.
  let busy=['claude'],ends=0
  await page.route('**/api/state',async route=>{
    const response=await route.fetch(),all=await response.json(),at=all.as_of
    if(ends)all.teammates.duet.activity={source:'owner_local',at:at+ends-120,until:at+ends}
    const runs=busy.map(worker=>({run:worker,job:worker,marks:[],calls:[{worker,outcome:'working',role:'writer',step:1,start:at-1,end:null}]}))
    await route.fulfill({response,json:{...all,runs}})
  })
  try{
    await paired(page,server.address,native)
    const own=page.locator('.home-bead.reported title'),duet=page.getByRole('region',{name:'Persistent agents'}).getByRole('listitem').filter({hasText:'Claude Duet'})
    // Work of somebody else says nothing about either.
    await expect(page.getByRole('heading',{name:'1 agent working'})).toBeVisible()
    await expect(own).toHaveText(['OpenAI Dot: reported working','Claude Duet: reported working'])

    // Its own work is observed, which says more than a report does.
    busy=['credit']
    await soon(page,expect=>expect(own).toHaveText(['OpenAI Dot: reported working']))
    await expect(page.locator('.home-bead')).toHaveCount(2)
    await expect(page.getByRole('heading',{name:'1 agent working'})).toBeVisible()
    await expect(page.getByText('Your computer also reports 1 persistent agent working.')).toBeVisible()
    await expect(page.getByRole('img',{name:'Factory loop, 1 agent observed working, 1 persistent agent reported working'})).toBeVisible()
    // The report still stands where each has one line.
    await expect(duet).toHaveText(/^Claude DuetReported working (just now|1m ago), not confirmed by its provider$/)

    // The call is over and the report is not.
    busy=[]
    await soon(page,expect=>expect(page.getByRole('heading',{name:'Local activity'})).toBeVisible())
    await expect(own).toHaveText(['OpenAI Dot: reported working','Claude Duet: reported working'])

    // A report without a mark ends on time too, also between two looks.
    busy=['credit'];ends=3
    await soon(page,expect=>expect(own).toHaveText(['OpenAI Dot: reported working']))
    await page.route('**/api/state',()=>{})
    await page.clock.fastForward(4000)
    await expect(duet).toHaveText('Claude DuetNot looked for yet')
    await expect(page.getByRole('heading',{name:'1 agent working'})).toBeVisible()

    // Nobody knows what either does now, and the last call still counts once.
    await page.clock.fastForward(20_000)
    await expect(page.getByText('Current work is unknown. Last seen: 1 agent on 1 call. Also last reported: 1 persistent agent.')).toBeVisible()
    await expect(own).toHaveText(['OpenAI Dot: last reported working'])
  }finally{await close();await server.stop()}
})

test('a report ends on time between two looks, and old signs of a persistent agent never move a mark',async({browser,native})=>{
  createFleet(native.root)
  const server=await serve(native.root),long='The night shift that reads what others wrote and answers it'
  let left=60,busy=['claude','codex','gemini','grok','devin']
  const sample=async(route:Route)=>{
    const response=await route.fetch(),all=await response.json(),at=all.as_of
    const mate=(name:string,mark:string|undefined,state:string,more={})=>({name,mark,state,seen_at:at-7200,checked_at:at-60,failed:false,workers:[],...more})
    const report={source:'owner_local',at:at+left-120,until:at+left}
    const runs=busy.map(worker=>({run:worker,job:worker,marks:[],calls:[{worker,outcome:'working',role:'writer',step:1,start:at-1,end:null}]}))
    await route.fulfill({response,json:{...all,runs,teammates:{
      a:mate('Devin Bot','devin-bot','unseen',{seen_at:at-9*86400}),
      b:mate('Instinct','instinct','idle'),
      c:mate('OpenAI Dot','chatgpt-dot','working'),
      d:mate('Grok Bot','grokbot','working',{failed:true}),
      e:mate('Claude Duet','claude-duet','waits'),
      f:mate(long,undefined,'unseen',{seen_at:undefined,activity:report}),
      g:mate('OpenClaw','openclaw','unseen',{seen_at:undefined,checked_at:undefined}),
    }}})
  }
  try{
    for(const scheme of ['light','dark'] as const){
      const {page,close}=await phone(browser,scheme)
      left=60;busy=['claude','codex','gemini','grok','devin']
      await page.route('**/api/state',sample)
      await paired(page,server.address,native)
      const rows=page.getByRole('region',{name:'Persistent agents'}).getByRole('listitem'),own=page.locator('.home-bead.reported')
      // What matters now comes first. Only the report of right now is on the loop, and it always has a place there.
      await expect(page.getByRole('heading',{name:'5 agents working'})).toBeVisible()
      await expect(rows).toHaveText([long+'Reported working 1m ago, not confirmed by its provider','Claude DuetWaits for you, last sign 2h 0m ago','OpenAI DotReported work, last sign 2h 0m ago',
        'Grok BotWork unconfirmed, last sign 2h 0m ago','InstinctConnected, last sign 2h 0m ago','Devin BotNot seen for a week, last sign 9d 0h ago','OpenClawNot looked for yet'])
      await expect(own).toHaveCount(1)
      await expect(page.locator('.home-bead')).toHaveCount(4)
      await expect(page.getByText('The loop shows four marks. All are listed below.')).toBeVisible()
      await expect(page.getByRole('list',{name:'Agents observed working'}).getByRole('listitem')).toHaveCount(5)
      await fits(page,'mates',scheme)
      await page.setViewportSize({width:1280,height:900})
      expect(await flaws(page),'mates on a desktop in '+scheme).toEqual([])
      await shot(page,'phone-mates-1280-'+scheme)

      // No answer comes in time, and none is needed: the report says itself when it is over.
      left=3;busy=[]
      await soon(page,expect=>expect(page.getByRole('heading',{name:'Local activity'})).toBeVisible())
      await page.route('**/api/state',()=>{})
      await page.clock.fastForward(4000)
      await expect(page.getByRole('heading',{name:'No work observed'})).toBeVisible()
      await expect(page.locator('header .notice')).toHaveCount(0)
      await expect(own).toHaveCount(0)
      await expect(page.locator('.home-loop')).not.toHaveClass(/moving/)
      await expect(rows.last()).toHaveText('OpenClawNot looked for yet')
      await expect(rows.filter({hasText:long})).toHaveText(long+'Not seen for a week')
      await close()
    }
  }finally{await server.stop()}
})

test('older phone state and invalid or duplicate persistent receipts cannot manufacture observed work',async({browser,native})=>{
  createFleet(native.root)
  const server=await serve(native.root),{page,close}=await phone(browser)
  let include=false
  await page.route('**/api/state',async route=>{
    const response=await route.fetch(),all=await response.json(),at=all.as_of
    if(!include)delete all.teammates
    else{
      const receipt={source:'owner_local',at:at-10,until:at+110}
      const mate=(name:string,activity:object,workers:unknown[]=[])=>({name,state:'unseen',activity,workers})
      all.teammates={good:mate('Valid',receipt),dup:mate('Linked',receipt,['claude','claude',{hidden:'PRIVATE'}]),
        forged:mate('Forged',{...receipt,source:'provider'}),future:mate('Future',{...receipt,at:at+3600,until:at+3720}),
        long:mate('Long',{...receipt,until:at+1000}),expired:mate('Expired',{...receipt,at:at-120,until:at}),
        string:mate('String',{...receipt,at:String(at-10)})}
      all.runs=[{run:'observed',job:'observed',marks:[],calls:[{worker:'claude',outcome:'working',role:'writer',step:1,start:at-1,end:null}]}]
    }
    await route.fulfill({response,json:all})
  })
  try{
    await paired(page,server.address,native)
    await expect(page.getByRole('heading',{name:'No work observed'})).toBeVisible()
    await expect(page.getByRole('region',{name:'Persistent agents'})).toHaveCount(0)
    include=true
    await soon(page,expect=>expect(page.getByRole('heading',{name:'1 agent working'})).toBeVisible())
    await expect(page.getByRole('img',{name:'Factory loop, 1 agent observed working, 1 persistent agent reported working'})).toBeVisible()
    await expect(page.locator('.home-bead.reported title')).toHaveText(['Valid: reported working'])
    await expect(page.getByRole('region',{name:'Persistent agents'}).getByRole('listitem')).toHaveCount(7)
    await expect(page.getByLabel('Working now').locator('article')).toHaveCount(1)
  }finally{await close();await server.stop()}
})

test('Jobs distinguishes the listed pool rows from eligible queue totals and a stale reading',async({browser,native})=>{
  createFleet(native.root)
  const server=await serve(native.root),{page,close}=await phone(browser)
  let listed=0
  const posts:string[]=[]
  await page.route('**/api/state',async route=>{
    const response=await route.fetch(),sample=await response.json()
    const jobs=Array.from({length:listed},(_,n)=>({id:'listed-'+n,status:'queued',writer:'local',updated_at:sample.as_of,notes:0}))
    await route.fulfill({response,json:{...sample,jobs,queue:{...sample.queue,counts:{...sample.queue.counts,queued:65}}}})
  })
  try{
    await paired(page,server.address,native)
    page.on('request',r=>{if(r.method()==='POST')posts.push(new URL(r.url()).pathname)})
    await expect(page.getByRole('main',{name:'Home'})).toContainText('65 waiting')
    await tab(page,'Jobs')
    const jobs=page.getByRole('main',{name:'Jobs'})
    await expect(jobs).toContainText('Showing 0 listed jobs for this factory.')
    await expect(jobs).toContainText('No jobs are listed for this factory.')
    await expect(jobs).toContainText('Queue totals on Home can include eligible work beyond this list.')
    listed=60
    await soon(page,expect=>expect(jobs).toContainText('Showing 60 listed jobs for this factory.'))
    await expect(jobs.locator('.jobs li')).toHaveCount(60)
    const offline=(route:Route)=>route.abort()
    await page.route('**/api/state',offline)
    await soon(page,expect=>expect(page.locator('header')).toContainText('What you see is'))
    await expect(jobs).toContainText('Last reading: showing 60 listed jobs for this factory.')
    await expect(jobs.locator('.jobs li')).toHaveCount(60)
    expect(posts).toEqual([])
  }finally{await close();await server.stop()}
})

test('the first page begins with what stands still, and says nothing of it while all goes on',async({browser,native})=>{
  createFleet(native.root)
  const server=await serve(native.root),{page,close}=await phone(browser)
  await paired(page,server.address,native)
  await expect(page.getByRole('heading',{name:'No work observed'})).toBeVisible()
  await expect(page.locator('main .notice')).toHaveCount(0)
  const says='Nothing landed for 40 minutes: a change failed a check with the others. Spool set that change aside and goes on with the others.'
  await page.route('**/api/state',async route=>{
    const response=await route.fetch(),all=await response.json()
    expect(all.still).toEqual([])
    await route.fulfill({response,json:{...all,still:[{id:'landing-main-1',kind:'landing',since:minute,what:'Nothing landed for 40 minutes',says}]}})
  })
  await soon(page,expect=>expect(page.locator('main>*').first()).toHaveText(says))
  await shot(page,'phone-still')
  await close();await server.stop()
})

test('the first page says that another factory works while this one rests',async({browser,native})=>{
  createFleet(native.root)
  const server=await serve(native.root),{page,close}=await phone(browser)
  await paired(page,server.address,native)
  await expect(page.getByRole('heading',{name:'No work observed'})).toBeVisible()
  const done=await neighbour(native,'night').work()
  const line=page.getByText('The factory in night is working: 1 job running. Open it in Spool on your computer.')
  await soon(page,expect=>expect(line).toBeVisible())
  await shot(page,'phone-elsewhere')
  await done()
  await soon(page,expect=>expect(line).toHaveCount(0))
  await close();await server.stop()
})

test('the page begins with what waits, and a tap or words answer it',async({browser,native})=>{
  createFleet(native.root)
  hopeless(native.root)
  const fail=(...ids:string[])=>{for(const id of ids)native.cli('queue','add','never.json','--id',id);native.cli('queue','work','--live')}
  const name=()=>ask(native,'Which name should it get? I would take quiet, as in src/quiet.rs.','quiet','silent'),port=()=>ask(native,'Which port is free?')
  name();older(native);port()
  const server=await serve(native.root)
  const {page,close}=await phone(browser)
  await paired(page,server.address,native)
  await tab(page,'Inbox')
  const inbox=page.getByRole('main',{name:'Inbox'}),title=inbox.getByRole('heading',{level:1}),button=(name:string)=>inbox.getByRole('button',{name,exact:true})
  await expect(title).toHaveText('Which name should it get?')
  // All of it can be read at once, without the name of a file.
  await expect(inbox.getByText('I would take quiet, as in a file.')).toBeVisible()
  await expect(page.getByRole('navigation').getByRole('button',{name:'Inbox'})).toHaveText('Inbox2')
  await inbox.getByRole('button',{name:'Which port is free?'}).click()
  await expect(title).toHaveText('Which port is free?')
  await inbox.getByRole('button',{name:'Which name should it get?'}).click()
  // A second tap in the same place was not meant for this one.
  await button('silent').click()
  expect(name()).toBeNull()
  await page.clock.runFor(600)
  await button('silent').click()
  await expect(title).toHaveText('Which port is free?')
  expect(name()).toBe('silent')
  await page.clock.runFor(600)
  await button('Answer').click()
  const sheet=page.getByRole('dialog',{name:'Answer'})
  await expect(sheet).toContainText('Which port is free?')
  await expect(sheet.getByRole('textbox')).toBeFocused()
  await sheet.getByRole('textbox').fill('8080 is')
  await sheet.getByRole('button',{name:'Send'}).click()
  await expect(sheet).toHaveCount(0)
  await expect(inbox).toHaveText('Your answer went to the agent.Nothing needs you.')
  await expect(page.getByRole('navigation').getByRole('button',{name:'Inbox'})).toHaveText('Inbox')
  expect(port()).toBe('8080 is')

  // One answer for all of a kind, and none at all from then on.
  fail('first','second')
  await soon(page,expect=>expect(title).toHaveText('No agent could finish 2 jobs. Try again?'))
  await expect(inbox.locator('.way').nth(1)).toHaveText(/^Drop themNothing is lost, since no change was made\./)
  await page.clock.runFor(600)
  await button('Drop them').click()
  await expect(inbox.getByText('Nothing needs you.')).toBeVisible()
  // One press is one line, and one Undo for both.
  await inbox.getByText('You dropped 2 jobs.').getByRole('button',{name:'Undo'}).click()
  await expect(title).toHaveText('No agent could finish 2 jobs. Try again?')
  await page.clock.runFor(600)
  await button('Drop them').click()
  await expect(inbox.getByRole('button',{name:'Undo'})).toHaveCount(1)
  fail('third')
  await soon(page,expect=>expect(title).toHaveText('No agent could finish “Third”. Try again?'))
  await inbox.getByRole('checkbox',{name:'From now on, let failed jobs go.'}).click()
  await button('Spool does 1 thing by itself').click()
  const kind=page.getByRole('dialog',{name:'What Spool does by itself'}).getByRole('checkbox',{name:'Let failed jobs go.'})
  await expect(kind).toBeChecked()
  await kind.click()
  await expect(kind).not.toBeChecked()
  await shut(page)
  await expect(inbox.getByText('Nothing needs you.')).toBeVisible()

  // Whoever looks elsewhere hears of a new one once. Home remains Home and keeps the reminder.
  await tab(page,'Home')
  ask(native,'Which size?','small')
  await soon(page,expect=>expect(page.locator('.toasts')).toHaveText('Needs you: Which size?'))
  await expect(page.getByRole('main',{name:'Home'})).toBeVisible()
  await page.clock.fastForward(6*minute*1000)
  await expect(page.getByRole('main',{name:'Home'})).toBeVisible()
  await page.getByRole('button',{name:'1 item waiting for you. Open inbox'}).click()
  await expect(title).toHaveText('Which size?')
  // Who taps a tab before the first look comes in stays there.
  let come=()=>{}
  const slow=new Promise<void>(ok=>{come=ok})
  await page.route('**/api/state',async route=>{await slow;await route.continue()})
  await page.reload()
  await tab(page,'Jobs')
  come()
  await expect(page.getByRole('main',{name:'Jobs'})).toContainText('Showing')
  await close();await server.stop()
})

/** The phone's page of a factory with this in its inbox. */
async function waits(page:Page,entries:Entry[],more:Partial<Inbox>={}){
  const list={entries,more}
  await page.route('**/api/state',async route=>{
    const response=await route.fetch(),all=await response.json()
    await route.fulfill({response,json:{...all,inbox:{entries:list.entries,done:[],always:kinds,...list.more},
      jobs:list.entries.flatMap(e=>e.job?[{id:e.job,status:e.kind==='failed'?'failed':'held',writer:'claude',updated_at:e.since,notes:0}]:[])}})
  })
  return list
}
test('what only the computer can do says so, and what cannot be taken back asks twice',async({browser,native})=>{
  createFleet(native.root)
  const server=await serve(native.root)
  const {page,close}=await phone(browser)
  const list=await waits(page,several),sent:unknown[]=[]
  await page.route('**/api/inbox',route=>{sent.push(route.request().postDataJSON());return route.fulfill({json:{version:1,answered:[]}})})
  await paired(page,server.address,native)
  await tab(page,'Inbox')
  const inbox=page.getByRole('main',{name:'Inbox'}),title=inbox.getByRole('heading',{level:1}),button=(name:string)=>inbox.getByRole('button',{name,exact:true})
  const pictures=async(name:string)=>{
    const size=page.viewportSize()!
    for(const scheme of ['dark','light'] as const){
      await page.emulateMedia({colorScheme:scheme})
      await shot(page,'phone-inbox-'+name+'-'+scheme)
      await fits(page,'inbox-'+name,scheme)
      await page.setViewportSize(size)
    }
  }
  const pick=async(ask:string)=>{await inbox.getByRole('button',{name:ask}).click();await expect(title).toHaveText(ask);await page.clock.runFor(600)}
  await expect(title).toHaveText('Sign in to Codex on this computer.')
  await expect(inbox).toContainText('Only at your computer: “Sign in”.')
  await expect(button('Sign in')).toHaveCount(0)
  await pictures('full')
  await pick('The check of 3 jobs broke. Try again?')
  const three='held-parser-errors,held-date-format,held-retry-logic'
  await button('Cancel them').click()
  expect(sent).toEqual([])
  await button('Tap again to cancel all 3').click()
  await expect.poll(()=>sent).toEqual([{id:three,answer:'cancel'}])
  await button('Try again').click()
  await expect.poll(()=>sent[1]).toEqual({id:three,answer:'retry'})
  await pictures('same')
  await pick('Should the export keep the old column names?')
  await pictures('asked')
  await pick('Leave pull request 41 closed?')
  await expect(inbox.getByRole('link',{name:'Open it'})).toHaveAttribute('href','https://example.test/pull/41')
  await pick('No agent could finish “Dark colors”. Try again?')
  await button('See what happened').click()
  await expect(page.getByRole('dialog',{name:'dark-colors'})).toBeVisible()
  await shut(page)

  // While an answer is carried out there is nothing to tap. Then it says how that went.
  list.entries=[{...several[0],doing:{says:'Checking…',since:0}}]
  await soon(page,expect=>expect(inbox.getByRole('status')).toHaveText('Checking…'))
  await expect(inbox.getByRole('region',{name:'Needs you'}).getByRole('button')).toHaveCount(0)
  // A sign-in with a code goes on where its page is.
  list.entries=[{...several[0],doing:{says:'Enter AB12-CD34 on https://example.test/device and Spool goes on when you are done.',since:0}}]
  await soon(page,expect=>expect(inbox.getByRole('status')).toHaveText('Enter AB12-CD34 on example.test and Spool goes on when you are done.'))
  const there=inbox.getByRole('link',{name:'Open the page'})
  await expect(there).toHaveAttribute('href','https://example.test/device')
  // It looks like the buttons in its place.
  await expect(there).toHaveCSS('text-decoration-line','none')
  await expect(there).toHaveCSS('justify-content','center')
  await pictures('code')
  list.entries=[{...several[0],failed:'it still does not work'}]
  await soon(page,expect=>expect(inbox.getByRole('alert')).toHaveText('That did not work: it still does not work'))
  await expect(button('I signed in')).toBeVisible()
  Object.assign(list,{entries:several.slice(0,1)})
  await soon(page,expect=>expect(inbox.getByRole('alert')).toHaveCount(0))
  await pictures('one')
  Object.assign(list,{entries:[],more:{done:[{id:'x',says:'Codex works again on this computer.',at:0}]}})
  await soon(page,expect=>expect(inbox).toHaveText('Codex works again on this computer.Nothing needs you.'))
  list.more={}
  await soon(page,expect=>expect(inbox).toHaveText('Nothing needs you.'))
  await pictures('empty')
  await close();await server.stop()
})

test('a job whose call broke off is among those that wait, and a waiting one can be cancelled',async({browser,native})=>{
  createFleet(native.root)
  for(const id of ['broken-off','waiting-job'])native.cli('queue','add','mission.json','--id',id)
  await dieDuringCall(native.root)
  const server=await serve(native.root)
  const {page,close}=await phone(browser)
  await paired(page,server.address,native)
  await tab(page,'Jobs')
  const waiting=page.locator('main section',{has:page.getByRole('heading',{name:/^Waiting/})})
  await expect(waiting.locator('li')).toHaveCount(2)
  await expect(page.getByRole('heading',{name:/^Needs you/})).toHaveCount(0)
  await waiting.getByRole('button',{name:/broken-off/}).click()
  const broken=page.getByRole('dialog',{name:'broken-off'})
  await expect(broken).toContainText(/the agent may still work. Start work to go on with this job in (1m|\d+s) at the latest./)
  await expect(broken.getByRole('button',{name:'Cancel job'})).toHaveCount(0)
  await broken.getByRole('button',{name:'Close'}).click()
  await waiting.getByRole('button',{name:/waiting-job/}).click()
  await page.getByRole('button',{name:'Cancel job'}).click()
  await page.getByRole('button',{name:'Tap again to cancel this job'}).click()
  await soon(page,expect=>expect(waiting.locator('li')).toHaveCount(1))
  await close();await server.stop()
})

test('a phone without permission to start work says so, and survives a lost server',async({browser,native})=>{
  createFleet(native.root)
  native.cli('queue','add','mission.json','--id','first-job')
  const server=await serve(native.root)
  const {page}=await phone(browser,'dark')
  await page.goto(server.address)
  await page.getByLabel('Code').fill('2222-2222')
  await page.getByRole('button',{name:'Pair this phone'}).click()
  await expect(page.getByRole('alert')).toContainText('wrong or no longer valid')
  await page.getByLabel('Code').fill(code(native).code.toLowerCase())
  await page.getByRole('button',{name:'Pair this phone'}).click()
  await tab(page,'Inbox')
  await expect(asks(page)).toHaveText('Start the agents?')
  await expect(page.locator('main')).toContainText('Only at your computer: “Start them”.')
  await expect(page.getByRole('button',{name:'Start them'})).toHaveCount(0)
  await tab(page,'Home')
  await expect(page.locator('main')).toContainText('Start work from your computer.')
  await expect(page.getByRole('button',{name:'Leader',exact:true})).toHaveCount(0)
  await page.getByRole('button',{name:'Jobs',exact:true}).click()
  await page.getByRole('button',{name:/first-job/}).click()
  await page.getByRole('button',{name:'Cancel job'}).click()
  await page.getByRole('button',{name:'Tap again to cancel this job'}).click()
  await expect(page.getByRole('dialog')).toHaveCount(0)
  await expect(page.locator('main')).toContainText('Finished')
  await shot(page,'phone-dark')
  await server.stop()
  await soon(page,expect=>expect(page.locator('header')).toContainText(/OfflineCan’t reach your computer. What you see is \d+s old./))
  await expect(page.locator('main')).toContainText('first-job')
  expect(existsSync(join(native.root,'goals'))).toBe(false)
  await page.context().close()
})

test('the whole page is used with a keyboard, and a refresh never takes the focus away',async({browser,browserName,native})=>{
  createFleet(native.root)
  for(let n=0;n<12;n++)native.cli('queue','add','mission.json','--id','job-'+n)
  const server=await serve(native.root,'--start')
  const {page,close}=await phone(browser)
  await page.setViewportSize({width:375,height:667})
  await paired(page,server.address,native)
  // On an iPhone a button that gets the focus stays out of sight. Here nothing scrolls to what a script gives it to.
  await page.evaluate(()=>{const focus=HTMLElement.prototype.focus;HTMLElement.prototype.focus=function(){focus.call(this,{preventScroll:true})}})
  // On a Mac, Safari goes to a button only with the Option key.
  const next=browserName==='webkit'&&process.platform==='darwin'?'Alt+Tab':'Tab'
  async function walk(steps:number,key=next){
    const names:string[]=[]
    while(names.length<steps){
      await page.keyboard.press(key)
      names.push(await page.locator(':focus').innerText())
      await expect.poll(()=>ring(page),'the ring around '+names.at(-1)).toBe(true)
    }
    return names
  }
  await expect(page.getByRole('main',{name:'Home'})).toBeFocused()
  const reminder=page.getByRole('button',{name:'1 item waiting for you. Open inbox'})
  await reminder.focus()
  await reminder.press('Enter')
  await expect(page.getByRole('main',{name:'Inbox'})).toBeFocused()
  await expect(asks(page)).toHaveText('Start the agents?')
  expect(await walk(7)).toEqual(['Start them','Not now','Tell me when something waits','Home','Inbox\n1','Jobs','Usage'])

  // A tab keeps the focus when it is pressed. In a long list no job hides behind the tabs.
  await page.getByRole('button',{name:'Jobs',exact:true}).press('Enter')
  await expect(page.getByRole('button',{name:'Jobs',exact:true})).toBeFocused()
  await page.getByRole('main',{name:'Jobs'}).focus()
  expect((await walk(12)).every(name=>name.startsWith('job-'))).toBe(true)
  // Without a marker Safari would not say that it is a list.
  await expect(page.locator('ol')).not.toHaveCSS('list-style-type','none')

  // The focus goes into a job and back to it, wherever it stands by then.
  const row=page.getByRole('button',{name:/^job-3\b/}),sheet=page.getByRole('dialog',{name:'job-3'})
  await row.press('Enter')
  await expect(sheet.locator(':focus')).toHaveCount(1)
  // It stays in there when its button goes.
  await sheet.getByRole('button',{name:'Cancel job'}).focus()
  native.cli('queue','cancel','job-3')
  await soon(page,expect=>expect(sheet).toContainText('Cancelled'))
  await expect(sheet.getByRole('button',{name:'Close'})).toBeFocused()
  await expect(sheet.getByRole('textbox')).toHaveCount(0)
  await page.keyboard.press('Escape')
  await expect(sheet).toHaveCount(0)
  const finished=page.locator('section',{hasText:'Finished'}).getByRole('button')
  await expect(finished).toBeFocused()
  await expect.poll(()=>ring(page)).toBe(true)
  // When a job in the list goes, it goes along and stays in sight, although the rows above change too.
  const names=await page.locator('.jobs b').allInnerTexts(),other=page.getByRole('button',{name:new RegExp('^'+names[3]+'\\b')})
  await other.evaluate(e=>{e.focus();e.scrollIntoView()})
  for(const id of [names[0],names[3]])native.cli('queue','cancel',id)
  await soon(page,expect=>expect(finished).toHaveCount(3))
  await expect(other).toBeFocused()
  await expect.poll(()=>ring(page)).toBe(true)
  // The jobs that follow do not push it away, not even from right above the tabs.
  await other.evaluate(e=>scrollBy(0,e.getBoundingClientRect().bottom-document.querySelector('.foot')!.getBoundingClientRect().top+9))
  await nextSecond()
  for(const id of names.slice(4,8))native.cli('queue','cancel',id)
  await soon(page,expect=>expect(finished).toHaveCount(7))
  await expect(other).toBeFocused()
  await expect.poll(()=>ring(page)).toBe(true)
  // A finger gets the same: Safari gives a button that is tapped no focus by itself.
  await row.click()
  await shut(page)
  await expect(row).toBeFocused()
  // With a job that is gone for good, it goes to the page, and that stays where it is.
  await row.press('Shift')
  await page.evaluate(()=>scrollTo(0,0))
  await page.route('**/api/state',async route=>{
    const response=await route.fetch(),all=await response.json()
    await route.fulfill({response,json:{...all,jobs:all.jobs.filter((j:{id:string})=>j.id!=='job-3')}})
  })
  await soon(page,expect=>expect(row).toHaveCount(0))
  await expect(page.getByRole('main',{name:'Jobs'})).toBeFocused()
  expect(await page.evaluate(()=>scrollY)).toBe(0)

  // Without a connection the header grows. On the way back up it hides no job, and none with large text.
  await page.route('**/api/**',route=>route.abort())
  await soon(page,expect=>expect(page.locator('header')).toContainText('What you see is'))
  for(const size of ['','200%']){
    await page.evaluate(size=>{document.documentElement.style.fontSize=size},size)
    // Home is now the first navigation button, directly after the last job.
    await page.getByRole('navigation').getByRole('button',{name:'Home',exact:true}).focus()
    expect((await walk(11,next.replace('Tab','Shift+Tab'))).every(name=>name.startsWith('job-'))).toBe(true)
  }
  await close();await server.stop()
})

test('the page says once what agents finished, what needs the person and that the line is gone',async({browser,native})=>{
  createFleet(native.root)
  const add=(id:string)=>native.cli('queue','add','mission.json','--id',id),held=['held-1','held-2','held-3','held-4']
  add('old-job')
  native.cli('queue','work','--live')
  for(const id of ['good-job','spare-job',...held])add(id)
  for(const id of held)hold(native.root,id)
  const server=await serve(native.root,'--start','--leader','local')
  const {page,close}=await phone(browser)
  // The list a phone gets has an end. What was behind it is no news when it comes up.
  const state='**/api/state'
  await page.route(state,async route=>{
    const response=await route.fetch(),all=await response.json()
    await route.fulfill({response,json:{...all,jobs:all.jobs.filter((j:{id:string})=>j.id!=='old-job')}})
  },{times:1})
  await nextSecond()
  await paired(page,server.address,native)
  await tab(page,'Home')
  await expect(page.locator('.hero')).toContainText('1 verified job, 6 waiting')
  const said=await listen(page)
  // One look takes long. All of this happens before the next one, and then the old one comes in.
  let arrive=()=>{}
  const stuck=new Promise<void>(done=>page.route(state,async route=>{
    const response=await route.fetch()
    done()
    await new Promise<void>(done=>{arrive=done})
    await route.fulfill({response})
  },{times:1}))
  await page.clock.fastForward(5000)
  await stuck
  // Someone who cancels a job knows that it is.
  native.cli('queue','cancel','spare-job')
  add('new-job')
  native.cli('queue','work','--live')
  await page.evaluate(()=>dispatchEvent(new Event('online')))
  await expect(page.locator('.hero')).toContainText('3 verified jobs, 4 waiting')
  arrive()
  const news=await said()
  expect(news).toHaveLength(1)
  expect(news[0].split('. ').sort()).toEqual(['Needs you: 4 things',expect.stringMatching(/^Verified: (good-job, new-job|new-job, good-job)$/)])
  await expect(page.locator('.toasts')).toHaveText(news[0])

  // The answer of the leader is announced. All of its text is not.
  await tab(page,'Leader')
  await page.getByLabel('Message the leader').fill('What is next?')
  await page.getByRole('button',{name:'Send',exact:true}).click()
  await soon(page,expect=>expect(page.locator('.reply')).toContainText('The local worker can take the next job.'))
  await soon(page,async expect=>expect((await said()).slice(news.length)).toEqual(['Thinking…','The leader answered']))

  // The age of what is shown counts on in silence.
  await page.route('**/api/**',route=>route.abort())
  await soon(page,expect=>expect(page.locator('header')).toContainText(/OfflineCan’t reach your computer. What you see is (3\d|4\d)s old./))
  await page.unroute('**/api/**')
  await soon(page,expect=>expect(page.locator('header')).toHaveText('AtlasIdle'))
  expect((await said()).slice(news.length+2)).toEqual(['Can’t reach your computer','Connected again'])
  await close();await server.stop()
})

test('a job that needs the person can be put back, and what came of it outlives its page',async({browser,native})=>{
  createFleet(native.root)
  native.cli('queue','add','mission.json','--id','held-job')
  hold(native.root,'held-job')
  native.cli('queue','work','--live')
  const server=await serve(native.root)
  const {page,close}=await phone(browser)
  await paired(page,server.address,native)
  await tab(page,'Inbox')
  await expect(asks(page)).toHaveText(/^Put back a file that “.+” needs\.$/)
  // What was so before the page opened is no news.
  expect(await page.locator('.toasts').innerText()).toBe('')
  await tab(page,'Jobs')
  await page.getByRole('button',{name:/held-job/}).click()
  const sheet=page.getByRole('dialog',{name:'held-job'})
  // It says that there is a reason, and never the text of an error.
  await expect(sheet).toContainText('HeldYour computer cannot read this job. Look there for the reason.')
  await expect(sheet).not.toContainText('frozen')
  const said=await listen(page)
  await sheet.getByRole('button',{name:'Cancel job'}).click()
  // Nothing is said twice, not even when more follows at once.
  await page.route('**/api/queue',route=>route.abort(),{times:1})
  await sheet.getByRole('button',{name:'Try again'}).click()
  await expect(sheet.locator('.toasts')).toContainText('Can’t reach your computer')
  await sheet.getByRole('button',{name:'Try again'}).click()
  await expect(sheet).toHaveCount(0)
  await expect(page.getByText('Back in the queue')).toBeInViewport()
  await expect.poll(said).toEqual(['Tap again to cancel this job','Can’t reach your computer','Back in the queue','Needs you: Start the agents?'])
  await expect(page.getByRole('heading',{name:/^Waiting/})).toBeVisible()
  await expect(page.getByRole('heading',{name:/^Needs you/})).toHaveCount(0)
  await close();await server.stop()
})

test('a bad line never stops the page, and what it shows then says its age',async({browser,native})=>{
  createFleet(native.root)
  native.cli('queue','add','mission.json','--id','first-job')
  writeFileSync(join(native.root,'hold'),'')
  const server=await serve(native.root,'--start')
  const {page,close}=await phone(browser)
  await paired(page,server.address,native)
  await tab(page,'Inbox')
  await page.getByRole('button',{name:'Start them'}).click()
  await page.getByRole('button',{name:'Until the queue is empty'}).click()
  await tab(page,'Home')
  const head=page.locator('header'),state='**/api/state',back=()=>soon(page,expect=>expect(head).toHaveText('AtlasWorking'))
  await back()
  // The queue works a moment before its first call begins. Until then nobody knows who is on it.
  await soon(page,expect=>expect(page.locator('.cards')).toContainText('Local model'))
  // The page gives a request up after some seconds. From here on it does so after parts of one.
  await page.evaluate(()=>{const real=AbortSignal.timeout.bind(AbortSignal);AbortSignal.timeout=ms=>real(ms/50)})

  // One look that fails is made up for by the next.
  const failed=page.waitForEvent('requestfailed')
  await page.route(state,route=>route.abort(),{times:1})
  await page.clock.fastForward(2000)
  await failed
  expect(await head.innerText()).not.toContain('Offline')
  // A reply that breaks off is no reply, and does not end the looking.
  let looks=0
  await page.route(state,route=>looks++?route.continue():route.fulfill({contentType:'application/json',body:'{"version":1,"as_of":17'}))
  await soon(page,async expect=>expect(looks).toBeGreaterThan(2))
  await page.unroute(state)
  await back()
  // Nor does a request that nobody answers. A job opens all the same, with what is known of it.
  await page.route('**/api/**',()=>{})
  await soon(page,expect=>expect(head).toContainText('OfflineCan’t reach your computer. What you see is'))
  await expect(page.getByRole('heading',{name:'Last observed work'})).toBeVisible()
  await expect(page.getByText('Current work is unknown. Last seen: 1 agent on 1 call.')).toBeVisible()
  await expect(page.getByLabel('Last observed calls')).toContainText('Local model')
  await expect(page.getByRole('region',{name:'Configured host groups'})).toContainText('Current work unknown.')
  await expect(page.locator('.home-loop')).not.toHaveClass(/moving/)
  await expect(page.locator('.home-motion-toggle')).toHaveCount(0)
  await page.getByRole('button',{name:'Steer first-job'}).click()
  await expect(page.getByRole('dialog',{name:'first-job'})).toContainText('Running, Local model is on it')
  await page.getByLabel('Note to this job’s agents').fill('Keep the newline.')
  await page.getByRole('button',{name:'Send note'}).click()
  await expect(page.locator('dialog .toasts')).toHaveText('Can’t reach your computer')
  await page.keyboard.press('Escape')
  // When the phone has a line again, the page looks at once. Its own time stands still here.
  await page.clock.pauseAt(await page.evaluate(()=>Date.now()+1000))
  await page.unroute('**/api/**')
  await page.evaluate(()=>dispatchEvent(new Event('online')))
  await expect(head).toHaveText('AtlasWorking')
  await expect(page.getByRole('heading',{name:'1 agent working'})).toBeVisible()
  await page.clock.resume()

  // Out of a pocket after hours, the phone does not pass old news off as new, and no agent has worked for hours.
  const hidden=(hidden:boolean)=>page.evaluate(hidden=>{
    Object.defineProperty(document,'hidden',{configurable:true,value:hidden})
    document.dispatchEvent(new Event('visibilitychange'))
  },hidden)
  await hidden(true)
  await page.clock.fastForward('03:00:00')
  await page.route(state,()=>{})
  await page.evaluate(()=>{AbortSignal.timeout=()=>new AbortController().signal})
  await hidden(false)
  await expect(head).toHaveText('AtlasConnectingWhat you see is 3h 0m old.')
  await expect(page.locator('.cards time')).toHaveText(/^0:\d\d$/)
  await page.unroute(state)
  await hidden(false)
  rmSync(join(native.root,'hold'))
  await soon(page,expect=>expect(page.getByRole('heading',{name:'No work observed'})).toBeVisible())
  await close();await server.stop()
})

test('what somebody typed is kept until it has arrived',async({browser,native})=>{
  createFleet(native.root)
  native.cli('queue','add','mission.json','--id','first-job')
  const server=await serve(native.root,'--leader','local')
  const {page,close}=await phone(browser)
  await paired(page,server.address,native)
  const ask=page.getByLabel('Message the leader'),send=page.getByRole('button',{name:'Send',exact:true}),note=page.getByLabel('Note to this job’s agents')
  const open=()=>page.getByRole('button',{name:/first-job/}).click()
  // It waits in its box while the person looks at something else, and when the phone loads the page again.
  await tab(page,'Leader')
  await ask.fill('What is next?')
  await tab(page,'Jobs')
  await open()
  await note.fill('Keep the newline.')
  await page.keyboard.press('Escape')
  await open()
  await expect(note).toHaveValue('Keep the newline.')
  await page.reload()
  await tab(page,'Jobs')
  await open()
  await page.getByRole('button',{name:'Send note'}).click()
  await expect(page.locator('.notes')).toContainText('Keep the newline.')
  await expect(note).toHaveValue('')
  // Not even the end of the job takes it out of somebody's hands.
  await note.fill('And the tests.')
  native.cli('queue','cancel','first-job')
  await soon(page,expect=>expect(page.getByRole('dialog')).toContainText('Cancelled'))
  await expect(note).toBeVisible()
  await expect(note).toHaveValue('And the tests.')
  await page.keyboard.press('Escape')
  await tab(page,'Leader')
  await expect(ask).toHaveValue('What is next?')

  // A message that never reached the computer comes back, before what was typed since.
  const talk='**/api/leader',asks=(route:Route)=>route.request().method()==='POST'
  await page.route(talk,async route=>{
    if(!asks(route))return route.continue()
    await ask.fill('And then?')
    await route.abort()
  })
  await send.click()
  await expect(page.locator('.toasts .bad')).toHaveText('Not sent. Can’t reach your computer')
  await expect(ask).toHaveValue('What is next?\nAnd then?')
  await expect(page.locator('.mine')).toHaveCount(0)
  await page.unroute(talk)
  await ask.fill('What is next?')
  // One that did stays sent, although the line breaks before the answer, and even before its turn is written down.
  writeFileSync(join(native.root,'hold'),'')
  await page.route(talk,async route=>{
    if(!asks(route)){
      const response=await route.fetch(),{turns,asking}=await response.json()
      return route.fulfill({response,json:{asking,turns:turns.filter((turn:{id:string})=>turn.id!==asking?.id)}})
    }
    void route.fetch().catch(()=>{})
    await expect.poll(()=>existsSync(join(native.root,'holding'))).toBe(true)
    await route.abort()
  })
  const broke=page.waitForEvent('requestfailed')
  await send.click()
  await broke
  await soon(page,expect=>expect(page.locator('.thinking')).toHaveText('Thinking…'))
  await expect(ask).toHaveValue('')
  // It is no draft any more, whatever the person looks at meanwhile.
  await tab(page,'Home')
  await tab(page,'Leader')
  await expect(page.locator('.mine')).toHaveText('What is next?')
  await expect(ask).toHaveValue('')
  rmSync(join(native.root,'hold'))
  await soon(page,expect=>expect(page.locator('.reply')).toContainText('The local worker can take the next job.'))
  await expect(page.locator('.mine')).toHaveText('What is next?')
  await expect(ask).toHaveValue('')
  // The leader gets a name as the project writes it, and it is still the same message,
  // whether its answer arrives or the line breaks just then. A look at the talk can still be on
  // its way through the stand-in above, and ends first.
  await page.unrouteAll({behavior:'wait'})
  native.cli('words','add','Postgres','--heard','post gress')
  for(const breaks of [false,true]){
    if(breaks)await page.route(talk,async route=>{
      if(!asks(route))return route.continue()
      await route.fetch()
      await route.abort()
    })
    await ask.fill('Is post gress ready?')
    await send.click()
    await expect(page.locator('.mine')).toHaveText(['What is next?','Is Postgres ready?',...breaks?['Is Postgres ready?']:[]])
    await expect(page.locator('.thinking')).toHaveCount(0)
    await expect(ask).toHaveValue('')
    await expect(page.locator('.toasts .bad')).toHaveCount(0)
  }
  await page.unroute(talk)

  // Nothing of it stays on a phone that is removed.
  await ask.fill('And then?')
  native.cli('remote','revoke','--all')
  await soon(page,expect=>expect(page.getByRole('heading',{name:'Pair with Spool'})).toBeVisible())
  expect(await page.evaluate(()=>localStorage.length)).toBe(0)
  await close();await server.stop()
})

test('what the leader offers has a button on the phone, and an old answer its day',async({browser,native})=>{
  createFleet(native.root)
  const server=await serve(native.root,'--leader','local')
  const {page,close}=await phone(browser)
  await paired(page,server.address,native)
  const step=(n:number,says:string,more:object)=>({id:'lead-1.'+n,n,do:'pause',why:'The tests fail.',says,state:'offered',...more})
  const pressed:unknown[]=[]
  let first:object={}
  await page.route('**/api/leader',route=>route.fulfill({json:{asking:null,asked:null,turns:[{id:'lead-1',message:'Stop everything.',answer:'I can pause it.',
    at:200*86_400,status:'verified',writer:'local',steps:[step(1,'Pause the queue',first),step(2,'Start again what ended by itself',{away:false})]}]}}))
  await page.route('**/api/step',route=>{
    pressed.push(route.request().postDataJSON())
    first=pressed.length>1?{state:'undone'}:{state:'done',undo:true}
    return route.fulfill({json:{done:true}})
  })
  await tab(page,'Leader')
  const steps=page.locator('.steps li')
  await expect(steps).toHaveCount(2)
  await expect(page.locator('.reply .owner')).toContainText('1970')
  await expect(steps.nth(1)).toContainText('Only at your computer.')
  await expect(steps.nth(1).getByRole('button')).toHaveCount(0)
  await page.getByRole('button',{name:'Do it: Pause the queue'}).click()
  await expect(steps.first()).toContainText('Done.')
  await page.getByRole('button',{name:'Undo: Pause the queue'}).click()
  await expect(steps.first()).toContainText('You took this back.')
  expect(pressed).toEqual([{turn:'lead-1',step:1,undo:false},{turn:'lead-1',step:1,undo:true}])
  await close();await server.stop()
})

test('another factory at the same address costs the phone neither its key nor its drafts',async({browser,native})=>{
  createFleet(native.root)
  const server=await serve(native.root,'--leader','local')
  const {page,close}=await phone(browser)
  await paired(page,server.address,native)
  await tab(page,'Leader')
  await page.getByLabel('Message the leader').fill('What is next?')
  const state='**/api/state'
  await page.route(state,route=>route.fulfill({status:401,json:{error:'Pair this phone again',factory:'0123456789abcdef'}}))
  await soon(page,expect=>expect(page.getByRole('alert')).toContainText('Another factory answers here now. This phone keeps its key to '))
  await page.unroute(state)
  await page.reload()
  await expect(page.getByRole('main',{name:'Home'})).toBeVisible()
  await tab(page,'Leader')
  await expect(page.getByLabel('Message the leader')).toHaveValue('What is next?')
  await close();await server.stop()
})
test('a refusal that comes late takes no key away from a phone that went on with another one',async({browser,native})=>{
  createFleet(native.root)
  const server=await serve(native.root)
  const {page,close}=await phone(browser)
  await paired(page,server.address,native)
  const held=()=>page.evaluate(()=>localStorage.getItem('spool.device')),key=await held()
  await page.evaluate(()=>{
    const keys=JSON.parse(localStorage.getItem('spool.keys')??'{}')
    localStorage.setItem('spool.keys',JSON.stringify({...keys,'0123456789abcdef':'old'}))
    localStorage.setItem('spool.device','old')
  })
  const answer:(()=>void)[]=[]
  await page.route('**/api/state',async route=>{
    if(route.request().headers().authorization==='Bearer old')await new Promise<void>(done=>answer.push(done))
    await route.continue()
  })
  await page.reload()
  await page.evaluate(()=>{window.dispatchEvent(new Event('online'))})
  await expect.poll(()=>answer.length).toBe(2)
  answer[0]()
  await expect.poll(held).toBe(key)
  const late=page.waitForResponse(r=>r.status()===401)
  answer[1]()
  await (await late).finished()
  await soon(page,expect=>expect(page.getByRole('main',{name:'Home'})).toBeVisible())
  await expect(page.getByRole('heading',{name:'Pair with Spool'})).toHaveCount(0)
  expect(await held()).toBe(key)
  await close();await server.stop()
})
test('a message that fails while somebody looks elsewhere comes back into the box that is there',async({browser,native})=>{
  createFleet(native.root)
  const server=await serve(native.root,'--leader','local')
  const {page,close}=await phone(browser)
  await paired(page,server.address,native)
  const ask=page.getByLabel('Message the leader'),talk='**/api/leader'
  await tab(page,'Leader')
  let cut=()=>{},next:(()=>void)|undefined,hold=false
  await page.route(talk,async route=>{
    if(route.request().method()==='POST'){
      await new Promise<void>(done=>{cut=done})
      return route.abort()
    }
    // The view that is opened again asks first and hears last. Otherwise it takes the message
    // back before the old one could lose it.
    if(hold){hold=false;await new Promise<void>(done=>{next=done})}
    await route.continue()
  })
  await ask.fill('And then?')
  await page.getByRole('button',{name:'Send',exact:true}).click()
  await tab(page,'Home')
  hold=true
  await tab(page,'Leader')
  await expect(page.locator('.mine')).toHaveText('And then?')
  await expect.poll(()=>!!next).toBe(true)
  const old=page.waitForResponse(r=>r.url().endsWith('/api/leader')&&r.request().method()==='GET')
  cut()
  await (await old).finished()
  next?.()
  await soon(page,expect=>expect(ask).toHaveValue('And then?'))
  await expect(page.locator('.mine')).toHaveCount(0)
  await close();await server.stop()
})

test('a refresh leaves everything where the person scrolled it',async({browser,native})=>{
  createFleet(native.root)
  writeFileSync(join(native.root,'long.json'),JSON.stringify({...JSON.parse(readFileSync(join(native.root,'mission.json'),'utf8')),goal:'One line of the goal.\n'.repeat(40)}))
  for(let n=0;n<14;n++)native.cli('queue','add','mission.json','--id','job-'+n)
  await nextSecond()
  native.cli('queue','add','long.json','--id','long-job')
  writeFileSync(join(native.root,'answer.md'),'| Job | Why | Since | Next |\n|---|---|---|---|\n| first-job | '+'It has waited for a long time. '.repeat(9)+'| yesterday | the local worker |\n')
  const server=await serve(native.root,'--leader','local')
  const {page,close}=await phone(browser)
  await paired(page,server.address,native)
  await tab(page,'Jobs')
  await page.getByRole('button',{name:/long-job/}).click()
  const sheet=page.getByRole('dialog',{name:'long-job'})
  await expect(sheet).toContainText('1 file in scope')
  await page.getByLabel('Note to this job’s agents').fill('One\nTwo\nThree\nFour')
  const end=()=>sheet.evaluate(e=>Math.round(e.scrollHeight-e.clientHeight-e.scrollTop))
  await sheet.evaluate(e=>e.scrollTo(0,e.scrollHeight))
  await page.route('**/api/jobs/*',async route=>{await route.continue();looks++})
  let looks=0
  await soon(page,async expect=>expect(looks).toBeGreaterThan(1))
  expect(await end()).toBe(0)
  await shut(page)

  // The job that was open goes elsewhere, the line breaks and comes back. What a finger moved into sight does not move by a line.
  const name=await page.locator('.jobs b').nth(9).innerText()
  const row=page.getByRole('button',{name:new RegExp('^'+name+'\\b')}),place=()=>row.evaluate(e=>e.getBoundingClientRect().top)
  await row.evaluate(e=>e.scrollIntoView({block:'center'}))
  // The page sees to it in every browser by itself, because Safari on a phone does not.
  await expect(page.locator('#app')).toHaveCSS('overflow-anchor','none')
  const scrolls=await page.evaluateHandle(()=>{
    const all:unknown[]=[],real=window.scrollBy as (...to:unknown[])=>void
    window.scrollBy=(...to:unknown[])=>{all.push(to);real(...to)}
    return all
  }),calm=async(go:()=>Promise<unknown>)=>{
    const all=await scrolls.jsonValue()
    await go()
    expect(await scrolls.jsonValue()).toEqual(all)
  }
  // It only scrolls when something moved. Even by nothing it would stop a scroll that is under way.
  await calm(async()=>{
    const look=page.waitForResponse('**/api/state')
    await page.clock.fastForward(5000)
    await look
  })
  let before=await place()
  const still=async()=>expect(Math.abs(await place()-before)).toBeLessThan(2)
  const finished=page.locator('section',{hasText:'Finished'}),finish=async(count:number)=>{
    native.cli('queue','cancel',await page.locator('.jobs b').first().innerText())
    await soon(page,expect=>expect(finished.locator('li')).toHaveCount(count))
  }
  await finish(1)
  await still()
  // On an iPhone a scroll of the page moves the text box above the keyboard. So it waits until the job is closed.
  await row.click()
  await page.getByLabel('Note to this job’s agents').click()
  await calm(()=>finish(2))
  await shut(page)
  await still()
  await page.route('**/api/**',route=>route.abort())
  await soon(page,expect=>expect(page.locator('header')).toContainText('What you see is'))
  await still()
  await page.unroute('**/api/**')
  await soon(page,expect=>expect(page.locator('header')).toHaveText('AtlasIdle'))
  await still()
  // The same with nothing but the space between two groups in the middle.
  const size=page.viewportSize()!
  await page.setViewportSize({...size,height:300})
  await finished.evaluate(e=>scrollBy(0,e.getBoundingClientRect().top-innerHeight/2-9))
  before=await place()
  await finish(3)
  await still()
  await page.setViewportSize(size)
  // When the middle one goes itself, the next one takes its place.
  await row.evaluate(e=>scrollBy(0,e.getBoundingClientRect().top+e.clientHeight/2-innerHeight/2))
  expect(await page.evaluate(()=>scrollY)).toBeGreaterThan(0)
  await calm(async()=>{
    native.cli('queue','cancel',name)
    await soon(page,expect=>expect(finished.locator('li')).toHaveCount(4))
  })

  await tab(page,'Leader')
  const ask=async(words:string)=>{
    await page.getByLabel('Message the leader').fill(words)
    await page.getByRole('button',{name:'Send',exact:true}).click()
  }
  await ask('What waits?')
  const table=page.getByRole('region',{name:'Table'}).first()
  await soon(page,expect=>expect(table).toBeVisible())
  await table.evaluate(e=>e.scrollTo(90,0))
  await ask('And what else?')
  await soon(page,expect=>expect(page.locator('.reply')).toHaveCount(2))
  expect(await table.evaluate(e=>e.scrollLeft)).toBe(90)
  // The header grows while somebody types to the leader.
  await page.getByLabel('Message the leader').click()
  expect(await page.evaluate(()=>scrollY)).toBeGreaterThan(0)
  await calm(async()=>{
    await page.route('**/api/**',route=>route.abort())
    await soon(page,expect=>expect(page.locator('header')).toContainText('What you see is'))
  })
  await close();await server.stop()
})

test('usage lists every plan and computer by maker, and says why a reading is missing',async({browser,native})=>{
  everyPlan(native.root,native.cli)
  const server=await serve(native.root)
  const {page,close}=await phone(browser)
  await paired(page,server.address,native)
  let asked=0
  page.on('request',request=>{if(request.url().endsWith('/api/cost'))asked++})
  await tab(page,'Usage')
  const row=(name:string|RegExp)=>page.locator('.spools li').filter({hasText:name})
  // The reading of one plan is only good for a second. It stays, with its age.
  await soon(page,expect=>expect(row('Google weekly')).toContainText('7.5% leftRead just now'))
  await expect(page.locator('main h2')).toHaveText(['Anthropic','OpenAI','Google','xAI','Cognition','Z.ai','Local models','Your computers','Last 24 hours'])
  await expect(page.locator('main h2 img')).toHaveCount(6)
  await expect(row('Claude weekly')).toContainText('28% leftResets in 1d')
  await expect(row('OpenAI Plan of the whole team')).toContainText('No reading yetSpool reads it when agents work')
  await expect(row('GLM weekly')).toContainText('No reading yetIt needs a usage reader')
  await expect(row('Grok')).toContainText('400 of 400 leftYour limit for SpoolNothing reads the plan itself yet.')
  await expect(row('Devin, Air')).toContainText('No limit set')
  await expect(row('Main computer')).toContainText('9 agents')
  await expect(row('studio-in-the-back-room')).toContainText('1 agentNot checked yet.')

  // What the last day cost comes on its own. It is asked for once, however often the page looks again.
  const cost=page.locator('main section').last()
  await expect(cost).toHaveText('Last 24 hoursCost: about $2.00 at API prices, included in your plans; about $2.00 with API keys at API prices.')
  for(const _ of 'ab'){
    const seen=page.waitForResponse('**/api/state')
    await page.evaluate(()=>dispatchEvent(new Event('online')))
    await seen
  }
  expect(asked).toBe(1)
  // Whoever leaves the page open sees a newer one after a minute.
  await page.clock.fastForward(61_000)
  await soon(page,()=>expect.poll(()=>asked).toBe(2))

  // The reel of the app: as thick as the reading, pale when it is old, bare without one.
  const thread=row('Claude weekly').locator('.thread rect').first()
  expect(Number(await thread.getAttribute('width'))).toBeCloseTo(2*(7.5+.28*15.5))
  await expect(thread).toHaveCSS('fill','rgb(217, 119, 87)')
  await expect(row('Workstation').locator('.thread rect').first()).toHaveCSS('fill','rgb(70, 86, 214)')
  await expect(row('Google weekly').locator('.gauge.old .thread')).toHaveCount(1)
  await expect(row('GLM weekly').locator('.gauge.unread')).toHaveCount(1)
  await expect(row('GLM weekly').locator('.thread')).toHaveCount(0)
  await close();await server.stop()
})

test('the leader’s answer is laid out as Markdown and stays text',async({browser,native})=>{
  createFleet(native.root)
  writeFileSync(join(native.root,'answer.md'),`## What runs next

Two jobs *can* run **now**, see [the plan](https://docs.example.test/plan) or https://example.test/a.

1. Fix \`mean([])\`
   - [x] Test written
   - [ ] Change written
2. Read the [notes](docs/notes.md)

| Plan | Left |
|:--|--:|
| Claude | 28% |

\`\`\`sh
spool queue add mission.json --id a-job-with-a-name-that-is-wider-than-the-phone
\`\`\`

> <b>Bold</b> <img src=x onerror="document.title='taken'"> <script>document.title='taken'</script>

[Tap here](javascript:document.title='taken') or [https://bank.example.test](https://other.example.test/x) or [backwards\u202e](https://last.example.test)
`)
  const server=await serve(native.root,'--leader','local')
  const {page,close}=await phone(browser)
  await paired(page,server.address,native)
  await tab(page,'Leader')
  writeFileSync(join(native.root,'hold'),'')
  await page.getByLabel('Message the leader').fill('What is **next**?')
  await page.getByRole('button',{name:'Send',exact:true}).click()
  // An answer is work too, even where no job was ever added.
  await tab(page,'Home')
  await soon(page,expect=>expect(page.locator('.hero')).toContainText('1 agent workingNo verified jobs yet'))
  await expect(page.getByLabel('Working now')).toContainText('Writing a leader reply')
  rmSync(join(native.root,'hold'))
  await tab(page,'Leader')
  const answer=page.locator('.prose')
  await soon(page,expect=>expect(answer.getByRole('heading',{name:'What runs next'})).toBeVisible())
  await expect(answer.locator('em')).toHaveText('can')
  await expect(answer.locator('strong')).toHaveText('now')
  await expect(answer.locator('ol>li')).toHaveCount(2)
  await expect(answer.getByRole('img',{name:'Done'})).toHaveCount(1)
  await expect(answer.getByRole('img',{name:'To do'})).toHaveCount(1)
  await expect(answer.getByRole('cell',{name:'28%'})).toHaveCSS('text-align','right')
  await expect(answer.locator('pre')).toContainText('--id a-job-with-a-name')
  // What a model wrote as HTML is read as it was written.
  await expect(answer.locator('blockquote')).toContainText('<b>Bold</b> <img src=x')
  await expect(answer.locator('b,script,img')).toHaveCount(0)
  expect(await page.title()).toBe('Spool')
  // Only web addresses can be opened, and the real one is always shown.
  await expect(answer.getByRole('link')).toHaveText(['the plan docs.example.test','https://example.test/a','https://bank.example.test other.example.test','backwards\u202e last.example.test'])
  for(const link of await answer.getByRole('link').all())await expect(link).toHaveAttribute('rel','noopener noreferrer')
  await expect(answer).toContainText('Tap here')
  // Not even text that turns the writing direction around hides it.
  expect(await answer.locator('a small').last().evaluate(e=>[1,2,3].map(at=>{
    const letter=document.createRange()
    letter.setStart(e.firstChild!,at);letter.setEnd(e.firstChild!,at+1)
    return letter.getBoundingClientRect().left
  }).every((x,n,all)=>!n||x>all[n-1]))).toBe(true)
  // The operator's own words stay as they were typed.
  await expect(page.locator('.mine')).toHaveText('What is **next**?')
  await close();await server.stop()
})

test('the loop says what it released last and what waits, and can be paused',async({browser,native})=>{
  createFleet(native.root)
  const server=await serve(native.root)
  const {page,close}=await phone(browser)
  await paired(page,server.address,native)
  await expect(page.getByRole('heading',{name:'No work observed'})).toBeVisible()
  await expect(page.locator('.ship')).toHaveCount(0)

  const {home,save}=improving(native.root,'Say which file is missing','Read a long line once','Name the slowest check','Stop after a full disk')
  const ship=page.locator('.ship')
  await soon(page,expect=>expect(ship).toContainText('Released last 1h 31m agoKeep the last line of a file'))
  await expect(ship).toContainText(/Waiting 4.*And 1 more/)
  await expect(ship).toContainText('The loop is not running.')
  await expect(ship.getByRole('link',{name:'Pull request 7'})).toHaveAttribute('href','https://github.com/acme/app/pull/7')
  // The button keeps the focus while it works and after it.
  await ship.getByRole('button',{name:'Pause improving'}).press('Enter')
  await expect(ship.getByRole('button',{name:'Continue improving'})).toBeFocused()
  expect(existsSync(join(home,'paused'))).toBe(true)
  await ship.getByRole('button',{name:'Continue improving'}).click()
  await expect(ship.getByRole('button',{name:'Pause improving'})).toBeVisible()
  expect(existsSync(join(home,'paused'))).toBe(false)

  // With large text the time moves below its title, before both break into pieces.
  await page.setViewportSize({width:320,height:667})
  await page.evaluate(()=>{document.documentElement.style.fontSize='200%'})
  expect((await ship.locator('h3 span').first().boundingBox())!.height).toBeLessThan(50)

  save({stage:'failing',why:'Linux failed on GitHub',url:'javascript:alert(1)'})
  await soon(page,expect=>expect(ship).toContainText('A check failed on GitHub.'))
  await expect(ship.getByRole('link')).toHaveCount(0)
  save({there:''})
  await soon(page,expect=>expect(ship).toHaveCount(0))
  await close();await server.stop()
})

test('a session in the cloud is at work like an agent on a computer',async({browser,native})=>{
  createFleet(native.root)
  const home=join(native.root,'.spool','improve','main'),at=Math.floor(Date.now()/1000)-60
  mkdirSync(home,{recursive:true})
  // Its maker said that the first one works. The second start was only accepted, which is no work yet.
  const session=(id:string)=>({worker:'claude',units:1,at,looked:at,id,waits:false,over:false})
  const offer={area:'mean',angle:'defect',source:'',at,title:'mean: Find one real defect',heard:0,pulls:{},withdrawn:false,judged:0}
  writeFileSync(join(home,'progress.json'),JSON.stringify({serial:3,granted:4,areas:{},log:[],tracker:{issues:{},offers:{before:[],resting:{},jobs:{
    41:{...offer,job:'improve-main-mean-1',session:{...session('session_1'),worked:true}},
    42:{...offer,job:'improve-main-mean-2',session:session('session_2')}}}}}))
  const server=await serve(native.root)
  const {page,close}=await phone(browser)
  await paired(page,server.address,native)
  await expect(page.getByRole('heading',{name:'1 agent working'})).toBeVisible()
  await expect(page.getByLabel('Working now')).toContainText('ClaudeWriting improve-main-mean-1')
  await expect(page.getByLabel('Working now')).not.toContainText('improve-main-mean-2')
  await close();await server.stop()
})

test('every page fits a small and a large phone in light and dark, whatever it has to show',async({browser,native})=>{
  test.setTimeout(120_000)
  const name='Atlas, the importer and everything else that belongs to it',root=join(native.root,name),job='rework-the-importer-so-that-one-broken-row-never-stops-all-of-the-others',held='read-the-last-line-of-a-table-that-ends-without-a-newline'
  mkdirSync(root)
  createFleet(native.root)
  const full=nativeBridge(root)
  everyPlan(root,full.cli)
  full.cli('queue','add','mission.json','--id','importerimporterimporterimporterimporterimporterimporterimporter')
  full.cli('queue','add','mission.json','--id',held)
  hold(root,held)
  full.cli('queue','work','--live')
  full.cli('queue','add','mission.json','--id',job)
  improving(root,'Say which file is missing when an import with a very long name cannot be read again','Read a long line once')
  writeFileSync(join(root,'answer.md'),'# Next\n\nRun `'+job+'` first. It is **ready**, see [the plan](https://documentation.example.test/plan).\n\n- One\n- [ ] Two\n\n| Plan | Left | Resets | Used by |\n|---|--:|---|---|\n| Claude | 28% | tomorrow | '+job+' |\n\n```\nspool queue add mission.json --id '+job+'\n```')
  const some=await serve(root,'--start','--leader','local'),none=await serve(native.root,'--leader','local')
  try{
    // Only an iPhone has the font that follows its text size, so here the rule can only be read.
    expect(await (await fetch(some.address+'/app.css')).text()).toContain('font:-apple-system-body')
    for(const scheme of ['light','dark'] as const){
      const {page}=await phone(browser,scheme)
      await page.goto(some.address)
      await page.getByLabel('Code').fill('WWWW-WWWW')
      await fits(page,'pair',scheme)
      await paired(page,none.address,native)
      for(const [title,text] of [['Inbox','Nothing needs you.'],['Home','Add a job'],['Jobs','No jobs are listed for this factory'],['Usage','No reading yet'],['Leader','Ask what to run']]){
        await tab(page,title)
        await expect(page.locator('main')).toContainText(text)
        await fits(page,title.toLowerCase()+'-empty',scheme)
      }

      await page.evaluate(()=>localStorage.clear())
      await paired(page,some.address,full)
      await tab(page,'Inbox')
      // Nobody works on the queue, which stops everything. The question with the long name comes after it.
      await expect(asks(page)).toHaveText('Start the agents?')
      await page.getByRole('main',{name:'Inbox'}).getByRole('button',{name:/Put back a file/}).click()
      await expect(asks(page)).toHaveText(/^Put back a file that “.+” needs\.$/)
      await fits(page,'inbox',scheme)
      await tab(page,'Home')
      await expect(page.locator('main')).toContainText('2 waiting')
      await fits(page,'now',scheme)
      await page.getByRole('button',{name:'Start work'}).click()
      await fits(page,'start',scheme)
      await page.getByRole('button',{name:'Close'}).click()
      await tab(page,'Jobs')
      await expect(page.locator('main')).toContainText('Verified')
      await fits(page,'jobs',scheme)
      await page.getByRole('button',{name:job}).click()
      await page.getByLabel('Note to this job’s agents').fill('Keep the header row.\nIt is read by another program.')
      await fits(page,'job',scheme)
      await page.getByRole('button',{name:'Close'}).click()
      await page.getByRole('button',{name:held}).click()
      await expect(page.getByRole('dialog')).toContainText('Look there for the reason')
      await fits(page,'held',scheme)
      await page.getByRole('button',{name:'Close'}).click()
      await tab(page,'Usage')
      await expect(page.locator('main')).toContainText('Your computers')
      await expect(page.locator('main')).toContainText('Devin, Air')
      await fits(page,'usage',scheme)
      await tab(page,'Leader')
      await page.getByLabel('Message the leader').fill('What should run next, and what is in its way?')
      await page.getByRole('button',{name:'Send',exact:true}).click()
      await soon(page,expect=>expect(page.locator('.prose')).toHaveCount(scheme==='light'?1:2))
      await fits(page,'leader',scheme)

      // The computer is gone. What it said last stays, on every page.
      await page.route('**/api/**',route=>route.abort())
      await soon(page,expect=>expect(page.locator('header')).toContainText('What you see is'))
      await fits(page,'leader-offline',scheme)
      for(const [title,text] of [['Inbox','Put back a file'],['Home','Improving'],['Jobs','Verified'],['Usage','Your computers']]){
        await tab(page,title)
        await expect(page.locator('main')).toContainText(text)
        await fits(page,title.toLowerCase()+'-offline',scheme)
      }
      await page.context().close()
    }

    const {page,close}=await phone(browser)
    await paired(page,some.address,full)
    writeFileSync(join(root,'hold'),'')
    await tab(page,'Home')
    await page.getByRole('button',{name:'Start work'}).click()
    await page.getByRole('button',{name:'Until the queue is empty'}).click()
    await soon(page,async expect=>{
      await expect(page.getByLabel('Working now')).toContainText(job)
      await expect(page.locator('.toasts')).toBeEmpty()
    })
    for(const scheme of ['light','dark'] as const){
      await page.emulateMedia({colorScheme:scheme})
      await fits(page,'working',scheme)
      await page.getByRole('button',{name:'Steer '+job}).click()
      await expect(page.getByRole('dialog')).toContainText('1 file in scope')
      await fits(page,'steer',scheme)
      await page.keyboard.press('Escape')
    }
    rmSync(join(root,'hold'))
    await soon(page,expect=>expect(page.getByRole('heading',{name:'No work observed'})).toBeVisible())
    await close()
  }finally{await some.stop();await none.stop();await full.close()}
})

/** What a browser with a push service has. It is asked for by a tap, and tells no other page. */
const browserPush=()=>{
  const told=()=>(window as unknown as {asked:string[]}).asked
  Object.assign(window,{asked:[],PushManager:class{},Notification:{permission:'default'}})
  const at=()=>{const endpoint=localStorage.getItem('test.at');return endpoint&&{endpoint,async unsubscribe(){told().push('unsubscribed');localStorage.removeItem('test.at')}}}
  const pushManager={getSubscription:async()=>at(),async subscribe({applicationServerKey}:{applicationServerKey:string}){
    told().push(applicationServerKey)
    if(localStorage.getItem('test.no')){Object.assign(window.Notification,{permission:'denied'});throw Object.assign(Error('no'),{name:'NotAllowedError'})}
    localStorage.setItem('test.at','https://web.push.apple.com/one')
    return at()}}
  Object.defineProperty(navigator,'serviceWorker',{value:{register:async(file:string)=>{told().push(file);return {pushManager,getNotifications:async()=>[]}}}})
}
test('a phone is told while its page is closed, once the person wants that, and no longer after',async({browser,native})=>{
  createFleet(native.root)
  const stub=join(native.root,'push.py'),pushed=join(native.root,'pushed')
  writeFileSync(stub,`import json, sys
asked = json.load(sys.stdin)
with open("pushed", "a") as log:
    print(*asked["to"].values(), file=log)
print(json.dumps(dict(key="KEY", to={name: "sent" for name in asked["to"]})))
`)
  native.cli('ask','Which color?','--from','claude')
  const server=await serve(native.root,'--push-adapter',stub)
  const at=()=>JSON.parse(readFileSync(join(native.root,'.spool','remote.json'),'utf8')).devices.map((d:{push?:string})=>d.push)
  try{
    const {page,close}=await phone(browser,'light',true)
    await page.addInitScript(browserPush)
    await paired(page,server.address,native)
    await tab(page,'Inbox')
    const open=()=>page.getByRole('button',{name:'Tell me when something waits'}).click(),box=(name:string)=>page.getByRole('dialog').getByRole('checkbox',{name})
    await open()
    await expect(box('Tell me on this phone')).not.toBeChecked()
    await expect(box('Quiet hours')).toHaveCount(0)
    // Nothing asked the browser or left the computer before this tap.
    expect(await page.evaluate(()=>(window as unknown as {asked:string[]}).asked)).toEqual(['/worker.js'])
    expect(at()).toEqual([undefined])
    await box('Tell me on this phone').click()
    await expect(box('Tell me on this phone')).toBeChecked()
    expect(at()).toEqual(['https://web.push.apple.com/one'])
    expect(readFileSync(pushed,'utf8').trim().split('\n').at(-1)).toBe('https://web.push.apple.com/one')
    await box('Only what a job waits for').click()
    await expect(box('Only what a job waits for')).toBeChecked()
    await box('Quiet hours').click()
    await page.getByLabel('to',{exact:true}).fill('08:30')
    await page.clock.fastForward(1000)
    await expect.poll(()=>native.cli('inbox','tell')).toMatchObject({about:'stops',quiet:'22:00-08:30'})
    for(const scheme of ['light','dark'] as const){
      await page.emulateMedia({colorScheme:scheme})
      await fits(page,'tell',scheme)
    }
    await shut(page)
    await expect(page.getByRole('button',{name:'You are told on this phone'})).toBeVisible()

    // A browser can give the phone another address. What wakes up has the key of this phone.
    await page.evaluate(()=>localStorage.setItem('test.at','https://web.push.apple.com/two'))
    await page.reload()
    await expect.poll(at).toEqual(['https://web.push.apple.com/two'])
    expect(await page.evaluate(async()=>(await (await caches.open('spool')).match('/device'))!.text())).toBe(await page.evaluate(()=>localStorage.getItem('spool.device')))
    await tab(page,'Inbox')
    await page.getByRole('button',{name:'You are told on this phone'}).click()
    await box('Tell me on this phone').click()
    await expect(box('Tell me on this phone')).not.toBeChecked()
    expect(at()).toEqual([undefined])
    expect(await page.evaluate(async()=>[(window as unknown as {asked:string[]}).asked.at(-1),await (await caches.open('spool')).match('/device')])).toEqual(['unsubscribed',undefined])

    // Who says no to the browser is told how to change that.
    await page.evaluate(()=>localStorage.setItem('test.no','1'))
    await box('Tell me on this phone').click()
    await expect(page.getByRole('dialog')).toContainText('Allow notifications for Spool in its settings.')
    expect(at()).toEqual([undefined])
    await close()

    // In Safari itself an iPhone has none of it.
    const other=await phone(browser)
    await other.page.addInitScript(()=>{delete (window as {PushManager?:unknown}).PushManager;Object.defineProperty(navigator,'standalone',{value:false})})
    await paired(other.page,server.address,native)
    await tab(other.page,'Inbox')
    await other.page.getByRole('button',{name:'Tell me when something waits'}).click()
    await expect(other.page.getByRole('dialog')).toContainText('Add to Home Screen')
    await fits(other.page,'tell-safari','light')
    await other.close()
  }finally{await server.stop()}
})

test('what wakes on the phone shows what waits, and something even without a line',async()=>{
  const shown:Record<string,unknown>[]=[],asked:unknown[]=[],did:unknown[]=[],self:Record<string,(e:unknown)=>void>={}
  let line=true,answers=true
  const notice={title:'2 things need you',body:'2 questions.',count:2,ids:'a,b',answer:{id:'yourself',label:'You decide, all 2'}}
  const fetch=async(path:string,{method,headers,body}:RequestInit)=>{
    if(!line)throw Error('No line')
    asked.push([method,path,(headers as Record<string,string>).authorization,body])
    return path==='/api/notice'?Response.json(notice):Response.json({},{status:answers?200:409})
  }
  const worker=readFileSync(join('..','src','remote','page','worker.js'),'utf8')
  runInNewContext(worker,{self,fetch,AbortSignal,navigator:{setAppBadge:async(n?:number)=>{did.push(n);throw Error('Not allowed')}},
    caches:{open:async()=>({match:async()=>new Response('KEY')})},
    registration:{showNotification:async(title:string,options:object)=>{shown.push({title,...options})}},
    clients:{matchAll:async()=>[],openWindow:async(url:string)=>{did.push(url)}}})
  const wake=async(name:string,event={})=>{let done:unknown;self[name]({waitUntil:(p:unknown)=>{done=p},...event});await done}
  const tap=(action:string)=>wake('onnotificationclick',{action,notification:{data:'a,b',close:()=>did.push('closed')}})
  await wake('onpush')
  expect(shown).toMatchObject([{title:'2 things need you',body:'2 questions.',tag:'inbox',data:'a,b',actions:[{action:'yourself',title:'You decide, all 2'}]}])
  expect(asked).toEqual([['GET','/api/notice','Bearer KEY',undefined]])
  await tap('yourself')
  expect(asked[1]).toEqual(['POST','/api/inbox','Bearer KEY','{"id":"a,b","answer":"yourself"}'])
  expect(did).toEqual([2,'closed'])
  // The page says what went wrong, and a tap on the text opens it too.
  answers=false
  await tap('yourself');await tap('')
  expect(did.slice(2)).toEqual(['closed','/','closed','/'])
  line=false
  await wake('onpush')
  expect(shown[1]).toMatchObject({title:'Something needs you',body:'Open Spool to see it.',actions:[]})
})

test('the desktop turns phone access on, connects it, pairs a phone and turns it off',async({page,browser,native})=>{
  test.skip(process.platform==='win32','The stand-in for Tailscale is a shell script')
  createFleet(native.root)
  // Never the real Tailscale: this one keeps its config in a file.
  const tools=join(native.root,'..','tools')
  mkdirSync(tools)
  const {address,desk}=await desktop(page,native.root,{PATH:tools+':'+process.env.PATH})
  const web=JSON.stringify({Web:{'studio.tail1.ts.net:443':{Handlers:{'/':{Proxy:address}}}}})
  writeFileSync(join(tools,'tailscale'),`#!/bin/sh
cd "$(dirname "$0")"
case "$*" in
  "status --json") echo '{"Self":{"DNSName":"studio.tail1.ts.net."}}';;
  "serve status --json") cat serve.json 2>/dev/null || echo '{}';;
  *) echo "$*" >> asked
     if [ ! -e approved ]; then touch approved; echo '    https://login.tailscale.com/f/serve?node=n1'; exec sleep 30; fi
     echo '${web}' > serve.json;;
esac
`,{mode:0o700})
  try{
    await desk.trust(true)
    await desk.load(page)
    await page.getByRole('button',{name:'Phone',exact:true}).click()
    const sheet=page.getByRole('dialog',{name:'Phone access'})
    await expect(sheet).toContainText('It is never public')
    await expect(sheet.getByRole('checkbox',{name:/Start work/})).toBeChecked()
    await expect(sheet.getByRole('checkbox',{name:/Message the leader/})).toBeChecked()
    await shot(page,'desk-phone-off')
    await sheet.getByRole('button',{name:'Turn on'}).click()
    await expect(sheet.getByRole('heading',{name:'Connect to your private network'})).toBeVisible({timeout:15_000})
    // Nothing touches the operator's network until they ask for it.
    expect(existsSync(join(tools,'asked'))).toBe(false)
    await shot(page,'desk-phone-connect')
    await sheet.getByRole('button',{name:'Connect',exact:true}).click()
    await expect(sheet).toContainText('https://login.tailscale.com/f/serve?node=n1')
    await shot(page,'desk-phone-approve')
    await sheet.getByRole('button',{name:'Connect again'}).click()
    await expect(sheet.getByRole('heading',{name:'Scan with your phone’s camera'})).toBeVisible()
    await expect(sheet.getByRole('img',{name:/QR code/})).toBeVisible()
    await shot(page,'desk-phone-scan')
    const typed=await sheet.getByLabel('Pairing code').textContent()

    const mobile=await phone(browser)
    await mobile.page.goto(address)
    await mobile.page.getByLabel('Code').fill(typed!)
    await mobile.page.getByLabel('Name for this phone').fill('My phone')
    await mobile.page.getByRole('button',{name:'Pair this phone'}).click()
    await expect(mobile.page.getByRole('heading',{name:'No work observed'})).toBeVisible()
    await soon(page,expect=>expect(sheet.getByRole('heading',{name:'My phone is paired'})).toBeVisible())
    await shot(page,'desk-phone-paired')

    // A permission changed here holds on the phone at once, with no new code.
    await expect(mobile.page.getByRole('button',{name:'Leader',exact:true})).toBeVisible()
    await sheet.getByRole('checkbox',{name:/Message the leader/}).click()
    await expect(sheet.getByRole('checkbox',{name:/Message the leader/})).not.toBeChecked()
    await soon(mobile.page,expect=>expect(mobile.page.getByRole('button',{name:'Leader',exact:true})).toHaveCount(0))
    await sheet.getByRole('button',{name:'Remove My phone'}).click()
    await expect(sheet.getByRole('region',{name:'Paired phones'})).toHaveCount(0)
    await soon(mobile.page,expect=>expect(mobile.page.getByRole('heading',{name:'Pair with Spool'})).toBeVisible())

    await sheet.getByRole('button',{name:'Turn off'}).click()
    await expect(sheet.getByRole('button',{name:'Turn on'})).toBeVisible()
    await expect.poll(()=>fetch(address).then(()=>'up',()=>'down')).toBe('down')
    await mobile.page.context().close()
  }finally{await desk.close()}
})

test('a chat app is connected, linked with one code and disconnected',async({page,native})=>{
  test.skip(process.platform==='win32','The stand-in for the chat adapter is a shell script')
  createFleet(native.root)
  native.cli('queue','add','mission.json','--id','first-job')
  // Runs in place of the adapter's Python, so nothing here can reach a service.
  const home=join(native.root,'..','home'),bin=join(home,'.local','bin')
  mkdirSync(bin,{recursive:true})
  writeFileSync(join(home,'chat.py'),`
import json, os, sys, threading, time
from pathlib import Path
sys.stdin.read(int(sys.stdin.readline()))
setup, home = json.loads(sys.stdin.readline()), Path(${JSON.stringify(home)})
def say(**row): print(json.dumps(row), flush=True)
if setup["secret"] != "123456789:right": say(event="trouble", state="bad_secret"); sys.exit()
say(event="ready", name="atlas_bot", link="https://t.me/atlas_bot", chat=None)
if setup["check"]: sys.exit()
def replies():
    for line in sys.stdin:
        with (home / "out").open("a") as log: log.write(line)
    os._exit(0)
threading.Thread(target=replies, daemon=True).start()
seen = int(setup["cursor"] or 0)
while True:
    rows = (home / "in").read_text().splitlines() if (home / "in").exists() else []
    for n, text in enumerate(rows[seen:], seen + 1):
        if text == "break": say(event="trouble", state="bad_secret"); os._exit(0)
        say(event="message", cursor=str(n), id=str(n), sender="7", chat="70", at=int(time.time()), text=text)
    seen = max(seen, len(rows)); time.sleep(0.05)
`)
  const real=execFileSync('python3',['-c','import sys;print(sys.executable)'],{encoding:'utf8'}).trim()
  writeFileSync(join(bin,'python3'),`#!/bin/sh
case "$*" in *"'chat', 'exec'"*) exec "${real}" -u "${join(home,'chat.py')}";; esac
exec "${real}" "$@"
`,{mode:0o700})
  const say=(text:string)=>appendFileSync(join(home,'in'),text+'\n')
  const heard=()=>existsSync(join(home,'out'))?readFileSync(join(home,'out'),'utf8'):''
  const {desk}=await desktop(page,native.root,{HOME:home})
  try{
    await desk.trust(true)
    await desk.load(page)
    await page.getByRole('button',{name:'Phone',exact:true}).click()
    const sheet=page.getByRole('dialog',{name:'Phone access'})
    await sheet.getByRole('button',{name:'Chat apps'}).click()
    await expect(sheet.getByRole('button',{name:/Telegram/})).toBeVisible()
    await shot(page,'desk-chat-list')
    await sheet.getByRole('button',{name:'Turn on'}).click()
    await expect(sheet.getByRole('button',{name:'Turn off'})).toBeVisible({timeout:15_000})
    await sheet.getByRole('button',{name:/Telegram/}).click()
    await sheet.getByLabel('Bot token').fill('123456789:wrong')
    await sheet.getByRole('button',{name:'Connect Telegram'}).click()
    await expect(sheet.getByRole('alert')).toContainText('was not accepted')
    await sheet.getByLabel('Bot token').fill('123456789:right')
    await shot(page,'desk-chat-setup')
    await sheet.getByRole('button',{name:'Connect Telegram'}).click()
    await expect(sheet.getByRole('heading',{name:'Scan, then press Start'})).toBeVisible()
    await shot(page,'desk-chat-link')
    const typed=await sheet.getByLabel('Linking code').textContent()
    say('/start '+typed!.replace('-',''))
    await soon(page,expect=>expect(sheet.getByRole('heading',{name:'Your chat is linked'})).toBeVisible())
    await shot(page,'desk-chat-linked')
    say('status')
    await expect.poll(heard,{timeout:10_000}).toContain('1 waiting')
    await sheet.getByRole('button',{name:'All chat apps'}).click()
    const telegram=sheet.getByRole('button',{name:/Telegram/})
    await expect(telegram).toContainText('Linked. The service last reported ready.')
    await expect(telegram).not.toContainText('is listening')
    await telegram.click()
    // The token never comes back to the window or into the shared record.
    expect(await page.content()).not.toContain('123456789:right')
    expect(readFileSync(join(native.root,'.spool','remote.json'),'utf8')).not.toContain('123456789:right')

    // A linked chat that broke says so, and what helps.
    say('break')
    await soon(page,expect=>expect(sheet.getByRole('status')).toHaveText('Telegram does not work nowThe token or password was not accepted. Disconnect it, then connect it again.'))
    await sheet.getByRole('button',{name:'Disconnect Telegram'}).click()
    await expect(sheet.getByRole('button',{name:/Telegram/})).toContainText('The easiest to set up')
    expect(existsSync(join(native.root,'.spool','chat','telegram.json'))).toBe(false)
  }finally{await desk.close()}
})

test('Duet phone inbox distinguishes its last weekly reading from an unknown one without offering a local-only answer',async({browser,native})=>{
  createFleet(native.root)
  const server=await serve(native.root),{page,close}=await phone(browser)
  const generic='Open the Claude Usage dialog in Chrome and check Accessibility access'
  const entry:Entry={id:'page-duet-0',kind:'page',account:'claude-duet',provider:'claude',ask:'Read what Claude Duet has left.',
    why:'Spool could not read Claude’s usage page.',failed:generic,waiting:0,
    answers:[{id:'read',label:'Read it now',away:false},{id:'open',label:'See what it needs',open:'offers',away:false},{id:'go',label:'Do without it',away:true}]}
  let hadReading=false,shown=entry
  const writes:unknown[]=[]
  try{
    await page.route('**/api/state',async route=>{
      const response=await route.fetch(),all=await response.json()
      await route.fulfill({response,json:{...all,allowances:{...all.allowances,'duet-week':{...all.allowances['claude-week'],observed_at:hadReading?all.as_of-25*60*60:null}},inbox:{entries:[shown],done:[],always:kinds}}})
    })
    await page.route('**/api/inbox',route=>{writes.push(route.request().postDataJSON());return route.fulfill({json:{version:1,answered:[]}})})
    await paired(page,server.address,native)
    await tab(page,'Inbox')
    const inbox=page.getByRole('main',{name:'Inbox'})
    await expect(inbox.getByText('No recorded Duet weekly reading is available in this ledger.')).toBeVisible()
    await expect(inbox.getByRole('alert')).toHaveText('That did not work: Could not confirm a Claude Duet usage reading. Check access and the Claude Usage page in Chrome.')
    await expect(inbox.getByRole('button',{name:'Read it now',exact:true})).toHaveCount(0)
    await expect(inbox.getByRole('button',{name:'See what it needs',exact:true})).toHaveCount(0)
    await expect(inbox.getByText('Only at your computer: “Read it now” or “See what it needs”.')).toBeVisible()
    await expect(inbox.getByRole('button',{name:'Do without it',exact:true})).toBeVisible()
    hadReading=true
    await soon(page,expect=>expect(inbox.getByText(/Last recorded Duet weekly reading: .+ ago\. This is not a new reading\./)).toBeVisible())
    await expect(inbox.getByText('No recorded Duet weekly reading is available in this ledger.')).toHaveCount(0)
    shown={...entry,failed:'Other synthetic failure'}
    await soon(page,expect=>expect(inbox.getByRole('alert')).toHaveText('That did not work: Other synthetic failure'))
    shown={...entry,kind:'question',account:'other',ask:'Another question?'}
    await soon(page,expect=>expect(inbox.getByRole('alert')).toHaveText('That did not work: '+generic))
    await expect(inbox.getByText(/Last recorded Duet weekly reading:/)).toHaveCount(0)
    expect(writes).toEqual([])
  }finally{await close();await server.stop()}
})

test('the leader shows pending inbox decisions apart from the conversation and only opens the inbox',async({browser,native})=>{
  createFleet(native.root)
  const server=await serve(native.root,'--leader','local'),{page,close}=await phone(browser)
  try{
    const list=await waits(page,[]),entry=several.find(e=>e.id==='question-1')!,local=several[0]
    await paired(page,server.address,native)
    await tab(page,'Leader')
    const card=page.getByRole('region',{name:'Inbox decisions'}),draft=page.getByLabel('Message the leader')
    const posts:string[]=[]
    page.on('request',r=>{if(r.method()==='POST')posts.push(new URL(r.url()).pathname)})
    await expect(card).toHaveCount(0)
    await draft.fill('A question for the leader, not an inbox answer.')
    await draft.focus()
    // The notification is new here, not just the initial state. Test its actual
    // full words while large text and the composer are on-screen.
    await page.setViewportSize({width:320,height:667})
    await page.evaluate(()=>{
      document.documentElement.style.fontSize='200%'
      document.querySelectorAll('textarea').forEach(box=>{box.style.height='';box.dispatchEvent(new Event('input'))})
    })
    const said=await listen(page)
    list.entries=[entry,local]
    await soon(page,expect=>expect(card).toBeVisible())
    const announcement=page.locator('body>.toasts')
    await expect(announcement).toHaveAttribute('role','log')
    await expect(announcement).toHaveText('Needs you: export-csv, Sign in to Codex on this computer.')
    await expect(announcement.locator('p')).toBeVisible()
    expect(await said()).toEqual(['Needs you: export-csv, Sign in to Codex on this computer.'])
    const [notice,decision]=await Promise.all([announcement.boundingBox(),card.boundingBox()])
    expect(notice!.y+notice!.height).toBeLessThanOrEqual(decision!.y)
    expect(await flaws(page),'new decision announcement at 320 with large text').toEqual([])
    await expect(card).toContainText('Claude')
    await expect(card).toContainText('Inbox · 2 items waiting')
    await expect(card).toContainText('Should the export keep the old column names?')
    await expect(card).toContainText('Its job waits for your answer.')
    await expect(card.getByRole('button')).toHaveCount(1)
    await expect(page.getByRole('main',{name:'Leader'}).getByRole('region',{name:'Inbox decisions'})).toBeVisible()
    await expect(page.locator('.dock .leader-inbox')).toHaveCount(0)
    await expect(page.locator('.chat')).not.toContainText(entry.ask)
    await expect(draft).toBeFocused()
    await expect(draft).toHaveValue('A question for the leader, not an inbox answer.')
    for(const scheme of ['light','dark'] as const){
      await page.emulateMedia({colorScheme:scheme})
      await fits(page,'leader-inbox',scheme)
    }
    await card.getByRole('button',{name:'Open inbox'}).click()
    const inbox=page.getByRole('main',{name:'Inbox'})
    await expect(inbox.getByRole('heading',{level:1})).toHaveText('Should the export keep the old column names?')
    await expect(inbox.getByRole('button',{name:'Keep both',exact:true})).toBeVisible()
    await expect(inbox.getByRole('button',{name:'Say something else',exact:true})).toBeVisible()
    await tab(page,'Leader')
    await expect(draft).toHaveValue('A question for the leader, not an inbox answer.')
    list.entries=[local]
    await soon(page,expect=>expect(card).toContainText('Inbox · 1 item waiting'))
    await expect(card).toContainText('Spool')
    await expect(card).toContainText('Sign in to Codex on this computer.')
    await expect(card.getByRole('button',{name:'Sign in',exact:true})).toHaveCount(0)
    const offline=(route:Route)=>route.abort()
    await page.route('**/api/state',offline)
    await soon(page,expect=>expect(page.locator('header')).toContainText('What you see is'))
    await expect(card).toContainText('Last reading. Inbox · 1 item waiting')
    await page.unroute('**/api/state',offline)
    list.entries=[]
    await soon(page,expect=>expect(card).toHaveCount(0))
    await expect(draft).toHaveValue('A question for the leader, not an inbox answer.')
    expect(posts).toEqual([])
  }finally{await close();await server.stop()}
})

// Run the actual phone page against synthetic, intercepted state and local assets
// alone. No native factory, pairing operation, push service or provider is needed.
test('Home hour chart is bounded by the last reading, and names old work honestly',async({browser})=>{
  const {defaultBrowserType:_,...iphone}=devices['iPhone 15']
  const context=await browser.newContext({...iphone,serviceWorkers:'block',reducedMotion:'no-preference'})
  const page=await context.newPage(),origin='https://phone.example.test',at=1_800_000_000
  const unexpected:string[]=[],errors:string[]=[],posts:string[]=[]
  page.on('pageerror',e=>errors.push(String(e)))
  await page.addInitScript(()=>localStorage.setItem('spool.device','synthetic-test-only'))
  await page.clock.install({time:new Date(at*1000)})
  const asset=(name:string)=>join('..','src','remote','page',name)
  const files:Record<string,string>={
    '/':asset('index.html'),'/app.js':asset('app.js'),'/app.css':asset('app.css'),
    '/markdown.mjs':join('src','markdown.mjs'),'/app.webmanifest':asset('app.webmanifest'),
    '/spool.svg':join('..','brand','spool-mark.svg'),'/icon.png':join('..','brand','spool-app-icon.png'),
    '/brands/claude.svg':join('public','brands','claude.svg'),'/brands/codex.svg':join('public','brands','codex.svg'),
    '/brands/gemini.svg':join('public','brands','gemini.svg'),
  }
  let online=true,asOf=at,finished=false
  const one=(id:string,worker:string,start:number,end:number|null,passed=false)=>({run:id,job:id,marks:passed?[{step:1,kind:'passed',at:end}]:[],
    calls:[{worker,outcome:end===null?'working':'replied',role:'writer',step:1,start,end}]})
  await context.route('**/*',async route=>{
    const req=route.request(),url=new URL(req.url())
    if(req.method()!=='GET')posts.push(req.method()+' '+url.pathname)
    if(url.origin===origin&&req.method()==='GET'){
      if(url.pathname==='/api/state'){
        if(!online)return route.abort()
        expect(req.headers()['authorization']).toBe('Bearer synthetic-test-only')
        const runs=[
          one('first','claude',at-300,finished?asOf:null,finished),
          one('second','claude',at-1800,at-1200,true),
          one('overlap','claude',at-4000,at-3500,true),
          one('old','gemini',at-4000,at-3700,true),
          one('left-edge','gemini',at-4000,at-3600,true),
          one('reversed','gemini',at-900,at-1000,true),
          one('future','codex',at+900,at+1000,true),
        ]
        return route.fulfill({json:{name:'Fixture',as_of:asOf,runs,jobs:[],queue:{counts:{verified:finished?3:2},consumer_active:true},
          inbox:{entries:[]},can:{},workers:{claude:{peer:'local'},gemini:{peer:'local'},codex:{peer:'local'}},computers:{local:{}}}})
      }
      const path=files[url.pathname]
      if(path)return route.fulfill({path,contentType:url.pathname==='/'?'text/html':url.pathname.endsWith('.mjs')?'text/javascript':undefined})
    }
    unexpected.push(req.method()+' '+url.pathname)
    return route.abort()
  })
  try{
    await page.goto(origin)
    await expect(page.getByRole('heading',{name:'1 agent working'})).toBeVisible()
    const chart=page.locator('section').filter({has:page.locator('.lanes')}),labels=()=>chart.locator('.lane [role=img]').evaluateAll(els=>els.map(el=>el.getAttribute('aria-label')))
    expect.soft(await labels()).toEqual(['1 working, 2 passed'])
    expect.soft(await chart.locator('h2').textContent()).toBe('Last hour')
    expect.soft(await chart.locator('.scale span').last().textContent()).toBe('Now')
    const retained=await chart.locator('.lane i.working').getAttribute('style')
    const clipped=chart.locator('.lane i.passed').last()
    expect.soft(await clipped.evaluate(el=>parseFloat((el as HTMLElement).style.left))).toBe(0)
    expect.soft(await clipped.evaluate(el=>parseFloat((el as HTMLElement).style.width))).toBeCloseTo(100/36,4)
    online=false
    await page.clock.fastForward(16000)
    await expect(page.getByRole('heading',{name:'Last observed work'})).toBeVisible()
    expect.soft(await chart.locator('h2').textContent()).toBe('Hour before last reading')
    expect.soft(await labels()).toEqual(['1 last seen working, 2 passed'])
    expect.soft(await chart.locator('.scale span').last().textContent()).toBe('Reading '+await page.evaluate(at=>new Date(at*1000).toLocaleString([],{dateStyle:'short',timeStyle:'short'}),at))
    expect.soft(await chart.locator('.legend').textContent()).toContain('Last seen working')
    expect.soft(await chart.locator('.lane i.working').getAttribute('style')).toBe(retained)
    expect(await chart.locator('.lane i.working').evaluate(el=>getComputedStyle(el).animationName)).toBe('none')
    await page.setViewportSize({width:320,height:693})
    expect(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth)).toBe(true)
    online=true;finished=true;asOf=at+16
    await page.evaluate(()=>dispatchEvent(new Event('online')))
    await expect(page.getByRole('heading',{name:'Listening for work'})).toBeVisible()
    expect.soft(await chart.locator('h2').textContent()).toBe('Last hour')
    expect.soft(await labels()).toEqual(['3 passed'])
    expect.soft(await clipped.evaluate(el=>parseFloat((el as HTMLElement).style.width))).toBeCloseTo(84/36,4)
    await expect(chart.locator('.lane i.working')).toHaveCount(0)
    expect(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth)).toBe(true)
    expect(posts).toEqual([])
    expect(unexpected).toEqual([])
    expect(errors).toEqual([])
  }finally{await context.close()}
})
