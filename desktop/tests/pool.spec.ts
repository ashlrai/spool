import { type Locator, type Page } from '@playwright/test'
import { mkdirSync } from 'node:fs'
import { join } from 'node:path'
import { expect, test } from './app'
import { mateAllowance, modelHere, modelsOf, multiplePlans } from '../src/accounts'
import type { Account, Activity, Limit, Operation, Snapshot, Uses, Worker, Teammate } from '../src/types'

// Synthetic accounts only. No engine, account or provider is contacted.
test.use({timezoneId:'America/Los_Angeles',locale:'en-US'})
// A Tuesday evening, so the week of Claude starts over on Friday at six.
const now=Date.parse('2026-12-15T19:00:00-08:00')/1000,hour=3600,day=24*hour
const limit=(id:string,name:string,percent_left:number,resets_at:number,more:Partial<Limit>={}):Limit=>
  ({id,name,state:'current',percent_left,resets_at:now+resets_at,read_at:now-40,...more})
const observedForecast=(l:Limit,forecast:unknown):Snapshot['windows'][string]=>({kind:'observed',limit:10000,remaining:l.percent_left!*100,used:10000-l.percent_left!*100,
  observed_at:l.read_at!,observed_remaining_bps:l.percent_left!*100,reset_at:l.resets_at!,expires_at:null,valid_until:now+hour,expired:false,error:null,forecast})
const page='Spool reads it on its usage page in Google Chrome, once you connect that page in Usage.'
const unread=(id:string,name:string,more:Partial<Limit>={}):Limit=>({id,name,state:'unread',note:'It was never read.',help:page,...more})
const claude:Account={id:'claude',name:'Claude subscription',kind:'Subscription',maker:'Anthropic',mark:'claude-code',tool:'Claude Code',state:'ready',groups:['claude'],workers:['claude','claude-fable'],
  about:'Chat and Claude Code share this plan. Claude Duet draws from it too, once its own credit is used up.',
  free_reset:{use_by:now+9*day,read_at:now-40},limits:[
    limit('claude-short','5 hours',82,3.2*hour,{lasts_until_reset:true}),
    limit('claude-week','Weekly',54,2*day+23*hour,{lasts_until_reset:true,tightest:true}),
    limit('fable','Fable weekly',0,2*day+23*hour,{state:'used_up',only_for:['claude-fable']})]}
const codex:Account={id:'codex',name:'Codex subscription',kind:'Subscription',maker:'OpenAI',mark:'codex',tool:'Codex',state:'ready',groups:['codex'],workers:['codex'],
  limits:[limit('codex-primary','Weekly',31,4*day,{runs_out_at:now+day+4*hour,tightest:true})]}
const duet:Account={id:'claude-duet',name:'Claude Duet',kind:'Persistent agent',maker:'Anthropic',mark:'claude-duet',state:'old',groups:[],workers:[],
  about:'Its promotional credit is spent before the plan. When it or its 24-hour part is used up, Duet draws from the same Claude plan as chat and Claude Code. What is left at the weekly reset is lost. The offer ends on January 8, 2027.',
  limits:[limit('duet-day','24-hour credit',0,-hour,{state:'started_over',percent_left:undefined,read_at:now-21*hour,help:"Spool reads it on Claude's usage page in Google Chrome when it checks for offers."}),
    limit('duet-week','Weekly credit',74,2*day+23*hour,{state:'old',read_at:now-21*hour,tightest:true,help:"Spool reads it on Claude's usage page in Google Chrome when it checks for offers."})]}
const credit:Account={id:'anthropic',name:'Anthropic organization',kind:'Organization',maker:'Anthropic',mark:'anthropic',state:'ready',groups:['anthropic'],workers:['anthropic'],
  about:'It pays for calls with an API key and is not part of a subscription.',
  limits:[{id:'anthropic-grant',name:'Credit',state:'current',percent_left:62,ends_at:now+12*day+5*hour,read_at:now-40,tightest:true}]}
/** A persistent agent. Without a sign of it, there is a way to connect it. */
const bot=(id:string,name:string,mark:string,maker:string,teammate?:Partial<Teammate>,uses?:string):Account=>({id,name,kind:'Persistent agent',maker,mark,state:'no_limit',groups:[],workers:[],limits:[],uses,
  ...teammate?{teammate:{kind:id,state:'idle',open:[],checked_at:now-60,...teammate}}:{fix:'agent'}})
const here:Account={id:'local',name:'This computer',kind:'Local model',state:'ready',groups:['local'],workers:['local'],limits:[]}
const more:Account[]=[
  {id:'antigravity',name:'Antigravity',kind:'Subscription',maker:'Google',mark:'antigravity',tool:'Antigravity',state:'ready',groups:['google'],workers:['antigravity'],
    limits:[limit('google-short','5 hours',100,4*hour),limit('google-week','Weekly',1.8,4*day+hour,{runs_out_at:now+2*hour,tightest:true})]},
  {id:'devin',name:'Devin',kind:'Subscription',maker:'Cognition',mark:'devin',tool:'Devin',state:'ready',groups:['devin'],workers:['devin-air','devin-studio'],limits:[limit('devin-max-week','Weekly',78,5*day+5*hour,{lasts_until_reset:true,tightest:true})]},
]
const never:Account[]=[
  {id:'grok',name:'Grok subscription',kind:'Subscription',maker:'xAI',mark:'grok',tool:'Grok Build',state:'unread',fix:'page',groups:['grok'],workers:['grok'],limits:[unread('grok-week','Weekly',{tightest:true})]},
  {id:'glm',name:'GLM Lite',kind:'Subscription',maker:'Z.ai',mark:'zai',tool:'Claude Code',state:'needs_key',needs_key:'ZAI_CODING_PLAN_KEY',fix:'key',groups:['glm'],workers:[],limits:[],
    note:'It is not connected yet.',about:'It runs inside Claude Code, pointed at Z.ai. Its terms allow only supported tools such as that.'},
  {id:'openai',name:'OpenAI organization',kind:'Organization',maker:'OpenAI',mark:'openai',state:'unread',fix:'credit',groups:[],workers:[],limits:[unread('openai-grant','Credit',{tightest:true})]},
]
const [antigravity,devin]=more,[grok,glm,openai]=never
const all=[claude,codex,grok,devin,antigravity,glm,duet,bot('chatgpt-dot','OpenAI Dot','chatgpt-dot','OpenAI'),openai,credit,here]
/** What the owner of a full pool has: every plan, agent, organization and computer at once. */
const pull=(number:number,title:string)=>({number,title,url:'https://github.com/OWNER/REPO/pull/'+number})
const full=[...all.slice(0,6),{...duet,teammate:{kind:'claude-duet',state:'idle' as const,open:[],checked_at:now-60,seen:'Pushed to #7',seen_at:now-2*hour}},
  bot('chatgpt-dot','OpenAI Dot','chatgpt-dot','OpenAI',{state:'working',seen:'Pushed to #12',seen_at:now-720,url:pull(12,'').url,open:[pull(12,'Read the page in one step'),pull(14,'Say which file is missing')]}),
  bot('instinct','Instinct','instinct','Instinct',{seen:'Opened #9',seen_at:now-5*hour}),
  bot('grok-bot','Grok Bot','grokbot','xAI',{state:'waits',asks:'Waiting for a key of the test server',seen:'Wrote in #5',seen_at:now-hour},'grok'),
  bot('devin-bot','Devin Bot','devin-bot','Cognition',{state:'unseen',seen:'Opened #2',seen_at:now-9*day},'devin'),...all.slice(8)]

const uses=(name:string,more='',from:Uses['from']['model']='tool',effortFrom:Uses['from']['effort']=from):Uses=>({name,more:more||null,words:(name+' '+more).trim(),title:(name+' '+more).trim(),exact:true,mark:'claude',model:'id-of-'+name,effort:more||null,fast:false,from:{model:from,effort:more?effortFrom:undefined}})
const runs:Record<string,Partial<Worker>>={claude:{uses:uses('Opus 5.6','high'),provider:'claude',tool:'Claude Code'},'claude-fable':{uses:uses('Fable 5.2','medium','tool','default'),provider:'claude',tool:'Claude Code'},codex:{uses:{...uses('GPT-6.3-Astra','extra high, fast','command'),mark:'openai'},provider:'codex',tool:'Codex'},
  antigravity:{uses:{...uses('Gemini 4 Neon','low','command'),mark:'gemini'}},'devin-air':{uses:{...uses('SWE 2.1','max','command'),mark:'devin'},peer:'air'},'devin-studio':{uses:{...uses('SWE 2.1','high','command'),mark:'devin'},peer:'studio'},
  grok:{uses:{...uses('Model not known yet'),words:'Model not known yet',title:null,exact:false,mark:null,model:null,from:{}}},
  local:{kind:'local_api',provider:null,billing:'local',uses:{...uses('Model "fast"','','command'),exact:false,mark:null,model:'fast'}}}
const worker=(id:string,peer:string|null=null)=>({state:'eligible',peer,blocked:null,probe:true,model:null,capabilities:[],context_bytes:4096,slot_limit:1,units:1,observation:null,billing:'subscription',
  funding:{free_slots:1,funded:1,paused:false,spend_by:null,next_hour:null,limiting_groups:[],limiting_windows:[]},
  provider:id.split('-')[0],group:id.split('-')[0],windows:[]}) as unknown as Worker
type Options={accounts?:Account[]|null;layout?:object;workers?:Record<string,Partial<Worker>>;busy?:string|string[];compute?:unknown;consoleError?:string;signIn?:Promise<void>}
async function open(page:Page,{accounts=all,layout,workers={},busy,compute,consoleError,signIn}:Options={}){
  const token='a'.repeat(64),pool_sha256='b'.repeat(64),errors:string[]=[]
  const ids=[...new Set((accounts??[]).flatMap(a=>a.workers))],works=[busy??[]].flat().map((id,i)=>({id,job:'parser-'+(42+i)}))
  const snapshot={
    pool_sha256,as_of:now,all_in:true,live:false,status:'ok',message:'',next:'',pending_reservations:0,...(accounts&&{accounts}),
    collectors:{},disabled_workers:{},mix:{calls:{}},actions:{},eligible_actions:{},windows:{'grok-week':{kind:'observed'}},
    groups:Object.fromEntries(ids.map(id=>[worker(id).group,{active:works.filter(w=>worker(w.id).group===worker(id).group).length,slots:1,used:431,limit:id.startsWith('devin')?10000:4294967295,blocked:null}])),
    workers:Object.fromEntries(ids.map(id=>[id,{...worker(id),account:accounts?.find(a=>a.workers.includes(id)&&a.kind!=='Local model')?.name??null,...runs[id],...workers[id]}])),
    queue:{counts:{running:works.length},all_counts:{},units:0,consumer_active:!!busy,stopping:false,paused:false,other_pool_pending:0,unreadable:0,ready_plans:0,last_verified_at:null,
      jobs:works.map(({id,job},i)=>({id:job,run:'q-'+job,priority:0,status:'running',action:null,writer:id,handoffs:0,units:1,submitted_ns:0,updated_at:now,pending:false,binding:null,candidate_sha256:null,
        evidence_recorded:false,learned:false,reason:null,pool_sha256,calling:{workers:[id],role:'writer',step:1,at:now+i}}))},
  } as unknown as Snapshot
  const activity:Activity={as_of:now,since:now-900,unreadable:0,truncated:false,hands_stopped:false,runs:works.map(({id,job})=>({run:'q-'+job,job,status:'running',units:0,marks:[],
    calls:[{worker:id,role:'writer',step:1,start:now-75,end:null,elapsed_ms:null,notes:0,outcome:'working'}]}))}
  const calls:Operation[]=[],reads:Operation[]=[]
  page.on('pageerror',e=>errors.push(e.message))
  await page.clock.setFixedTime(now*1000)
  await page.exposeFunction('poolFixture',({request:r}:{request:Operation})=>{
    if(r.op==='compute')reads.push(r)
    if(consoleError&&r.op==='signInConsole'){calls.push(r);throw Error(consoleError)}
    if(signIn&&r.op==='signInConsole'){calls.push(r);return signIn.then(()=>null)}
    return r.op==='bootstrap'?{name:'Demo factory',file:'/test/pool.json',token,access:{trusted:true,allIn:true,autoRefresh:false}}:
      r.op==='catalog'?{open:0,covered:0,challenges:[]}:r.op==='outside'?{on:false,sessions:[]}:r.op==='history'?{turns:[],unreadable:0}:r.op==='snapshot'?snapshot:r.op==='activity'?activity:r.op==='keys'?{keys:[],accounts:[]}:r.op==='compute'?(compute??{version:1,as_of:now,pool_sha256,machines:{}}):(calls.push(r),null)
  })
  await page.addInitScript(({layout})=>{
    // What this page saved itself stays when it loads again.
    if(!sessionStorage.length){
      sessionStorage.setItem('started','1');localStorage.setItem('theme','light')
      if(layout)localStorage.setItem('spool.layout',JSON.stringify(layout))
    }
    Object.defineProperty(navigator,'platform',{value:'MacIntel'})
    const shell=window as unknown as {poolFixture:(frame:unknown)=>Promise<unknown>}
    Object.defineProperty(window,'__TAURI_INTERNALS__',{value:{invoke:(_:string,frame:unknown)=>shell.poolFixture(frame)}})
  },{layout})
  await page.goto('/')
  const rail=page.getByRole('navigation',{name:'Factory'}),pool=rail.getByRole('region',{name:'Resource pool',exact:true})
  if(accounts)await expect(pool).toBeVisible()
  return {rail,pool,errors,calls,reads,snapshot,account:(name:string)=>pool.getByRole('button',{name:new RegExp('^'+name+'([,.]|$)')}),tip:page.getByRole('tooltip'),
    /** The page looks again at once, as it does when its window comes back. */
    look:()=>page.evaluate(()=>void document.dispatchEvent(new Event('visibilitychange')))}
}
/** Each picture in every theme. */
async function shot(page:Page,name:string){
  const root=process.env.SPOOL_TEST_SHOTS
  if(!root)return
  mkdirSync(root,{recursive:true})
  for(const theme of ['dim','dark','light']){
    await page.evaluate(theme=>{const {dataset}=document.documentElement;dataset.theme=theme==='light'?'light':'dark';dataset.shade=theme==='dim'?'dim':''},theme)
    await page.screenshot({path:join(root,theme+'-'+name+'.png'),animations:'disabled'})
  }
}
const box=async(it:Locator)=>(await it.boundingBox())!
const order=(pool:Locator)=>pool.locator('.account').evaluateAll(all=>all.map(e=>e.getAttribute('data-account')))
/** The text that does not fit where it stands, to a tenth of a pixel. */
const cutOff=(all:Locator)=>all.evaluateAll(all=>all.filter(e=>{
  const text=document.createRange();text.selectNodeContents(e)
  return text.getBoundingClientRect().width>e.getBoundingClientRect().width+.1
}).map(e=>e.textContent))
const headings=(pool:Locator)=>pool.getByRole('heading',{level:3})

