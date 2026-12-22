import { useEffect, useRef, useState } from 'react'
import { Cloud, Monitor, Search, UserRound, X } from 'lucide-react'
import { Brand, identityMark } from './brands'
import { IconButton } from './ui'
import type { BusReport } from './Bus'
import type { DeviceLink } from './types'
import type { App } from './useSpool'

type Props={
  app:App; initial:BusReport; owner?:string; stale:boolean
  label:(id:string)=>string; close:()=>void; refresh:()=>void
}
const platforms={unknown:'Unknown',linux:'Linux',macos:'macOS',windows:'Windows'}
const manual=(d:BusReport['devices'][number])=>d.manual_shared_by??d.shared_by??[]
const equal=(a:string[],b:string[])=>a.length===b.length&&a.every(id=>b.includes(id))
function confirmed(rows:BusReport['devices'],link:DeviceLink){
  if(link.kind==='connected'){
    const row=rows.find(d=>d.kind==='connected'&&d.host===link.host)
    return row&&link.agents.every(id=>id===row.agent||row.shared_by?.includes(id))
  }
  const row=rows.find(d=>d.kind==='hosted'&&d.agent===link.owner)
  return row&&(link.kind==='share'?equal(manual(row),link.agents):row.state==='reported'&&row.platform===link.platform)
}

