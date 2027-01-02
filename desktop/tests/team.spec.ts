import { type Page } from '@playwright/test'
import { expect, soon, test, visit } from './app'
import type { BusReport } from '../src/Bus'
import type { Renewal } from '../src/Renewal'
import type { TeamReport } from '../src/Team'
import type { Operation, Snapshot } from '../src/types'

async function workspace(page:Page,mode:'off'|'private'|'team'='team',worker?:{billing:string; allIn?:boolean; peer?:string; followUp?:boolean; target?:'checked'|'offline'}){
  const token='a'.repeat(64)
  const hash='b'.repeat(64)
  const now=Math.floor(Date.now()/1000)
  const snapshot:Snapshot={
    pool_sha256:hash,as_of:now,all_in:false,live:false,status:'ok',message:'',next:'',pending_reservations:0,
    windows:{},collectors:{},disabled_workers:{},mix:{calls:{}},
    workers:{},actions:{},eligible_actions:{},groups:{},
    queue:{counts:{},all_counts:{},units:0,consumer_active:false,stopping:false,paused:false,
      other_pool_pending:0,unreadable:0,ready_plans:0,last_verified_at:null,jobs:[]},
  }
  const report:TeamReport={
    version:1,pool_sha256:hash,enabled:mode!=='off',share_all:mode==='team',revision:7,
    agents:[
      {id:'operator',role:'human',provider:'spool',channel:'desktop',pending:1},
      {id:'leader',role:'leader',provider:'spool',channel:'leader',pending:0},
      {id:'devin',role:'worker',provider:'devin',channel:'cli',worker:'devin',parent:'leader',pending:1},
    ],
    memories:[
      {id:'handoff',author:'leader',source:'agent',revision:6,updated_at:now-50,bytes:13,sha256:'1'.repeat(64)},
      {id:'obsolete',author:'operator',source:'operator',revision:3,updated_at:now-98,expires_at:now-20,bytes:3,sha256:'2'.repeat(64)},
    ],
    messages:[
      {id:'agent-update',from:'leader',to:'devin',at:now-1},
      {id:'incoming',from:'leader',to:'operator',at:now-62},
    ],
  }
  if(worker){
    const funding={free_slots:1,funded:5,paused:false,spend_by:null,next_hour:null,limiting_groups:[],limiting_windows:[]}
    snapshot.all_in=worker.allIn??false
    snapshot.actions.answer={readers:[],writer:'devin'}
    snapshot.workers.devin={billing:worker.billing,remote:!!worker.peer,group:'test',windows:[],state:'ready',
      peer:worker.peer??null,blocked:null,probe:true,model:null,capabilities:[],units:3,
      context_bytes:16_384,slot_limit:1,observation:null,funding}
    if(worker.target){
      const w=snapshot.workers.devin
      w.target={kind:'vm',provider:'devin'}
      snapshot.live=worker.target==='checked'
      if(snapshot.live)w.observation={state:'available',evidence:'worker_ready',checked_at:now-1}
      else {w.state='blocked';w.blocked='execution target requires --live: devin'}
    }
    if(worker.followUp)report.messages[1].from='devin'
    report.messages.push({id:'request',from:'operator',to:'devin',at:now,...(worker.followUp?{reply_to:'incoming'}:{})})
  }
  let turns:unknown[]=[]
  const calls:Operation[]=[]
  const errors:string[]=[]
  const copies:string[]=[]
  const sender={loseResponse:false,outcome:'verified',snapshots:0}
  const batch:{respond?:(op:Extract<Operation,{op:'teamWork'}>)=>unknown}={}
  const read={body:'Private draft',hash,sha256:'1'.repeat(64)}
  const network:{data?:BusReport}={}
  type Wait={request:Extract<Operation,{op:'teamWait'}>;wake:(head:number)=>void;fail:()=>void}
  const watch={reads:0,waits:[] as Wait[]}
  page.on('pageerror',e=>errors.push(e.message))
  await page.exposeFunction('copyFixture',(value:string)=>copies.push(value))
  await page.exposeFunction('teamFixture',(frame:{token:string;request:Operation})=>{
    const r=frame.request
    if(r.op==='bootstrap')return {name:'Test',file:'/test/pool.json',token,access:{trusted:true,allIn:!!worker?.allIn,autoRefresh:false}}
    if(r.op==='catalog')return {open:0,covered:0,challenges:[]}
    if(r.op==='outside')return {on:false,sessions:[]}
    if(r.op==='restart'){calls.push(r);return null}
    if(frame.token!==token)errors.push('Wrong factory')
    if(r.op==='history')return {turns,unreadable:0}
    // Nothing to see yet of an answer.
    if(r.op==='trace')return []
    if(r.op==='snapshot'){sender.snapshots++;return snapshot}
    if(r.op==='compute')return {version:1,as_of:now,pool_sha256:hash,machines:{}}
    if(r.op==='team'){watch.reads++;return report}
    if(r.op==='teamWait')return new Promise<number>((wake,reject)=>{
      watch.waits.push({request:r,wake,fail:()=>reject(Error('Cursor outside retention'))})
    })
    if(r.op==='bus'&&network.data)return network.data
    calls.push(r)
    switch(r.op){
      case 'slackReview':return {state:'local_hold'}
      case 'lead':{
        const source=report.messages.find(m=>m.id===r.focus?.id)
        if(r.focus&&(!source||r.focus.revision!==report.revision))throw Error('Team changed')
        const turn={id:r.id,status:'verified',message:r.message,answer:'Run the independent check.',writer:r.resources[0],
          at:now,action:'none',units:3,handoffs:0,...(source?{focus:{id:source.id,from:source.from}}:{})}
        turns=[turn,...turns]
        if(sender.loseResponse)throw Error('Receipt lost')
        return turn
      }
      case 'teamInit':report.enabled=true;report.share_all=r.shareAll;break
      case 'teamSharing':report.share_all=r.shareAll;break
      case 'teamRead':return {pool_sha256:read.hash,id:r.id,text:read.body,sha256:read.sha256}
      case 'chooseTeamMission':return {
        id:'team-'+'f'.repeat(64),token:'d'.repeat(64),poolHash:hash,inputHash:'1'.repeat(64),
        family:'repair',file:'/sample/mission.json',root:'/sample',goal:'Pass the independent checks.',
        files:['code'],writable:['code'],verify:['check','code'],guardCommands:[],verifyFiles:[],
        resources:['devin'],guards:0,budget:6,attempts:2,
        handoff:{id:r.messageId,agent:'devin',worker:'devin',revision:r.revision},
      }
      case 'submit':return {accepted:true,duplicate:false}
      case 'teamAck':report.messages.find(m=>m.id===r.id)!.acknowledged_at=now;break
      case 'teamRemember':{
        const existing=report.memories.find(m=>m.id===r.id)
        if(existing&&existing.sha256!==r.expect)throw Error('Version mismatch')
        report.memories=report.memories.filter(m=>m.id!==r.id)
        report.memories.push({id:r.id,author:'operator',source:'operator',revision:report.revision+1,
          bytes:Buffer.byteLength(r.text),sha256:'3'.repeat(64),updated_at:now})
        break
      }
      case 'teamSend':report.messages.push({id:r.id,from:'operator',to:r.to,at:now,reply_to:r.replyTo});break
      case 'teamWork':
        if(!batch.respond)throw Error('Unconfirmed result')
        return batch.respond(r)
      case 'teamRespond':{
        if(sender.loseResponse)throw Error('Interrupted')
        const receipt={run:'answer-123',writer:'devin',units:3,handoffs:0}
        if(sender.outcome!=='verified')return {id:receipt.run,status:sender.outcome,units:3}
        report.messages.find(m=>m.id===r.id)!.acknowledged_at=now
        report.messages.push({id:'reply-123',from:'devin',to:'operator',at:now,reply_to:r.id,receipt})
        report.revision++
        return {status:'verified',id:receipt.run,reply_id:'reply-123',...receipt}
      }
      case 'teamForget':report.memories=report.memories.filter(m=>m.id!==r.id||m.sha256!==r.expect);break
      case 'teamSync':report.roster={state:'partial',members:7,links:0,hierarchy:'unknown',truncated:true,observed_at:now};break
      default:errors.push(r.op);return null
    }
    report.revision++
    if(r.op==='teamSend'&&sender.loseResponse)throw Error('Response interrupted')
    return report
  })
  await page.addInitScript(()=>{
    Object.defineProperty(navigator,'platform',{value:'MacIntel'})
    const shell=window as unknown as {teamFixture:(frame:unknown)=>Promise<unknown>;copyFixture:(value:string)=>Promise<number>}
    Object.defineProperty(navigator,'clipboard',{value:{writeText:(value:string)=>shell.copyFixture(value)}})
    Object.defineProperty(window,'__TAURI_INTERNALS__',{value:{invoke:(command:string,frame:unknown)=>{
      if(command!=='dispatch')throw Error('Unexpected command')
      return shell.teamFixture(frame)
    }}})
  })
  await page.goto('/')
  await visit(page,'Shared memory')
  const team=page.getByRole('region',{name:'Team workspace'})
  await expect(team).toBeVisible()
  expect(calls).toEqual([])
  const button=(name:string)=>team.getByRole('button',{name,exact:true})
  const dialog=team.getByRole('dialog')
  return {team,button,dialog,report,calls,errors,read,copies,sender,batch,snapshot,network,watch}
}