test('a credit that somebody entered shows its dollars, what blocks it and its next step',async({page})=>{
  const entered=(extra:Partial<Account>,limit:Partial<Limit>)=>({...credit,workers:[],groups:[],...extra,limits:[{...credit.limits[0],percent_left:75,dollars_left:150,dollars:200,...limit}]})
  const accounts=[
    entered({state:'needs_key',needs_key:'ANTHROPIC_API_KEY',fix:'key',note:'It is not connected yet.'},{ends_at:now+28*day}),
    entered({id:'openai',name:'OpenAI organization',maker:'OpenAI',mark:'openai'},{percent_left:.5,dollars_left:1.5,dollars:300,estimated:true}),
    entered({id:'anthropic-2',name:'Second organization',state:'blocked'},{state:'blocked',resets_at:now+9*day,ends_at:now+28*day,note:'What blocks it: its own spending limit.'}),
  ]
  const {account,tip,errors}=await open(page,{accounts})
  await expect(account('Anthropic organization')).toHaveText('Anthropic$15028d')
  await expect(account('OpenAI organization')).toHaveText('OpenAI$1.5012d')
  await expect(account('Second organization')).toHaveText('Secondblocked 9d')
  await account('OpenAI organization').hover()
  await expect(tip).toContainText('about $1.50 (0.5%) left')
  await expect(account('Anthropic organization')).toHaveAccessibleName(/\$150 \(75%\) left/)
  await expect(tip).toContainText('It was $300 at first.')
  await account('Second organization').hover()
  await expect(tip).toContainText('blocked')
  await expect(tip).toContainText('Opens again December 24')
  await expect(tip).toContainText('What blocks it: its own spending limit.')
  await shot(page,'credit')
  expect(errors).toEqual([])
})

for(const width of [1280,1920])test('every account has one row under the places, with what is left and when it starts over, '+width+' pixels wide',async({page})=>{
  await page.setViewportSize({width,height:1000})
  const {rail,pool,account,snapshot,look,errors}=await open(page,{busy:'grok'})
  const last=await box(rail.getByRole('button',{name:'Insights',exact:true})),mine=await box(pool)
  expect(mine.y-last.y-last.height).toBeLessThan(24)
  // The groups say what an account is. The columns are named once, and again where they mean something else.
  await expect(headings(pool)).toHaveText(['Subscriptionsleftresets','Persistent agentsleft','Organizationsleftends','Local models'])
  await expect(pool.locator('.account')).toHaveText(['Claude54%3d','Codex31%4d','Grok1 busyConnect','Devin78%5d','Antigravity1.8%4d','GLM LiteConnect','Duet74%, 21h old','DotConnect∞','OpenAIConnect','Anthropic62%12d','Model "fast"ready'])
  // The row has little room, but who cannot see it hears all of it.
  await expect(account('Codex subscription')).toHaveAccessibleName('Codex subscription, Weekly 31% left, resets in 4d 0h, out in 28h')
  await expect(account('Grok subscription')).toHaveAccessibleName('Grok subscription, Weekly not read. Connect its usage page')
  expect(await cutOff(pool.locator('h2,.account>:not(.threads,:first-child)'))).toEqual([])
  // Every row is equally high. Names start where the names of the places do. Numbers, times and threads end at one edge each.
  const edges=(of:Locator,side:'left'|'right'|'height')=>of.evaluateAll((all,side)=>[...new Set(all.map(e=>{
    const text=document.createRange();text.selectNodeContents(e)
    return Math.round((e.textContent&&side!=='height'?text:e).getBoundingClientRect()[side])
  }))],side)
  expect(await edges(pool.locator('.account'),'height')).toEqual([28])
  expect(await edges(rail.locator('.railLink>span:not(.badge),.account>b,.strand'),'left')).toHaveLength(1)
  expect(await edges(pool.locator('.account:not(.mate)>.share'),'right')).toHaveLength(1)
  expect(await edges(pool.locator('h3>span:last-child,.account>time:not(:empty),.account>em:not(:empty),.mate>.share,.strand'),'right')).toHaveLength(1)
  await shot(page,'pool-'+width)
  // Not even with the widest numbers.
  snapshot.accounts=snapshot.accounts!.filter(a=>a.kind!=='Local model').map(a=>({...a,fix:undefined,state:'ready',limits:[limit('x','Weekly',100,47*hour,{tightest:true})]}))
  await look()
  await expect(account('Antigravity')).toHaveText('Antigravity100%47h')
  expect(await cutOff(pool.locator('.account>:not(.threads,:first-child)'))).toEqual([])
  const apart=await headings(pool).first().evaluate(h=>{
    const name=document.createRange();name.selectNode(h.firstChild!.firstChild!)
    return h.children[1].getBoundingClientRect().left-name.getBoundingClientRect().right
  })
  expect(apart).toBeGreaterThan(0)
  expect(errors).toEqual([])
})

test('every account of a full pool is in sight at once in a usual window',async({page})=>{
  await page.setViewportSize({width:1372,height:877})
  const {pool,errors}=await open(page,{accounts:full,busy:['claude','grok']})
  await expect(headings(pool)).toHaveText(['Subscriptionsleftresets','Persistent agentsleft','Organizationsleftends','Local models'])
  await expect(pool.locator('.account')).toHaveCount(14)
  await shot(page,'full')
  for(const row of await pool.locator('.account').all())await expect(row).toBeInViewport({ratio:.99})
  await expect(pool.locator('.poolMore')).toHaveCount(0)
  expect(await pool.locator('.poolList').evaluate(e=>e.scrollHeight<=e.clientHeight)).toBe(true)
  expect(errors).toEqual([])
})

test('a persistent agent says whether it is there, and what it draws from',async({page})=>{
  await page.setViewportSize({width:1372,height:877})
  const {pool,account,tip,errors}=await open(page,{accounts:full}),rows=pool.getByRole('region',{name:'Persistent agents'})
  await expect(rows.locator('.account')).toHaveText(['DuetConnected74%','DotReported∞','InstinctConnected∞','Grok BotWaits for you','Devin BotNot seen78%'])
  await expect(rows.getByRole('heading')).toHaveText('Persistent agentsleft')
  await expect(rows.locator('.strand')).toHaveCount(1)
  expect(await cutOff(rows.locator('.account>:not(.threads,:first-child)'))).toEqual([])
  await expect(account('Claude Duet')).toHaveAccessibleName('Claude Duet, connected, Weekly credit 74% left, resets in 2d 23h, 21h old')
  await expect(account('Devin Bot')).toHaveAccessibleName('Devin Bot, not seen for a week, uses the Devin subscription, 78% left')
  await expect(account('OpenAI Dot')).toHaveAccessibleName('OpenAI Dot, reported work, no limit for conversations, Last seen 12m ago. Live session, model and entitlement unconfirmed. Copy the link to that')
  await expect(account('Instinct')).toHaveAccessibleName('Instinct, connected, no limit for conversations')
  for(const name of ['OpenAI Dot','Instinct']){
    await expect(account(name).locator('.share')).toHaveText('∞')
    await expect(account(name).locator('.strand')).toHaveCount(0)
  }
  await account('OpenAI Dot').hover()
  await expect(tip).toContainText('Reported work. Pushed to #12 12m ago.')
  await expect(tip).toContainText('No limit for conversations.')
  await expect(tip).not.toContainText('∞')
  await expect(tip.getByRole('listitem')).toHaveText(['#12 Read the page in one step','#14 Say which file is missing'])
  await shot(page,'agents')
  await account('Grok Bot').hover()
  await expect(tip).toContainText('Waits for you: “Waiting for a key of the test server”.')
  await expect(tip).toContainText('Uses the Grok subscription, shared limit not read.')
  await account('Devin').hover()
  await expect(tip).toContainText('Devin Bot draws from it too')
  expect(errors).toEqual([])
})

test('a blocked Messages receipt is separate from persistent agent activity and missing evidence',async({page})=>{
  const check='Last reported Messages check was blocked in one launcher. Retry from Inbox to check this launcher, or use GitHub without Messages.'
  const accounts=[
    bot('instinct','Instinct','instinct','Instinct',{closed:true,seen:'Opened #9',seen_at:now-hour}),
    bot('chatgpt-dot','OpenAI Dot','chatgpt-dot','OpenAI',{closed:true,state:'working',seen_at:now-720,open:[pull(12,'Work reported')]}),
    bot('devin-bot','Devin Bot','devin-bot','Cognition',{closed:true,activity:{source:'owner_local',at:now-10,until:now+110}}),
    bot('grok-bot','Grok Bot','grokbot','xAI',{closed:false}),
    bot('scout','Scout','local','Local',{}),
  ]
  const {account,tip,errors}=await open(page,{accounts})
  for(const [name,state] of [['Instinct','Connected'],['OpenAI Dot','Reported'],['Devin Bot','Working']]){
    const row=account(name)
    await expect(row).toContainText(state)
    await expect(row).toHaveAccessibleName(new RegExp('Last reported Messages check was blocked'))
    await expect(row.locator('.messagesCheckMark em')).toBeVisible()
    await row.hover()
    await expect(tip).toContainText(check)
    await expect(tip).toContainText(name==='Instinct'?'Connected':name==='OpenAI Dot'?'Reported work':'Working (owner-local activity report; provider session unverified)')
  }
  for(const name of ['Grok Bot','Scout']){
    const row=account(name)
    await expect(row).not.toHaveAccessibleName(/Messages check/)
    await expect(row.locator('.messagesCheckMark')).toHaveCount(0)
    await row.hover()
    await expect(tip).not.toContainText(/Messages check|Messages access/)
  }
  await page.getByRole('button',{name:'Collapse sidebar'}).click()
  await expect(account('Instinct').locator('.ring em')).toBeVisible()
  await expect(account('Instinct')).toHaveAccessibleName(/Messages check was blocked/)
  await expect(account('Grok Bot').locator('.ring em')).toHaveCount(0)
  expect(errors).toEqual([])
})

test('Duet shows its own tightest credit, even when its limits have not been read',async({page})=>{
  const dayCredit=limit('duet-day','24-hour credit',21,6*hour,{tightest:true})
  const weekCredit=limit('duet-week','Weekly credit',74,2*day+23*hour)
  const {pool,account,snapshot,look,tip}=await open(page,{accounts:[claude,{...full[6],state:'ready',limits:[dayCredit,weekCredit]}]})
  const row=account('Claude Duet'),strands=row.locator('.strand')
  await expect(row).toHaveText('DuetConnected21%')
  await expect(row).toHaveAccessibleName('Claude Duet, connected, 24-hour credit 21% left, resets in 6h 0m')
  expect(await strands.locator('i').evaluateAll(all=>all.map(e=>e.style.getPropertyValue('--left')))).toEqual(['21','74'])
  await row.hover()
  await expect(tip).toContainText('Weekly credit74% left')
  snapshot.accounts![1].limits=[unread('duet-day','24-hour credit',{tightest:true}),unread('duet-week','Weekly credit')]
  snapshot.accounts![1].state='unread'
  await look()
  await expect(row).toHaveText('DuetConnectednot read')
  await expect(row).toHaveAccessibleName('Claude Duet, connected, 24-hour credit not read')
  await expect(strands).toHaveCount(1)
  await expect(strands.first()).toHaveClass(/none/)
  await pool.getByRole('button',{name:'Show every limit'}).click()
  await expect(row.locator('.line')).toHaveText(['24-hournot read','Weeklynot read'])
  await expect(row.locator('.line .strand.none')).toHaveCount(2)
})

test('Grok Bot and Devin Bot show the parent subscription percentage without its strands',async({page})=>{
  const plans=[
    {...grok,state:'used_up',fix:undefined,limits:[limit('grok-week','Weekly',0,2*day,{state:'used_up',tightest:true})]},
    {...devin,limits:[...devin.limits.map(l=>({...l,tightest:false})),limit('devin-short','5 hours',3,4*hour,{tightest:true})]},
  ]
  const bots=[bot('grok-bot','Grok Bot','grokbot','xAI',{},'grok'),bot('devin-bot','Devin Bot','devin-bot','Cognition',{state:'working',seen_at:now-8*hour,open:[pull(17,'A reported change')]},'devin')]
  const {account,pool,tip}=await open(page,{accounts:[...plans,...bots]})
  const rows=pool.getByRole('region',{name:'Persistent agents'})
  await expect(rows.getByRole('heading')).toHaveText('Persistent agentsleft')
  await expect(rows.locator('.account')).toHaveText(['Grok BotConnected0%','Devin BotReported3%'])
  await expect(rows.locator('.strand')).toHaveCount(0)
  await expect(account('Grok Bot')).toHaveAccessibleName('Grok Bot, connected, uses the Grok subscription, 0% left')
  await expect(account('Devin Bot')).toHaveAccessibleName('Devin Bot, reported work, uses the Devin subscription, 3% left, Last seen 8h ago. Live session, model and entitlement unconfirmed')
  await account('Grok Bot').hover()
  await expect(tip).toContainText('Uses the Grok subscription, 0% left.')
  await expect(tip.locator('.strand')).toHaveCount(0)
})

