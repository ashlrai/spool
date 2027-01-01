import { useMemo, useState, type KeyboardEvent, type MouseEvent } from 'react'
import { Activity, AlertCircle, RefreshCw } from 'lucide-react'
import { useLasting } from './lasting'
import { ComputeTargets } from './ComputeTargets'
import { absolute, count, duration, elapsed, pretty } from './model'
import { hostName } from './names'
import { bytes, Storage } from './Storage'
import { Dot, Empty, Host } from './ui'
import type { Snapshot } from './types'
import type { App } from './useSpool'

type Pressure = 'normal'|'elevated'|'critical'|'unknown'
type Value = number|null
export type ComputeSample = {
  version:1; platform:'macos'|'windows'|'linux'; observed_at:number; sample_ms:number
  cpu_threads:number; cpu_busy_bps:Value; load_1m:Value
  ram_total_bytes:number; ram_available_bytes:Value; compressed_bytes:Value
  disk_free_bytes?:Value; disk_available_bytes?:Value; disk_total_bytes?:Value; disk_pressure?:Pressure|null
  swap_total_bytes:Value; swap_used_bytes:Value; swap_in_bytes_per_sec:Value; swap_out_bytes_per_sec:Value
  commit_limit_bytes:Value; commit_used_bytes:Value; memory_pressure:Pressure; pressure:Pressure
  model?:string|null; processor?:string|null; spool?:string|null
}
type Forecast = {bytes_per_hour:number; full_at:number|null}|null
type Machine = {sample:ComputeSample|null; scan_failed:boolean; fresh:boolean; workers:string[]; trend:ComputeSample[]; disk_forecast?:Forecast
  idle_models?:string[]; could_take?:string|null; does?:string|null; last_hour?:string|null}
type Share = {cores_in_use:number; cores_allowed:number; cores_left:number; work_waits:boolean}
export type ComputeReport = {version:1; as_of:number; pool_sha256:string; machines:Record<string,Machine>; spool?:Share}
type Props = {
  app:App
  data:ComputeReport|null; snapshot:Snapshot; busy:boolean; monitoring:boolean; readFailed:boolean
  onRefresh:()=>void; onSettings:()=>void; onCores:(cores:number)=>void
}

const systems = {macos:'macOS',windows:'Windows',linux:'Linux'}
export const pressureTones = {normal:'good',elevated:'warn',critical:'bad',unknown:'dim'} as const
const tracks = [
  {id:'cpu',label:'CPU busy'},
  {id:'ram',label:'RAM used'},
  {id:'swap',label:'Swap used'},
  {id:'disk',label:'Disk available'},
] as const
type Metric = typeof tracks[number]['id']
const number = new Intl.NumberFormat(undefined,{maximumFractionDigits:1})
const clock = new Intl.DateTimeFormat(undefined,{hour:'2-digit',minute:'2-digit',second:'2-digit'})

function rate(value:Value){return value==null?'—':bytes(value)+'/s'}
function metric(s:ComputeSample,id:Metric){
  if(id==='cpu')return s.cpu_busy_bps
  if(id==='ram')return s.ram_available_bytes==null?null:s.ram_total_bytes-s.ram_available_bytes
  // With what the system gives back when it is needed, as the Finder counts.
  if(id==='disk')return s.disk_available_bytes??s.disk_free_bytes??null
  return s.swap_used_bytes
}
export function value(s:ComputeSample|null,id:Metric){
  const n=s?metric(s,id):null
  if(n==null)return '—'
  return id==='cpu'?number.format(n/100)+'%':bytes(n)
}
function history(m:Machine){
  const samples=new Map(m.trend.map(s=>[s.observed_at,s]))
  if(m.sample)samples.set(m.sample.observed_at,m.sample)
  return [...samples.values()].sort((a,b)=>a.observed_at-b.observed_at).slice(-30)
}
/** The engine's fresh flag is from its read time. Every view must also age the same sample at render time. */
export function freshCompute(m:Machine|undefined,now:number){
  return !!m?.sample&&m.fresh&&!m.scan_failed&&now>=m.sample.observed_at&&now-m.sample.observed_at<=45
}
/** A share is current only with a fresh report and a fresh sample of that computer. */
export function shareNow(m:Machine,observed:number,now:number,readFailed:boolean){
  return !readFailed&&Number.isFinite(observed)&&observed<=now&&now-observed<=45&&freshCompute(m,now)
}
function shareText(value:string|null|undefined){
  return typeof value==='string'&&value.trim()?value:'Unknown'
}
/** The engine gives a check/build estimate, not permission to run agent jobs. */
function checkCapacity(m:Machine,observed:number,now:number,readFailed:boolean){
  return shareNow(m,observed,now,readFailed)?shareText(m.could_take):'Unknown'
}
function spoolDoes(m:Machine,observed:number,now:number,readFailed:boolean){
  return shareNow(m,observed,now,readFailed)?shareText(m.does):'Unknown'
}
function lastHour(m:Machine,observed:number,now:number,readFailed:boolean){
  return shareNow(m,observed,now,readFailed)?shareText(m.last_hour):'Unknown'
}
/** A history row cannot claim the freshness of a different sample. */
function latestMatches(m:Machine,rows:ComputeSample[],now:number){
  return freshCompute(m,now)&&rows.at(-1)?.observed_at===m.sample?.observed_at
}
/** An older reading keeps its word and says its age, but raises no alarm. */
function state(m:Machine,now:number){
  if(m.scan_failed)return {label:'Check failed',tone:'warn'}
  if(!m.sample)return {label:'Not checked',tone:'dim'}
  if(!freshCompute(m,now))return {label:'Last '+pretty(m.sample.pressure),tone:'dim'}
  return {label:pretty(m.sample.pressure),tone:pressureTones[m.sample.pressure]}
}

