import { Fragment, useId, useMemo, useState, type KeyboardEvent, type PointerEvent } from 'react'
import { ArrowDown, ArrowUp, ChartNoAxesCombined, ChevronRight, History, Info, RefreshCw, Search } from 'lucide-react'
import { Brand } from './brands'
import { absolute, formatNum, percent, workerName } from './model'
import type { Snapshot } from './types'
import { Empty, IconButton, Spin, WorkerLabel } from './ui'
import './analytics.css'

type Stats = {
  runs:number; reader_runs:number; writer_runs:number; calls:number; writer_calls:number; reader_calls:number
  replies:number; checks:number; verified:number; units:number; previous_calls:number
  handoffs:number; handoffs_in:number; handoffs_out:number; quota_pauses:number; rejected:number; uncertain:number
  tokens:number; token_samples:number; latency_samples:number; p50_ms:number|null; p95_ms:number|null
}
type Day = Stats & {day_start:number}
export type AnalyticsReport = {
  version:number; pool_sha256:string; days:number; since:number; as_of:number
  workload:Stats; current:Stats; previous:Stats; lead:Stats; qualifications:Stats; trend:Day[]
  workers:Record<string,Stats>; groups:Record<string,Stats>; models:Record<string,Stats>
  coverage:{records:number; unreadable:number; truncated:boolean; ungrouped_calls:number; unmodeled_calls:number; unattributed_units:number}
}
type Props = {
  data:AnalyticsReport|null; snapshot:Snapshot; busy:boolean; days:number
  onDays:(n:number)=>void; onRefresh:()=>void; onWorker:(id:string)=>void
}
type Dimension = 'workers'|'groups'|'models'
type Metric = 'calls'|'verified'|'units'|'latency'
type Column = 'name'|'calls'|'verified'|'units'|'handoffs'|'p50_ms'|'p95_ms'
const metricNames = {calls:'Calls',verified:'Verified',units:'Units',latency:'Latency'}
const dimensions = {workers:'Workers',groups:'Accounts',models:'Models'}
const shortDate = new Intl.DateTimeFormat(undefined,{month:'short',day:'numeric',timeZone:'UTC'})
const longDate = new Intl.DateTimeFormat(undefined,{month:'short',day:'numeric',year:'numeric',timeZone:'UTC'})
const updated = new Intl.DateTimeFormat(undefined,{hour:'numeric',minute:'2-digit',timeZone:'UTC'})
const count = (n:number,noun:string)=>formatNum(n)+' '+(n===1?noun:noun==='reply'?'replies':noun+'s')
function range(r:AnalyticsReport){
  const first=new Date(r.since*1000),last=new Date(r.as_of*1000)
  if(r.days===1)return shortDate.format(last)
  const dates=first.getUTCFullYear()===last.getUTCFullYear()?shortDate:longDate
  return dates.formatRange(first,last)
}
const ratio = (s:Stats)=>s.writer_runs ? s.verified*100/s.writer_runs : null
const fraction = (s:Stats)=>formatNum(s.verified)+' / '+formatNum(s.writer_runs)
function ms(n:number|null){
  if(n==null)return '—'
  if(n<1000)return formatNum(n)+' ms'
  if(n<60_000)return Number((n/1000).toFixed(1))+' s'
  const seconds=Math.round(n/1000)
  return Math.floor(seconds/60)+'m'+(seconds%60?' '+seconds%60+'s':'')
}
function label(id:string,dim:Dimension){
  // A receipt can contain IDs that happen to name JavaScript built-ins.
  return dim==='workers'&&!Object.hasOwn(Object.prototype,id)?workerName(id):id
}

function series(day:Day,metric:Metric){
  switch(metric){
    case 'calls':return [day.writer_calls,day.calls]
    case 'verified':return [day.verified,day.writer_runs]
    case 'units':return [day.units,day.units]
    case 'latency':return [day.p50_ms??0,day.p95_ms??0]
  }
}
function chartKey(d:Day,metric:Metric):string[]{
  switch(metric){
    case 'calls':return [count(d.writer_calls,'writer call'),count(d.reader_calls,'reader call')]
    case 'verified':return [formatNum(d.verified)+' verified',count(d.writer_runs-d.verified,'other writer run')]
    case 'units':return [count(d.units,'unit')]
    case 'latency':return d.latency_samples?['p50 '+ms(d.p50_ms),'p95 '+ms(d.p95_ms)]:['No timed replies']
  }
}