test('matching subscriptions have separate identities even when a reading is missing',()=>{
  const plan={...grok,fix:undefined,state:'used_up',limits:[limit('grok-week','Weekly',0,2*day,{state:'used_up',tightest:true})]}
  const team={...plan,id:'grok-team',name:'Grok Team',state:'ready',groups:['grok-team'],workers:['grok-team'],
    limits:[limit('grok-team-week','Weekly',88,5*day,{tightest:true})]}
  const spare={...team,id:'grok-spare',name:'Grok spare',state:'unread',limits:[]}
  const mate=bot('grok-bot','Grok Bot','grokbot','xAI',{},'grok')
  const organization={...team,id:'xai',kind:'Organization'}
  expect(multiplePlans(plan,[plan,organization,devin])).toBe(false)
  expect(mateAllowance(mate,[plan,organization],false,now)?.number).toBe('0%')
  for(const other of [team,spare,{...spare,mark:undefined}]){
    expect(multiplePlans(plan,[plan,other])).toBe(true)
    expect(mateAllowance(mate,[plan,other],false,now)).toEqual({says:'multiple matching subscription accounts; agent account unconfirmed'})
  }
  expect(mateAllowance(mate,[team,spare],false,now)).toEqual({says:'shared limit not read'})
})

test('two Grok accounts retain their own numbers and unknown bot account does not inherit either',async({page})=>{
  const personal={...grok,name:'Grok Personal',state:'used_up',fix:undefined,limits:[limit('grok-week','Weekly',0,2*day,{state:'used_up',tightest:true})]}
  const team={...grok,id:'grok-team',name:'Grok Team',state:'ready',fix:undefined,groups:['grok-team'],workers:['grok-team'],
    limits:[limit('grok-team-week','Weekly',88,5*day,{tightest:true})]}
  const spare={...team,id:'grok-spare',name:'Grok spare',state:'unread',groups:['grok-spare'],workers:['grok-spare'],
    limits:[unread('grok-spare-week','Weekly',{tightest:true})]}
  const mate=bot('grok-bot','Grok Bot','grokbot','xAI',{},'grok')
  const {account,tip,errors}=await open(page,{accounts:[personal,team,spare,mate]})
  await expect(account('Grok Personal')).toHaveAccessibleName(/Weekly used up, resets in 2d 0h/)
  await expect(account('Grok Personal').locator('.share')).toHaveText('0%')
  await expect(account('Grok Team')).toHaveAccessibleName(/88% left/)
  await expect(account('Grok Team').locator('.share')).toHaveText('88%')
  await expect(account('Grok spare')).toHaveAccessibleName(/not read/)
  const row=account('Grok Bot')
  await expect(row).toHaveText('Grok BotConnected')
  await expect(row).toHaveAccessibleName(/multiple matching subscription accounts; agent account unconfirmed/)
  await row.hover()
  await expect(tip).toContainText('Multiple matching subscription accounts; agent account unconfirmed.')
  await account('Grok Personal').hover()
  await expect(tip).toContainText('Separate subscription accounts.')
  await expect(tip).not.toContainText('Grok Bot draws from it too')
  await expect(errors).toEqual([])
})

test('the inherited subscription reading never stands in for bot activity',async({page})=>{
  const plan={...devin,state:'old',limits:[limit('devin-week','Weekly',0,2*day,{state:'old',read_at:now-3*hour,tightest:true})]}
  const mate=bot('devin-bot','Devin Bot','devin-bot','Cognition',{state:'working',seen_at:now-8*hour,open:[pull(17,'A reported change')]},'devin')
  const {account,snapshot,look,tip}=await open(page,{accounts:[plan,mate]})
  const row=account('Devin Bot')
  await expect(row).toHaveText('Devin BotReportedold')
  await expect(row).toHaveAccessibleName('Devin Bot, reported work, uses the Devin subscription, last read 0% left, 3h old, Last seen 8h ago. Live session, model and entitlement unconfirmed')
  await row.hover()
  await expect(tip).toContainText('Uses the Devin subscription, last read 0% left, 3h old.')
  snapshot.accounts![0]={...plan,state:'used_up',limits:[limit('devin-week','Weekly',0,2*day,{state:'used_up',tightest:true})]}
  await look()
  await expect(row).toHaveText('Devin BotReported0%')
  await expect(row).toHaveAccessibleName(/Last seen 8h ago. Live session, model and entitlement unconfirmed/)
  snapshot.accounts![0]={...plan,state:'ready',limits:[limit('devin-week','Weekly',78,-hour,{state:'current',tightest:true})]}
  await look()
  await expect(row).toHaveText('Devin BotReportednot read')
  await expect(row).toHaveAccessibleName('Devin Bot, reported work, uses the Devin subscription, reading expired, last read 78% left, Last seen 8h ago. Live session, model and entitlement unconfirmed')
  snapshot.accounts![0]={...plan,state:'unread',limits:[unread('devin-week','Weekly',{tightest:true})]}
  await look()
  await expect(row).toHaveText('Devin BotReported')
  await expect(row).toHaveAccessibleName('Devin Bot, reported work, uses the Devin subscription, shared limit not read, Last seen 8h ago. Live session, model and entitlement unconfirmed')
})

test('persistent work cannot imply a live model when evidence is missing, stale or failed',async({page})=>{
  const plan={...devin,state:'used_up',limits:[limit('devin-week','Weekly',0,2*day,{state:'used_up',tightest:true})]}
  const mate=bot('devin-bot','Devin Bot','devin-bot','Cognition',{state:'working',open:[pull(17,'Reported change')]},'devin')
  const {account,snapshot,look}=await open(page,{accounts:[plan,mate]})
  const row=account('Devin Bot')
  await expect(row).toHaveText('Devin BotUnconfirmed0%')
  await expect(row).toHaveAccessibleName(/Last observation unavailable. Live session, model and entitlement unconfirmed/)
  for(const evidence of [{seen_at:now+60},{seen_at:now-25*hour},{seen_at:now-8*hour,failed:'offline'}]){
    snapshot.accounts![1]={...mate,teammate:{...mate.teammate!,...evidence}}
    await look()
    await expect(row).toHaveText('Devin BotUnconfirmed0%')
  }
  snapshot.accounts![1]={...mate,teammate:{...mate.teammate!,seen_at:now-8*hour}}
  await look()
  await expect(row).toHaveText('Devin BotReported0%')
})
test('a row has the thread of the limit to watch, and below it that of one more for the whole account',async({page})=>{
  const {account}=await open(page)
  const threads=(name:string)=>account(name).locator('.strand').evaluateAll(all=>all.map(e=>{
    const left=e.querySelector('i')
    return [left?Math.round(100*left.getBoundingClientRect().width/e.getBoundingClientRect().width):0,e.getBoundingClientRect().height]
  }))
  // The week of one model is only in the tooltip.
  expect(await threads('Claude subscription')).toEqual([[54,3],[82,2]])
  expect(await threads('Codex subscription')).toEqual([[31,3]])
  // Nobody knows how much of its 24 hours is left, or anything of Grok.
  expect(await threads('Claude Duet')).toEqual([[74,3]])
  expect(await threads('Grok subscription')).toEqual([[0,3]])
  expect(await threads('OpenAI Dot')).toEqual([])
})

test('a count of the sidebar has its word, and in a narrow one stands alone',async({page})=>{
  const {rail}=await open(page,{busy:'claude'})
  const live=rail.getByRole('button',{name:'Live',exact:true}),badge=live.locator('.badge')
  await expect(badge).toHaveText(/^\d+ at work$/)
  const seen=()=>badge.evaluate(b=>{const r=b.getBoundingClientRect(),[n,word]=[...b.children].map(e=>[...e.getClientRects()].at(-1)!)
    return [n.top>=r.top-1&&n.right<=r.right+1,word.top<r.bottom-2]})
  expect(await seen()).toEqual([true,true])
  await page.evaluate(()=>document.querySelector<HTMLElement>('.shell')!.style.setProperty('--rail','150px'))
  expect(await seen()).toEqual([true,false])
  // Folded, the number stays at its mark.
  await page.keyboard.press('Meta+b')
  await expect.poll(()=>badge.evaluate(b=>(b as HTMLElement).innerText)).toMatch(/^\d+$/)
})

test('what Spool may use of an account is in its tooltip, and in its row unless that is everything',async({page})=>{
  await page.setViewportSize({width:1372,height:877})
  const accounts=[
    {...claude,may_use:{how:'share' as const,percent:80,own:true,says:'Up to 80%'}},
    {...codex,may_use:{how:'all' as const,own:false,says:'Everything'}},
    {...antigravity,may_use:{how:'leftover' as const,own:true,says:'Only what would be lost, nothing now'}},
    {...devin,may_use:{how:'share' as const,percent:50,own:true,says:'Up to 50%, until 6:00 PM'}},
    here,
  ]
  const {pool,account,tip,errors}=await open(page,{accounts})
  // Everything is the usual case, so the row stays as it was. A share or leftovers has its short word under the name.
  await expect(account('Claude subscription')).toHaveText('Claude54%3dUp to 80%')
  await expect(account('Codex subscription')).toHaveText('Codex31%4d')
  await expect(account('Codex subscription')).not.toContainText('Everything')
  await expect(account('Antigravity')).toHaveText('Antigravity1.8%4dOnly leftovers')
  await expect(account('Devin')).toHaveText('Devin78%5dUp to 50%')
  await expect(account('Claude subscription')).toHaveAccessibleName(/Up to 80%/)
  await expect(account('Codex subscription')).not.toHaveAccessibleName(/Everything/)
  expect(await cutOff(pool.locator('.account>:not(.threads,:first-child)'))).toEqual([])
  await account('Claude subscription').hover()
  await expect(tip).toContainText('Up to 80%')
  await shot(page,'may-use-share')
  await account('Antigravity').hover()
  await expect(tip).toContainText('Only what would be lost, nothing now')
  await shot(page,'may-use-leftover')
  await account('Codex subscription').hover()
  await expect(tip).toContainText('Everything')
  await account('Devin').hover()
  await expect(tip).toContainText('Up to 50%, until 6:00 PM')
  // The narrow sidebar keeps the short word whole. The smallest window does too, once the sidebar stays open.
  await page.evaluate(()=>document.querySelector<HTMLElement>('.shell')!.style.setProperty('--rail','180px'))
  await expect(account('Claude subscription')).toContainText('Up to 80%')
  await expect(account('Antigravity')).toContainText('Only leftovers')
  expect(await cutOff(pool.locator('.account>.may'))).toEqual([])
  await shot(page,'may-use-narrow')
  const smallPage=await page.context().newPage()
  await smallPage.setViewportSize({width:790,height:580})
  const small=await open(smallPage,{accounts,layout:{version:2,rail:'open'}})
  await expect(small.account('Claude subscription')).toContainText('Up to 80%')
  await expect(small.account('Antigravity')).toContainText('Only leftovers')
  await expect(small.account('Codex subscription')).not.toContainText('Everything')
  expect(await cutOff(small.pool.locator('.account>.may'))).toEqual([])
  await small.account('Claude subscription').hover()
  await expect(small.tip).toContainText('Up to 80%')
  await shot(smallPage,'may-use-small')
  const folded=await open(await page.context().newPage(),{accounts,layout:{version:2,rail:'mini'}})
  await expect(folded.account('Claude subscription')).toHaveText('')
  await folded.account('Claude subscription').hover()
  await expect(folded.tip).toContainText('Up to 80%')
  const signed=await open(await page.context().newPage(),{accounts:[{...codex,state:'signed_out',fix:'sign_in',may_use:{how:'share',percent:80,own:true,says:'Up to 80%'}}],workers:{codex:{signed_out:true}},layout:{version:2,rail:'open'}})
  await expect(signed.account('Codex subscription')).toHaveText('Codex31%Sign inUp to 80%')
  await expect(signed.account('Codex subscription').locator('em')).toHaveText('Sign in')
  expect(errors).toEqual([])
  expect(small.errors).toEqual([])
  expect(folded.errors).toEqual([])
  expect(signed.errors).toEqual([])
})

test('a tooltip beside the sidebar says all there is to know',async({page})=>{
  await page.setViewportSize({width:1280,height:1000})
  const {rail,account,tip,snapshot,look}=await open(page,{busy:'claude'})
  snapshot.windows={...snapshot.windows,
    'claude-short':observedForecast(claude.limits[0],{sure:true,left_bps:7500,low_bps:7500,high_bps:7500,bps_per_hour:200}),
    'claude-week':observedForecast(claude.limits[1],{sure:true,left_bps:2500,low_bps:2500,high_bps:2500,bps_per_hour:40}),
    'codex-primary':observedForecast(codex.limits[0],{sure:true,left_bps:0,low_bps:0,high_bps:0,bps_per_hour:100,used_up_at:codex.limits[0].runs_out_at})}
  await look()
  await account('Claude subscription').hover()
  for(const words of ['Subscription from Anthropic, through Claude Code','5 hours82% left','Resets at 10:12 PM, in 3h 12m. At this window’s pace it lasts until then.','Weekly54% left','Resets Friday 6:00 PM, in 2d 23h.',
    'Fable weeklyused up','Only for Fable 5.2 medium.','Read just now.','There is a free reset. It can be used until December 24, 7:00 PM.','Opus 5.6 high works on parser-42','Fable 5.2 medium ready','Claude Duet draws from it too, once its own credit is used up.'])
    await expect(tip).toContainText(words)
  await expect(account('Claude subscription')).toHaveAccessibleDescription(/82% left/)
  await shot(page,'tooltip-claude')
  const side=await box(rail),it=await box(tip)
  expect(it.x).toBeGreaterThanOrEqual(side.x+side.width-12)
  // The next one does not wait.
  await account('Codex subscription').hover()
  await expect(tip).toContainText('At this window’s pace it runs out Wednesday 11:00 PM, in 1d 4h.')
  await account('Claude Duet').hover()
  await expect(tip).toContainText('Persistent agent from Anthropic')
  // How it is read stands there once, not with each limit.
  await expect(tip).toContainText('Resets Friday 6:00 PM, in 2d 23h. Dollar amount unconfirmed. Read 21h ago. Spool reads it on Claude’s usage page')
  await expect(tip).toContainText('The offer ends on January 8, 2027.')
  await shot(page,'tooltip-duet')
  const low=await box(tip)
  expect(low.y+low.height).toBeLessThanOrEqual(1000)
  await page.keyboard.press('Escape')
  await expect(tip).toHaveCount(0)
})

