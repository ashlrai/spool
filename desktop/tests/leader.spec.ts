import { appendFileSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { join, resolve } from 'node:path'
import { type Locator, type Page } from '@playwright/test'
import { expect } from './app'
import { answer, createFleet, neighbour, test } from './native'
import type { Snapshot, Turn } from '../src/types'

const panel=(page:Page)=>page.getByRole('complementary',{name:'Leader'})
const who=(page:Page)=>panel(page).getByRole('button',{name:/^Who answers/})
const list=(page:Page)=>page.getByRole('listbox',{name:'Who can answer'})
const row=(page:Page,name:string|RegExp)=>list(page).getByRole('option',{name})
const box=(page:Page)=>page.getByLabel('Message the leader')
/** Failure-only evidence from the synthetic native bridge and the visible draft.
 * Nothing logs actual text, worker commands, account data or provider traffic. */
async function composerDiagnostics(page:Page){
  const key='__leaderFixtureDiagnostic'
  await page.addInitScript(key=>{
    const counts={lead:0,keydown:0,beforeinput:0,input:0,lastInputLength:null as number|null,printable:[] as (number|null)[][]}
    Object.defineProperty(window,key,{value:counts})
    for(const event of ['keydown','beforeinput','input'] as const)document.addEventListener(event,e=>{
      if(!(e.target instanceof HTMLTextAreaElement)||e.target.id!=='leader-message')return
      counts[event]++
      if(event==='input')counts.lastInputLength=e.target.value.length
      // Bounded event facts only. Keep no key values or draft text. A timer reads
      // cancellation after all handlers, not just the capture phase.
      if(event==='keydown'&&e instanceof KeyboardEvent&&e.key.length===1){
        const dialogs=[...document.querySelectorAll<HTMLDialogElement>('dialog[open]')].filter(d=>!d.hidden&&d.getClientRects().length>0)
        const mods=Number(e.ctrlKey)+2*Number(e.altKey)+4*Number(e.metaKey)+8*Number(e.shiftKey)
        const row=[counts.keydown,mods,Number(document.activeElement===e.target),Number(e.target.readOnly),Number(e.target.disabled),
          Number(dialogs.some(d=>d.classList.contains('picker'))),Number(dialogs.length>0),Number(e.isComposing),Number(e.defaultPrevented),null]
        counts.printable.push(row)
        if(counts.printable.length>12)counts.printable.shift()
        setTimeout(()=>{row[9]=Number(e.defaultPrevented)},0)
      }
    },true)
  },key)
  let stage='setup'
  const mark=(name:string)=>{stage=name}
  // Call after the actual synthetic fixture loads, and again when answer()
  // replaces its synthetic lead response. The replacement bypasses the old
  // invoke for lead; the count therefore records each attempt just once.
  const observeCalls=()=>page.evaluate(key=>{
    const w=window as unknown as Record<string,unknown>
    const counts=w[key] as {lead:number}
    const shell=w.__TAURI_INTERNALS__ as {invoke:(command:string,frame?:{request?:{op?:string}})=>unknown}
    const invoke=shell.invoke
    shell.invoke=function(...args){
      if(args[1]?.request?.op==='lead')counts.lead++
      return invoke.apply(this,args)
    }
  },key)
  async function failed(error:unknown):Promise<never>{
    let timer:ReturnType<typeof setTimeout>|undefined
    let state:unknown
    try{
      state=await Promise.race([page.evaluate(([key,stage])=>{
        const {printable,...counts}=(window as unknown as Record<string,unknown>)[key] as {printable:(number|null)[][];[name:string]:unknown}
        const draft=document.getElementById('leader-message') as HTMLTextAreaElement|null
        const active=document.activeElement
        const selected=document.getElementById('leader-model')?.getAttribute('aria-label')
        const pending=document.querySelector('.composer button.send') as HTMLButtonElement|null
        const focus=active===draft&&draft?'draft':active?.id==='leader-model'?'model':active?.getAttribute('aria-label')==='Work'||active?.textContent?.trim()==='Work'?'work':active?.tagName??null
        return {documentCounts:counts,focus,
          ...(stage==='second-insertion'?{printable:{columns:'n,mods(C1 A2 M4 S8),active,ro,disabled,picker,dialog,ime,preventedStart,preventedEnd',events:printable}}:{}),
          editable:draft?!(draft.disabled||draft.readOnly):null,readOnly:draft?.readOnly??null,disabled:draft?.disabled??null,
          length:draft?.value.length??null,selected:selected?.slice(0,80)??null,sendDisabled:pending?.disabled??null}
      },[key,stage] as const),new Promise(resolve=>{timer=setTimeout(()=>resolve('unavailable after failure'),750)})])
    }catch{state='page unavailable'}finally{clearTimeout(timer)}
    const details='Leader fixture '+JSON.stringify({stage,state})
    console.error(details) // bounded; the short checker may retain this before the assertion report.
    // The checker abbreviates failure output. Keep the first line compact and
    // retain the original Playwright assertion and stack as the cause.
    throw new Error(details+'\n'+(error instanceof Error?error.message:String(error)),{cause:error})
  }
  return {mark,observeCalls,failed}
}

async function named(rows:Locator,names:(string|RegExp)[]){
  await expect(rows).toHaveCount(names.length)
  for(const [i,name] of names.entries())await expect(rows.nth(i)).toHaveAccessibleName(name)
}

/** Claude and Codex of this fleet are asked like the real tools, and say what models they have. */
function withModels(root:string){
  createFleet(root)
  const pool=JSON.parse(readFileSync(join(root,'pool.json'),'utf8')),own=join(root,'tools','worker.py')
  mkdirSync(join(root,'tools'))
  writeFileSync(own,`import runpy, sys
with open(${JSON.stringify(join(root,'asked'))}, "a", encoding="utf-8") as log:
    print(*sys.argv[1:], file=log)
sys.argv[:1] = [${JSON.stringify(resolve('tests','worker.py'))}, ${JSON.stringify(root)}]
runpy.run_path(sys.argv[0], run_name="__main__")
`)
  for(const [id,...args] of [['claude','claude'],['fable','claude','--model','fable'],['codex','codex']]){
    const {command}=pool.resources[id]
    // A leader with this much room can look something up first.
    Object.assign(pool.resources[id],{command:[...command.slice(0,3),own,...args],context_bytes:131072})
  }
  offers(root,'gpt-6.3-astra','gpt-6.2-astra','gpt-6.2-sol','gpt-6.1-terra','gpt-6-astra','gpt-6-luna')
  writeFileSync(join(root,'pool.json'),JSON.stringify(pool))
}
/** What the tools say they have, from the next live check on. */
function offers(root:string,...gpt:string[]){
  const efforts=['low','medium','high','xhigh','max'],codex=gpt.map((model,place)=>[model,{model,effort:'medium',place,efforts,faster:true}])
  const opus={model:'claude-opus-5-6',place:0,efforts}
  writeFileSync(join(root,'models.json'),JSON.stringify({
    claude:{opus,default:opus,sonnet:{model:'claude-sonnet-5-6',place:1,efforts},haiku:{model:'claude-haiku-5-5',place:2},
      fable:{model:'claude-fable-5-2',place:3,efforts}},
    codex:Object.fromEntries([...codex,['default',codex[0][1]]]),
  }))
}
const asked=(root:string)=>readFileSync(join(root,'asked'),'utf8').split('\n').filter(line=>line.includes('--model')&&!line.includes('--probe'))

/** The list starts a live check by itself. The folder of a test can only go when that has ended. */
const checked=(page:Page)=>expect(page.getByRole('button',{name:'Refresh usage and probes',includeHidden:true})).toBeEnabled()
test.afterEach(({page})=>checked(page))

test('what is typed right after a shortcut goes where it leads',async({page,native})=>{
  withModels(native.root)
  await native.trust(true)
  await native.load(page)
  await expect(who(page)).toBeVisible()
  const leads=async(key:string,to:string)=>{
    await page.getByRole('button',{name:'Close leader'}).click()
    // Before the next frame, as with somebody who types fast on a busy computer.
    expect(await page.evaluate(async key=>{
      window.dispatchEvent(new KeyboardEvent('keydown',{key,ctrlKey:true}))
      await null
      return document.activeElement?.getAttribute('aria-label')
    },key)).toBe(to)
  }
  await leads('j','Find a model or an account')
  await page.keyboard.press('Escape')
  await leads('l','Message the leader')
})

test('a message goes to the model, the effort and the speed that a person chose',async({page,native})=>{
  const diag=await composerDiagnostics(page)
  try{
  withModels(native.root)
  await native.trust(true)
  await native.load(page)
  await diag.observeCalls()
  await expect(who(page)).toHaveAccessibleName('Who answers: Auto')
  // From here on the keyboard is enough.
  await page.keyboard.press('ControlOrMeta+j')
  await expect(row(page,'Opus 5.6')).toBeVisible()
  await expect(row(page,/^Auto/)).toHaveAttribute('aria-selected','true')
  diag.mark("first-picker")
  await page.keyboard.type('opus max')
  await named(list(page).getByRole('option'),['Opus 5.6, max'])
  await page.keyboard.press('Enter')
  await expect(who(page)).toHaveAccessibleName('Who answers: Opus 5.6, max')
  await expect(box(page)).toBeFocused()
  await expect(panel(page).locator('.disclosure')).toContainText('Nobody else gets it')
  diag.mark("first-insertion")
  await page.keyboard.type('Is anything stuck?')
  await page.keyboard.press('Enter')
  diag.mark("first-send")
  await answered(page,1)
  await expect(panel(page).locator('.speaker')).toContainText('Opus 5.6max')
  expect(asked(native.root)).toEqual(['claude --model opus --effort max'])
  // The history can be visible before the previous send has settled.
  diag.mark("first-settle")
  await expect(box(page),'the first checked turn is settled and ready for another message').toBeEditable()
  await expect(box(page),'the first deliberate send kept focus in the composer').toBeFocused()
  // An effort is chosen with the arrows too, and fast mode comes after the last one.
  await page.keyboard.press('ControlOrMeta+j')
  // The list opens with the next frame, and until then the keys go to the message.
  await expect(list(page)).toBeVisible()
  diag.mark("second-picker")
  await page.keyboard.type('6.3')
  await expect(row(page,'GPT-6.3-Astra, medium')).toHaveAttribute('aria-selected','true')
  await page.keyboard.press('ArrowRight')
  await expect(row(page,'GPT-6.3-Astra, high')).toBeVisible()
  for(let i=0;i<4;i++)await page.keyboard.press('ArrowRight')
  await expect(row(page,'GPT-6.3-Astra, medium, fast')).toContainText('Fast mode answers sooner')
  await page.keyboard.press('Enter')
  diag.mark("second-picker-return")
  await expect(who(page),'the second model and effort were chosen').toHaveAccessibleName('Who answers: GPT-6.3-Astra, medium, fast')
  await expect(box(page),'the picker returned to an editable composer').toBeEditable()
  await expect(box(page),'the picker returned keyboard focus to the composer').toBeFocused()
  diag.mark("second-insertion")
  await page.keyboard.type('And now?')
  await expect(box(page),'the second deliberate message was inserted').toHaveValue('And now?')
  await page.keyboard.press('Enter')
  diag.mark("second-send")
  await answered(page,2)
  await expect(panel(page).locator('.question')).toHaveText(['Is anything stuck?','And now?'])
  await expect(panel(page).locator('.speaker').last()).toContainText('GPT-6.3-Astramedium, fast')
  expect(asked(native.root)[1]).toBe('codex --model gpt-6.3-astra --effort medium --fast')
  // Both are on top now, and the choice is still there after a restart.
  diag.mark("restore-route")
  await page.reload()
  await expect(who(page)).toHaveAccessibleName('Who answers: GPT-6.3-Astra, medium, fast')
  await who(page).click()
  await named(list(page).getByRole('group',{name:'Last used'}).getByRole('option'),['GPT-6.3-Astra, medium, fast, chosen','Opus 5.6, max'])
  }catch(error){await diag.failed(error)}
})

/** So many questions have their whole answer. */
const answered=(page:Page,n:number)=>expect(panel(page).locator('.turnMeta').filter({hasText:'Checked'})).toHaveCount(n)

/** A question to Opus, whose words come when the test says so. */
async function asking(page:Page,native:{root:string;trust:(allIn:boolean)=>Promise<unknown>;load:(page:Page)=>Promise<void>}){
  const says=join(native.root,'says')
  withModels(native.root)
  writeFileSync(says,'')
  await native.trust(true)
  await native.load(page)
  await expect(who(page)).toBeVisible()
  await page.keyboard.press('ControlOrMeta+j')
  await expect(row(page,'Opus 5.6')).toBeVisible()
  await page.keyboard.type('opus max')
  await page.keyboard.press('Enter')
  await page.keyboard.type('Is anything stuck?')
  await page.keyboard.press('Enter')
  return (...lines:(object|string)[])=>appendFileSync(says,lines.map(line=>(typeof line==='string'?line:JSON.stringify(line))+'\n').join(''))
}
const start='{"brief":"","edits":{"answer.json":"{\\"answer\\":\\"'

test('an answer can be read while it grows, and stays where it is when it is done',async({page,native})=>{
  writeFileSync(join(native.root,'answer.md'),'Nothing is **stuck**.')
  const say=await asking(page,native),turn=panel(page).locator('.turn'),does=turn.locator('.turnMeta').getByRole('status')
  await expect(does).toHaveText('Waiting for the first word')
  await expect(turn.locator('.question')).toHaveText('Is anything stuck?')
  await expect(turn.locator('.speaker')).toContainText(/^Opus 5\.6max\d+ s$/)
  say({n:1,kind:'thinking',at:0},{thought:'**Looking** at '},{thought:'the queue.'})
  await expect(does).toHaveText('Thinking')
  await expect(turn.locator('.thought')).toHaveText('Looking at the queue.')
  say({n:1,kind:'thinking',at:0,end:900},{n:2,kind:'replying',at:900},{text:start+'Nothing is **stu'})
  await expect(turn.locator('.answer')).toContainText('Nothing is')
  await expect(does).toHaveText('Replying')
  await expect(turn.locator('.thought')).toHaveCount(0)
  const places=()=>Promise.all(['.question','.speaker b','.answer','.turnMeta'].map(async part=>(await turn.locator(part).boundingBox())!.y))
  const before=await places()
  say({text:'ck**.\\"'},{used:[{model:'claude-opus-5-6',input:1000,output:2000}]},'done')
  await expect(turn.locator('.turnMeta')).toContainText(/^Checked, .+, 3,000 tokens, about \$0\.\d\d, included in your plans$/)
  await expect(turn.locator('.answer strong')).toHaveText('stuck')
  expect(await places()).toEqual(before)
  await turn.getByRole('button',{name:'How it went'}).click()
  await expect(page.getByRole('dialog',{name:'Leader chat'}).locator('.thought')).toHaveText('Looking at the queue.')
})

test('what the leader looks up stands above its answer, from the moment it knows',async({page,native})=>{
  writeFileSync(join(native.root,'asks'),JSON.stringify(['jobs --failed --since 1h','account:codex']))
  const say=await asking(page,native),turn=panel(page).locator('.turn'),up=turn.getByText(/^Looked up: /)
  await expect(up).toHaveText(/^Looked up: Jobs .*failed.*, .*Codex/)
  await expect(turn.locator('.turnMeta').getByRole('status')).toBeVisible()
  const before=await up.boundingBox(),said=await up.textContent()
  say({text:start+'The local'},'done')
  await answered(page,1)
  expect(await up.boundingBox()).toEqual(before)
  await expect(up).toHaveText(said!)
  await expect(turn.locator('.turnMeta').last()).toContainText('Checked')
  await page.reload()
  await expect(up).toHaveText(said!)
})

test('what the leader does stands below its answer with the reason, and a person can take it back',async({page,native})=>{
  const say=await asking(page,native),turn=panel(page).locator('.turn'),step=(says:string)=>turn.locator('.deeds li').filter({hasText:says})
  const paused=()=>(native.cli('queue','status') as {paused:boolean}).paused
  native.cli('queue','add','mission.json','--id','old')
  // Somebody worked on it, so it cannot be put back.
  mkdirSync(join(native.root,'.spool','runs','q-old'),{recursive:true})
  writeFileSync(join(native.root,'steps'),JSON.stringify([
    {do:'pause',why:'The checks on main are red.'},{do:'off',to:'agy',why:'It fails each call.'},
    {do:'cancel',to:'old',why:'A newer job does the same.'},{do:'on',to:'nobody',why:'It made that up.'}]))
  say({text:start+'The local'},'done')
  await answered(page,1)
  await expect(turn.locator('.deeds li')).toHaveCount(4)
  await expect(step('Paused the queue')).toContainText('The checks on main are red.')
  // An agent has its name for people here.
  await expect(step('Turned Antigravity off')).toBeVisible()
  await expect(step('Turn nobody on')).toContainText('That did not work: there is no agent nobody')
  expect(paused()).toBe(true)
  await turn.getByRole('button',{name:'Undo: Paused the queue'}).click()
  await expect(step('Pause the queue').or(step('Paused the queue'))).toContainText('You took this back.')
  expect(paused()).toBe(false)
  // What nobody can take back waits, and stands on the home page as well.
  await expect(step('Cancel old')).toContainText('It cannot be put back.')
  await expect(page.getByRole('heading',{name:'Cancel old?'})).toBeVisible()
  await turn.getByRole('button',{name:'Cancel old'}).click()
  await expect(step('Cancelled old')).toBeVisible()
  await expect(page.getByRole('heading',{name:'Cancel old?'})).toHaveCount(0)
  await page.reload()
  await expect(step('Cancelled old')).toBeVisible()
  // It says what it does. One more button for the same would be one too many.
  await expect(turn.getByRole('button',{name:'Open the queue'})).toHaveCount(0)
  // Dragging the leader away marks nothing of what it said, also where the pointer runs ahead of it.
  const head=(await panel(page).getByRole('heading',{name:'Leader'}).boundingBox())!
  await page.mouse.move(head.x+20,head.y+10);await page.mouse.down()
  for(const y of [300,page.viewportSize()!.height-30])await page.mouse.move(600,y,{steps:4})
  expect(await page.evaluate(()=>String(getSelection()))).toBe('')
  await page.mouse.up()
})

test('a long answer is read from its start, and who scrolls away stays there',async({page,native})=>{
  const say=await asking(page,native),thread=panel(page).locator('.thread'),lines=(n:number)=>Array.from({length:n},(_,i)=>'Line '+i+'.\\\\n\\\\n').join('')
  const at=()=>thread.evaluate(e=>e.scrollTop),top=()=>panel(page).locator('.question').evaluate(e=>Math.round(e.getBoundingClientRect().top-e.closest('.thread')!.getBoundingClientRect().top))
  say({text:start+lines(8)})
  await expect(thread).toContainText('Line 7.')
  say({text:lines(40)})
  await expect(thread).toContainText('Line 39.')
  expect(await top()).toBe(16)
  await thread.evaluate(e=>e.scrollTo(0,300))
  say({text:'The end.'})
  await expect(thread).toContainText('The end.')
  expect(await at()).toBe(300)
  say('done')
  await expect(thread).toContainText('Checked')
})

test('a mouse finds each effort too, and older models wait behind one line',async({page,native})=>{
  withModels(native.root)
  const {token}=await native.trust(true)
  await native.invoke({token,request:{op:'snapshot',refresh:true}})
  await native.load(page)
  await who(page).click()
  const codex=list(page).getByRole('group',{name:/^Codex subscription, 57% left/}).getByRole('option')
  const newest=['GPT-6.3-Astra, medium','GPT-6.2-Astra, medium','GPT-6.2-Sol, medium','GPT-6.1 Terra, medium']
  await named(codex,[...newest,'2 more models'])
  await row(page,'2 more models').click()
  await named(codex,[...newest,'GPT-6-Astra, medium','GPT-6-Luna, medium'])
  await expect(row(page,/^GPT-6-Astra/)).toHaveAttribute('aria-selected','true')
  await row(page,/^GPT-6-Luna/).click()
  await expect(who(page)).toHaveAccessibleName('Who answers: GPT-6-Luna, medium')
  // Fast mode goes with every effort, so the list stays. An effort is the last word.
  await who(page).click()
  await row(page,/^GPT-6.1 Terra/).getByRole('button',{name:'medium'}).click()
  await row(page,/^GPT-6.1 Terra/).getByRole('button',{name:'fast'}).click()
  await expect(who(page)).toHaveAccessibleName('Who answers: GPT-6.1 Terra, medium, fast')
  await row(page,/^GPT-6.1 Terra/).last().getByRole('button',{name:'extra high'}).click()
  await expect(who(page)).toHaveAccessibleName('Who answers: GPT-6.1 Terra, extra high, fast')
  await expect(list(page)).toHaveCount(0)
  await who(page).click()
  await row(page,'Sonnet 5.6').click()
  await expect(who(page)).toHaveAccessibleName('Who answers: Sonnet 5.6')
  // A click beside it leaves all as it was.
  await who(page).click()
  await page.mouse.click(300,300)
  await expect(list(page)).toHaveCount(0)
  await expect(who(page)).toHaveAccessibleName('Who answers: Sonnet 5.6')
})

test('a model that its tool has no more gives way to its successor, and a new one is there at once',async({page,native})=>{
  withModels(native.root)
  await native.trust(true)
  await native.load(page)
  const pick=async(words:string,name:string)=>{
    await who(page).click()
    await page.getByRole('combobox').fill(words)
    await expect(row(page,name)).toHaveAttribute('aria-selected','true')
    await page.keyboard.press('Enter')
    await expect(who(page)).toHaveAccessibleName('Who answers: '+name)
  }
  const check=async(...gpt:string[])=>{
    offers(native.root,...gpt)
    await page.getByRole('button',{name:'Refresh usage and probes'}).click()
  }
  await pick('6.2-astra high','GPT-6.2-Astra, high')
  await check('gpt-6.4-astra','gpt-6.1-terra')
  await expect(panel(page)).toContainText('GPT-6.2-Astra is no longer offered, so GPT-6.4-Astra is selected.')
  await expect(who(page)).toHaveAccessibleName('Who answers: GPT-6.4-Astra, high')
  await who(page).click()
  await named(list(page).getByRole('group',{name:/^Codex/}).getByRole('option'),['GPT-6.4-Astra, high, chosen','GPT-6.1 Terra, medium'])
  await page.keyboard.press('Escape')
  await page.keyboard.type('Is anything stuck?')
  await page.keyboard.press('Enter')
  await answered(page,1)
  await expect(panel(page).locator('.speaker')).toContainText('GPT-6.4-Astrahigh')
  expect(asked(native.root)).toEqual(['codex --model gpt-6.4-astra --effort high'])
  // Once is enough.
  await expect(panel(page)).not.toContainText('no longer offered')
  await pick('terra','GPT-6.1 Terra, medium')
  await check('gpt-6.4-astra')
  await expect(panel(page)).toContainText('GPT-6.1 Terra is no longer offered, so Spool picks.')
  await expect(who(page)).toHaveAccessibleName('Who answers: Auto')
})

test('Auto names who would answer now, and that is who answers',async({page,native})=>{
  withModels(native.root)
  const {token}=await native.trust(true),line=panel(page).locator('.disclosure'),refresh=page.getByRole('button',{name:'Refresh usage and probes'})
  await native.load(page)
  await refresh.click()
  await expect(line.locator('summary')).toHaveText(/^Next eligible: GPT-6\.3-Astra\. Fallback: Fable 5\.2\. Data on/)
  // As soon as its limit is used up, the next one is named, with what holds the first one.
  writeFileSync(join(native.root,'left.json'),'{"codex-primary":0}')
  await refresh.click()
  await expect(line.locator('summary')).toHaveText(/^Next eligible: Fable 5\.2\. Fallback: Opus 5\.6\. Data on/)
  await line.locator('summary').click()
  await expect(line).toContainText(/GPT-6\.3-Astra: used up, back in \dd\./)
  await who(page).click()
  await expect(row(page,/^Auto/)).toContainText('Next eligible: Fable 5.2')
  await page.keyboard.press('Escape')
  await box(page).fill('Is anything stuck?')
  await page.keyboard.press('Enter')
  await answered(page,1)
  await expect(panel(page).locator('.speaker')).toContainText('Fable 5.2')
  // Jobs keep all of them busy, and one gets no jobs at all. The leader has a place of its own.
  const s=await native.invoke<Snapshot>({token,request:{op:'snapshot',refresh:false}})
  for(const id of ['fable','claude','agy'])s.workers[id].blocked='no free slots'
  Object.assign(s.workers.fable,{off:true,blocked:'fable is turned off'})
  await checked(page)
  await answer(page,'snapshot',s)
  await expect(line.locator('summary')).toHaveText(/^Next eligible: Fable 5\.2\. Fallback: Opus 5\.6\. Data on/)
  // Only when nothing is left anywhere, nobody does. Then it says who is back first.
  const pause=(id:string,hours:number)=>{const w=s.workers[id];w.leader_blocked=w.blocked=`group ${w.group} paused until later`;s.groups[w.group].paused_until=s.as_of+hours*3600+60}
  pause('fable',4);pause('claude',4);pause('agy',2)
  await answer(page,'snapshot',s)
  await expect(line.locator('summary')).toHaveText(/^Next eligible: Local model\. Data on/)
  pause('local',5)
  await answer(page,'snapshot',s)
  await expect(line.locator('summary')).toHaveText(/^Spool can answer from the map\. Antigravity is back in 2h\./)
  await expect(line).toContainText('Opus 5.6: used up, back in 4h.')
})

test('Spool can answer from the map when no model can answer',async({page,native})=>{
  withModels(native.root)
  const file=join(native.root,'pool.json'),pool=JSON.parse(readFileSync(file,'utf8'))
  delete pool.groups.workstation.spare
  Object.assign(pool.groups.workstation,{billing:'subscription',windows:['codex-primary']})
  writeFileSync(file,JSON.stringify(pool))
  writeFileSync(join(native.root,'left.json'),JSON.stringify(Object.fromEntries(Object.keys(pool.windows).map(key=>[key,0]))))
  const {token}=await native.trust(true)
  native.cli('queue','add','mission.json','--id','waiting')
  await native.invoke({token,request:{op:'snapshot',refresh:true}})
  await native.load(page)
  await expect(panel(page).locator('summary')).toContainText('Spool can answer from the map.')
  await box(page).fill('What waits?')
  await box(page).press('Enter')
  const turn=panel(page).locator('.turn').last()
  await expect(turn.locator('.speaker')).toContainText('Spool')
  await expect(turn.locator('.answer')).toContainText('job:waiting — queued')
  await expect(turn.locator('.turnMeta')).toHaveText('From the map, no model called')
  await expect(turn.getByRole('button',{name:'How it went'})).toHaveCount(0)
  await page.reload()
  await expect(turn.locator('.answer')).toContainText('job:waiting — queued')
  if(process.env.SPOOL_PICTURES)for(const theme of ['light','dark']){
    await page.evaluate(theme=>{document.documentElement.dataset.theme=theme},theme)
    await panel(page).screenshot({path:join(process.env.SPOOL_PICTURES,'leader-map-'+theme+'.png')})
  }
})

test('who cannot answer says why and when, and leads to what helps',async({page,native})=>{
  withModels(native.root)
  const {token}=await native.trust(true)
  const s=await native.invoke<Snapshot>({token,request:{op:'snapshot',refresh:true}}),of=(id:string)=>s.accounts!.find(a=>a.workers.includes(id))!
  await native.load(page)
  await expect(who(page)).toBeVisible()
  await page.keyboard.press('ControlOrMeta+j')
  await expect(list(page)).toBeVisible()
  await page.keyboard.type('opus high')
  await page.keyboard.press('Enter')
  await expect(who(page)).toHaveAccessibleName('Who answers: Opus 5.6, high')
  // Fable has a week of its own. The rest of Claude goes on when that is used up.
  const fable=of('claude').limits.find(l=>l.id==='fable')!
  Object.assign(fable,{state:'used_up',percent_left:0,resets_at:s.as_of+3*86400+60})
  s.workers.agy.off=true
  Object.assign(of('codex').limits[0],{state:'used_up',percent_left:0,resets_at:s.as_of+3*3600+60})
  await checked(page)
  await answer(page,'snapshot',s)
  await who(page).click()
  await expect(row(page,'Fable 5.2, used up, back in 3d')).toBeVisible()
  await named(list(page).getByRole('group',{name:'Cannot answer now'}).getByRole('option'),['Codex subscription, used up, back in 3h'])
  // It gets no jobs, and still answers the leader's questions.
  await expect(list(page).getByRole('group',{name:'Antigravity'}).getByRole('option').first()).toBeVisible()
  await page.keyboard.press('Escape')
  s.workers.claude.signed_out=true
  of('claude').state='signed_out'
  await answer(page,'snapshot',s)
  await expect(panel(page)).toContainText('Opus 5.6 cannot answer now: signed out.')
  await who(page).click()
  await expect(row(page,'Claude subscription, signed out')).toBeVisible()
  await expect(row(page,/^Opus/)).toHaveCount(0)
  await page.keyboard.type('opus')
  await page.keyboard.press('Enter')
  await expect(page.getByRole('dialog')).toContainText('claude')
  await page.keyboard.press('Escape')
  await panel(page).getByRole('button',{name:'Let Spool pick'}).click()
  await expect(who(page)).toHaveAccessibleName('Who answers: Auto')
})

test('the next preference and recorded answers are separate facts',async({page,native})=>{
  withModels(native.root)
  await native.trust(true)
  await native.load(page)
  await page.getByRole('button',{name:'Refresh usage and probes'}).click()
  const line=panel(page).locator('.disclosure summary')
  await expect(line).toContainText('Next eligible: GPT-6.3-Astra.')
  const at=Math.floor(Date.now()/1000)
  const result=(id:string,writer:string|null,status:string,uses?:Turn['uses']):Turn=>({
    id,writer,status,uses,message:id,answer:'Recorded answer',at,action:null,units:1,handoffs:0,resume:null})
  const turns=[
    result('receipt-map',null,'map'),
    result('receipt-older','codex','verified'),
    result('receipt-actual','fable','verified',{name:'Fable 5.2 archived',words:'Fable 5.2 archived',mark:'claude',effort:'high',exact:true,fast:false})
  ]
  await answer(page,'history',{turns,unreadable:0})
  await page.getByRole('button',{name:'Reload conversation'}).click()
  const shown=(id:string)=>panel(page).locator('.turn').filter({has:page.getByText(id,{exact:true})})
  await expect(shown('receipt-actual').locator('.speaker')).toContainText('Fable 5.2 archived')
  await expect(shown('receipt-older').locator('.speaker')).toContainText('Worker codex, model not recorded')
  await expect(shown('receipt-older').locator('.speaker')).not.toContainText('GPT-6.3-Astra')
  await expect(shown('receipt-map').locator('.speaker')).toContainText('Spool')
  await expect(shown('receipt-map').locator('.turnMeta')).toContainText('From the map, no model called')
  await who(page).click()
  await expect(row(page,'Opus 5.6')).toBeVisible()
  await page.keyboard.type('opus max')
  await page.keyboard.press('Enter')
  await expect(line).toContainText('Selected: Opus 5.6.')
  await expect(shown('receipt-actual').locator('.speaker')).toContainText('Fable 5.2 archived')
  await expect(shown('receipt-older').locator('.speaker')).toContainText('Worker codex, model not recorded')
})

test('the leader describes system dictation and keeps inserted text and composing Enter in the draft',async({page,native})=>{
  const diag=await composerDiagnostics(page)
  try{
  withModels(native.root)
  neighbour(native,'second-factory')
  await native.trust(true)
  await native.load(page)
  await diag.observeCalls()
  const message=box(page),send=panel(page).getByRole('button',{name:'Send message'})
  diag.mark("description")
  await expect(message).toHaveAccessibleDescription('Use your keyboard’s dictation, then review and send.')
  await page.getByRole('button',{name:'Close leader'}).click()
  await page.keyboard.press('ControlOrMeta+l')
  await expect(message).toBeFocused()
  // Text insertion is synthetic: no microphone or speech recognition is used.
  const text='Review the build. 変更を確認。\nKeep the existing checks.'
  diag.mark("synthetic-insertion")
  await page.keyboard.insertText(text)
  await expect(message,'the synthetic text insertion reaches the controlled input').toHaveValue(text)
  diag.mark("composing-enter")
  await message.dispatchEvent('keydown',{key:'Enter',bubbles:true,isComposing:true})
  await expect(message,'composing Enter leaves every character in the draft').toHaveValue(text)
  await expect(message).toBeFocused()
  await expect(panel(page).locator('.question')).toHaveCount(0)
  await page.getByRole('button',{name:'Close leader'}).click()
  diag.mark("close-reopen")
  await expect(message).toHaveCount(0) // ordinary closing still removes the actual panel
  await page.keyboard.press('ControlOrMeta+l')
  await expect(message).toBeFocused()
  await expect(message,'same-factory close and reopen keeps the draft').toHaveValue(text)
  diag.mark("explicit-send")
  await send.click()
  await answered(page,1)
  expect(await panel(page).locator('.question').textContent()).toBe(text)
  diag.mark("successful-settle")
  await expect(message,'a deliberate successful send clears the draft').toHaveValue('')
  await expect(message,'the composer is writable after the reply settles').toBeEditable()
  await expect(message,'focus stays after the deliberate send has settled').toBeFocused()

  // The existing failure path returns to the text field without sending a second turn.
  const unsent='Keep this until the engine can accept it.'
  diag.mark('refused-send')
  await answer(page,'lead','Synthetic refused send',true)
  await diag.observeCalls()
  await message.fill(unsent)
  await send.click()
  await expect(page.getByRole('alert')).toContainText('Synthetic refused send')
  diag.mark("refused-settle")
  await expect(message,'a refused send restores the same draft').toHaveValue(unsent)
  await expect(message,'the refused draft is writable again').toBeEditable()
  await expect(message,'focus stays on a refused draft after the engine settles').toBeFocused()
  await expect(panel(page).locator('.question')).toHaveCount(1)

  // Different factory/session keys don't inherit the previous draft. Returning
  // to the original one also starts a new draft, as before this change.
  const rail=page.getByRole('navigation',{name:'Factory'}).getByRole('button',{name:'Switch factory'})
  const switchTo=async(name:string)=>{
    await rail.click()
    await page.getByRole('dialog',{name:'Switch factory'}).getByRole('button',{name:new RegExp('^'+name)}).click()
    await expect(rail).toContainText(name)
  }
  diag.mark("factory-switch")
  await switchTo('second-factory')
  await switchTo('Atlas')
  await page.keyboard.press('ControlOrMeta+l')
  await expect(message,'a previous factory/session draft is not resurrected').toHaveValue('')
  await expect(message).toBeFocused()
  }catch(error){await diag.failed(error)}
})

test('an answer that arrives later does not take focus from the person reading another place',async({page,native})=>{
  const diag=await composerDiagnostics(page)
  let release=()=>{},calls=0
  let stopped=new Promise<void>(done=>{release=done})
  try{
    withModels(native.root)
    await native.trust(true)
    await native.load(page,async(op,said)=>{if(op.op==='lead'){calls++;await stopped}return said})
    await diag.observeCalls()
    const message=box(page),send=panel(page).getByRole('button',{name:'Send message'})
    const work=page.getByRole('button',{name:'Work',exact:true})
    diag.mark('first-send')
    await message.fill('What can wait?')
    await send.click()
    diag.mark('first-pending')
    await expect(message,'the pending draft is read-only, not disabled').toHaveJSProperty('readOnly',true)
    await expect(message).toBeEnabled()
    await expect(message,'focus stays on the draft during the wait').toBeFocused()
    await expect(send,'the Send control is disabled during the wait').toBeDisabled()
    diag.mark('pending-typing')
    await page.keyboard.insertText('This must not be inserted')
    await page.keyboard.press('Enter')
    await expect(message,'neither text nor Enter can change or resend the pending draft').toHaveValue('')
    await expect(send).toBeDisabled()
    await work.focus()
    await expect(work,'the person moved focus away before the reply').toBeFocused()
    diag.mark('first-settle')
    release()
    await answered(page,1)
    await expect(message,'first delayed reply has settled').toBeEditable()
    await expect(work,'the delayed answer does not steal keyboard focus').toBeFocused()
    expect(calls,'one actual leader call').toBe(1)

    diag.mark('second-send')
    stopped=new Promise<void>(done=>{release=done})
    await message.fill('What is next?')
    await send.click()
    diag.mark('second-pending')
    await expect(message,'second deliberate send is waiting').toHaveJSProperty('readOnly',true)
    await expect(send).toBeDisabled()
    diag.mark('close-reopen')
    await page.getByRole('button',{name:'Close leader'}).click()
    const open=page.getByRole('button',{name:'Show leader',exact:true})
    await expect(open,'closing moves focus to the reopen control').toBeFocused()
    await expect(message,'the closed panel has no input').toHaveCount(0)
    // Reopening is the person's choice while the old panel's reply is pending.
    await open.click()
    await expect(message,'reopened pending draft cannot be edited').toHaveJSProperty('readOnly',true)
    await expect(send).toBeDisabled()
    await work.focus()
    await expect(work,'the person moved to another control after reopening').toBeFocused()
    diag.mark('second-settle')
    release()
    await answered(page,2)
    await expect(message,'second delayed reply has settled').toBeEditable()
    await expect(message).toHaveValue('')
    await expect(work,'a reply to the closed panel cannot move focus after reopening').toBeFocused()
    await expect(panel(page).locator('.question')).toHaveText(['What can wait?','What is next?'])
    expect(calls,'two deliberate sends, no duplicate call').toBe(2)
  }catch(error){await diag.failed(error)}finally{release()}
})


test('closing the leader returns focus and its late composer receives only the requested focus',async({page,native})=>{
  withModels(native.root)
  neighbour(native,'second-factory')
  await native.trust(true)
  let gate:Promise<void>|undefined,release=()=>{}
  const pause=()=>{gate=new Promise<void>(done=>{release=done})}
  const resume=()=>{gate=undefined;release()}
  // Freeze the synthetic snapshot receipt while the factory itself changes.
  await native.load(page,async(op,said)=>{if(op.op==='snapshot'&&gate)await gate;return said})
  const message=box(page),work=page.getByRole('button',{name:'Work',exact:true})
  const rail=page.getByRole('navigation',{name:'Factory'}).getByRole('button',{name:'Switch factory'})
  const switchTo=async(name:string)=>{
    await rail.click()
    await page.getByRole('dialog',{name:'Switch factory'}).getByRole('button',{name:new RegExp('^'+name)}).click()
    await expect(rail).toContainText(name)
  }
  try{
    await expect(message).toBeEditable()
    await page.getByRole('button',{name:'Close leader'}).click()
    const open=page.getByRole('button',{name:'Show leader',exact:true})
    await expect(open,'the committed closed panel leaves focus on its opener').toBeFocused()
    await expect(message).toHaveCount(0)
    await open.click()
    await expect(message).toBeFocused()
    for(const stays of [true,false]){
      await switchTo('second-factory')
      pause()
      await switchTo('Atlas')
      await page.keyboard.press('ControlOrMeta+l')
      await expect(panel(page),'a deliberate open before the reading gives the panel focus').toBeFocused()
      await expect(message).toHaveCount(0)
      if(!stays){await work.focus();await expect(work).toBeFocused()}
      resume()
      await expect(message).toBeEditable()
      if(stays)await expect(message,'the late composer receives the requested panel focus').toBeFocused()
      else await expect(work,'the late composer does not take back focus').toBeFocused()
    }
  }finally{resume()}
})