function Trend({report}:{report:AnalyticsReport}){
  const [metric,setMetric]=useState<Metric>('calls')
  const [selected,setSelected]=useState<number|null>(null)
  const [hover,setHover]=useState<number|null>(null)
  const {trend,workload:t}=report
  const last=trend.length-1
  const index=Math.min(last,hover??selected??last)
  const day=trend[index]
  const chart=useMemo(()=>{
    const values=trend.map(d=>series(d,metric))
    const peak=Math.max(1,...values.map(x=>x[1]))
    const step=10**Math.floor(Math.log10(peak))
    const top=Math.ceil(peak/step)*step
    const stride=1000/values.length
    const width=Math.min(58,stride*(values.length>90?.88:.68))
    const height=(n:number)=>n?Math.max(.8,n/top*100):0
    // One path per color keeps the chart light even at 365 days.
    function bars(which:0|1){
      return values.map((v,i)=>{
        const h=height(v[which])
        if(!h)return ''
        return 'M'+((i+.5)*stride-width/2)+' 100v-'+h+'h'+width+'v'+h+'Z'
      }).join('')
    }
    return {top,base:bars(1),ink:bars(0),stride,width}
  },[trend,metric])
  const summaries:Record<Metric,[string,string]>={
    calls:[formatNum(t.calls),count(t.runs,'run')],
    verified:[t.writer_runs?fraction(t):'—',t.writer_runs?'writer runs':'No writer runs'],
    units:[formatNum(t.units),count(t.handoffs,'handoff')],
    latency:[ms(t.p50_ms),t.latency_samples?'p50 from '+count(t.latency_samples,'reply'):'No timed replies'],
  }
  function key(e:KeyboardEvent<HTMLDivElement>){
    const moves:Record<string,number>={ArrowLeft:index-1,ArrowDown:index-1,ArrowUp:index+1,ArrowRight:index+1,
      PageUp:index+7,PageDown:index-7,Home:0,End:last,Escape:last}
    if(!Object.hasOwn(moves,e.key))return
    e.preventDefault()
    setHover(null)
    setSelected(Math.min(last,Math.max(0,moves[e.key])))
  }
  function point(e:PointerEvent<HTMLDivElement>){
    const rect=e.currentTarget.getBoundingClientRect()
    const at=Math.min(last,Math.max(0,Math.floor((e.clientX-rect.left)/rect.width*trend.length)))
    if(e.type==='pointerdown'||e.buttons===1){
      setSelected(at)
      setHover(null)
    }else if(e.pointerType==='mouse')setHover(at)
  }
  if(!day)return null
  const legend=chartKey(day,metric)
  const ticks=trend.length<=7?trend.map((_,i)=>i):[0,Math.round(last/4),Math.round(last/2),Math.round(3*last/4),last]
  const topLabel=(n:number)=>metric==='latency'?ms(n):formatNum(n)
  return <section className={'anTrend anMetric-'+metric} aria-label="Daily workload">
    <div className="anMetrics" role="group" aria-label="Chart metric">
      {(Object.keys(metricNames) as Metric[]).map(k=><button type="button" key={k} aria-pressed={k===metric}
        onClick={()=>setMetric(k)}>
        <span>{metricNames[k]}</span>
        <strong>{summaries[k][0]}</strong><small>{summaries[k][1]}</small>
      </button>)}
    </div>
    <div className="anReadout">
      <b>{(report.days>90?longDate:shortDate).format(day.day_start*1000)} UTC</b>
      {legend.map((item,i)=><span key={i}><i aria-hidden/>{item}</span>)}
    </div>
    <div className="anPlot">
      <div className="anAxis" aria-hidden>
        <span>{topLabel(chart.top)}</span>
        <span>{metric==='latency'||chart.top%2===0?topLabel(chart.top/2):''}</span><span>0</span>
      </div>
      <div className="anCursor" role="slider" tabIndex={0} aria-label="Inspect day"
        aria-valuenow={index+1} aria-valuemin={1} aria-valuemax={trend.length}
        aria-valuetext={longDate.format(day.day_start*1000)+' UTC, '+legend.join(', ')}
        onKeyDown={key} onPointerDown={point} onPointerMove={point} onPointerLeave={()=>setHover(null)}
        onPointerCancel={()=>setHover(null)}>
        <svg viewBox="0 0 1000 100" preserveAspectRatio="none" aria-hidden>
          <path d="M0 0H1000 M0 50H1000 M0 100H1000" className="anGuides" vectorEffect="non-scaling-stroke"/>
          <rect className="anBand" x={(index+.5)*chart.stride-chart.width/2-3} y={0} width={chart.width+6} height={100}/>
          <path d={chart.base} className="anBase"/>
          <path d={chart.ink} className="anInk"/>
          <path d={'M'+((index+.5)*chart.stride)+' 0v100'} vectorEffect="non-scaling-stroke" className="anLine"/>
        </svg>
      </div>
      <div className={'anDates'+(trend.length>7?' anDense':'')} aria-hidden>{ticks.map(i=>
        <span key={i} className={i===0||i===last||i===Math.round(last/2)?'':'anMinor'}
          style={{left:(i+.5)*100/trend.length+'%'}}>{shortDate.format(trend[i].day_start*1000)}</span>)}</div>
    </div>
  </section>
}