// Bind the review to the opening snapshot, including its exact member list.
// A concurrent change must never silently replace a later operator edit.
export function DeviceEditor({app,initial,owner,stale,label,close,refresh}:Props){
  const modal=useRef<HTMLDialogElement>(null)
  const lock=useRef(false)
  const existing=initial.devices.find(d=>d.kind==='hosted'&&d.agent===owner)
  const prior=existing?manual(existing):[]
  const [ids,setIds]=useState(prior)
  const [host,setHost]=useState('local')
  const [hosted,setHosted]=useState(false)
  const [platform,setPlatform]=useState<keyof typeof platforms>('unknown')
  const [agent,setAgent]=useState('')
  const [query,setQuery]=useState('')
  const [review,setReview]=useState<DeviceLink|null>(null)
  const [saving,setSaving]=useState(false)
  const [failed,setFailed]=useState(false)
  const title=review?'Review computer links':owner?'Edit hosted links':'Link computer'
  const snapshot=app.snapshot!
  const peers=new Set(Object.values(snapshot.workers).map(w=>w.peer).filter((id):id is string=>!!id&&id!=='local'))
  const invalid=stale||!app.session?.access.trusted||snapshot.pool_sha256!==initial.pool_sha256||
    (!owner&&!hosted&&host!=='local'&&!peers.has(host))
  const connected=initial.devices.find(d=>d.kind==='connected'&&d.host===host)
  const locked=new Set(owner?(existing?.shared_by??[]).filter(id=>!prior.includes(id)):
    connected?[connected.agent,...(connected.shared_by??[])]:[])
  const hostedOwners=new Set(initial.devices.filter(d=>d.kind==='hosted').map(d=>d.agent))
  const owners=initial.agents.filter(a=>!a.id.startsWith('gb-')&&!hostedOwners.has(a.id))
  const candidates=initial.agents.filter(a=>a.id!==owner)
  const visible=candidates.filter(a=>[a.id,label(a.id),a.provider,a.role].join(' ').toLowerCase().includes(query.trim().toLowerCase()))
  const link:DeviceLink|null=owner?existing&&!equal(prior,ids)?{kind:'share',owner,agents:ids}:null:
    hosted?agent?{kind:'hosted',owner:agent,platform}:null:ids.length?{kind:'connected',host,agents:ids}:null
  const hostLabel=host==='local'?'This computer':host
  const dismissed=()=>{if(!lock.current)close()}
  useEffect(()=>{
    const dialog=modal.current!
    dialog.showModal()
    return ()=>dialog.close()
  },[])
  async function submit(){
    if(!review||lock.current||invalid||failed)return
    lock.current=true;setSaving(true)
    try{
      const result=await app.call<BusReport>({op:'busDevice',poolSha256:initial.pool_sha256,head:initial.head,link:review})
      if(!result.enabled||result.pool_sha256!==initial.pool_sha256||!Number.isSafeInteger(result.head)||
        result.head<=initial.head||!confirmed(result.devices,review))throw Error()
      close()
      app.tell(review.kind==='hosted'?'Hosted session recorded. Use Edit links to add teammates.':'Computer links updated.')
    }catch{setFailed(true)}
    finally{lock.current=false;setSaving(false);refresh()}
  }
  return <dialog ref={modal} className="bsEditor" aria-label={title} onKeyDown={e=>e.stopPropagation()}
    onCancel={e=>{e.preventDefault();dismissed()}}>
    <div className="modalContent">
      <div className="modalTitle"><h2>{title}</h2>
        <IconButton icon={X} text="Close computer links" disabled={saving} run={dismissed}/></div>
      <div className="body">
        {failed?<p role="alert" className="errorBox">Change unconfirmed. Close this review and check the current links before trying again.</p>:
          invalid&&!saving&&<p role="alert" className="errorBox">Network activity changed or is unavailable. Close and reopen to review current links.</p>}
        {review?<div className="bsSummary">
          <strong>{review.kind==='connected'?hostLabel:'Hosted session · '+review.owner}</strong>
          {review.kind==='hosted'?<p>Platform · {platforms[review.platform]}. Other teammates can be linked after saving.</p>:
            <>
              {review.kind==='share'&&<p>This replaces the manual member list. The owner and automatic roster links remain.</p>}
              <div><b>{review.kind==='share'?'Manual members':'Add links for'}</b>
                <p>{review.agents.join(', ')||'None'}</p></div>
              {prior.some(id=>!ids.includes(id))&&<div className="warn"><b>Remove manual links</b>
                <p>{prior.filter(id=>!ids.includes(id)).join(', ')}</p></div>}
            </>}
        </div>:<>
          {owner?<p>Hosted session · <strong>{owner}</strong>. Select the members who use this same computer.</p>:
            <div className="segmented" role="group" aria-label="Computer type">
              <button aria-pressed={!hosted} onClick={()=>setHosted(false)}><Monitor size={15}/>Connected</button>
              <button aria-pressed={hosted} onClick={()=>setHosted(true)}><Cloud size={15}/>Hosted</button>
            </div>}
          {hosted?<>
            <label className="field">Hosted session owner<select value={agent} onChange={e=>setAgent(e.target.value)}>
              <option value="">Choose a team member</option>
              {owners.map(a=><option key={a.id} value={a.id}>{a.id} · {a.role}</option>)}
            </select></label>
            <label className="field">Platform<select value={platform} onChange={e=>setPlatform(e.target.value as keyof typeof platforms)}>
              {Object.entries(platforms).map(([key,text])=><option key={key} value={key}>{text}</option>)}
            </select></label>
            <p className="caption">Register a provider computer once under its owner. To add teammates to an existing computer, use Edit links. Grok Bot roster members share their account computer.</p>
          </>:<>
            {!owner&&<label className="field">Computer<select value={host} onChange={e=>{setHost(e.target.value);setIds([]);setQuery('')}}>
              <option value="local">This computer</option>
              {[...peers].sort().map(peer=><option key={peer} value={peer}>{peer}</option>)}
            </select></label>}
            <div className="bsPicker" role="group" aria-label="Computer members">
              <div className="bsLine"><b>Team members</b><span>{ids.length} selected</span></div>
              {candidates.length>8&&<label className="search"><Search size={15}/>
                <input value={query} placeholder="Find a member" aria-label="Find a member" onChange={e=>setQuery(e.target.value)}/>
              </label>}
              <div className="bsChoices">
                {!visible.length&&<p className="caption">No matching members.</p>}
                {visible.map(a=><label key={a.id}>
                  <input type="checkbox" aria-label={'Link '+a.id} checked={ids.includes(a.id)||locked.has(a.id)} disabled={locked.has(a.id)}
                    onChange={e=>setIds(e.target.checked?[...ids,a.id]:ids.filter(id=>id!==a.id))}/>
                  {a.id==='operator'?<UserRound size={15}/>:<Brand id={identityMark(a.provider,a.worker)??''} size={19}/>}
                  <span>{label(a.id)}{label(a.id).toLowerCase()!==a.id.toLowerCase()&&<small> · {a.id}</small>}</span>
                  <small>{locked.has(a.id)?owner?'Automatic':'Linked':a.role}</small>
                </label>)}
              </div>
            </div>
          </>}
        </>}
        <p className="caption">Reported access only. Spool saves team metadata locally. No computer is contacted, no permissions change and no worker slots are added.</p>
      </div>
      <div className="modalActions">
        <button className="btn" disabled={saving} onClick={()=>review&&!invalid&&!failed?setReview(null):dismissed()}>
          {review&&!invalid&&!failed?'Back':'Cancel'}</button>
        {review?<button className="btn primary" disabled={saving||invalid||failed} onClick={()=>void submit()}>
          {saving?'Saving…':'Save links'}</button>:
          <button className="btn primary" disabled={!link||invalid} onClick={()=>setReview(link)}>Review links</button>}
      </div>
    </div>
  </dialog>
}
