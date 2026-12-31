import { Fragment, useId, useMemo, type ReactNode } from 'react'
import { ArrowDown, ArrowUp, ChartNoAxesCombined, ChevronRight, Info, RefreshCw, Search } from 'lucide-react'
import { useLasting } from './lasting'
import { Bars, type Bar } from './Bars'
import { Brand } from './brands'
import { absolute, count, formatNum, ms, ownName } from './model'
import type { Spending } from './Spend'
import type { Snapshot } from './types'
import { openTrace } from './Trace'
import { Empty, IconButton, JobName, MetricBar, OwnLabel, Spin, useMore } from './ui'
import { useKept } from './useReport'
import type { App } from './useSpool'

type Stats = {
  runs:number; reader_runs:number; writer_runs:number; calls:number; writer_calls:number; reader_calls:number
  replies:number; checks:number; verified:number; units:number; previous_calls:number
  handoffs:number; handoffs_in:number; handoffs_out:number; quota_pauses:number; rejected:number; uncertain:number
  tokens:number; token_samples:number; latency_samples:number; p50_ms:number|null; p95_ms:number|null
}
type Day = Stats & {day_start:number}
export type AnalyticsReport = {
  version:number; pool_sha256:string; days:number; since:number; as_of:number
  workload:Stats; current:Stats; previous:Stats; lead:Stats; trend:Day[]
  workers:Record<string,Stats>; groups:Record<string,Stats>; models:Record<string,Stats>
  coverage:{records:number; unreadable:number; truncated:boolean; ungrouped_calls:number; unmodeled_calls:number; unattributed_units:number}
  spend?:Spending
  way?:WayReport|null
  places?:PlacesReport|null
}
type WayPart = {part:string; what:string; share_bps:number; mean_ms:number; slowest:{job:string; ms:number}[]}
export type WayReport = {says:string; does?:string; from:string; longest:string; parts:WayPart[]}
export type PlacesReport = {says:string}
export type ReportProps = {
  data:AnalyticsReport|null; snapshot:Snapshot; busy:boolean; days:number
  onDays:(n:number)=>void; onRefresh:()=>void
}
type Props = ReportProps & {children?:ReactNode; onWorker:(id:string)=>void; app:App}
type Dimension = 'workers'|'groups'|'models'
type Column = 'name'|'verified'|'rate'|'cost'|'p50_ms'
const dimensions = {workers:'Workers',groups:'Accounts',models:'Models'}
const shortDate = new Intl.DateTimeFormat(undefined,{month:'short',day:'numeric',timeZone:'UTC'})
const longDate = new Intl.DateTimeFormat(undefined,{month:'short',day:'numeric',year:'numeric',timeZone:'UTC'})
const updated = new Intl.DateTimeFormat(undefined,{hour:'numeric',minute:'2-digit',timeZone:'UTC'})
export function range(r:AnalyticsReport){
  const first=new Date(r.since*1000),last=new Date(r.as_of*1000)
  if(r.days===1)return shortDate.format(last)
  const dates=first.getUTCFullYear()===last.getUTCFullYear()?shortDate:longDate
  return dates.formatRange(first,last)
}
type Sum = Pick<Stats,'writer_runs'|'verified'|'units'>
const sum = (days:Sum[]):Sum=>days.reduce((a,d)=>({writer_runs:a.writer_runs+d.writer_runs,verified:a.verified+d.verified,units:a.units+d.units}),{writer_runs:0,verified:0,units:0})
// Of all jobs that a worker had, those that passed, and what one of these took.
const rate = (s:Sum)=>s.writer_runs?s.verified*100/s.writer_runs:null
const cost = (s:Sum)=>s.verified?s.units/s.verified:null
const share = (n:number|null)=>n==null?'—':Math.round(n)+'%'
const price = (n:number|null)=>n==null?'—':formatNum(Number(n.toFixed(n<10?1:0)))
/** The account that a group of the pool belongs to, by its own name and mark. */
const accountOf=(id:string,s:Snapshot)=>s.accounts?.find(a=>a.groups.includes(id))
export function GroupLabel({id,snapshot}:{id:string;snapshot:Snapshot}){
  const account=accountOf(id,snapshot)
  return <span className="inlineName" title={account?.name??id}><Brand id={account?.mark??id} size={20}/><span>{account?.name??id}</span></span>
}
function label(id:string,dim:Dimension,s:Snapshot){
  // A receipt can contain IDs that happen to name JavaScript built-ins. A worker goes by its own name, as it
  // did this with every model it had since then.
  return dim==='workers'&&!Object.hasOwn(Object.prototype,id)?ownName(id):dim==='groups'?accountOf(id,s)?.name??id:id
}

