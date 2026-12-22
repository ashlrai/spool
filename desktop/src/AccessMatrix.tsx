import { useEffect, useRef, useState } from 'react'
import { ArrowUpRight, Check, ChevronDown, ChevronLeft, ChevronRight, Copy, Laptop, RefreshCw, Server, Terminal } from 'lucide-react'
import { Brand } from './brands'
import { PeerSetup } from './PeerSetup'
import { absolute, elapsed, workerName, workerState } from './model'
import type { Snapshot, StarterProvider } from './types'
import { Dot, Empty, IconButton, Spin } from './ui'
import { useReport } from './useReport'
import type { App } from './useSpool'
import './access-matrix.css'

type SignIn={state:'signed_in'|'signed_out'|'unknown'|'missing';evidence:'status'|'unsupported'|'unavailable'|'missing';workers:string[]}
type HostReport={scan_failed:boolean;fresh:boolean;observed_at?:number;platform?:string;providers:Record<string,SignIn>}
export type AccessReport={version:1;pool_sha256:string;as_of:number;machines:Record<string,HostReport>}

// Commands are reviewed literals. Never put a host, account, worker name
// or any other report field on the clipboard or into a shell command.
type Service={id:StarterProvider|'grok'|'gemini'; label:string; mark:string; source?:string; login:string; remote?:string}
const services:Service[]=[
  {id:'codex',label:'Codex',mark:'codex',source:'codex login status',login:'codex login',remote:'codex login --device-auth'},
  {id:'claude',label:'Claude Code',mark:'claude-code',source:'claude auth status',login:'claude auth login'},
  {id:'devin',label:'Devin',mark:'devin',source:'devin auth status',login:'devin auth login'},
  {id:'grok',label:'Grok Build',mark:'grok',login:'grok login',remote:'grok login --device-auth'},
  {id:'agy',label:'Antigravity',mark:'antigravity',source:'agy login --status',login:'agy login',remote:'agy login --no-browser'},
  {id:'gemini',label:'Gemini CLI',mark:'gemini-cli',login:'gemini'},
]
const systems=new Map([['linux','Linux'],['macos','macOS'],['windows','Windows']])
const machine=(host:string)=>host==='local'?'This computer':host
const status={
  yes:{name:'Signed in',tone:'good',detail:'The CLI confirmed a sign-in on this machine.'},
  no:{name:'Signed out',tone:'warn',detail:'The CLI reported no active sign-in.'},
  missing:{name:'Not found',tone:'dim',detail:'The CLI was not found. Check its installation and search path on this computer.'},
  unsupported:{name:'Unknown',tone:'dim',detail:'CLI detected. Spool has no supported sign-in check for this version. Verify with the provider.'},
  unknown:{name:'Unknown',tone:'dim',detail:'The check did not return a reliable sign-in state.'},
  failed:{name:'Check failed',tone:'warn',detail:'This machine could not be checked. Refresh to try again.'},
  stale:{name:'Stale',tone:'warn',detail:'The last check is too old to confirm sign-in. Refresh for a current reading.'},
  unchecked:{name:'Not checked',tone:'dim',detail:'Refresh sign-ins to check this machine.'},
}

// Match src/access.rs between 30-second metadata reads, including wake from sleep.
function result(host:HostReport,service:Service,now:number){
  const entry=host.providers[service.id]
  if(host.scan_failed)return status.failed
  if(!host.observed_at)return status.unchecked
  if(!host.fresh||host.observed_at>now||now-host.observed_at>=900)return status.stale
  if(!entry)return status.unknown
  if(service.source&&entry.evidence==='status'){
    if(entry.state==='signed_in')return status.yes
    if(entry.state==='signed_out')return status.no
  }
  if(entry.evidence==='missing'&&entry.state==='missing')return status.missing
  return entry.evidence==='unsupported'||!service.source&&entry.evidence==='status'?status.unsupported:status.unknown
}

function linkedWorkers(hosts:[string,HostReport][],service:Service,s:Snapshot,now:number){
  return hosts.flatMap(([host,m])=>{
    const entry=m.providers[service.id]
    if(result(m,service,now)!==status.yes)return []
    return [...new Set(entry.workers)].flatMap(id=>{
      if(!Object.hasOwn(s.workers,id))return []
      const w=s.workers[id]
      if((w.peer??'local')!==host)return []
      const label=workerName(id)
      const state=workerState(s,id,w)
      return [{host,id,label:typeof label==='string'?label:id,state}]
    })
  })
}