test('initialize local-only, bind sharing to a current revision, and check a local roster explicitly',async({page})=>{
  const {team,button,calls,errors,report}=await workspace(page,'off')
  await expect(team.getByRole('radio',{name:/Local only/})).toBeChecked()
  await button('Initialize team').click()
  await expect(team.getByText('2 memories for you alone',{exact:true})).toBeVisible()
  expect(calls).toEqual([{op:'teamInit',shareAll:false}])
  await button('Local mailbox 2').click()
  await expect(button('New message')).toBeDisabled()
  await button('Members 3').click()
  await expect(button('Write to devin')).toBeDisabled()
  await button('Sharing').click()
  await expect(team.getByText(/There are 2 saved/)).toBeVisible()
  report.revision++
  await button('Refresh team metadata').click()
  await expect(button('Share with all workers')).toBeDisabled()
  await expect(team.getByRole('alert')).toContainText('The team changed')
  await button('Cancel').click()
  await button('Sharing').click()
  await button('Share with all workers').click()
  await expect(button('Write to devin')).toBeEnabled()
  expect(calls.at(-1)).toEqual({op:'teamSharing',shareAll:true,revision:9})
  await button('Read Grok Bot roster').click()
  await expect(team.getByText(/Partial roster/)).toBeVisible()
  expect(calls.at(-1)).toEqual({op:'teamSync'})
  expect(errors).toEqual([])
})

test('private memory edits use the revealed digest and enforce UTF-8 limits',async({page})=>{
  const {team,button,dialog,calls,errors}=await workspace(page)
  await expect(team).not.toContainText('Private draft')
  await button('Read memory handoff').click()
  await expect(dialog).toContainText('Private draft')
  expect(calls.at(-1)).toEqual({op:'teamRead',kind:'memory',id:'handoff'})
  await button('Edit memory').click()
  await expect(dialog.getByLabel('Memory ID')).toBeDisabled()
  await expect(button('Save memory')).toBeDisabled()
  const input=dialog.getByLabel('Memory text')
  await input.fill('🍀'.repeat(1025))
  await expect(dialog).toContainText('4,100 / 4,096 bytes')
  await expect(button('Save memory')).toBeDisabled()
  await input.fill('Edited note')
  await button('Save memory').click()
  await expect(dialog).toHaveCount(0)
  await expect(team).not.toContainText('Edited note')
  expect(calls.at(-1)).toEqual({op:'teamRemember',id:'handoff',shareAll:true,expect:'1'.repeat(64),text:'Edited note'})
  await button('New memory').click()
  await dialog.getByLabel('Memory ID').fill('-bad')
  await dialog.getByLabel('Memory text').fill('One line\nNext line')
  await expect(button('Save memory')).toBeDisabled()
  await dialog.getByLabel('Memory ID').fill('handoff')
  await expect(button('Save memory')).toBeDisabled()
  await dialog.getByLabel('Memory ID').fill('new-id')
  await button('Save memory').click()
  await expect(button('Read memory new-id')).toBeVisible()
  expect(calls.at(-1)).toEqual({op:'teamRemember',id:'new-id',shareAll:true,text:'One line\nNext line'})
  expect(errors).toEqual([])
})

test('a long list shows its start, and a keyboard goes on at the first new row',async({page})=>{
  const {team,button,report}=await workspace(page)
  report.memories=Array.from({length:43},(_,i)=>({...report.memories[0],id:'decision-'+i,updated_at:1e9-i}))
  await button('Refresh team metadata').click()
  const rows=team.getByRole('button',{name:/^Read memory/})
  await expect(rows).toHaveCount(40)
  await button('Show 3 more').press('Enter')
  await expect(rows).toHaveCount(43)
  await expect(rows.nth(40)).toBeFocused()
  await expect(team.getByRole('button',{name:/^Show/})).toHaveCount(0)
  // Another search starts at the top again.
  await team.getByRole('textbox',{name:'Search memories'}).fill('decision')
  await expect(rows).toHaveCount(40)
})

test('names in a column start at one line, whatever mark they have',async({page})=>{
  const {team}=await workspace(page)
  const names=team.locator('.tmIdentity>span')
  await expect(names).toHaveText(['Leader','You'])
  const [leader,you]=await names.evaluateAll(all=>all.map(e=>e.getBoundingClientRect().left))
  expect(Math.abs(leader-you)).toBeLessThan(1)
})

test('a memory that changes while somebody edits it leaves them their words',async({page})=>{
  await page.clock.install()
  const {button,dialog,report,calls,errors}=await workspace(page),mine='Private draft. And three paragraphs that took ten minutes.'
  await button('Read memory handoff').click()
  await button('Edit memory').click()
  await dialog.getByLabel('Memory text').fill(mine)
  Object.assign(report.memories.find(m=>m.id==='handoff')!,{revision:7,sha256:'4'.repeat(64)})
  report.revision++
  await soon(page,expect=>expect(dialog.getByRole('alert')).toContainText('changed or expired while you wrote'))
  await expect(dialog.getByLabel('Memory text')).toHaveValue(mine)
  await expect(button('Save memory')).toHaveCount(0)
  expect(calls.filter(call=>call.op==='teamRemember')).toEqual([])
  expect(errors).toEqual([])
})

