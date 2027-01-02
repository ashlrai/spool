import { type Page } from '@playwright/test'
import { expect, test, visit } from './app'
import { join } from 'node:path'
import { windowContext } from '../src/accounts'
import { limitedUntil } from '../src/model'
import { offered } from './demo'
import type { Account, Limit, Operation, Reading, Snapshot } from '../src/types'

// Synthetic allowances only. No engine, account or provider is contacted.
async function usage(page:Page,theme:'light'|'dark'='light',more:(row:(bps:number|null,hours:number,error?:string|null)=>Reading)=>Partial<Snapshot>=()=>({}),fixedClock=false){
  const token='a'.repeat(64),now=Math.floor(Date.now()/1000)
  if(fixedClock)await page.clock.setFixedTime(now*1000)
  const row=(bps:number|null,hours:number,error:string|null=null)=>({kind:'observed',limit:10000,remaining:bps??0,used:bps===null?null:10000-bps,
    observed_at:bps===null?null:now-40,observed_remaining_bps:bps,reset_at:bps===null?null:now+hours*3600+90,expires_at:null,
    valid_until:bps===null?null:now+800,expired:false,error}) as unknown as Reading
  const snapshot:Snapshot={
    pool_sha256:'b'.repeat(64),as_of:now,all_in:true,live:false,status:'ok',message:'',next:'',pending_reservations:0,
    collectors:{},disabled_workers:{},mix:{calls:{}},workers:{},actions:{},eligible_actions:{},groups:{},
    windows:{'claude-week':row(1300,92),fable:row(4600,92),'google-week':row(175,4),'google-short':row(10000,4),
      'grok-week':row(9900,140),'devin-max-week':row(7800,125),'codex-primary':row(0,115),
      'glm-short':row(null,0,'missing observation for glm-short'),'glm-week':row(null,0,'missing observation for glm-week'),'duet-week':row(null,0,'stale observation for duet-week')},
    queue:{counts:{},all_counts:{},units:0,consumer_active:false,stopping:false,paused:false,other_pool_pending:0,unreadable:0,ready_plans:0,last_verified_at:null,jobs:[]},
    ...more(row),
  }
  const errors:string[]=[]
  page.on('pageerror',e=>errors.push(e.message))
  await page.exposeFunction('rackFixture',(frame:{request:Operation})=>{
    const r=frame.request
    if(r.op==='bootstrap')return {name:'Demo factory',file:'/test/pool.json',token,access:{trusted:true,allIn:true,autoRefresh:false}}
    if(r.op==='catalog')return {open:0,covered:0,challenges:[]}
    if(r.op==='outside')return {on:false,sessions:[]}
    if(r.op==='history')return {turns:[],unreadable:0}
    if(r.op==='snapshot')return snapshot
    if(r.op==='compute')return {version:1,as_of:now,pool_sha256:'b'.repeat(64),machines:{}}
    errors.push(r.op);return null
  })
  await page.addInitScript(theme=>{
    localStorage.setItem('theme',theme)
    Object.defineProperty(navigator,'platform',{value:'MacIntel'})
    const shell=window as unknown as {rackFixture:(frame:unknown)=>Promise<unknown>}
    Object.defineProperty(window,'__TAURI_INTERNALS__',{value:{invoke:(command:string,frame:unknown)=>{
      if(command!=='dispatch')throw Error('Unexpected command')
      return shell.rackFixture(frame)
    }}})
  },theme)
  await page.goto('/')
  await visit(page,'Usage')
  await expect(page.getByRole('heading',{name:'Usage',exact:true,level:1})).toBeVisible()
  const rack=page.getByRole('list',{name:'Allowance left by provider'})
  const thread=(text:string)=>rack.locator('.shelf>ul>li',{hasText:text}).locator('.spoolThread rect').first()
  return {rack,thread,errors,snapshot}
}

