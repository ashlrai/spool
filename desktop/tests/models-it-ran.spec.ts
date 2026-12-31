import { expect, test, visit } from './app'
import { calm, demo } from './demo'
import { inventory, matches } from '../src/inventory'
import { learnNames, modelOf, shared, workName, workOf } from '../src/model'
import type { ActivityCall, ActivityMark, ActivityRun, Job, Snapshot, Trace, TraceCall, Uses } from '../src/types'

// One agent of a made-up factory did some jobs with one level and some with another, and is set to a third by now.
const s=calm.snapshot as Snapshot,now=s.as_of
const is=(more:string):Omit<Uses,'from'>=>({words:'Gemini 4 Neon '+more,name:'Gemini 4 Neon',more,exact:true,mark:'gemini',model:'gemini-4-neon-'+more,effort:more,fast:false})
const high=is('high'),low=is('low'),set=is('medium')
const done=s.queue.jobs.find(j=>j.status==='verified')!
const job=(id:string,status:string,ago:number,more:Partial<Job>={}):Job=>({...done,id,run:'q-'+id,status,writer:'agy',updated_at:now-ago,uses:undefined,notes:undefined,...more})
const open=(uses?:Omit<Uses,'from'>)=>({calling:{workers:['agy'],role:'writer',step:1,at:now-60,...uses&&{uses:{agy:uses}}}})
const jobs=[job('count-rows','running',60,open(high)),job('count-columns','running',50,open(low)),
  // One from before Spool wrote down what a job ran with.
  job('sum-rows','verified',300,{uses:high}),job('sum-columns','verified',400,{uses:low}),job('sum-pages','verified',500)]
const agy={...s.workers.agy,uses:{...set,title:set.words,from:{effort:'command' as const}}}
const snapshot:Snapshot={...s,workers:{...s.workers,agy},queue:{...s.queue,jobs,away:[],counts:{running:2,verified:3}}}

const call=(start:number,took:number|null,uses?:string,more:Partial<ActivityCall>={}):ActivityCall=>({worker:'agy',role:'writer',step:1,start:now-start,end:took===null?null:now-start+took,
  elapsed_ms:took&&took*1000,notes:0,outcome:took===null?'working':'replied',uses,...more})
const run=(id:string,calls:ActivityCall[],marks:ActivityMark[]=[]):ActivityRun=>({run:'q-'+id,job:id,status:'verified',units:1,calls,marks})
const activity={as_of:now,since:now-3600,unreadable:0,truncated:false,hands_stopped:false,runs:[
  run('count-rows',[call(60,null,high.words)]),run('count-columns',[call(50,null,low.words)]),
  run('sum-rows',[call(900,400,high.words)],[{at:now-490,kind:'passed',step:1}]),run('sum-columns',[call(1500,400,low.words)],[{at:now-1090,kind:'passed',step:1}]),
  run('sum-pages',[call(2100,400)],[{at:now-1690,kind:'failed',step:1}]),
  // Here another agent went on, which had another level then too.
  run('sum-books',[call(2700,100,low.words,{outcome:'quota'}),call(2500,300,'Grok 4.7 high',{worker:'grok'})],[{at:now-2510,kind:'handoff',from:'agy',worker:'grok',step:1}]),
]}
const agents=['Gemini 4 Neon high','Gemini 4 Neon low'],never=set.words

test('a call and a job have the model that did them, and an older one only the family',()=>{
  learnNames(snapshot)
  const [first,second,third,fourth,old]=jobs
  expect([first,second,third,fourth].map(j=>workName('agy',workOf(j,'agy')))).toEqual([...agents,...agents])
  expect(workName('agy',workOf(old,'agy'))).toBe('Gemini 4 Neon')
  // An open call for which nobody picked another model follows its agent, so its level is known.
  expect(workName('agy',workOf({...first,...open()},'agy'))).toBe(never)
  expect(modelOf('agy',workOf({...first,...open()},'agy'))?.now).toBe(true)
  // A session picks its model where it runs, and of a job that another one wrote nothing is known.
  expect(workName('agy',workOf({...first,away:{id:1,title:'',status:''}},'agy'))).toBe('Gemini 4 Neon')
  expect(workName('agy',workOf({...third,writer:'grok'},'agy'))).toBe('Gemini 4 Neon')
  // Two agents that are set to the same go on being told apart, and one without a model has its own name.
  learnNames({...snapshot,workers:{...snapshot.workers,agy:{...agy,uses:{...agy.uses,...high,title:'Gemini 4 Neon high on studio'}},grok:{...s.workers.grok,uses:null}}})
  expect(workName('agy',{uses:high.words})).toBe('Gemini 4 Neon high on studio')
  expect(workName('agy',{uses:low.words})).toBe('Gemini 4 Neon low')
  expect(workName('grok',{})).toBe('Grok')
  learnNames(null)
})

