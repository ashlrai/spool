import { useState } from 'react'
import { ChevronRight, CircleSlash, FileText, Hourglass, RotateCcw, Undo2, X, type LucideIcon } from 'lucide-react'
import { count, formatNum, ms, pretty, runJob, workerName } from './model'
import { Split, SplitList, Target, openTrace } from './Trace'
import { JobName, useMore, WorkerLabel } from './ui'
import { useKept } from './useReport'
import type { App } from './useSpool'
import type { StepKind, TimeSplit, TraceSummary } from './types'

const wastes:Record<TraceSummary['waste'][number]['kind'],{label:string;icon:LucideIcon}>={
  reread:{label:'Read again without a change',icon:FileText},retry:{label:'Failed again',icon:RotateCcw},
  idle:{label:'Waited 30 seconds or longer',icon:Hourglass},undone:{label:'Edit taken back',icon:Undo2},
  no_answer:{label:'Ended without an answer',icon:CircleSlash},bad_answer:{label:'Answer could not be used',icon:CircleSlash},
  failed_check:{label:'Proposal failed the checks',icon:X},
}

function Waste({app,row}:{app:App;row:TraceSummary['waste'][number]}){
  const [all,setAll]=useState(false)
  const {label,icon:Icon}=wastes[row.kind]
  return <tr><td title={row.target??undefined}><span className="wasteName"><Icon size={14}/><span>{label}{row.target&&<Target text={row.target}/>}</span></span></td>
    <td><WorkerLabel id={row.worker}/></td><td>{formatNum(row.count)}</td><td>{ms(row.ms)}</td>
    <td><div className="wasteRuns">{row.runs.slice(0,all?undefined:2).map(run=><button key={run} className="link" title={run} onClick={()=>openTrace(app,run)}><JobName id={runJob(run)}/></button>)}
      {!all&&row.runs.length>2&&<button className="link" onClick={()=>setAll(true)}>{row.runs.length-2} more</button>}</div></td></tr>
}

// Whole calls that brought nothing. Everything else happened inside a call, so it would count twice.
const lost=['no_answer','bad_answer','failed_check']
/** How much of the time brought nothing, and who lost the most. */
function losses(data:TraceSummary,total:number){
  const by=new Map<string,number>()
  for(const row of data.waste)if(lost.includes(row.kind))by.set(row.worker,(by.get(row.worker)??0)+row.ms)
  const [first]=[...by].sort(([,a],[,b])=>b-a)
  if(!first)return 'No call ended without an answer or failed the checks.'
  return ms([...by.values()].reduce((a,b)=>a+b))+' of '+ms(total)+' went into calls without a useful answer and changes that failed the checks. '+
    workerName(first[0])+' lost the most, '+ms(first[1])+' of its '+ms(data.workers[first[0]]?.ms??first[1])+'.'
}

/** Where each worker's time went, and what was done again or for nothing. */
export function TimeSpent({app,data:fresh}:{app:App;data:TraceSummary|null}){
  const data=useKept(fresh,app.snapshot!.pool_sha256), [shown,more]=useMore(8,40)
  const workers=Object.entries(data?.workers??{}).sort(([,a],[,b])=>b.ms-a.ms)
  if(!data||!workers.length)return null
  const sum=(of:(w:TraceSummary['workers'][string])=>number)=>workers.reduce((n,[,w])=>n+of(w),0)
  const total=sum(w=>w.ms), calls=sum(w=>w.calls), traced=sum(w=>w.traced)
  const time:TimeSplit={}
  for(const [,w] of workers)for(const [kind,took] of Object.entries(w.time) as [StepKind,number][])time[kind]=(time[kind]??0)+took
  const [most]=(Object.entries(time) as [StepKind,number][]).sort(([,a],[,b])=>b-a)
  return <>
    <section className="timeSpent"><div className="sectionHead"><h2>Where time goes</h2></div>
      <p className="caption">{ms(total)} in {data.truncated?'the newest ':''}{count(data.runs,'job')}, or {ms(total/data.runs)} for each.{most&&' '+(most[0]==='command'?'Running commands':pretty(most[0]))+' took the most, '+ms(most[1])+'.'}
        {traced<calls&&' '+formatNum(traced)+' of '+count(calls,'call')+' told their steps. The rest ran before Spool recorded them, or on a worker that cannot tell.'}</p>
      <div className="spentPanel"><SplitList time={time} total={total}/>
        {workers.map(([id,w])=><details key={id}><summary><WorkerLabel id={id}/>
          <Split time={w.time} total={w.ms}/><time>{ms(w.ms)}</time><ChevronRight size={14}/></summary>
          <SplitList time={w.time} total={w.ms}/></details>)}</div>
    </section>
    {data.waste.length>0&&<section className="waste"><div className="sectionHead"><h2>Done again or for nothing</h2></div>
      <p className="caption">{losses(data,total)}</p>
      <div className="tableWrap"><table aria-label="Done again or for nothing"><thead><tr><th>What</th><th>Worker</th><th>Times</th><th>Time</th><th>Runs</th></tr></thead>
        <tbody>{data.waste.slice(0,shown).map(row=><Waste key={row.kind+row.worker+row.target} app={app} row={row}/>)}</tbody></table></div>
      {more(data.waste.length)}</section>}
  </>
}