for(const [width,height] of [[320,548],[585,430]])test('the full account tip fits beside the folded pool at '+width+' pixels',async({page})=>{
  await page.setViewportSize({width,height})
  const {rail,pool,account,tip,errors}=await open(page,{accounts:[claude,codex,devin,credit],layout:{version:2,rail:'mini'}})
  const row=account('Claude subscription'),next=account('Codex subscription')
  const fits=async()=>{
    await expect(tip).toContainText('Claude Duet draws from it too')
    await expect(row).toHaveAccessibleDescription(/82% left.*54% left.*used up.*Claude Duet draws from it too/)
    const side=await box(rail),card=await box(page.locator('.tip'))
    expect(card.x).toBeGreaterThanOrEqual(side.x+side.width)
    expect(Math.min(card.y,width-card.x-card.width,height-card.y-card.height)).toBeGreaterThanOrEqual(7.5)
    expect(await tip.evaluate(e=>e.scrollWidth<=e.clientWidth&&e.scrollHeight<=e.clientHeight)).toBe(true)
  }
  await row.hover()
  await fits()
  await page.keyboard.press('Escape')
  await pool.getByRole('button',{name:'Arrange the resource pool'}).focus()
  await page.keyboard.press('Tab')
  await expect(row).toBeFocused()
  await fits()
  await page.keyboard.press('ArrowDown')
  await expect(next).toBeFocused()
  await expect(next).toBeInViewport({ratio:.99})
  await expect(tip).toContainText('Codex subscription')
  await page.keyboard.press('Escape')
  await expect(tip).toHaveCount(0)
  expect(errors).toEqual([])
})

test('the rest of a long account tip can be read without leaving its row',async({page})=>{
  await page.setViewportSize({width:320,height:430})
  const long={...claude,about:(claude.about+' ').repeat(4)+'Last detail.'}
  const {pool,account,tip}=await open(page,{accounts:[long,codex,devin,credit],layout:{version:2,rail:'mini'}})
  const row=account('Claude subscription')
  await pool.getByRole('button',{name:'Arrange the resource pool'}).focus()
  await page.keyboard.press('Tab')
  await expect(row).toHaveAccessibleDescription(/82% left.*Last detail\./)
  await expect(tip).toBeInViewport({ratio:.99})
  const end=tip.getByText(/Last detail\./)
  await page.keyboard.press('PageDown')
  await expect(end).toBeInViewport({ratio:.99})
  await expect(row).toBeFocused()
  await page.keyboard.press('PageUp')
  await expect(tip.locator('header')).toBeInViewport({ratio:.99})
  await page.keyboard.press('Escape')
  await expect(tip).toHaveCount(0)
  await expect(row).toBeFocused()
})

test('the keyboard and a finger open the same tooltip',async({page})=>{
  await page.setViewportSize({width:1280,height:860})
  const {pool,account,tip}=await open(page)
  // One stop for all accounts. The arrows go from one to the next.
  await pool.getByRole('button',{name:'Subscriptions'}).focus()
  await page.keyboard.press('Tab')
  await expect(account('Claude subscription')).toBeFocused()
  await expect(tip).toContainText('Claude subscription')
  await page.keyboard.press('ArrowDown')
  await expect(account('Codex subscription')).toBeFocused()
  await expect(tip).toContainText('Codex subscription')
  await page.keyboard.press('Tab')
  await expect(tip.filter({hasText:'subscription'})).toHaveCount(0)
  await expect(pool.locator('.account:focus')).toHaveCount(0)
  // A finger that stays opens it, and is no click on what is below.
  const touch=(type:string)=>account('Devin').dispatchEvent(type,{pointerType:'touch',bubbles:true})
  await touch('pointerdown')
  await expect(tip).toContainText('Devin')
  await touch('pointerup');await account('Devin').dispatchEvent('click')
  await expect(page.getByRole('heading',{name:'Fleet map'})).toBeVisible()
  await expect(tip).toBeVisible()
})

/** A local worker and its model, as the engine names it. */
const local=(id:string,name:string,more='',off=false):Record<string,Partial<Worker>>=>({[id]:{kind:'local_api',provider:'ollama',billing:'local',off,uses:{...uses(name,more,'command'),mark:'qwen'}}})
const gib=2**30

test('this computer is one with the models of its workers that are on',()=>{
  const at=(workers:Record<string,Partial<Worker>>,more:Partial<Account>={})=>{
    const a={...here,workers:Object.keys(workers),...more},models=modelsOf({workers} as unknown as Snapshot,a)
    return [modelHere(a,models),models.map(m=>[m.words,m.disk,m.memory])]
  }
  const one=local('qwen','Qwen 4 35B'),two={...one,...local('gemma','Gemma 12B')}
  const sizes={qwen:{disk_bytes:37e9,memory_bytes:41e9},gemma:{disk_bytes:5e9}}
  expect(at(one,{sizes})).toEqual([{name:'Qwen 4 35B',word:'here'},[['Qwen 4 35B',37e9,41e9]]])
  // Only the job decides between two, so the row names none. The tooltip has both.
  expect(at(two,{sizes})).toEqual([{name:'This computer',word:'2 models'},[['Qwen 4 35B',37e9,41e9],['Gemma 12B',5e9,undefined]]])
  // One that is off gets no job, and two places for one model are one model.
  expect(at({...one,...local('gemma','Gemma 12B','',true)})[0]).toEqual({name:'Qwen 4 35B',word:'here'})
  expect(at({...one,again:one.qwen})[0]).toEqual({name:'Qwen 4 35B',word:'here'})
  // Nobody knows a model, or it is another computer: the row keeps its name.
  expect(at(local('qwen','Qwen 4 35B','',true))).toEqual([undefined,[]])
  expect(at({qwen:{uses:runs.grok.uses}})).toEqual([undefined,[]])
  expect(at(one,{name:'studio'})).toEqual([undefined,[['Qwen 4 35B',undefined,undefined]]])
  expect(at(one,{kind:'Subscription'})).toEqual([undefined,[]])
})

test('this computer names the model that it would use, and its tooltip says what that takes',async({page})=>{
  await page.setViewportSize({width:1372,height:877})
  const mine:Account={...here,state:'unchecked',workers:['local-qwen'],groups:['local'],sizes:{'local-qwen':{disk_bytes:37*gib,memory_bytes:41.5*gib}},
    cost:{says:'A job keeps the computer busy for about 15 min, from 13 jobs. Its model server held 44.6 GB of memory. The model takes 39.7 GB on disk.',jobs:13,seconds_per_job:900}}
  const {pool,account,tip,snapshot,look,errors}=await open(page,{accounts:[claude,mine],workers:local('local-qwen','Qwen 4 35B')})
  const row=account('This computer')
  await expect(row).toHaveText('Qwen 4 35Bhere')
  await expect(row).toHaveAccessibleName('This computer, not checked yet, uses Qwen 4 35B')
  expect(await cutOff(pool.locator('.account>:not(.threads,:first-child)'))).toEqual([])
  await row.hover()
  await expect(tip).toContainText('This computerLocal model')
  await expect(tip.getByRole('heading')).toHaveText('Qwen 4 35B37 GiB on the disk')
  await expect(tip).toContainText('41.5 GiB of memory while it runs.')
  await expect(tip).toContainText('A job keeps it busy for about 15m, from 13 jobs.')
  // Its sizes stand there once.
  await expect(tip).not.toContainText('44.6 GB')
  await shot(page,'this-computer')
  // Before a shift looked, and before it ran a job.
  Object.assign(mine,{sizes:undefined,cost:{says:'How long a job keeps the computer busy is not known yet. How much memory and disk its model takes is not known.'}})
  snapshot.accounts=[claude,{...mine}]
  await look()
  await expect(tip).toContainText('What it takes on the disk and in memory is not known. A shift looks for that.')
  await expect(tip.getByRole('heading')).toHaveText('Qwen 4 35B')
  await expect(tip).not.toContainText('busy')
  // With several, the job decides.
  Object.assign(snapshot.workers,{'local-gemma':{...snapshot.workers['local-qwen'],...local('local-gemma','Gemma 12B')['local-gemma']}})
  snapshot.accounts=[claude,{...mine,workers:['local-gemma','local-qwen'],sizes:{'local-gemma':{disk_bytes:5*gib}}}]
  await look()
  await expect(row).toHaveText('This computer2 models')
  await expect(tip.getByRole('heading')).toHaveText(['Gemma 12B5 GiB on the disk','Qwen 4 35B'])
  await expect(tip).toContainText('How much memory it takes is not known.')
  expect(errors).toEqual([])
})

test('a dot has no limit to show, and says what counts against a limit and what does not',async({page})=>{
  await page.setViewportSize({width:1280,height:860})
  const dot:Account={id:'chatgpt-dot',name:'OpenAI Dot',kind:'Persistent agent',maker:'OpenAI',mark:'chatgpt-dot',state:'no_limit',groups:['dot'],workers:[],limits:[],
    about:'Talking to it takes nothing from the limits of ChatGPT.',cost:{says:'How much a task takes is not known.'}}
  const cost={says:'A job takes at most about 0.12% of Claude\'s week, from 40 jobs.',jobs:40}
  const {pool,account,tip}=await open(page,{accounts:[{...claude,cost},duet,dot,...never]})
  await expect(headings(pool)).toHaveText(['Subscriptionsleftresets','Persistent agentsleft','Organizations'])
  await expect(account('OpenAI Dot')).toHaveText('Dot∞')
  await expect(account('OpenAI Dot')).toHaveAccessibleName('OpenAI Dot, no limit for conversations')
  await account('OpenAI Dot').hover()
  await expect(tip).toContainText('Persistent agent from OpenAI')
  await expect(tip).toContainText('takes nothing from the limits of ChatGPT')
  await expect(tip).not.toContainText('not known')
  await shot(page,'tooltip-dot')
  await account('Claude subscription').hover()
  await expect(tip).toContainText('A job takes at most about 0.12% of Claude’s week, from 40 jobs.')
  await shot(page,'tooltip-cost')
})

test('what has no number says why, and one click does what helps',async({page})=>{
  await page.setViewportSize({width:1280,height:1000})
  const {pool,account,tip}=await open(page,{accounts:[{...claude,state:'unread',limits:claude.limits.map(({id,name,tightest})=>({...unread(id,name),tightest,help:undefined}))},{...codex,state:'signed_out',fix:'sign_in'},...never],
    workers:{codex:{signed_out:true}}})
  await expect(account('Claude subscription')).toHaveText('Claudenot read')
  // What is known stays beside what helps.
  await expect(account('Codex subscription')).toHaveText('Codex31%Sign in')
  expect(await cutOff(pool.locator('.account>:not(.threads,:first-child)'))).toEqual([])
  // What was never read keeps its place.
  expect(await order(pool)).toEqual(['claude','codex','grok','glm','openai'])
  await account('Codex subscription').hover()
  await expect(tip).toContainText('It needs a sign-in. Run codex login on this computer.')
  await shot(page,'signed-out')
  await account('Codex subscription').click()
  await expect(page.getByRole('dialog')).toContainText('codex login')
  await page.keyboard.press('Escape')
  await expect(account('GLM Lite')).toHaveText('GLM LiteConnect')
  await account('GLM Lite').hover()
  await expect(tip).toContainText('Its terms allow only supported tools such as that.')
  await expect(account('Grok subscription')).toHaveText('GrokConnect')
  await account('Grok subscription').click()
  await expect(page.getByRole('button',{name:'Grok',exact:true})).toHaveAttribute('aria-pressed','true')
})

test('a plan with a key of its own is connected in one dialog, which shows what is left',async({page})=>{
  const {account,calls,snapshot,errors}=await open(page,{accounts:[claude,...structuredClone(never)]})
  const row=account('GLM Lite'),dialog=page.getByRole('dialog',{name:'Connect GLM Lite'})
  await row.click()
  await expect(dialog).toContainText('Your plan gives you a key of its own. Copy it there')
  await shot(page,'connect')
  await dialog.getByRole('button',{name:'Open Z.ai'}).click()
  await dialog.getByLabel('Paste it here').fill('made-up-value')
  await dialog.getByRole('button',{name:'Connect',exact:true}).click()
  // Nothing could be read with it, so the field is there again, and empty.
  await expect(dialog.getByRole('alert')).toContainText('could not read what is left of the plan')
  await expect(dialog.getByLabel('Paste it here')).toHaveValue('')
  expect(calls).toEqual([{op:'openPage',page:'glm'},{op:'keyAdd',name:'ZAI_CODING_PLAN_KEY',hosts:['api.z.ai'],open:false,secret:'made-up-value'}])
  Object.assign(snapshot.accounts!.find(a=>a.id==='glm')!,{state:'ready',needs_key:undefined,fix:undefined,note:undefined,
    limits:[limit('glm-short','5 hours',100,5*hour),{...limit('glm-week','Weekly',98,6*day),tightest:true}]})
  await dialog.getByLabel('Paste it here').fill('the-right-value')
  await page.keyboard.press('Enter')
  await expect(dialog).toContainText('It is connected.')
  await expect(dialog).toContainText('98% left, resets in 6d')
  await shot(page,'connected')
  await dialog.getByRole('button',{name:'Done'}).click()
  await expect(row).toHaveText('GLM Lite98%6d')
  expect(errors).toEqual([])
})

