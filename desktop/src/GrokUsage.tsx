import { useState } from 'react'
import { Clock3, ExternalLink, Gauge, RefreshCw, Timer } from 'lucide-react'
import { absolute, duration, elapsed, percent, readingValid } from './model'
import { ResourceName } from './ui'
import { useReport, type Report } from './useReport'
import type { App } from './useSpool'

type Meter=Report&{
  version:1;source:'grok';binding_sha256:string;window:string;native:boolean
  status:'ready'|'observed'|'unavailable'|'not_due';interval_seconds:number
  as_of:number;next_at:number;observed_at:number|null;available:boolean;remaining_bps:number|null;reset_at:number|null
}

export function GrokUsage({app}:{app:App}){
  const s=app.snapshot!,pool=s.pool_sha256,now=app.now
  const saved=app.session!.grokBinding
  const [review,setReview]=useState('')
  // The timer only reads local metadata. The native supervisor owns due checks.
  const inspect={op:'grokUsage' as const,poolSha256:pool}
  const {data,error,busy,load}=useReport<Meter>(app,inspect,saved?15000:0)
  const blocked=busy||app.pendingOp
  const stop=saved&&<button className="btn" disabled={blocked}
    onClick={()=>void app.monitorGrok(pool,null)}>Stop monitoring</button>
  const reading=data&&s.windows[data.window]
  if(error||!data?.native||!reading||reading.kind!=='observed'){
    return <section className="benefit" aria-label="Grok weekly usage">
      <div className="benefitTop"><h2><ResourceName id="grok">Grok weekly usage</ResourceName></h2>{stop}</div>
      {busy?<p role="status">Reviewing the local meter…</p>:<>
        <p role="alert">{saved?'Cannot verify the saved mapping. ':''}Check the weekly Grok mapping in the private browser.json beside this pool.
          Use an observed window and keep the account label in that file.</p>
        <button className="btn" onClick={()=>{setReview('');void load(inspect)}}>Review mapping again</button>
      </>}
    </section>
  }
  const pin=data.binding_sha256,changed=!!saved&&saved!==pin
  const minutes=data.interval_seconds/60
  const interval=minutes===1?'every minute':'every '+minutes+' minutes'
  const due=data.next_at<=now
  const at=data.observed_at
  const stale=at!==null&&(!data.available||at>now||data.reset_at!==null&&data.reset_at<=now||
    (reading.observed_at===at?!readingValid(reading,now):s.as_of>data.as_of))
  const failed=data.status==='unavailable'||!data.available&&!due
  const current=!changed&&!failed&&!stale&&data.available&&at!==null&&data.remaining_bps!==null
  const state=changed?'Mapping changed':failed?'Check unavailable':stale?'Stale reading':due?'Check due':current?'Current':'No reading'
  async function check(openUsage:boolean){
    setReview('')
    await load({...inspect,bindingSha256:pin,openUsage})
    void app.pull()
  }
  return <section className="benefit" aria-label="Grok weekly usage">
    <div className="benefitTop">
      <h2><ResourceName id="grok">Grok weekly usage</ResourceName></h2>
      <span className="subtle" role="status">{busy?'Checking…':state}</span>
      <span className="push"/>
      {!changed&&<>
        <button className="btn" disabled={blocked} onClick={()=>void check(false)}>
          <RefreshCw size={14} className={busy?'spin':''}/>Check now</button>
        <button className="btn" disabled={blocked} onClick={()=>void check(true)}>
          <ExternalLink size={14}/>Open and check</button>
      </>}
    </div>
    <div className="benefitStats">
      <div><span><Gauge size={15}/>Weekly usage</span>
        <strong>{current?percent((10000-data.remaining_bps!)/100):'—'}</strong>
        <small>{at!==null?'Last reading · '+elapsed(at,now):'No reading yet'}</small></div>
      <div><span><Clock3 size={15}/>Weekly reset</span>
        <strong>{current&&data.reset_at?duration(data.reset_at-now):'—'}</strong>
        <small>{current&&data.reset_at?absolute(data.reset_at):'Awaiting a fresh meter'}</small></div>
      <div><span><Timer size={15}/>Refresh due</span>
        <strong>{changed?'—':due?'Now':duration(data.next_at-now)}</strong>
        <small>{changed?'Review required':saved?'Monitoring · '+interval:'Monitoring off'}</small></div>
    </div>
    <div className="benefitTop">
      <p className="wrap">Window <b>{data.window}</b> · Mapping <code>{pin.slice(0,12)}</code> · Pool <code>{pool.slice(0,12)}</code></p>
      <span className="push"/>
      {saved?stop:review!==pin&&<button className="btn" disabled={blocked} onClick={()=>setReview(pin)}>Review monitoring</button>}
    </div>
    {changed?<p role="alert">The saved mapping no longer matches this meter. Stop monitoring and review the new mapping to resume.</p>:<>
      {!saved&&review===pin&&<div className="benefitTop">
        <b className="wrap">Monitor {data.window} on this Mac?</b>
        <button className="btn primary" disabled={blocked} onClick={()=>{setReview('');void app.monitorGrok(pool,pin)}}>Enable monitoring</button>
        <button className="link" disabled={blocked} onClick={()=>setReview('')}>Cancel</button>
      </div>}
      {(stale||failed)&&<p role="alert">No fresh balance. Check the signed-in account and the weekly meter in Chrome.</p>}
      <p>Monitoring checks this meter {interval} while Spool is open. It never opens or raises a window.
        A different mapping requires a new review.</p>
      <p>Check now reloads an existing Grok usage tab. Open and check can open or raise a dedicated Chrome window.
        Both require Accessibility access on this Mac.</p>
    </>}
    <button className="link" disabled={blocked} onClick={()=>{setReview('');void load(inspect)}}>Reload local mapping</button>
  </section>
}
