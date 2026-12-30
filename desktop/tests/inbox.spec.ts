import type { Page } from '@playwright/test'
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { expect, home, soon, visit } from './app'
import { calm, demo } from './demo'
import { answer, createFleet, engine, nativeBridge, neighbour, test } from './native'
import { ask, hopeless, hour, kinds, minute, now, older, several } from './waiting'
import type { Account, Entry, Inbox, Job, Snapshot, Workspace } from '../src/types'

type Native=ReturnType<typeof nativeBridge>
async function shots(page:Page,name:string){
  const root=process.env.SPOOL_TEST_SHOTS
  if(root)mkdirSync(root,{recursive:true});else return
  for(const theme of ['dark','light']){
    await page.evaluate(theme=>{document.documentElement.dataset.theme=theme},theme)
    await page.screenshot({path:join(root,name+'-'+theme+'.png'),animations:'disabled'})
  }
}
/** A factory at work in the middle of a day, with this in its inbox. */
function busy(said:Snapshot,entries:Entry[],more:Partial<Inbox>={}){
  const job=(id:string,status:string,writer:string,ago:number):Job=>({id,run:'q-'+id,pool_sha256:said.pool_sha256,status,writer,units:1,handoffs:0,priority:0,updated_at:now-ago,submitted_ns:0,
    calling:status==='running'?{workers:[writer],role:'writer',step:2,at:now-ago}:null}) as unknown as Job
  const asks=entries.filter(e=>e.kind==='held').map(e=>job(e.job!,'held','claude',now-e.since!))
  const out=entries.some(e=>e.kind==='signin')
  return {...said,inbox:{entries,done:[],always:kinds,...more},workers:{...said.workers,codex:{...said.workers.codex,provider:'codex',signed_out:out}},
    queue:{...said.queue,consumer_active:true,counts:{running:2,held:asks.length,queued:4},jobs:[job('speed-up-search','running','claude',4*minute),job('rename-settings','running','local',minute),...asks,
      job('shorter-names','verified','claude',20*minute),job('dark-colors','failed','agy',6*hour),job('safe-uploads','verified','local',7*hour),job('faster-start','verified','agy',9*hour)]}} as Snapshot
}
/** The app on such a factory. What is in the inbox can change later. */
async function show(page:Page,native:Native,entries:Entry[],more?:Partial<Inbox>){
  createFleet(native.root)
  await native.trust(true)
  const list:{entries:Entry[];more?:Partial<Inbox>;accounts?:Account[]}={entries,more}
  await native.load(page,async(request,said)=>request.op==='snapshot'?{...busy(said as Snapshot,list.entries,list.more),...list.accounts&&{accounts:list.accounts}}:said)
  await expect(home(page)).toBeVisible()
  return list
}

/** Lets it be so many seconds later for what the app of this factory knows. */
function later(root:string,seconds:number){
  const book=join(root,'.spool','inbox.json'),data=JSON.parse(readFileSync(book,'utf8')),app=data.tell.places.app
  app.last=Math.max(0,app.last-seconds)
  for(const known of Object.values<number[]>(app.known))known[0]-=seconds
  writeFileSync(book,JSON.stringify(data))
}
/** The one look of the app for its notification, and what is on the screen then. No page asks anything here. */
async function noticed(native:Native,app=native){
  await app.invoke({token:'',request:{op:'notify'} as never})
  const shown=join(native.root,'macos','shown')
  return existsSync(shown)?JSON.parse(readFileSync(shown,'utf8')):undefined
}

const main=(page:Page)=>page.getByRole('main')
const title=(page:Page)=>main(page).getByRole('heading',{level:1})
const button=(page:Page,name:string)=>main(page).getByRole('button',{name,exact:true})
const rows=(page:Page)=>page.getByRole('region',{name:'Also waits'}).getByRole('row')
const place=(page:Page,name:string)=>page.getByRole('navigation',{name:'Factory'}).getByRole('button',{name,exact:true})

test('one question at a time, answered by a press or in words, and the one who asked gets the answer',async({page,native})=>{
  createFleet(native.root)
  await native.trust(true)
  const name=()=>ask(native,'Which name should it get? I would take quiet.','quiet','silent'),port=()=>ask(native,'Which port is free?')
  expect(name()).toBeNull()
  older(native)
  expect(port()).toBeNull()
  await native.load(page)
  await expect(title(page)).toHaveText('Which name should it get?')
  await expect(main(page).getByText('I would take quiet.')).toBeVisible()
  await expect(rows(page)).toHaveText([/^Which port is free\?/])
  await expect(place(page,'Home')).toHaveText('Home2 for you')
  await button(page,'silent').click()
  // The next one takes its place, and the keyboard goes on from there.
  await expect(title(page)).toHaveText('Which port is free?')
  await expect(page.getByRole('region',{name:'Needs you'})).toBeFocused()
  expect(name()).toBe('silent')
  await expect(rows(page)).toHaveCount(0)
  // Where words are the answer, there is room for them at once.
  await page.getByRole('textbox',{name:'Answer'}).fill('8080 is')
  await page.keyboard.press('Enter')
  await expect(main(page).getByText('Nothing needs you.')).toBeVisible()
  await expect(title(page)).toHaveText('All at rest')
  await expect(place(page,'Home')).toHaveText('Home')
  expect(port()).toBe('8080 is')
})