test('what is left of a credit is entered once, and a new key leads there',async({page})=>{
  const {account,calls}=await open(page,{accounts:[claude,...never.map(a=>a.id==='openai'?{...a,state:'needs_key',needs_key:'OPENAI_API_KEY',fix:'key' as const}:a)]})
  await account('OpenAI organization').click()
  await page.getByLabel('Paste it here').fill('made-up-value')
  await page.keyboard.press('Enter')
  const dialog=page.getByRole('dialog',{name:'Credit of OpenAI organization'})
  await dialog.getByRole('button',{name:'Open its billing page'}).click()
  await dialog.getByLabel('Dollars left').fill('-0.54')
  await dialog.getByLabel('Dollars at first').fill('300')
  await dialog.getByLabel('Ends on').fill('2027-01-20')
  await dialog.getByLabel(/^A new one comes/).check()
  await dialog.getByLabel(/^Dollars of the next one/).fill('400')
  await dialog.getByLabel(/^The page says that calls are blocked/).check()
  await dialog.getByLabel('Opens again on').fill('2027-01-01')
  await shot(page,'credit-form')
  await dialog.getByRole('button',{name:'Save'}).click()
  await expect(dialog).toHaveCount(0)
  expect(calls.slice(1)).toEqual([{op:'openPage',page:'openaiCredit'},
    {op:'credit',window:'openai-grant',left:-.54,of:300,ends:'2027-01-20',monthly:true,next:400,blockedUntil:'2027-01-01',because:'its own spending limit'}])
})

const consoleAccount:Account={...credit,state:'unread',fix:'credit',workers:['claude-console'],limits:[unread('anthropic-grant','Credit')]}
const consoleWorkers={ 'claude-console':{provider:'claude-console'} }

test('Anthropic Connect offers sign-in setup before the key and leaves both paths usable',async({page})=>{
  const pending:Account={...consoleAccount,workers:['anthropic'],state:'needs_key',fix:'key',needs_key:'ANTHROPIC_API_KEY'}
  const {account,calls}=await open(page,{accounts:[pending]})
  const dialog=page.getByRole('dialog',{name:'Connect Anthropic organization'})
  await account(pending.name).click()
  await expect(dialog.getByText(/^Sign in to the Claude Console/)).toBeVisible()
  await expect(dialog.getByLabel('Paste it here')).toHaveCount(0)
  await shot(page,'console-setup')
  await dialog.getByRole('button',{name:'Use a key'}).click()
  await expect(dialog.getByLabel('Paste it here')).toBeVisible()
  expect(calls).toEqual([])
  await page.keyboard.press('Escape')
  await account(pending.name).click()
  await dialog.getByLabel('Exact Claude model').fill('claude-sonnet-5-6')
  await dialog.getByRole('button',{name:'Prepare sign-in'}).click()
  await expect(page.getByText(/Review the pool change/)).toBeVisible()
  expect(calls).toEqual([{op:'prepareConsole',model:'claude-sonnet-5-6'}])
})

test('a local Console sign-in leads to the existing Anthropic credit form',async({page})=>{
  const {account,calls}=await open(page,{accounts:[consoleAccount],workers:consoleWorkers})
  await account(consoleAccount.name).click()
  await shot(page,'console-sign-in')
  await page.getByRole('button',{name:'Sign in',exact:true}).click()
  const dialog=page.getByRole('dialog',{name:'Credit of Anthropic organization'})
  await expect(dialog.getByLabel('Dollars left')).toBeVisible()
  await shot(page,'console-credit')
  expect(calls).toEqual([{op:'signInConsole'}])
})

test('a failed Console sign-in stays in Connect and does not ask for credit',async({page})=>{
  const {account,calls}=await open(page,{accounts:[{...consoleAccount,state:'signed_out',fix:'sign_in'}],workers:consoleWorkers,
    consoleError:'The sign-in was not finished'})
  await account(consoleAccount.name).click()
  const dialog=page.getByRole('dialog',{name:'Connect Anthropic organization'})
  await dialog.getByRole('button',{name:'Sign in',exact:true}).click()
  await expect(dialog.getByRole('alert')).toContainText('The sign-in was not finished')
  await expect(dialog.getByRole('button',{name:'Sign in',exact:true})).toBeEnabled()
  await expect(page.getByRole('dialog',{name:'Credit of Anthropic organization'})).toHaveCount(0)
  expect(calls).toEqual([{op:'signInConsole'}])
})

test('while a sign-in waits in its terminal, everything else can go on',async({page})=>{
  let done=()=>{}
  const {account,calls,rail}=await open(page,{accounts:[consoleAccount],workers:consoleWorkers,signIn:new Promise<void>(ok=>{done=ok})})
  await account(consoleAccount.name).click()
  const dialog=page.getByRole('dialog')
  await dialog.getByRole('button',{name:'Sign in',exact:true}).click()
  await expect(dialog.getByRole('status')).toHaveText('Signing in')
  await expect(dialog.locator('button.primary')).toBeDisabled()
  await page.keyboard.press('Escape')
  await rail.getByRole('button',{name:'Work',exact:true}).click()
  await page.getByRole('button',{name:'Pause new work'}).click()
  await expect(page.getByText('New work is paused. Jobs at work go on.')).toBeVisible()
  expect(calls).toEqual([{op:'signInConsole'},{op:'control',action:'pause'}])
  // Whoever went on elsewhere is told, and nothing opens in front of them.
  done()
  await expect(page.getByText('Signed in to Claude Console.')).toBeVisible()
  await expect(dialog).toHaveCount(0)
})

test('the key of an organization that pays by use asks for no credit',async({page})=>{
  const own:Limit={id:'own',name:'Your limit for Spool',state:'current',percent_left:100,units:50,units_left:50,counted_by_spool:true,tightest:true}
  for(const limits of [[],[own]]){
    const {account,calls,errors}=await open(await page.context().newPage(),{accounts:[claude,{...openai,state:'needs_key',needs_key:'OPENAI_API_KEY',fix:'key',limits}]})
    const row=account('OpenAI organization'),dialog=row.page().getByRole('dialog',{name:'Connect OpenAI organization'})
    await row.click()
    await dialog.getByLabel('Paste it here').fill('made-up-value')
    await dialog.getByLabel('Paste it here').press('Enter')
    await expect(dialog).toContainText('Spool keeps the key. The next call shows whether it works.')
    await dialog.getByRole('button',{name:'Done'}).click()
    await expect(row.page().getByRole('dialog')).toHaveCount(0)
    expect(calls.map(call=>call.op)).toEqual(['keyAdd'])
    expect(errors).toEqual([])
  }
})

test('a recorded monthly credit is an expectation in UTC, separate from the current balance',async({page})=>{
  const next=Date.UTC(2027,0,1)/1000
  const l:Limit={...credit.limits[0],dollars_left:62,dollars:100,monthly:true,ends_at:next,next_at:next,next_dollars:400}
  const {account,tip,snapshot,look}=await open(page,{accounts:[{...credit,limits:[l]}]})
  const row=account('Anthropic organization')
  await expect(row).toHaveText('Anthropic$62.0016d')
  await row.hover()
  await expect(tip).toContainText('A separate $400 credit is expected on January 1, 2027 (UTC).')
  await expect(row).not.toHaveAccessibleName(/400/)
  snapshot.accounts![0].limits=[{...l,next_dollars:undefined}]
  await look()
  await expect(tip).not.toContainText('expected on')
  await expect(tip).toContainText('$62 (62%) left')
})

test('a credit with nothing left asks for the next one and for no end',async({page})=>{
  const empty={...credit,state:'used_up',fix:'credit',limits:[{...credit.limits[0],state:'used_up',percent_left:0,dollars_left:0,dollars:200,ends_at:undefined}]} as Account
  // At this moment it is still December in America.
  const soon={...empty,id:'second',name:'Second',limits:[{...empty.limits[0],next_at:Date.UTC(2027,0,1)/1000,next_dollars:400}]}
  const {account,tip,calls}=await open(page,{accounts:[claude,empty,soon]})
  await expect(account('Anthropic organization')).toHaveText('Anthropicused up')
  await expect(account('Second')).toHaveText('Second$400 in Jan')
  await expect(account('Second')).toHaveAccessibleName('Second, Credit used up, next $400 in January. Enter what is left')
  expect(await cutOff(account('Second').locator('b,em'))).toEqual([])
  await account('Second').hover()
  await expect(tip).toContainText('Creditused up, next $400 in January')
  await shot(page,'credit-next')
  await account('Anthropic organization').click()
  const dialog=page.getByRole('dialog',{name:'Credit of Anthropic organization'}),save=dialog.getByRole('button',{name:'Save'}),end=dialog.getByLabel('Ends on')
  await dialog.getByLabel('Dollars left').fill('5')
  await save.click()
  expect(calls).toEqual([])
  await expect(end).toHaveJSProperty('required',true)
  await dialog.getByLabel('Dollars left').fill('0')
  await expect(end).toHaveJSProperty('required',false)
  await save.click()
  await expect(dialog).toHaveCount(0)
  expect(calls).toEqual([{op:'credit',window:'anthropic-grant',left:0,of:200,monthly:false}])
})

test('nothing was read yet, and every account stands where it belongs',async({page})=>{
  await page.setViewportSize({width:1280,height:860})
  const blank=[claude,codex,...more].map(a=>({...a,state:'unread',fix:'refresh',limits:[unread('x','Weekly')]}) as Account)
  const {pool,account}=await open(page,{accounts:[...blank,here]})
  await expect(headings(pool)).toHaveText(['Subscriptions','Local models'])
  await expect(account('Claude subscription')).toHaveText('ClaudeRead now')
  await shot(page,'nothing-read')
})

for(const [width,height] of [[1280,700],[790,580]])test('in a low window the pool scrolls where one can see it, says how many are out of sight, and everything else stays, '+width+' pixels wide',async({page})=>{
  await page.setViewportSize({width,height})
  const {rail,pool,account}=await open(page,{accounts:full,busy:'claude',layout:{version:2,rail:'open'}})
  const stays=[...['Home','Live','Work','Resources','Insights','Customize','Settings'].map(name=>rail.getByRole('button',{name:new RegExp('^'+name)}).first()),rail.locator('.modeButton')]
  for(const it of stays){
    const {y,height:high}=await box(it)
    expect(y).toBeGreaterThanOrEqual(0);expect(y+high).toBeLessThanOrEqual(height)
  }
  expect(await rail.evaluate(e=>e.scrollHeight<=e.clientHeight)).toBe(true)
  const list=pool.locator('.poolList'),more=pool.locator('.poolMore'),out=()=>list.evaluate(e=>{
    const end=e.getBoundingClientRect().bottom
    return [...e.querySelectorAll('.account')].filter(row=>row.getBoundingClientRect().bottom>end+2).length
  })
  expect(await out()).toBeGreaterThan(0)
  await expect(more).toHaveText(await out()+' more below')
  // Its bar has a place of its own and is always there, so the rows are as wide as with room for all. Chrome hides every bar in a test.
  expect(await list.evaluate(e=>[getComputedStyle(e).overflowY,getComputedStyle(e,'::-webkit-scrollbar').width])).toEqual(['scroll','4px'])
  const wide=await list.evaluate(e=>e.clientWidth)
  await shot(page,'low-'+width)
  await expect(account('This computer')).not.toBeInViewport()
  await expect(async()=>{
    if(/below/.test(await more.innerText()))await more.click()
    await expect(more).toHaveText(/^[0-9]+ more above$/,{timeout:900})
  }).toPass()
  await expect(account('This computer')).toBeInViewport({ratio:.99})
  await expect(async()=>{
    if(/above/.test(await more.innerText()))await more.click()
    await expect(more).toHaveText(/^[0-9]+ more below$/,{timeout:900})
  }).toPass()
  // The arrow keys bring a row into sight.
  await account('Claude subscription').focus()
  await page.keyboard.press('End')
  await expect(account('This computer')).toBeInViewport({ratio:.99})
  // With room for all of it there is nothing to say, also where the line itself took the last of it.
  const needs=await list.evaluate(e=>e.scrollHeight-e.clientHeight)-28
  for(const high of [height+needs+1,1100]){
    await page.setViewportSize({width,height:high})
    await expect(more).toHaveCount(0)
    expect(await list.evaluate(e=>e.scrollHeight<=e.clientHeight)).toBe(true)
  }
  expect(await list.evaluate(e=>e.clientWidth)).toBe(wide)
})

test('the pool is arranged from its menu, and stays so',async({page})=>{
  await page.setViewportSize({width:1280,height:1400})
  const {pool,account}=await open(page,{layout:{version:2,rail:'open'}})
  await expect(headings(pool)).toHaveCount(4)
  const arrange=pool.getByRole('button',{name:'Arrange the resource pool'}),menu=pool.getByRole('group',{name:'Arrange the resource pool'})
  const press=(name:string)=>menu.getByRole('button',{name,exact:true}).click()
  await arrange.click()
  await press('Maker')
  await expect(headings(pool).filter({hasNotText:/pool/})).toHaveText(['Anthropicleftresets','OpenAI','xAI','Cognition','Google','Z.ai','Your computers'])
  await press('Hide Devin')
  await expect(account('Devin')).toHaveCount(0)
  await press('Show Devin');await press('Hide Antigravity')
  await press('Used');await press('Ends first')
  await shot(page,'arranging')
  // In each group stands first what ends or runs out next. What nobody knows comes last.
  expect((await order(pool)).slice(0,3)).toEqual(['claude','claude-duet','anthropic'])
  await press('Kind')
  expect((await order(pool)).slice(0,5)).toEqual(['claude','codex','devin','grok','glm'])
  await page.keyboard.press('Escape')
  await expect(menu).toHaveCount(0)
  await expect(arrange).toBeFocused()
  await expect(account('Claude subscription')).toHaveText('Claude46%3d')
  await expect(account('Anthropic organization')).toHaveText('Anthropic38%12d')
  const before=await order(pool)
  await page.reload()
  await expect(account('Claude subscription')).toHaveText('Claude46%3d')
  expect(await order(pool)).toEqual(before)
  expect(before).not.toContain('antigravity')
})

