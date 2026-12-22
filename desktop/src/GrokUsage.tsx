import { useRef, useState } from 'react'
import { Clock3, ExternalLink, Gauge, RefreshCw, Timer } from 'lucide-react'
import { absolute, duration, elapsed, meterName, percent, readingValid } from './model'
import { ResourceName } from './ui'
import type { NativeUsage } from './types'
import { useReport } from './useReport'
import type { App } from './useSpool'

export function GrokUsage({app}:{app:App}){
  const s=app.snapshot!,pool=s.pool_sha256,now=app.now
  const saved=app.session!.grokBinding
  const [review,setReview]=useState('')
  const toggle=useRef<HTMLButtonElement>(null)
  const answer=()=>{setReview('');toggle.current?.focus()}
  // The timer only reads local metadata. The native supervisor owns due checks.
  const inspect={op:'grokUsage' as const,poolSha256:pool}
  const {data,error,busy,load}=useReport<NativeUsage<'grok'>>(app,inspect,saved?15000:0)
  const monitor=(bindingSha256:string|null)=>app.monitorUsage({op:'grokMonitor',poolSha256:pool,bindingSha256})
  const blocked=busy||app.pendingOp
  const stop=saved&&<button className="btn" disabled={blocked}
    onClick={()=>void monitor(null)}>Stop regular checks</button>
  const reading=data&&s.windows[data.window]
  if(error||!data?.native||!reading||reading.kind!=='observed'){
    return <section className="benefit" aria-label="Grok weekly usage">
      <div className="benefitTop"><h2><ResourceName id="grok">Grok weekly usage</ResourceName></h2>{stop}</div>
      {busy?<p role="status">Reading the setup…</p>:<>
        <p role="alert">The file browser.json beside the pool has to say which Grok account this is and which limit it fills.</p>
        <button className="btn" onClick={()=>{setReview('');void load(inspect)}}>Read the setup again</button>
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
  const state=changed?'Setup changed':failed?'Could not be read':stale?'Last reading is too old':due?'Check due':current?'Current':'No reading yet'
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
      <div><span><Gauge size={15}/>Left this week</span>
        <strong>{current?percent(data.remaining_bps!/100):'—'}</strong>
        <small>{at!==null?'Read '+elapsed(at,now).toLowerCase():'No reading yet'}</small></div>
      <div><span><Clock3 size={15}/>Resets in</span>
        <strong>{current&&data.reset_at?duration(data.reset_at-now):'—'}</strong>
        <small>{current&&data.reset_at?absolute(data.reset_at):'Not known'}</small></div>
      <div><span><Timer size={15}/>Next check</span>
        <strong>{changed?'—':!saved?'By hand':due?'Now':duration(data.next_at-now)}</strong>
        <small>{changed?'Stopped':saved?'Checked '+interval:'Regular checks are off'}</small></div>
    </div>
    <div className="benefitTop">
      <p className="wrap">Under Allowances this is <b>{meterName(data.window)}</b>.</p>
      <span className="push"/>
      {saved?stop:<button ref={toggle} className="btn" disabled={blocked} aria-expanded={review===pin} onClick={()=>setReview(review===pin?'':pin)}>Check regularly</button>}
    </div>
    {changed?<p role="alert">This is not the setup you allowed. Stop the regular checks, then start them again if it is right.</p>:<>
      {!saved&&review===pin&&<div className="benefitTop">
        <b className="wrap">Check {meterName(data.window)} {interval} while Spool is open?</b>
        <button className="btn primary" disabled={blocked} onClick={()=>{answer();void monitor(pin)}}>Turn on</button>
        <button className="link" disabled={blocked} onClick={answer}>Cancel</button>
      </div>}
      {(stale||failed)&&<p role="alert">Look at the Grok page in Chrome. Is it signed in to the right account, and does it show the week? Then check again.</p>}
      <p>“Check now” and regular checks reload the Grok page you left open in Chrome. Only “Open and check” opens it or brings it forward.</p>
    </>}
    <button className="link" disabled={blocked} onClick={()=>{setReview('');void load(inspect)}}>Read the setup again</button>
  </section>
}
