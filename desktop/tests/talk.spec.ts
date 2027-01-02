// The talk with a persistent agent: what was said, what went out, and a field to write along. The made-up engine here
// answers as `teammates --talk` and `--write` do. What the real one says is in tests/teammates.rs, and that the bridge
// hands it the words is in src-tauri/src/bridge/tests.rs. Nothing here writes to anybody.
import type { Page } from '@playwright/test'
import { expect, test } from './app'
import { calm, demo, talked } from './demo'
import { glance, helpFor } from '../src/accounts'
import { pendingReply, speaker, stays, talks, went } from '../src/talkWords'
import type { Account, Operation, TalkLine } from '../src/types'

const now=1_790_000_000,minute=60,hour=3600,{accounts}=calm.snapshot
const line=(by:string,text:string,more:Partial<TalkLine>={}):TalkLine=>({at:now-hour,by,text,...more})
const refused='macOS did not let Spool write in Messages. Allow it in System Settings, under Privacy & Security, Automation.'
const unknown='Nobody knows whether it went out. Look there before you write again.'

test('each line says who wrote it and whether it went out, and a note is no message',()=>{
  const says=(l:TalkLine,sending?:boolean)=>[speaker(l,'OpenAI Dot'),went(l,sending)?.says,!!went(l,sending)?.warn]
  expect(says(line('spool','Take #12.',{issue:12,sent:true}))).toEqual(['Spool','Sent',false])
  expect(says(line('you','Hello.',{sent:false,why:refused}))).toEqual(['You','Not sent. '+refused,true])
  expect(says(line('you','Hello.',{sent:false}))).toEqual(['You','Not sent.',true])
  // The engine writes a line down before it sends it, and leaves this out until it knows more.
  for(const sent of [null,undefined])expect(says(line('you','Hello.',{sent}))).toEqual(['You',unknown,true])
  expect(says(line('you','Hello.'),true)).toEqual(['You','Sending…',false])
  // Without the note this looked like a message that got lost.
  expect(says(line('spool','Issue #12 is closed.',{issue:12,note:true,sent:null}))).toEqual(['Spool','Only a note here. Nothing was sent.',false])
  expect(says(line('dot','On it.',{sent:null}))).toEqual(['OpenAI Dot',undefined,false])
})

test('a confirmed send newer than a recorded reply stays separate from other signs of work',()=>{
  const incoming=line('dot','Earlier reply',{at:now-200,sent:null})
  const outgoing=line('you','Hello',{at:now-100,sent:true})
  expect(pendingReply([incoming,outgoing],'dot',now)).toEqual({sent:now-100,reply:now-200})
  expect(pendingReply([outgoing],'dot',now)).toEqual({sent:now-100,reply:null})
  for(const ignored of [
    line('you','Refused',{at:now,sent:false}),line('you','Unknown',{at:now,sent:null}),
    line('spool','Note',{at:now,sent:true,note:true}),line('you','Future',{at:now+1,sent:true}),
    line('you','Invalid',{at:NaN,sent:true}),line('different','Not this teammate',{at:now})
  ])expect(pendingReply([incoming,outgoing,ignored],'dot',now)).toEqual({sent:now-100,reply:now-200})
  // Replies can be recorded out of time order; equal timestamps do not settle the order.
  for(const at of [now-100,now-50])
    expect(pendingReply([line('dot','Later',{at}),outgoing,incoming],'dot',now)).toBeUndefined()
  expect(pendingReply([incoming,line('you','Not sent',{at:now,sent:false})],'dot',now)).toBeUndefined()
})

test('words stay in the field while they never left, and no longer once nobody knows',()=>{
  const before=[line('spool','Take #12.',{sent:true}),line('you','Go on.',{at:now-2*24*hour,sent:true})]
  const after=(...more:TalkLine[])=>stays(before,[...before,...more],' Go on.\n')
  // The engine refused them before it wrote anything down, although the same went out once before.
  expect(after()).toBe(true)
  expect(after(line('you','Go on.',{at:now,sent:false,why:refused}))).toBe(true)
  expect(after(line('you','Go on.',{at:now,sent:null}))).toBe(false)
  expect(after(line('you','Go on.',{at:now,sent:true}))).toBe(false)
  // What somebody else wrote says nothing about these.
  expect(after(line('spool','Go on.',{at:now,sent:null}),line('dot','Go on.',{at:now}))).toBe(true)
})

test('a press on a row opens the talk where the pool has an address, also before anybody looked for the agent',()=>{
  const row=(teammate?:Partial<NonNullable<Account['teammate']>>):Account=>({...accounts!.find(a=>a.id==='chatgpt-dot')!,fix:'refresh',
    teammate:teammate&&{kind:'chatgpt-dot',state:'unseen',open:[],...teammate}})
  expect(talks(row({talk:'dot'}))).toBe(true)
  expect(helpFor(row({talk:'dot'}))).toBeUndefined()
  expect(glance(row({talk:'dot'}),now,false,0,{number:'∞',says:''}).known).toBe('Not seen')
  // Without one, the row does what it did.
  for(const a of [row({}),row()]){
    expect(talks(a)).toBe(false)
    expect(helpFor(a)?.[0]).toBe('Read now')
  }
})

