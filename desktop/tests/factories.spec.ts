import type { Page } from '@playwright/test'
import { execFileSync } from 'node:child_process'
import { mkdirSync, readFileSync, renameSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { expect, home, soon, visit } from './app'
import { demo } from './demo'
import { createFleet, neighbour, test } from './native'
import type { Barred, Changed, FactoryRow, Workspace } from '../src/types'

const button=(page:Page,name:string)=>page.getByRole('button',{name,exact:true})
const rail=(page:Page)=>page.getByRole('navigation',{name:'Factory'}).getByRole('button',{name:'Switch factory'})
const look='Do you trust the pool file of this factory?'
/** Above every page but Home, which asks about it instead. */
const changes=(page:Page)=>page.locator('.notice.warn p')
const asks=(page:Page)=>page.getByRole('region',{name:'Needs you'})
async function shot(page:Page,name:string){
  const dir=process.env.SPOOL_TEST_SHOTS
  if(!dir)return
  mkdirSync(dir,{recursive:true})
  for(const theme of ['light','dark']){
    await page.evaluate(theme=>{document.documentElement.dataset.theme=theme},theme)
    await page.screenshot({path:join(dir,name+'-'+theme+'.png'),animations:'disabled'})
  }
  await page.evaluate(()=>{document.documentElement.dataset.theme='light'})
}

test('every page says that another factory works, until it is dismissed or opened',async({page,native})=>{
  test.slow()
  createFleet(native.root)
  await native.trust()
  const done=await neighbour(native,'build').work()
  await page.clock.install()
  await native.load(page)
  const says='The factory in build is working: 1 job running.',line=page.getByText(says)
  await expect(line).toBeVisible()
  await shot(page,'works')
  for(const name of ['Work','Resources']){
    await button(page,name).click()
    await expect(line).toBeVisible()
  }
  const menu=async()=>(await native.invoke<{rows:{id:string;text:string}[]}>({token:'',request:{op:'glance'} as never})).rows[1]
  expect((await menu()).text).toBe(says+' Open it')

  // Dismissed once, it stays away, also in the menu bar and after a restart.
  await button(page,'Dismiss').click()
  await expect(line).toHaveCount(0)
  expect((await menu()).text).toBe('')
  await page.reload()
  await expect(page.getByText('No results yet')).toBeVisible()
  await expect(rail(page)).toContainText('Atlas')
  await expect(line).toHaveCount(0)

  // Another one is news.
  const night=await neighbour(native,'night').work(2)
  await soon(page,expect=>expect(page.getByText('The factory in night is working: ')).toBeVisible())
  await button(page,'Open it').click()
  await expect(rail(page)).toContainText('night')
  await expect(page.getByText(/is working: /)).toHaveCount(0)
  await expect(asks(page)).toContainText(look)

  // Its row in the menu bar opens it as well.
  await rail(page).click()
  await page.getByRole('dialog').getByRole('button',{name:/^Atlas/}).click()
  await expect(rail(page)).toContainText('Atlas')
  await expect.poll(async()=>(await menu()).text).toMatch(/^The factory in night is working: .* Open it$/)
  await page.evaluate(id=>window.dispatchEvent(new CustomEvent('spool-open',{detail:JSON.parse(id)})),(await menu()).id)
  await expect(rail(page)).toContainText('night')
  await done();await night()
})

test('one press opens each factory with the access that it was given',async({page,native})=>{
  test.slow()
  createFleet(native.root)
  await native.trust(true)
  const done=await neighbour(native,'build').work()
  neighbour(native,'night')
  await native.load(page)
  await rail(page).click()
  const dialog=page.getByRole('dialog',{name:'Switch factory'})
  const row=(name:string)=>dialog.getByRole('button',{name:new RegExp('^'+name)})
  await expect(row('build')).toContainText('Working, 1 job running')
  await expect(row('night')).toContainText('Resting, no job finished yet')
  await expect(row('Atlas')).toHaveAttribute('aria-current','true')
  // The one at work comes first.
  await expect(dialog.locator('.factoryRow strong')).toHaveText(['build',/^(Atlas|night)$/,/^(Atlas|night)$/])

  // Saved as it was, the name of a folder stays the name of a folder.
  await button(page,'Rename build').click()
  await button(page,'Save').click()
  expect(native.cli('factories').factories[0].says).toBe('The factory in build is working: 1 job running.')
  await button(page,'Rename build').click()
  await dialog.getByRole('textbox',{name:'Name'}).fill('Evening shift')
  await page.keyboard.press('Enter')
  await expect(row('Evening shift')).toBeVisible()
  await shot(page,'switch')
  await row('Evening shift').click()
  await expect(dialog).toHaveCount(0)
  await expect(rail(page)).toContainText('Evening shift')
  await expect(asks(page)).toContainText(look)
  await shot(page,'not-allowed')
  await button(page,'Review access').click()
  await page.getByText('Trust this pool').click()
  await button(page,'Save access').click()
  await expect(asks(page)).toHaveCount(0)

  // Back and forth, nobody is asked again.
  for(const [name,mode] of [['Atlas','All-in'],['Evening shift','Local only']]){
    await rail(page).click()
    await row(name).click()
    await expect(rail(page)).toContainText(name)
    await expect(button(page,'Spending mode: '+mode)).toBeVisible()
    await expect(asks(page)).toHaveCount(0)
  }
  // The name is the person's own. The pool file knows nothing of it.
  expect(readFileSync(join(native.root,'..','build','pool.json'),'utf8')).not.toContain('Evening')
  await visit(page,'Switch factory')
  await button(page,'Rename Evening shift').click()
  await dialog.getByRole('textbox',{name:'Name'}).fill('')
  await button(page,'Save').click()
  await expect(row('build')).toBeVisible()
  await expect(rail(page)).toContainText('build')
  await dialog.getByRole('button',{name:/^Create a factory/}).click()
  await expect(page.getByRole('dialog',{name:'Create a factory'})).toBeVisible()
  await done()
})

test('a changed pool file stays open to look at and needs one answer',async({page,native})=>{
  test.slow()
  createFleet(native.root)
  native.cli('queue','add','mission.json','--id','tidy-the-parser')
  native.cli('queue','work')
  await native.trust(true)
  await page.clock.install()
  await native.load(page)
  await button(page,'Work').click()
  const file=join(native.root,'pool.json'),text=readFileSync(file,'utf8'),pool=JSON.parse(text)
  const {fable,...resources}=pool.resources
  resources.grok={...fable,windows:[]}
  resources.codex={...resources.codex,command:[...resources.codex.command,'--fast']}
  writeFileSync(file,JSON.stringify({...pool,resources,groups:{...pool.groups,openai:{...pool.groups.openai,slots:4}},
    actions:Object.fromEntries(Object.entries(pool.actions).filter(([id])=>id!=='fable'))}))
  const line=changes(page)
  await soon(page,expect=>expect(line).toBeVisible())
  await expect(line).toHaveText('The pool file changed since you allowed it, so for now you can only look, pause and stop. '+
    'New agents: Grok. No longer there: Claude Fable. Runs differently: Codex. Higher limits: OpenAI. Also different: routes.')
  await expect(page.getByRole('heading',{name:'Queue',exact:true})).toBeAttached()
  await shot(page,'changed')
  // To hold back new jobs needs no yes.
  await button(page,'Pause new work').click()
  await expect.poll(()=>native.cli('status').queue.paused).toBe(true)
  native.cli('queue','resume')
  await soon(page,expect=>expect(button(page,'Pause new work')).toBeVisible())
  // It starts nothing yet, and says the reason only once.
  await button(page,'Home').click()
  await expect(home(page)).toBeAttached()
  await expect(page.getByRole('row',{name:/^tidy-the-parser.*Verified/})).toBeVisible()
  await expect(asks(page).getByRole('heading')).toHaveText('Allow the new version of your pool file?')
  await expect(asks(page)).toContainText('so for now you can only look, pause and stop. New agents: Grok. No longer there: Claude Fable.')
  await expect(line).toHaveCount(0)
  await expect(page.getByText(look)).toHaveCount(0)
  await button(page,'Run queue').click()
  await expect(page.getByRole('dialog',{name:'Factory settings'})).toBeVisible()
  await page.keyboard.press('Escape')
  await button(page,'Allow this version').click()
  await expect(asks(page)).toHaveCount(0)
  await expect(button(page,'Spending mode: All-in')).toBeVisible()

  // A file that is being written says what is wrong, and then goes on by itself.
  writeFileSync(file,text.slice(0,-1))
  await soon(page,expect=>expect(page.getByRole('button',{name:/Choose pool$/})).toBeVisible())
  await rail(page).click()
  await expect(page.getByRole('dialog').getByRole('button',{name:/^Atlas/})).toContainText('Its pool file cannot be read')
  writeFileSync(file,text)
  await soon(page,expect=>expect(asks(page)).toContainText('New agents: Claude Fable. No longer there: Grok.'))
})

test('safe pool edits keep access when opted in, but new commands and spending still need an answer',async({page,native})=>{
  createFleet(native.root)
  const file=join(native.root,'pool.json'),pool=JSON.parse(readFileSync(file,'utf8')),save=()=>writeFileSync(file,JSON.stringify(pool))
  pool.groups.paid={billing:'credit',limit:10,slots:1}
  save()
  expect(native.cli('pool','--trust').auto_trust_safe_updates).toBe(true)
  const read=()=>native.invoke<Workspace>({token:'',request:{op:'bootstrap'}})
  expect((await read()).access.trusted).toBe(false)
  const original=await native.trust(true)
  let current=original.token
  await page.clock.install()
  await native.load(page,async(request,reply)=>{
    if(request.op==='bootstrap'&&reply)current=(reply as Workspace).token
    return reply
  })
  await expect(button(page,'Spending mode: All-in')).toBeVisible()
  pool.groups.workstation.slots=3
  pool.groups.workstation.limit=200
  pool.resources.codex.windows=['codex-primary']
  save()
  await soon(page,async expect=>expect(current).not.toBe(original.token))
  const safe=await read()
  expect(safe.token).not.toBe(original.token)
  expect(safe.access).toEqual(original.access)
  await expect(asks(page)).toHaveCount(0)

  const question=asks(page).getByRole('heading',{name:'Allow the new version of your pool file?'})
  pool.resources.local.command.push('--changed')
  save()
  await soon(page,expect=>expect(question).toBeVisible())
  await expect(asks(page)).toContainText('Runs differently: Local model.')
  expect((await read()).access.trusted).toBe(false)
  await button(page,'Allow this version').click()
  await expect(question).toHaveCount(0)

  pool.groups.paid.limit=11
  save()
  await soon(page,expect=>expect(question).toBeVisible())
  await expect(asks(page)).toContainText('Higher limits: paid.')
  expect((await read()).access.trusted).toBe(false)
})

test('a long list of changes ends with a number, and what nobody knows is said',async({page,native})=>{
  createFleet(native.root)
  let changed:Changed={other:Array.from({length:10},(_,n)=>'part-'+n)}
  await native.load(page,async(request,said)=>request.op==='bootstrap'?{...said as Workspace,changed}:
    request.op==='factories'?(said as FactoryRow[]).map(row=>({...row,state:'working',running:null,waiting:null})):said)
  await expect(asks(page)).toContainText(/Also different: part-0, .*, part-7 and 2 more\./)
  changed={}
  await page.reload()
  await expect(asks(page)).toContainText('Spool does not know what is different, so look at the file first.')
  await rail(page).click()
  await expect(page.getByRole('dialog').getByRole('button',{name:/^Atlas/})).toContainText('Working, but its pool file cannot be read')
})

test('a folder that Spool cannot read yet holds up nothing, and its factory opens by itself',async({page,native})=>{
  test.skip(process.platform==='win32','Only a pipe holds up whoever opens it.')
  test.slow()
  createFleet(native.root)
  await native.trust()
  neighbour(native,'night')
  await native.invoke({token:'',request:{op:'factories'}})
  // Whoever opens a pipe waits for its other end, as an app does while macOS asks about a folder.
  const pool=join(native.root,'pool.json'),aside=join(native.root,'aside'),pipe=join(native.root,'pipe')
  const hold=()=>{renameSync(pool,aside);execFileSync('mkfifo',[pool])}
  const allow=()=>{renameSync(pool,pipe);renameSync(aside,pool);writeFileSync(pipe,'')}
  hold()
  await native.load(page)
  await expect(page.getByRole('heading',{name:'Spool cannot read Atlas yet'})).toBeVisible()
  await shot(page,'barred')
  allow()
  await expect(rail(page)).toContainText('Atlas')
  await expect(home(page)).toBeAttached()

  // While it waits, a person can go to another factory, and from there ask for it again.
  hold()
  await page.reload()
  const go=async(name:string)=>{await button(page,'Switch factory').click();await page.getByRole('dialog').getByRole('button',{name:new RegExp('^'+name)}).click()}
  await go('night')
  await expect(rail(page)).toContainText('night')
  await go('Atlas')
  await expect(changes(page)).toHaveText('Spool cannot read Atlas yet. Its disk does not answer. Atlas opens by itself as soon as it does.')
  await expect(rail(page)).toContainText('night')
  await shot(page,'barred-line')
  allow()
  await expect(rail(page)).toContainText('Atlas')
  await expect(changes(page)).toHaveCount(0)
})

test('the window says what macOS asks and where a person changes the answer',async({page})=>{
  const barred:Barred={id:'b'.repeat(16),name:'workshop',folder:'Desktop',denied:false},calls:string[]=[]
  const says:Record<string,unknown>={bootstrap:{barred},get privacySettings(){calls.push('settings');return null}}
  await demo(page,says)
  await expect(page.getByRole('heading',{name:'Spool cannot read Desktop yet'})).toBeVisible()
  await expect(page.getByText('macOS asks whether Spool may read this folder. Choose Allow, and workshop opens by itself.')).toBeVisible()
  await expect(button(page,'Open System Settings')).toHaveCount(0)
  says.bootstrap={barred:{...barred,denied:true}}
  await expect(page.getByRole('heading',{name:'Spool may not read Desktop'})).toBeVisible()
  await button(page,'Open System Settings').click()
  await expect.poll(()=>calls).toEqual(['settings'])

  // From another factory it is a line that a person can send away.
  says.openFactory={name:'website',file:'/work/website/pool.json',token:'c'.repeat(64),access:{trusted:true,allIn:false,autoRefresh:false}}
  says.factories=[{id:'f2',name:'website',pool:'/work/website/pool.json',open:false,state:'unread',running:null,waiting:null,finished_at:null}]
  await button(page,'Switch factory').click()
  const website=page.getByRole('dialog').getByRole('button',{name:/^website/})
  await expect(website).toContainText('Not read yet')
  await website.click()
  await expect(rail(page)).toContainText('website')
  says.openFactory={barred}
  await rail(page).click()
  await website.click()
  await expect(changes(page)).toContainText('Spool cannot read Desktop yet. macOS asks')
  await expect(page.getByRole('dialog')).toHaveCount(0)
  await button(page,'Dismiss').click()
  await expect(changes(page)).toHaveCount(0)
})
