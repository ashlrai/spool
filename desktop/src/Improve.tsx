import { useMemo, useState, type FormEvent, type ReactNode } from 'react'
import { ChevronRight, Copy } from 'lucide-react'
import { NeedAccess } from './Benefit'
import { useDraft, useLasting } from './lasting'
import { Bars, type Bar } from './Bars'
import { Brand } from './brands'
import { count, duration, elapsed, formatNum, ownName, pretty, workName, workOf } from './model'
import { Phrase } from './Reading'
import type { Issue, Operation, Work } from './types'
import { useReport, type Report } from './useReport'
import type { App } from './useSpool'
import { Empty, MetricBar, OwnLabel, Spin, useMore, WorkerLabel } from './ui'
import './improve.css'

type Change={job:string;area:string;angle:string;at:number;state:string;queue_status?:string;title?:string;why?:string;by?:string;judge?:string;judged_by?:string;commit?:string;fault?:string;repairs?:string}
type Area={id:string;landed:number;closed:number;resting:boolean;missing?:string|null;failing?:string|null}
type Worker={id:string;landed:number;closed:number}
type Delivery={stage?:string;commit?:string;number?:number;url?:string;why?:string;merged?:number;then?:string;due?:string[];released?:string;waits?:string[];last?:{titles:string[];at:number;released?:boolean}}
type Issues={why?:string|null;open:Issue[]}
type ContextBlock={job:string;area:string;why:string;guidance:string;observed_at:number}
type Program={repo:string;aim:string;areas:number;find_areas:boolean;budget:number;why?:string|null}
type Drafted={status:string;note?:string;left_out:{why:string;files:string[];more?:number}[]}
type Loop=Report&{
  as_of:number;paused:boolean;running:boolean;waiting:number;noted?:string|null;branch?:string|null
  landed:number;refused:number;nothing:number;broke:number;overtaken:number;taken_back?:number;granted_units:number;lines:number
  unread?:{changes:number};faults?:{found:number;repaired:number;open:number}
  open:Change[];landings:Change[];refusals:Change[];workers:Worker[];areas:Area[];delivery:Delivery;issues?:Issues|null;ideas?:{of:string;text:string;status:string}[];trouble?:string|null;program?:Program|null;drafted?:Drafted|null;blocked_context?:ContextBlock[]|null
  dependency_repairs?:{now?:string;since?:number;waiting?:number}
}

/** Each part of the way, and what happens there. */
const steps:[string,string,string][]=[
  ['writing','Being written','One agent makes a small change and a test that proves it.'],
  ['landing','Being checked','Every check of the project runs with it.'],
]
const RUN='spool improve run improve.json --for-seconds 21600'
const GUIDE='https://github.com/ashlrai/spool/blob/main/docs/improve.md'

function areaOk(value:string,known:string[]){
  // An agent finds the area of an idea without one.
  if(!value)return true
  if(known.length)return known.includes(value)
  return value.length>0&&value.length<=32&&!value.startsWith('-')&&/^[\w-]+$/.test(value)
}
const tries=(row:Loop)=>row.landed+row.refused+row.nothing+row.broke+row.overtaken
function started(row:Loop){
  return row.paused||row.waiting>0||row.open.length>0||row.areas.length>0||tries(row)>0||row.granted_units>0
}
function when(at:number){return new Date(at*1000).toISOString()}
/** A pull request as a link, for `Phrase`. */
const pullLink=(url:string)=>'[Pull request '+url.split('/').pop()+']('+url+')'

