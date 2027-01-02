import { mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { expect, type Page } from '@playwright/test'
import { visit } from './app'
import { calm, demo, offered } from './demo'
import { createFleet, nativeBridge, test } from './native'
import { limitedUntil } from '../src/model'
import type { Operation, Reading, Snapshot, TopologyReport, Worker } from '../src/types'

const row=(page:Page,name:string)=>page.locator('.rsRow',{has:page.getByRole('button',{name,exact:true})})
/** One agent of an account. What stands below the account sets it apart. */
const agent=(page:Page,name:string)=>page.locator('.rsRow',{has:page.locator('.modelLine',{hasText:new RegExp('^'+name+'(,|$)')})})
const groups=(page:Page)=>page.locator('.rsGroup:not(.rsVault)').evaluateAll(all=>all.map(x=>x.getAttribute('aria-label')))
const shown=(page:Page)=>page.locator('.rsName').allTextContents()
async function shot(page:Page,name:string){
  const root=process.env.SPOOL_TEST_SHOTS
  if(root){mkdirSync(root,{recursive:true});await page.screenshot({path:join(root,name+'.png'),animations:'disabled'})}
}

test('each account shows by provider with its kind, computer, model, allowance and state',async({page,native})=>{
  createFleet(native.root)
  const file=join(native.root,'pool.json'),pool=JSON.parse(readFileSync(file,'utf8'))
  pool.resources.codex.command.push('--model','gpt-5.6')
  pool.resources.retired={...pool.resources.codex,disabled:true}
  writeFileSync(file,JSON.stringify(pool))
  const desk=nativeBridge(native.root,{OPENAI_API_KEY:'not-a-real-key-4711',OPENAI_ORGANIZATION_ID:'org-4711'})
  try{
    await desk.trust(true)
    await desk.load(page)
    await visit(page,'Everything')
    const codex=row(page,'Codex subscription')
    // Where it runs is only said when that is not this computer.
    await expect(codex.locator('.rsWhat')).toHaveText('Codex')
    await expect(page.locator('.lead')).toHaveText('1 agent can work')
    await expect(codex.locator('.modelLine')).toHaveText('GPT-5.6 medium')
    await expect(codex.locator('.modelLine')).toHaveAttribute('title','gpt-5.6\nmedium, the default of Codex')
    await expect(codex.locator('.modelLine [data-brand=openai]')).toBeVisible()
    // With all-in, a shift reads it before it starts the agent.
    await expect(codex.locator('.rsState')).toHaveText('Not checkedChecked before use')
    await codex.getByRole('button',{name:'Check usage'}).click()
    await expect(codex.locator('.rsLeft')).toContainText('57% left')
    await expect(codex.locator('.rsLeft')).toContainText('Resets in 2d')
    await expect(codex.locator('.rsState')).toContainText('Ready')
    await expect.poll(()=>groups(page)).toEqual(['Anthropic','OpenAI','Google','Local models','Your computers'])
    await expect(row(page,'OpenAI key')).toContainText('OPENAI_API_KEY')
    await expect(row(page,'OpenAI key')).toContainText('Not in use')
    await expect(page.getByText('Check now also finds the other tools, SDKs and agents on your computers. It can start the MCP servers you have set up.')).toBeVisible()
    // What the pool file turns off stays folded, and only that file turns it on.
    const retired=agent(page,'GPT-5.6 medium \\(retired\\)')
    await expect(retired).toHaveCount(0)
    await page.getByRole('button',{name:'Show it'}).click()
    await expect(retired.getByRole('switch')).toBeDisabled()
    await page.getByRole('button',{name:'Hide them'}).click()
    expect(await page.content()).not.toContain('4711')
    await shot(page,'resources')
    await row(page,'OpenAI key').locator('.rsName').click()
    await expect(page.getByRole('dialog')).toContainText('Set where Spool was started. Organization set')
    expect(await page.content()).not.toContain('4711')
  }finally{await desk.close()}
})

test('several agents of one kind are told apart by their names',async({page,native})=>{
  createFleet(native.root)
  const file=join(native.root,'pool.json'),pool=JSON.parse(readFileSync(file,'utf8'))
  for(const id of ['sonnet','devin-air','studio-qwen','helper-one'])pool.resources[id]={...pool.resources.local}
  writeFileSync(file,JSON.stringify(pool))
  await native.trust()
  await native.load(page)
  await visit(page,'Everything')
  for(const name of ['Claude Sonnet','Devin Air','Qwen Studio','helper-one'])await expect(row(page,name)).toBeVisible()
})

test('an agent is turned off, asked first and opened in place',async({page,native})=>{
  createFleet(native.root)
  await native.trust(true)
  await native.load(page)
  await visit(page,'Everything')
  const claude=agent(page,'Claude'),toggle=claude.getByRole('switch',{name:'Claude'}),sheet=page.getByRole('dialog')
  await expect(toggle).toBeChecked()
  await toggle.click()
  await expect(toggle).not.toBeChecked()
  await expect(claude.locator('.rsState')).toHaveText('Switched offNo new jobs')
  await expect.poll(()=>native.cli('status').workers.claude.off).toBe(true)
  await page.reload()
  await visit(page,'Everything')
  await expect(claude.locator('.rsState')).toHaveText('Switched offNo new jobs')
  await claude.locator('.rsName').click()
  await expect(sheet).toContainText('It finishes what it is doing and gets no new jobs.')
  await sheet.getByRole('switch',{name:'Claude'}).click()
  await expect(sheet).not.toContainText('gets no new jobs')
  await expect.poll(()=>!!native.cli('status').workers.claude.off).toBe(false)
  await sheet.getByRole('button',{name:'Close'}).click()
  const first=row(page,'Antigravity').getByRole('button',{name:'Ask Antigravity first'})
  await first.click()
  await expect(first).toHaveAttribute('aria-pressed','true')
  await expect(page.getByRole('complementary',{name:'Leader'})).toContainText('Antigravity')
  await page.reload()
  await visit(page,'Everything')
  await expect(first).toHaveAttribute('aria-pressed','true')
})

test('filters, search and the fleet map narrow the same list',async({page,native})=>{
  createFleet(native.root)
  await native.trust(true)
  await native.load(page)
  await visit(page,'Everything')
  await page.getByRole('group',{name:'Kind'}).getByRole('button',{name:/^CLI/}).click()
  await expect.poll(()=>shown(page)).toEqual(['Local model'])
  await page.getByRole('button',{name:'Clear filters'}).click()
  // The first line counts the agents. A computer only takes the state of its own.
  const state=page.getByRole('group',{name:'State'}).getByRole('button')
  await expect(state).toHaveText(['1 ready','4 not checked'])
  await expect(page.locator('.lead')).toHaveText('1 agent can work')
  await state.first().click()
  await expect.poll(()=>shown(page)).toEqual(['Local model'])
  await expect(state.first()).toHaveAttribute('aria-pressed','true')
  await state.first().click()
  await expect(page.getByRole('button',{name:'Clear filters'})).toHaveCount(0)
  await page.getByRole('searchbox',{name:'Filter accounts'}).fill('anthropic subscription')
  await expect.poll(()=>shown(page)).toEqual(['Claude subscription','Claude subscription'])
  await page.getByRole('searchbox',{name:'Filter accounts'}).fill('')
  await page.getByRole('button',{name:'Show the fleet map'}).click()
  const spot=page.getByRole('group',{name:/^Fleet map/}).getByRole('button',{name:/^Codex subscription, through Codex, on This computer/})
  await spot.click()
  await expect(spot).toHaveAttribute('aria-pressed','true')
  await expect.poll(()=>shown(page)).toEqual(['Codex subscription'])
  await shot(page,'resources-map')
  await spot.click()
  await expect(page.getByRole('button',{name:'Clear filters'})).toHaveCount(0)
  // The same map on Home leads here, already filtered.
  await page.getByRole('navigation',{name:'Factory'}).getByRole('button',{name:'Home',exact:true}).click()
  await spot.click()
  await expect.poll(()=>shown(page)).toEqual(['Codex subscription'])
})

test('groups are moved by keyboard or mouse, hidden and kept, as a list or a grid',async({page,native})=>{
  createFleet(native.root)
  await native.trust(true)
  await native.load(page)
  await visit(page,'Everything')
  await expect.poll(()=>groups(page)).toEqual(['Anthropic','OpenAI','Google','Local models','Your computers'])
  await page.getByRole('button',{name:'Move Google, 3 of 5'}).focus()
  await page.keyboard.press('ArrowUp')
  const grip=page.getByRole('button',{name:'Move Google, 2 of 5'})
  await expect(grip).toBeFocused()
  // The page cuts off what stands over its edge, so the ring stays inside.
  await expect(grip).toHaveCSS('outline-style','solid')
  expect(await grip.evaluate(e=>{
    const {outlineWidth,outlineOffset}=getComputedStyle(e)
    return e.getBoundingClientRect().left-parseFloat(outlineWidth)-parseFloat(outlineOffset)-e.closest('main')!.getBoundingClientRect().left
  })).toBeGreaterThanOrEqual(0)
  await page.keyboard.press('ArrowUp')
  await expect.poll(()=>groups(page)).toEqual(['Google','Anthropic','OpenAI','Local models','Your computers'])
  const head=(name:string)=>page.getByRole('region',{name,exact:true}).locator('header')
  await head('Local models').dragTo(head('Google'))
  await expect.poll(()=>groups(page)).toEqual(['Local models','Google','Anthropic','OpenAI','Your computers'])
  await head('OpenAI').hover()
  await page.getByRole('button',{name:'Hide OpenAI'}).click()
  await page.getByRole('button',{name:'Show as a grid'}).click()
  await page.reload()
  await visit(page,'Everything')
  await expect.poll(()=>groups(page)).toEqual(['Local models','Google','Anthropic','Your computers'])
  await expect(page.locator('.rsGrid').first()).toBeVisible()
  await shot(page,'resources-grid')
  await page.getByRole('button',{name:'Show OpenAI'}).click()
  await expect.poll(()=>groups(page)).toEqual(['Local models','Google','Anthropic','OpenAI','Your computers'])
  // Up and down move through the accounts themselves.
  await page.locator('.rsName').first().focus()
  await page.keyboard.press('ArrowDown')
  await expect(page.locator('.rsName').nth(1)).toBeFocused()
})

test('an agent without an adapter of its own shows as the tool it is',async({page,native})=>{
  createFleet(native.root)
  const file=join(native.root,'pool.json'),pool=JSON.parse(readFileSync(file,'utf8'))
  pool.resources.helper={...pool.resources.codex,command:['python3','-I','worker.py','acp','--project','/code','--','opencode','acp']}
  writeFileSync(file,JSON.stringify(pool))
  await native.trust(true)
  await native.load(page)
  await visit(page,'Everything')
  await expect(agent(page,'helper').locator('[data-brand=opencode]')).toBeVisible()
  await page.getByRole('button',{name:'Show the fleet map'}).click()
  const spot=page.getByRole('group',{name:/^Fleet map/}).getByRole('button',{name:/^Codex subscription, through OpenCode, on This computer/})
  await expect(spot.locator('[data-brand=opencode]')).toBeVisible()
})

for(const watched of [false,true])test('a factory whose accounts are '+(watched?'only watched':'missing')+' says what to do first',async({page,native})=>{
  createFleet(native.root)
  const file=join(native.root,'pool.json'),pool=JSON.parse(readFileSync(file,'utf8'))
  for(const worker of Object.values(pool.resources) as {disabled?:boolean}[])worker.disabled=true
  if(!watched){
    pool.windows={};pool.collectors={}
    for(const part of [...Object.values(pool.groups),...Object.values(pool.resources)] as {windows?:string[]}[])delete part.windows
  }
  writeFileSync(file,JSON.stringify(pool))
  await native.trust(false)
  await native.load(page)
  await visit(page,'Everything')
  await expect(page.getByText(watched?'No agent may work yet':'No account is connected yet')).toBeVisible()
  // Nothing stands around the one thing to do.
  await expect(page.getByRole('searchbox',{name:'Filter accounts'})).toHaveCount(0)
  await expect(page.locator('.rsRow')).toHaveCount(0)
  await expect(page.getByText('How they work together')).toHaveCount(0)
  await page.getByRole('button',{name:'Show them'}).click()
  await expect(page.locator('.rsRow',{hasText:'Off'})).toHaveCount(5)
  await page.getByRole('button',{name:watched?'Create a factory':'Connect an account'}).click()
  await expect(page.getByRole('dialog')).toContainText('Open an existing pool')
})

test('an account that is called like its tool says so once',async({page})=>{
  const {uses,...like}=offered.workers!.grok
  await demo(page,{snapshot:{...offered,workers:{...offered.workers,muse:{...like,provider:'muse',account:'Muse Code'}}}})
  await visit(page,'Everything')
  const muse=row(page,'Muse Code')
  await expect(muse.locator('.rsWho')).toHaveText('Muse CodeSubscription')
  await expect(muse.locator('.rsWhat')).toHaveText('')
  // One that has a name of its own still says which tool it is.
  await expect(row(page,'Grok subscription').locator('.rsWhat')).toHaveText('Grok')
})

for(const width of [320,585,700,900,1440])test('Resources shows the whole limit and reset time at '+width,async({page})=>{
  const {snapshot:s}=calm,studio={...s.groups.studio,limit:10_000}
  await page.setViewportSize({width,height:800})
  await demo(page,{snapshot:{...s,groups:{...s.groups,studio}}})
  await visit(page,'Everything')
  const list=page.locator('.rsList')
  const limit=list.getByRole('button',{name:'9,100 of 10,000 left Your limit for Spool',exact:true})
  const reset=list.getByRole('button',{name:'0% left Resets in 3d 0h',exact:true})
  await expect(limit).toBeVisible()
  await expect(reset).toBeVisible()
  await page.evaluate(()=>document.fonts.ready)
  // An ellipsis leaves the accessible name intact but hides the numbers on screen.
  const lines=limit.or(reset).locator('span, small')
  await expect(lines).toHaveCount(4)
  const clipped=await lines.evaluateAll(all=>all.filter(e=>
    !e.clientWidth||e.scrollWidth>e.clientWidth||e.scrollHeight>e.clientHeight).map(e=>e.textContent))
  expect(clipped).toEqual([])
  const heights=await limit.evaluate(button=>Array.from(button.closest('ul')!.children,row=>row.getBoundingClientRect().height))
  expect(Math.max(...heights)-Math.min(...heights)).toBeLessThanOrEqual(1)
  await limit.press('Enter')
  await expect(page.getByRole('heading',{level:1,name:'Usage',exact:true})).toBeVisible()
})

test('the worker switch, account pause and age of a reading are independent',async({page})=>{
  const at=offered.as_of,now=at+120
  const plan={...offered.groups.xai,windows:[]},reading={...offered.windows['grok-week'],observed_at:at,observed_remaining_bps:9500,remaining:9500,used:500}
  const worker=(blocked:string,window:string,off=false):Worker=>({...offered.workers.codex,group:'plan',windows:[window],state:'blocked',observation:null,blocked,off})
  const workers={
    held:worker('held is turned off','fresh',true),
    peer:worker('group plan paused until 14:00 UTC','fresh'),
    old:worker('old is turned off','past',true),
    pending:worker('pending is turned off','checking',true),
    unread:{...worker('missing observation for missing','missing'),group:'other'},
    empty:{...worker('quota exhausted in window spent','spent'),group:'other'},
    finishing:worker('finishing is turned off','fresh',true),
  }
  const job={...offered.queue.jobs[0],writer:'finishing',calling:undefined}
  const snapshot:Snapshot={...offered,workers,disabled_workers:{parked:{...plan,group:'plan',remote:false}},accounts:[],actions:{},eligible_actions:{},
    groups:{plan:{...plan,paused_until:at+900},other:plan},queue:{...offered.queue,jobs:[job],away:[]},
    windows:{fresh:reading,past:{...reading,valid_until:now},checking:{...reading,doubt:true},
      spent:{...reading,observed_remaining_bps:0,remaining:0,used:10000},
      missing:{...reading,observed_at:null,observed_remaining_bps:null,remaining:0,used:null,valid_until:null,reset_at:null,error:'missing observation for missing'}}}
  await demo(page,{snapshot},now)
  await visit(page,'Everything')
  const held=row(page,'held'),peer=row(page,'peer')
  await expect(held.locator('.rsState')).toHaveText('Switched offNo new jobs')
  await expect(held.getByRole('switch')).not.toBeChecked()
  await expect(held.locator('.rsLeft button')).toHaveAttribute('title',/Read 2m ago/)
  await expect(held.locator('.rsLeft')).toContainText('95% left')
  await expect(peer.locator('.rsState')).toHaveText(/^LimitedPaused until /)
  await expect(peer.getByRole('switch')).toBeChecked()
  await expect(row(page,'old').locator('.rsLeft')).toHaveText('Was 95%Read 2m ago')
  await expect(row(page,'pending').locator('.rsLeft')).toHaveText('Was 95%Unconfirmed')
  await expect(row(page,'unread').locator('.rsLeft')).toHaveText('Usage unknownCheck usage')
  await expect(row(page,'empty').locator('.rsState')).toHaveText('Limited')
  await expect(row(page,'empty').locator('.rsLeft')).toContainText('0% left')
  await expect(row(page,'finishing').locator('.rsState')).toContainText('WorkingNo new jobs')
  await page.getByRole('button',{name:'Show it',exact:true}).click()
  await expect(row(page,'parked').locator('.rsState')).toHaveText('OffIn the pool file')
  await expect(row(page,'parked').getByRole('switch')).toBeDisabled()
})

test('a worker waits for every exhausted limit that belongs to it, not the first one',async({page})=>{
  const now=Math.floor(Date.now()/1000), day=now+3600, week=now+3*86400, later=now+4*86400, pause=now+1200
  const reading=(reset_at:number|null,remaining=0,extra:Partial<Reading>={}):Reading=>({kind:'observed',limit:100,used:100-remaining,remaining,
    observed_at:now-20,observed_remaining_bps:remaining*100,reset_at,expires_at:null,expired:false,error:null,valid_until:now+600,...extra})
  const plan={...offered.groups.xai,windows:[],paused_until:null}, held={...plan,paused_until:pause}, heldLater={...plan,paused_until:later}
  const worker=(windows:string[],more:Partial<Worker>={}):Worker=>({...offered.workers.codex,uses:null,account:null,provider:null,group:'plan',windows,units:1,state:'blocked',
    observation:null,blocked:'quota exhausted in window day',...more})
  const workers={
    both:worker(['day','week']),
    shorter:worker(['day','week'],{group:'held',blocked:'group held paused until later'}),
    longer:worker(['day','week'],{group:'heldLater',blocked:'group heldLater paused until later'}),
    quotaAndPause:worker(['day','week'],{group:'held'}),
    pauseOnly:worker(['available'],{group:'held',blocked:'group held paused until later'}),
    unknownPause:worker(['available'],{blocked:'group plan paused until later'}),
    positive:worker(['day','available']),
    scoped:worker(['day']),
    partial:worker(['day','insufficient'],{units:2}),
    missing:worker(['day','missing']),
    uncertain:worker(['day','uncertain']),
    unreadReset:worker(['day','unreadReset']),
    oldEmpty:worker(['day','oldEmpty']),
    doubt:worker(['day','doubt']),
    ended:worker(['day','ended']),
    groupCap:worker(['day','week'],{group:'spent'}),
    expiring:worker(['day','week'],{group:'expiring'}),
    expiryOnly:worker(['day','expiryOnly']),
    futureReading:worker(['day','futureReading']),
    rolling:worker(['day','rolling'],{units:2}),
    credit:worker(['day','credit']),
    groupOnly:worker(['day','week'],{blocked:'quota exhausted in plan'}),
    unrelated:worker(['day','week'],{blocked:'no free slots in plan'}),
  }
  const snapshot:Snapshot={...offered,as_of:now,workers,accounts:[],actions:{},eligible_actions:{},disabled_workers:{},queue:{...offered.queue,jobs:[],away:[]},
    groups:{plan,held,heldLater,spent:{...plan,limit:1,used:1},expiring:{...plan,expires_at:now+2*86400}},windows:{day:reading(day),week:reading(week),
      available:reading(week,90),insufficient:reading(week,1),missing:reading(null,0,{observed_at:null,observed_remaining_bps:null,used:null,error:'missing observation'}),
      uncertain:reading(week,90,{error:'stale observation',valid_until:now-1}),unreadReset:reading(null),
      oldEmpty:reading(week,0,{error:'stale observation',valid_until:now-1}),doubt:reading(week,0,{doubt:true}),
      ended:reading(week,0,{expired:true}),expiryOnly:reading(week,0,{kind:'expires',expires_at:week}),
      futureReading:reading(week,0,{observed_at:now+1}),rolling:reading(week,0,{kind:'rolling'}),
      credit:{...reading(week),credit:{ends_at:week}} as Reading}}
  const expected:Record<keyof typeof workers,number|null>={both:week,shorter:week,longer:later,quotaAndPause:week,pauseOnly:pause,unknownPause:null,positive:day,scoped:day,partial:week,missing:null,uncertain:null,
    unreadReset:null,oldEmpty:week,doubt:null,ended:null,groupCap:null,expiring:null,expiryOnly:null,futureReading:null,rolling:null,credit:null,groupOnly:null,unrelated:null}
  for(const id of Object.keys(workers) as (keyof typeof workers)[])expect(limitedUntil(snapshot,workers[id]),id).toBe(expected[id])
  for(const w of Object.values(workers))w.leader_blocked=w.blocked
  snapshot.actions=Object.fromEntries(['shorter','longer','missing'].map(id=>[id,{readers:[],writer:id}]))
  await demo(page,{snapshot},now)
  const details=page.getByRole('complementary',{name:'Leader'}).locator('.disclosure')
  await expect(details.locator('summary')).toContainText('shorter is back in 3d')
  await details.locator('summary').click()
  await expect(details).toContainText('longer: used up, back in 4d.')
  await expect(details).toContainText('missing: used up.')
  await visit(page,'Everything')
  const date=(at:number)=>new Date(at*1000).toLocaleDateString([],{month:'short',day:'numeric'})
  await expect(row(page,'both').locator('.rsState')).toHaveText('LimitedUntil '+date(week))
  await expect(row(page,'shorter').locator('.rsState')).toHaveText('LimitedUntil '+date(week))
  await expect(row(page,'longer').locator('.rsState')).toHaveText('LimitedPaused until '+date(later))
  await expect(row(page,'positive').locator('.rsState')).toHaveText('Limited')
  await expect(row(page,'unreadReset').locator('.rsState')).toHaveText('Limited')
})

test('whatever keeps an agent from work is said beside it in plain words, and only once',async({page})=>{
  const now=Math.floor(Date.now()/1000),hash='b'.repeat(64),errors:string[]=[]
  const reading=(over:object)=>({kind:'observed',limit:100,remaining:0,used:0,observed_at:now-9,observed_remaining_bps:0,reset_at:now+5000,expires_at:null,valid_until:now+900,expired:false,error:null,...over}) as unknown as Reading
  const funding={free_slots:1,funded:9,paused:false,spend_by:null,next_hour:null,limiting_windows:[],limiting_groups:[]}
  const make=(blocked:string|null,over:Partial<Worker>={}):Worker=>({group:'own',billing:'subscription',kind:'cli',peer:null,remote:false,windows:[],probe:true,state:blocked?'blocked':'ready',blocked,
    model:null,capabilities:[],slot_limit:2,units:1,context_bytes:4096,observation:null,funding,...over})
  const probe=(evidence:string,state='unavailable')=>make('probe '+state+': x ('+evidence+')',{observation:{state,evidence,checked_at:now-9}})
  const late={observed_at:now-3200,valid_until:now-2900},date=new Date((now+300000)*1000).toLocaleDateString('en-US',{month:'short',day:'numeric'})
  const said:[string,Worker,string][]=[
    ['a',make('no free slots in own'),'BusyAll 2 slots are in use'],
    ['b',make('group own paused until '+(now+900)),'LimitedAccount paused'],
    ['c',make('quota exhausted in window tight',{windows:['tight']}),'Limited'],
    ['d',make('expired window over',{windows:['over']}),'Limited'],
    ['e',make('stale observation for tight'),'No readingLast reading is too old'],
    ['f',make('collector unavailable for tight'),'No readingUsage could not be read'],
    ['g',make('requires --allow subscription'),'Needs all-inTurn on all-in to use it'],
    ['h',make('requires --allow api',{billing:'api'}),'Not allowedEach call costs money'],
    ['i',probe('server_unreachable'),'OfflineIts server does not answer'],
    ['j',probe('cli_missing'),'OfflineIt is not installed'],
    ['k',probe('probe_failed','unknown'),'UnknownThe last check failed'],
    ['l',make('the disk is full where l works'),'BlockedIts disk is full'],
    ['s',make('Codex 9.9.9 answers in a way that this Spool does not understand'),'BlockedCodex 9.9.9 answers in a way that this Spool does not understand'],
    ['m',make('probe unavailable: m (signed_out)',{provider:'codex',peer:'studio'}),'Needs sign-inRun codex login --device-auth'],
    ['n',make(null),'Ready'],
    // Between two calls, while its checks run, a job still belongs to its agent.
    ['o',make(null,{model:'made-up-2'}),'Workingparser-42'],
    ['p',make('stale observation for old',{windows:['old']}),'Not checkedChecked before use'],
    // Nothing gives back what was used up before its time.
    ['q',make('stale observation for spent',{windows:['spent']}),'LimitedUntil '+date],
    // A provider turns off the other limits of a plan while one is used up.
    ['r',make('collector unavailable for paused',{windows:['paused','tight']}),'Limited'],
    ['t',make('agent-t rests until 14:20 UTC, its last 3 calls broke off'),'BlockedIts last calls broke off'],
    // As the engine says it, with a path and a command that nobody can read in so small a place.
    ['u',make('This factory was moved from /home/me/my-factory_2. `spool pool --moved` writes its new place into its pool file.'),'BlockedThis factory was moved'],
  ]
  const snapshot={pool_sha256:hash,as_of:now,all_in:true,live:true,status:'ok',message:'',next:'',pending_reservations:0,collectors:{},disabled_workers:{},mix:{calls:{}},
    workers:Object.fromEntries(said.map(([id,w])=>['agent-'+id,w])),actions:{alone:{readers:[],writer:'agent-n'},paired:{readers:['agent-n'],writer:'agent-i'},free:{readers:[],writer:'agent-n'}},eligible_actions:{alone:funding,free:{...funding,funded:4294967294}},groups:{},windows:{tight:reading({}),over:reading({expires_at:now-60,reset_at:null,expired:true}),
      old:reading({...late,observed_remaining_bps:6400,error:'stale observation for old',reads:true}),spent:reading({...late,reset_at:now+300000,error:'stale observation for spent'}),paused:reading({observed_remaining_bps:9000,error:'disabled by provider'})},
    queue:{counts:{},all_counts:{},units:0,consumer_active:false,stopping:false,paused:false,other_pool_pending:0,unreadable:0,ready_plans:0,last_verified_at:null,jobs:[{id:'parser-42',run:'q-parser-42',status:'running',action:'alone',writer:'agent-o',calling:null,pool_sha256:hash,units:1,handoffs:0,submitted_ns:now*1e9,updated_at:now-60}]}} as unknown as Snapshot
  const report:TopologyReport={version:1,as_of:now,pool_sha256:hash,edges:[],nodes:[
    {id:'tool:local:codex',kind:'tool',label:'codex',provider:'codex',surface:'cli',state:'signed_in',evidence:[]},
    {id:'host:studio',kind:'host',label:'studio',state:'stale',observed_at:now-7300,evidence:[]}]}
  page.on('pageerror',e=>errors.push(e.message))
  await page.exposeFunction('stateFixture',({request:r}:{request:Operation})=>({bootstrap:{name:'Test',file:'/test/pool.json',token:'a'.repeat(64),access:{trusted:true,allIn:true,autoRefresh:false}},
    catalog:{open:0,covered:0,challenges:[]},history:{turns:[],unreadable:0},snapshot,topology:report,keys:{keys:[],accounts:[]}} as Record<string,unknown>)[r.op]??null)
  await page.addInitScript(()=>{
    const shell=window as unknown as {stateFixture:(frame:unknown)=>Promise<unknown>}
    Object.defineProperty(window,'__TAURI_INTERNALS__',{value:{invoke:(_:string,frame:unknown)=>shell.stateFixture(frame)}})
  })
  await page.goto('/')
  await visit(page,'Everything')
  for(const [id,,text] of said)await expect(row(page,'agent-'+id).locator('.rsState')).toHaveText(text)
  // What the allowance beside it already says is not said again.
  await expect(row(page,'agent-c').locator('.rsLeft')).toHaveText(/^0% leftResets in 1h \d+m$/)
  await expect(row(page,'agent-d').locator('.rsLeft')).toHaveText('0% leftIts credit has ended')
  await expect(row(page,'agent-p').locator('.rsLeft')).toHaveText('Was 64%Read 53m ago')
  await expect(row(page,'agent-q').locator('.rsLeft')).toHaveText('Was 0%Read 53m ago')
  await expect(row(page,'agent-r').locator('.rsLeft')).toHaveText(/^0% leftResets in 1h \d+m$/)
  await expect(row(page,'Codex').locator('.rsState')).toHaveText('Not in useSigned in')
  await expect(row(page,'agent-m').locator('.rsWhat')).toHaveText('On studio')
  await expect(row(page,'studio').locator('.rsState')).toHaveText('Not seen latelyLast seen 2h 1m ago')
  await expect(page.getByRole('group',{name:'State'})).toHaveText('1 working1 ready1 busy1 not checked5 limited1 needs sign-in9 need a look1 not in use2 off')
  await row(page,'agent-i').locator('.rsName').click()
  await expect(page.getByRole('dialog').locator('.hint')).toHaveText('Its server does not answer. Start it, then choose Check now.')
  await page.keyboard.press('Escape')
  await row(page,'agent-u').locator('.rsName').click()
  await expect(page.getByRole('dialog').locator('.hint')).toHaveText('This factory was moved. Write its new place into its pool file in the inbox.')
  await page.keyboard.press('Escape')
  // The sheet of an agent says what it does and what is left. The numbers of the engine are folded.
  const sheet=page.getByRole('dialog')
  await row(page,'agent-c').locator('.rsName').click()
  await expect(sheet).toContainText(/Allowancestight, 0% left, resets in 1h \d+m/)
  await expect(sheet.getByText('Context')).toBeHidden()
  await sheet.getByText('Details').click()
  await expect(sheet.getByText('Context')).toBeVisible()
  await page.keyboard.press('Escape')
  await row(page,'agent-o').locator('.rsName').click()
  await sheet.getByRole('button',{name:'parser-42'}).click()
  await expect(page.getByRole('dialog',{name:'parser-42'})).toBeVisible()
  await page.keyboard.press('Escape')
  // A route waits for one of its agents, and says for which.
  await visit(page,'Routes')
  await expect(page.locator('tbody tr')).toHaveText(['pairedagent-nagent-iagent-i: Offline','aloneNobodyagent-n9 times','freeNobodyagent-nNo limit'])
  await expect(page.locator('tbody .status')).toHaveAttribute('title','Its server does not answer. Start it, then choose Check now.')
  // Its last column stays on the page in the narrowest window, whatever the names.
  const long='openrouter-reasoner-with-a-long-context-preview'
  Object.assign(snapshot.workers,{[long]:make(null),'reviewer-studio':make(null)})
  Object.assign(snapshot.actions,{[long]:{readers:[],writer:long}})
  await page.setViewportSize({width:700,height:600})
  await page.reload()
  await visit(page,'Routes')
  await expect(page.locator('tbody tr')).toHaveCount(4)
  expect(await page.locator('.tableWrap').evaluate(e=>e.scrollWidth-e.clientWidth)).toBe(0)
  // Beside a wide leader an account takes two lines, so that its name stays whole.
  await page.setViewportSize({width:1140,height:800})
  await page.reload()
  await visit(page,'Everything')
  const grip=page.getByRole('separator',{name:'Resize leader'})
  for(let i=0;i<14;i++)await grip.press('ArrowLeft')
  await expect.poll(()=>row(page,'reviewer-studio').locator('.rsName').evaluate(e=>e.scrollWidth-e.clientWidth)).toBe(0)
  expect(errors).toEqual([])
})

test('three agents that are switched off one after the other all go off',async({page})=>{
  await demo(page)
  await visit(page,'Everything')
  // The engine takes a moment for each.
  await page.evaluate(()=>{
    const w=window as unknown as {off:string[];__TAURI_INTERNALS__:{invoke:(command:string,frame:{request:Operation})=>Promise<unknown>}},real=w.__TAURI_INTERNALS__.invoke
    w.off=[]
    w.__TAURI_INTERNALS__.invoke=async(command,frame)=>{
      if(frame.request.op!=='switch')return real(command,frame)
      await new Promise(done=>setTimeout(done,300))
      w.off.push(frame.request.worker)
    }
  })
  const main=page.getByRole('main'),names=await main.getByRole('switch',{checked:true,disabled:false}).evaluateAll(all=>all.slice(0,3).map(b=>b.getAttribute('aria-label')!))
  expect(new Set(names).size).toBe(3)
  for(const name of names)await main.getByRole('switch',{name,exact:true}).first().click()
  await expect.poll(()=>page.evaluate(()=>new Set((window as unknown as {off:string[]}).off).size)).toBe(3)
})

test('resource deadlines distinguish ended limits, future windows and old or unavailable readings',async({page})=>{
  const now=offered.as_of
  const plan={...offered.groups.xai,windows:[],used:100,limit:100,expires_at:null}
  const reading:Reading={...offered.windows['grok-week'],observed_at:now-120,observed_remaining_bps:9500,remaining:9500,used:500,reset_at:now+7200,expires_at:null,valid_until:now+900}
  const worker=(group:string,windows:string[]=[]):Worker=>({...offered.workers.codex,provider:null,account:null,uses:null,group,windows,observation:null})
  const workers={expired:worker('expired'),due:worker('due'),future:worker('future'),undated:worker('undated'),reset:worker('plan',['reset']),resetDue:worker('plan',['resetDue']),old:worker('plan',['old']),unbegun:worker('plan',['unbegun']),unknown:worker('plan',['missing'])}
  const snapshot:Snapshot={...offered,as_of:now,workers,accounts:[],disabled_workers:{},actions:{},eligible_actions:{},queue:{...offered.queue,jobs:[],away:[]},
    groups:{plan,expired:{...plan,expires_at:now-1},due:{...plan,expires_at:now},future:{...plan,used:40,expires_at:now+7200},undated:{...plan,used:40}},
    windows:{reset:reading,resetDue:{...reading,reset_at:now},old:{...reading,valid_until:now},unbegun:{...reading,unbegun:true},missing:{...reading,observed_at:null,observed_remaining_bps:null,remaining:0,used:null,valid_until:null,reset_at:null,error:'missing observation'}}}
  await demo(page,{snapshot},now)
  await visit(page,'Everything')
  const left=(id:string)=>row(page,id).locator('.rsLeft')
  await shot(page,'resource-deadlines')
  await expect(left('expired')).toHaveText('0 of 100 leftEnded')
  await expect(left('due')).toHaveText('0 of 100 leftEnded')
  await expect(left('future')).toHaveText('60 of 100 leftEnds in 2h 0m')
  await expect(left('undated')).toHaveText('60 of 100 leftYour limit for Spool')
  await expect(left('reset')).toHaveText('95% leftResets in 2h 0m')
  // At the reset boundary the observed balance becomes historical, never renewed or confirmed by the UI.
  await expect(left('resetDue')).toHaveText('Was 95%Read 2m ago')
  await expect(left('old')).toHaveText('Was 95%Read 2m ago')
  await expect(left('unbegun')).toHaveText('95% leftHas not started')
  await expect(left('unknown')).toHaveText('Usage unknownCheck usage')
})