test('what the names of several models have in common ends before they differ',()=>{
  expect(shared(['Gemini 4 Neon high'])).toBe('Gemini 4 Neon high')
  expect(shared(['Gemini 4 Neon high','Gemini 4 Neon low','Gemini 4 Neon'])).toBe('Gemini 4 Neon')
  expect(shared(['Opus 5.6 high, fast','Opus 5.6 high'])).toBe('Opus 5.6')
  expect(shared(['Opus 5.6 high','Sonnet 5.6 medium'])).toBe('')
})

test('the map asks for a model that an agent has for one call',()=>{
  learnNames(snapshot)
  const row=(s:Snapshot)=>inventory(s,null).find(r=>r.worker==='agy')!
  const words=(s:Snapshot)=>row(s).models?.map(m=>m.words)
  expect(words(snapshot)).toEqual(agents)
  for(const name of [...agents,never])expect(matches(row(snapshot),'"'+name+'"'),name).toBe(true)
  // At rest, or with a call that names none, it is the one it is set to.
  expect(words({...snapshot,queue:{...snapshot.queue,jobs:jobs.slice(2)}})).toEqual([never])
  expect(words({...snapshot,queue:{...snapshot.queue,jobs:[{...jobs[0],...open()},jobs[1]]}})).toEqual([never,agents[1]])
  learnNames(null)
})

test('Home and Queue name the model that each of two jobs of one agent ran with',async({page})=>{
  await demo(page,{snapshot,activity})
  const working=page.getByRole('region',{name:'Working now'}).getByRole('listitem'),recent=page.getByRole('table',{name:'Recent work'}).getByRole('row')
  await expect(working.filter({hasText:'count-rows'}).locator('.modelLine')).toHaveText('Gemini 4 Neon high')
  await expect(working.filter({hasText:'count-columns'}).locator('.modelLine')).toHaveText('Gemini 4 Neon low')
  await expect(working.getByRole('button',{name:/^Gemini 4 Neon low, count-columns, writes/})).toBeVisible()
  // The bead on the loop says the same.
  const loop=page.getByRole('group',{name:'Agents at work'})
  await expect(loop.getByRole('button',{name:/\(Gemini 4 Neon high\), count-rows\. /})).toBeVisible()
  await expect(loop.getByRole('button',{name:/\(Gemini 4 Neon low\), count-columns\. /})).toBeVisible()
  await expect(recent.filter({hasText:'sum-rows'})).toContainText('Gemini 4 Neon high')
  await expect(recent.filter({hasText:'sum-columns'})).toContainText('Gemini 4 Neon low')
  // Without a model in its record a job goes by its agent alone.
  await expect(recent.filter({hasText:'sum-pages'})).toContainText('Antigravity')
  // A line stays a line.
  expect(new Set(await recent.evaluateAll(all=>all.map(r=>Math.round(r.getBoundingClientRect().height)))).size).toBe(1)
  await visit(page,'Queue')
  const row=(table:string,id:string)=>page.getByRole('table',{name:table}).getByRole('row').filter({hasText:id})
  await expect(row('Working now','count-rows')).toContainText('Gemini 4 Neon high')
  await expect(row('Working now','count-columns')).toContainText('Gemini 4 Neon low')
  await expect(row('Done','sum-rows')).toContainText('Gemini 4 Neon high')
  await expect(row('Done','sum-columns')).toContainText('Gemini 4 Neon low')
  await expect(page.locator('main')).not.toContainText(never)
})

test('the fleet map has a card for each model that an agent calls now',async({page})=>{
  await demo(page,{snapshot,activity})
  const map=page.getByRole('group',{name:/^Fleet map/}),card=(name:string)=>map.getByRole('button',{name:new RegExp('^'+name+', used by 1 agent')})
  for(const name of agents)await expect(card(name)).toHaveCount(1)
  await expect(card(never)).toHaveCount(0)
  await expect(card(agents[1])).toHaveText('Gemini 4 Neonlow')
  // It tells which model that is, and not where the level of its agent comes from.
  await expect(card(agents[1])).toHaveAttribute('title','Gemini 4 Neon\nlow\ngemini-4-neon-low')
  // Its thread goes on to both. Each part begins with a move.
  const path=await map.locator('g[data-thread=antigravity] .tpLive').first().getAttribute('d')
  expect(path!.match(/M/g)).toHaveLength(2)
})