/** What landed, without the commits that take a change back. */
const own=(row:Loop)=>row.landings.filter(item=>item.angle!=='undo')
/** What landed today and yesterday where the reader is. The record keeps only the newest changes. */
function lately(row:Loop,now:number):[number,string,string]{
  const day=new Date(now*1000);day.setHours(0,0,0,0)
  const today=day.getTime()/1000;day.setDate(day.getDate()-1)
  const before=day.getTime()/1000, {landed}=row, times=own(row).map(item=>item.at), kept=landed>times.length?Math.min(...times):0
  const here=times.filter(at=>at>=today).length, there=kept>=before?0:times.filter(at=>at>=before&&at<today).length
  const says=(there?'Yesterday it was '+formatNum(there)+'. ':'')+(landed>here+there?count(landed,'change')+' landed so far. ':'')
  if(here)return [here,(kept>=today?'At least ':'')+count(here,'change')+' landed today',says]
  return [0,there?'Nothing landed today':landed?'Nothing landed today or yesterday':'Nothing has landed yet',says]
}
/** How all tries ended so far. */
function ends(row:Loop){
  const all=tries(row), list=([[row.refused,row.refused===1?'was refused':'were refused'],[row.nothing,row.nothing===1?'failed its own test':'failed their own test'],
    [row.broke,'broke another check'],[row.overtaken,(row.overtaken===1?'was':'were')+' overtaken by another change or a new pool']] as [number,string][]).filter(([n])=>n>0).map(([n,text])=>formatNum(n)+' '+text)
  const last=list.pop(), {found,repaired}=row.faults??{found:0,repaired:0}
  return Math.round(row.landed*100/all)+'% of all tries landed: '+formatNum(row.landed)+' of '+formatNum(all)+'.'+(last?' '+(list.length?list.join(', ')+' and ':'')+last+'.':'')
    +(found?' Reviews found '+count(found,'fault')+' in what landed. Repaired or taken back so far: '+formatNum(repaired+(row.taken_back??0))+'.':'')
}
/** One bar for each hour, or for each day once there are more than two. An empty one shows a pause. */
function barsOf(rows:Change[]){
  const times=rows.map(row=>row.at)
  const first=new Date(Math.min(...times)*1000), last=Math.max(...times)*1000
  const hours=last-first.getTime()<2*864e5, bars:Bar[]=[]
  if(hours)first.setMinutes(0,0,0);else first.setHours(0,0,0,0)
  for(const at=first;at.getTime()<=last;){
    const start=at.getTime()/1000
    const day=at.toLocaleDateString(undefined,{month:'short',day:'numeric'}), hour=at.toLocaleTimeString(undefined,{hour:'numeric'})
    if(hours)at.setHours(at.getHours()+1);else at.setDate(at.getDate()+1)
    const value=times.filter(time=>time>=start&&time<at.getTime()/1000).length
    bars.push({at:hours?day+', '+hour:day,tick:hours?hour:day,value,says:[formatNum(value)+' landed']})
  }
  return bars.slice(-60)
}