function SignInSteps({service,host,show,canCheck}:{
  service:Service; host:string; show:boolean; canCheck:boolean
}){
  const [open,setOpen]=useState(show)
  const [copy,setCopy]=useState<'idle'|'copying'|'copied'|'failed'>('idle')
  const code=useRef<HTMLElement>(null)
  const remote=host!=='local'&&service.remote
  const command=remote||service.login
  async function copyCommand(){
    if(copy==='copying')return
    setCopy('copying')
    try{
      await navigator.clipboard.writeText(command)
      setCopy('copied')
    }catch{
      setCopy('failed')
      if(code.current)window.getSelection()?.selectAllChildren(code.current)
    }
  }
  return <div className="amSteps">
    <button className="link" aria-expanded={open} onClick={()=>setOpen(!open)}>
      <Terminal size={14}/>Sign-in steps<ChevronDown size={13}/>
    </button>
    {open&&<div className="amInstructions">
      <span>Run in a terminal on <b>{host==='local'?'this computer':host}</b>.</span>
      <div className="amCommand">
        <code ref={code}>{command}</code>
        <button className="link" disabled={copy==='copying'} onClick={()=>void copyCommand()}>
          {copy==='copied'?<><Check size={14}/>Copied</>:<><Copy size={13}/>Copy command</>}
        </button>
      </div>
      {copy==='failed'&&<span role="alert">Clipboard unavailable. Select the command and copy it manually.</span>}
      {service.id==='gemini'&&<span>Then enter <code>/auth</code> inside Gemini CLI.</span>}
      {remote&&<span>{service.id==='agy'?'Follow the link from that terminal and return only to Antigravity to finish.':
        'Follow the provider’s device sign-in prompt.'}</span>}
      <span>{canCheck?'Finish with the provider, then refresh sign-ins.':'Confirm sign-in with the provider.'} Keep codes and sessions out of Spool.</span>
    </div>}
  </div>
}

export function AccessMatrix({app}:{app:App}){
  if(!app.session?.access.trusted||!app.snapshot)return <Empty title="Inspect a trusted pool" body="Review this factory to inspect sign-ins."/>
  return <SignIns key={JSON.stringify([app.session.token,app.snapshot.pool_sha256,app.session.access.allIn])} app={app}/>
}

