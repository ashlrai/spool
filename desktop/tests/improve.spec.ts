import { execFileSync } from 'node:child_process'
import { mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { expect, type Page } from '@playwright/test'
import type { Job } from '../src/types'
import { soon, visit } from './app'
import { calm, demo } from './demo'
import { createFleet, nativeBridge, test } from './native'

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
    areas:[{id:'mean',files:['code_.py'],tests:['check.py'],test:[python,'-B','check.py']}],budget:90,timeout_ms:30000,judge:'before'}))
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

const step=(page:Page,name:string)=>page.getByRole('list',{name:'The way of a change'}).getByRole('listitem').filter({hasText:name})
/** A record with these changes. More goes beside them. */
function record(root:string,log:object[],more={}){
  const dir=join(root,'.spool','improve','main')
  mkdirSync(dir,{recursive:true})
  writeFileSync(join(dir,'progress.json'),JSON.stringify({serial:30,granted:3,areas:{},log,sound:'',...more}))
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

test('a project that is chosen here improves without a command',async({page,native})=>{
  plant(native.root)
  rmSync(join(native.root,'improve.json'))
  rmSync(join(native.root,'app','check.py')) // Its name does not say that it is a test.
  const app=join(native.root,'app'), unit='import unittest\nfrom code_ import mean\nclass Mean(unittest.TestCase):\n    def test_two(self):\n        self.assertEqual(mean([1, 3]), 2)\n'
  writeFileSync(join(app,'test_code_.py'),unit)
  for(let n=0;n<21;n++)writeFileSync(join(app,`names${n}.py`),'from code_ import mean\n') // More than the answer lists.
  writeFileSync(join(app,'checks.json'),JSON.stringify({version:1,groups:[{id:'units',run:[python,'-B','-m','unittest'],needs:['*.py']}]}))
  git(app,'add','-A')
  git(app,'commit','-qm','A test with the name of its source')
  const brief='Return zero for no rows. It divided by zero.'
  writeFileSync(join(native.root,'change'),JSON.stringify({brief,edits:{'code_.py':FIXED,'test_code_.py':unit+'    def test_none(self):\n        self.assertEqual(mean([]), 0)\n'}}))
  verdict(native.root,'land',LAND)
  const desk=nativeBridge(native.root,{SPOOL_TEST_FOLDER:app})
  try{
    await desk.trust()
    await desk.load(page)
    await visit(page,'Improve')
    await page.getByLabel('What matters in the project, in your words').fill('Small, exact sums.')
    await page.getByRole('button',{name:'Choose a project'}).click()
    const start=page.getByRole('form',{name:'Start improving'})
    await expect(start).toContainText('Agents may change 1 part of app')
    await expect(start).toContainText('22 files stayed out')
    await expect(page.getByText('Nothing has started yet')).toBeVisible()
    await shot(page,'improve-ready')
    const program=JSON.parse(readFileSync(join(native.root,'improve.json'),'utf8'))
    expect([program.aim,program.areas[0].files]).toEqual(['Small, exact sums.',['code_.py']])
    await start.getByLabel('How long').selectOption('For 1 hour')
    await start.getByRole('button',{name:'Start improving'}).click()
    await expect(list(page,'Landed',/Return zero for no rows/)).toHaveCount(1,{timeout:30_000})
    await expect(start).toHaveCount(0) // It runs, so there is nothing to start.
  }finally{
    desk.cli('queue','stop')
    await expect.poll(()=>(desk.cli('improve','status') as {running:boolean}).running,{timeout:20_000}).toBe(false)
    await desk.close()
  }
})

test('an empty record says how to start',async({page,native})=>{
  createFleet(native.root)
  await native.trust()
  await native.load(page)
  await visit(page,'Improve')
  const empty=page.getByRole('main').locator('.empty')
  await expect(empty).toContainText('Choose a project with tests')
  // The app opens no browser, so a link is copied.
  await page.getByRole('button',{name:'Copy link to an example'}).click()
  await expect(page.locator('.toast')).toContainText('Copied')
  await expect(page.getByRole('button',{name:'Pause',exact:true})).toHaveCount(0) // There is nothing to pause.
  await expect(page.getByText('Until the loop runs, it waits here.')).toBeVisible()
  await page.getByLabel('Area',{exact:true}).fill('mean')
  await page.getByLabel('Idea').fill('Skip empty rows')
  await page.getByRole('button',{name:'Put this idea first'}).click()
  await expect(page.getByText('It goes first for mean.')).toBeVisible()
  await expect(page.getByRole('status').filter({hasText:'1 idea waits.'})).toContainText('The loop is not running')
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
  const save=(delivery:Record<string,unknown>,more={})=>record(native.root,log,{delivery,areas:{
    mean:{source:'abc',next:1,tried:1,asked_at:1},spare:{source:'',next:0,tried:0,asked_at:0,missing:'src/gone.py'}},...more})
  save({stage:'checking',at:1700086400,commit,asked:0,number:7,url:'https://github.com/acme/app/pull/7',merged:0})
  await page.clock.install()
  await native.load(page)
  await visit(page,'Improve')
  const link=page.getByRole('region',{name:'Delivery'}).getByRole('button',{name:'pull request 7'})
  await expect(link).toHaveAttribute('title','Copy https://github.com/acme/app/pull/7')
  await expect(field(page,'Checks')).toHaveText('Running')
  await expect(field(page,'Merged')).toHaveText('Not merged')
  await expect(field(page,'Released')).toHaveText('Not released')
  await expect(page.getByRole('region',{name:'Delivery'})).not.toContainText('improve.json')
  await expect(list(page,'Landed').first()).toContainText('Say when the list is missing') // The newest one.
  await expect(list(page,'Areas',/spare/)).toContainText('None yet')
  await expect(list(page,'Areas',/spare/)).toContainText('Waits for src/gone.py')
  const best=list(page,'Areas',/mean/)
  await expect(best).toContainText('2 of 2')
  await expect(best.locator('.meterBar')).not.toHaveClass(/tight|urgent/) // Full is good here.
  // A day apart, and still by the hour. The hours between are empty.
  const chart=page.getByRole('slider',{name:'Landed changes over time'})
  await expect(chart).toHaveAttribute('aria-valuemax','25')
  await expect(chart).toHaveAttribute('aria-valuetext',/, 1 landed$/)
  await chart.press('ArrowLeft')
  await expect(chart).toHaveAttribute('aria-valuetext',/, 0 landed$/)
  await chart.press('Home')
  await expect(chart).toHaveAttribute('aria-valuenow','1')
  await expect(chart).toHaveAttribute('aria-valuetext',/, 1 landed$/)
  await chart.press('End')
  await expect(chart).toHaveAttribute('aria-valuenow','25')
  expect(await page.locator('main').evaluate(el=>el.scrollWidth-el.clientWidth)).toBeLessThan(3)
  const says=(name:string,text:string|RegExp)=>soon(page,expect=>expect(field(page,name)).toHaveText(text))
  const holds=page.locator('.imHolds')
  const sent={at:1700086400,commit,asked:0,number:7,url:'https://github.com/acme/app/pull/7',merged:0}
  save({stage:'checking',...sent,why:'Linux has not answered.'})
  await says('Checks','Linux has not answered.')
  await expect(holds).not.toContainText('Nothing goes out')
  save({stage:'idle',at:1700086400,commit,asked:0,merged:0},{trouble:'These checks fail without any new change, so nothing lands: unit'})
  await soon(page,expect=>expect(holds).toContainText('so nothing lands: unit. Run spool check in the project to see why.'))
  // Held up: the top of the page says so, and what happens next.
  save({stage:'failing',...sent,why:'Windows failed on GitHub'})
  await says('Checks','Windows failed on GitHub')
  await expect(holds).toContainText('Nothing goes out to GitHub for now. Windows failed on GitHub. The next request asks for a repair, which goes on top of pull request 7.')
  await expect(holds.getByRole('button',{name:'pull request 7'})).toHaveAttribute('title','Copy '+sent.url)
  save({stage:'failing',at:1700086400,commit,asked:0,merged:1})
  await says('Checks','Failed')
  await expect(holds).toContainText('on top of the same pull request')
  save({stage:'closed',...sent,why:'Closed on GitHub without merging.'})
  await says('Checks','Closed')
  await expect(holds).toContainText('without merging. The next change that lands opens a new pull request')
  save({stage:'idle',at:1700086400,commit,asked:0,merged:1,due:[released]})
  await says('Released','The next one waits for a review')
  save({stage:'idle',at:1700086400,commit,asked:0,merged:1,then:released})
  await says('Checks','Passed')
  await expect(holds).not.toContainText('Nothing goes out')
  await expect(field(page,'Merged')).toContainText('1 pull request')
  await expect(field(page,'Merged').locator('code')).toHaveAttribute('title',commit)
  await expect(field(page,'Released')).toHaveText('Running the release')
  save({stage:'idle',at:1700086400,commit,asked:0,merged:1,then:released,why:'the follow-up failed: see shipped.log'})
  await soon(page,expect=>expect(holds).toContainText('The follow-up failed: see shipped.log. Spool tries again every five minutes.'))
  save({stage:'idle',at:1700086400,commit,asked:0,merged:1,released})
  await says('Released',released.slice(0,7))
  await expect(field(page,'Released').locator('code')).toHaveAttribute('title',released)
})

test('the page says what landed today, and what the record no longer holds',async({page,native})=>{
  createFleet(native.root)
  await native.trust()
  await page.clock.install({time:new Date(2026,2,10,12)})
  const noon=new Date(2026,2,10,12).getTime()/1000
  const row=(n:number,at:number,state='landed')=>({job:'improve-main-mean-'+n,area:'mean',angle:'defect',at,state,title:'Change '+n,by:'ann',judged_by:'bob',why:'Reason '+n})
  const today=[row(1,noon-9000),row(2,noon-7200),row(3,noon-3600)]
  // Taking a change back is a commit of its own, and nothing that landed.
  const undo={...row(7,noon-9500),job:'undo-main-mean-7',angle:'undo'}
  record(native.root,[row(4,noon-86400),undo,...today,row(5,noon-60,'refused'),row(6,noon-50,'nothing')])
  await native.load(page)
  await visit(page,'Improve')
  const answer=page.locator('.intro')
  await expect(step(page,'Landed today').locator('b')).toHaveText('3')
  await expect(answer).toContainText('3 changes landed todayYesterday it was 1.')
  await expect(page.getByRole('region',{name:'How it goes'})).toContainText('67% of all tries landed: 4 of 6. 1 was refused and 1 failed its own test.')
  const last=list(page,'Landed').first()
  await expect(last.getByText('Reason 3')).toBeHidden()
  await last.getByText('Change 3').click()
  await expect(last.getByText('Reason 3')).toBeVisible()
  // Only the newest changes are kept. Those before them are only counted.
  record(native.root,today,{past:{landed:[400,-90]}})
  await soon(page,expect=>expect(answer).toContainText('At least 3 changes landed today403 changes landed so far.'))
  await expect(page.getByRole('region',{name:'How it goes'})).toContainText('What landed removed 90 lines of code.')
  await page.clock.fastForward(2*86400_000)
  await soon(page,expect=>expect(answer).toContainText('Nothing landed today or yesterday403 changes landed so far.'))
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
  record(native.root,[...log,...open],{
    delivery:{stage:'idle',at:1700000000,commit:last,asked:0,merged:1,released:last,last:[last,1700000000],there:'refs/remotes/origin/main'},
    tracker:{issues:{12:{title:'Read a list',status:'In line for mean.',text:''}}}})
  await native.load(page)
  await visit(page,'Improve')
  await expect(step(page,'Being written')).toContainText(/2.*mean, spare$/)
  await expect(step(page,'In review')).toContainText(/^In review1.*1 of them before landing$/)
  await expect(step(page,'Being checked')).toContainText(/1.*print$/)
  await expect(step(page,'Landed today')).toContainText('2 wait to go out')
  await expect(page.getByRole('region',{name:'Delivery'})).toContainText('2 changes wait to go out. The last 1 went out')
  await expect(field(page,'Released')).toHaveText(new RegExp('^'+last.slice(0,7)+' .+ ago, 2 changes landed after it$'))
  await expect(page.getByRole('slider',{name:'Landed changes over time'})).toHaveAttribute('aria-valuemax','3')
  await expect(list(page,'Landed')).toHaveCount(8)
  await expect(list(page,'Landed').first()).toContainText('Change 10')
  // The button goes away with the last rows, so a keyboard goes on at the first of them.
  await page.getByRole('button',{name:'Show 3 more'}).press('Enter')
  await expect(list(page,'Landed')).toHaveCount(11)
  await expect(list(page,'Landed').nth(8).locator('summary')).toBeFocused()
  await expect(list(page,'Issues',/#12/)).toContainText('In line for mean.')
})

test('a session in the cloud is one more agent at work, and says where to look',async({page,native})=>{
  createFleet(native.root)
  const file=join(native.root,'pool.json'),pool=JSON.parse(readFileSync(file,'utf8'))
  pool.resources['claude-cloud']={...pool.resources.claude,group:'cloud',target:{kind:'hosted_session',provider:'claude'}}
  pool.groups.cloud={billing:'subscription',limit:9,slots:2,windows:['claude-week']}
  writeFileSync(file,JSON.stringify(pool))
  await native.trust()
  const at=Math.floor(Date.now()/1000)-630,url='https://github.com/acme/app/pull/'
  const session={worker:'claude-cloud',units:1,at,looked:at,id:'session_1',url:'https://claude.ai/code/session_1',waits:false,over:false}
  const pull=(number:number,by:string,status:string)=>({[number]:{by,url:url+number,title:'',fork:false,head:'',since:at,looked:at,lines:0,status}})
  const offer=(n:number,title:string,more:object)=>({job:'improve-main-mean-'+n,area:'mean',angle:'defect',source:'',at,title,heard:0,pulls:{},withdrawn:false,judged:0,...more})
  record(native.root,[],{tracker:{issues:{},offers:{before:[],resting:{},jobs:{
    41:offer(1,'mean: Find one real defect',{session}),
    42:offer(2,'mean: Say what it needs',{session:{...session,handed:at+300},pulls:pull(51,'claude-cloud','The checks on GitHub have not finished.')}),
    43:offer(3,'mean: Take less room',{pulls:pull(52,'@dev-claude','It is a draft.')}),
    45:offer(5,'mean: Say more',{heard:at+600,comment:{at:'2026-01-01T12:00:00Z',by:'@keeper dot'}}),
    46:offer(6,'mean: Say it once',{heard:at+600,comment:{at:'c0ffee',by:'dot/spool-46'}}),
    44:offer(4,'mean: Say less',{session:{...session,handed:at+200,pull:url+50,over:true},done:50,over:at+400}),
  }}}})
  await native.load(page)
  await expect(page.getByRole('heading',{name:'2 work entries',level:1})).toBeVisible()
  await expect(page.getByText('5 agents on 1 computer and 1 agent configured for cloud execution. 1 working on 2 jobs')).toBeVisible()
  await expect(page.getByRole('navigation').getByRole('button',{name:'Live'})).toContainText('2')
  await expect(page.getByRole('row',{name:/^Improve mean 4 Verified Claude Cloud/})).toBeVisible()
  // Nobody can send it a note from here, and its steps are only known there.
  const now=page.getByRole('region',{name:'Working now'})
  await expect(now.locator('.agentLabel')).toHaveText(['Claude subscriptionIn the cloud','Claude subscriptionIn the cloud'])
  await expect(now.getByRole('button',{name:/Steer/})).toHaveCount(0)
  await expect(now.getByRole('button',{name:'Claude Cloud, Improve mean, hosted session, writes, 10m. Show how it stands'})).toBeVisible()
  await now.getByRole('button',{name:'Claude Cloud, Improve mean, hosted session, checks, 5m. Show how it stands'}).click()
  const sheet=page.getByRole('dialog',{name:'Improve mean 2'})
  await expect(sheet).toContainText('The checks on GitHub have not finished.')
  // The app opens no browser, so a link is copied.
  await expect(sheet.getByRole('button',{name:'Copy link to session'})).toBeVisible()
  await sheet.getByRole('button',{name:'Copy link to pull request'}).click()
  await expect(sheet.getByRole('button',{name:'Copied'})).toHaveText('Copy link to pull request')
  await page.keyboard.press('Escape')
  await visit(page,'Claude Cloud')
  const agent=page.getByRole('dialog',{name:'Claude Cloud'})
  await expect(agent).toContainText('Subscription · configured hosted session target')
  await expect(agent).toContainText('Launch hostThis computer')
  await expect(agent.getByRole('button',{name:/^Improve mean/})).toHaveCount(2)
  await agent.getByRole('button',{name:'View work'}).click()
  await expect(page.getByRole('row',{name:/^Improve mean/})).toHaveCount(3)
  await visit(page,'Improve')
  // Only those that go on. The one for 44 is over.
  await expect(list(page,'Cloud sessions')).toHaveCount(2)
  await expect(list(page,'Cloud sessions',/#41 mean: Find one real defect/)).toHaveText(/^Claude#41.*No pull request yetStarted 1\dm ago$/)
  await expect(list(page,'Cloud sessions',/#42 mean: Say what it needs/)).toHaveText(/^Claude#42.*Pull request 51Handed in \dm ago$/)
  await expect(list(page,'Issues',/#41/)).toContainText('A session works on it.Claude Cloud')
  await list(page,'Issues',/#42/).click()
  await expect(list(page,'Issues',/#42/).getByRole('button',{name:'session'})).toHaveAttribute('title','Copy '+session.url)
  await expect(list(page,'Issues',/#42/).getByRole('button',{name:'pull request 51'})).toHaveAttribute('title','Copy '+url+51)
  // Somebody on GitHub is no agent, whatever they are called there.
  await expect(list(page,'Issues',/#43/)).toContainText('It is a draft.@dev-claude')
  await expect(list(page,'Issues',/#43/).locator('img')).toHaveCount(0)
  // Agents that share an account said which one they are.
  for(const job of [/#45/,/#46/]){
    await expect(list(page,'Issues',job)).toContainText('It is taken.dot')
    await expect(list(page,'Issues',job).locator('img')).toHaveAttribute('data-brand','chatgpt-dot')
  }
  await expect(list(page,'Issues')).toHaveCount(5)
})

test('each cloud session says whose it is, its issue, since when, and its pull request',async({page})=>{
  const {snapshot}=calm, now=snapshot.as_of, hosted=snapshot.workers['claude-cloud'], pull='https://github.com/acme/app/pull/'
  const session=(id:number,writer:string,title:string,ago:number,url?:string,more={}):Job=>({...snapshot.queue.jobs[0],id:'improve-main-mean-'+id,run:'improve-main-mean-'+id,status:'running',writer,updated_at:now-ago,
    calling:url?undefined:{workers:[writer],role:'writer',step:1,at:now-ago},away:{id,title,status:'A session works on it.',by:writer,pull:url},...more})
  const long='search: Compare the code with its own comments, its help text and every page of its documentation'
  await demo(page,{snapshot:{...snapshot,
    // Its name says nothing of its maker.
    workers:{...snapshot.workers,'night-shift':{...hosted,target:{kind:'hosted_session',provider:'codex'}},later:{...hosted,target:{kind:'hosted_session',provider:'antigravity'}}},
    queue:{...snapshot.queue,away:[session(41,'claude-cloud',long,1100),session(42,'night-shift','Say which row has no price',480,pull+53),session(43,'claude-cloud','Round each total once',7500,pull+54),
      session(44,'later','Close the file',60,undefined,{status:'uncertain',calling:undefined}),session(45,'claude-cloud','Keep the order',900,pull+55,{status:'verified'})]}}})
  await visit(page,'Improve')
  const rows=list(page,'Cloud sessions')
  await expect(rows).toHaveText(['Claude#41 '+long+'No pull request yetStarted 18m ago','Codex#42 Say which row has no pricePull request 53Handed in 8m ago',
    'Claude#43 Round each total oncePull request 54Handed in 2h 5m ago','Antigravity#44 Close the fileNo pull request yetAsked 1m ago'])
  await expect(rows.locator('img')).toHaveCount(4)
  await expect(rows.nth(1).locator('img')).toHaveAttribute('data-brand','codex')
  await expect(rows.nth(1).locator('b')).toHaveAttribute('title','night-shift')
  await expect(rows.nth(1).getByRole('button',{name:'Pull request 53'})).toHaveAttribute('title','Copy '+pull+53)
  await expect(rows.nth(0).getByRole('button')).toHaveCount(0)
  for(const width of [1440,900,585]){
    await page.setViewportSize({width,height:900})
    const high=await rows.evaluateAll(all=>all.map(row=>row.getBoundingClientRect().height))
    expect(Math.max(...high)-Math.min(...high)).toBeLessThan(1)
    expect(await page.locator('main').evaluate(el=>el.scrollWidth-el.clientWidth)).toBeLessThan(3)
    await shot(page,'improve-sessions-'+width)
  }
})

test('the page names the last release and how many changes landed after it, or says that there is none',async({page})=>{
  const {as_of,pool_sha256}=calm.snapshot, commit='0123456789abcdef0123456789abcdef01234567'
  const improve={version:1,pool_sha256,as_of,paused:false,running:true,waiting:0,landed:3,refused:0,nothing:0,broke:0,overtaken:0,granted_units:3,lines:0,
    open:[],landings:[],refusals:[],workers:[],areas:[],delivery:{stage:'idle',commit,merged:2,released:commit,waits:['Say it once','Close the file'],last:{titles:['Read a list'],at:as_of-4*3600,released:true}}}
  const others:Record<string,unknown>={improve}
  await demo(page,others)
  await visit(page,'Improve')
  const released=field(page,'Released')
  await expect(released).toHaveText('0123456 4h 0m ago, 2 changes landed after it')
  await expect(released.locator('code')).toHaveAttribute('title',commit)
  await shot(page,'improve-release')
  const now=async(delivery:object)=>{others.improve={...improve,delivery};await page.reload();await visit(page,'Improve')}
  await now({...improve.delivery,waits:['Say it once'],then:'f'.repeat(40)})
  await expect(released).toHaveText('0123456 Running the release4h 0m ago, 1 change landed after it')
  await now({...improve.delivery,waits:[]})
  await expect(released).toHaveText('0123456 4h 0m ago, nothing landed after it')
  // What was merged since then was not released, so what waits is not all that came after it.
  await now({...improve.delivery,last:{...improve.delivery.last,released:false}})
  await expect(released).toHaveText('0123456')
  await now({...improve.delivery,released:undefined,last:undefined})
  await expect(released).toHaveText('Not released')
  await now({stage:'idle',merged:0})
  await expect(page.getByRole('region',{name:'Delivery'})).toContainText('No release yet. What landed waits on a branch of its own')
})

test('without a cloud session at work the page has no list of them',async({page})=>{
  await demo(page,{snapshot:{...calm.snapshot,queue:{...calm.snapshot.queue,away:[]}}})
  await visit(page,'Improve')
  await expect(page.getByRole('region',{name:'Delivery'})).toBeVisible()
  await expect(page.getByRole('region',{name:'Cloud sessions'})).toHaveCount(0)
})

test('a review after the landing says what is wrong, and what became of it',async({page,native})=>{
  createFleet(native.root)
  await native.trust()
  const row=(n:number,more={})=>({job:'improve-main-mean-'+n,area:'mean',angle:'defect',at:1700000000+n,state:'landed',title:'Change '+n,by:'ann',commit:String(n).repeat(40),...more})
  const fault='A list of one: It is counted twice.'
  record(native.root,[row(1,{judged_by:'bob',fault}),row(2,{judged_by:'bob',fault}),row(3,{judged_by:'bob',fault,why:'Nobody could repair it.'}),
    row(4,{judged_by:'bob',repairs:'improve-main-mean-1',title:'Count each once'}),row(5),row(6),row(7,{why:'No worker on another account could judge it.'}),
    row(8,{by:undefined,angle:'undo',repairs:'gone',why:'It has a fault that nobody could repair.'})],{faults:[4,2]})
  await native.load(page)
  await visit(page,'Improve')
  await expect(step(page,'In review')).toContainText(/^In review2.*1 fault to repair$/)
  await expect(page.getByRole('region',{name:'How it goes'})).toContainText('Reviews found 4 faults in what landed. Repaired or taken back so far: 2.')
  await expect(page.getByRole('region',{name:'Refused'})).toHaveCount(0)
  for(const [title,who,says] of [
    ['Change 1',/ann.*Fault found/,fault+' Count each once came after that.'],
    ['Change 2',/ann.*Fault found/,fault+' Its repair comes next.'],
    ['Change 3',/ann.*Fault found/,fault+' Nobody could repair it.'],
    ['Count each once',/ann.*Reviewed/,'The reviewer found nothing wrong with it.'],
    ['Change 5',/ann/,'Nobody else has read it yet.'],
    ['Change 7',/ann/,'No worker on another account could judge it.'],
    ['Change 8',/mean/,'It has a fault that nobody could repair.'],
  ] as const){
    const change=list(page,'Landed').filter({has:page.locator('b',{hasText:title})})
    await expect(change.locator('summary')).toContainText(who)
    await change.locator('summary').click()
    await expect(change.locator('p')).toHaveText(says)
  }
  // No worker wrote what takes a change back.
  await expect(list(page,'Landed',/Change 8/)).not.toContainText(/ann|Reviewed/)
  await shot(page,'improve-review')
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
  await expect(page.locator('.imHolds')).toContainText('The loop is not running, so nothing moves on.')
  await expect(page.getByRole('form',{name:'Start improving'})).toContainText('Agents may change 1 part of app')
  const row=list(page,'Landed').first()
  await expect(row).toContainText(landed.title)
  await expect(row).toContainText(landed.area)
  await expect(row).toContainText(new RegExp(`${landed.by}.*Reviewed.*Reviewed by ${landed.judged_by}`))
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
  // One hour has nothing to compare with, so there is no chart yet.
  await expect(page.getByRole('slider')).toHaveCount(0)
  await expect(page.getByRole('region',{name:'Delivery'})).toContainText('Add ship to improve.json')
  await expect(page.locator('.imDelivery')).toHaveCount(0)
  await expect(page.locator('.improve')).not.toContainText('spool/improve')
  await expect(page.getByRole('region',{name:'How it goes'})).toContainText('50% of all tries landed: 1 of 2. 1 was refused.')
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
  // Somebody who does not know the areas leaves it to an agent.
  await page.getByRole('combobox',{name:/^Area/}).selectOption('')
  await page.getByLabel('Idea').fill('Say sum in place of total.')
  await page.getByRole('button',{name:'Put this idea first'}).click()
  await expect(page.getByText('An agent finds first where it belongs.')).toBeVisible()
  expect(native.cli('improve','status').waiting).toBe(1)
})

test('an idea that is not sent yet stays while somebody looks at another page, and through a restart',async({page})=>{
  const {snapshot}=calm,idea='Say which line of the file is wrong'
  await demo(page,{...calm,improve:{version:1,pool_sha256:snapshot.pool_sha256,as_of:snapshot.as_of,paused:false,running:true,waiting:0,landed:0,refused:0,nothing:0,broke:0,overtaken:0,granted_units:0,lines:0,
    open:[],landings:[],refusals:[],workers:[],areas:[{id:'parser',landed:0,closed:0,resting:false}],delivery:{}}})
  await visit(page,'Improve')
  const box=page.getByRole('textbox',{name:'Idea'})
  await box.fill(idea)
  await page.getByRole('navigation',{name:'Factory'}).getByRole('button',{name:/^Live/}).click()
  await expect(box).toHaveCount(0)
  await visit(page,'Improve')
  await expect(box).toHaveValue(idea)
  // Spool restarts for its update while the page is not there.
  await page.getByRole('navigation',{name:'Factory'}).getByRole('button',{name:/^Live/}).click()
  await page.evaluate(()=>{
    const w=window as unknown as {stands?:unknown;__TAURI_INTERNALS__:{invoke:(command:string,frame:{request:{op:string;page?:unknown}})=>unknown}},real=w.__TAURI_INTERNALS__.invoke
    w.__TAURI_INTERNALS__.invoke=(command,frame)=>{if(frame.request.op==='restart')w.stands=frame.request.page;return real(command,frame)}
    dispatchEvent(new CustomEvent('spool-update',{detail:{answer:'',on:true,version:'0.1.0',latest:'0.2.0',notes:[],ready:'0.2.0',works:false,asks:false,agreed:false,failed:null,registered:true,computers:[]}}))
  })
  await page.getByRole('button',{name:'Restart now'}).click()
  const stands=()=>page.evaluate(()=>(window as unknown as {stands?:unknown}).stands)
  await expect.poll(stands).toBeTruthy()
  await page.addInitScript(stands=>{Object.assign(window,{spoolStood:stands})},await stands())
  // A restart opens a new page. The same address once more could count as a reload, which tells nothing.
  await page.goto('about:blank')
  await page.goto('/')
  await visit(page,'Improve')
  await expect(box).toHaveValue(idea)
})