/** The way of a change, and what is on it now. */
function Flow({row,today}:{row:Loop;today:number}){
  const {waits}=row.delivery, first=row.open.filter(item=>item.state==='judging').length, reads=first+(row.unread?.changes??0), wrong=row.faults?.open
  return <ol className="imFlow" aria-label="The way of a change">
    {steps.map(([state,label,says])=>{
      const areas=row.open.filter(item=>item.state===state&&item.queue_status!=='blocked').map(item=>item.area)
      return <li key={state} className={areas.length?'now':''} title={says}><h2>{label}</h2><b>{areas.length}</b>
        {areas.length>0&&<small title={areas.join(', ')}>{areas.slice(0,3).join(', ')}{areas.length>3&&' and '+(areas.length-3)+' more'}</small>}</li>})}
    <li className={today?'done':''} title="It is a commit of its own, and the next change builds on it."><h2>Landed today</h2><b>{today}</b>
      {!!waits?.length&&<small>{waits.length} {waits.length===1?'waits':'wait'} to go out</small>}</li>
    <li className={reads?'now':''} title="An agent on another account reads it. What is wrong with it is repaired next."><h2>In review</h2><b>{reads}</b>
      {first>0&&<small>{formatNum(first)} of them before landing</small>}
      {!!wrong&&<small>{count(wrong,'fault')} to repair</small>}</li>
  </ol>
}
/** Who works on which issue on a maker's own computers. One that handed in still looks after its pull request. */
function Sessions({app}:{app:App}){
  const rows=(app.snapshot?.queue.away??[]).flatMap(job=>job.away&&['running','uncertain'].includes(job.status)?[{...job,issue:job.away}]:[])
  if(!rows.length)return null
  return <section aria-label="Cloud sessions"><div className="sectionHead"><h2>Cloud sessions</h2><span className="secondary">{rows.length}</span></div>
    <p className="caption">Each works on one issue, on a computer of its maker.</p>
    <ul className="imList imSessions">{rows.map(({id,status,writer,calling,updated_at,issue})=>{
      // A worker can have any name. Its target says whose session it is.
      const at=calling?.at??updated_at, provider=writer&&app.snapshot!.workers[writer]?.target?.provider
      return <li key={id}><b title={writer?workName(writer,{}):undefined}>{provider?<span className="inlineName"><Brand id={provider} size={20}/><span>{pretty(ownName(provider))}</span></span>:<WorkerLabel id={writer} work={{}}/>}</b>
        <span title={issue.title}>{'#'+issue.id+' '+issue.title}</span>
        <span className="secondary">{issue.pull?<Phrase app={app} text={pullLink(issue.pull)}/>:'No pull request yet'}</span>
        <time dateTime={when(at)}>{(calling?'Started ':status==='uncertain'?'Asked ':'Handed in ')+elapsed(at,app.now).toLowerCase()}</time></li>
    })}</ul>
  </section>
}
/** Why it does not go on by itself, and what to do about that. */
function Holds({row,link,app}:{row:Loop;link:ReactNode;app:App}){
  const {stage,why}=row.delivery, stuck=stage==='failing'||stage==='closed'||(why&&stage!=='checking')
  const blocked=row.blocked_context?.[0]
  const able=row.areas.filter(area=>!area.missing&&!area.failing), red=row.areas.filter(area=>area.failing).length
  const {now:repairs,since=0,waiting:untried=0}=row.dependency_repairs??{}
  const generic=row.open.filter(item=>item.queue_status==='blocked'&&!row.blocked_context?.some(context=>context.job===item.job))
  return <div className="imHolds" role="status">
    {generic.length>0&&<p className="hint warn"><strong>{count(generic.length,'request')} waiting for an eligible route.</strong> No worker has begun {generic.length===1?'it':'them'}. See the queue for the latest reason.</p>}
    {blocked&&<p className="hint warn"><strong>{blocked.area}</strong> waits. Last queue receipt for <code>{blocked.job}</code>: {blocked.why} {blocked.guidance}{(row.blocked_context?.length??0)>1&&<> {row.blocked_context!.length-1} more oversized requests wait.</>}</p>}
    {row.trouble&&<p className="hint warn">{row.trouble}. Run <code>spool check</code> in the project to see why. Spool tries again every five minutes.</p>}
    {stuck&&<p className="hint warn">Nothing goes out to GitHub for now. {why?why.replace(/^./,c=>c.toUpperCase()).replace(/\.?$/,'. '):''}{stage==='failing'?<>The next request asks for a repair, which goes on top of {link||'the same pull request'}.</>
      :stage==='closed'?'The next change that lands opens a new pull request with all of them.':'Spool tries again every five minutes.'}</p>}
    {repairs&&<p className="hint">Dependency repairs are being tested: {repairs}, for {duration(app.now-since)}. Everything else in the loop waits until they are done.</p>}
    {untried>0&&<p className="hint">{untried===1?'1 dependency repair has':formatNum(untried)+' dependency repairs have'} not been tested yet, because the last pass had no time for more. They come first now.</p>}
    {row.paused&&row.running&&<p className="hint">Work already out still finishes, and what was accepted still lands. Nothing new is asked for until you continue.</p>}
    {!row.running&&<p className="hint">{row.waiting>0&&(row.waiting===1?'1 idea waits. ':row.waiting+' ideas wait. ')}The loop is not running, so nothing moves on. {row.program?row.paused&&'Continue first, then start it.':<>{row.paused?'Continue first, then run':'Run'} this beside improve.json: <code>{RUN}</code> <button type="button" className="link" onClick={()=>void app.copy(RUN)}>Copy</button></>}</p>}
    {red>0&&<p className="hint warn"><strong>The tests of {count(red,'area')} fail without a change.</strong> Until they pass, no agent is asked for anything there, and an idea waits too.</p>}
    {row.running&&!row.open.length&&!row.paused&&row.areas.length>0&&row.areas.every(area=>area.resting)&&(able.length
      ?<p className="hint">Every {able.length<row.areas.length&&'other '}area rests, because no question found anything new. An area wakes up when its files change or you send an idea.</p>
      :!red&&<p className="hint warn">Every area waits for a file that the project does not have.</p>)}
  </div>
}

