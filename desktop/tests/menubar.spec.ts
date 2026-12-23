import { existsSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { expect } from './app'
import { createFleet, dieDuringCall, test, type nativeBridge } from './native'

type Native=ReturnType<typeof nativeBridge>
type View={running:number;waits:boolean;tip:string;rows:{id:string;text:string}[]}
/** What the item in the menu bar would draw now. Null while it is turned off. */
const glance=(native:Native)=>native.invoke<View|null>({token:'',request:{op:'glance'} as never})
/** The rows below a heading, up to the next line. */
function below(view:View,title:string){
  const texts=view.rows.map(r=>r.text),start=texts.indexOf(title)+1
  return start?view.rows.slice(start,texts.indexOf('',start)):[]
}
const holding=(native:Native)=>expect.poll(()=>existsSync(join(native.root,'holding')),{timeout:20_000}).toBe(true)

test('the item says what the window shows, and each row opens its place',async({page,native})=>{
  test.slow()
  createFleet(native.root)
  const file=join(native.root,'pool.json'),pool=JSON.parse(readFileSync(file,'utf8'))
  const says='{"version":1,"state":"unavailable","evidence":"signed_out"}'
  pool.resources.codex.command=[...pool.resources.codex.command.slice(0,3),'-c',"print('"+says+"')"]
  writeFileSync(file,JSON.stringify(pool))
  writeFileSync(join(native.root,'hold'),'')
  for(const id of ['held-job','next-job'])native.cli('queue','add','mission.json','--id',id)
  const {token}=await native.trust(true)
  const read=async(refresh=false)=>{
    await native.invoke({token,request:{op:'snapshot',refresh}})
    return (await glance(native))!
  }
  await read(true)
  const work=native.invoke({token,request:{op:'work',jobs:1,seconds:1}})
  await holding(native)
  // A plain report leaves out what the live check found, and the item still knows.
  const busy=await read()
  expect(busy).toMatchObject({running:1,waits:true,tip:'Spool · 1 running, 1 waiting · Needs you'})
  expect(busy.rows[0].text).toBe('1 running, 1 waiting')
  expect(busy.rows.slice(-4).map(r=>r.text)).toEqual(['Pause new work','','Open Spool','Quit Spool'])
  await native.invoke({token,request:{op:'control',action:'pause'}})
  const paused=await read()
  expect(paused.rows[0].text).toBe('Paused. 1 running, 1 waiting')
  expect(paused.rows.at(-4)).toEqual({id:'resume',text:'Allow new work'})
  rmSync(join(native.root,'hold'))
  await work
  const [job]=below(busy,'Running')
  expect(job.text).toMatch(/^held-job · Local model · \d+s$/)

  // A shift that dies in the middle of a call leaves a job that waits for its
  // agent to end. One whose check cannot start needs a person.
  await native.invoke({token,request:{op:'control',action:'resume'}})
  await dieDuringCall(native.root)
  const mission=JSON.parse(readFileSync(join(native.root,'mission.json'),'utf8'))
  writeFileSync(join(native.root,'broken.json'),JSON.stringify({...mission,verify:['no-such-program']}))
  native.cli('queue','add','broken.json','--id','broken-check')
  await native.invoke({token,request:{op:'work',jobs:1,seconds:0}})
  await read(true)
  const idle=await read()
  expect(idle).toMatchObject({running:0,waits:true,tip:'Spool · Nothing is running, 1 waiting · Needs you'})
  expect(below(idle,'Running')).toEqual([])
  const needs=below(idle,'Needs you'),plans=below(idle,'Plans')
  expect(needs.map(r=>r.text)).toEqual(['Codex subscription needs you to sign in again','broken-check · Held'])
  expect(plans.map(r=>r.text.split(' · resets in ')[0]))
    .toEqual(['Google · weekly · 7.5% left','Claude · weekly · 28% left','Claude Fable · 38% left','Codex · 57% left'])
  expect(plans[1].text).toMatch(/ · resets in 1d [23]h$/)

  // The window says the same in the same words.
  await native.load(page)
  await page.getByRole('button',{name:'Refresh usage and probes'}).click()
  const main=page.getByRole('main')
  await expect(main.getByRole('button',{name:'1 job needs your review.'})).toBeVisible()
  await expect(main.getByRole('button',{name:needs[0].text+'.'})).toBeVisible()
  const spools=main.getByRole('list',{name:'Allowance left by provider'})
  for(const {text} of plans)await expect(spools).toContainText(/[\d.]+% left/.exec(text)![0])

  const choose=(row:{id:string})=>page.evaluate(id=>window.dispatchEvent(new CustomEvent('spool-open',{detail:JSON.parse(id)})),row.id)
  for(const [row,name] of [[job,'held-job'],[needs[0],'Codex'],[needs[1],'broken-check']] as const){
    await choose(row)
    await expect(page.getByRole('dialog',{name})).toBeVisible()
  }
  await choose(plans[0])
  await expect(page.getByRole('dialog')).toHaveCount(0)
  await expect(main.getByRole('heading',{level:1})).toHaveText('Usage')
  await choose(idle.rows[0])
  await expect(main.getByRole('heading',{level:1})).toHaveText('Queue')

  // From Home, only what needs a person is shown.
  await page.getByRole('button',{name:'Home',exact:true}).click()
  await main.getByRole('button',{name:'1 job needs your review.'}).click()
  await expect(main.locator('tbody .rowButton')).toHaveText(['broken-check'])
})

test('the item never offers to pause a pool that nobody trusted',async({page,native})=>{
  createFleet(native.root)
  native.cli('queue','add','mission.json','--id','held-job')
  expect((await glance(native))!.rows.map(r=>r.text)).toEqual(['No factory is open','','Open Spool','Quit Spool'])
  await native.load(page)
  await expect(page.getByRole('heading',{name:'Fleet',level:1})).toBeVisible()
  const view=(await glance(native))!
  expect(view.rows[0].text).toBe('Nothing is running, 1 waiting')
  expect(view.rows.filter(r=>/pause|resume/.test(r.id))).toEqual([])
  // Its jobs are private until then, so the window asks first.
  await page.evaluate(()=>window.dispatchEvent(new CustomEvent('spool-open',{detail:{sheet:{type:'job',id:'held-job'}}})))
  await expect(page.getByRole('dialog',{name:'Factory settings'})).toBeVisible()
})

test('a switch in the settings turns the item off, and that lasts',async({page,native})=>{
  createFleet(native.root)
  await native.trust()
  await native.load(page)
  const open=async()=>{
    await expect(page.getByRole('heading',{name:'Fleet',level:1})).toBeVisible()
    await page.keyboard.press('ControlOrMeta+,')
  }
  const item=page.getByRole('checkbox',{name:/^Show Spool in the (menu bar|system tray)/})
  await open()
  await expect(item).toBeChecked()
  expect(await glance(native)).not.toBeNull()
  await item.click()
  await expect(item).not.toBeChecked()
  expect(await glance(native)).toBeNull()
  await page.reload()
  await open()
  await expect(item).toBeEnabled()
  await expect(item).not.toBeChecked()
  await item.click()
  await expect(item).toBeChecked()
  expect(await glance(native)).not.toBeNull()
})