test('stale or mismatched detail stays hidden and removal never reads an expired body',async({page})=>{
  const {team,button,dialog,calls,errors,read}=await workspace(page)
  const secret='This text belongs to an unrelated pool'
  read.body=secret
  read.hash='z'.repeat(64)
  await button('Read memory handoff').click()
  await expect(team.getByRole('alert')).toContainText('This entry changed')
  await expect(team).not.toContainText(secret)
  await expect(dialog).toHaveCount(0)
  read.hash='b'.repeat(64)
  read.sha256='f'.repeat(64)
  await button('Read memory handoff').click()
  await expect(team.getByRole('alert')).toContainText('This entry changed')
  await expect(team).not.toContainText(secret)
  const count=calls.length
  await button('Review expired memory obsolete').click()
  await expect(dialog).toContainText('Previously dispatched work')
  expect(calls.length).toBe(count)
  await button('Confirm removal').click()
  await expect(button('Review expired memory obsolete')).toHaveCount(0)
  expect(calls.at(-1)).toEqual({op:'teamForget',id:'obsolete',expect:'2'.repeat(64)})
  expect(errors).toEqual([])
})

test('the recipient picker explains who can answer before any handoff is queued',async({page})=>{
  const {dialog,report,button,calls,errors}=await workspace(page,'team',{billing:'local'})
  report.agents.push({id:'room',provider:'slack',channel:'slack',role:'agent',pending:0})
  await button('Refresh team metadata').click()
  await button('Local mailbox 3').click()
  await button('New message').click()
  const recipient=dialog.getByLabel('Recipient')
  await recipient.selectOption('devin')
  await expect(dialog).toContainText('review one local call with Devin for 3 units')
  await recipient.selectOption('room')
  await expect(dialog).toContainText('This contact has no enabled worker')
  await recipient.selectOption('leader')
  await expect(dialog).toContainText('next leader turn')
  await button('Close private detail').click()
  expect(calls).toEqual([])
  expect(errors).toEqual([])
})

test('the picker warns about a disabled spending mode while keeping local mail available',async({page})=>{
  const {button,dialog,calls,errors}=await workspace(page,'team',{billing:'subscription'})
  await button('Members 3').click()
  await button('Write to devin').click()
  await expect(dialog).toContainText('This worker needs all-in access.')
  await dialog.getByLabel('Message text').fill('Review this locally.')
  await expect(dialog.getByRole('button',{name:/Send locally/})).toBeEnabled()
  expect(calls).toEqual([])
  expect(errors).toEqual([])
})

test('the local mailbox preserves event order and the exact parent when clocks go back',async({page})=>{
  await page.setViewportSize({width:585,height:700})
  const {team,report,button,calls,errors}=await workspace(page)
  const at=report.messages[0].at
  report.messages=[
    {id:'late',from:'devin',to:'operator',reply_to:'first',at:at-3600},
    {id:'second',from:'operator',to:'devin',at},
    {id:'first',from:'operator',to:'devin',at},
  ]
  report.revision++
  await button('Refresh team metadata').click()
  await button('Local mailbox 3').click()
  const rows=team.getByRole('button',{name:/^Read message /})
  await expect(rows).toHaveText([/late, reply to first/,/second/,/first/])
  await team.getByLabel('Local mailbox filter').selectOption('inbox')
  await expect(rows).toHaveText([/late, reply to first/])
  await expect(rows).not.toContainText('second')
  await expect.poll(()=>page.locator('main').evaluate(e=>e.scrollWidth-e.clientWidth)).toBeLessThanOrEqual(1)
  expect(calls).toEqual([])
  expect(errors).toEqual([])
})

test('the local mailbox wakes on a durable change and recovers a gap without reading or replaying mail',async({page})=>{
  await page.clock.install()
  const {team,report,button,calls,errors,watch}=await workspace(page)
  const wait=async(n:number,after:number)=>{
    await expect.poll(()=>watch.waits.length,{timeout:5000}).toBe(n)
    const row=watch.waits[n-1]
    expect(row.request).toEqual({op:'teamWait',poolSha256:report.pool_sha256,after})
    return row
  }
  await button('Local mailbox 2').click()
  await button('Show only these').click()
  report.bus_head=41
  await button('Refresh team metadata').click()
  const old=await wait(1,41)
  // A manual refresh overtakes the wait. Neither a second wait nor a stale read.
  report.bus_head=45
  report.revision++
  await button('Refresh team metadata').click()
  await expect(button('Refresh team metadata')).toBeEnabled()
  await page.clock.fastForward(750)
  expect(watch.waits).toHaveLength(1)
  const before=watch.reads
  old.wake(43)
  const next=await wait(2,45)
  expect(watch.reads).toBe(before)
  const rows=team.getByRole('button',{name:/^Read message /})
  const at=report.messages[0].at
  report.messages.unshift({id:'late',from:'devin',to:'operator',reply_to:'first',at:at-3600},
    {id:'second',from:'operator',to:'devin',at},{id:'first',from:'operator',to:'devin',at})
  report.revision+=3
  report.bus_head=48
  next.wake(48)
  await expect(rows).toHaveText([/late, reply to first/,/incoming/])
  const replay=await wait(3,48)
  replay.wake(48)
  const gap=await wait(4,48)
  expect(watch.reads).toBe(before+1)
  report.revision+=5000
  report.bus_head=5048
  report.messages[0].acknowledged_at=at
  gap.fail()
  await expect(rows.first()).toContainText('Acknowledged')
  const retry=await wait(5,5048)
  expect(watch.reads).toBe(before+2)
  await expect(rows).toHaveCount(2)
  // A second failure without progress leaves the ordinary fallback in charge.
  retry.fail()
  await page.clock.fastForward(1000)
  expect(watch.reads).toBe(before+2)
  report.share_all=false
  report.revision++
  await page.clock.fastForward(10000)
  await expect(button('New message')).toBeDisabled()
  await page.clock.fastForward(500)
  expect(watch.waits).toHaveLength(5)
  expect(calls).toEqual([])
  expect(errors).toEqual([])
})

test('Spool restarts for its update while the page waits for team events',async({page})=>{
  const {report,button,calls,errors,watch}=await workspace(page)
  report.bus_head=41
  await button('Refresh team metadata').click()
  await expect.poll(()=>watch.waits.length).toBe(1)
  const ready:Renewal={answer:'0.2.0 is ready.',on:true,version:'0.1.0',latest:'0.2.0',notes:[],ready:'0.2.0',works:false,asks:false,agreed:false,
    failed:null,registered:false,computers:[]}
  await page.evaluate(detail=>{window.dispatchEvent(new CustomEvent('spool-update',{detail}))},ready)
  await page.getByRole('button',{name:'Restart now',exact:true}).click()
  await expect.poll(()=>calls.map(c=>c.op)).toEqual(['restart'])
  expect(watch.waits).toHaveLength(1)
  expect(errors).toEqual([])
})