test('the rack draws what is left without inferring account ownership',async({page})=>{
  const {rack,thread,errors}=await usage(page)
  const claude=rack.locator('.shelf[data-thread=claude]').filter({hasText:'13% left'})
  await expect(claude).toContainText('13% left')
  await expect(claude.getByRole('heading')).not.toContainText('account unconfirmed')
  await expect(claude.locator('.rackOwnerNote')).toHaveText('account unconfirmed')
  await expect(claude).toContainText('Weekly')
  await expect(rack.locator('.shelf[data-thread=antigravity]>ul>li')).toHaveCount(2)
  // The sidebar and the engine call it that too.
  await expect(rack.locator('.shelf[data-thread=antigravity]').getByRole('heading')).toHaveText(['Antigravity','Antigravity'])
  const width=async(text:string)=>Number(await thread(text).getAttribute('width'))
  expect(await width('100% left')).toBeGreaterThan(await width('78% left'))
  expect(await width('78% left')).toBeGreaterThan(await width('13% left'))
  expect(await width('13% left')).toBeGreaterThan(await width('1.8% left'))
  await expect(rack.locator('.warn',{hasText:'1.8% left'})).toBeVisible()
  // Only pages that could give one of these limits have a place here.
  await expect(page.getByRole('group',{name:'Usage views'}).getByRole('button')).toHaveText(['Allowances','Offers','Grok'])
  expect(errors).toEqual([])
})

test('the rack groups uniquely bound windows by account rather than by mark, and never duplicates ambiguous readings',async({page})=>{
  const {rack,errors}=await usage(page,'light',row=>{
    const windows={'google-a-week':row(8200,20),'google-a-short':row(6800,3),'google-b-week':row(4700,30),
      'google-shared':row(1700,15),'google-unbound':row(500,12)}
    const limit=(id:keyof typeof windows,name:string):Limit=>({id,name,state:'current',percent_left:windows[id].observed_remaining_bps!/100})
    const account=(id:string,name:string,limits:Limit[]):Account=>({id,name,kind:'Subscription',mark:'antigravity',state:'ready',groups:[],workers:[],limits})
    return {windows,accounts:[
      account('personal','Google AI Ultra personal',[limit('google-a-week','Weekly'),limit('google-a-short','5 hours'),limit('google-shared','Shared')]),
      account('team','Google AI Ultra team',[limit('google-b-week','Weekly'),limit('google-shared','Shared')]),
    ]}
  })
  const personal=rack.locator('.shelf').filter({has:page.getByRole('heading',{name:'Google AI Ultra personal',exact:true})})
  const team=rack.locator('.shelf').filter({has:page.getByRole('heading',{name:'Google AI Ultra team',exact:true})})
  await expect(personal).toHaveAttribute('data-thread','antigravity')
  await expect(team).toHaveAttribute('data-thread','antigravity')
  await expect(personal.locator('ul>li')).toHaveCount(2)
  await expect(personal).toContainText('82% left')
  await expect(personal).toContainText('68% left')
  await expect(team.locator('ul>li')).toHaveCount(1)
  await expect(team).toContainText('47% left')
  await expect(rack.locator('.shelf').filter({hasText:'account unconfirmed'})).toHaveCount(2)
  await expect(rack.locator('.rackOwnerNote')).toHaveText(['account unconfirmed','account unconfirmed'])
  await expect(personal.locator('.rackOwnerNote')).toHaveCount(0)
  await expect(team.locator('.rackOwnerNote')).toHaveCount(0)
  await expect(rack.locator('.shelf>ul>li')).toHaveCount(5)
  await expect(rack.locator('.shelf>ul>li').filter({hasText:'17% left'})).toHaveCount(1)
  await expect(rack.locator('.shelf>ul>li').filter({hasText:'5% left'})).toHaveCount(1)
  await expect(personal).not.toContainText('17% left')
  await expect(team).not.toContainText('17% left')
  expect(errors).toEqual([])
})

test('unread known and custom Grok windows retain only uniquely bound account names',async({page})=>{
  const {rack,errors}=await usage(page,'light',row=>{
    const missing=()=>row(null,0,'missing observation')
    const windows={'grok-week':missing(),'grok-team-monthly':row(600,100),'grok-team-bot':missing(),'grok-shared':missing()}
    const account=(id:string,name:string,limits:Limit[]):Account=>({id,name,kind:'Subscription',mark:'grok',state:'ready',groups:[],workers:[],limits})
    const limit=(id:string,name:string):Limit=>({id,name,state:'unread'})
    return {windows,accounts:[
      account('personal','Grok Personal',[limit('grok-week','Weekly'),limit('grok-shared','Shared')]),
      account('team','Grok Team',[{id:'grok-team-monthly',name:'Models monthly',state:'current',percent_left:6},limit('grok-team-bot','Bot weekly'),limit('grok-shared','Shared')]),
    ]}
  })
  await expect(rack.locator('.shelf').filter({has:page.getByRole('heading',{name:'Grok Team',exact:true})})).toContainText('6% left')
  const unread=page.locator('.unreadNote')
  await expect(unread).toContainText('Grok Personal Weekly')
  await expect(unread).toContainText('Grok Team Bot weekly')
  await expect(unread).toContainText('grok-shared')
  await expect(unread).not.toContainText('Grok Personal Shared')
  await expect(unread).not.toContainText('Grok Team Shared')
  await expect(unread.locator('.spoolGauge.unread')).toHaveCount(1)
  await expect(unread).not.toContainText('0% left')
  expect(errors).toEqual([])
})

