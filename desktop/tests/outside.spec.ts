// What the app says while a person still steers from another tool, and how the leader goes on with it.
import type { Page } from '@playwright/test'
import { expect, test, visit } from './app'
import { beside, calm, demo } from './demo'
import { test as real } from './native'
import type { Operation } from '../src/types'

const line=(page:Page)=>page.getByRole('region',{name:'Where you steer from'})
const summary={version:1,id:'chat-1',tool:'Claude Code',brief:'The prices are **on the website**. The shop is next.',cut:false,took_ms:9000}
const turn=(at:number)=>({id:'t2',message:'What is next?',answer:'The shop.',at,action:null,writer:'opus',units:1,handoffs:0,status:'verified',resume:null})

/** Keeps what the page asks for, and answers some of it. An answer can also be an error or wait. */
async function listen(page:Page,answers:Partial<Record<Operation['op'],unknown>>={}){
  await page.evaluate(answers=>{
    const w=window as unknown as {asked:Operation[];answers:Record<string,unknown>;__TAURI_INTERNALS__:{invoke:(c:string,f:{request:Operation})=>Promise<unknown>}}
    const shell=w.__TAURI_INTERNALS__,real=shell.invoke
    w.asked=[];w.answers=answers as Record<string,unknown>
    shell.invoke=async(command,frame)=>{
      const {op}=frame.request
      w.asked.push(frame.request)
      if(!(op in w.answers))return real(command,frame)
      const said=w.answers[op] as {fails?:string}|null
      if(said?.fails)throw said.fails
      return said
    }
  },answers)
  return (op:Operation['op'])=>page.evaluate(op=>(window as unknown as {asked:Operation[]}).asked.filter(r=>r.op===op),op)
}
const says=(page:Page,op:Operation['op'],value:unknown)=>page.evaluate(([op,value])=>{(window as unknown as {answers:Record<string,unknown>}).answers[op as string]=value},[op,value])

test('the leader says where the person steers from and goes on with it after one press',async({page})=>{
  await demo(page,{outside:beside})
  await expect(line(page)).toContainText('You are steering from Claude Code')
  await expect(line(page)).toContainText('New prices on the website and in the shop2m ago')
  const asked=await listen(page,{outsideBrief:summary,lead:turn(1_790_000_000)})
  await line(page).getByRole('button',{name:'Continue here'}).click()
  // The person reads it first. Until they say so, the leader has none of it.
  await expect(line(page).locator('strong')).toHaveText('on the website')
  expect(await asked('outsideBrief')).toEqual([{op:'outsideBrief',id:'chat-1'}])
  expect(await page.evaluate(()=>Object.keys(localStorage).filter(k=>k.startsWith('carried')))).toEqual([])
  await line(page).getByRole('button',{name:'Give it to the leader'}).click()
  await expect(line(page)).toContainText('The leader knows your Claude Code chat')
  await expect(page.getByLabel('Message the leader')).toBeFocused()
  // From the first question on there is nothing to say about it any more.
  await says(page,'history',{unreadable:0,turns:[turn(1_790_000_000)]})
  await page.keyboard.type('What is next?')
  await page.keyboard.press('Enter')
  await expect(line(page)).toHaveCount(0)
  const [lead]=await asked('lead') as Extract<Operation,{op:'lead'}>[]
  expect(lead.history).toEqual([{role:'user',text:'I worked on this in Claude Code until now. This is how things stand there:\n\n'+summary.brief}])
  // It goes along until the person leaves it out.
  await page.locator('.disclosure summary').click()
  await page.getByRole('button',{name:'Leave it out'}).click()
  await expect(page.getByRole('button',{name:'Leave it out'})).toHaveCount(0)
  await page.getByLabel(/^Include up to 4/).uncheck()
  await page.getByLabel('Message the leader').fill('And then?')
  await page.keyboard.press('Enter')
  await expect.poll(async()=>(await asked('lead')).length).toBe(2)
  expect((await asked('lead') as Extract<Operation,{op:'lead'}>[])[1].history).toEqual([])
})

test('a summary that does not come says what works instead, and nobody has to wait for it',async({page})=>{
  await demo(page,{outside:beside})
  await expect(line(page)).toBeVisible()
  await listen(page,{outsideBrief:{fails:'Claude Code gave no summary of this session. Tell the leader in a few sentences what you work on'}})
  await line(page).getByRole('button',{name:'Continue here'}).click()
  await expect(line(page).getByRole('alert')).toContainText('Tell the leader in a few sentences')
  await line(page).getByRole('button',{name:'Not now'}).click()
  await expect(line(page).getByRole('button',{name:'Continue here'})).toBeVisible()
})

