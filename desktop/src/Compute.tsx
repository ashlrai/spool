import { useMemo, useState, type KeyboardEvent, type MouseEvent } from 'react'
import { Activity, AlertCircle, ArrowLeftRight, ArrowRight, Cpu, HardDrive, MemoryStick, RefreshCw } from 'lucide-react'
import { useLasting } from './lasting'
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
}
type Forecast = {bytes_per_hour:number; full_at:number|null}|null
type Machine = {sample:ComputeSample|null; scan_failed:boolean; fresh:boolean; workers:string[]; trend:ComputeSample[]; disk_forecast?:Forecast
  idle_models?:string[]}
type Share = {cores_in_use:number; cores_allowed:number; cores_left:number; work_waits:boolean}
export type ComputeReport = {version:1; as_of:number; pool_sha256:string; machines:Record<string,Machine>; spool?:Share}
type Props = {
  app:App
  data:ComputeReport|null; snapshot:Snapshot; busy:boolean; monitoring:boolean
  onRefresh:()=>void; onSettings:()=>void; onCores:(cores:number)=>void
}

const systems = {macos:'macOS',windows:'Windows',linux:'Linux'}
export const pressureTones = {normal:'good',elevated:'warn',critical:'bad',unknown:'dim'} as const
const tracks = [
  {id:'cpu',label:'CPU busy',icon:Cpu},
  {id:'ram',label:'RAM used',icon:MemoryStick},
  {id:'swap',label:'Swap used',icon:ArrowLeftRight},
  {id:'disk',label:'Disk free',icon:HardDrive},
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
function value(s:ComputeSample|null,id:Metric){
  const n=s?metric(s,id):null
  if(n==null)return '—'
  return id==='cpu'?number.format(n/100)+'%':bytes(n)
}
function history(m:Machine){
  const samples=new Map(m.trend.map(s=>[s.observed_at,s]))
  if(m.sample)samples.set(m.sample.observed_at,m.sample)
  return [...samples.values()].sort((a,b)=>a.observed_at-b.observed_at).slice(-30)
}
function fresh(m:Machine,now:number){
  return !!m.sample&&m.fresh&&!m.scan_failed&&now-m.sample.observed_at<=45
}
/** An older reading keeps its word and says its age, but raises no alarm. */
function state(m:Machine,now:number){
  if(m.scan_failed)return {label:'Check failed',tone:'warn'}
  if(!m.sample)return {label:'Not checked',tone:'dim'}
  return {label:pretty(m.sample.pressure),tone:fresh(m,now)?pressureTones[m.sample.pressure]:'dim'}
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

function Line({trace,index}:{trace:Trace;index?:number}){
  const point=index===undefined?null:trace.points[index]
  return <span className={'computeLine '+trace.id} aria-hidden>
    <svg viewBox="0 0 100 100" preserveAspectRatio="none">
      <path d={trace.area} fill="currentColor" opacity=".09"/>
      <path d={trace.line} stroke="currentColor" strokeWidth="1.6" strokeLinejoin="round" vectorEffect="non-scaling-stroke" fill="none"/>
      <path d={trace.dots} stroke="currentColor" strokeWidth="3" strokeLinecap="round" vectorEffect="non-scaling-stroke" fill="none"/>
    </svg>
    {point&&<i style={{left:point.x+'%',top:point.y+'%'}}/>}
  </span>
}

function FleetMetric({rows,id,sample}:{rows:ComputeSample[];id:Metric;sample:ComputeSample|null}){
  const trace=useMemo(()=>rows.length>=2?series(rows,id):null,[rows,id])
  return <span className="computeValue">
    {trace&&trace.line&&<Line trace={trace}/>}
    <span>{value(sample,id)}</span>
  </span>
}

function History({rows,latest,forecast}:{rows:ComputeSample[];latest:boolean;forecast?:Forecast}){
  const [hover,setHover]=useState<number|null>(null)
  const [pin,setPin]=useState<number|null>(null)
  const plots=useMemo(()=>tracks.map(t=>series(rows,t.id)),[rows])
  const end=rows.length-1
  const pinned=rows.findIndex(r=>r.observed_at===pin)
  const selected=pinned>=0?pinned:hover!=null&&hover<=end?hover:end
  const row=rows[selected]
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
  const details=[
    [row.cpu_threads+' threads',row.load_1m==null?'Load unavailable':'1m load '+number.format(row.load_1m)],
    [bytes(row.ram_total_bytes)+' total',row.ram_available_bytes==null?'Available unknown':bytes(row.ram_available_bytes)+' available'],
    [row.swap_total_bytes===0?'None allocated':row.swap_total_bytes==null?'Total unknown':bytes(row.swap_total_bytes)+' allocated',
      row.swap_out_bytes_per_sec==null?'Rate unavailable':rate(row.swap_out_bytes_per_sec)+' out'],
    [row.disk_total_bytes==null?'Size unavailable':bytes(row.disk_total_bytes)+' total',row.disk_available_bytes==null?'Home volume':bytes(row.disk_free_bytes)+' at once'],
  ]
  return <div className="computeHistory">
    <div className="computeInspect">
      <span>{rows.length} {end?'readings':'reading'}</span>
      {end>0&&<span className="computeHint">{pinned>=0?'Use arrows to step through readings':'Click to pin or use arrow keys'}</span>}
      <span className="push"/>
      {pinned>=0&&<button className="link" onClick={follow}>Latest</button>}
      <time title={absolute(row.observed_at)} dateTime={new Date(row.observed_at*1000).toISOString()}>
        {pinned>=0?'Pinned ':selected<end?'Reading ':latest?'Latest ':'Saved '}{time}
      </time>
    </div>
    <div className="computePlot">
      <div className="computeLabels">{tracks.map(({id,label,icon:Icon},i)=>
        <div key={id} className={id}>
          <span><Icon size={14}/>{label}</span><strong>{value(row,id)}</strong>
          <small>{details[i][1]}</small>
        </div>)}</div>
      {end>0?<div className="computeScrub" role="slider" tabIndex={0} aria-label="Readings over time"
        aria-valuemin={1} aria-valuemax={rows.length} aria-valuenow={selected+1}
        aria-valuetext={absolute(row.observed_at)+', '+tracks.map(t=>t.label+' '+value(row,t.id)).join(', ')}
        onKeyDown={keyboard} onMouseMove={e=>{if(pinned<0)setHover(nearest(e))}}
        onMouseLeave={()=>setHover(null)} onClick={e=>choose(nearest(e))}>
        {plots.map(trace=><div key={trace.id} className="computeBand"><Line trace={trace} index={selected}/></div>)}
        <span aria-hidden className="computeCursor" style={{left:position(rows,selected)+'%'}}/>
      </div>:<div className="computeSingles">{plots.map(trace=>{
        const point=trace.points[0]
        return <div key={trace.id} className={'computeSingle '+trace.id} aria-hidden>
          <span>{point&&<i style={{width:(100-point.y)+'%'}}/>}</span>
        </div>
      })}</div>}
      <div className="computeDetails">{details.map(([first,second],i)=>
        <div key={tracks[i].id}><span>{first}</span><small>{second}</small></div>)}</div>
    </div>
    {end>0?<div className="computeAxis">
      <span title={absolute(rows[0].observed_at)}>{clock.format(rows[0].observed_at*1000)}</span>
      <span title={absolute(rows[end].observed_at)}>{clock.format(rows[end].observed_at*1000)}</span>
    </div>:<p className="caption">Check again to see how it changes.</p>}
    <div className="computeFacts">
      <span className="computeNarrow">RAM <b>{bytes(row.ram_total_bytes)}</b></span>
      <span className="computeNarrow">Swap allocated <b>{bytes(row.swap_total_bytes)}</b></span>
      <span className="computeNarrow">Disk capacity <b>{bytes(row.disk_total_bytes)}</b></span>
      <span>Memory pressure <b className={pressureTones[row.memory_pressure]}>{pretty(row.memory_pressure)}</b></span>
      <span>Disk pressure <b className={pressureTones[row.disk_pressure??'unknown']}>{pretty(row.disk_pressure??'unknown')}</b></span>
      {forecast?.full_at!=null&&<span>Disk full in <b className="warn">{duration(forecast.full_at-rows[end].observed_at)}</b> at {bytes(forecast.bytes_per_hour)} an hour</span>}
      {row.compressed_bytes!=null&&<span>Compressed <b>{bytes(row.compressed_bytes)}</b></span>}
      {row.commit_used_bytes!=null&&<span>Commit <b>{bytes(row.commit_used_bytes)} / {bytes(row.commit_limit_bytes)}</b></span>}
      {row.swap_in_bytes_per_sec!=null&&<span>Swap in <b>{rate(row.swap_in_bytes_per_sec)}</b></span>}
    </div>
  </div>
}

/** What Spool itself takes of this computer, and how much of it a person allows. */
function Work({share,busy,onCores}:{share:Share;busy:boolean;onCores:(cores:number)=>void}){
  const {cores_in_use:used,cores_allowed:allowed,cores_left:left}=share
  const all=allowed+left,usual=all-Math.floor(all/4)
  return <section className="intro" aria-label="What Spool uses">
    <div><p className="lead">Spool uses {used} of {count(allowed,'core')}{left>0&&`, ${left}\u00a0${left===1?'stays':'stay'}\u00a0yours`}</p>
      <p>For checks and builds here.{share.work_waits&&' Some wait until there is room.'} What you do yourself goes first.</p></div>
    <select aria-label="Cores that Spool may use" disabled={busy} value={allowed===usual?0:allowed} onChange={e=>onCores(Number(e.target.value))}>
      {Array.from({length:all},(_,i)=>i+1).map(n=>
        <option key={n} value={n===usual?0:n}>{count(n,'core')}{n===usual&&', as usual'}</option>)}
    </select>
  </section>
}

export function Compute({app,data,snapshot,busy,onRefresh,onSettings,onCores,monitoring}:Props){
  const [focus,setFocus]=useLasting<string>('compute.host','local')
  const report=data?.pool_sha256===snapshot.pool_sha256?data:null
  const machines=useMemo(()=>Object.entries(report?.machines??{})
    .sort(([a],[b])=>a==='local'?-1:b==='local'?1:a.localeCompare(b))
    .map(([id,m])=>({id,m,rows:history(m)})),[report])
  const now=Math.max(report?.as_of??0,Math.floor(Date.now()/1000))
  const read=Math.max(0,...machines.map(({m})=>m.sample?.observed_at??0))
  const selected=machines.find(item=>item.id===focus)??machines[0]
  const agents=(m:Machine)=>{const n=m.workers.filter(id=>Object.hasOwn(snapshot.workers,id)).length;return n+(n===1?' agent':' agents')}
  return <div className="view computeView">
    <h1>Compute</h1>
    {report?.spool&&<Work share={report.spool} busy={busy} onCores={onCores}/>}
    <div className="intro">
      <div><p>{read?'Read '+elapsed(read,now)+'.':'Not read yet.'} {!monitoring&&
        <button className="link" onClick={onSettings}>Monitor connected computers</button>}</p></div>
      <button className="btn" onClick={onRefresh} disabled={busy}>
        <RefreshCw size={15} className={busy?'spin':''}/>{busy?'Checking…':'Check computers'}
      </button>
    </div>
    {!selected||!machines.some(({m})=>m.sample||m.scan_failed)?<Empty icon={Activity} title={busy?'Checking…':'No computer was checked yet'}
      body="Check computers shows how busy each one is and how much memory and disk it has left. It starts no agent."/>:<>
      {/* What the row of a single computer says stands in its details below. */}
      {machines.length>1&&<section className="computeFleet" aria-label="Computers" aria-busy={busy}>
        <div aria-hidden className="computeGrid computeHeading">
          <span>Computer</span><span>CPU</span><span>RAM used</span><span>Swap used</span><span>Disk free</span><span>Pressure</span>
        </div>
        {machines.map(({id,m,rows})=>{
          const status=state(m,now)
          const s=m.sample
          return <button key={id} className="computeGrid computeMachine" aria-pressed={selected.id===id}
            aria-label={[hostName(id),status.label,...tracks.map(t=>t.label+' '+value(s,t.id))].join(', ')}
            onClick={()=>setFocus(id)}>
            <span className="computeIdentity" title={hostName(id)}>
              <Host name={id==='local'?null:id}/>
              <small>{s&&systems[s.platform]+', '}{agents(m)}</small>
            </span>
            {tracks.map(t=><FleetMetric key={t.id} rows={rows} id={t.id} sample={s}/>)}
            <span className="computeHealth">
              <span className={'status '+status.tone}><Dot tone={status.tone}/>{status.label}</span>
              {s&&<small title={absolute(s.observed_at)}>{elapsed(s.observed_at,now)}</small>}
            </span>
          </button>
        })}
      </section>}
      <section className="computeDetail" key={snapshot.pool_sha256+selected.id} aria-label={hostName(selected.id)+' details'}>
        <div className="sectionHead"><h2 title={hostName(selected.id)}>{hostName(selected.id)}</h2>
          {selected.m.workers.length>0&&
            <button className="link" onClick={()=>app.navigate('agents','"'+hostName(selected.id)+'"')}>{agents(selected.m)}<ArrowRight size={14}/></button>}
        </div>
        {selected.m.scan_failed&&<p className="computeWarning" role="status"><AlertCircle size={15}/>
          {selected.rows.length?'The last check failed. These readings are older.':'The check failed. Make sure that it answers and has Python 3, then try again.'}
        </p>}
        {selected.rows.length?<History rows={selected.rows} latest={fresh(selected.m,now)} forecast={selected.m.disk_forecast}/>:
          !selected.m.scan_failed&&<p className="caption">Not checked yet.</p>}
        {selected.m.idle_models?.map(words=><p key={words} className="caption">{words}</p>)}
      </section>
    </>}
    <Storage key={[app.session?.token,snapshot.pool_sha256,app.session?.access.allIn,app.session?.access.trusted].join('/')}
      app={app} poolHash={snapshot.pool_sha256}/>
  </div>
}