function position(rows:ComputeSample[],i:number){
  if(rows.length<2)return 100
  return 100*(rows[i].observed_at-rows[0].observed_at)/(rows.at(-1)!.observed_at-rows[0].observed_at)
}

// Keep the horizontal scale shared across tracks. Missing values and missed
// sampling windows break the trace rather than suggesting continuous coverage.
function series(rows:ComputeSample[],id:Metric){
  const scale=id==='cpu'?10000:Math.max(1,...rows.map(s=>{
    if(id==='ram')return s.ram_total_bytes
    if(id==='disk')return s.disk_total_bytes??0
    return s.swap_total_bytes??s.swap_used_bytes??0
  }))
  const points=rows.map((s,i)=>{
    const n=metric(s,id)
    return n==null?null:{x:position(rows,i),y:100-Math.min(100,n*100/scale)}
  })
  const groups:string[][]=[]
  points.forEach((point,i)=>{
    if(!point)return
    if(!points[i-1]||rows[i].observed_at-rows[i-1].observed_at>45)groups.push([])
    groups.at(-1)!.push(point.x.toFixed(2)+' '+point.y.toFixed(2))
  })
  const line=groups.map(g=>'M'+g.join('L')).join('')
  const area=groups.filter(g=>g.length>1).map(g=>
    'M'+g.join('L')+'V100H'+g[0].split(' ')[0]+'Z').join('')
  const dots=groups.flat().map(p=>'M'+p+'h0.001').join('')
  return {id,points,line,area,dots}
}
type Trace = ReturnType<typeof series>

function Line({trace,index}:{trace:Trace;index:number}){
  const point=trace.points[index]
  return <span className="computeLine" aria-hidden>
    <svg viewBox="0 0 100 100" preserveAspectRatio="none">
      <path d={trace.area} fill="currentColor" opacity=".12"/>
      <path d={trace.line} stroke="currentColor" strokeWidth="2" strokeLinejoin="round" vectorEffect="non-scaling-stroke" fill="none"/>
      <path d={trace.dots} stroke="currentColor" strokeWidth="4" strokeLinecap="round" vectorEffect="non-scaling-stroke" fill="none"/>
    </svg>
    {point&&<i style={{left:point.x+'%',top:point.y+'%'}}/>}
  </span>
}