/** Choose a project, and then start. Nothing runs and nothing is spent before the second step. */
function Begin({row,app,acting,mutate}:{row:Loop;app:App;acting:boolean;mutate:(op:Operation,done:(row:Loop)=>void)=>Promise<void>}){
  const [aim,setAim]=useDraft(app.session?.file,'improve.aim')
  const [time,setTime]=useState('28800')
  const [drafted,setDrafted]=useState<Drafted|null>() // The next look at the record no longer says it.
  const {program}=row, untested=drafted?.left_out.reduce((sum,{files,more=0})=>sum+files.length+more,0)??0
  if(!program)return <form className="imForm" aria-label="Choose a project" onSubmit={event=>{event.preventDefault();void mutate({op:'improveDraft',aim:aim.trim()},row=>setDrafted(row.drafted))}}>
    <label className="imField"><span>What matters in the project, in your words</span>
      <textarea value={aim} maxLength={2000} onChange={event=>setAim(()=>event.target.value)}/></label>
    <div><button className="btn primary" disabled={acting}>Choose a project</button></div>
    {drafted?.note&&<p className="caption warnText" role="status">{drafted.note}</p>}
  </form>
  const left=Math.max(0,program.budget-row.granted_units), name=program.repo.split(/[\\/]/).filter(Boolean).pop()
  return <form className="imForm" aria-label="Start improving" onSubmit={event=>{event.preventDefault();void mutate({op:'improveStart',seconds:time==='keep'?0:Number(time),keep:time==='keep'},()=>setDrafted(null))}}>
    <p className="caption">Agents may change {program.find_areas?'every part with a test of its own':count(program.areas,'part')} of <b title={program.repo}>{name}</b>, as improve.json says, and spend {count(left,'more call')}. What passes waits on a branch of its own.
      {untested>0&&' '+count(untested,'file')+' stayed out, most of them because they have no test of their own.'}</p>
    {program.why?<p className="caption warnText">It cannot start yet: {program.why}</p>:<>
      <label className="imField"><span>How long</span><select value={time} onChange={event=>setTime(event.target.value)}>
        <option value={3600}>For 1 hour</option><option value={14400}>For 4 hours</option><option value={28800}>For 8 hours</option>
        <option value={86400}>For 24 hours</option><option value="keep">Until I stop it</option></select></label>
      {!left&&<p className="caption warnText">Its budget is used up. Raise budget in improve.json to go on.</p>}
      <div><button className="btn primary" disabled={acting||row.paused||!left}>Start improving</button></div></>}
  </form>
}