/** One bar for each day, or for each week of a long period. */
export function barsOf<D extends {day_start:number}>(trend:D[],of:(days:D[])=>Pick<Bar,'value'|'rest'|'says'>){
  const step=trend.length>90?7:1, groups:D[][]=[]
  for(let end=trend.length;end>0;end-=step)groups.unshift(trend.slice(Math.max(0,end-step),end))
  return groups.map(days=>{
    const from=days[0].day_start*1000
    return {at:shortDate.formatRange(from,days[days.length-1].day_start*1000),tick:shortDate.format(from),...of(days)}
  })
}
/** Whether it gets better: the later half of the period against the earlier one. */
function change({trend}:AnalyticsReport,of:(s:Sum)=>number|null,show:(n:number|null)=>string){
  const half=Math.ceil(trend.length/2), before=sum(trend.slice(0,half)), since=sum(trend.slice(half)), day=trend[half]&&shortDate.format(trend[half].day_start*1000)
  if(!day)return 'Choose a longer period to see whether it gets better.'
  if(!before.writer_runs)return 'There is nothing before '+day+' in this period to compare it with.'
  if(!since.writer_runs)return 'Nothing was worked on since '+day+'.'
  const [then,now]=[show(of(before)),show(of(since))]
  return then===now?'It was the same before '+day+'.':'Since '+day+' it is '+now+', before that it was '+then+'.'
}
/** Daily totals can count one job on more than one day. A unique-job comparison
 * would require the identities for each half, which this report does not carry. */