test('one key answers and one goes on, but not while somebody types and not twice',async({page,native})=>{
  createFleet(native.root)
  await native.trust(true)
  const texts=['Which name?','Which color?','Which size?'],said=()=>texts.map(text=>ask(native,text,'the first','the second'))
  for(const text of texts){ask(native,text,'the first','the second');older(native)}
  await page.clock.install()
  await native.load(page)
  await expect(title(page)).toHaveText('Which name?')
  await page.clock.pauseAt(Date.now()+minute*1000)
  // A key counts once the page has drawn that somebody could read the question.
  const press=async(key:string)=>{await page.clock.runFor(500);await expect(page.locator('.inbox.fresh')).toHaveCount(0);await page.keyboard.press(key)}
  await press('n');await expect(title(page)).toHaveText('Which color?')
  await press('n');await expect(title(page)).toHaveText('Which size?')
  await press('n');await expect(title(page)).toHaveText('Which name?')
  await press('n');await expect(title(page)).toHaveText('Which color?')
  await press('y');await expect(title(page)).toHaveText('Which size?')
  // The same key once more, before anybody could read what stands there now.
  await page.keyboard.press('y')
  expect(said()).toEqual([null,'the first',null])
  const message=page.getByLabel('Message the leader')
  await message.focus()
  await press('y');await press('n')
  await expect(message).toHaveValue('yn')
  await expect(title(page)).toHaveText('Which size?')
  expect(said()).toEqual([null,'the first',null])
  await message.blur()
  await press('y');await expect(title(page)).toHaveText('Which name?')
  expect(said()).toEqual([null,'the first','the first'])
})

test('one answer settles all of a kind, and what is left to Spool can be taken back',async({page,native})=>{
  test.slow()
  createFleet(native.root)
  hopeless(native.root)
  await native.trust(true)
  const kinds=()=>native.cli('inbox').entries.map((e:Entry)=>e.kind)
  // The app works all-in, and then nobody is asked. One job after the other, because the inbox
  // begins with the one that failed first, and of two at once that could be either.
  const fail=(...ids:string[])=>{for(const id of ids)native.cli('queue','add','never.json','--id',id);native.cli('queue','work','--live','--jobs','1')}
  fail('first','second')
  ask(native,'Which port is free?')
  await page.clock.install()
  await native.load(page)
  // One question about both, and below each answer what follows from it.
  await expect(title(page)).toHaveText('No agent could finish 2 jobs. Try again?')
  const asked=page.getByRole('region',{name:'Needs you'})
  await expect(asked.locator('.ibWay')).toHaveText([/^Try them againY?An agent starts over as soon as one is free\./,/^Drop themNothing is lost, since no change was made\./])
  await expect(asked).toContainText('If you do nothing, this question goes away after a week')
  await button(page,'One by one').click()
  await expect(title(page)).toHaveText('No agent could finish “First”. Try again?')
  await expect(rows(page)).toHaveText([/^No agent could finish “Second”/,/^Which port/])
  await page.clock.runFor(500)
  await button(page,'Drop it').click()
  await expect(title(page)).toHaveText('No agent could finish “Second”. Try again?')
  await page.clock.runFor(500)
  await button(page,'Drop it').click()
  await expect(title(page)).toHaveText('Which port is free?')
  expect(kinds()).toEqual(['question'])

  // What comes later does not take the place of the one that somebody reads.
  fail('third')
  await soon(page,expect=>expect(rows(page)).toHaveText([/^No agent could finish “Third”\. Try again\?/]))
  await expect(title(page)).toHaveText('Which port is free?')
  await rows(page).getByRole('button').click()
  await expect(title(page)).toHaveText('No agent could finish “Third”. Try again?')
  await page.clock.runFor(500)
  await page.getByLabel('From now on, let failed jobs go.').click()
  await expect(title(page)).toHaveText('Which port is free?')
  expect(kinds()).toEqual(['question'])
  await button(page,'Spool does 1 thing by itself').click()
  const list=page.getByRole('dialog',{name:'What Spool does by itself'}).getByRole('checkbox',{name:/^Let failed jobs go/})
  await expect(list).toBeChecked()
  await list.click()
  await expect(list).not.toBeChecked()
  await page.keyboard.press('Escape')
  fail('fourth')
  await soon(page,expect=>expect(rows(page)).toHaveText([/^No agent could finish “Fourth”\. Try again\?/]))
})

test('two steps of the leader that say something else are two questions, and their words stay as they are',async({page,native})=>{
  const begins='Keep the names that claude gave them and…'
  const step=(id:string,end:string):Entry=>({id:'step-'+id,kind:'step',from:'leader',job:'shorter-names',ask:'Tell shorter-names: “'+begins+'”?',why:'It helps. All of it: “'+begins.slice(0,-1)+end+'”',waiting:0,since:now-minute,
    nothing:'If you do nothing, the offer ends after a day.',answers:[{id:'yes',label:'Do it',then:'Spool does it at once.',away:true},{id:'go',label:'No',then:'Nothing changes.',away:true}]})
  await show(page,native,[step('1',' write them down.'),step('2',' drop the rest.')])
  await expect(title(page)).toHaveText('Tell shorter-names: “'+begins+'”?')
  await expect(main(page)).toContainText('write them down.')
  await expect(rows(page)).toHaveCount(1)
  await expect(button(page,'“Do it” for all 2')).toHaveCount(0)
})

