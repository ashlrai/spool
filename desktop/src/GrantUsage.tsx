import { useRef, useState } from 'react'
import { Clock3, ExternalLink, Gauge, RefreshCw, Timer } from 'lucide-react'
import { absolute, duration, elapsed, meterName, percent, readingValid, workerName } from './model'
import type { GrantSource, NativeUsage, Reading } from './types'
import { ResourceName } from './ui'
import { useReport } from './useReport'
import type { App } from './useSpool'

type Meter=NativeUsage<GrantSource>
const binding=/^[a-f0-9]{64}$/
const validInterval=(n:number)=>Number.isInteger(n)&&n>=60&&n<=3600&&n%60===0

// Snapshot evidence can update the display while the native monitor runs.
// It never supplies a binding for a command, even after restoring a workspace.
function latestCheck(windows:Record<string,Reading>,pin:string|undefined,mapping:Meter|null,now:number){
  if(!pin||!binding.test(pin))return null
  const matches=Object.entries(windows).filter(([,r])=>r.kind==='observed'&&r.grant_check?.binding_sha256===pin)
  if(matches.length!==1)return null
  const [window,row]=matches[0]
  const {status,checked_at:at,interval_seconds:interval}=row.grant_check!
  if(!Number.isSafeInteger(at)||at<=0||at>now||!validInterval(interval)||
    mapping&&(mapping.window!==window||mapping.interval_seconds!==interval))return null
  // Don't redisplay an older balance while a failed check is reaching the
  // snapshot. A newer native check supersedes the last explicit inspection.
  const compare=mapping&&at<=mapping.as_of?mapping:null
  if(status==='inactive'||status==='unavailable'){
    if(row.unavailable_at!==at||row.observed_at!==null&&row.observed_at>at||compare?.available||
      compare&&(compare.status==='inactive'||compare.status==='unavailable')&&compare.status!==status)return null
    return {window,interval,next:at+interval,status,fresh:null,expired:false}
  }
  const {observed_remaining_bps:bps,reset_at:end}=row
  if(status!=='observed'||row.observed_at!==at||row.unavailable_at!=null||
    compare&&(!compare.available||compare.observed_at!==at||compare.remaining_bps!==bps||compare.reset_at!==end))return null
  const fresh=bps!==null&&Number.isInteger(bps)&&bps>0&&bps<=10000&&end!==null&&end>now&&
    row.valid_until&&readingValid(row,now)?{at,end,bps}:null
  return {window,interval,next:Math.min(at+interval,row.valid_until??0),status,fresh,expired:end!==null&&end<=now}
}

