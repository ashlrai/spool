// What somebody wrote stays until it is sent, and what a page says is true for the moment at which it is read.
import type { Page } from '@playwright/test'
import { expect, test, visit } from './app'
import { calm, demo } from './demo'
import type { Job } from '../src/types'

const now=1_790_000_000,s=calm.snapshot,file='/work/workshop/pool.json'
const button=(page:Page,name:string|RegExp)=>page.getByRole('button',{name,exact:true})
const dialog=(page:Page)=>page.getByRole('dialog')
/** The page looks at the clock every ten seconds, and at the factory more often. */
const later={timeout:15_000}
const passed=s.queue.jobs.find(j=>j.status==='verified'&&j.candidate_sha256)!,working=s.queue.jobs.find(j=>j.status==='running'&&j.calling)!
const queue=(jobs:Job[],counts={})=>({...s,queue:{...s.queue,jobs,away:[],counts}})

test('what was typed to the agents of a job is still there when its window opens again, also once the job has ended',async({page})=>{
  const says:Record<string,unknown>={...calm}
  await demo(page,says)
  await visit(page,working.id)
  const box=dialog(page).getByLabel('Note to this job’s agents')
  await box.fill('Two customers read the old column name.')
  await page.keyboard.press('Escape')
  await expect(dialog(page)).toHaveCount(0)
  await visit(page,working.id)
  await expect(box).toHaveValue('Two customers read the old column name.')

  says.snapshot=queue([{...working,status:'failed',calling:undefined}])
  await expect(dialog(page)).toContainText('The job ended before this note went out.',later)
  await expect(box).toHaveCount(0)
  await expect(dialog(page)).toContainText('Two customers read the old column name.')
  await button(page,'Discard note').click()
  await expect(dialog(page)).not.toContainText('Two customers')
})

test('a note that went out after its window was closed is no draft in the next one',async({page})=>{
  const says:Record<string,unknown>={...calm}
  await demo(page,says)
  await visit(page,working.id)
  const box=dialog(page).getByLabel('Note to this job’s agents'),text='Two customers read the old column name.'
  let release=()=>{}
  const taken={job:working.id,open:true,remaining:4,max_bytes:2000,notes:[{id:1,at:now,text,state:'waiting',recipients:[]}]}
  says.note=new Promise(done=>{release=()=>done(taken)})
  await box.fill(text)
  await box.press('Enter')
  await page.keyboard.press('Escape')
  await expect(dialog(page)).toHaveCount(0)
  await visit(page,working.id)
  await expect(box).toHaveValue(text)
  release()
  await expect(box).toHaveValue('')
})

test('comments on a patch stay until it is sent back',async({page})=>{
  const says:Record<string,unknown>={...calm}
  await demo(page,says)
  const open=async()=>{
    await visit(page,passed.id)
    await dialog(page).getByRole('button',{name:'Patch',exact:true}).click()
  }
  const lines=dialog(page).getByRole('list',{name:'Notes on lines'}).getByRole('listitem'),all=dialog(page).getByLabel('Comment on this patch')
  await open()
  await dialog(page).getByRole('option',{name:/year \+= 2000/}).click()
  await dialog(page).getByLabel(/^Note on /).fill('Say what happens to 1999.')
  await page.keyboard.press('Enter')
  await expect(lines).toHaveCount(1)
  await all.fill('Name the function.')
  await page.keyboard.press('Escape')
  await open()
  await expect(lines).toContainText('Say what happens to 1999.')
  await expect(all).toHaveValue('Name the function.')

  says.revise={}
  await button(page,'Send back').click()
  await expect(dialog(page)).toHaveCount(0)
  await open()
  await expect(all).toHaveValue('')
  await expect(lines).toHaveCount(0)
})