function rateChange(r:AnalyticsReport){
  if(sum(r.trend).writer_runs>r.workload.writer_runs)
    return 'Some jobs span days, so daily counts cannot be compared as distinct-job pass rates.'
  return change(r,rate,share)
}
function jobDayBar(d:Sum){
  return {value:d.verified,rest:d.writer_runs-d.verified,
    says:[count(d.verified,'recorded pass','recorded passes'),count(d.writer_runs-d.verified,'other writer-job day')]}
}
const incomplete=({coverage}:AnalyticsReport)=>coverage.truncated||coverage.unreadable>0
function tokenCoverage(r:AnalyticsReport){
  const {calls,token_samples:samples,tokens}=r.workload
  const recorded=count(calls,'recorded job call')
  const known=samples?count(tokens,'token')+' reported by '+formatNum(samples)+' of '+recorded+'.':'No token counts for '+recorded+'.'
  return known+(samples===calls&&!incomplete(r)?'':' The period total is unknown.')
}
function Answer({report:r}:{report:AnalyticsReport}){
  const w=r.workload
  const empty=!w.calls&&incomplete(r)?'Job activity is unknown':'No job was worked on'
  return <><p className="lead">{!w.writer_runs?empty:w.verified?share(rate(w))+' of the jobs passed':'No job passed yet'}</p>
    <p title={absolute(r.as_of)}>The work of {range(r)}, updated {updated.format(r.as_of*1000)} UTC. {w.writer_runs>0&&rateChange(r)}</p>
    {w.calls>0&&<p>{tokenCoverage(r)}</p>}</>
}
/** What came out and what it took. A chart needs two days, or it repeats the number above it. */
function Results({report:r}:{report:AnalyticsReport}){
  const w=r.workload, bars=(of:(s:Sum)=>Pick<Bar,'value'|'rest'|'says'>)=>barsOf(r.trend,days=>of(sum(days)))
  const chart=r.trend.filter(day=>day.writer_runs).length>1
  return <div className="anResults">
    <section><h2>Jobs that passed</h2><p className="figure">{formatNum(w.verified)}<small>of {formatNum(w.writer_runs)}</small></p>
      <p className="caption">A pass means a change passed its check, not that it was merged or released.</p>
      {chart&&<>
        <Bars name="Writer-job days and recorded passes" good bars={bars(jobDayBar)}/>
        <p className="caption">A writer-job day counts a job once on each UTC day it was worked on. Passes count on the day the verifying writer call began; other writer-job days do not mean failed checks.</p>
      </>}</section>
    <section><h2>What one of them costs</h2><p className="figure">{price(cost(w))}{w.verified>0&&<small>{cost(w)===1?'unit':'units'}</small>}</p>
      <p className="caption">{w.verified?'A unit is one call, unless the pool says more. Failed tries count too.'+(chart?' '+change(r,cost,price):''):count(w.units,'unit')+' and nothing passed yet.'}</p>
      {chart&&<Bars name="Units for each job that passed over time" format={price} bars={bars(d=>({value:cost(d)??0,
        says:[d.verified?price(cost(d))+' units for each':'Nothing passed']}))}/>}</section>
  </div>
}
/** Who brought the most, and whose jobs passed most often. Ten jobs are the least that says something. */
function leaders(rows:Record<string,Stats>,all:number){
  const [most,...rest]=Object.entries(rows).filter(([,s])=>s.verified).sort(([,a],[,b])=>b.verified-a.verified)
  if(!most)return 'No job passed in this period.'
  const says=ownName(most[0])+' brought '+formatNum(most[1].verified)+' of '+count(all,'job')+' through the check.'
  const [sure]=[most,...rest].filter(([,s])=>s.writer_runs>=10).sort(([,a],[,b])=>rate(b)!-rate(a)!)
  if(!rest.length||!sure)return says
  return says+(sure===most?' It also passed most often, with ':' '+ownName(sure[0])+' passed most often, with ')+share(rate(sure[1]))+' of its jobs.'
}

function Details({s,id}:{s:Stats;id:string}){
  const waits=s.calls-s.replies-s.quota_pauses-s.rejected-s.uncertain
  const summary=[
    ['Calls to write',formatNum(s.writer_calls)],['Calls to read',formatNum(s.reader_calls)],
    ['Answers',formatNum(s.replies)],['Not usable',formatNum(s.rejected)],
    ['Stopped by a limit',formatNum(s.quota_pauses)],['Broke off',formatNum(s.uncertain)],
    ['No answer yet',formatNum(Math.max(0,waits))],['Checks run',formatNum(s.checks)],
    ['Taken over',formatNum(s.handoffs_in)],['Handed on',formatNum(s.handoffs_out)],
    ['Units',s.units||!s.calls?formatNum(s.units):'—'],['Tokens',s.token_samples?formatNum(s.tokens):'—'],
    ['Usual answer',ms(s.p50_ms)],['Slow answer',ms(s.p95_ms)],
  ]
  return <div className="anDetails">
    <strong>{id}</strong>
    <dl>{summary.map(([name,value])=><div key={name}><dt>{name}</dt><dd>{value}</dd></div>)}</dl>
    <p>{count(s.calls,'call')} in {count(s.runs,'job')}. Half of the answers came before the usual one, and 19 of 20 before the slow one.
      {s.calls>0&&' '+formatNum(s.token_samples)+' of '+count(s.calls,'call')+' told their tokens.'}
      {s.previous_calls>0&&' '+count(s.previous_calls,'call')+' ran before the pool changed.'}</p>
  </div>
}