function GrantCard({app,source}:{app:App;source:GrantSource}){
  const snapshot=app.snapshot!,poolSha256=snapshot.pool_sha256,now=app.now
  const label=workerName(source),saved=app.session!.grantBindings?.[source]
  const [review,setReview]=useState('')
  const toggle=useRef<HTMLButtonElement>(null)
  const [requested,setRequested]=useState<string>()
  // Even a local profile inspection needs a click. Only the native scheduler
  // can refresh a reviewed binding in the background.
  const {data,error,busy,load}=useReport<Meter>(app,null)
  const blocked=busy||app.pendingOp
  const inspect={op:'grantUsage' as const,source,poolSha256}
  function check(openUsage?:boolean){
    if(openUsage!==undefined&&(!mapping||changed))return
    const bindingSha256=openUsage===undefined?undefined:mapping?.binding_sha256
    setReview('');setRequested(bindingSha256)
    void app.perform(async()=>{
      await load(bindingSha256?{...inspect,bindingSha256,openUsage}:inspect)
      if(bindingSha256)void app.pull()
    })
  }
  function monitor(bindingSha256:string|null){
    if(bindingSha256&&(changed||bindingSha256!==mapping?.binding_sha256))return
    setReview('')
    void app.monitorUsage({op:'grantMonitor',source,poolSha256,bindingSha256})
  }

  const row=data&&snapshot.windows[data.window]
  const mapping=!error&&data?.version===1&&data.source===source&&data.native&&
    ['ready','observed','not_due','unavailable','inactive'].includes(data.status)&&
    binding.test(data.binding_sha256)&&validInterval(data.interval_seconds)&&(!requested||requested===data.binding_sha256)&&
    row?.kind==='observed'?data:null
  const changed=!!saved&&!!mapping&&saved!==mapping.binding_sha256
  const missing=!mapping&&!!(data||error)
  const pin=mapping?.binding_sha256??saved
  const record=changed||missing?null:latestCheck(snapshot.windows,pin,mapping,now)
  const due=record&&record.next<=now
  const overdue=due&&record.status!=='observed'
  const inactive=record?.status==='inactive'&&!due
  const failed=record?.status==='unavailable'&&!due
  const expired=record?.expired
  const fresh=busy?null:record?.fresh
  const state=busy?requested?'Checking…':'Reading the setup…':
    missing?'Look at the setup':changed?'Setup changed':inactive?'No credit to use now':
    failed?'Could not be read':expired?'Credit has ended':fresh?'Current':
    overdue?'Check due':record||mapping?.observed_at?'Last reading is too old':
    mapping?'No reading yet':saved?'Regular checks are on':'Not checked'
  const seconds=record?.interval??mapping?.interval_seconds
  const interval=seconds===60?'every minute':'every '+(seconds??0)/60+' minutes'
  const stop=saved&&<button className="link" disabled={blocked} onClick={()=>monitor(null)}>Stop regular checks</button>
  const reload=<button className={mapping?'link':'btn'} disabled={blocked} onClick={()=>check()}>{mapping||missing?'Read the setup again':'Show credit'}</button>
  return <section className="benefit grantCard" aria-label={label+' API grants'}>
    <div className="benefitTop">
      <h2><ResourceName id={source}>{label}</ResourceName></h2>
      <span className={'status spacer '+(fresh?'good':changed||failed||missing?'warn':'dim')} role="status">{state}</span>
    </div>
    <p>{source==='anthropic'?'Claude Console · Billing':'OpenAI Platform · Credit grants'}</p>
    {mapping||record?<>
      <div className="benefitStats">
        <div><span><Gauge size={14}/>Left</span><strong>{fresh?percent(fresh.bps/100):'—'}</strong>
          <small>{fresh?'Read '+elapsed(fresh.at,now).toLowerCase():'No current reading'}</small></div>
        <div><span><Clock3 size={14}/>Ends in</span><strong>{fresh?duration(fresh.end-now):'—'}</strong>
          <small>{fresh?absolute(fresh.end):'Not known'}</small></div>
      </div>
      {!busy&&(changed?<p role="alert">This is not the setup you allowed. Stop the regular checks, then start them again if it is right.</p>:
        inactive?<p>The page shows no credit of this organization that can be used. Check again once you have one.</p>:
        failed?<p role="alert">Look at the page in Chrome. Is it signed in to the right organization, and does it show the credits? Then check again.</p>:
        expired?<p>Check again to see if there is a new one.</p>:
        !fresh?<p>Check again for a current reading.</p>:null)}
      <p className="wrap">Under Allowances this is <b>{meterName(mapping?.window??record!.window)}</b>.</p>
      {mapping&&!changed&&<div className="benefitTop">
        <button className="btn" disabled={blocked} onClick={()=>check(false)}><RefreshCw size={14}/>Check now</button>
        <button className="btn" disabled={blocked} onClick={()=>check(true)}><ExternalLink size={14}/>Open and check</button>
      </div>}
      <div className="grantMonitor">
        {saved&&!changed&&<p className="benefitTop"><Timer size={14}/>
          {'Checked '+interval}{record&&!overdue&&' · '+(due?'Check due':'next in '+duration(record.next-now))}
        </p>}
        <div className="benefitTop">
          {stop||mapping&&<button ref={toggle} className="link" disabled={blocked} aria-expanded={review===mapping.binding_sha256}
            onClick={()=>setReview(review===mapping.binding_sha256?'':mapping.binding_sha256)}>Check regularly</button>}
          <span className="push"/>{reload}
        </div>
        {!saved&&mapping&&review===mapping.binding_sha256&&<>
          <p>Check {label} {interval} while Spool is open? This only reloads the page you left open.</p>
          <div className="benefitTop"><button className="btn primary" disabled={blocked}
            onClick={()=>monitor(review)}>Turn on</button>
            <button className="link" disabled={blocked} onClick={()=>{setReview('');toggle.current?.focus()}}>Cancel</button></div>
        </>}
      </div>
    </>:missing&&<p role="alert">The file browser.json beside the pool has to name the {label} organization{source==='anthropic'?', the credit':''} and the limit it fills.</p>}
    {!mapping&&!record&&<div className="benefitTop">{reload}{stop}</div>}
  </section>
}

export function GrantUsage({app}:{app:App}){
  return <div className="grantUsage">
    <h2>Organization API credits</h2>
    <p>Spool reads them on each provider’s billing page in Chrome and shows the credit that ends first. A subscription has its own limits.</p>
    <div className="grantCards">
      <GrantCard app={app} source="anthropic"/>
      <GrantCard app={app} source="openai"/>
    </div>
    <p>“Check now” and regular checks reload the page you left open. Only “Open and check” opens it or brings it forward.
      Spool never buys anything. It cannot see whether your API key belongs to this organization or what it may spend, so look at both there.</p>
  </div>
}