test('a comment that somebody is still typing stays with its line',async({page})=>{
  await demo(page,{...calm})
  const open=async()=>{
    await visit(page,passed.id)
    await dialog(page).getByRole('button',{name:'Patch',exact:true}).click()
  }
  const line=(name:RegExp)=>dialog(page).getByRole('option',{name}),at=(n:number)=>dialog(page).getByLabel('Note on src/dates.py, line '+n,{exact:true})
  const lines=dialog(page).getByRole('list',{name:'Notes on lines'}).getByRole('listitem')
  await open()
  await line(/year \+= 2000/).click()
  await at(7).fill('Say what happens to 1999.')
  await page.keyboard.press('Escape')
  await expect(dialog(page)).toHaveCount(0)
  await open()
  await expect(at(7)).toHaveValue('Say what happens to 1999.')
  await expect(line(/year \+= 2000/)).toHaveAttribute('aria-selected','true')
  // Another line begins with nothing, and what was typed about this one joins the others.
  await line(/if year < 100/).click()
  await expect(at(6)).toHaveValue('')
  await expect(lines).toHaveText(['src/dates.py, line 7Say what happens to 1999.'])
  // So does what somebody leaves with a second press.
  await at(6).fill('Why 100?')
  await line(/if year < 100/).click()
  await expect(at(6)).toHaveCount(0)
  await expect(lines).toHaveText(['src/dates.py, line 7Say what happens to 1999.','src/dates.py, line 6Why 100?'])
})

test('what was written to the leader waits in its own factory',async({page})=>{
  const at=(name:string,c:string)=>({name,file:'/work/'+name+'/pool.json',token:c.repeat(64),access:{trusted:true,allIn:false,autoRefresh:false}})
  const says:Record<string,unknown>={...calm}
  await demo(page,says)
  const box=page.getByLabel('Message the leader'),rail=page.getByRole('navigation',{name:'Factory'}).getByRole('button',{name:'Switch factory'})
  const go=async(name:string)=>{
    // Which one is open is not known here, so a press on either opens it.
    says.openFactory=at(name,name==='website'?'c':'d')
    says.factories=['workshop','website'].map((name,i)=>({id:'f'+i,name,pool:'/work/'+name+'/pool.json',open:false,state:'resting',running:0,waiting:0,finished_at:null}))
    await rail.click()
    await page.getByRole('dialog',{name:'Switch factory'}).getByRole('button',{name:new RegExp('^'+name)}).click()
    await expect(rail).toContainText(name)
  }
  await box.fill('Move the release to Friday.')
  await go('website')
  await expect(box).toHaveValue('')
  await go('workshop')
  await expect(box).toHaveValue('Move the release to Friday.')

  // The engine opens no other factory while the leader answers. The page does not count on that.
  let refuse=()=>{}
  says.lead=new Promise((_,no)=>{refuse=()=>no(Error('The engine refused it.'))})
  await box.press('Enter')
  await expect(box).toHaveValue('')
  await go('website')
  await go('workshop')
  await expect(box).not.toBeEditable()
  refuse()
  await expect(box).toBeEditable()
  await expect(box).toHaveValue('Move the release to Friday.')
})

test('Home counts changes and no verdicts, and what it counts is in the list that it opens',async({page})=>{
  const job=(id:string,status:string,more:Partial<Job>={}):Job=>({...passed,id,run:'q-'+id,status,updated_at:now-600,...more})
  await demo(page,{...calm,snapshot:queue([job('improve-main-mean-1','verified'),job('judge-main-mean-2','verified'),job('export','failed',{pool_sha256:'9'.repeat(64)})],{verified:2})})
  const summary=page.locator('.summary'),rows=page.locator('table.jobs tbody tr')
  await expect(summary).toContainText('Verified1Failed1')
  await summary.getByRole('button',{name:'Failed'}).click()
  await expect(rows).toHaveText([/export/])
  await expect(page.getByLabel('Earlier jobs')).toBeChecked()
  await visit(page,'Home')
  await summary.getByRole('button',{name:'Verified'}).click()
  await expect(page.locator('.intro p')).toHaveText(['1 change passed',/Improve says what became of its own\.$/])
  await expect(rows).toHaveCount(1)
})

