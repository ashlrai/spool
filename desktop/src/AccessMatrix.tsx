import { useRef, useState } from 'react'
import { Check, ChevronDown, ChevronLeft, ChevronRight, Copy, Laptop, Server, Terminal } from 'lucide-react'
import { useLasting } from './lasting'
import { Brand } from './brands'
import { PeerSetup } from './PeerSetup'
import { absolute, elapsed, workerName, workerState } from './model'
import { hostName, services, type Service } from './names'
import type { Snapshot } from './types'
import { Dot, Empty, IconButton, Spin, useWidth } from './ui'
import type { useReport } from './useReport'
import type { App } from './useSpool'

type SignIn={state:'signed_in'|'signed_out'|'unknown'|'missing';evidence:'status'|'unsupported'|'unavailable'|'missing';ends_at?:number;workers:string[]}
type HostReport={scan_failed:boolean;fresh:boolean;observed_at?:number;platform?:string;providers:Record<string,SignIn>}
export type AccessReport={version:1;pool_sha256:string;as_of:number;machines:Record<string,HostReport>}

type Outcome={name:string;tone:string;detail:string;works?:boolean}

const systems=new Map([['linux','Linux'],['macos','macOS'],['windows','Windows']])
const status={
  yes:{name:'Signed in',tone:'good',detail:'The tool says that it is signed in.',works:true},
  no:{name:'Signed out',tone:'warn',detail:'The tool says that it is not signed in.'},
  missing:{name:'Not found',tone:'dim',detail:'Spool did not find it on this computer.'},
  unsupported:{name:'Unknown',tone:'dim',detail:'It is installed, but cannot tell whether it is signed in. Check with the provider.'},
  unknown:{name:'Unknown',tone:'dim',detail:'It gave no clear answer.'},
  failed:{name:'Check failed',tone:'warn',detail:'This computer did not answer. Check sign-ins to try again.'},
  stale:{name:'Too old',tone:'dim',detail:'The last reading is too old to count. Check sign-ins for a new one.'},
  unchecked:{name:'Not checked',tone:'dim',detail:'Check sign-ins to see this computer.'},
  none:{name:'Not used',tone:'dim',detail:'No agent on this computer uses this account.'},
}
/** A tool, or a further account of it with the worker that stands for that. */
type Tool=Service&{own?:string}
const nameIn=({id,own}:Tool)=>own?id+':'+own:id
const titled=({label,own}:Tool)=>own?label+' ('+own+')':label
/** Each tool, and below it its further accounts. */
const tools=(machines:[string,HostReport][])=>services.flatMap((s):Tool[]=>{
  const names=machines.flatMap(([,m])=>Object.keys(m.providers)).filter(name=>name.startsWith(s.id+':'))
  return [s,...[...new Set(names)].sort().map(name=>({...s,own:name.slice(s.id.length+1)}))]
})

// Match src/access.rs between 30-second metadata reads, including wake from sleep.
function result(host:HostReport,service:Tool,now:number):Outcome{
  const entry=host.providers[nameIn(service)]
  if(service.own&&!entry)return status.none
  if(host.scan_failed)return status.failed
  if(!host.observed_at)return status.unchecked
  if(!host.fresh||host.observed_at>now||now-host.observed_at>=900)return status.stale
  if(!entry)return status.unknown
  if(service.source&&entry.evidence==='status'){
    if(entry.state==='signed_in'){
      if(!entry.ends_at||entry.ends_at-now>7*86400)return status.yes
      const day=new Date(entry.ends_at*1000).toLocaleDateString([],{month:'short',day:'numeric'})
      const [name,from]=entry.ends_at>now?['Ends '+day,'from '+day+' on. Sign in again before that.']:['Ends soon','at any time now. Sign in again.']
      return {name,tone:'warn',detail:'It is signed in, but that can end '+from,works:true}
    }
    if(entry.state==='signed_out')return status.no
  }
  if(entry.evidence==='missing'&&entry.state==='missing')return status.missing
  return entry.evidence==='unsupported'||!service.source&&entry.evidence==='status'?status.unsupported:status.unknown
}

