import { execFileSync } from 'node:child_process'
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { expect, type Page } from '@playwright/test'
import { visit } from './app'
import { createFleet, test } from './native'

const python=process.platform==='win32'?'python':'python3'
const TEST='from code_ import mean\nassert mean([1, 3]) == 2\n'
const FIXED='def mean(rows):\n    return sum(rows) / len(rows) if rows else 0\n'
const LAND='An empty list divided by zero before. The change returns zero and the test covers it.'
const REFUSE='Callers rely on the error for an empty list, so returning zero would hide it.'
const WORKER=`import json, sys
from pathlib import Path
root, name = Path(sys.argv[1]), sys.argv[2]
if "--probe" in sys.argv:
    print(json.dumps(dict(version=1, state="available", evidence="worker_ready")))
    sys.exit(0)
request = json.load(sys.stdin)
judging = "verdict.json" in request["files"]
with (root / "asked").open("a") as log:
    print(json.dumps(dict(request, by=name, judging=judging)), file=log)
answer = json.loads((root / ("verdict" if judging else "change")).read_text())
print(json.dumps(dict(brief=answer["brief"], edits=answer["edits"])))
`
const shot=(page:Page,name:string)=>process.env.SPOOL_TEST_SHOTS?
  page.screenshot({path:join(process.env.SPOOL_TEST_SHOTS,name+'.png'),animations:'disabled'}):Promise.resolve()

function git(repo:string,...args:string[]){
  execFileSync('git',['-c','user.name=Op','-c','user.email=op@localhost','-c','commit.gpgsign=false',...args],{cwd:repo})
}
function plant(root:string){
  const app=join(root,'app')
  mkdirSync(app)
  writeFileSync(join(root,'worker.py'),WORKER)
  const worker=(name:string)=>({group:name,units:1,context_bytes:65536,probe:true,command:[python,'-I','-S',join(root,'worker.py'),root,name]})
  writeFileSync(join(root,'pool.json'),JSON.stringify({version:1,default:'ann',
    resources:{ann:worker('ann'),bob:worker('bob')},
    groups:{ann:{billing:'local',slots:2,limit:90},bob:{billing:'local',slots:2,limit:90}},
    actions:{ann:{writer:'ann'},bob:{writer:'bob'}}}))
  writeFileSync(join(app,'code_.py'),'def mean(rows):\n    return sum(rows) / len(rows)\n')
  writeFileSync(join(app,'check.py'),TEST)
  writeFileSync(join(app,'whole.py'),'import code_\n')
  writeFileSync(join(app,'checks.json'),JSON.stringify({version:1,groups:[{id:'whole',run:[python,'-B','whole.py'],needs:['*.py']}]}))
  git(app,'init','-q','-b','main')
  git(app,'add','-A')
  git(app,'commit','-qm','Start')
  writeFileSync(join(root,'improve.json'),JSON.stringify({version:1,repo:'app',aim:'Small, exact sums.',
    areas:[{id:'mean',files:['code_.py'],tests:['check.py'],test:[python,'-B','check.py']}],budget:90,timeout_ms:30000}))
}
function change(root:string,code:string,brief:string){
  writeFileSync(join(root,'change'),JSON.stringify({brief,edits:{'code_.py':code,'check.py':TEST+'assert mean([]) == 0\n'}}))
}
function verdict(root:string,kind:string,reason:string){
  const said={verdict:kind,reason,quote:'assert mean([]) == 0',next:'Reject rows that are not numbers with a clear message.'}
  writeFileSync(join(root,'verdict'),JSON.stringify({brief:'Judged.',edits:{'verdict.json':JSON.stringify(said)}}))
}
function settle(native:{cli:(...args:string[])=>unknown}){
  native.cli('improve','run','improve.json')
  native.cli('queue','work','--live')
  native.cli('improve','run','improve.json')
  native.cli('queue','work','--live')
  native.cli('improve','pause')
  const held=native.cli('improve','run','improve.json') as {status:string}
  expect(held.status).toBe('paused')
  native.cli('improve','continue')
}
function field(page:Page,name:string){
  return page.locator('.imDelivery > div').filter({has:page.locator('dt',{hasText:new RegExp('^'+name+'$')})}).locator('dd')
}

function list(page:Page,name:string,text?:RegExp){
  return page.getByRole('region',{name,exact:true}).getByRole('listitem').filter({hasText:text})
}

test('an untrusted pool asks for review before the loop can be steered',async({page,native})=>{
  createFleet(native.root)
  await native.load(page)
  await visit(page,'Improve')
  await expect(page.locator('.reviewAccess')).toBeVisible()
  await page.getByRole('main').getByRole('button',{name:'Review access'}).click()
  await expect(page.getByRole('dialog',{name:'Factory settings'})).toBeVisible()
})

