import { appendFileSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs'
import { join, resolve } from 'node:path'
import { type Locator, type Page } from '@playwright/test'
import { expect, visit } from './app'
import { calm, demo } from './demo'
import { answer, createFleet, neighbour, test } from './native'
import type { Operation, Snapshot, Turn, Workspace } from '../src/types'

const panel=(page:Page)=>page.getByRole('complementary',{name:'Leader'})
const who=(page:Page)=>panel(page).getByRole('button',{name:/^Who answers/})
const list=(page:Page)=>page.getByRole('listbox',{name:'Who can answer'})
const row=(page:Page,name:string|RegExp)=>list(page).getByRole('option',{name})
const box=(page:Page)=>page.getByLabel('Message the leader')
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

test('system dictation guidance leaves inserted text in the draft until a deliberate send',async({page,native})=>{
  withModels(native.root)
  await native.trust(true)
  await native.load(page)
  const message=box(page),send=panel(page).getByRole('button',{name:'Send message'})
  await expect(message).toHaveAccessibleDescription('Use your keyboard’s dictation, then review and send.')
  await page.keyboard.press('ControlOrMeta+l')
  await expect(message).toBeFocused()
  // Synthetic text insertion only; no microphone or speech recognition is used.
  const text='Review the build. 変更を確認。\nKeep the existing checks.'
  await page.keyboard.insertText(text)
  await expect(message).toHaveValue(text)
  await message.dispatchEvent('keydown',{key:'Enter',bubbles:true,isComposing:true})
  // A Mac says it so, once the word is done.
  await message.dispatchEvent('keydown',{key:'Enter',bubbles:true,keyCode:229})
  await expect(message).toHaveValue(text)
  await expect(panel(page).locator('.question')).toHaveCount(0)
  await send.click()
  await answered(page,1)
  expect(await panel(page).locator('.question').textContent()).toBe(text)
  await expect(message).toHaveValue('')
  await expect(message).toBeEditable()
  await expect(message).toBeFocused()
  // A refused send brings the same draft back and sends no second question.
  const unsent='Keep this until the engine can accept it.'
  await answer(page,'lead','Synthetic refused send',true)
  await message.fill(unsent)
  await send.click()
  await expect(page.getByRole('alert')).toContainText('Synthetic refused send')
  await expect(message).toHaveValue(unsent)
  await expect(message).toBeEditable()
  await expect(message).toBeFocused()
  await expect(panel(page).locator('.question')).toHaveCount(1)
})

test('a message goes to the model, the effort and the speed that a person chose',async({page,native})=>{
  withModels(native.root)
  await native.trust(true)
  await native.load(page)
  await expect(who(page)).toHaveAccessibleName('Who answers: Auto')
  // From here on the keyboard is enough.
  await page.keyboard.press('ControlOrMeta+j')
  await expect(row(page,'Opus 5.6')).toBeVisible()
  await expect(row(page,/^Auto/)).toHaveAttribute('aria-selected','true')
  await page.keyboard.type('opus max')
  await named(list(page).getByRole('option'),['Opus 5.6, max'])
  await page.keyboard.press('Enter')
  await expect(who(page)).toHaveAccessibleName('Who answers: Opus 5.6, max')
  await expect(box(page)).toBeFocused()
  await expect(panel(page).locator('.disclosure')).toContainText('Nobody else gets it')
  await page.keyboard.type('Is anything stuck?')
  await page.keyboard.press('Enter')
  await answered(page,1)
  await expect(panel(page).locator('.speaker')).toContainText('Opus 5.6max')
  expect(asked(native.root)).toEqual(['claude --model opus --effort max'])
  await expect(box(page)).toBeEditable()
  await expect(box(page)).toBeFocused()
  // An effort is chosen with the arrows too, and fast mode comes after the last one.
  await page.keyboard.press('ControlOrMeta+j')
  // The list opens with the next frame, and until then the keys go to the message.
  await expect(list(page)).toBeVisible()
  await page.keyboard.type('6.3')
  await expect(row(page,'GPT-6.3-Astra, medium')).toHaveAttribute('aria-selected','true')
  await page.keyboard.press('ArrowRight')
  await expect(row(page,'GPT-6.3-Astra, high')).toBeVisible()
  for(let i=0;i<4;i++)await page.keyboard.press('ArrowRight')
  await expect(row(page,'GPT-6.3-Astra, medium, fast')).toContainText('Fast mode answers sooner')
  await page.keyboard.press('Enter')
  await expect(who(page)).toHaveAccessibleName('Who answers: GPT-6.3-Astra, medium, fast')
  await expect(box(page)).toBeFocused()
  await page.keyboard.type('And now?')
  await expect(box(page)).toHaveValue('And now?')
  await page.keyboard.press('Enter')
  await answered(page,2)
  await expect(panel(page).locator('.question')).toHaveText(['Is anything stuck?','And now?'])
  await expect(panel(page).locator('.speaker').last()).toContainText('GPT-6.3-Astramedium, fast')
  expect(asked(native.root)[1]).toBe('codex --model gpt-6.3-astra --effort medium --fast')
  // Both are on top now, and the choice is still there after a restart.
  await page.reload()
  await expect(who(page)).toHaveAccessibleName('Who answers: GPT-6.3-Astra, medium, fast')
  await who(page).click()
  await named(list(page).getByRole('group',{name:'Last used'}).getByRole('option'),['GPT-6.3-Astra, medium, fast, chosen','Opus 5.6, max'])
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
  // The page hears of it with its next frame. Until then it follows what comes.
  await thread.evaluate(e=>new Promise<void>(done=>{e.scrollTo(0,300);requestAnimationFrame(()=>done())}))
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
  await expect(who(page)).toHaveAccessibleName('Who answers: Sonnet 5.6, medium')
  // A click beside it leaves all as it was.
  await who(page).click()
  await page.mouse.click(300,300)
  await expect(list(page)).toHaveCount(0)
  await expect(who(page)).toHaveAccessibleName('Who answers: Sonnet 5.6, medium')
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

test('what the leader says at night or to a phone appears without a press',async({page})=>{
  const turns:Turn[]=[]
  const turn=(message:string,status:string,answer:string|null):Turn=>({
    id:'turn-'+message,message,answer,at:1_790_000_000,action:null,writer:'opus',units:1,handoffs:0,status,resume:null})
  await demo(page,{...calm,get history(){return {turns:[...turns],unreadable:0}}})
  await expect(panel(page)).toContainText('Ask about your fleet')
  const looks=()=>page.evaluate(()=>void document.dispatchEvent(new Event('visibilitychange')))
  turns.unshift(turn('What waits?','running',null))
  await page.clock.setFixedTime(await page.evaluate(()=>Date.now()+61_000))
  await looks()
  const shown=panel(page).locator('.turn')
  await expect(shown).toContainText('What waits?')
  await expect(shown.getByRole('status')).toHaveText('It answers now')
  // It has not ended, so nobody waits another minute for its answer.
  turns[0]=turn('What waits?','verified','Two jobs wait for you.')
  await looks()
  await expect(shown).toContainText('Two jobs wait for you.')
  await expect(shown).not.toContainText('It answers now')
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

/** As a system puts in what somebody dictated or composed. No microphone and no speech is part of this. */
const written='  Prüfe den Build. 変更を確認。\n\n\tKeep the existing checks. 👩‍💻 \n'
test('what the engine refuses because the pool file just changed is still in the field, and goes out once',async({page,native})=>{
  withModels(native.root)
  const file=join(native.root,'pool.json'),pool=JSON.parse(readFileSync(file,'utf8')),message=box(page)
  const {token:old}=await native.trust(true)
  let now=old,read=false,held=false,answers=0,gate:Promise<void>|undefined,release=()=>{}
  await native.load(page,async(op,said)=>{
    if(op.op==='bootstrap')now=(said as Workspace).token
    if(op.op==='lead')answers++
    if(op.op==='snapshot'){read=now!==old;if(gate){held=true;await gate}}
    return said
  })
  try{
    await expect(message).toBeEditable()
    await page.keyboard.press('ControlOrMeta+l')
    await page.keyboard.insertText(written)
    // The next reading waits, so the question meets the new file before the page knows of it.
    gate=new Promise<void>(done=>{release=done})
    await page.evaluate(()=>void document.dispatchEvent(new Event('visibilitychange')))
    await expect.poll(()=>held).toBe(true)
    // Fewer calls at once need no new permission.
    pool.groups.anthropic.slots=1
    writeFileSync(file,JSON.stringify(pool))
    await page.keyboard.press('Enter')
    await expect.poll(()=>now,'the page opens the new version by itself').not.toBe(old)
    gate=undefined
    release()
    await expect.poll(()=>read).toBe(true)
    await expect(message).toBeEditable()
    await expect(message).toHaveValue(written)
    await expect(message).toBeFocused()
    await expect(panel(page).locator('.question')).toHaveCount(0)
    expect(answers).toBe(0)
    await page.keyboard.press('Enter')
    await answered(page,1)
    await expect(panel(page).locator('.question')).toHaveText(written.trim())
    await expect(message).toHaveValue('')
    await expect(message).toBeFocused()
    expect(answers).toBe(1)
  }finally{release()}
})
test('a leader draft survives closing and a look at another factory',async({page,native})=>{
  withModels(native.root)
  neighbour(native,'second-factory')
  await native.trust(true)
  await native.load(page)
  const message=box(page)
  const text='Review the build. 変更を確認。\nKeep the existing checks.'
  await message.fill(text)
  await page.getByRole('button',{name:'Close leader'}).click()
  const open=page.getByRole('button',{name:'Show leader',exact:true})
  await expect(open).toBeFocused()
  await expect(message).toHaveCount(0)
  await page.keyboard.press('ControlOrMeta+l')
  await expect(message).toBeFocused()
  await expect(message).toHaveValue(text)
  await expect(panel(page).locator('.question')).toHaveCount(0)
  await page.getByRole('button',{name:'Close leader'}).click()
  await open.click()
  await expect(message).toBeFocused()
  await expect(message).toHaveValue(text)
  const rail=page.getByRole('navigation',{name:'Factory'}).getByRole('button',{name:'Switch factory'})
  const switchTo=async(name:string)=>{
    await rail.click()
    await page.getByRole('dialog',{name:'Switch factory'}).getByRole('button',{name:new RegExp('^'+name)}).click()
    await expect(rail).toContainText(name)
  }
  await switchTo('second-factory')
  await switchTo('Atlas')
  await page.keyboard.press('ControlOrMeta+l')
  await expect(message).toBeFocused()
  await expect(message).toHaveValue(text)
  await expect(panel(page).locator('.question')).toHaveCount(0)
})

test('an answer that arrives later does not take focus from the person reading another place',async({page,native})=>{
  let release=()=>{},calls=0
  let stopped=new Promise<void>(done=>{release=done})
  try{
    withModels(native.root)
    await native.trust(true)
    await native.load(page,async(op,said)=>{if(op.op==='lead'){calls++;await stopped}return said})
    const message=box(page),send=panel(page).getByRole('button',{name:'Send message'})
    const work=page.getByRole('button',{name:'Work',exact:true})
    await message.fill('What can wait?')
    await send.click()
    await expect(message,'the pending draft is read-only, not disabled').toHaveJSProperty('readOnly',true)
    await expect(message).toBeEnabled()
    await expect(message,'focus stays on the draft during the wait').toBeFocused()
    await expect(send,'the Send control is disabled during the wait').toBeDisabled()
    await page.keyboard.insertText('This must not be inserted')
    await page.keyboard.press('Enter')
    await expect(message,'neither text nor Enter can change or resend the pending draft').toHaveValue('')
    await expect(send).toBeDisabled()
    await work.focus()
    await expect(work,'the person moved focus away before the reply').toBeFocused()
    release()
    await answered(page,1)
    await expect(message,'first delayed reply has settled').toBeEditable()
    await expect(work,'the delayed answer does not steal keyboard focus').toBeFocused()
    expect(calls,'one actual leader call').toBe(1)

    stopped=new Promise<void>(done=>{release=done})
    await message.fill('What is next?')
    await send.click()
    await expect(message,'second deliberate send is waiting').toHaveJSProperty('readOnly',true)
    await expect(send).toBeDisabled()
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
    release()
    await answered(page,2)
    await expect(message,'second delayed reply has settled').toBeEditable()
    await expect(message).toHaveValue('')
    await expect(work,'a reply to the closed panel cannot move focus after reopening').toBeFocused()
    await expect(panel(page).locator('.question')).toHaveText(['What can wait?','What is next?'])
    expect(calls,'two deliberate sends, no duplicate call').toBe(2)
  }finally{release()}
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

/** The made-up factory, whose leader answers or fails only when the test says so. No engine and no agent runs. */
async function slow(page:Page){
  const turns:Turn[]=[],calls:{answers:()=>void;fails:()=>void}[]=[],pool={version:0,open:0,read:0,allowed:true}
  const factory=(name:string,token:string)=>({name,file:'/work/'+name+'/pool.json',token:token.repeat(64),access:{trusted:pool.allowed,allIn:pool.allowed,autoRefresh:false},...!pool.allowed&&{changed:{}}})
  const workshop=()=>factory('workshop','abd'[pool.version])
  await demo(page,{...calm,
    get bootstrap(){pool.open=pool.version;return workshop()},
    get allow(){pool.allowed=true;return workshop()},
    get snapshot(){if(pool.open!==pool.version)throw Error('The pool changed.');pool.read=pool.open;return calm.snapshot},
    openFactory:factory('website','c'),
    get history(){return {turns,unreadable:0}},
    get lead(){return new Promise<Turn>((done,fail)=>{
      const id='turn-'+(calls.length+1)
      calls.push({fails:()=>fail(Error('The engine refused it.')),answers:()=>{
        turns.unshift({id,message:id,answer:'Nothing is stuck.',at:1_790_000_000,action:null,writer:'opus',units:1,handoffs:0,status:'verified',resume:null})
        done(turns[0])
      }})
    })},
  })
  // As the engine does it: who still asks for the file as it was gets an error, and the app opens the new version.
  await page.evaluate(()=>{
    type Frame={token:string;request:Operation}
    const shell=(window as unknown as {__TAURI_INTERNALS__:{invoke:(command:string,frame:Frame)=>Promise<unknown>}}).__TAURI_INTERNALS__,real=shell.invoke
    let now=''
    shell.invoke=async(command,frame)=>{
      if(now&&['snapshot','history'].includes(frame.request.op)&&frame.token!==now)throw Error('The pool changed.')
      const said=await real(command,frame)
      if(['bootstrap','openFactory'].includes(frame.request.op))now=(said as {token:string}).token
      return said
    }
  })
  const button=(name:string)=>page.getByRole('button',{name,exact:true}),message=box(page),send=button('Send message')
  await expect(message).toBeEditable()
  return {calls,message,button,send,work:button('Work'),
    /** The question is on its way, and the field takes no more words. */
    asks:async(n:number)=>{await expect.poll(()=>calls.length).toBe(n);await expect(message).not.toBeEditable();await expect(send).toBeDisabled()},
    /** Somebody writes the pool file, and the page has read the new version. */
    changes:async(allowed=true)=>{
      Object.assign(pool,{version:pool.version+1,allowed})
      await page.evaluate(()=>void document.dispatchEvent(new Event('visibilitychange')))
      await expect.poll(()=>pool.read).toBe(pool.version)
    }}
}

test('a late answer keeps the focus in the message field, and leaves it where the person went meanwhile',async({page})=>{
  const {calls,message,work,send,asks}=await slow(page),refused=page.getByRole('alert').filter({hasText:'The engine refused it.'})
  await page.keyboard.press('ControlOrMeta+l')
  // As a system puts in what somebody dictated. No microphone and no speech is part of this.
  const said='Review the build. 変更を確認。\nKeep the existing checks.'
  await page.keyboard.insertText(said)
  await message.dispatchEvent('keydown',{key:'Enter',bubbles:true,isComposing:true})
  await expect(message).toHaveValue(said)
  expect(calls,'Enter only ended a word').toHaveLength(0)
  await page.keyboard.press('Enter')
  await asks(1)
  await expect(message).toBeFocused()
  await page.keyboard.insertText('lost')
  await page.keyboard.press('Enter')
  await expect(message).toHaveValue('')
  calls[0].answers()
  await answered(page,1)
  await expect(message).toBeEditable()
  await expect(message).toBeFocused()
  // The next one is typed at once, also after the list of who can answer.
  await page.keyboard.type('What is ')
  await page.keyboard.press('ControlOrMeta+j')
  await expect(list(page)).toBeVisible()
  await page.keyboard.press('Escape')
  await expect(list(page)).toHaveCount(0)
  await page.keyboard.type('next?')
  await expect(message).toHaveValue('What is next?')
  // What was refused is there again, and the focus is where the person is by then.
  for(const [n,stays] of [[2,true],[3,false]] as const){
    await send.click()
    await asks(n)
    await expect(message).toBeFocused()
    if(!stays)await work.focus()
    calls[n-1].fails()
    await expect(refused).toBeVisible()
    await expect(message).toBeEditable()
    await expect(message).toHaveValue('What is next?')
    await expect(stays?message:work).toBeFocused()
  }
  expect(calls,'nothing was sent twice').toHaveLength(3)
})

test('the leader opens again while it answers, and a late answer moves no focus there either',async({page})=>{
  const {calls,message,button,work,asks}=await slow(page)
  for(const [n,stays] of [[1,true],[2,false]] as const){
    await message.fill('Is anything stuck?')
    await message.press('Enter')
    await asks(n)
    await button('Close leader').click()
    await expect(button('Show leader')).toBeFocused()
    await expect(message).toHaveCount(0)
    await page.keyboard.press('ControlOrMeta+l')
    await expect(message).toBeFocused()
    await expect(message).not.toBeEditable()
    await expect(panel(page).locator('.question').last()).toHaveText('Is anything stuck?')
    if(!stays)await work.focus()
    calls[n-1].answers()
    await answered(page,n)
    await expect(message).toBeEditable()
    await expect(message).toHaveValue('')
    await expect(stays?message:work).toBeFocused()
  }
})

test('a question that waits stays in its factory when the pool file changes, and no other one shows it',async({page})=>{
  const {calls,message,asks,changes}=await slow(page),rail=page.getByRole('navigation',{name:'Factory'}).getByRole('button',{name:'Switch factory'})
  await message.fill('Only for the workshop')
  await message.press('Enter')
  await asks(1)
  await changes()
  await expect(panel(page).locator('.question')).toHaveText('Only for the workshop')
  // The engine opens no other factory while the leader answers. The page does not count on that.
  await rail.click()
  await page.getByRole('dialog',{name:'Switch factory'}).getByRole('button',{name:/^website/}).click()
  await expect(rail).toContainText('website')
  await expect(panel(page)).toBeVisible()
  await expect(panel(page)).not.toContainText('Only for the workshop')
  await rail.focus()
  calls[0].fails()
  await expect(message).toBeEditable()
  await expect(message,'what was refused goes to no other factory').toHaveValue('')
  await expect(rail).toBeFocused()
})

test('the order of the leaders outlasts a new version of the pool file, also one that an older Spool kept',async({page})=>{
  // An older version kept it for this content of the file alone.
  await page.addInitScript(key=>localStorage.setItem(key,JSON.stringify(['opus','codex'])),'route:'+'a'.repeat(64))
  const {changes}=await slow(page),dialog=page.getByRole('dialog',{name:'Leader order'}),listed=dialog.getByRole('button',{name:/^Remove /})
  const shown=async()=>{await visit(page,'Leader order');await expect(dialog).toBeVisible();return listed.evaluateAll(all=>all.map(b=>b.getAttribute('aria-label')))}
  const two=await shown()
  expect(two).toHaveLength(2)
  await page.keyboard.press('Escape')
  await changes()
  expect(await shown()).toEqual(two)
  await listed.last().click()
  await dialog.getByRole('button',{name:'Save order'}).click()
  await expect(dialog).toHaveCount(0)
  await changes()
  expect(await shown()).toEqual(two.slice(0,1))
})

test('an answer that comes after the pool file changed is there, and nothing says that it failed',async({page})=>{
  const {calls,message,asks,changes}=await slow(page)
  await message.fill('Is anything stuck?')
  await message.press('Enter')
  await asks(1)
  await changes()
  calls[0].answers()
  await expect(message).toBeEditable()
  await expect(panel(page)).toContainText('Nothing is stuck.')
  await expect(page.getByRole('alert')).toHaveCount(0)
})

for(const [stays,where] of [[true,'in the message field'],[false,'where the person went']] as const)test('a draft and a refused question outlast a new version of the pool file, with the focus '+where,async({page})=>{
  const {calls,message,work,asks,changes}=await slow(page),focus=stays?message:work
  await message.focus()
  await page.keyboard.insertText(written)
  await message.evaluate((field:HTMLTextAreaElement)=>field.setSelectionRange(2,7))
  if(!stays)await work.focus()
  await changes()
  await expect(message).toHaveValue(written)
  await expect(message).toBeEditable()
  await expect(focus).toBeFocused()
  // What was selected still is, so the next word goes where it would have gone.
  if(stays)expect(await message.evaluate((field:HTMLTextAreaElement)=>[field.selectionStart,field.selectionEnd])).toEqual([2,7])
  await message.press('Enter')
  await asks(1)
  if(!stays)await work.focus()
  await changes()
  await expect(message).not.toBeEditable()
  await expect(focus).toBeFocused()
  calls[0].fails()
  await expect(page.getByRole('alert').filter({hasText:'The engine refused it.'})).toBeVisible()
  await expect(message).toBeEditable()
  await expect(message,'every character is there again').toHaveValue(written)
  await expect(focus).toBeFocused()
  if(stays){
    await page.keyboard.insertText('続き')
    await expect(message,'and the person goes on at its end').toHaveValue(written+'続き')
    await message.fill(written)
  }
  // Enter still ends a word first, and then sends once.
  await message.dispatchEvent('keydown',{key:'Enter',bubbles:true,isComposing:true})
  await expect(message).toHaveValue(written)
  expect(calls).toHaveLength(1)
  await message.press('Enter')
  await asks(2)
})

test('a question that was refused while the new version waits for permission is there once it has it',async({page})=>{
  const {calls,message,button,asks,changes}=await slow(page)
  await message.fill(written)
  await message.press('Enter')
  await asks(1)
  await changes(false)
  await expect(message).toHaveCount(0)
  calls[0].fails()
  await expect(page.getByRole('alert').filter({hasText:'The engine refused it.'})).toBeVisible()
  await expect(message,'it still asks nobody').toHaveCount(0)
  await button('Allow this version').click()
  await expect(message).toBeEditable()
  await expect(message).toHaveValue(written)
  expect(calls,'nothing was sent by itself').toHaveLength(1)
})

/** What the stand-in read for this leader turn. */
function looked(root:string,id:string){
  const body=JSON.parse(readFileSync(join(root,'.spool','runs',id,'lead.json'),'utf8')).request
  return {map:body.map as string|undefined,message:body.message as string}
}

test('the leader is told which job is open, and not after the tag is removed',async({page,native})=>{
  withModels(native.root)
  native.cli('queue','add','mission.json','--id','held-job')
  const {token}=await native.trust(true)
  const sent:Extract<Operation,{op:'lead'}>[]=[]
  await native.load(page,async(op,said)=>{
    if(op.op==='lead')sent.push(op)
    return said
  })
  await visit(page,'Queue')
  await page.getByRole('button',{name:'Close leader'}).click()
  await expect(panel(page)).toHaveCount(0)
  await page.locator('table.jobs button',{hasText:'held-job'}).click()
  await expect(page.getByRole('dialog',{name:'held-job'})).toBeVisible()
  // The shortcut works while the job dialog is open, and takes that job along.
  await page.keyboard.press('ControlOrMeta+l')
  await expect(page.getByRole('dialog',{name:'held-job'})).toHaveCount(0)
  await expect(box(page)).toBeFocused()
  const tag=panel(page).locator('.looking')
  await expect(tag).toContainText('held-job')
  await box(page).fill('Why does this one wait?')
  await panel(page).getByRole('button',{name:'Send message'}).click()
  await answered(page,1)
  expect(sent).toHaveLength(1)
  expect(sent[0].message).toBe('Why does this one wait?')
  expect(sent[0].map).toBe('job:held-job')
  expect(looked(native.root,sent[0].id)).toEqual({map:'job:held-job',message:'Why does this one wait?'})
  await tag.getByRole('button',{name:'Remove'}).click()
  await expect(tag).toHaveCount(0)
  await box(page).fill('Why does this one wait?')
  await panel(page).getByRole('button',{name:'Send message'}).click()
  await answered(page,2)
  expect(sent).toHaveLength(2)
  expect(sent[1].message).toBe('Why does this one wait?')
  expect(sent[1].map).toBeUndefined()
  expect(looked(native.root,sent[1].id)).toEqual({map:undefined,message:'Why does this one wait?'})
  await expect(native.invoke({token,request:{op:'lead',id:'lead-bad',message:'Why does this one wait?',
    resources:['local'],history:[],map:'held-job'}})).rejects.toThrow(/map ID|Invalid/)
  expect(readdirSync(join(native.root,'.spool','runs')).filter(id=>id.startsWith('lead-'))).toHaveLength(2)
})