function History({rows,latest,forecast}:{rows:ComputeSample[];latest:boolean;forecast?:Forecast}){
  const [hover,setHover]=useState<number|null>(null)
  const [pin,setPin]=useState<number|null>(null)
  // A computer that never swapped has nothing to show there.
  const seen=useMemo(()=>tracks.filter(t=>t.id!=='swap'||rows.some(r=>r.swap_used_bytes)),[rows])
  const plots=useMemo(()=>seen.map(t=>series(rows,t.id)),[rows,seen])
  const end=rows.length-1
  const pinned=rows.findIndex(r=>r.observed_at===pin)
  const selected=pinned>=0?pinned:hover!=null&&hover<=end?hover:end
  const row=rows[selected]
  const current=latest&&selected===end
  const follow=()=>{setHover(null);setPin(null)}
  function choose(i:number){
    if(i>=end){follow();return}
    setHover(null)
    setPin(rows[Math.max(0,i)].observed_at)
  }
  function keyboard(e:KeyboardEvent<HTMLDivElement>){
    const lengths:Record<string,number>={ArrowLeft:-1,ArrowDown:-1,ArrowRight:1,ArrowUp:1,PageDown:-5,PageUp:5}
    if(e.key==='Home')choose(0)
    else if(e.key==='End'||e.key==='Escape')follow()
    else if(Object.hasOwn(lengths,e.key))choose(selected+lengths[e.key])
    else return
    e.preventDefault()
  }
  function nearest(e:MouseEvent<HTMLDivElement>){
    const bounds=e.currentTarget.getBoundingClientRect()
    const x=(e.clientX-bounds.left)*100/Math.max(1,bounds.width)
    return rows.reduce((closest,_,i)=>Math.abs(position(rows,i)-x)<Math.abs(position(rows,closest)-x)?i:closest,0)
  }
  const time=clock.format(row.observed_at*1000)
  const details:Record<Metric,string[]>={
    cpu:[row.cpu_threads+' threads',row.load_1m==null?'Load unavailable':'1m load '+number.format(row.load_1m)],
    ram:[bytes(row.ram_total_bytes)+' total',row.ram_available_bytes==null?'Available unknown':bytes(row.ram_available_bytes)+' available'],
    swap:[row.swap_total_bytes==null?'Total unknown':bytes(row.swap_total_bytes)+' allocated',
      row.swap_out_bytes_per_sec==null?'Rate unavailable':rate(row.swap_out_bytes_per_sec)+' out'],
    disk:[row.disk_total_bytes==null?'Size unavailable':bytes(row.disk_total_bytes)+' total',row.disk_free_bytes==null?'Immediate free unknown':bytes(row.disk_free_bytes)+(current?' free now':' free then')],
  }
  return <div className="computeHistory">
    <div className="computePlot">
      <div className="computeLabels">{seen.map(({id,label})=>
        <div key={id}>
          <span>{label}</span><strong>{value(row,id)}</strong>
          <small>{details[id][1]}</small>
        </div>)}</div>
      {end>0?<div className="computeScrub" role="slider" tabIndex={0} aria-label="Readings over time"
        title="Press to hold a reading, or go through them with the arrow keys"
        aria-valuemin={1} aria-valuemax={rows.length} aria-valuenow={selected+1}
        aria-valuetext={absolute(row.observed_at)+', '+seen.map(t=>t.label+' '+value(row,t.id)).join(', ')}
        onKeyDown={keyboard} onMouseMove={e=>{if(pinned<0)setHover(nearest(e))}}
        onMouseLeave={()=>setHover(null)} onClick={e=>choose(nearest(e))}>
        {plots.map(trace=><div key={trace.id} className="computeBand"><Line trace={trace} index={selected}/></div>)}
        <span aria-hidden className="computeCursor" style={{left:position(rows,selected)+'%'}}/>
      </div>:<div className="computeSingles">{plots.map(trace=>{
        const point=trace.points[0]
        return <div key={trace.id} className="computeSingle" aria-hidden>
          <span>{point&&<i style={{width:(100-point.y)+'%'}}/>}</span>
        </div>
      })}</div>}
      <div className="computeDetails">{seen.map(({id})=>
        <div key={id}><span>{details[id][0]}</span><small>{details[id][1]}</small></div>)}</div>
      <div className="computeAxis">
        {end>0?<span title={absolute(rows[0].observed_at)}>{clock.format(rows[0].observed_at*1000)}</span>:<span>Check again to see how it changes.</span>}
        {pinned>=0&&<button className="link" onClick={follow}>Latest</button>}
        <time title={absolute(row.observed_at)} dateTime={new Date(row.observed_at*1000).toISOString()}>
          {pinned>=0?'Held ':selected<end?'Reading ':latest?'Latest ':'Saved '}{time}
        </time>
      </div>
    </div>
    <div className="computeFacts">
      <span className="computeNarrow">RAM <b>{bytes(row.ram_total_bytes)}</b></span>
      <span className="computeNarrow">Disk capacity <b>{bytes(row.disk_total_bytes)}</b></span>
      <span>Memory pressure <b className={current?pressureTones[row.memory_pressure]:'dim'}>{pretty(row.memory_pressure)}</b></span>
      <span>Disk pressure <b className={current?pressureTones[row.disk_pressure??'unknown']:'dim'}>{pretty(row.disk_pressure??'unknown')}</b></span>
      {forecast?.full_at!=null&&(current?<span>Disk full in <b className="warn">{duration(forecast.full_at-rows[end].observed_at)}</b> at {bytes(forecast.bytes_per_hour)} an hour</span>:<span>Last disk forecast is not current</span>)}
      <span>Home volume: available may include reclaimable space; free {current?'now':'then'} is the immediate reading.</span>
      {row.compressed_bytes!=null&&<span>Compressed <b>{bytes(row.compressed_bytes)}</b></span>}
      {row.commit_used_bytes!=null&&<span>Commit <b>{bytes(row.commit_used_bytes)} / {bytes(row.commit_limit_bytes)}</b></span>}
      {!!row.swap_in_bytes_per_sec&&<span>Swap in <b>{rate(row.swap_in_bytes_per_sec)}</b></span>}
    </div>
  </div>
}