test('the plans that agents draw from stand first, and no reading moves them',async({page})=>{
  const plan=(id:string,name:string,window:string,kind='Subscription'):Account=>({id,name,kind,state:'ready',groups:[],workers:[],limits:[{id:window,name:'Weekly',state:'current'}]})
  const worker=(windows:string[],off=false)=>({group:'plan',billing:'subscription',windows,off,remote:false,state:'ready',blocked:null,capabilities:[],units:1,slot_limit:1}) as unknown as Snapshot['workers'][string]
  let windows:Snapshot['windows']={}
  const {rack,errors}=await usage(page,'light',row=>{
    // The engine sorts the limits by their ids, so a credit comes first. Here somebody read it an hour ago.
    const credit={...row(7400,300),observed_at:Math.floor(Date.now()/1000)-3700,reset_at:null,expires_at:row(1,300).reset_at}
    windows={'anthropic-grant':credit,'claude-week':row(5400,60),'codex-primary':row(9000,60),'duet-week':row(7400,60),'grok-week':row(3100,60)}
    return {windows,accounts:[plan('claude','Claude subscription','claude-week'),plan('codex','Codex subscription','codex-primary'),plan('grok','Grok subscription','grok-week'),
      plan('claude-duet','Claude Duet','duet-week','Persistent agent'),plan('anthropic','Anthropic organization','anthropic-grant','Organization')],
      // One is turned off, and one uses only the credit.
      workers:{opus:worker(['claude-week']),codex:worker(['codex-primary'],true),grok:worker(['grok-week']),api:worker(['anthropic-grant'])}}
  })
  const order=['Claude subscription','Grok subscription','Codex subscription','Claude Duet','Anthropic organization']
  await expect(rack.getByRole('heading')).toHaveText(order)
  // It starts over, and the next reading is not there yet.
  windows['claude-week']={...windows['claude-week'],reset_at:Math.floor(Date.now()/1000)-60,error:'stale observation for claude-week'}
  await page.getByRole('button',{name:'Refresh usage and probes'}).click()
  await expect(rack).toContainText('It has reset since')
  await expect(rack.getByRole('heading')).toHaveText(order)
  expect(errors).toEqual([])
})

test('the name of an account stands below all its spools, and a limit of its own has its name',async({page})=>{
  const {rack}=await usage(page,'light',row=>{
    const limit=(id:string,name:string):Limit=>({id,name,state:'current'})
    return {windows:{'work-short':row(8000,3),'work-week':row(6000,60),'work-extra':row(null,0,'missing observation for work-extra')},
      accounts:[{id:'work',name:'Claude at work',kind:'Subscription',mark:'claude-code',state:'ready',groups:[],workers:[],limits:[limit('work-short','5 hours'),limit('work-week','Weekly'),limit('work-extra','Opus weekly')]}]}
  })
  await expect(rack.locator('.shelf')).toHaveCount(1)
  await expect(rack.locator('.shelf>ul>li b')).toHaveText(['5 hours','Weekly'])
  await expect(page.locator('.unreadNote')).toHaveText('Claude at work Opus weekly: usage was never read')
  const middle=(e:Element)=>{const {left,width}=e.getBoundingClientRect();return left+width/2}
  const [name,spools]=await Promise.all([rack.locator('h3 .inlineName'),rack.locator('.shelf>ul')].map(l=>l.evaluate(middle)))
  expect(Math.abs(name-spools)).toBeLessThan(2)
})

test('an exhausted allowance is bare and a missing reading is never shown as zero',async({page})=>{
  const {rack}=await usage(page)
  const codex=rack.locator('.shelf[data-thread=codex]')
  await expect(codex).toContainText('0% left')
  await expect(codex.locator('.spoolThread')).toHaveCount(0)
  await expect(rack).not.toContainText('GLM')
  // One line for each reason, in the words of Everything.
  await expect(page.locator('.unreadNote')).toHaveText(['GLM 5 hours, GLM weekly: usage was never read','Claude Duet weekly: last reading is too old'])
})