function Details({s,id}:{s:Stats;id:string}){
  const noResult=s.calls-s.replies-s.quota_pauses-s.rejected-s.uncertain
  const summary=[
    ['Writer calls',formatNum(s.writer_calls)],['Reader calls',formatNum(s.reader_calls)],
    ['Verified runs',fraction(s)],['Checks',formatNum(s.checks)],
    ['Handoffs in',formatNum(s.handoffs_in)],['Handoffs out',formatNum(s.handoffs_out)],
    ['Replies',formatNum(s.replies)],['Known units',s.units||!s.calls?formatNum(s.units):'—'],
    ['p50 latency',ms(s.p50_ms)],['p95 latency',ms(s.p95_ms)],
    ['Timed replies',formatNum(s.latency_samples)],['Tokens reported',s.token_samples?formatNum(s.tokens):'—'],
    ['Quota pauses',formatNum(s.quota_pauses)],['Rejected',formatNum(s.rejected)],
    ['Uncertain',formatNum(s.uncertain)],['No outcome yet',formatNum(Math.max(0,noResult))],
  ]
  return <div className="anDetails">
    <strong>{id}</strong>
    <dl>{summary.map(([name,value])=><div key={name}><dt>{name}</dt><dd>{value}</dd></div>)}</dl>
      <p>{count(s.calls,'call')} across {count(s.runs,'run')}. {count(s.previous_calls,'call')} from earlier pool revisions.
      {' '}Token counts reported on {formatNum(s.token_samples)} of {formatNum(s.replies)} replies.</p>
  </div>
}