/** Local check and build reservations, not measured CPU use or running agents. */
function Work({share,busy,onCores,observed,now}:{share:Share;busy:boolean;onCores:(cores:number)=>void;observed:number;now:number}){
  const {cores_in_use:used,cores_allowed:allowed,cores_left:left}=share
  const all=allowed+left,usual=all-Math.floor(all/4)
  const shown=Math.min(used,allowed)
  const read=observed>now?'Observation time is ahead of this clock':(now-observed>45?'Last recorded ':'Read ')+elapsed(observed,now)
  return <section className="intro computePolicy" aria-label="Checks and builds on this computer">
    <div><p title={absolute(observed)}>Local check and build capacity. {read}</p>
      <p className="lead">{used} of {count(allowed,'slot')} reserved</p>
      <div className="computePolicyTrack" aria-hidden="true"><i style={{flexGrow:shown}}/><span style={{flexGrow:Math.max(0,allowed-shown)}}/><b style={{flexGrow:left}}/></div>
      <p>{left} outside this check and build limit. {used>allowed&&'Reservations exceed the current limit. '}{share.work_waits&&'Some checks or builds wait. '}Slots are not dedicated physical cores. Not agent jobs or measured CPU use.</p></div>
    <select aria-label="Cores that Spool may use" disabled={busy} value={allowed===usual?0:allowed} onChange={e=>onCores(Number(e.target.value))}>
      {Array.from({length:all},(_,i)=>i+1).map(n=>
        <option key={n} value={n===usual?0:n}>{count(n,'core')}{n===usual&&', as usual'}</option>)}
    </select>
  </section>
}