function Rates({label,says,rows,workers=false}:{label:string;says:string;rows:(Worker&{missing?:string|null;failing?:string|null})[];workers?:boolean}){
  const [shown,more]=useMore(12,60)
  return <section aria-label={label}><div className="sectionHead"><h2>{label}</h2><span className="secondary">Landed of tried</span></div>
    <p className="caption">{rows.length?says:'No agent has finished a change yet.'}</p>
    <ul className="imRates">{rows.slice(0,shown).map(({id,landed,closed,missing,failing})=><li key={id}>
      {workers?<OwnLabel id={id}/>:<span title={id}>{id}</span>}
      {closed?<><MetricBar value={landed*100/closed}/><b>{landed} of {closed}</b></>:<b className="secondary">None yet</b>}
      {missing&&<small>Waits for {missing}, which the project does not have</small>}
      {failing&&<small>Waits until its tests pass without a change</small>}
    </li>)}</ul>{more(rows.length)}
  </section>
}
function Commit({value}:{value?:string}){
  return value?<code title={value}>{value.slice(0,7)}</code>:<span className="secondary">None</span>
}
/** What became of the review of a change that landed. */
function review(row:Change,rows:Change[]){
  if(!row.fault)return row.why||(row.judged_by?'The reviewer found nothing wrong with it.':'Nobody else has read it yet.')
  const by=rows.find(other=>other.repairs===row.job)
  return row.fault+(by?' '+(by.title||by.job)+' came after that.':row.why?' '+row.why:' Its repair comes next.')
}
/** The newest first. The words of the reviewer are one click away. */
function Changes({label,says,rows,now,work,refused=false}:{label:string;says:string;rows:Change[];now:number;work:(job:string|undefined,id:string)=>Work;refused?:boolean}){
  const [shown,more]=useMore(refused?4:8,40)
  const list=[...rows].sort((a,b)=>b.at-a.at).slice(0,shown)
  return <section aria-label={label}><div className="sectionHead"><h2>{label}</h2></div>
    <p className="caption">{says}</p>
    {list.length>0&&<ul className="imList">{list.map(row=><li key={row.job}><details>
      <summary><ChevronRight size={16}/><b title={row.title||row.job}>{row.title||row.job}</b><span title={row.area}>{row.area}</span>
        <span>{row.by&&<WorkerLabel id={row.by} work={work(row.job,row.by)}/>}</span><span className={row.fault?'warnText':undefined}>{!refused&&(row.fault?'Fault found':row.judged_by?'Reviewed':'')}</span>
        <time dateTime={when(row.at)}>{elapsed(row.at,now)}</time></summary>
      <p>{refused?row.why||'No reason recorded':review(row,rows)}</p>
      <small>{row.judged_by&&<>{refused?'Refused by':row.fault?'Fault found by':'Reviewed by'} <WorkerLabel id={row.judged_by} work={work(row.judge,row.judged_by)}/></>}{row.commit&&<Commit value={row.commit}/>}</small></details>
    </li>)}</ul>}{more(rows.length)}
  </section>
}
/** From the branch to a release, once the loop may go that far. */
function Delivery({delivery:d,link,now}:{delivery:Delivery;link:ReactNode;now:number}){
  const {waits,last}=d, sent=!!link||!!d.merged||!!waits
  const checks=d.stage==='checking'?d.why||'Running':d.stage==='failing'?d.why||'Failed':d.stage==='closed'?'Closed':d.merged?'Passed':'Not started'
  return <section aria-label="Delivery"><div className="sectionHead"><h2>Delivery</h2></div>
    {sent?<><p className="caption">{waits&&(waits.length?count(waits.length,'change')+(waits.length===1?' waits':' wait')+' to go out.':'Nothing waits to go out.')}
        {last&&last.titles.length>0&&' The last '+last.titles.length+' went out '+elapsed(last.at,now).toLowerCase()+'.'}</p>
      <dl className="imDelivery">
        <div className={link?'done':''}><dt>Pull request</dt><dd>{link||'None yet'}</dd></div>
        <div className={d.stage==='failing'?'bad':d.stage==='checking'?'now':d.merged?'done':''}><dt>Checks</dt><dd>{checks}</dd></div>
        <div className={d.merged?'done':''}><dt>Merged</dt><dd>{d.merged?<>{count(d.merged,'pull request')} {d.commit&&<Commit value={d.commit}/>}</>:'Not merged'}</dd></div>
        <div className={d.then||d.due?'now':d.released?'done':''}><dt>Released</dt><dd>{d.released?<Commit value={d.released}/>:!d.then&&!d.due&&'Not released'} {d.then?'Running the release':d.due&&'The next one waits for a review'}
          {d.released&&last?.released&&waits&&<small>{elapsed(last.at,now)}, {waits.length?count(waits.length,'change'):'nothing'} landed after it</small>}</dd></div>
      </dl></>:<p className="caption">No release yet. What landed waits on a branch of its own until you merge it. Add <code>ship</code> to improve.json, and Spool opens a pull request, merges it when its checks pass and runs your release.</p>}
  </section>
}