test('mail remains local and only the operator’s incoming messages offer reply or acknowledgement',async({page})=>{
  await page.setViewportSize({width:810,height:685})
  const {team,button,dialog,calls,errors}=await workspace(page)
  await button('Local mailbox 2').click()
  await button('Read message agent-update').click()
  await expect(dialog).toContainText('Private draft')
  await expect(button('Reply')).toHaveCount(0)
  await expect(button('Acknowledge')).toHaveCount(0)
  await dialog.press('Escape')
  await expect(team).not.toContainText('Private draft')
  await button('Show only these').click()
  await expect(button('Read message agent-update')).toHaveCount(0)
  await button('Read message incoming').click()
  await button('Reply').click()
  const recipient=dialog.getByLabel('Recipient')
  await expect(recipient).toHaveValue('leader')
  await expect(recipient).toBeDisabled()
  await expect(recipient).toHaveCSS('opacity','0.6')
  await expect(dialog.getByLabel('Message text')).toHaveValue('')
  await dialog.getByLabel('Message text').fill('Local reply')
  await button('Send locally').click()
  await expect(team).toContainText('Delivered to Leader in the local mailbox.')
  expect(calls.at(-1)).toEqual({op:'teamSend',to:'leader',id:expect.stringMatching(/^mail-[a-f0-9-]+$/),replyTo:'incoming',text:'Local reply'})
  await button('Show only these').click()
  await button('Read message incoming').click()
  await button('Acknowledge').click()
  await expect(team).toContainText('Message acknowledged.')
  expect(calls.at(-1)).toEqual({op:'teamAck',id:'incoming'})
  await button('Members 3').click()
  await button('Write to devin').click()
  await expect(dialog.getByLabel('Recipient')).toHaveValue('devin')
  await dialog.getByLabel('Message text').fill('Check the tests')
  await button('Send locally').click()
  await expect(team).toContainText('Delivered to Devin in the local mailbox.')
  expect(calls.at(-1)).toEqual({op:'teamSend',to:'devin',id:expect.any(String),text:'Check the tests'})
  await expect.poll(()=>page.locator('main').evaluate(e=>e.scrollWidth-e.clientWidth)).toBeLessThanOrEqual(1)
  expect(errors).toEqual([])
})

test('copy a reviewed draft without disclosing the original message or changing a local receipt',async({page})=>{
  const {button,dialog,calls,errors,copies}=await workspace(page)
  await button('Local mailbox 2').click()
  await button('Read message incoming').click()
  await button('Prepare draft').click()
  await expect(button('Copy draft')).toBeDisabled()
  const target=dialog.getByLabel('Draft for')
  await target.selectOption('instinct')
  const review=dialog.getByRole('checkbox')
  await review.check()
  await dialog.getByLabel('Draft text').fill('Approved handoff')
  await expect(review).not.toBeChecked()
  await expect(button('Copy draft')).toBeDisabled()
  await review.check()
  await button('Copy draft').click()
  await expect(dialog.getByRole('status')).toContainText('Nothing was sent.')
  expect(copies).toEqual(['Spool handoff for Instinct\n\nApproved handoff'])
  await target.selectOption('grok')
  await expect(review).not.toBeChecked()
  await expect(button('Copy draft')).toBeDisabled()
  await review.check()
  await button('Copy draft').click()
  await expect(dialog.getByRole('status')).toContainText('Nothing was sent.')
  expect(copies.at(-1)).toBe('Spool handoff for Grok Bot\n\nApproved handoff')
  await button('View local receipt incoming').click()
  await expect(dialog).toContainText('Private draft')
  await expect(button('Acknowledge')).toBeVisible()
  expect(calls).toEqual([{op:'teamRead',kind:'message',id:'incoming'}])
  expect(errors).toEqual([])
})

test('lost local mailbox response checks the original ID before allowing another send',async({page})=>{
  const {button,dialog,sender,calls,errors}=await workspace(page)
  sender.loseResponse=true
  await button('Members 3').click()
  await button('Write to devin').click()
  await dialog.getByLabel('Message text').fill('A unique instruction')
  await button('Send locally').click()
  await expect(dialog).toContainText('is already in the local mailbox')
  await expect(button('Send locally')).toBeDisabled()
  expect(calls.filter(r=>r.op==='teamSend')).toHaveLength(1)
  expect(errors).toEqual([])
})

test('one explicit local reply refreshes the ledger and retains a linked receipt',async({page})=>{
  const {team,button,dialog,calls,errors,sender,read}=await workspace(page,'team',{billing:'local'})
  await button('Local mailbox 3').click()
  await button('Read message request').click()
  await expect(dialog).toContainText('1 funded call, 3 units')
  expect(calls).toEqual([{op:'teamRead',id:'request',kind:'message'}])
  const before=sender.snapshots
  await button('Run with Devin').click()
  await expect(dialog).toContainText('Verified reply from Devin')
  await expect(dialog).toContainText('1 call, 3 units')
  await expect.poll(()=>sender.snapshots).toBeGreaterThan(before)
  expect(calls.at(-1)).toEqual({op:'teamRespond',id:'request'})
  await expect(button('Run with Devin')).toHaveCount(0)
  read.body='X'.repeat(5000)
  await button('Open verified reply').click()
  await expect(dialog).toContainText(read.body)
  await expect(dialog).toContainText('Verified reply from Devin')
  await expect(button('Acknowledge')).toBeVisible()
  await button('Reply').click()
  await expect(dialog).toContainText('Thread replies stay in the mailbox')
  await expect(dialog).not.toContainText('review one local call')
  await button('Cancel').click()
  await expect(team).not.toContainText(read.body)
  read.body='Private draft'
  await button('Read message request').click()
  await expect(button('Open verified reply')).toBeVisible()
  await expect(button('Run with Devin')).toHaveCount(0)
  expect(calls.filter(r=>r.op==='teamRespond')).toHaveLength(1)
  expect(errors).toEqual([])
})

for(const worker of [{billing:'local',peer:'remote'},{billing:'subscription'},{billing:'api',allIn:true}]){
  test('an out-of-scope '+worker.billing+' handoff cannot run from shared memory',async({page})=>{
    const {button,dialog,errors,calls}=await workspace(page,'team',worker)
    await button('Local mailbox 3').click()
    await expect(button('Review worker replies')).toHaveCount(0)
    await button('Read message request').click()
    await expect(dialog).toContainText(worker.billing==='api'?'API workers are unavailable':'needs all-in access')
    await expect(button('Run with Devin')).toHaveCount(0)
    expect(calls).toEqual([{op:'teamRead',kind:'message',id:'request'}])
    expect(errors).toEqual([])
  })
}