test('an answer that takes a while says so, and then whether it helped',async({page,native})=>{
  await page.clock.install()
  const list=await show(page,native,several.slice(0,1)),signIn=several[0]
  // What the engine does with it takes a while: the bridge does not wait for the end.
  await answer(page,'answer',{version:1,answered:[]})
  list.entries=[{...signIn,doing:{says:'Checking…',since:now}}]
  await button(page,'I signed in').click()
  await expect(page.getByRole('status').getByText('Checking…')).toBeVisible()
  await expect(button(page,'I signed in')).toHaveCount(0)
  list.entries=[{...signIn,failed:'it still does not work'}]
  await soon(page,expect=>expect(page.getByRole('alert')).toHaveText('That did not work: it still does not work'))
  await expect(button(page,'I signed in')).toBeEnabled()
  Object.assign(list,{entries:[],more:{done:[{id:signIn.id,says:'Codex works again on this computer.',at:now}]}})
  await soon(page,expect=>expect(main(page).getByText('Nothing needs you.')).toBeVisible())
  await expect(main(page).getByText('Codex works again on this computer.')).toBeVisible()

  // One that is refused at once says why, and stays.
  Object.assign(list,{entries:[signIn],more:{}})
  await soon(page,expect=>expect(button(page,'Do without it')).toBeVisible())
  await answer(page,'answer','somebody does this already',true)
  await button(page,'Do without it').click()
  await expect(page.getByRole('alert')).toHaveText('That did not work: somebody does this already')
})

test('words that are still on their way stay until they have arrived',async({page,native})=>{
  await page.clock.install()
  const question:Entry={id:'question-1',kind:'question',from:'claude',ask:'What now?',why:'An agent waits for it.',waiting:0,answers:[{id:'yourself',label:'You decide',away:true}],text:{label:'Answer'}}
  const list=await show(page,native,[question]),box=main(page).getByRole('textbox',{name:'Answer'}),words='Everything that I typed'
  await answer(page,'answer',{version:1,answered:[],pending:true})
  await box.fill(words)
  list.entries=[{...question,doing:{says:'Your answer is on its way.',since:now}}]
  await box.press('Enter')
  await expect(page.getByRole('status').getByText('Your answer is on its way.')).toBeVisible()
  await expect(button(page,'Send')).toHaveCount(0)
  list.entries=[{...question,failed:'No space left on device'}]
  await soon(page,expect=>expect(page.getByRole('alert')).toHaveText('That did not work: No space left on device'))
  await expect(box).toHaveValue(words)
  // The second try arrives.
  await box.press('Enter')
  list.entries=[]
  await soon(page,expect=>expect(main(page).getByText('Nothing needs you.')).toBeVisible())
  list.entries=[question]
  await soon(page,expect=>expect(title(page)).toHaveText('What now?'))
  await expect(box).toHaveValue('')
})

test('what only a person can do is one press away and waits until it is done',async({page,native})=>{
  await page.clock.install() // Keep soon() on the native bridge's real epoch.
  const list=await show(page,native,several),opened='Sign in in the window that opened. Spool goes on when you are done.'
  const pick=async(ask:string)=>{await rows(page).filter({hasText:ask}).getByRole('button').click();await expect(title(page)).toHaveText(ask)}
  await expect(title(page)).toHaveText('Sign in to Codex on this computer.')
  await answer(page,'answer',{version:1,answered:[]})
  list.entries=[{...several[0],doing:{says:opened,since:now}},...several.slice(1)]
  await button(page,'Sign in').click()
  await expect(page.getByRole('status').getByText(opened)).toBeVisible()
  // The agent itself has the same press, and says the same.
  await page.keyboard.press('ControlOrMeta+k')
  await page.getByRole('dialog').getByRole('textbox').or(page.getByRole('combobox')).first().fill('codex')
  await page.keyboard.press('Enter')
  const codex=page.getByRole('dialog',{name:'Codex'})
  await expect(codex.getByRole('status')).toHaveText(opened)
  await shots(page,'sign-in-opened')
  list.entries=[{...several[0],failed:'the sign-in was not finished'},...several.slice(1)]
  await soon(page,expect=>expect(codex.getByRole('alert')).toHaveText('That did not work: the sign-in was not finished'))
  await shots(page,'sign-in')
  await answer(page,'answer','somebody does this already',true)
  await codex.getByRole('button',{name:'Sign in'}).click()
  await expect(codex.getByRole('alert')).toHaveText('That did not work: somebody does this already')
  await page.keyboard.press('Escape')
  list.entries=[...several,{id:'credit-1',kind:'credit',ask:'Is Anthropic’s credit there again?',why:'The last one is over, so its agents rest. The billing page says it.',account:'codex',provider:'anthropic',waiting:0,
    answers:[{id:'came',label:'Yes, $4.00',away:true},{id:'open',label:'Enter what is left',open:'credit',away:false},{id:'go',label:'Not yet',away:true}]}]
  await pick('Is Anthropic’s credit there again?')
  await shots(page,'credit-again')
  await button(page,'Enter what is left').click()
  await expect(page.getByRole('dialog',{name:'Credit of Codex subscription'})).toBeVisible()
  await page.keyboard.press('Escape')
  list.entries=[...several,{id:'page-1',kind:'page',ask:'Read what Claude Duet has left.',why:'Google Chrome is closed. Spool reads this on Claude’s usage page there.',account:'claude-duet',provider:'claude',waiting:0,
    answers:[{id:'read',label:'Read it now',doing:'Reading Claude’s usage page…',done:'Duet’s credit is read.',away:false},{id:'open',label:'See what it needs',open:'offers',away:false},{id:'go',label:'Do without it',away:true}]}]
  await pick('Read what Claude Duet has left.')
  await expect(page.getByLabel('From now on, read Duet’s credit on Claude’s usage page, once an hour, behind your other windows.')).not.toBeChecked()
  await shots(page,'page')
  await button(page,'See what it needs').click()
  await expect(title(page)).toHaveText('Usage')
  await place(page,'Home').click()
  list.entries=[...several,{id:'slow-main-github',kind:'slow',ask:'Look at what keeps your changes waiting.',why:'Checks on GitHub took most of the time.',waiting:0,
    answers:[{id:'open',label:'See the numbers',open:'analytics',away:false},{id:'go',label:'Leave it',away:true}]}]
  await pick('Look at what keeps your changes waiting.')
  await button(page,'See the numbers').click()
  await expect(title(page)).toHaveText('Analytics')
  await place(page,'Home').click()
  await pick('No agent could finish “Dark colors”. Try again?')
  await expect(button(page,'See what happened')).toBeVisible()
  await pick('Approve the maintenance again?')
  await button(page,'Look at it').click()
  await expect(title(page)).toHaveText('This is a build of your own')
  await place(page,'Home').click()
  await expect(title(page)).toHaveText('Sign in to Codex on this computer.')
})