test('accounts move with the pointer and with Alt and an arrow',async({page})=>{
  await page.setViewportSize({width:1280,height:1400})
  const {pool,account}=await open(page)
  const plans=async()=>(await order(pool)).slice(0,4)
  expect(await plans()).toEqual(['claude','codex','grok','devin'])
  await account('Claude subscription').focus()
  await page.keyboard.press('Alt+ArrowDown')
  await expect.poll(plans).toEqual(['codex','claude','grok','devin'])
  await expect(account('Claude subscription')).toBeFocused()
  await account('Devin').dragTo(account('Codex subscription'),{targetPosition:{x:20,y:8}})
  await expect.poll(plans).toEqual(['devin','codex','claude','grok'])
  await page.reload()
  await expect.poll(plans).toEqual(['devin','codex','claude','grok'])
  // Who moves one by hand wants an order of their own.
  await pool.getByRole('button',{name:'Arrange the resource pool'}).click()
  await pool.getByRole('button',{name:'Ends first'}).click()
  await expect.poll(plans).toEqual(['antigravity','claude','codex','devin'])
  await pool.getByRole('button',{name:'Move Codex subscription up'}).click()
  await expect(pool.getByRole('button',{name:'As below'})).toHaveAttribute('aria-pressed','true')
  await expect.poll(plans).toEqual(['antigravity','codex','claude','devin'])
})

for(const [width,height] of [[320,548],[585,600],[790,617]])test('the folded pool shows a whole ring after keyboard and pointer steps at '+width+' pixels',async({page})=>{
  await page.setViewportSize({width,height})
  const {pool,account,tip,errors}=await open(page,{accounts:[codex,devin,credit],layout:{version:2,rail:'mini'}})
  const first=account('Codex subscription'),next=account('Devin'),last=account('Anthropic organization')
  const whole=async(row:Locator)=>{
    await expect(row.locator('.ring')).toBeInViewport({ratio:.99})
    await expect(row).toBeInViewport({ratio:.99})
  }
  await pool.getByRole('button',{name:'Arrange the resource pool'}).focus()
  await page.keyboard.press('Tab')
  await expect(first).toBeFocused()
  await page.keyboard.press('ArrowDown')
  await expect(next).toBeFocused()
  await whole(next)
  await expect(tip).toContainText('78% left')
  await page.keyboard.press('End')
  await whole(last)
  await page.keyboard.press('Home')
  await whole(first)
  await page.keyboard.press('Escape')
  const more=pool.locator('.poolMore')
  await more.click()
  await whole(next)
  await expect(first.locator('.ring')).not.toBeInViewport()
  await expect(last.locator('.ring')).not.toBeInViewport()
  await more.click()
  await whole(last)
  // Growing from two whole rows to three should retire the pager without another click.
  await page.setViewportSize({width,height:646})
  await whole(next)
  await whole(last)
  await page.setViewportSize({width,height:700})
  await expect(more).toHaveCount(0)
  await whole(first)
  await whole(last)
  expect(errors).toEqual([])
})

test('folded, each account is a ring around its mark, with the same tooltip',async({page})=>{
  await page.setViewportSize({width:1280,height:860})
  const {rail,pool,account,tip}=await open(page,{layout:{version:2,rail:'mini'},accounts:[claude,{...codex,state:'signed_out',fix:'sign_in'},duet,here,...never],workers:{codex:{signed_out:true}}})
  const rings=(name:string)=>account(name).locator('.left').evaluateAll(all=>all.map(e=>e.getAttribute('stroke-dasharray')))
  expect(await rings('Claude subscription')).toEqual(['54 100','82 100'])
  expect(await rings('Claude Duet')).toEqual(['74 100'])
  await expect(account('Codex subscription')).toHaveText('!')
  // Every mark stands in the middle of the sidebar.
  const side=await box(rail),middles=await pool.locator('.account .ring>:not(.ringThread,em)').evaluateAll(all=>all.map(e=>{const r=e.getBoundingClientRect();return (r.left+r.right)/2}))
  for(const x of middles)expect(Math.abs(x-side.x-side.width/2)).toBeLessThan(1.5)
  await account('Claude Duet').hover()
  await expect(tip).toContainText('Weekly credit74% left')
  await shot(page,'folded')
})

test('the pool closes to the one fact that matters, shows one line for each account or every limit, and stays so',async({page})=>{
  await page.setViewportSize({width:1372,height:877})
  const {rail,pool,account}=await open(page,{accounts:full})
  const less=pool.locator('.poolStep').last(),more=pool.getByRole('button',{name:'Show every limit'}),line=pool.locator('.poolFact'),fits=()=>cutOff(pool.locator('h2 b,h2 span,h3 button,h3 span,.account>:not(.threads,:first-child),.line>*'))
  const small=await box(pool)
  await less.click()
  // Who waits for the person comes before the plan that runs out first.
  await expect(line).toHaveText('Grok Botasks you')
  await expect(line).toHaveAccessibleName('Open the resource pool. Grok Bot, asks you')
  await expect(line).toBeFocused()
  await expect(pool.locator('.account,.poolMore,.poolList')).toHaveCount(0)
  expect((await box(pool)).height).toBe(28)
  await shot(page,'closed')
  expect(await fits()).toEqual([])
  await page.reload()
  await line.click()
  await expect(account('Claude subscription')).toHaveText('Claude54%3d')
  expect(await box(pool)).toEqual(small)
  await expect(more).toBeFocused()
  await more.click()
  await expect(account('Claude subscription')).toHaveText('Claude5 hours82%3hWeekly54%3dFable weekly0%3d')
  await expect(account('Codex subscription')).toHaveText('Codexout in 28hWeekly31%4d')
  await expect(account('OpenAI Dot')).toContainText(/ ago$/)
  await expect(pool.locator('.poolMore')).toContainText('more below')
  expect(await fits()).toEqual([])
  // It scrolls only once the window has no more height to give.
  const end=await box(pool)
  expect((await box(rail.locator('.railTools'))).y-end.y-end.height).toBeLessThanOrEqual(16)
  await shot(page,'every-limit')
  await page.reload()
  await expect(more).toHaveCount(0)
  await less.click()
  await expect(account('Claude subscription')).toHaveText('Claude54%3d')
  // Folded there are no words to open it with, so the rings stay.
  await less.click()
  await page.getByRole('button',{name:'Collapse sidebar'}).click()
  await expect(rail.locator('.account')).toHaveCount(full.length)
})

test('the sidebar gets wider and narrower at its edge, shows only icons when it is very narrow, and stays so',async({page})=>{
  await page.setViewportSize({width:1372,height:877})
  const long={...codex,name:'A subscription with a long name'}
  const {rail,pool,account}=await open(page,{accounts:[claude,long]})
  const edge=page.getByRole('separator',{name:'Resize sidebar'}),width=async()=>Math.round((await box(rail)).width)
  const drag=async(by:number)=>{
    const b=await box(edge)
    await page.mouse.move(b.x+4,600);await page.mouse.down();await page.mouse.move(b.x+4+by,600,{steps:6});await page.mouse.up()
  }
  const name=account('A subscription with a long name').locator('b'),start=await width()
  expect(await cutOff(name)).toHaveLength(1)
  await drag(110)
  expect(await width()).toBe(start+110)
  expect(await cutOff(name)).toEqual([])
  await shot(page,'wide')
  await page.reload()
  await expect(pool).toBeVisible()
  expect(await width()).toBe(start+110)
  await drag(900)
  expect(await width()).toBe(360)
  await edge.press('ArrowLeft')
  expect(await width()).toBe(344)
  // Between its least width and the icons it holds on, so that nobody folds it by accident.
  await drag(-190)
  expect(await width()).toBe(180)
  await expect(name).toBeVisible()
  await edge.press('ArrowLeft')
  expect(await width()).toBe(60)
  await edge.press('ArrowRight')
  expect(await width()).toBe(180)
  await drag(-120)
  expect(await width()).toBe(60)
  await expect(name).toHaveCount(0)
  await page.reload()
  await expect(pool).toBeVisible()
  expect(await width()).toBe(60)
  // It opens with the width it had.
  await page.getByRole('button',{name:'Expand sidebar'}).click()
  expect(await width()).toBe(180)
  await edge.dblclick()
  expect(await width()).toBe(start)
})

test('a limit of one model does not speak for the account',async({page})=>{
  const only=claude.limits.map(l=>l.only_for?{...l,runs_out_at:l.resets_at!-3600}:l)
  expect(only.some(l=>l.only_for&&l.percent_left===0)).toBe(true)
  const {pool,account}=await open(page,{layout:{version:2,pool:{shut:true,full:true}},accounts:[{...claude,limits:only}]})
  await expect(pool.locator('.poolFact')).toHaveText('Claude54% left')
  await pool.locator('.poolFact').click()
  await expect(account('Claude subscription').locator('.account>em,b+em')).toHaveCount(0)
})

test('each group closes on its own and says what matters in it',async({page})=>{
  const {pool,account}=await open(page,{accounts:full}),group=(name:string)=>pool.getByRole('button',{name,exact:true})
  await group('Subscriptions').click();await group('Persistent agents').click();await group('Organizations').click()
  await expect(headings(pool)).toHaveText(['Subscriptionsout in 2h','Persistent agentsasks you','Organizations2','Local models'])
  await expect(pool.locator('.account')).toHaveText(['Model "fast"ready'])
  await shot(page,'groups-closed')
  await page.reload()
  await expect(group('Subscriptions')).toHaveAttribute('aria-expanded','false')
  await group('Organizations').click()
  await expect(headings(pool).nth(2)).toHaveText('Organizationsleftends')
  // The arrow keys go from one row in sight to the next.
  await account('OpenAI organization').focus()
  await page.keyboard.press('ArrowDown');await page.keyboard.press('ArrowDown')
  await expect(account('This computer')).toBeFocused()
})

test('numbers that change move nothing',async({page})=>{
  await page.setViewportSize({width:1280,height:1400})
  const {pool,account,snapshot,look}=await open(page)
  const places=()=>pool.locator('.account,.account>:not(b)').evaluateAll(all=>all.map(e=>{const r=e.getBoundingClientRect();return [Math.round(r.right),Math.round(r.top),Math.round(r.bottom)]}))
  const before=await places()
  const [first]=snapshot.accounts!
  snapshot.accounts=[{...first,limits:first.limits.map((l,i)=>i===1?{...l,percent_left:9,resets_at:now+40*60}:l)},...snapshot.accounts!.slice(1)]
  await look()
  await expect(account('Claude subscription')).toHaveText('Claude9%40m')
  expect(await places()).toEqual(before)
})

test('without accounts there is a way to connect one, and an older engine has no pool',async({page})=>{
  const {pool}=await open(page,{accounts:[]})
  await expect(pool).toContainText('No account is connected yet.')
  await pool.getByRole('button',{name:'Connect one'}).click()
  await expect(page.getByRole('button',{name:'Connections',exact:true})).toHaveAttribute('aria-current','page')
  const older=await page.context().newPage(),next=await open(older,{accounts:null})
  await expect(next.rail.getByRole('button',{name:'Customize'})).toBeVisible()
  await expect(next.pool).toHaveCount(0)
  expect(next.errors).toEqual([])
})

for(const [busy,text] of [['codex','Codex subscriptionGPT-6.3-Astra extra high, fast'],['local','Local serverModel "fast"']])test('who works now has the name of the account, and below it the model in full: '+busy,async({page})=>{
  await page.setViewportSize({width:1280,height:1400})
  await open(page,{busy})
  const now=page.getByRole('region',{name:'Working now'}),label=now.locator('.agentLabel')
  await expect(label).toHaveText(text)
  expect(await cutOff(label.locator('b,small'))).toEqual([])
  await now.getByRole('button',{name:/Show its steps$/}).click()
  await expect(page.getByRole('dialog')).toContainText('parser-42')
})

test('who works now, on what and for how long are three columns, and nothing in them is cut off',async({page})=>{
  await page.setViewportSize({width:1280,height:1400})
  await open(page,{busy:['claude','antigravity','grok','devin-air','codex']})
  const now=page.getByRole('region',{name:'Working now'}),rows=now.locator('.nowCall')
  await expect(rows).toHaveText(['Claude subscriptionOpus 5.6 highparser-42writes0s','AntigravityGemini 4 Neon lowparser-43writes0s','Grok subscriptionModel not known yetparser-44writes0s','DevinSWE 2.1 maxparser-45writes0s','Codex subscriptionGPT-6.3-Astra extra high, fastparser-46writes0s'])
  // A long name moves no other column, however many rows stand beside each other.
  const edges=(what:string)=>rows.locator(what).evaluateAll(all=>new Set(all.map(e=>Math.round(e.getBoundingClientRect().x-e.closest('li')!.getBoundingClientRect().x))).size)
  for(const width of [1280,1440,1920]){
    await page.setViewportSize({width,height:1400})
    expect(await cutOff(rows.locator('b,small,.jobName>span'))).toEqual([])
    expect(await edges('.agentLabel b')).toBe(1)
    expect(await edges('.nowJob')).toBe(1)
  }
})

test('the fleet map gives each model its version, its effort and its speed',async({page})=>{
  await page.setViewportSize({width:1280,height:1400})
  await open(page,{busy:'claude'})
  const models=page.getByRole('region',{name:'Fleet map'}).locator('.tpModel')
  await expect.poll(async()=>(await models.allInnerTexts()).map(text=>text.replace(/\n+/g,', ')).sort()).toEqual(
    ['Fable 5.2, medium','GPT-6.3-Astra, extra high, fast','Gemini 4 Neon, low','Model "fast"','Model not known yet','Opus 5.6, high','SWE 2.1, high','SWE 2.1, max'])
  expect(await cutOff(models.locator('b,small'))).toEqual([])
  // Only Spool counts the units of a group. They are not what the account has left.
  await expect(page.getByRole('region',{name:'Fleet map'}).getByRole('button',{name:/^Devin, on air/})).toHaveAccessibleName('Devin, on air, Ready')
  // The exact ID is there for who needs it.
  await expect(models.filter({hasText:'Opus 5.6'})).toHaveAttribute('title',/id-of-Opus 5\.6/)
})

