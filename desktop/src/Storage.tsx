import { useRef, useState } from 'react'
import { AlertCircle, BrushCleaning, LoaderCircle, ScanSearch } from 'lucide-react'
import { absolute, elapsed, formatNum } from './model'
import { Host } from './ui'
import type { App } from './useSpool'

type Totals={files:number;bytes:number}
type Plan={
  version:1; observed_at:number; platform:'macos'|'linux'|'windows'
  state:'preview'|'applied'|'changed'|'blocked'|'partial'
  plan_sha256:string; scanned_files:number; eligible_files:number; eligible_bytes:number
  reclaimed_files:number; reclaimed_bytes:number; skipped_files:number; truncated:boolean
  categories:{inventory:Totals; scratch:Totals}
}
export type StorageObservation=Plan|{scan_failed:true}
type Observation=StorageObservation
type Report={version:1; as_of:number; pool_sha256:string; machines:Record<string,Observation>}
type Scope={host:string; hash:string}

const number=new Intl.NumberFormat(undefined,{maximumFractionDigits:1})
export function bytes(value:number|null|undefined){
  if(value==null)return '—'
  const units=['B','KiB','MiB','GiB','TiB','PiB']
  let i=0
  while(value>=1024&&i<units.length-1){value/=1024;i++}
  return number.format(value)+' '+units[i]
}
function files(n:number){return formatNum(n)+(n===1?' file':' files')}
function ready(row:Observation):row is Plan{
  return !('scan_failed' in row)&&row.version===1&&row.state==='preview'&&!row.truncated&&row.eligible_files>0&&
    /^[a-f0-9]{64}$/.test(row.plan_sha256)
}
function label(row:Plan){
  if(row.truncated)return 'Scan incomplete. Cleanup blocked.'
  if(row.state==='changed')return 'Plan changed. Preview again.'
  if(row.state==='blocked')return 'Cleanup blocked.'
  if(row.state==='partial')return 'Partially cleaned. Preview again.'
  if(row.state==='applied')return 'Cleanup complete.'
  if(!row.eligible_files)return 'Nothing to clean.'
  return ready(row)?files(row.eligible_files):'Plan unavailable.'
}

function Evidence({row}:{row:Plan}){
  const result=row.state==='applied'||row.state==='partial'
  return <div className="storageEvidence">
    <b>{bytes(result?row.reclaimed_bytes:row.eligible_bytes)} {result?'reclaimed':ready(row)?'eligible':'found'}</b>
    <small className={row.truncated||['changed','blocked','partial'].includes(row.state)?'warn':row.state==='applied'?'good':''}>
      {result&&files(row.reclaimed_files)+' · '}{label(row)}
    </small>
  </div>
}
function Review({host,plan,busy,cancel,apply}:{host:string;plan:Plan;busy:boolean;cancel:()=>void;apply:()=>void}){
  const {inventory,scratch}=plan.categories
  return <div className="storageReview">
    <strong>Remove {files(plan.eligible_files)} from {host==='local'?'this computer':host}?</strong>
    <div className="storageBreakdown">
      <span>Inventory cache <b>{files(inventory.files)} · {bytes(inventory.bytes)}</b></span>
      <span>Scratch space <b>{files(scratch.files)} · {bytes(scratch.bytes)}</b></span>
    </div>
    <div className="storageAction">
      <p className="caption">This deletes the previewed files permanently. Spool rechecks the plan while idle before removing anything.</p>
      <div className="computeActions">
        <button className="btn" disabled={busy} onClick={cancel}>Cancel</button>
        <button className="btn storageDelete" disabled={busy} onClick={apply}>
          {busy?<LoaderCircle size={15} className="spin"/>:<BrushCleaning size={15}/>}
          {busy?'Cleaning…':'Remove '+bytes(plan.eligible_bytes)}
        </button>
      </div>
    </div>
  </div>
}