test('a hosted reply stays selected through an offline poll but loses eligibility when funding runs out',async({page})=>{
  await page.clock.install()
  const {snapshot,dialog,button,calls,errors}=await workspace(page,'team',{billing:'subscription',allIn:true,target:'checked'})
  await button('Local mailbox 3').click()
  await button('Review worker replies').click()
  await dialog.getByRole('checkbox').check()
  await button('Review selected').click()
  await expect(dialog).toContainText('Devin VM, will recheck before dispatch')
  await expect(button('Run 1 reply')).toBeEnabled()
  const w=snapshot.workers.devin
  snapshot.live=false
  w.state='blocked'
  w.blocked='execution target requires --live: devin'
  w.observation=null
  await page.clock.fastForward(4000)
  await expect(dialog).toContainText('Devin VM, live check required')
  await expect(button('Run 1 reply')).toBeEnabled()
  w.funding.funded=0
  await page.clock.fastForward(4000)
  await expect(dialog.getByRole('alert')).toContainText('The team or worker availability changed')
  await expect(button('Run 1 reply')).toHaveCount(0)
  expect(calls).toEqual([])
  expect(errors).toEqual([])
})

test('a hosted worker can be reviewed offline and requires an explicit check and run',async({page})=>{
  const {dialog,button,calls,errors}=await workspace(page,'team',{billing:'subscription',allIn:true,target:'offline'})
  await button('Members 3').click()
  await button('Write to devin').click()
  await expect(dialog.getByRole('option',{name:'devin, live check required'})).toHaveCount(1)
  await button('Cancel').click()
  await button('Local mailbox 3').click()
  await button('Read message request').click()
  await expect(dialog).toContainText('Devin VM, live check required')
  expect(calls).toEqual([{op:'teamRead',kind:'message',id:'request'}])
  await button('Check and run with Devin').click()
  await expect(dialog).toContainText('Verified reply from Devin')
  expect(calls.filter(r=>r.op==='teamRespond')).toEqual([{op:'teamRespond',id:'request'}])
  expect(errors).toEqual([])
})

test('hosted review rejects unsupported, busy, mismatched, unknown and stale targets',async({page})=>{
  await page.clock.install()
  const {snapshot,dialog,button,calls,errors,sender}=await workspace(page,'team',{billing:'subscription',allIn:true,target:'offline'})
  await button('Local mailbox 3').click()
  await button('Read message request').click()
  await expect(button('Check and run with Devin')).toBeEnabled()
  const w=snapshot.workers.devin
  async function blocked(reason:string){
    const before=sender.snapshots
    snapshot.as_of=await page.evaluate(()=>Math.floor(Date.now()/1000))
    await page.clock.fastForward(4000)
    await expect.poll(()=>sender.snapshots).toBeGreaterThan(before)
    await expect(dialog).toContainText(reason)
    await expect(button('Check and run with Devin')).toHaveCount(0)
  }
  w.probe=false
  await blocked('A solo route with a readiness check is required')
  w.probe=true
  w.funding.free_slots=0
  await blocked('Waiting for worker capacity')
  w.funding.free_slots=1
  w.blocked='execution target requires --live: someone-else'
  await blocked('Target unavailable or unconfirmed')
  snapshot.live=true
  w.blocked='probe unknown: devin (target_unconfirmed)'
  w.observation={state:'unknown',evidence:'target_unconfirmed',checked_at:snapshot.as_of}
  await blocked('Target status unknown')
  snapshot.live=false
  w.blocked='execution target requires --live: devin'
  w.observation=null
  await blocked('Target status unknown')
  snapshot.live=true
  w.state='ready'
  w.blocked=null
  w.observation={state:'available',evidence:'worker_ready',checked_at:snapshot.as_of-30}
  await blocked('The target check is stale')
  expect(calls).toEqual([{op:'teamRead',kind:'message',id:'request'}])
  expect(errors).toEqual([])
})

for(const outcome of ['uncertain','interrupted']){
  test('an '+outcome+' handoff is held across tab changes',async({page})=>{
    const {button,dialog,sender,calls,errors}=await workspace(page,'team',{billing:'subscription',allIn:true})
    sender.outcome=outcome
    sender.loseResponse=outcome==='interrupted'
    await button('Local mailbox 3').click()
    await button('Read message request').click()
    await button('Run with Devin').click()
    await expect(dialog).toContainText('Response unconfirmed.')
    await button('Close').click()
    await visit(page,'Routes')
    await page.getByRole('button',{name:'Shared memory',exact:true}).click()
    await button('Local mailbox 3').click()
    await button('Read message request').click()
    await expect(dialog).toContainText('Response unconfirmed.')
    await expect(button('Run with Devin')).toHaveCount(0)
    expect(calls.filter(r=>r.op==='teamRespond')).toHaveLength(1)
    expect(errors).toEqual([])
  })
}

test('review a batch of exact operator IDs and inspect independent replies, holds and deferrals',async({page})=>{
  await page.setViewportSize({width:780,height:670})
  const {report,team,dialog,button,calls,errors,sender,read,batch}=await workspace(page,'team',{billing:'subscription',allIn:true})
  const now=report.messages.at(-1)!.at
  report.agents.push({id:'quality',role:'agent',provider:'devin',channel:'worker',worker:'devin',pending:1})
  report.messages.push(
    {id:'held',from:'operator',to:'quality',at:now+1},
    {id:'prior',from:'operator',to:'devin',at:now+2},
    {id:'later',from:'operator',to:'devin',at:now+3},
    {id:'answered',from:'operator',to:'quality',at:now,acknowledged_at:now},
    {id:'thread',from:'operator',to:'devin',at:now,reply_to:'agent-update'},
    {id:'unbound',from:'operator',to:'leader',at:now},
    {id:'skip',from:'operator',to:'devin',at:now+4},
  )
  batch.respond=r=>{
    const results=[
      {agent:'devin',message_id:'request',status:'verified',reply_id:'reply-fresh'},
      {agent:'quality',message_id:'held',status:'held',reason:'unsettled'},
      {agent:'devin',message_id:'prior',status:'restored',reply_id:'reply-restored'},
    ]
    for(const row of results){
      if(!row.reply_id)continue
      report.messages.find(m=>m.id===row.message_id)!.acknowledged_at=now+6
      report.messages.push({id:row.reply_id,from:'devin',to:'operator',at:now+6,reply_to:row.message_id,
        receipt:{run:'answer-'+row.message_id,writer:'devin',units:3,handoffs:0}})
    }
    report.revision++
    return {pool_sha256:report.pool_sha256,revision:r.revision,eligible:4,omitted:0,attempted:1,
      verified:1,held:1,restored:1,deferred:1,units:3,results}
  }
  await button('Refresh team metadata').click()
  await button('Local mailbox 10').click()
  await button('Review worker replies').click()
  await expect(dialog).toContainText('All-in access')
  await expect(dialog).toContainText('revision 7')
  await expect(dialog.getByRole('checkbox')).toHaveCount(5)
  await expect(dialog.getByRole('checkbox',{checked:true})).toHaveCount(0)
  await expect(button('Review selected')).toBeDisabled()
  await expect(dialog).not.toContainText(read.body)
  expect(calls).toEqual([])
  await button('Inspect message request').click()
  await expect(dialog).toContainText(read.body)
  await button('Hide message request').click()
  for(const id of ['later','prior','held','request'])await dialog.getByRole('checkbox',{name:new RegExp('^Select '+id+' for ')}).check()
  await expect(dialog).toContainText('4 of 8 selected, up to 12 units')
  await button('Review selected').click()
  await expect(dialog).toContainText('via devin')
  await expect(dialog).not.toContainText('skip')
  await expect(dialog).not.toContainText(read.body)
  await expect(dialog).toContainText('Up to 4 calls')
  await expect.poll(()=>dialog.evaluate(e=>e.scrollWidth-e.clientWidth)).toBeLessThanOrEqual(1)
  expect(calls).toEqual([{op:'teamRead',kind:'message',id:'request'}])
  const before=sender.snapshots
  await button('Run 4 replies').click()
  await expect(dialog).toContainText('1 verified, 1 restored, 1 held, 1 deferred')
  await expect(dialog).toContainText('Held: Unsettled reservation')
  await expect(dialog).toContainText('Deferred, no call started')
  await expect.poll(()=>sender.snapshots).toBeGreaterThan(before)
  expect(calls.at(-1)).toEqual({op:'teamWork',poolSha256:report.pool_sha256,revision:7,
    agents:['devin','quality'],messages:['request','held','prior','later']})
  read.body='Synthetic answer'
  await button('Open reply to request').click()
  await expect(dialog).toContainText('Synthetic answer')
  await button('Close').click()
  await button('Review worker replies').click()
  await expect(dialog.getByRole('checkbox')).toHaveCount(2)
  await expect(dialog.getByRole('checkbox',{checked:true})).toHaveCount(0)
  await expect(dialog).not.toContainText('quality')
  await button('Cancel').click()
  await button('Read message held').click()
  await expect(dialog).toContainText('Response unconfirmed.')
  await expect(team.getByRole('button',{name:'Run with Devin'})).toHaveCount(0)
  expect(calls.filter(r=>r.op==='teamWork')).toHaveLength(1)
  expect(errors).toEqual([])
})