test('a credit that ends unused leads to the key it lacks',async({page,native})=>{
  const list=await show(page,native,[]),lacks:Account={id:'glm',name:'GLM Lite',kind:'Subscription',mark:'zai',state:'needs_key',needs_key:'ZAI_CODING_PLAN_KEY',fix:'key',groups:[],workers:[],limits:[]}
  list.accounts=[lacks]
  list.entries=[{id:'ends-glm-credit-1',kind:'ends',ask:'Use the credit of GLM Lite before it ends?',why:'80% of it is left, and no agent can use it before it is connected.',account:'glm',provider:'zai',waiting:0,due:now+50*hour,
    answers:[{id:'open',label:'Connect it',open:'key',away:false},{id:'go',label:'Let it end',away:true}]}]
  await page.getByRole('button',{name:'Refresh usage and probes'}).click()
  await expect(title(page)).toHaveText('Use the credit of GLM Lite before it ends?')
  await shots(page,'ends')
  await button(page,'Connect it').click()
  await expect(page.getByRole('dialog',{name:'Connect GLM Lite'}).getByLabel('Paste it here')).toBeFocused()
})

test('a refused vault key opens the key dialog and only leaves the inbox after a save',async({page,native})=>{
  createFleet(native.root)
  const key='OPENAI_API_KEY'
  const poolPath=join(native.root,'pool.json')
  const pool=JSON.parse(readFileSync(poolPath,'utf8'))
  pool.resources.codex.command=['python3','worker.py','openai']
  pool.resources.codex.env=[key]
  writeFileSync(poolPath,JSON.stringify(pool))
  native.input('first-fixture','vault','set','--for','example.invalid',key)
  native.cli('pool','--off','codex')
  native.cli('pool','--on','codex')
  const ledgerFile=join(native.root,'.spool','capacity.json')
  const ledger=JSON.parse(readFileSync(ledgerFile,'utf8'))
  const at=Math.floor(Date.now()/1000)
  ledger.signed_out={local:{openai:{since:at-300,again:at+3600,told:false}}}
  writeFileSync(ledgerFile,JSON.stringify(ledger))
  await native.trust()
  await native.load(page)
  await expect(title(page)).toHaveText('Replace the key of OpenAI on this computer.')
  await button(page,'Enter the new key').click()
  const dialog=page.getByRole('dialog',{name:/^Replace the key of /})
  const field=dialog.getByLabel('Paste it here')
  await expect(field).toBeFocused()
  await field.fill('bad fixture')
  await dialog.getByRole('button',{name:'Save',exact:true}).click()
  await expect(dialog.getByRole('alert')).toContainText('one line without spaces')
  await expect(field).toHaveValue('')
  await field.fill('second-fixture')
  await dialog.getByRole('button',{name:'Save',exact:true}).click()
  await expect(dialog).not.toBeVisible()
  await expect(button(page,'Enter the new key')).toHaveCount(0)
  expect(native.cli('vault','list').keys[0].hosts).toEqual(['example.invalid'])
})

test('beside every other page it is one question, and whoever types goes on typing',async({page,native})=>{
  createFleet(native.root)
  await native.trust(true)
  for(const text of ['Which name?','Which color?']){ask(native,text,'the first','the second');older(native)}
  const settle=(text:string)=>native.cli('inbox','answer',native.cli('inbox').entries.find((e:Entry)=>e.ask===text).id,'2')
  await page.clock.install()
  await native.load(page)
  const beside=page.getByRole('complementary',{name:'Leader'}),asks=beside.getByRole('heading',{level:3})
  await expect(title(page)).toHaveText('Which name?')
  // On Home it would be there twice.
  await expect(asks).toBeHidden()
  await place(page,'Work').click()
  await expect(asks).toHaveText('Which name?')
  const message=page.getByLabel('Message the leader')
  await message.fill('How far is')
  settle('Which name?')
  await soon(page,expect=>expect(asks).toHaveText('Which color?'))
  await expect(message).toBeFocused()
  await expect(message).toHaveValue('How far is')
  await page.clock.runFor(500)
  await beside.getByRole('button',{name:'the second'}).click()
  await expect(page.getByRole('region',{name:'Needs you'})).toHaveCount(0)
  expect(ask(native,'Which color?','the first','the second')).toBe('the second')

  for(const text of ['Which size?','Which shape?']){ask(native,text);older(native)}
  await soon(page,expect=>expect(asks).toHaveText('Which size?'))
  await beside.getByRole('button',{name:'1 more'}).click()
  await expect(title(page)).toHaveText('Which size?')
  await expect(rows(page)).toHaveText([/^Which shape\?/])
})