type Loaded = Pick<Props,'snapshot'|'onWorker'> & {report:AnalyticsReport}
function Compare({report,snapshot,onWorker}:Loaded){
  const [dim,setDim]=useLasting<Dimension>('analytics.by','workers')
  const [query,setQuery]=useLasting('analytics.query','')
  const [open,setOpen]=useLasting<string|null>('analytics.open',null)
  const [sort,setSort]=useLasting<{key:Column;ascending:boolean}>('analytics.sort',{key:'verified',ascending:false})
  const base=useId()
  const rows=useMemo(()=>{
    const q=query.trim().toLowerCase()
    const number=(s:Stats)=>sort.key==='name'?null:sort.key==='rate'?rate(s):sort.key==='cost'?cost(s):s[sort.key]
    const direction=sort.ascending?1:-1
    return Object.entries(report[dim])
      .filter(([id])=>!q||id.toLowerCase().includes(q)||label(id,dim,snapshot).toLowerCase().includes(q))
      .sort(([a,x],[b,y])=>{
        const name=label(a,dim,snapshot).localeCompare(label(b,dim,snapshot))
        if(sort.key==='name')return name*direction
        const left=number(x),right=number(y)
        if(left==null||right==null)return Number(left==null)-Number(right==null)||name
        return (left-right)*direction||y.writer_runs-x.writer_runs||name
      })
  },[report,snapshot,dim,query,sort])
  const [shown,more]=useMore(50)
  const most=rows.reduce((m,[,s])=>Math.max(m,s.verified),1)
  const unknown=dim==='models'?report.coverage.unmodeled_calls:dim==='groups'?report.coverage.ungrouped_calls:0
  const column=dimensions[dim].slice(0,-1)
  const columns:[Column,string,string?][]=[['name',column],['verified','Passed'],['rate','Of its jobs'],
    ['cost','Units for each','What a job that passed took, failed tries included'],['p50_ms','Usual answer','Half of the answers were quicker']]
  function header([key,title,says]:[Column,string,string?]){
    const active=sort.key===key
    return <th scope="col" key={key} className={'anCol-'+key} aria-sort={active?(sort.ascending?'ascending':'descending'):undefined}>
      <button type="button" title={says} onClick={()=>setSort({key,ascending:active?!sort.ascending:key==='name'||key==='cost'})}>
        {title}{active&&(sort.ascending?<ArrowUp size={16}/>:<ArrowDown size={16}/>)}
      </button>
    </th>
  }
  return <section className="anCompare">
    <div><div className="sectionHead"><h2>Who delivers</h2></div><p className="caption">{leaders(report.workers,report.workload.verified)} Jobs differ, so a high share can also mean easy ones.</p></div>
    <div className="filterRow">
      <div className="segmented" role="group" aria-label="Compare by">
        {(Object.keys(dimensions) as Dimension[]).map(k=><button type="button" key={k} aria-pressed={dim===k}
          onClick={()=>{setDim(k);setOpen(null);setQuery('')}}>{dimensions[k]}</button>)}
      </div>
      <span className="push"/>
      <label className="search"><Search size={16}/><input type="search" value={query}
        onChange={e=>setQuery(e.target.value)} aria-label={'Filter '+dimensions[dim].toLowerCase()}
        placeholder="Filter"/></label>
    </div>
    {unknown>0&&rows.length>0&&<p className="caption">{formatNum(unknown)} of {count(report.workload.calls,'call')} {dim==='models'?'did not name a model':'have no account'} and are missing here.</p>}
    {rows.length?<div className="tableWrap">
      <table aria-label={dimensions[dim]}>
        <thead><tr>{columns.map(header)}</tr></thead>
        <tbody>{rows.slice(0,shown).map(([id,s],i)=>{
          const current=dim==='workers'&&Object.hasOwn(snapshot.workers,id)&&!Object.hasOwn(Object.prototype,id)
          const mark=dim==='workers'&&!Object.hasOwn(Object.prototype,id)?<OwnLabel id={id}/>:
            dim==='groups'?<GroupLabel id={id} snapshot={snapshot}/>:<span className="inlineName"><Brand id={id} size={20}/><span>{id}</span></span>
          const expanded=open===id
          const detailId=base+'-'+i
          return <Fragment key={id}>
            <tr className={expanded?'anOpen':''}>
              <td className="anCol-name">
                <div className="anIdentity">
                  <button type="button" className="anExpand" aria-expanded={expanded}
                    aria-controls={expanded?detailId:undefined} aria-label={'Details for '+label(id,dim,snapshot)}
                    onClick={()=>setOpen(expanded?null:id)}><ChevronRight size={16}/></button>
                  <button className="anName" type="button" title={current?'Inspect '+id:id}
                    onClick={()=>current?onWorker(id):setOpen(expanded?null:id)}>{mark}</button>
                </div>
              </td>
              <td className="anCol-verified"><div className="anShare"><MetricBar value={s.verified*100/most}/><b>{formatNum(s.verified)}</b></div></td>
              <td className="anCol-rate">{share(rate(s))}<span> of {formatNum(s.writer_runs)}</span></td>
              <td className="anCol-cost">{price(cost(s))}</td><td className="anCol-p50_ms">{ms(s.p50_ms)}</td>
            </tr>
            {expanded&&<tr id={detailId}><td className="anMore" colSpan={columns.length}><Details id={id} s={s}/></td></tr>}
          </Fragment>
        })}</tbody>
      </table>
    </div>:<Empty title={query?'No matches':dim==='models'?'No call named its model':'No call has an account'} icon={ChartNoAxesCombined}
      body={query?'Search for another name or ID.':'Choose Workers to see all calls of this period.'}/>}
    {more(rows.length)}
  </section>
}