test('batch selection is explicit, bounded and invalidated by a team revision change',async({page})=>{
  await page.clock.install()
  const {report,dialog,button,calls,errors}=await workspace(page,'team',{billing:'local'})
  const at=report.messages.at(-1)!.at
  for(let i=0;i<10;i++)report.messages.push({id:'task-'+i,from:'operator',to:'devin',at})
  await button('Refresh team metadata').click()
  await button('Local mailbox 13').click()
  await button('Review worker replies').click()
  await expect(dialog).toContainText('Local compute only')
  for(let i=0;i<8;i++)await dialog.getByRole('checkbox',{name:'Select task-'+i+' for devin'}).check()
  await expect(dialog.getByRole('checkbox',{name:'Select task-8 for devin'})).toBeDisabled()
  await expect(dialog).toContainText('8 of 8 selected')
  await dialog.getByLabel('Find eligible messages').fill('task-8')
  await expect(dialog.getByRole('checkbox')).toHaveCount(1)
  await button('Review selected').click()
  await expect(dialog).not.toContainText('task-8')
  await expect(dialog).toContainText('task-0')
  await expect(dialog).toContainText('task-7')
  await expect(button('Run 8 replies')).toBeEnabled()
  report.revision++
  await page.clock.fastForward(11000)
  await expect(dialog.getByRole('alert')).toContainText('The team or worker availability changed')
  await expect(button('Run 8 replies')).toHaveCount(0)
  await button('Close').click()
  await button('Review worker replies').click()
  await expect(dialog.getByRole('checkbox',{checked:true})).toHaveCount(0)
  expect(calls).toEqual([])
  expect(errors).toEqual([])
})

test('batch review clears a private body and choices when the project changes',async({page})=>{
  await page.clock.install()
  const {snapshot,report,dialog,button,calls,errors,read,team}=await workspace(page,'team',{billing:'local'})
  await button('Local mailbox 3').click()
  await button('Review worker replies').click()
  await dialog.getByRole('checkbox').check()
  await button('Inspect message request').click()
  await expect(dialog).toContainText(read.body)
  report.pool_sha256=snapshot.pool_sha256='c'.repeat(64)
  await page.clock.fastForward(4000)
  await expect(dialog).toHaveCount(0)
  await expect(team).not.toContainText(read.body)
  await button('Local mailbox 3').click()
  await button('Review worker replies').click()
  await expect(dialog.getByRole('checkbox')).not.toBeChecked()
  await expect(dialog).toContainText('Pool cccccccc')
  expect(calls).toEqual([{op:'teamRead',id:'request',kind:'message'}])
  expect(errors).toEqual([])
})

for(const issue of ['interrupted','wrong-agent','omitted']){
  test('an unconfirmed '+issue+' batch blocks replay from the mailbox',async({page})=>{
    const {report,batch,button,dialog,calls,errors}=await workspace(page,'team',{billing:'local'})
    if(issue!=='interrupted')batch.respond=r=>({
      pool_sha256:report.pool_sha256,revision:r.revision,eligible:1,omitted:issue==='omitted'?1:0,
      attempted:0,verified:0,restored:0,held:1,deferred:0,units:0,
      results:[{message_id:'request',agent:issue==='wrong-agent'?'leader':'devin',status:'held',reason:'capacity'}],
    })
    await button('Local mailbox 3').click()
    await button('Review worker replies').click()
    await dialog.getByRole('checkbox').check()
    await button('Review selected').click()
    await button('Run 1 reply').click()
    await expect(dialog).toContainText('Results unconfirmed')
    await button('Close').click()
    await expect(button('Review worker replies')).toHaveCount(0)
    await button('Read message request').click()
    await expect(dialog).toContainText('Response unconfirmed.')
    await expect(button('Run with Devin')).toHaveCount(0)
    expect(calls.filter(r=>r.op==='teamWork')).toHaveLength(1)
    expect(calls.filter(r=>r.op==='teamRespond')).toEqual([])
    expect(errors).toEqual([])
  })
}

test('a checked capacity hold requires a new selection and never auto-runs',async({page})=>{
  const {report,batch,button,dialog,calls,errors}=await workspace(page,'team',{billing:'local'})
  batch.respond=r=>({
    pool_sha256:report.pool_sha256,revision:r.revision,eligible:1,omitted:0,
    attempted:0,verified:0,restored:0,held:1,deferred:0,units:0,
    results:[{message_id:'request',agent:'devin',status:'held',reason:'capacity'}],
  })
  await button('Local mailbox 3').click()
  await button('Review worker replies').click()
  await dialog.getByRole('checkbox').check()
  await button('Review selected').click()
  await button('Run 1 reply').click()
  await expect(dialog).toContainText('Held: Waiting for account capacity')
  await button('Close').click()
  await button('Review worker replies').click()
  await expect(dialog.getByRole('checkbox')).not.toBeChecked()
  await expect(button('Review selected')).toBeDisabled()
  expect(calls.filter(r=>r.op==='teamWork')).toHaveLength(1)
  expect(errors).toEqual([])
})

