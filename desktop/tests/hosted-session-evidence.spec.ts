import {expect,test,visit} from './app'
import {calm,demo} from './demo'
import type {Issue,Job} from '../src/types'

const now=Math.floor(Date.now()/1000)
const row=(issue:Issue,calling:boolean,at=now-130):Job=>({...calm.snapshot.queue.jobs[0],id:'fixture-cloud-receipt',run:'fixture-cloud-receipt',status:'running',writer:'claude-cloud',
  pool_sha256:undefined,updated_at:at,calling:calling?{workers:['claude-cloud'],role:'writer',step:1,at}:undefined,away:issue}) as unknown as Job
const snapshot=(job:Job)=>({...calm.snapshot,as_of:now,queue:{...calm.snapshot.queue,counts:{},all_counts:{},jobs:[],away:[job],consumer_active:false}})
const issue:Issue={id:52,title:'Synthetic cloud proof',status:'It was asked to start a session.',by:'claude-cloud'}

test('a recorded cloud request is not proof its provider session started',async({page})=>{
  await demo(page,{snapshot:snapshot(row(issue,true))},now)
  await visit(page,'fixture-cloud-receipt')
  const d=page.getByRole('dialog')
  await expect(d).toContainText('Recorded status')
  await expect(d).toContainText('Request recorded')
  await expect(d).toContainText('Last recorded status')
  await expect(d).toContainText(issue.status)
  await expect(d).toContainText('Current provider activity is not confirmed')
  await expect(d).toContainText('No session link is recorded. This does not establish whether the session began.')
  await expect(d).not.toContainText('writing,')
  await expect(d.getByRole('button',{name:'Copy link to session'})).toHaveCount(0)
})

test('a saved provider link remains usable without implying a live reading',async({page})=>{
  const saved={...issue,status:'A session works on it.',session:'https://example.invalid/session/fixture',pull:'https://example.invalid/pull/1'}
  await demo(page,{snapshot:snapshot(row(saved,false))},now)
  await visit(page,'fixture-cloud-receipt')
  const d=page.getByRole('dialog')
  await expect(d).toContainText('Ledger time')
  await expect(d).toContainText('Current provider activity is not confirmed')
  await expect(d).toContainText(saved.status)
  await expect(d.getByRole('button',{name:'Copy link to session'})).toBeVisible()
  await expect(d.getByRole('button',{name:'Copy link to pull request'})).toBeVisible()
  await expect(d.getByText('No session link is recorded.',{exact:false})).toHaveCount(0)
})

test('a future request timestamp never invents an observed age',async({page})=>{
  await demo(page,{snapshot:snapshot(row(issue,true,now+120))},now)
  await visit(page,'fixture-cloud-receipt')
  const d=page.getByRole('dialog')
  await expect(d).toContainText('Request recorded')
  await expect(d).toContainText('Not recorded')
  await expect(d).toContainText('Current provider activity is not confirmed')
})

test('a session that was only asked to start waits for that, and no call broke off',async({page})=>{
  await demo(page,{snapshot:snapshot({...row(issue,false),status:'uncertain',reason:'unconfirmed_dispatch'} as Job)},now)
  await visit(page,'Queue')
  await expect(page.getByRole('table',{name:'Waiting for a cloud session to start'})).toBeVisible()
  await expect(page.getByRole('main')).not.toContainText('a call broke off')
})