test('Live names the model of each call, and a lane what its calls have in common',async({page})=>{
  await demo(page,{snapshot,activity})
  await visit(page,'Live')
  const calls=page.locator('.lanePlot').getByRole('button'),story=page.locator('.story li')
  await expect(page.locator('.laneNames>div').filter({hasText:'Gemini'})).toHaveText('Gemini 4 Neon')
  await expect(page.locator('.laneNames>div').filter({hasText:'Grok'})).toHaveText('Grok 4.7 high')
  for(const name of ['Gemini 4 Neon high, count-rows, Working now','Gemini 4 Neon low, count-columns, Working now','Gemini 4 Neon high, sum-rows, Passed the checks',
    'Gemini 4 Neon low, sum-columns, Passed the checks','Gemini 4 Neon, sum-pages, Failed the checks'])await expect(calls.and(page.getByRole('button',{name,exact:true}))).toHaveCount(1)
  const now=page.locator('.laneNow').getByRole('button')
  await expect(now.and(page.getByRole('button',{name:/^Gemini 4 Neon high, count-rows, /}))).toHaveCount(1)
  await expect(now.and(page.getByRole('button',{name:/^Gemini 4 Neon low, count-columns, /}))).toHaveCount(1)
  // What happened, the latest first, each with who did it.
  await expect(story.locator('.storyWho')).toHaveText(['Gemini 4 Neon high','Gemini 4 Neon low','Gemini 4 Neon','Grok 4.7 high','Grok 4.7 high','Gemini 4 Neon low'])
  await expect(story.nth(4)).toContainText('Moved from Gemini 4 Neon low')
  await expect(page.locator('main')).not.toContainText(never)
})

test('the trace of a job names the model of each of its calls',async({page})=>{
  const steps=(c:ActivityCall):TraceCall=>({...c,steps:[],truncated:false})
  const trace:Trace[]=[high,low].flatMap((uses,i)=>{
    const c=call(900-i*400,300,uses.words,{step:i+1})
    return [{event:'dispatch',at:c.start,seq:i*2,run:'q-sum-rows',detail:{step:i+1,workers:['agy']},calls:[steps(c)]},
      {event:'check',at:c.end!+5,seq:i*2+1,run:'q-sum-rows',detail:{step:i+1,passed:i===1}}]
  })
  await demo(page,{snapshot,activity,trace})
  await visit(page,'sum-rows')
  const dialog=page.getByRole('dialog')
  await expect(dialog.locator('.jobMeta')).toContainText('Gemini 4 Neon high')
  await dialog.getByRole('button',{name:'Trace'}).click()
  await expect(dialog.locator('.traceCall>summary .inlineName')).toHaveText(agents)
  // The record has the newest event first.
  await dialog.locator('.record>summary').click()
  await expect(dialog.locator('.events .resourceNames')).toHaveText([agents[1],agents[0]])
})

test('Improve names the model that made a change and the one that judged it',async({page})=>{
  const change=(id:string,more={})=>({job:id,area:'app',angle:'tests',at:now-600,state:'landed',title:'Change of '+id,by:'agy',...more})
  const improve={version:1,pool_sha256:s.pool_sha256,as_of:now,paused:false,running:true,waiting:0,landed:3,refused:0,nothing:0,broke:0,overtaken:0,granted_units:3,lines:3,open:[],refusals:[],areas:[],delivery:{},
    workers:[{id:'agy',landed:3,closed:4}],landings:[change('sum-rows',{judge:'sum-columns',judged_by:'agy'}),change('sum-columns',{judge:'sum-rows',judged_by:'agy'}),change('gone-from-the-queue')]}
  await demo(page,{snapshot,activity,improve})
  await visit(page,'Improve')
  const row=(id:string)=>page.getByRole('region',{name:'Landed',exact:true}).getByRole('listitem').filter({hasText:'Change of '+id})
  await expect(row('sum-rows').locator('.inlineName')).toHaveText(agents)
  await expect(row('sum-columns').locator('.inlineName')).toHaveText([agents[1],agents[0]])
  await expect(row('gone-from-the-queue').locator('.inlineName')).toHaveText('Gemini 4 Neon')
  // What it did in all that time is not the work of one model.
  await expect(page.locator('.imRates .inlineName')).toHaveText('Antigravity')
  await expect(page.locator('main')).not.toContainText(never)
})

test('Analytics has what an agent did over days under its own name, not under the model it has now',async({page})=>{
  await demo(page,{snapshot,activity})
  await visit(page,'Analytics')
  const row=page.getByRole('table',{name:'Workers',exact:true}).getByRole('row').filter({hasText:'Antigravity'})
  await expect(row.locator('.inlineName')).toHaveText('Antigravity')
  await expect(row.locator('.inlineName')).toHaveAttribute('title','Antigravity\nWorks with '+never+' now')
  await expect(page.locator('main')).not.toContainText(never)
})