type Loaded = Pick<Props,'snapshot'|'onWorker'> & {report:AnalyticsReport}
function Compare({report,snapshot,onWorker}:Loaded){
  const [dim,setDim]=useState<Dimension>('workers')
  const [query,setQuery]=useState('')
  const [open,setOpen]=useState<string|null>(null)
  const [sort,setSort]=useState<{key:Column;ascending:boolean}>({key:'calls',ascending:false})
  const [limit,setLimit]=useState(50)
  const base=useId()
  const rows=useMemo(()=>{
    const q=query.trim().toLowerCase()
    const number=(s:Stats)=>sort.key==='verified'?ratio(s):sort.key==='name'?null:s[sort.key]
    const direction=sort.ascending?1:-1
    return Object.entries(report[dim])
      .filter(([id])=>!q||id.toLowerCase().includes(q)||label(id,dim).toLowerCase().includes(q))
      .sort(([a,x],[b,y])=>{
        const name=label(a,dim).localeCompare(label(b,dim))
        if(sort.key==='name')return name*direction
        const left=number(x),right=number(y)
        if(left==null||right==null)return Number(left==null)-Number(right==null)||name
        return (left-right)*direction||y.writer_runs-x.writer_runs||name
      })
  },[report,dim,query,sort])
  const maxCalls=rows.reduce((m,[,s])=>Math.max(m,s.calls),1)
  const unknown=dim==='models'?report.coverage.unmodeled_calls:dim==='groups'?report.coverage.ungrouped_calls:0
  const column=dimensions[dim].slice(0,-1)
  const columns:[Column,string][]=[['name',column],['calls','Calls'],['verified','Verified'],['units','Units'],['handoffs','Handoffs in'],['p50_ms','p50'],['p95_ms','p95']]
  function header([key,title]:[Column,string]){
    const active=sort.key===key
    return <th scope="col" key={key} className={'anCol-'+key} aria-sort={active?(sort.ascending?'ascending':'descending'):undefined}>
      <button type="button" onClick={()=>setSort({key,ascending:active?!sort.ascending:key==='name'})}>
        {title}{active&&(sort.ascending?<ArrowUp size={12}/>:<ArrowDown size={12}/>)}
      </button>
    </th>
  }
  return <section className="anCompare">
    <div className="filterRow">
      <div className="segmented" role="group" aria-label="Compare by">
        {(Object.keys(dimensions) as Dimension[]).map(k=><button type="button" key={k} aria-pressed={dim===k}
          onClick={()=>{setDim(k);setLimit(50);setOpen(null);setQuery('')}}>{dimensions[k]}</button>)}
      </div>
      <label className="search"><Search size={15}/><input type="search" value={query}
        onChange={e=>{setQuery(e.target.value);setLimit(50)}} aria-label={'Filter '+dimensions[dim].toLowerCase()}
        placeholder={'Filter '+dimensions[dim].toLowerCase()+'…'}/></label>
    </div>
    {unknown>0&&<p className="anGap">{formatNum(unknown)} of {formatNum(report.workload.calls)} calls lack
      {dim==='models'?' a recorded model':' an account label'} and are excluded here.</p>}
    {rows.length?<div className="tableWrap">
      <table aria-label={dimensions[dim]+' by workload'}>
        <thead><tr>{columns.map(header)}</tr></thead>
        <tbody>{rows.slice(0,limit).map(([id,s],i)=>{
          const current=dim==='workers'&&Object.hasOwn(snapshot.workers,id)&&!Object.hasOwn(Object.prototype,id)
          const mark=dim==='workers'&&!Object.hasOwn(Object.prototype,id)?<WorkerLabel id={id}/>:
            <span className="inlineName"><Brand id={id} size={19}/><span>{id}</span></span>
          const expanded=open===id
          const detailId=base+'-'+i
          return <Fragment key={id}>
            <tr className={expanded?'anOpen':''}>
              <td className="anCol-name">
                <div className="anIdentity">
                  <button type="button" className="anExpand" aria-expanded={expanded}
                    aria-controls={expanded?detailId:undefined} aria-label={'Details for '+label(id,dim)}
                    onClick={()=>setOpen(expanded?null:id)}><ChevronRight size={14}/></button>
                  <button className="anName" type="button" title={current?'Inspect '+id:id}
                    onClick={()=>current?onWorker(id):setOpen(expanded?null:id)}>{mark}</button>
                  {s.previous_calls>0&&<span className="anHistory" title={count(s.previous_calls,'call')+' from earlier pool revisions'}><History size={12}/></span>}
                </div>
              </td>
              <td className="anCol-calls">
                <div className="anShare" title={count(s.writer_calls,'writer call')+', '+count(s.reader_calls,'reader call')}>
                  <span aria-hidden><i style={{width:100*s.writer_calls/maxCalls+'%'}}/><i style={{width:100*s.reader_calls/maxCalls+'%'}}/></span>
                  {formatNum(s.calls)}
                </div>
              </td>
              <td className="anCol-verified" title={s.writer_runs?percent(ratio(s))+' of writer runs verified':'No writer runs'}>
                {s.writer_runs?<><b>{formatNum(s.verified)}</b><span> / {formatNum(s.writer_runs)}</span></>:'—'}
              </td>
              <td className="anCol-units">{s.units||!s.calls?formatNum(s.units):'—'}</td>
              <td className="anCol-handoffs" title={count(s.handoffs_out,'outgoing handoff')}>{formatNum(s.handoffs_in)}</td>
              <td className="anCol-p50_ms">{ms(s.p50_ms)}</td><td className="anCol-p95_ms">{ms(s.p95_ms)}</td>
            </tr>
            {expanded&&<tr id={detailId}><td className="anMore" colSpan={columns.length}><Details id={id} s={s}/></td></tr>}
          </Fragment>
        })}</tbody>
      </table>
    </div>:<Empty title={query?'No matches':'No '+column.toLowerCase()+' labels'} icon={ChartNoAxesCombined}
      body={query?'Search for another name or ID.':'Try a longer period or compare workers to see all recorded calls.'}/>}
    {rows.length>limit&&<button type="button" className="btn" onClick={()=>setLimit(limit+50)}>Show {Math.min(rows.length-limit,50)} more</button>}
    {rows.length>0&&<p className="caption">Verified shows passing results out of writer runs. {dim==='groups'?'Accounts use the resource group recorded at dispatch. ':''}
      {report.previous.calls>0&&<><History size={12}/> {count(report.previous.calls,'call')} from earlier pool revisions. </>}
      {report.coverage.unattributed_units>0&&count(report.coverage.unattributed_units,'unit')+' could not be split across resources.'}</p>}
  </section>
}