test('a model shows the thinking level that applies, and the tooltip says where it comes from',async({page})=>{
  await page.setViewportSize({width:1372,height:877})
  await open(page,{busy:['claude','claude-fable']})
  const now=page.getByRole('region',{name:'Working now'})
  await expect(now.locator('.agentLabel').filter({hasText:'Opus 5.6'})).toContainText('high')
  await expect(now.locator('.agentLabel').filter({hasText:'Fable 5.2'})).toContainText('medium')
  await now.locator('.modelLine').filter({hasText:'Opus 5.6'}).hover()
  await expect(page.getByRole('tooltip')).toContainText('high, as the tool said')
  await now.locator('.modelLine').filter({hasText:'Fable 5.2'}).hover()
  await expect(page.getByRole('tooltip')).toContainText('medium, the default of Claude Code')
  await shot(page,'effort-level')
})

const gb=2**30
const reading=(platform:'macos'|'linux'|'windows',model:string,processor:string)=>({
  version:1 as const,platform,observed_at:now-10,sample_ms:250,cpu_threads:12,cpu_busy_bps:2400,load_1m:2.5,
  ram_total_bytes:64*gb,ram_available_bytes:21*gb,compressed_bytes:gb,swap_total_bytes:2*gb,swap_used_bytes:0,
  swap_in_bytes_per_sec:0,swap_out_bytes_per_sec:0,commit_limit_bytes:null,commit_used_bytes:null,
  disk_total_bytes:512*gb,disk_free_bytes:40*gb,disk_available_bytes:40*gb,disk_pressure:'normal' as const,
  memory_pressure:'normal' as const,pressure:'normal' as const,model,processor,spool:'0.4.0'})
const computers={version:1,as_of:now,pool_sha256:'b'.repeat(64),machines:{
  local:{sample:reading('macos','MacBook Pro, M5 Max','M5 Max'),fresh:true,scan_failed:false,workers:['claude'],trend:[]},
  air:{sample:reading('windows','Studio Box, Ryzen 9','Ryzen 9'),fresh:true,scan_failed:false,workers:['devin-air'],trend:[]},
  studio:{sample:reading('linux','ThinkPad T14, Ryzen 7','Ryzen 7'),fresh:true,scan_failed:false,workers:['devin-studio'],trend:[]},
}}

test('the pool distinguishes the OpenAI organization from ChatGPT and Codex with a local mark',async({page})=>{
  const chat={...codex,id:'chat',name:'ChatGPT subscription',mark:'openai',workers:[]}
  const {rail,pool,account,tip}=await open(page,{accounts:[codex,chat,openai,credit]})
  const org=account('OpenAI organization')
  await expect(pool.locator('.apiMark')).toHaveCount(1)
  await expect(org.locator('.apiMark img')).toHaveAttribute('src','/brands/openai.svg')
  await expect(account('ChatGPT subscription').locator('img')).toHaveAttribute('src','/brands/openai.svg')
  await expect(account('Codex subscription').locator('img')).toHaveAttribute('src','/brands/codex.svg')
  for(const theme of ['light','dark']){
    if(theme==='dark')await rail.getByRole('button',{name:'Switch theme'}).click()
    await expect(page.locator('html')).toHaveAttribute('data-theme',theme)
    await expect(org.locator('.apiMark')).toHaveCSS('background-color','rgb(22, 102, 213)')
    await expect(org.locator('img')).toHaveCSS('filter','brightness(0) invert(1)')
  }
  await org.hover()
  await expect(tip.locator('.apiMark')).toBeVisible()
  await page.setViewportSize({width:585,height:680})
  await expect(org.locator('.ring .apiMark')).toBeVisible()
})

test('the narrow resource pool shares the fleet reading and opens Compute without a new check',async({page})=>{
  await page.setViewportSize({width:990,height:850})
  const compute={...computers,machines:{...computers.machines,air:{...computers.machines.air,
    sample:{...computers.machines.air.sample,cpu_threads:8,cpu_busy_bps:0,ram_total_bytes:16*gb,ram_available_bytes:6*gb}}}}
  const {pool,reads,errors}=await open(page,{accounts:[claude,codex,openai,devin,here],compute,layout:{version:2,rail:'open',wide:180}})
  const readings=pool.getByRole('region',{name:'Computer readings'})
  await expect(readings.locator('dl')).toHaveCount(3)
  await expect(readings.locator('dl').first().locator('dt,dd')).toHaveText(['Here','12','24%','64 GiB'])
  await expect(readings.locator('dl').nth(1).locator('dt,dd')).toHaveText(['air','8','0%','16 GiB'])
  const metrics=readings.locator('dl').nth(1).getByRole('definition')
  await expect(metrics.nth(0)).toHaveAccessibleDescription('CPU threads')
  await expect(metrics.nth(1)).toHaveAccessibleDescription('CPU busy')
  await expect(metrics.nth(2)).toHaveAccessibleDescription('Installed RAM, 6 GiB available')
  // The active page owns its table headers, including Spend's model columns.
  await expect(pool.getByRole('columnheader')).toHaveCount(0)
  await expect(readings).toBeInViewport({ratio:.99})
  expect(await readings.evaluate(e=>e.getBoundingClientRect().width<=e.parentElement!.clientWidth)).toBe(true)
  expect(await readings.locator('dt,dd').evaluateAll(rows=>rows.every(row=>row.clientHeight<=24))).toBe(true)
  expect(await cutOff(pool.locator('h2,.poolComputers dt,.poolComputers dd'))).toEqual([])
  expect(await pool.locator('h2').evaluate(e=>{
    const text=document.createRange();text.selectNodeContents(e)
    return text.getBoundingClientRect().bottom<=e.parentElement!.getBoundingClientRect().bottom-4
  })).toBe(true)
  expect(reads).toEqual([{op:'compute',refresh:false}])
  await shot(page,'pool-computers')
  await page.setViewportSize({width:990,height:615})
  const pager=pool.locator('.poolMore')
  await expect(pager).toHaveText(/more below/)
  await pager.click()
  await expect(readings).toBeInViewport({ratio:.99})
  const before=reads.length
  const more=readings.getByRole('button',{name:'Open Compute'})
  await more.focus()
  await page.keyboard.press('Enter')
  await expect(page.getByRole('heading',{level:1,name:'Compute'})).toBeVisible()
  await expect.poll(()=>reads.length).toBeGreaterThan(before)
  expect(reads.every(r=>r.op==='compute'&&!r.refresh)).toBe(true)
  expect(errors).toEqual([])
})

test('computer rows show the age of an old reading in place of its busy share, and never a failed or missing value as current',async({page})=>{
  const {local,air,studio}=computers.machines
  const compute={...computers,machines:{local,air:{...air,sample:null},studio:{...studio,scan_failed:true},
    spare:{...air,fresh:false},future:{...air,sample:{...air.sample,observed_at:now+120}},
    'host.example.test':{...air,sample:{...air.sample,cpu_busy_bps:null}}}}
  const {pool,look,errors}=await open(page,{compute})
  const readings=pool.getByRole('region',{name:'Computer readings'})
  const row=(label:string)=>readings.locator('dl').filter({hasText:label})
  await expect(row('Here')).toContainText('24%')
  await expect(row('Here').getByRole('term')).toHaveAttribute('title','Read 10s ago')
  await expect(row('air')).toContainText('Not read')
  await expect(row('studio')).toContainText('Check failed')
  await expect(row('spare').locator('dt,dd')).toHaveText(['spare','12','1m ago','64 GiB'])
  await expect(row('future')).toContainText('Clock ahead')
  await expect(readings).not.toContainText('host.example.test')
  await expect(row('Remote')).toContainText('—')
  await page.clock.setFixedTime((now+36)*1000)
  await look()
  await expect(row('Here').locator('dt,dd')).toHaveText(['Here','12','1m ago','64 GiB'])
  await expect(row('Here').getByRole('definition').nth(1)).toHaveAccessibleDescription('Age of the last reading')
  await expect(readings).not.toContainText('%')
  await page.clock.setFixedTime((now+3*3600)*1000)
  await look()
  await expect(row('Here').locator('dt,dd')).toHaveText(['Here','12','3h ago','64 GiB'])
  expect(await cutOff(pool.locator('.poolComputers dt,.poolComputers dd'))).toEqual([])
  expect(errors).toEqual([])
})

test('the pool withdraws a reading when Compute answers for another factory',async({page})=>{
  const compute={...computers}
  const {pool}=await open(page,{compute})
  const readings=pool.getByRole('region',{name:'Computer readings'})
  await expect(readings).toContainText('64 GiB')
  compute.pool_sha256='c'.repeat(64)
  await readings.getByRole('button',{name:'Open Compute'}).click()
  await expect(pool).toContainText('Computer readings unavailable')
  await expect(readings).toHaveCount(0)
})

test('the fleet map names each computer by its system and model, and says when one was not read',async({page})=>{
  await page.setViewportSize({width:1372,height:877})
  await open(page,{compute:computers})
  const map=page.getByRole('group',{name:/^Fleet map/})
  const here=map.getByRole('button',{name:/^This computer,/})
  await expect(here).toHaveAttribute('data-os','apple')
  await expect(here.locator('img[data-brand="apple"]')).toBeVisible()
  await expect(here).toContainText('MacBook Pro, M5 Max')
  const air=map.getByRole('button',{name:/^air,/})
  await expect(air).toHaveAttribute('data-os','windows')
  await expect(air.locator('img[data-brand="windows"]')).toBeVisible()
  await expect(air).toContainText('Studio Box, Ryzen 9')
  const studio=map.getByRole('button',{name:/^studio,/})
  await expect(studio).toHaveAttribute('data-os','linux')
  await expect(studio.locator('img[data-brand="linux"]')).toBeVisible()
  await expect(studio).toContainText('ThinkPad T14, Ryzen 7')
  await expect(here).toHaveAttribute('data-tip',/.+/)
  await here.hover()
  const tip=page.getByRole('tooltip')
  await expect(tip).toContainText('MacBook Pro, M5 Max')
  await expect(tip).toContainText('Processor M5 Max')
  await expect(tip).toContainText('12 cores')
  await expect(tip).toContainText('Memory')
  await expect(tip).toContainText('of memory left')
  await expect(tip).toContainText('of disk left')
  await expect(tip).toContainText('Load 2.50')
  await expect(tip).toContainText('Runs')
  await expect(tip).toContainText('Spool 0.4.0')
  await expect(tip).not.toContainText(/serial|username/i)
  await shot(page,'map-computers')
})

test('a computer that was not read says so on the map',async({page})=>{
  await page.setViewportSize({width:1372,height:877})
  await open(page)
  const studio=page.getByRole('group',{name:/^Fleet map/}).getByRole('button',{name:/^studio,/})
  await expect(studio).toContainText('Not read')
  await expect(studio).toHaveAccessibleName(/not read/)
  await studio.hover()
  await expect(page.getByRole('tooltip')).toContainText('This computer was not read.')
})

test('accounts and models on the fleet map have the same rich tooltips as the sidebar',async({page})=>{
  await page.setViewportSize({width:1372,height:877})
  const {tip}=await open(page,{compute:computers})
  const map=page.getByRole('group',{name:/^Fleet map/})
  await map.getByRole('button',{name:/^Claude subscription,/}).hover()
  await expect(tip).toContainText('Claude subscription')
  await expect(tip).toContainText('Weekly')
  await expect(tip).toContainText('54% left')
  await map.locator('.tpModel').filter({hasText:'Opus 5.6'}).hover()
  await expect(tip).toContainText('Opus 5.6')
  await expect(tip).toContainText('high')
  await expect(tip).toContainText('id-of-Opus 5.6')
  await shot(page,'map-account-tip')
})