export function Storage({app,poolHash}:{app:App;poolHash:string}){
  const [machines,set]=useState<Record<string,Observation>|null>(null)
  const [review,choose]=useState<Scope|null>(null)
  const [busy,start]=useState<'preview'|'apply'|null>(null)
  const [error,fail]=useState('')
  const pending=useRef(false)
  const trusted=!!app.session?.access.trusted
  const fleet=!!app.session?.access.allIn
  const disabled=!!busy||app.pendingOp
  // The native bridge accepts a single host and its exact preview hash. Consume
  // the preview even if a write loses its receipt, so retries require a new scan.
  async function inspect(scope?:Scope){
    if(pending.current||!trusted||disabled)return
    if(scope){
      const row=machines?.[scope.host]
      if(!row||!ready(row)||row.plan_sha256!==scope.hash||scope!==review||(!fleet&&scope.host!=='local'))return
    }
    pending.current=true
    start(scope?'apply':'preview')
    fail('')
    if(!scope){choose(null);set(null)}
    try{
      const result=await app.call<Report>(scope?{op:'storage',host:scope.host,expectPlan:scope.hash}:{op:'storage'})
      const entries=Object.entries(result.machines)
      if(result.version!==1||result.pool_sha256!==poolHash||!entries.length||(!fleet&&entries.some(([host])=>host!=='local')))throw Error()
      if(!scope){set(result.machines);return}
      const [[host,row]]=entries
      if(entries.length!==1||host!==scope.host||'scan_failed' in row||row.state==='preview'||
        ((row.state==='applied'||row.state==='partial')&&row.plan_sha256!==scope.hash))throw Error()
      set(prev=>({...prev,[host]:row}))
    }catch{
      if(scope){
        set(prev=>({...prev,[scope.host]:{scan_failed:true}}))
        fail('Cleanup could not be confirmed on '+(scope.host==='local'?'this computer':scope.host)+'. Wait for active work to finish and preview again.')
      }else fail('Storage preview unavailable. Check the factory connection and retry.')
    }finally{
      choose(null)
      pending.current=false
      start(null)
    }
  }
  return <section className="storagePanel" aria-busy={!!busy} aria-label="Storage cleanup">
    <div className="sectionHead">
      <h2>Storage cleanup</h2>
      {trusted?<button className="btn" disabled={disabled} onClick={()=>void inspect()}>
        {busy==='preview'?<LoaderCircle className="spin" size={15}/>:<ScanSearch size={15}/>}
        {busy==='preview'?'Scanning…':machines?'Preview again':'Preview cleanup'}
      </button>:<button className="btn" onClick={app.requireTrust}>Review access</button>}
    </div>
    <p className="caption">Preview Spool inventory caches and scratch files older than a week {fleet?'across connected machines':'on this computer'}. Workspaces, models, logs and recovery data stay untouched.</p>
    {error&&<p className="computeWarning" role="alert"><AlertCircle size={15}/>{error}</p>}
    {trusted&&machines&&<div className="storageMachines" aria-live="polite">
      {Object.entries(machines).sort(([a],[b])=>a==='local'?-1:b==='local'?1:a.localeCompare(b)).map(([host,row])=>{
        const plan='scan_failed' in row?null:row
        const open=review?.host===host&&review.hash===plan?.plan_sha256
        return <div key={host} className="storageMachine">
          <div className="storageRow">
            <div>
              <Host name={host==='local'?null:host}/>
              {plan&&<small title={absolute(plan.observed_at)}>{formatNum(plan.scanned_files)} scanned · {formatNum(plan.skipped_files)} skipped · {elapsed(plan.observed_at,app.now)}</small>}
            </div>
            {plan?<Evidence row={plan}/>:<span className="warn">Scan unavailable</span>}
            {ready(row)&&!open&&<button className="btn" aria-label={'Review cleanup on '+(host==='local'?'this computer':host)}
              disabled={disabled} onClick={()=>choose({host,hash:row.plan_sha256})}>Review</button>}
          </div>
          {open&&ready(row)&&<Review host={host} plan={row} busy={busy==='apply'} cancel={()=>choose(null)} apply={()=>void inspect(review)}/>}
        </div>
      })}
    </div>}
  </section>
}
