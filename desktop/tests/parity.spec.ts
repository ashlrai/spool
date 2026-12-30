// The app must show the same named facts as `spool status --json` of one factory.
// The fact list and the made-up factory are those of tests/parity_facts.rs.
import { writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { expect, type Page } from '@playwright/test'
import { visit } from './app'
import { answer, test } from './native'
import type { Snapshot } from '../src/types'

const python=process.platform==='win32'?'python':'python3'
const WORKER=`
import json, sys, time
from pathlib import Path
root = Path(sys.argv[1])
if sys.argv[2] == "meter":
    print(json.dumps({"version":1,"observed_at":int(time.time()),
        "windows":{"week":{"remaining_bps":4200,"reset_at":int(time.time())+86400}}}))
    raise SystemExit(0)
if "--probe" in sys.argv:
    print(json.dumps(dict(version=1, state="available", evidence="worker_ready")))
    raise SystemExit(0)
(root / "started").touch()
deadline = time.monotonic() + 20
while (root / "hold").exists() and time.monotonic() < deadline:
    time.sleep(0.02)
print(json.dumps(dict(brief="done", edits={"code": "fixed\\n"})))
`

/** Queue, capacity and plan facts in `spool status --json --jobs`. */
const STATUS=[
  '/queue/counts','/queue/units','/queue/paused','/queue/stopping','/queue/consumer_active',
  '/queue/ready_plans','/queue/jobs','/groups/here/slots','/groups/here/places','/groups/here/active',
  '/groups/here/remaining','/groups/here/limit','/groups/plan/slots','/groups/plan/places',
  '/groups/plan/remaining','/workers/solo/state','/workers/solo/slot_limit','/workers/paid/state',
  '/pending_reservations','/windows/week/kind','/windows/week/limit','/windows/week/remaining',
  '/windows/week/observed_remaining_bps','/windows/week/reset_at','/accounts',
] as const

/** Loop facts live in `spool improve status --json`. Status does not carry them. */
const LOOP=['/paused','/running','/landed','/waiting','/delivery/stage'] as const

type View=Record<string,unknown>

function plant(root:string){
  const worker=join(root,'worker.py')
  writeFileSync(worker,WORKER)
  writeFileSync(join(root,'code'),'broken\n')
  writeFileSync(join(root,'hold'),'')
  const cmd=(name:string)=>[python,'-I','-S',worker,root,name]
  writeFileSync(join(root,'pool.json'),JSON.stringify({
    version:1,default:'solo',
    windows:{week:{kind:'observed',limit:100,max_age_seconds:300}},
    collectors:{meter:{windows:['week'],command:cmd('meter')}},
    groups:{here:{billing:'local',slots:2,limit:30},plan:{billing:'subscription',slots:1,limit:20,windows:['week']}},
    resources:{
      solo:{group:'here',units:1,context_bytes:8192,probe:true,command:cmd('solo')},
      paid:{group:'plan',units:1,context_bytes:8192,probe:true,command:cmd('paid')},
    },
    actions:{solo:{writer:'solo'},paid:{writer:'paid'}},
  }))
  const check="import sys;sys.exit(open('code').read().replace('\\r','')!='fixed\\n')"
  writeFileSync(join(root,'m.json'),JSON.stringify({
    version:1,family:'repair',goal:'Fix the code file.',root:'.',
    files:['code'],writable:['code'],verify:[python,'-c',check],
    budget:2,timeout_ms:30000,allow_resources:['solo'],
  }))
}

function fact(view:unknown,path:string):unknown{
  return path.split('/').filter(Boolean).reduce<unknown>((node,key)=>
    node&&typeof node==='object'?(node as View)[key]:undefined,view)
}
function missing(view:unknown,facts:readonly string[]){
  return facts.filter(path=>fact(view,path)===undefined)
}
function without(view:unknown,path:string){
  const copy=structuredClone(view) as View
  const parts=path.split('/').filter(Boolean),key=parts.pop()!
  const node=parts.reduce<View>((at,part)=>at[part] as View,copy)
  delete node[key]
  return copy
}
function present(view:unknown,facts:readonly string[]){
  expect(missing(view,facts),JSON.stringify(view)).toEqual([])
  for(const path of facts)expect(missing(without(view,path),facts),path).toEqual([path])
}
function agree(app:unknown,cli:unknown,facts:readonly string[]){
  present(app,facts)
  present(cli,facts)
  for(const path of facts)expect(fact(app,path),path).toEqual(fact(cli,path))
}
function differs(app:unknown,cli:unknown,facts:readonly string[]){
  return facts.some(path=>JSON.stringify(fact(app,path))!==JSON.stringify(fact(cli,path)))
}
function job(jobs:unknown,id:string){
  const row=(jobs as {id:string;status:string}[]).find(item=>item.id===id)
  expect(row,id+' in '+JSON.stringify(jobs)).toBeTruthy()
  return row!
}
const n=(view:unknown,path:string)=>Number(fact(view,path)??0)
const detail=(page:Page,label:string)=>page.locator('.detail').filter({has:page.getByText(label,{exact:true})}).locator('div')

/** What the open app shows of the named facts, in the words of each page. */
async function shows(page:Page,status:Snapshot,loop:View){
  const queued=n(status,'/queue/counts/queued'),running=n(status,'/queue/counts/running')
  const work=page.getByRole('navigation',{name:'Factory'}).getByRole('button',{name:'Work',exact:true})
  if(queued)await expect(work).toContainText(queued+' waiting')
  else await expect(work.locator('.badge')).toHaveCount(0)
  await expect(page.locator('.systemState')).toContainText(status.queue.stopping?'Draining':status.queue.paused?'Paused':status.queue.consumer_active?(running?'Working':'Listening'):'Idle')

  await visit(page,'Queue')
  if(status.queue.paused)await expect(page.getByText('New work is paused')).toBeVisible()
  else if(!status.queue.consumer_active){
    await expect(page.getByRole('heading',{name:'Queue'})).toBeVisible()
    await expect(page.getByText('The queue is not running')).toBeVisible()
    if(queued)await expect(page.getByText(queued===1?'1 queued job.':queued+' queued jobs.')).toBeVisible()
  }else if(status.queue.stopping)await expect(page.getByText('The queue stops once the agents at work are done.')).toBeVisible()
  await expect(page.getByRole('button',{name:status.queue.paused?'Allow new work':'Pause new work'})).toBeVisible()
  for(const row of status.queue.jobs)await expect(page.locator('.jobName',{hasText:row.id}).first()).toBeVisible()
  if(running)await expect(page.getByRole('heading',{name:'Working now'})).toBeVisible()

  await visit(page,'Usage')
  const left=n(status,'/windows/week/observed_remaining_bps')/100
  await expect(page.locator('.rack')).toContainText(left+'% left')
  await expect(page.locator('.rack')).toContainText('Resets in')
  await expect(page.getByText(n(status,'/groups/here/remaining')+' of '+n(status,'/groups/here/limit')+' left')).toBeVisible()
  const plan=(status.accounts??[]).find(account=>account.id==='plan')
  expect(plan?.limits[0]?.percent_left).toBe(left)
  expect(plan?.limits[0]?.resets_at).toBe(fact(status,'/windows/week/reset_at'))

  await visit(page,'Everything')
  const solo=page.locator('.rsRow',{has:page.getByRole('button',{name:'solo',exact:true})})
  const paid=page.locator('.rsRow',{has:page.locator('.modelLine',{hasText:/^paid$/})})
  await expect(solo.locator('.rsState')).toContainText('Ready')
  await expect(paid.locator('.rsState')).toContainText('Ready')
  await expect(solo).toContainText(n(status,'/groups/here/remaining')+' of '+n(status,'/groups/here/limit')+' left')
  await expect(paid).toContainText(left+'% left')

  await solo.locator('.rsName').click()
  const sheet=page.getByRole('dialog')
  await sheet.getByText('Details').click()
  await expect(detail(page,'Configured group slots')).toHaveText(String(n(status,'/groups/here/slots')))
  await expect(detail(page,'Reserved group places')).toHaveText(String(n(status,'/groups/here/active')))
  await expect(detail(page,'Effective group places')).toContainText('of '+n(status,'/workers/solo/slot_limit')+' free')
  await expect(detail(page,'Effective group places')).toContainText(String(n(status,'/groups/here/places')))
  await sheet.getByRole('button',{name:'Close'}).click()

  await paid.locator('.rsName').click()
  await sheet.getByText('Details').click()
  await expect(detail(page,'Configured group slots')).toHaveText(String(n(status,'/groups/plan/slots')))
  await expect(detail(page,'Effective group places')).toContainText('of '+n(status,'/groups/plan/places')+' free')
  await sheet.getByRole('button',{name:'Close'}).click()

  await page.getByRole('button',{name:/Run queue|Resume/}).click()
  const start=page.getByRole('dialog')
  await expect(start.getByText('Waiting')).toBeVisible()
  const waiting=queued+n(status,'/queue/counts/blocked')+n(status,'/queue/counts/paused')+n(status,'/queue/counts/uncertain')+n(status,'/queue/counts/interrupted')
  await expect(start).toContainText(waiting===1?'1 job':waiting+' jobs')
  if(n(status,'/queue/ready_plans'))await expect(start).toContainText(n(status,'/queue/ready_plans')+(n(status,'/queue/ready_plans')===1?' plan':' plans'))
  await page.keyboard.press('Escape')

  await visit(page,'Improve')
  if(loop.paused)await expect(page.getByText('Paused now.')).toBeVisible()
  if(!loop.running)await expect(page.getByText('The loop is not running, so nothing moves on.')).toBeVisible()
  if(!loop.landed)await expect(page.getByText('Nothing has landed yet')).toBeVisible()
  else await expect(page.getByText(loop.landed+' change'+(loop.landed===1?'':'s')+' landed so far.')).toBeVisible()
  if(loop.waiting)await expect(page.getByText(loop.waiting===1?'1 idea waits.':loop.waiting+' ideas wait.')).toBeVisible()
  await expect(page.getByRole('heading',{name:'Delivery'})).toBeVisible()
  expect(loop.delivery&&(loop.delivery as View).stage).toBe(fact(loop,'/delivery/stage'))
}

test('the app shows the same named facts as spool status',async({page,native})=>{
  plant(native.root)
  native.cli('queue','add','m.json','--id','job')
  native.cli('improve','pause')
  const status=native.cli('status','--json','--jobs','--all-in','--refresh') as Snapshot
  const looped=native.cli('improve','status','--json') as View
  expect(status.queue.counts.queued).toBe(1)
  expect(job(status.queue.jobs,'job').status).toBe('queued')
  expect(looped.paused).toBe(true)
  expect(looped.running).toBe(false)
  expect(looped.landed).toBe(0)
  expect(looped.waiting).toBe(0)
  expect(fact(looped,'/delivery/stage')).toBe('idle')

  const seen:{snap?:Snapshot;loop?:View}={}
  await native.trust(true)
  await native.load(page,async(request,said)=>{
    if(request.op==='snapshot')seen.snap=said as Snapshot
    if(request.op==='improve')seen.loop=said as View
    return said
  })
  await expect(page.getByRole('navigation',{name:'Factory'})).toBeVisible()
  await expect.poll(()=>seen.snap).toBeTruthy()
  const inbox=page.getByRole('button',{name:'Not now'})
  if(await inbox.isVisible())await inbox.click()

  agree(seen.snap,status,STATUS)
  expect(job(seen.snap!.queue.jobs,'job').status).toBe(job(status.queue.jobs,'job').status)
  await visit(page,'Improve')
  await expect.poll(()=>seen.loop).toBeTruthy()
  agree(seen.loop,looped,LOOP)
  await shows(page,status,looped)

  // One number that differs is a failed comparison, on the snapshot and on the page.
  const drifted=structuredClone(status)
  drifted.queue.counts.queued=(drifted.queue.counts.queued??0)+1
  expect(differs(seen.snap,drifted,STATUS)).toBe(true)
  const shown=structuredClone(seen.snap!)
  shown.queue.counts.queued=drifted.queue.counts.queued
  await answer(page,'snapshot',shown)
  await visit(page,'Queue')
  await expect(page.getByRole('navigation',{name:'Factory'}).getByRole('button',{name:'Work',exact:true})).toContainText(shown.queue.counts.queued+' waiting')
  expect(shown.queue.counts.queued).not.toBe(status.queue.counts.queued)

  // Taking a named fact off what the app holds fails the presence check.
  for(const path of STATUS)expect(missing(without(seen.snap,path),STATUS),path).toEqual([path])
  for(const path of LOOP)expect(missing(without(seen.loop,path),LOOP),path).toEqual([path])
})