test('a handoff can only publish the reviewed mission with its original job and zero priority',async({page})=>{
  const {button,calls,errors,read,report}=await workspace(page,'team',{billing:'local'})
  await button('Local mailbox 3').click()
  await button('Read message request').click()
  await button('Choose mission').click()
  const review=page.getByRole('dialog',{name:'Review mission'})
  await expect(review).toContainText('From your request request')
  await expect(review).toContainText('Pass the independent checks.')
  await expect(review).not.toContainText(read.body)
  await expect(review.getByLabel('Job ID')).toHaveCount(0)
  await expect(review.getByLabel('Priority')).toHaveCount(0)
  const queue=review.getByRole('button',{name:'Queue job'})
  await expect(queue).toBeDisabled()
  expect(calls).toEqual([{op:'teamRead',id:'request',kind:'message'},
    {op:'chooseTeamMission',poolSha256:report.pool_sha256,revision:report.revision,messageId:'request'}])
  await review.getByRole('checkbox',{name:/I trust this mission/}).check()
  await queue.click()
  await expect(review).toHaveCount(0)
  expect(calls.at(-1)).toEqual({op:'submit',id:'team-'+'f'.repeat(64),priority:0,draft:'d'.repeat(64)})
  expect(errors).toEqual([])
})

test('an operator follow-up cannot start a worker or attach a new mission',async({page})=>{
  const {button,dialog,calls}=await workspace(page,'team',{billing:'local',followUp:true})
  await button('Local mailbox 3').click()
  await expect(button('Review worker replies')).toHaveCount(0)
  await button('Read message request').click()
  await expect(dialog).toContainText('reply to incoming')
  await expect(button('Choose mission')).toHaveCount(0)
  await expect(dialog.getByRole('button',{name:/Run with/})).toHaveCount(0)
  await button('Close').click()
  expect(calls.some(c=>c.op==='teamRespond'||c.op==='chooseTeamMission')).toBe(false)
})

test('ask the leader about one MCP answer without attaching a Slack reply or changing the inbox',async({page})=>{
  await page.setViewportSize({width:810,height:690})
  const {report,read,team,dialog,button,calls,errors,copies}=await workspace(page,'team',{billing:'local'})
  const at=report.messages[0].at
  const id='relay-'+'a'.repeat(48)
  const source='inbound-'+'b'.repeat(48)
  report.agents.push({id:'reviewer',role:'agent',provider:'custom',channel:'mcp',pending:0},
    {id:'room',role:'agent',provider:'slack',channel:'slack',pending:1})
  report.messages.push(
    {id:'thread',from:'operator',to:'room',at},
    {id:source,from:'room',to:'operator',reply_to:'thread',transport:'slack',at},
    {id,from:'operator',to:'reviewer',relay:{transport:'slack',source,root:'thread',untrusted:true},at},
    {id:'analysis',from:'reviewer',to:'operator',reply_to:id,at},
  )
  await button('Refresh team metadata').click()
  await button('Local mailbox 7').click()
  for(const body of [source,id,'thread']){
    await button('Read message '+body).click()
    await expect(dialog).toBeVisible()
    await expect(button('Ask leader about this')).toHaveCount(0)
    await button('Close private detail').click()
  }
  read.body='The release candidate needs an independent smoke test.'
  await button('Read message analysis').click()
  await button('Ask leader about this').click()
  await expect(dialog.getByLabel('Question for the leader')).toHaveValue('')
  await expect(dialog).toHaveAccessibleName('Ask leader')
  await expect(button('Acknowledge')).toHaveCount(0)
  await expect(button('Reply')).toHaveCount(0)
  await expect(dialog).not.toContainText(id)
  await expect(dialog).toContainText('Devin')
  await expect(button('Send to leader')).toBeDisabled()
  await dialog.getByLabel('Question for the leader').fill('Which step should we take first?')
  await expect(dialog).toContainText(read.body)
  expect(calls.every(r=>r.op==='teamRead')).toBe(true)
  if(process.env.SPOOL_TEST_SHOTS)await page.screenshot({path:process.env.SPOOL_TEST_SHOTS+'/focus-review.png'})
  await button('Send to leader').click()
  await expect(dialog).toHaveCount(0)
  const leader=page.getByRole('complementary',{name:'Leader'})
  await expect(leader).toContainText('Run the independent check.')
  await expect(leader).toContainText('With a message from reviewer')
  await expect(leader).not.toContainText(read.body)
  expect(calls.filter(r=>r.op!=='teamRead')).toEqual([{op:'lead',id:expect.stringMatching(/^lead-/),
    resources:['devin'],history:[],message:'Which step should we take first?',
    focus:{id:'analysis',poolSha256:report.pool_sha256,revision:7,sha256:read.sha256}}])
  expect(report.messages.find(m=>m.id==='analysis')?.acknowledged_at).toBeUndefined()
  expect(JSON.stringify(calls)).not.toContain(read.body)
  expect(JSON.stringify(await page.evaluate(()=>[localStorage,sessionStorage]))).not.toContain(read.body)
  expect(copies).toEqual([])
  expect(errors).toEqual([])
  await expect(team).not.toContainText(read.body)
})

test('only pending local messages enter the leader review and cancellation spends nothing',async({page})=>{
  const {report,dialog,button,calls,errors}=await workspace(page,'team',{billing:'local'})
  const at=report.messages[0].at
  report.messages.push(
    {id:'sent',from:'operator',to:'leader',at},
    {id:'closed',from:'operator',to:'leader',acknowledged_at:at,at},
    {id:'manual',from:'devin',to:'operator',reply_to:'request',at},
  )
  await button('Refresh team metadata').click()
  await button('Local mailbox 6').click()
  for(const id of ['closed','manual','request']){
    await button('Read message '+id).click()
    await expect(dialog).toBeVisible()
    await expect(button('Ask leader about this')).toHaveCount(0)
    await button('Close private detail').click()
  }
  await button('Read message sent').click()
  await button('Ask leader about this').click()
  await dialog.getByLabel('Question for the leader').fill('Draft only')
  await button('Cancel question').click()
  await expect(button('Send to leader')).toHaveCount(0)
  await expect(button('Ask leader about this')).toBeVisible()
  await button('Close private detail').click()
  expect(calls.every(r=>r.op==='teamRead')).toBe(true)
  // The leader cannot put its mail away, and only hears of the newest four. So its person can.
  await button('Read message closed').click()
  await expect(button('Acknowledge')).toHaveCount(0)
  await button('Close private detail').click()
  await button('Read message sent').click()
  await button('Acknowledge').click()
  await expect(dialog).toBeHidden()
  expect(calls.at(-1)).toEqual({op:'teamAck',id:'sent',leader:true})
  expect(errors).toEqual([])
})

test('a fallback writer stays visible and focused answers stay out of automatic chat history',async({page})=>{
  const {report,button,dialog,calls,errors}=await workspace(page,'team',{billing:'local'})
  const request=report.messages.find(m=>m.id==='request')!
  request.acknowledged_at=request.at
  report.messages.push({id:'backup-answer',reply_to:'request',from:'devin',to:'operator',at:request.at,
    receipt:{run:'answer-backup',writer:'codex',units:4,handoffs:1}})
  await button('Refresh team metadata').click()
  await button('Local mailbox 4').click()
  await button('Read message backup-answer').click()
  await button('Ask leader about this').click()
  await expect(dialog).toContainText(/Written by Codex .*after handoff/)
  await dialog.getByLabel('Question for the leader').fill('Review the fallback')
  await button('Send to leader').click()
  const leader=page.getByRole('complementary',{name:'Leader'})
  await expect(leader).toContainText('Run the independent check.')
  await leader.getByRole('checkbox',{name:/excludes message reviews/}).check()
  await leader.getByLabel('Message the leader').fill('A separate question')
  await leader.getByRole('button',{name:'Send message'}).click()
  await expect.poll(()=>calls.filter(r=>r.op==='lead')).toHaveLength(2)
  expect(calls.at(-1)).toEqual({op:'lead',id:expect.stringMatching(/^lead-/),message:'A separate question',history:[],resources:['devin']})
  expect(errors).toEqual([])
})