const capital=(text:string)=>text?text[0].toUpperCase()+text.slice(1):text
const partShare=(part:WayPart)=>part.share_bps<100?'<1%':Math.round(part.share_bps/100)+'%'
/** How long a change takes, what of it takes longest, and the jobs that waited there. */
function Way({way,places,app}:{way:WayReport|null|undefined; places:PlacesReport|null|undefined; app:App}){
  const [shown,more]=useMore(4,4,'way')
  if(!way?.parts.length)return null
  const longest=[...way.parts].sort((a,b)=>b.mean_ms-a.mean_ms)
  return <section className="anWay">
    <div className="sectionHead"><h2>How long a change takes</h2></div>
    <p className="anWaySays">{way.says}</p>
    {way.does&&<p>{way.does}</p>}
    {/* In the order of the way. Only the longest has a color, so it is what one sees. */}
    <div className="anWayBar" role="img" aria-label={way.parts.map(p=>capital(p.what)+' '+ms(p.mean_ms)).join('. ')}>
      {way.parts.map(p=><i key={p.part} className={p.part===way.longest?'anWayMost':undefined}
        title={capital(p.what)+' '+ms(p.mean_ms)+', '+partShare(p)} style={{flexGrow:Math.max(p.mean_ms,1)}}/>)}
    </div>
    <div className="anWayParts">{longest.slice(0,shown).map(p=><details key={p.part}>
      <summary><ChevronRight size={16}/><b>{capital(p.what)}</b><span>{partShare(p)}</span><time>{ms(p.mean_ms)}</time></summary>
      <ul aria-label="Waited longest">{p.slowest.map(one=><li key={one.job}>
        <button type="button" className="link" title={one.job} onClick={()=>openTrace(app,'q-'+one.job)}><JobName id={one.job}/></button>
        <time>{ms(one.ms)}</time></li>)}</ul>
    </details>)}</div>
    {more(longest.length)}
    <p className="caption">{way.from}.{places?.says?' '+places.says:''}</p>
  </section>
}