export function Improve({app}:{app:App}){
  const trusted=!!app.session?.access.trusted
  const report=useReport<Loop>(app,trusted?{op:'improve'}:null,4000)
  const [fresh,setFresh]=useState<Loop|null>(null)
  const [area,setArea]=useLasting('improve.area','')
  const [text,setText]=useDraft(app.session?.file,'improve.text')
  const [note,setNote]=useState('')
  const [formError,setFormError]=useState('')
  const [acting,setActing]=useState(false)
  const hash=app.snapshot?.pool_sha256
  // The loop writes down who made and who judged a change. The queue knows with which model.
  const jobs=useMemo(()=>new Map(app.snapshot?.queue.jobs.map(j=>[j.id,j])),[app.snapshot])
  const work=(job:string|undefined,id:string)=>{const j=jobs.get(job??'');return j?workOf(j,id):{}}
  const live=report.data
  const shown=fresh&&fresh.pool_sha256===hash&&(!live||fresh.as_of>=live.as_of)?fresh:live
  async function mutate(op:Operation,done?:(row:Loop)=>void){
    setActing(true);setFormError('')
    try{
      const row=await app.call<Loop|null>(op)
      if(!row)return // Nobody chose a project.
      if(row.pool_sha256!==hash)throw Error('Factory changed. Reopen its pool before continuing.')
      setFresh(row);done?.(row)
    }catch(err){setFormError(err instanceof Error?err.message:String(err))}
    finally{setActing(false)}
  }
  if(!trusted)return <div className="view improve"><h1>Improve</h1>
    <NeedAccess app={app}>Review this factory before sending it an idea or pausing the loop.</NeedAccess></div>
  const ids=shown?.areas.map(item=>item.id)??[]
  const chosen=!ids.length||ids.includes(area)?area:''
  const ready=!!shown&&areaOk(chosen,ids)&&[...text.trim()].length>3
  function send(event:FormEvent){
    event.preventDefault()
    if(!ready||acting)return
    void mutate({op:'improveIdea',area:chosen,text:text.trim()},row=>{setText(now=>now===text?'':now);setNote(row.noted?'It goes first for '+row.noted+'.':'An agent finds first where it belongs.')})
  }
  const url=shown?.delivery.url, link=url&&<Phrase app={app} text={'['+(shown.delivery.number?'pull request '+shown.delivery.number:url)+']('+url+')'}/>
  const going=!!shown&&started(shown), [today,lead,says]=shown?lately(shown,app.now):[0,'',''], bars=shown&&own(shown).length?barsOf(own(shown)):[]
  return <div className="view improve">
    <h1>Improve</h1>
    {going&&<div className="intro"><div><p className="lead">{lead}</p>
      <p>{says}{shown.paused?'Paused now.':shown.running?'Agents go on by themselves, one small change at a time.':'Not running now.'}</p></div>
      <button type="button" className="btn" aria-pressed={shown.paused} disabled={acting} onClick={()=>void mutate({op:'improveHold',paused:!shown.paused})}>{shown.paused?'Continue':'Pause'}</button></div>}
    {report.error&&<div className="errorBox" role="alert">{report.error} Run spool improve status. If the record is damaged, move .spool/improve aside and start again.</div>}
    {formError&&<div className="errorBox" role="alert">{formError}</div>}
    {!shown?!report.error&&<Spin text="Reading the improvement record."/>:!going?<><Empty title={shown.program?'Ready to begin':'Nothing improves this project yet'}
      body={shown.program?'Nothing has started yet, and nothing was spent.':'Choose a project with tests. Spool writes down which parts of it agents may change, and starts nothing yet.'}>
      <button className="btn" onClick={()=>app.copy(GUIDE)}><Copy size={16}/>Copy link to an example</button></Empty>
      <Begin row={shown} app={app} acting={acting} mutate={mutate}/></>:<>
      <Holds row={shown} link={link} app={app}/>
      {!shown.running&&shown.program&&<Begin row={shown} app={app} acting={acting} mutate={mutate}/>}
      <Flow row={shown} today={today}/>
      <Sessions app={app}/>
      <Delivery delivery={shown.delivery} link={link} now={app.now}/>
      <Changes label="Landed" says={shown.landings.length?'Open one to read what its review said.':'What passes every check lands here.'} rows={shown.landings} now={app.now} work={work}/>
      {tries(shown)>0&&<section aria-label="How it goes"><div className="sectionHead"><h2>How it goes</h2></div>
        <p className="caption">{ends(shown)}{shown.lines!==0&&' What landed '+(shown.lines>0?'added ':'removed ')+count(Math.abs(shown.lines),'line')+' of code.'}</p>
        {bars.length>1&&<Bars name="Landed changes over time" bars={bars}/>}</section>}
      {shown.refusals.length>0&&<Changes label="Refused" says="The reason goes into the next request, so that the same idea does not come back." rows={shown.refusals} now={app.now} work={work} refused/>}
      {!!shown.ideas?.length&&<section aria-label="Ideas"><div className="sectionHead"><h2>Ideas</h2><span className="secondary">{shown.ideas.length}</span></div>
        <ul className="imList imIssues">{shown.ideas.map(idea=><li key={idea.of}><details>
          <summary><ChevronRight size={16}/><b title={idea.text}>{idea.text}</b><span title={idea.status}>{idea.status}</span></summary>
          <p>{idea.text}</p><p>{idea.status}</p>
        </details></li>)}</ul></section>}
      {shown.issues&&<section aria-label="Issues"><div className="sectionHead"><h2>Issues</h2><span className="secondary">{shown.issues.open.length}</span></div>
        {shown.issues.why&&<p className="caption warnText">{shown.issues.why}</p>}
        {shown.issues.open.length>0&&<ul className="imList imIssues">{shown.issues.open.map(item=><li key={item.id}><details>
          <summary><ChevronRight size={16}/><b title={item.title}>{item.title}</b><span title={item.status}>{item.status}</span>
            <span>{item.by&&<WorkerLabel id={item.by} work={{}}/>}</span><span>#{item.id}</span></summary>
          <p>{item.status}</p>
          <small><Phrase app={app} text={[item.session&&'[Session]('+item.session+')',item.pull&&pullLink(item.pull)].filter(Boolean).join(' ')}/></small>
        </details></li>)}</ul>}
      </section>}
    </>}
    {shown&&<form className="imForm" onSubmit={send}>
      <div className="sectionHead"><h2>Your idea</h2></div>
      <p className="caption">It goes first, ahead of the loop's own questions. An agent can find the area, also if it needs several.{!shown.running&&' Until the loop runs, it waits here.'}</p>
      <label className="imField"><span>Area</span>
        {ids.length?<select value={chosen} onChange={event=>setArea(event.target.value)}><option value="">An agent finds it</option>{ids.map(id=><option key={id}>{id}</option>)}</select>
          :<input value={area} maxLength={32} autoCapitalize="off" autoCorrect="off" spellCheck={false} placeholder="An agent finds it, or the id of an area in improve.json" onChange={event=>setArea(event.target.value)}/>}
      </label>
      <label className="imField"><span>Idea</span>
        <textarea value={text} maxLength={2000} onChange={event=>setText(()=>event.target.value)}/>
      </label>
      <div><button className="btn primary" disabled={!ready||acting}>Put this idea first</button></div>
      {note&&<p className="imNoted" role="status">{note}</p>}
    </form>}
    {going&&<>
      <Rates label="Workers" says="Whose changes landed." rows={shown.workers} workers/>
      <Rates label="Areas" says="Where the changes landed. An area rests when no question finds anything new in it." rows={[...shown.areas].sort((a,b)=>Number(!!(b.missing||b.failing))-Number(!!(a.missing||a.failing))||b.landed-a.landed||b.closed-a.closed)}/>
    </>}
  </div>
}
