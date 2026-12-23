import { devices, expect, type Browser, type Page } from '@playwright/test'
import { execFileSync, spawn, type ChildProcess } from 'node:child_process'
import { once } from 'node:events'
import { createInterface } from 'node:readline'
import { appendFileSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { createServer, type AddressInfo } from 'node:net'
import { soon } from './app'
import { createFleet, dieDuringCall, engine, nativeBridge, neighbour, test } from './native'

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
async function phone(browser:Browser,scheme:'light'|'dark'='light'){
  const {defaultBrowserType:_,...iphone}=devices['iPhone 15']
  const context=await browser.newContext({...iphone,colorScheme:scheme,reducedMotion:'reduce',bypassCSP:!!process.env.SPOOL_TEST_SHOTS})
  const page=await context.newPage()
  await page.clock.install()
  const errors:string[]=[]
  page.on('pageerror',e=>errors.push(String(e)))
  page.on('console',m=>{if(m.type()==='error'&&!/40[139]/.test(m.text()))errors.push(m.text())})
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

/** What this screen cuts off, what is too small to read or tap, and what hardly differs from its background. */
const flaws=(page:Page)=>page.evaluate(()=>{
  const found:string[]=[],top=document.querySelector('dialog[open]')??document.body
  const note=(what:string,e:Element)=>found.push(what+': '+e.tagName.toLowerCase()+' '+(e.getAttribute('aria-label')??e.textContent!).slice(0,60))
  const parts=(color:string)=>color.match(/[\d.]+/g)!.map(Number)
  const light=(color:string)=>{const [r,g,b]=parts(color).map(v=>(v/=255)<=.03928?v/12.92:((v+.055)/1.055)**2.4);return .2126*r+.7152*g+.0722*b}
  const behind=(e:Element):string=>{const color=getComputedStyle(e).backgroundColor;return parts(color)[3]===0&&e.parentElement?behind(e.parentElement):color}
  if(document.documentElement.scrollWidth>innerWidth)found.push('the page scrolls sideways')
  for(const e of top.querySelectorAll('*')){
    const style=getComputedStyle(e),box=e.getBoundingClientRect()
    if(!box.width||!box.height||e.closest('svg'))continue
    if(style.overflowX==='hidden'&&style.textOverflow!=='ellipsis'&&e.scrollWidth>e.clientWidth)note('cut off',e)
    if(!e.closest('pre,.scroll')&&(box.left<0||box.right>innerWidth+.5))note('outside',e)
    if(e.matches('button,a,input,textarea')&&(box.height<44||box.width<44&&!e.closest('.prose')))note('hard to tap',e)
    if(![...e.childNodes].some(n=>n.nodeType===3&&n.textContent!.trim())||e.matches(':disabled'))continue
    if(parseFloat(style.fontSize)<15)note('small',e)
    const [a,b]=[light(style.color),light(behind(e))]
    if((Math.max(a,b)+.05)/(Math.min(a,b)+.05)<4.5)note('pale',e)
  }
  return found
})
async function fits(page:Page,name:string,scheme:string){
  for(const width of [320,375,430]){
    await page.setViewportSize({width,height:width===430?932:667})
    expect(await flaws(page),name+' at '+width+' in '+scheme).toEqual([])
    // A picture shows the whole page, with the tabs below it.
    const all=await page.evaluate(()=>document.querySelector('dialog')?innerHeight:document.documentElement.scrollHeight)
    await page.setViewportSize({width,height:all})
    await shot(page,`phone-${name}-${width}-${scheme}`)
  }
}

test('a phone pairs from a link, steers a running job and stops the shift',async({browser,native})=>{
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
  await expect(page.getByRole('heading',{name:'Nothing running'})).toBeVisible()
  await expect(page.locator('main')).toContainText('1 waiting')

  await page.getByRole('button',{name:'Start work'}).click()
  await shot(page,'phone-start')
  await page.getByRole('button',{name:'Until the queue is empty'}).click()
  await soon(page,expect=>expect(page.getByRole('heading',{name:'1 agent working'})).toBeVisible())
  await expect(page.getByLabel('Working now')).toContainText('first-job')
  // A disk that holds new jobs back is named where a person looks first.
  const words='The disk of this computer has 1.1 GB left, and cleaning did not help enough.'
  writeFileSync(join(native.root,'.spool','queue','storage.json'),JSON.stringify({local:{status:'full',words}}))
  await soon(page,expect=>expect(page.locator('.notice')).toHaveText(words))
  await shot(page,'phone-working')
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
  await soon(page,expect=>expect(sheet.locator('.notes li')).toHaveCount(1))
  await expect(box).toBeFocused()
  await expect(box).toHaveValue('Keep the <b>newline</b>.')
  await sheet.getByRole('button',{name:'Send note'}).click()
  // Shown as typed. Nothing a person or an agent writes is ever markup.
  await expect(sheet.locator('.notes li').last()).toContainText('Keep the <b>newline</b>.')
  await expect(box).toHaveValue('')
  await shot(page,'phone-note')
  await sheet.getByRole('button',{name:'Close'}).click()

  await page.getByRole('button',{name:'Stop'}).click()
  rmSync(join(native.root,'hold'))
  await soon(page,expect=>expect(page.getByRole('heading',{name:'Nothing running'})).toBeVisible())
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
  await expect(page.getByRole('heading',{name:'Nothing running'})).toBeVisible()
  native.cli('remote','revoke','--all')
  await soon(page,expect=>expect(page.getByRole('heading',{name:'Pair with Spool'})).toBeVisible())
  await expect(page.getByRole('alert')).toContainText('no longer paired')
  await close();await server.stop()
})

test('the first page says that another factory works while this one rests',async({browser,native})=>{
  createFleet(native.root)
  const server=await serve(native.root),{page,close}=await phone(browser)
  await paired(page,server.address,native)
  await expect(page.getByRole('heading',{name:'Nothing running'})).toBeVisible()
  const done=await neighbour(native,'night').work()
  const line=page.getByText('The factory in night is working: 1 job running. Open it in Spool on your computer.')
  await soon(page,expect=>expect(line).toBeVisible())
  await shot(page,'phone-elsewhere')
  await done()
  await soon(page,expect=>expect(line).toHaveCount(0))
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

test('usage lists every plan and computer by maker, and says why a reading is missing',async({browser,native})=>{
  everyPlan(native.root,native.cli)
  const server=await serve(native.root)
  const {page,close}=await phone(browser)
  await paired(page,server.address,native)
  await tab(page,'Usage')
  const row=(name:string|RegExp)=>page.locator('.spools li').filter({hasText:name})
  // The reading of one plan is only good for a second. It stays, with its age.
  await soon(page,expect=>expect(row('Google weekly')).toContainText('7.5% leftRead just now'))
  await expect(page.locator('main h2')).toHaveText(['Anthropic','OpenAI','Google','xAI','Cognition','Z.ai','Local models','Your computers'])
  await expect(page.locator('main h2 img')).toHaveCount(6)
  await expect(row('Claude weekly')).toContainText('28% leftResets in 1d')
  await expect(row('OpenAI Plan of the whole team')).toContainText('No reading yetSpool reads it when agents work')
  await expect(row('GLM weekly')).toContainText('No reading yetIt needs a usage reader')
  await expect(row('Grok')).toContainText('400 of 400 leftSpool’s own limitNothing reads the plan itself yet.')
  await expect(row('Devin, Air')).toContainText('No limit set')
  await expect(row('Main computer')).toContainText('9 agents')
  await expect(row('studio-in-the-back-room')).toContainText('1 agentNot checked yet.')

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
  await tab(page,'Now')
  await soon(page,expect=>expect(page.locator('.hero')).toContainText('1 agent workingNo verified changes yet'))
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
  await expect(page.getByRole('heading',{name:'Nothing running'})).toBeVisible()
  await expect(page.locator('.ship')).toHaveCount(0)

  const {home,save}=improving(native.root,'Say which file is missing','Read a long line once','Name the slowest check','Stop after a full disk')
  const ship=page.locator('.ship')
  await soon(page,expect=>expect(ship).toContainText('Released last1h 31m agoKeep the last line of a file'))
  await expect(ship).toContainText(/Waiting4.*And 1 more/)
  await expect(ship).toContainText('The loop is not running.')
  await expect(ship.getByRole('link',{name:'Pull request 7'})).toHaveAttribute('href','https://github.com/acme/app/pull/7')
  await ship.getByRole('button',{name:'Pause improving'}).click()
  await expect(ship.getByRole('button',{name:'Continue improving'})).toBeVisible()
  expect(existsSync(join(home,'paused'))).toBe(true)
  await ship.getByRole('button',{name:'Continue improving'}).click()
  await expect(ship.getByRole('button',{name:'Pause improving'})).toBeVisible()
  expect(existsSync(join(home,'paused'))).toBe(false)

  save({stage:'failing',why:'Linux failed on GitHub',url:'javascript:alert(1)'})
  await soon(page,expect=>expect(ship).toContainText('A check failed on GitHub.'))
  await expect(ship.getByRole('link')).toHaveCount(0)
  save({there:''})
  await soon(page,expect=>expect(ship).toHaveCount(0))
  await close();await server.stop()
})

test('every page fits a small and a large phone in light and dark, whatever it has to show',async({browser,native})=>{
  test.setTimeout(120_000)
  const name='Atlas, the importer and everything else that belongs to it',root=join(native.root,name),job='rework-the-importer-so-that-one-broken-row-never-stops-all-of-the-others'
  mkdirSync(root)
  createFleet(native.root)
  const full=nativeBridge(root)
  everyPlan(root,full.cli)
  full.cli('queue','add','mission.json','--id','importerimporterimporterimporterimporterimporterimporterimporter')
  full.cli('queue','work','--live')
  full.cli('queue','add','mission.json','--id',job)
  improving(root,'Say which file is missing when an import with a very long name cannot be read again','Read a long line once')
  writeFileSync(join(root,'answer.md'),'# Next\n\nRun `'+job+'` first. It is **ready**, see [the plan](https://documentation.example.test/plan).\n\n- One\n- [ ] Two\n\n| Plan | Left | Resets | Used by |\n|---|--:|---|---|\n| Claude | 28% | tomorrow | '+job+' |\n\n```\nspool queue add mission.json --id '+job+'\n```')
  const some=await serve(root,'--start','--leader','local'),none=await serve(native.root,'--leader','local')
  try{
    for(const scheme of ['light','dark'] as const){
      const {page}=await phone(browser,scheme)
      await page.goto(some.address)
      await fits(page,'pair',scheme)
      await paired(page,none.address,native)
      for(const [title,text] of [['Now','Add a job'],['Jobs','No jobs yet'],['Usage','No reading yet'],['Leader','Ask what to run']]){
        await tab(page,title)
        await expect(page.locator('main')).toContainText(text)
        await fits(page,title.toLowerCase()+'-empty',scheme)
      }

      await page.evaluate(()=>localStorage.clear())
      await paired(page,some.address,full)
      await expect(page.locator('main')).toContainText('1 waiting')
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
      for(const [title,text] of [['Now','Improving'],['Jobs','Verified'],['Usage','Your computers']]){
        await tab(page,title)
        await expect(page.locator('main')).toContainText(text)
        await fits(page,title.toLowerCase()+'-offline',scheme)
      }
      await page.context().close()
    }
  }finally{await some.stop();await none.stop();await full.close()}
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
    await expect(mobile.page.getByRole('heading',{name:'Nothing running'})).toBeVisible()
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
