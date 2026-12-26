import {expect,test,visit} from './app'
import {calm,demo} from './demo'
import {heldQuestion} from '../src/jobResponsibility'
import type {Entry,Job} from '../src/types'

const now=Math.floor(Date.now()/1000)
const job={...calm.snapshot.queue.jobs[0],id:'fixture-held-question',status:'held',reason:'asked',calling:undefined,writer:'opus',updated_at:now-120,pending:false,cancels:false} as Job
const q:Entry={id:'fixture-question',kind:'question',job:job.id,from:'codex',waiting:1,since:now-95,
  ask:'Which synthetic field should remain?',why:'Its job waits for your answer.',answers:[{id:'answer',label:'First',away:false}]}
const snapshot=(entries:Entry[],as_of=now)=>({...calm.snapshot,as_of,inbox:{...calm.snapshot.inbox,entries},queue:{...calm.snapshot.queue,counts:{held:1},all_counts:{held:1},jobs:[job]}})

test('a held receipt does not prove a question owner when evidence is absent or old',()=>{
  expect(heldQuestion(snapshot([q]),job,now,'')).toEqual({state:'confirmed',entry:q,at:q.since})
  expect(heldQuestion(snapshot([{...q,since:now+1}]),job,now,'')).toMatchObject({state:'confirmed',at:null})
  expect(heldQuestion(snapshot([q,{...q,job:'other'}]),job,now,'')).toEqual({state:'ambiguous'})
  for(const [entries,reason] of [[[],'missing'],[[{...q,waiting:0}],'missing'],[[{...q,job:'other'}],'missing'],[[q,{...q,id:'another'}],'ambiguous']] as [Entry[],string][])
    expect(heldQuestion(snapshot(entries),job,now,'')).toEqual({state:reason})
  expect(heldQuestion(snapshot([q],now-30),job,now,'')).toEqual({state:'stale'})
  expect(heldQuestion(snapshot([q],now+1),job,now,'')).toEqual({state:'stale'})
  expect(heldQuestion(snapshot([q]),job,now,'Read failed')).toEqual({state:'stale'})
  expect(heldQuestion(snapshot([q]),{...job,status:'blocked',reason:'disk_full'},now,'')).toBeNull()
  expect(heldQuestion(snapshot([q]),{...job,status:'verified'},now,'')).toBeNull()
})

test('mission shows the requester and routes to the existing question, without answering',async({page})=>{
  await page.setViewportSize({width:900,height:700})
  let answers=0
  const fixture={snapshot:snapshot([q]),get answer(){answers++;return {}}}
  await demo(page,fixture,now)
  expect(answers).toBe(0)
  await visit(page,job.id)
  const dialog=page.getByRole('dialog'), evidence=dialog.getByRole('region',{name:'Decision evidence'})
  await expect(evidence).toBeVisible()
  await expect(evidence).toContainText('Requester')
  await expect(evidence.getByTitle(q.from!)).toHaveText('codex (GPT-6.3-Astra medium)')
  await expect(evidence).toContainText('Named decision owner not recorded')
  await expect(evidence).toContainText(q.ask)
  const link=evidence.getByRole('button',{name:'Open question in Inbox'})
  await link.focus()
  await expect(link).toBeFocused()
  await page.keyboard.press('Enter')
  await expect(dialog).toHaveCount(0)
  await expect(page.getByRole('region',{name:'Needs you'})).toContainText(q.ask)
  await expect(page.getByRole('region',{name:'Needs you'}).getByRole('button',{name:'First',exact:true})).toBeVisible()
  expect(answers).toBe(0)
})

test('mission preserves an unresolved hold when no matching open question is recorded',async({page})=>{
  await demo(page,{snapshot:snapshot([{...q,waiting:0}])},now)
  await visit(page,job.id)
  const d=page.getByRole('dialog'), evidence=d.getByRole('region',{name:'Decision evidence'})
  await expect(evidence).toContainText('No current matching question is recorded')
  await expect(evidence.getByRole('button',{name:'Open question in Inbox'})).toHaveCount(0)
  await expect(evidence.getByRole('button',{name:'Refresh job status'})).toBeVisible()
  await expect(d.getByRole('button',{name:'Try again'})).toBeVisible()
  await expect(d.getByRole('button',{name:'Cancel job'})).toBeVisible()
})