test('Usage opens with the allowance that is gone first',async({page})=>{
  const now=Math.floor(Date.now()/1000), limit=(state:Limit['state'],more:Partial<Limit>={}):Limit=>({id:state,name:'Weekly',state,...more})
  const account=(name:string,...limits:Limit[]):Account=>({id:name,name,kind:'Subscription',state:'ready',groups:[],workers:[],limits})
  const accounts=[account('One',limit('current')),account('Two',limit('current',{runs_out_at:now+7230})),account('Three',limit('current'),limit('current',{runs_out_at:now+1830})),account('Four',limit('used_up')),account('Five',limit('unread'))]
  await usage(page,'light',()=>({accounts}))
  const says=page.locator('.intro p'),again=()=>page.getByRole('button',{name:'Refresh usage and probes'}).click()
  await expect(says.first()).toHaveText('Three runs out in 30m')
  await expect(says.last()).toContainText('1 more runs out early. Four is used up. Read')
  accounts.splice(1,2)
  await again()
  await expect(says.first()).toHaveText('Four is used up')
  accounts.splice(1,1)
  await again()
  await expect(says.first()).toHaveText('Nothing runs out early')
  // Where nothing was read, nothing is claimed.
  accounts.splice(0,1)
  await again()
  await expect(page.locator('.lead')).toHaveCount(0)
})

for(const width of [585,1440])test('Usage retires an exhausted day at reset without losing the weekly reading at '+width,async({page})=>{
  await page.setViewportSize({width,height:900})
  const {rack,errors,snapshot}=await usage(page,width===585?'dark':'light',row=>{
    const day=row(0,0),week=row(7000,92)
    const account:Account={id:'claude-duet',name:'Claude Duet',kind:'Persistent agent',state:'used_up',groups:[],workers:['duet'],limits:[
      {id:'duet-day',name:'24-hour credit',state:'used_up',percent_left:0,read_at:day.observed_at!,resets_at:day.reset_at!},
      {id:'duet-week',name:'Weekly credit',state:'current',percent_left:70,read_at:week.observed_at!,resets_at:week.reset_at!,dollars_left:140,dollars:200}]}
    return {accounts:[account],workers:{duet:{...offered.workers.opus,windows:['duet-day','duet-week']}},
      windows:{'duet-day':day,'duet-week':week,'glm-week':row(6300,12,'collector unavailable')}}
  },true)
  const lead=page.locator('.intro .lead'),week=rack.locator('.shelf>ul>li',{hasText:'Weekly credit'})
  const day=snapshot.windows['duet-day'],reset=day.reset_at!
  const look=async(at:number)=>{
    await page.clock.setFixedTime(at*1000)
    await page.evaluate(()=>void document.dispatchEvent(new Event('visibilitychange')))
  }
  await look(reset-1)
  await expect(lead).toHaveText('Claude Duet is used up')
  await expect(week).toContainText('daily used up')
  await look(reset)
  await expect(week).toContainText('daily not current')
  await expect(week).toContainText('70% left$140 left')
  await expect(rack).toContainText('Usage could not be read')
  await expect(lead).toHaveText('A limit has reset')
  await expect(page.locator('.intro')).toContainText('The new amount is unknown.')

  snapshot.as_of=reset+60
  Object.assign(day,{observed_at:snapshot.as_of,observed_remaining_bps:8400,remaining:8400,used:1600,reset_at:reset+86400})
  const account=snapshot.accounts![0]
  account.state='ready'
  Object.assign(account.limits[0],{state:'current',percent_left:84,read_at:snapshot.as_of,resets_at:day.reset_at})
  await look(snapshot.as_of)
  await expect(rack).toContainText('84% left')
  await expect(lead).not.toHaveText(/used up|has reset/)
  expect(errors).toEqual([])
})