function Coverage({report:r}:{report:AnalyticsReport}){
  const c=r.coverage
  const rows:[string,Stats][]=[['Current pool',r.current],['Earlier revisions',r.previous],['Leader turns',r.lead],['Model checks',r.qualifications]]
  return <details className="anCoverage">
    <summary><Info size={14}/>About this report<span>{count(c.records,'receipt')} read</span><ChevronRight size={14}/></summary>
    <div>
      <p>Days start at midnight UTC. Work is attributed to the date of dispatch. Only the writer whose change passed receives verification credit. Retries and reader calls count toward workload.</p>
      <div className="anBreakdown">{rows.map(([name,s])=><div key={name}>
        <strong>{name}</strong><span>{count(s.runs,'run')}</span><span>{count(s.calls,'call')}</span>
        <span>{formatNum(s.verified)} verified</span>
      </div>)}</div>
      <p>Leader turns and model checks are excluded from workload. Latency covers timed replies, including older single-call batches. p50 is the median and p95 is the 95th percentile. Units are pool charges.</p>
      <p>{count(c.ungrouped_calls,'call')} without an account. {count(c.unmodeled_calls,'call')} without a model.
        {c.unattributed_units>0&&' '+count(c.unattributed_units,'unit')+' from older teams could not be split across workers.'}</p>
    </div>
  </details>
}

export function Analytics({data,snapshot,busy,days,onDays,onRefresh,onWorker}:Props){
  const options=[...new Set([1,7,14,30,90,365,days])].sort((a,b)=>a-b)
  const r=data?.pool_sha256===snapshot.pool_sha256?data:null
  const partial=r&&(r.coverage.truncated||r.coverage.unreadable>0)
  return <div className="view analytics" aria-busy={busy}>
    <div className="intro">
      <div><h1>Analytics</h1>
        {r?<p title={absolute(r.as_of)}>
          {range(r)}, updated {updated.format(r.as_of*1000)} UTC
        </p>:<p>Workload and verified results</p>}
      </div>
      <div className="anTools">
        <select aria-label="History range" value={days} onChange={e=>onDays(Number(e.target.value))} disabled={busy}>
          {options.map(n=><option key={n} value={n}>{n===1?'Today':count(n,'day')}</option>)}
        </select>
        <IconButton text="Refresh analytics" icon={RefreshCw} busy={busy} run={onRefresh}/>
      </div>
    </div>
    {!r?(busy?<Spin text="Reading run history"/>:<Empty icon={ChartNoAxesCombined}
      title={data?'The pool has changed':'No report loaded'} body="Refresh to read this pool’s local history."/>):<>
      {partial&&<div className="anPartial" role="status"><Info size={15}/>Partial report.
        {r.coverage.truncated&&' The scan reached a size limit.'}
        {r.coverage.unreadable>0&&' '+count(r.coverage.unreadable,'record')+' could not be read.'}</div>}
      {r.workload.calls>0?<>
        <Trend report={r} key={r.days}/>
        <Compare report={r} snapshot={snapshot} onWorker={onWorker}/>
      </>:<Empty icon={ChartNoAxesCombined} title="No workload in this period"
        body="Choose a longer period or run a mission. Leader turns and model checks are counted separately."/>}
      <Coverage report={r}/>
    </>}
  </div>
}