/** Only a timestamped result of the tool's status command is historical evidence.
 * It is not a current sign-in when the report is stale or the check failed. */
function recordedStatus(host:HostReport,service:Tool,now:number){
  const at=host.observed_at,entry=host.providers[nameIn(service)]
  if(typeof at!=='number'||!Number.isSafeInteger(at)||at<=0||at>now||!service.source||entry?.evidence!=='status')return null
  if(entry.state!=='signed_in'&&entry.state!=='signed_out')return null
  return {at,state:entry.state==='signed_in'?'signed in':'signed out'}
}

function linkedWorkers(hosts:[string,HostReport][],service:Tool,s:Snapshot,now:number){
  return hosts.flatMap(([host,m])=>{
    const entry=m.providers[nameIn(service)]
    if(!result(m,service,now).works)return []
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
  service:Tool; host:string; show:boolean; canCheck:boolean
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
      {copy==='failed'&&<span role="alert">The clipboard did not take it. Select the command and copy it yourself.</span>}
      {service.id==='gemini'&&<span>Then enter <code>/auth</code> inside Gemini CLI.</span>}
      {remote&&<span>{service.id==='agy'?'Open the link it shows, and give the code only to Antigravity.':
        'It shows a code to enter on the page of the provider.'}</span>}
      <span>{canCheck?'Then check sign-ins again.':'Spool cannot see whether it worked.'} Spool never needs a code or password.</span>
    </div>}
  </div>
}

/** The computers this session may ask, this one first. */
function samePool(app:App,data:AccessReport|null){
  const expected=app.snapshot?.pool_sha256
  return typeof expected==='string'&&/^[a-f0-9]{64}$/.test(expected)&&data?.pool_sha256===expected
}
function hosts(app:App,data:AccessReport|null,failed=false){
  return Object.entries(samePool(app,data)?data!.machines:{})
    .map(([id,m]):[string,HostReport]=>[id,failed?{...m,scan_failed:true}:m]).filter(([id])=>app.session!.access.allIn||id==='local')
    .sort(([a],[b])=>Number(b==='local')-Number(a==='local')||a.localeCompare(b))
}
/** The sign-ins somebody has to renew, tool by tool. */
function ended(machines:[string,HostReport][],now:number){
  return tools(machines).flatMap(service=>machines.flatMap(([host,m])=>{
    const found=result(m,service,now)
    return found===status.no||found.works&&found!==status.yes?[{service,host}]:[]
  }))
}
export function signInsAnswer(app:App,data:AccessReport|null,failed=false){
  if(data&&!samePool(app,data))return {lead:'No current sign-in report for this factory',text:'Check sign-ins reads this factory’s tools. No previous factory’s status counts here.'}
  const machines=hosts(app,data,failed), due=ended(machines,app.now)
  if(!machines.some(([,m])=>m.observed_at||m.scan_failed))return null
  if(!due.length)return tools(machines).some(s=>machines.some(([,m])=>result(m,s,app.now).works))
    ?{lead:'No known sign-in needs you',text:'At least one tool currently reports signed in. Other results may be unknown, too old or unsupported.'}
    :{lead:'No sign-in is known now',text:'Sign-in evidence expires after 15 minutes. Configured or working agents do not confirm a current CLI sign-in. Check sign-ins asks each tool.'}
  const places=tools(machines).flatMap(service=>{
    const at=due.filter(d=>nameIn(d.service)===nameIn(service)).map(d=>d.host==='local'?'this computer':d.host)
    return at.length?[titled(service)+' on '+at.join(at.length===2?' and ':', ')]:[]
  })
  return {lead:due.length+(due.length===1?' sign-in needs you':' sign-ins need you'),text:places.join(', ')+'.'}
}

type Props={app:App;report:ReturnType<typeof useReport<AccessReport>>}

export function AccessMatrix(props:Props){
  const {session,snapshot}=props.app
  return <SignIns key={JSON.stringify([session!.token,snapshot!.pool_sha256,session!.access.allIn])} {...props}/>
}

function SignIns({app,report:{data,error,busy}}:Props){
  const [picked,pick]=useLasting<{service:Tool;host:string}|null>('access.picked',null)
  const [frame,width]=useWidth<HTMLElement>(0)
  const fleet=app.session!.access.allIn
  const machines=hosts(app,data,!!error)
  // What needs somebody is open at first.
  const {service,host}=picked??ended(machines,app.now)[0]??{service:services[0],host:'local'}
  const setHost=(host:string)=>pick({service,host})
  const index=Math.max(0,machines.findIndex(([id])=>id===host))
  const columns=Math.min(4,Math.max(1,Math.floor((width-148)/135)))
  const start=Math.floor(index/columns)*columns
  const current=machines[index]
  const visible=machines.slice(start,start+columns)
  const outcome=current&&result(current[1],service,app.now)
  const recorded=current&&recordedStatus(current[1],service,app.now)
  const historical=outcome===status.stale||outcome===status.failed||outcome===status.unchecked||outcome===status.unknown
  const routes=error?[]:linkedWorkers(machines,service,app.snapshot!,app.now)
  const alternatives=routes.filter(route=>route.host!==current?.[0])
  const other=alternatives.find(r=>r.state==='Ready')??alternatives[0]
  const command=(outcome?.works||outcome===status.no)&&service.source
  const agent=service.own&&current?.[1].providers[nameIn(service)]?.workers.find(id=>Object.hasOwn(app.snapshot!.workers,id))
  // A sign-in can suggest a local tracking profile. It never identifies
  // a plan, authorizes spending or turns a peer login into a local one.
  const starter=current?.[0]==='local'&&outcome.works&&!error&&!app.readError&&!busy&&
    !routes.length&&current[1].providers[nameIn(service)]?.workers.length===0&&
    service.id!=='grok'&&service.id!=='gemini'?service.id:null

  return <section className="am" ref={frame} aria-label="Sign-ins" aria-busy={busy}>
    {data&&!samePool(app,data)&&<p role="status">No current sign-in report for this factory.</p>}
    {error&&<p role="alert" className="errorBox">Sign-ins could not be checked.{data?' These are older.':''}</p>}
    {!data&&busy?<Spin text="Reading sign-ins…"/>:!machines.some(([,m])=>m.observed_at||m.scan_failed)?
      <Empty icon={Laptop} title="No computer was checked yet" body="Check sign-ins asks each tool whether it is signed in."/>:
      <>
        {machines.length>columns&&<div className="amPage">
          <select aria-label="Show computer" value={current[0]} onChange={event=>setHost(event.target.value)}>
            {machines.map(([id])=><option key={id} value={id}>{hostName(id)}</option>)}
          </select>
          <span className="push"/><span>{start+1}–{start+visible.length} of {machines.length}</span>
          <IconButton icon={ChevronLeft} text="Previous computers" run={()=>setHost(machines[start-columns][0])} disabled={!start}/>
          <IconButton icon={ChevronRight} text="Next computers" run={()=>setHost(machines[start+columns][0])} disabled={start+columns>=machines.length}/>
        </div>}
        <div className="amTable">
          <table aria-label="Sign-ins by computer">
            <thead><tr><th scope="col">Tool</th>
              {visible.map(([id,m])=>{
                const Icon=id==='local'?Laptop:Server
                return <th key={id} scope="col">
                  <div className="amName"><Icon size={16}/><b title={hostName(id)}>{hostName(id)}</b></div>
                  <small title={absolute(m.observed_at??null)}>
                    {[systems.get(m.platform??''),m.observed_at?elapsed(m.observed_at,app.now):'Not checked'].filter(Boolean).join(', ')}</small>
                </th>
              })}
            </tr></thead>
            <tbody>{tools(machines).map(s=><tr key={nameIn(s)}>
              <th scope="row"><div className="amName"><Brand id={s.mark} size={20}/><b title={titled(s)}>{s.label}{s.own&&<small>{s.own}</small>}</b></div></th>
              {visible.map(([id,m])=>{
                const value=result(m,s,app.now)
                return <td key={id}>
                  <button className={'amCell '+value.tone} aria-pressed={nameIn(s)===nameIn(service)&&current[0]===id}
                    aria-label={titled(s)+', '+hostName(id)+', '+value.name} title={value.detail}
                    onClick={()=>pick({service:s,host:id})}>
                    <Dot tone={value.tone}/>{value.name}
                  </button>
                </td>
              })}
            </tr>)}</tbody>
          </table>
        </div>
        <div className="amDetails" role="region" aria-label="Sign-in details">
          <div>
            <div className="amName"><Brand id={service.mark} size={20}/>
              <h3>{titled(service)} on {current[0]==='local'?'this computer':current[0]}</h3>
            </div>
            <p>{outcome.detail}</p>
            {historical&&<p className="caption">{recorded?<span title={absolute(recorded.at)}>Last recorded tool status: {recorded.state}, {elapsed(recorded.at,app.now)}. Not current.</span>:'No reliable recorded sign-in result.'} Configured or working agents do not confirm this sign-in.</p>}
            {command&&<small>Asked with <code>{command}</code></small>}
            {/* The command of the tool would sign in its first account again. The agent knows its own. */}
            {service.own?outcome===status.no&&agent&&<p>It has a settings folder of its own. <button className="link" onClick={()=>app.open({type:'agent',id:agent})}>Open {workerName(agent)} to sign in</button></p>:
              outcome!==status.yes&&outcome!==status.missing&&<SignInSteps
              key={JSON.stringify([nameIn(service),current[0],outcome.name])} service={service} host={current[0]}
              show={outcome===status.no&&!other} canCheck={!!service.source&&outcome!==status.unsupported}/>}
          </div>
          <div>
            <h3>Agents with this sign-in</h3>
            {other&&!outcome.works&&<p className="amAlternative">
              <Brand id={service.mark} size={20}/>
              <span>Already signed in on <b>{other.host==='local'?'this computer':other.host}</b>. That may be enough.</span>
            </p>}
            {routes.length?routes.map(route=>
              <button key={route.id} className="amRoute" aria-label={'Inspect '+route.id+' on '+hostName(route.host)}
                onClick={()=>app.open({type:'agent',id:route.id})}>
                <span><b>{route.label}</b>{!route.label.endsWith(' '+hostName(route.host))&&<small>{hostName(route.host)}</small>}</span>
                <small>{route.state}</small>
              </button>):starter?<div className="amStarter">
                <p>No agent here uses it. A new factory can start with this account.</p>
                <button className="btn" disabled={app.pendingOp||app.working} title={app.working?'Finish the active queue before switching factories.':undefined}
                  onClick={()=>app.open({type:'factory',starter})}>
                  <Brand id={service.mark} size={20}/>Create factory with {service.label}
                </button>
              </div>:<p>{outcome.works?'No agent here uses it.':'None is known to be signed in.'}</p>}
          </div>
        </div>
        {!fleet&&<p className="caption">Without all-in, only this computer is asked.</p>}
      </>}
    {/* This part can write on another computer, so only a person chooses it. */}
    {current&&fleet&&app.snapshot!.all_in&&<PeerSetup app={app} host={picked?current[0]:'local'} select={setHost}
      machines={machines} disabled={busy} stale={!!error||!!app.readError}/>}
  </section>
}