test('an empty record says how to start',async({page,native})=>{
  createFleet(native.root)
  await native.trust()
  await native.load(page)
  await visit(page,'Improve')
  await expect(page.getByText('improve.json')).toBeVisible()
  await expect(page.getByText('spool improve run')).toBeVisible()
  await expect(page.getByRole('button',{name:'Pause',exact:true})).toBeEnabled()
  await page.getByLabel('Area',{exact:true}).fill('mean')
  await page.getByLabel('Idea').fill('Skip empty rows')
  await page.getByRole('button',{name:'Put this idea first'}).click()
  await expect(page.getByText('It goes first for mean.')).toBeVisible()
  await expect(page.locator('.imNow')).toContainText('1 idea waiting')
  expect(native.cli('improve','status').waiting).toBe(1)
})

test('a damaged record says how to recover',async({page,native})=>{
  createFleet(native.root)
  await native.trust()
  const dir=join(native.root,'.spool','improve','main')
  mkdirSync(dir,{recursive:true})
  writeFileSync(join(dir,'progress.json'),'{')
  await native.load(page)
  await visit(page,'Improve')
  await expect(page.getByRole('alert')).toContainText('spool improve status')
})

test('delivery follows the record from a pull request through a release',async({page,native})=>{
  createFleet(native.root)
  await native.trust()
  await page.setViewportSize({width:790,height:900})
  const commit='0123456789abcdef0123456789abcdef01234567'
  const released='abcdef0123456789abcdef0123456789abcdef01'
  const log=[
    {job:'improve-main-mean-1',area:'mean',angle:'defect',at:1700000000,state:'landed',title:'Return zero for an empty list',by:'ann',judged_by:'bob',commit},
    {job:'improve-main-mean-2',area:'mean',angle:'failure',at:1700086400,state:'landed',title:'Say when the list is missing',by:'ann',judged_by:'bob',commit},
  ]
  const save=(delivery:Record<string,unknown>,more={})=>{
    const dir=join(native.root,'.spool','improve','main')
    mkdirSync(dir,{recursive:true})
    writeFileSync(join(dir,'progress.json'),JSON.stringify({serial:1,granted:3,areas:{
      mean:{source:'abc',next:1,tried:1,asked_at:1},spare:{source:'',next:0,tried:0,asked_at:0,missing:'src/gone.py'}},log,sound:'',delivery,...more}))
  }
  save({stage:'checking',at:1700086400,commit,asked:0,number:7,url:'https://github.com/acme/app/pull/7',merged:0})
  await native.load(page)
  await visit(page,'Improve')
  const link=page.getByRole('link',{name:'Pull request 7'})
  await expect(link).toHaveAttribute('href','https://github.com/acme/app/pull/7')
  await expect(field(page,'Checks')).toHaveText('Running')
  await expect(field(page,'Merged')).toHaveText('Not merged')
  await expect(field(page,'Released')).toHaveText('Not released')
  await expect(page.getByText('Add ship to improve.json')).toHaveCount(0)
  await expect(list(page,'Landed').first()).toContainText('Say when the list is missing') // The newest one.
  await expect(list(page,'Areas',/spare/)).toContainText('None yet')
  await expect(list(page,'Areas',/spare/)).toContainText('Waits for src/gone.py')
  const best=list(page,'Areas',/mean/)
  await expect(best).toContainText('2 of 2')
  await expect(best.locator('.meterBar')).not.toHaveClass(/tight|urgent/) // Full is good here.
  const chart=page.getByRole('group',{name:'Landed changes over time'})
  const buttons=chart.getByRole('button')
  // A day apart, and still by the hour. The hours between have an empty bar.
  await expect(buttons).toHaveCount(25)
  const counts=await buttons.evaluateAll(all=>all.map(el=>el.getAttribute('aria-label')!.split(', ').at(-1)))
  expect(counts.filter(text=>text!=='0 landed')).toEqual(['1 landed','1 landed'])
  await buttons.nth(24).focus()
  await page.keyboard.press('ArrowLeft')
  await expect(buttons.nth(23)).toBeFocused()
  await page.keyboard.press('End')
  await expect(buttons.nth(24)).toBeFocused()
  await page.keyboard.press('Home')
  await expect(buttons.nth(0)).toBeFocused()
  expect(await page.locator('main').evaluate(el=>el.scrollWidth-el.clientWidth)).toBeLessThan(3)
  const refresh=()=>page.getByRole('button',{name:'Refresh improvement record'}).click()
  save({stage:'checking',at:1700086400,commit,asked:0,number:7,url:'https://github.com/acme/app/pull/7',why:'Linux has not answered.',merged:0})
  await refresh()
  await expect(field(page,'Checks')).toHaveText('Linux has not answered.')
  const now=page.locator('.imNow')
  await expect(now).not.toContainText('nothing lands')
  save({stage:'idle',at:1700086400,commit,asked:0,merged:0},{trouble:'These checks fail without any new change, so nothing lands: unit'})
  await refresh()
  await expect(now).toContainText('so nothing lands: unit. It is tried again')
  save({stage:'failing',at:1700086400,commit,asked:0,number:7,url:'https://github.com/acme/app/pull/7',why:'Windows failed on GitHub',merged:0})
  await refresh()
  await expect(field(page,'Checks')).toHaveText('Windows failed on GitHub')
  save({stage:'failing',at:1700086400,commit,asked:0,merged:0})
  await refresh()
  await expect(field(page,'Checks')).toHaveText('Failed')
  save({stage:'closed',at:1700086400,commit,asked:0,merged:0})
  await refresh()
  await expect(field(page,'Checks')).toHaveText('Closed')
  save({stage:'idle',at:1700086400,commit,asked:0,merged:1,then:released})
  await refresh()
  await expect(field(page,'Checks')).toHaveText('Passed')
  await expect(field(page,'Merged')).toContainText('1 merged')
  await expect(field(page,'Merged').locator('code')).toHaveAttribute('title',commit)
  await expect(field(page,'Released')).toHaveText('Running the release')
  save({stage:'idle',at:1700086400,commit,asked:0,merged:1,released})
  await refresh()
  await expect(field(page,'Released').locator('code')).toHaveAttribute('title',released)
  await expect(field(page,'Released')).toHaveText(released.slice(0,7))
})