test('the question is the largest thing on the page, and only its answers look like buttons',async({page,native})=>{
  test.slow()
  const list=await show(page,native,several)
  const only=async(name:string,entries:Entry[],more?:Partial<Inbox>)=>{
    Object.assign(list,{entries,more})
    await page.reload()
    await expect(home(page)).toBeVisible()
    await look(name)
  }
  async function look(name:string){
    const {sizes,loud,wide}=await main(page).evaluate(view=>{
      const texts=document.createTreeWalker(view,NodeFilter.SHOW_TEXT),sizes:Record<string,number>={}
      for(let text=texts.nextNode();text;text=texts.nextNode()){
        const at=text.parentElement!,big=parseFloat(getComputedStyle(at).fontSize)
        if(text.nodeValue!.trim()&&at.offsetParent)sizes[at.closest('h1')?'question':'others']=Math.max(big,sizes[at.closest('h1')?'question':'others']??0)
      }
      const drawn=(e:Element)=>{const s=getComputedStyle(e);return [s.backgroundColor,s.borderTopColor].some(c=>!/^(transparent|rgba\(.*, 0\))$/.test(c))}
      return {sizes,loud:[...view.querySelectorAll('.btn')].filter(b=>drawn(b)&&!b.closest('.ibAnswers')).map(b=>b.textContent),wide:view.scrollWidth-view.clientWidth}
    })
    if(list.entries.length){
      expect(sizes.question,name).toBeGreaterThan(sizes.others)
      expect(loud,name).toEqual([])
    }
    expect(wide,name).toBeLessThanOrEqual(0)
    await shots(page,name)
  }
  await look('full')
  await place(page,'Work').click()
  await expect(page.getByRole('complementary',{name:'Leader'}).getByRole('heading',{name:'Sign in to Codex on this computer.'})).toBeVisible()
  await shots(page,'beside')
  await place(page,'Home').click()
  for(const [width,height] of [[1920,1000],[1180,800],[900,800],[620,900]]){
    await page.setViewportSize({width,height})
    // Where there is no room for it, the leader lies over the page.
    if(width<1140&&await page.getByRole('button',{name:'Hide leader'}).isVisible())await page.keyboard.press('Escape')
    await look('full-'+width)
  }
  await page.setViewportSize({width:1440,height:930})
  await only('one',several.slice(0,1))
  await only('same',several.slice(1))
  await only('asked',several.slice(4))
  await only('empty',[],{always:kinds.map((k,i)=>({...k,on:i<2}))})
})

test('a person who looks elsewhere is told once, for all of it, and only after they turned it on',async({page,native})=>{
  createFleet(native.root)
  const {token}=await native.trust(true),mac=join(native.root,'macos')
  const says=(state:string)=>writeFileSync(join(mac,'state'),state)
  mkdirSync(mac);says('unsigned')
  // The app looks every few seconds. What it shows then is in this file.
  const shown=async(app=native,pass=token)=>{
    await app.invoke({token:pass,request:{op:'snapshot',refresh:false}})
    return noticed(native,app)
  }
  // The answer to the first hours stays on its way while the person already types others.
  let first=()=>{}
  const typed=new Promise<void>(done=>first=done)
  await native.load(page,async(request,said)=>{if(request.op==='tell'&&request.quiet==='22:00-07:00')await typed;return said})
  await expect(home(page)).toBeVisible()
  await page.keyboard.press('ControlOrMeta+,')
  const box=(name:RegExp)=>page.getByRole('checkbox',{name})
  const tell=box(/^Tell me when something waits/)
  // macOS would ask again after every update of such an app.
  await expect(tell).toBeDisabled()
  await tell.scrollIntoViewIfNeeded()
  await shots(page,'tell-unsigned')
  await page.keyboard.press('Escape')
  says('ask')
  await page.keyboard.press('ControlOrMeta+,')
  await expect(tell).not.toBeChecked()
  ask(native,'Is the launch on Monday?')
  expect(await shown()).toBeUndefined()
  await tell.click()
  await expect(tell).toBeChecked()
  await expect.poll(()=>readFileSync(join(mac,'state'),'utf8')).toBe('allowed')
  await box(/^Quiet hours/).click()
  const to=page.getByLabel('to',{exact:true})
  await to.fill('08:30')
  first()
  await expect.poll(()=>native.cli('inbox','tell')).toMatchObject({about:'everything',quiet:'22:00-08:30',app:true})
  // By now the first answer is there, too.
  await page.waitForTimeout(100)
  expect(await to.inputValue()).toBe('08:30')
  await shots(page,'tell')
  await box(/^Quiet hours/).click()
  await expect.poll(()=>native.cli('inbox','tell').quiet).toBeNull()

  // Two at once are one notification, without a word of what is asked.
  ask(native,'Is the launch on Tuesday?')
  native.cli('ask','Which port is free?','--from','claude')
  expect(await shown()).toBeUndefined()
  later(native.root,700)
  const notice=await shown()
  expect(notice).toMatchObject({title:'3 things need you',body:'3 questions.',answer:{id:'yourself',label:'You decide, all 3'}})
  expect(JSON.stringify(notice)).not.toMatch(/launch|port/)
  // Spool restarts by itself, and nobody may have read it by then.
  const again=nativeBridge(native.root)
  try {
    const next=(await again.trust(true)).token
    expect(await shown(again,next)).toEqual(notice)
    // Its button gives that answer to all of them. Then it goes from the screen.
    await again.invoke({token:next,request:{op:'answer',ids:notice.ids,answer:notice.answer.id} as never})
    expect(native.cli('inbox').entries).toEqual([])
    expect(await shown(again,next)).toBeNull()
  } finally {await again.close()}

  // What macOS refuses is not told, and it is not lost either.
  says('denied')
  await expect(async()=>{
    await page.keyboard.press('Escape');await page.keyboard.press('ControlOrMeta+,')
    await expect(page.getByText('macOS does not let Spool show it.')).toBeVisible({timeout:1000})
  }).toPass()
  ask(native,'Or on Friday?')
  await shown();later(native.root,700)
  expect(await shown()).toBeNull()
  says('allowed')
  await shown();later(native.root,700)
  expect(await shown()).toMatchObject({title:'An agent asks something'})
})