test('each allowance says when it starts over and whether it lasts until then',async({page})=>{
  const {rack}=await usage(page,'light',row=>{
    const forecast=(r:Reading,remaining:number,seconds?:number)=>({...r,forecast:{sure:true,bps_per_hour:100,left_bps:remaining,low_bps:remaining,high_bps:remaining,...(seconds?{used_up_at:r.observed_at!+seconds}:{})}})
    return {windows:{
    'claude-short':forecast(row(4210,2.2),0,7100),'claude-week':forecast(row(7205,60),6000),fable:row(0,60),'codex-primary':forecast(row(3000,100),0,29*3600+40),'google-short':row(1000,4.9),
    'openai-grant':row(8300,12*24),own:{...row(0,36),observed_at:null,observed_remaining_bps:null,kind:'periodic',seconds:4*86400,limit:120,used:90,remaining:30}}}},true)
  const said=(text:string)=>rack.locator('.shelf>ul>li',{hasText:text})
  // 58% went in 2h 47m, so the rest is gone before the five hours are over.
  await expect(said('42% left')).toContainText(/5 hoursResets in 2h 13m.*Window runs out in about 1h 5\dm$/)
  await expect(said('72% left')).toContainText(/WeeklyResets in 2d 12h.*Window should last until reset$/)
  // Its only limit is a week, whatever Codex calls it.
  await expect(said('30% left')).toContainText(/WeeklyResets in 4d 4h.*Window runs out in about 1d 5h$/)
  await expect(said('25% left')).toContainText(/Resets in 1d 12h.*Window runs out in about (19h 59m|20h 0m)$/)
  // Used up, only just begun, or over for good: nothing to foresee.
  // The unbound Fable window has its own explicitly unconfirmed shelf;
  // its name is shown in the heading, not repeated inside the gauge.
  const fable=rack.locator('.shelf').filter({has:page.getByRole('heading',{name:'Claude Fable',exact:true})})
  await expect(fable.getByRole('heading')).toHaveText('Claude Fable')
  await expect(fable.locator('.rackOwnerNote')).toHaveText('account unconfirmed')
  await expect(fable.locator('ul>li')).toHaveText(['0% leftResets in 2d 12h'])
  await expect(said('10% left')).toHaveText(/5 hoursResets in 4h 55m$/)
  await expect(said('83% left')).toHaveText(/CreditsEnds in 12d 0h$/)
})

test('a limit that nobody began has no reset yet, however soon the end that stands in for it is',async({page})=>{
  const {rack,errors}=await usage(page,'light',row=>{
    const near=(old:boolean)=>{const r=row(10000,0,old?'stale observation':null),at=r.observed_at!-(old?3*3600:0);return {...r,observed_at:at,reset_at:at+300,valid_until:at+300}}
    return {windows:{'claude-short':{...near(false),unbegun:true},'google-short':{...near(true),unbegun:true},'codex-primary':near(false)}}
  })
  const said=(thread:string)=>rack.locator(`.shelf[data-thread=${thread}]>ul>li`)
  await expect(said('claude')).toHaveText(/5 hoursHas not started\. Its time begins with the first request$/)
  await expect(said('antigravity')).toHaveText(/5 hoursIts time begins with the first requestRead 3h 0m ago$/)
  // An older engine does not tell.
  await expect(said('codex')).toHaveText(/Resets in 4m$/)
  expect(errors).toEqual([])
})

test('an old reading keeps its place, pale and with its age, and foresees nothing',async({page})=>{
  const {rack,errors}=await usage(page,'light',row=>{
    const old=(bps:number,hours:number,error:string|null)=>{const r=row(bps,hours,error);return {...r,observed_at:r.observed_at!-3*3600,valid_until:r.observed_at!-2*3600}}
    return {windows:{'claude-week':old(6400,60,'collector unavailable'),'google-short':old(4000,-1,'stale observation for google-short'),'google-week':old(500,60,null),
      'codex-primary':row(0,60),'codex-secondary':old(9000,60,'disabled by provider'),'openai-grant':{...row(8300,60),kind:'expires',observed_at:null,observed_remaining_bps:null,reset_at:null,expires_at:row(1,-1).reset_at,expired:true}}}
  })
  const said=(text:string)=>rack.locator('.shelf>ul>li',{hasText:text})
  await expect(said('64% left')).toHaveText(/WeeklyResets in 2d 12hUsage could not be read$/)
  await expect(said('40% left')).toHaveText(/5 hoursIt has reset sinceRead 3h 0m ago$/)
  await expect(said('5% left')).toHaveText(/WeeklyResets in 2d 12hRead 3h 0m ago$/)
  await expect(said('90% left')).toContainText('Waits for another limit')
  await expect(rack.locator('.spoolGauge.old')).toHaveCount(4)
  await expect(rack.locator('.shelf[data-thread=codex]>ul>li').first()).not.toHaveClass('old')
  // What has ended for good is no allowance any more.
  await expect(page.locator('.unreadNote')).toHaveText('OpenAI credits: its credit has ended')
  expect(errors).toEqual([])
})