test('fleet map shows unrouted organization credit and persistent evidence without invented threads',async({page})=>{
  await page.setViewportSize({width:1280,height:900})
  const org={...credit,workers:[],limits:[{...credit.limits[0],dollars:200,dollars_left:124}]}
  const stale={...openai,fix:undefined,limits:[{...credit.limits[0],id:'old-credit',state:'old' as const,read_at:now-2*hour,dollars:100,dollars_left:62}]}
  const dot=bot('chatgpt-dot','OpenAI Dot','chatgpt-dot','OpenAI',{state:'working',seen_at:now-40,open:[pull(12,'Reported')],activity:{source:'owner_local',at:now-5,until:now+115}})
  const past=bot('instinct','Instinct','instinct','Instinct',{state:'working',seen_at:now-2*day,open:[pull(13,'Old report')]})
  const unknown=bot('devin-bot','Devin Bot','devin-bot','Cognition',{state:'unseen'},'devin')
  const {snapshot,look}=await open(page,{accounts:[claude,org,stale,dot,past,unknown]})
  const map=page.getByRole('region',{name:'Fleet map'}),unrouted=map.getByRole('region',{name:'Accounts without observed worker routes'})
  const anth=unrouted.getByRole('button',{name:/^Anthropic organization,/})
  await expect(anth).toContainText('$124')
  await expect(anth.locator('img')).toHaveAttribute('data-brand','anthropic')
  const old=unrouted.getByRole('button',{name:/^OpenAI organization,/})
  await expect(old).toContainText('Last reading, not current')
  await expect(old).not.toContainText('$62')
  await expect(old).not.toHaveAccessibleName(/\$62/)
  snapshot.accounts![2].limits[0]={...stale.limits[0],state:'current',read_at:now+3600}
  await look()
  await expect(old).toContainText('Reading clock ahead, not current')
  await expect(old).not.toHaveAccessibleName(/\$62/)
  const active=unrouted.getByRole('button',{name:/^OpenAI Dot,/})
  await expect(active).toContainText('Owner-local activity report')
  await expect(active).toHaveAccessibleName(/provider session unverified/)
  await expect(unrouted.getByRole('button',{name:/^Instinct,/})).toHaveAccessibleName(/work unconfirmed/)
  const devinCard=unrouted.getByRole('button',{name:/^Devin Bot,/})
  await expect(devinCard).toHaveAccessibleName(/shared limit not read/)
  snapshot.accounts!.push({...devin,workers:[],limits:[{...devin.limits[0],read_at:now+3600}]});await look()
  await expect(devinCard).toContainText('Shared allowance: Reading clock ahead, not current')
  await expect(devinCard).not.toHaveAccessibleName(/78%/)
  await expect(map.locator('.tpBox').getByRole('button',{name:/^OpenAI Dot,/})).toHaveCount(0)
  await anth.focus();await expect(anth).toBeFocused();await page.keyboard.press('ArrowRight')
  await expect(unrouted.getByRole('button',{name:/^OpenAI organization,/})).toBeFocused()
  await page.setViewportSize({width:790,height:800})
  await expect(unrouted).toBeVisible()
  const fits=await unrouted.locator('.tpAccount').evaluateAll(cards=>cards.every(c=>c.scrollWidth<=c.clientWidth+1))
  expect(fits).toBe(true)
  // When the organization has a routed worker, the graph already displays it.
  snapshot.accounts![1].workers=['anthropic'];snapshot.workers.anthropic={...snapshot.workers.claude,account:org.name,group:'anthropic'}
  await look()
  await expect(unrouted.getByRole('button',{name:/^Anthropic organization,/})).toHaveCount(0)
  await expect(map.locator('.tpBox').getByRole('button',{name:/^Anthropic organization,/})).toHaveCount(1)
})

test('account-only fleet map has no fictitious computer or model route',async({page})=>{
  await open(page,{accounts:[{...credit,workers:[]},bot('instinct','Instinct','instinct','Instinct',{state:'idle'})]})
  const map=page.getByRole('region',{name:'Fleet map'})
  await expect(map.getByRole('region',{name:'Accounts without observed worker routes'}).getByRole('button')).toHaveCount(2)
  await expect(map.locator('.tpSpot,.tpLive,.tpWire')).toHaveCount(0)
  await expect(map.locator('.tpScroll')).toBeHidden()
  const anth=map.getByRole('button',{name:/^Anthropic organization,/});await anth.press('Enter',{timeout:3000})
  await expect(page.getByRole('button',{name:'Usage',exact:true})).toHaveAttribute('aria-current','page')
})


test('fleet map preserves account cards when route names collide',async({page})=>{
  const named={...credit,id:'named',name:'collision',workers:[]}
  const routed={...credit,id:'collision',name:'Actual credit',workers:['anthropic']}
  const sameOne={...credit,id:'same-one',name:'Same name',workers:[]}
  const sameTwo={...credit,id:'same-two',name:'Same name',workers:[]}
  const {snapshot,look}=await open(page,{accounts:[named,routed,sameOne,sameTwo,claude],workers:{anthropic:{account:'collision'},claude:{account:'Same name'},'claude-fable':{account:'Same name'}}})
  const map=page.getByRole('region',{name:'Fleet map'}),unrouted=map.getByRole('region',{name:'Accounts without observed worker routes'})
  await expect(unrouted.locator('[data-map-account="named"]')).toHaveCount(1)
  await expect(unrouted.locator('[data-map-account="collision"]')).toHaveCount(0)
  await expect(unrouted.locator('[data-map-account^="same-"]')).toHaveCount(2)
  // With no worker membership, the ID/name collision cannot be resolved safely.
  snapshot.accounts![1].workers=[];await look()
  await expect(unrouted.locator('[data-map-account="named"]')).toHaveCount(1)
  await expect(unrouted.locator('[data-map-account="collision"]')).toHaveCount(1)
})


test('account tooltip identifies jointly required exhausted limits and preserves independent credit readings',async({page})=>{
  const glmAccount:Account={...glm,state:'used_up',fix:undefined,workers:['glm'],limits:[
    limit('glm-short','5 hours',100,2*hour,{lasts_until_reset:true}),limit('glm-week','Weekly',0,3*day,{state:'used_up',tightest:true})]}
  const fableAccount:Account={...claude,limits:[limit('claude-week','Weekly',95,4*day,{tightest:true}),limit('fable','Fable weekly',100,5*day,{only_for:['claude-fable'],lasts_until_reset:true})]}
  const duetAccount:Account={...duet,limits:[{...duet.limits[0],state:'current',percent_left:25,dollars_left:20,dollars:80,resets_at:now+hour,read_at:now-40},
    {...duet.limits[1],dollars_left:74,dollars:100}]}
  const {account,tip,snapshot,look}=await open(page,{accounts:[glmAccount,fableAccount,duetAccount],workers:{glm:{windows:['glm-short','glm-week']},claude:{windows:['claude-week']},'claude-fable':{windows:['claude-week','fable']}}})
  const row=(bps:number,hours:number)=>({kind:'observed',limit:10000,remaining:bps,used:10000-bps,observed_at:now-40,observed_remaining_bps:bps,reset_at:now+hours*hour,expires_at:null,valid_until:now+hour,expired:false,error:null}) as Snapshot['windows'][string]
  snapshot.windows={'glm-short':{...row(10000,2),forecast:{sure:false,left_bps:9000,low_bps:9000,high_bps:10000,bps_per_hour:500}},'glm-week':row(0,72),'claude-week':row(9500,96),fable:row(10000,120)};await look()
  await account('GLM Lite').hover()
  const short=tip.locator('section').filter({hasText:'5 hours'})
  await expect(short).toContainText('100% left')
  await expect(short).toContainText('All configured routes also require exhausted GLM weekly.')
  await expect(short).not.toContainText('lasts until then')
  await expect(short).not.toContainText('Forecast uncertain')
  await expect(short).not.toContainText('percentage points/hour')
  await account('Claude subscription').hover()
  const fable=tip.locator('section').filter({hasText:'Fable weekly'})
  await expect(fable).toContainText('100% left')
  await expect(fable).toContainText(/All configured routes also require .*weekly 95% left/)
  await account('Claude Duet').hover()
  await expect(tip).toContainText('$20 (25%) left')
  await expect(tip).toContainText('Last known $74 (74%) left')
})

test('the resource pool retires a cached reading at reset or expiry until the next reading arrives',async({page})=>{
  const weekly=limit('codex-primary','Weekly',31,60,{tightest:true,runs_out_at:now+45})
  const grant={...credit.limits[0],dollars_left:62,dollars:100,ends_at:now+60}
  const {account,pool,tip,snapshot,look,errors}=await open(page,{accounts:[{...codex,limits:[weekly]},{...credit,limits:[grant]},devin]})
  const row=account('Codex subscription'),org=account('Anthropic organization')
  await expect(row).toHaveText('Codex31%1m')
  await expect(org).toHaveText('Anthropic$62.001m')
  // The window comes back with its previous snapshot still on screen.
  await page.clock.setFixedTime((now+60)*1000)
  await look()
  await expect(row).toHaveAccessibleName('Codex subscription, Weekly started over, current limit unknown')
  await expect(org).toHaveAccessibleName('Anthropic organization, Credit ended')
  await expect(row).toHaveText('Codexjust reset')
  await expect(org).toHaveText('Anthropicended')
  expect(await cutOff(pool.locator('.account>em'))).toEqual([])
  await expect(row.locator('.strand.none')).toHaveCount(1)
  await pool.getByRole('button',{name:'Subscriptions'}).focus()
  await page.keyboard.press('Tab')
  await expect(row).toBeFocused()
  await expect(tip).toContainText('Reset at 7:01 PM. Current limit unknown.')
  await expect(tip).not.toContainText(/31%|runs out|in 0s/)
  await page.keyboard.press('Escape')
  await pool.getByRole('button',{name:'Close the resource pool'}).click()
  await expect(pool.locator('.poolFact')).toHaveAccessibleName('Open the resource pool. Devin, 78% left')
  await pool.locator('.poolFact').click()
  await pool.getByRole('button',{name:'Show every limit'}).click()
  await expect(row).toHaveText('CodexWeeklyjust reset')
  await expect(org).toHaveText('AnthropicCreditended')
  expect(await cutOff(pool.locator('.account>em,.line>em'))).toEqual([])
  await page.getByRole('button',{name:'Collapse sidebar'}).click()
  await expect(row.locator('circle.unread')).toHaveCount(1)
  await expect(row.locator('circle.left')).toHaveCount(0)
  snapshot.as_of=now+60
  snapshot.accounts![0].limits=[{...weekly,percent_left:86,read_at:now+60,resets_at:now+7*day,runs_out_at:undefined}]
  await look()
  await expect(row.locator('circle.left')).toHaveAttribute('stroke-dasharray','86 100')
  await expect(row).toHaveAccessibleName(/Weekly 86% left, resets in/)
  expect(errors).toEqual([])
})

test('a past reset retires old and exhausted readings without hiding an independent window',async({page})=>{
  const limits=[limit('claude-short','5 hours',0,60,{state:'used_up',tightest:true}),
    limit('claude-week','Weekly',54,day),limit('fable','Fable weekly',8,60,{state:'old',read_at:now-2*hour,only_for:['claude-fable']})]
  const {pool,account,look}=await open(page,{accounts:[{...claude,limits,state:'used_up'}],layout:{version:2,pool:{full:true,used:true}}})
  const row=account('Claude subscription')
  await expect(row.locator('.line')).toHaveText(['5 hours100%1m','Weekly46%24h','Fable weekly92%, 2h old'])
  await page.clock.setFixedTime((now+180)*1000)
  await look()
  await expect(row.locator('.line')).toHaveText(['5 hoursreset 2m ago','Weekly46%24h','Fable weeklyreset 2m ago'])
  await expect(row.locator('.line .strand i')).toHaveCount(1)
  await pool.getByRole('button',{name:'One line for each account'}).click()
  await pool.getByRole('button',{name:'Close the resource pool'}).click()
  await expect(pool.locator('.poolFact')).not.toHaveAccessibleName(/back in|out in/)
})

test('Home rings distinguish present quota from historical, expired and unread quota',async({page})=>{
  const accounts:Account[]=[
    {...claude,limits:[limit('claude-week','Weekly',54,day,{tightest:true}),limit('claude-short','5 hours',82,hour,{state:'old'})]},
    {...codex,limits:[limit('codex-primary','Weekly',31,-1,{tightest:true})]},
    {...devin,limits:[limit('devin-max-week','Weekly',78,day,{state:'old',read_at:now-hour,tightest:true})]},
    {...credit,limits:[{...credit.limits[0],percent_left:undefined,state:'unread'}]},
  ]
  const {rail,errors}=await open(page,{accounts})
  await rail.getByRole('button',{name:/^Home/}).first().click()
  const rings=page.getByRole('list',{name:'Agents beside it'})
  const current=rings.getByRole('button',{name:/^Claude subscription/})
  await expect(current).toHaveAccessibleName(/Weekly: 54% left.*5 hours: last read 82% left; current limit unknown/)
  await expect(current.locator('circle.left')).toHaveCount(1)
  await expect(current.locator('circle.left')).toHaveAttribute('stroke-dasharray','54 100')
  await expect(current.locator('circle.unread')).toHaveCount(1)
  for(const [name,last] of [['Codex subscription','31%'],['Devin','78%']]){
    const ring=rings.getByRole('button',{name:new RegExp('^'+name)})
    await expect(ring).toHaveAccessibleName(new RegExp('last read '+last+' left; current limit unknown'))
    await expect(ring.locator('circle.left')).toHaveCount(0)
    await expect(ring.locator('circle.unread')).toHaveCount(1)
  }
  const unread=rings.getByRole('button',{name:/^Anthropic organization/})
  await expect(unread).toHaveAccessibleName(/not read/)
  await expect(unread.locator('circle.left')).toHaveCount(0)
  expect(errors).toEqual([])
})


test('the tooltip qualifies a matching uncertain consumption forecast',async({page})=>{
  const item={...codex,limits:[limit('codex-primary','Weekly',95,6*day,{lasts_until_reset:true,tightest:true})]}
  const {account,tip,snapshot,look}=await open(page,{accounts:[item],workers:{codex:{windows:['codex-primary']}}})
  const row={kind:'observed',limit:10000,remaining:9500,used:500,observed_at:now-40,observed_remaining_bps:9500,reset_at:now+6*day,expires_at:null,valid_until:now+hour,expired:false,error:null,forecast:{sure:false,left_bps:6278,low_bps:6278,high_bps:9500,bps_per_hour:21}}
  snapshot.windows={'codex-primary':row};await look()
  await account('Codex subscription').hover()
  await expect(tip).toContainText('Forecast uncertain.')
  await expect(tip).toContainText('0.21 percentage points/hour')
  await expect(tip).toContainText('62.78%–95% may remain')
  await expect(tip).not.toContainText('lasts until then')
  for(const invalid of [{...row,forecast:undefined},{...row,valid_until:now-1},{...row,observed_at:now-41},{...row,forecast:{...row.forecast,sure:null}},{...row,forecast:{...row.forecast,bps_per_hour:-1}},{...row,forecast:{...row.forecast,sure:true}}]){
    snapshot.windows={'codex-primary':invalid};await look()
    await expect(tip).toContainText('Forecast unconfirmed.')
    await expect(tip).not.toContainText('percentage points/hour')
    await expect(tip).not.toContainText('lasts until then')
  }
  snapshot.windows={'codex-primary':{...row,forecast:{...row.forecast,sure:true,high_bps:6278}}};await look()
  await expect(tip).toContainText('At this window’s pace it lasts until then.')
  await expect(tip).toContainText('0.21 percentage points/hour')
})