export function Compute({app,data,snapshot,busy,onRefresh,onSettings,onCores,monitoring,readFailed}:Props){
  const [focus,setFocus]=useLasting<string>('compute.host','local')
  const report=data?.pool_sha256===snapshot.pool_sha256?data:null
  const machines=useMemo(()=>Object.entries(report?.machines??{})
    .sort(([a],[b])=>a==='local'?-1:b==='local'?1:a.localeCompare(b))
    .map(([id,m])=>({id,m,rows:history(m)})),[report])
  // A future receipt must not advance the display clock and make itself fresh.
  const now=Math.floor(Date.now()/1000)
  const read=Math.max(0,...machines.map(({m})=>m.sample?.observed_at??0))
  const selected=machines.find(item=>item.id===focus)??machines[0]
  const agents=(m:Machine)=>count(m.workers.filter(id=>Object.hasOwn(snapshot.workers,id)).length,'configured worker')
  const asOf=report?.as_of??NaN
  const capacity=(m:Machine)=>'Checks and builds could take: '+checkCapacity(m,asOf,now,readFailed)
  const does=(m:Machine)=>'Does: '+spoolDoes(m,asOf,now,readFailed)
  const hour=(m:Machine)=>'Last hour: '+lastHour(m,asOf,now,readFailed)
  const work=(m:Machine)=>[does(m),capacity(m),hour(m)]
  const check=<>
    <span className="secondary">{read>now?'Last sample clock ahead':read?'Read '+elapsed(read,now):'Not read yet.'}</span>
    <span className="push"/>
    {!monitoring&&<button className="link" onClick={onSettings}>Monitor connected computers</button>}
    <button className="btn" onClick={onRefresh} disabled={busy}>
      <RefreshCw size={16} className={busy?'spin':''}/>{busy?'Checking…':'Check computers'}
    </button>
  </>
  return <div className="view computeView">
    <h1>Compute</h1>
    {report?.spool?<Work share={report.spool} busy={busy} onCores={onCores} observed={report.as_of} now={now}/>:<p className="caption">Local check and build policy unavailable.</p>}
    {!selected||!machines.some(({m})=>m.sample||m.scan_failed)?<><div className="sectionHead">{check}</div><Empty icon={Activity} title={busy?'Checking…':'No computer was checked yet'}
      body="Check computers shows how busy each one is and how much memory and disk it has left. It starts no agent."/></>:<>
      {/* One row for each computer, also when only one is shown. */}
      <section className="computeFleet" aria-label="Computers" aria-busy={busy}>
        <div className="sectionHead"><h2>Computers</h2>{check}</div>
        <div aria-hidden className="computeGrid computeHeading">
          <span>Name</span><span>CPU busy</span><span>RAM used</span><span title="May include reclaimable space">Disk available</span><span>Pressure</span>
        </div>
        {machines.map(({id,m})=>{
          const status=state(m,now), s=m.sample
          return <button key={id} className="computeGrid computeMachine" aria-pressed={selected.id===id}
            aria-label={[hostName(id),status.label,...tracks.map(t=>t.label+' '+value(s,t.id)),...work(m)].join(', ')}
            onClick={()=>setFocus(id)}>
            <span className="computeIdentity" title={hostName(id)}><Host name={id==='local'?null:id}/>
              <small>{s&&systems[s.platform]+', '}{agents(m)}</small></span>
            <span>{value(s,'cpu')}</span><span>{value(s,'ram')}</span><span>{value(s,'disk')}</span>
            <span className={'status '+status.tone}><Dot tone={status.tone}/>{status.label}
              {s&&<small title={absolute(s.observed_at)}>{s.observed_at>now?'Clock ahead':elapsed(s.observed_at,now)}</small>}</span>
            <span className="computeCapacity">{work(m).map(line=><span key={line}>{line}</span>)}</span>
          </button>
        })}
      </section>
      <section className="computeDetail" key={snapshot.pool_sha256+selected.id} aria-label={hostName(selected.id)+' details'}>
        <div className="sectionHead"><h2 title={hostName(selected.id)}>{hostName(selected.id)}</h2>
          {selected.m.workers.length>0&&
            <button className="link" onClick={()=>app.navigate('agents','"'+hostName(selected.id)+'"')}>{agents(selected.m)}</button>}
        </div>
        {selected.m.scan_failed&&<p className="computeWarning" role="status"><AlertCircle size={16}/>
          {selected.rows.length?'The last check failed. These readings are older.':'The check failed. Make sure that it answers and has Python 3, then try again.'}
        </p>}
        {selected.m.sample&&!freshCompute(selected.m,now)&&!selected.m.scan_failed&&<p className="caption" title={absolute(selected.m.sample.observed_at)}>{selected.m.sample.observed_at>now?'Observation time is ahead of this clock.':'Last machine reading '+elapsed(selected.m.sample.observed_at,now)+'. Values are historical.'}</p>}
        {selected.m.sample&&freshCompute(selected.m,now)&&!latestMatches(selected.m,selected.rows,now)&&<p className="caption">The last plotted reading does not match the current machine sample. It is not current.</p>}
        {selected.rows.length?<History rows={selected.rows} latest={latestMatches(selected.m,selected.rows,now)} forecast={selected.m.disk_forecast}/>:
          !selected.m.scan_failed&&<p className="caption">Not checked yet.</p>}
        {selected.m.idle_models?.map(words=><p key={words} className="caption">{words}</p>)}
      </section>
    </>}
    <ComputeTargets snapshot={snapshot} current={!app.loading&&!app.readError}/>
    <Storage key={[app.session?.token,snapshot.pool_sha256,app.session?.access.allIn,app.session?.access.trusted].join('/')}
      app={app} poolHash={snapshot.pool_sha256}/>
  </div>
}
