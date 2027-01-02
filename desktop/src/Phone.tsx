import { useCallback, useEffect, useRef, useState } from 'react'
import { Check, Copy, Link2, MessageCircle, RefreshCw, Smartphone, Trash2 } from 'lucide-react'
import { absolute, duration, time, workerName } from './model'
import { Chats } from './Chats'
import { QrCode } from './QrCode'
import { CheckRow, IconButton, Modal, Spin } from './ui'
import type { App } from './useSpool'
import type { PhoneLink, PhonePairing, PhonePolicy, PhoneStatus } from './types'
import './phone.css'

const ago=(at:number)=>{
  const past=Date.now()/1000-at
  return past<90?'just now':duration(past)+' ago'
}

function Permissions({app,policy,set}:{app:App;policy:PhonePolicy;set:(p:PhonePolicy)=>void}){
  const waits=!app.session?.access.trusted
  const all=!!app.session?.access.allIn
  const leaders=policy.leaders.length?policy.leaders:app.leaders
  const preference=leaders.length?workerName(leaders[0]):''
  return <div className="phoneChoices">
    <CheckRow title="Start work" checked={policy.start} disabled={waits} onChange={start=>set({...policy,start})}
      detail={`Up to 8 hours at a time, using ${all?'your subscriptions and computers':'local models only'}, as set on this computer.`}/>
    <CheckRow title="Message the leader" checked={!!policy.leaders.length} disabled={waits||!app.leaders.length&&!policy.leaders.length}
      onChange={on=>set({...policy,leaders:on?app.leaders:[]})}
      detail={preference?`${policy.leaders.length?'First preference':'If enabled, first preference'}: ${preference}${leaders.length>1?', with '+(leaders.length-1)+' more allowed':''}. Who answered is shown in the conversation.`:'Choose a leader on this computer first.'}/>
  </div>
}