test('a long record starts with the newest, and says what is under way and what waits',async({page,native})=>{
  createFleet(native.root)
  await native.trust()
  const tree=join(native.root,'.spool','improve','main','tree')
  mkdirSync(tree,{recursive:true})
  git(tree,'init','-q','-b','spool/improve')
  const made=(title:string)=>git(tree,'commit','-q','--allow-empty','-m',title)
  made('Start');made('Went out')
  git(tree,'update-ref','refs/remotes/origin/main','HEAD')
  made('Waits');made('Waits too')
  const last=execFileSync('git',['rev-parse','HEAD~2'],{cwd:tree,encoding:'utf8'}).trim()
  // Eleven, one every five hours, so more than two days. A bar is a day where
  // the reader is, so they start at one in the morning there.
  const start=new Date(2023,10,14,1).getTime()/1000
  const log=Array.from({length:11},(_,n)=>({job:'improve-main-mean-'+n,area:'mean',angle:'defect',at:start+n*18000,state:'landed',title:'Change '+n,by:'ann',judged_by:'bob'}))
  const open=[['writing','mean'],['writing','spare'],['judging','parse'],['landing','print']].map(([state,area],n)=>({job:'improve-main-'+area+'-'+(20+n),area,angle:'defect',at:1700300000,state}))
  writeFileSync(join(tree,'..','progress.json'),JSON.stringify({serial:30,granted:3,areas:{},log:[...log,...open],sound:'',
    delivery:{stage:'idle',at:1700000000,commit:last,asked:0,merged:1,last:[last,1700000000],there:'refs/remotes/origin/main'},
    tracker:{issues:{12:{title:'Read a list',status:'In line for mean.',text:''}}}}))
  await native.load(page)
  await visit(page,'Improve')
  const now=page.locator('.imNow')
  await expect(now.locator('dl>div')).toHaveText(['Writing 2meanspare','In review 1parse','Landing 1print'])
  await expect(page.getByRole('region',{name:'Delivery'})).toContainText('2 changes wait to go out. The last 1 went out')
  await expect(page.getByRole('group',{name:'Landed changes over time'}).getByRole('button')).toHaveCount(3)
  await expect(list(page,'Landed')).toHaveCount(8)
  await expect(list(page,'Landed').first()).toContainText('Change 10')
  await page.getByRole('button',{name:'Show all 11'}).click()
  await expect(list(page,'Landed')).toHaveCount(11)
  await page.getByRole('button',{name:'Show fewer'}).click()
  await expect(list(page,'Landed')).toHaveCount(8)
  await expect(page.getByRole('table',{name:'Issues'}).getByRole('row',{name:/#12/})).toContainText('In line for mean.')
})

test('a scripted loop shows what landed, what was refused, and takes an idea',async({page,native})=>{
  test.setTimeout(90_000)
  plant(native.root)
  change(native.root,FIXED,'Return zero for an empty list. It divided by zero.')
  verdict(native.root,'refuse',REFUSE)
  settle(native)
  verdict(native.root,'land',LAND)
  settle(native)
  const status=native.cli('improve','status','--all')
  expect(status.landed).toBe(1)
  expect(status.refused).toBe(1)
  expect(status.open).toEqual([])
  expect(status.paused).toBe(false)
  expect(status.branch).toBeNull()
  const landed=status.landings.at(-1)
  const refused=status.refusals.at(-1)
  expect(landed.by).not.toBe(landed.judged_by)
  await page.setViewportSize({width:790,height:900})
  await native.trust()
  await native.load(page)
  await visit(page,'Improve')
  await expect(page.locator('.imNow')).toHaveText('The loop is not running. Start it with spool improve run.')
  const row=list(page,'Landed').first()
  await expect(row).toContainText(landed.title)
  await expect(row).toContainText(landed.area)
  await expect(row).toContainText(new RegExp(`by ${landed.by}.*reviewed by ${landed.judged_by}`))
  await expect(row.locator('code')).toHaveText(landed.commit.slice(0,7))
  await expect(row.locator('code')).toHaveAttribute('title',landed.commit)
  await expect(row.locator('time')).toHaveAttribute('dateTime',new Date(landed.at*1000).toISOString())
  await expect(list(page,'Refused').first()).toContainText(refused.why)
  for(const area of status.areas){
    const rate=area.closed?`${area.landed} of ${area.closed}`:'None yet'
    await expect(list(page,'Areas',new RegExp(area.id))).toContainText(rate)
  }
  for(const worker of status.workers){
    await expect(list(page,'Workers',new RegExp(worker.id))).toContainText(`${worker.landed} of ${worker.closed}`)
  }
  const chart=page.getByRole('group',{name:'Landed changes over time'})
  await expect(chart.getByRole('button')).toHaveCount(1)
  await expect(chart.getByRole('button').first()).toHaveAccessibleName(/1 landed/)
  const box=page.getByRole('region',{name:'Delivery'})
  await expect(box).toContainText('None yet')
  await expect(box).toContainText('Not started')
  await expect(box).toContainText('Not merged')
  await expect(box).toContainText('Not released')
  await expect(box).toContainText('Add ship to improve.json')
  await expect(page.locator('.improve')).not.toContainText('spool/improve')
  const stat=(label:string)=>page.getByLabel('Totals').locator('div',{has:page.locator('span',{hasText:label})}).locator('b')
  await expect(stat('Landed')).toHaveText('1')
  await expect(stat('Refused')).toHaveText('1')
  expect(await page.locator('main').evaluate(el=>el.scrollWidth-el.clientWidth)).toBeLessThan(3)
  expect(await page.evaluate(()=>document.documentElement.scrollWidth<=window.innerWidth)).toBe(true)
  const colors=()=>page.locator('.improve h1').evaluate(el=>({ink:getComputedStyle(el).color,paper:getComputedStyle(document.body).backgroundColor}))
  const first=await colors()
  expect(first.ink).not.toBe(first.paper)
  await page.getByRole('button',{name:'Switch theme',exact:true}).click()
  const second=await colors()
  expect(second.ink).not.toBe(second.paper)
  expect(second.paper).not.toBe(first.paper)
  expect(second.ink).not.toBe(first.ink)
  await page.emulateMedia({reducedMotion:'no-preference'})
  await expect.poll(()=>page.locator('.imBar').first().evaluate(el=>getComputedStyle(el).animationName)).toBe('imRise')
  await page.emulateMedia({reducedMotion:'reduce'})
  await expect.poll(()=>page.locator('.imBar').first().evaluate(el=>getComputedStyle(el).animationName)).toBe('none')
  await shot(page,'improve')
  await page.getByRole('combobox',{name:/^Area/}).selectOption('mean')
  await page.getByLabel('Idea').fill('Skip rows that are empty instead of failing.')
  await page.getByRole('button',{name:'Put this idea first'}).click()
  await expect(page.getByText('It goes first for mean.')).toBeVisible()
  expect(native.cli('improve','status').waiting).toBe(1)
  await page.getByRole('button',{name:'Pause',exact:true}).click()
  await expect(page.getByRole('button',{name:'Continue',exact:true})).toHaveAttribute('aria-pressed','true')
  expect(native.cli('improve','status').paused).toBe(true)
  await page.getByRole('button',{name:'Continue',exact:true}).click()
  await expect(page.getByRole('button',{name:'Pause',exact:true})).toHaveAttribute('aria-pressed','false')
  expect(native.cli('improve','status').paused).toBe(false)
  native.cli('improve','run','improve.json')
  native.cli('queue','work','--live')
  const asked=readFileSync(join(native.root,'asked'),'utf8').trim().split('\n').map(line=>JSON.parse(line)).filter(row=>!row.judging)
  expect(asked.at(-1).goal).toContain('Skip rows that are empty instead of failing.')
})