test('limits that a person set stand below, the tightest first, and not beside one of the plan',async({page})=>{
  const group=(used:number,limit:number)=>({active:0,slots:2,used,limit,billing:'subscription',windows:[],expires_at:null,paused_until:null})
  const agent=(group:string)=>({group,billing:'subscription',windows:[],remote:false,state:'ready',blocked:null,capabilities:[],units:1,slot_limit:2}) as unknown as Snapshot['workers'][string]
  await usage(page,'light',row=>({windows:{'plan-weekly':row(7000,36)},workers:{'devin-air':agent('devin'),'devin-mini':agent('devin'),grok:agent('grok'),codex:agent('codex'),plan:{...agent('plan'),windows:['plan-weekly']},held:{...agent('held'),windows:['plan-weekly']}},
    groups:{codex:group(9,4294967295),devin:group(220,400),grok:group(285,300),spare:group(0,5),plan:group(357,5000),held:group(9,9)}}))
  // Their makers can have an offer, whatever plan it is.
  await expect(page.getByRole('group',{name:'Usage views'}).getByRole('button',{name:'Offers'})).toBeVisible()
  const limits=page.locator('section',{has:page.getByRole('heading',{name:'Your limits for Spool'})})
  await expect(limits.locator('.mixList>div')).toHaveText(['held0 of 9 left','Grok15 of 300 left','Devin Air, Devin Mini180 of 400 left'])
  await limits.getByRole('button',{name:'Devin Air'}).click()
  await expect(page.locator('.rsName')).toHaveText(['Devin Air','Devin Mini'])
})


test('the rack shows independently evidenced dollar amounts beside the two Duet windows and organization credit',async({page})=>{
  const {rack,errors}=await usage(page,'light',row=>{
    const windows={'anthropic-grant':row(8200,48),'duet-day':row(2500,6),'duet-week':row(7000,92)}
    const limit=(id:keyof typeof windows,name:string,dollars_left:number,dollars:number):Limit=>({
      id,name,state:'current',percent_left:windows[id].observed_remaining_bps!/100,
      read_at:windows[id].observed_at!,dollars_left,dollars,
    })
    const accounts:Account[]=[
      {id:'anthropic',name:'Anthropic organization',kind:'Organization',state:'ready',groups:[],workers:[],limits:[limit('anthropic-grant','Credit',82,100)]},
      {id:'claude-duet',name:'Claude Duet',kind:'Persistent agent',state:'ready',groups:[],workers:[],limits:[
        limit('duet-day','24-hour credit',20,80),limit('duet-week','Weekly credit',140,200)]},
    ]
    return {windows,accounts}
  })
  const line=(name:string)=>rack.locator('.shelf>ul>li',{hasText:name})
  await expect(rack.locator('.shelf[data-thread=anthropic]')).toContainText('82% left')
  await expect(rack.locator('.shelf[data-thread=anthropic]')).toContainText('$82 left')
  await expect(line('24-hour credit')).toContainText('25% left')
  await expect(line('24-hour credit')).toContainText('$20 left')
  await expect(line('Weekly credit')).toContainText('70% left')
  await expect(line('Weekly credit')).toContainText('$140 left')
  expect(errors).toEqual([])
})

test('dollar evidence is unknown when limits are missing, mismatched or duplicated',async({page})=>{
  const {rack}=await usage(page,'light',row=>{
    const windows={'anthropic-grant':row(8200,48),'duet-day':row(2500,6),'duet-week':row(7000,92)}
    const limit=(id:keyof typeof windows,more:Partial<Limit>):Limit=>({id,name:id,state:'current',percent_left:windows[id].observed_remaining_bps!/100,read_at:windows[id].observed_at!,...more})
    const accounts:Account[]=[
      {id:'anthropic',name:'Anthropic organization',kind:'Organization',state:'ready',groups:[],workers:[],limits:[limit('anthropic-grant',{percent_left:32,dollars_left:32,dollars:100})]},
      {id:'claude-duet',name:'Claude Duet',kind:'Persistent agent',state:'ready',groups:[],workers:[],limits:[
        limit('duet-week',{dollars_left:140,dollars:200}),limit('duet-week',{dollars_left:140,dollars:200})]},
    ]
    return {windows,accounts}
  })
  await expect(rack.getByText('Dollar amount unconfirmed',{exact:true})).toHaveCount(3)
  await expect(rack).not.toContainText('$32')
  await expect(rack).not.toContainText('$140')
  await expect(rack).toContainText('82% left')
  await expect(rack).toContainText('25% left')
  await expect(rack).toContainText('70% left')
})