/** Opens the app where OpenAI Dot has an address, and Claude Duet too. The answers to `write` are what the engine does with the words. */
async function open(page:Page,lines:TalkLine[],write:(text:string,lines:TalkLine[])=>Promise<string|void>|string|void=()=>'nobody may write here',blocked=false){
  const errors:string[]=[],calls:Operation[]=[]
  page.on('pageerror',e=>errors.push(e.message))
  const all=talked.snapshot.accounts.map(a=>a.id==='claude-duet'?{...a,teammate:{kind:'claude-duet',state:'idle' as const,open:[],checked_at:now-minute,talk:'duet'}}:blocked&&a.id==='chatgpt-dot'?{...a,teammate:{...a.teammate!,closed:true}}:a)
  await demo(page,{snapshot:{...talked.snapshot,accounts:all}})
  await page.exposeFunction('talkEngine',async(r:Operation)=>{
    calls.push(r)
    if(r.op==='talkWrite'){
      const fails=await write(r.text,lines)
      return fails?{fails}:{said:{to:r.name,text:r.text,sent:true}}
    }
    return {said:{with:(r as {name:string}).name,lines}}
  })
  await page.evaluate(()=>{
    type Frame={request:{op:string}}
    const w=window as unknown as {talkEngine:(r:unknown)=>Promise<{fails?:string;said?:unknown}>;__TAURI_INTERNALS__:{invoke:(c:string,f:Frame)=>Promise<unknown>}}
    const shell=w.__TAURI_INTERNALS__,real=shell.invoke
    shell.invoke=async(command,frame)=>{
      if(!/^talk/.test(frame.request.op))return real(command,frame)
      const {fails,said}=await w.talkEngine(frame.request)
      if(fails)throw fails
      return said
    }
  })
  const row=(id:string)=>page.locator(`.pool [data-account="${id}"]`)
  await row('chatgpt-dot').click()
  const dialog=page.getByRole('dialog',{name:'OpenAI Dot'})
  await expect(dialog).toBeVisible()
  return {row,dialog,errors,calls,said:dialog.getByRole('article'),field:dialog.getByLabel('Message to OpenAI Dot'),send:dialog.getByRole('button',{name:'Send message'}),
    written:()=>calls.filter(r=>r.op==='talkWrite')}
}