test('nothing is said when the leader was asked last, or nobody steers elsewhere',async({page})=>{
  const [first]=beside.sessions
  // The last question to the leader came 15 minutes ago.
  await demo(page,{outside:{...beside,sessions:[{...first,asked:first.asked-1200}]}})
  await expect(page.locator('.question')).toHaveText('What should run next?')
  // By now the app knows of that session.
  await visit(page,'Settings')
  await expect(page.getByRole('checkbox',{name:/^Show what you work on outside Spool/})).toBeChecked()
  await expect(line(page)).toHaveCount(0)
})

test('one switch in the settings turns it off, for every factory',async({page})=>{
  await demo(page,{outside:beside})
  await expect(line(page)).toBeVisible()
  const asked=await listen(page)
  await visit(page,'Settings')
  const box=page.getByRole('checkbox',{name:/^Show what you work on outside Spool/})
  await expect(box).toBeChecked()
  await says(page,'outside',{version:1,as_of:0,on:false,sessions:[]})
  await box.click()
  await expect(box).not.toBeChecked()
  expect((await asked('outside')).at(-1)).toEqual({op:'outside',on:false})
  await page.keyboard.press('Escape')
  await expect(line(page)).toHaveCount(0)
})

test('the pool shows outside sessions beside what Spool may use, even for an account that is off',async({page})=>{
  const [first]=beside.sessions
  const snapshot={...calm.snapshot,accounts:calm.snapshot.accounts!.filter(a=>a.kind!=='Organization').map(a=>a.id==='claude'
    ?{...a,state:'off',fix:'turn_on',limits:[],note:'It is turned off in the pool file.'}:a)}
  await page.setViewportSize({width:681,height:930})
  await page.addInitScript(()=>localStorage.setItem('spool.layout',JSON.stringify({version:2,rail:'open',wide:180})))
  await demo(page,{snapshot,outside:{...beside,sessions:[...beside.sessions,{...first,id:'chat-3',title:'Check the catalog',agents:0,steered:false}]}})
  const pool=page.getByRole('region',{name:'Resource pool'}),row=pool.getByRole('button',{name:/^Claude subscription, off/})
  await expect(row).toHaveAccessibleName(/off, Up to 80%\. Recent sessions, 3 agents/)
  await expect(row.getByText('Up to 80%',{exact:true})).toBeVisible()
  await expect(row.getByText('Recent sessions 3',{exact:true})).toBeVisible()
  await expect(pool.getByRole('button',{name:/^Codex subscription/})).toContainText('Past sessions')
  await expect(pool.getByRole('button',{name:/^Grok subscription/})).not.toHaveAccessibleName(/(Recent|Past) sessions/)
  expect(await row.locator('.may > span').evaluateAll(parts=>parts.every(part=>{
    const a=part.getBoundingClientRect(),b=part.parentElement!.getBoundingClientRect()
    return a.left>=b.left&&a.right<=b.right+1
  }))).toBe(true)
  const tip=page.getByRole('tooltip')
  await row.hover()
  await expect(tip).toContainText('Up to 80%')
  await expect(tip).toContainText(first.title??first.folder)
  await expect(tip).toContainText('Outside Spool; exact account not verified.')
  await expect(tip).toContainText('Check the catalog')
  await page.getByRole('button',{name:'Collapse sidebar'}).click()
  await expect(row).toHaveText('')
  await row.hover()
  await expect(tip).toContainText('Check the catalog')
})

test('the fleet map shows what the person does with an account beside what Spool may do with it',async({page})=>{
  const [claude,codex]=beside.sessions,own=page.locator('.tpMap .tpYou')
  const card=(name:string)=>page.locator('.tpSpot').filter({has:page.getByText(name,{exact:true})}).first()
  await page.setViewportSize({width:1280,height:1400})
  await demo(page,{outside:{...beside,sessions:[claude,{...codex,seen:claude.seen,working:true,agents:2}]}})
  // Spool cannot use Codex now, and the person works there all the same. Both can be read.
  await expect(card('Codex subscription').locator('small')).toHaveText('LimitedYou2')
  await expect(card('Codex subscription')).toHaveAttribute('title',/Limited until .*, Recent sessions, shop, Codex in a terminal, For 1h 0m, last sign .*, 2 agents of its own at work/)
  await expect(own).toHaveCount(1)
  // Where a job of Spool runs, its thread is there already, and the card names both.
  await expect(card('Claude subscription').locator('small')).toHaveText('WorkingYou3')
  await expect(card('Grok subscription').locator('small')).not.toContainText('You')
  // Nothing of it is cut off, neither here nor in a narrow window.
  const cut=()=>page.locator('.tpSpot small').filter({hasText:'You'}).evaluateAll(all=>all.filter(e=>e.scrollWidth>e.clientWidth).length)
  expect(await cut()).toBe(0)
  const parts=await card('Codex subscription').locator('small em').evaluateAll(all=>all.map(e=>{const {left,right,top}=e.getBoundingClientRect();return {left,right,top}}))
  expect(parts.slice(1).map((p,i)=>Math.round(p.left-parts[i].right))).toEqual([8,8])
  expect(new Set(parts.map(p=>Math.round(p.top))).size).toBe(1)
  await page.setViewportSize({width:820,height:1400})
  expect(await cut()).toBe(0)
})