test('a notification comes while the window is hidden, also without the item in the menu bar',async({native})=>{
  createFleet(native.root)
  mkdirSync(join(native.root,'macos'));writeFileSync(join(native.root,'macos','state'),'allowed')
  const {token}=await native.trust(true)
  await native.invoke({token,request:{op:'snapshot',refresh:false}})
  await native.invoke({token,request:{op:'tell',about:'everything',app:true}})
  await native.invoke({token:'',request:{op:'menuBar',on:false}})
  ask(native,'Is the launch on Monday?')
  // The window has just asked, so the first look comes after some seconds.
  const known=()=>Object.keys(JSON.parse(readFileSync(join(native.root,'.spool','inbox.json'),'utf8')).tell.places.app?.known??{}).length
  await expect.poll(async()=>{await noticed(native);return known()},{timeout:20_000}).toBe(1)
  later(native.root,700)
  await expect.poll(()=>noticed(native),{timeout:20_000}).toMatchObject({title:'An agent asks something'})
})

test('the button of a notification never answers for another factory',async({native})=>{
  test.skip(process.platform==='win32','The engine that takes its time is a shell script.')
  createFleet(native.root)
  neighbour(native,'build')
  mkdirSync(join(native.root,'macos'));writeFileSync(join(native.root,'macos','state'),'allowed')
  const pools=[native.root,join(native.root,'..','build')].map(root=>join(root,'pool.json'))
  // While the file `hold` is there, the words of a notification take until it is gone.
  const own=join(native.root,'..','spool'),hold=join(native.root,'hold'),held=join(native.root,'held')
  writeFileSync(own,`#!/bin/sh
case "$*" in *"inbox tell --next"*) if [ -e "${hold}" ]; then touch "${held}"; while [ -e "${hold}" ]; do sleep 0.02; done; fi;; esac
exec "${engine}" "$@"
`,{mode:0o700})
  const app=nativeBridge(native.root,{SPOOL_TEST_ENGINE:own})
  try {
    let {token}=await app.trust(true)
    const factories=await app.invoke<{id:string;name:string}[]>({token:'',request:{op:'factories'}})
    const go=async(name:string)=>{
      const {id}=factories.find(row=>row.name===name)!
      const ws=await app.invoke<Workspace>({token:'',request:{op:'openFactory',id}})
      token=(await app.invoke<Workspace>({token:ws.token,request:{op:'settings',access:{trusted:true,allIn:true,autoRefresh:false}}})).token
    }
    const look=()=>app.invoke({token,request:{op:'snapshot',refresh:false}})
    /** The engine knows of it, and its minute for more to come is over. */
    const due=async()=>{await look();await noticed(native,app);later(native.root,700);await look()}
    await app.invoke({token,request:{op:'tell',about:'everything',app:true}})
    // The same question has the same ID in both.
    for(const pool of pools)native.cli('--pool',pool,'ask','May I go on?')
    await due()
    expect(await noticed(native,app)).toMatchObject({title:'An agent asks something',answer:{id:'yourself'}})
    await go('build')
    expect(await noticed(native,app)).toBeNull()
    await look()
    expect(await noticed(native,app)).toBeNull()

    // Nor one whose words came only after the other factory was open.
    await go('Atlas')
    native.cli('--pool',pools[0],'ask','May I start over?')
    await due()
    writeFileSync(hold,'')
    const late=noticed(native,app)
    await expect.poll(()=>existsSync(held)).toBe(true)
    await go('build')
    rmSync(hold)
    expect(await late).toBeNull()
  } finally {rmSync(hold,{force:true});await app.close()}
})

