import { useLayoutEffect, useRef, useState } from 'react'
import { ArrowRight, CheckCircle2, CircleAlert, LoaderCircle, Search, ServerCog } from 'lucide-react'
import type { App } from './useSpool'

type Status='custom'|'missing'|'current'|'update'|'unmanaged'|'unsafe'|'unavailable'|
  'installed'|'upgraded'|'changed'|'busy'|'unconfirmed'|'cancelled'
type Report={
  version:1;pool_sha256:string;host:string;worker_sha256:string;workers:string[];status:Status
  installed_sha256:string|null;review_sha256:string|null;backup_sha256:string|null
}
type Props={
  app:App;host:string;select:(host:string)=>void;machines:[string,{platform?:string}][]
  disabled:boolean;stale:boolean
}
const labels:Record<Status,[string,string]>={
  custom:['Set up by hand','These agents start with commands of their own. Look after them on that computer.'],
  missing:['Not there yet','These agents can work there once the file is installed.'],
  current:['Up to date','The file there is the one of this Spool.'],
  update:['Update ready','Spool knows the older file there, and keeps a copy of it.'],
  unmanaged:['Unknown file','Spool did not write the file there and leaves it alone. Look at it on that computer.'],
  unsafe:['Not safe to write','Check the owner, rights, links and copies of the file on that computer.'],
  unavailable:['No answer','Check the SSH connection and Python 3 on that computer.'],
  installed:['Installed','The file there is the one you reviewed. Each agent still needs its own sign-in.'],
  upgraded:['Updated','The new file and the copy of the old one are as you reviewed them.'],
  changed:['Something changed meanwhile','Check again to see what is there now.'],
  busy:['An agent works there','Nothing was changed. Try again once it is done.'],
  unconfirmed:['Not certain','The file may have changed. Check again before you do anything else.'],
  cancelled:['Cancelled','Check again to start anew.'],
}
const digest=(s:unknown):s is string=>typeof s==='string'&&/^[a-f0-9]{64}$/.test(s)
const destination='~/spool-home/worker.py'

// Validate the whole receipt against the selected computer. Only a fresh inspection
// can create an actionable review. A terminal result never grants another write.
function matches(row:Report,host:string,pool:string,routes:string[],previous:Report|null){
  if(row?.version!==1||Object.keys(row).length!==9||row.host!==host||row.pool_sha256!==pool||!digest(row.worker_sha256)||
    !Array.isArray(row.workers)||(row.workers.length===0)!==(row.status==='custom')||
    row.workers.some(w=>!routes.includes(w))||
    new Set(row.workers).size!==row.workers.length)return false
  const {status,installed_sha256:installed,worker_sha256:worker,backup_sha256:backup,review_sha256:review}=row
  if(previous){
    if(review!==null||worker!==previous.worker_sha256||row.workers.length!==previous.workers.length||
      !row.workers.every((w,i)=>previous.workers[i]===w))return false
    if(status==='installed')return previous.status==='missing'&&installed===worker&&backup===null
    if(status==='upgraded')return previous.status==='update'&&installed===worker&&backup===previous.installed_sha256
    return ['changed','busy','unsafe','unavailable','unconfirmed','cancelled'].includes(status)&&installed===null&&backup===null
  }
  if(backup!==null)return false
  if(status==='missing'||status==='update')return digest(review)&&
    (status==='missing'?installed===null:digest(installed))
  if(review!==null)return false
  if(status==='current')return installed===worker
  if(status==='unmanaged')return digest(installed)&&installed!==worker
  return ['custom','unsafe','unavailable'].includes(status)&&installed===null
}