test('without a plan, a credit or a limit the page says so and nothing else',async({page})=>{
  await usage(page,'light',()=>({windows:{}}))
  await expect(page.getByRole('main').getByRole('button')).toHaveText(['Connect an account'])
  await expect(page.getByText('No allowance to watch')).toBeVisible()
  await visit(page,'Home')
  await expect(page.locator('.rack')).toHaveText('No agent here draws from a plan or a credit.')
})

for(const theme of ['light','dark'] as const)test('the '+theme+' rack fits narrow and wide windows',async({page})=>{
  const {rack}=await usage(page,theme)
  await expect(page.getByRole('img',{name:'Spool',exact:true})).toBeVisible()
  for(const width of [1440,1024,790]){
    await page.setViewportSize({width,height:930})
    await expect(rack).toBeVisible()
    expect(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth)).toBe(true)
    const clipped=await rack.evaluate(el=>[...el.querySelectorAll('li')].some(x=>x.getBoundingClientRect().right>el.getBoundingClientRect().right+1))
    expect(clipped).toBe(false)
    if(process.env.SPOOL_TEST_SHOTS)await page.screenshot({path:join(process.env.SPOOL_TEST_SHOTS,`rack-${theme}-${width}.png`),animations:'disabled'})
  }
})


test('the rack shows co-required windows without replacing an independent percentage',async({page})=>{
  const {rack}=await usage(page,'light',row=>{
    const worker=(windows:string[])=>({group:'plan',billing:'subscription',windows,remote:false,state:'ready',blocked:null,capabilities:[],units:1,slot_limit:1}) as unknown as Snapshot['workers'][string]
    return {windows:{'glm-short':{...row(10000,2),forecast:{sure:false,left_bps:9000,low_bps:9000,high_bps:10000,bps_per_hour:500}},'glm-week':row(0,72), 'claude-week':row(9500,92),fable:row(10000,92),'google-week':row(485,40),'google-short':row(9707,2)},
      workers:{glm:worker(['glm-short','glm-week']),claude:worker(['claude-week']),fable:worker(['fable','claude-week']),google:worker(['google-short','google-week'])}}
  })
  const glm=rack.locator('.shelf[data-thread=zai]>ul>li').filter({hasText:'100% left'})
  await expect(glm).toContainText('100% left')
  await expect(glm).toContainText('All routes: GLM weekly used up')
  await expect(glm).not.toContainText(/last until|runs out/)
  await expect(glm).not.toContainText('percentage points/hour')
  await expect(glm).not.toContainText('Forecast uncertain')
  const fable=rack.locator('.shelf[data-thread=claude]>ul>li').filter({hasText:'100% left'})
  await expect(fable).toContainText(/Also required: .*weekly 95% left/)
  const google=rack.locator('.shelf[data-thread=antigravity]>ul>li').filter({hasText:'97% left'})
  await expect(google).toContainText(/Also required: .*weekly 4.85% left/)
  await expect(google).not.toContainText(/used up/)
})

test('a positive weekly reading can still block a five-hour window',()=>{
  const now=offered.as_of,week={...offered.windows['claude-week'],observed_remaining_bps:485,remaining:0,used:10000,reset_at:now+72*3600}
  const short={...offered.windows['claude-short'],observed_remaining_bps:9707,remaining:9222,used:778}
  const opus={...offered.workers.opus,state:'blocked' as const,blocked:'quota exhausted in window claude-week'}
  const s={...offered,windows:{'claude-week':week,'claude-short':short},workers:{opus}}
  expect(limitedUntil(s,opus)).toBe(week.reset_at)
  const context=windowContext(s,'claude-short',now)
  expect(context).toMatchObject({blocked:true,skipForecast:true,summary:'Too few units in Claude weekly for any route'})
  expect(context?.detail).toContain('4.85% left')
  expect(windowContext(s,'claude-week',now)?.skipForecast).toBe(true)

  // One unit funds the smaller call, even when both workers require the same windows.
  const workers={opus:{...opus,units:2},sonnet:offered.workers.sonnet}
  const next={...s,workers,windows:{...s.windows,'claude-week':{...week,remaining:1,used:9999}}}
  expect(windowContext(next,'claude-short',now)).toMatchObject({skipForecast:false,summary:'Too few units in Claude weekly for some routes'})
})