test('when nothing waits, Home says so, shows what came out, and Undo asks the question again',async({page})=>{
  await demo(page,calm)
  await expect(home(page)).toBeVisible()
  await expect(main(page).getByText('Nothing needs you.')).toBeVisible()
  await expect(page.locator('.summary')).toBeVisible()
  const decided=page.getByLabel('What the leader decided')
  await expect(decided).toContainText('Answered quiet-option')
  await expect(decided).toContainText('quiet')
  await expect(decided.getByRole('button',{name:'Undo'})).toBeVisible()
  expect(await page.locator('.ibCalm,.summary,.ibDecided').evaluateAll(all=>all.map(e=>e.className.split(' ')[0]))).toEqual(['ibCalm','summary','ibDecided'])
  await page.evaluate(()=>{
    const shell=(window as unknown as {__TAURI_INTERNALS__:{invoke:(command:string,frame:{request:{op:string}})=>unknown}}).__TAURI_INTERNALS__,real=shell.invoke
    const seen:{op:string;id?:string;n?:number;undo?:boolean}[]=[]
    ;(window as unknown as {leadUndo:typeof seen}).leadUndo=seen
    shell.invoke=(command,frame)=>{
      if(frame.request.op==='leadStep'){seen.push(frame.request as typeof seen[number]);return Promise.resolve({version:1})}
      if(frame.request.op==='snapshot')return Promise.resolve(real(command,frame)).then(said=>{
        const s=said as Snapshot
        return seen.length?{...s,inbox:{...s.inbox!,decided:[]}}:s
      })
      return real(command,frame)
    }
  })
  await decided.getByRole('button',{name:'Undo'}).click()
  await expect(decided).toHaveCount(0)
  expect(await page.evaluate(()=>(window as unknown as {leadUndo:unknown}).leadUndo)).toEqual([{op:'leadStep',id:'asks-quiet',n:1,undo:true}])
})

test('an account inbox entry shows its own brand mark instead of its provider mark',async({page})=>{
  const entry:Entry={id:'page-duet-0',kind:'page',account:'claude-duet',provider:'claude',ask:'Read what Claude Duet has left.',why:'Spool needs Accessibility to read Claude’s usage page.',waiting:0,
    answers:[{id:'go',label:'Do without it',away:true}]}
  await demo(page,{...calm,snapshot:{...calm.snapshot,inbox:{...calm.snapshot.inbox,entries:[entry]}}})
  await expect(home(page)).toBeVisible()
  await expect(main(page).locator('.ibFacts [data-brand]')).toHaveAttribute('data-brand','claude-duet')
  await expect(main(page).locator('.ibFacts')).toContainText('Claude Duet')
})

for(const hadReading of [false,true])test('Duet inbox identifies '+(hadReading?'a retained old reading':'no recorded reading'),async({page})=>{
  const entry:Entry={id:'page-duet-0',kind:'page',account:'claude-duet',provider:'claude',ask:'Read what Claude Duet has left.',
    why:'Spool needs Accessibility to read Claude’s usage page.',failed:'Open the Claude Usage dialog in Chrome and check Accessibility access',waiting:0,
    answers:[{id:'read',label:'Read it now',away:false},{id:'go',label:'Do without it',away:true}]}
  const at=calm.snapshot.as_of-25*hour
  const windows={...calm.snapshot.windows,'duet-week':{...calm.snapshot.windows['claude-week'],observed_at:hadReading?at:null}}
  await demo(page,{...calm,snapshot:{...calm.snapshot,windows,inbox:{...calm.snapshot.inbox,entries:[entry]}}})
  await expect(home(page)).toBeVisible()
  await expect(title(page)).not.toHaveText(entry.ask)
  await expect(main(page).getByRole('region',{name:'Needs you'}).getByRole('heading',{name:entry.ask})).toBeVisible()
  await expect(button(page,'Read it now')).toBeVisible()
  await expect(button(page,'Do without it')).toBeVisible()
  await expect(main(page).getByText('Nothing needs you.')).toHaveCount(0)
  await expect(main(page).getByRole('alert')).toHaveText('That did not work: Could not confirm a Claude Duet usage reading. Check access and the Claude Usage page in Chrome.')
  const evidence=main(page).getByText(hadReading?/Last recorded Duet weekly reading: .+ ago\. This is not a new reading\./:'No recorded Duet weekly reading is available in this ledger.')
  await expect(evidence).toBeVisible()
  if(hadReading)await expect(evidence).toHaveAttribute('title',/\S/)
  await expect(main(page).getByText('Duet’s credit is read.')).toHaveCount(0)
})

test('a Duet page request alongside another question keeps the full inbox hero',async({page})=>{
  const entry:Entry={id:'page-duet-0',kind:'page',account:'claude-duet',provider:'claude',ask:'Read what Claude Duet has left.',why:'Read the page.',waiting:0,answers:[{id:'go',label:'Do without it',away:true}]}
  const urgent:Entry={id:'question-1',kind:'question',ask:'Which path should it take?',why:'A job is waiting.',waiting:1,answers:[{id:'go',label:'Decide',away:false}]}
  await demo(page,{...calm,snapshot:{...calm.snapshot,inbox:{...calm.snapshot.inbox,entries:[urgent,entry]}}})
  await expect(title(page)).toHaveText(urgent.ask)
  await expect(rows(page)).toContainText(entry.ask)
})