test('a stopped observer cannot keep a stale session or its agents live',async({page})=>{
  const [first,second]=beside.sessions
  const snapshot={...calm.snapshot,accounts:calm.snapshot.accounts!.filter(a=>a.kind!=='Organization')}
  await page.setViewportSize({width:681,height:930})
  await page.addInitScript(()=>localStorage.setItem('spool.layout',JSON.stringify({version:2,rail:'open',wide:180})))
  await demo(page,{snapshot,outside:{...beside,sessions:[
    {...first,seen:first.seen-3600,agents:3,working:true},
    {...second,seen:second.seen+3600,agents:2,working:true}
  ]}})
  const pool=page.getByRole('region',{name:'Resource pool'})
  const claude=pool.getByRole('button',{name:/^Claude subscription/}),codex=pool.getByRole('button',{name:/^Codex subscription/})
  await expect(claude).toHaveAccessibleName(/Past sessions/)
  await expect(claude).not.toHaveAccessibleName(/Past sessions, 3 agents/)
  await expect(codex).not.toHaveAccessibleName(/sessions/)
  await expect(page.locator('.tpMap .tpYou')).toHaveCount(0)
  await claude.hover()
  await expect(page.getByRole('tooltip')).toContainText('3 agents last reported')
})

test('a session without a sign of life leaves the account on the map as it is',async({page})=>{
  await demo(page,{outside:beside})
  const card=(name:string)=>page.locator('.tpSpot').filter({has:page.getByText(name,{exact:true})})
  // Claude still has a sign of life, so every card of that account says so. Codex has none.
  await expect(card('Claude subscription').locator('small').filter({hasText:'You'})).not.toHaveCount(0)
  await expect(card('Codex subscription').locator('small')).not.toContainText('You')
  await expect(page.locator('.tpMap .tpYou')).toHaveCount(0)
})

real('the engine answers both questions of the app',async({page:_,native})=>{
  const ws=await native.invoke<{token:string}>({token:'',request:{op:'bootstrap'}}).catch(()=>null),token=ws?.token??''
  // A test never looks at the sessions of whoever runs it.
  expect(await native.invoke({token,request:{op:'outside'}})).toMatchObject({on:false,sessions:[]})
  await expect(native.invoke({token,request:{op:'outsideBrief',id:'chat-1'}})).rejects.toThrow()
})


test('Live distinguishes fresh outside and reported cloud activity from observed Spool calls',async({page})=>{
  const [first,second]=beside.sessions, now=beside.as_of
  const cloud={id:'devin:'+'a'.repeat(64),tool:'Devin',mark:'devin',source:'owner_local',observed_at:now-10,until:now+110,working:true}
  await demo(page,{activity:{as_of:now,since:0,unreadable:0,truncated:false,hands_stopped:false,runs:[]},outside:{...beside,sessions:[first,first,{...second,working:true},{...second,id:'future',seen:now+30,working:true}],reported_cloud:[cloud,cloud,{...cloud,id:'codex:'+'b'.repeat(64),tool:'Codex',mark:'codex',observed_at:now-120,until:now},{...cloud,id:'devin:'+'c'.repeat(64),observed_at:now+1,until:now+121}]}})
  await page.getByRole('navigation',{name:'Factory'}).getByRole('button',{name:'Live',exact:true}).click()
  await expect(page.getByRole('status').filter({hasText:'No Spool calls at work'})).toBeVisible()
  const reports=page.getByRole('region',{name:'Outside Spool activity'})
  await expect(reports.getByRole('listitem')).toHaveCount(2)
  await expect(reports).toContainText('Claude Code, activity observed outside Spool on this computer; provider session unverified')
  await expect(reports).toContainText('Devin, owner-local external cloud activity report; provider session unverified')
  await expect(reports).not.toContainText('Codex')
  await expect(reports).toContainText('Separate activity reports, not observed jobs')
  await expect(page.getByText('The queue is open. No call in the last hour.',{exact:true})).toBeVisible()
  await expect(reports.getByRole('button',{name:/stop/i})).toHaveCount(0)
})


test('Live keeps expired and future outside reports out of current activity',async({page})=>{
  const [first,second]=beside.sessions, now=beside.as_of
  await demo(page,{activity:{as_of:now,since:0,unreadable:0,truncated:false,hands_stopped:false,runs:[]},outside:{...beside,sessions:[{...first,seen:now-900},{...second,seen:now+1,working:true}]}})
  await page.getByRole('navigation',{name:'Factory'}).getByRole('button',{name:'Live',exact:true}).click()
  await expect(page.getByRole('status').filter({hasText:'All at rest'})).toBeVisible()
  await expect(page.getByRole('region',{name:'Outside Spool activity'})).toHaveCount(0)
})