export function PhoneAccess({app}:{app:App}){
  // While a new version of the pool waits for a yes, this only shows access and takes it away.
  const {call}=app,trusted=!!app.session?.access.trusted
  const [status,setStatus]=useState<PhoneStatus>()
  // The leader may only be known after this has opened.
  const [chosen,setDraft]=useState<PhonePolicy>()
  const draft=chosen??{start:true,leaders:app.leaders}
  const [pair,setPair]=useState<PhonePairing>()
  const [expiredAt,setExpiredAt]=useState<number>()
  const [pairChecked,setPairChecked]=useState(false)
  const [approve,setApprove]=useState<string|null>(null)
  const [busy,setBusy]=useState('')
  const [tab,setTab]=useState<'page'|'chats'>('page')
  const [error,setError]=useState('')
  const alive=useRef(true),generation=useRef(0)
  // One request at a time, so a late reply can never undo a newer choice.
  const queue=useRef<Promise<unknown>>(Promise.resolve())
  const run=useCallback(<T,>(what:string,work:()=>Promise<T>,done:(value:T)=>void)=>{
    const turn=generation.current,current=()=>alive.current&&turn===generation.current
    if(what){setBusy(what);setError('')}
    queue.current=queue.current.then(work).then(v=>{if(current())done(v as T)},
      e=>{if(current()&&what)setError(e instanceof Error?e.message:String(e))})
      .finally(()=>{if(current()&&what)setBusy('')})
  },[])
  const fresh=useCallback(()=>run('Making a code',()=>call<PhonePairing>({op:'phonePair'}),p=>{setPair(p);setPairChecked(false)}),[call,run])
  useEffect(()=>{
    alive.current=true
    setPair(undefined);setPairChecked(false);setStatus(undefined)
    run('Checking',()=>call<PhoneStatus>({op:'phone'}),setStatus)
    return()=>{alive.current=false;generation.current++}
  },[call,run])

  // It is on as long as this person wants it. Its server can still be unable to start, and then it comes back by itself.
  const on=!!status?.policy,running=!!status?.running
  useEffect(()=>{if(running&&trusted&&!pair)fresh()},[running,trusted,fresh])
  const phones=(status?.devices??[]).filter(d=>!d.chat)
  // Watch for the phone that scans the code while this is open.
  useEffect(()=>{
    if(!on)return
    const timer=setInterval(()=>run('',()=>call<PhoneStatus>({op:'phone'}),s=>{setStatus(s);setPairChecked(true)}),2500)
    return()=>clearInterval(timer)
  },[on,call,run])
  // The code has its own deadline even when a status read or connection is waiting.
  const expiresAt=pair?.expires_at
  useEffect(()=>{
    if(expiresAt===undefined)return
    let timer:ReturnType<typeof setTimeout>
    const watch=()=>{
      const remaining=expiresAt*1000-Date.now()
      if(remaining>0)timer=setTimeout(watch,remaining)
      else setExpiredAt(expiresAt)
    }
    watch()
    return()=>clearTimeout(timer)
  },[expiresAt])
  const expired=expiresAt!==undefined&&(expiredAt===expiresAt||Date.now()/1000>=expiresAt)
  // Only a successful read after this pair was made can say it is no longer current.
  const known=pairChecked&&(status?.pairing_expires_at===null||typeof status?.pairing_expires_at==='number'&&Number.isSafeInteger(status.pairing_expires_at)&&status.pairing_expires_at>0)
  const joined=!!pair&&known&&status?.pairing_expires_at===null&&phones.some(d=>d.paired_at>=pair.expires_at-600)
  const newest=joined?phones.reduce((a,b)=>b.paired_at>a.paired_at?b:a):undefined
  const lapsed=!!pair&&!joined&&(expired||known&&status?.pairing_expires_at!==pair.expires_at)

  const save=(policy:PhonePolicy|null)=>run(policy?on?'Saving':'Turning on':'Turning off',()=>call<PhoneStatus>({op:'phoneAccess',policy}),s=>{
    if(!policy){setPair(undefined);setApprove(null);setDraft(status?.policy??undefined)}
    setStatus(s)
  })
  const connect=()=>run('Connecting',()=>call<PhoneLink>({op:'phoneConnect',on:true}),link=>{
    setApprove(link.approve);if(link.connected)setPair(p=>p&&{...p,reachable:true,connect:null})
  })
  const remove=(id:string)=>run('Removing',()=>call<PhoneStatus>({op:'phoneRevoke',id}),setStatus)
  const problem=error||(on&&!running?`Phone access is on, but no phone can reach it now: ${(status.error??'its server does not run').replace(/\.$/,'')}. Spool tries again every minute.`:'')
  const missing=/private address|Start Tailscale/.test(problem)

  return <Modal app={app} title="Phone access" wide>
    <div className="body phone">
      <div className="phoneTabs"><div className="segmented" role="group" aria-label="Ways to reach Spool">
        <button aria-pressed={tab==='page'} onClick={()=>setTab('page')}><Smartphone size={14}/>Phone page</button>
        <button aria-pressed={tab==='chats'} onClick={()=>setTab('chats')}><MessageCircle size={14}/>Chat apps</button>
      </div></div>
      {status&&!trusted&&<p role="status">Your pool file changed. {on?'Until you allow the new version, a phone can only watch, write notes and pause.':'Allow the new version before you turn this on.'}</p>}
      {tab==='chats'?<>
        <Chats app={app} on={on} leader={!!(status?.policy??draft).leaders.length}/>
        {status&&<section><h3>What a linked chat or phone may do</h3><p>Every one can watch, send notes, pause and stop. You can also let it:</p>
          <Permissions app={app} policy={status.policy??draft} set={on?save:setDraft}/></section>}
      </>:<>
      {!status&&!problem&&<p className="caption" role="status"><Spin text="Checking phone access"/></p>}
      {problem&&!missing&&<div className="errorBox" role="alert">{problem}</div>}
      {status&&!on&&<>
        <p className="phoneLead">Watch every agent, send notes and stop work from your phone, wherever you are.</p>
        <p>The page is served by this computer and travels only over your own private network. It is never public, and there is no Spool account or server in between. Spool keeps this computer awake while phone access is on.</p>
        <section><h3>What a paired phone may also do</h3>
          <Permissions app={app} policy={draft} set={setDraft}/></section>
      </>}
      {on&&missing&&<div className="phoneStep"><Link2 size={19}/><div>
        <h3>Get Tailscale running</h3>
        <p>Your phone reaches this computer over Tailscale, a private network between your own devices. Install it on both from <b>tailscale.com/download</b>, sign in to the same account, then check again.</p>
        <button className="btn" disabled={!!busy} onClick={fresh}><RefreshCw size={14}/>Check again</button>
      </div></div>}
      {on&&pair&&!joined&&<div className="phonePair">
        <div className="phoneFrame">{pair.reachable===false||lapsed
          ?<div className="phoneCode waiting"><Smartphone size={34}/></div>:<QrCode rows={pair.qr} label="QR code that opens the pairing page"/>}</div>
        <div>
          {lapsed?<>
            <h3>{expired?'That code has expired':'That code is no longer available'}</h3>
            <p>Each code works once, for ten minutes.</p>
            <button className="btn primary" disabled={!!busy} onClick={fresh}>Make a new code</button>
          </>:pair.reachable===false?<>
            <h3>Connect to your private network</h3>
            <p>Spool will ask Tailscale to offer the phone page to your own signed-in devices at <b className="phoneAddress">{pair.address.replace('https://','')}</b>. Nothing else on this computer is shared, and nothing becomes public.</p>
            {approve?<>
              <p>Tailscale wants you to turn on HTTPS for your network first. Open this page once, then connect again.</p>
              <div className="phoneLink"><code>{approve}</code><IconButton icon={Copy} text="Copy approval link" run={()=>app.copy(approve)}/></div>
            </>:null}
            <button className="btn primary" disabled={!!busy} onClick={connect}>{busy==='Connecting'?<Spin text="Connecting"/>:<><Link2 size={14}/>{approve?'Connect again':'Connect'}</>}</button>
          </>:<>
            <h3>Scan with your phone’s camera</h3>
            <p>Use a phone signed in to the same Tailscale network. The code works once and expires at {time(pair.expires_at)}.</p>
            <p>Or open <b className="phoneAddress">{pair.address.replace('https://','')}</b> and type</p>
            <div className="phoneTyped" aria-label="Pairing code">{pair.code}</div>
            <button className="btn" onClick={()=>app.copy(pair.link)}><Copy size={14}/>Copy link</button>
          </>}
        </div>
      </div>}
      {on&&newest&&<div className="phoneStep good" role="status"><Check size={19}/><div>
        <h3>{newest.name} is paired</h3><p>Add Spool to its home screen to open it like an app.</p>
        <button className="btn" disabled={!!busy} onClick={fresh}>Pair another phone</button>
      </div></div>}
      {on&&!!phones.length&&<section aria-label="Paired phones"><h3>Paired phones</h3><ul className="phoneList">{phones.map(d=><li key={d.id}>
        <Smartphone size={17}/><span><b>{d.name}</b><small title={absolute(d.seen_at)}>{d.login?d.login+', used ':'Used '}{ago(d.seen_at)}</small></span>
        <IconButton icon={Trash2} text={'Remove '+d.name} disabled={!!busy} run={()=>remove(d.id)}/></li>)}</ul></section>}
      {on&&status.policy&&<section><h3>What a paired phone may do</h3>
        <p>Every paired phone can watch, send notes, pause and stop. You can also let it:</p>
        <Permissions app={app} policy={status.policy} set={save}/></section>}
      </>}
    </div>
    <div className="modalActions">
      {busy&&busy!=='Connecting'&&<span className="caption push" role="status"><Spin text={busy}/></span>}
      {on?<><button className="btn" disabled={!!busy} onClick={()=>save(null)}>Turn off</button><button className="btn primary" onClick={app.close}>Done</button></>
        :<><button className="btn" onClick={app.close}>Cancel</button>
          <button className="btn primary" data-focus disabled={!status||!trusted||!!busy} onClick={()=>save(draft)}>Turn on</button></>}
    </div>
  </Modal>
}