for(const hasRequest of [false,true])test('a failed snapshot does not claim current Inbox status: '+(hasRequest?'retained teammate request':'empty cached inbox'),async({page})=>{
  await page.setViewportSize({width:1440,height:900})
  const entry:Entry={id:'mate-chatgpt-dot-synthetic',kind:'question',from:'chatgpt-dot',
    ask:'Which synthetic label should I use?',why:'Synthetic persistent-agent request.',waiting:0,
    answers:[{id:'one',label:'Use the clear label',away:false}]}
  await demo(page,{...calm,snapshot:{...calm.snapshot,inbox:{...calm.snapshot.inbox,entries:hasRequest?[entry]:[]}}})
  await expect(home(page)).toBeVisible()
  const leader=page.locator('.leader')
  await expect(leader).toBeVisible()
  const fresh=hasRequest?'Which synthetic label should I use?':'Nothing needs you.'
  await expect(main(page).getByText(fresh,{exact:true})).toBeVisible()
  const change=(fail:boolean)=>page.evaluate(fail=>{
    const windowState=window as unknown as {inboxReadFails:boolean;__TAURI_INTERNALS__:{invoke:(command:string,frame:{request:{op:string}})=>unknown}}
    const shell=windowState.__TAURI_INTERNALS__,real=shell.invoke
    if(windowState.inboxReadFails===undefined)shell.invoke=(command,frame)=>{
      if(windowState.inboxReadFails&&frame.request.op==='snapshot')return Promise.reject(Error('Synthetic snapshot failure'))
      return real(command,frame)
    }
    windowState.inboxReadFails=fail
  },fail)
  await change(true)
  const unclear=hasRequest?'Last Inbox reading. Current requests are unknown.':'Could not refresh the Inbox. Current requests are unknown.'
  await expect(main(page).getByText(unclear,{exact:true})).toBeVisible({timeout:15000})
  await expect(leader.getByText(unclear,{exact:true})).toBeVisible({timeout:15000})
  if(hasRequest){
    // Wide Home hides the duplicate leader question but not its read warning.
    await expect(leader.locator('.inbox.first')).toBeHidden()
    await expect(leader.locator(':scope > .ibReadWarning')).toHaveText(unclear)
    await expect(main(page).getByText(fresh,{exact:true})).toBeVisible()
    await expect(main(page).getByRole('button',{name:'Use the clear label',exact:true})).toBeVisible()
  }else await expect(main(page).getByText(fresh,{exact:true})).toHaveCount(0)
  await change(false)
  await expect(main(page).getByText(unclear,{exact:true})).toHaveCount(0,{timeout:15000})
  await expect(leader.getByText(unclear,{exact:true})).toHaveCount(0,{timeout:15000})
  await expect(main(page).getByText(fresh,{exact:true})).toBeVisible()
})

test('what somebody writes about one question stays when another of its kind comes, and after a look at another page',async({page,native})=>{
  await page.clock.install()
  const like=several.find(e=>e.kind==='failed')!,failed=(job:string,name:string):Entry=>({...like,id:'failed-'+job,job,ask:'No agent could finish “'+name+'”. Try again?',
    all:{ask:'No agent could finish 2 jobs. Try again?',why:like.why,answers:like.answers.map(a=>({label:a.label,then:a.then??''}))}})
  const colors=failed('dark-colors','Dark colors'),names=failed('short-names','Short names'),words='Use the palette of the brand book, and keep'
  const list=await show(page,native,[colors]),box=main(page).getByRole('textbox',{name:'Say what should change'})
  await button(page,'Say what should change').click()
  await box.fill(words)
  list.entries=[colors,names]
  await soon(page,expect=>expect(place(page,'Home')).toHaveText('Home2 for you'))
  await expect(title(page)).toHaveText('No agent could finish “Dark colors”. Try again?')
  await expect(box).toHaveValue(words)
  await expect(box).toBeFocused()
  await place(page,'Work').click()
  // Beside another page it is the same question, with the same words.
  await expect(page.getByRole('complementary',{name:'Leader'}).getByRole('textbox',{name:'Say what should change'})).toHaveValue(words)
  await place(page,'Home').click()
  await expect(box).toHaveValue(words)
  // What was sent is not there again when the job fails once more.
  await answer(page,'answer',{version:1,answered:[]})
  await box.press('Enter')
  list.entries=[]
  await soon(page,expect=>expect(main(page).getByText('Nothing needs you.')).toBeVisible())
  list.entries=[colors]
  await soon(page,expect=>expect(button(page,'Say what should change')).toBeVisible())
  await expect(box).toHaveCount(0)
})

test('a page with a fault leaves the rest of the window as it is',async({page})=>{
  await demo(page,{...calm,analytics:{version:1,pool_sha256:calm.snapshot.pool_sha256}})
  await expect(home(page)).toBeVisible()
  await visit(page,'Analytics')
  await expect(main(page).getByRole('alert')).toContainText('This part of Spool stopped, because Spool has a fault.')
  await expect(page.getByLabel('Message the leader')).toBeVisible()
  await place(page,'Live').click()
  await expect(main(page).getByRole('heading',{level:1})).toBeVisible()
  await expect(main(page).getByRole('alert')).toHaveCount(0)
})

test('an Undo beside an answer says when it fails, and goes out once',async({page,native})=>{
  await show(page,native,[],{done:[{id:'held-parser-errors',says:'You canceled “Parser errors”.',at:now,undo:true}]})
  await answer(page,'answer','Another Spool answers right now. Try again in a moment.',true)
  await button(page,'Undo').click()
  await expect(page.getByRole('alert')).toContainText('Another Spool answers right now.')
  await page.evaluate(()=>{
    const w=window as unknown as {undone:number;answered:()=>void;__TAURI_INTERNALS__:{invoke:(command:string,frame:{request:{op:string}})=>unknown}},real=w.__TAURI_INTERNALS__.invoke
    w.undone=0
    w.__TAURI_INTERNALS__.invoke=(command,frame)=>frame.request.op==='answer'?(w.undone++,new Promise<void>(done=>{w.answered=done})):real(command,frame)
  })
  await button(page,'Undo').click()
  await expect(button(page,'Undo')).toBeDisabled()
  await page.evaluate(()=>(window as unknown as {answered:()=>void}).answered())
  await expect(button(page,'Undo')).toBeEnabled()
  expect(await page.evaluate(()=>(window as unknown as {undone:number}).undone)).toBe(1)
})