test('an account in the sidebar opens its own view of Usage, also from there',async({page})=>{
  // The view for Grok is only there on a Mac.
  const accounts=structuredClone(s.accounts!),duet=accounts.find(a=>a.id==='claude-duet')!
  Object.assign(duet,{state:'unread',fix:'offers',limits:[{id:'duet-week',name:'Weekly credit',state:'unread',tightest:true}]})
  await demo(page,{...calm,snapshot:{...s,accounts}})
  const views=page.getByRole('group',{name:'Usage views'}),row=page.getByRole('button',{name:/^Claude Duet, Weekly credit not read/})
  await visit(page,'Usage')
  for(let again=0;again<2;again++){
    await expect(views.getByRole('button',{name:'Allowances'})).toHaveAttribute('aria-pressed','true')
    await row.click()
    await expect(views.getByRole('button',{name:'Offers'})).toHaveAttribute('aria-pressed','true')
    await views.getByRole('button',{name:'Allowances'}).click()
  }
})

test('a code that links a chat is over after ten minutes',async({page})=>{
  const link=(code:string,expires_at:number)=>({service:'telegram',name:'spool_bot',link:'https://t.me/spool_bot',code,expires_at,qr:['1010','0101','1010','0101']})
  const says:Record<string,unknown>={...calm,chatLink:link('link ABC123',now+600),
    chatApps:{serving:true,services:[{service:'telegram',name:'spool_bot',link:'https://t.me/spool_bot',state:'ready',problem:null,linked:[]}]}}
  await demo(page,says)
  await button(page,'Phone').click()
  await dialog(page).getByRole('button',{name:'Chat apps'}).click()
  await dialog(page).getByRole('button',{name:/Telegram/}).click()
  await button(page,'Link my chat').click()
  await expect(dialog(page).getByLabel('Linking code')).toHaveText('link ABC123')
  await page.clock.setFixedTime((now+3600)*1000)
  await expect(dialog(page).getByRole('heading',{name:'That code has expired'})).toBeVisible(later)
  await expect(dialog(page)).not.toContainText('ABC123')
  says.chatLink=link('link DEF456',now+4200)
  await button(page,'Make a new code').click()
  await expect(dialog(page).getByLabel('Linking code')).toHaveText('link DEF456')
})

test('an agent with two calls is one agent at work',async({page})=>{
  const run=(job:string)=>({run:'q-'+job,job,status:'running',units:1,marks:[],calls:[{worker:'opus',role:'writer',step:1,start:now-300,end:null,elapsed_ms:null,notes:0,outcome:'working'}]})
  await demo(page,{...calm,activity:{as_of:now,since:0,runs:[run('one'),run('two')],unreadable:0,truncated:false,hands_stopped:false}})
  await visit(page,'Live')
  await expect(page.locator('.liveView .lead')).toHaveText('1 agent at work on 2 calls')
})

test('an answer of another day says its day',async({page})=>{
  const turn=(id:string,at:number)=>({id,message:id,answer:'Not yet.',at,action:null,writer:'opus',units:1,handoffs:0,status:'verified',resume:null})
  await demo(page,{...calm,history:{unreadable:0,turns:[turn('today',now-60),turn('three days ago',now-3*86400)]}})
  const times=page.locator('.turn .speaker time')
  await expect(times).toHaveCount(2)
  await expect(times.first()).toHaveText(/\b18\b.*:/)
  await expect(times.last()).toHaveText(/^\d+:\d+/)
})

test('a search says how much more there is',async({page})=>{
  await demo(page,{...calm,snapshot:queue(Array.from({length:65},(_,i)=>({...passed,id:'export-'+i,run:'q-export-'+i})))})
  await button(page,'Search and commands').click()
  await page.getByLabel('Search views, agents and jobs').fill('export-')
  await expect(dialog(page).getByRole('option')).toHaveCount(60)
  await expect(dialog(page)).toContainText('5 more. Type more of the name.')
})

test('a summary from another tool goes along for a day',async({page})=>{
  await page.addInitScript(([key,said])=>localStorage.setItem(key,said),['carried:'+file,JSON.stringify({tool:'Claude Code',text:'The release is on hold.',at:now-3600})])
  await demo(page,calm)
  await page.locator('.disclosure summary').click()
  await expect(page.getByText('The summary of your Claude Code chat goes along too.')).toBeVisible()
  await page.clock.setFixedTime((now+86400)*1000)
  await expect(page.getByText('The summary of your Claude Code chat goes along too.')).toHaveCount(0,later)
})