function Coverage({report:r}:{report:AnalyticsReport}){
  const c=r.coverage
  const rows:[string,Stats][]=[['With the pool as it is now',r.current],['Before the pool changed',r.previous],['Chats with the leader',r.lead]]
  return <details className="anCoverage">
    <summary><ChevronRight size={16}/>About these numbers<span>{count(c.records,'record')} read</span></summary>
    <div>
      <p>Days start at midnight UTC, and a call counts on the day it began. A job counts for the worker whose change passed, even if others tried before. {r.workload.latency_samples>0&&'Half of all answers came within '+ms(r.workload.p50_ms)+', and 19 of 20 within '+ms(r.workload.p95_ms)+'.'}</p>
      <div className="anBreakdown">{rows.map(([name,s])=><div key={name}>
        <strong>{name}</strong><span>{count(s.runs,'job')}</span><span>{count(s.calls,'call')}</span>
        <span>{formatNum(s.verified)} passed</span>
      </div>)}</div>
      <p>Chats with the leader and tests of models are in no other number.
        {c.unattributed_units>0&&' '+count(c.unattributed_units,'unit')+' of older teams could not be split across workers.'}</p>
    </div>
  </details>
}

/** What the pages that read this report share: its period, and what they say without one. */
export function ReportPage({name,head,data,snapshot,busy,days,onDays,onRefresh,children}:ReportProps&{name:string;head:(r:AnalyticsReport|null)=>ReactNode;children:(r:AnalyticsReport)=>ReactNode}){
  const options=[...new Set([1,7,14,30,90,365,days])].sort((a,b)=>a-b)
  const fresh=data?.pool_sha256===snapshot.pool_sha256?data:null, kept=useKept(fresh,snapshot.pool_sha256)
  const r=fresh??(busy?kept:null)
  return <div className="view analytics" aria-busy={busy}>
    <div className="intro">
      <div><h1>{name}</h1>{head(r)}</div>
      <div className="anTools">
        <select aria-label="Period" value={days} onChange={e=>onDays(Number(e.target.value))}>
          {options.map(n=><option key={n} value={n}>{n===1?'Today':count(n,'day')}</option>)}
        </select>
        <IconButton text={'Refresh '+name.toLowerCase()} icon={RefreshCw} busy={busy} run={onRefresh}/>
      </div>
    </div>
    {!r?(busy?<Spin text="Reading what was done"/>:<Empty icon={ChartNoAxesCombined}
      title={data?'The pool has changed':'No report yet'} body="Refresh to read what was done on this computer."/>):<>
      {incomplete(r)&&<div className="anPartial" role="status"><Info size={16}/>Not everything is in here.
        {r.coverage.truncated&&' There is more than one report can read, so the oldest work is missing.'}
        {r.coverage.unreadable>0&&' '+count(r.coverage.unreadable,'record')+' could not be read.'}</div>}
      {children(r)}
    </>}
  </div>
}

export function Analytics({children,onWorker,app,...page}:Props){
  return <ReportPage {...page} name="Analytics" head={r=>r&&<Answer report={r}/>}>
    {r=><>
      <Way way={r.way} places={r.places} app={app}/>
      {r.workload.calls>0?<>
        <Results report={r} key={r.days}/>
        <Compare report={r} snapshot={page.snapshot} onWorker={onWorker}/>
        {children}
      </>:incomplete(r)?<Empty icon={ChartNoAxesCombined} title="No job calls to show"
        body="Refresh Analytics or choose another period."/>:<Empty icon={ChartNoAxesCombined} title="Nothing was done in this period"
        body="Choose a longer period or add a job. Chats with the leader and tests of models do not count here."/>}
      <Coverage report={r}/>
    </>}
  </ReportPage>
}