function SignIns({app}:{app:App}){
  const {data,error,busy,load}=useReport<AccessReport>(app,{op:'accessReport',refresh:false},30000)
  const [service,setService]=useState(services[0])
  const [host,setHost]=useState('local')
  const [width,setWidth]=useState(0)
  const frame=useRef<HTMLElement>(null)
  useEffect(()=>{
    const watcher=new ResizeObserver(([box])=>setWidth(box.contentRect.width))
    watcher.observe(frame.current!)
    return ()=>watcher.disconnect()
  },[])
  const fleet=app.session!.access.allIn
  const machines=Object.entries(data?.machines??{}).filter(([id])=>fleet||id==='local')
    .sort(([a],[b])=>Number(b==='local')-Number(a==='local')||a.localeCompare(b))
  const index=Math.max(0,machines.findIndex(([id])=>id===host))
  const columns=Math.min(4,Math.max(1,Math.floor((width-148)/135)))
  const start=Math.floor(index/columns)*columns
  const current=machines[index]
  const visible=machines.slice(start,start+columns)
  const outcome=current&&result(current[1],service,app.now)
  const routes=error?[]:linkedWorkers(machines,service,app.snapshot!,app.now)
  const alternatives=routes.filter(route=>route.host!==current?.[0])
  const other=alternatives.find(r=>r.state==='Ready')??alternatives.find(r=>r.state==='Eligible')??alternatives[0]
  const checked=current?.[1].observed_at
  const command=(outcome===status.yes||outcome===status.no)&&service.source
  // A sign-in can suggest a local tracking profile. It never identifies
  // a plan, authorizes spending or turns a peer login into a local one.
  const starter=current?.[0]==='local'&&outcome===status.yes&&!error&&!app.readError&&!busy&&
    !routes.length&&current[1].providers[service.id]?.workers.length===0&&
    service.id!=='grok'&&service.id!=='gemini'?service.id:null

  return <section className="am" ref={frame} aria-label="Machine sign-ins" aria-busy={busy}>
    <div className="amHead">
      <div>
        <h2>CLI sign-ins</h2>
        <p className="caption">{fleet?'Compare the latest status on connected machines.':'Checking this computer only. Peer checks require all-in access.'}</p>
      </div>
      <button className="btn" disabled={busy}
        title="Antigravity may contact Google to verify sign-in. No model calls or credential forwarding."
        onClick={()=>void load({op:'accessReport',refresh:true})}>
        <RefreshCw className={busy?'spin':''} size={14}/>Refresh sign-ins</button>
    </div>
    {error&&<p role="alert" className="errorBox">Unable to refresh sign-ins.{data?' Showing the previous snapshot.':''}</p>}
    {!data&&busy?<Spin text="Reading sign-in metadata…"/>:!current?
      <Empty icon={Laptop} title="No machine readings" body="Refresh sign-ins to check the available tools."/>:
      <>
        {machines.length>columns&&<div className="amPage">
          <select aria-label="Sign-in machine" value={current[0]} onChange={event=>setHost(event.target.value)}>
            {machines.map(([id])=><option key={id} value={id}>{machine(id)}</option>)}
          </select>
          <span className="push"/><span>{start+1}–{start+visible.length} of {machines.length}</span>
          <IconButton icon={ChevronLeft} text="Previous machines" run={()=>setHost(machines[start-columns][0])} disabled={!start}/>
          <IconButton icon={ChevronRight} text="Next machines" run={()=>setHost(machines[start+columns][0])} disabled={start+columns>=machines.length}/>
        </div>}
        <div className="amTable">
          <table aria-label="CLI sign-ins by machine">
            <thead><tr><th scope="col">Service</th>
              {visible.map(([id,m])=>{
                const Icon=id==='local'?Laptop:Server
                return <th key={id} scope="col">
                  <div className="amName"><Icon size={15}/><b title={machine(id)}>{machine(id)}</b></div>
                  <small title={absolute(m.observed_at??null)}>
                    {m.platform&&systems.has(m.platform)&&systems.get(m.platform)+' · '}
                    {m.observed_at?elapsed(m.observed_at,app.now):'No check yet'}</small>
                </th>
              })}
            </tr></thead>
            <tbody>{services.map(s=><tr key={s.id}>
              <th scope="row"><div className="amName"><Brand id={s.mark} size={22}/><b>{s.label}</b></div></th>
              {visible.map(([id,m])=>{
                const value=result(m,s,app.now)
                return <td key={id}>
                  <button className={'amCell '+value.tone} aria-pressed={s===service&&current[0]===id}
                    aria-label={s.label+' · '+machine(id)+' · '+value.name} title={value.detail}
                    onClick={()=>{setService(s);setHost(id)}}>
                    <Dot tone={value.tone}/>{value.name}
                  </button>
                </td>
              })}
            </tr>)}</tbody>
          </table>
        </div>
        {fleet&&app.snapshot!.all_in&&<PeerSetup app={app} host={current[0]} select={setHost}
          machines={machines} disabled={busy} stale={!!error||!!app.readError}/>}
        <div className="amDetails" role="region" aria-label="Sign-in details">
          <div>
            <div className="amName"><Brand id={service.mark} size={23}/>
              <h3>{service.label} on {current[0]==='local'?'this computer':current[0]}</h3>
            </div>
            <p>{outcome.detail}</p>
            {command&&<small>Source · <code>{command}</code></small>}
            {checked!=null&&<small>Last reading · {absolute(checked)}</small>}
            {outcome!==status.yes&&outcome!==status.missing&&<SignInSteps
              key={JSON.stringify([service.id,current[0],outcome.name])} service={service} host={current[0]}
              show={outcome===status.no&&!other} canCheck={!!service.source&&outcome!==status.unsupported}/>}
          </div>
          <div>
            <h3>Workers on signed-in machines</h3>
            {other&&outcome!==status.yes&&<p className="amAlternative">
              <Brand id={service.mark} size={19}/>
              <span>Already signed in on <b>{other.host==='local'?'this computer':other.host}</b>. Inspect its worker before starting another sign-in.</span>
            </p>}
            {routes.length?routes.map(route=>
              <button key={route.id} className="amRoute" aria-label={'Inspect '+route.id+' on '+machine(route.host)}
                onClick={()=>app.open({type:'agent',id:route.id})}>
                <span><b>{route.label}</b>{!route.label.endsWith(' · '+machine(route.host))&&' · '+machine(route.host)}</span>
                <small>{route.state}</small><ArrowUpRight size={14}/>
              </button>):starter?<div className="amStarter">
                <p>No worker in this pool uses this sign-in. Start with usage tracking in a new folder.</p>
                <button className="btn" disabled={app.pendingOp||app.working} title={app.working?'Finish the active queue before switching factories.':undefined}
                  onClick={()=>app.open({type:'factory',starter})}>
                  <Brand id={service.mark} size={19}/>Create factory with {service.label}<ArrowUpRight size={14}/>
                </button>
              </div>:<p>No matching worker with a current sign-in.</p>}
          </div>
        </div>
        <p className="caption">A sign-in does not guarantee quota or model access. Open a worker to inspect its route and limits.</p>
      </>}
  </section>
}