test('a changed team preserves the draft and requires reviewing the same message again',async({page})=>{
  const {report,button,dialog,calls,errors,read}=await workspace(page,'team',{billing:'local'})
  report.messages.push({id:'review',from:'operator',to:'leader',at:report.messages[0].at})
  await button('Refresh team metadata').click()
  await button('Local mailbox 4').click()
  await button('Read message review').click()
  await button('Ask leader about this').click()
  const box=dialog.getByLabel('Question for the leader')
  await box.fill('What should happen next?')
  report.revision++
  await button('Send to leader').click()
  await expect(dialog).toContainText('No confirmed response')
  await expect(box).toHaveValue('What should happen next?')
  const leads=()=>calls.filter(r=>r.op==='lead')
  expect(leads()).toHaveLength(1)
  const digest=read.sha256
  read.sha256='2'.repeat(64)
  await button('Review again').click()
  await expect(dialog).toContainText('Unable to confirm the same pending message')
  await expect(button('Send to leader')).toHaveCount(0)
  read.sha256=digest
  await button('Review again').click()
  await expect(box).toHaveValue('What should happen next?')
  await expect(button('Send to leader')).toBeEnabled()
  expect(leads()).toHaveLength(1)
  await button('Send to leader').click()
  await expect(dialog).toHaveCount(0)
  expect(leads()).toHaveLength(2)
  expect(leads()[1].id).toBe(leads()[0].id)
  expect(leads()[1].focus?.revision).toBe(8)
  expect(errors).toEqual([])
})

test('a lost leader confirmation links to the completed turn and never replays the request',async({page})=>{
  const {report,button,dialog,calls,sender,errors}=await workspace(page,'team',{billing:'local'})
  sender.loseResponse=true
  const at=report.messages[0].at
  report.messages.push({id:'review',from:'operator',to:'leader',at},
    {id:'external',from:'operator',to:'leader',at,outbound:true})
  await button('Refresh team metadata').click()
  await button('Local mailbox 5').click()
  await button('Read message external').click()
  await expect(dialog).toBeVisible()
  await expect(button('Ask leader about this')).toHaveCount(0)
  await button('Close private detail').click()
  await button('Read message review').click()
  await button('Ask leader about this').click()
  await dialog.getByLabel('Question for the leader').fill('Review one finding')
  await button('Send to leader').click()
  await expect(dialog).toContainText('already in leader history')
  await expect(button('Send to leader')).toHaveCount(0)
  await button('View leader turn').click()
  await expect(dialog).toHaveCount(0)
  await expect(page.getByRole('complementary',{name:'Leader'})).toContainText('With a message from you')
  expect(calls.filter(r=>r.op==='lead')).toHaveLength(1)
  expect(errors).toEqual([])
})

test('a teammate answer can become a reviewed local draft only for its confirmed Slack thread',async({page})=>{
  const {report,read,dialog,button,calls,errors,network}=await workspace(page,'team',{billing:'local'})
  const at=report.messages[0].at,source='inbound-'+'c'.repeat(48),copy='relay-'+'d'.repeat(48)
  report.agents.push({id:'helper',role:'agent',provider:'custom',channel:'mcp',pending:0},
    {id:'room',role:'agent',provider:'slack',channel:'slack',pending:1})
  report.messages.push(
    {id:'root',from:'operator',to:'room',at},
    {id:source,from:'room',to:'operator',reply_to:'root',transport:'slack',at},
    {id:copy,from:'operator',to:'helper',relay:{transport:'slack',source,root:'root',untrusted:true},at},
    {id:'assessment',from:'helper',to:'operator',reply_to:copy,at},
  )
  read.body='We checked the test suite.'
  await button('Refresh team metadata').click()
  await button('Local mailbox 7').click()
  await button('Read message assessment').click()
  await button('Draft reply to original thread').click()
  await expect(dialog).toHaveAccessibleName('Draft a Slack reply')
  const body=dialog.getByLabel('Message text')
  await expect(body).toHaveValue(read.body)
  await body.fill('x'.repeat(4001))
  await expect(dialog).toContainText('Shorten the message for Slack')
  await expect(button('Save local draft')).toBeDisabled()
  for(const text of ['x'.repeat(3999)+'🥝','🥝'.repeat(1024)]){
    await body.fill(text)
    await expect(button('Save local draft')).toBeEnabled()
  }
  await body.fill('🥝'.repeat(1025))
  await expect(button('Save local draft')).toBeDisabled()
  await body.fill('The Linux tests passed.')
  await button('Save local draft').click()
  await expect(dialog).toHaveCount(0)
  await expect(button('View deliveries')).toBeVisible()
  expect(calls.map(r=>r.op)).toEqual(['teamRead','teamSend'])
  expect(calls.at(-1)).toEqual({op:'teamSend',id:expect.stringMatching(/^mail-[a-f0-9-]+$/),
    to:'room',replyTo:source,text:'The Linux tests passed.'})
  const saved=calls.at(-1)
  if(saved?.op!=='teamSend')throw Error('Missing saved draft')
  const draft={id:saved.id,agent:'room',transport:'slack',state:'awaiting_review' as const,at,thread_root:'root'}
  const others=Array.from({length:22},(_,i)=>({...draft,id:'other-'+i,at:at+i}))
  network.data={version:1,pool_sha256:report.pool_sha256,as_of:at+1,head:1,oldest:1,enabled:true,
    share_all:true,agents:report.agents,devices:[],routes:[],events:[],outbox:[...others,draft],
    deliveries:[{id:'root',agent:'room',transport:'slack',state:'delivered',at:at-10}]}
  await button('View deliveries').click()
  const receipts=page.getByRole('region',{name:'Delivery receipts'})
  const selected=receipts.getByRole('group',{name:/Your saved reply/})
  await expect(receipts.getByRole('group').first()).toHaveAttribute('aria-current','true')
  await expect(selected).toHaveCount(1)
  await expect(receipts).not.toContainText(saved.id)
  await expect(receipts).not.toContainText(saved.text)
  expect(calls.map(r=>r.op)).toEqual(['teamRead','teamSend'])
  await selected.getByRole('button',{name:'Review Slack draft'}).click()
  await expect(page.getByRole('dialog',{name:'Review Slack reply'}).getByRole('alert')).toBeVisible()
  expect(calls.at(-1)).toEqual({op:'slackReview',poolSha256:report.pool_sha256,id:saved.id})
  await page.keyboard.press('Escape')
  draft.thread_root='unrelated'
  await page.getByRole('button',{name:'Refresh network'}).click()
  await expect(selected).toHaveCount(0)
  expect(calls.map(r=>r.op)).toEqual(['teamRead','teamSend','slackReview'])
  expect(errors).toEqual([])
})