test('beside an agent a person reads what was said, the oldest first, and why a line did not go out',async({page})=>{
  const {row,dialog,said,calls,errors}=await open(page,talked.talk.lines)
  await expect(row('chatgpt-dot')).toHaveAccessibleName(/\. Open the talk with it$/)
  await expect(said).toHaveCount(5)
  await expect(said.nth(0)).toContainText(/^Spool #12This is Spool\. The next one for you is issue #12/)
  await expect(said.nth(0)).toContainText(/merged\.Sent1d 2h ago$/)
  await expect(said.nth(1)).toHaveText('OpenAI DotOn it. Is the short name of the option fine?1d 1h ago')
  await expect(said.nth(2)).toHaveText('Spool #12Issue #12 is closed.Only a note here. Nothing was sent.5h 0m ago')
  await expect(said.nth(3)).toContainText(unknown)
  await expect(said.nth(4)).toHaveText('YouTake the short name.Not sent. '+refused+'9m ago')
  // The engine gets the name in the pool, and the page never had an address.
  expect(new Set(calls.map(r=>JSON.stringify(r)))).toEqual(new Set(['{"op":"talk","name":"dot"}']))
  await dialog.getByRole('button',{name:'Copy link to its last sign'}).click()
  await expect(dialog.getByLabel('Copied')).toBeVisible()
  expect(await page.evaluate(()=>navigator.clipboard.readText())).toBe('https://github.com/example/workshop/pull/12')
  expect(errors).toEqual([])
})

test('the talk distinguishes a newer confirmed send from the old recorded reply',async({page})=>{
  const {dialog,written}=await open(page,[
    line('dot','Old reply',{at:now-2*hour}),
    line('you','New question',{at:now-hour,sent:true}),
  ],undefined,true)
  const status=dialog.getByRole('status',{name:'Recorded talk status'})
  await expect(status).toContainText('Last confirmed send')
  await expect(status).toContainText('Last recorded reply')
  await expect(status).toContainText('No later reply is shown in this talk.')
  await expect(status).toContainText('The last Messages read was blocked. Current reply status is unknown.')
  await expect(written()).toHaveLength(0)
})

test('a long talk opens at its newest line',async({page})=>{
  const {said,errors}=await open(page,Array.from({length:60},(_,n)=>line(n%2?'dot':'you','Line '+n,{at:now-(60-n)*minute,sent:n%2?null:true})))
  await expect(said).toHaveCount(60)
  await expect(said.last()).toBeInViewport()
  await expect(said.first()).not.toBeInViewport()
  expect(errors).toEqual([])
})

test('what a person writes goes out once and as it is, and stands in the talk',async({page})=>{
  let release=()=>{}
  const held=new Promise<void>(done=>{release=done})
  const {dialog,said,field,send,written,errors}=await open(page,[],async(text,lines)=>{
    await held
    lines.push(line('you',text,{at:now,sent:true}))
  })
  await expect(dialog).toContainText('Nothing was said yet')
  await expect(send).toBeDisabled()
  await field.fill('Take the short name.\nThen go on with "--quiet".')
  await field.press('Enter')
  // A second press while the first one is on its way changes nothing.
  await expect(send).toBeDisabled()
  await field.press('Enter')
  release()
  await expect(said).toHaveCount(1)
  await expect(said).toContainText(/^YouTake the short name\.\s+Then go on with "--quiet"\.SentJust now$/)
  await expect(field).toHaveValue('')
  await expect(field).toBeFocused()
  expect(written()).toEqual([{op:'talkWrite',name:'dot',text:'Take the short name.\nThen go on with "--quiet".'}])
  // As long as the engine takes, and no longer.
  await field.fill('x'.repeat(4001))
  await expect(dialog).toContainText('4,001 of 4,000 bytes. Shorten it.')
  await expect(send).toBeDisabled()
  expect(errors).toEqual([])
})

test('words that did not go out stay in the field, and those of which nobody knows do not',async({page})=>{
  const answers=[
    // It was refused before anything was written down.
    ()=>'dot was sent just that within the last day',
    (text:string,lines:TalkLine[])=>{lines.push(line('you',text,{at:now-2,sent:false,why:refused}));return refused},
    // What never went out makes room for the next try.
    (text:string,lines:TalkLine[])=>{lines.splice(-1,1,line('you',text,{at:now-1,sent:null}));return 'Nobody knows whether it went out. Look there before you write again: Messages gave no answer'},
  ]
  const {dialog,said,field,written,errors}=await open(page,[],(text,lines)=>answers.shift()!(text,lines))
  const alert=dialog.getByRole('alert')
  await field.fill('How is it going?')
  await field.press('Enter')
  await expect(alert).toHaveText('dot was sent just that within the last day')
  await expect(field).toHaveValue('How is it going?')
  await expect(said).toHaveCount(0)
  await field.press('Enter')
  await expect(alert).toHaveText(refused)
  await expect(said).toHaveText(['YouHow is it going?Not sent. '+refused+'Just now'])
  await expect(field).toHaveValue('How is it going?')
  await field.press('Enter')
  await expect(alert).toContainText('Messages gave no answer')
  await expect(said).toHaveText(['YouHow is it going?'+unknown+'Just now'])
  await expect(field).toHaveValue('')
  await field.press('Enter')
  expect(written()).toHaveLength(3)
  expect(errors).toEqual([])
})

test('a half-written line is still there after the dialog closed, and only for its agent',async({page})=>{
  let release=()=>{}
  const held=new Promise<void>(done=>{release=done})
  const {row,dialog,field,written,errors}=await open(page,[],async(text,lines)=>{await held;lines.push(line('you',text,{at:now,sent:true}))})
  await field.fill('Take the short')
  await page.keyboard.press('Escape')
  await expect(dialog).toHaveCount(0)
  await row('claude-duet').click()
  await expect(page.getByLabel('Message to Claude Duet')).toHaveValue('')
  await page.keyboard.press('Escape')
  await row('chatgpt-dot').click()
  await expect(field).toHaveValue('Take the short')
  // It goes out while nobody looks, and is no draft then.
  await field.press('Enter')
  await expect.poll(()=>written().length).toBe(1)
  await page.keyboard.press('Escape')
  await expect(dialog).toHaveCount(0)
  await row('chatgpt-dot').click()
  await expect(field).toHaveValue('Take the short')
  release()
  await expect(field).toHaveValue('')
  await expect(dialog.getByRole('article')).toHaveCount(1)
  expect(errors).toEqual([])
})

test('an agent without an address has no talk, and its row still copies the link to its last sign',async({page})=>{
  const url='https://github.com/example/workshop/pull/12'
  const all=accounts!.map(a=>a.id==='chatgpt-dot'?{...a,teammate:{kind:'chatgpt-dot',state:'idle' as const,open:[],checked_at:now-minute,url}}:a)
  await demo(page,{snapshot:{...calm.snapshot,accounts:all}})
  const row=page.locator('.pool [data-account="chatgpt-dot"]')
  await expect(row).toHaveAccessibleName(/\. Copy the link to that$/)
  await row.click()
  await expect.poll(()=>page.evaluate(()=>navigator.clipboard.readText())).toBe(url)
  await expect(page.getByRole('dialog')).toHaveCount(0)
})
