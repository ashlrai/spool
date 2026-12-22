import { useState } from 'react'
import { Clock3, ExternalLink, RefreshCw, Timer } from 'lucide-react'
import { absolute, duration, elapsed, percent, readingValid, workerName } from './model'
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
  const state=busy?requested?'Checking Chrome…':'Inspecting mapping…':
    missing?'Mapping unavailable':changed?'Mapping changed':inactive?'No eligible grant':
    failed?'Check unavailable':expired?'Grant expired':fresh?mapping?'Verified reading':'Recorded reading':
    overdue?'Check due':record||mapping?.observed_at?'Stale reading':
    mapping?'No verified reading':saved?'Monitoring saved':'Monitoring off'
  const seconds=record?.interval??mapping?.interval_seconds
  const interval=seconds===60?'every minute':'every '+(seconds??0)/60+' minutes'
  const stop=saved&&<button className="link" disabled={blocked} onClick={()=>monitor(null)}>Stop monitoring</button>
  const reload=<button className={mapping?'link':'btn'} disabled={blocked} onClick={()=>check()}>Inspect mapping</button>
  return <section className="benefit grantCard" aria-label={label+' API grants'}>
    <div className="benefitTop">
      <h2><ResourceName id={source}>{label}</ResourceName></h2>
      <span className={'status spacer '+(fresh?'good':changed||failed||missing?'warn':'dim')} role="status">{state}</span>
    </div>
    <p>{source==='anthropic'?'Claude Console · Billing':'OpenAI Platform · Credit grants'}</p>
    {mapping||record?<>
      <div className="benefitStats">
        <div><span>Grant remaining</span><strong>{fresh?percent(fresh.bps/100):'—'}</strong>
          <small>{fresh?'Last reading · '+elapsed(fresh.at,now):'Awaiting verification'}</small></div>
        <div><span><Clock3 size={14}/>Expires in</span><strong>{fresh?duration(fresh.end-now):'—'}</strong>
          <small>{fresh?absolute(fresh.end):'No verified expiry'}</small></div>
      </div>
      {!busy&&(changed?<p role="alert">Stop monitoring and review this new mapping before checking grants.</p>:
        inactive?<p>No active grant matched the configured organization and scope. A later award needs a new reading.</p>:
        failed?<p role="alert">Check the signed-in organization, grant table and Mac access, then try again.</p>:
        expired?<p>Check the grant table again. A new grant needs its own verified balance and expiry.</p>:
        !fresh?<p>Inspect the mapping and check the tab for a fresh balance.</p>:null)}
      <p className="wrap">Window <b>{mapping?.window??record?.window}</b> · Mapping <code>{pin?.slice(0,12)}</code></p>
      {mapping&&!changed&&<div className="benefitTop">
        <button className="btn" disabled={blocked} onClick={()=>check(false)}><RefreshCw size={14}/>Check tab</button>
        <button className="btn" disabled={blocked} onClick={()=>check(true)}><ExternalLink size={14}/>Open and check</button>
      </div>}
      <div className="grantMonitor">
        {!changed&&<p className="benefitTop"><Timer size={14}/>
          {saved?'Monitoring · '+interval:'Monitoring off'}
          {saved&&record&&!overdue&&' · '+(due?'Check due':'Due in '+duration(record.next-now))}
        </p>}
        <div className="benefitTop">
          {stop||mapping&&review!==mapping.binding_sha256&&<button className="link" disabled={blocked}
            onClick={()=>setReview(mapping.binding_sha256)}>Review monitoring</button>}
          <span className="push"/>{reload}
        </div>
        {!saved&&mapping&&review===mapping.binding_sha256&&<>
          <p>Check {label} {interval} while Spool is open on this Mac? Monitoring only reloads an existing tab.
            Changing the mapping requires a new review.</p>
          <div className="benefitTop"><button className="btn primary" disabled={blocked}
            onClick={()=>monitor(review)}>Enable monitoring</button>
            <button className="link" disabled={blocked} onClick={()=>setReview('')}>Cancel</button></div>
        </>}
      </div>
    </>:missing&&<p role="alert">Check the {label} organization{source==='anthropic'?' and grant label':''} in the private
      <code> browser.json</code> beside this pool. Map credit to an observed window.</p>}
    {!mapping&&!record&&<div className="benefitTop">{reload}{stop}</div>}
  </section>
}

export function GrantUsage({app}:{app:App}){
  return <div className="grantUsage">
    <h2>Organization API credits</h2>
    <p>Sign in to each API console in Chrome. Claude and ChatGPT subscriptions have separate limits.
      Each percentage covers one eligible grant with the earliest expiry.</p>
    <div className="grantCards">
      <GrantCard app={app} source="anthropic"/>
      <GrantCard app={app} source="openai"/>
    </div>
    <p>Inspect mapping reads local settings and recorded usage for pool <code>{app.snapshot!.pool_sha256.slice(0,12)}</code>.
      Check tab reloads a dedicated Chrome tab. Open and check can open or raise its window.</p>
    <p>Verify the API key’s organization and spending limits separately. These checks never buy credits or authorize API spending.</p>
  </div>
}