test('a model-only exhausted limit does not make the shared allowance or account exhausted',async({page})=>{
  const {rack}=await usage(page,'light',row=>{
    const worker=(windows:string[])=>({group:'claude',billing:'subscription',windows,remote:false,state:'ready',blocked:null,capabilities:[],units:1,slot_limit:1}) as unknown as Snapshot['workers'][string]
    const accounts:Account[]=[{id:'claude',name:'Claude subscription',kind:'Subscription',state:'ready',groups:[],workers:['claude','fable'],limits:[
      {id:'claude-week',name:'Weekly',state:'current',percent_left:95,tightest:true}, {id:'fable',name:'Fable weekly',state:'used_up',percent_left:0,only_for:['fable']}]}]
    return {windows:{'claude-week':row(9500,92),fable:row(0,92)},workers:{claude:worker(['claude-week']),fable:worker(['fable','claude-week'])},accounts}
  })
  await expect(page.locator('.intro .lead')).toHaveText('Some scoped limits are used up')
  const shared=rack.locator('.shelf[data-thread=claude]>ul>li').filter({hasText:'95% left'})
  await expect(shared).toContainText(/Some routes: .*Fable used up/)
  await expect(shared).not.toContainText('All routes')
})

test('stale or future co-required readings do not prove a route blocked or available',async({page})=>{
  const {rack}=await usage(page,'light',row=>{
    const worker=(windows:string[])=>({group:'plan',billing:'subscription',windows,remote:false,state:'ready',blocked:null,capabilities:[],units:1,slot_limit:1}) as unknown as Snapshot['workers'][string]
    const future=row(0,72)
    return {windows:{'glm-short':row(10000,2),'glm-week':row(0,72,'stale observation for glm-week'),'google-short':row(10000,2),'google-week':{...future,observed_at:future.observed_at!+3600}},
      workers:{glm:worker(['glm-short','glm-week']),google:worker(['google-short','google-week'])}}
  })
  for(const thread of ['zai','antigravity']){
    const line=rack.locator('.shelf[data-thread='+thread+']>ul>li').filter({hasText:'100% left'})
    await expect(line).toContainText(/All routes: .* not current/)
    await expect(line).not.toContainText(/used up|last until|runs out/)
  }
})

test('Home allowance uses the uncertain observed forecast rather than a reconstructed average',async({page})=>{
  const {rack}=await usage(page,'light',row=>{
    const r={...row(9500,144),forecast:{sure:false,left_bps:6278,low_bps:6278,high_bps:9500,bps_per_hour:21}}
    const l:Limit={id:'codex-primary',name:'Weekly',state:'current',percent_left:95,read_at:r.observed_at!,resets_at:r.reset_at!,lasts_until_reset:true,tightest:true}
    const account:Account={id:'codex',name:'Codex subscription',kind:'Subscription',maker:'OpenAI',mark:'codex',state:'ready',groups:[],workers:[],limits:[l]}
    return {windows:{'codex-primary':r},accounts:[account]}
  })
  const codex=rack.locator('.shelf>ul>li',{hasText:'95% left'})
  await expect(codex).toContainText('Forecast uncertain.')
  await expect(codex).toContainText('0.21 percentage points/hour')
  await expect(codex).toContainText('62.78%–95% may remain')
  await expect(codex).not.toContainText('Window should last until reset')
  await page.setViewportSize({width:820,height:1200})
  const line=codex.locator('small').filter({hasText:'Forecast uncertain'})
  expect(await line.evaluate(e=>e.scrollWidth<=e.clientWidth+1)).toBe(true)
})

for(const kind of ['missing','stale','mismatched','malformed'] as const)test('Home allowance does not infer pace from '+kind+' evidence',async({page})=>{
  const {rack}=await usage(page,'light',row=>{
    const r=row(9500,144),f={sure:false,left_bps:6278,low_bps:6278,high_bps:9500,bps_per_hour:21}
    if(kind==='stale')r.valid_until=r.observed_at!-1
    if(kind!=='missing')r.forecast=kind==='malformed'?{...f,sure:true}:f
    const l:Limit={id:'codex-primary',name:'Weekly',state:'current',percent_left:95,read_at:r.observed_at!-(kind==='mismatched'?1:0),resets_at:r.reset_at!,lasts_until_reset:true,tightest:true}
    const account:Account={id:'codex',name:'Codex subscription',kind:'Subscription',maker:'OpenAI',mark:'codex',state:'ready',groups:[],workers:[],limits:[l]}
    return {windows:{'codex-primary':r},accounts:[account]}
  })
  const codex=rack.locator('.shelf>ul>li',{hasText:'95% left'})
  await expect(codex).toBeVisible()
  await expect(codex).not.toContainText('Window should last until reset')
  await expect(codex).not.toContainText('percentage points/hour')
})