export function PeerSetup({app,host,select,machines,disabled,stale}:Props){
  const {pool_sha256:pool,workers,queue,pending_reservations}=app.snapshot!
  const enabled=Object.entries(workers).filter(([,w])=>w.remote&&w.peer)
  const peers=machines.filter(([id,m])=>id.toLowerCase()!=='local'&&m.platform!=='windows'&&
    /^[A-Za-z0-9_.][A-Za-z0-9_.-]{0,254}$/.test(id)&&enabled.some(([,w])=>w.peer===id))
  const selected=peers.some(([id])=>id===host)
  const routes=enabled.filter(([,w])=>w.peer===host).map(([id])=>id).sort()
  const [report,setReport]=useState<Report|null>(null)
  const [error,setError]=useState('')
  const [pending,setPending]=useState('')
  const lock=useRef(false)
  const revision=useRef(0)
  const scope=JSON.stringify([pool,host,routes,selected,stale])
  useLayoutEffect(()=>{
    revision.current++
    setReport(null)
    setError('')
  },[scope])
  if(!peers.length)return null
  const blocked=!!pending||disabled||stale||app.pendingOp||!selected||!digest(pool)
  // Match the engine's idle check before presenting a write confirmation.
  const active=app.working||queue.consumer_active||pending_reservations>0
  const review=report?.review_sha256?report:null
  const success=report&&['current','installed','upgraded'].includes(report.status)
  const backup=report?.status==='update'?report.installed_sha256:report?.backup_sha256

  async function request(prior:Report|null){
    if(blocked||lock.current||prior&&(active||!prior.review_sha256||prior!==review))return
    const ticket=revision.current
    lock.current=true
    setReport(null)
    setError('')
    setPending(prior?'Waiting for your answer, then checking '+host+'…':'Asking '+host+'…')
    try{
      const result=await app.call<Report>({op:'peerSetup',poolSha256:pool,host,
        ...(prior?.review_sha256?{expect:prior.review_sha256}:{})})
      if(ticket!==revision.current)return
      if(!matches(result,host,pool,routes,prior))throw Error()
      setReport(result)
    }catch{
      if(ticket===revision.current)setError(prior?labels.unconfirmed[1]:'The answer could not be verified. Check the name in your SSH settings and try again.')
    }finally{
      lock.current=false
      setPending('')
    }
  }

  return <section className="amPeer" aria-label="Agents on another computer">
    <div className="amPeerHead">
      <h3><ServerCog size={16}/>Agents on another computer</h3>
      <select aria-label="Other computer" value={selected?host:''} onChange={e=>select(e.target.value)}>
        <option disabled value="">Choose a computer</option>
        {peers.map(([id])=><option key={id}>{id}</option>)}
      </select>
      <button className="btn" disabled={blocked} onClick={()=>void request(null)}>
        {pending?<LoaderCircle className="spin" size={14}/>:<Search size={14}/>}{report||error?'Check again':'Check file'}
      </button>
    </div>
    {pending?<p role="status">{pending}</p>:stale?<p role="alert">Check sign-ins first. This page is not current.</p>:
      error?<p role="alert">{error}</p>:!report?<p>They need two small files of Spool there. A check changes nothing.</p>:
      <div className="amPeerResult">
        <div role="status" className={'amPeerState '+(success?'good':review||report.status==='cancelled'?'':'warn')}>
          {success?<CheckCircle2 size={15}/>:!review&&report.status!=='cancelled'?<CircleAlert size={15}/>:null}
          <strong>{labels[report.status][0]} · {host}</strong>
        </div>
        <p>{labels[report.status][1]}</p>
        {report.workers.length>0&&<p>Agents · <b>{report.workers.join(' · ')}</b></p>}
        {(review||success||report.status==='unmanaged')&&<dl>
          <dt>File</dt><dd>{destination}</dd>
          {report.installed_sha256&&<><dt>SHA-256 there now</dt><dd>{report.installed_sha256}</dd></>}
          {review&&<><dt>SHA-256 of the new file</dt><dd>{report.worker_sha256}</dd></>}
          {backup&&<><dt>{review?'Copy it will keep':'Copy it kept'}</dt><dd>~/spool-home/.worker-{backup}.bak</dd></>}
          {review&&<><dt>SHA-256 of this review</dt><dd>{report.review_sha256}</dd></>}
        </dl>}
        {review&&<>
          <p>A dialog of the system asks you once more. Then Spool writes the file over SSH. No sign-in is sent.</p>
          {active&&<p role="alert">Wait until no job runs and no call is open. Then the file can be changed.</p>}
          <div className="amPeerActions">
            <button className="btn" onClick={()=>setReport(null)}>Cancel</button>
            <button className="btn primary" disabled={blocked||active} onClick={()=>void request(review)}>
              {review.status==='missing'?'Continue to install':'Continue to update'}<ArrowRight size={14}/>
            </button>
          </div>
        </>}
      </div>}
  </section>
}
